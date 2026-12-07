//! Preconditions every single-bundle catalog mutation (`trash_bundle`, `restore_bundle`,
//! `acquire_lease`, `forget_missing_bundle`) shares: unknown IDs are `NotFound`, a `Purging`
//! bundle is never moved back, `LegacyRo` folders stay byte-identical, and a mutation racing
//! another `Catalog` on the same file never overwrites a state it did not read.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread;
use std::time::Duration;

use arb_core::state::{BundleLifecycleState, NotFoundEntity};
use arb_storage::StorageError;
use arb_storage::catalog::{Catalog, CatalogFormatVersion, LeaseHolderKind, NewBundleEntry};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const T0: &str = "2026-11-22T12:00:00Z";

fn register(catalog: &Catalog, id: &str, dir: &Path, format: CatalogFormatVersion) {
    fs::create_dir_all(dir).expect("bundle dir");
    fs::write(
        dir.join("manifest.json"),
        format!("{{\"bundle_id\":\"{id}\"}}"),
    )
    .expect("write");
    fs::create_dir_all(dir.join("logs")).expect("logs dir");
    fs::write(dir.join("logs/logcat.bin"), b"\x00\x01legacy bytes\xff").expect("write");
    catalog
        .register_bundle(&NewBundleEntry {
            bundle_id: id.to_owned(),
            path: dir.to_path_buf(),
            format_version: format,
            parent_bundle_id: None,
            created_at_utc: T0.to_owned(),
        })
        .expect("register");
}

fn tree(root: &Path) -> BTreeMap<PathBuf, [u8; 32]> {
    let mut out = BTreeMap::new();
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(dir).expect("list") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                dirs.push(path);
            } else {
                let rel = path.strip_prefix(root).expect("under root").to_owned();
                out.insert(rel, Sha256::digest(fs::read(&path).expect("read")).into());
            }
        }
    }
    out
}

fn state(catalog: &Catalog, id: &str) -> BundleLifecycleState {
    catalog.bundle(id).expect("lookup").expect("row").state
}

/// `SQLITE_BUSY` after the busy timeout: the mutation was refused before writing anything.
fn busy(e: &StorageError) -> bool {
    matches!(e, StorageError::Sqlite { source, .. } if is_busy(source))
}

fn is_busy(e: &rusqlite::Error) -> bool {
    e.sqlite_error_code() == Some(rusqlite::ErrorCode::DatabaseBusy)
}

fn raw(db: &Path) -> rusqlite::Connection {
    let conn = rusqlite::Connection::open(db).expect("raw connection");
    conn.busy_timeout(Duration::from_secs(5))
        .expect("busy timeout");
    conn
}

#[test]
fn unknown_bundle_ids_are_not_found_for_every_mutation() {
    let tmp = TempDir::new().unwrap();
    let catalog = Catalog::open(tmp.path().join("catalog.sqlite"), tmp.path().join("b")).unwrap();
    let not_found = |r: Result<(), StorageError>, op: &str| {
        assert!(
            matches!(
                r,
                Err(StorageError::NotFound { entity: NotFoundEntity::Bundle, ref id }) if id == "ghost"
            ),
            "{op}: {r:?}"
        );
    };
    not_found(catalog.trash_bundle("ghost", T0).map(drop), "trash");
    not_found(catalog.restore_bundle("ghost").map(drop), "restore");
    not_found(
        catalog
            .acquire_lease("ghost", LeaseHolderKind::Cli, std::process::id(), T0)
            .map(drop),
        "lease",
    );
    not_found(
        catalog.forget_missing_bundle("ghost", T0).map(drop),
        "forget",
    );
    assert!(
        catalog.list_bundles(None).unwrap().is_empty(),
        "no row was created"
    );
}

#[test]
fn purging_bundles_reject_every_mutation_and_stay_purging() {
    let tmp = TempDir::new().unwrap();
    let managed = tmp.path().join("b");
    let db = tmp.path().join("catalog.sqlite");
    let catalog = Catalog::open(&db, &managed).unwrap();
    register(&catalog, "p", &managed.join("p"), CatalogFormatVersion::V2);
    catalog.trash_bundle("p", T0).unwrap();
    raw(&db)
        .execute(
            "UPDATE bundles SET state = 'purging' WHERE bundle_id = 'p'",
            [],
        )
        .unwrap();
    let before = tree(&managed.join("p"));

    assert!(matches!(
        catalog.trash_bundle("p", T0),
        Err(StorageError::StateTransition(_))
    ));
    assert!(matches!(
        catalog.restore_bundle("p"),
        Err(StorageError::StateTransition(_))
    ));
    assert!(matches!(
        catalog.acquire_lease("p", LeaseHolderKind::IdeViewer, std::process::id(), T0),
        Err(StorageError::InvalidArgument { .. })
    ));
    assert_eq!(state(&catalog, "p"), BundleLifecycleState::Purging);
    assert!(
        catalog.active_leases_for_bundle("p").unwrap().is_empty(),
        "no lease on a Purging bundle"
    );
    assert_eq!(
        tree(&managed.join("p")),
        before,
        "a rejected mutation touches no file"
    );
}

#[test]
fn legacy_ro_bundles_stay_byte_identical_through_every_mutation() {
    let tmp = TempDir::new().unwrap();
    let managed = tmp.path().join("b");
    let catalog = Catalog::open(tmp.path().join("catalog.sqlite"), &managed).unwrap();
    // Inside the managed root on purpose: location alone must not make it deletable.
    let dir = managed.join("legacy");
    register(&catalog, "legacy", &dir, CatalogFormatVersion::LegacyRo);
    let before = tree(&dir);

    catalog.trash_bundle("legacy", T0).unwrap();
    catalog.restore_bundle("legacy").unwrap();
    let lease = catalog
        .acquire_lease("legacy", LeaseHolderKind::Cli, std::process::id(), T0)
        .unwrap();
    assert!(catalog.release_lease(&lease).unwrap());
    let forget = catalog.forget_missing_bundle("legacy", T0).unwrap();
    assert_eq!(forget.skipped_present_bundle_ids, ["legacy"]);
    catalog.trash_bundle("legacy", T0).unwrap();
    let gc = catalog.gc_with_grace("2026-11-23T00:00:00Z", 0).unwrap();
    assert!(gc.purged_bundle_ids.is_empty(), "{gc:?}");
    assert_eq!(gc.skipped_unmanaged_or_legacy_bundle_ids, ["legacy"]);

    assert_eq!(tree(&dir), before, "LegacyRo files never change");
    let row = catalog.bundle("legacy").unwrap().unwrap();
    assert_eq!(row.format_version, CatalogFormatVersion::LegacyRo);
    assert_eq!(row.state, BundleLifecycleState::Trashed);
}

/// One racing client: alternates trash/restore and a lease round trip on `r`.
fn race_worker(catalog: &Catalog, n: usize, progress: &AtomicUsize, applied: &AtomicUsize) {
    for i in 0..100 {
        let trash = (n + i).is_multiple_of(2);
        let result = if trash {
            catalog.trash_bundle("r", T0).map(drop)
        } else {
            catalog.restore_bundle("r").map(drop)
        };
        match result {
            Ok(()) => {
                applied.fetch_add(1, Ordering::SeqCst);
            }
            Err(StorageError::StateTransition(_)) => {}
            Err(e) if busy(&e) => {}
            Err(other) => panic!("unexpected error: {other:?}"),
        }
        match catalog.acquire_lease("r", LeaseHolderKind::Cli, std::process::id(), T0) {
            Ok(lease) => loop {
                match catalog.release_lease(&lease) {
                    Ok(released) => break assert!(released, "own lease"),
                    Err(e) if busy(&e) => thread::yield_now(),
                    Err(other) => panic!("unexpected release error: {other:?}"),
                }
            },
            Err(StorageError::InvalidArgument { .. }) => {}
            Err(e) if busy(&e) => {}
            Err(other) => panic!("unexpected lease error: {other:?}"),
        }
        progress.fetch_add(1, Ordering::SeqCst);
    }
}

/// Two `Catalog` handles and a raw GC-style writer race on one row. Once the row is `Purging`
/// no trash/restore may write over it, every failure is a typed rejection, and the leases taken
/// during the race are all released. A mutation may also be refused with `SQLITE_BUSY` when
/// seven connections contend for the write lock (Windows locks are not fair): that writes
/// nothing, so it is allowed, but the race must still apply real mutations.
#[test]
fn concurrent_mutations_never_overwrite_a_state_they_did_not_read() {
    let tmp = TempDir::new().unwrap();
    let managed = tmp.path().join("b");
    let db = tmp.path().join("catalog.sqlite");
    let first = Arc::new(Catalog::open(&db, &managed).unwrap());
    let second = Arc::new(Catalog::open(&db, &managed).unwrap());
    register(&first, "r", &managed.join("r"), CatalogFormatVersion::V2);
    let before = tree(&managed.join("r"));
    let purged = Arc::new(AtomicBool::new(false));
    let done = Arc::new(AtomicBool::new(false));
    let progress = Arc::new(AtomicUsize::new(0));
    let applied = Arc::new(AtomicUsize::new(0));

    let workers: Vec<_> = (0..6)
        .map(|n| {
            let catalog = Arc::clone(if n % 2 == 0 { &first } else { &second });
            let progress = Arc::clone(&progress);
            let applied = Arc::clone(&applied);
            thread::spawn(move || race_worker(&catalog, n, &progress, &applied))
        })
        .collect();
    let gc = {
        let purged = Arc::clone(&purged);
        let done = Arc::clone(&done);
        let progress = Arc::clone(&progress);
        thread::spawn(move || {
            let conn = raw(&db);
            let mut seen = usize::MAX;
            loop {
                let now = progress.load(Ordering::SeqCst);
                if now == seen && !done.load(Ordering::SeqCst) {
                    thread::yield_now();
                    continue;
                }
                seen = now;
                let marked = match conn.execute(
                    "UPDATE bundles SET state = 'purging' WHERE bundle_id = 'r' AND state = 'trashed'",
                    [],
                ) {
                    Ok(marked) => marked,
                    Err(e) if is_busy(&e) => {
                        seen = usize::MAX;
                        continue;
                    }
                    Err(other) => panic!("gc writer: {other:?}"),
                };
                if marked == 1 {
                    purged.store(true, Ordering::SeqCst);
                    return;
                }
            }
        })
    };
    for worker in workers {
        worker.join().expect("worker");
    }
    if !purged.load(Ordering::SeqCst) {
        first.trash_bundle("r", T0).ok();
    }
    done.store(true, Ordering::SeqCst);
    gc.join().expect("gc writer");
    assert!(
        applied.load(Ordering::SeqCst) > 0,
        "the race applied real mutations"
    );

    assert_eq!(state(&first, "r"), BundleLifecycleState::Purging);
    assert_eq!(state(&second, "r"), BundleLifecycleState::Purging);
    assert!(matches!(
        second.restore_bundle("r"),
        Err(StorageError::StateTransition(_))
    ));
    assert!(
        first.active_leases_for_bundle("r").unwrap().is_empty(),
        "every lease taken in the race was released"
    );
    assert_eq!(first.list_bundles(None).unwrap().len(), 1);
    assert_eq!(
        tree(&managed.join("r")),
        before,
        "catalog mutations never touch files"
    );
}

//! S2 shared-trace replay on the real storage layer: `RingStore` eviction and pin journals,
//! the SQLite `Catalog` (save jobs, bundles, leases, GC, startup recovery), `AtomicStagingDir`
//! and the `data_dir` `SingleInstanceLock`, all on a temporary directory.
//!
//! The harness only composes public storage calls in the order `arbd` uses them; it keeps no
//! state machine of its own. Phase 1 writes the materialization params that a real
//! `CapturePipeline::phase1_pin` produced and then pins, as `pin_window` does. A daemon crash
//! drops every handle without running destructors that would clean up (a staging directory is
//! leaked as on process death) and reopens through `arbd::capture::recover_saves_on_startup`,
//! the function `DaemonServer::start` runs. A parent-directory `fsync` failure after the rename
//! goes through `StorageError::committed_bundle_path_on_parent_sync_error`, which decides that
//! the bundle is already published (arbd's warning path is covered by `e2e_scenarios`).
//!
//! Projection limits (the traces avoid these model transitions): a host reboot (the production
//! restore also purges unpinned chunks of the earlier boot), discarding a job that is already
//! materializing, crashing after registration (arbd completes it on the next retry, the model
//! in one step), and disk-full failures of the stage or rename steps.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use arb_adb::mock::CaptureEvent;
use arb_adb::wire::HeartbeatPayload;
use arb_core::selection::SelectionPolicy;
use arb_storage::StorageError;
use arbd::capture::{CapturePipeline, SharedDiskSpaceProvider, recover_saves_on_startup};

use arb_core::state::{BundleLifecycleState, RingBudgetPolicy, SaveJobState};
use arb_os::OsError;
use arb_os::fs::{AtomicStagingDir, DiskSpaceInfo, SingleInstanceLock};
use arb_storage::catalog::{
    Catalog, CatalogFormatVersion, GcMode, LeaseHolderKind, NewBundleEntry,
};
use arb_storage::ring::{
    CaptureChunkInfo, DiskSpaceProvider, PinJournal, RingChunkKind, RingStore,
};
use serde::{Deserialize, Serialize};

use super::replay_common::{self, Production, Trace};
use super::{BState, Disk, JobPhase, S2Action, S2Model, S2Mutation, S2State};

const FILE: &str = "storage-s2-traces.json";
const CHUNK: usize = 512;
const FLOOR: u64 = 1 << 20;
const GRACE_SECS: u64 = 86_400;
const STAGING_OWNER: &str = ".arb-staging-owner";

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Obs {
    writers: usize,
    /// Oldest first: `[boot, pinned]`.
    chunks: Vec<(u8, bool)>,
    job: Option<String>,
    staging: bool,
    bundle: Option<String>,
    leases: u8,
    legacy_kept: bool,
    foreign_staging_kept: bool,
}

fn project(s: &S2State) -> Obs {
    Obs {
        writers: s.writers.iter().filter(|w| **w).count(),
        chunks: s
            .chunks
            .iter()
            .flatten()
            .map(|c| (c.boot, c.pinned))
            .collect(),
        job: s.job.map(|j| {
            match j.phase {
                JobPhase::Pinned => "provisional",
                JobPhase::Committed
                | JobPhase::Staged
                | JobPhase::Renamed
                | JobPhase::Registered => "active",
                JobPhase::FailedRetryable => "failed_retryable",
                JobPhase::Completed => "completed",
                JobPhase::Discarded => "discarded",
            }
            .to_owned()
        }),
        staging: s.job.is_some_and(|j| j.staging.is_some()),
        bundle: s.bundle.map(|b| {
            match b.state {
                BState::Active => "active",
                BState::Trashed => "trashed",
                BState::Purged => "purged",
            }
            .to_owned()
        }),
        leases: s.bundle.map_or(0, |b| b.leases),
        legacy_kept: s.legacy.state != BState::Purged,
        foreign_staging_kept: s.foreign_staging.is_some(),
    }
}

#[derive(Clone, Debug)]
struct FakeDisk(Arc<AtomicU64>);

impl DiskSpaceProvider for FakeDisk {
    fn disk_space(&self, _path: &Path) -> Result<DiskSpaceInfo, OsError> {
        Ok(DiskSpaceInfo {
            available_bytes: self.0.load(Ordering::SeqCst),
            total_bytes: 1 << 41,
        })
    }
}

/// A production deviation the replay must detect (fail-first counterexamples).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Drift {
    None,
    /// Releases the pin journal as soon as the catalog row is committed.
    UnpinOnCommit,
    /// Purges with the decision of the earlier GC preview instead of re-checking.
    PurgeFromStaleMark,
    /// Reopens the storage without `recover_saves_on_startup`.
    SkipStartupRecovery,
    /// Runs catalog recovery without admitting provisional pin journals first.
    SkipProvisionalRecovery,
}

struct Job {
    id: String,
    final_dir: PathBuf,
    managed: bool,
    staging: Option<AtomicStagingDir>,
    registered: bool,
    lease: Option<String>,
}

pub(crate) struct Prod {
    _tmp: tempfile::TempDir,
    data: PathBuf,
    external: PathBuf,
    disk: Arc<AtomicU64>,
    locks: [Option<SingleInstanceLock>; 2],
    ring: RingStore<FakeDisk>,
    catalog: Catalog,
    clock: u8,
    seq: u32,
    jobs: u32,
    job: Option<Job>,
    marked: bool,
    legacy: PathBuf,
    foreign: PathBuf,
    drift: Drift,
}

fn policy() -> RingBudgetPolicy {
    RingBudgetPolicy {
        max_ring_bytes: 2 * CHUNK as u64,
        max_ring_duration_ns: i64::MAX as u64,
        min_free_disk_bytes: FLOOR,
    }
}

fn info(cont: i64) -> CaptureChunkInfo {
    CaptureChunkInfo {
        device_boot_id: Some("boot-0".into()),
        host_boot_ns: 1,
        host_live: true,
        device_serial: "emulator-5554".into(),
        ingest_range: (cont, cont + 1),
        has_video: true,
        has_keyframe: true,
        has_video_config: true,
        has_audio: false,
        has_audio_config: false,
        has_screen_transition: false,
        has_anchor: false,
        heartbeat: None,
        video_size: (16, 16),
        video_config: None,
        audio_config: None,
    }
}

fn manifest(dir: &Path, id: &str, created: &str) -> Result<(), String> {
    let manifest = serde_json::json!({
        "schema_version": 2, "bundle_id": id, "created_at_utc": created,
        "provenance": {"kind": "original"},
        "device": {"serial": "mock", "model": "mock", "api_level": 33, "is_emulator": true},
        "requested_window": {"kind": "real_elapsed_sec", "duration_sec": 1, "trigger_pc_wall_utc": created},
        "epochs": [], "streams": {}, "unanchored_summary": {"included_count": 0, "truncated_count": 0},
        "files": [{"path": "video.mp4", "bytes": 0, "sha256": "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"}]
    });
    fs::write(dir.join("video.mp4"), []).map_err(|e| e.to_string())?;
    fs::write(dir.join("manifest.json"), manifest.to_string()).map_err(|e| e.to_string())
}

/// Phase-1 params exactly as production writes them: a real `CapturePipeline` pins a window and
/// its process "dies" (the `PendingSave` is leaked) before the SQL commit. Returns the file's
/// directory relative to `data_dir` and its bytes; startup recovery keys it by job id.
fn provisional_params() -> &'static (PathBuf, Vec<u8>) {
    static PARAMS: OnceLock<(PathBuf, Vec<u8>)> = OnceLock::new();
    PARAMS.get_or_init(|| {
        let tmp = tempfile::tempdir().expect("tempdir");
        let disk = FakeDisk(Arc::new(AtomicU64::new(1 << 40)));
        let mut cap = CapturePipeline::open(
            tmp.path(),
            RingBudgetPolicy::default(),
            SharedDiskSpaceProvider::new(Arc::new(disk)),
        )
        .expect("capture pipeline");
        cap.begin_session("emulator-5554");
        for t in [100_000_000_000, 101_000_000_000] {
            cap.ingest_event(CaptureEvent::Heartbeat {
                pc_cont_ns: t,
                boot_id: "boot-0".into(),
                payload: HeartbeatPayload {
                    boottime_ns: t,
                    monotonic_ns: t,
                    realtime_ns: t,
                    streams: vec![],
                },
            })
            .expect("heartbeat");
        }
        let pending = cap
            .phase1_pin(10, &tmp.path().join("bundles"), SelectionPolicy::default())
            .expect("phase 1 pin");
        let id = pending.job_id().to_owned();
        std::mem::forget(pending);
        let name = format!("{id}.params.json");
        let file = walk(tmp.path())
            .into_iter()
            .find(|p| p.file_name().is_some_and(|n| n == name.as_str()))
            .expect("Phase 1 wrote the params before pinning");
        let dir = file
            .parent()
            .and_then(|d| d.strip_prefix(tmp.path()).ok())
            .expect("params under data_dir")
            .to_path_buf();
        (dir, fs::read(&file).expect("params"))
    })
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for entry in fs::read_dir(dir).expect("read_dir").flatten() {
        let path = entry.path();
        if path.is_dir() {
            out.extend(walk(&path));
        } else {
            out.push(path);
        }
    }
    out
}

fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

impl Prod {
    pub(crate) fn new(drift: Drift) -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let data = tmp.path().join("data");
        let external = tmp.path().join("external");
        fs::create_dir_all(&external).expect("external destination");
        let disk = Arc::new(AtomicU64::new(1 << 40));
        let (ring, catalog) = Self::open(&data, &disk).expect("open storage");
        // The legacy schema 3/4 row: trashed long ago, lease-free, inside the managed root.
        let legacy = catalog.managed_bundles_root().join("legacy-schema4");
        fs::create_dir_all(&legacy).expect("legacy dir");
        fs::write(legacy.join("replay.json"), b"{}").expect("legacy payload");
        catalog
            .register_bundle(&NewBundleEntry {
                bundle_id: "legacy-schema4".into(),
                path: legacy.clone(),
                format_version: CatalogFormatVersion::LegacyRo,
                parent_bundle_id: None,
                created_at_utc: "2025-01-01T00:00:00Z".into(),
            })
            .expect("register legacy");
        catalog
            .trash_bundle("legacy-schema4", "2025-01-01T00:00:00Z")
            .expect("trash legacy");
        // A `.staging-*` directory without the ARB ownership marker.
        let foreign = catalog.managed_bundles_root().join(".staging-foreign");
        fs::create_dir_all(&foreign).expect("foreign staging");
        fs::write(foreign.join("notes.txt"), b"not ours").expect("foreign payload");
        Self {
            _tmp: tmp,
            data,
            external,
            disk,
            locks: [None, None],
            ring,
            catalog,
            clock: 0,
            seq: 0,
            jobs: 0,
            job: None,
            marked: false,
            legacy,
            foreign,
            drift,
        }
    }

    fn open(data: &Path, disk: &Arc<AtomicU64>) -> Result<(RingStore<FakeDisk>, Catalog), String> {
        let catalog =
            Catalog::open(data.join("catalog.sqlite"), data.join("bundles")).map_err(err)?;
        let ring = RingStore::open_with_disk_provider(data, policy(), FakeDisk(Arc::clone(disk)))
            .map_err(err)?;
        Ok((ring, catalog))
    }

    fn now(&self) -> String {
        format!("2026-01-{:02}T00:00:00Z", 1 + self.clock)
    }

    fn job(&mut self) -> Result<&mut Job, String> {
        self.job.as_mut().ok_or_else(|| "no job".to_owned())
    }

    fn bundle_id(job: &Job) -> String {
        format!("bundle-{}", job.id)
    }

    fn gc(&mut self, grace: u64, mode: GcMode) -> Result<arb_storage::catalog::GcReport, String> {
        let now = self.now();
        self.catalog
            .collect_garbage(&now, grace, &now, mode)
            .map_err(err)
    }

    fn stage(&mut self) -> Result<(), String> {
        let now = self.now();
        let job = self.job.as_ref().ok_or("no job")?;
        let id = job.id.clone();
        let final_dir = job.final_dir.clone();
        let managed = job.managed;
        if self
            .catalog
            .save_job(&id)
            .map_err(err)?
            .is_some_and(|j| j.job.state == SaveJobState::Pinned)
        {
            self.catalog.mark_draining(&id, &now).map_err(err)?;
            self.catalog.mark_materializing(&id, &now).map_err(err)?;
        }
        if !managed {
            self.catalog.track_staging(&id, &final_dir).map_err(err)?;
        }
        arb_storage::bundle_io::remove_stale_staging_sibling(&final_dir, &id).map_err(err)?;
        let staging = AtomicStagingDir::create(&final_dir, &id).map_err(err)?;
        staging
            .write_file_synced(STAGING_OWNER, id.as_bytes())
            .map_err(err)?;
        self.job()?.staging = Some(staging);
        Ok(())
    }

    fn rename(&mut self, parent_sync_ok: bool) -> Result<(), String> {
        let now = self.now();
        let job = self.job()?;
        let staging = job.staging.take().ok_or("not staged")?;
        let bundle = Self::bundle_id(job);
        manifest(staging.staging_path(), &bundle, &now)?;
        fs::remove_file(staging.staging_path().join(STAGING_OWNER)).map_err(err)?;
        let published = staging.commit().map_err(err)?;
        if !parent_sync_ok {
            // The rename is durable and only the parent `fsync` failed: storage must classify
            // the error as an already-published bundle, which is then registered as usual.
            let failure = StorageError::Os(OsError::CommittedParentSyncFailed {
                path: published.clone(),
                source: std::io::Error::other("parent directory fsync failure"),
            });
            let kept = failure
                .committed_bundle_path_on_parent_sync_error()
                .ok_or_else(|| format!("not classified as published: {failure}"))?;
            if kept != published || !kept.join("manifest.json").exists() {
                return Err(format!("published bundle not kept at {}", kept.display()));
            }
        }
        Ok(())
    }

    fn crash(&mut self) -> Result<(), String> {
        // Process death: no destructor runs, so a staging directory stays on disk.
        if let Some(staging) = self.job.as_mut().and_then(|j| j.staging.take()) {
            std::mem::forget(staging);
        }
        self.locks = [None, None];
        self.marked = false;
        let (ring, catalog) = Self::open(&self.data, &self.disk)?;
        // `DaemonServer::start` order: provisional admission, catalog recovery and pin
        // reconciliation, then the ring.
        drop(std::mem::replace(&mut self.ring, ring));
        self.catalog = catalog;
        match self.drift {
            Drift::SkipStartupRecovery => {}
            Drift::SkipProvisionalRecovery => {
                let journal = PinJournal::open(&self.data).map_err(err)?;
                self.catalog
                    .recover_on_startup_with_pins(&self.now(), &journal)
                    .map_err(err)?;
            }
            _ => {
                let journal = PinJournal::open(&self.data).map_err(err)?;
                recover_saves_on_startup(&self.data, &self.catalog, &journal, &self.now())
                    .map_err(err)?;
            }
        }
        // A job that startup recovery did not admit died with the process.
        if let Some(job) = &self.job
            && self.catalog.save_job(&job.id).map_err(err)?.is_none()
        {
            self.job = None;
        }
        self.ring = RingStore::open_with_disk_provider(
            &self.data,
            policy(),
            FakeDisk(Arc::clone(&self.disk)),
        )
        .map_err(err)?;
        Ok(())
    }
}

impl Production<S2Action, Obs> for Prod {
    fn apply(&mut self, action: &S2Action) -> Result<(), String> {
        let now = self.now();
        match *action {
            S2Action::AcquireDataLock(p) => {
                let lock = SingleInstanceLock::try_acquire(self.data.join(".arbd-data.lock"))
                    .map_err(err)?;
                self.locks[p] = Some(lock);
            }
            S2Action::WriteChunk => {
                self.seq += 1;
                let created = i64::from(self.seq) * 1_000_000_000;
                self.ring
                    .write_capture_chunk(
                        format!("chunk-{}", self.seq),
                        RingChunkKind::Video,
                        created,
                        1_000_000_000,
                        &[0x5a; CHUNK],
                        Some(info(created)),
                    )
                    .map_err(err)?;
            }
            S2Action::DiskLevelChange(d) => {
                let free = if d == Disk::Ok { 1 << 40 } else { 0 };
                self.disk.store(free, Ordering::SeqCst);
            }
            S2Action::Phase1PinAndParams { usable } => {
                if !usable {
                    return Err("preflight rejected".into());
                }
                self.jobs += 1;
                let id = format!("job-{}", self.jobs);
                let final_dir = self
                    .catalog
                    .managed_bundles_root()
                    .join(format!("bundle-{id}"));
                let chunks: Vec<String> =
                    self.ring.chunks().into_iter().map(|c| c.chunk_id).collect();
                if !chunks.is_empty() {
                    // `pin_window`: the params are durable before the first pin.
                    let (dir, bytes) = provisional_params();
                    let dir = self.data.join(dir);
                    fs::create_dir_all(&dir).map_err(err)?;
                    fs::write(dir.join(format!("{id}.params.json")), bytes).map_err(err)?;
                    self.ring
                        .pin_chunks(&id, &final_dir, chunks, &now)
                        .map_err(err)?;
                }
                self.job = Some(Job {
                    id,
                    final_dir,
                    managed: true,
                    staging: None,
                    registered: false,
                    lease: None,
                });
                self.marked = false;
            }
            S2Action::Phase1SqlCommit => {
                let job = self.job.as_ref().ok_or("no job")?;
                let pinned = self
                    .ring
                    .pin_journal()
                    .load(&job.id)
                    .map_or_else(|_| Vec::new(), |r| r.pinned_chunk_ids);
                self.catalog
                    .create_pinned_job(&job.id, &job.final_dir, &pinned, &now)
                    .map_err(err)?;
                if self.drift == Drift::UnpinOnCommit {
                    self.ring.unpin_job(&job.id).map_err(err)?;
                }
            }
            S2Action::Phase2StageWrite => self.stage()?,
            S2Action::Phase2AtomicRename { parent_sync_ok } => self.rename(parent_sync_ok)?,
            S2Action::Phase2CatalogRegister => {
                let job = self.job.as_ref().ok_or("no job")?;
                self.catalog
                    .register_bundle(&NewBundleEntry {
                        bundle_id: Self::bundle_id(job),
                        path: job.final_dir.clone(),
                        format_version: CatalogFormatVersion::V2,
                        parent_bundle_id: None,
                        created_at_utc: now,
                    })
                    .map_err(err)?;
                self.job()?.registered = true;
            }
            S2Action::Phase2CompleteJob => {
                let job = self.job.as_ref().ok_or("no job")?;
                self.catalog.complete_job(&job.id, &now).map_err(err)?;
                self.ring.unpin_job(&job.id).map_err(err)?;
            }
            S2Action::Retry => {
                let id = self.job()?.id.clone();
                self.catalog.retry_job(&id, &now).map_err(err)?;
            }
            S2Action::Retarget | S2Action::Rescue => {
                let rescue = matches!(action, S2Action::Rescue);
                let (id, final_dir, managed) = {
                    let job = self.job()?;
                    (job.id.clone(), job.final_dir.clone(), job.managed)
                };
                if rescue && !self.catalog.claim_rescue(&id, &now).map_err(err)? {
                    return Err("rescue already claimed".into());
                }
                let to_managed = rescue || !managed;
                let root = if to_managed {
                    self.catalog.managed_bundles_root().to_path_buf()
                } else {
                    self.external.clone()
                };
                let name = final_dir.file_name().ok_or("destination name")?;
                let target = root.join(name);
                self.catalog.retarget_job(&id, &target, &now).map_err(err)?;
                let job = self.job()?;
                job.final_dir = target;
                job.managed = to_managed;
            }
            S2Action::Discard => {
                let job = self.job.as_ref().ok_or("no job")?;
                self.catalog.discard_job(&job.id, &now).map_err(err)?;
                self.ring.unpin_job(&job.id).map_err(err)?;
                self.job()?.staging = None;
            }
            S2Action::TrashBundle => {
                let id = Self::bundle_id(self.job.as_ref().ok_or("no job")?);
                self.catalog.trash_bundle(&id, &now).map_err(err)?;
            }
            S2Action::RestoreBundle => {
                let id = Self::bundle_id(self.job.as_ref().ok_or("no job")?);
                self.catalog.restore_bundle(&id).map_err(err)?;
            }
            S2Action::AcquireLease => {
                let id = Self::bundle_id(self.job.as_ref().ok_or("no job")?);
                let lease = self
                    .catalog
                    .acquire_lease(&id, LeaseHolderKind::IdeViewer, std::process::id(), &now)
                    .map_err(err)?;
                self.job()?.lease = Some(lease);
            }
            S2Action::ReleaseLease => {
                let lease = self.job()?.lease.take().ok_or("no lease")?;
                if !self.catalog.release_lease(&lease).map_err(err)? {
                    return Err("lease already gone".into());
                }
            }
            S2Action::GcMark => {
                let id = Self::bundle_id(self.job.as_ref().ok_or("no job")?);
                let report = self.gc(GRACE_SECS, GcMode::Preview)?;
                let candidates = report
                    .preview
                    .map_or_else(Vec::new, |p| p.candidate_bundle_ids);
                if !candidates.contains(&id) {
                    return Err(format!("GC preview does not list {id}: {candidates:?}"));
                }
                self.marked = true;
            }
            S2Action::GcPurge => {
                if !std::mem::take(&mut self.marked) {
                    return Err("no GC mark".into());
                }
                if self.drift == Drift::PurgeFromStaleMark {
                    let job = self.job.as_ref().ok_or("no job")?;
                    let _ = fs::remove_dir_all(&job.final_dir);
                }
                self.gc(GRACE_SECS, GcMode::Execute)?;
            }
            S2Action::EmptyTrashImmediate => {
                let report = self.gc(0, GcMode::Execute)?;
                if report.purged_bundle_ids.is_empty() {
                    return Err("nothing to empty".into());
                }
            }
            S2Action::AdvanceClock => {
                self.clock += 1;
                // A live viewer keeps heartbeating its lease while time passes.
                let now = self.now();
                if let Some(lease) = self.job.as_ref().and_then(|j| j.lease.clone()) {
                    self.catalog.renew_lease(&lease, &now).map_err(err)?;
                }
            }
            S2Action::DaemonCrashAndRecover | S2Action::BinaryUpgrade => self.crash()?,
            S2Action::HostReboot => {
                return Err("host reboot is outside the replay projection".into());
            }
        }
        Ok(())
    }

    fn observe(&mut self) -> Result<Obs, String> {
        let pinned: BTreeSet<String> = self.ring.pinned_chunk_ids().map_err(err)?;
        let chunks = self
            .ring
            .chunks()
            .into_iter()
            .map(|c| (0, pinned.contains(&c.chunk_id)))
            .collect();
        let (job, staging, bundle, leases) = match &self.job {
            None => (None, false, None, 0),
            Some(job) => {
                let state = match self.catalog.save_job(&job.id).map_err(err)? {
                    Some(row) => Some(match row.job.state {
                        SaveJobState::Pinned
                        | SaveJobState::Draining
                        | SaveJobState::Materializing => "active",
                        SaveJobState::FailedRetryable => "failed_retryable",
                        SaveJobState::Completed => "completed",
                        SaveJobState::Discarded => "discarded",
                        other => return Err(format!("unknown job state {other:?}")),
                    }),
                    // Admitted in memory (`PendingSave`), not yet committed to the catalog.
                    None => Some("provisional"),
                };
                let staging_dir = job
                    .final_dir
                    .parent()
                    .ok_or("destination parent")?
                    .join(format!(".staging-{}", job.id));
                let id = Self::bundle_id(job);
                let row = self.catalog.bundle(&id).map_err(err)?;
                let files = job.final_dir.join("manifest.json").exists();
                let bundle = match &row {
                    Some(_) if !files => Some("missing"),
                    Some(b) => Some(match b.state {
                        BundleLifecycleState::Active => "active",
                        BundleLifecycleState::Trashed => "trashed",
                        BundleLifecycleState::Purging => "purging",
                        other => return Err(format!("unknown bundle state {other:?}")),
                    }),
                    None if job.registered && !job.final_dir.exists() => Some("purged"),
                    None if job.registered => Some("forgotten"),
                    None => None,
                };
                let leases = if row.is_some() {
                    u8::try_from(
                        self.catalog
                            .active_leases_for_bundle(&id)
                            .map_err(err)?
                            .len(),
                    )
                    .map_err(err)?
                } else {
                    0
                };
                (
                    state.map(str::to_owned),
                    staging_dir.exists(),
                    bundle.map(str::to_owned),
                    leases,
                )
            }
        };
        let legacy_row = self.catalog.bundle("legacy-schema4").map_err(err)?;
        Ok(Obs {
            writers: self.locks.iter().flatten().count(),
            chunks,
            job,
            staging,
            bundle,
            leases,
            legacy_kept: self.legacy.join("replay.json").exists()
                && legacy_row.is_some_and(|b| b.state == BundleLifecycleState::Trashed),
            foreign_staging_kept: self.foreign.join("notes.txt").exists(),
        })
    }

    fn probes(&self) -> Vec<S2Action> {
        vec![
            S2Action::WriteChunk,
            S2Action::AcquireDataLock(0),
            S2Action::AcquireDataLock(1),
        ]
    }

    fn refuses(&mut self, action: &S2Action) -> Result<bool, String> {
        match action {
            // The model gates every writer operation on holding the lock; the storage API
            // itself is not lock-aware, so only lock contention and ring pressure are probed.
            S2Action::WriteChunk if self.locks.iter().all(Option::is_none) => Ok(true),
            S2Action::AcquireDataLock(_) => {
                Ok(SingleInstanceLock::try_acquire(self.data.join(".arbd-data.lock")).is_err())
            }
            _ => Ok(self.apply(action).is_err()),
        }
    }
}

fn traces() -> Vec<Trace<S2Action, Obs>> {
    replay_common::check_model(FILE, &S2Model::default(), project)
}

#[test]
fn s2_traces_are_model_executions() {
    let traces = traces();
    let steps: usize = traces.iter().map(|t| t.steps.len()).sum();
    println!("S2 traces: {} traces, {steps} steps", traces.len());
}

#[test]
fn s2_traces_replay_on_real_storage() {
    let traces = traces();
    let steps = replay_common::replay(&S2Model::default(), &traces, |_| Prod::new(Drift::None))
        .unwrap_or_else(|e| panic!("{e}"));
    println!(
        "S2 replay: {} traces, {steps} steps on RingStore + Catalog",
        traces.len()
    );
}

#[test]
fn s2_mutations_are_caught() {
    let all_traces = traces();
    for (mutation, property, drift) in [
        (
            S2Mutation::EvictPinned,
            "S2 non-terminal job pins never evicted",
            Drift::UnpinOnCommit,
        ),
        (
            S2Mutation::PurgeWithoutRecheck,
            "S2 purge only after grace, no leases, no jobs",
            Drift::PurgeFromStaleMark,
        ),
        (
            S2Mutation::RecoveryKeepsStaging,
            "S2 no ARB staging after crash recovery",
            Drift::SkipStartupRecovery,
        ),
    ] {
        let path = replay_common::counterexample(S2Model { mutation }, property);
        println!("{mutation:?}: {path:?}");
        let target: &[Trace<S2Action, Obs>] = if drift == Drift::SkipStartupRecovery {
            let idx = all_traces
                .iter()
                .position(|t| t.name == "crash-while-staged-recovers-retryable-and-retries")
                .expect("staged crash trace");
            &all_traces[idx..=idx]
        } else {
            &all_traces
        };
        let failure = replay_common::assert_drift_rejected(
            &S2Model::default(),
            target,
            |_| Prod::new(Drift::None),
            |_| Prod::new(drift),
        );
        if drift == Drift::SkipStartupRecovery {
            assert!(
                failure.contains("staging: true"),
                "SkipStartupRecovery must catch leaked ARB staging, got: {failure}"
            );
        }
        println!("{drift:?}: {failure}");
    }
    let provisional = replay_common::assert_drift_rejected(
        &S2Model::default(),
        &all_traces,
        |_| Prod::new(Drift::None),
        |_| Prod::new(Drift::SkipProvisionalRecovery),
    );
    assert!(
        provisional.contains("crash-before-commit-keeps-the-provisional-save-retryable")
            && provisional.contains("job: None"),
        "SkipProvisionalRecovery must catch lost provisional save, got: {provisional}"
    );
    println!("SkipProvisionalRecovery: {provisional}");
}

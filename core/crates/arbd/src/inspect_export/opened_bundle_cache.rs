//! Bounded read cache for committed (WORM) v2 bundles used by paged log queries.
//!
//! A published v2 bundle never changes, yet a long timeline is read page by page. Without a cache
//! every `timeline.query_logs` / `bundle.query_logs` page re-reads and validates
//! `manifest.json`, re-opens `timeline.sqlite` and re-probes its `logs` columns, reloads every
//! `frames` row and re-runs the unfiltered `COUNT(*)` queries. [`OpenedBundle`] keeps those four
//! fixed costs once per bundle while answering with exactly the same rows as a fresh
//! [`arb_storage::bundle_io::V2BundleReader`].
//!
//! Validity is the same idea as the PID resolver cache: the canonical bundle directory plus the
//! size and modification time of `manifest.json` and `timeline.sqlite`. Any change, removal or
//! replacement drops the entry and the next request re-reads from disk. Legacy schema 3/4
//! bundles are read-only snapshots with their own in-memory reader and bypass this cache.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use arb_core::analytics::{CrashMarker, ScreenSpan};
use arb_core::bundle::{FrameRecord, LogRecord, RecordBucket, TapRecord};
use arb_core::time::DiscontinuityEvent;
use arb_storage::StorageError;
use arb_storage::bundle_io::{
    BundleManifestSummary, BundleReader, ClockAnchorRecord, LogStatistics,
    PersistentV2BundleReader, TimeRange, open_bundle,
};

/// Maximum number of committed bundles kept open at once.
pub const MAX_OPENED_BUNDLES: usize = 8;

/// An entry unused for this long releases its SQLite handle on the next cache access, so an idle
/// bundle does not keep its files open (a directory with an open file cannot be renamed or
/// removed on Windows).
const IDLE_RELEASE: Duration = Duration::from_secs(120);

const MANIFEST_FILE: &str = "manifest.json";
const TIMELINE_FILE: &str = "timeline.sqlite";

static HITS: AtomicU64 = AtomicU64::new(0);
static LOADS: AtomicU64 = AtomicU64::new(0);
static FRAME_LOADS: AtomicU64 = AtomicU64::new(0);
static COUNT_QUERIES: AtomicU64 = AtomicU64::new(0);
static INVALIDATIONS: AtomicU64 = AtomicU64::new(0);

/// Process-wide counters of [`OpenedBundleCache`] activity, for tests and diagnostics.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OpenedBundleCacheStats {
    /// Requests answered from an entry that was still valid.
    pub hits: u64,
    /// Cold loads: manifest read + read-only connection + column probe + frames + counts.
    pub loads: u64,
    /// `frames` table reads. Equals `loads` while every load succeeds.
    pub frame_loads: u64,
    /// Unfiltered `COUNT(*)` queries run while loading (three per load).
    pub count_queries: u64,
    /// Entries dropped because `manifest.json` / `timeline.sqlite` changed or disappeared.
    pub invalidations: u64,
}

/// Snapshot of the process-wide cache counters.
#[must_use]
pub fn opened_bundle_cache_stats() -> OpenedBundleCacheStats {
    OpenedBundleCacheStats {
        hits: HITS.load(Ordering::Relaxed),
        loads: LOADS.load(Ordering::Relaxed),
        frame_loads: FRAME_LOADS.load(Ordering::Relaxed),
        count_queries: COUNT_QUERIES.load(Ordering::Relaxed),
        invalidations: INVALIDATIONS.load(Ordering::Relaxed),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct DiskStamp {
    len: u64,
    mtime: SystemTime,
}

/// Canonical directory and the on-disk identity of the two files a cached entry depends on.
#[derive(Debug, Clone, PartialEq, Eq)]
struct OpenedBundleKey {
    dir: PathBuf,
    manifest: DiskStamp,
    timeline: DiskStamp,
}

fn stamp(path: &Path) -> Option<DiskStamp> {
    let meta = fs::metadata(path).ok()?;
    meta.is_file().then_some(())?;
    Some(DiskStamp {
        len: meta.len(),
        mtime: meta.modified().ok()?,
    })
}

fn key_for(dir: &Path) -> Option<OpenedBundleKey> {
    Some(OpenedBundleKey {
        dir: dir.to_owned(),
        manifest: stamp(&dir.join(MANIFEST_FILE))?,
        timeline: stamp(&dir.join(TIMELINE_FILE))?,
    })
}

/// One committed v2 bundle with its fixed per-bundle read state resolved once.
#[derive(Debug)]
struct OpenedBundle {
    reader: PersistentV2BundleReader,
    display_frames: Arc<[FrameRecord]>,
    main_count: usize,
    unanchored_count: usize,
    total_count: usize,
}

impl OpenedBundle {
    fn load(dir: &Path) -> Result<Self, StorageError> {
        let reader = PersistentV2BundleReader::open(dir)?;
        LOADS.fetch_add(1, Ordering::Relaxed);
        let display_frames = {
            FRAME_LOADS.fetch_add(1, Ordering::Relaxed);
            reader.display_frames()?
        };
        let count = |bucket| {
            COUNT_QUERIES.fetch_add(1, Ordering::Relaxed);
            reader.count_logs(bucket, TimeRange::all())
        };
        let main_count = count(Some(RecordBucket::Main))?;
        let unanchored_count = count(Some(RecordBucket::Unanchored))?;
        let total_count = count(None)?;
        Ok(Self {
            reader,
            display_frames: Arc::from(display_frames),
            main_count,
            unanchored_count,
            total_count,
        })
    }
}

impl BundleReader for OpenedBundle {
    fn timeline_bundle_dir(&self) -> Option<&Path> {
        self.reader.timeline_bundle_dir()
    }

    fn manifest_summary(&self) -> &BundleManifestSummary {
        self.reader.manifest_summary()
    }

    fn frames(&self) -> Result<Vec<FrameRecord>, StorageError> {
        self.reader.frames()
    }

    fn display_frames(&self) -> Result<Vec<FrameRecord>, StorageError> {
        Ok(self.display_frames.to_vec())
    }

    fn display_frames_shared(&self) -> Result<Arc<[FrameRecord]>, StorageError> {
        Ok(Arc::clone(&self.display_frames))
    }

    fn discontinuities(&self) -> Result<Vec<DiscontinuityEvent>, StorageError> {
        self.reader.discontinuities()
    }

    fn log_statistics(&self) -> Result<LogStatistics, StorageError> {
        self.reader.log_statistics()
    }

    fn count_logs(
        &self,
        bucket: Option<RecordBucket>,
        range: TimeRange,
    ) -> Result<usize, StorageError> {
        if range == TimeRange::all() {
            match bucket {
                None => return Ok(self.total_count),
                Some(RecordBucket::Main) => return Ok(self.main_count),
                Some(RecordBucket::Unanchored) => return Ok(self.unanchored_count),
                // `RecordBucket` is non-exhaustive: a future bucket is counted from disk.
                Some(_) => {}
            }
        }
        self.reader.count_logs(bucket, range)
    }

    fn query_logs_after(
        &self,
        bucket: Option<RecordBucket>,
        range: TimeRange,
        after_seq: Option<u64>,
        limit: Option<usize>,
    ) -> Result<Vec<LogRecord>, StorageError> {
        self.reader
            .query_logs_after(bucket, range, after_seq, limit)
    }

    fn query_taps(
        &self,
        bucket: Option<RecordBucket>,
        range: TimeRange,
        limit: Option<usize>,
    ) -> Result<Vec<TapRecord>, StorageError> {
        self.reader.query_taps(bucket, range, limit)
    }

    fn video_path(&self) -> Option<PathBuf> {
        self.reader.video_path()
    }

    fn audio_path(&self) -> Option<PathBuf> {
        self.reader.audio_path()
    }

    fn is_legacy(&self) -> bool {
        false
    }

    fn saved_clock_anchors(&self) -> Result<Vec<ClockAnchorRecord>, StorageError> {
        self.reader.saved_clock_anchors()
    }

    fn crashes(&self) -> Result<Vec<CrashMarker>, StorageError> {
        self.reader.crashes()
    }

    fn screens(&self) -> Result<Vec<ScreenSpan>, StorageError> {
        self.reader.screens()
    }
}

struct Slot {
    key: OpenedBundleKey,
    bundle: Arc<OpenedBundle>,
    last_used: Instant,
}

/// LRU of [`OpenedBundle`]s, least recently used first.
#[derive(Default)]
struct OpenedBundleCache {
    slots: Vec<Slot>,
}

impl OpenedBundleCache {
    fn release_idle(&mut self, now: Instant) {
        self.slots
            .retain(|slot| now.duration_since(slot.last_used) < IDLE_RELEASE);
    }

    /// Returns the entry for `key.dir` when it is still valid; a stale entry is dropped.
    fn get(&mut self, key: &OpenedBundleKey, now: Instant) -> Option<Arc<OpenedBundle>> {
        let pos = self.slots.iter().position(|s| s.key.dir == key.dir)?;
        if self.slots[pos].key != *key {
            drop(self.slots.remove(pos));
            INVALIDATIONS.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let mut slot = self.slots.remove(pos);
        slot.last_used = now;
        let bundle = Arc::clone(&slot.bundle);
        self.slots.push(slot);
        Some(bundle)
    }

    fn insert(&mut self, key: OpenedBundleKey, bundle: Arc<OpenedBundle>, now: Instant) {
        self.slots.retain(|s| s.key.dir != key.dir);
        while self.slots.len() >= MAX_OPENED_BUNDLES {
            drop(self.slots.remove(0));
        }
        self.slots.push(Slot {
            key,
            bundle,
            last_used: now,
        });
    }
}

fn cache() -> MutexGuard<'static, OpenedBundleCache> {
    static CACHE: Mutex<OpenedBundleCache> = Mutex::new(OpenedBundleCache { slots: Vec::new() });
    // A poisoned lock only means another request panicked; the entries are still immutable.
    CACHE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Drops every cached bundle and with it every open `timeline.sqlite` handle. Call before an
/// operation that deletes or renames committed bundle directories.
pub fn release_opened_bundles() {
    cache().slots.clear();
}

/// Opens `bundle_dir` for paged log queries.
///
/// A committed v2 bundle is served from the bounded WORM cache (manifest, read-only connection,
/// column probe, display frames and unfiltered counts resolved once). Legacy schema 3/4 folders
/// and anything that cannot be stamped fall back to [`open_bundle`], so errors and results are
/// exactly those of a fresh reader.
///
/// # Errors
///
/// Returns the same [`StorageError`] as [`open_bundle`].
pub fn open_bundle_cached(bundle_dir: &Path) -> Result<Arc<dyn BundleReader>, StorageError> {
    let uncached = || open_bundle(bundle_dir).map(Arc::<dyn BundleReader>::from);
    let Ok(dir) = fs::canonicalize(bundle_dir) else {
        return uncached();
    };
    let Some(key) = key_for(&dir) else {
        // No `manifest.json` + `timeline.sqlite` pair: legacy folder, or a bundle that is gone.
        let mut guard = cache();
        let before = guard.slots.len();
        guard.slots.retain(|s| s.key.dir != dir);
        if guard.slots.len() != before {
            INVALIDATIONS.fetch_add(1, Ordering::Relaxed);
        }
        drop(guard);
        return uncached();
    };

    let now = Instant::now();
    {
        let mut guard = cache();
        guard.release_idle(now);
        if let Some(hit) = guard.get(&key, now) {
            HITS.fetch_add(1, Ordering::Relaxed);
            return Ok(hit);
        }
    }

    // Load outside the lock so a slow first page never blocks other bundles.
    let loaded = Arc::new(OpenedBundle::load(&dir)?);
    // A change while loading would cache rows that match neither version; serve them once.
    if key_for(&dir).as_ref() == Some(&key) {
        let mut guard = cache();
        if let Some(winner) = guard.get(&key, Instant::now()) {
            return Ok(winner);
        }
        guard.insert(key, Arc::clone(&loaded), Instant::now());
    }
    Ok(loaded)
}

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
//!
//! An open `timeline.sqlite` keeps a directory from being renamed or removed on Windows, so an
//! entry never outlives its usefulness:
//! - [`IdleReaper`] (one thread per daemon, every [`IDLE_REAP_INTERVAL`]) drops entries unused for
//!   [`IDLE_RELEASE`] and entries whose files disappeared, with no request needed;
//! - `bundle.close`, `bundle.trash`, `bundle.forget` and `bundle.gc` release the affected entries
//!   at once ([`release_opened_bundle`], [`release_opened_bundles`]);
//! - [`GcCachePauseGuard`] keeps the cache empty while a garbage collection deletes directories.

use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self, JoinHandle};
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

/// An entry unused for this long is released by [`IdleReaper`] (or by the next cache access,
/// whichever comes first), so an idle bundle does not keep its files open.
pub const IDLE_RELEASE: Duration = Duration::from_secs(30);

/// How often [`IdleReaper`] sweeps the shared cache. An idle entry is therefore released after
/// at most `IDLE_RELEASE + IDLE_REAP_INTERVAL`.
pub const IDLE_REAP_INTERVAL: Duration = Duration::from_secs(10);

const MANIFEST_FILE: &str = "manifest.json";
const TIMELINE_FILE: &str = "timeline.sqlite";

static HITS: AtomicU64 = AtomicU64::new(0);
static LOADS: AtomicU64 = AtomicU64::new(0);
static FRAME_LOADS: AtomicU64 = AtomicU64::new(0);
static COUNT_QUERIES: AtomicU64 = AtomicU64::new(0);
static INVALIDATIONS: AtomicU64 = AtomicU64::new(0);

/// Process-wide counters of `OpenedBundleCache` activity, for tests and diagnostics.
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

    fn query_logs(
        &self,
        bucket: Option<RecordBucket>,
        range: TimeRange,
        limit: Option<usize>,
    ) -> Result<Vec<LogRecord>, StorageError> {
        // Whole-bundle scans use the reader's temporary connection, not the shared one.
        self.reader.query_logs(bucket, range, limit)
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

#[derive(Default)]
struct CacheState {
    /// Least recently used first.
    slots: Vec<Slot>,
    /// Live [`GcCachePauseGuard`]s; while non-zero nothing is inserted.
    gc_pauses: usize,
}

/// Bounded LRU of opened committed bundles with idle release.
///
/// The daemon uses one process-wide instance through [`open_bundle_cached`] and friends; tests
/// build their own with a short idle time and drive it with [`IdleReaper`] or an injected clock.
#[derive(Debug)]
pub struct OpenedBundleCache {
    idle_release: Duration,
    state: Mutex<CacheState>,
}

impl fmt::Debug for CacheState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("CacheState")
            .field("entries", &self.slots.len())
            .field("gc_pauses", &self.gc_pauses)
            .finish()
    }
}

impl OpenedBundleCache {
    /// An empty cache whose entries are idle-released after `idle_release`.
    #[must_use]
    pub const fn new(idle_release: Duration) -> Self {
        Self {
            idle_release,
            state: Mutex::new(CacheState {
                slots: Vec::new(),
                gc_pauses: 0,
            }),
        }
    }

    fn state(&self) -> MutexGuard<'_, CacheState> {
        // A poisoned lock only means another request panicked; the entries are still immutable.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Number of bundles currently held open.
    #[must_use]
    pub fn len(&self) -> usize {
        self.state().slots.len()
    }

    /// `true` when no bundle (and so no `timeline.sqlite` handle) is held open.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Drops every entry that was last used at least `idle_release` before `now`; returns how
    /// many were dropped. `now` is injected so the idle rule is testable without waiting.
    pub fn release_idle(&self, now: Instant) -> usize {
        let mut state = self.state();
        let before = state.slots.len();
        let idle = self.idle_release;
        state
            .slots
            .retain(|slot| now.saturating_duration_since(slot.last_used) < idle);
        before - state.slots.len()
    }

    /// Drops every entry whose directory or one of its two files is gone or changed on disk;
    /// returns how many were dropped. A deleted or renamed bundle must not keep a handle.
    pub fn release_vanished(&self) -> usize {
        // Stat outside the lock: a slow disk must not stall readers of other bundles.
        let snapshot: Vec<OpenedBundleKey> = self
            .state()
            .slots
            .iter()
            .map(|slot| slot.key.clone())
            .collect();
        let changed: Vec<OpenedBundleKey> = snapshot
            .into_iter()
            .filter(|key| key_for(&key.dir).as_ref() != Some(key))
            .collect();
        if changed.is_empty() {
            return 0;
        }
        let mut guard = self.state();
        let before = guard.slots.len();
        guard.slots.retain(|slot| !changed.contains(&slot.key));
        let dropped = before - guard.slots.len();
        INVALIDATIONS.fetch_add(
            u64::try_from(dropped).unwrap_or(u64::MAX),
            Ordering::Relaxed,
        );
        dropped
    }

    /// One reaper sweep: idle entries plus vanished or changed ones.
    pub fn reap(&self, now: Instant) -> usize {
        self.release_idle(now) + self.release_vanished()
    }

    /// Drops every entry and with it every open `timeline.sqlite` handle.
    pub fn release_all(&self) {
        self.state().slots.clear();
    }

    /// Drops the entry for `bundle_dir` (as given or canonical) plus every entry whose files have
    /// vanished, so a bundle that was just deleted or renamed is released even though
    /// `bundle_dir` can no longer be resolved.
    pub fn release_path(&self, bundle_dir: &Path) {
        let canonical = fs::canonicalize(bundle_dir).ok();
        self.state()
            .slots
            .retain(|slot| slot.key.dir != bundle_dir && Some(&slot.key.dir) != canonical.as_ref());
        self.release_vanished();
    }

    /// Empties the cache and keeps it empty until the returned guard is dropped: requests are
    /// answered by uncached reads, so garbage collection can delete and rename directories
    /// without a reader re-opening them in between. Guards nest and may overlap.
    pub fn pause_for_gc(self: &Arc<Self>) -> GcCachePauseGuard {
        let mut state = self.state();
        state.gc_pauses += 1;
        state.slots.clear();
        drop(state);
        GcCachePauseGuard {
            cache: Arc::clone(self),
        }
    }

    fn is_paused(&self) -> bool {
        self.state().gc_pauses > 0
    }

    /// Returns the entry for `key.dir` when it is still valid; a stale entry is dropped.
    fn get(&self, key: &OpenedBundleKey, now: Instant) -> Option<Arc<OpenedBundle>> {
        let mut state = self.state();
        let pos = state.slots.iter().position(|s| s.key.dir == key.dir)?;
        if state.slots[pos].key != *key {
            drop(state.slots.remove(pos));
            INVALIDATIONS.fetch_add(1, Ordering::Relaxed);
            return None;
        }
        let mut slot = state.slots.remove(pos);
        slot.last_used = now;
        let bundle = Arc::clone(&slot.bundle);
        state.slots.push(slot);
        Some(bundle)
    }

    fn insert(&self, key: OpenedBundleKey, bundle: Arc<OpenedBundle>, now: Instant) {
        let mut state = self.state();
        if state.gc_pauses > 0 {
            return;
        }
        state.slots.retain(|s| s.key.dir != key.dir);
        while state.slots.len() >= MAX_OPENED_BUNDLES {
            drop(state.slots.remove(0));
        }
        state.slots.push(Slot {
            key,
            bundle,
            last_used: now,
        });
    }

    /// Opens `bundle_dir` for paged log queries.
    ///
    /// A committed v2 bundle is served from the bounded WORM cache (manifest, read-only
    /// connection, column probe, display frames and unfiltered counts resolved once). Legacy
    /// schema 3/4 folders, anything that cannot be stamped, and every request while a
    /// [`GcCachePauseGuard`] is alive fall back to [`open_bundle`], so errors and results are
    /// exactly those of a fresh reader.
    ///
    /// # Errors
    ///
    /// Returns the same [`StorageError`] as [`open_bundle`].
    pub fn open(&self, bundle_dir: &Path) -> Result<Arc<dyn BundleReader>, StorageError> {
        let uncached = || open_bundle(bundle_dir).map(Arc::<dyn BundleReader>::from);
        if self.is_paused() {
            return uncached();
        }
        let Ok(dir) = fs::canonicalize(bundle_dir) else {
            // Deleted or renamed from outside: release it (and any other vanished entry) now,
            // whatever spelling the caller used.
            self.release_path(bundle_dir);
            return uncached();
        };
        let Some(key) = key_for(&dir) else {
            // No `manifest.json` + `timeline.sqlite` pair: legacy folder, or a bundle that is gone.
            let mut state = self.state();
            let before = state.slots.len();
            state.slots.retain(|s| s.key.dir != dir);
            if state.slots.len() != before {
                INVALIDATIONS.fetch_add(1, Ordering::Relaxed);
            }
            drop(state);
            return uncached();
        };

        let now = Instant::now();
        self.release_idle(now);
        if let Some(hit) = self.get(&key, now) {
            HITS.fetch_add(1, Ordering::Relaxed);
            return Ok(hit);
        }

        // Load outside the lock so a slow first page never blocks other bundles.
        let loaded = Arc::new(OpenedBundle::load(&dir)?);
        // A change while loading would cache rows that match neither version; serve them once.
        if key_for(&dir).as_ref() == Some(&key) {
            if let Some(winner) = self.get(&key, Instant::now()) {
                return Ok(winner);
            }
            self.insert(key, Arc::clone(&loaded), Instant::now());
        }
        Ok(loaded)
    }
}

/// Keeps an [`OpenedBundleCache`] empty while garbage collection deletes bundle directories.
///
/// Created by [`OpenedBundleCache::pause_for_gc`]; dropping the last guard lets the cache fill
/// again.
#[derive(Debug)]
#[must_use = "the cache is only paused while the guard is alive"]
pub struct GcCachePauseGuard {
    cache: Arc<OpenedBundleCache>,
}

impl Drop for GcCachePauseGuard {
    fn drop(&mut self) {
        let mut state = self.cache.state();
        state.gc_pauses = state.gc_pauses.saturating_sub(1);
    }
}

/// Background thread that sweeps an [`OpenedBundleCache`] every `interval` so idle entries and
/// entries of deleted bundles release their file handles without waiting for another request.
///
/// Dropping (or [`IdleReaper::stop`]) wakes the thread at once and joins it: it never outlives
/// its owner.
#[derive(Debug)]
pub struct IdleReaper {
    stop: Arc<(Mutex<bool>, Condvar)>,
    thread: Option<JoinHandle<()>>,
}

impl IdleReaper {
    /// Starts the sweeper thread (`arbd-bundle-cache-reaper`).
    ///
    /// # Errors
    ///
    /// Returns the OS error when the thread cannot be spawned.
    pub fn spawn(cache: Arc<OpenedBundleCache>, interval: Duration) -> std::io::Result<Self> {
        let stop = Arc::new((Mutex::new(false), Condvar::new()));
        let signal = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("arbd-bundle-cache-reaper".to_owned())
            .spawn(move || {
                let (flag, wake) = &*signal;
                loop {
                    let guard = flag.lock().unwrap_or_else(PoisonError::into_inner);
                    let (guard, _) = wake
                        .wait_timeout_while(guard, interval, |stopped| !*stopped)
                        .unwrap_or_else(PoisonError::into_inner);
                    if *guard {
                        return;
                    }
                    drop(guard);
                    cache.reap(Instant::now());
                }
            })?;
        Ok(Self {
            stop,
            thread: Some(thread),
        })
    }

    /// Stops the sweeper and waits for the thread to exit.
    pub fn stop(mut self) {
        self.shutdown();
    }

    fn shutdown(&mut self) {
        let (flag, wake) = &*self.stop;
        *flag.lock().unwrap_or_else(PoisonError::into_inner) = true;
        wake.notify_all();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for IdleReaper {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// The daemon-wide cache.
#[must_use]
pub fn shared_opened_bundle_cache() -> &'static Arc<OpenedBundleCache> {
    static SHARED: OnceLock<Arc<OpenedBundleCache>> = OnceLock::new();
    SHARED.get_or_init(|| Arc::new(OpenedBundleCache::new(IDLE_RELEASE)))
}

/// Starts the sweeper of the daemon-wide cache ([`IDLE_REAP_INTERVAL`]).
///
/// # Errors
///
/// Returns the OS error when the thread cannot be spawned.
pub fn spawn_opened_bundle_reaper() -> std::io::Result<IdleReaper> {
    IdleReaper::spawn(Arc::clone(shared_opened_bundle_cache()), IDLE_REAP_INTERVAL)
}

/// Number of bundles the daemon-wide cache holds open.
#[must_use]
pub fn opened_bundle_cache_len() -> usize {
    shared_opened_bundle_cache().len()
}

/// Drops every cached bundle and with it every open `timeline.sqlite` handle.
pub fn release_opened_bundles() {
    shared_opened_bundle_cache().release_all();
}

/// Drops the cached entry of `bundle_dir` (and any entry whose files vanished). Call when a
/// bundle is closed, trashed or forgotten so its files can be deleted or moved at once.
pub fn release_opened_bundle(bundle_dir: &Path) {
    shared_opened_bundle_cache().release_path(bundle_dir);
}

/// Empties the daemon-wide cache until the guard is dropped. Hold it around
/// `Catalog::collect_garbage`.
pub fn pause_opened_bundle_cache_for_gc() -> GcCachePauseGuard {
    shared_opened_bundle_cache().pause_for_gc()
}

/// Opens `bundle_dir` through the daemon-wide cache; see [`OpenedBundleCache::open`].
///
/// # Errors
///
/// Returns the same [`StorageError`] as [`open_bundle`].
pub fn open_bundle_cached(bundle_dir: &Path) -> Result<Arc<dyn BundleReader>, StorageError> {
    shared_opened_bundle_cache().open(bundle_dir)
}

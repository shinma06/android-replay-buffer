//! Zone 1: Append-only immutable live ring store, Phase-1 pinning, and disk guard.
//!
//! Chunks are written append-only under `<data_dir>/ring/` and become immutable
//! once closed. Before Phase-2 bundle materialization starts, required chunk IDs
//! are durably persisted to `<data_dir>/save_jobs/<job-id>.json` via
//! [`PinJournal`] so ring eviction can never delete them.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, Weak};
use std::time::SystemTime;

use arb_core::state::{RingBudgetPolicy, RingChunkStatus};
use arb_core::time::{DiscontinuityEvent, DiscontinuityKind};
use arb_os::OsError;
use arb_os::fs::{DiskSpaceInfo, fsync_dir, fsync_file, query_disk_space};
use arb_verified::ring::{self, ChunkMeta, OrderedChunks, RingPlan, Totals};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::StorageError;

/// Subdirectory under `data_dir` holding live ring chunk files.
pub const RING_SUBDIR: &str = "ring";

/// Subdirectory under `data_dir` holding Phase-1 durable pin journals.
pub const SAVE_JOBS_SUBDIR: &str = "save_jobs";

/// Injectable provider of host filesystem free-space statistics.
///
/// Production code uses [`OsDiskSpaceProvider`], which delegates to
/// [`arb_os::fs::query_disk_space`]. Tests inject deterministic providers to
/// verify [`StorageError::StoragePressureStop`] without filling a real disk.
pub trait DiskSpaceProvider: fmt::Debug + Send + Sync {
    /// Queries available and total bytes on the filesystem containing `path`.
    ///
    /// # Errors
    ///
    /// Returns [`OsError`] if the underlying filesystem capacity query fails.
    fn disk_space(&self, path: &Path) -> Result<DiskSpaceInfo, OsError>;
}

/// Default [`DiskSpaceProvider`] backed by [`arb_os::fs::query_disk_space`].
#[derive(Debug, Clone, Copy, Default)]
pub struct OsDiskSpaceProvider;

impl DiskSpaceProvider for OsDiskSpaceProvider {
    fn disk_space(&self, path: &Path) -> Result<DiskSpaceInfo, OsError> {
        query_disk_space(path)
    }
}

/// Stream payload category stored inside a Zone-1 ring chunk.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RingChunkKind {
    /// Encoded H.264 / video bitstream chunk.
    Video,
    /// Encoded AAC / audio stream chunk.
    Audio,
    /// Raw or framed logcat stream chunk.
    Logcat,
    /// Raw touch / input event stream chunk.
    Input,
    /// Clock triple, sync probe, and discontinuity metadata chunk.
    ClockMetadata,
}

impl RingChunkKind {
    /// Stable lowercase identifier for this chunk kind.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Logcat => "logcat",
            Self::Input => "input",
            Self::ClockMetadata => "clock_metadata",
        }
    }
}

/// Capture provenance and seek anchors saved atomically with closed chunk metadata.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "independent presence flags for interleaved streams"
)]
pub struct CaptureChunkInfo {
    /// Approximate host boot epoch. Compared with tolerance for clock sampling jitter.
    pub host_boot_ns: i64,
    /// Whether ingest timestamps use the host continuous clock.
    #[serde(default)]
    pub host_live: bool,
    /// Physical device that produced this chunk.
    pub device_serial: String,
    /// Boot announced by Hello, including chunks before the first heartbeat.
    #[serde(default)]
    pub device_boot_id: Option<String>,
    /// First and last ingest stamps, independent of FIFO ordering.
    pub ingest_range: (i64, i64),
    /// The chunk contains video picture data.
    pub has_video: bool,
    /// The chunk contains a random-access picture.
    pub has_keyframe: bool,
    /// The chunk contains video parameter sets.
    pub has_video_config: bool,
    /// The chunk contains encoded audio.
    pub has_audio: bool,
    /// The chunk contains audio decoder configuration.
    pub has_audio_config: bool,
    /// The chunk contains a clock or device anchor.
    pub has_anchor: bool,
    /// Contains an authenticated foreground activity transition.
    #[serde(default)]
    pub has_screen_transition: bool,
    /// Last known Android boot and paired heartbeat (device boottime, host continuous).
    pub heartbeat: Option<(String, i64, i64)>,
    /// Last known video dimensions.
    pub video_size: (u16, u16),
    /// Decoder configuration retained when earlier chunks rotate out.
    pub video_config: Option<Vec<u8>>,
    /// AAC `AudioSpecificConfig` in effect at the end of this chunk.
    pub audio_config: Option<Vec<u8>>,
}
/// Metadata describing a live or closed immutable Zone-1 ring chunk.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RingChunkDescriptor {
    /// Globally unique chunk identifier within the ring directory.
    pub chunk_id: String,
    /// Stream category carried by this chunk.
    pub kind: RingChunkKind,
    /// File name relative to `<data_dir>/ring/`.
    pub file_name: String,
    /// Host `PcContinuousMono` creation timestamp in nanoseconds.
    pub created_cont_ns: i64,
    /// Approximate media/stream duration covered by this chunk in nanoseconds.
    pub duration_ns: u64,
    /// Current or finalized byte length on disk.
    pub bytes: u64,
    /// Write status (`Open` while appending, `Closed` once immutable).
    pub status: RingChunkStatus,
    /// Lowercase 64-hex SHA-256 digest populated once the chunk is closed.
    pub sha256: Option<String>,
    /// Absent for chunks written before capture provenance was recorded.
    #[serde(default)]
    pub capture: Option<CaptureChunkInfo>,
}

impl RingChunkDescriptor {
    #[expect(
        clippy::fn_params_excessive_bools,
        reason = "membership in the locked pin snapshot"
    )]
    fn budget_meta(&self, pinned: bool) -> ChunkMeta {
        ChunkMeta {
            bytes: self.bytes,
            duration_ns: self.duration_ns,
            closed: self.status == RingChunkStatus::Closed,
            pinned,
        }
    }

    fn end_key(&self) -> (i64, String) {
        (
            self.created_cont_ns
                .saturating_add(i64::try_from(self.duration_ns).unwrap_or(i64::MAX)),
            self.chunk_id.clone(),
        )
    }

    /// Reads a closed chunk and verifies its recorded size and digest.
    ///
    /// # Errors
    /// Returns an error when the file cannot be read or does not match its descriptor.
    pub fn read_verified(&self, ring_dir: &Path) -> Result<Vec<u8>, StorageError> {
        let path = ring_dir.join(&self.file_name);
        let bytes = fs::read(&path).map_err(|e| StorageError::io("read_ring_chunk", &path, e))?;
        if Some(self.bytes) != u64::try_from(bytes.len()).ok()
            || self
                .sha256
                .as_ref()
                .is_none_or(|digest| *digest != sha256_bytes(&bytes))
        {
            return Err(StorageError::InvalidBundle {
                path,
                reason: "ring chunk digest mismatch".into(),
            });
        }
        Ok(bytes)
    }
}

/// Durable Phase-1 pin journal record written to `<data_dir>/save_jobs/<job-id>.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PinJournalRecord {
    /// Save job identifier owning these pins.
    pub job_id: String,
    /// Intended final bundle destination path (updatable via retarget).
    pub destination_path: PathBuf,
    /// Ordered ring chunk IDs protected from eviction until completion or discard.
    pub pinned_chunk_ids: Vec<String>,
    /// ISO-8601 UTC timestamp when Phase-1 pinning occurred.
    pub created_at_utc: String,
}

#[derive(Debug, Default)]
struct PinJournalCache {
    pinned: BTreeSet<String>,
    files: Vec<(PathBuf, arb_os::fs::FileStamp)>,
    generation: u64,
    dir_mtime: Option<SystemTime>,
    disk_reloads: u64,
}

impl PinJournalCache {
    fn snapshot(&self, known_generation: u64) -> Option<(u64, BTreeSet<String>)> {
        (self.generation != known_generation).then(|| (self.generation, self.pinned.clone()))
    }
}

fn read_dir_mtime(dir: &Path) -> Option<SystemTime> {
    fs::metadata(dir).ok().and_then(|meta| meta.modified().ok())
}

fn shared_pin_cache(jobs_dir: &Path) -> Arc<Mutex<PinJournalCache>> {
    static REGISTRY: OnceLock<Mutex<HashMap<PathBuf, Weak<Mutex<PinJournalCache>>>>> =
        OnceLock::new();
    let key = fs::canonicalize(jobs_dir).unwrap_or_else(|_| jobs_dir.to_path_buf());
    let registry = REGISTRY.get_or_init(|| Mutex::new(HashMap::new()));
    let Ok(mut map) = registry.lock() else {
        return Arc::new(Mutex::new(PinJournalCache::default()));
    };
    if let Some(existing) = map.get(&key).and_then(Weak::upgrade) {
        return existing;
    }
    if map.len() >= 64 {
        map.retain(|_, weak| weak.strong_count() > 0);
    }
    let cache = Arc::new(Mutex::new(PinJournalCache::default()));
    map.insert(key, Arc::downgrade(&cache));
    cache
}

fn list_pin_records_from_disk(
    jobs_dir: &Path,
    cache: &mut PinJournalCache,
) -> Result<Vec<PinJournalRecord>, StorageError> {
    let mut records: Vec<PinJournalRecord> = Vec::new();
    let dir_mtime = read_dir_mtime(jobs_dir);
    let entries = fs::read_dir(jobs_dir)
        .map_err(|source| StorageError::io("read_save_jobs_dir", jobs_dir, source))?;

    let mut paths = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|source| StorageError::io("iter_save_jobs_dir", jobs_dir, source))?;
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if file_name.starts_with('.')
            || path
                .extension()
                .is_none_or(|ext| !ext.eq_ignore_ascii_case("json"))
        {
            continue;
        }
        paths.push(path);
    }
    paths.sort();

    let mut files = Vec::new();
    for path in paths {
        let stamp = arb_os::fs::FileStamp::read(&path)
            .map_err(|source| StorageError::io("stat_pin_journal", &path, source))?;
        files.push((path.clone(), stamp));
        let bytes = fs::read(&path)
            .map_err(|source| StorageError::io("read_pin_journal", &path, source))?;
        let record: PinJournalRecord = serde_json::from_slice(&bytes)
            .map_err(|source| StorageError::json("deserialize_pin_journal", source))?;
        records.push(record);
    }
    let pinned = records
        .iter()
        .flat_map(|r| r.pinned_chunk_ids.iter().cloned())
        .collect();
    if cache.disk_reloads == 0 || cache.pinned != pinned {
        cache.pinned = pinned;
        cache.generation += 1;
    }
    cache.files = files;
    cache.dir_mtime = dir_mtime;
    cache.disk_reloads += 1;
    Ok(records)
}

/// Durable JSON journal storing Phase-1 pinned chunk sets under `<data_dir>/save_jobs/`.
#[derive(Debug, Clone)]
pub struct PinJournal {
    jobs_dir: PathBuf,
    cache: Arc<Mutex<PinJournalCache>>,
}

impl PinJournal {
    /// Opens or creates the pin journal directory `<data_dir>/save_jobs/`.
    ///
    /// Replays existing on-disk pin journals into the shared in-memory cache so
    /// crash recovery is always authoritative.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::Io`] or [`StorageError::Json`] if the directory
    /// cannot be created or existing pin journals fail to load.
    pub fn open(data_dir: impl AsRef<Path>) -> Result<Self, StorageError> {
        let jobs_dir = data_dir.as_ref().join(SAVE_JOBS_SUBDIR);
        fs::create_dir_all(&jobs_dir)
            .map_err(|source| StorageError::io("create_save_jobs_dir", &jobs_dir, source))?;
        let cache = shared_pin_cache(&jobs_dir);
        let journal = Self { jobs_dir, cache };
        let _ = journal.reload_cache_from_disk()?;
        Ok(journal)
    }

    fn reload_cache_from_disk(&self) -> Result<Vec<PinJournalRecord>, StorageError> {
        let mut cache = self.lock_cache()?;
        list_pin_records_from_disk(&self.jobs_dir, &mut cache)
    }

    fn lock_cache(&self) -> Result<std::sync::MutexGuard<'_, PinJournalCache>, StorageError> {
        self.cache.lock().map_err(|_| StorageError::CorruptData {
            reason: "pin journal cache mutex poisoned".into(),
        })
    }

    // SPEC-01: daemon.lock admits a single writer; this mutex serializes its journal
    // operations with eviction. Between operations we detect ordinary external edits
    // through directory mtime, file identity, length and mtime. Concurrent raw writes
    // and in-place same-size edits that deliberately restore mtime are outside this TCB.
    fn sync_cache_locked(&self, cache: &mut PinJournalCache) -> Result<(), StorageError> {
        let stamp = read_dir_mtime(&self.jobs_dir);
        if stamp.is_none()
            || stamp != cache.dir_mtime
            || cache.files.iter().any(|(path, previous)| {
                arb_os::fs::FileStamp::read(path).map_or(true, |current| current != *previous)
            })
        {
            list_pin_records_from_disk(&self.jobs_dir, cache)?;
        }
        Ok(())
    }

    fn sync_if_generation_changed(
        &self,
        generation: u64,
    ) -> Result<Option<(u64, BTreeSet<String>)>, StorageError> {
        let mut cache = self.lock_cache()?;
        self.sync_cache_locked(&mut cache)?;
        Ok(cache.snapshot(generation))
    }

    fn disk_reload_count(&self) -> u64 {
        self.cache.lock().map_or(0, |c| c.disk_reloads)
    }

    /// Returns the `<data_dir>/save_jobs/` directory path.
    #[must_use]
    pub fn jobs_dir(&self) -> &Path {
        &self.jobs_dir
    }

    /// Returns the durable journal file path for `job_id`.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::InvalidArgument`] if `job_id` is empty or contains
    /// path separators or traversal segments.
    pub fn journal_path(&self, job_id: &str) -> Result<PathBuf, StorageError> {
        validate_simple_id("job_id", job_id)?;
        Ok(self.jobs_dir.join(format!("{job_id}.json")))
    }

    /// Durably writes a Phase-1 pin journal entry using temp-file + `fsync` + rename.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::InvalidArgument`] if `job_id` is invalid, or
    /// [`StorageError::Io`] / [`StorageError::Os`] / [`StorageError::Json`] on failure.
    pub fn pin(&self, record: &PinJournalRecord) -> Result<PathBuf, StorageError> {
        let mut cache = self.lock_cache()?;
        self.pin_locked(record, &mut cache)
    }

    fn pin_locked(
        &self,
        record: &PinJournalRecord,
        cache: &mut PinJournalCache,
    ) -> Result<PathBuf, StorageError> {
        cache.dir_mtime = None;
        let final_path = self.journal_path(&record.job_id)?;
        let temp_path = self.jobs_dir.join(format!(".{}.json.tmp", record.job_id));
        let payload = serde_json::to_vec_pretty(record)
            .map_err(|source| StorageError::json("serialize_pin_journal", source))?;

        let mut file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .open(&temp_path)
            .map_err(|source| StorageError::io("create_pin_journal_tmp", &temp_path, source))?;
        file.write_all(&payload)
            .map_err(|source| StorageError::io("write_pin_journal_tmp", &temp_path, source))?;
        fsync_file(&file)?;
        drop(file);

        arb_os::fs::replace_file(&temp_path, &final_path)
            .map_err(|source| StorageError::io("commit_pin_journal", &final_path, source))?;
        fsync_dir(&self.jobs_dir)?;

        Ok(final_path)
    }

    /// Updates only the `destination_path` of an existing pin journal while
    /// preserving all pinned chunk IDs.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::MissingSaveData`] if no journal exists for `job_id`,
    /// [`StorageError::InvalidArgument`] if `new_destination` is empty, or I/O errors.
    pub fn update_destination(
        &self,
        job_id: &str,
        new_destination: impl AsRef<Path>,
    ) -> Result<PinJournalRecord, StorageError> {
        let new_dest = new_destination.as_ref();
        if new_dest.as_os_str().is_empty() {
            return Err(StorageError::InvalidArgument {
                name: "new_destination",
                reason: "destination path must not be empty".to_owned(),
            });
        }
        let mut cache = self.lock_cache()?;
        let mut record = self.load(job_id)?;
        record.destination_path = new_dest.to_path_buf();
        self.pin_locked(&record, &mut cache)?;
        Ok(record)
    }

    /// Removes the pin journal for `job_id` once the save job completes or is discarded.
    ///
    /// Returns `Ok(true)` if a journal file existed and was removed, or `Ok(false)` if absent.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::InvalidArgument`] for invalid `job_id`, or I/O / OS errors.
    pub fn unpin(&self, job_id: &str) -> Result<bool, StorageError> {
        let path = self.journal_path(job_id)?;
        let mut cache = self.lock_cache()?;
        cache.dir_mtime = None;
        match fs::remove_file(&path) {
            Ok(()) => {
                fsync_dir(&self.jobs_dir)?;
                Ok(true)
            }
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(source) => Err(StorageError::io("remove_pin_journal", &path, source)),
        }
    }

    /// Loads the durable pin journal for `job_id`.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::MissingSaveData`] if the journal file does not exist,
    /// or [`StorageError::Io`] / [`StorageError::Json`] if unreadable or malformed.
    pub fn load(&self, job_id: &str) -> Result<PinJournalRecord, StorageError> {
        let path = self.journal_path(job_id)?;
        let bytes = match fs::read(&path) {
            Ok(data) => data,
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                return Err(StorageError::MissingSaveData(format!(
                    "pin journal `{job_id}` not found"
                )));
            }
            Err(source) => return Err(StorageError::io("read_pin_journal", &path, source)),
        };
        serde_json::from_slice(&bytes)
            .map_err(|source| StorageError::json("deserialize_pin_journal", source))
    }

    /// Lists all active durable pin journal records under `<data_dir>/save_jobs/`.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::Io`] or [`StorageError::Json`] if scanning or parsing fails.
    pub fn list_all(&self) -> Result<Vec<PinJournalRecord>, StorageError> {
        self.reload_cache_from_disk()
    }

    /// Computes the deduplicated set of all chunk IDs pinned by active save jobs.
    ///
    /// Uses the synchronized in-memory pin cache when `<data_dir>/save_jobs/` has
    /// not changed externally, avoiding redundant directory walks and JSON parses.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::Io`] or [`StorageError::Json`] if journal files cannot be read.
    pub fn pinned_chunk_ids(&self) -> Result<BTreeSet<String>, StorageError> {
        let mut cache = self.lock_cache()?;
        self.sync_cache_locked(&mut cache)?;
        Ok(cache.pinned.clone())
    }
}

/// Summary snapshot of Zone-1 live ring usage and retention span.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RingStoreStats {
    /// Total number of tracked chunks in the ring store.
    pub chunk_count: usize,
    /// Aggregate payload bytes across all tracked chunks.
    pub total_bytes: u64,
    /// Aggregate media duration in nanoseconds across all tracked chunks.
    pub total_duration_ns: u64,
    /// Number of tracked chunks currently protected by durable pin journals.
    pub pinned_chunk_count: usize,
    /// Count of distinct IDs in the pin journal, including any missing from the ring.
    pub journaled_pin_count: usize,
    /// Aggregate payload bytes held by pinned tracked chunks.
    pub pinned_bytes: u64,
    /// Pinned duration in nanoseconds, saturated to the range of a chunk duration.
    pub pinned_duration_ns: u64,
    /// Unpinned duration in nanoseconds, saturated after subtracting the pinned ledger.
    pub unpinned_duration_ns: u64,
    /// Whole seconds held by pinned chunks, converted directly from the full-width ledger.
    pub pinned_secs: u64,
    /// Whole seconds held by unpinned chunks, converted directly from the full-width ledger.
    pub unpinned_secs: u64,
    /// Creation timestamp (`PcContinuousMono` ns) of the oldest tracked chunk, if any.
    pub oldest_created_cont_ns: Option<i64>,
    /// Creation timestamp (`PcContinuousMono` ns) of the newest tracked chunk, if any.
    pub newest_created_cont_ns: Option<i64>,
}

impl RingStoreStats {
    /// Aggregate duration of unpinned chunks in nanoseconds, saturated after subtraction.
    #[must_use]
    pub const fn unpinned_duration_ns(&self) -> u64 {
        self.unpinned_duration_ns
    }

    /// Whether pins alone fill the ring time budget `max_duration_ns` (INTENT-001 `D`).
    ///
    /// Observability only; eviction is unchanged. INTENT-001 evicts closed unpinned chunks
    /// while the retained duration exceeds `D`, before each write. With `pinned >= D`, every
    /// earlier unpinned chunk of positive duration is evicted by the next write, so only the
    /// newest unpinned chunk survives. At `pinned == D` the outcome is the same as above it,
    /// hence `>=`. Zero-duration unpinned chunks may coexist at equality.
    /// The warning is disabled when `D == 0`.
    #[must_use]
    pub const fn pin_duration_pressure(&self, max_duration_ns: u64) -> bool {
        self.pinned_chunk_count > 0
            && max_duration_ns > 0
            && self.pinned_duration_ns >= max_duration_ns
    }
}

/// Cumulative algorithmic work counters exposed by [`RingStore`] for scale verification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RingWorkCounters {
    /// Number of complete descriptor snapshots requested by callers.
    pub descriptor_snapshots: u64,
    /// Number of budget/eviction evaluations performed.
    pub budget_checks: u64,
    /// Total evictable-chunk candidates inspected across all budget evaluations.
    pub eviction_candidates_scanned: u64,
    /// Total chunks evicted by budget enforcement.
    pub chunks_evicted: u64,
    /// Number of full disk scans of `<data_dir>/save_jobs/` performed by the pin journal.
    pub pin_journal_disk_reloads: u64,
}

/// Zone-1 append-only live ring store with Phase-1 pin protection and disk-pressure guard.
#[derive(Debug)]
pub struct RingStore<D: DiskSpaceProvider = OsDiskSpaceProvider> {
    ring_dir: PathBuf,
    pin_journal: PinJournal,
    policy: RingBudgetPolicy,
    disk_provider: D,
    chunks: BTreeMap<String, RingChunkDescriptor>,
    ordered_chunks: BTreeSet<(i64, String)>,
    span_floor: i64,
    span_ends: BTreeSet<(i64, String)>,
    descriptor_snapshots: AtomicU64,
    #[cfg(test)]
    pin_stats_rebuilds: AtomicU64,
    evictable_order: BTreeSet<(i64, String)>,
    totals: Totals,
    pinned_chunks: BTreeSet<String>,
    synced_pin_generation: u64,
    // Per store: journal IDs are shared, tracked descriptors belong to this ring.
    pinned_stats: Mutex<Option<(u64, Totals)>>,
    discontinuities: Vec<DiscontinuityEvent>,
    pressure_active: bool,
    budget_checks: u64,
    eviction_candidates_scanned: u64,
    chunks_evicted: u64,
}

impl RingStore<OsDiskSpaceProvider> {
    /// Opens a Zone-1 ring store under `data_dir` using the host OS disk-space provider.
    ///
    /// Existing closed chunks with persisted `.meta.json` sidecars are reloaded
    /// so pinned chunks remain tracked across daemon restarts.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::Io`] or [`StorageError::Json`] if directories or
    /// existing chunk metadata cannot be read.
    pub fn open(
        data_dir: impl AsRef<Path>,
        policy: RingBudgetPolicy,
    ) -> Result<Self, StorageError> {
        Self::open_with_disk_provider(data_dir, policy, OsDiskSpaceProvider)
    }
}

impl<D: DiskSpaceProvider> RingStore<D> {
    /// Opens a Zone-1 ring store with a caller-supplied [`DiskSpaceProvider`].
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::Io`] or [`StorageError::Json`] if directories or
    /// persisted chunk descriptors fail to load.
    pub fn open_with_disk_provider(
        data_dir: impl AsRef<Path>,
        policy: RingBudgetPolicy,
        disk_provider: D,
    ) -> Result<Self, StorageError> {
        let data_dir = data_dir.as_ref();
        let ring_dir = data_dir.join(RING_SUBDIR);
        fs::create_dir_all(&ring_dir)
            .map_err(|source| StorageError::io("create_ring_dir", &ring_dir, source))?;
        let pin_journal = PinJournal::open(data_dir)?;

        let chunks = recover_ring_dir(&ring_dir)?;
        let (synced_pin_generation, pinned_chunks) = pin_journal
            .sync_if_generation_changed(0)?
            .unwrap_or_else(|| (0, BTreeSet::new()));

        let mut ordered_chunks = BTreeSet::new();
        let mut span_ends = BTreeSet::new();
        let mut evictable_order = BTreeSet::new();
        let recovered = chunks.values().map(|desc| {
            let order_key = (desc.created_cont_ns, desc.chunk_id.clone());
            ordered_chunks.insert(order_key.clone());
            span_ends.insert(desc.end_key());
            let meta = desc.budget_meta(pinned_chunks.contains(&desc.chunk_id));
            if ring::evictable(meta) {
                evictable_order.insert(order_key);
            }
            meta
        });
        let totals = ring::ledger_recover(ChunkCursor(recovered));

        Ok(Self {
            ring_dir,
            pin_journal,
            policy,
            disk_provider,
            chunks,
            ordered_chunks,
            span_ends,
            span_floor: i64::MIN,
            descriptor_snapshots: AtomicU64::new(0),
            #[cfg(test)]
            pin_stats_rebuilds: AtomicU64::new(0),
            evictable_order,
            totals,
            pinned_chunks,
            synced_pin_generation,
            pinned_stats: Mutex::new(None),
            discontinuities: Vec::new(),
            pressure_active: false,
            budget_checks: 0,
            eviction_candidates_scanned: 0,
            chunks_evicted: 0,
        })
    }

    /// Returns the `<data_dir>/ring/` directory path.
    #[must_use]
    pub fn ring_dir(&self) -> &Path {
        &self.ring_dir
    }

    /// Returns a reference to the durable Phase-1 [`PinJournal`].
    #[must_use]
    pub const fn pin_journal(&self) -> &PinJournal {
        &self.pin_journal
    }

    /// Returns the configured [`RingBudgetPolicy`].
    #[must_use]
    pub const fn policy(&self) -> RingBudgetPolicy {
        self.policy
    }

    /// Updates the live [`RingBudgetPolicy`] used for subsequent ring writes and evictions.
    pub const fn set_policy(&mut self, policy: RingBudgetPolicy) {
        self.policy = policy;
    }

    /// Sets the earliest creation time included in the capture-session span.
    pub fn set_span_floor(&mut self, floor: Option<i64>) {
        let floor = floor.unwrap_or(i64::MIN);
        if self.span_floor != floor {
            self.span_floor = floor;
            self.span_ends = self
                .ordered_chunks
                .range((floor, String::new())..)
                .map(|(_, id)| self.chunks[id].end_key())
                .collect();
        }
    }

    /// Earliest start and latest end among chunks retained in the current session.
    #[must_use]
    pub fn retained_span(&self) -> Option<(i64, i64)> {
        let oldest = self
            .ordered_chunks
            .range((self.span_floor, String::new())..)
            .next()?
            .0;
        Some((oldest, self.span_ends.last()?.0))
    }

    /// Returns tracked chunk count, payload bytes, and the count of all journaled pin IDs.
    ///
    /// # Errors
    ///
    /// Returns an error when the durable pin state cannot be synchronized.
    pub fn usage_counts(&self) -> Result<(usize, u64, usize), StorageError> {
        let mut pins = self.pin_journal.lock_cache()?;
        self.pin_journal.sync_cache_locked(&mut pins)?;
        Ok((
            self.chunks.len(),
            u64::try_from(self.totals.bytes).unwrap_or(u64::MAX),
            pins.pinned.len(),
        ))
    }

    /// Returns one snapshot of ring usage and pin ownership. The pinned ledger is reused
    /// while the journal generation and the tracked descriptors it names stay unchanged.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if pin journal synchronization fails.
    pub fn stats(&self) -> Result<RingStoreStats, StorageError> {
        let mut pins = self.pin_journal.lock_cache()?;
        self.pin_journal.sync_cache_locked(&mut pins)?;
        let mut cached = self
            .pinned_stats
            .lock()
            .map_err(|_| StorageError::CorruptData {
                reason: "ring pin statistics mutex poisoned".into(),
            })?;
        let pinned = match *cached {
            Some((generation, totals)) if generation == pins.generation => totals,
            _ => {
                #[cfg(test)]
                self.pin_stats_rebuilds.fetch_add(1, Ordering::Relaxed);
                let descriptors = pins
                    .pinned
                    .iter()
                    .filter_map(|id| self.chunks.get(id))
                    .map(|d| d.budget_meta(true));
                let totals = ring::ledger_recover(ChunkCursor(descriptors));
                *cached = Some((pins.generation, totals));
                totals
            }
        };
        let unpinned_ns = self.totals.duration_ns - pinned.duration_ns;
        Ok(RingStoreStats {
            chunk_count: self.chunks.len(),
            total_bytes: u64::try_from(self.totals.bytes).unwrap_or(u64::MAX),
            total_duration_ns: u64::try_from(self.totals.duration_ns).unwrap_or(u64::MAX),
            pinned_chunk_count: pinned.pinned_count,
            journaled_pin_count: pins.pinned.len(),
            pinned_bytes: u64::try_from(pinned.pinned_bytes).unwrap_or(u64::MAX),
            pinned_duration_ns: u64::try_from(pinned.duration_ns).unwrap_or(u64::MAX),
            unpinned_duration_ns: u64::try_from(unpinned_ns).unwrap_or(u64::MAX),
            pinned_secs: u64::try_from(pinned.duration_ns / 1_000_000_000).unwrap_or(u64::MAX),
            unpinned_secs: u64::try_from(unpinned_ns / 1_000_000_000).unwrap_or(u64::MAX),
            oldest_created_cont_ns: self.ordered_chunks.first().map(|(ts, _)| *ts),
            newest_created_cont_ns: self.ordered_chunks.last().map(|(ts, _)| *ts),
        })
    }

    /// Returns cumulative algorithmic work counters for scale and complexity regression checks.
    #[must_use]
    pub fn work_counters(&self) -> RingWorkCounters {
        RingWorkCounters {
            descriptor_snapshots: self.descriptor_snapshots.load(Ordering::Relaxed),
            budget_checks: self.budget_checks,
            eviction_candidates_scanned: self.eviction_candidates_scanned,
            chunks_evicted: self.chunks_evicted,
            pin_journal_disk_reloads: self.pin_journal.disk_reload_count(),
        }
    }

    /// Returns a reference to the injected [`DiskSpaceProvider`].
    #[must_use]
    pub const fn disk_provider(&self) -> &D {
        &self.disk_provider
    }

    /// Returns all discontinuities recorded by the ring store (such as `StoragePressureStop`)
    /// that have not been drained by [`Self::take_discontinuities`].
    ///
    /// At most one `StoragePressureStop` is recorded per pressure episode (from the first
    /// rejected write until a write is allowed again).
    #[must_use]
    pub fn discontinuities(&self) -> &[DiscontinuityEvent] {
        &self.discontinuities
    }

    /// Drains and returns the recorded discontinuities (bounded memory for long sessions).
    pub fn take_discontinuities(&mut self) -> Vec<DiscontinuityEvent> {
        std::mem::take(&mut self.discontinuities)
    }

    /// Returns `true` while a `StoragePressureStop` episode is in progress.
    #[must_use]
    pub const fn is_pressure_active(&self) -> bool {
        self.pressure_active
    }

    /// Atomically checks budget/disk pressure, evicts eligible old unpinned chunks,
    /// and writes a complete closed immutable chunk in one operation.
    ///
    /// If [`StorageError::StoragePressureStop`] or [`StorageError::RingFullPinned`]
    /// occurs, no chunk file is created and no existing chunk is evicted.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::StoragePressureStop`], [`StorageError::RingFullPinned`],
    /// [`StorageError::InvalidArgument`], or I/O / OS errors.
    pub fn write_closed_chunk(
        &mut self,
        chunk_id: impl Into<String>,
        kind: RingChunkKind,
        created_cont_ns: i64,
        duration_ns: u64,
        payload: &[u8],
    ) -> Result<(RingChunkDescriptor, Vec<String>), StorageError> {
        self.write_capture_chunk(chunk_id, kind, created_cont_ns, duration_ns, payload, None)
    }

    /// Writes a closed chunk with capture provenance and seek anchors.
    ///
    /// # Errors
    /// Returns the same errors as [`Self::write_closed_chunk`].
    pub fn write_capture_chunk(
        &mut self,
        chunk_id: impl Into<String>,
        kind: RingChunkKind,
        created_cont_ns: i64,
        duration_ns: u64,
        payload: &[u8],
        capture: Option<CaptureChunkInfo>,
    ) -> Result<(RingChunkDescriptor, Vec<String>), StorageError> {
        let chunk_id = chunk_id.into();
        validate_simple_id("chunk_id", &chunk_id)?;
        if self.chunks.contains_key(&chunk_id) {
            return Err(StorageError::InvalidArgument {
                name: "chunk_id",
                reason: format!("chunk `{chunk_id}` already exists in ring store"),
            });
        }

        let incoming_bytes = u64::try_from(payload.len()).unwrap_or(u64::MAX);
        let evicted = self.enforce_budget_inner(incoming_bytes, created_cont_ns)?;

        let file_name = format!("{}-{chunk_id}.chunk", kind.as_str());
        let file_path = self.ring_dir.join(&file_name);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&file_path)
            .map_err(|source| StorageError::io("create_ring_chunk", &file_path, source))?;
        if let Err(err) = file
            .write_all(payload)
            .map_err(|source| StorageError::io("write_ring_chunk", &file_path, source))
            .and_then(|()| fsync_file(&file).map_err(StorageError::from))
        {
            drop(file);
            let _ = fs::remove_file(&file_path);
            return Err(err);
        }
        drop(file);

        let digest = sha256_bytes(payload);
        let descriptor = RingChunkDescriptor {
            chunk_id,
            kind,
            file_name,
            created_cont_ns,
            duration_ns,
            bytes: incoming_bytes,
            status: RingChunkStatus::Closed,
            sha256: Some(digest),
            capture,
        };
        if let Err(err) = write_chunk_meta(&self.ring_dir, &descriptor) {
            if remove_file_if_exists("rollback_new_chunk", &file_path).is_err() {
                self.insert_tracked_chunk(descriptor);
            }
            return Err(err);
        }

        self.insert_tracked_chunk(descriptor.clone());
        Ok((descriptor, evicted))
    }

    /// Durably pins `chunk_ids` for `job_id` in `<data_dir>/save_jobs/<job-id>.json`
    /// prior to Phase-2 materialization.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::MissingSaveData`] if any referenced chunk ID is missing from
    /// the ring store, or [`StorageError::InvalidArgument`] / I/O errors.
    pub fn pin_chunks(
        &self,
        job_id: impl Into<String>,
        destination_path: impl AsRef<Path>,
        chunk_ids: Vec<String>,
        created_at_utc: impl Into<String>,
    ) -> Result<PinJournalRecord, StorageError> {
        if chunk_ids.is_empty() {
            return Err(StorageError::InvalidArgument {
                name: "chunk_ids",
                reason: "at least one chunk ID must be specified for pinning".to_owned(),
            });
        }
        for id in &chunk_ids {
            if !self.chunks.contains_key(id) {
                return Err(StorageError::MissingSaveData(format!(
                    "chunk `{id}` not found"
                )));
            }
        }
        let record = PinJournalRecord {
            job_id: job_id.into(),
            destination_path: destination_path.as_ref().to_path_buf(),
            pinned_chunk_ids: chunk_ids,
            created_at_utc: created_at_utc.into(),
        };
        self.pin_journal.pin(&record)?;
        Ok(record)
    }

    /// Releases the durable Phase-1 pin journal for `job_id`.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::InvalidArgument`] or I/O errors.
    pub fn unpin_job(&self, job_id: &str) -> Result<bool, StorageError> {
        self.pin_journal.unpin(job_id)
    }

    /// Evaluates disk pressure and ring quotas for `incoming_bytes`, evicting
    /// oldest unpinned closed chunks if permitted.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::StoragePressureStop`] or [`StorageError::RingFullPinned`]
    /// when writes must stop without evicting pinned or open chunks.
    pub fn enforce_budget(
        &mut self,
        incoming_bytes: u64,
        observed_cont_ns: i64,
    ) -> Result<Vec<String>, StorageError> {
        self.enforce_budget_inner(incoming_bytes, observed_cont_ns)
    }

    /// Reads the raw bytes of a ring chunk.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::MissingSaveData`] if `chunk_id` is absent, or [`StorageError::Io`]
    /// if reading the chunk file fails.
    pub fn read_chunk(&self, chunk_id: &str) -> Result<Vec<u8>, StorageError> {
        let desc = self.descriptor(chunk_id).ok_or_else(|| {
            StorageError::MissingSaveData(format!("chunk `{chunk_id}` not found"))
        })?;
        desc.read_verified(&self.ring_dir)
    }

    /// Looks up immutable chunk metadata by ID.
    #[must_use]
    pub fn descriptor(&self, id: &str) -> Option<&RingChunkDescriptor> {
        self.chunks.get(id)
    }

    /// Removes closed unpinned chunks named in `chunk_ids` (e.g., stale pre-reboot chunks),
    /// leaving any pinned chunk strictly untouched.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError`] if pin journals cannot be read or chunk files cannot be removed.
    pub fn purge_unpinned_chunks(
        &mut self,
        chunk_ids: &[String],
    ) -> Result<Vec<String>, StorageError> {
        if chunk_ids.is_empty() {
            return Ok(Vec::new());
        }
        let journal = self.pin_journal.clone();
        let mut pins = journal.lock_cache()?;
        journal.sync_cache_locked(&mut pins)?;
        self.sync_pin_state(&pins);
        let mut purged = Vec::new();
        for chunk_id in chunk_ids {
            if !self.chunks.get(chunk_id).is_some_and(|desc| {
                ring::evictable(desc.budget_meta(self.pinned_chunks.contains(chunk_id)))
            }) {
                continue;
            }
            self.delete_tracked_chunk(chunk_id)?;
            purged.push(chunk_id.clone());
        }
        Ok(purged)
    }

    /// Returns the filesystem path of a tracked chunk, if present.
    #[must_use]
    pub fn chunk_path(&self, chunk_id: &str) -> Option<PathBuf> {
        self.chunks
            .get(chunk_id)
            .map(|entry| self.ring_dir.join(&entry.file_name))
    }

    /// Returns descriptors for all chunks currently tracked in the ring store,
    /// ordered by creation timestamp then `chunk_id`.
    #[must_use]
    pub fn chunks(&self) -> Vec<RingChunkDescriptor> {
        self.descriptor_snapshots.fetch_add(1, Ordering::Relaxed);
        self.ordered_chunks
            .iter()
            .filter_map(|(_, id)| self.chunks.get(id).cloned())
            .collect()
    }

    /// Returns the set of chunk IDs currently protected by durable pin journals.
    ///
    /// # Errors
    ///
    /// Returns [`StorageError::Io`] or [`StorageError::Json`] if pin journals fail to read.
    pub fn pinned_chunk_ids(&self) -> Result<BTreeSet<String>, StorageError> {
        self.pin_journal.pinned_chunk_ids()
    }

    fn insert_tracked_chunk(&mut self, descriptor: RingChunkDescriptor) {
        let order_key = (descriptor.created_cont_ns, descriptor.chunk_id.clone());
        self.ordered_chunks.insert(order_key.clone());
        if descriptor.created_cont_ns >= self.span_floor {
            self.span_ends.insert(descriptor.end_key());
        }
        let meta = descriptor.budget_meta(self.pinned_chunks.contains(&descriptor.chunk_id));
        self.totals = ring::ledger_insert(self.totals, meta);
        if meta.pinned {
            self.pinned_stats = Mutex::new(None);
        }
        if ring::evictable(meta) {
            self.evictable_order.insert(order_key);
        }
        self.chunks.insert(descriptor.chunk_id.clone(), descriptor);
    }

    fn delete_tracked_chunk(&mut self, chunk_id: &str) -> Result<(), StorageError> {
        let path = self.ring_dir.join(&self.chunks[chunk_id].file_name);
        remove_file_if_exists("evict_ring_chunk", &path)?;
        self.remove_tracked_chunk(chunk_id);
        remove_file_if_exists(
            "evict_chunk_meta",
            &chunk_meta_path(&self.ring_dir, chunk_id),
        )
    }

    fn remove_tracked_chunk(&mut self, chunk_id: &str) {
        let Some(removed) = self.chunks.remove(chunk_id) else {
            return;
        };
        if removed.created_cont_ns >= self.span_floor {
            self.span_ends.remove(&removed.end_key());
        }
        let meta = removed.budget_meta(self.pinned_chunks.contains(chunk_id));
        let order_key = (removed.created_cont_ns, removed.chunk_id);
        self.ordered_chunks.remove(&order_key);
        self.evictable_order.remove(&order_key);
        self.totals = ring::ledger_remove(self.totals, meta);
        if meta.pinned {
            self.pinned_stats = Mutex::new(None);
        }
    }

    fn sync_pin_state(&mut self, cache: &PinJournalCache) {
        let Some((new_gen, new_pinned)) = cache.snapshot(self.synced_pin_generation) else {
            return;
        };
        for id in self.pinned_chunks.symmetric_difference(&new_pinned) {
            if let Some(desc) = self.chunks.get(id) {
                let pinned = new_pinned.contains(id);
                let old = desc.budget_meta(!pinned);
                self.totals = ring::ledger_set_pin(self.totals, old, pinned);
                let key = (desc.created_cont_ns, id.clone());
                if ring::evictable(ChunkMeta { pinned, ..old }) {
                    self.evictable_order.insert(key);
                } else {
                    self.evictable_order.remove(&key);
                }
            }
        }

        self.pinned_chunks = new_pinned;
        self.synced_pin_generation = new_gen;
    }

    fn enforce_budget_inner(
        &mut self,
        incoming_bytes: u64,
        observed_cont_ns: i64,
    ) -> Result<Vec<String>, StorageError> {
        self.budget_checks = self.budget_checks.saturating_add(1);
        let disk = self.disk_provider.disk_space(&self.ring_dir)?;
        let journal = self.pin_journal.clone();
        let mut pins = journal.lock_cache()?;
        journal.sync_cache_locked(&mut pins)?;
        self.sync_pin_state(&pins);

        let pinned_bytes = u64::try_from(self.totals.pinned_bytes).unwrap_or(u64::MAX);
        let host_free_bytes = disk.available_bytes;
        let min_free_disk_bytes = self.policy.min_free_disk_bytes;
        let mut evict_chunk_ids = Vec::new();
        let candidates = self.evictable_order.iter().filter_map(|(_, id)| {
            self.eviction_candidates_scanned = self.eviction_candidates_scanned.saturating_add(1);
            let desc = self.chunks.get(id)?;
            let meta = desc.budget_meta(self.pinned_chunks.contains(id));
            if ring::evictable(meta) {
                evict_chunk_ids.push(id.clone());
            }
            Some(meta)
        });
        match ring::plan_eviction(
            &mut ChunkCursor(candidates),
            self.totals,
            incoming_bytes,
            host_free_bytes,
            self.policy.into(),
        ) {
            RingPlan::Allow { evict_count } => {
                debug_assert_eq!(
                    evict_count,
                    evict_chunk_ids.len(),
                    "verified eligible prefix"
                );
                evict_chunk_ids.truncate(evict_count);
            }
            RingPlan::StopStoragePressure => {
                let event = DiscontinuityEvent {
                    kind: DiscontinuityKind::StoragePressureStop,
                    stream: None,
                    boot_id: None,
                    start_boottime_ns: None,
                    end_boottime_ns: None,
                    pc_cont_start_ns: observed_cont_ns,
                    pc_cont_end_ns: None,
                    delta_ns: None,
                    detail: Some(format!(
                        "host free bytes ({host_free_bytes}) cannot fit {incoming_bytes} B and safety floor ({min_free_disk_bytes}); pinned {pinned_bytes} B preserved"
                    )),
                };
                // One discontinuity per pressure episode, not one per rejected write.
                if !self.pressure_active {
                    self.pressure_active = true;
                    self.discontinuities.push(event.clone());
                }
                return Err(StorageError::StoragePressureStop {
                    host_free_bytes,
                    min_free_disk_bytes,
                    pinned_bytes,
                    event: Box::new(event),
                });
            }
            RingPlan::ChunkTooLarge => {
                return Err(StorageError::InvalidArgument {
                    name: "incoming_bytes",
                    reason: "chunk exceeds ring byte budget".into(),
                });
            }
            RingPlan::StopRingFullPinned { remaining_bytes } => {
                return Err(StorageError::RingFullPinned {
                    remaining_bytes: u64::try_from(remaining_bytes).unwrap_or(u64::MAX),
                    incoming_bytes,
                    max_ring_bytes: self.policy.max_ring_bytes,
                    pinned_bytes,
                });
            }
        }

        self.pressure_active = false;
        for chunk_id in &evict_chunk_ids {
            // The journal lock covers planning and deletion.
            self.delete_tracked_chunk(chunk_id)?;
            self.chunks_evicted += 1;
        }
        Ok(evict_chunk_ids)
    }
}

// TCB-26: the next B-tree entry projects to the next element of the mathematical sequence.
struct ChunkCursor<I>(I);

impl<I: Iterator<Item = ChunkMeta>> OrderedChunks for ChunkCursor<I> {
    fn pop(&mut self) -> Option<ChunkMeta> {
        self.0.next()
    }
}

pub(crate) fn validate_simple_id(name: &'static str, value: &str) -> Result<(), StorageError> {
    if value.is_empty()
        || value.starts_with('.')
        || value.contains('/')
        || value.contains('\\')
        || value.contains("..")
        || value.contains('\0')
    {
        return Err(StorageError::InvalidArgument {
            name,
            reason: format!(
                "`{value}` must be a simple non-empty identifier without path segments"
            ),
        });
    }
    Ok(())
}

pub(crate) fn sha256_bytes(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hex_lower(&hasher.finalize())
}

pub(crate) fn hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(HEX[usize::from(b >> 4)]));
        out.push(char::from(HEX[usize::from(b & 0x0f)]));
    }
    out
}

const ALL_CHUNK_KINDS: [RingChunkKind; 5] = [
    RingChunkKind::Video,
    RingChunkKind::Audio,
    RingChunkKind::Logcat,
    RingChunkKind::Input,
    RingChunkKind::ClockMetadata,
];

/// Parses `<kind>-<chunk_id>.chunk` back into its kind and chunk ID.
fn parse_chunk_file_name(name: &str) -> Option<(RingChunkKind, String)> {
    let stem = name.strip_suffix(".chunk")?;
    // Longest kind prefix first so `clock_metadata-` never matches a shorter kind.
    let mut kinds = ALL_CHUNK_KINDS;
    kinds.sort_by_key(|k| std::cmp::Reverse(k.as_str().len()));
    kinds.into_iter().find_map(|kind| {
        let id = stem.strip_prefix(kind.as_str())?.strip_prefix('-')?;
        validate_simple_id("chunk_id", id).ok()?;
        Some((kind, id.to_owned()))
    })
}

fn remove_file_if_exists(op: &'static str, path: &Path) -> Result<(), StorageError> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(StorageError::io(op, path, source)),
    }
}

/// Streams `path` through SHA-256, returning `(bytes, lowercase hex digest)`.
fn hash_file(path: &Path) -> Result<(u64, String), StorageError> {
    let mut file =
        File::open(path).map_err(|source| StorageError::io("open_orphan_chunk", path, source))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 1 << 16];
    let mut total = 0u64;
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|source| StorageError::io("read_orphan_chunk", path, source))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total = total.saturating_add(u64::try_from(n).unwrap_or(u64::MAX));
    }
    Ok((total, hex_lower(&hasher.finalize())))
}

/// Loads every closed chunk with a valid sidecar and repairs crash leftovers (R2 S17):
/// - `.meta.json` whose chunk file is gone → the stale sidecar is deleted;
/// - `*.chunk` without a (closed) sidecar (open at crash time, or crash between `fsync`
///   and the metadata write) → finalised as `Closed` (hashed, sidecar written) so it is
///   budgeted and evictable, or deleted when its name is not a valid chunk file name;
/// - leftover `.*.meta.json.tmp` files are deleted.
fn recover_ring_dir(
    ring_dir: &Path,
) -> Result<BTreeMap<String, RingChunkDescriptor>, StorageError> {
    let mut chunks = BTreeMap::new();
    let mut chunk_files = BTreeSet::new();
    let mut meta_files = Vec::new();
    let entries = fs::read_dir(ring_dir)
        .map_err(|source| StorageError::io("read_ring_dir", ring_dir, source))?;
    for entry in entries {
        let entry = entry.map_err(|source| StorageError::io("iter_ring_dir", ring_dir, source))?;
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
            continue;
        };
        if name.starts_with('.') {
            if name.ends_with(".meta.json.tmp") {
                remove_file_if_exists("remove_stale_meta_tmp", &path)?;
            }
            continue;
        }
        if name.ends_with(".meta.json") {
            meta_files.push(path);
        } else if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("chunk"))
        {
            chunk_files.insert(name);
        }
    }
    meta_files.sort();

    for path in meta_files {
        let raw =
            fs::read(&path).map_err(|source| StorageError::io("read_chunk_meta", &path, source))?;
        let descriptor: RingChunkDescriptor = serde_json::from_slice(&raw)
            .map_err(|source| StorageError::json("deserialize_chunk_meta", source))?;
        if !chunk_files.contains(&descriptor.file_name) {
            remove_file_if_exists("remove_orphan_chunk_meta", &path)?;
            continue;
        }
        if descriptor.status != RingChunkStatus::Closed {
            // Never trust a non-closed sidecar: re-finalise from the file below.
            continue;
        }
        chunk_files.remove(&descriptor.file_name);
        chunks.insert(descriptor.chunk_id.clone(), descriptor);
    }

    for name in chunk_files {
        let path = ring_dir.join(&name);
        let Some((kind, chunk_id)) = parse_chunk_file_name(&name) else {
            remove_file_if_exists("remove_unparsable_orphan_chunk", &path)?;
            continue;
        };
        if chunks.contains_key(&chunk_id) {
            remove_file_if_exists("remove_duplicate_orphan_chunk", &path)?;
            continue;
        }
        let (bytes, digest) = hash_file(&path)?;
        let descriptor = RingChunkDescriptor {
            chunk_id: chunk_id.clone(),
            kind,
            file_name: name,
            // Unknown after a crash: treat as oldest so it is evicted first.
            created_cont_ns: 0,
            duration_ns: 0,
            bytes,
            capture: None,
            status: RingChunkStatus::Closed,
            sha256: Some(digest),
        };
        write_chunk_meta(ring_dir, &descriptor)?;
        chunks.insert(chunk_id, descriptor);
    }
    Ok(chunks)
}

fn chunk_meta_path(ring_dir: &Path, chunk_id: &str) -> PathBuf {
    ring_dir.join(format!("{chunk_id}.meta.json"))
}

fn write_chunk_meta(ring_dir: &Path, descriptor: &RingChunkDescriptor) -> Result<(), StorageError> {
    let final_path = chunk_meta_path(ring_dir, &descriptor.chunk_id);
    let temp_path = ring_dir.join(format!(".{}.meta.json.tmp", descriptor.chunk_id));
    let payload = serde_json::to_vec_pretty(descriptor)
        .map_err(|source| StorageError::json("serialize_chunk_meta", source))?;

    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(&temp_path)
        .map_err(|source| StorageError::io("create_chunk_meta_tmp", &temp_path, source))?;
    file.write_all(&payload)
        .map_err(|source| StorageError::io("write_chunk_meta_tmp", &temp_path, source))?;
    fsync_file(&file)?;
    drop(file);

    arb_os::fs::replace_file(&temp_path, &final_path)
        .map_err(|source| StorageError::io("commit_chunk_meta", &final_path, source))?;
    fsync_dir(ring_dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    use arb_core::state::{RingBudgetPolicy, RingChunkStatus};
    use arb_os::OsError;
    use arb_os::fs::DiskSpaceInfo;
    use tempfile::TempDir;

    use super::{DiskSpaceProvider, RingChunkKind, RingStore};
    use crate::error::StorageError;

    #[derive(Debug, Clone)]
    struct MockDiskProvider {
        available: Arc<AtomicU64>,
        total: u64,
    }

    impl MockDiskProvider {
        fn new(available: u64, total: u64) -> Self {
            Self {
                available: Arc::new(AtomicU64::new(available)),
                total,
            }
        }

        fn set_available(&self, bytes: u64) {
            self.available.store(bytes, Ordering::SeqCst);
        }
    }

    impl DiskSpaceProvider for MockDiskProvider {
        fn disk_space(&self, _path: &Path) -> Result<DiskSpaceInfo, OsError> {
            Ok(DiskSpaceInfo {
                available_bytes: self.available.load(Ordering::SeqCst),
                total_bytes: self.total,
            })
        }
    }

    const SEC: u64 = 1_000_000_000;

    fn pressure_ring(tmp: &TempDir, max_secs: u64) -> RingStore<MockDiskProvider> {
        let policy = RingBudgetPolicy {
            max_ring_bytes: 1_000_000,
            max_ring_duration_ns: max_secs * SEC,
            min_free_disk_bytes: 1_000,
        };
        let disk = MockDiskProvider::new(100_000_000, 200_000_000);
        RingStore::open_with_disk_provider(tmp.path(), policy, disk)
            .expect("ring store open must succeed")
    }

    fn write_secs(ring: &mut RingStore<MockDiskProvider>, id: &str, at_secs: u64, secs: u64) {
        let at = i64::try_from(at_secs * SEC).expect("timestamp fits i64");
        ring.write_closed_chunk(id, RingChunkKind::Video, at, secs * SEC, &[7u8; 16])
            .expect("write must succeed");
    }

    fn unpinned_ids(ring: &RingStore<MockDiskProvider>) -> Vec<String> {
        let pinned = ring.pinned_chunk_ids().expect("pins readable");
        ring.chunks()
            .into_iter()
            .map(|d| d.chunk_id)
            .filter(|id| !pinned.contains(id))
            .collect()
    }

    #[test]
    fn unchanged_pin_set_is_not_rescanned_on_status_polls_or_unpinned_writes() {
        let tmp = TempDir::new().unwrap();
        let mut ring = pressure_ring(&tmp, 10);
        write_secs(&mut ring, "p", 0, 1);
        ring.pin_chunks("save", tmp.path(), vec!["p".into()], "now")
            .unwrap();
        assert_eq!(ring.stats().unwrap().pinned_chunk_count, 1);
        let rebuilds = || {
            ring.pin_stats_rebuilds
                .load(std::sync::atomic::Ordering::Relaxed)
        };
        let first = rebuilds();
        assert_eq!(ring.stats().unwrap().pinned_chunk_count, 1);
        assert_eq!(rebuilds(), first, "poll rescanned the same pins");
        write_secs(&mut ring, "u", 1, 1);
        assert_eq!(ring.stats().unwrap().pinned_chunk_count, 1);
        assert_eq!(
            ring.pin_stats_rebuilds
                .load(std::sync::atomic::Ordering::Relaxed),
            first
        );
    }

    #[test]
    fn pin_stats_keep_shared_chunks_once_and_subtract_before_narrowing() {
        let tmp = TempDir::new().unwrap();
        let mut ring = pressure_ring(&tmp, 10);
        ring.write_closed_chunk("shared", RingChunkKind::Video, 0, u64::MAX, &[1])
            .unwrap();
        for job in ["a", "b"] {
            ring.pin_chunks(job, tmp.path(), vec!["shared".into()], "now")
                .unwrap();
        }
        write_secs(&mut ring, "other", 1, 1);
        drop(ring);
        let ring = pressure_ring(&tmp, 10);
        for job in ["a", "b"] {
            let stats = ring.stats().unwrap();
            assert_eq!(stats.pinned_chunk_count, 1);
            assert_eq!(stats.unpinned_duration_ns(), SEC);
            assert!(stats.pin_duration_pressure(10 * SEC));
            ring.unpin_job(job).unwrap();
        }
        let released = ring.stats().unwrap();
        assert!(!released.pin_duration_pressure(10 * SEC));
        assert_eq!(released.unpinned_secs, u64::MAX / SEC + 1);
    }

    /// Hunter 1: D = 10 s with two 6 s pinned chunks (12 s) leaves at most the newest 1 s
    /// unpinned chunk after every write; the ring must report it until the pins are released.
    #[test]
    fn pinned_duration_over_time_budget_reports_pin_pressure_until_unpinned() {
        let tmp = TempDir::new().expect("temp dir must be created");
        let mut ring = pressure_ring(&tmp, 10);
        write_secs(&mut ring, "p1", 0, 6);
        write_secs(&mut ring, "p2", 6, 6);
        ring.pin_chunks(
            "job-failed",
            tmp.path().join("dest"),
            vec!["p1".to_owned(), "p2".to_owned()],
            "2026-12-04T00:00:00Z",
        )
        .expect("pin must succeed");

        for step in 0..5u64 {
            write_secs(&mut ring, &format!("u{step}"), 12 + step, 1);
            assert_eq!(
                unpinned_ids(&ring),
                vec![format!("u{step}")],
                "only the newest unpinned chunk survives while pins exceed D"
            );
            let st = ring.stats().expect("stats");
            assert_eq!(st.pinned_duration_ns, 12 * SEC, "pinned duration is exact");
            assert_eq!(
                st.unpinned_duration_ns(),
                SEC,
                "one 1 s unpinned chunk remains"
            );
            assert!(
                st.pin_duration_pressure(10 * SEC),
                "12 s pinned > 10 s budget"
            );
        }

        assert!(
            ring.unpin_job("job-failed").expect("unpin"),
            "journal removed"
        );
        let st = ring.stats().expect("stats after unpin");
        assert_eq!(st.pinned_duration_ns, 0, "no pins remain");
        assert_eq!(
            st.unpinned_duration_ns(),
            13 * SEC,
            "former pins count as unpinned"
        );
        assert!(
            !st.pin_duration_pressure(10 * SEC),
            "pressure clears with the pins"
        );
    }

    /// Threshold proof for `>=`: at pinned == D the next write still evicts every earlier
    /// unpinned chunk, while 1 s below D one earlier unpinned second is retained.
    #[test]
    fn pin_pressure_threshold_matches_eviction_at_pinned_equal_to_budget() {
        for (pinned_secs, survivors, pressure) in [(10u64, 1usize, true), (9, 2, false)] {
            let tmp = TempDir::new().expect("temp dir must be created");
            let mut ring = pressure_ring(&tmp, 10);
            write_secs(&mut ring, "p", 0, pinned_secs);
            ring.pin_chunks(
                "job",
                tmp.path().join("dest"),
                vec!["p".to_owned()],
                "2026-12-04T00:00:00Z",
            )
            .expect("pin must succeed");
            for step in 0..4u64 {
                write_secs(&mut ring, &format!("u{step}"), pinned_secs + step, 1);
            }
            assert_eq!(
                unpinned_ids(&ring).len(),
                survivors,
                "pinned {pinned_secs} s of D = 10 s keeps {survivors} unpinned chunk(s)"
            );
            let st = ring.stats().expect("stats");
            assert_eq!(st.pinned_duration_ns, pinned_secs * SEC, "pinned duration");
            assert_eq!(
                st.pin_duration_pressure(10 * SEC),
                pressure,
                "threshold at D"
            );
        }
    }

    #[test]
    fn pin_pressure_needs_a_positive_time_budget_and_a_pin() {
        let none = super::RingStoreStats {
            total_duration_ns: 50 * SEC,
            ..super::RingStoreStats::default()
        };
        assert!(!none.pin_duration_pressure(10 * SEC), "no pinned chunk");
        let pinned = super::RingStoreStats {
            pinned_chunk_count: 1,
            pinned_duration_ns: 50 * SEC,
            total_duration_ns: 50 * SEC,
            ..super::RingStoreStats::default()
        };
        assert!(!pinned.pin_duration_pressure(0), "D = 0 has no time budget");
        assert!(pinned.pin_duration_pressure(50 * SEC), "pinned == D");
    }

    #[test]
    fn append_close_evict_and_pin_protection_work_deterministically() {
        let tmp = TempDir::new().expect("temp dir must be created");
        let policy = RingBudgetPolicy {
            max_ring_bytes: 200,
            max_ring_duration_ns: 1_000_000_000,
            min_free_disk_bytes: 1_000,
        };
        let disk = MockDiskProvider::new(100_000, 200_000);
        let mut ring = RingStore::open_with_disk_provider(tmp.path(), policy, disk.clone())
            .expect("ring store open must succeed");

        let (c1, _) = ring
            .write_closed_chunk("c1", RingChunkKind::Video, 100, 100_000_000, &[1u8; 80])
            .expect("write c1");
        assert_eq!(c1.status, RingChunkStatus::Closed, "c1 must be closed");
        assert_eq!(c1.bytes, 80, "c1 byte count must equal 80");
        assert!(c1.sha256.is_some(), "closed chunk must record sha256");

        let (c2, evicted) = ring
            .write_closed_chunk("c2", RingChunkKind::Logcat, 200, 100_000_000, &[2u8; 80])
            .expect("write c2 must succeed");
        assert_eq!(c2.bytes, 80, "c2 byte count must equal 80");
        assert!(evicted.is_empty(), "budget not yet exceeded");

        // Pin c1 durably before writing c3 which exceeds 200 bytes.
        ring.pin_chunks(
            "job-1",
            tmp.path().join("dest"),
            vec!["c1".to_owned()],
            "2026-11-22T12:00:00Z",
        )
        .expect("pinning c1 must succeed");

        let (_c3, evicted) = ring
            .write_closed_chunk("c3", RingChunkKind::Video, 300, 100_000_000, &[3u8; 80])
            .expect("write c3 should evict unpinned c2 and keep pinned c1");
        assert_eq!(
            evicted,
            vec!["c2".to_owned()],
            "c2 must be evicted while pinned c1 is preserved"
        );
        assert_eq!(
            ring.read_chunk("c1")
                .expect("pinned c1 must remain readable"),
            vec![1u8; 80],
            "pinned c1 bytes must remain intact"
        );

        // Simulate low disk pressure -> StoragePressureStop without evicting c1 or c3.
        disk.set_available(500);
        let err = ring
            .write_closed_chunk("c4", RingChunkKind::Input, 400, 10_000_000, &[4u8; 10])
            .expect_err("low disk space must trigger StoragePressureStop");
        assert!(
            matches!(err, StorageError::StoragePressureStop { .. }),
            "expected StoragePressureStop, got {err:?}"
        );
        assert_eq!(
            ring.discontinuities().len(),
            1,
            "StoragePressureStop must record a discontinuity event"
        );
        assert!(
            ring.chunk_path("c1").is_some() && ring.chunk_path("c3").is_some(),
            "existing chunks must not be evicted on storage pressure"
        );
    }
}

#[cfg(test)]
#[path = "ring_r2_tests.rs"]
mod r2_tests;

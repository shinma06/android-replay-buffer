//! Log-timeline WORM read cache (`OpenedBundleCache`) on a bundle with real display frames.
//!
//! A 50,000-row bundle with 1,200 frame rows is paged to the end the way the IDE streams it
//! (`timeline.query_logs`, 2,500 rows per page), once through a freshly opened reader per page
//! and once through [`open_bundle_cached`]. The test proves:
//! 1. every page of both walks is identical, with zero duplicate and zero missing rows,
//! 2. pages 2.. are cache hits (manifest, connection, frames and unfiltered counts are not read
//!    again),
//! 3. a changed `manifest.json` / `timeline.sqlite` (touched, resized, replaced) drops the entry,
//!    the least recently used bundle is evicted beyond [`MAX_OPENED_BUNDLES`], and legacy
//!    schema 3/4 folders bypass the cache,
//! 4. the measured time per page (printed with `--nocapture`).
//!
//! It also pins when a cached bundle lets go of its `timeline.sqlite` handle (a directory with an
//! open file cannot be deleted or renamed on Windows): the periodic [`IdleReaper`] after the idle
//! time with no access, files that vanished (S1), the GC pause guard (S2), and the real daemon
//! path `timeline.query_logs` → `bundle.close` / `bundle.trash` / `bundle.forget` / `bundle.gc`
//! (S3, S4), which runs on Linux, macOS and Windows alike.
//!
//! The cache counters are process-wide, so every scenario holds `SERIAL`.

use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime};

use arb_core::bundle::{
    BundleKind, DeviceInfo, EpochSpan, FrameRecord, LogCompleteness, LogRecord, LogcatStreamMeta,
    Provenance, RecordBucket, RequestedWindow, StreamStatus, StreamsSummary, UnanchoredSummary,
    VideoStreamMeta,
};
use arb_core::time::{TimeAlignment, TimestampSemantics, UncertaintyReason};
use arb_os::ipc::{DEFAULT_MAX_IPC_LINE_BYTES, LocalIpcStream, read_frame_line, write_frame_line};
use arb_os::paths::ArbPaths;
use arb_storage::bundle_io::{
    BundleReader, MediaPayload, V2BundleDraft, V2BundleWriter, open_bundle,
};
use arbd::inspect_export::{
    IDLE_RELEASE, IdleReaper, MAX_OPENED_BUNDLES, OpenedBundleCache, OpenedBundleCacheStats,
    open_bundle_cached, opened_bundle_cache_len, opened_bundle_cache_stats, query_log_response,
    release_opened_bundles,
};
use arbd::protocol::{TimelineLogsResponse, TimelineQueryParams};
use arbd::{DaemonConfig, DaemonServer};
use serde_json::{Value, json};
use tempfile::TempDir;

const ROWS: u64 = 50_000;
const FRAMES: u64 = 1_200;
const PAGE: usize = 2_500;
const BASE_BT_NS: i64 = 100_000_000_000;
const STEP_NS: i64 = 1_000_000;
const TARGET_PKG: &str = "com.example.target";

static SERIAL: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    SERIAL
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn is_unanchored(seq: u64) -> bool {
    seq.is_multiple_of(50)
}

fn log_row(seq: u64) -> LogRecord {
    let offset = i64::try_from(seq).expect("seq fits i64") * STEP_NS;
    let bt_ns = BASE_BT_NS + offset;
    let target = seq.is_multiple_of(3);
    let (bucket, alignment, boot_id) = if is_unanchored(seq) {
        (
            RecordBucket::Unanchored,
            TimeAlignment::Unanchored {
                pc_ingest_cont_ns: bt_ns,
                reason: UncertaintyReason::NoClockAnchor,
            },
            None,
        )
    } else {
        (
            RecordBucket::Main,
            TimeAlignment::Anchored {
                boot_id: "boot-1".to_owned(),
                boottime_ns: bt_ns,
                half_width_ns: 1_000,
                semantics: TimestampSemantics::LogcatHeaderWall,
            },
            Some("boot-1".to_owned()),
        )
    };
    LogRecord {
        seq,
        header_epoch_ns: boot_id.as_ref().map(|_| 1_730_000_000_000_000_000 + offset),
        device_read_boottime_ns: boot_id.as_ref().map(|_| bt_ns),
        boot_id,
        pc_ingest_cont_ns: bt_ns,
        alignment,
        bucket,
        level: Some(["V", "D", "I", "W", "E"][usize::try_from(seq % 5).expect("fits")].to_owned()),
        tag: Some(format!("Tag{}", seq % 7)),
        pid: Some(if target { 5100 } else { 6200 }),
        tid: Some(if target { 5100 } else { 6200 }),
        uid: Some(if target { 10_200 } else { 10_300 }),
        package_name: Some(
            if target {
                TARGET_PKG
            } else {
                "com.example.other"
            }
            .to_owned(),
        ),
        message: format!("row {seq} ログ payload number {seq}"),
    }
}

fn frame_row(index: u64) -> FrameRecord {
    let span = ROWS * u64::try_from(STEP_NS).expect("positive step");
    let bt_ns = BASE_BT_NS + i64::try_from(index * (span / FRAMES)).expect("fits i64");
    FrameRecord {
        frame_index: index,
        boot_id: "boot-1".to_owned(),
        pts_device_mono_ns: bt_ns,
        pc_ingest_cont_ns: bt_ns,
        alignment: TimeAlignment::Anchored {
            boot_id: "boot-1".to_owned(),
            boottime_ns: bt_ns,
            half_width_ns: 1_000,
            semantics: TimestampSemantics::VideoEncoderInputEstimate,
        },
        is_keyframe: index.is_multiple_of(30),
        gop_id: index / 30,
        mp4_sample_offset: 32 + index * 128,
        mp4_sample_size: 128,
    }
}

fn write_bundle(dir: &Path, bundle_id: &str, rows: u64, frames: u64) {
    let logs: Vec<LogRecord> = (1..=rows).map(log_row).collect();
    let unanchored = logs
        .iter()
        .filter(|l| l.bucket == RecordBucket::Unanchored)
        .count();
    let draft = V2BundleDraft {
        memo: None,
        bundle_kind: BundleKind::Full,
        bundle_id: bundle_id.to_owned(),
        created_at_utc: "2026-12-06T00:00:00Z".to_owned(),
        provenance: Provenance::Original,
        device: DeviceInfo {
            serial: "emu".to_owned(),
            model: "Pixel".to_owned(),
            api_level: 34,
            is_emulator: true,
        },
        requested_window: RequestedWindow::RealElapsedSec {
            post_roll_ms: 0,
            actual_post_roll_ms: 0,
            post_roll_truncated: false,
            duration_sec: 30,
            trigger_pc_wall_utc: "2026-12-06T00:00:00Z".to_owned(),
        },
        epochs: vec![EpochSpan {
            boot_id: "boot-1".to_owned(),
            start_boottime_ns: BASE_BT_NS,
            end_boottime_ns: BASE_BT_NS + i64::try_from(ROWS + 1).expect("fits") * STEP_NS,
        }],
        streams: StreamsSummary {
            video: (frames > 0).then_some(VideoStreamMeta {
                status: StreamStatus::Present,
                frame_count: frames,
                tail_may_be_incomplete: false,
                semantics: TimestampSemantics::VideoEncoderInputEstimate,
                display_width: None,
                display_height: None,
                carried_in: None,
            }),
            audio: None,
            logcat: Some(LogcatStreamMeta {
                carried_inputs: Vec::new(),
                initial_screen: None,
                dropped_count: None,
                status: StreamStatus::Present,
                completeness: LogCompleteness::VerifiedNoOverflow,
                overflow_events: 0,
                tail_may_be_incomplete: false,
            }),
            input: None,
        },
        unanchored_summary: UnanchoredSummary {
            included_count: u64::try_from(unanchored).expect("fits"),
            truncated_count: 0,
        },
        video_mp4: (frames > 0).then(|| MediaPayload::Bytes(b"fake-mp4-data".to_vec())),
        audio_m4a: None,
        share_mp4: None,
        frames: (0..frames).map(frame_row).collect(),
        discontinuities: Vec::new(),
        logs,
        taps: Vec::new(),
        host_clock_anchor: None,
        device_clock_offset: None,
        clock_anchors: Vec::new(),
    };
    V2BundleWriter::write(dir, bundle_id, &draft).expect("write bundle");
}

fn params(dir: &Path, after_seq: Option<u64>) -> TimelineQueryParams {
    TimelineQueryParams {
        min_level: None,
        exclude_tags: None,
        tail: false,
        whole_word: false,
        cursor: None,
        bundle_id_or_path: dir.to_string_lossy().into_owned(),
        bucket: None,
        start_ns: None,
        end_ns: None,
        after_seq,
        limit: Some(PAGE),
        start_frame: None,
        end_frame: None,
        start_offset_ms: None,
        end_offset_ms: None,
        package: None,
        tag: None,
        level: None,
        keyword: None,
    }
}

type Open = fn(&Path) -> Arc<dyn BundleReader>;
type Shape = (&'static str, fn(&mut TimelineQueryParams));

fn open_fresh(dir: &Path) -> Arc<dyn BundleReader> {
    Arc::from(open_bundle(dir).expect("open bundle"))
}

fn open_cache(dir: &Path) -> Arc<dyn BundleReader> {
    open_bundle_cached(dir).expect("open cached bundle")
}

/// Pages a query to the end like the IDE does, opening the bundle on every request.
fn walk(
    dir: &Path,
    open: Open,
    shape: impl Fn(&mut TimelineQueryParams),
) -> (Vec<TimelineLogsResponse>, Vec<Duration>) {
    let (mut pages, mut times) = (Vec::new(), Vec::new());
    let mut cursor = None;
    loop {
        let mut p = params(dir, cursor);
        shape(&mut p);
        let started = Instant::now();
        let reader = open(dir);
        let page = query_log_response(reader.as_ref(), None, &p, PAGE).expect("query page");
        times.push(started.elapsed());
        cursor = page
            .next_cursor
            .as_ref()
            .map(|c| c.parse().expect("cursor"));
        let done = !page.has_more;
        pages.push(page);
        if done {
            return (pages, times);
        }
    }
}

fn seqs(pages: &[TimelineLogsResponse]) -> Vec<u64> {
    pages
        .iter()
        .flat_map(|p| p.logs.iter().map(|r| r.record.seq))
        .collect()
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1_000.0
}

fn mean_ms(times: &[Duration]) -> f64 {
    ms(times.iter().sum::<Duration>()) / f64::from(u32::try_from(times.len()).expect("fits").max(1))
}

fn delta(before: OpenedBundleCacheStats) -> OpenedBundleCacheStats {
    let now = opened_bundle_cache_stats();
    OpenedBundleCacheStats {
        hits: now.hits - before.hits,
        loads: now.loads - before.loads,
        frame_loads: now.frame_loads - before.frame_loads,
        count_queries: now.count_queries - before.count_queries,
        invalidations: now.invalidations - before.invalidations,
    }
}

fn bundle_dir(tmp: &TempDir, name: &str) -> PathBuf {
    tmp.path().join(name)
}

#[test]
fn cached_pages_match_fresh_reads_and_skip_the_fixed_per_page_costs() {
    let _serial = serial();
    release_opened_bundles();
    let tmp = TempDir::new().expect("tempdir");
    let dir = bundle_dir(&tmp, "big");
    write_bundle(&dir, "big", ROWS, FRAMES);

    // Baseline: what every page cost before the cache.
    let (fresh_pages, fresh_times) = walk(&dir, open_fresh, |_| {});
    let before = opened_bundle_cache_stats();
    let (cached_pages, cached_times) = walk(&dir, open_cache, |_| {});
    let used = delta(before);

    // 1. identical responses, zero duplicates, zero gaps.
    assert_eq!(
        cached_pages, fresh_pages,
        "cached walk must equal fresh walk"
    );
    let all = seqs(&cached_pages);
    assert_eq!(all, (1..=ROWS).collect::<Vec<_>>(), "no gap, no duplicate");
    assert_eq!(all.iter().collect::<BTreeSet<_>>().len(), all.len());
    let first = &cached_pages[0];
    assert_eq!(first.total_matched, usize::try_from(ROWS).expect("fits"));
    assert_eq!(
        first.unanchored_count,
        usize::try_from(ROWS / 50).expect("fits")
    );
    assert!(
        cached_pages
            .iter()
            .flat_map(|p| &p.logs)
            .any(|r| r.frame_index.is_some() && r.offset_ms.is_some()),
        "frame-backed rows must carry frame_index/offset_ms"
    );

    // 2. one cold load, every later page a hit; frames and COUNT(*) never re-read.
    let pages = u64::try_from(cached_pages.len()).expect("fits");
    assert_eq!(pages, ROWS / u64::try_from(PAGE).expect("fits"));
    assert_eq!(used.loads, 1, "{used:?}");
    assert_eq!(used.frame_loads, 1, "{used:?}");
    assert_eq!(used.count_queries, 3, "{used:?}");
    assert_eq!(used.hits, pages - 1, "{used:?}");
    assert_eq!(used.invalidations, 0, "{used:?}");

    // 4. measured cost per page.
    let fresh_rest = mean_ms(&fresh_times[1..]);
    let cached_rest = mean_ms(&cached_times[1..]);
    println!(
        "[opened-bundle-cache] rows={ROWS} frames={FRAMES} page={PAGE} pages={pages}\n\
         [opened-bundle-cache] fresh  : first={:.2} ms, pages 2.. mean={fresh_rest:.2} ms, total={:.1} ms\n\
         [opened-bundle-cache] cached : first={:.2} ms, pages 2.. mean={cached_rest:.2} ms, total={:.1} ms\n\
         [opened-bundle-cache] pages 2.. speedup x{:.1}",
        ms(fresh_times[0]),
        ms(fresh_times.iter().sum()),
        ms(cached_times[0]),
        ms(cached_times.iter().sum()),
        fresh_rest / cached_rest.max(f64::EPSILON),
    );

    // Filtered, tail, frame-range and bucket queries stay identical through the cache.
    let shapes: [Shape; 6] = [
        ("tag", |p| p.tag = Some("tag3".to_owned())),
        ("keyword", |p| p.keyword = Some("number 4".to_owned())),
        ("package", |p| p.package = Some(TARGET_PKG.to_owned())),
        ("min_level", |p| p.min_level = Some("W".to_owned())),
        ("frames", |p| {
            p.start_frame = Some(100);
            p.end_frame = Some(900);
        }),
        ("offset", |p| {
            p.start_offset_ms = Some(2_000);
            p.end_offset_ms = Some(30_000);
        }),
    ];
    for (name, shape) in shapes {
        let (fresh, _) = walk(&dir, open_fresh, shape);
        let (cached, _) = walk(&dir, open_cache, shape);
        assert_eq!(
            cached, fresh,
            "filtered `{name}` walk differs through the cache"
        );
        assert!(!seqs(&cached).is_empty(), "`{name}` matched nothing");
    }
    let mut tail_params = params(&dir, None);
    tail_params.tail = true;
    tail_params.limit = Some(100);
    let tail = |open: Open| {
        let reader = open(&dir);
        query_log_response(reader.as_ref(), None, &tail_params, 100).expect("tail")
    };
    assert_eq!(tail(open_cache), tail(open_fresh));
    for bucket in [RecordBucket::Main, RecordBucket::Unanchored] {
        let page = |open: Open| {
            let reader = open(&dir);
            query_log_response(reader.as_ref(), Some(bucket), &params(&dir, None), PAGE)
                .expect("bucket page")
        };
        assert_eq!(page(open_cache), page(open_fresh), "{bucket:?}");
    }

    release_opened_bundles();
}

#[test]
fn changed_files_invalidate_the_entry_and_never_serve_stale_rows() {
    let _serial = serial();
    release_opened_bundles();
    let tmp = TempDir::new().expect("tempdir");
    let dir = bundle_dir(&tmp, "volatile");
    write_bundle(&dir, "volatile", 3_000, 60);

    let total = |reader: &Arc<dyn BundleReader>| {
        query_log_response(reader.as_ref(), None, &params(&dir, None), PAGE)
            .expect("page")
            .total_matched
    };
    let before = opened_bundle_cache_stats();
    drop(open_cache(&dir));
    drop(open_cache(&dir));
    let warm = delta(before);
    assert_eq!((warm.loads, warm.hits, warm.invalidations), (1, 1, 0));

    // A newer modification time alone is a different file identity.
    let timeline = dir.join("timeline.sqlite");
    let touched = OpenOptions::new()
        .write(true)
        .open(&timeline)
        .expect("open for touch");
    touched
        .set_modified(SystemTime::now() + Duration::from_secs(5))
        .expect("set mtime");
    drop(touched);
    let before = opened_bundle_cache_stats();
    let reader = open_cache(&dir);
    let touched_stats = delta(before);
    assert_eq!(
        (touched_stats.loads, touched_stats.invalidations),
        (1, 1),
        "{touched_stats:?}"
    );
    assert_eq!(total(&reader), 3_000);
    drop(reader);

    // A different size (manifest rewritten with a trailing newline) reloads as well.
    let manifest = dir.join("manifest.json");
    let mut bytes = fs::read(&manifest).expect("read manifest");
    bytes.push(b'\n');
    fs::write(&manifest, &bytes).expect("rewrite manifest");
    let before = opened_bundle_cache_stats();
    let reader = open_cache(&dir);
    let resized = delta(before);
    assert_eq!(
        (resized.loads, resized.invalidations),
        (1, 1),
        "{resized:?}"
    );
    assert_eq!(total(&reader), 3_000);
    drop(reader);

    // Replacing the bundle contents in place (different rows and frames) is never served stale.
    let other = bundle_dir(&tmp, "replacement");
    write_bundle(&other, "replacement", 1_000, 0);
    for name in ["timeline.sqlite", "manifest.json"] {
        fs::write(
            dir.join(name),
            fs::read(other.join(name)).expect("read replacement"),
        )
        .expect("replace in place");
    }
    let before = opened_bundle_cache_stats();
    let reader = open_cache(&dir);
    let replaced = delta(before);
    assert_eq!(
        (replaced.loads, replaced.invalidations),
        (1, 1),
        "{replaced:?}"
    );
    assert_eq!(total(&reader), 1_000, "stale 3,000-row snapshot served");
    assert!(reader.display_frames_shared().expect("frames").is_empty());
    drop(reader);

    release_opened_bundles();
    fs::remove_dir_all(&dir).expect("remove bundle after releasing handles");
    assert!(
        open_bundle_cached(&dir).is_err(),
        "a removed bundle must fail like a fresh open, not answer from the cache"
    );
    assert!(open_bundle(&dir).is_err());
}

#[test]
fn the_cache_is_bounded_and_legacy_bundles_bypass_it() {
    let _serial = serial();
    release_opened_bundles();
    let tmp = TempDir::new().expect("tempdir");
    let dirs: Vec<PathBuf> = (0..=MAX_OPENED_BUNDLES)
        .map(|i| {
            let dir = bundle_dir(&tmp, &format!("b{i}"));
            write_bundle(&dir, &format!("b{i}"), 200, 10);
            dir
        })
        .collect();

    let before = opened_bundle_cache_stats();
    for dir in &dirs {
        drop(open_cache(dir));
    }
    let filled = delta(before);
    assert_eq!(filled.loads, u64::try_from(dirs.len()).expect("fits"));
    assert_eq!(filled.hits, 0);

    // The newest MAX entries stay; the oldest was evicted and loads again.
    let before = opened_bundle_cache_stats();
    drop(open_cache(&dirs[MAX_OPENED_BUNDLES]));
    assert_eq!(delta(before).hits, 1);
    let before = opened_bundle_cache_stats();
    drop(open_cache(&dirs[0]));
    let evicted = delta(before);
    assert_eq!((evicted.loads, evicted.hits), (1, 0), "{evicted:?}");

    // Legacy schema 4 folders are read-only snapshots that never enter the cache.
    let legacy = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../../fixtures/legacy-schema4/replay-trim-parity")
        .join("replay-20240101-000000-manual-feedface");
    let before = opened_bundle_cache_stats();
    let cached = query_log_response(
        open_cache(&legacy).as_ref(),
        None,
        &params(&legacy, None),
        PAGE,
    )
    .expect("legacy cached");
    let fresh = query_log_response(
        open_fresh(&legacy).as_ref(),
        None,
        &params(&legacy, None),
        PAGE,
    )
    .expect("legacy fresh");
    assert_eq!(cached, fresh);
    assert_eq!(delta(before), OpenedBundleCacheStats::default());

    release_opened_bundles();
}

// ---------------------------------------------------------------------------------------------
// When does a cached bundle let go of its files?
// ---------------------------------------------------------------------------------------------

/// Polls `done` until it holds or `within` elapses.
fn wait_until(within: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + within;
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    done()
}

/// A dedicated cache so a short idle time never disturbs the daemon-wide one.
fn short_lived_cache(idle: Duration) -> Arc<OpenedBundleCache> {
    Arc::new(OpenedBundleCache::new(idle))
}

#[test]
fn idle_release_follows_an_injected_clock() {
    let _serial = serial();
    let tmp = TempDir::new().expect("tempdir");
    let dir = bundle_dir(&tmp, "idle");
    write_bundle(&dir, "idle", 200, 10);
    let cache = OpenedBundleCache::new(IDLE_RELEASE);

    let before_open = Instant::now();
    drop(cache.open(&dir).expect("open"));
    assert_eq!(cache.len(), 1);

    let almost = before_open + IDLE_RELEASE.saturating_sub(Duration::from_secs(1));
    assert_eq!(cache.release_idle(almost), 0, "not idle long enough yet");
    assert_eq!(cache.len(), 1);
    let past = Instant::now() + IDLE_RELEASE;
    assert_eq!(cache.release_idle(past), 1, "idle for the full time");
    assert!(cache.is_empty());
}

#[test]
fn the_reaper_releases_an_idle_bundle_without_any_request() {
    let _serial = serial();
    let tmp = TempDir::new().expect("tempdir");
    let dir = bundle_dir(&tmp, "reaped");
    write_bundle(&dir, "reaped", 200, 10);
    let cache = short_lived_cache(Duration::from_millis(150));
    let sweeper = IdleReaper::spawn(Arc::clone(&cache), Duration::from_millis(20)).expect("spawn");

    let reader = cache.open(&dir).expect("open");
    let weak = Arc::downgrade(&reader);
    drop(reader);
    assert_eq!(cache.len(), 1);
    assert!(weak.upgrade().is_some(), "the cache keeps the bundle open");

    // No further access: only the sweeper thread can drop it.
    assert!(
        wait_until(Duration::from_secs(10), || cache.is_empty()),
        "an idle entry must be released by the sweeper without another request"
    );
    assert!(
        wait_until(Duration::from_secs(5), || weak.upgrade().is_none()),
        "the SQLite connection must be closed with the entry"
    );
    // Windows refuses this while `timeline.sqlite` is still open.
    fs::remove_dir_all(&dir)
        .expect("an idle bundle must be deletable without release_opened_bundles");
    sweeper.stop();
}

#[test]
fn stopping_the_reaper_is_immediate_and_leaves_no_thread_behind() {
    let _serial = serial();
    let cache = short_lived_cache(IDLE_RELEASE);
    let sweeper = IdleReaper::spawn(Arc::clone(&cache), Duration::from_secs(3_600)).expect("spawn");
    assert_eq!(Arc::strong_count(&cache), 2, "the thread holds the cache");
    let started = Instant::now();
    sweeper.stop();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "stop must wake the sleeping thread, not wait out the interval"
    );
    assert_eq!(
        Arc::strong_count(&cache),
        1,
        "the thread has exited and dropped the cache"
    );

    // Dropping the handle stops it as well.
    let sweeper = IdleReaper::spawn(Arc::clone(&cache), Duration::from_secs(3_600)).expect("spawn");
    drop(sweeper);
    assert_eq!(Arc::strong_count(&cache), 1);
}

#[test]
fn an_entry_whose_files_vanished_is_dropped_by_the_reaper_and_by_the_next_open() {
    let _serial = serial();
    let tmp = TempDir::new().expect("tempdir");
    let dir = bundle_dir(&tmp, "vanishing");
    write_bundle(&dir, "vanishing", 200, 10);
    let cache = short_lived_cache(IDLE_RELEASE);
    let sweeper = IdleReaper::spawn(Arc::clone(&cache), Duration::from_millis(20)).expect("spawn");

    let reader = cache.open(&dir).expect("open");
    let weak = Arc::downgrade(&reader);
    drop(reader);
    assert_eq!(cache.len(), 1);

    // `manifest.json` is not held open, so this works on every OS: the entry no longer matches
    // the files on disk and the sweeper drops it long before the idle time.
    fs::remove_file(dir.join("manifest.json")).expect("remove manifest");
    assert!(
        wait_until(Duration::from_secs(10), || cache.is_empty()),
        "a vanished bundle must not keep its handle"
    );
    assert!(wait_until(Duration::from_secs(5), || weak
        .upgrade()
        .is_none()));
    sweeper.stop();
    assert!(
        cache.open(&dir).is_err(),
        "the bundle is gone, like a fresh open"
    );
}

/// Deleting a directory whose `timeline.sqlite` is open is only possible on POSIX; on Windows
/// the handle must be released first (the tests above and the daemon tests below).
#[cfg(unix)]
#[test]
fn a_directory_deleted_or_renamed_from_outside_is_released() {
    let _serial = serial();
    let tmp = TempDir::new().expect("tempdir");
    let cache = short_lived_cache(IDLE_RELEASE);

    // Deleted: the next open (any spelling of the path) drops the entry although the path can no
    // longer be canonicalised.
    let gone = bundle_dir(&tmp, "gone");
    write_bundle(&gone, "gone", 200, 10);
    let reader = cache.open(&gone).expect("open");
    let weak = Arc::downgrade(&reader);
    drop(reader);
    assert_eq!(cache.len(), 1);
    fs::remove_dir_all(&gone).expect("delete behind the cache");
    assert!(cache.open(&gone).is_err());
    assert!(
        cache.is_empty(),
        "the dead entry must be dropped, not kept open"
    );
    assert!(weak.upgrade().is_none(), "its connection must be closed");

    // Renamed: an unrelated request for another bundle notices the old path vanished.
    let moved = bundle_dir(&tmp, "moved");
    let other = bundle_dir(&tmp, "other");
    write_bundle(&moved, "moved", 200, 10);
    write_bundle(&other, "other", 200, 10);
    drop(cache.open(&moved).expect("open moved"));
    fs::rename(&moved, bundle_dir(&tmp, "renamed")).expect("rename behind the cache");
    assert!(cache.open(&moved).is_err());
    assert!(cache.is_empty());

    // Deleted and nobody asks again: the sweeper alone releases it.
    let lone = bundle_dir(&tmp, "lone");
    write_bundle(&lone, "lone", 200, 10);
    let sweeper = IdleReaper::spawn(Arc::clone(&cache), Duration::from_millis(20)).expect("spawn");
    drop(cache.open(&lone).expect("open lone"));
    assert_eq!(cache.len(), 1);
    fs::remove_dir_all(&lone).expect("delete lone");
    assert!(wait_until(Duration::from_secs(10), || cache.is_empty()));
    sweeper.stop();
}

#[test]
fn release_path_drops_only_that_bundle() {
    let _serial = serial();
    let tmp = TempDir::new().expect("tempdir");
    let (a, b) = (bundle_dir(&tmp, "a"), bundle_dir(&tmp, "b"));
    write_bundle(&a, "a", 200, 10);
    write_bundle(&b, "b", 200, 10);
    let cache = short_lived_cache(IDLE_RELEASE);
    drop(cache.open(&a).expect("open a"));
    drop(cache.open(&b).expect("open b"));
    assert_eq!(cache.len(), 2);
    cache.release_path(&a);
    assert_eq!(cache.len(), 1);
    let before = opened_bundle_cache_stats();
    drop(cache.open(&b).expect("b is still cached"));
    assert_eq!(delta(before).hits, 1);
    cache.release_path(&b);
    assert!(cache.is_empty());
}

#[test]
fn a_gc_pause_keeps_the_cache_empty_and_nests() {
    let _serial = serial();
    let tmp = TempDir::new().expect("tempdir");
    let dir = bundle_dir(&tmp, "gc");
    write_bundle(&dir, "gc", 600, 10);
    let cache = short_lived_cache(IDLE_RELEASE);
    drop(cache.open(&dir).expect("open"));
    assert_eq!(cache.len(), 1);

    let outer = cache.pause_for_gc();
    assert!(cache.is_empty(), "taking the guard releases everything");
    let inner = cache.pause_for_gc();

    // A trashed bundle can still be queried while GC runs: it is answered without being cached,
    // with exactly the rows a fresh reader returns.
    let reader = cache.open(&dir).expect("uncached read while paused");
    let page = query_log_response(reader.as_ref(), None, &params(&dir, None), PAGE).expect("page");
    let fresh = query_log_response(open_fresh(&dir).as_ref(), None, &params(&dir, None), PAGE)
        .expect("fresh page");
    assert_eq!(page, fresh);
    let weak = Arc::downgrade(&reader);
    drop(reader);
    assert!(cache.is_empty(), "nothing may be inserted while paused");
    assert!(
        weak.upgrade().is_none(),
        "the uncached reader holds no handle after the request"
    );

    drop(outer);
    drop(cache.open(&dir).expect("still paused by the inner guard"));
    assert!(cache.is_empty(), "guards nest: one live guard is enough");
    drop(inner);
    drop(cache.open(&dir).expect("open after every guard dropped"));
    assert_eq!(
        cache.len(),
        1,
        "caching resumes once the last guard is gone"
    );
}

// ---------------------------------------------------------------------------------------------
// Real daemon path (S3, S4): runs on every OS, no skip.
// ---------------------------------------------------------------------------------------------

struct Rpc {
    reader: BufReader<LocalIpcStream>,
    writer: LocalIpcStream,
    next_id: u64,
}

impl Rpc {
    fn connect(endpoint: &Path) -> Self {
        let stream = LocalIpcStream::connect(endpoint).expect("IPC connect");
        let writer = stream.try_clone().expect("IPC try_clone");
        Self {
            reader: BufReader::new(stream),
            writer,
            next_id: 1,
        }
    }

    fn call(&mut self, method: &str, params: &Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0", "id": id, "method": method, "params": params,
        }))
        .expect("serialize request");
        write_frame_line(&mut self.writer, &line, DEFAULT_MAX_IPC_LINE_BYTES).expect("write");
        self.writer.drain().expect("drain");
        let raw = read_frame_line(&mut self.reader, DEFAULT_MAX_IPC_LINE_BYTES)
            .expect("read")
            .expect("response line");
        let resp: Value = serde_json::from_str(&raw).expect("parse response");
        assert!(resp.get("error").is_none(), "`{method}` failed: {resp}");
        resp.get("result").cloned().unwrap_or(Value::Null)
    }

    fn query_logs(&mut self, bundle_id: &str) -> Value {
        self.call(
            "timeline.query_logs",
            &json!({ "bundle_id_or_path": bundle_id, "limit": 100 }),
        )
    }

    /// Registers the managed bundle and returns `(bundle_id, lease_id)`.
    fn open(&mut self, dir: &Path) -> (String, String) {
        let opened = self.call(
            "bundle.open",
            &json!({
                "bundle_id_or_path": dir.to_string_lossy(),
                "holder_kind": "cli",
                "holder_pid": std::process::id(),
            }),
        );
        (
            opened["bundle_id"].as_str().expect("bundle_id").to_owned(),
            opened["lease_id"].as_str().expect("lease_id").to_owned(),
        )
    }
}

fn start_daemon(tmp: &TempDir) -> (DaemonServer, PathBuf) {
    let paths = ArbPaths {
        data_dir: tmp.path().join("data"),
        cache_dir: tmp.path().join("cache"),
        runtime_dir: tmp.path().join("run"),
    };
    let managed = paths.data_dir.join("bundles");
    let server = DaemonServer::start(DaemonConfig::new(paths)).expect("start arbd");
    (server, managed)
}

#[test]
fn closing_a_viewer_releases_the_bundle_so_it_can_be_deleted_and_forgotten() {
    let _serial = serial();
    release_opened_bundles();
    let tmp = TempDir::new().expect("tempdir");
    let (server, managed) = start_daemon(&tmp);
    let dir = managed.join("closed-w1");
    write_bundle(&dir, "closed-w1", 400, 20);
    let mut rpc = Rpc::connect(server.endpoint());
    let (bundle_id, lease_id) = rpc.open(&dir);

    assert_eq!(rpc.query_logs(&bundle_id)["total_matched"], 400);
    assert_eq!(opened_bundle_cache_len(), 1, "the query cached the bundle");

    // Studio closes the bundle: the handle goes at once, no idle wait.
    rpc.call("bundle.close", &json!({ "lease_id": lease_id }));
    assert_eq!(
        opened_bundle_cache_len(),
        0,
        "bundle.close releases its entry"
    );

    // The documented manual procedure: delete the files, then forget the catalog row. On Windows
    // this fails with a sharing violation while the handle is still open.
    fs::remove_dir_all(&dir).expect("a closed bundle must be deletable");
    let forgot = rpc.call("bundle.forget", &json!({ "bundle_id": bundle_id }));
    assert_eq!(forgot["forgotten_bundle_ids"], json!([bundle_id]));
    server.shutdown();
}

#[test]
fn trash_then_gc_purges_a_bundle_that_was_just_queried_through_the_cache() {
    let _serial = serial();
    release_opened_bundles();
    let tmp = TempDir::new().expect("tempdir");
    let (server, managed) = start_daemon(&tmp);
    let dir = managed.join("purged-w1");
    write_bundle(&dir, "purged-w1", 400, 20);
    let mut rpc = Rpc::connect(server.endpoint());
    let (bundle_id, lease_id) = rpc.open(&dir);
    rpc.call("bundle.close", &json!({ "lease_id": lease_id }));

    // 1. query -> cached -> trash releases it.
    assert_eq!(rpc.query_logs(&bundle_id)["total_matched"], 400);
    assert_eq!(opened_bundle_cache_len(), 1);
    rpc.call("bundle.trash", &json!({ "bundle_id": bundle_id }));
    assert_eq!(
        opened_bundle_cache_len(),
        0,
        "bundle.trash releases its entry"
    );

    // 2. a trashed bundle can still be queried: this refills the cache right before GC.
    assert_eq!(rpc.query_logs(&bundle_id)["total_matched"], 400);
    assert_eq!(opened_bundle_cache_len(), 1);

    // 3. GC must delete the directory, handle or not (Windows would fail the rename/delete).
    let gc = rpc.call("bundle.gc", &json!({ "ignore_grace": true }));
    assert_eq!(gc["purged_bundle_ids"], json!([bundle_id]), "{gc}");
    assert_eq!(gc["failed"], json!([]), "{gc}");
    assert!(!dir.exists(), "the purged bundle directory must be gone");
    assert_eq!(opened_bundle_cache_len(), 0);

    // 4. the pause ended with the request: caching works for the next bundle.
    let next = managed.join("after-gc-w1");
    write_bundle(&next, "after-gc-w1", 100, 5);
    let (next_id, next_lease) = rpc.open(&next);
    assert_eq!(rpc.query_logs(&next_id)["total_matched"], 100);
    assert_eq!(
        opened_bundle_cache_len(),
        1,
        "GC must not leave the cache paused"
    );
    rpc.call("bundle.close", &json!({ "lease_id": next_lease }));
    server.shutdown();
    assert_eq!(
        opened_bundle_cache_len(),
        0,
        "a stopped daemon holds no bundle open"
    );
}

/// Deleting a cached directory from outside is POSIX-only (Windows would refuse it).
#[cfg(unix)]
#[test]
fn forgetting_a_missing_bundle_releases_its_cached_handle() {
    let _serial = serial();
    release_opened_bundles();
    let tmp = TempDir::new().expect("tempdir");
    let (server, managed) = start_daemon(&tmp);
    let dir = managed.join("forgotten-w1");
    write_bundle(&dir, "forgotten-w1", 300, 10);
    let mut rpc = Rpc::connect(server.endpoint());
    let (bundle_id, lease_id) = rpc.open(&dir);
    rpc.call("bundle.close", &json!({ "lease_id": lease_id }));
    assert_eq!(rpc.query_logs(&bundle_id)["total_matched"], 300);
    assert_eq!(opened_bundle_cache_len(), 1);

    fs::remove_dir_all(&dir).expect("delete behind the daemon");
    let forgot = rpc.call("bundle.forget", &json!({ "all_missing": true }));
    assert_eq!(forgot["forgotten_bundle_ids"], json!([bundle_id]));
    assert_eq!(
        opened_bundle_cache_len(),
        0,
        "bundle.forget releases its entry"
    );
    server.shutdown();
}

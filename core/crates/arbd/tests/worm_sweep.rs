//! WORM sweep (SPEC-02): no RPC modifies a published bundle.
//!
//! A real `arbd` process serves a bundle published by `V2BundleWriter` with real H.264 video,
//! AAC-LC audio, logs, taps, a crash and a gap. The sweep calls **every** RPC that
//! `core/crates/arbd/tests/data/rpc_surface.json` lists (exported from `check-architecture.py`
//! `RPC_SURFACE` by `--emit-rpc-surface`; RS-5 fails while the export is stale) and, after each
//! call, compares the SHA-256 of every file of the bundle tree (relative path + bytes) with the
//! tree as published.
//!
//! - [`WORM_FIXTURES`] declares, for every RPC, how it may touch a published bundle and what it
//!   must answer here. A method in `rpc_surface.json` without a row, a row without a method, and
//!   a row the sweep never calls all fail, so a new RPC cannot ship without declaring its WORM
//!   behaviour.
//! - Only `bundle.gc` may remove a bundle tree, and it is checked to remove it, never to change it.
//! - The daemon runs with a missing `ARB_ADB_PATH`, so the capture, save and device RPCs answer
//!   with business errors and no host device is ever touched.
//! - [`worm_verdict`] is the judgement of every call; its own negative tests prove that a one-byte
//!   change to `manifest.json`, an added sidecar file and a renamed file are each caught.

#![allow(
    clippy::too_many_lines,
    reason = "the sweep reads top to bottom as the RPC sequence, and the fixture lists every stream"
)]

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use arb_core::bundle::{
    AudioStreamMeta, AvOffsetStatus, BundleKind, DeviceInfo, EpochSpan, FrameRecord,
    InputStreamMeta, LogCompleteness, LogRecord, LogcatStreamMeta, Provenance, RecordBucket,
    RequestedWindow, StreamStatus, StreamsSummary, TapRecord, UnanchoredSummary, VideoStreamMeta,
};
use arb_core::gesture::GestureKind;
use arb_core::time::{
    DeviceClockTriple, DiscontinuityEvent, DiscontinuityKind, TimeAlignment, TimestampSemantics,
};
use arb_media::audio::{
    AacMuxInput, AacPacket, build_aac_lc_audio_specific_config, mux_aac_to_m4a,
};
use arb_media::codec::{DecodedFrame, EncodeParams, OpenH264Backend, PixelFormat};
use arb_media::mp4::{Mp4VideoTrack, mux_raw_h264_to_mp4};
use arb_os::ipc::{DEFAULT_MAX_IPC_LINE_BYTES, LocalIpcStream, read_frame_line, write_frame_line};
use arb_os::paths::ArbPaths;
use arb_storage::bundle_io::{ClockAnchorRecord, MediaPayload, V2BundleDraft, V2BundleWriter};
use arbd::error::{
    RPC_ERR_INVALID_PARAMS, RPC_ERR_INVALID_REQUEST, RPC_ERR_METHOD_NOT_FOUND, RPC_ERR_PARSE,
};
use rusty_aac::{AacEncoder, AacEncoderConfig};
use serde_json::{Value, json};
use tempfile::TempDir;

/// `RPC_SURFACE` of `core/scripts/check-architecture.py`, exported by `--emit-rpc-surface`.
const RPC_SURFACE_JSON: &str = include_str!("data/rpc_surface.json");

const SEC_NS: i64 = 1_000_000_000;
const BASE_BT_NS: i64 = 100 * SEC_NS;
const FRAME_STEP_NS: i64 = 33_333_333;
const FRAMES: u64 = 30;
const BOOT: &str = "boot-worm";

/// How an RPC may touch a published bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Worm {
    /// Reads the bundle, or writes only outside it (catalog, cache, a separate output). The
    /// bundle tree stays byte-identical.
    Untouched,
    /// May purge a bundle: its tree is either byte-identical or gone, never modified.
    RemovesOnly,
}

/// What the RPC must answer in this hermetic daemon (no adb, no device).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Expect {
    /// A JSON-RPC result.
    Ok,
    /// A result or a business error (device, capture and save-job RPCs without a device or job).
    /// Never a protocol error: the fixture's params must parse.
    Answer,
}

/// Every RPC, its WORM behaviour and its expected answer. Exhaustive over `rpc_surface.json`.
const WORM_FIXTURES: &[(&str, Worm, Expect)] = &[
    ("system.hello", Worm::Untouched, Expect::Ok),
    ("system.status", Worm::Untouched, Expect::Ok),
    ("config.get", Worm::Untouched, Expect::Ok),
    ("config.update", Worm::Untouched, Expect::Ok),
    ("device.list", Worm::Untouched, Expect::Answer),
    ("bundle.list", Worm::Untouched, Expect::Ok),
    ("bundle.open", Worm::Untouched, Expect::Ok),
    ("bundle.lease_renew", Worm::Untouched, Expect::Ok),
    ("bundle.manifest", Worm::Untouched, Expect::Ok),
    ("timeline.summary", Worm::Untouched, Expect::Ok),
    ("timeline.overview", Worm::Untouched, Expect::Ok),
    ("timeline.query_logs", Worm::Untouched, Expect::Ok),
    ("bundle.query_logs", Worm::Untouched, Expect::Ok),
    ("timeline.query_taps", Worm::Untouched, Expect::Ok),
    ("timeline.discontinuities", Worm::Untouched, Expect::Ok),
    ("timeline.crashes", Worm::Untouched, Expect::Ok),
    ("timeline.screens", Worm::Untouched, Expect::Ok),
    ("edit.update_session", Worm::Untouched, Expect::Ok),
    ("edit.get_session", Worm::Untouched, Expect::Ok),
    ("media.open_viewport", Worm::Untouched, Expect::Ok),
    ("media.filmstrip", Worm::Untouched, Expect::Ok),
    ("media.scrub", Worm::Untouched, Expect::Ok),
    ("media.seek_frame", Worm::Untouched, Expect::Ok),
    ("system.shutdown_for_handover", Worm::Untouched, Expect::Ok),
    ("media.close_viewport", Worm::Untouched, Expect::Ok),
    ("media.decode_audio_pcm", Worm::Untouched, Expect::Ok),
    ("media.inspect_frames", Worm::Untouched, Expect::Ok),
    ("export.png", Worm::Untouched, Expect::Ok),
    ("export.frame_png", Worm::Untouched, Expect::Ok),
    ("export.trim", Worm::Untouched, Expect::Ok),
    ("export.share_mp4", Worm::Untouched, Expect::Ok),
    ("bundle.close", Worm::Untouched, Expect::Ok),
    ("capture.start", Worm::Untouched, Expect::Answer),
    ("capture.stop", Worm::Untouched, Expect::Answer),
    ("save.trigger", Worm::Untouched, Expect::Answer),
    ("save.logs", Worm::Untouched, Expect::Answer),
    ("save.screenshot", Worm::Untouched, Expect::Answer),
    ("save.list_jobs", Worm::Untouched, Expect::Ok),
    ("save.retry", Worm::Untouched, Expect::Answer),
    ("save.retarget", Worm::Untouched, Expect::Answer),
    ("save.discard", Worm::Untouched, Expect::Answer),
    ("bundle.trash", Worm::Untouched, Expect::Ok),
    ("bundle.restore", Worm::Untouched, Expect::Ok),
    ("bundle.forget", Worm::Untouched, Expect::Ok),
    ("bundle.gc", Worm::RemovesOnly, Expect::Ok),
    ("system.shutdown", Worm::Untouched, Expect::Ok),
];

/// Relative path (`/`-separated) -> SHA-256 of the file, or `"<dir>"` for a directory.
type TreeHash = BTreeMap<String, String>;

/// Hashes every file and directory under `root`. `None` when `root` does not exist.
fn tree_hash(root: &Path) -> Option<TreeHash> {
    if !root.exists() {
        return None;
    }
    let mut out = TreeHash::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).expect("read bundle dir") {
            let path = entry.expect("dir entry").path();
            let rel = path
                .strip_prefix(root)
                .expect("under root")
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/");
            if path.is_dir() {
                out.insert(rel, "<dir>".to_owned());
                stack.push(path);
            } else {
                let bytes = fs::read(&path).expect("read bundle file");
                out.insert(rel, arb_storage::sha256_hex(&bytes));
            }
        }
    }
    Some(out)
}

/// The judgement of one RPC: `Err` names every path it added, removed or changed.
fn worm_verdict(kind: Worm, before: &TreeHash, after: Option<&TreeHash>) -> Result<(), String> {
    let Some(after) = after else {
        return match kind {
            Worm::RemovesOnly => Ok(()),
            Worm::Untouched => Err("the bundle tree was removed".to_owned()),
        };
    };
    let keys: BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    let changed: Vec<String> = keys
        .into_iter()
        .filter(|k| before.get(*k) != after.get(*k))
        .map(|k| match (before.get(k), after.get(k)) {
            (None, _) => format!("added {k}"),
            (_, None) => format!("removed {k}"),
            _ => format!("changed {k}"),
        })
        .collect();
    if changed.is_empty() {
        Ok(())
    } else {
        Err(changed.join(", "))
    }
}

fn surface_methods() -> BTreeSet<String> {
    let doc: Value = serde_json::from_str(RPC_SURFACE_JSON).expect("rpc_surface.json is JSON");
    doc["methods"]
        .as_object()
        .expect("rpc_surface.json has a `methods` object")
        .keys()
        .cloned()
        .collect()
}

fn fixture(method: &str) -> (Worm, Expect) {
    WORM_FIXTURES
        .iter()
        .find(|(m, _, _)| *m == method)
        .map_or_else(
            || panic!("`{method}` has no WORM_FIXTURES row"),
            |&(_, worm, expect)| (worm, expect),
        )
}

/// Kills the child on drop so a failed assertion never leaks a daemon.
struct Daemon {
    child: Child,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        if self.child.try_wait().ok().flatten().is_none() {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}

fn spawn_arbd(paths: &ArbPaths, missing_adb: &Path) -> Daemon {
    let mut child = Command::new(env!("CARGO_BIN_EXE_arbd"))
        .arg("--data-dir")
        .arg(&paths.data_dir)
        .arg("--cache-dir")
        .arg(&paths.cache_dir)
        .arg("--runtime-dir")
        .arg(&paths.runtime_dir)
        // A missing configured adb keeps auto-attach and every device RPC away from real devices.
        .env("ARB_ADB_PATH", missing_adb)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn arbd");
    let stdout = child.stdout.take().expect("piped stdout");
    let mut ready = String::new();
    BufReader::new(stdout)
        .read_line(&mut ready)
        .expect("read arbd ready line");
    assert!(ready.starts_with("arbd ready"), "arbd readiness: {ready:?}");
    Daemon { child }
}

/// The sweep: one connection, every call judged against every watched bundle.
struct Sweep {
    reader: BufReader<LocalIpcStream>,
    writer: LocalIpcStream,
    next_id: u64,
    /// Watched bundle directories and their trees as published.
    watched: Vec<(PathBuf, TreeHash)>,
    visited: BTreeSet<String>,
}

impl Sweep {
    fn connect(endpoint: &Path) -> Self {
        let stream = LocalIpcStream::connect(endpoint).expect("connect to arbd");
        let writer = stream.try_clone().expect("clone IPC stream");
        Self {
            reader: BufReader::new(stream),
            writer,
            next_id: 1,
            watched: Vec::new(),
            visited: BTreeSet::new(),
        }
    }

    fn watch(&mut self, dir: &Path) {
        let hash = tree_hash(dir).expect("watched bundle exists");
        assert!(
            hash.contains_key("manifest.json"),
            "watched {} is a bundle",
            dir.display()
        );
        self.watched.push((dir.to_path_buf(), hash));
    }

    /// Calls `method`, checks its answer against [`WORM_FIXTURES`] and every watched bundle
    /// against [`worm_verdict`], and returns the result (or `Null` after a business error).
    fn visit(&mut self, method: &str, params: &Value) -> Value {
        let (worm, expect) = fixture(method);
        let resp = self.send(method, params);
        self.visited.insert(method.to_owned());
        for (dir, before) in &self.watched {
            if let Err(diff) = worm_verdict(worm, before, tree_hash(dir).as_ref()) {
                panic!(
                    "`{method}` broke WORM on {}: {diff}\nresponse: {resp}",
                    dir.display()
                );
            }
        }
        match (resp.get("result"), resp.get("error")) {
            (Some(result), None) => result.clone(),
            (None, Some(error)) => {
                let code = error["code"].as_i64().unwrap_or_default();
                let protocol = [
                    RPC_ERR_PARSE,
                    RPC_ERR_INVALID_REQUEST,
                    RPC_ERR_METHOD_NOT_FOUND,
                    RPC_ERR_INVALID_PARAMS,
                ]
                .iter()
                .any(|c| i64::from(*c) == code);
                assert!(
                    expect == Expect::Answer && !protocol,
                    "`{method}` must answer {expect:?} with params {params}, got error {error}"
                );
                Value::Null
            }
            _ => panic!("`{method}`: malformed JSON-RPC response {resp}"),
        }
    }

    fn send(&mut self, method: &str, params: &Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let line =
            json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}).to_string();
        write_frame_line(&mut self.writer, &line, DEFAULT_MAX_IPC_LINE_BYTES).expect("write");
        self.writer.drain().expect("drain");
        let raw = read_frame_line(&mut self.reader, DEFAULT_MAX_IPC_LINE_BYTES)
            .expect("read frame")
            .expect("response line");
        serde_json::from_str(&raw).expect("response JSON")
    }
}

#[test]
fn every_rpc_declares_its_worm_behaviour() {
    let surface = surface_methods();
    assert_eq!(
        surface.len(),
        46,
        "rpc_surface.json lists the classified RPCs"
    );
    let rows: Vec<&str> = WORM_FIXTURES.iter().map(|(m, _, _)| *m).collect();
    let unique: BTreeSet<String> = rows.iter().map(|m| (*m).to_owned()).collect();
    assert_eq!(
        rows.len(),
        unique.len(),
        "a WORM_FIXTURES row is duplicated"
    );
    let missing: Vec<&String> = surface.difference(&unique).collect();
    assert!(
        missing.is_empty(),
        "RPCs without a WORM_FIXTURES row (declare how each may touch a bundle): {missing:?}"
    );
    let stale: Vec<&String> = unique.difference(&surface).collect();
    assert!(
        stale.is_empty(),
        "WORM_FIXTURES rows for RPCs not in rpc_surface.json: {stale:?}"
    );
    let removers: Vec<&str> = WORM_FIXTURES
        .iter()
        .filter(|(_, w, _)| *w == Worm::RemovesOnly)
        .map(|(m, _, _)| *m)
        .collect();
    assert_eq!(removers, ["bundle.gc"], "only the purge may remove a tree");
}

#[test]
fn worm_verdict_catches_a_changed_byte_an_added_sidecar_and_a_rename() {
    let tmp = TempDir::new().expect("temp dir");
    let dir = seed_bundle(tmp.path(), &tmp.path().join("bundles"), "b-verdict");
    let before = tree_hash(&dir).expect("bundle exists");
    assert!(before.contains_key("manifest.json") && before.len() >= 4);
    assert_eq!(
        worm_verdict(Worm::Untouched, &before, tree_hash(&dir).as_ref()),
        Ok(())
    );

    // One byte of manifest.json, then put back.
    let manifest = dir.join("manifest.json");
    let original = fs::read(&manifest).expect("read manifest");
    let mut flipped = original.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 0x01;
    fs::write(&manifest, &flipped).expect("flip a byte");
    for kind in [Worm::Untouched, Worm::RemovesOnly] {
        assert_eq!(
            worm_verdict(kind, &before, tree_hash(&dir).as_ref()),
            Err("changed manifest.json".to_owned()),
            "{kind:?} must reject a modified manifest"
        );
    }
    // Appending to manifest.json is a modification too.
    let mut appended = original.clone();
    appended.push(b'\n');
    fs::write(&manifest, &appended).expect("append");
    assert!(worm_verdict(Worm::RemovesOnly, &before, tree_hash(&dir).as_ref()).is_err());
    fs::write(&manifest, &original).expect("restore manifest");
    assert_eq!(
        worm_verdict(Worm::Untouched, &before, tree_hash(&dir).as_ref()),
        Ok(())
    );

    // A sidecar file next to the published files.
    fs::write(dir.join("memo.txt"), b"note").expect("add sidecar");
    assert_eq!(
        worm_verdict(Worm::Untouched, &before, tree_hash(&dir).as_ref()),
        Err("added memo.txt".to_owned())
    );
    fs::remove_file(dir.join("memo.txt")).expect("drop sidecar");

    // A renamed file is one removal and one addition.
    fs::rename(&manifest, dir.join("manifest.bak")).expect("rename");
    let verdict = worm_verdict(Worm::Untouched, &before, tree_hash(&dir).as_ref());
    assert_eq!(
        verdict,
        Err("added manifest.bak, removed manifest.json".to_owned())
    );
    fs::rename(dir.join("manifest.bak"), &manifest).expect("rename back");

    // A removed tree is only acceptable for the purge.
    fs::remove_dir_all(&dir).expect("purge");
    assert_eq!(worm_verdict(Worm::RemovesOnly, &before, None), Ok(()));
    assert!(worm_verdict(Worm::Untouched, &before, None).is_err());
}

#[test]
fn no_rpc_modifies_a_published_bundle() {
    let tmp = TempDir::new().expect("temp dir");
    let paths = ArbPaths {
        data_dir: tmp.path().join("data"),
        cache_dir: tmp.path().join("cache"),
        runtime_dir: tmp.path().join("run"),
    };
    let work = tmp.path().join("work");
    let out = tmp.path().join("out");
    fs::create_dir_all(&work).expect("work dir");
    fs::create_dir_all(&out).expect("out dir");
    let managed = paths.data_dir.join("bundles");
    let keep = seed_bundle(&work, &managed, "b-worm-keep");
    let purge = seed_bundle(&work, &managed, "b-worm-purge");

    let mut daemon = spawn_arbd(&paths, &tmp.path().join("no-adb"));
    let mut s = Sweep::connect(&paths.ipc_endpoint());
    s.watch(&keep);
    s.watch(&purge);

    s.visit("system.hello", &json!({}));
    s.visit("system.status", &json!({}));
    s.visit("config.get", &json!({}));
    s.visit("config.update", &json!({ "save_window_secs": 30 }));
    s.visit("device.list", &json!({}));

    let lease = s.visit(
        "bundle.open",
        &json!({ "bundle_id_or_path": keep, "holder_kind": "cli", "holder_pid": std::process::id() }),
    );
    let id = lease["bundle_id"].as_str().expect("bundle_id").to_owned();
    let lease_id = lease["lease_id"].as_str().expect("lease_id").to_owned();
    let purge_open = s.visit(
        "bundle.open",
        &json!({ "bundle_id_or_path": purge, "holder_kind": "cli", "holder_pid": std::process::id() }),
    );
    let purge_id = purge_open["bundle_id"]
        .as_str()
        .expect("bundle_id")
        .to_owned();
    s.visit(
        "bundle.close",
        &json!({ "lease_id": purge_open["lease_id"].as_str().expect("lease_id") }),
    );
    let listed = s.visit("bundle.list", &json!({}));
    assert!(
        listed.to_string().contains(&id),
        "bundle.list sees {id}: {listed}"
    );
    s.visit("bundle.lease_renew", &json!({ "lease_id": lease_id }));
    s.visit("bundle.manifest", &json!({ "bundle_id_or_path": id }));

    s.visit("timeline.summary", &json!({ "bundle_id_or_path": id }));
    s.visit("timeline.overview", &json!({ "bundle_id": id }));
    let logs = s.visit("timeline.query_logs", &json!({ "bundle_id_or_path": id }));
    assert!(
        logs.to_string().contains("PaymentRepo"),
        "logs are read: {logs}"
    );
    s.visit(
        "bundle.query_logs",
        &json!({ "bundle_id": id, "level": "E" }),
    );
    s.visit("timeline.query_taps", &json!({ "bundle_id_or_path": id }));
    s.visit(
        "timeline.discontinuities",
        &json!({ "bundle_id_or_path": id }),
    );
    s.visit("timeline.crashes", &json!({ "bundle_id_or_path": id }));
    s.visit("timeline.screens", &json!({ "bundle_id_or_path": id }));

    s.visit(
        "edit.update_session",
        &json!({ "session_id": "worm", "bundle_id": id, "in_frame_index": 2, "out_frame_index": 20,
                 "playhead_frame_index": 5, "av_offset_override_ms": -10 }),
    );
    s.visit("edit.get_session", &json!({ "session_id": "worm" }));

    let viewport = s.visit("media.open_viewport", &json!({ "bundle_id_or_path": id }));
    let viewport_id = viewport["viewport_id"]
        .as_str()
        .expect("viewport_id")
        .to_owned();
    s.visit(
        "media.filmstrip",
        &json!({ "viewport_id": viewport_id, "max_width": 64 }),
    );
    s.visit(
        "media.scrub",
        &json!({ "viewport_id": viewport_id, "frame_index": 7 }),
    );
    s.visit(
        "media.seek_frame",
        &json!({ "viewport_id": viewport_id, "frame_index": 12 }),
    );
    // An open viewport keeps the daemon busy: the handover is refused and nothing shuts down.
    let handover = s.visit("system.shutdown_for_handover", &json!({}));
    assert_eq!(handover["ok"], false, "busy arbd refuses the handover");
    s.visit(
        "media.close_viewport",
        &json!({ "viewport_id": viewport_id }),
    );

    let pcm = s.visit("media.decode_audio_pcm", &json!({ "bundle_id": id }));
    assert_eq!(
        pcm["available"], true,
        "audio decodes into the cache: {pcm}"
    );
    s.visit(
        "media.inspect_frames",
        &json!({ "bundle_id": id, "mode": "contact_sheet", "max_tiles": 4 }),
    );
    s.visit(
        "media.inspect_frames",
        &json!({ "bundle_id": id, "mode": "tap_crop", "tap_index": 0 }),
    );
    s.visit(
        "export.png",
        &json!({ "bundle_id_or_path": id, "frame_index": 3, "output_dir": out.join("png") }),
    );
    s.visit(
        "export.frame_png",
        &json!({ "bundle_id_or_path": id, "frame_index": 4, "output_path": out.join("f4.png") }),
    );
    let trimmed = s.visit(
        "export.trim",
        &json!({ "bundle_id_or_path": id, "in_frame_index": 3, "out_frame_index": 18,
                 "dest_dir": out.join("trim"), "burn_taps": true, "include_share_mp4": true }),
    );
    assert!(
        trimmed.to_string().contains("bundle"),
        "trim answers: {trimmed}"
    );
    s.visit(
        "export.share_mp4",
        &json!({ "bundle_id": id, "in_frame_index": 0, "out_frame_index": 15,
                 "output_path": out.join("share.mp4"), "burn_taps": true }),
    );
    s.visit("bundle.close", &json!({ "lease_id": lease_id }));

    // No adb and no device: these answer with business errors and change nothing.
    s.visit("capture.start", &json!({ "wait_connected": false }));
    s.visit("capture.stop", &json!({}));
    s.visit(
        "save.trigger",
        &json!({ "note": "worm", "duration_sec": 5 }),
    );
    s.visit("save.logs", &json!({ "window_secs": 5 }));
    s.visit(
        "save.screenshot",
        &json!({ "output_dir": out.join("shots") }),
    );
    s.visit("save.list_jobs", &json!({}));
    s.visit("save.retry", &json!({ "job_id": "job-none" }));
    s.visit(
        "save.retarget",
        &json!({ "job_id": "job-none", "dest_dir": out.join("retarget") }),
    );
    s.visit("save.discard", &json!({ "job_id": "job-none" }));

    // Catalog state changes never touch files; only the purge removes a (trashed) tree.
    s.visit("bundle.trash", &json!({ "bundle_id": purge_id }));
    s.visit("bundle.restore", &json!({ "bundle_id": purge_id }));
    s.visit("bundle.trash", &json!({ "bundle_id": purge_id }));
    s.visit("bundle.forget", &json!({ "all_missing": true }));
    s.visit(
        "bundle.gc",
        &json!({ "dry_run": true, "ignore_grace": true }),
    );
    assert!(purge.is_dir(), "a dry run removes nothing");
    s.visit("bundle.gc", &json!({ "ignore_grace": true }));
    assert!(!purge.exists(), "the trashed bundle is purged");
    assert!(keep.is_dir(), "the active bundle is kept");
    s.watched.retain(|(dir, _)| *dir != purge);

    s.visit("system.shutdown", &json!({}));
    let status = daemon.child.wait().expect("arbd exits");
    assert!(status.success(), "arbd exits cleanly: {status}");
    if let Err(diff) = worm_verdict(Worm::Untouched, &s.watched[0].1, tree_hash(&keep).as_ref()) {
        panic!("the bundle changed by the time arbd exited: {diff}");
    }

    let surface = surface_methods();
    let unvisited: Vec<&String> = surface.difference(&s.visited).collect();
    assert!(unvisited.is_empty(), "the sweep never called {unvisited:?}");
}

// ---- the fixture bundle: real H.264 video, real AAC-LC audio, logs, a tap, a crash, a gap ----

fn seed_bundle(work: &Path, dest: &Path, bundle_id: &str) -> PathBuf {
    fs::create_dir_all(work).expect("work dir");
    let draft = draft(work, bundle_id);
    let dir = dest.join(bundle_id);
    V2BundleWriter::write(&dir, &format!("seed-{bundle_id}"), &draft).expect("publish bundle");
    dir
}

fn write_video(path: &Path) {
    let (w, h) = (64_u32, 64_u32);
    let px = usize::try_from(w * h).expect("fits");
    let frames: Vec<DecodedFrame> = (0..FRAMES)
        .map(|i| {
            let luma = u8::try_from(30 + (i * 7) % 200).expect("fits u8");
            let mut yuv = vec![luma; px];
            yuv.resize(px * 3 / 2, 128);
            DecodedFrame {
                frame_index: i,
                width: w,
                height: h,
                format: PixelFormat::Yuv420p,
                data: yuv,
            }
        })
        .collect();
    let packets = OpenH264Backend::new()
        .encode_yuv420p_sequence(&frames, 15, FRAME_STEP_NS, EncodeParams::default())
        .expect("encode H.264");
    mux_raw_h264_to_mp4(path, 64, 64, 90_000, 3_000, &packets).expect("mux video.mp4");
}

fn write_audio(path: &Path) {
    let (rate, channels) = (48_000_u32, 2_u16);
    let pcm: Vec<f32> = (0..57_600_u32)
        .flat_map(|i| {
            let s = (f64::from(i) * 0.057).sin() * 0.4;
            #[expect(
                clippy::as_conversions,
                clippy::cast_possible_truncation,
                reason = "test tone f64 -> f32"
            )]
            let s = s as f32;
            [s, s]
        })
        .collect();
    let mut enc = AacEncoder::new(AacEncoderConfig::default());
    enc.push_pcm(&pcm, channels, rate).expect("encode AAC-LC");
    enc.finish();
    let mut packets = Vec::new();
    let mut idx = 0_i64;
    while let Ok(pkt) = enc.next_packet() {
        packets.push(AacPacket {
            pts_us: idx * 1024 * 1_000_000 / i64::from(rate),
            data: pkt.data,
        });
        idx += 1;
    }
    let asc = build_aac_lc_audio_specific_config(rate, channels).expect("ASC");
    mux_aac_to_m4a(
        path,
        &AacMuxInput {
            audio_specific_config: asc.to_vec(),
            sample_rate_hz: rate,
            channels,
            packets,
        },
    )
    .expect("mux audio.m4a");
}

fn anchored(bt: i64, semantics: TimestampSemantics) -> TimeAlignment {
    TimeAlignment::Anchored {
        boot_id: BOOT.to_owned(),
        boottime_ns: bt,
        half_width_ns: 500_000,
        semantics,
    }
}

fn log(seq: u64, frame: i64, level: &str, tag: &str, message: &str) -> LogRecord {
    let bt = BASE_BT_NS + frame * FRAME_STEP_NS;
    LogRecord {
        seq,
        boot_id: Some(BOOT.to_owned()),
        header_epoch_ns: None,
        device_read_boottime_ns: Some(bt),
        pc_ingest_cont_ns: bt,
        alignment: anchored(bt, TimestampSemantics::LogcatDeviceReadBoottime),
        bucket: RecordBucket::Main,
        level: Some(level.to_owned()),
        tag: Some(tag.to_owned()),
        pid: Some(4200),
        tid: Some(4201),
        uid: Some(10_242),
        package_name: Some("com.example.shop".to_owned()),
        message: message.to_owned(),
    }
}

fn draft(work: &Path, bundle_id: &str) -> V2BundleDraft {
    let video = work.join(format!("{bundle_id}.mp4"));
    write_video(&video);
    let audio = work.join(format!("{bundle_id}.m4a"));
    write_audio(&audio);
    let track = Mp4VideoTrack::open(&video).expect("open video track");
    let frames: Vec<FrameRecord> = track
        .frames()
        .iter()
        .map(|f| {
            let bt = BASE_BT_NS + i64::try_from(f.frame_index).expect("fits") * FRAME_STEP_NS;
            FrameRecord {
                frame_index: f.frame_index,
                boot_id: BOOT.to_owned(),
                pts_device_mono_ns: bt,
                pc_ingest_cont_ns: bt,
                alignment: anchored(bt, TimestampSemantics::VideoEncoderInputEstimate),
                is_keyframe: f.is_keyframe,
                gop_id: f.gop_id,
                mp4_sample_offset: f.offset,
                mp4_sample_size: f.size,
            }
        })
        .collect();
    let end_bt = BASE_BT_NS + 29 * FRAME_STEP_NS;
    let tap_bt = BASE_BT_NS + 10 * FRAME_STEP_NS;
    V2BundleDraft {
        memo: None,
        bundle_kind: BundleKind::Full,
        bundle_id: bundle_id.to_owned(),
        created_at_utc: "2026-12-07T09:00:00Z".to_owned(),
        provenance: Provenance::Original,
        device: DeviceInfo {
            serial: "emu-5554".to_owned(),
            model: "Pixel_8".to_owned(),
            api_level: 35,
            is_emulator: true,
        },
        requested_window: RequestedWindow::RealElapsedSec {
            post_roll_ms: 0,
            actual_post_roll_ms: 0,
            post_roll_truncated: false,
            duration_sec: 10,
            trigger_pc_wall_utc: "2026-12-07T09:00:00Z".to_owned(),
        },
        epochs: vec![EpochSpan {
            boot_id: BOOT.to_owned(),
            start_boottime_ns: BASE_BT_NS,
            end_boottime_ns: end_bt,
        }],
        streams: StreamsSummary {
            video: Some(VideoStreamMeta {
                status: StreamStatus::Present,
                frame_count: FRAMES,
                tail_may_be_incomplete: false,
                semantics: TimestampSemantics::VideoEncoderInputEstimate,
                display_width: Some(64),
                display_height: Some(64),
                carried_in: None,
            }),
            audio: Some(AudioStreamMeta {
                status: StreamStatus::Present,
                av_offset_status: AvOffsetStatus::Calibrated,
                av_offset_ms: -20,
                audio_lead_in_offset_ns: -20_000_000,
                tail_may_be_incomplete: false,
            }),
            logcat: Some(LogcatStreamMeta {
                carried_inputs: Vec::new(),
                initial_screen: None,
                dropped_count: None,
                status: StreamStatus::Present,
                completeness: LogCompleteness::VerifiedNoOverflow,
                overflow_events: 0,
                tail_may_be_incomplete: false,
            }),
            input: Some(InputStreamMeta {
                input_events: None,
                status: StreamStatus::Present,
                tail_may_be_incomplete: false,
            }),
        },
        unanchored_summary: UnanchoredSummary {
            included_count: 0,
            truncated_count: 0,
        },
        video_mp4: Some(MediaPayload::File(video)),
        audio_m4a: Some(MediaPayload::File(audio)),
        share_mp4: None,
        frames,
        discontinuities: vec![DiscontinuityEvent {
            kind: DiscontinuityKind::StreamGap,
            boot_id: Some(BOOT.to_owned()),
            start_boottime_ns: Some(BASE_BT_NS + 14 * FRAME_STEP_NS),
            end_boottime_ns: Some(BASE_BT_NS + 15 * FRAME_STEP_NS),
            stream: None,
            pc_cont_start_ns: BASE_BT_NS + 14 * FRAME_STEP_NS,
            pc_cont_end_ns: Some(BASE_BT_NS + 15 * FRAME_STEP_NS),
            delta_ns: None,
            detail: Some("synthetic gap".to_owned()),
        }],
        logs: vec![
            log(
                1,
                2,
                "I",
                "wm_resumed_activity",
                "[0,12345,com.example.shop/.CheckoutActivity]",
            ),
            log(2, 10, "E", "PaymentRepo", "HTTP 500 timeout charging card"),
            log(
                3,
                20,
                "F",
                "am_crash",
                "[0,4200,com.example.shop,8912896,java.lang.IllegalStateException,Cart empty,Checkout.kt,88]",
            ),
        ],
        taps: vec![TapRecord {
            seq: 1,
            boot_id: Some(BOOT.to_owned()),
            event_mono_ns: Some(tap_bt),
            pc_ingest_cont_ns: tap_bt,
            alignment: anchored(tap_bt, TimestampSemantics::InputEventTime),
            bucket: RecordBucket::Main,
            action: "TAP".to_owned(),
            x: Some(32.0),
            y: Some(40.0),
            pointer_id: Some(0),
            gesture_kind: GestureKind::Tap,
            end_x: None,
            end_y: None,
            end_t_offset_ns: Some(15_000_000),
            path: Vec::new(),
        }],
        host_clock_anchor: None,
        device_clock_offset: None,
        clock_anchors: vec![ClockAnchorRecord::DeviceTriple(DeviceClockTriple {
            boot_id: BOOT.to_owned(),
            boottime_ns: BASE_BT_NS,
            monotonic_ns: BASE_BT_NS,
            realtime_ns: 1_796_634_000 * SEC_NS - (end_bt - BASE_BT_NS),
        })],
    }
}

//! S3 attach / auto-attach / device-switch shared-trace replay on the real `arbd` binary
//! (`CARGO_BIN_EXE_arbd`) with the cross-platform `fake_adb.rs` subprocess fixture.
//!
//! Closes L-4: replays BOTH models in `pdd_stateright_capture_s3.rs`:
//! 1. `AttachModel` (`docs/specs/capture-s3-attach-traces.json`): delayed `auto_attach`
//!    dropped on device switch (`config.update { device_serial }`), live stop on switch,
//!    and persisted serial survival across daemon restart.
//! 2. `StartModel` / S3b (`docs/specs/capture-s3b-start-traces.json`): two-phase explicit
//!    `capture.start` commit, typo rejection without mutating config, live `CONFLICT` vs
//!    idempotent `already_active`, device switch after `capture.stop`, confirmed-pin DS-07
//!    non-switching on unplug/replug, reservation queuing behind `auto_attach`, and `Stop`
//!    cancelling queued starts.

use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use arb_os::ipc::{DEFAULT_MAX_IPC_LINE_BYTES, LocalIpcStream, read_frame_line, write_frame_line};
use arb_os::paths::ArbPaths;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tempfile::TempDir;

use super::replay_common::{self, Production, Trace};
use super::{
    AttachAction, AttachModel, AttachMutation, AttachState, Reply, StartAction, StartModel,
    StartMutation, StartState, TYPO,
};

const ATTACH_FILE: &str = "capture-s3-attach-traces.json";
const START_FILE: &str = "capture-s3b-start-traces.json";
const WAIT_TIMEOUT: Duration = Duration::from_secs(10);

fn serial_name(serial: u8) -> &'static str {
    match serial {
        0 => "A",
        1 => "B",
        _ => "typo-9999",
    }
}

fn compile_fake_adb(dir: &TempDir) -> PathBuf {
    let bin = dir
        .path()
        .join(format!("fake-adb-s3{}", std::env::consts::EXE_SUFFIX));
    let status = Command::new("rustc")
        .args(["--edition", "2024"])
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/fake_adb.rs"))
        .arg("-o")
        .arg(&bin)
        .status()
        .expect("compile fake_adb.rs");
    assert!(
        status.success(),
        "rustc failed on tests/fixtures/fake_adb.rs"
    );
    bin
}

fn isolated_paths(tmp: &TempDir) -> ArbPaths {
    let base = tmp.path();
    let paths = ArbPaths {
        data_dir: base.join("data"),
        cache_dir: base.join("cache"),
        runtime_dir: base.join("run"),
    };
    fs::create_dir_all(&paths.data_dir).expect("create data_dir");
    fs::create_dir_all(&paths.cache_dir).expect("create cache_dir");
    fs::create_dir_all(&paths.runtime_dir).expect("create runtime_dir");
    paths
}

struct ChildDaemon(Child);

impl Drop for ChildDaemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn spawn_fake_daemon(paths: &ArbPaths, fake: &Path, state_dir: &Path) -> ChildDaemon {
    ChildDaemon(
        Command::new(env!("CARGO_BIN_EXE_arbd"))
            .env("ARB_ADB_PATH", fake)
            .env("ARB_COMPANION_JAR", fake)
            .env("FAKE_DEVICE_STATE", state_dir)
            .env("ARB_DATA_DIR", &paths.data_dir)
            .env("ARB_CACHE_DIR", &paths.cache_dir)
            .env("ARB_RUNTIME_DIR", &paths.runtime_dir)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn isolated arbd with fake ADB"),
    )
}

struct RpcClient {
    reader: BufReader<LocalIpcStream>,
    writer: LocalIpcStream,
    next_id: u64,
}

impl RpcClient {
    fn connect(endpoint: &Path) -> Self {
        let deadline = Instant::now() + WAIT_TIMEOUT;
        let stream = loop {
            match LocalIpcStream::connect(endpoint) {
                Ok(stream) => break stream,
                Err(err) => {
                    assert!(Instant::now() < deadline, "connect to arbd: {err:?}");
                    thread::sleep(Duration::from_millis(15));
                }
            }
        };
        let writer = stream.try_clone().expect("clone IPC stream");
        Self {
            reader: BufReader::new(stream),
            writer,
            next_id: 1,
        }
    }

    fn send_raw(&mut self, method: &str, params: &Value) -> Value {
        let id = self.next_id;
        self.next_id += 1;
        let line = serde_json::to_string(&json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        }))
        .expect("serialize request");
        write_frame_line(&mut self.writer, &line, DEFAULT_MAX_IPC_LINE_BYTES)
            .expect("write RPC line");
        let resp = read_frame_line(&mut self.reader, DEFAULT_MAX_IPC_LINE_BYTES)
            .expect("read RPC line")
            .expect("RPC response before EOF");
        serde_json::from_str(&resp).expect("parse RPC response")
    }

    fn call(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        let resp = self.send_raw(method, params);
        if let Some(err) = resp.get("error") {
            return Err(format!("RPC `{method}` error: {err}"));
        }
        Ok(resp.get("result").cloned().unwrap_or(Value::Null))
    }
}

fn await_condition(label: &str, mut predicate: impl FnMut() -> bool) -> Result<(), String> {
    let deadline = Instant::now() + WAIT_TIMEOUT;
    while !predicate() {
        if Instant::now() >= deadline {
            return Err(format!("timed out waiting for {label}"));
        }
        thread::sleep(Duration::from_millis(15));
    }
    Ok(())
}

fn set_block(dir: &Path) {
    fs::write(dir.join("block"), []).expect("create fake_adb block");
}

fn clear_block(dir: &Path) {
    let _ = fs::remove_file(dir.join("block"));
}

fn clear_discovery_markers(dir: &Path) {
    let _ = fs::remove_file(dir.join("discovery-entered"));
    let _ = fs::remove_file(dir.join("discovery-exited"));
}

// =============================================================================================
// Part 1: S3 delayed attach & device-switch (`AttachModel`)
// =============================================================================================

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct AttachObs {
    persisted_serial: String,
    armed: bool,
    live: Option<String>,
}

fn project_attach(s: &AttachState) -> AttachObs {
    AttachObs {
        persisted_serial: serial_name(s.persisted_serial).to_owned(),
        armed: s.armed,
        live: s.live.map(|t| serial_name(t.serial).to_owned()),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AttachDrift {
    None,
    /// Stale `Finish` erroneously starts the old serial even after a device switch.
    StaleFinishAttaches,
    /// `Select` stops the old session without persisting the new `device_serial`.
    SelectForgetsPersist,
    /// `Restart` loses the persisted `device_serial` and falls back to `"A"`.
    RestartDropsSerial,
}

struct AttachProd {
    paths: ArbPaths,
    fake: PathBuf,
    daemon: Option<ChildDaemon>,
    rpc: Option<RpcClient>,
    selected_serial: String,
    pending_serial: Option<String>,
    drift: AttachDrift,
    // Drop the process and IPC handles before removing their runtime files on Windows.
    tmp: TempDir,
}

impl AttachProd {
    fn new(fake: &Path, drift: AttachDrift) -> Self {
        let tmp = TempDir::new().expect("tempdir");
        let paths = isolated_paths(&tmp);
        fs::write(tmp.path().join("devices"), "A device\nB device\n").expect("write devices");
        set_block(tmp.path());
        let daemon = spawn_fake_daemon(&paths, fake, tmp.path());
        let mut rpc = RpcClient::connect(&paths.ipc_endpoint());
        rpc.call(
            "config.update",
            &json!({
                "capture_mode": "logs_only",
                "device_serial": "A",
                "capture_enabled": true,
            }),
        )
        .expect("arm initial S3 attach state");
        Self {
            tmp,
            paths,
            fake: fake.to_owned(),
            daemon: Some(daemon),
            rpc: Some(rpc),
            selected_serial: "A".to_owned(),
            pending_serial: None,
            drift,
        }
    }

    fn rpc(&mut self) -> &mut RpcClient {
        self.rpc.as_mut().expect("connected RPC client")
    }
}

impl Production<AttachAction, AttachObs> for AttachProd {
    fn apply(&mut self, action: &AttachAction) -> Result<(), String> {
        let dir = self.tmp.path().to_path_buf();
        match *action {
            AttachAction::Begin => {
                set_block(&dir);
                let _ = fs::remove_file(dir.join("discovery-exited"));
                await_condition("auto_attach discovery-entered", || {
                    dir.join("discovery-entered").exists()
                })?;
                self.pending_serial = Some(self.selected_serial.clone());
            }
            AttachAction::Select(serial) => {
                let target = serial_name(serial).to_owned();
                if self.drift == AttachDrift::SelectForgetsPersist {
                    // Drift: stops live capture and stays armed without persisting `device_serial`.
                    self.rpc().call("capture.stop", &json!({}))?;
                    self.rpc()
                        .call("config.update", &json!({"capture_enabled": true}))?;
                } else {
                    self.rpc()
                        .call("config.update", &json!({"device_serial": target}))?;
                }
                self.selected_serial = target;
            }
            AttachAction::Finish => {
                let pending = self
                    .pending_serial
                    .take()
                    .ok_or_else(|| "Finish without pending Begin".to_owned())?;
                clear_block(&dir);
                await_condition("auto_attach discovery-exited", || {
                    dir.join("discovery-exited").exists()
                })?;
                if pending == self.selected_serial {
                    let endpoint = self.paths.ipc_endpoint();
                    let mut probe = RpcClient::connect(&endpoint);
                    await_condition("auto_attach capture.active", || {
                        probe
                            .call("system.status", &json!({}))
                            .is_ok_and(|s| s["capture"]["active"] == true)
                    })?;
                } else {
                    // Give `arbd` time to observe the invalidated reservation and drop it.
                    thread::sleep(Duration::from_millis(200));
                    if self.drift == AttachDrift::StaleFinishAttaches {
                        // Drift: stale attach starts the old serial despite device switch.
                        let _ = self.rpc().call(
                            "capture.start",
                            &json!({"serial": pending, "capture_mode": "logs_only"}),
                        );
                    }
                }
                clear_discovery_markers(&dir);
                set_block(&dir);
            }
            AttachAction::Restart => {
                clear_block(&dir);
                self.rpc().call("system.shutdown", &json!({}))?;
                self.rpc = None;
                if let Some(mut child) = self.daemon.take() {
                    let status = child.0.wait().expect("wait for arbd shutdown");
                    if !status.success() {
                        return Err(format!("arbd exited with {status}"));
                    }
                }
                if self.drift == AttachDrift::RestartDropsSerial {
                    let cfg_path = self.paths.data_dir.join("config.json");
                    let mut cfg: Value = serde_json::from_str(
                        &fs::read_to_string(&cfg_path).expect("read config.json"),
                    )
                    .expect("parse config.json");
                    cfg["device_serial"] = json!("A");
                    fs::write(
                        &cfg_path,
                        serde_json::to_string_pretty(&cfg).expect("serialize config.json"),
                    )
                    .expect("rewrite config.json");
                }
                clear_discovery_markers(&dir);
                set_block(&dir);
                self.pending_serial = None;
                self.daemon = Some(spawn_fake_daemon(&self.paths, &self.fake, &dir));
                self.rpc = Some(RpcClient::connect(&self.paths.ipc_endpoint()));
            }
            other => return Err(format!("{other:?} is outside the subprocess attach replay")),
        }
        Ok(())
    }

    fn observe(&mut self) -> Result<AttachObs, String> {
        let cfg = self.rpc().call("config.get", &json!({}))?;
        let status = self.rpc().call("system.status", &json!({}))?;
        let persisted_serial = cfg["config"]["device_serial"]
            .as_str()
            .unwrap_or_default()
            .to_owned();
        let armed = status["capture_enabled"].as_bool().unwrap_or(false);
        let live = if status["capture"]["active"].as_bool() == Some(true) {
            status["capture"]["serial"].as_str().map(str::to_owned)
        } else {
            None
        };
        Ok(AttachObs {
            persisted_serial,
            armed,
            live,
        })
    }
}

fn attach_traces() -> Vec<Trace<AttachAction, AttachObs>> {
    replay_common::check_model(ATTACH_FILE, &AttachModel::default(), project_attach)
}

fn make_attach(
    fake: &Path,
    drift: AttachDrift,
) -> impl Fn(&Trace<AttachAction, AttachObs>) -> AttachProd {
    move |_| AttachProd::new(fake, drift)
}

#[test]
fn s3_attach_traces_are_model_executions() {
    let traces = attach_traces();
    let steps: usize = traces.iter().map(|t| t.steps.len()).sum();
    println!("S3 attach traces: {} traces, {steps} steps", traces.len());
}

#[test]
fn s3_attach_traces_replay_on_real_arbd() {
    let binaries = TempDir::new().unwrap();
    let fake = compile_fake_adb(&binaries);
    let traces = attach_traces();
    let steps = replay_common::replay(
        &AttachModel::default(),
        &traces,
        make_attach(&fake, AttachDrift::None),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    println!(
        "S3 attach replay: {} traces, {steps} steps on real arbd",
        traces.len()
    );
}

#[test]
fn s3_attach_mutations_are_caught() {
    let binaries = TempDir::new().unwrap();
    let fake = compile_fake_adb(&binaries);
    let traces = attach_traces();
    for (mutation, property, drift, trace_idx, expected_step) in [
        (
            AttachMutation::StaleFinishAttaches,
            "S3 only selected serial and current generation live",
            AttachDrift::StaleFinishAttaches,
            0,
            "2 (Finish)",
        ),
        (
            AttachMutation::SelectForgetsPersist,
            "S3 selected device survives daemon restart",
            AttachDrift::SelectForgetsPersist,
            0,
            "1 (Select(1))",
        ),
        (
            AttachMutation::RestartDropsSerial,
            "S3 selected device survives daemon restart",
            AttachDrift::RestartDropsSerial,
            1,
            "5 (Restart)",
        ),
    ] {
        let path = replay_common::counterexample(AttachModel { mutation }, property);
        println!("{mutation:?}: {path:?}");
        let failure = replay_common::assert_drift_rejected(
            &AttachModel::default(),
            &traces[trace_idx..=trace_idx],
            make_attach(&fake, AttachDrift::None),
            make_attach(&fake, drift),
        );
        let expected = format!("{} step {expected_step}: expected ", traces[trace_idx].name);
        assert!(failure.starts_with(&expected), "{drift:?}: {failure}");
        println!("{drift:?}: {failure}");
    }
}

// =============================================================================================
// Part 2: S3b two-phase explicit start, auto-attach & reservation exclusion (`StartModel`)
// =============================================================================================

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct StartObs {
    persisted_enabled: bool,
    persisted_serial: Option<String>,
    live: Option<String>,
    reply: Option<String>,
}

fn project_start(s: &StartState) -> StartObs {
    let reply = s.reply.map(|r| {
        match r {
            Reply::Started => "started",
            Reply::AlreadyActive => "already_active",
            Reply::Waiting => "waiting",
            Reply::Conflict => "conflict",
            Reply::NotFound => "not_found",
        }
        .to_owned()
    });
    StartObs {
        persisted_enabled: s.persisted.enabled,
        persisted_serial: s.persisted.serial.map(|id| serial_name(id).to_owned()),
        live: s.live.map(|id| serial_name(id).to_owned()),
        reply,
    }
}

fn classify_start_response(resp: &Value) -> Result<String, String> {
    if let Some(err) = resp.get("error") {
        let code = err["data"]["error_code"].as_str().unwrap_or("");
        return match code {
            "DEVICE_NOT_FOUND" => Ok("not_found".to_owned()),
            "CONFLICT" => Ok("conflict".to_owned()),
            _ => Err(format!("unexpected capture.start error: {resp}")),
        };
    }
    let res = resp
        .get("result")
        .ok_or_else(|| format!("missing result in capture.start response: {resp}"))?;
    if res["already_active"].as_bool() == Some(true) {
        Ok("already_active".to_owned())
    } else if res["started"].as_bool() == Some(true) {
        Ok("started".to_owned())
    } else {
        Ok("waiting".to_owned())
    }
}

fn start_params(arg: Option<u8>) -> Value {
    match arg {
        Some(serial) => json!({
            "serial": serial_name(serial),
            "capture_mode": "logs_only",
        }),
        None => json!({
            "capture_mode": "logs_only",
        }),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum StartDrift {
    None,
    /// Failed explicit start persists the typo/offline serial into `config.json`.
    PersistTypoOnNotFound,
    /// Auto-attach ignores the persisted pin and switches to another online device (breaks DS-07).
    AutoAttachSwitchesFromPin,
    /// A queued start still starts recording after `capture.stop` cancelled it.
    QueuedStartResumesAfterStop,
}

enum InFlight {
    Auto,
    Start {
        arg: Option<u8>,
        handle: JoinHandle<Value>,
    },
}

struct QueuedStart {
    arg: Option<u8>,
    handle: JoinHandle<Value>,
}

struct StartProd {
    paths: ArbPaths,
    fake: PathBuf,
    daemon: Option<ChildDaemon>,
    rpc: Option<RpcClient>,
    online: [bool; 2],
    in_flight: Option<InFlight>,
    queued: Option<QueuedStart>,
    last_reply: Option<String>,
    drift: StartDrift,
    // Drop the process and IPC handles before removing their runtime files on Windows.
    tmp: TempDir,
}

impl StartProd {
    fn new(fake: &Path, init: usize, drift: StartDrift) -> Self {
        let tmp = TempDir::new().expect("tempdir");
        let paths = isolated_paths(&tmp);
        let online = if init == 0 {
            [true, false]
        } else {
            [true, true]
        };
        let mut prod = Self {
            tmp,
            paths,
            fake: fake.to_owned(),
            daemon: None,
            rpc: None,
            online,
            in_flight: None,
            queued: None,
            last_reply: None,
            drift,
        };
        prod.write_devices();
        set_block(prod.tmp.path());
        prod.daemon = Some(spawn_fake_daemon(&prod.paths, &prod.fake, prod.tmp.path()));
        let mut rpc = RpcClient::connect(&prod.paths.ipc_endpoint());
        rpc.call("config.update", &json!({"capture_mode": "logs_only"}))
            .expect("set logs_only capture mode");
        prod.rpc = Some(rpc);
        prod
    }

    fn rpc(&mut self) -> &mut RpcClient {
        self.rpc.as_mut().expect("connected RPC client")
    }

    fn write_devices(&self) {
        let mut text = String::new();
        if self.online[0] {
            text.push_str("A device\n");
        }
        if self.online[1] {
            text.push_str("B device\n");
        }
        fs::write(self.tmp.path().join("devices"), text).expect("write devices");
    }

    fn is_live(&mut self) -> Result<bool, String> {
        let status = self.rpc().call("system.status", &json!({}))?;
        Ok(status["capture"]["active"].as_bool() == Some(true))
    }

    fn selectable_online_device(&self, persisted_serial: Option<&str>) -> Option<&'static str> {
        match persisted_serial {
            Some("A") => self.online[0].then_some("A"),
            Some("B") => self.online[1].then_some("B"),
            Some(_) => None,
            None => match self.online {
                [true, false] => Some("A"),
                [false, true] => Some("B"),
                _ => None,
            },
        }
    }
    fn apply_start(&mut self, dir: &Path, arg: Option<u8>) -> Result<(), String> {
        if self.is_live()? {
            let resp = self.rpc().send_raw("capture.start", &start_params(arg));
            self.last_reply = Some(classify_start_response(&resp)?);
            return Ok(());
        }
        if self.in_flight.is_none() {
            clear_discovery_markers(dir);
            set_block(dir);
            let endpoint = self.paths.ipc_endpoint();
            let params = start_params(arg);
            let handle = thread::spawn(move || {
                RpcClient::connect(&endpoint).send_raw("capture.start", &params)
            });
            await_condition("capture.start discovery-entered", || {
                dir.join("discovery-entered").exists()
            })?;
            self.in_flight = Some(InFlight::Start { arg, handle });
        } else {
            let endpoint = self.paths.ipc_endpoint();
            let params = start_params(arg);
            let handle = thread::spawn(move || {
                RpcClient::connect(&endpoint).send_raw("capture.start", &params)
            });
            // Allow the second `capture.start` to reach `StartAdmission::Busy`.
            thread::sleep(Duration::from_millis(200));
            self.queued = Some(QueuedStart { arg, handle });
        }
        Ok(())
    }

    fn finish_in_flight(&mut self, dir: &Path) -> Result<(), String> {
        let in_flight = self
            .in_flight
            .take()
            .ok_or_else(|| "AttachDone with no active reservation".to_owned())?;
        match in_flight {
            InFlight::Start { arg, handle } => {
                clear_block(dir);
                let resp = handle
                    .join()
                    .map_err(|_| "capture.start thread panicked".to_owned())?;
                clear_discovery_markers(dir);
                set_block(dir);
                let reply = classify_start_response(&resp)?;
                if reply == "not_found"
                    && self.drift == StartDrift::PersistTypoOnNotFound
                    && let Some(serial) = arg
                {
                    let _ = self.rpc().call(
                        "config.update",
                        &json!({"device_serial": serial_name(serial)}),
                    );
                }
                self.last_reply = Some(reply);
            }
            InFlight::Auto => {
                let cfg = self.rpc().call("config.get", &json!({}))?;
                let enabled = cfg["config"]["capture_enabled"].as_bool().unwrap_or(false);
                let persisted = cfg["config"]["device_serial"].as_str().map(str::to_owned);
                let should_attach = enabled
                    && self
                        .selectable_online_device(persisted.as_deref())
                        .is_some();
                clear_block(dir);
                await_condition("auto_attach discovery-exited", || {
                    dir.join("discovery-exited").exists()
                })?;
                if should_attach {
                    let endpoint = self.paths.ipc_endpoint();
                    let mut probe = RpcClient::connect(&endpoint);
                    await_condition("auto_attach capture.active", || {
                        probe
                            .call("system.status", &json!({}))
                            .is_ok_and(|s| s["capture"]["active"] == true)
                    })?;
                } else {
                    thread::sleep(Duration::from_millis(200));
                    if self.drift == StartDrift::AutoAttachSwitchesFromPin
                        && enabled
                        && persisted.is_some()
                        && let Some(other) = self.selectable_online_device(None)
                    {
                        // Drift: violates DS-07 by switching away from offline pin.
                        let _ = self.rpc().call(
                            "capture.start",
                            &json!({"serial": other, "capture_mode": "logs_only"}),
                        );
                    }
                }
                clear_discovery_markers(dir);
                set_block(dir);
            }
        }
        Ok(())
    }
}

impl Drop for StartProd {
    fn drop(&mut self) {
        clear_block(self.tmp.path());
        if let Some(InFlight::Start { handle, .. }) = self.in_flight.take() {
            let _ = handle.join();
        }
        if let Some(queued) = self.queued.take() {
            let _ = queued.handle.join();
        }
    }
}

impl Production<StartAction, StartObs> for StartProd {
    fn apply(&mut self, action: &StartAction) -> Result<(), String> {
        let dir = self.tmp.path().to_path_buf();
        match *action {
            StartAction::Plug(d) => {
                self.online[usize::from(d)] = true;
                self.write_devices();
            }
            StartAction::Unplug(d) => {
                self.online[usize::from(d)] = false;
                self.write_devices();
            }
            StartAction::Start(arg) => self.apply_start(&dir, arg)?,
            StartAction::AutoBegin => {
                set_block(&dir);
                let _ = fs::remove_file(dir.join("discovery-exited"));
                await_condition("auto_attach discovery-entered", || {
                    dir.join("discovery-entered").exists()
                })?;
                self.in_flight = Some(InFlight::Auto);
            }
            StartAction::AttachDone => self.finish_in_flight(&dir)?,
            StartAction::Stop => {
                self.rpc().call("capture.stop", &json!({}))?;
                if let Some(in_flight) = self.in_flight.take() {
                    clear_block(&dir);
                    match in_flight {
                        InFlight::Start { handle, .. } => {
                            let _ = handle.join();
                        }
                        InFlight::Auto => {
                            let _ =
                                await_condition("auto_attach discovery-exited after stop", || {
                                    dir.join("discovery-exited").exists()
                                });
                        }
                    }
                    clear_discovery_markers(&dir);
                    set_block(&dir);
                }
                self.last_reply = None;
            }
            StartAction::Retry => {
                let queued = self
                    .queued
                    .take()
                    .ok_or_else(|| "Retry with no queued start".to_owned())?;
                let resp = queued
                    .handle
                    .join()
                    .map_err(|_| "queued capture.start thread panicked".to_owned())?;
                let mut reply = classify_start_response(&resp)?;
                if reply == "conflict" && self.drift == StartDrift::QueuedStartResumesAfterStop {
                    // Drift: re-admits the queued start after `capture.stop` cancelled it.
                    clear_block(&dir);
                    let retry_resp = self
                        .rpc()
                        .send_raw("capture.start", &start_params(queued.arg));
                    clear_discovery_markers(&dir);
                    set_block(&dir);
                    reply = classify_start_response(&retry_resp)?;
                }
                self.last_reply = Some(reply);
            }
            StartAction::Restart => {
                clear_block(&dir);
                self.rpc().call("system.shutdown", &json!({}))?;
                self.rpc = None;
                if let Some(InFlight::Start { handle, .. }) = self.in_flight.take() {
                    let _ = handle.join();
                }
                if let Some(queued) = self.queued.take() {
                    let _ = queued.handle.join();
                }
                if let Some(mut child) = self.daemon.take() {
                    let status = child.0.wait().expect("wait for arbd shutdown");
                    if !status.success() {
                        return Err(format!("arbd exited with {status}"));
                    }
                }
                clear_discovery_markers(&dir);
                set_block(&dir);
                self.last_reply = None;
                self.daemon = Some(spawn_fake_daemon(&self.paths, &self.fake, &dir));
                self.rpc = Some(RpcClient::connect(&self.paths.ipc_endpoint()));
            }
            StartAction::Ack => {
                self.last_reply = None;
            }
        }
        Ok(())
    }

    fn observe(&mut self) -> Result<StartObs, String> {
        let cfg = self.rpc().call("config.get", &json!({}))?;
        let status = self.rpc().call("system.status", &json!({}))?;
        let persisted_enabled = cfg["config"]["capture_enabled"].as_bool().unwrap_or(false);
        let persisted_serial = cfg["config"]["device_serial"].as_str().map(str::to_owned);
        let live = if status["capture"]["active"].as_bool() == Some(true) {
            status["capture"]["serial"].as_str().map(str::to_owned)
        } else {
            None
        };
        Ok(StartObs {
            persisted_enabled,
            persisted_serial,
            live,
            reply: self.last_reply.clone(),
        })
    }
}

fn start_traces() -> Vec<Trace<StartAction, StartObs>> {
    let _ = TYPO;
    replay_common::check_model(START_FILE, &StartModel::default(), project_start)
}

fn make_start(
    fake: &Path,
    drift: StartDrift,
) -> impl Fn(&Trace<StartAction, StartObs>) -> StartProd {
    move |trace| StartProd::new(fake, trace.init, drift)
}

#[test]
fn s3b_start_traces_are_model_executions() {
    let traces = start_traces();
    let steps: usize = traces.iter().map(|t| t.steps.len()).sum();
    println!("S3b start traces: {} traces, {steps} steps", traces.len());
}

#[test]
fn s3b_start_traces_replay_on_real_arbd() {
    let binaries = TempDir::new().unwrap();
    let fake = compile_fake_adb(&binaries);
    let traces = start_traces();
    let steps = replay_common::replay(
        &StartModel::default(),
        &traces,
        make_start(&fake, StartDrift::None),
    )
    .unwrap_or_else(|e| panic!("{e}"));
    println!(
        "S3b start replay: {} traces, {steps} steps on real arbd",
        traces.len()
    );
}

#[test]
fn s3b_start_mutations_are_caught() {
    let binaries = TempDir::new().unwrap();
    let fake = compile_fake_adb(&binaries);
    let traces = start_traces();
    for (mutation, property, drift, trace_idx, expected_step) in [
        (
            StartMutation::PersistTypoOnNotFound,
            "S3b a typo serial is never persisted",
            StartDrift::PersistTypoOnNotFound,
            0,
            "1 (AttachDone)",
        ),
        (
            StartMutation::AutoAttachSwitchesFromPin,
            "S3b auto-attach never switches away from the pin (DS-07)",
            StartDrift::AutoAttachSwitchesFromPin,
            2,
            "7 (AttachDone)",
        ),
        (
            StartMutation::QueuedStartResumesAfterStop,
            "S3b a stop cancels starts queued before it (no resume after stop)",
            StartDrift::QueuedStartResumesAfterStop,
            4,
            "7 (Retry)",
        ),
    ] {
        let path = replay_common::counterexample(StartModel { mutation }, property);
        println!("{mutation:?}: {path:?}");
        let failure = replay_common::assert_drift_rejected(
            &StartModel::default(),
            &traces[trace_idx..=trace_idx],
            make_start(&fake, StartDrift::None),
            make_start(&fake, drift),
        );
        let expected = format!("{} step {expected_step}: expected ", traces[trace_idx].name);
        assert!(failure.starts_with(&expected), "{drift:?}: {failure}");
        println!("{drift:?}: {failure}");
    }
}

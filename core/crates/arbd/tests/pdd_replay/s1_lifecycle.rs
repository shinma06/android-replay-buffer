//! S1 shared-trace replay on real in-process `DaemonServer`s sharing one set of `ArbPaths`.
//!
//! Each model daemon is a `DaemonServer::start` over the same runtime/data directories, so the
//! real single-instance locks decide who listens. The daemon side of every lifecycle step goes
//! through production entry points: the parent-EOF callback is `shutdown_handle().trigger()`
//! (what `arbd --exit-on-stdin-eof` runs when stdin closes), handovers are
//! `system.shutdown_for_handover` over local IPC with the requesting IDE's owner token, a crash
//! auto-save in its post-roll window is the running work, `capture.stop` finishes it, and child
//! exit is `DaemonServer::shutdown` (locks released on return).
//!
//! IDE-side steps (supervisor decisions, project windows, tray, process death) are the Kotlin
//! supervisor's and the OS's; they change no daemon state here. The same traces are replayed on
//! the real `ArbdProcessManager` and real `arbd` processes by the Kotlin
//! `PddS1LifecycleTraceReplayTest`, which runs those steps (the start decision, the version
//! gate of a handover, dispose, a parent killed). Outside this
//! projection: an EOF while work is running (production drains the post-roll early and recovers
//! it on the next start instead of staying in `Listening`), handovers authorised only because the
//! owner died (production requires the owner token and lets the EOF stop the daemon), and an IDE
//! replacing a standalone CLI daemon while the CLI is alive (production accepts any idle unbound
//! daemon; the model also requires the CLI to have exited).
//!
//! The human stop (L-1) runs on production entry points too: `CliDaemonStop` is
//! `arb_os::rpc::stop_daemon` (what `arb-cli daemon stop` calls), the recorded stop is read with
//! `arb_os::rpc::user_stopped`, a passive child rechecks it inside `DaemonServer::start`, and
//! the resident auto-start client's refusal is `RpcClient::connect(.., AutoStartMode::Enabled)`
//! itself, which must answer `StoppedByUser` without spawning. Where the model lets the client
//! start a daemon, the replay starts the in-process `DaemonServer` instead of the `arbd` binary;
//! the real-process path is `arb-tray/tests/daemon_stop_stays_stopped.rs`.

use std::io::BufReader;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use arb_adb::mock::{CaptureEvent, CaptureSourceError, DeviceEventSource};
use arb_adb::wire::{FrameFlags, LogRecordPayload};
use arb_core::analytics::AM_CRASH_EVENT_TAG;
use arb_core::config::CaptureMode;
use arb_os::fs::SingleInstanceLock;
use arb_os::ipc::{DEFAULT_MAX_IPC_LINE_BYTES, LocalIpcStream, read_frame_line, write_frame_line};
use arb_os::paths::ArbPaths;
use arb_os::rpc::{AutoStartMode, RpcClient, RpcClientError};
use arbd::{DaemonConfig, DaemonServer};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::replay_common::{self, Production, Trace};
use super::{Owner, Phase, S1Action, S1Model, S1Mutation, S1State};

const FILE: &str = "lifecycle-s1-traces.json";
const SEC: i64 = 1_000_000_000;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct DaemonObs {
    phase: String,
    owner: String,
    parent_bound: bool,
    busy: bool,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Obs {
    daemons: Vec<Option<DaemonObs>>,
    lock: Option<usize>,
    /// A human stop is on record (`<runtime_dir>/arbd.stopped`).
    stop_recorded: bool,
}

fn owner_name(owner: Owner) -> String {
    match owner {
        Owner::Ide(i) => format!("ide{i}"),
        Owner::Cli => "cli".into(),
    }
}

fn project(s: &S1State) -> Obs {
    Obs {
        daemons: s
            .daemons
            .iter()
            .map(|d| {
                d.map(|d| DaemonObs {
                    phase: match d.phase {
                        Phase::Starting => "starting",
                        Phase::Listening => "listening",
                        Phase::ShuttingDown => "shutting_down",
                    }
                    .into(),
                    owner: owner_name(d.owner),
                    parent_bound: d.parent_bound,
                    busy: d.busy(),
                })
            })
            .collect(),
        lock: s.lock,
        stop_recorded: s.stop_recorded,
    }
}

/// A production deviation the replay must detect (fail-first counterexamples).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Drift {
    None,
    /// The second daemon gets its own runtime directory, so the instance lock never contends.
    SecondDaemonIgnoresLock,
    /// A handover refused because crash work is running is forced through anyway.
    ForcedHandover,
    /// A handover from a non-owner IDE is accepted instead of rejected.
    UnauthorizedHandover,
    /// The parent-EOF callback is not installed.
    EofIgnored,
    /// The resident auto-start client starts a daemon although a human stop is on record.
    StopRecordIgnored,
}

struct VecSource(std::vec::IntoIter<CaptureEvent>);

impl DeviceEventSource for VecSource {
    fn serial(&self) -> &'static str {
        "emulator-5554"
    }

    fn next_event(&mut self) -> Result<Option<CaptureEvent>, CaptureSourceError> {
        Ok(self.0.next())
    }
}

struct Rpc {
    reader: BufReader<LocalIpcStream>,
    writer: LocalIpcStream,
    id: u64,
}

impl Rpc {
    fn connect(endpoint: &Path) -> Result<Self, String> {
        let deadline = Instant::now() + Duration::from_secs(10);
        let stream = loop {
            match LocalIpcStream::connect(endpoint) {
                Ok(stream) => break stream,
                // Windows named pipes report "all instances busy" between accepts.
                Err(e) if Instant::now() < deadline => {
                    let _ = e;
                    thread::sleep(Duration::from_millis(10));
                }
                Err(e) => return Err(format!("connect: {e}")),
            }
        };
        let writer = stream.try_clone().map_err(|e| e.to_string())?;
        Ok(Self {
            reader: BufReader::new(stream),
            writer,
            id: 0,
        })
    }

    fn call(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        self.id += 1;
        let line = json!({"jsonrpc": "2.0", "id": self.id, "method": method, "params": params})
            .to_string();
        write_frame_line(&mut self.writer, &line, DEFAULT_MAX_IPC_LINE_BYTES)
            .map_err(|e| e.to_string())?;
        self.writer.drain().map_err(|e| e.to_string())?;
        let raw = read_frame_line(&mut self.reader, DEFAULT_MAX_IPC_LINE_BYTES)
            .map_err(|e| e.to_string())?
            .ok_or("connection closed")?;
        let response: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
        match response.get("error") {
            Some(error) => Err(format!("{method}: {error}")),
            None => Ok(response["result"].clone()),
        }
    }
}

/// One crash auto-save in its post-roll window: the running work of a daemon.
fn crash_events(n: i64) -> Vec<CaptureEvent> {
    let t = (n + 1) * 10_000 * SEC;
    let mut raw = Vec::new();
    raw.extend_from_slice(&AM_CRASH_EVENT_TAG.to_le_bytes());
    raw.push(3);
    raw.push(9);
    let int = |b: &mut Vec<u8>, v: i32| {
        b.push(0);
        b.extend_from_slice(&v.to_le_bytes());
    };
    let text = |b: &mut Vec<u8>, s: &str| {
        b.push(2);
        b.extend_from_slice(&u32::try_from(s.len()).expect("len").to_le_bytes());
        b.extend_from_slice(s.as_bytes());
    };
    int(&mut raw, 0);
    int(&mut raw, 42);
    text(&mut raw, "com.example.s1");
    int(&mut raw, 8_929_190);
    text(&mut raw, "java.lang.IllegalStateException");
    text(&mut raw, &format!("s1 replay crash {n}"));
    text(&mut raw, "MainActivity.kt");
    int(&mut raw, 42);
    int(&mut raw, 0);
    let wall = 1_700_000_000 * SEC + t;
    vec![
        CaptureEvent::Heartbeat {
            pc_cont_ns: t - 1,
            boot_id: "boot-s1".into(),
            payload: arb_adb::wire::HeartbeatPayload {
                boottime_ns: t - 1,
                monotonic_ns: t - 1,
                realtime_ns: wall - 1,
                streams: Vec::new(),
            },
        },
        CaptureEvent::LogRecord {
            pc_cont_ns: t,
            boot_id: "boot-s1".into(),
            flags: FrameFlags::NONE,
            payload: LogRecordPayload {
                device_read_boottime_ns: t,
                log_sec: u32::try_from(wall / SEC).expect("sec"),
                log_nsec: u32::try_from(wall % SEC).expect("nsec"),
                pid: 1000,
                tid: 1000,
                lid: 2,
                uid: 1000,
                hdr_size: 28,
                priority: 0,
                record_flags: 0x01,
                payload: raw,
            },
        },
    ]
}

struct Slot {
    owner: Owner,
    bound: bool,
    server: Option<DaemonServer>,
    rpc: Option<Rpc>,
    /// Lost the lock race: exits without ever listening.
    refused: bool,
}

pub(crate) struct Prod {
    tmp: tempfile::TempDir,
    paths: ArbPaths,
    slots: [Option<Slot>; 2],
    crashes: i64,
    drift: Drift,
    /// Init 2: a resident `arb-tray --auto-start` is attached.
    auto_tray: bool,
}

fn token(i: usize) -> String {
    format!("ide-{i}")
}

impl Prod {
    pub(crate) fn new(init: usize, drift: Drift) -> Self {
        let tmp = tempfile::tempdir().expect("tempdir");
        let paths = ArbPaths {
            data_dir: tmp.path().join("data"),
            cache_dir: tmp.path().join("cache"),
            runtime_dir: tmp.path().join("run"),
        };
        let mut prod = Self {
            tmp,
            paths,
            slots: [None, None],
            crashes: 0,
            drift,
            auto_tray: init == 2,
        };
        if init == 1 {
            // A standalone daemon the CLI started before any IDE.
            prod.slots[0] = Some(Slot {
                owner: Owner::Cli,
                bound: false,
                server: None,
                rpc: None,
                refused: false,
            });
            prod.start(0).expect("standalone daemon");
        }
        prod
    }

    fn free_slot(&self) -> Result<usize, String> {
        (0..2)
            .find(|&d| self.slots[d].is_none())
            .ok_or_else(|| "no free daemon slot".into())
    }

    fn slot(&mut self, d: usize) -> Result<&mut Slot, String> {
        self.slots[d]
            .as_mut()
            .ok_or_else(|| format!("no daemon {d}"))
    }

    fn start(&mut self, d: usize) -> Result<(), String> {
        let mut paths = self.paths.clone();
        if self.drift == Drift::SecondDaemonIgnoresLock && d == 1 {
            paths.runtime_dir = self.tmp.path().join("run-1");
            paths.data_dir = self.tmp.path().join("data-1");
        }
        let slot = self.slots[d].as_ref().ok_or("no spawn")?;
        let mut config = DaemonConfig::new(paths);
        if slot.owner == Owner::Cli {
            config = config.passive_start();
        }
        if slot.bound {
            config = config.bound_to_parent();
            if let Owner::Ide(i) = slot.owner {
                config = config.with_handover_owner(token(i));
            }
        }
        match DaemonServer::start(config) {
            Ok(server) => {
                let mut rpc = Rpc::connect(server.endpoint())?;
                rpc.call(
                    "config.update",
                    &json!({"crash_autosave_post_roll_ms": 10_000, "crash_autosave_cooldown_secs": 1}),
                )?;
                let slot = self.slot(d)?;
                slot.server = Some(server);
                slot.rpc = Some(rpc);
            }
            Err(arbd::error::DaemonError::Os(arb_os::OsError::LockContended { .. })) => {
                self.slot(d)?.refused = true;
            }
            Err(arbd::error::DaemonError::Io(e))
                if e.kind() == std::io::ErrorKind::Interrupted
                    && arb_os::rpc::user_stopped(&self.paths) =>
            {
                self.slot(d)?.refused = true;
            }
            Err(e) => return Err(format!("start: {e}")),
        }
        Ok(())
    }

    fn listening(&self) -> Option<usize> {
        (0..2).find(|&d| {
            self.slots[d]
                .as_ref()
                .and_then(|s| s.server.as_ref())
                .is_some_and(|s| !s.is_shutting_down())
        })
    }

    /// A daemon is listening or about to start (the model's `live_daemon`).
    fn live(&self) -> bool {
        self.listening().is_some()
            || self
                .slots
                .iter()
                .flatten()
                .any(|s| s.server.is_none() && !s.refused)
    }

    fn spawn_standalone(&mut self) -> Result<(), String> {
        let d = self.free_slot()?;
        self.slots[d] = Some(Slot {
            owner: Owner::Cli,
            bound: false,
            server: None,
            rpc: None,
            refused: false,
        });
        Ok(())
    }

    /// Production's single auto-start gate, asked while a human stop is on record: it must
    /// spawn nothing. `spawn_daemon_process` creates `arbd.log` before it spawns, so the missing
    /// log proves the gate held, also when a daemon that is shutting down still accepted the
    /// connection (a transport error instead of `StoppedByUser`). Only called with the record
    /// present, so a working gate never reaches `spawn_daemon_process`.
    fn auto_start_refused(&self) -> Result<bool, String> {
        let outcome = RpcClient::connect(&self.paths, AutoStartMode::Enabled);
        if self.paths.runtime_dir.join("arbd.log").exists() {
            return Err("auto-start went past the recorded stop and spawned arbd".into());
        }
        if !self.live_or_stopping() && !matches!(outcome, Err(RpcClientError::StoppedByUser)) {
            return Err(format!(
                "with nothing listening the gate must answer StoppedByUser, got {:?}",
                outcome.err().map(|e| e.to_string())
            ));
        }
        Ok(true)
    }

    /// Some daemon process of this replay still exists (serving, starting or shutting down).
    fn live_or_stopping(&self) -> bool {
        self.slots.iter().flatten().any(|s| !s.refused)
    }

    fn rpc(&mut self, d: usize) -> Result<&mut Rpc, String> {
        self.slot(d)?
            .rpc
            .as_mut()
            .ok_or_else(|| format!("daemon {d} has no connection"))
    }

    fn busy(&mut self, d: usize) -> Result<bool, String> {
        let status = self.rpc(d)?.call("system.status", &json!({}))?;
        Ok(status["crash_autosave"]["in_flight"] == true)
    }

    fn handover(&mut self, d: usize, owner: Option<&str>) -> Result<bool, String> {
        let reply = self
            .rpc(d)?
            .call("system.shutdown_for_handover", &json!({"owner": owner}))?;
        Ok(reply["ok"] == true)
    }
}

impl Drop for Prod {
    fn drop(&mut self) {
        for slot in self.slots.iter_mut().flatten() {
            slot.rpc = None;
            if let Some(server) = slot.server.take() {
                server.shutdown();
            }
        }
    }
}

impl Production<S1Action, Obs> for Prod {
    fn apply(&mut self, action: &S1Action) -> Result<(), String> {
        match *action {
            // Kotlin supervisor, IDE windows, tray and OS process death: no daemon-side call.
            S1Action::OpenProject(_)
            | S1Action::CloseWindow(_)
            | S1Action::SupervisorTick(_)
            | S1Action::CliExit
            | S1Action::Dispose(_)
            | S1Action::Kill9(_) => {}
            S1Action::Spawn(i) => {
                let d = self.free_slot()?;
                self.slots[d] = Some(Slot {
                    owner: Owner::Ide(i),
                    bound: true,
                    server: None,
                    rpc: None,
                    refused: false,
                });
            }
            S1Action::AcquireLock(d) => self.start(d)?,
            S1Action::QueueCrash(d) => {
                self.crashes += 1;
                let events = crash_events(self.crashes);
                self.slot(d)?
                    .server
                    .as_ref()
                    .ok_or("not running")?
                    .ingest_device_source_with_mode(
                        &mut VecSource(events.into_iter()),
                        CaptureMode::LogsOnly,
                    )
                    .map_err(|e| e.to_string())?;
                if !self.busy(d)? {
                    return Err("the crash post-roll did not start".into());
                }
            }
            S1Action::FinishCrash(d) => {
                self.rpc(d)?.call("capture.stop", &json!({}))?;
                let deadline = Instant::now() + Duration::from_secs(60);
                while self.busy(d)? {
                    if Instant::now() > deadline {
                        return Err("crash save did not finish".into());
                    }
                    thread::sleep(Duration::from_millis(20));
                }
            }
            S1Action::HandoverRequest(i) => {
                let d = self.listening().ok_or("no listening daemon")?;
                if !self.handover(d, Some(&token(i)))? {
                    return Err("handover refused".into());
                }
            }
            S1Action::CliUpgrade => {
                if let Some(d) = self.listening() {
                    if !self.handover(d, None)? {
                        return Err("CLI handover refused".into());
                    }
                } else {
                    if arb_os::rpc::user_stopped(&self.paths) {
                        return Err("stopped by the user: the launcher does not auto-start".into());
                    }
                    self.spawn_standalone()?;
                }
            }
            S1Action::CliDaemonStop => {
                let serving = self.listening();
                let stopped = arb_os::rpc::stop_daemon(&self.paths);
                match (serving, stopped) {
                    (Some(d), Ok(_)) => {
                        // `system.shutdown` is answered first and takes effect right after.
                        let deadline = Instant::now() + Duration::from_secs(10);
                        while !self
                            .slot(d)?
                            .server
                            .as_ref()
                            .ok_or("server")?
                            .is_shutting_down()
                        {
                            if Instant::now() > deadline {
                                return Err("system.shutdown did not take effect".into());
                            }
                            thread::sleep(Duration::from_millis(5));
                        }
                    }
                    (Some(_), Err(e)) => return Err(format!("daemon stop: {e}")),
                    (None, Ok(_)) => {
                        return Err("daemon stop reached a daemon nobody serves".into());
                    }
                    // Nothing listens: the stop is recorded and the command reports the miss.
                    (None, Err(_)) => {}
                }
            }
            S1Action::CliDaemonStart => {
                arb_os::rpc::clear_user_stop(&self.paths).map_err(|e| e.to_string())?;
                if !self.live() {
                    self.spawn_standalone()?;
                }
            }
            S1Action::AutoTrayTick => {
                if !self.auto_tray || self.live() {
                    return Err("no auto-start: no resident tray, or a daemon is live".into());
                }
                if arb_os::rpc::user_stopped(&self.paths) && self.auto_start_refused()? {
                    return Err("stopped by the user: the tray does not auto-start".into());
                }
                self.spawn_standalone()?;
            }
            S1Action::ObserveEof(d) => {
                if self.drift != Drift::EofIgnored {
                    let server = self.slot(d)?.server.as_ref().ok_or("not running")?;
                    server.shutdown_handle().trigger();
                }
            }
            S1Action::ChildExit(d) => {
                let mut slot = self.slots[d].take().ok_or("no daemon")?;
                slot.rpc = None;
                if let Some(server) = slot.server.take() {
                    if !server.is_shutting_down() {
                        self.slots[d] = Some(slot);
                        return Err("the daemon is still serving".into());
                    }
                    server.shutdown();
                }
            }
            other => return Err(format!("{other:?} is outside the replay projection")),
        }
        Ok(())
    }

    fn observe(&mut self) -> Result<Obs, String> {
        let mut daemons = Vec::new();
        let mut running = Vec::new();
        for d in 0..2 {
            let Some(slot) = self.slots[d].as_ref() else {
                daemons.push(None);
                continue;
            };
            let (owner, bound) = (owner_name(slot.owner), slot.bound);
            let (phase, parent_bound, busy) = match &slot.server {
                None if slot.refused => ("shutting_down", bound, false),
                None => ("starting", bound, false),
                Some(server) if server.is_shutting_down() => {
                    running.push(d);
                    ("shutting_down", bound, false)
                }
                Some(_) => {
                    running.push(d);
                    let hello = self.rpc(d)?.call("system.hello", &json!({}))?;
                    let busy = self.busy(d)?;
                    ("listening", hello["parent_bound"] == true, busy)
                }
            };
            daemons.push(Some(DaemonObs {
                phase: phase.into(),
                owner,
                parent_bound,
                busy,
            }));
        }
        let free = SingleInstanceLock::try_acquire(self.paths.lock_file()).is_ok();
        // The lock is attributed to the oldest running daemon; a second running daemon then
        // shows up as a phase the model does not allow, so the replay reports it as a divergence.
        let lock = match (running.first(), free) {
            (_, true) => None,
            (Some(d), false) => Some(*d),
            (None, false) => return Err("the daemon lock is held by no running daemon".into()),
        };
        Ok(Obs {
            daemons,
            lock,
            stop_recorded: arb_os::rpc::user_stopped(&self.paths),
        })
    }

    fn probes(&self) -> Vec<S1Action> {
        vec![
            S1Action::HandoverRequest(0),
            S1Action::HandoverRequest(1),
            S1Action::AutoTrayTick,
        ]
    }

    /// While a daemon runs a crash save, or when the requester does not own a bound daemon,
    /// the model refuses every handover and so must production. Other refusals are the IDE's
    /// version gate (`shouldRestartForIdentity`), which this daemon-side replay does not run.
    fn refuses(&mut self, action: &S1Action) -> Result<bool, String> {
        if *action == S1Action::AutoTrayTick {
            // The model disables a poll's auto-start when no resident tray exists, a daemon is
            // live or no slot is free (nothing to refuse), or while a human stop is on record:
            // then production's gate itself must refuse.
            if !self.auto_tray || self.live() || !arb_os::rpc::user_stopped(&self.paths) {
                return Ok(true);
            }
            if self.drift == Drift::StopRecordIgnored {
                self.spawn_standalone()?;
                return Ok(false);
            }
            return self.auto_start_refused();
        }
        let S1Action::HandoverRequest(i) = *action else {
            return Ok(true);
        };
        let Some(d) = self.listening() else {
            return Ok(true);
        };
        let slot = self.slots[d].as_ref().ok_or("slot")?;
        let foreign_owner = slot.bound && slot.owner != Owner::Ide(i);
        let busy = self.busy(d)?;
        if !busy && !foreign_owner {
            return Ok(true);
        }
        let inject_drift = (self.drift == Drift::ForcedHandover && busy && !foreign_owner)
            || (self.drift == Drift::UnauthorizedHandover && foreign_owner && !busy);
        if inject_drift {
            let server = self.slot(d)?.server.as_ref().ok_or("server")?;
            server.shutdown_handle().trigger();
            return Ok(false);
        }
        Ok(!self.handover(d, Some(&token(i)))?)
    }
}

fn traces() -> Vec<Trace<S1Action, Obs>> {
    replay_common::check_model(FILE, &S1Model::default(), project)
}

fn make(drift: Drift) -> impl Fn(&Trace<S1Action, Obs>) -> Prod {
    move |trace| Prod::new(trace.init, drift)
}

#[test]
fn s1_traces_are_model_executions() {
    let traces = traces();
    let steps: usize = traces.iter().map(|t| t.steps.len()).sum();
    println!("S1 traces: {} traces, {steps} steps", traces.len());
}

#[test]
fn s1_traces_replay_on_real_daemons() {
    let traces = traces();
    let steps = replay_common::replay(&S1Model::default(), &traces, make(Drift::None))
        .unwrap_or_else(|e| panic!("{e}"));
    println!(
        "S1 replay: {} traces, {steps} steps on DaemonServer",
        traces.len()
    );
}

#[test]
fn s1_mutations_are_caught() {
    for (mutation, property, drift) in [
        (
            S1Mutation::LockNotExclusive,
            "S1 single lock owner",
            Drift::SecondDaemonIgnoresLock,
        ),
        (
            S1Mutation::HandoverIgnoresWork,
            "S1 no forced replacement with work",
            Drift::ForcedHandover,
        ),
        (
            S1Mutation::EofIgnored,
            "S1 parents dead ⇒ drain stops bound children",
            Drift::EofIgnored,
        ),
        (
            S1Mutation::StopRecordIgnored,
            "S1 human stop is not auto-revived",
            Drift::StopRecordIgnored,
        ),
    ] {
        let path = replay_common::counterexample(S1Model { mutation }, property);
        println!("{mutation:?}: {path:?}");
        let failure = replay_common::assert_drift_rejected(
            &S1Model::default(),
            &traces(),
            make(Drift::None),
            make(drift),
        );
        let expected = match drift {
            Drift::SecondDaemonIgnoresLock => "(AcquireLock(1)): expected Obs",
            Drift::ForcedHandover => {
                "(FinishCrash(0)): production accepted disabled HandoverRequest(0)"
            }
            Drift::EofIgnored => "(ObserveEof(0)): expected Obs",
            Drift::StopRecordIgnored => "production accepted disabled AutoTrayTick",
            _ => unreachable!("drift paired with a model mutation"),
        };
        assert!(
            failure.contains(expected),
            "{drift:?}: expected {expected}, got {failure}"
        );
        println!("{drift:?}: {failure}");
    }
    let unauth = replay_common::assert_drift_rejected(
        &S1Model::default(),
        &traces(),
        make(Drift::None),
        make(Drift::UnauthorizedHandover),
    );
    assert!(
        unauth.contains("accepted disabled HandoverRequest(1)"),
        "UnauthorizedHandover must be caught on non-owner probe, got: {unauth}"
    );
    println!("UnauthorizedHandover: {unauth}");
    // L-3: the IDE's version gate lives in `ArbdProcessManager` (Kotlin), so the production
    // drift is rejected by `PddS1LifecycleTraceReplayTest`; here the model must flag it.
    let path = replay_common::counterexample(
        S1Model {
            mutation: S1Mutation::HandoverIgnoresVersion,
        },
        "S1 healthy same-version daemon is reused, never replaced",
    );
    println!("HandoverIgnoresVersion: {path:?}");
}

//! L-1: `arb-cli daemon stop` stays stopped while `arb-tray --auto-start` is attached.
//!
//! Real processes only: the `arb-tray`, `arbd` and `arb-cli` binaries of this build. The tray
//! runs `--headless --auto-start` and polls every 100 ms; before the stop record existed it
//! brought the daemon back on the next poll after a human stop. The test stops an armed daemon
//! and watches the endpoint for thirty polls: nothing may listen, the tray must stay alive, and
//! only an explicit start (`arb-cli daemon start`, or launching the tray) brings the daemon back.
//! Launching `arb-tray --auto-start` again while a tray is resident is that start too: the
//! second launch exits, and the daemon is back before it does.
//!
//! `arbd` and `arb-cli` are sibling workspace binaries: `cargo test --workspace` (verify.sh, CI)
//! builds every binary into one directory before any test runs.

#![cfg(feature = "native-tray")]

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use arb_os::fs::SingleInstanceLock;
use arb_os::paths::ArbPaths;
use arb_os::rpc::{AutoStartMode, RpcClient};
use arb_tray::controller::TrayAlert;
use arb_tray::instance::{TrayInstance, acquire_tray_instance};
use serde_json::{Value, json};

const POLL: Duration = Duration::from_millis(100);
/// Thirty tray polls: far beyond the one poll the old respawn needed.
const QUIET_WINDOW: Duration = Duration::from_secs(3);

fn sibling_bin(name: &str) -> PathBuf {
    let path = Path::new(env!("CARGO_BIN_EXE_arb-tray"))
        .with_file_name(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.is_file(),
        "{} is missing: run `cargo test --workspace` (or `cargo build -p {name}`) first",
        path.display()
    );
    path
}

fn hermetic_paths(root: &Path) -> ArbPaths {
    ArbPaths {
        data_dir: root.join("d"),
        cache_dir: root.join("c"),
        runtime_dir: root.join("r"),
    }
}

/// Directory flags plus an environment that never reaches a real device or the user's ARB.
fn command(bin: &Path, paths: &ArbPaths) -> Command {
    let mut cmd = Command::new(bin);
    cmd.arg("--data-dir")
        .arg(&paths.data_dir)
        .arg("--cache-dir")
        .arg(&paths.cache_dir)
        .arg("--runtime-dir")
        .arg(&paths.runtime_dir)
        .env("ARB_DAEMON_PATH", sibling_bin("arbd"))
        .env("ARB_ADB_PATH", paths.data_dir.join("no-adb"))
        // The default auto-start wait (5 s) is for a desktop; a loaded CI runner starts slower.
        .env("ARB_AUTO_START_TIMEOUT_MS", "60000")
        .env_remove("ARB_DAEMON_BIN")
        .stdin(Stdio::null());
    cmd
}

struct Tray(Child);

impl Tray {
    fn spawn(paths: &ArbPaths) -> Self {
        Self::resident(paths, AutoStartMode::Enabled).0
    }

    /// A resident headless tray polling every [`POLL`]. Its stderr, where it reports
    /// transitions such as "arbd に再接続しました", goes to the returned file.
    fn resident(paths: &ArbPaths, auto_start: AutoStartMode) -> (Self, PathBuf) {
        fs::create_dir_all(&paths.cache_dir).expect("create cache_dir for tray capture");
        let log = paths.cache_dir.join("tray-1.err");
        let mut cmd = command(Path::new(env!("CARGO_BIN_EXE_arb-tray")), paths);
        cmd.arg("--headless");
        if auto_start == AutoStartMode::Enabled {
            cmd.arg("--auto-start");
        }
        let child = cmd
            .arg("--poll-interval-ms")
            .arg(POLL.as_millis().to_string())
            .stdout(Stdio::null())
            .stderr(Stdio::from(
                File::create(&log).expect("create tray stderr file"),
            ))
            .spawn()
            .expect("spawn arb-tray");
        (Self(child), log)
    }

    fn is_alive(&mut self) -> bool {
        self.0.try_wait().expect("poll child status").is_none()
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        if self.is_alive() {
            let _ = self.0.kill();
        }
        let _ = self.0.wait();
    }
}

/// Stops whatever daemon still serves `paths` when the test ends, pass or fail.
struct StopDaemonOnDrop<'a>(&'a ArbPaths);

impl Drop for StopDaemonOnDrop<'_> {
    fn drop(&mut self) {
        if let Ok(mut client) = RpcClient::connect_endpoint(&self.0.ipc_endpoint()) {
            let _ = client.call("system.shutdown", json!({}));
        }
        let _ = wait_until(Duration::from_secs(10), || {
            SingleInstanceLock::try_acquire(self.0.lock_file()).is_ok()
        });
    }
}

/// Runs `arb-cli` capturing stdout/stderr via files rather than `Command::output()` pipes.
///
/// On Windows, `arb-cli daemon start` / `--auto-start capture start` spawns a detached `arbd`
/// child that inherits open pipe write ends from `Command::output()`, which would otherwise block
/// pipe EOF forever after `arb-cli` exits.
fn cli(paths: &ArbPaths, args: &[&str]) -> Output {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    fs::create_dir_all(&paths.cache_dir).expect("create cache_dir for cli capture");
    let out_path = paths.cache_dir.join(format!("cli-{seq}.out"));
    let err_path = paths.cache_dir.join(format!("cli-{seq}.err"));
    let out_file = File::create(&out_path).expect("create cli stdout file");
    let err_file = File::create(&err_path).expect("create cli stderr file");
    let status = command(&sibling_bin("arb-cli"), paths)
        .arg("--json")
        .args(args)
        .stdout(Stdio::from(out_file))
        .stderr(Stdio::from(err_file))
        .status()
        .expect("run arb-cli");
    Output {
        status,
        stdout: fs::read(&out_path).expect("read captured CLI stdout"),
        stderr: fs::read(&err_path).expect("read captured CLI stderr"),
    }
}

/// Launches `arb-tray` again while one is resident and waits for it to exit: one that stays up
/// is a duplicate tray. Output goes to files, as in [`cli`]: with `--auto-start` it may spawn a
/// detached `arbd`. `--headless` only keeps a broken lock from opening a second icon; the
/// already-running path runs before the icon mode matters.
fn relaunch_tray(paths: &ArbPaths, auto_start: AutoStartMode) -> Output {
    static SEQ: AtomicUsize = AtomicUsize::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    fs::create_dir_all(&paths.cache_dir).expect("create cache_dir for tray capture");
    let out_path = paths.cache_dir.join(format!("tray-2-{seq}.out"));
    let err_path = paths.cache_dir.join(format!("tray-2-{seq}.err"));
    let mut cmd = command(Path::new(env!("CARGO_BIN_EXE_arb-tray")), paths);
    cmd.arg("--headless");
    if auto_start == AutoStartMode::Enabled {
        cmd.arg("--auto-start");
    }
    let mut second = Tray(
        cmd.stdout(Stdio::from(
            File::create(&out_path).expect("create tray stdout"),
        ))
        .stderr(Stdio::from(
            File::create(&err_path).expect("create tray stderr"),
        ))
        .spawn()
        .expect("spawn the second arb-tray"),
    );
    assert!(
        wait_until(Duration::from_secs(90), || !second.is_alive()),
        "the second arb-tray stayed resident next to the first"
    );
    let status = second.0.wait().expect("second arb-tray status");
    Output {
        status,
        stdout: fs::read(&out_path).expect("read captured tray stdout"),
        stderr: fs::read(&err_path).expect("read captured tray stderr"),
    }
}

/// The resident tray still owns the single-instance lock: no duplicate replaced it.
fn assert_resident_tray(paths: &ArbPaths, tray: &mut Tray, context: &str) {
    assert!(tray.is_alive(), "{context}: the resident tray exited");
    assert!(
        matches!(
            acquire_tray_instance(paths),
            Ok(TrayInstance::AlreadyRunning)
        ),
        "{context}: the resident tray no longer holds the tray lock"
    );
}

/// The resident tray noticed the daemon come back ([`TrayAlert::DaemonOnline`]).
fn assert_tray_reconnected(log: &Path, context: &str) {
    let online = TrayAlert::DaemonOnline.message();
    assert!(
        wait_until(Duration::from_secs(30), || {
            fs::read_to_string(log).is_ok_and(|text| text.contains(&online))
        }),
        "{context}: the resident tray did not reconnect: {}",
        fs::read_to_string(log).unwrap_or_default()
    );
}

fn wait_until(timeout: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if done() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        thread::sleep(Duration::from_millis(25));
    }
}

fn hello(paths: &ArbPaths) -> Option<Value> {
    RpcClient::connect_endpoint(&paths.ipc_endpoint())
        .ok()?
        .verify_hello()
        .ok()
}

fn await_daemon(paths: &ArbPaths, context: &str) -> u64 {
    let mut pid = None;
    assert!(
        wait_until(Duration::from_secs(30), || {
            pid = hello(paths).and_then(|h| h["pid"].as_u64());
            pid.is_some()
        }),
        "{context}: arbd did not answer system.hello"
    );
    pid.expect("pid")
}

/// The daemon exited (its lock is free) and stays away for [`QUIET_WINDOW`] of tray polls.
fn assert_stays_stopped(paths: &ArbPaths, tray: &mut Tray, context: &str) {
    assert!(
        wait_until(Duration::from_secs(20), || {
            RpcClient::connect_endpoint(&paths.ipc_endpoint()).is_err()
        }),
        "{context}: arbd kept listening after daemon stop"
    );
    let quiet_until = Instant::now() + QUIET_WINDOW;
    while Instant::now() < quiet_until {
        assert!(
            RpcClient::connect_endpoint(&paths.ipc_endpoint()).is_err(),
            "{context}: arb-tray --auto-start revived the daemon the human stopped"
        );
        thread::sleep(Duration::from_millis(25));
    }
    // Only now: holding the lock earlier could make a reviving daemon lose its election and
    // hide the very regression this test exists for.
    drop(
        SingleInstanceLock::try_acquire(paths.lock_file())
            .unwrap_or_else(|err| panic!("{context}: an arbd process is still alive: {err}")),
    );
    assert!(
        tray.is_alive(),
        "{context}: the tray must stay alive, stopped"
    );
    assert!(
        arb_os::rpc::user_stopped(paths),
        "{context}: the stop stays on record"
    );
}

#[test]
fn daemon_stop_stays_stopped_until_an_explicit_start() {
    let tmp = tempfile::Builder::new().prefix("am2").tempdir().unwrap();
    let paths = hermetic_paths(tmp.path());
    let _cleanup = StopDaemonOnDrop(&paths);

    // Launching the tray is an explicit start: it ends an earlier recorded stop.
    arb_os::rpc::record_user_stop(&paths).unwrap();
    let mut tray = Tray::spawn(&paths);
    let first = await_daemon(&paths, "tray launch");
    assert!(!arb_os::rpc::user_stopped(&paths));

    // Arm recording. There is no adb here, so the start itself fails; the setting is armed.
    let _ = cli(&paths, &["capture", "start"]);
    let mut client = RpcClient::connect_endpoint(&paths.ipc_endpoint()).unwrap();
    let status = client.call("system.status", json!({})).unwrap();
    assert_eq!(status["capture_enabled"], true, "{status}");
    drop(client);

    let stop = cli(&paths, &["daemon", "stop"]);
    assert!(stop.status.success(), "daemon stop: {stop:?}");
    assert_stays_stopped(&paths, &mut tray, "first stop");

    // A read through an auto-start client is not a start either.
    let read = cli(&paths, &["--auto-start", "status"]);
    assert!(!read.status.success(), "status must fail: {read:?}");
    assert!(
        String::from_utf8_lossy(&read.stdout).contains("stopped by the user")
            || String::from_utf8_lossy(&read.stderr).contains("stopped by the user"),
        "{read:?}"
    );
    assert_stays_stopped(&paths, &mut tray, "auto-start read");

    // The explicit start brings it back, and a later stop is honoured again.
    let start = cli(&paths, &["daemon", "start"]);
    assert!(start.status.success(), "daemon start: {start:?}");
    let second = await_daemon(&paths, "daemon start");
    assert_ne!(first, second, "a new daemon process serves the endpoint");
    assert!(!arb_os::rpc::user_stopped(&paths));

    let stop = cli(&paths, &["daemon", "stop"]);
    assert!(stop.status.success(), "second daemon stop: {stop:?}");
    assert_stays_stopped(&paths, &mut tray, "second stop");

    // `capture start` with auto-start is the other explicit start of the CLI.
    let _ = cli(&paths, &["--auto-start", "capture", "start"]);
    let third = await_daemon(&paths, "capture start");
    assert_ne!(second, third);
    assert!(!arb_os::rpc::user_stopped(&paths));
}

/// The resident client decided to launch before stop, but the scheduled child has only now
/// reached arbd startup. Its inherited launch reason must still honor that later stop.
#[test]
fn already_launched_passive_child_honors_stop_before_listen() {
    let tmp = tempfile::Builder::new().prefix("am2").tempdir().unwrap();
    let paths = hermetic_paths(tmp.path());
    arb_os::rpc::record_user_stop(&paths).unwrap();
    let mut daemon = Tray(
        command(&sibling_bin("arbd"), &paths)
            .env(arb_os::rpc::PASSIVE_START_ENV, "1")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    assert!(
        wait_until(Duration::from_secs(10), || !daemon.is_alive()),
        "passive arbd kept running after the stop"
    );
    assert!(arb_os::rpc::user_stopped(&paths));
    assert!(hello(&paths).is_none());
}

/// `SPEC-06`: launching `arb-tray --auto-start` is an explicit start even while a tray is
/// resident. The second launch ends the recorded stop, brings `arbd` back before it exits, and
/// leaves the resident tray as the only one.
#[test]
fn relaunching_the_tray_starts_the_daemon_the_human_stopped() {
    let tmp = tempfile::Builder::new().prefix("am2").tempdir().unwrap();
    let paths = hermetic_paths(tmp.path());
    let _cleanup = StopDaemonOnDrop(&paths);
    let (mut tray, tray_log) = Tray::resident(&paths, AutoStartMode::Enabled);
    let first = await_daemon(&paths, "tray launch");

    let stop = cli(&paths, &["daemon", "stop"]);
    assert!(stop.status.success(), "daemon stop: {stop:?}");
    assert_stays_stopped(&paths, &mut tray, "stop");

    let relaunch = relaunch_tray(&paths, AutoStartMode::Enabled);
    assert!(relaunch.status.success(), "relaunch: {relaunch:?}");
    assert!(!arb_os::rpc::user_stopped(&paths), "{relaunch:?}");
    let second = hello(&paths)
        .and_then(|h| h["pid"].as_u64())
        .unwrap_or_else(|| panic!("arbd is not running once the relaunch exits: {relaunch:?}"));
    assert_ne!(first, second, "a new daemon process serves the endpoint");
    assert_resident_tray(&paths, &mut tray, "relaunch");
    assert_tray_reconnected(&tray_log, "relaunch");
}

/// A resident tray without `--auto-start` never starts `arbd` itself, so the relaunch must.
#[test]
fn relaunching_the_tray_starts_the_daemon_next_to_a_tray_without_auto_start() {
    let tmp = tempfile::Builder::new().prefix("am2").tempdir().unwrap();
    let paths = hermetic_paths(tmp.path());
    let _cleanup = StopDaemonOnDrop(&paths);
    let start = cli(&paths, &["daemon", "start"]);
    assert!(start.status.success(), "daemon start: {start:?}");
    let first = await_daemon(&paths, "daemon start");
    let (mut tray, tray_log) = Tray::resident(&paths, AutoStartMode::Disabled);

    let stop = cli(&paths, &["daemon", "stop"]);
    assert!(stop.status.success(), "daemon stop: {stop:?}");
    assert_stays_stopped(&paths, &mut tray, "stop");

    let relaunch = relaunch_tray(&paths, AutoStartMode::Enabled);
    assert!(relaunch.status.success(), "relaunch: {relaunch:?}");
    assert!(!arb_os::rpc::user_stopped(&paths), "{relaunch:?}");
    let second = hello(&paths)
        .and_then(|h| h["pid"].as_u64())
        .unwrap_or_else(|| panic!("arbd is not running once the relaunch exits: {relaunch:?}"));
    assert_ne!(first, second, "a new daemon process serves the endpoint");
    assert_resident_tray(&paths, &mut tray, "relaunch");
    assert_tray_reconnected(&tray_log, "relaunch");
}

/// Launching `arb-tray` without `--auto-start` is not a start: the stop stays on record.
#[test]
fn relaunching_the_tray_without_auto_start_keeps_the_stop() {
    let tmp = tempfile::Builder::new().prefix("am2").tempdir().unwrap();
    let paths = hermetic_paths(tmp.path());
    let _cleanup = StopDaemonOnDrop(&paths);
    let (mut tray, _tray_log) = Tray::resident(&paths, AutoStartMode::Enabled);
    await_daemon(&paths, "tray launch");

    let stop = cli(&paths, &["daemon", "stop"]);
    assert!(stop.status.success(), "daemon stop: {stop:?}");
    assert_stays_stopped(&paths, &mut tray, "stop");

    let relaunch = relaunch_tray(&paths, AutoStartMode::Disabled);
    assert!(relaunch.status.success(), "relaunch: {relaunch:?}");
    assert_stays_stopped(&paths, &mut tray, "relaunch without --auto-start");
    assert_resident_tray(&paths, &mut tray, "relaunch without --auto-start");
}

/// A relaunch next to a running daemon leaves that daemon alone.
#[test]
fn relaunching_the_tray_keeps_a_running_daemon() {
    let tmp = tempfile::Builder::new().prefix("am2").tempdir().unwrap();
    let paths = hermetic_paths(tmp.path());
    let _cleanup = StopDaemonOnDrop(&paths);
    let (mut tray, _tray_log) = Tray::resident(&paths, AutoStartMode::Enabled);
    let first = await_daemon(&paths, "tray launch");

    let relaunch = relaunch_tray(&paths, AutoStartMode::Enabled);
    assert!(relaunch.status.success(), "relaunch: {relaunch:?}");
    assert_eq!(
        hello(&paths).and_then(|h| h["pid"].as_u64()),
        Some(first),
        "the running arbd was replaced: {relaunch:?}"
    );
    assert!(!arb_os::rpc::user_stopped(&paths));
    assert_resident_tray(&paths, &mut tray, "relaunch");
}

//! L-2 (non-interference): MCP never starts, stops or revives `arbd`.
//!
//! Real processes only. An armed daemon (`capture_enabled = true`) is stopped by the human with
//! `arb-cli daemon stop`; a later MCP session (`initialize` + read-only tools, on every protocol
//! revision, with and without the packaged launcher's `--upgrade-if-needed`) must leave zero
//! `arbd` processes behind and answer with the structured "daemon not running" error. `arbd`
//! holds `<runtime_dir>/arbd.lock` for its whole life and auto-start creates
//! `<runtime_dir>/arbd.log` before it spawns, so "no daemon" is checked on the process the test
//! owns, the endpoint, the lock and the log.
//!
//! `arbd` is the sibling workspace binary: `cargo test --workspace` (verify.sh, CI) builds every
//! binary into one directory before any test runs. The MCP child gets it as `ARB_DAEMON_PATH`,
//! so an auto-start regression really starts a daemon and fails the test.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use arb_os::fs::SingleInstanceLock;
use arb_os::paths::ArbPaths;
use arb_os::rpc::RpcClient;
use serde_json::{Value, json};

const VERSIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];

fn arbd_bin() -> PathBuf {
    let path = Path::new(env!("CARGO_BIN_EXE_arb-cli"))
        .with_file_name(format!("arbd{}", std::env::consts::EXE_SUFFIX));
    assert!(
        path.is_file(),
        "{} is missing: run `cargo test --workspace` (or `cargo build -p arbd`) first",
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
        .env("ARB_DAEMON_PATH", arbd_bin())
        .env("ARB_ADB_PATH", paths.data_dir.join("no-adb"))
        // The default auto-start wait (5 s) is for a desktop; a loaded CI runner starts slower.
        .env("ARB_AUTO_START_TIMEOUT_MS", "60000")
        .env_remove("ARB_DAEMON_BIN");
    cmd
}

struct Daemon(Child);

impl Drop for Daemon {
    fn drop(&mut self) {
        if self.0.try_wait().ok().flatten().is_none() {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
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
        thread::sleep(Duration::from_millis(50));
    }
}

fn hello(paths: &ArbPaths) -> Option<Value> {
    RpcClient::connect_endpoint(&paths.ipc_endpoint())
        .ok()?
        .verify_hello()
        .ok()
}

fn start_armed_daemon(paths: &ArbPaths) -> Daemon {
    let child = command(&arbd_bin(), paths)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn arbd");
    let daemon = Daemon(child);
    assert!(
        wait_until(Duration::from_secs(30), || hello(paths).is_some()),
        "arbd did not answer system.hello"
    );
    // No adb here, so the start itself fails, but the always-on setting is armed.
    let _ = cli(paths, &["capture", "start"]);
    let mut client = RpcClient::connect_endpoint(&paths.ipc_endpoint()).expect("connect to arbd");
    let status = client
        .call("system.status", json!({}))
        .expect("system.status");
    assert_eq!(status["capture_enabled"], true, "daemon is armed: {status}");
    daemon
}

fn cli(paths: &ArbPaths, args: &[&str]) -> Output {
    command(Path::new(env!("CARGO_BIN_EXE_arb-cli")), paths)
        .arg("--json")
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("run arb-cli")
}

/// One MCP stdio session: `initialize`, then each tool call. Returns the tool call results.
fn mcp_session(
    paths: &ArbPaths,
    launcher_flags: &[&str],
    version: &str,
    only_tool: Option<&str>,
) -> Vec<Value> {
    let mut child = command(Path::new(env!("CARGO_BIN_EXE_arb-cli")), paths)
        .args(launcher_flags)
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn arb-cli mcp");
    let mut stdin = child.stdin.take().expect("piped stdin");
    let mut lines = BufReader::new(child.stdout.take().expect("piped stdout")).lines();
    let mut request = |message: Value| -> Value {
        writeln!(stdin, "{message}").expect("write request");
        stdin.flush().expect("flush request");
        serde_json::from_str(&lines.next().expect("a response line").expect("read line"))
            .expect("response JSON")
    };
    let init = request(
        json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{
        "protocolVersion":version,"capabilities":{},"clientInfo":{"name":"l2","version":"0"}}}),
    );
    assert_eq!(init["result"]["protocolVersion"], version, "{init}");
    let listed = request(json!({"jsonrpc":"2.0","id":20,"method":"tools/list"}));
    let tools = listed["result"]["tools"]
        .as_array()
        .expect("advertised MCP tools");
    assert_eq!(tools.len(), 10, "{version}");
    let results = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("MCP tool name"))
        .filter(|tool| only_tool.is_none_or(|name| name == *tool))
        .enumerate()
        .map(|(id, tool)| {
            let args = match tool {
                "arb_status"
                | "arb_list_bundles"
                | "arb_save"
                | "arb_screenshot"
                | "arb_save_and_inspect" => json!({}),
                "arb_query_logs" | "arb_timeline_overview" => json!({"bundle_id":"b"}),
                "arb_inspect_frames" => json!({"bundle_id":"b","mode":"single","frame_index":0}),
                "arb_export_trim" => json!({"bundle_id":"b","full_range":true}),
                "arb_export_frame_png" => {
                    json!({"bundle_id":"b","frame_index":0,"output_dir":paths.cache_dir})
                }
                _ => panic!("missing non-interference case for {tool}"),
            };
            let reply = request(json!({"jsonrpc":"2.0","id":id + 1,"method":"tools/call",
                "params":{"name":tool,"arguments":args}}));
            assert_eq!(reply["id"], id + 1, "{reply}");
            reply["result"].clone()
        })
        .collect();
    drop(stdin);
    let status = child.wait().expect("arb-cli mcp exits at stdin EOF");
    assert!(status.success(), "arb-cli mcp exit: {status}");
    results
}

fn body(result: &Value) -> Value {
    result.get("structuredContent").cloned().unwrap_or_else(|| {
        serde_json::from_str(result["content"][0]["text"].as_str().expect("text content"))
            .expect("body JSON")
    })
}

/// Snapshot the stopped runtime's file names and contents before any lock probe writes its PID.
fn runtime_files(paths: &ArbPaths) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    std::fs::read_dir(&paths.runtime_dir)
        .expect("enumerate the stopped runtime")
        .map(|entry| entry.expect("read runtime entry").path())
        .map(|path| {
            let data = if path.is_file() {
                std::fs::read(&path).expect("read runtime file")
            } else {
                Vec::new()
            };
            (path, data)
        })
        .collect()
}

/// No daemon serves this runtime directory and none was auto-started.
fn assert_no_daemon(paths: &ArbPaths, context: &str) {
    assert!(
        RpcClient::connect_endpoint(&paths.ipc_endpoint()).is_err(),
        "{context}: an arbd is listening"
    );
    assert!(
        !paths.runtime_dir.join("arbd.log").exists(),
        "{context}: an auto-start was attempted (arbd.log exists)"
    );
    drop(
        SingleInstanceLock::try_acquire(paths.lock_file())
            .unwrap_or_else(|err| panic!("{context}: an arbd process holds the lock: {err}")),
    );
}

fn assert_not_running_error(result: &Value, reason: &str, context: &str) {
    assert_eq!(result["isError"], true, "{context}: {result}");
    let body = body(result);
    assert_eq!(body["error_code"], "DAEMON_UNAVAILABLE", "{context}");
    assert_eq!(body["rpc_code"], -32_000, "{context}");
    assert_eq!(body["kind"], "daemon_unavailable", "{context}");
    assert_eq!(body["retryable"], false, "{context}");
    assert_eq!(body["details"]["reason"], reason, "{context}");
    assert_eq!(body["details"]["daemon_running"], false, "{context}");
    let message = body["message"].as_str().expect("message");
    assert!(
        message.contains("daemon not running"),
        "{context}: {message}"
    );
    let hint = body["hint"].as_str().expect("hint");
    assert!(hint.contains("arb-cli daemon start"), "{context}: {hint}");
}

#[test]
fn mcp_never_revives_an_armed_daemon_the_human_stopped() {
    let tmp = tempfile::Builder::new().prefix("am2").tempdir().unwrap();
    let paths = hermetic_paths(tmp.path());
    let mut daemon = start_armed_daemon(&paths);

    // While the human keeps the daemon running, the same session shape works.
    let live = mcp_session(&paths, &[], VERSIONS[3], Some("arb_status"));
    assert_ne!(live[0]["isError"], true, "{}", live[0]);
    assert_eq!(body(&live[0])["recording_control"], "human_managed");

    let stop = cli(&paths, &["daemon", "stop"]);
    assert!(stop.status.success(), "daemon stop: {stop:?}");
    assert!(
        wait_until(Duration::from_secs(20), || daemon
            .0
            .try_wait()
            .ok()
            .flatten()
            .is_some()),
        "arbd did not exit after daemon stop"
    );
    assert_no_daemon(&paths, "after daemon stop");
    assert!(arb_os::rpc::user_stopped(&paths));

    for version in VERSIONS {
        for flags in [&[][..], &["--upgrade-if-needed"][..]] {
            let context = format!("{version} {flags:?}");
            let before = runtime_files(&paths);
            let results = mcp_session(&paths, flags, version, None);
            assert_eq!(
                before,
                runtime_files(&paths),
                "{context}: MCP changed runtime files"
            );
            assert_eq!(results.len(), 10);
            for result in &results {
                assert_not_running_error(result, "stopped_by_user", &context);
            }
            assert_no_daemon(&paths, &context);
        }
    }
    assert!(
        arb_os::rpc::user_stopped(&paths),
        "MCP never clears the recorded stop"
    );
}

#[test]
fn mcp_never_starts_a_daemon_that_is_not_running() {
    let tmp = tempfile::Builder::new().prefix("am2").tempdir().unwrap();
    let paths = hermetic_paths(tmp.path());
    for version in VERSIONS {
        for flags in [&[][..], &["--upgrade-if-needed"][..]] {
            let results = mcp_session(&paths, flags, version, None);
            assert_eq!(results.len(), 10);
            for result in &results {
                assert_not_running_error(result, "daemon_not_running", version);
            }
            assert!(
                RpcClient::connect_endpoint(&paths.ipc_endpoint()).is_err(),
                "{version}: an arbd is listening"
            );
            assert!(
                !paths.runtime_dir.exists(),
                "{version}: MCP must not even create the runtime directory"
            );
        }
    }
}

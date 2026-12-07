//! All-tool contract test against an isolated arbd with synthetic capture and ADB discovery.
use super::{
    BASE_BT_NS, FRAME_STEP_NS, build_minimal_valid_png, seed_bundle, seed_bundle_with_events,
};
use arb_adb::mock::{
    CaptureEvent, CaptureSourceError, DeviceEventSource, FaultScenario, MockDeviceSource,
};
use arb_core::bundle::{LogRecord, RecordBucket};
use arb_core::config::CaptureMode;
use arb_core::time::{TimeAlignment, TimestampSemantics};
use arb_os::display::public_path;
use arb_os::paths::ArbPaths;
use arb_os::rpc::RpcClient;
use arbd::{DaemonConfig, DaemonServer};
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::Path;
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use tempfile::TempDir;

use super::version::ProtocolVersion;

mod arguments;

#[path = "../../src/mcp/validate.rs"]
mod validate;

/// The ten non-interfering tools on every revision (Item #21).
const TOOLS: [&str; 10] = [
    "arb_status",
    "arb_list_bundles",
    "arb_save",
    "arb_save_and_inspect",
    "arb_screenshot",
    "arb_timeline_overview",
    "arb_query_logs",
    "arb_inspect_frames",
    "arb_export_trim",
    "arb_export_frame_png",
];

/// Tools MCP no longer exposes: recording, devices, settings, deletion and job recovery are
/// human-managed (Android Studio, arb-tray, arb-cli) so the shared daemon is never contended.
const REMOVED_TOOLS: [&str; 11] = [
    "arb_capture_start",
    "arb_capture_stop",
    "arb_config_get",
    "arb_config_update",
    "arb_devices",
    "arb_jobs",
    "arb_save_logs",
    "arb_trash_bundle",
    "arb_restore_bundle",
    "arb_gc_bundles",
    "arb_forget_bundle",
];

/// Every removed tool and its schema resource are a `-32602` naming the human-managed surface
/// or the replacement, never a bare unknown tool.
fn removed_tools_are_refused(c: &mut Client) {
    for name in REMOVED_TOOLS {
        let call = c.request("tools/call", json!({"name":name,"arguments":{}}));
        let read = c.request(
            "resources/read",
            json!({"uri":format!("arb://schemas/{name}")}),
        );
        for response in [&call, &read] {
            assert_eq!(response["error"]["code"], -32602, "{name}: {response}");
            let message = response["error"]["message"].as_str().unwrap();
            assert!(message.starts_with(name), "{message}");
            assert!(!has_japanese(message), "{message}");
            if name == "arb_save_logs" {
                assert!(message.contains("logs_only: true"), "{message}");
            } else {
                assert!(message.contains("human"), "{message}");
                assert!(message.contains("arb-cli"), "{message}");
            }
            if name == "arb_jobs" {
                assert!(message.contains("arb_status.save.failed_jobs"), "{message}");
            }
        }
    }
}

/// The JSON-RPC error of a direct daemon call: `(error_code, details)`.
fn rpc_error(result: Result<Value, arb_os::rpc::RpcClientError>) -> (String, Value) {
    match result {
        Err(arb_os::rpc::RpcClientError::Rpc {
            error_code,
            details,
            ..
        }) => (
            error_code.unwrap_or_default(),
            details.unwrap_or(Value::Null),
        ),
        other => panic!("expected an RPC error, got {other:?}"),
    }
}

/// Japanese script (hiragana, katakana, CJK ideographs) that must not reach MCP surface text.
pub(super) fn has_japanese(text: &str) -> bool {
    text.chars()
        .any(|c| matches!(c, '\u{3040}'..='\u{30FF}' | '\u{4E00}'..='\u{9FFF}'))
}

/// Text with every string value of `body` removed: what the server itself wrote. Paths, IDs,
/// serials and other echoed data may legitimately contain Japanese (e.g. a user profile path).
fn generated_text(text: &str, body: &Value) -> String {
    fn strings<'a>(v: &'a Value, out: &mut Vec<&'a str>) {
        match v {
            Value::String(s) => out.push(s),
            Value::Array(items) => items.iter().for_each(|i| strings(i, out)),
            Value::Object(fields) => fields.values().for_each(|i| strings(i, out)),
            _ => {}
        }
    }
    let mut values = Vec::new();
    strings(body, &mut values);
    values.sort_by_key(|s| std::cmp::Reverse(s.len()));
    let mut text = values
        .iter()
        .filter(|s| !s.is_empty())
        .fold(text.to_owned(), |acc, s| acc.replace(*s, ""));
    // A summary cut at its budget ends with `...`: drop the echoed value prefix before it.
    if let Some(cut) = text.rfind("...") {
        let head = &text[..cut];
        let longest = values
            .iter()
            .flat_map(|v| v.char_indices().map(move |(i, _)| &v[..i]).chain([*v]))
            .filter(|p| !p.is_empty() && head.ends_with(p))
            .map(str::len)
            .max()
            .unwrap_or(0);
        text.replace_range(cut - longest..cut, "");
    }
    text
}

/// `content[0].text` on `2025-06-18`+: a non-empty English line or two, never the JSON again.
pub(super) fn assert_concise_summary(text: &str, body: &Value) {
    assert!(!text.trim().is_empty(), "empty summary");
    assert!(
        serde_json::from_str::<Value>(text).is_err(),
        "summary repeats JSON: {text}"
    );
    assert!(
        text.len() <= 480,
        "summary too long ({} B): {text}",
        text.len()
    );
    assert!(text.lines().count() <= 2, "{text}");
    assert!(!has_japanese(&generated_text(text, body)), "{text}");
}

/// MCP surface text must be English. Values that come from recorded data or caller input
/// (log rows, memos and notes, paths, the echoed `details` of an error) are exempt.
pub(super) fn assert_english_surface(value: &Value, context: &str) {
    match value {
        Value::String(text) => assert!(!has_japanese(text), "{context}: {text}"),
        Value::Array(items) => items
            .iter()
            .for_each(|item| assert_english_surface(item, context)),
        Value::Object(fields) => {
            for (key, item) in fields {
                let data = matches!(
                    key.as_str(),
                    "memo"
                        | "note"
                        | "logs"
                        | "app_logs"
                        | "message_preview"
                        | "details"
                        | "process_events"
                        | "crashes"
                        | "screens"
                        | "error_logs"
                        | "noise_candidates"
                ) || ["path", "dir", "uri", "jar", "serial", "bundle_id"]
                    .iter()
                    .any(|part| key.contains(part));
                if !data {
                    assert_english_surface(item, &format!("{context}.{key}"));
                }
            }
        }
        _ => {}
    }
}

/// The tool body of a `tools/call` result for the negotiated revision: `structuredContent`
/// (with a concise summary as text) on `2025-06-18`+, else the complete JSON text.
pub(super) fn tool_body(result: &Value) -> Value {
    let text = result["content"][0]["text"].as_str().expect("text block");
    match result.get("structuredContent") {
        Some(body) => {
            assert_concise_summary(text, body);
            assert_english_surface(body, "structuredContent");
            body.clone()
        }
        None => serde_json::from_str(text).expect("legacy text carries the full JSON"),
    }
}

/// The recorded window contains one Error and one Fatal row, generated from the same anchored sample.
struct ErrorLogSource {
    inner: MockDeviceSource,
    pending: std::collections::VecDeque<CaptureEvent>,
}

impl DeviceEventSource for ErrorLogSource {
    fn serial(&self) -> &str {
        self.inner.serial()
    }

    fn next_event(&mut self) -> Result<Option<CaptureEvent>, CaptureSourceError> {
        if let Some(row) = self.pending.pop_front() {
            return Ok(Some(row));
        }
        let event = self.inner.next_event()?;
        if let Some(info @ CaptureEvent::LogRecord { .. }) = &event {
            for priority in [6, 7] {
                let mut row = info.clone();
                if let CaptureEvent::LogRecord { payload, .. } = &mut row {
                    payload.priority = priority;
                    payload.payload[0] = priority;
                }
                self.pending.push_back(row);
            }
        }
        Ok(event)
    }
}

struct Client {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    seq: u64,
    pending: BTreeMap<u64, Value>,
    events: Vec<Value>,
    schemas: BTreeMap<String, Value>,
    covered: BTreeSet<String>,
    /// `(tool, uri)` of every resource link a successful tool call emitted.
    links: Vec<(String, String)>,
}

impl Client {
    fn open(paths: &ArbPaths) -> Self {
        let mut child = Command::new(env!("CARGO_BIN_EXE_arb-cli"))
            .arg("--data-dir")
            .arg(&paths.data_dir)
            .arg("--cache-dir")
            .arg(&paths.cache_dir)
            .arg("--runtime-dir")
            .arg(&paths.runtime_dir)
            .arg("mcp")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        Self {
            stdin: child.stdin.take().unwrap(),
            stdout: BufReader::new(child.stdout.take().unwrap()),
            child,
            seq: 0,
            pending: BTreeMap::new(),
            events: Vec::new(),
            schemas: BTreeMap::new(),
            covered: BTreeSet::new(),
            links: Vec::new(),
        }
    }
    fn send(&mut self, method: &str, params: Value) -> u64 {
        self.seq += 1;
        let mut request = json!({"jsonrpc":"2.0","id":self.seq,"method":method});
        request["params"] = params;
        writeln!(self.stdin, "{request}").unwrap();
        self.stdin.flush().unwrap();
        self.seq
    }
    fn recv(&mut self, id: u64) -> Value {
        loop {
            if let Some(response) = self.pending.remove(&id) {
                return response;
            }
            let mut line = String::new();
            assert!(
                self.stdout.read_line(&mut line).unwrap() > 0,
                "unexpected EOF for {id}"
            );
            let v: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(v["jsonrpc"], "2.0");
            if let Some(key) = v["id"].as_u64() {
                self.pending.insert(key, v);
            } else {
                self.events.push(v);
            }
        }
    }
    fn request(&mut self, method: &str, params: Value) -> Value {
        let id = self.send(method, params);
        self.recv(id)
    }
    fn result(&mut self, method: &str, params: Value) -> Value {
        let mut resp = self.request(method, params);
        assert!(resp.get("error").is_none(), "{method}: {resp}");
        resp["result"].take()
    }
    fn init(&mut self, version: &str) -> Value {
        self.result("initialize",json!({"protocolVersion":version,"capabilities":{},"clientInfo":{"name":"contract","version":"1"}}))
    }
    /// Lists the negotiated catalog and attaches each tool's complete `outputSchema` from
    /// `arb://schemas/{tool}`, which `tools/list` leaves out (#586-A).
    fn load_schemas(&mut self) -> Vec<Value> {
        let tools = self.result("tools/list", json!({}))["tools"].take();
        let mut defs = Vec::new();
        for def in tools.as_array().unwrap() {
            assert!(def.get("outputSchema").is_none(), "{def}");
            let name = def["name"].as_str().unwrap();
            let uri = format!("arb://schemas/{name}");
            let read = self.result("resources/read", json!({ "uri": uri }));
            let content = &read["contents"][0];
            assert_eq!(content["uri"], uri);
            assert_eq!(content["mimeType"], "application/schema+json");
            let schema: Value = serde_json::from_str(content["text"].as_str().unwrap()).unwrap();
            assert_eq!(
                schema["$schema"],
                "https://json-schema.org/draft/2020-12/schema"
            );
            assert_eq!(schema["type"], "object");
            let mut full = def.clone();
            full["outputSchema"] = schema;
            self.schemas.insert(name.to_owned(), full.clone());
            defs.push(full);
        }
        defs
    }
    fn tool(&mut self, name: &str, args: Value) -> Value {
        let mut params = json!({"name":name});
        params["arguments"] = args;
        let r = self.result("tools/call", params);
        self.check_tool(name, &r)
    }
    fn check_tool(&mut self, name: &str, r: &Value) -> Value {
        assert_eq!(r["isError"], false, "{name}: {r}");
        let body = tool_body(r);
        validate::validate(&self.schemas[name]["outputSchema"], &body, name)
            .unwrap_or_else(|e| panic!("{e} ({}, {}): {body}", e.details, e.hint));
        self.covered.insert(name.to_owned());
        let blocks = r["content"].as_array().into_iter().flatten();
        let linked = body["resource_links"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(blocks.filter(|b| b["type"] == "resource_link"));
        let uris: Vec<String> = linked
            .map(|link| link["uri"].as_str().expect("resource link uri").to_owned())
            .collect();
        // Round 8 (E4): every link is readable in this session as soon as it is emitted.
        for uri in uris {
            if !self.links.iter().any(|(_, seen)| *seen == uri) {
                assert!(
                    uri.starts_with("arb://") || uri.to_ascii_lowercase().ends_with(".png"),
                    "{name}: {uri}"
                );
                let read = self.request("resources/read", json!({ "uri": uri }));
                assert!(read.get("error").is_none(), "{name}: {uri}: {read}");
                assert_eq!(read["result"]["contents"][0]["uri"], uri.as_str(), "{name}");
            }
            self.links.push((name.to_owned(), uri));
        }
        body
    }
}
impl Drop for Client {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[test]
fn pdd_contract_tables_direct_rpc_preserves_legacy_requests_with_warnings() {
    let root = TempDir::new().unwrap();
    let paths = ArbPaths {
        data_dir: root.path().join("d"),
        runtime_dir: root.path().join("r"),
        cache_dir: root.path().join("c"),
    };
    let _server = DaemonServer::start(DaemonConfig::new(paths.clone())).unwrap();
    let mut injection = fixture_log(
        6,
        "I",
        "adbd",
        "adbd service requested 'shell:input tap 1 2; input swipe 4 5 30 40 50; input draganddrop 5 6 32 44 80; input keyevent 4'",
    );
    injection.uid = Some(2000);
    let bundle = seed_bundle_with_events(
        root.path(),
        root.path(),
        "silent-success",
        vec![
            injection,
            fixture_log(
                7,
                "E",
                "AndroidRuntime",
                "FATAL EXCEPTION: main\nProcess: com.example.demo, PID: 42\njava.lang.IllegalStateException: test",
            ),
        ],
        vec![],
    );
    let mut rpc = RpcClient::connect_endpoint(&paths.ipc_endpoint()).unwrap();
    let table: Value = serde_json::from_str(include_str!(
        "../../../../../docs/specs/ui-feedback-contract-table.json"
    ))
    .unwrap();
    for row in table["silent_success_rows"].as_array().unwrap() {
        let mut args = row["arguments"].clone();
        args["bundle_id"] = json!(bundle);
        match row["tool"].as_str().unwrap() {
            "arb_inspect_frames" if row["warning"].is_string() => {
                for metadata in [true, false] {
                    args["metadata_only"] = json!(metadata);
                    let body = rpc.call("media.inspect_frames", args.clone()).unwrap();
                    assert_eq!(body["warnings"][0]["code"], row["warning"], "{row}");
                    if args["mode"] == "contact_sheet" {
                        assert_eq!(body["frame_indices_rendered"], json!([0, 4]));
                        assert_eq!(body["dropped_frame_indices"], json!([1, 2, 3]));
                    } else {
                        let expected = args["frame_index"]
                            .as_u64()
                            .or_else(|| args["frame_indices"][0].as_u64())
                            .unwrap_or(0);
                        assert_eq!(body["frame_indices_rendered"], json!([expected]));
                    }
                }
            }
            "arb_query_logs" => {
                args.as_object_mut().unwrap().remove("bundle_id");
                args["bundle_id_or_path"] = json!(bundle);
                let body = rpc.call("bundle.query_logs", args).unwrap();
                assert_eq!(body["warnings"][0]["code"], row["warning"]);
            }
            "arb_export_trim" if row["rpc_warning"].is_string() => {
                // The five-frame fixture is shorter than the recording in the table.
                args["out_time_ns"] = json!(20_000_007);
                let share = rpc.call("export.share_mp4", args.clone()).unwrap();
                args.as_object_mut().unwrap().remove("bundle_id");
                args["bundle_id_or_path"] = json!(bundle);
                let trimmed = rpc.call("export.trim", args.clone()).unwrap();
                for response in [share, trimmed] {
                    let warning = &response["warnings"][0];
                    assert_eq!(warning["code"], row["rpc_warning"]);
                    for field in [
                        "in_frame_index",
                        "out_frame_index",
                        "in_time_ns",
                        "out_time_ns",
                    ] {
                        assert_eq!(warning["details"][field], args[field]);
                    }
                }
            }
            "arb_export_trim" if row["warning"] == "no_taps_to_burn" => {
                let method = if args["format"] == "bundle" {
                    "export.trim"
                } else {
                    "export.share_mp4"
                };
                args.as_object_mut().unwrap().remove("format");
                if method == "export.trim" {
                    args.as_object_mut().unwrap().remove("bundle_id");
                    args["bundle_id_or_path"] = json!(bundle);
                }
                let body = rpc.call(method, args).unwrap();
                let detail = &body["warnings"][0];
                assert_eq!(detail["code"], row["warning"]);
                assert_eq!(body["burned_tap_count"], 0);
                assert_eq!(body["encoding_mode"], "stream_copy");
                assert_eq!(body["source_frame_count"], body["exported_frame_count"]);
                assert!(body.get("frame_count_note").is_none());
                let capture = &detail["details"]["input_capture"];
                assert_eq!(capture["physical"]["gestures"], 0);
                assert_eq!(capture["injected"]["gestures"], 3);
            }
            _ => {}
        }
    }
    for (method, key) in [
        ("export.trim", "bundle_id_or_path"),
        ("export.share_mp4", "bundle_id"),
    ] {
        let body = rpc
            .call(
                method,
                json!({(key):bundle, "burn_taps":true, "in_frame_index":5, "out_frame_index":9}),
            )
            .unwrap();
        assert_eq!(body["burned_tap_count"], 3, "{method}");
        assert_eq!(body["burned_physical_tap_count"], 0);
        assert_eq!(body["burned_injected_tap_count"], 3);
        assert_eq!(body["warnings"], json!([]));
    }
    let cut = rpc.call("export.trim", json!({"bundle_id_or_path":bundle,"in_time_ns":225_000_000,"out_time_ns":270_000_000,"burn_taps":true})).unwrap();
    let again = rpc
        .call(
            "export.share_mp4",
            json!({"bundle_id":cut["bundle_id"],"burn_taps":true}),
        )
        .unwrap();
    assert_eq!(cut["burned_injected_tap_count"], 2);
    assert_eq!(again["burned_injected_tap_count"], 2);
    let overview = rpc
        .call("timeline.overview", json!({"bundle_id":cut["bundle_id"]}))
        .unwrap();
    assert!(
        overview["injected_inputs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|input| input["carried_in"] == true)
    );
    // The crash at frame 7 outranks the transition at frame 2 when only one interior tile fits.
    for metadata in [true, false] {
        let args = json!({"bundle_id":bundle,"mode":"contact_sheet","end_frame":10,"max_tiles":3,"metadata_only":metadata});
        let body = rpc.call("media.inspect_frames", args).unwrap();
        assert_eq!(body["frame_indices_rendered"], json!([0, 7, 10]), "{body}");
        let args = json!({"bundle_id":bundle,"mode":"contact_sheet","end_frame":10,"max_tiles":4,"metadata_only":metadata});
        let body = rpc.call("media.inspect_frames", args).unwrap();
        assert_eq!(
            body["frame_indices_rendered"],
            json!([0, 2, 7, 10]),
            "{body}"
        );
    }
}

#[test]
fn round4_saved_investigation_and_gc_guidance() {
    let root = TempDir::new().unwrap();
    let paths = ArbPaths {
        data_dir: root.path().join("d"),
        runtime_dir: root.path().join("r"),
        cache_dir: root.path().join("c"),
    };
    let server = DaemonServer::start(DaemonConfig::new(paths.clone())).unwrap();
    let mut c = Client::open(&paths);
    c.init(ProtocolVersion::default().as_str());
    // Recording off and nothing retained: both save tools say so and send the agent to the
    // human or to saved bundles, never to a recording control.
    let status = c.result("tools/call", json!({"name":"arb_status","arguments":{}}));
    assert_eq!(
        status["structuredContent"]["capture"]["buffer"]["state"],
        "empty"
    );
    assert_eq!(
        status["structuredContent"]["capture"]["buffer"]["can_save"],
        false
    );
    for tool in ["arb_save", "arb_save_and_inspect"] {
        let empty = c.result("tools/call", json!({"name":tool, "arguments":{}}));
        let error = &empty["structuredContent"];
        assert_eq!(empty["isError"], true, "{tool}");
        assert_eq!(error["error_code"], "CAPTURE_NOT_RUNNING", "{tool}");
        assert_eq!(error["retryable"], false);
        let hint = error["hint"].as_str().unwrap();
        assert!(hint.contains("arb_list_bundles"), "{hint}");
        assert!(hint.contains("Ask the human to enable recording"), "{hint}");
        assert!(!hint.contains("arb_capture_start"), "{hint}");
        assert!(!has_japanese(&empty.to_string()));
    }
    server
        .ingest_device_source_with_mode(
            &mut FaultScenario::NormalFhd30.build(),
            CaptureMode::LogsOnly,
        )
        .unwrap();
    let dest = root.path().join("outside/new");
    let call = |c: &mut Client, name: &str, args: Value| {
        c.result("tools/call", json!({"name":name,"arguments":args}))["structuredContent"].clone()
    };
    let saved = call(
        &mut c,
        "arb_save_and_inspect",
        json!({"dest_dir":dest,"drain_timeout_ms":0,"package":"com.example.demo"}),
    );
    let id = saved["save"]["bundle_id"].as_str().unwrap();
    assert_eq!(saved["save"]["window_anchor"], "live_now", "{saved}");
    // The human stops recording (IDE / arb-tray / arb-cli use this RPC); the agent's next save
    // ends at the stopped buffer tail instead of failing.
    let mut rpc = RpcClient::connect_endpoint(&paths.ipc_endpoint()).unwrap();
    rpc.call("capture.stop", json!({})).unwrap();
    let status = call(&mut c, "arb_status", json!({}));
    assert_eq!(status["capture"]["buffer"]["state"], "retained_after_stop");
    assert_eq!(status["capture"]["buffer"]["can_save"], true);
    let second_result = c.result(
        "tools/call",
        json!({"name":"arb_save","arguments":{"dest_dir":dest,"drain_timeout_ms":0,"logs_only":true}}),
    );
    let second = second_result["structuredContent"].clone();
    assert_eq!(second["window_anchor"], "retained_buffer_end", "{second}");
    // The age is published when the host clock knows it.
    assert!(
        second
            .get("retained_buffer_age_ms")
            .is_none_or(Value::is_u64),
        "{second}"
    );
    for save in [&saved["save"], &second] {
        assert_eq!(save["storage_scope"], "unmanaged");
        assert!(
            save["info_codes"]
                .as_array()
                .unwrap()
                .contains(&json!("not_gc_managed"))
        );
    }
    let summary = second_result["content"][0]["text"].as_str().unwrap();
    assert!(summary.contains("anchor=retained_buffer_end"), "{summary}");
    assert!(
        summary.contains("storage=unmanaged (not_gc_managed)"),
        "{summary}"
    );
    assert!(!summary.contains("structuredContent"), "{summary}");
    // Job recovery, trash and GC are the human's: the same daemon RPC the IDE and arb-cli use.
    let jobs = rpc
        .call("save.list_jobs", json!({"state":"failed_retryable"}))
        .unwrap();
    rpc.call("bundle.trash", json!({"bundle_id":id})).unwrap();
    let gc = rpc
        .call("bundle.gc", json!({"ignore_grace":true,"dry_run":true}))
        .unwrap();
    let feedback: Value = serde_json::from_str(include_str!(
        "../../../../../docs/specs/ui-feedback-contract-table.json"
    ))
    .unwrap();
    assert!(!gc["hint"].as_str().unwrap().contains("arb_forget_bundle"));
    for action in feedback["unmanaged_gc_actions"].as_array().unwrap() {
        assert!(
            gc["hint"]
                .as_str()
                .unwrap()
                .contains(action.as_str().unwrap())
        );
    }
    let created = |s: &Value| {
        s["info_codes"]
            .as_array()
            .is_some_and(|a| a.contains(&json!(arb_core::info_code::CREATED_DEST_DIR)))
    };
    assert_eq!(
        (
            saved["bundle_id"].as_str() == Some(id),
            saved["package_filter"]["applied_to"] == json!(["error_logs", "noise_candidates"]),
            created(&saved["save"]),
            created(&second),
            jobs["jobs"] == json!([]),
            gc["hint"]
                .as_str()
                .unwrap_or("")
                .contains("arb-cli bundles forget")
        ),
        (true, true, true, false, true, true)
    );
}

#[test]
fn daemon_distinguishes_missing_resources_and_an_empty_video_track() {
    let root = TempDir::new().unwrap();
    let paths = ArbPaths {
        data_dir: root.path().join("d"),
        runtime_dir: root.path().join("r"),
        cache_dir: root.path().join("c"),
    };
    let _server = DaemonServer::start(DaemonConfig::new(paths.clone())).unwrap();
    let mut client = RpcClient::connect_endpoint(&paths.ipc_endpoint()).unwrap();
    let bundle = seed_bundle(root.path(), root.path(), "zero-sample-track");
    // Emulate an existing bundle with an empty MP4 sample table using only this test's files.
    let path = bundle.join("video.mp4");
    let mut bytes = fs::read(&path).unwrap();
    let stsz = bytes.windows(4).position(|tag| tag == b"stsz").unwrap();
    bytes[stsz + 12..stsz + 16].copy_from_slice(&0_u32.to_be_bytes());
    fs::write(path, bytes).unwrap();
    for (method, args, label, rpc_code) in [
        (
            "media.inspect_frames",
            json!({"bundle_id":bundle,"mode":"single","metadata_only":true}),
            "NO_VIDEO",
            -32602,
        ),
        (
            "media.inspect_frames",
            json!({"bundle_id":bundle,"mode":"single","metadata_only":false}),
            "NO_VIDEO",
            -32602,
        ),
        (
            "save.retry",
            json!({"job_id":"absent-job"}),
            "JOB_NOT_FOUND",
            -32001,
        ),
        (
            "save.discard",
            json!({"job_id":"absent-job"}),
            "JOB_NOT_FOUND",
            -32001,
        ),
        (
            "bundle.lease_renew",
            json!({"lease_id":"absent-lease"}),
            "LEASE_NOT_FOUND",
            -32001,
        ),
        (
            "media.seek_frame",
            json!({"viewport_id":"absent-viewport","frame_index":0}),
            "VIEWPORT_NOT_FOUND",
            -32001,
        ),
    ] {
        let error = client.call(method, args).unwrap_err();
        let arb_os::rpc::RpcClientError::Rpc {
            code, error_code, ..
        } = error
        else {
            panic!("{method}: {error}")
        };
        assert_eq!(error_code.as_deref(), Some(label), "{method}");
        assert_eq!(code, rpc_code, "{method}");
    }
}

#[test]
fn tap_crop_reports_the_overview_range_on_every_version() {
    let root = TempDir::new().unwrap();
    let paths = ArbPaths {
        data_dir: root.path().join("d"),
        runtime_dir: root.path().join("r"),
        cache_dir: root.path().join("c"),
    };
    let _server = DaemonServer::start(DaemonConfig::new(paths.clone())).unwrap();
    let empty = seed_bundle_with_events(root.path(), root.path(), "empty-taps", vec![], vec![]);
    let one = seed_bundle(root.path(), root.path(), "one-tap");
    let mut c = Client::open(&paths);
    for version in [
        ProtocolVersion::V2024_11_05,
        ProtocolVersion::V2025_03_26,
        ProtocolVersion::V2025_06_18,
        ProtocolVersion::V2025_11_25,
    ] {
        c.init(version.as_str());
        for (target, count) in [
            (json!(empty), Some(0_usize)),
            (json!(one), Some(1)),
            (json!("absent-bundle"), None),
        ] {
            let got = count.unwrap_or(0);
            let response = c.result(
                "tools/call",
                json!({"name":"arb_inspect_frames","arguments":{
                    "bundle_id":target, "mode":"tap_crop", "tap_index":got
                }}),
            );
            assert_eq!(response["isError"], true);
            let error = tool_body(&response);
            if let Some(count) = count {
                assert_eq!(
                    error["error_code"], "INVALID_PARAMS",
                    "{version:?}: {error}"
                );
                assert_eq!(error["rpc_code"], -32602);
                assert_eq!(
                    error["details"],
                    json!({"field":"tap_index","got":got,
                    "overview_tap_count":count, "allowed_max": count.checked_sub(1),
                    "injected_input_count": 0,
                    "cause":format!("tap_index {got} out of range (bundle has {count} overview taps)")})
                );
                let hint = error["hint"].as_str().unwrap();
                if count == 0 {
                    assert_eq!(
                        hint,
                        "This bundle has 0 overview taps. Drop tap_index or pass tap_x/tap_y (video px)."
                    );
                } else {
                    assert!(hint.contains("0..=0"), "{hint}");
                }
            } else {
                assert_eq!(error["error_code"], "BUNDLE_NOT_FOUND");
                assert_eq!(error["rpc_code"], -32001);
            }
        }
    }
}

/// Round 8 (E5): on the real stdio, tools are refused until `initialize` succeeds, `ping` works
/// before it, and `initialize` without `params.protocolVersion` is invalid.
#[test]
fn the_wire_requires_initialize_before_tools() {
    let root = TempDir::new().unwrap();
    let paths = ArbPaths {
        data_dir: root.path().join("d"),
        runtime_dir: root.path().join("r"),
        cache_dir: root.path().join("c"),
    };
    let mut c = Client::open(&paths);
    let early = c.request("tools/call", json!({"name":"arb_status","arguments":{}}));
    assert_eq!(early["error"]["code"], -32002, "{early}");
    assert_eq!(
        early["error"]["message"],
        "Server not initialized; send initialize first."
    );
    let listed = c.request("tools/list", json!({}));
    assert_eq!(listed["error"]["code"], -32002, "{listed}");
    assert_eq!(c.request("ping", json!({}))["result"], json!({}));
    for params in [json!({}), json!(null), json!({"protocolVersion":7})] {
        let reply = c.request("initialize", params);
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
        assert_eq!(
            reply["error"]["message"],
            "initialize requires params with protocolVersion"
        );
    }
    for version in ProtocolVersion::ALL {
        assert_eq!(
            c.init(version.as_str())["protocolVersion"],
            version.as_str()
        );
    }
    // Any string revision still negotiates the newest one.
    assert_eq!(
        c.init("2099-01-01")["protocolVersion"],
        ProtocolVersion::V2025_11_25.as_str()
    );
    let tools = c.result("tools/list", json!({}));
    assert_eq!(tools["tools"].as_array().unwrap().len(), TOOLS.len());
}

/// Pixels of a cached inspect PNG in the `burn_taps` injected cyan.
fn injected_cyan_pixels(path: &str) -> usize {
    let decoder = png::Decoder::new(fs::File::open(path).unwrap());
    let mut reader = decoder.read_info().unwrap();
    let mut data = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut data).unwrap();
    let channels = info.color_type.samples();
    data[..info.buffer_size()]
        .chunks_exact(channels)
        .filter(|px| px[..3] == [31, 240, 255])
        .count()
}

/// Round 8 (E1): adb-injected inputs are first-class in `arb_inspect_frames`. A bundle with 0
/// physical taps and three `injected_inputs` (tap, swipe, keyevent) gets cyan markers with
/// `include_tap_marker`, `tap_crop` by `injected_index`, and actionable errors.
#[test]
fn injected_inputs_are_first_class_in_frame_inspection() {
    let root = TempDir::new().unwrap();
    let paths = ArbPaths {
        data_dir: root.path().join("d"),
        runtime_dir: root.path().join("r"),
        cache_dir: root.path().join("c"),
    };
    let _server = DaemonServer::start(DaemonConfig::new(paths.clone())).unwrap();
    let injected = |seq, command: &str| {
        let mut row = fixture_log(
            seq,
            "I",
            "adbd",
            &format!("adbd service requested 'shell:input {command}'"),
        );
        row.uid = Some(2000);
        row
    };
    let bundle = seed_bundle_with_events(
        root.path(),
        root.path(),
        "injected-only",
        vec![
            injected(6, "tap 30 40"),
            injected(9, "swipe 10 50 50 10 200"),
            injected(11, "keyevent 4"),
        ],
        vec![],
    );
    let id = json!(bundle);
    let mut c = Client::open(&paths);
    for version in ProtocolVersion::ALL {
        c.init(version.as_str());
        c.load_schemas();
        let overview = c.tool("arb_timeline_overview", json!({"bundle_id":id}));
        assert_eq!(overview["taps"], json!([]));
        let rows = overview["injected_inputs"].as_array().unwrap();
        assert_eq!(rows.len(), 3, "{overview}");
        assert_eq!(rows[0]["frame_index_hint"], 6);
        assert_eq!(
            (rows[0]["x_video"].as_f64(), rows[0]["y_video"].as_f64()),
            (Some(30.0), Some(40.0))
        );

        // `include_tap_marker` draws the injected tap; without it the frame is untouched.
        let mut pixels = Vec::new();
        for marker in [false, true] {
            let body = c.tool(
                "arb_inspect_frames",
                json!({"bundle_id":id,"mode":"single","frame_index":6,"include_tap_marker":marker,
                    "include_images":true,"image_format":"png"}),
            );
            assert_eq!(body["drawn_tap_count"], 0, "{body}");
            assert_eq!(
                body["drawn_injected_input_count"],
                u64::from(marker),
                "{body}"
            );
            let meta = c.tool(
                "arb_inspect_frames",
                json!({"bundle_id":id,"mode":"single","frame_index":6,"include_tap_marker":marker}),
            );
            assert_eq!(
                meta["drawn_injected_input_count"],
                body["drawn_injected_input_count"]
            );
            pixels.push(injected_cyan_pixels(body["png_path"].as_str().unwrap()));
        }
        assert_eq!(pixels[0], 0, "{version:?}");
        assert!(pixels[1] > 20, "{version:?}: {pixels:?}");
        // The swipe is drawn on its own frames, and a contact sheet marks both inputs.
        let sheet = c.tool(
            "arb_inspect_frames",
            json!({"bundle_id":id,"mode":"contact_sheet","frame_indices":[6,9],"include_tap_marker":true}),
        );
        assert_eq!(sheet["drawn_injected_input_count"], 3, "{sheet}");

        // tap_crop by injected_index crops around the injected point at its hint frame.
        let crop = c.tool(
            "arb_inspect_frames",
            json!({"bundle_id":id,"mode":"tap_crop","injected_index":0,"include_images":true,"image_format":"png"}),
        );
        assert_eq!(crop["frame_indices_rendered"], json!([6]), "{crop}");
        assert_eq!(
            (
                crop["tap_crop"]["tap_x"].clone(),
                crop["tap_crop"]["tap_y"].clone()
            ),
            (json!(30), json!(40))
        );
        assert_eq!(crop["frames"][0]["tap"]["x_video"], 30);
        assert_eq!(crop["frames"][0]["tap"]["x_display"], 30);
        assert_eq!(crop["drawn_injected_input_count"], 1);
        assert!(crop["warnings"].as_array().unwrap().is_empty(), "{crop}");
        let swipe = c.tool(
            "arb_inspect_frames",
            json!({"bundle_id":id,"mode":"tap_crop","injected_index":1}),
        );
        assert_eq!(swipe["frames"][0]["frame_index"], 9);
        assert_eq!(swipe["frames"][0]["tap"]["end_x_video"], 50);

        let failure = |c: &mut Client, args: Value| {
            let mut args = args;
            args["bundle_id"] = id.clone();
            args["mode"] = json!("tap_crop");
            let r = c.result(
                "tools/call",
                json!({"name":"arb_inspect_frames","arguments":args}),
            );
            assert_eq!(r["isError"], true, "{r}");
            let body = tool_body(&r);
            assert_eq!(body["error_code"], "INVALID_PARAMS", "{body}");
            assert_eq!(body["rpc_code"], -32602);
            body
        };
        let key = failure(&mut c, json!({"injected_index":2}));
        assert_eq!(key["details"]["kind"], "keyevent", "{key}");
        assert_eq!(key["details"]["coordinate_indices"], json!([0, 1]));
        let hint = key["hint"].as_str().unwrap();
        assert!(
            hint.contains("injected_inputs[2] (kind: \"keyevent\")")
                && hint.contains("[0, 1]")
                && hint.contains("tap_x/tap_y"),
            "{hint}"
        );
        assert!(
            key["message"]
                .as_str()
                .unwrap()
                .contains("has no screen coordinates"),
            "{key}"
        );
        let far = failure(&mut c, json!({"injected_index":5}));
        assert!(
            far["message"]
                .as_str()
                .unwrap()
                .contains("injected_index 5 out of range for 3 injected_inputs"),
            "{far}"
        );
        assert!(far["hint"].as_str().unwrap().contains("0..=2"), "{far}");
        let tap = failure(&mut c, json!({"tap_index":0}));
        assert_eq!(tap["details"]["injected_input_count"], 3);
        assert_eq!(
            tap["hint"],
            "This bundle has 0 physical taps and 3 injected_inputs (adb commands); pass injected_index (0..2) or tap_x/tap_y instead."
        );
        let both = failure(&mut c, json!({"injected_index":0,"tap_index":0}));
        assert_eq!(
            both["details"]["conflicts"],
            json!(["injected_index", "tap_index"])
        );
    }
}

/// An adb input received before the first frame (and faded by then) or after the last frame was
/// never on screen: no frame gets its marker, and `tap_crop` cannot align it to a frame.
#[test]
fn injected_inputs_outside_the_video_mark_no_frame() {
    let root = TempDir::new().unwrap();
    let paths = ArbPaths {
        data_dir: root.path().join("d"),
        runtime_dir: root.path().join("r"),
        cache_dir: root.path().join("c"),
    };
    let _server = DaemonServer::start(DaemonConfig::new(paths.clone())).unwrap();
    let injected = |seq, frames: i64, command: &str| {
        let mut row = fixture_log(
            seq,
            "I",
            "adbd",
            &format!("adbd service requested 'shell:input {command}'"),
        );
        let bt = BASE_BT_NS + frames * FRAME_STEP_NS;
        row.uid = Some(2000);
        row.device_read_boottime_ns = Some(bt);
        row.pc_ingest_cont_ns = bt;
        row.alignment = TimeAlignment::Anchored {
            boot_id: "boot-mcp".into(),
            boottime_ns: bt,
            half_width_ns: 1_000_000,
            semantics: TimestampSemantics::LogcatDeviceReadBoottime,
        };
        row
    };
    let bundle = seed_bundle_with_events(
        root.path(),
        root.path(),
        "injected-outside",
        vec![
            injected(3, -600, "tap 10 10"),
            injected(4, 600, "tap 50 50"),
        ],
        vec![],
    );
    let id = json!(bundle);
    let mut c = Client::open(&paths);
    c.init(ProtocolVersion::default().as_str());
    c.load_schemas();
    let overview = c.tool("arb_timeline_overview", json!({"bundle_id":id}));
    let rows = overview["injected_inputs"].as_array().unwrap();
    assert_eq!(rows.len(), 2, "{overview}");
    assert!(rows[1]["frame_index_hint"].is_null(), "{overview}");
    // The fixture video has 18 frames.
    for frame in [0, 17] {
        let body = c.tool(
            "arb_inspect_frames",
            json!({"bundle_id":id,"mode":"single","frame_index":frame,"include_tap_marker":true,
                "include_images":true,"image_format":"png"}),
        );
        assert_eq!(
            body["drawn_injected_input_count"], 0,
            "frame {frame}: {body}"
        );
        assert_eq!(injected_cyan_pixels(body["png_path"].as_str().unwrap()), 0);
    }
    let r = c.result(
        "tools/call",
        json!({"name":"arb_inspect_frames","arguments":{"bundle_id":id,"mode":"tap_crop","injected_index":1}}),
    );
    assert_eq!(r["isError"], true, "{r}");
    let body = tool_body(&r);
    assert_eq!(body["error_code"], "INVALID_PARAMS", "{body}");
    assert!(
        body["message"]
            .as_str()
            .unwrap()
            .contains("cannot be aligned to a video frame"),
        "{body}"
    );
}

fn assert_rejected(c: &mut Client, name: &str, args: &Value) {
    let r = c.result("tools/call", json!({"name":name,"arguments":args}));
    assert_eq!(r["isError"], true, "{name} {args}");
    let body = tool_body(&r);
    if let Some(def) = c.schemas.get(name) {
        validate::validate(&def["outputSchema"], &body, name)
            .expect("structured error matches output schema");
    }
    assert_eq!(body["error_code"], "INVALID_PARAMS", "{name} {args}: {r}");
    assert_eq!(body["rpc_code"], -32602);
    assert_eq!(body["retryable"], false);
    assert_eq!(body["kind"], "invalid_params");
    assert!(body["hint"].as_str().is_some_and(|s| !s.is_empty()));
    for (key, val) in args.as_object().into_iter().flatten() {
        if val.get("wrong").is_some() || key == "unexpected" {
            assert!(
                body["message"].as_str().unwrap().contains(key),
                "{name}: {r}"
            );
        }
    }
}

fn registry(c: &mut Client) {
    for version in [
        ProtocolVersion::V2024_11_05.as_str(),
        ProtocolVersion::V2025_03_26.as_str(),
        ProtocolVersion::V2025_06_18.as_str(),
        ProtocolVersion::V2025_11_25.as_str(),
        "2099-11-25",
    ] {
        let init = c.init(version);
        assert_eq!(
            init["protocolVersion"],
            if version.starts_with("2099") {
                ProtocolVersion::V2025_11_25.as_str()
            } else {
                version
            }
        );
        assert_eq!(init["serverInfo"]["name"], "android-replay-buffer");
        assert_eq!(
            init["capabilities"].get("tasks").is_some(),
            version >= ProtocolVersion::V2025_11_25.as_str()
        );
        let tools = c.result("tools/list", json!({}));
        let names: BTreeSet<&str> = tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, TOOLS.into_iter().collect(), "{version}");
        for tool in tools["tools"].as_array().unwrap() {
            assert_eq!(tool["annotations"]["destructiveHint"], false, "{tool}");
        }
        let screenshot = tools["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|t| t["name"] == "arb_screenshot")
            .unwrap();
        assert!(
            screenshot["inputSchema"]["properties"]
                .get("serial")
                .is_none()
        );
        let description = screenshot["description"].as_str().unwrap();
        for word in [
            "adb screencap",
            "~25-70 ms",
            "~250-400 ms",
            "fallback_reason",
        ] {
            assert!(description.contains(word), "{description}");
        }
        removed_tools_are_refused(c);
        for (name, flag) in [
            ("arb_export_trim", "trash_original"),
            ("arb_screenshot", "overwrite"),
        ] {
            let tool = tools["tools"]
                .as_array()
                .unwrap()
                .iter()
                .find(|t| t["name"] == name)
                .unwrap();
            let legacy = version < ProtocolVersion::V2025_11_25.as_str();
            assert_eq!(tool["annotations"]["destructiveHint"], false);
            assert_eq!(
                tool["inputSchema"]["properties"].get(flag).is_some(),
                legacy
            );
            {
                let mut args = json!({});
                if name == "arb_export_trim" {
                    args["bundle_id"] = json!("fixture");
                    args["full_range"] = json!(true);
                }
                args[flag] = json!(true);
                assert_rejected(c, name, &args);
            }
        }
        assert_eq!(
            c.result("tools/call", json!({"name":"arb_status"}))["isError"],
            false
        );
    }
    for def in &c.load_schemas() {
        let name = def["name"].as_str().unwrap();
        let input = &def["inputSchema"];
        assert_eq!(input["type"], "object");
        for hint in [
            "readOnlyHint",
            "destructiveHint",
            "idempotentHint",
            "openWorldHint",
        ] {
            assert!(def["annotations"][hint].is_boolean());
        }
        assert!(def["annotations"]["title"].is_string());
        let mut base = json!({});
        for k in input["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            base[k] = match k {
                "bundle_id" => json!("fixture"),
                "output_path" => json!("out.png"),
                "frame_index" => json!(0),
                "mode" => json!("single"),
                _ => panic!("unexpected required {name}.{k}"),
            };
        }
        if input["properties"].get("bundle_id").is_some() {
            base["bundle_id"] = json!("fixture");
        }
        if name == "arb_export_frame_png" {
            // Exactly one destination is required (`oneOf`).
            base["output_path"] = json!(std::env::temp_dir().join("out.png"));
        }
        if name == "arb_inspect_frames" {
            base["frame_index"] = json!(0);
        }
        if name == "arb_export_trim" {
            base["full_range"] = json!(true);
        }
        validate::validate(input, &base, name).unwrap_or_else(|e| panic!("{name}: {e}"));
        if base.get("bundle_id").is_some() {
            let mut absent = base.clone();
            absent["bundle_id"] = json!("no-such-bundle-contract");
            let result = c.result("tools/call", json!({"name":name,"arguments":absent}));
            assert_eq!(result["isError"], true, "{name}");
            let error = &result["structuredContent"];
            assert_eq!(error["error_code"], "BUNDLE_NOT_FOUND", "{name}: {error}");
            assert_eq!(error["rpc_code"], -32001, "{name}");
            validate::validate(&def["outputSchema"], error, name).unwrap();
        }
        for (k, field) in input["properties"].as_object().unwrap() {
            let mut args = base.clone();
            args[k] = if k == "bundle_id" {
                json!(123)
            } else {
                json!({"wrong":"type"})
            };
            assert_rejected(c, name, &args);
            if field.get("enum").is_some() || k == "level" {
                args[k] = json!("BOGUS");
                assert_rejected(c, name, &args);
            }
        }
        for key in input["required"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let mut args = base.clone();
            args.as_object_mut().unwrap().remove(key);
            assert_rejected(c, name, &args);
        }
        base["unexpected"] = json!(true);
        assert_rejected(c, name, &base);
    }
}

fn resources_and_prompts(c: &mut Client, id: &str) {
    assert_eq!(
        c.result("resources/list", json!({}))["resources"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let templates = c.result("resources/templates/list", json!({}))["resourceTemplates"].take();
    assert_eq!(templates.as_array().unwrap().len(), 6);
    assert!(templates.as_array().unwrap().iter().any(|t| t
        == &json!({"uriTemplate":"arb://schemas/{tool}","name":"schema","description":"Tool outputSchema for the negotiated version","mimeType":"application/schema+json"})));
    for (uri, code) in [
        ("arb://schemas/arb_unknown", -32602),
        ("arb://schemas/../arb_status", -32602),
        ("arb://schemas/%2e%2e%2farb_status", -32602),
        ("arb://schemas/", -32602),
    ] {
        let response = c.request("resources/read", json!({"uri":uri}));
        assert_eq!(response["error"]["code"], code, "{uri}");
    }
    let r = c.result(
        "completion/complete",
        json!({"ref":{"type":"ref/resource","uri":"arb://schemas/{tool}"},"argument":{"name":"tool","value":"arb_export"}}),
    );
    assert_eq!(
        r["completion"],
        json!({"values":["arb_export_trim","arb_export_frame_png"],"total":2,"hasMore":false})
    );
    for uri in [
        "arb://status".into(),
        "arb://bundles".into(),
        format!("arb://bundles/{id}/manifest"),
        format!("arb://bundles/{id}/screens"),
        format!("arb://bundles/{id}/crashes"),
        format!("arb://bundles/{id}/logs"),
        format!("arb://bundles/{id}/frame/2"),
    ] {
        let r = c.result("resources/read", json!({"uri":uri}));
        let data = &r["contents"][0];
        assert_eq!(data["uri"], uri);
        if uri.ends_with("/2") {
            assert!(data["blob"].as_str().unwrap().starts_with("iVBORw0KGgo"));
        } else {
            let document: Value = serde_json::from_str(data["text"].as_str().unwrap()).unwrap();
            assert!(document.is_object());
        }
    }
    for (uri, code) in [
        (format!("arb://bundles/{id}/frame/999"), -32002),
        ("arb://bundles/no-such-one/logs".into(), -32002),
        ("arb://bundles/%2e%2e/logs".into(), -32602),
        ("file:///etc/hosts".into(), -32602),
    ] {
        let response = c.request("resources/read", json!({"uri":uri}));
        assert_eq!(response["error"]["code"], code, "{uri}");
        if code == -32002 {
            assert_eq!(response["error"]["data"]["uri"], uri);
        }
    }
    let prompts = c.result("prompts/list", json!({}));
    let names: Vec<_> = prompts["prompts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        [
            "investigate_crash",
            "triage_recent_bug",
            "export_evidence_clip"
        ]
    );
    for name in ["safe_cleanup_review", "absent"] {
        let reply = c.request("prompts/get", json!({ "name": name }));
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
        let message = reply["error"]["message"].as_str().unwrap();
        assert!(message.contains("export_evidence_clip"), "{message}");
    }
    for p in prompts["prompts"].as_array().unwrap() {
        assert!(
            c.result("prompts/get", json!({"name":p["name"]}))["messages"][0]["content"]["text"]
                .is_string()
        );
    }
    // Round 8 (E2): the natural JSON integer works like the MCP string; a bad value is a
    // -32602 naming the type and range.
    let listed = &prompts["prompts"][1]["arguments"][1];
    assert_eq!(listed["name"], "duration_secs");
    assert!(
        listed["description"]
            .as_str()
            .unwrap()
            .contains("5..600, string or integer")
    );
    for secs in [json!(30), json!("30")] {
        let prompt = c.result(
            "prompts/get",
            json!({"name":"triage_recent_bug","arguments":{"duration_secs":secs}}),
        );
        let text = prompt["messages"][0]["content"]["text"].as_str().unwrap();
        assert!(text.contains("\"duration_secs\":30"), "{secs}: {text}");
    }
    for secs in [json!(0), json!(999), json!("abc")] {
        let reply = c.request(
            "prompts/get",
            json!({"name":"triage_recent_bug","arguments":{"duration_secs":secs}}),
        );
        assert_eq!(reply["error"]["code"], -32602, "{reply}");
        let message = reply["error"]["message"].as_str().unwrap();
        assert!(
            message.starts_with(
                "duration_secs must be an integer between 5 and 600 (JSON string or integer"
            ),
            "{message}"
        );
    }
    for (name, args, expected) in [
        (
            "investigate_crash",
            json!({"bundle_id":"fixture"}),
            "first_app_frame",
        ),
        (
            "triage_recent_bug",
            json!({"duration_secs":"15","keyword":"DOGFOOD_ERR_001"}),
            "arb_save_and_inspect({\"duration_secs\":15})",
        ),
        (
            "export_evidence_clip",
            json!({"bundle_id":"fixture","goal":"show the failed login"}),
            "\"mode\":\"contact_sheet\"",
        ),
        (
            "export_evidence_clip",
            json!({}),
            "crash_autosave.last_bundle_id",
        ),
        ("investigate_crash", json!({}), "capture.buffer.can_save"),
    ] {
        let prompt = c.result("prompts/get", json!({"name":name,"arguments":args}));
        let text = prompt["messages"][0]["content"]["text"].as_str().unwrap();
        assert!(text.contains(expected), "{text}");
        if name == "triage_recent_bug" {
            assert!(text.contains("\"keyword\":\"DOGFOOD_ERR_001\""));
            assert!(text.contains("crash_autosave.last_bundle_id"), "{text}");
            assert!(text.contains("can_save"), "{text}");
        }
        if name == "export_evidence_clip" {
            for word in [
                "arb_timeline_overview",
                "arb_export_trim",
                "burn_taps",
                "arb_export_frame_png",
            ] {
                assert!(text.contains(word), "{text}");
            }
        }
        for removed in REMOVED_TOOLS {
            assert!(!text.contains(removed), "{name}: {text}");
        }
        assert!(!has_japanese(text), "{text}");
    }
    for reference in [
        json!({"type":"ref/resource","uri":"arb://bundles/{bundle_id}/manifest"}),
        json!({"type":"ref/prompt","name":"investigate_crash"}),
        json!({"type":"ref/prompt","name":"export_evidence_clip"}),
    ] {
        let r = c.result(
            "completion/complete",
            json!({"ref":reference,"argument":{"name":"bundle_id","value":id}}),
        );
        assert_eq!(
            r["completion"],
            json!({"values":[id],"total":1,"hasMore":false})
        );
    }
}

// The subprocess owns ADB discovery and a synthetic ring. Parallel tests and physical devices
// never see the fixture environment.
#[test]
fn every_tool_and_session_feature_matches_the_wire_contract() {
    const TEST: &str = "stdio_contract::every_tool_and_session_feature_matches_the_wire_contract";
    let root = TempDir::new().unwrap();
    if std::env::var_os("ARB_MCP_CONTRACT_CHILD").is_none() {
        let fake = root
            .path()
            .join(format!("fake-adb{}", std::env::consts::EXE_SUFFIX));
        assert!(
            Command::new("rustc")
                .arg(
                    Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../arbd/tests/fixtures/fake_adb.rs")
                )
                .arg("--edition=2024")
                .arg("-o")
                .arg(&fake)
                .status()
                .unwrap()
                .success()
        );
        assert!(
            Command::new(std::env::current_exe().unwrap())
                .args(["--exact", TEST, "--nocapture"])
                .env("ARB_MCP_CONTRACT_CHILD", "1")
                .env("ARB_ADB_PATH", &fake)
                .env("FAKE_DEVICE_STATE", root.path())
                .status()
                .unwrap()
                .success()
        );
        return;
    }
    let paths = ArbPaths {
        data_dir: root.path().join("d"),
        runtime_dir: root.path().join("r"),
        cache_dir: root.path().join("c"),
    };
    // Seed the on-disk ring, then exercise the same recovery path as a restarted daemon.
    let seed = DaemonServer::start(DaemonConfig::new(paths.clone())).unwrap();
    seed.ingest_device_source_with_mode(
        &mut ErrorLogSource {
            inner: FaultScenario::NormalFhd30.build(),
            pending: std::collections::VecDeque::new(),
        },
        CaptureMode::LogsOnly,
    )
    .unwrap();
    seed.shutdown();
    let arbd = Path::new(env!("CARGO_BIN_EXE_arb-cli"))
        .with_file_name(format!("arbd{}", std::env::consts::EXE_SUFFIX));
    // Workspace gates build the real binary. A standalone arb-cli crate test can run
    // the production server from its development dependency in the same isolated process.
    let mut process = None;
    let _standalone = if arbd.is_file() {
        let mut child = Command::new(arbd)
            .arg("--data-dir")
            .arg(&paths.data_dir)
            .arg("--runtime-dir")
            .arg(&paths.runtime_dir)
            .arg("--cache-dir")
            .arg(&paths.cache_dir)
            .arg("--exit-on-stdin-eof")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut ready = String::new();
        BufReader::new(child.stdout.take().unwrap())
            .read_line(&mut ready)
            .unwrap();
        assert!(ready.starts_with("arbd ready"), "{ready}");
        process = Some(child);
        None
    } else {
        Some(DaemonServer::start(DaemonConfig::new(paths.clone())).unwrap())
    };
    let id = "bundle-contract";
    let path = seed_bundle(root.path(), &paths.data_dir.join("bundles"), id);
    let mut rpc = RpcClient::connect_endpoint(&paths.ipc_endpoint()).unwrap();
    let open = rpc
        .call(
            "bundle.open",
            json!({"bundle_id_or_path":path,"holder_kind":"cli","holder_pid":std::process::id()}),
        )
        .unwrap();
    rpc.call("bundle.close", json!({"lease_id":open["lease_id"]}))
        .unwrap();
    let mut c = Client::open(&paths);
    registry(&mut c);
    let target = json!({"bundle_id":id});
    let status = c.tool("arb_status", json!({}));
    assert_eq!(status["recording_control"], "human_managed");
    assert_eq!(
        status["capture"].get("configured_device_serial"),
        Some(&Value::Null)
    );
    assert_eq!(status["capture"]["serial_mismatch"], false);
    // #591: no device, so the offset is null with its reason, never a guess.
    assert_eq!(status["device_clock_offset"]["offset_ms"], Value::Null);
    assert_eq!(status["device_clock_offset"]["reason"], "not_connected");
    let verbose = c.tool("arb_status", json!({"verbose":true}));
    assert_eq!(
        verbose["raw_status"]["device_clock_offset"],
        status["device_clock_offset"]
    );
    // One top-level shape: verbose only adds the raw daemon views.
    let keys = |v: &Value| -> BTreeSet<String> { v.as_object().unwrap().keys().cloned().collect() };
    let mut extended = keys(&status);
    extended.extend(["daemon_hello".to_owned(), "raw_status".to_owned()]);
    assert_eq!(keys(&verbose), extended);
    for key in [
        "recording_control",
        "capture",
        "config_summary",
        "save",
        "crash_autosave",
    ] {
        assert_eq!(verbose[key], status[key], "{key}");
    }
    c.tool("arb_list_bundles", json!({}));
    // The human changes settings and recording through the daemon RPC the IDE and arb-cli use;
    // arb_status reads them back read-only.
    rpc.call("config.update", json!({"save_window_secs":10}))
        .unwrap();
    let config = rpc.call("config.get", json!({})).unwrap()["config"].clone();
    let summary = c.tool("arb_status", json!({}))["config_summary"].clone();
    for (key, value) in summary.as_object().unwrap() {
        assert_eq!(&config[key], value, "{key}");
    }
    assert_eq!(summary["save_window_secs"], 10);
    let cap = rpc
        .call(
            "capture.start",
            json!({"wait_connected":true,"wait_timeout_ms":1000,"capture_mode":"logs_only"}),
        )
        .unwrap();
    assert_eq!(cap["serial_source"], "auto");
    assert!(cap["config_changed"].is_object());
    let stopped = rpc.call("capture.stop", json!({})).unwrap();
    assert_eq!(
        stopped["config_changed"]["capture_enabled"],
        json!([true, false])
    );
    for logs_only in [false, true] {
        let name = "arb_save";
        let mut args = json!({"window_secs":5,"note":"調査記録"});
        if logs_only {
            args["logs_only"] = json!(true);
        }
        let r = c.result("tools/call", json!({"name":name,"arguments":args}));
        assert_eq!(
            r["content"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|b| b["type"] == "resource_link")
                .count(),
            3
        );
        let saved = c.check_tool(name, &r);
        if logs_only {
            let response = c.result("tools/call", json!({"name":"arb_inspect_frames","arguments":{"bundle_id":saved["bundle_id"],"mode":"single","frame_index":0}}));
            let error = &response["structuredContent"];
            assert_eq!(response["isError"], true);
            assert_eq!(error["error_code"], "NO_VIDEO");
            assert_eq!(error["details"]["bundle_id"], saved["bundle_id"]);
            validate::validate(
                &c.schemas["arb_inspect_frames"]["outputSchema"],
                error,
                "arb_inspect_frames",
            )
            .unwrap();
        }
        assert_eq!(saved["requested_duration_secs"], 5);
        assert_eq!(saved["note"], "調査記録");
        assert!(saved["warning_codes"].is_array());
        // #570: one message per code, projected from the canonical details in the same order.
        let codes = saved["warning_codes"].as_array().unwrap();
        let details = saved["warning_details"].as_array().unwrap();
        assert_eq!(saved["warnings"].as_array().unwrap().len(), codes.len());
        assert_eq!(details.len(), codes.len());
        for ((d, code), message) in details
            .iter()
            .zip(codes)
            .zip(saved["warnings"].as_array().unwrap())
        {
            assert_eq!(&d["code"], code);
            assert_eq!(&d["message"], message);
        }
        let entries = c.tool("arb_list_bundles", json!({}));
        let entry = entries["bundles"]
            .as_array()
            .unwrap()
            .iter()
            .find(|v| v["bundle_id"] == saved["bundle_id"])
            .unwrap();
        assert_eq!(entry["memo"], "調査記録");
    }
    let adb_dir = std::path::PathBuf::from(std::env::var_os("FAKE_DEVICE_STATE").unwrap());
    fs::write(
        adb_dir.join("screencap.png"),
        build_minimal_valid_png(10, 20),
    )
    .unwrap();
    // S1: no serial over MCP. The screenshot follows the last recording device, so the human's
    // device is the one online.
    fs::write(adb_dir.join("devices"), "mock-normal-fhd30\tdevice\n").unwrap();
    // #586-B: every version saves without an inline PNG unless asked, and returns `path`,
    // `file_uri` and `resource_links` for `resources/read`.
    for (version, inline, expected) in [
        (ProtocolVersion::V2024_11_05.as_str(), None, false),
        (ProtocolVersion::V2025_03_26.as_str(), None, false),
        (ProtocolVersion::V2025_06_18.as_str(), None, false),
        (ProtocolVersion::V2025_11_25.as_str(), None, false),
        (ProtocolVersion::V2024_11_05.as_str(), Some(true), true),
        (ProtocolVersion::V2025_03_26.as_str(), Some(true), true),
        (ProtocolVersion::V2025_11_25.as_str(), Some(true), true),
    ] {
        c.init(version);
        c.load_schemas();
        let out = root.path().join(format!("shot-{version}-{expected}.png"));
        let mut args = json!({"output_path":out});
        if inline == Some(true) {
            args["source"] = json!("screencap");
        }
        if let Some(flag) = inline {
            args["include_image"] = json!(flag);
        }
        let result = c.result(
            "tools/call",
            json!({"name":"arb_screenshot","arguments":args}),
        );
        let unavailable = c.result(
            "tools/call",
            json!({"name":"arb_screenshot","arguments":{"source":"capture"}}),
        );
        let failure: Value = tool_body(&unavailable);
        assert_eq!(failure["error_code"], "INVALID_PARAMS");
        assert!(failure["hint"].as_str().unwrap().contains("screencap"));
        let image = result["content"]
            .as_array()
            .unwrap()
            .iter()
            .any(|c| c["type"] == "image");
        assert_eq!(image, expected);
        let public_out = public_path(&out);
        let link = json!({"uri":url::Url::from_file_path(&public_out).unwrap().as_str(),"name":out.file_name().unwrap().to_str().unwrap(),"mimeType":"image/png"});
        let link_blocks: Vec<_> = result["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|b| b["type"] == "resource_link")
            .collect();
        assert_eq!(
            link_blocks.len(),
            usize::from(version >= ProtocolVersion::V2025_06_18.as_str())
        );
        if let Some(block) = link_blocks.first() {
            assert_eq!(block["uri"], link["uri"]);
        }
        let shot = c.check_tool("arb_screenshot", &result);
        assert_eq!(shot["source"], "screencap");
        assert_eq!(shot["fallback_reason"].is_string(), inline != Some(true));
        assert_eq!(shot["staleness_ms"], 0);
        if link_blocks.is_empty() {
            assert_eq!(shot["resource_links"], json!([link]));
        } else {
            assert!(shot.get("resource_links").is_none());
        }
        assert_eq!(shot["path"], json!(public_out));
        // Every version returns the same `file_uri` as the link.
        assert_eq!(
            shot.get("file_uri"),
            Some(&link["uri"]),
            "{version}: {shot}"
        );
        assert!(out.is_file());
        let png = c.result("resources/read", json!({"uri":link["uri"]}));
        assert_eq!(png["contents"][0]["mimeType"], "image/png");
        assert_eq!(
            png["contents"][0]["blob"],
            arb_core::base64_encode(&fs::read(&out).unwrap())
        );
        fs::write(&out, b"replacement").unwrap();
        let stale = c.request("resources/read", json!({"uri":link["uri"]}));
        assert!(stale["error"].is_object(), "{stale}");
        let collision = c.result(
            "tools/call",
            json!({"name":"arb_screenshot","arguments":args}),
        );
        let body: Value = tool_body(&collision);
        assert_eq!(body["error_code"], "CONFLICT");
        assert_eq!(body["details"]["reason"], "already_exists");
        let hint = body["hint"].as_str().unwrap();
        assert!(hint.contains("output_path"), "{hint}");
        assert!(!hint.contains("overwrite"), "{version}: {hint}");
    }
    c.init(ProtocolVersion::V2025_11_25.as_str());
    let shot = c.tool(
        "arb_screenshot",
        json!({"output_dir":root.path().join("shots"),"time_zone":"host"}),
    );
    assert_local_time(&shot["captured_at_local"]);
    // #591: the UTC capture time is always present, whatever `time_zone` is.
    let utc = shot["captured_at_utc"].as_str().unwrap();
    assert!(utc.len() == 24 && utc.ends_with('Z'), "{utc}");
    fs::remove_file(adb_dir.join("devices")).unwrap();
    let offline = c.result(
        "tools/call",
        json!({"name":"arb_screenshot","arguments":{}}),
    );
    let error = &offline["structuredContent"];
    assert_eq!(error["error_code"], "DEVICE_NOT_FOUND");
    assert_eq!(error["retryable"], true);
    assert!(error["message"].as_str().unwrap().contains("evice"));
    assert!(error["hint"].as_str().unwrap().contains("Connect"));
    assert!(!has_japanese(&offline.to_string()), "{offline}");
    assert!(!error["hint"].as_str().unwrap().contains("arb_devices"));
    // #583 (human surface): an absent explicit serial fails the start and leaves config.json
    // untouched; arb_status reads the same settings back.
    let before = rpc.call("config.get", json!({})).unwrap()["config"].clone();
    let (code, details) = rpc_error(rpc.call("capture.start", json!({"serial":"1.2.3.4:5555"})));
    assert_eq!(code, "DEVICE_NOT_FOUND");
    assert_eq!(details["serial"], "1.2.3.4:5555");
    assert_eq!(details["config_changed"], json!({}));
    assert_eq!(rpc.call("config.get", json!({})).unwrap()["config"], before);
    let overview = c.tool("arb_timeline_overview", target.clone());
    assert!(overview["logcat_completeness"].is_object());
    assert_eq!(overview["noise_candidates"], json!([]));
    noise_and_local_time(&mut c, root.path(), &paths);
    crash_detail_and_package_filter(&mut c, root.path(), &paths);
    c.tool(
        "arb_query_logs",
        json!({"bundle_id":id,"level":"eRrOr","whole_word":true,"keyword":"failed","limit":1}),
    );
    let page = c.tool("arb_query_logs", json!({"bundle_id":id,"limit":1}));
    assert_eq!(page["has_more"], true);
    let page = c.tool(
        "arb_query_logs",
        json!({"bundle_id":id,"limit":1,"cursor":page["next_cursor"]}),
    );
    assert_eq!(page["has_more"], false);
    for version in [
        ProtocolVersion::V2024_11_05.as_str(),
        ProtocolVersion::V2025_03_26.as_str(),
        ProtocolVersion::V2025_06_18.as_str(),
        ProtocolVersion::V2025_11_25.as_str(),
    ] {
        c.init(version);
        c.load_schemas();
        arguments::verify(&mut c);
        log_fields(&mut c, id, version);
        inspect_shape(&mut c, id);
        payload_slimming(&mut c, id, version);
        let dest = root.path().join(format!("external-{version}"));
        assert!(!dest.exists());
        // Both detail levels keep exact parity between the two investigation tools.
        let detail = if version >= ProtocolVersion::V2025_06_18.as_str() {
            "summary"
        } else {
            "full"
        };
        for (tool, args) in [
            (
                "arb_inspect_frames",
                json!({"bundle_id_or_path":id,"mode":"single","frame_index":0}),
            ),
            (
                "arb_save_and_inspect",
                json!({"dest_dir":dest,"drain_timeout_ms":0,"logs_only":version<ProtocolVersion::V2025_06_18.as_str(),"memo":"調査","exclude_tags":["VendorHal"],"max_errors":5,"detail":detail}),
            ),
        ] {
            let result = c.result("tools/call", json!({"name":tool,"arguments":args}));
            let blocks = result["content"].as_array().unwrap();
            let body = tool_body(&result);
            let modern = version >= ProtocolVersion::V2025_06_18.as_str();
            let links = if modern {
                assert!(body.get("resource_links").is_none());
                &blocks[1..]
            } else {
                body["resource_links"].as_array().unwrap().as_slice()
            };
            assert_ne!(links.len(), 0);
            assert_eq!(blocks.iter().filter(|b| b["type"] == "text").count(), 1);
            assert_eq!(result.get("structuredContent").is_some(), modern);
            assert_eq!(blocks.len(), if modern { links.len() + 1 } else { 1 });
            for (i, link) in links.iter().enumerate() {
                assert!(link["uri"].as_str().unwrap().starts_with("arb://"));
                for k in ["uri", "name", "mimeType"] {
                    assert!(link[k].is_string());
                    if modern {
                        assert_eq!(blocks[i + 1]["type"], "resource_link");
                        assert_eq!(blocks[i + 1][k], link[k]);
                    }
                }
            }
            let checked = c.check_tool(tool, &result);
            if tool == "arb_save_and_inspect" {
                assert_eq!(checked["bundle_id"], checked["save"]["bundle_id"]);
                assert!(
                    checked["save"]["info_codes"]
                        .as_array()
                        .unwrap()
                        .contains(&json!("created_dest_dir"))
                );
                let completed = rpc
                    .call("save.list_jobs", json!({"state":"completed"}))
                    .unwrap();
                assert_ne!(completed["jobs"].as_array().unwrap().len(), 0);
                assert!(
                    completed["jobs"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|j| j["state"] == "completed")
                );
                let failed = rpc
                    .call("save.list_jobs", json!({"state":"failed_retryable"}))
                    .unwrap();
                assert!(
                    failed["jobs"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .all(|j| j["state"] == "failed_retryable")
                );
                let path = Path::new(checked["save"]["bundle_path"].as_str().unwrap());
                assert!(path.is_dir() && path.starts_with(public_path(&dest)));
                assert_eq!(checked["save"]["note"], "調査");
                assert_eq!(checked["detail_applied"], detail);
                assert_eq!(checked["summary_truncation"].is_null(), detail == "full");
                same_errors_as_overview(
                    &mut c,
                    &mut rpc,
                    &checked,
                    &json!({"exclude_tags":["VendorHal"],"detail":detail}),
                    5,
                );
            } else {
                assert_eq!(checked["frames"][0]["frame_index"], 0);
            }
        }
    }
    let clip = c.tool(
        "arb_export_trim",
        json!({"bundle_id":id,"full_range":true,"output_path":root.path().join("clip.mp4")}),
    );
    let bundle_cut = c.tool(
        "arb_export_trim",
        json!({"bundle_id":id,"format":"bundle","in_frame_index":0,"out_frame_index":4}),
    );
    // The daemon's frame accounting passes through, and MCP adds its code without dropping any.
    for (body, method, params) in [
        (
            &clip,
            "export.share_mp4",
            json!({"bundle_id":id,"output_path":root.path().join("raw-clip.mp4")}),
        ),
        (
            &bundle_cut,
            "export.trim",
            json!({"bundle_id_or_path":id,"in_frame_index":0,"out_frame_index":4,"include_share_mp4":true}),
        ),
    ] {
        let raw = rpc.call(method, params).unwrap();
        for key in [
            "encoding_mode",
            "source_frame_count",
            "exported_frame_count",
            "frame_count_note",
        ] {
            assert_eq!(body.get(key), raw.get(key), "{method} {key}");
        }
        for code in raw["info_codes"].as_array().into_iter().flatten() {
            assert!(
                body["info_codes"].as_array().unwrap().contains(code),
                "{method}: {code}"
            );
        }
    }
    assert!(
        bundle_cut["info_codes"]
            .as_array()
            .unwrap()
            .contains(&json!("default_export_dir"))
    );
    c.tool(
        "arb_export_frame_png",
        json!({"bundle_id":id,"frame_index":2,"output_path":root.path().join("frame.png")}),
    );
    let collision=c.result("tools/call",json!({"name":"arb_export_frame_png","arguments":{"bundle_id":id,"frame_index":2,"output_path":root.path().join("frame.png")}}));
    assert_eq!(collision["structuredContent"]["rpc_code"], -32002);
    let hint = collision["structuredContent"]["hint"].as_str().unwrap();
    for word in ["never overwritten", "output_path", "output_dir"] {
        assert!(hint.contains(word), "{hint}");
    }
    // Automatic names never collide with each other or with existing files.
    let pngs = root.path().join("pngs");
    let written: Vec<_> = (0..2)
        .map(|_| {
            let out = c.tool(
                "arb_export_frame_png",
                json!({"bundle_id":id,"frame_index":2,"output_dir":pngs}),
            );
            let path = std::path::PathBuf::from(out["output_path"].as_str().unwrap());
            assert!(
                path.starts_with(public_path(&pngs)) && path.is_file(),
                "{out}"
            );
            assert_eq!(out["report"]["frame_index"], 2);
            path
        })
        .collect();
    assert_ne!(written[0], written[1]);
    assert!(written.iter().all(|p| p.is_file()));
    let reversed=c.result("tools/call",json!({"name":"arb_inspect_frames","arguments":{"bundle_id":id,"mode":"contact_sheet","start_frame":12,"end_frame":4}}));
    assert_eq!(reversed["structuredContent"]["rpc_code"], -32602);
    for format in ["share_mp4", "bundle"] {
        let cut=c.tool("arb_export_trim",json!({"format":format,"bundle_id":id,"in_time_ns":12_345_678,"out_time_ns":23_456_789}));
        assert_eq!(cut["in_time_ns"], 12_345_678);
        assert_eq!(cut["out_time_ns"], 23_456_789);
    }
    for args in [
        json!({"bundle_id":id,"in_time_ns":1}),
        json!({"bundle_id":id,"in_time_ns":5,"out_time_ns":4}),
        json!({"bundle_id":id,"in_time_ns":5,"out_time_ns":99_000_000_000_u64}),
    ] {
        let r = c.request(
            "tools/call",
            json!({"name":"arb_export_trim","arguments":args}),
        );
        assert!(
            r["error"]["code"] == -32602 || r["result"]["structuredContent"]["rpc_code"] == -32602,
            "{r}"
        );
    }
    every_link_is_readable(&mut c, &clip);
    resources_and_prompts(&mut c, id);
    // Trash, restore, GC and forget are the human's (IDE / arb-cli) on the same daemon.
    let trashed = rpc.call("bundle.trash", target.clone()).unwrap();
    assert_eq!(trashed["frame_count"], 18);
    let (code, _) = rpc_error(rpc.call("bundle.trash", target.clone()));
    assert_eq!(code, "ALREADY_TRASHED");
    rpc.call("config.update", json!({"gc_grace_secs":0}))
        .unwrap();
    let preview = rpc.call("bundle.gc", json!({"dry_run":true})).unwrap();
    assert!(
        preview["preview"]["candidate_bundle_ids"]
            .as_array()
            .unwrap()
            .contains(&json!(id))
    );
    assert!(path.is_dir());
    for version in ProtocolVersion::ALL {
        c.init(version.as_str());
        c.load_schemas();
        // The agent still sees the trashed bundle in the catalog, read-only.
        let listed = c.tool("arb_list_bundles", json!({"state":"trashed","limit":200}));
        assert!(
            listed["bundles"]
                .as_array()
                .unwrap()
                .iter()
                .any(|b| b["bundle_id"] == id)
        );
        removed_tools_are_refused(&mut c);
        assert!(path.is_dir());
    }
    c.init(ProtocolVersion::V2025_11_25.as_str());
    c.load_schemas();
    let restored = rpc.call("bundle.restore", target.clone()).unwrap();
    assert_eq!(restored["frame_count"], trashed["frame_count"]);
    let (code, _) = rpc_error(rpc.call("bundle.restore", target.clone()));
    assert_eq!(code, "ALREADY_ACTIVE");
    rpc.call("bundle.forget", target.clone()).unwrap();
    rpc.call("bundle.trash", target).unwrap();
    let cli_gc = |extra: &[&str]| {
        let output = Command::new(env!("CARGO_BIN_EXE_arb-cli"))
            .arg("--data-dir")
            .arg(&paths.data_dir)
            .arg("--runtime-dir")
            .arg(&paths.runtime_dir)
            .arg("--cache-dir")
            .arg(&paths.cache_dir)
            .args(["--json", "bundles", "gc"])
            .args(extra)
            .output()
            .unwrap();
        assert!(output.status.success(), "{:?}", output.stderr);
        serde_json::from_slice::<Value>(&output.stdout).unwrap()
    };
    assert_eq!(cli_gc(&[])["dry_run"], true);
    assert!(path.is_dir());
    assert!(
        cli_gc(&["--yes"])["purged_bundle_ids"]
            .as_array()
            .unwrap()
            .contains(&json!(id))
    );
    assert!(!path.exists());
    tasks(&mut c);
    assert_eq!(c.covered, c.schemas.keys().cloned().collect());
    drop(c);
    drop(rpc);
    if let Some(mut p) = process {
        drop(p.stdin.take());
        assert!(p.wait().unwrap().success());
    }
}

/// Round 8 (E4): every tool that emits links was exercised, and each link was read back when it
/// was emitted ([`Client::check_tool`]); MP4 exports and bundle directories are never links.
fn every_link_is_readable(c: &mut Client, clip: &Value) {
    let tools: BTreeSet<&str> = c.links.iter().map(|(tool, _)| tool.as_str()).collect();
    for tool in [
        "arb_screenshot",
        "arb_export_frame_png",
        "arb_inspect_frames",
        "arb_save",
        "arb_save_and_inspect",
        "arb_export_trim",
    ] {
        assert!(tools.contains(tool), "{tool} emitted no link: {tools:?}");
    }
    assert!(
        c.links
            .iter()
            .any(|(tool, uri)| tool == "arb_export_trim" && uri.ends_with("/manifest")),
        "a trimmed bundle links its manifest"
    );
    // The MP4 a share export wrote is a local file, with a reason when read anyway.
    let mp4 = clip["file_uri"].as_str().expect("share export file_uri");
    assert!(
        mp4.starts_with("file://") && mp4.to_ascii_lowercase().ends_with(".mp4"),
        "{mp4}"
    );
    let read = c.request("resources/read", json!({ "uri": mp4 }));
    assert_eq!(read["error"]["code"], -32602, "{read}");
    let message = read["error"]["message"].as_str().unwrap();
    assert!(
        message.contains("arb_export_frame_png")
            && message.contains("MP4 videos and bundle directories are local files"),
        "{message}"
    );
}

fn tasks(c: &mut Client) {
    c.result("logging/setLevel", json!({"level":"info"}));
    for method in ["tasks/get", "tasks/result", "tasks/cancel"] {
        for (params, message) in [
            (json!({}), "required"),
            (json!({"taskId":123}), "string"),
            (json!({"taskId":"absent"}), "expired"),
        ] {
            let reply = c.request(method, params);
            assert_eq!(reply["error"]["code"], -32602);
            assert!(
                reply["error"]["message"]
                    .as_str()
                    .unwrap()
                    .contains(message)
            );
        }
    }
    let unsupported = c.request("tools/call", json!({"name":"arb_status","task":{}}));
    assert_eq!(unsupported["error"]["code"], -32602);
    c.events.clear();
    let call = json!({"name":"arb_save_and_inspect","arguments":{"logs_only":true,"memo":"調査"},"task":{"ttl":60000},"_meta":{"progressToken":"save"}});
    let task = c.result("tools/call", call)["task"].clone();
    assert_eq!(task["status"], "working");
    let params = json!({"taskId":task["taskId"]});
    let done = c.result("tasks/result", params.clone());
    assert_eq!(
        done["_meta"]["io.modelcontextprotocol/related-task"]["taskId"],
        task["taskId"]
    );
    assert_eq!(c.check_tool("arb_save_and_inspect", &done)["memo"], "調査");
    assert_eq!(c.result("tasks/get", params.clone())["status"], "completed");
    assert_eq!(c.request("tasks/cancel", params)["error"]["code"], -32602);
    assert!(
        c.result("tasks/list", json!({}))["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["taskId"] == task["taskId"])
    );
    let mut progress = 0;
    for n in &c.events {
        if n["method"] == "notifications/progress" {
            assert_eq!(n["params"]["progressToken"], "save");
            let step = n["params"]["progress"].as_u64().unwrap();
            assert!(step > progress);
            progress = step;
        }
    }
    assert!(progress >= 6);
    assert!(
        !c.events
            .iter()
            .any(|n| n["method"] == "notifications/message")
    );
    let invalid = c.result(
        "tools/call",
        json!({"name":"arb_trim_bundle","arguments":{"bundle_id":123},"task":{"ttl":5000}}),
    );
    let target = json!({"taskId":invalid["task"]["taskId"]});
    let failed = c.result("tasks/result", target.clone());
    assert_eq!(failed["structuredContent"]["error_code"], "INVALID_PARAMS");
    assert_eq!(c.result("tasks/get", target)["status"], "failed");
    let missing = c.result(
        "tools/call",
        json!({"name":"arb_export_share_mp4","arguments":{"bundle_id":"absent-bundle","full_range":true},"task":{}}),
    );
    let missing = c.result("tasks/result", json!({"taskId":missing["task"]["taskId"]}));
    assert_eq!(missing["structuredContent"]["rpc_code"], -32001);
    let tiny = c.result(
        "tools/call",
        json!({"name":"arb_trim_bundle","arguments":{"bundle_id":false},"task":{"ttl":1}}),
    );
    std::thread::sleep(std::time::Duration::from_millis(100));
    assert_eq!(
        c.request("tasks/get", json!({"taskId":tiny["task"]["taskId"]}))["error"]["code"],
        -32602
    );
    // Exactly the three long-running tools accept `task`; the rest are refused.
    for name in TOOLS {
        let long = matches!(
            name,
            "arb_save" | "arb_save_and_inspect" | "arb_export_trim"
        );
        let schema = &c.schemas[name];
        assert_eq!(
            schema["execution"]["taskSupport"] == "optional",
            long,
            "{name}"
        );
        if !long {
            let refused = c.request("tools/call", json!({"name":name,"arguments":{},"task":{}}));
            assert_eq!(refused["error"]["code"], -32602, "{name}");
        }
    }
    // A cancel either wins the race (the waiter gets CANCELLED) or finds the task already
    // settled (-32602); the deterministic cancellation is covered by the unit tests.
    let task = c.result(
        "tools/call",
        json!({"name":"arb_save","arguments":{"logs_only":true},"task":{}}),
    )["task"]
        .clone();
    let params = json!({"taskId":task["taskId"]});
    let waiter = c.send("tasks/result", params.clone());
    let cancel = c.request("tasks/cancel", params.clone());
    let settled = c.recv(waiter);
    if cancel.get("error").is_none() {
        assert_eq!(cancel["result"]["status"], "cancelled");
        assert_eq!(
            settled["result"]["structuredContent"]["error_code"],
            "CANCELLED"
        );
        assert_eq!(c.result("tasks/get", params)["status"], "cancelled");
    } else {
        assert_eq!(cancel["error"]["code"], -32602);
        assert_eq!(settled["result"]["isError"], false, "{settled}");
        assert_eq!(c.result("tasks/get", params)["status"], "completed");
    }
}

/// `time_zone: "host"` adds RFC 3339 local time with an explicit numeric offset.
fn assert_local_time(value: &Value) {
    let text = value
        .as_str()
        .unwrap_or_else(|| panic!("local time: {value}"));
    let b = text.as_bytes();
    assert_eq!(b.len(), 29, "{text}");
    assert!(
        matches!(b[23], b'+' | b'-') && b[26] == b':' && b[10] == b'T' && b[19] == b'.',
        "{text}"
    );
}

fn fixture_log(seq: u64, level: &str, tag: &str, message: &str) -> LogRecord {
    let frame = i64::try_from(seq % 17).unwrap();
    let bt = BASE_BT_NS + frame * FRAME_STEP_NS;
    LogRecord {
        seq,
        boot_id: Some("boot-mcp".into()),
        header_epoch_ns: Some(1_795_829_025_123_000_000 + i64::try_from(seq).unwrap() * 1_000_000),
        device_read_boottime_ns: Some(bt),
        pc_ingest_cont_ns: bt,
        alignment: TimeAlignment::Anchored {
            boot_id: "boot-mcp".into(),
            boottime_ns: bt,
            half_width_ns: 1_000_000,
            semantics: TimestampSemantics::LogcatDeviceReadBoottime,
        },
        bucket: RecordBucket::Main,
        level: Some(level.into()),
        tag: Some(tag.into()),
        pid: Some(42),
        tid: Some(42),
        uid: None,
        package_name: None,
        message: message.into(),
    }
}

#[test]
fn full_range_bundle_exports_the_final_pictures_confirmed_log() {
    let root = TempDir::new().unwrap();
    let paths = ArbPaths {
        data_dir: root.path().join("d"),
        runtime_dir: root.path().join("r"),
        cache_dir: root.path().join("c"),
    };
    let _server = DaemonServer::start(DaemonConfig::new(paths.clone())).unwrap();
    let bt = BASE_BT_NS + 990_000_000;
    let mut late = fixture_log(4, "I", "Tail", "last picture");
    late.device_read_boottime_ns = Some(bt);
    late.pc_ingest_cont_ns = bt;
    late.alignment = TimeAlignment::Anchored {
        boot_id: "boot-mcp".into(),
        boottime_ns: bt,
        half_width_ns: 0,
        semantics: TimestampSemantics::LogcatDeviceReadBoottime,
    };
    let bundle = super::seed_recording(
        root.path(),
        root.path(),
        "full-tail",
        30,
        vec![fixture_log(3, "I", "Earlier", "third log"), late],
        vec![],
    );
    let mut client = Client::open(&paths);
    client.init(ProtocolVersion::V2025_11_25.as_str());
    client.load_schemas();
    let export = client.tool(
        "arb_export_trim",
        json!({
            "bundle_id":bundle,"format":"bundle","full_range":true,"include_share_mp4":false,
        }),
    );
    let rows = client.tool("arb_query_logs", json!({"bundle_id":export["bundle_id"]}));
    assert_eq!(rows["returned_count"], 4, "{rows}");
    assert!(
        rows["logs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["message"] == "last picture")
    );
}

/// #574: repeated non-fatal tags are suggested, never removed; fatal tags are never suggested.
fn noise_and_local_time(c: &mut Client, work: &Path, paths: &ArbPaths) {
    let mut extra = Vec::new();
    for i in 0..12 {
        extra.push(fixture_log(
            10 + i,
            "E",
            "VendorHal",
            if i % 2 == 0 {
                "poll failed: -110"
            } else {
                "poll failed: -11"
            },
        ));
    }
    for i in 0..8 {
        extra.push(fixture_log(30 + i, "E", "AudioHal", "underrun"));
    }
    extra.push(fixture_log(40, "F", "audiohal", "fatal underrun"));
    extra.push(fixture_log(41, "E", "MyApp", "request failed"));
    extra.push(fixture_log(42, "E", "MyApp", "retry failed"));
    let bundle = seed_bundle_with_events(
        work,
        &paths.data_dir.join("external-noise"),
        "bundle-noise",
        extra,
        vec![super::fixture_tap()],
    );
    c.init(ProtocolVersion::V2025_11_25.as_str());
    let target = json!({"bundle_id":bundle,"time_zone":"host"});
    let all = c.tool("arb_timeline_overview", target.clone());
    assert_eq!(
        all["noise_candidates"],
        json!([{"tag":"VendorHal","total_count":12,"unique_messages":2,"sample_message":"poll failed: -11"}])
    );
    assert_eq!(all["total_error_logs"], 24);
    assert_eq!(all["unique_error_logs"], 7);
    let highlights = all["error_log_highlights"].as_array().unwrap();
    assert!(
        highlights.iter().any(|h| h["tag"] == "VendorHal"),
        "suggesting a tag hides nothing"
    );
    for h in highlights.iter().filter(|h| h["tag"] == "VendorHal") {
        assert_local_time(&h["timestamp_local"]);
        assert!(h.get("timestamp_utc").is_none(), "#591: local replaces UTC");
    }
    // Excluding is the caller's explicit choice and removes exactly that tag's rows.
    let mut args = target;
    args["exclude_tags"] = json!(["vendorhal"]);
    let excluded = c.tool("arb_timeline_overview", args);
    assert_eq!(excluded["total_error_logs"], 12);
    assert_eq!(excluded["noise_candidates"], json!([]));
    assert_eq!(excluded["crashes"], all["crashes"]);
    assert_eq!(all["suggested_exclude_tags"], json!(["VendorHal"]));
    assert_eq!(excluded["suggested_exclude_tags"], json!([]));
    let rows = c.tool(
        "arb_query_logs",
        json!({"bundle_id":bundle,"tag":"VendorHal","time_zone":"host"}),
    );
    assert_eq!(
        rows["returned_count"], 12,
        "query_logs is never filtered by suggestions"
    );
    assert!(
        rows.get("applied_exclude_tags").is_none(),
        "off by default (#574)"
    );
    assert_eq!(rows["fields"], "compact");
    assert_eq!(rows["boot_id"], "boot-mcp");
    for log in rows["logs"].as_array().unwrap() {
        assert_local_time(&log["timestamp_local"]);
        assert!(log.get("boot_id").is_none() && log.get("alignment").is_none());
        assert!(
            log.get("timestamp_utc").is_none(),
            "#591: local replaces UTC"
        );
    }
    let full_host = c.tool(
        "arb_query_logs",
        json!({"bundle_id":bundle,"tag":"VendorHal","time_zone":"host","fields":"full"}),
    );
    assert!(full_host["logs"][0].get("timestamp_utc").is_none());
    assert_local_time(&full_host["logs"][0]["timestamp_local"]);
    let utc = c.tool(
        "arb_query_logs",
        json!({"bundle_id":bundle,"tag":"VendorHal"}),
    );
    assert!(
        utc["logs"][0].get("timestamp_local").is_none(),
        "UTC is the default"
    );
    // W3B: `arb_query_logs` applies `exclude_tags` with the overview's rule on every version,
    // so the raw E+F rows are exactly the rows behind the excluded overview's groups.
    for version in [
        ProtocolVersion::V2024_11_05,
        ProtocolVersion::V2025_03_26,
        ProtocolVersion::V2025_06_18,
        ProtocolVersion::V2025_11_25,
    ] {
        c.init(version.as_str());
        let raw = c.tool(
            "arb_query_logs",
            json!({"bundle_id":bundle,"min_level":"E","bucket":"main","exclude_tags":["vendorhal"]}),
        );
        let logs = raw["logs"].as_array().unwrap();
        assert_eq!(
            raw["total_matched"], excluded["total_error_logs"],
            "{version:?}"
        );
        assert_eq!(logs.len(), 12, "{version:?}");
        assert!(logs.iter().all(|r| r["tag"] != "VendorHal"), "{version:?}");
        let tags: BTreeSet<_> = logs.iter().map(|r| r["tag"].as_str().unwrap()).collect();
        assert!(
            ["AudioHal", "audiohal", "MyApp"]
                .iter()
                .all(|t| tags.contains(t))
        );
        let unfiltered = c.tool(
            "arb_query_logs",
            json!({"bundle_id":bundle,"min_level":"E","bucket":"main"}),
        );
        assert_eq!(
            unfiltered["total_matched"], all["total_error_logs"],
            "{version:?}"
        );
        // Opt-in noise exclusion applies exactly the candidates and says so. AudioHal repeats
        // too, but its tag has an F row, so it is never a candidate: no Fatal row is hidden.
        let quiet = c.tool(
            "arb_query_logs",
            json!({"bundle_id":bundle,"min_level":"E","bucket":"main","exclude_noise_candidates":true}),
        );
        assert_eq!(
            quiet["applied_exclude_tags"],
            json!(["VendorHal"]),
            "{version:?}"
        );
        assert_eq!(seqs(&quiet), seqs(&raw), "{version:?}");
        let fatal = |page: &Value| {
            page["logs"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|r| r["level"] == "F")
                .count()
        };
        assert_eq!(fatal(&quiet), fatal(&unfiltered));
        assert!(fatal(&quiet) >= 1);
        // Caller tags stay first and are merged without duplicates (case-insensitive).
        let merged = c.tool(
            "arb_query_logs",
            json!({"bundle_id":bundle,"min_level":"E","exclude_tags":["MyApp","vendorhal"],"exclude_noise_candidates":true}),
        );
        assert_eq!(
            merged["applied_exclude_tags"],
            json!(["MyApp", "vendorhal"])
        );
        let off = c.tool(
            "arb_query_logs",
            json!({"bundle_id":bundle,"min_level":"E","exclude_noise_candidates":false}),
        );
        assert_eq!(off["total_matched"], all["total_error_logs"]);
        assert!(off.get("applied_exclude_tags").is_none());
        // Crashes come from the overview, which exclusion never touches.
        let summary = c.tool(
            "arb_timeline_overview",
            json!({"bundle_id":bundle,"detail":"summary"}),
        );
        assert_eq!(summary["crashes"], all["crashes"]);
        assert_eq!(summary["noise_candidates"], all["noise_candidates"]);
        assert_eq!(summary["detail_applied"], "summary");
    }
    c.init(ProtocolVersion::V2025_11_25.as_str());
    let listed = c.tool("arb_list_bundles", json!({"time_zone":"host"}));
    for entry in listed["bundles"].as_array().unwrap() {
        assert_local_time(&entry["created_local"]);
    }
    let listed = c.tool("arb_list_bundles", json!({}));
    assert!(listed["bundles"][0].get("created_local").is_none());
}

/// #586-B: `fields` defaults to compact on every version; `full` stays available.
/// #589 / #584: crash stacks and process events are read from the saved logs, and a `package`
/// filter annotates every row instead of hiding it, warning when the package is never seen.
fn crash_detail_and_package_filter(c: &mut Client, work: &Path, paths: &ArbPaths) {
    let row = |seq: u64, tag: &str, uid: u32, pid: i32, message: &str| {
        let bt = BASE_BT_NS + 9 * FRAME_STEP_NS + i64::try_from(seq).unwrap() * 1_000_000;
        LogRecord {
            seq,
            boot_id: Some("boot-mcp".into()),
            header_epoch_ns: None,
            device_read_boottime_ns: Some(bt),
            pc_ingest_cont_ns: bt,
            alignment: TimeAlignment::Anchored {
                boot_id: "boot-mcp".into(),
                boottime_ns: bt,
                half_width_ns: 1_000_000,
                semantics: TimestampSemantics::LogcatDeviceReadBoottime,
            },
            bucket: RecordBucket::Main,
            level: Some("E".into()),
            tag: Some(tag.into()),
            pid: Some(pid),
            tid: Some(pid),
            uid: Some(uid),
            package_name: None,
            message: message.into(),
        }
    };
    let app_frame = "at com.example.demo.LoginActivity.onCreate(LoginActivity.kt:7)";
    let extra = vec![
        row(10, "AndroidRuntime", 10_200, 1234, "FATAL EXCEPTION: main"),
        row(
            11,
            "AndroidRuntime",
            10_200,
            1234,
            "Process: com.example.demo, PID: 1234",
        ),
        row(
            12,
            "AndroidRuntime",
            10_200,
            1234,
            "java.lang.IllegalStateException: boom",
        ),
        row(
            13,
            "AndroidRuntime",
            10_200,
            1234,
            "\tat android.os.Looper.loop(Looper.java:1)",
        ),
        row(
            14,
            "AndroidRuntime",
            10_200,
            1234,
            &format!("\t{app_frame}"),
        ),
        row(
            15,
            "AndroidRuntime",
            10_200,
            1234,
            "Caused by: java.lang.NullPointerException: root",
        ),
        row(
            20,
            "ActivityManager",
            1_000,
            600,
            "Force stopping com.example.other appid=10300 user=0: from pid 600",
        ),
        row(
            21,
            "ActivityManager",
            1_000,
            600,
            "Killing 4321:com.example.other/u0a300 (adj 0): stop com.example.other due to from pid 600",
        ),
        row(
            22,
            "ActivityManager",
            10_200,
            1234,
            "Process com.example.victim (pid 99) has died: fg TOP",
        ),
    ];
    let bundle = seed_bundle_with_events(
        work,
        &paths.data_dir.join("external-crash"),
        "bundle-crash",
        extra,
        vec![super::fixture_tap()],
    );
    c.init(ProtocolVersion::V2025_11_25.as_str());
    let all = c.tool("arb_timeline_overview", json!({"bundle_id":bundle}));
    let crash = &all["crashes"][0];
    assert_eq!(crash["package_name"], "com.example.demo");
    assert_eq!(crash["first_app_frame"], app_frame);
    assert_eq!(
        crash["stack_top"],
        json!(["at android.os.Looper.loop(Looper.java:1)", app_frame])
    );
    assert_eq!(
        crash["caused_by"],
        "Caused by: java.lang.NullPointerException: root"
    );
    assert!(
        crash.get("matches_package").is_none(),
        "no annotation without a filter"
    );
    let events = all["process_events"].as_array().unwrap();
    assert_eq!(
        events.len(),
        1,
        "forged app-UID death is ignored: {events:?}"
    );
    assert_eq!(events[0]["kind"], "force_stop");
    assert_eq!(events[0]["package_name"], "com.example.other");
    assert_eq!(events[0]["pid"], 4321);
    assert_eq!(events[0]["is_crash"], false);
    assert!(events[0]["offset_ms"].is_i64(), "placed like log rows");
    assert_eq!(all["package_filter"], Value::Null);
    assert_eq!(all["warnings"], json!([]));
    let linked: Vec<_> = all["error_log_highlights"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|h| h["tag"] == "AndroidRuntime")
        .map(|h| &h["crash_index"])
        .collect();
    assert!(
        !linked.is_empty() && linked.iter().all(|i| **i == json!(0)),
        "{linked:?}"
    );

    let lengths = |ov: &Value| {
        ["crashes", "process_events", "screens", "taps", "app_logs"]
            .map(|k| ov[k].as_array().unwrap().len())
    };
    let own = c.tool(
        "arb_timeline_overview",
        json!({"bundle_id":bundle,"package":"com.example.demo"}),
    );
    assert_eq!(lengths(&own), lengths(&all), "a filter never drops rows");
    assert_eq!(own["warnings"], json!([]));
    assert_eq!(own["crashes"][0]["matches_package"], true);
    assert_eq!(own["process_events"][0]["matches_package"], false);
    assert_eq!(own["screens"][0]["matches_package"], true);
    assert_eq!(own["taps"][0]["foreground_package"], "com.example.demo");
    let filter = &own["package_filter"];
    assert_eq!(filter["package"], "com.example.demo");
    assert_eq!(
        filter["applied_to"],
        json!(["error_log_highlights", "noise_candidates"])
    );
    assert_eq!(filter["matched_crashes"], 1);
    assert_eq!(filter["matched_process_events"], 0);
    assert_eq!(filter["matched_screens"], 1);

    let missing = c.tool(
        "arb_timeline_overview",
        json!({"bundle_id":bundle,"package":"no.such.pkg"}),
    );
    assert_eq!(
        lengths(&missing),
        lengths(&all),
        "a filter never drops rows"
    );
    assert_eq!(missing["error_log_highlights"], json!([]));
    assert_eq!(missing["warnings"][0]["code"], "package_not_seen");
    assert_eq!(missing["warnings"][0]["details"]["package"], "no.such.pkg");
    let sample = &missing["package_filter"]["known_packages_sample"];
    assert_eq!(
        missing["warnings"][0]["details"]["known_packages_sample"],
        *sample
    );
    for known in ["com.example.demo", "com.example.other"] {
        assert!(
            sample.as_array().unwrap().contains(&json!(known)),
            "{sample}"
        );
    }
    assert!(
        missing["crashes"]
            .as_array()
            .unwrap()
            .iter()
            .all(|c| c["matches_package"] == false)
    );

    for blank in ["", "   "] {
        let ov = c.tool(
            "arb_timeline_overview",
            json!({"bundle_id":bundle,"package":blank}),
        );
        assert_eq!(ov["package_filter"], Value::Null, "{blank:?} is no filter");
        assert_eq!(ov["warnings"], json!([]), "{blank:?} is no filter");
        assert_eq!(
            ov["error_log_highlights"], all["error_log_highlights"],
            "{blank:?} is no filter"
        );
    }
    let padded = c.tool(
        "arb_timeline_overview",
        json!({"bundle_id":bundle,"package":" com.example.demo "}),
    );
    assert_eq!(padded["package_filter"], own["package_filter"], "trimmed");
    assert_eq!(padded["warnings"], json!([]), "trimmed");
    assert_eq!(padded["crashes"], own["crashes"], "trimmed");
    assert_eq!(
        padded["error_log_highlights"], own["error_log_highlights"],
        "trimmed"
    );

    // Round 8 (E3): the same typo in arb_query_logs is never a silent empty page, and it carries
    // the overview's known_packages_sample.
    let typo = c.tool(
        "arb_query_logs",
        json!({"bundle_id":bundle,"package":" no.such.pkg "}),
    );
    assert_eq!(typo["total_matched"], 0);
    assert_eq!(typo["warnings"][0]["code"], "package_not_seen", "{typo}");
    assert_eq!(typo["warnings"][0]["details"]["package"], "no.such.pkg");
    assert_eq!(
        typo["warnings"][0]["details"]["known_packages_sample"],
        *sample
    );
    assert!(
        typo["warnings"][0]["message"]
            .as_str()
            .unwrap()
            .contains("known_packages_sample")
    );
    // A seen package with no rows in a narrow range is not a false package_not_seen.
    let narrow = c.tool(
        "arb_query_logs",
        json!({"bundle_id":bundle,"package":"com.example.demo","start_frame":0,"end_frame":0,
            "keyword":"no-row-has-this-text"}),
    );
    assert_eq!(narrow["total_matched"], 0);
    assert!(
        narrow["warnings"]
            .as_array()
            .into_iter()
            .flatten()
            .all(|w| w["code"] != "package_not_seen"),
        "{narrow}"
    );
    let seen = c.tool(
        "arb_query_logs",
        json!({"bundle_id":bundle,"package":"com.example.demo"}),
    );
    assert!(seen["total_matched"].as_u64().unwrap() > 0, "{seen}");
}

fn log_fields(c: &mut Client, id: &str, version: &str) {
    let page = c.tool("arb_query_logs", json!({"bundle_id":id}));
    assert_eq!(page["fields"], "compact", "{version}");
    assert!(page["logs"][0].get("alignment").is_none(), "{version}");
    assert_eq!(page["truncated_by_byte_budget"], false);
    let full = c.tool("arb_query_logs", json!({"bundle_id":id,"fields":"full"}));
    let light = c.tool("arb_query_logs", json!({"bundle_id":id,"fields":"compact"}));
    assert_eq!(light["boot_id"], "boot-mcp");
    assert_eq!(full["total_matched"], light["total_matched"]);
    for (f, l) in full["logs"]
        .as_array()
        .unwrap()
        .iter()
        .zip(light["logs"].as_array().unwrap())
    {
        for key in [
            "seq",
            "timestamp_utc",
            "offset_ms",
            "frame_index",
            "level",
            "tag",
            "message",
        ] {
            assert_eq!(f[key], l[key], "{key}");
        }
        assert_eq!(f["boot_id"], "boot-mcp");
    }
}

/// #571: `include_images` adds a PNG block; the body keeps one shape.
fn inspect_shape(c: &mut Client, id: &str) {
    let mut args = json!({"bundle_id":id,"mode":"contact_sheet","start_frame":0,"end_frame":5,"include_images":false});
    validate::validate(
        &c.schemas["arb_inspect_frames"]["inputSchema"],
        &args,
        "arguments",
    )
    .unwrap();
    // The unlisted alias with the same value is still one target.
    args["bundle_id_or_path"] = json!(id);
    let meta = c.tool("arb_inspect_frames", args.clone());
    let mut inline_args = args;
    inline_args["include_images"] = json!(true);
    let r = c.result(
        "tools/call",
        json!({"name":"arb_inspect_frames","arguments":inline_args}),
    );
    let images = r["content"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|b| b["type"] == "image")
        .count();
    assert_eq!(images, 1);
    let with = c.check_tool("arb_inspect_frames", &r);
    for key in [
        "resource_links",
        "mode",
        "bundle_id",
        "frame_indices_rendered",
        "width",
        "height",
        "screens",
        "frames",
    ] {
        assert_eq!(with[key], meta[key], "{key}");
    }
    let keys = |body: &Value| {
        body.as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect::<BTreeSet<_>>()
    };
    assert_eq!(keys(&meta), keys(&with));
    assert_eq!(meta.get("png_path"), Some(&Value::Null));
    assert_eq!(meta.get("png_bytes_len"), Some(&Value::Null));
    assert!(with["png_path"].is_string() && with["png_bytes_len"].as_u64() > Some(0));
    let screens = meta["screens"].as_array().unwrap();
    let mut previous = None;
    for frame in meta["frames"].as_array().unwrap() {
        if let Some(i) = frame["screen_index"].as_u64() {
            assert!(usize::try_from(i).unwrap() < screens.len());
        }
        let ns = frame["offset_ns"].as_u64().unwrap();
        assert_eq!(frame["offset_ms"].as_u64(), Some(ns / 1_000_000));
        assert!(previous < Some(ns));
        previous = Some(ns);
    }
    assert_eq!(meta["frames"][0]["offset_ns"], 0);
    tap_axes(c, id);
}

/// Reads a JSON resource and returns the document with its serialized size.
fn read_json(c: &mut Client, uri: &str) -> (Value, usize) {
    let r = c.result("resources/read", json!({ "uri": uri }));
    assert_eq!(r["contents"][0]["uri"], uri);
    let text = r["contents"][0]["text"].as_str().unwrap();
    (serde_json::from_str(text).unwrap(), text.len())
}

fn seqs(page: &Value) -> Vec<u64> {
    page["logs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["seq"].as_u64().unwrap())
        .collect()
}

/// #586-D〜G on every version: the logs resource is the `arb_query_logs` page for its query
/// variables (including opt-in noise exclusion), the bundle list pages by a stable cursor without
/// `created_utc`, and inline frames are JPEG tiles unless `image_format: "png"`.
fn payload_slimming(c: &mut Client, id: &str, version: &str) {
    // D: the plain URI is the default compact page; query variables page and filter it.
    let base = format!("arb://bundles/{id}/logs");
    let (resource, size) = read_json(c, &base);
    let tool = c.tool("arb_query_logs", json!({"bundle_id":id}));
    assert_eq!(resource["fields"], "compact", "{version}");
    assert_eq!(resource["logs"], tool["logs"], "{version}");
    assert_eq!(resource["total_matched"], tool["total_matched"]);
    assert!(resource["logs"][0].get("alignment").is_none());
    assert!(size <= 49_152, "{size}");
    let all = c.tool("arb_query_logs", json!({"bundle_id":id,"limit":500}));
    let mut walked = Vec::new();
    let mut uri = format!("{base}?limit=1");
    loop {
        let (page, _) = read_json(c, &uri);
        assert!(page["logs"].as_array().unwrap().len() <= 1);
        walked.extend(seqs(&page));
        let Some(next) = page["next_uri"].as_str() else {
            assert_eq!(page["has_more"], false);
            break;
        };
        assert_eq!(page["has_more"], true);
        assert!(
            next.starts_with(&format!("{base}?limit=1&cursor=")),
            "{next}"
        );
        uri = next.to_owned();
    }
    assert!(walked.len() >= 2);
    assert_eq!(walked, seqs(&all), "{version}");
    let (errors, _) = read_json(c, &format!("{base}?min_level=E&limit=500"));
    let tool_errors = c.tool(
        "arb_query_logs",
        json!({"bundle_id":id,"min_level":"E","limit":500}),
    );
    assert_eq!(seqs(&errors), seqs(&tool_errors));
    let (package, _) = read_json(c, &format!("{base}?package=com.example.none"));
    let tool_package = c.tool(
        "arb_query_logs",
        json!({"bundle_id":id,"package":"com.example.none"}),
    );
    assert_eq!(seqs(&package), seqs(&tool_package));
    for query in [
        "limit=0",
        "limit=501",
        "min_level=X",
        "unknown=1",
        "limit=1&limit=2",
        "cursor=abc",
        "exclude_noise_candidates=1",
        "package=%FF",
        "package=com.example%ZZ",
    ] {
        let r = c.request("resources/read", json!({"uri":format!("{base}?{query}")}));
        assert_eq!(r["error"]["code"], -32602, "{query}: {r}");
    }
    let r = c.request(
        "resources/read",
        json!({"uri":format!("arb://bundles/{id}/screens?limit=1")}),
    );
    assert_eq!(r["error"]["code"], -32602);
    let templates = c.result("resources/templates/list", json!({}))["resourceTemplates"].take();
    assert!(
        templates
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["uriTemplate"]
                == "arb://bundles/{bundle_id}/logs{?min_level,package,cursor,limit,exclude_noise_candidates}")
    );

    // E: newest-first pages with a stable cursor; `created_utc` is gone on every version.
    let everything = c.tool("arb_list_bundles", json!({"limit":200}));
    let total = everything["total_count"].as_u64().unwrap();
    let ids: Vec<Value> = everything["bundles"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| b["bundle_id"].clone())
        .collect();
    assert_eq!(u64::try_from(ids.len()).unwrap(), total);
    assert!(total >= 2, "{everything}");
    assert_eq!(everything["has_more"], false);
    assert_eq!(everything["next_cursor"], Value::Null);
    for row in everything["bundles"].as_array().unwrap() {
        assert!(row.get("created_utc").is_none(), "{version}: {row}");
        assert!(!row["path"].as_str().unwrap().starts_with(r"\\?\"));
    }
    let default_page = c.tool("arb_list_bundles", json!({}));
    assert_eq!(
        u64::try_from(default_page["bundles"].as_array().unwrap().len()).unwrap(),
        total.min(20)
    );
    let mut walked = Vec::new();
    let mut cursor = Value::Null;
    loop {
        let mut args = json!({"limit":1});
        if !cursor.is_null() {
            args["cursor"] = cursor.clone();
        }
        let page = c.tool("arb_list_bundles", args);
        assert_eq!(page["total_count"], total);
        walked.extend(
            page["bundles"]
                .as_array()
                .unwrap()
                .iter()
                .map(|b| b["bundle_id"].clone()),
        );
        if page["has_more"] == false {
            assert_eq!(page["next_cursor"], Value::Null);
            break;
        }
        cursor = page["next_cursor"].clone();
    }
    assert_eq!(walked, ids, "{version}");
    let bad = c.result(
        "tools/call",
        json!({"name":"arb_list_bundles","arguments":{"cursor":"not-issued"}}),
    );
    assert_eq!(bad["isError"], true);
    let bad = tool_body(&bad);
    assert_eq!(bad["rpc_code"], -32602, "{bad}");
    assert_eq!(bad["details"]["field"], "cursor");
    for limit in [0, 201] {
        let r = c.request(
            "tools/call",
            json!({"name":"arb_list_bundles","arguments":{"limit":limit}}),
        );
        assert!(
            r["error"]["code"] == -32602 || tool_body(&r["result"])["rpc_code"] == -32602,
            "{limit}: {r}"
        );
    }

    // The logs resource accepts the same opt-in noise exclusion as the tool.
    for flag in [true, false] {
        let (resource, _) = read_json(
            c,
            &format!("{base}?min_level=E&limit=500&exclude_noise_candidates={flag}"),
        );
        let tool = c.tool(
            "arb_query_logs",
            json!({"bundle_id":id,"min_level":"E","limit":500,"exclude_noise_candidates":flag}),
        );
        assert_eq!(seqs(&resource), seqs(&tool), "{version} {flag}");
        assert_eq!(
            resource.get("applied_exclude_tags"),
            tool.get("applied_exclude_tags"),
            "{version} {flag}"
        );
    }
    let (paged, _) = read_json(c, &format!("{base}?limit=1&exclude_noise_candidates=true"));
    if let Some(next) = paged["next_uri"].as_str() {
        assert!(next.contains("exclude_noise_candidates=true"), "{next}");
    }

    // G: JPEG tiles by default, the lossless PNG on request; the body shape is the same.
    for mode in [
        json!({"mode":"single","frame_index":0}),
        json!({"mode":"contact_sheet","start_frame":0,"end_frame":5}),
    ] {
        let mut by_format = BTreeMap::new();
        for format in [None, Some("jpeg"), Some("png")] {
            let mut args = mode.clone();
            args["bundle_id"] = json!(id);
            args["include_images"] = json!(true);
            if let Some(format) = format {
                args["image_format"] = json!(format);
            }
            let r = c.result(
                "tools/call",
                json!({"name":"arb_inspect_frames","arguments":args}),
            );
            let image = r["content"]
                .as_array()
                .unwrap()
                .iter()
                .find(|b| b["type"] == "image")
                .cloned()
                .unwrap();
            let body = c.check_tool("arb_inspect_frames", &r);
            let data = image["data"].as_str().unwrap();
            let expected = format.unwrap_or("jpeg");
            assert_eq!(body["image_format"], expected, "{version}");
            assert_eq!(image["mimeType"], format!("image/{expected}"));
            assert!(data.starts_with(if expected == "jpeg" {
                "/9j/"
            } else {
                "iVBORw0KGgo"
            }));
            assert_eq!(
                body["image_bytes_len"].as_u64().unwrap(),
                u64::try_from(
                    data.len() / 4 * 3 - data.bytes().rev().take_while(|&b| b == b'=').count()
                )
                .unwrap()
            );
            assert!(body["image_width"].as_u64().unwrap() <= 1024);
            assert!(body["image_height"].as_u64().unwrap() <= 1024);
            assert!(body["png_path"].is_string() && body["png_bytes_len"].as_u64() > Some(0));
            if expected == "png" {
                assert_eq!(body["image_bytes_len"], body["png_bytes_len"]);
            }
            by_format.insert(format.unwrap_or("default"), body);
        }
        assert_eq!(
            by_format["default"]["image_bytes_len"],
            by_format["jpeg"]["image_bytes_len"]
        );
        // Both formats are measured for the same render; the fixture frames are tiny and flat,
        // so the realistic size reduction is asserted on screen-sized images in `arb-media`.
        assert!(by_format["jpeg"]["image_bytes_len"].as_u64() > Some(0));
        assert!(by_format["png"]["image_bytes_len"].as_u64() > Some(0));
    }
    let meta = c.tool(
        "arb_inspect_frames",
        json!({"bundle_id":id,"mode":"single","frame_index":0,"image_format":"png"}),
    );
    for key in [
        "image_format",
        "image_bytes_len",
        "image_width",
        "image_height",
    ] {
        assert_eq!(meta[key], Value::Null, "{key}");
    }
}

/// #591: overview taps and inspected frame taps name their coordinate systems, and the same tap
/// has the same video pixels in both tools. `tap_crop` is exact without images too.
fn tap_axes(c: &mut Client, id: &str) {
    let overview = c.tool("arb_timeline_overview", json!({"bundle_id":id}));
    let tap = &overview["taps"][0];
    assert_eq!(
        (&tap["x_display"], &tap["y_display"]),
        (&json!(32), &json!(32))
    );
    assert!(
        tap["x_video"].is_u64() && tap["offset_ms"].is_i64(),
        "{tap}"
    );
    let args = json!({"bundle_id":id,"mode":"tap_crop","tap_index":0});
    let meta = c.tool("arb_inspect_frames", args.clone());
    let frame_tap = &meta["frames"][0]["tap"];
    for key in ["x_video", "y_video", "x_display", "y_display"] {
        assert_eq!(frame_tap[key], tap[key], "{key}");
    }
    assert!(
        meta["tap_crop"].is_object(),
        "metadata-only tap_crop: {meta}"
    );
    let mut inline = args;
    inline["include_images"] = json!(true);
    let with = c.tool("arb_inspect_frames", inline);
    assert_eq!(with["tap_crop"], meta["tap_crop"]);
}

/// #563: the saved bundle's error view equals `arb_timeline_overview` with the same filters.
fn same_errors_as_overview(
    c: &mut Client,
    rpc: &mut RpcClient,
    checked: &Value,
    filters: &Value,
    max: u64,
) {
    // The shared table names which arguments correspond and which fields must be equal.
    let table: Value = serde_json::from_str(include_str!(
        "../../../../../docs/specs/mcp-tools-table.json"
    ))
    .unwrap();
    let parity = &table["investigationParity"];
    let saved = &checked["save"]["bundle_id"];
    let mut args = json!({"bundle_id":saved});
    for (save_arg, overview_arg) in parity["arguments"].as_object().unwrap() {
        let value = filters
            .get(save_arg)
            .cloned()
            .or_else(|| (save_arg == "max_errors").then(|| json!(max)));
        if let Some(value) = value {
            args[overview_arg.as_str().unwrap()] = value;
        }
    }
    let ov = c.tool("arb_timeline_overview", args);
    let mut expected_filter = ov["package_filter"].clone();
    if let Some(fields) = expected_filter
        .get_mut("applied_to")
        .and_then(Value::as_array_mut)
    {
        for field in fields {
            if *field == "error_log_highlights" {
                *field = json!("error_logs");
            }
        }
    }
    for (save_path, overview_path) in parity["fields"].as_object().unwrap() {
        let mine = checked
            .pointer(save_path)
            .unwrap_or_else(|| panic!("{save_path}"));
        let theirs = if save_path == "/package_filter" {
            Some(&expected_filter)
        } else {
            ov.pointer(overview_path.as_str().unwrap())
        };
        assert_eq!(Some(mine), theirs, "{save_path}");
    }
    let groups = &checked["error_logs"];
    assert_eq!(
        groups["returned_count"],
        json!(ov["error_log_highlights"].as_array().unwrap().len())
    );
    assert_eq!(
        groups["continuation"].is_null(),
        groups["has_more"] == false
    );
    assert_eq!(groups["raw_query"]["tool"], "arb_query_logs");
    assert_eq!(&groups["raw_query"]["arguments"]["bundle_id"], saved);
    let call = &groups["raw_query"];
    let name = call["tool"].as_str().unwrap();
    validate::validate(
        &c.schemas[name]["inputSchema"],
        &call["arguments"],
        "raw_query",
    )
    .unwrap();
    // W3B: the raw rows behind the groups use the same exclusion as the groups.
    assert_eq!(
        call["arguments"].get("exclude_tags"),
        filters.get("exclude_tags")
    );
    let page = c.tool(name, call["arguments"].clone());
    let levels: Vec<_> = page["logs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["level"].as_str().unwrap())
        .collect();
    assert_eq!(levels, ["E", "F"]);
    assert_eq!(page["total_matched"], groups["total_matched"]);
    assert_eq!(page["has_more"], false);
    // Excluding the tag of those rows (any case) leaves none of them.
    let mut hidden = call["arguments"].clone();
    hidden["exclude_tags"] = json!([page["logs"][0]["tag"].as_str().unwrap().to_uppercase()]);
    let none = c.tool(name, hidden);
    assert_eq!(
        (&none["total_matched"], &none["returned_count"]),
        (&json!(0), &json!(0))
    );
    let exact = c.tool(name, json!({"bundle_id":saved,"level":"E"}));
    assert_eq!(exact["total_matched"], 1);
    let summary = rpc
        .call("timeline.summary", json!({"bundle_id_or_path":saved}))
        .unwrap();
    assert_eq!(
        checked["summary"], summary,
        "summary is the daemon response verbatim"
    );
}

#[test]
fn screenshot_uses_the_current_gop_on_every_version() {
    use arb_adb::mock::{FaultScenarioBuilder, FaultStep};
    use arb_adb::scrcpy::{VideoPacket, VideoPacketKind, VideoSessionMeta};
    use arb_adb::wire::HeartbeatPayload;
    use arb_media::codec::{DecodedFrame, EncodeParams, OpenH264Backend, PixelFormat};

    let root = TempDir::new().unwrap();
    let paths = ArbPaths {
        data_dir: root.path().join("d"),
        runtime_dir: root.path().join("r"),
        cache_dir: root.path().join("c"),
    };
    let server = DaemonServer::start(DaemonConfig::new(paths.clone())).unwrap();
    let mut client = Client::open(&paths);
    let frames = (0..2)
        .map(|i| {
            let mut data = vec![80; 64 * 64 * 3 / 2];
            for row in 0..8 {
                let start = row * 64 + i * 8;
                data[start..start + 8].fill(200);
            }
            DecodedFrame {
                frame_index: u64::try_from(i).unwrap(),
                width: 64,
                height: 64,
                format: PixelFormat::Yuv420p,
                data,
            }
        })
        .collect::<Vec<_>>();
    let packets = OpenH264Backend::new()
        .encode_yuv420p_sequence(&frames, 30, FRAME_STEP_NS, EncodeParams::default())
        .unwrap();
    assert!(!packets[1].is_keyframe);
    let expected =
        OpenH264Backend::latest_png(packets.iter().map(|p| p.annex_b.as_slice()), (64, 64))
            .unwrap();
    let first = OpenH264Backend::latest_png([packets[0].annex_b.as_slice()], (64, 64)).unwrap();
    assert_ne!(expected, first);
    for version in ProtocolVersion::ALL {
        client.init(version.as_str());
        client.load_schemas();
        let now = arb_os::clock::sample_host_clock().unwrap();
        let mut source = FaultScenarioBuilder::new("recorded")
            .push(FaultStep::Heartbeat {
                pc_cont_ns: now.continuous_mono_ns,
                payload: HeartbeatPayload {
                    boottime_ns: now.continuous_mono_ns,
                    monotonic_ns: now.continuous_mono_ns,
                    realtime_ns: now.wall_epoch_ns,
                    streams: vec![],
                },
            })
            .push(FaultStep::VideoSession {
                pc_cont_ns: now.continuous_mono_ns,
                meta: VideoSessionMeta {
                    header_tag: 0,
                    width: 64,
                    height: 64,
                },
            });
        for p in &packets {
            source = source.push(FaultStep::VideoFrame {
                pc_cont_ns: now.continuous_mono_ns,
                packet: VideoPacket {
                    kind: if p.is_keyframe {
                        VideoPacketKind::Keyframe
                    } else {
                        VideoPacketKind::DeltaFrame
                    },
                    pts_us: u64::try_from(p.pts_ns / 1000).unwrap(),
                    data: p.annex_b.clone(),
                },
            });
        }
        server.ingest_device_source(&mut source.build()).unwrap();
        for source in ["auto", "capture"] {
            let path = root
                .path()
                .join(format!("{}-{source}.png", version.as_str()));
            let shot = client.tool(
                "arb_screenshot",
                json!({"source":source,"output_path":path}),
            );
            assert_eq!(shot["source"], "capture");
            assert!(shot["captured_at_utc"].as_str().unwrap().ends_with('Z'));
            assert_eq!(shot["serial"], "recorded");
            assert_eq!(shot["width"], 64);
            assert_eq!(shot["height"], 64);
            assert!(
                shot["frame_captured_at_utc"]
                    .as_str()
                    .unwrap()
                    .ends_with('Z')
            );
            assert!(shot["staleness_ms"].is_u64());
            assert!(shot.get("fallback_reason").is_none());
            assert_eq!(fs::read(path).unwrap(), expected);
        }
    }
}

/// W5b: every MCP surface (initialize, discovery, prompts, schemas, results, errors and
/// warnings) is English on every revision, and revisions with `structuredContent` carry the
/// body once: their frames are no larger than the `2024-11-05` frame plus a one-line summary.
#[test]
fn every_revision_is_english_and_new_revisions_carry_the_body_once() {
    let root = TempDir::new().unwrap();
    let paths = ArbPaths {
        data_dir: root.path().join("d"),
        runtime_dir: root.path().join("r"),
        cache_dir: root.path().join("c"),
    };
    let server = DaemonServer::start(DaemonConfig::new(paths.clone())).unwrap();
    server
        .ingest_device_source_with_mode(
            &mut FaultScenario::NormalFhd30.build(),
            CaptureMode::LogsOnly,
        )
        .unwrap();
    let bundle = seed_bundle_with_events(
        root.path(),
        root.path(),
        "english-wire",
        (100..140)
            .map(|seq| {
                let level = if seq % 5 == 0 { "E" } else { "I" };
                fixture_log(seq, level, "WireTag", &format!("wire row {seq}"))
            })
            .chain([fixture_log(
                141,
                "E",
                "AndroidRuntime",
                "FATAL EXCEPTION: main\nProcess: com.example.demo, PID: 42\njava.lang.IllegalStateException: test",
            )])
            .collect(),
        vec![],
    );
    let bundle = bundle.to_str().unwrap().to_owned();
    let mut frames: BTreeMap<&str, BTreeMap<String, usize>> = BTreeMap::new();
    for version in ProtocolVersion::ALL {
        let mut c = Client::open(&paths);
        let init = c.init(version.as_str());
        assert_english_surface(&init, "initialize");
        let instructions = init["instructions"].as_str().unwrap();
        assert!(
            (1_200..=1_600).contains(&instructions.len()),
            "{}",
            instructions.len()
        );
        let tools = c.result("tools/list", json!({}));
        assert_english_surface(&tools, "tools/list");
        // No surface text sends an agent to a tool that MCP no longer exposes.
        let prompts = c.result("prompts/list", json!({}));
        for removed in REMOVED_TOOLS {
            for (what, text) in [
                ("instructions", instructions.to_owned()),
                ("tools/list", tools.to_string()),
                ("prompts/list", prompts.to_string()),
            ] {
                assert!(!text.contains(removed), "{removed} in {what}");
            }
        }
        for tool in tools["tools"].as_array().unwrap() {
            let uri = format!("arb://schemas/{}", tool["name"].as_str().unwrap());
            let schema = c.result("resources/read", json!({ "uri": uri }));
            assert_english_surface(&schema, &uri);
        }
        for method in ["resources/list", "resources/templates/list", "prompts/list"] {
            let listed = c.result(method, json!({}));
            assert_english_surface(&listed, method);
        }
        for uri in ["arb://status", "arb://bundles"] {
            let read = c.result("resources/read", json!({ "uri": uri }));
            let document: Value =
                serde_json::from_str(read["contents"][0]["text"].as_str().unwrap()).unwrap();
            assert_english_surface(&document, uri);
        }
        for (name, args) in [
            ("investigate_crash", json!({})),
            (
                "investigate_crash",
                json!({"bundle_id":"b1","package":"com.example"}),
            ),
            (
                "triage_recent_bug",
                json!({"duration_secs":"30","keyword":"boom"}),
            ),
            ("export_evidence_clip", json!({"goal":"login failure"})),
            ("triage_recent_bug", json!({})),
        ] {
            let prompt = c.result("prompts/get", json!({"name":name,"arguments":args}));
            assert_english_surface(&prompt, name);
            for removed in REMOVED_TOOLS {
                assert!(!prompt.to_string().contains(removed), "{name}: {removed}");
            }
        }
        // Protocol and resource errors.
        for (method, params) in [
            ("prompts/get", json!({"name":"absent"})),
            (
                "resources/read",
                json!({"uri":"arb://bundles/absent/frame/x"}),
            ),
            ("resources/read", json!({"uri":"arb://schemas/absent"})),
            (
                "resources/read",
                json!({"uri":"arb://schemas/arb_gc_bundles"}),
            ),
            ("tools/call", json!({"name":"arb_status","task":{}})),
            (
                "tools/call",
                json!({"name":"arb_capture_start","arguments":{}}),
            ),
            ("tools/call", json!({"name":"arb_jobs","arguments":{}})),
            ("prompts/get", json!({"name":"safe_cleanup_review"})),
        ] {
            let response = c.request(method, params);
            assert_english_surface(&response, method);
        }
        // Tool errors: validation, daemon business errors and conflicts.
        for (tool, args) in [
            ("arb_query_logs", json!({"bundle_id":"x","limit":0})),
            (
                "arb_query_logs",
                json!({"bundle_id":"x","level":"E","min_level":"E"}),
            ),
            (
                "arb_inspect_frames",
                json!({"bundle_id":"x","mode":"single","frame_indices":[]}),
            ),
            ("arb_export_trim", json!({"bundle_id":"x"})),
            (
                "arb_timeline_overview",
                json!({"bundle_id":"absent-bundle"}),
            ),
            ("arb_screenshot", json!({"serial":"absent-device"})),
        ] {
            let r = c.result("tools/call", json!({"name":tool,"arguments":args}));
            assert_eq!(r["isError"], true, "{tool}: {r}");
            let body = tool_body(&r);
            assert_english_surface(&body, tool);
            for removed in REMOVED_TOOLS {
                assert!(
                    !body["hint"].as_str().unwrap().contains(removed),
                    "{tool}: {body}"
                );
            }
            if version.as_str() >= "2025-06-18" {
                let text = r["content"][0]["text"].as_str().unwrap();
                assert!(
                    text.starts_with(body["error_code"].as_str().unwrap()),
                    "{text}"
                );
                assert!(text.contains(" Hint: "), "{text}");
            }
        }
        // Results with daemon warnings (log shortfall, package_not_seen) and full log rows.
        let mut sizes = BTreeMap::new();
        for (i, (tool, args)) in [
            ("arb_inspect_frames", json!({"bundle_id":bundle,"mode":"contact_sheet","frame_indices":[0,1,2,3,4],"max_tiles":2})),
            ("arb_status", json!({})),
            ("arb_timeline_overview", json!({"bundle_id":bundle})),
            (
                "arb_timeline_overview",
                json!({"bundle_id":bundle,"package":"com.absent"}),
            ),
            (
                "arb_query_logs",
                json!({"bundle_id":bundle,"min_level":"E","fields":"full"}),
            ),
            ("arb_query_logs", json!({"bundle_id":bundle})),
            (
                "arb_save_and_inspect",
                json!({"duration_secs":60,"drain_timeout_ms":0,"logs_only":true}),
            ),
            (
                "arb_timeline_overview",
                json!({"bundle_id":bundle,"detail":"summary"}),
            ),
            (
                "arb_query_logs",
                json!({"bundle_id":bundle,"exclude_noise_candidates":true}),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let response = c.request("tools/call", json!({"name":tool,"arguments":args}));
            let r = &response["result"];
            assert_eq!(r["isError"], false, "{tool}: {r}");
            let body = tool_body(r);
            assert_english_surface(&body, tool);
            if tool == "arb_save_and_inspect" {
                assert_ne!(body["save"]["warning_codes"], json!([]), "{body}");
            }
            sizes.insert(format!("{i}:{tool}"), response.to_string().len());
        }
        frames.insert(version.as_str(), sizes);
    }
    let legacy = &frames["2024-11-05"];
    for version in ["2025-06-18", "2025-11-25"] {
        for (tool, &size) in &frames[version] {
            let base = legacy[tool];
            let permille = size * 1_000 / base;
            eprintln!("{tool}: 2024-11-05={base} B, {version}={size} B ({permille}/1000)");
            assert!(
                size * 100 <= base * 115,
                "{tool} {version}: {size} B vs {base} B ({permille}/1000)"
            );
        }
    }
}

/// A failed save whose pins fill the ring time window (D = 1 s) raises `ring_pin_pressure` in
/// `arb_status` on every revision, validated against that revision's `outputSchema`; once the
/// human discards the job the pins are released and the attention entry disappears.
#[test]
fn ring_pin_pressure_follows_failed_save_pins_on_every_version() {
    use arb_core::state::RingBudgetPolicy;
    use arbd::capture::FaultInjection;
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    const D_NS: u64 = 1_000_000_000;
    let root = TempDir::new().unwrap();
    let paths = ArbPaths {
        data_dir: root.path().join("d"),
        runtime_dir: root.path().join("r"),
        cache_dir: root.path().join("c"),
    };
    let faults = Arc::new(FaultInjection::default());
    let start = || {
        DaemonServer::start(
            DaemonConfig::new(paths.clone())
                .with_fault_injection(Arc::clone(&faults))
                .with_ring_policy(RingBudgetPolicy {
                    max_ring_duration_ns: D_NS,
                    ..RingBudgetPolicy::default()
                }),
        )
        .unwrap()
    };
    let mut server = start();
    server
        .ingest_device_source_with_mode(
            &mut FaultScenario::NormalFhd30.build(),
            CaptureMode::LogsOnly,
        )
        .unwrap();
    let mut rpc = RpcClient::connect_endpoint(&paths.ipc_endpoint()).unwrap();
    let pin_kinds = |body: &Value| {
        body["attention"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["kind"] == "ring_pin_pressure")
            .cloned()
            .collect::<Vec<_>>()
    };
    for version in ProtocolVersion::ALL {
        let mut c = Client::open(&paths);
        c.init(version.as_str());
        c.load_schemas();
        let before = c.tool("arb_status", json!({}));
        assert!(pin_kinds(&before).is_empty(), "{version:?}: {before}");
        assert_eq!(before["save"]["ring_pin_pressure"], false);

        faults.fail_complete_job_once.store(true, Ordering::Release);
        let failed = c.request(
            "tools/call",
            json!({"name":"arb_save","arguments":{"logs_only":true}}),
        );
        let failed = tool_body(&failed["result"]);
        assert_eq!(failed["error_code"], "FAILED_RETRYABLE", "{failed}");
        let job_id = failed["job"]["job_id"].clone();

        let raw = rpc.call("system.status", json!({})).unwrap();
        let pinned = raw["ring_pinned_secs"].as_u64().unwrap();
        assert!(raw["ring_pin_pressure"] == true, "{raw}");
        assert!(pinned >= 1, "pins cover at least D = 1 s: {raw}");
        let hot = c.tool("arb_status", json!({}));
        let entry = pin_kinds(&hot);
        assert_eq!(entry.len(), 1, "{hot}");
        assert_eq!(entry[0]["ring_pinned_secs"], pinned);
        assert_eq!(entry[0]["ring_unpinned_secs"], raw["ring_unpinned_secs"]);
        assert!(entry[0]["hint"].as_str().unwrap().contains("arb-cli jobs"));
        assert_eq!(hot["save"]["ring_pin_pressure"], true);
        assert_eq!(hot["save"]["ring_pinned_secs"], pinned);

        if version == *ProtocolVersion::ALL.last().unwrap() {
            drop(c);
            drop(rpc);
            server.shutdown();
            // A failed job survives in the catalog but its pin journal is missing.
            let journal = paths
                .data_dir
                .join("save_jobs")
                .join(format!("{}.json", job_id.as_str().unwrap()));
            std::fs::remove_file(journal).unwrap();
            server = start();
            rpc = RpcClient::connect_endpoint(&paths.ipc_endpoint()).unwrap();
            let recovered = rpc.call("system.status", json!({})).unwrap();
            assert_eq!(recovered["recovery"]["repinned_jobs"], 1);
            assert_eq!(recovered["ring_pin_pressure"], true);
            assert_eq!(recovered["ring_pinned_secs"], pinned);
            c = Client::open(&paths);
            c.init(version.as_str());
            c.load_schemas();
        }

        rpc.call("save.discard", json!({"job_id":job_id})).unwrap();
        let calm = c.tool("arb_status", json!({}));
        assert!(pin_kinds(&calm).is_empty(), "{version:?}: {calm}");
        assert_eq!(calm["save"]["ring_pin_pressure"], false);
        assert_eq!(calm["save"]["ring_pinned_secs"], 0);
    }
    drop(rpc);
    server.shutdown();
}

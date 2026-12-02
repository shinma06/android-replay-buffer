//! Bundle resources and investigation prompts exposed by the stdio session.
use std::fmt::Write as _;

use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Failure, McpServer, catalog, take_png};

const RESOURCES: &[(&str, &str)] = &[
    ("status", "Capture and daemon status"),
    ("bundles", "Saved bundle catalog"),
];
const TEMPLATES: &[(&str, &str)] = &[
    ("manifest", "Bundle manifest at save time"),
    ("screens", "Screen transitions"),
    ("crashes", "Crash markers"),
    (
        LOGS_TEMPLATE,
        "Logs (arb_query_logs compact rows; default 100 rows, up to 48 KB)",
    ),
    (
        "frame/{frame_index}",
        "Raw PNG ~300-850 KB base64 wire depending on resolution/complexity. arb_inspect_frames returns ONE composite JPEG (~70-200 KB wire for 5-8 tiles).",
    ),
];

/// RFC 6570 form-style query expansion: with no variables it is the plain `logs` URI (#586-D).
const LOGS_TEMPLATE: &str = "logs{?min_level,package,cursor,limit,exclude_noise_candidates}";
/// Rows per logs resource page when `limit` is omitted (the `arb_query_logs` default).
const LOGS_DEFAULT_LIMIT: u64 = 100;

/// Validated `arb://bundles/{id}/logs` query variables as `bundle.query_logs` parameters.
///
/// Every variable may appear once: `min_level` (`V`/`D`/`I`/`W`/`E`/`F`), `package` (non-blank),
/// `cursor` (a previous `next_cursor`), `limit` (`1..=500`) and `exclude_noise_candidates`
/// (`true`/`false`, as in `arb_query_logs`). Anything else is `-32602`.
fn log_query(query: Option<&str>) -> Result<serde_json::Map<String, Value>, Failure> {
    use super::project::logs::MAX_PAGE_ROWS;
    let mut params = serde_json::Map::new();
    let invalid = |field: &str, got: &str, cause: &str| {
        let mut failure = Failure::invalid(format!("invalid logs resource {field}: {cause}"));
        failure.detail = Some(json!({"details": {"field": field, "got": got}}));
        failure.hint = Some(format!(
            "Use arb://bundles/{{bundle_id}}/{LOGS_TEMPLATE} with min_level V/D/I/W/E/F, limit 1..={MAX_PAGE_ROWS}, cursor = a previous next_cursor and exclude_noise_candidates true/false."
        ));
        failure
    };
    for pair in query
        .unwrap_or_default()
        .split('&')
        .filter(|p| !p.is_empty())
    {
        let (raw_key, raw_value) = pair.split_once('=').unwrap_or((pair, ""));
        let Some(key) = query_component(raw_key) else {
            return Err(invalid("query", pair, "bad percent-encoding"));
        };
        let Some(value) = query_component(raw_value) else {
            return Err(invalid(&key, raw_value, "bad percent-encoding"));
        };
        let parsed = match key.as_str() {
            "min_level" if matches!(value.as_str(), "V" | "D" | "I" | "W" | "E" | "F") => {
                json!(value)
            }
            "package" if !value.trim().is_empty() => json!(value.trim()),
            "cursor" if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) => {
                json!(value)
            }
            "limit" => match value.parse::<u64>() {
                Ok(n) if (1..=MAX_PAGE_ROWS).contains(&n) => json!(n),
                _ => {
                    return Err(invalid(
                        "limit",
                        &value,
                        &format!("expected an integer in 1..={MAX_PAGE_ROWS}"),
                    ));
                }
            },
            "exclude_noise_candidates" if matches!(value.as_str(), "true" | "false") => {
                json!(value == "true")
            }
            "min_level" | "package" | "cursor" | "exclude_noise_candidates" => {
                return Err(invalid(&key, &value, "bad value"));
            }
            _ => return Err(invalid(&key, &value, "unknown variable")),
        };
        if params.insert(key.clone(), parsed).is_some() {
            return Err(invalid(&key, &value, "variable given twice"));
        }
    }
    Ok(params)
}

/// One form-encoded query component, decoded strictly like a path segment: `+` is a space,
/// every `%` is followed by two hex digits and the bytes are UTF-8. `None` otherwise.
fn query_component(raw: &str) -> Option<String> {
    let mut bytes = raw.bytes();
    let mut out = Vec::with_capacity(raw.len());
    while let Some(b) = bytes.next() {
        out.push(match b {
            b'+' => b' ',
            b'%' => {
                let mut hex = || bytes.next().and_then(|x| char::from(x).to_digit(16));
                let (hi, lo) = (hex()?, hex()?);
                u8::try_from(hi * 16 + lo).ok()?
            }
            other => other,
        });
    }
    String::from_utf8(out).ok()
}

/// The same resource URI with `cursor` set to `next`, the other variables kept in order.
fn next_logs_uri(base: &str, params: &serde_json::Map<String, Value>, next: &str) -> String {
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    for key in ["min_level", "package", "limit", "exclude_noise_candidates"] {
        match params.get(key) {
            Some(Value::String(v)) => {
                query.append_pair(key, v);
            }
            Some(v @ (Value::Number(_) | Value::Bool(_))) => {
                query.append_pair(key, &v.to_string());
            }
            _ => {}
        }
    }
    query.append_pair("cursor", next);
    format!("{base}?{}", query.finish())
}

/// The logs resource document: exactly the `arb_query_logs` page projection (same rows, count,
/// cursor and 48 KB split), plus `next_uri`, which is not counted in the byte budget so the
/// resource and the tool never page differently.
pub(super) fn logs_resource_body(
    page: Value,
    base: &str,
    variables: &serde_json::Map<String, Value>,
) -> Value {
    let mut body = super::project::logs::project(
        page,
        super::project::logs::Fields::Compact,
        super::project::time::Zone::UTC,
    );
    let next = body["next_cursor"]
        .as_str()
        .filter(|_| body["has_more"] == true)
        .map(|next| next_logs_uri(base, variables, next));
    body["next_uri"] = json!(next);
    body
}

/// Every `resource_link` a tool emits is readable here; other `file://` URIs (MP4 exports,
/// bundle directories) are local output paths, not resources.
const UNREADABLE_FILE_URI: &str = "Only PNG file URIs issued by arb_screenshot or arb_export_frame_png in this session are readable via resources/read. MP4 videos and bundle directories are local files\u{2014}use their path directly or inspect frames with arb_inspect_frames.";

/// Each listed tool's complete `outputSchema` for the negotiated version, read on demand.
const SCHEMA_TEMPLATE: &str = "arb://schemas/{tool}";
const SCHEMA_PREFIX: &str = "arb://schemas/";
const SCHEMA_MIME: &str = "application/schema+json";

fn mime(kind: &str) -> &'static str {
    if kind.starts_with("frame/") {
        "image/png"
    } else {
        "application/json"
    }
}

fn encode_segment(id: &str) -> String {
    let mut encoded = String::new();
    for byte in id.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            write!(encoded, "%{byte:02X}").expect("writing to String");
        }
    }
    encoded
}

fn decode_segment(segment: &str) -> Result<String, Failure> {
    let mut bytes = segment.bytes();
    let mut out = Vec::new();
    while let Some(b) = bytes.next() {
        if b == b'%' {
            let mut hex = || {
                bytes
                    .next()
                    .and_then(|x| char::from(x).to_digit(16))
                    .and_then(|x| u8::try_from(x).ok())
                    .ok_or_else(|| Failure::invalid("invalid URI escape"))
            };
            out.push((hex()? << 4) | hex()?);
        } else if b.is_ascii_alphanumeric() || b"-._~".contains(&b) {
            out.push(b);
        } else {
            return Err(Failure::invalid("invalid URI character"));
        }
    }
    let id = String::from_utf8(out).map_err(|_| Failure::invalid("URI must be UTF-8"))?;
    if id.is_empty()
        || matches!(id.as_str(), "." | "..")
        || id.contains(['/', '\\', ':'])
        || id.chars().any(char::is_control)
    {
        return Err(Failure::invalid("invalid bundle_id"));
    }
    Ok(id)
}

#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ResourceLink {
    uri: String,
    name: String,
    mime_type: &'static str,
}
impl ResourceLink {
    /// A PNG this session wrote; [`McpServer::remember_png`] makes it readable.
    pub(super) fn png(path: &std::path::Path, uri: url::Url) -> Self {
        Self {
            uri: uri.into(),
            name: path
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned(),
            mime_type: "image/png",
        }
    }

    pub(super) fn block(&self) -> Value {
        let mut block = json!(self);
        block["type"] = json!("resource_link");
        block
    }
}
pub(super) fn bundle_link(id: &Value, kind: &str) -> ResourceLink {
    let id = id.as_str().unwrap_or_default();
    ResourceLink {
        uri: format!("arb://bundles/{}/{kind}", encode_segment(id)),
        name: format!("{id}/{kind}"),
        mime_type: mime(kind),
    }
}

fn prompts() -> Value {
    json!([
        {"name":"investigate_crash","description":"Investigate a crash in a saved bundle","arguments":[{"name":"package","description":"Target package (string)","required":false},{"name":"bundle_id","description":"Bundle ID to investigate (string)","required":false}]},
        {"name":"triage_recent_bug","description":"Save and investigate the bug that just happened","arguments":[{"name":"package","description":"Target package (string)","required":false},{"name":"duration_secs","description":DURATION_SECS_FORMAT,"required":false},{"name":"keyword","description":"Log search keyword (string)","required":false}]},
        {"name":"export_evidence_clip","description":"Find a span in a saved bundle, verify its boundaries and export an exact MP4 clip or PNG frame","arguments":[{"name":"bundle_id","description":"Bundle ID to export from (string)","required":false},{"name":"goal","description":"What the clip must show (string)","required":false}]}
    ])
}

/// `duration_secs` of `triage_recent_bug`: MCP prompt arguments are strings, and a JSON integer
/// is accepted too.
const DURATION_SECS_FORMAT: &str =
    "Seconds to save (5..600, string or integer, e.g. \"30\"; default 60)";
const DURATION_SECS: std::ops::RangeInclusive<u64> = 5..=600;

/// Validates `prompts/get` arguments against the prompt's declared names and returns them as
/// strings. `duration_secs` takes a JSON string or integer in 5..=600; every other argument is a
/// string. Anything else is a `-32602` naming the argument and its expected type.
fn prompt_arguments(def: &Value, given: Option<&Value>) -> Result<Value, Failure> {
    let declared: Vec<&str> = def["arguments"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|a| a["name"].as_str())
        .collect();
    let mut out = serde_json::Map::new();
    let Some(given) = given.filter(|g| !g.is_null()) else {
        return Ok(Value::Object(out));
    };
    let given = given
        .as_object()
        .ok_or("prompt arguments must be an object of strings")?;
    for (key, value) in given {
        if !declared.contains(&key.as_str()) {
            return Err(Failure::invalid(format!(
                "unknown prompt argument {key}: {} accepts {}",
                def["name"].as_str().unwrap_or_default(),
                declared.join(", ")
            )));
        }
        let text = if key == "duration_secs" {
            let secs = match value {
                Value::String(text) => text.trim().parse::<u64>().ok(),
                Value::Number(n) => n.as_u64(),
                _ => None,
            };
            secs.filter(|v| DURATION_SECS.contains(v))
                .ok_or_else(|| {
                    Failure::invalid(format!(
                        "duration_secs must be an integer between 5 and 600 (JSON string or integer, e.g. \"30\"); got {value}."
                    ))
                })?
                .to_string()
        } else {
            let text = value.as_str().ok_or_else(|| {
                Failure::invalid(format!(
                    "prompt argument {key} must be a string; got {value}."
                ))
            })?;
            if text.trim().is_empty() {
                return Err(Failure::invalid(format!(
                    "prompt argument {key} must be a non-empty string; omit it instead."
                )));
            }
            text.to_owned()
        };
        out.insert(key.clone(), Value::String(text));
    }
    Ok(Value::Object(out))
}

/// Where an agent finds evidence without changing the human's recording: the crash autosave,
/// then a fresh save of the live or retained buffer, else a saved bundle or the human.
const FIND_BUNDLE: &str = "Call arb_status({}). Use crash_autosave.last_bundle_id if set; otherwise pick a bundle with arb_list_bundles({}). If there is none and capture.buffer.can_save is false, ask the human to enable recording (Android Studio, arb-tray or arb-cli) and reproduce it.";

fn investigate_crash(args: &Value) -> String {
    let id = args["bundle_id"].as_str().unwrap_or("<bundle_id>");
    let prefix = if args["bundle_id"].is_null() {
        format!("0. {FIND_BUNDLE}\n")
    } else {
        String::new()
    };
    let mut overview = json!({"bundle_id":id,"max_error_logs":20});
    if let Some(package) = args["package"].as_str() {
        overview["package"] = json!(package);
    }
    let frame = json!({"bundle_id":id,"mode":"single","frame_index":45});
    let logs =
        json!({"bundle_id":id,"start_frame":15,"end_frame":45,"min_level":"W","fields":"compact"});
    format!(
        "{prefix}1. Call arb_timeline_overview({overview}).\n2. Read crashes[0] stack_top, first_app_frame, caused_by, and process_events.\n3. Open the frame at frame_index_hint, e.g. (hint=45) arb_inspect_frames({frame}).\n4. Read the logs before it with arb_query_logs({logs}): start = max(0, hint-30), end = hint. Without a hint, pick a frame from screens."
    )
}

fn triage_recent_bug(args: &Value) -> Result<String, Failure> {
    let mut save = json!({"duration_secs":60});
    if let Some(package) = args["package"].as_str() {
        save["package"] = json!(package);
    }
    if let Some(secs) = args["duration_secs"].as_str() {
        let secs = secs
            .parse::<u64>()
            .ok()
            .filter(|v| DURATION_SECS.contains(v))
            .ok_or("duration_secs must be an integer between 5 and 600")?;
        save["duration_secs"] = json!(secs);
    }
    let mut logs = json!({"bundle_id":"<bundle_id>","start_frame":15,"end_frame":45,"min_level":"W","fields":"compact"});
    if let Some(word) = args["keyword"].as_str() {
        logs["keyword"] = json!(word);
    }
    Ok(format!(
        "1. Call arb_status({{}}). If crash_autosave.last_bundle_id is set, investigate it with arb_timeline_overview first. If capture.buffer.can_save is false, ask the human to enable recording (Android Studio, arb-tray or arb-cli) and reproduce the bug, or inspect saved bundles with arb_list_bundles({{}}).\n2. Save with arb_save_and_inspect({save}) (add \"detail\":\"summary\" for a compact first view) and read save.warning_codes.\n3. Pick a frame from crashes, process_events, screens, taps or injected_inputs (e.g. 45), then compare screen and logs with arb_inspect_frames({{\"bundle_id\":\"<bundle_id>\",\"mode\":\"single\",\"frame_index\":45}}) and arb_query_logs({logs})."
    ))
}

fn export_evidence_clip(args: &Value) -> String {
    let id = args["bundle_id"].as_str().unwrap_or("<bundle_id>");
    let mut text = String::new();
    if let Some(goal) = args["goal"].as_str() {
        let _ = writeln!(text, "Goal: {goal}");
    }
    if args["bundle_id"].is_null() {
        let _ = writeln!(text, "0. {FIND_BUNDLE}");
    }
    let overview = json!({"bundle_id":id,"detail":"summary"});
    let sheet = json!({"bundle_id":id,"mode":"contact_sheet","start_frame":"<in>","end_frame":"<out>","include_images":false});
    let trim =
        json!({"bundle_id":id,"in_frame_index":"<in>","out_frame_index":"<out>","burn_taps":true});
    let png = json!({"bundle_id":id,"frame_index":"<n>","output_dir":"<dir>"});
    let _ = write!(
        text,
        "1. Find the span with arb_timeline_overview({overview}): crashes, process_events, screens and taps give frame indices.\n2. Check the candidate frames with arb_inspect_frames({sheet}); repeat with include_images:true for ONE composite JPEG and verify visually that the first and last tiles bound the evidence.\n3. Export the clip with arb_export_trim({trim}) (or in_time_ns/out_time_ns from the frames' offset_ns for exact time; output_path or dest_dir for the destination). Read encoding_mode, source_frame_count and exported_frame_count.\n4. For a still, use arb_export_frame_png({png}). Exports never modify the source bundle."
    );
    text
}

fn prompt_get(p: &Value) -> Result<Value, Failure> {
    let name = p["name"].as_str().ok_or("prompt name is required")?;
    let defs = prompts();
    let def = defs
        .as_array()
        .and_then(|defs| defs.iter().find(|d| d["name"] == name))
        .ok_or_else(|| {
            Failure::invalid(
                super::boundary::removed_prompt(name).map_or_else(
                    || format!("unknown prompt {name}: use investigate_crash, triage_recent_bug or export_evidence_clip"),
                    str::to_owned,
                ),
            )
        })?;
    let args = &prompt_arguments(def, p.get("arguments"))?;
    let guide = match name {
        "investigate_crash" => investigate_crash(args),
        "triage_recent_bug" => triage_recent_bug(args)?,
        "export_evidence_clip" => export_evidence_clip(args),
        other => return Err(Failure::invalid(format!("unknown prompt {other}"))),
    };
    Ok(
        json!({"description":def["description"],"messages":[{"role":"user","content":{"type":"text","text":guide}}]}),
    )
}

impl McpServer {
    pub(super) fn resource_request(&mut self, method: &str, p: &Value) -> Result<Value, Failure> {
        match method {
            "resources/list" => Ok(
                json!({"resources":RESOURCES.iter().map(|(key,label)|json!({"uri":format!("arb://{key}"),"name":key,"description":label,"mimeType":"application/json"})).collect::<Vec<_>>()}),
            ),
            "resources/templates/list" => {
                let mut templates: Vec<_> = TEMPLATES.iter().map(|(key,label)|json!({"uriTemplate":format!("arb://bundles/{{bundle_id}}/{key}"),"name":key,"description":label,"mimeType":mime(key)})).collect();
                templates.push(json!({"uriTemplate":SCHEMA_TEMPLATE,"name":"schema","description":"Tool outputSchema for the negotiated version","mimeType":SCHEMA_MIME}));
                Ok(json!({ "resourceTemplates": templates }))
            }
            "resources/read" => self.read_resource(p["uri"].as_str().ok_or("uri is required")?),
            "prompts/list" => Ok(json!({"prompts":prompts()})),
            "prompts/get" => prompt_get(p),
            "completion/complete" => self.complete(p),
            _ => Err(Failure::invalid("unknown operation")),
        }
    }

    fn complete(&mut self, p: &Value) -> Result<Value, Failure> {
        let arg = p["argument"]["name"]
            .as_str()
            .ok_or("argument.name is required")?;
        let prefix = p["argument"]["value"]
            .as_str()
            .ok_or("argument.value is required")?;
        let r = &p["ref"];
        let supported = match r["type"].as_str() {
            Some("ref/prompt") => {
                let defs = prompts();
                let def = defs
                    .as_array()
                    .and_then(|a| a.iter().find(|d| d["name"] == r["name"]))
                    .ok_or("unknown prompt")?;
                def["arguments"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|d| d["name"] == arg))
            }
            Some("ref/resource") if r["uri"] == SCHEMA_TEMPLATE => {
                if arg != "tool" {
                    return Err(Failure::invalid("unknown completion argument"));
                }
                let names: Vec<_> = self
                    .tool_names()
                    .filter(|name| name.starts_with(prefix))
                    .map(str::to_owned)
                    .collect();
                let total = names.len();
                return Ok(json!({"completion":{"values":names,"total":total,"hasMore":false}}));
            }
            Some("ref/resource") => {
                let path = r["uri"]
                    .as_str()
                    .and_then(|s| s.strip_prefix("arb://bundles/{bundle_id}/"))
                    .map(|s| if s == "logs" { LOGS_TEMPLATE } else { s })
                    .filter(|s| TEMPLATES.iter().any(|(key, _)| key == s))
                    .ok_or("unknown URI template")?;
                arg == "bundle_id"
                    || (arg == "package" && path == LOGS_TEMPLATE)
                    || (arg == "frame_index" && path.starts_with("frame/"))
            }
            _ => return Err(Failure::invalid("unknown completion reference")),
        };
        if !supported {
            return Err(Failure::invalid("unknown completion argument"));
        }
        if arg == "package" {
            return self.complete_package(p["context"]["arguments"]["bundle_id"].as_str(), prefix);
        }
        let mut values = Vec::new();
        let mut total = 0;
        if arg == "bundle_id" {
            let result = self.call_daemon("bundle.list", &json!({}))?;
            for id in result["bundles"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v["bundle_id"].as_str())
                .filter(|id| id.starts_with(prefix))
            {
                if values.len() < 100 {
                    values.push(id.to_owned());
                }
                total += 1;
            }
        }
        Ok(json!({"completion":{"values":values,"total":total,"hasMore":total>values.len()}}))
    }

    fn complete_package(&mut self, bundle: Option<&str>, prefix: &str) -> Result<Value, Failure> {
        let ids = if let Some(id) = bundle {
            vec![
                self.external_bundles
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| id.to_owned()),
            ]
        } else {
            let catalog = self.call_daemon("bundle.list", &json!({"state":"active"}))?;
            catalog["bundles"]
                .as_array()
                .into_iter()
                .flatten()
                .rev()
                .filter(|row| row["disk_state"] == "present")
                .filter_map(|row| row["bundle_id"].as_str())
                .take(3)
                .map(str::to_owned)
                .collect()
        };
        let mut packages = std::collections::BTreeSet::new();
        for id in ids {
            let manifest = self.call_daemon("bundle.manifest", &json!({"bundle_id_or_path":id}))?;
            let initial = manifest.pointer("/streams/logcat/initial_screen/component/package_name");
            packages.extend(
                manifest["app_logs"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .map(|r| &r["package_name"])
                    .chain(initial)
                    .filter_map(Value::as_str)
                    .filter(|s| s.starts_with(prefix))
                    .map(str::to_owned),
            );
        }
        let total = packages.len();
        let values: Vec<_> = packages.into_iter().take(100).collect();
        Ok(json!({"completion":{"values":values,"total":total,"hasMore":total>values.len()}}))
    }

    // An explicit filesystem target can be inspected before it enters the catalog.
    // Keep only caller-supplied paths and never interpret a URI segment as a path.
    pub(super) fn frame_resource_id(&mut self, target: &str, id: &Value) -> Result<Value, Failure> {
        if !std::path::Path::new(target).is_absolute() {
            return Ok(id.clone());
        }
        let key = format!("external-{:x}", Sha256::digest(target.as_bytes()));
        if self.external_bundles.len() >= 256 && !self.external_bundles.contains_key(&key) {
            return Err(Failure::new(
                -32002,
                "CONFLICT",
                "Too many external bundle references. Register the bundle in the catalog.",
            ));
        }
        self.external_bundles.insert(key.clone(), target.to_owned());
        Ok(json!(key))
    }

    pub(super) fn remember_png(&mut self, uri: &url::Url, digest: &str) {
        self.issued_pngs.retain(|(old, _)| old != uri);
        if self.issued_pngs.len() >= 256 {
            self.issued_pngs.pop_front();
        }
        self.issued_pngs.push_back((uri.clone(), digest.to_owned()));
    }

    pub(super) fn tool_names(&self) -> impl Iterator<Item = &'static str> {
        catalog::listed(self.version)
            .iter()
            .filter_map(|tool| tool["name"].as_str())
    }

    /// `arb://schemas/<tool>` names exactly one listed tool; anything else is invalid.
    fn read_schema(&self, uri: &str, name: &str) -> Result<Value, Failure> {
        let schema = self
            .tool_names()
            .find(|known| *known == name)
            .and_then(|known| catalog::tool_output_schema(self.version, known))
            .ok_or_else(|| {
                Failure::invalid(super::boundary::removed_tool(name).unwrap_or_else(|| {
                    format!("{SCHEMA_PREFIX}<tool> needs a tool name from tools/list: {uri}")
                }))
            })?;
        Ok(json!({"contents":[{"uri":uri,"mimeType":SCHEMA_MIME,"text":schema.to_string()}]}))
    }

    /// `arb://bundles/{id}/logs{?min_level,package,cursor,limit,exclude_noise_candidates}`: the
    /// `arb_query_logs` page for the same variables (main timeline, compact rows, 100 rows and
    /// 48 KB by default). A page with more rows names the next one in `next_uri`.
    fn read_logs(&mut self, uri: &str, id: &str, query: Option<&str>) -> Result<Value, Failure> {
        let variables = log_query(query)?;
        let mut params = variables.clone();
        let applied = self
            .noise_exclusions(id, &mut params)
            .map_err(|e| resource_error(e, uri))?;
        params.insert("bundle_id_or_path".into(), json!(id));
        params.entry("limit").or_insert(json!(LOGS_DEFAULT_LIMIT));
        params.insert("bucket".into(), json!("main"));
        let page = self
            .call_daemon("bundle.query_logs", &Value::Object(params))
            .map_err(|e| resource_error(e, uri))?;
        let mut body = logs_resource_body(page, uri.split('?').next().unwrap_or(uri), &variables);
        if let Some(tags) = applied {
            body["applied_exclude_tags"] = json!(tags);
        }
        let package = super::tools::inspect::package_arg(&variables);
        self.warn_package_not_seen(id, package.as_deref(), &mut body)
            .map_err(|e| resource_error(e, uri))?;
        super::english::project(&mut body);
        Ok(json!({"contents":[{"uri":uri,"mimeType":"application/json","text":body.to_string()}]}))
    }

    fn read_resource(&mut self, uri: &str) -> Result<Value, Failure> {
        if let Some(name) = uri.strip_prefix(SCHEMA_PREFIX) {
            return self.read_schema(uri, name);
        }
        let mut response = match uri {
            uri if uri.starts_with("file:") => {
                // Only PNGs this session wrote (arb_screenshot, arb_export_frame_png) can reach
                // the filesystem, and only with the bytes it wrote.
                let (issued, digest) = self
                    .issued_pngs
                    .iter()
                    .find(|(issued, _)| issued.as_str() == uri)
                    .ok_or_else(|| Failure::invalid(UNREADABLE_FILE_URI))?;
                let blob = issued
                    .to_file_path()
                    .ok()
                    .and_then(|path| screenshot_blob(&path, digest))
                    .ok_or_else(|| {
                        Failure::new(
                            -32002,
                            "RESOURCE_NOT_FOUND",
                            "The issued PNG was not found or has changed since it was written.",
                        )
                    })?;
                return Ok(json!({"contents":[{"uri":uri,"mimeType":"image/png","blob":blob}]}));
            }
            "arb://status" => self.call_daemon("system.status", &json!({}))?,
            "arb://bundles" => self.call_daemon("bundle.list", &json!({}))?,
            _ => {
                let (id, kind) = uri
                    .strip_prefix("arb://bundles/")
                    .and_then(|s| s.split_once('/'))
                    .ok_or("invalid resource URI")?;
                let (kind, query) = match kind.split_once('?') {
                    Some((kind, query)) => (kind, Some(query)),
                    None => (kind, None),
                };
                if query.is_some() && kind != "logs" {
                    return Err(Failure::invalid(format!(
                        "Only the logs resource accepts a query: {uri}"
                    )));
                }
                let id = decode_segment(id)?;
                let id = self.external_bundles.get(&id).cloned().unwrap_or(id);
                let target = json!({"bundle_id_or_path":id});
                let method = match kind {
                    "manifest" => "bundle.manifest",
                    "screens" => "timeline.screens",
                    "crashes" => "timeline.crashes",
                    "logs" => return self.read_logs(uri, &id, query),
                    _ => {
                        let digits = kind
                            .strip_prefix("frame/")
                            .filter(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()))
                            .ok_or("invalid frame URI")?;
                        let i = digits
                            .parse::<u64>()
                            .map_err(|_| Failure::invalid("frame index is out of range"))?;
                        let mut frame = match self.call_daemon(
                            "media.inspect_frames",
                            &json!({"bundle_id":id,"mode":"single","frame_index":i}),
                        ) {
                            Ok(frame) => frame,
                            Err(error) => {
                                // Legacy media RPCs use a single code for out-of-range and codec errors.
                                if matches!(error.rpc_code, -32004 | -32602)
                                    && self.call_daemon("timeline.summary", &target)?["frame_count"]
                                        .as_u64()
                                        .is_some_and(|n| i >= n)
                                {
                                    return Err(Failure::new(
                                        -32002,
                                        "RESOURCE_NOT_FOUND",
                                        format!("frame not found: {uri}"),
                                    ));
                                }
                                return Err(resource_error(error, uri));
                            }
                        };
                        let blob = take_png(&mut frame)?;
                        return Ok(
                            json!({"contents":[{"uri":uri,"mimeType":"image/png","blob":blob}]}),
                        );
                    }
                };
                self.call_daemon(method, &target)
                    .map_err(|e| resource_error(e, uri))?
            }
        };
        super::english::project(&mut response);
        Ok(
            json!({"contents":[{"uri":uri,"mimeType":"application/json","text":response.to_string()}]}),
        )
    }
}
/// SHA-256 of a PNG this session just wrote, within the readable size limit.
pub(super) fn png_digest(path: &std::path::Path) -> Option<String> {
    use arb_core::analytics::MAX_SCREENSHOT_BYTES;
    let bytes = std::fs::read(path).ok()?;
    (bytes.len() <= MAX_SCREENSHOT_BYTES).then(|| format!("{:x}", Sha256::digest(&bytes)))
}

/// Only publish the bytes whose hash the daemon computed when it saved this screenshot.
pub(super) fn screenshot_blob(path: &std::path::Path, digest: &str) -> Option<String> {
    use arb_core::analytics::MAX_SCREENSHOT_BYTES;
    use std::{fs, io::Read};
    if !fs::symlink_metadata(path).ok()?.is_file() {
        return None;
    }
    let file = fs::File::open(path).ok()?;
    let mut bytes = Vec::new();
    file.take(u64::try_from(MAX_SCREENSHOT_BYTES + 1).ok()?)
        .read_to_end(&mut bytes)
        .ok()?;
    (bytes.len() <= MAX_SCREENSHOT_BYTES && format!("{:x}", Sha256::digest(&bytes)) == digest)
        .then(|| arb_core::base64_encode(&bytes))
}

fn resource_error(e: Failure, uri: &str) -> Failure {
    if e.label == "BUNDLE_NOT_FOUND" {
        Failure::new(
            -32002,
            "RESOURCE_NOT_FOUND",
            format!("resource not found: {uri}"),
        )
    } else {
        e
    }
}

#[cfg(test)]
mod tests {
    use super::{LOGS_TEMPLATE, log_query, next_logs_uri};
    use serde_json::json;

    #[test]
    fn logs_query_variables_become_query_logs_parameters() {
        assert_eq!(log_query(None).unwrap(), serde_json::Map::new());
        assert_eq!(log_query(Some("")).unwrap(), serde_json::Map::new());
        let params = log_query(Some(
            "min_level=E&package=+com.example.app+&cursor=41&limit=500&exclude_noise_candidates=true",
        ))
        .unwrap();
        assert_eq!(
            serde_json::Value::Object(params.clone()),
            json!({"min_level":"E","package":"com.example.app","cursor":"41","limit":500,"exclude_noise_candidates":true})
        );
        assert_eq!(
            next_logs_uri("arb://bundles/b1/logs", &params, "99"),
            "arb://bundles/b1/logs?min_level=E&package=com.example.app&limit=500&exclude_noise_candidates=true&cursor=99"
        );
        // Percent-encoded package names decode like any form value.
        assert_eq!(
            log_query(Some("package=com.example%2Eapp")).unwrap()["package"],
            "com.example.app"
        );
    }

    /// Round 8 (E2): `duration_secs` takes the natural JSON integer as well as the MCP string, and
    /// a bad value names the expected type and range.
    #[test]
    fn prompt_duration_secs_accepts_strings_and_integers() {
        let get = |arguments: serde_json::Value| {
            super::prompt_get(&json!({"name":"triage_recent_bug","arguments":arguments}))
        };
        for given in [json!(30), json!("30"), json!(" 30 ")] {
            let text =
                get(json!({"duration_secs":given})).unwrap()["messages"][0]["content"]["text"]
                    .as_str()
                    .unwrap()
                    .to_owned();
            assert!(text.contains(r#""duration_secs":30"#), "{given}: {text}");
        }
        for bad in [
            json!(0),
            json!(999),
            json!(-5),
            json!(3.5),
            json!("abc"),
            json!("4"),
            json!({"secs":30}),
            json!([30]),
            json!(null),
        ] {
            let failure = get(json!({"duration_secs":bad})).unwrap_err();
            assert_eq!(failure.rpc_code, -32602, "{bad}");
            assert!(
                failure.message.starts_with(
                    "duration_secs must be an integer between 5 and 600 (JSON string or integer, e.g. \"30\")"
                ),
                "{bad}: {}",
                failure.message
            );
        }
        for (prompt, key) in [
            ("investigate_crash", "bundle_id"),
            ("investigate_crash", "package"),
            ("triage_recent_bug", "package"),
            ("triage_recent_bug", "keyword"),
            ("export_evidence_clip", "bundle_id"),
            ("export_evidence_clip", "goal"),
        ] {
            for blank in ["", "  "] {
                let failure =
                    super::prompt_get(&json!({"name":prompt,"arguments":{key:blank}})).unwrap_err();
                assert_eq!(failure.rpc_code, -32602, "{prompt} {key}");
                assert_eq!(
                    failure.message,
                    format!("prompt argument {key} must be a non-empty string; omit it instead."),
                );
            }
        }
        let typed = get(json!({"keyword":7})).unwrap_err();
        assert_eq!(
            typed.message,
            "prompt argument keyword must be a string; got 7."
        );
        let unknown = get(json!({"secs":"30"})).unwrap_err();
        assert!(
            unknown.message.contains("package, duration_secs, keyword"),
            "{}",
            unknown.message
        );
        let listed = super::prompts();
        let format = &listed[1]["arguments"][1]["description"];
        assert_eq!(format, super::DURATION_SECS_FORMAT);
    }

    #[test]
    fn invalid_logs_query_variables_are_rejected_with_the_field() {
        for (query, field) in [
            ("limit=0", "limit"),
            ("limit=501", "limit"),
            ("limit=ten", "limit"),
            ("limit=1&limit=2", "limit"),
            ("min_level=e", "min_level"),
            ("min_level=ERROR", "min_level"),
            ("package=%20", "package"),
            ("cursor=abc", "cursor"),
            ("cursor=", "cursor"),
            ("level=E", "level"),
            ("bucket=all", "bucket"),
            ("package=%FF", "package"),
            ("package=com.example%ZZ", "package"),
            ("package=com.example%2", "package"),
            ("min_level=%E", "min_level"),
            ("cursor=4%31%", "cursor"),
            ("%FFlimit=1", "query"),
            ("exclude_noise_candidates=yes", "exclude_noise_candidates"),
            ("exclude_noise_candidates=", "exclude_noise_candidates"),
        ] {
            let failure = log_query(Some(query)).unwrap_err();
            assert_eq!(failure.rpc_code, -32602, "{query}");
            assert_eq!(
                failure.detail.unwrap()["details"]["field"],
                field,
                "{query}"
            );
            assert!(failure.hint.unwrap().contains(LOGS_TEMPLATE), "{query}");
        }
    }
}

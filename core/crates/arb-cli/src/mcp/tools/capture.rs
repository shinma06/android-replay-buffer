use super::super::{Failure, McpServer, ToolOutput};
use crate::mcp::{args::optional_abs_path, image_block, project::time::Zone};
use serde_json::{Map, Value, json};
use std::path::Path;
impl McpServer {
    /// One top-level shape for both forms: `verbose: true` only adds the raw daemon views
    /// `daemon_hello` and `raw_status` beside the same summary fields.
    pub(in crate::mcp) fn tool_status(
        &mut self,
        args: &Map<String, Value>,
    ) -> Result<ToolOutput, Failure> {
        let mut hello = self.call_daemon("system.hello", &json!({}))?;
        if hello.get("gc_dry_run").is_none() {
            hello["gc_dry_run"] = json!(false);
        }
        let mut status = self.call_daemon("system.status", &json!({}))?;
        summarize_audio_reason(&mut status);
        let config = self.call_daemon("config.get", &json!({}))?;
        let input_capture = status
            .pointer("/capture/input_capture")
            .cloned()
            .unwrap_or_else(|| json!(arb_core::input_capture::InputCapture::default()));
        let mut body = compact_status(&hello, &status, &input_capture, &config["config"]);
        if args.get("verbose") == Some(&Value::Bool(true)) {
            body["daemon_hello"] = hello;
            body["raw_status"] = status;
        }
        Ok(ToolOutput::new(body))
    }

    pub(in crate::mcp) fn tool_screenshot(
        &mut self,
        args: &Map<String, Value>,
    ) -> Result<ToolOutput, Failure> {
        let include_image = args
            .get("include_image")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let mut params = Map::new();
        if let Some(source) = args.get("source") {
            params.insert("source".into(), source.clone());
        }
        if let Some(out) = optional_abs_path(args, "output_path")? {
            params.insert("output_path".to_owned(), json!(out));
        }
        if let Some(out_dir) = optional_abs_path(args, "output_dir")? {
            params.insert("output_dir".to_owned(), json!(out_dir));
        }
        if let Some(overwrite) = args.get("overwrite") {
            params.insert("overwrite".to_owned(), overwrite.clone());
        }
        let mut resp = self.call_daemon("save.screenshot", &Value::Object(params))?;
        let path = Path::new(
            resp["path"]
                .as_str()
                .ok_or_else(|| Failure::unavailable("the screenshot response has no path"))?,
        );
        let uri = url::Url::from_file_path(path)
            .map_err(|()| Failure::unavailable("the screenshot path is not absolute"))?;
        let digest = resp["sha256"]
            .as_str()
            .ok_or_else(|| Failure::unavailable("the screenshot response has no sha256"))?;
        let image = if include_image {
            crate::mcp::resources::screenshot_blob(path, digest).map(|blob| image_block(&blob))
        } else {
            None
        };
        let link = crate::mcp::resources::ResourceLink::png(path, uri.clone());
        self.remember_png(&uri, digest);
        resp["file_uri"] = json!(uri.as_str());
        // Always present, whatever `time_zone` is; derived for daemons that predate it.
        if resp["captured_at_utc"].as_str().is_none_or(str::is_empty)
            && let Some(ms) = resp["captured_at_unix_ms"].as_i64()
        {
            resp["captured_at_utc"] = json!(arb_core::time::format_unix_ms_iso8601(ms));
        }
        Zone::from_args(args).localize_unix_ms(
            &mut resp,
            "captured_at_unix_ms",
            "captured_at_local",
        );
        let output = ToolOutput::new(resp).with_links(vec![link]);
        Ok(match image {
            Some(image) => output.with_image(image),
            None => output,
        })
    }
}
pub(in crate::mcp) fn summarize_audio_reason(response: &mut Value) {
    if let Some(reason) = response.pointer_mut("/capture/audio_reason")
        && let Some(detail) = reason.as_str()
    {
        let message = detail.split("; scrcpy stderr:").next().unwrap_or(detail);
        *reason = Value::String(
            message
                .lines()
                .next()
                .unwrap_or("")
                .chars()
                .take(256)
                .collect(),
        );
    }
}

/// Recovery of failed save jobs is human-managed; the hint names those surfaces.
const FAILED_JOBS_HINT: &str =
    "Recover failed save jobs in Android Studio or with arb-cli jobs (retry, retarget or discard).";

/// Save pins that fill the ring time window evict recent unpinned history at every write.
const RING_PIN_PRESSURE_HINT: &str = "Save pins fill the ring time window, so recent unpinned history is evicted at once. Let active saves finish; retry or discard failed save jobs in Android Studio or with arb-cli jobs.";

/// The `config.get` fields an agent needs to read the human's recording setup. Older daemons
/// may omit a field; it is published as null.
fn config_summary(config: &Value) -> Value {
    let mut summary = serde_json::Map::new();
    for key in [
        "capture_enabled",
        "capture_mode",
        "device_serial",
        "save_window_secs",
        "audio_enabled",
        "audio_capture_mode",
        "crash_autosave_enabled",
        "crash_autosave_post_roll_ms",
        "output_dir_override",
        "screenshot_dir_override",
    ] {
        summary.insert(key.into(), config.get(key).cloned().unwrap_or(Value::Null));
    }
    Value::Object(summary)
}

/// Project the daemon responses without repeating capability flags or quiet counters.
fn compact_status(hello: &Value, status: &Value, input_capture: &Value, config: &Value) -> Value {
    let cap = &status["capture"];
    let autosave = &status["crash_autosave"];
    let mut attention = Vec::new();
    if let Some(recovery) = status["recovery"].as_object() {
        for (name, value) in recovery {
            if value.as_u64().is_some_and(|n| n > 0) {
                attention.push(json!({"kind":name,"count":value}));
            }
        }
    }
    if cap["storage_pressure_stopped"] == true {
        attention.push(json!({"kind":"storage_pressure_stopped"}));
    }
    if cap["ring_write_errors"].as_u64().is_some_and(|n| n > 0) {
        attention.push(json!({"kind":"ring_write_errors","count":cap["ring_write_errors"]}));
    }
    if let Some(warning) = status["config_warning"].as_str().filter(|s| !s.is_empty()) {
        attention.push(json!({"kind":"config_warning","message":warning}));
    }
    if status["failed_save_jobs"].as_u64().is_some_and(|n| n > 0) {
        attention.push(json!({"kind":"failed_jobs","count":status["failed_save_jobs"],"hint":FAILED_JOBS_HINT}));
    }
    // Older daemons omit the ring pin fields; they read as 0 / false.
    let pinned_secs = status["ring_pinned_secs"].as_u64().unwrap_or(0);
    let unpinned_secs = status["ring_unpinned_secs"].as_u64().unwrap_or(0);
    let pin_pressure = status["ring_pin_pressure"] == true;
    if pin_pressure {
        attention.push(
            json!({"kind":"ring_pin_pressure","ring_pinned_secs":pinned_secs,
            "ring_unpinned_secs":unpinned_secs,"hint":RING_PIN_PRESSURE_HINT}),
        );
    }
    let state = cap["buffer_state"].as_str().unwrap_or_else(|| {
        if cap["active"] == true {
            "live"
        } else if status["ring_chunk_count"].as_u64().unwrap_or(0) > 0
            || status["buffered_secs"].as_u64().unwrap_or(0) > 0
        {
            "retained_after_stop"
        } else {
            "empty"
        }
    });
    json!({
        "daemon": {"version":hello["daemon_version"], "build_id":hello["build_id"]},
        "recording_control": "human_managed",
        "capture": {
            "enabled":status["capture_enabled"], "active":cap["active"], "connected":cap["connected"],
            "serial":cap["serial"], "configured_device_serial":status["configured_device_serial"],
            "serial_mismatch":status["serial_mismatch"], "mode":cap["capture_mode"],
            "audio_state":cap["audio_state"],
            "buffer": {"buffered_secs":status["buffered_secs"], "state":state, "newest_age_secs":cap["newest_age_secs"], "can_save":state != "empty"}
        },
        "config_summary": config_summary(config),
        "input_capture": {"physical":input_capture["physical"], "injected":input_capture["injected"]},
        "device_clock_offset":status.get("device_clock_offset").or_else(|| cap.get("device_clock_offset")),
        "save": {
            "active_jobs":status["active_save_jobs"], "failed_jobs":status["failed_save_jobs"].as_u64().unwrap_or(0),
            "oldest_failed_job_id":status["oldest_failed_job_id"], "ring_pinned_chunk_count":status["ring_pinned_chunk_count"],
            "ring_pinned_secs":pinned_secs, "ring_unpinned_secs":unpinned_secs, "ring_pin_pressure":pin_pressure
        },
        "crash_autosave": {
            "enabled":autosave["enabled"], "in_flight":autosave["in_flight"],
            "post_roll_until_utc":autosave["post_roll_until_utc"],
            "last_bundle_id":autosave["last_bundle_id"], "last_error":autosave["last_error"]
        },
        "attention":attention
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One shape whatever the buffer holds: `can_save` follows the buffer state, and the
    /// summary reads `config.get` without exposing any way to change it.
    #[test]
    fn status_reports_can_save_and_the_human_managed_config() {
        let config = json!({"capture_enabled":true,"capture_mode":"logs_only","device_serial":"emu-1",
            "save_window_secs":60,"audio_enabled":false,"audio_capture_mode":"playback_dup",
            "crash_autosave_enabled":true,"output_dir_override":null,"screenshot_dir_override":null,
            "gc_grace_secs":7,"ring_budget_bytes":1});
        for (state, can_save) in [
            ("live", true),
            ("retained_after_stop", true),
            ("empty", false),
        ] {
            let status = json!({"capture":{"buffer_state":state}});
            let body = compact_status(&Value::Null, &status, &Value::Null, &config);
            assert_eq!(body["capture"]["buffer"]["can_save"], can_save, "{state}");
            assert_eq!(body["recording_control"], "human_managed");
            let summary = body["config_summary"].as_object().unwrap();
            assert_eq!(summary.len(), 10);
            assert_eq!(summary["save_window_secs"], 60);
            assert_eq!(summary["crash_autosave_post_roll_ms"], Value::Null);
            assert!(!summary.contains_key("gc_grace_secs"));
        }
    }
    /// An older daemon's `config.get` may lack newer fields; the published null still matches
    /// the `ConfigSummary` output schema, so a strict client keeps `arb_status` usable.
    #[test]
    fn config_summary_of_an_older_daemon_matches_the_output_schema() {
        let table: Value = serde_json::from_str(include_str!(
            "../../../../../../docs/specs/mcp-tools-table.json"
        ))
        .unwrap();
        let mut schema = table["$defs"]["ConfigSummary"].clone();
        schema["$defs"] = table["$defs"].clone();
        let full = json!({"capture_enabled":true,"capture_mode":"video_and_logs","device_serial":null,
            "save_window_secs":60,"audio_enabled":true,"audio_capture_mode":"playback_dup",
            "crash_autosave_enabled":true,"crash_autosave_post_roll_ms":5000,
            "output_dir_override":null,"screenshot_dir_override":null});
        let older = json!({"capture_enabled":true,"device_serial":"emu-1","save_window_secs":60,
            "audio_enabled":false});
        for config in [&full, &older, &Value::Null] {
            let summary = config_summary(config);
            crate::mcp::validate::validate(&schema, &summary, "config_summary")
                .unwrap_or_else(|e| panic!("{config}: {e:?}"));
        }
    }

    #[test]
    fn attention_reports_only_nonzero_counts_and_operator_actions() {
        let status = json!({"recovery":{"reaped_leases":0,"recovered_jobs":2,"failed_purging_bundle_ids":["b"]},
            "failed_save_jobs":1,"config_warning":"設定を確認","device_clock_offset":{"status":"available"},
            "crash_autosave":{"post_roll_until_utc":"2026-01-01T00:00:00Z"}});
        let body = compact_status(&Value::Null, &status, &Value::Null, &Value::Null);
        assert_eq!(
            body["attention"],
            json!([{"kind":"recovered_jobs","count":2},
            {"kind":"config_warning","message":"設定を確認"},
            {"kind":"failed_jobs","count":1,"hint":super::FAILED_JOBS_HINT}])
        );
        assert!(!super::FAILED_JOBS_HINT.contains("arb_jobs"));
        assert_eq!(body["device_clock_offset"], status["device_clock_offset"]);
        assert_eq!(
            body["crash_autosave"]["post_roll_until_utc"],
            status["crash_autosave"]["post_roll_until_utc"]
        );
    }

    /// Pins that fill the ring time window raise `ring_pin_pressure` with the seconds and a
    /// recovery hint; without pressure, or from an older arbd that omits the fields, nothing
    /// is raised. Every protocol revision's `outputSchema` accepts all three bodies.
    #[test]
    fn attention_reports_ring_pin_pressure_on_every_version() {
        let base = json!({"capture_enabled":true,"buffered_secs":1,"ring_pinned_chunk_count":2,
            "active_save_jobs":0,"failed_save_jobs":1,
            "capture":{"active":true,"connected":true,"buffer_state":"live"},"crash_autosave":{}});
        let mut pressured = base.clone();
        pressured["ring_pinned_secs"] = json!(12);
        pressured["ring_unpinned_secs"] = json!(1);
        pressured["ring_pin_pressure"] = json!(true);
        let mut quiet = pressured.clone();
        quiet["ring_pinned_secs"] = json!(4);
        quiet["ring_unpinned_secs"] = json!(6);
        quiet["ring_pin_pressure"] = json!(false);
        let input = json!(arb_core::input_capture::InputCapture::default());
        let body = |status: &Value| compact_status(&Value::Null, status, &input, &Value::Null);
        let pins = |b: &Value| {
            b["attention"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|a| a["kind"] == "ring_pin_pressure")
                .cloned()
                .collect::<Vec<_>>()
        };

        let hot = body(&pressured);
        assert_eq!(
            pins(&hot),
            vec![json!({"kind":"ring_pin_pressure","ring_pinned_secs":12,
                "ring_unpinned_secs":1,"hint":super::RING_PIN_PRESSURE_HINT})]
        );
        assert_eq!(
            (
                &hot["save"]["ring_pinned_secs"],
                &hot["save"]["ring_unpinned_secs"]
            ),
            (&json!(12), &json!(1))
        );
        assert_eq!(hot["save"]["ring_pin_pressure"], true);
        assert!(super::RING_PIN_PRESSURE_HINT.contains("arb-cli jobs"));
        assert!(!super::RING_PIN_PRESSURE_HINT.contains("arb_jobs"));

        let calm = body(&quiet);
        assert!(pins(&calm).is_empty(), "no pressure, no attention");
        assert_eq!(calm["save"]["ring_pin_pressure"], false);
        let older = body(&base);
        assert!(pins(&older).is_empty(), "older arbd omits the fields");
        assert_eq!(
            (
                &older["save"]["ring_pinned_secs"],
                &older["save"]["ring_pin_pressure"]
            ),
            (&json!(0), &json!(false))
        );

        for version in crate::mcp::version::ProtocolVersion::ALL {
            let schema = crate::mcp::catalog::tool_output_schema(version, "arb_status").unwrap();
            for b in [&hot, &calm, &older] {
                crate::mcp::validate::validate(&schema, b, "arb_status")
                    .unwrap_or_else(|e| panic!("{}: {e:?}: {b}", version.as_str()));
            }
        }
    }

    #[test]
    fn attention_reports_halted_capture_writes() {
        let status = json!({"capture":{"active":true,"storage_pressure_stopped":true,"ring_write_errors":3}});
        let body = compact_status(&Value::Null, &status, &Value::Null, &Value::Null);
        assert_eq!(
            body["attention"],
            json!([{"kind":"storage_pressure_stopped"},{"kind":"ring_write_errors","count":3}])
        );
        let quiet = json!({"capture":{"storage_pressure_stopped":false,"ring_write_errors":0}});
        assert_eq!(
            compact_status(&Value::Null, &quiet, &Value::Null, &Value::Null)["attention"],
            json!([])
        );
    }
}

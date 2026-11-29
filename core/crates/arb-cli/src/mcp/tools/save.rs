use super::super::{Failure, McpServer, ToolOutput};
use crate::mcp::{
    args::save_params,
    fill_missing,
    project::{self, time::Zone},
    resources,
};
use serde_json::{Map, Value, json};
pub(super) fn save_method(args: &Map<String, Value>) -> &'static str {
    if args.get("logs_only") == Some(&Value::Bool(true)) {
        "save.logs"
    } else {
        "save.trigger"
    }
}
impl McpServer {
    pub(super) fn tool_save(
        &mut self,
        method: &str,
        args: &Map<String, Value>,
    ) -> Result<ToolOutput, Failure> {
        let response = self.call_daemon(method, &save_params(args)?)?;
        save_content(response)
    }
    pub(in crate::mcp) fn save_and_inspect(
        &mut self,
        args: &Map<String, Value>,
    ) -> Result<ToolOutput, Failure> {
        let method = save_method(args);
        let mut result = self.tool_save(method, args)?;
        self.activity
            .notify(&self.session, "saved; reading evidence");
        if let Err(mut error) = self.inspect_saved(args, &mut result) {
            error.add_save(result.body);
            return Err(error);
        }
        Ok(result)
    }

    /// Reads the saved bundle through the same overview as `arb_timeline_overview`, so error
    /// groups and noise candidates match it exactly for the same filters on every version.
    fn inspect_saved(
        &mut self,
        args: &Map<String, Value>,
        result: &mut ToolOutput,
    ) -> Result<(), Failure> {
        let id = result.body["bundle_id"].clone();
        let summary = self.call_daemon("timeline.summary", &json!({"bundle_id_or_path":id}))?;
        let limit = args.get("max_errors").cloned().unwrap_or(json!(20));
        let params = project::overview::params(id.clone(), Some(&limit), args);
        let mut overview = self.call_daemon("timeline.overview", &params)?;
        if !overview["unique_error_logs"].is_u64() {
            return Err(Failure::unavailable("update arbd to group error logs"));
        }
        let detail = project::overview::Detail::from_args(args);
        project::overview::project(&mut overview, self.version, Zone::from_args(args), detail);
        let error_logs = project::overview::error_groups(&mut overview, &id, args);
        let screens = overview["screens"].take();
        result.add_link(resources::bundle_link(&id, "crashes"));
        // Key frame links follow `detail` unless the caller asks explicitly.
        let key_frames = args
            .get("include_key_frame_links")
            .and_then(Value::as_bool)
            .unwrap_or(detail == project::overview::Detail::Full);
        if key_frames {
            for frame in screens
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|s| s["start_frame_index"].as_u64())
            {
                result.add_link(resources::bundle_link(&id, &format!("frame/{frame}")));
            }
        }
        if let Some(fields) = overview["package_filter"]
            .get_mut("applied_to")
            .and_then(Value::as_array_mut)
        {
            for field in fields {
                if *field == "error_log_highlights" {
                    *field = json!("error_logs");
                }
            }
        }
        result.body = json!({"bundle_id":id,"save":result.body,"summary":summary,"screens":screens,
            "carried_in":overview["carried_in"].take(),"crashes":overview["crashes"].take(),

            "process_events":overview["process_events"].take(),"package_filter":overview["package_filter"].take(),
            "warnings":overview["warnings"].take(),"error_logs":error_logs,
            "noise_candidates":overview["noise_candidates"].take(),"input_capture":overview["input_capture"].take(),"memo":args.get("note")});
        for key in [
            "taps",
            "injected_inputs",
            "injected_inputs_truncated",
            "suggested_exclude_tags",
            "detail_applied",
            "summary_truncation",
        ] {
            if let Some(value) = overview.get_mut(key) {
                result.body[key] = value.take();
            }
        }
        Ok(())
    }
}
/// `warning_details` for a daemon that predates it: each code paired with the display text at
/// the same position (older daemons omitted the text of a trailing `window_shortfall`).
fn legacy_warning_details(obj: &serde_json::Map<String, Value>) -> Value {
    let codes = obj.get("warning_codes").and_then(Value::as_array);
    let messages = obj.get("warnings").and_then(Value::as_array);
    Value::Array(
        codes
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, code)| {
                let message = messages
                    .and_then(|m| m.get(i))
                    .filter(|m| m.is_string())
                    .unwrap_or(code);
                json!({"code": code, "message": message})
            })
            .collect(),
    )
}

fn project_job(job: &Value) -> Value {
    let count = job["pinned_chunk_count"].as_u64().unwrap_or_else(|| {
        job["pinned_chunk_ids"]
            .as_array()
            .and_then(|ids| u64::try_from(ids.len()).ok())
            .unwrap_or(0)
    });
    json!({"job_id":job["job_id"],"state":job["state"],"failure_class":job["failure_class"],
        "recommended_action":job["recommended_action"],"last_error":job["last_error"],
        "pinned_chunk_count":count,"destination_path":job["destination_path"]})
}

pub(crate) fn save_content(mut response: Value) -> Result<ToolOutput, Failure> {
    if let Some(obj) = response.as_object_mut() {
        if let Some(job) = obj.get_mut("job") {
            *job = project_job(job);
        }
        obj.entry("warning_codes").or_insert_with(|| json!([]));
        if !obj.contains_key("warning_details") {
            let details = legacy_warning_details(obj);
            obj.insert("warning_details".into(), details);
        }
    }
    fill_missing(
        &mut response,
        &[
            "video_shortfall",
            "log_shortfall",
            "logcat_completeness",
            "requested_duration_secs",
            "actual_video_duration_ms",
            "actual_log_duration_ms",
            "video_frame_count",
            "log_count",
            "unanchored_log_count",
            "truncated_unanchored_count",
            "discontinuity_count",
            "window_shortfall",
            "warnings",
        ],
    );
    if crate::save_outcome_failed(&response) {
        return Err(Failure {
            rpc_code: -32006,
            label: match response["job"]["failure_class"].as_str() {
                Some("permanent_destination") => "SAVE_NEEDS_RETARGET",
                Some("integrity") => "SAVE_FAILED",
                _ => "FAILED_RETRYABLE",
            },
            message: "Save failed. Check the job state.".into(),
            detail: Some(response),
            hint: None,
        });
    }
    let links = ["manifest", "logs", "screens"]
        .map(|r| resources::bundle_link(&response["bundle_id"], r))
        .into();
    Ok(ToolOutput::new(response).with_links(links))
}

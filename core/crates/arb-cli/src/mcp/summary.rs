//! Concise `content[0].text` for revisions that carry the full body in `structuredContent`.
//!
//! The summary is a deterministic, pure function of the tool name and the published body: one
//! short English line (at most [`MAX_SUMMARY_BYTES`]) naming the facts an agent acts on next.
//! The complete JSON is never repeated in the text block.
use serde_json::Value;
use std::fmt::Write as _;

/// Upper bound of a success summary, including the trailing pointer.
pub(super) const MAX_SUMMARY_BYTES: usize = 240;
/// Upper bound of an error summary (`<code>: <message> Hint: <hint>`).
pub(super) const MAX_ERROR_BYTES: usize = 480;
const SUFFIX: &str = " See structuredContent.";

fn len(v: &Value) -> usize {
    v.as_array().map_or(0, Vec::len)
}
fn num(v: &Value) -> String {
    v.as_u64()
        .map(|n| n.to_string())
        .or_else(|| v.as_i64().map(|n| n.to_string()))
        .unwrap_or_else(|| "?".to_owned())
}
fn text(v: &Value) -> &str {
    v.as_str().unwrap_or("none")
}
fn flag(v: &Value) -> &'static str {
    if v.as_bool() == Some(true) {
        "true"
    } else {
        "false"
    }
}
/// Comma-separated strings, at most `max`, then `+N more`.
fn list(v: &Value, max: usize) -> String {
    let items: Vec<&str> = v
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if items.is_empty() {
        return "none".to_owned();
    }
    let mut out = items[..items.len().min(max)].join(", ");
    if items.len() > max {
        let _ = write!(out, " +{} more", items.len() - max);
    }
    out
}

fn truncate(mut s: String, max: usize) -> String {
    if s.len() > max {
        let mut cut = max.saturating_sub(3);
        while !s.is_char_boundary(cut) {
            cut -= 1;
        }
        s.truncate(cut);
        s.push_str("...");
    }
    s
}

/// One-line summary of a successful tool result.
pub(super) fn summarize_tool_result(tool: &str, body: &Value) -> String {
    let core = summary_core(tool, body);
    // Cleanup summaries list every nonempty bucket with its count and are never cut; their
    // short labels keep them within MAX_ERROR_BYTES.
    let budget = if matches!(tool, "arb_gc_bundles" | "arb_forget_bundle") {
        MAX_ERROR_BYTES
    } else {
        MAX_SUMMARY_BYTES
    };
    let mut line = truncate(core, budget - SUFFIX.len());
    line.push_str(SUFFIX);
    line
}

/// `<error_code>: <message> Hint: <hint>` for an error body.
pub(super) fn summarize_error(body: &Value) -> String {
    let mut line = format!("{}: {}", text(&body["error_code"]), text(&body["message"]));
    if let Some(hint) = body["hint"].as_str().filter(|h| !h.is_empty()) {
        let _ = write!(line, " Hint: {hint}");
    }
    truncate(line.replace('\n', " "), MAX_ERROR_BYTES)
}

/// `warnings[]` plus the singular commit `warning` (parent-directory sync, failed trash).
fn warnings(body: &Value) -> usize {
    len(&body["warnings"]) + usize::from(body["warning"].as_str().is_some_and(|w| !w.is_empty()))
}

fn summary_core(tool: &str, b: &Value) -> String {
    match tool {
        "arb_status" => status(b),
        "arb_devices" => {
            let serials: Vec<Value> = b["devices"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|d| d["serial"].clone())
                .collect();
            format!(
                "Found {} device(s): {}.",
                serials.len(),
                list(&Value::Array(serials), 5)
            )
        }
        "arb_capture_start" => format!(
            "Capture start: started={}, already_active={}, connected={}, serial={}, audio={}, warnings={}.",
            flag(&b["started"]),
            flag(&b["already_active"]),
            flag(&b["connected"]),
            text(&b["serial"]),
            text(&b["audio_state"]),
            warnings(b)
        ),
        "arb_capture_stop" => format!(
            "Capture stop: stopped={}, serial={}, buffer={}, frames={}, logs={}.",
            flag(&b["stopped"]),
            text(&b["capture"]["serial"]),
            text(&b["capture"]["buffer_state"]),
            num(&b["capture"]["video_frames"]),
            num(&b["capture"]["log_records"])
        ),
        "arb_config_get" | "arb_config_update" => {
            let c = &b["config"];
            format!(
                "{} capture_enabled={}, device_serial={}, save_window_secs={}, capture_mode={}, audio={}.",
                if tool == "arb_config_get" {
                    "Config:"
                } else {
                    "Config updated:"
                },
                flag(&c["capture_enabled"]),
                text(&c["device_serial"]),
                num(&c["save_window_secs"]),
                text(&c["capture_mode"]),
                flag(&c["audio_enabled"])
            )
        }
        "arb_screenshot" => format!(
            "Screenshot saved ({}, {}x{}, staleness={}ms) -> {}.",
            text(&b["source"]),
            num(&b["width"]),
            num(&b["height"]),
            b["staleness_ms"]
                .as_u64()
                .map_or_else(|| "0".to_owned(), |n| n.to_string()),
            text(&b["path"])
        ),
        "arb_save" | "arb_save_logs" => save(b),
        "arb_jobs" => {
            if let Some(jobs) = b["jobs"].as_array() {
                let failed = jobs
                    .iter()
                    .filter(|j| j["state"].as_str().is_some_and(|s| s.starts_with("failed")))
                    .count();
                format!("{} save job(s), {failed} failed.", jobs.len())
            } else if b["job"].is_object() && b.get("bundle_id").is_none() {
                format!(
                    "Job {} is {}.",
                    text(&b["job"]["job_id"]),
                    text(&b["job"]["state"])
                )
            } else {
                save(b)
            }
        }
        "arb_save_and_inspect" => save_and_inspect(b),
        other => library_summary(other, b),
    }
}

/// Catalog, timeline, frame and export tools.
fn library_summary(tool: &str, b: &Value) -> String {
    match tool {
        "arb_list_bundles" => format!(
            "{} of {} bundle(s) listed (has_more={}): {}.",
            len(&b["bundles"]),
            num(&b["total_count"]),
            flag(&b["has_more"]),
            list(
                &Value::Array(
                    b["bundles"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|r| r["bundle_id"].clone())
                        .collect()
                ),
                3
            )
        ),
        "arb_trash_bundle" | "arb_restore_bundle" => format!(
            "Bundle {} is now {} (disk={}).",
            text(&b["bundle_id"]),
            text(&b["state"]),
            text(&b["disk_state"])
        ),
        "arb_gc_bundles" => {
            let mode = if b["dry_run"] == true {
                "GC preview (run dry_run:false to delete)"
            } else {
                "GC"
            };
            let mut nonempty = buckets(&b["preview"]);
            nonempty.extend(buckets(b));
            let reclaim = b["preview"]["estimated_reclaim_bytes"]
                .as_u64()
                .map_or_else(String::new, |n| format!(", ~{n} B reclaimable"));
            format!("{mode}: {}{reclaim}.", join_buckets(&nonempty))
        }
        "arb_forget_bundle" => format!("Forget: {}.", join_buckets(&buckets(b))),
        other => evidence_summary(other, b),
    }
}

/// Timeline, log, frame and export tools.
fn evidence_summary(tool: &str, b: &Value) -> String {
    match tool {
        "arb_timeline_overview" => format!(
            "Timeline {}: {} frames, {} crashes, {} process_events, {} screens, {} taps, {} injected, {} error groups (warnings={}).",
            text(&b["bundle_id"]),
            num(&b["frame_count"]),
            len(&b["crashes"]),
            len(&b["process_events"]),
            len(&b["screens"]),
            len(&b["taps"]),
            len(&b["injected_inputs"]),
            b["error_logs"]["unique_count"]
                .as_u64()
                .or_else(|| b["unique_error_logs"].as_u64())
                .map_or_else(|| "0".to_owned(), |n| n.to_string()),
            warnings(b)
        ),
        "arb_query_logs" => format!(
            "Logs: {} row(s) returned of {} matched (has_more={}, unanchored={}, warnings={}).",
            b["returned_count"]
                .as_u64()
                .map_or_else(|| len(&b["logs"]).to_string(), |n| n.to_string()),
            num(&b["total_matched"]),
            flag(&b["has_more"]),
            num(&b["unanchored_count"]),
            warnings(b)
        ),
        "arb_inspect_frames" => format!(
            "Inspected {} ({}): {} frame(s) (dropped={}, images={}, warnings={}).",
            text(&b["bundle_id"]),
            text(&b["mode"]),
            len(&b["frame_indices_rendered"]),
            len(&b["dropped_frame_indices"]),
            flag(&Value::Bool(!b["image_format"].is_null())),
            warnings(b)
        ),
        "arb_export_trim" => {
            let (kind, path) = if let Some(id) = b["bundle_id"].as_str() {
                ("bundle", format!("{id} at {}", text(&b["bundle_path"])))
            } else {
                let path = b["output_path"]
                    .as_str()
                    .or_else(|| b["share_mp4_path"].as_str());
                ("MP4", path.unwrap_or("none").to_owned())
            };
            format!(
                "Exported {kind} -> {path} (burned_tap_count={}, warnings={}).",
                b["burned_tap_count"]
                    .as_u64()
                    .map_or_else(|| "0".to_owned(), |n| n.to_string()),
                warnings(b)
            )
        }
        "arb_export_frame_png" => format!(
            "Exported frame {} as PNG ({}x{}) -> {}.",
            num(&b["report"]["frame_index"]),
            num(&b["report"]["width"]),
            num(&b["report"]["height"]),
            text(&b["output_path"])
        ),
        other => format!("{other} completed."),
    }
}

/// The saved span: the longer of the video and log durations (a logs-only save has 0 ms video).
fn duration_ms(save: &Value) -> String {
    let video = save["actual_video_duration_ms"].as_u64();
    let logs = save["actual_log_duration_ms"].as_u64();
    video
        .max(logs)
        .map_or_else(|| "?".to_owned(), |n| n.to_string())
}

/// Every nonempty result bucket (an array of IDs or failures) with its count, in key order.
fn buckets(v: &Value) -> Vec<(String, usize)> {
    v.as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| {
            let n = value.as_array()?.len();
            let label = key
                .trim_end_matches("_ids")
                .trim_start_matches("skipped_")
                .trim_end_matches("_bundle");
            (n > 0).then(|| (label.to_owned(), n))
        })
        .collect()
}

fn join_buckets(buckets: &[(String, usize)]) -> String {
    if buckets.is_empty() {
        return "nothing to do".to_owned();
    }
    buckets
        .iter()
        .map(|(name, n)| format!("{name}={n}"))
        .collect::<Vec<_>>()
        .join(", ")
}

fn created_dest_dir(save: &Value) -> &'static str {
    if save["info_codes"]
        .as_array()
        .is_some_and(|codes| codes.iter().any(|c| c == "created_dest_dir"))
    {
        " (created dest_dir)"
    } else {
        ""
    }
}

fn save_and_inspect(b: &Value) -> String {
    let s = &b["save"];
    let save_warnings = warnings(s);
    let save_note = if save_warnings == 0 {
        String::new()
    } else {
        format!(", save_warnings={save_warnings}")
    };
    format!(
        "Saved{} {} ({}ms, crashes={}, process_events={}, error_groups={}, taps={}, injected={}, warnings={}{save_note}).",
        created_dest_dir(s),
        text(&b["bundle_id"]),
        duration_ms(s),
        len(&b["crashes"]),
        len(&b["process_events"]),
        b["error_logs"]["unique_count"]
            .as_u64()
            .map_or_else(|| "0".to_owned(), |n| n.to_string()),
        len(&b["taps"]),
        len(&b["injected_inputs"]),
        len(&b["warnings"])
    )
}

fn save(b: &Value) -> String {
    format!(
        "Saved{} {} ({}ms, frames={}, logs={}, warnings={}).",
        created_dest_dir(b),
        text(&b["bundle_id"]),
        duration_ms(b),
        b["video_frame_count"]
            .as_u64()
            .map_or_else(|| "0".to_owned(), |n| n.to_string()),
        b["log_count"]
            .as_u64()
            .map_or_else(|| "0".to_owned(), |n| n.to_string()),
        warnings(b)
    )
}

fn status(b: &Value) -> String {
    if b.get("hello").is_some() {
        let cap = &b["status"]["capture"];
        return format!(
            "ARB daemon {}: capture={} (serial={}), buffer={}s, failed_jobs={} (verbose).",
            text(&b["hello"]["daemon_version"]),
            if cap["active"] == true {
                "active"
            } else {
                "stopped"
            },
            text(&cap["serial"]),
            num(&b["status"]["buffered_secs"]),
            num(&b["status"]["failed_save_jobs"])
        );
    }
    let cap = &b["capture"];
    format!(
        "ARB daemon {}: capture={} (serial={}), buffer={} ({}s), failed_jobs={}, attention={}.",
        text(&b["daemon"]["version"]),
        if cap["active"] == true {
            "active"
        } else {
            "stopped"
        },
        text(&cap["serial"]),
        text(&cap["buffer"]["state"]),
        num(&cap["buffer"]["buffered_secs"]),
        num(&b["save"]["failed_jobs"]),
        len(&b["attention"])
    )
}

#[cfg(test)]
mod tests {
    use super::{MAX_ERROR_BYTES, MAX_SUMMARY_BYTES, summarize_error, summarize_tool_result};
    use serde_json::json;

    #[test]
    fn summaries_are_short_english_lines_for_every_tool() {
        let table: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../docs/specs/mcp-tools-table.json"
        ))
        .unwrap();
        let long = "x".repeat(400);
        for tool in table["tools"].as_array().unwrap() {
            let name = tool["name"].as_str().unwrap();
            for body in [
                json!({}),
                json!({"bundle_id":long,"path":long,"output_path":long,"devices":[{"serial":long}]}),
            ] {
                let line = summarize_tool_result(name, &body);
                assert!(line.len() <= MAX_SUMMARY_BYTES, "{name}: {line}");
                assert!(line.ends_with("See structuredContent."), "{name}: {line}");
                assert!(!line.contains('\n'), "{name}");
                assert!(serde_json::from_str::<serde_json::Value>(&line).is_err());
            }
        }
    }

    /// Multibyte values at every byte offset against the cut never split a character.
    #[test]
    fn multibyte_values_are_cut_on_char_boundaries_in_every_branch() {
        let table: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../../docs/specs/mcp-tools-table.json"
        ))
        .unwrap();
        for pad in 0..4 {
            let v = format!("{}{}", "a".repeat(pad), "山田🎥é".repeat(40));
            let body = json!({
                "bundle_id":v,"path":v,"output_path":v,"share_mp4_path":v,"png_path":v,
                "serial":v,"state":v,"warning":v,"reason":v,"bundle_ids":[v],
                "devices":[{"serial":v,"state":v,"model":v}],
                "daemon":{"version":v},
                "capture":{"active":true,"serial":v,"buffer":{"state":v}},
                "jobs":[{"job_id":v,"state":v,"bundle_id":v,"error":v}],
                "job":{"job_id":v,"state":v,"bundle_id":v},
                "bundles":[{"bundle_id":v,"note":v}],
                "save":{"bundle_id":v,"path":v},
                "frames":[{"path":v}],"warnings":[v],
                "error_code":v,"message":v,"hint":v,
            });
            for tool in table["tools"].as_array().unwrap() {
                let name = tool["name"].as_str().unwrap();
                let line = summarize_tool_result(name, &body);
                let max = if matches!(name, "arb_gc_bundles" | "arb_forget_bundle") {
                    MAX_ERROR_BYTES
                } else {
                    MAX_SUMMARY_BYTES
                };
                assert!(line.len() <= max, "{line}");
                assert!(line.ends_with("See structuredContent."), "{line}");
            }
            let line = summarize_error(&body);
            assert!(
                line.len() <= MAX_ERROR_BYTES && !line.contains('\n'),
                "{line}"
            );
        }
    }

    #[test]
    fn status_and_overview_summaries_name_the_next_facts() {
        let status = json!({"daemon":{"version":"1.2.3"},"capture":{"active":true,"serial":"emu-1","buffer":{"state":"live","buffered_secs":42}},"save":{"failed_jobs":1},"attention":[{"kind":"failed_jobs","count":1}]});
        assert_eq!(
            summarize_tool_result("arb_status", &status),
            "ARB daemon 1.2.3: capture=active (serial=emu-1), buffer=live (42s), failed_jobs=1, attention=1. See structuredContent."
        );
        let overview = json!({"bundle_id":"b1","frame_count":90,"crashes":[{}],"process_events":[],"screens":[{},{}],"taps":[{}],"injected_inputs":[],"warnings":[],"unique_error_logs":3});
        assert_eq!(
            summarize_tool_result("arb_timeline_overview", &overview),
            "Timeline b1: 90 frames, 1 crashes, 0 process_events, 2 screens, 1 taps, 0 injected, 3 error groups (warnings=0). See structuredContent."
        );
        let gc = json!({"dry_run":true,"preview":{"candidate_bundle_ids":[],"missing_bundle_ids":[],"legacy_bundle_ids":[],"unmanaged_bundle_ids":[],"expired_lease_ids":["l1"],"estimated_reclaim_bytes":0},"purged_bundle_ids":[],"skipped_leased_bundle_ids":["b1","b2"],"skipped_active_job_bundle_ids":[],"skipped_unmanaged_or_legacy_bundle_ids":[],"skipped_in_grace_bundle_ids":["b3"],"failed":[],"reaped_lease_ids":[]});
        assert_eq!(
            summarize_tool_result("arb_gc_bundles", &gc),
            "GC preview (run dry_run:false to delete): expired_lease=1, in_grace=1, leased=2, ~0 B reclaimable. See structuredContent."
        );
        let every = |n: usize| json!(vec!["bundle-0000000000000-00000-0000"; n]);
        let full = json!({"dry_run":true,"preview":{"candidate_bundle_ids":every(9),"missing_bundle_ids":every(9),"legacy_bundle_ids":every(9),"unmanaged_bundle_ids":every(9),"expired_lease_ids":every(9),"estimated_reclaim_bytes":123_456_789_012_u64},"purged_bundle_ids":every(9),"skipped_leased_bundle_ids":every(9),"skipped_active_job_bundle_ids":every(9),"skipped_unmanaged_or_legacy_bundle_ids":every(9),"skipped_in_grace_bundle_ids":every(9),"failed":every(9),"reaped_lease_ids":every(9)});
        let line = summarize_tool_result("arb_gc_bundles", &full);
        assert_eq!(line.matches("=9").count(), 12, "{line}");
        assert!(line.ends_with("See structuredContent."), "{line}");
        let committed = json!({"bundle_id":"b3","actual_video_duration_ms":900,"warnings":[],"warning":"parent directory could not be fsynced"});
        assert!(summarize_tool_result("arb_save", &committed).contains("warnings=1"));
        let trimmed = json!({"share_mp4_path":"/x.mp4","warnings":[{"code":"no_taps_to_burn","message":"m"}],"warning":"trash failed"});
        assert!(summarize_tool_result("arb_export_trim", &trimmed).contains("warnings=2"));
        let logs_only = json!({"bundle_id":"b2","actual_video_duration_ms":0,"actual_log_duration_ms":60000,"video_frame_count":0,"log_count":12,"warnings":[]});
        assert_eq!(
            summarize_tool_result("arb_save", &logs_only),
            "Saved b2 (60000ms, frames=0, logs=12, warnings=0). See structuredContent."
        );
        let error = json!({"error_code":"BUNDLE_NOT_FOUND","message":"Bundle not found.","hint":"Check the bundle ID."});
        assert_eq!(
            summarize_error(&error),
            "BUNDLE_NOT_FOUND: Bundle not found. Hint: Check the bundle ID."
        );
    }
}

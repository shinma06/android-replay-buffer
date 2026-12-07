//! Concise `content[0].text` for revisions that carry the full body in `structuredContent`.
//!
//! The summary is a deterministic, pure function of the tool name and the published body: one
//! short English line (at most [`MAX_SUMMARY_BYTES`]) naming the facts an agent acts on next.
//! The complete JSON is never repeated in the text block.
use serde_json::Value;
use std::fmt::Write as _;

/// Upper bound of a success summary.
pub(super) const MAX_SUMMARY_BYTES: usize = 240;
/// Upper bound of an error summary (`<code>: <message> Hint: <hint>`).
pub(super) const MAX_ERROR_BYTES: usize = 480;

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

/// One-line summary of a successful tool result. The body itself is in `structuredContent`.
pub(crate) fn summarize_tool_result(tool: &str, body: &Value) -> String {
    truncate(summary_core(tool, body), MAX_SUMMARY_BYTES)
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
        "arb_save" => save(b),
        "arb_save_and_inspect" => save_and_inspect(b),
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
        other => evidence_summary(other, b),
    }
}

/// Timeline, log, frame and export tools.
fn evidence_summary(tool: &str, b: &Value) -> String {
    match tool {
        "arb_timeline_overview" => format!(
            "Timeline {}: {} frames, {} crashes, {} process_events, {} screens, {} taps, {} injected, {} error groups (warnings={}){}.",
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
            warnings(b),
            detail_note(b)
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
            b["dropped_frame_count"].as_u64().unwrap_or(0),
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
                "Exported {kind} -> {path} (burned_tap_count={}, warnings={}{}).",
                b["burned_tap_count"]
                    .as_u64()
                    .map_or_else(|| "0".to_owned(), |n| n.to_string()),
                warnings(b),
                encoding_note(b)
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

/// A re-encoded export splits held frames at overlay boundaries, so its frame count differs.
fn encoding_note(b: &Value) -> String {
    if b["encoding_mode"] == "reencode_overlay" {
        format!(
            ", reencode_overlay frames {}->{}",
            num(&b["source_frame_count"]),
            num(&b["exported_frame_count"])
        )
    } else {
        String::new()
    }
}

/// `detail: "summary"` names how many lists it cut.
fn detail_note(b: &Value) -> String {
    let cut = len(&b["summary_truncation"]["truncated"]);
    if b["detail_applied"] == "summary" {
        format!(", detail=summary, {cut} list(s) cut")
    } else {
        String::new()
    }
}

/// Where the save window ended and whether GC manages the destination.
fn save_notes(save: &Value) -> String {
    let mut notes = String::new();
    if save["window_anchor"] == "retained_buffer_end" {
        notes.push_str(", anchor=retained_buffer_end");
        if let Some(age) = save["retained_buffer_age_ms"].as_u64() {
            let _ = write!(notes, " age={age}ms");
        }
    }
    if save["storage_scope"] == "unmanaged" {
        notes.push_str(", storage=unmanaged (not_gc_managed)");
    }
    notes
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
        "Saved{} {} ({}ms, crashes={}, process_events={}, error_groups={}, taps={}, injected={}, warnings={}{save_note}{}{}).",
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
        len(&b["warnings"]),
        save_notes(s),
        detail_note(b)
    )
}

fn save(b: &Value) -> String {
    format!(
        "Saved{} {} ({}ms, frames={}, logs={}, warnings={}{}).",
        created_dest_dir(b),
        text(&b["bundle_id"]),
        duration_ms(b),
        b["video_frame_count"]
            .as_u64()
            .map_or_else(|| "0".to_owned(), |n| n.to_string()),
        b["log_count"]
            .as_u64()
            .map_or_else(|| "0".to_owned(), |n| n.to_string()),
        warnings(b),
        save_notes(b)
    )
}

/// The same line for both forms: `verbose: true` only adds raw daemon views to the body.
fn status(b: &Value) -> String {
    let cap = &b["capture"];
    format!(
        "ARB daemon {}: capture={} (serial={}), buffer={} ({}s, can_save={}), failed_jobs={}, attention={}.",
        text(&b["daemon"]["version"]),
        if cap["active"] == true {
            "active"
        } else {
            "stopped"
        },
        text(&cap["serial"]),
        text(&cap["buffer"]["state"]),
        num(&cap["buffer"]["buffered_secs"]),
        flag(&cap["buffer"]["can_save"]),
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
                assert!(!line.contains("structuredContent"), "{name}: {line}");
                assert!(line.ends_with('.'), "{name}: {line}");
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
                assert!(line.len() <= MAX_SUMMARY_BYTES, "{line}");
                assert!(line.ends_with('.'), "{line}");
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
        let status = json!({"daemon":{"version":"1.2.3"},"capture":{"active":true,"serial":"emu-1","buffer":{"state":"live","buffered_secs":42,"can_save":true}},"save":{"failed_jobs":1},"attention":[{"kind":"failed_jobs","count":1}]});
        assert_eq!(
            summarize_tool_result("arb_status", &status),
            "ARB daemon 1.2.3: capture=active (serial=emu-1), buffer=live (42s, can_save=true), failed_jobs=1, attention=1."
        );
        let mut verbose = status.clone();
        verbose["daemon_hello"] = json!({"daemon_version":"1.2.3"});
        verbose["raw_status"] = json!({});
        assert_eq!(
            summarize_tool_result("arb_status", &verbose),
            summarize_tool_result("arb_status", &status)
        );
        let overview = json!({"bundle_id":"b1","frame_count":90,"crashes":[{}],"process_events":[],"screens":[{},{}],"taps":[{}],"injected_inputs":[],"warnings":[],"unique_error_logs":3});
        assert_eq!(
            summarize_tool_result("arb_timeline_overview", &overview),
            "Timeline b1: 90 frames, 1 crashes, 0 process_events, 2 screens, 1 taps, 0 injected, 3 error groups (warnings=0)."
        );
        let mut summary = overview;
        summary["detail_applied"] = json!("summary");
        summary["summary_truncation"] =
            json!({"truncated":[{"field":"screens","total":20,"returned":12}],"hint":"h"});
        assert!(
            summarize_tool_result("arb_timeline_overview", &summary)
                .ends_with("(warnings=0), detail=summary, 1 list(s) cut.")
        );
        let committed = json!({"bundle_id":"b3","actual_video_duration_ms":900,"warnings":[],"warning":"parent directory could not be fsynced"});
        assert!(summarize_tool_result("arb_save", &committed).contains("warnings=1"));
        let trimmed = json!({"share_mp4_path":"/x.mp4","warnings":[{"code":"no_taps_to_burn","message":"m"}],"warning":"trash failed"});
        assert!(summarize_tool_result("arb_export_trim", &trimmed).contains("warnings=2"));
        let burned = json!({"share_mp4_path":"/x.mp4","burned_tap_count":2,"warnings":[],"encoding_mode":"reencode_overlay","source_frame_count":10,"exported_frame_count":14,"frame_count_note":"overlay_split_held_frames"});
        assert_eq!(
            summarize_tool_result("arb_export_trim", &burned),
            "Exported MP4 -> /x.mp4 (burned_tap_count=2, warnings=0, reencode_overlay frames 10->14)."
        );
        let logs_only = json!({"bundle_id":"b2","actual_video_duration_ms":0,"actual_log_duration_ms":60000,"video_frame_count":0,"log_count":12,"warnings":[]});
        assert_eq!(
            summarize_tool_result("arb_save", &logs_only),
            "Saved b2 (60000ms, frames=0, logs=12, warnings=0)."
        );
        let stopped = json!({"bundle_id":"b4","actual_video_duration_ms":5000,"video_frame_count":150,"log_count":3,"warnings":[],
            "window_anchor":"retained_buffer_end","retained_buffer_age_ms":42000,"storage_scope":"unmanaged","info_codes":["not_gc_managed"]});
        assert_eq!(
            summarize_tool_result("arb_save", &stopped),
            "Saved b4 (5000ms, frames=150, logs=3, warnings=0, anchor=retained_buffer_end age=42000ms, storage=unmanaged (not_gc_managed))."
        );
        let inspected = json!({"bundle_id":"b4","save":stopped,"crashes":[],"process_events":[],"error_logs":{"unique_count":0},"taps":[],"injected_inputs":[],"warnings":[]});
        let line = summarize_tool_result("arb_save_and_inspect", &inspected);
        assert!(
            line.contains("anchor=retained_buffer_end age=42000ms"),
            "{line}"
        );
        assert!(line.contains("storage=unmanaged"), "{line}");
        assert!(line.len() <= MAX_SUMMARY_BYTES, "{line}");
        let error = json!({"error_code":"BUNDLE_NOT_FOUND","message":"Bundle not found.","hint":"Check the bundle ID."});
        assert_eq!(
            summarize_error(&error),
            "BUNDLE_NOT_FOUND: Bundle not found. Hint: Check the bundle ID."
        );
    }
}

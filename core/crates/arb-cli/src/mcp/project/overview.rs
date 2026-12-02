//! `timeline.overview` as published by `arb_timeline_overview` and `arb_save_and_inspect`.
//!
//! Both tools read one daemon overview with the same filters, so their error groups and noise
//! candidates are identical for the same bundle and arguments.
use super::{screen_offsets, time::Zone};
use crate::mcp::version::ProtocolVersion;
use serde_json::{Map, Value, json};

/// Filters shared by the overview, the save-and-inspect call and the follow-up queries.
pub(in crate::mcp) const FILTERS: [&str; 3] = ["package", "tag", "exclude_tags"];

/// Upper bound of `max_error_logs` accepted by the daemon.
const MAX_GROUPS: u64 = 200;
/// The daemon's `max_error_logs` when the caller gives none.
const DEFAULT_GROUPS: u64 = 50;
/// `detail: "summary"`: newest rows kept per bulky list, and newest error groups kept.
pub(in crate::mcp) const SUMMARY_ROWS: usize = 12;
pub(in crate::mcp) const SUMMARY_GROUPS: u64 = 8;
/// Lists that `detail: "summary"` cuts to their newest [`SUMMARY_ROWS`]. Crashes, process
/// events, warnings, input counts, the clock offset and noise candidates are always complete.
const SUMMARY_LISTS: [&str; 3] = ["screens", "taps", "injected_inputs"];

/// Progressive disclosure shared by `arb_timeline_overview` and `arb_save_and_inspect`. The
/// default `full` keeps every evidence row; `summary` is opt-in, keeps the same field names and
/// reports each cut list in `summary_truncation`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::mcp) enum Detail {
    Full,
    Summary,
}
impl Detail {
    pub(in crate::mcp) fn from_args(args: &Map<String, Value>) -> Self {
        if args.get("detail").and_then(Value::as_str) == Some("summary") {
            Self::Summary
        } else {
            Self::Full
        }
    }
    const fn as_str(self) -> &'static str {
        match self {
            Self::Full => "full",
            Self::Summary => "summary",
        }
    }
}

/// Daemon parameters for `timeline.overview` with the caller's filters. `detail: "summary"`
/// asks the daemon for at most [`SUMMARY_GROUPS`] error groups, so counts and the truncation
/// flag stay the daemon's own.
pub(in crate::mcp) fn params(
    bundle_id: Value,
    limit: Option<&Value>,
    args: &Map<String, Value>,
) -> Value {
    let mut params = Map::new();
    params.insert("bundle_id".into(), bundle_id);
    let limit = match Detail::from_args(args) {
        Detail::Summary => Some(json!(
            limit
                .and_then(Value::as_u64)
                .unwrap_or(DEFAULT_GROUPS)
                .min(SUMMARY_GROUPS)
        )),
        Detail::Full => limit.cloned(),
    };
    if let Some(limit) = limit {
        params.insert("max_error_logs".into(), limit);
    }
    for key in FILTERS {
        if let Some(value) = args.get(key) {
            params.insert(key.into(), value.clone());
        }
    }
    Value::Object(params)
}

/// `exclude_tags` plus `extra`, each tag once (compared case-insensitively, as the daemon does).
pub(in crate::mcp) fn merge_tags<'a>(
    exclude_tags: Option<&'a Value>,
    extra: impl Iterator<Item = &'a str>,
) -> Vec<String> {
    let mut tags: Vec<String> = Vec::new();
    let given = exclude_tags
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str);
    for tag in given.chain(extra) {
        if !tags.iter().any(|t| t.eq_ignore_ascii_case(tag)) {
            tags.push(tag.to_owned());
        }
    }
    tags
}

/// Fills fields an older daemon omits, adds opt-in local times and applies `detail`. With the
/// default `Detail::Full`, counts and rows are untouched.
pub(in crate::mcp) fn project(
    overview: &mut Value,
    version: ProtocolVersion,
    zone: Zone,
    detail: Detail,
) {
    if let Some(obj) = overview.as_object_mut() {
        if !version.legacy_result_fields()
            && let Some(detail) = obj.remove("logcat_completeness_detail")
        {
            obj.insert("logcat_completeness".into(), detail);
        }
        obj.entry("input_capture")
            .or_insert_with(|| json!(arb_core::input_capture::InputCapture::default()));
        obj.entry("injected_inputs").or_insert_with(|| json!([]));
        obj.entry("carried_in").or_insert(Value::Null);
        obj.entry("noise_candidates").or_insert_with(|| json!([]));
        // Older daemons have no process events, package annotation or overview warnings.
        obj.entry("process_events").or_insert_with(|| json!([]));
        obj.entry("package_filter").or_insert(Value::Null);
        obj.entry("warnings").or_insert_with(|| json!([]));
    }
    screen_offsets(&mut overview["screens"]);
    // Older daemons name only `t_ms` and the stored `x`/`y`; the explicit axes stay published.
    for tap in overview["taps"].as_array_mut().into_iter().flatten() {
        super::fill_null(
            tap,
            &["offset_ms", "x_display", "y_display", "x_video", "y_video"],
        );
    }
    for row in overview["error_log_highlights"]
        .as_array_mut()
        .into_iter()
        .flatten()
    {
        zone.localize_row(row, "timestamp_utc", "timestamp_local");
    }
    let suggested = merge_tags(
        None,
        overview["noise_candidates"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["tag"].as_str()),
    );
    overview["suggested_exclude_tags"] = json!(suggested);
    overview["detail_applied"] = json!(detail.as_str());
    overview["summary_truncation"] = match detail {
        Detail::Full => Value::Null,
        Detail::Summary => summarize(overview),
    };
}

/// Keeps the newest [`SUMMARY_ROWS`] of each bulky list (rows keep their own `tap_index`,
/// frame indices and sequence numbers) and reports every list it cut.
fn summarize(overview: &mut Value) -> Value {
    let mut truncated = Vec::new();
    for field in SUMMARY_LISTS {
        if let Some(rows) = overview[field].as_array_mut()
            && rows.len() > SUMMARY_ROWS
        {
            let total = rows.len();
            rows.drain(..total - SUMMARY_ROWS);
            truncated.push(json!({"field":field,"total":total,"returned":SUMMARY_ROWS}));
        }
    }
    let id = overview["bundle_id"].as_str().unwrap_or("<bundle_id>");
    json!({
        "truncated": truncated,
        "hint": format!("Lists keep their newest rows; error groups stop at {SUMMARY_GROUPS} (error_logs_truncated). Pass detail: \"full\" for every row, or read arb://bundles/{id}/screens."),
    })
}

/// The `ErrorGroups` view of a projected overview, with calls that read what it leaves out.
pub(in crate::mcp) fn error_groups(
    overview: &mut Value,
    bundle_id: &Value,
    args: &Map<String, Value>,
) -> Value {
    let logs = overview["error_log_highlights"].take();
    let returned = logs.as_array().map_or(0, Vec::len);
    let unique = overview["unique_error_logs"].as_u64().unwrap_or(0);
    let has_more = overview["error_logs_truncated"].as_bool().unwrap_or(false);
    let mut next = Map::new();
    next.insert("bundle_id".into(), bundle_id.clone());
    let next_limit = unique.min(MAX_GROUPS);
    next.insert("max_error_logs".into(), json!(next_limit));
    let mut raw = Map::new();
    raw.insert("bundle_id".into(), bundle_id.clone());
    raw.insert("min_level".into(), json!("E"));
    raw.insert("bucket".into(), json!("main"));
    for key in FILTERS.into_iter().chain(["time_zone"]) {
        if let Some(value) = args.get(key) {
            next.insert(key.into(), value.clone());
            // `arb_query_logs` applies `exclude_tags` with the overview's rule, so the raw rows
            // are the ungrouped rows behind the same groups.
            raw.insert(key.into(), value.clone());
        }
    }
    json!({
        "logs": logs,
        "total_matched": overview["total_error_logs"],
        "unique_count": unique,
        "returned_count": returned,
        "has_more": has_more,
        // Only a call that returns more groups; past the cap, `raw_query` pages the raw rows.
        "continuation": if has_more && next_limit > u64::try_from(returned).unwrap_or(u64::MAX) {
            json!({"tool":"arb_timeline_overview","arguments":next})
        } else {
            Value::Null
        },
        "raw_query": {"tool":"arb_query_logs","arguments":raw},
    })
}

#[cfg(test)]
mod tests {
    use super::{Detail, SUMMARY_GROUPS, SUMMARY_ROWS, error_groups, merge_tags, params, project};
    use crate::mcp::{project::time::Zone, version::ProtocolVersion};
    use serde_json::{Value, json};

    #[test]
    fn continuation_is_null_when_the_cap_is_already_returned() {
        let rows: Vec<_> = (0..200).map(|i| json!({"seq":i})).collect();
        let mut capped = json!({"error_log_highlights":rows,"total_error_logs":400,"unique_error_logs":202,"error_logs_truncated":true});
        let groups = error_groups(&mut capped, &json!("b1"), &serde_json::Map::new());
        assert_eq!(groups["has_more"], true);
        assert_eq!(groups["continuation"], Value::Null);
        assert_eq!(groups["raw_query"]["tool"], "arb_query_logs");
        let rows: Vec<_> = (0..20).map(|i| json!({"seq":i})).collect();
        let mut short = json!({"error_log_highlights":rows,"total_error_logs":400,"unique_error_logs":202,"error_logs_truncated":true});
        let groups = error_groups(&mut short, &json!("b1"), &serde_json::Map::new());
        assert_eq!(groups["continuation"]["arguments"]["max_error_logs"], 200);
    }

    /// An overview whose `unique` groups exceed the single returned one when `unique > 1`.
    fn overview(unique: u64) -> Value {
        let truncated = unique > 1;
        json!({
            "error_log_highlights":[{"seq":7,"level":"E","tag":"A","message":"x","timestamp_utc":"2026-11-28T01:23:45.123Z","frame_index_hint":null,"t_ms":null}],
            "total_error_logs":40,"unique_error_logs":unique,"error_logs_truncated":truncated,
            "screens":[{"start_ns":1}],"logcat_completeness_detail":{"status":"complete"}
        })
    }

    #[test]
    fn continuation_appears_only_while_groups_remain() {
        let args =
            json!({"package":"com.example","tag":"Auth","exclude_tags":["Vendor"],"max_errors":1});
        let args = args.as_object().unwrap();
        let mut more = overview(3);
        project(
            &mut more,
            ProtocolVersion::V2025_11_25,
            Zone::UTC,
            Detail::Full,
        );
        assert_eq!(more["noise_candidates"], json!([]));
        assert_eq!(more["logcat_completeness"]["status"], "complete");
        assert_eq!(more["screens"][0]["start_offset_ms"], Value::Null);
        let groups = error_groups(&mut more, &json!("b1"), args);
        assert_eq!(groups["logs"][0]["level"], "E");
        assert_eq!(
            groups["continuation"],
            json!({"tool":"arb_timeline_overview","arguments":{"bundle_id":"b1","max_error_logs":3,"package":"com.example","tag":"Auth","exclude_tags":["Vendor"]}})
        );
        assert_eq!(
            groups["raw_query"],
            json!({"tool":"arb_query_logs","arguments":{"bundle_id":"b1","min_level":"E","bucket":"main","package":"com.example","tag":"Auth","exclude_tags":["Vendor"]}})
        );
        assert_eq!(
            (
                &groups["total_matched"],
                &groups["unique_count"],
                &groups["returned_count"],
                &groups["has_more"]
            ),
            (&json!(40), &json!(3), &json!(1), &json!(true))
        );
        let mut done = overview(1);
        let groups = error_groups(&mut done, &json!("b1"), &serde_json::Map::new());
        assert_eq!(groups["continuation"], Value::Null);
        assert_eq!(
            groups["raw_query"]["arguments"],
            json!({"bundle_id":"b1","min_level":"E","bucket":"main"})
        );
        // The daemon request carries the same filters the follow-up calls repeat.
        assert_eq!(
            params(json!("b1"), Some(&json!(1)), args),
            json!({"bundle_id":"b1","max_error_logs":1,"package":"com.example","tag":"Auth","exclude_tags":["Vendor"]})
        );
    }

    #[test]
    fn legacy_versions_keep_the_detail_field_and_host_time_is_opt_in() {
        let mut legacy = overview(1);
        project(
            &mut legacy,
            ProtocolVersion::V2025_03_26,
            Zone::fixed(9 * 3600),
            Detail::Full,
        );
        assert_eq!(legacy["logcat_completeness_detail"]["status"], "complete");
        assert_eq!(
            legacy["error_log_highlights"][0]["timestamp_local"],
            "2026-11-28T10:23:45.123+09:00"
        );
    }

    /// `detail: "summary"` keeps the field names, cuts only the bulky lists to their newest
    /// rows and says so; `full` (the default) keeps every row.
    #[test]
    fn summary_detail_cuts_only_bulky_lists_and_reports_each_cut() {
        let rows = |n: u64, key: &str| -> Value {
            (0..n).map(|i| json!({ key: i })).collect::<Vec<_>>().into()
        };
        let daemon = json!({
            "bundle_id":"b1","screens":rows(20, "start_ns"),"taps":rows(13, "tap_index"),
            "injected_inputs":rows(3, "source_log_seq"),"crashes":rows(30, "seq"),
            "process_events":rows(40, "seq"),"warnings":[{"code":"w"}],
            "noise_candidates":[{"tag":"Vendor"},{"tag":"vendor"},{"tag":"Hal"}],
        });
        let mut full = daemon.clone();
        project(
            &mut full,
            ProtocolVersion::V2025_11_25,
            Zone::UTC,
            Detail::Full,
        );
        assert_eq!(full["screens"].as_array().unwrap().len(), 20);
        assert_eq!(full["detail_applied"], "full");
        assert_eq!(full["summary_truncation"], Value::Null);
        assert_eq!(full["suggested_exclude_tags"], json!(["Vendor", "Hal"]));
        let mut summary = daemon;
        project(
            &mut summary,
            ProtocolVersion::V2025_11_25,
            Zone::UTC,
            Detail::Summary,
        );
        let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(keys(&summary), keys(&full));
        assert_eq!(summary["detail_applied"], "summary");
        assert_eq!(summary["screens"].as_array().unwrap().len(), SUMMARY_ROWS);
        assert_eq!(
            summary["screens"][0]["start_ns"], 8,
            "the newest rows are kept"
        );
        assert_eq!(summary["taps"][0]["tap_index"], 1);
        assert_eq!(summary["injected_inputs"], full["injected_inputs"]);
        for field in ["crashes", "process_events", "warnings", "noise_candidates"] {
            assert_eq!(summary[field], full[field], "{field}");
        }
        assert_eq!(
            summary["summary_truncation"]["truncated"],
            json!([{"field":"screens","total":20,"returned":12},{"field":"taps","total":13,"returned":12}])
        );
        assert!(
            summary["summary_truncation"]["hint"]
                .as_str()
                .unwrap()
                .contains("detail: \"full\"")
        );
        let args = json!({"detail":"summary"});
        assert_eq!(
            params(json!("b1"), None, args.as_object().unwrap())["max_error_logs"],
            SUMMARY_GROUPS
        );
        assert_eq!(
            params(json!("b1"), Some(&json!(3)), args.as_object().unwrap())["max_error_logs"],
            3
        );
        assert!(
            params(json!("b1"), None, &serde_json::Map::new())
                .get("max_error_logs")
                .is_none()
        );
        assert_eq!(
            merge_tags(Some(&json!(["A"])), ["a", "B"].into_iter()),
            vec!["A".to_owned(), "B".to_owned()]
        );
    }
}

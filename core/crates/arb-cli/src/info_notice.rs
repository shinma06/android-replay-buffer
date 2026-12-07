//! Human CLI lines for the `info_codes` of a daemon result, rendered from `info_code_rows` of
//! `docs/specs/ui-feedback-contract-table.json` (the same rows the IDE and MCP are checked
//! against).

use std::sync::LazyLock;

use serde_json::Value;

const TABLE: &str = include_str!("../../../../docs/specs/ui-feedback-contract-table.json");

/// `(code, cli)` for every row; `cli` is `None` when the CLI intentionally shows nothing.
static ROWS: LazyLock<Vec<(String, Option<String>)>> = LazyLock::new(|| {
    let doc: Value = serde_json::from_str(TABLE).unwrap_or(Value::Null);
    doc["info_code_rows"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|row| {
            let code = row["code"].as_str()?.to_owned();
            Some((code, row["cli"].as_str().map(str::to_owned)))
        })
        .collect()
});

/// The CLI line for each distinct info code in `value`, in the daemon's order. `<id>` becomes
/// the result's `bundle_id`; a text that names `<id>` prints nothing without one. Codes without
/// a row or with a `null` CLI text print nothing.
pub(crate) fn lines(value: &Value) -> Vec<String> {
    let bundle_id = value["bundle_id"].as_str();
    let mut seen: Vec<&str> = Vec::new();
    let mut out = Vec::new();
    for code in value["info_codes"].as_array().into_iter().flatten() {
        let Some(code) = code.as_str() else { continue };
        if seen.contains(&code) {
            continue;
        }
        seen.push(code);
        let text = ROWS
            .iter()
            .find(|(known, _)| known == code)
            .and_then(|(_, cli)| cli.as_deref());
        match (text, bundle_id) {
            (Some(text), Some(id)) => out.push(text.replace("<id>", id)),
            // A text naming `<id>` is skipped when nothing was saved (`failed_retryable`).
            (Some(text), None) if !text.contains("<id>") => out.push(text.to_owned()),
            _ => {}
        }
    }
    out
}

/// The info codes that have a row in the table.
#[cfg(test)]
pub(crate) fn known_codes() -> Vec<&'static str> {
    ROWS.iter().map(|(code, _)| code.as_str()).collect()
}

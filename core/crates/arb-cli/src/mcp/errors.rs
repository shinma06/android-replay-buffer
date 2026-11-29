use super::{JSONRPC_INVALID_PARAMS, validate::Violation, version::ProtocolVersion};
use crate::rpc::RpcClientError;
use serde_json::{Value, json};
/// PNG export never replaces a file, so the remedy is always a new destination.
const EXPORT_PNG_CONFLICT: &str = "Existing files are never overwritten. Pass a new output_path, or output_dir for an auto-named file.";

#[derive(Debug)]
pub(crate) struct Failure {
    pub(super) rpc_code: i32,
    pub(super) label: &'static str,
    pub(super) message: String,
    pub(super) detail: Option<Value>,
    pub(super) hint: Option<String>,
}
impl Failure {
    pub(super) fn new(code: i32, label: &'static str, message: impl Into<String>) -> Self {
        Self {
            rpc_code: code,
            label,
            message: message.into(),
            detail: None,
            hint: None,
        }
    }
    pub(super) fn invalid(message: impl Into<String>) -> Self {
        Self::new(JSONRPC_INVALID_PARAMS, "INVALID_PARAMS", message)
    }
    pub(super) fn unavailable(message: impl Into<String>) -> Self {
        Self::new(-32000, "DAEMON_UNAVAILABLE", message)
    }
    pub(crate) fn from_rpc(e: RpcClientError) -> Self {
        match e {
            RpcClientError::Rpc {
                code,
                message,
                error_code,
                details,
            } => Self {
                detail: details.map(|details| json!({"details": details})),
                ..Self::new(
                    code,
                    error_code
                        .as_deref()
                        .and_then(super::catalog::known_error_label)
                        .unwrap_or_else(|| arb_os::rpc::error_label(code)),
                    message,
                )
            },
            _ => Self::unavailable(e.to_string()),
        }
    }
    pub(super) fn from_violation(tool: &str, mut violation: Violation) -> Self {
        if tool == "arb_query_logs" && violation.details["field"] == "limit" {
            super::project::logs::limit_hint(&mut violation.hint);
        }
        let hint = match (tool, violation.details["unknown"].as_str()) {
            ("arb_screenshot", Some("overwrite")) => "Pass a different output_path.".into(),
            ("arb_export_frame_png", Some("overwrite")) => EXPORT_PNG_CONFLICT.into(),
            ("arb_export_trim", Some("trash_original")) => {
                "To move the source bundle to trash, call arb_trash_bundle.".into()
            }
            _ => violation.hint,
        };
        Self {
            detail: Some(json!({"details":violation.details})),
            hint: Some(hint),
            ..Self::invalid(violation.message)
        }
    }

    pub(super) fn add_save(&mut self, save: Value) {
        let detail = self.detail.get_or_insert_with(|| json!({}));
        detail["bundle_id"] = save["bundle_id"].clone();
        detail["save"] = save;
    }

    pub(super) fn for_tool(mut self, tool: &str, version: ProtocolVersion) -> Self {
        if self.label == "CONFLICT" {
            let hint = match tool {
                "arb_screenshot"
                    if self
                        .detail
                        .as_ref()
                        .is_some_and(|d| d["details"]["reason"] == "already_exists") =>
                {
                    if version.allows_legacy_screenshot_overwrite() {
                        Some(
                            "Pass a different output_path, or overwrite: true to replace the file.",
                        )
                    } else {
                        Some("Pass a different output_path.")
                    }
                }
                "arb_export_frame_png" => Some(EXPORT_PNG_CONFLICT),
                _ => None,
            };
            self.hint = hint.map(str::to_owned);
        }
        self
    }

    pub(crate) fn result(&self, version: ProtocolVersion) -> Value {
        let mut body = self.detail.clone().unwrap_or_else(|| json!({}));
        // Category and retry policy are shared with the CLI; the text is the MCP English view.
        let (kind, _, retryable) =
            arb_os::rpc::error_guidance_with_details(self.label, body.get("details"));
        let hint = super::english::error_hint(self.label, body.get("details"));
        body["kind"] = json!(kind);
        body["hint"] = json!(
            self.hint
                .as_deref()
                .filter(|h| !super::english::has_japanese(h))
                .unwrap_or(&hint)
        );
        body["retryable"] = json!(retryable);
        body["error_code"] = json!(self.label);
        body["rpc_code"] = json!(self.rpc_code);
        body["message"] = json!(super::english::error_message(self.label, &self.message));
        if let Some(cause) = body.pointer_mut("/details/cause")
            && let Some(text) = cause.as_str()
        {
            *cause = json!(super::english::error_cause(text));
        }
        super::output::error(body, version)
    }
}
impl From<String> for Failure {
    fn from(s: String) -> Self {
        Self::invalid(s)
    }
}
impl From<&str> for Failure {
    fn from(s: &str) -> Self {
        Self::invalid(s)
    }
}

#[cfg(test)]
mod tests {
    use super::{Failure, ProtocolVersion};
    use crate::rpc::RpcClientError;
    use serde_json::json;

    /// Daemon error sentences in `message` and `details.cause` reach MCP clients in English,
    /// with their parameters, on every protocol revision.
    #[test]
    fn daemon_error_message_and_cause_are_english_with_their_facts() {
        let daemon = |message: &str, details| {
            Failure::from_rpc(RpcClientError::Rpc {
                code: -32602,
                message: message.into(),
                error_code: Some("INVALID_PARAMS".into()),
                details: Some(details),
            })
        };
        let reason = "start_offset_ms (5000) は end_offset_ms (10) 以下にしてください。";
        let failure = daemon(
            &format!("指定された引数を確認してください。 {reason}"),
            json!({"cause": reason}),
        );
        let text = "start_offset_ms (5000) must be <= end_offset_ms (10).";
        for version in ProtocolVersion::ALL {
            let result = failure.result(version);
            let body = result.get("structuredContent").cloned().unwrap_or_else(|| {
                serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
            });
            assert!(
                !super::super::english::has_japanese(&result.to_string()),
                "{result}"
            );
            assert_eq!(body["details"]["cause"], text, "{version:?}");
            assert_eq!(body["message"], format!("Invalid arguments. {text}"));
        }
        let path = daemon(
            "保存データを読み書きできませんでした。",
            json!({"cause": "remove_staging_dir /home/山田/x: Permission denied (os error 13)"}),
        )
        .result(ProtocolVersion::V2025_11_25);
        assert_eq!(
            path["structuredContent"]["details"]["cause"],
            "remove_staging_dir /home/山田/x: Permission denied (os error 13)",
            "a recorded path is data, not daemon prose"
        );
        assert_eq!(
            path["structuredContent"]["message"],
            "Could not read or write saved data."
        );
        let stale = Failure::from_rpc(RpcClientError::Rpc {
            code: -32601,
            message: "GC プレビューには arbd の更新が必要です".into(),
            error_code: None,
            details: None,
        })
        .result(ProtocolVersion::V2025_11_25);
        assert_eq!(
            stale["structuredContent"]["message"],
            "GC preview (dry_run) requires a newer arbd."
        );
    }
}

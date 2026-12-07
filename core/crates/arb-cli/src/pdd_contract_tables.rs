//! PDD SSOT `docs/specs/ui-feedback-contract-table.json`: CLI exit codes, MCP `isError` and the
//! transport/business error split, checked row by row (the Kotlin IDE tests check the same rows).

use serde_json::Value;

use crate::rpc::RpcClientError;
use crate::{CliError, info_notice, mcp, save_outcome_failed};

const TABLE: &str = include_str!("../../../../docs/specs/ui-feedback-contract-table.json");

fn rows(key: &str) -> Vec<Value> {
    let doc: Value = serde_json::from_str(TABLE).expect("contract table must be valid JSON");
    doc[key]
        .as_array()
        .unwrap_or_else(|| panic!("`{key}` must be an array"))
        .clone()
}

#[test]
fn save_rows_match_cli_exit_code_and_mcp_is_error() {
    let rows = rows("save_rows");
    assert!(rows.len() >= 5);
    for row in rows {
        let id = row["id"].as_str().unwrap();
        let response = &row["response"];
        let expected = &row["expected"];
        let exit_code = if save_outcome_failed(response) {
            CliError::save_failed_already_emitted().exit_code
        } else {
            0
        };
        assert_eq!(
            Some(u64::from(exit_code)),
            expected["cli_exit_code"].as_u64(),
            "{id}: CLI exit code"
        );
        let mcp = mcp::save_content(response.clone());
        assert_eq!(
            Some(mcp.is_err()),
            expected["mcp_is_error"].as_bool(),
            "{id}: MCP isError"
        );
        let echoed = match mcp {
            Ok(output) => output.body,
            Err(failure) => {
                failure.result(mcp::ProtocolVersion::default())["structuredContent"].clone()
            }
        };
        assert_eq!(
            echoed["error_code"], expected["mcp_error_code"],
            "{id}: structured error code"
        );
        assert_eq!(
            echoed["job"]["job_id"], response["job"]["job_id"],
            "{id}: MCP content preserves job_id"
        );
        assert_eq!(expected["mcp_preserves_job_id"], true, "{id}");
    }
}

#[test]
fn error_rows_match_cli_exit_code_and_transport_split() {
    let rows = rows("error_rows");
    assert!(rows.len() >= 8);
    for row in rows {
        let id = row["id"].as_str().unwrap();
        let failure = &row["failure"];
        let err = match failure["kind"].as_str().unwrap() {
            "rpc_error" => RpcClientError::Rpc {
                details: failure.get("details").cloned(),
                error_code: failure["error_code"].as_str().map(str::to_owned),
                code: i32::try_from(failure["code"].as_i64().unwrap()).unwrap(),
                message: "contract".to_owned(),
            },
            "eof" => RpcClientError::UnexpectedEof,
            "io" => RpcClientError::Io(std::io::Error::from(std::io::ErrorKind::BrokenPipe)),
            "timeout" => RpcClientError::Timeout,
            other => panic!("{id}: unknown failure kind `{other}`"),
        };
        let expected = &row["expected"];
        assert_eq!(
            Some(err.is_transport()),
            expected["is_transport"].as_bool(),
            "{id}: transport vs business error"
        );
        let duplicate = match failure["kind"].as_str().unwrap() {
            "rpc_error" => RpcClientError::Rpc {
                details: failure.get("details").cloned(),
                error_code: failure["error_code"].as_str().map(str::to_owned),
                code: i32::try_from(failure["code"].as_i64().unwrap()).unwrap(),
                message: "contract".into(),
            },
            _ => RpcClientError::UnexpectedEof,
        };
        let body = mcp::Failure::from_rpc(duplicate).result(mcp::ProtocolVersion::default());
        assert_eq!(
            body["structuredContent"]["details"], failure["details"],
            "{id}"
        );
        if let Some(retryable) = expected.get("retryable") {
            assert_eq!(&body["structuredContent"]["retryable"], retryable, "{id}");
        }
        let cli = CliError::from_rpc(err);
        let cli_json: Value =
            serde_json::from_str(&crate::format_error(crate::OutputFormat::Json, &cli)).unwrap();
        assert_eq!(cli_json["error"]["details"], failure["details"], "{id}");
        if failure["kind"] == "rpc_error" {
            assert_eq!(
                cli_json["error"]["error_code"], expected["mcp_error_code"],
                "{id}"
            );
            // Same recovery, independent surfaces: the CLI keeps the shared Japanese guidance and
            // MCP carries its English projection of the same error code and details.
            let (_, cli_hint, _) = arb_os::rpc::error_guidance_with_details(
                expected["mcp_error_code"].as_str().unwrap(),
                failure.get("details"),
            );
            assert_eq!(cli_json["error"]["hint"], cli_hint.as_ref(), "{id}");
            let mcp_hint = body["structuredContent"]["hint"].as_str().unwrap();
            assert!(
                !mcp_hint.is_empty() && !mcp::has_japanese(mcp_hint),
                "{id}: {mcp_hint}"
            );
        }
        assert_eq!(
            body["structuredContent"]["error_code"], expected["mcp_error_code"],
            "{id}: MCP error"
        );
        assert_eq!(
            Some(u64::from(cli.exit_code)),
            expected["cli_exit_code"].as_u64(),
            "{id}: CLI exit code"
        );
    }
}

#[test]
fn silent_success_rows_validate_cli_png_paths_before_rpc() {
    for row in rows("silent_success_rows")
        .iter()
        .filter(|row| row["details"].get("allowed_extensions").is_some())
    {
        let path = row["arguments"]["output_path"].as_str().unwrap().to_owned();
        let mut args = if row["tool"] == "arb_screenshot" {
            vec!["screenshot", "--out"]
        } else if row["tool"] == "arb_export_trim" {
            vec!["share-mp4", "fixture", "--out"]
        } else {
            vec!["export-png", "fixture", "--frame", "0", "--out"]
        }
        .into_iter()
        .map(str::to_owned)
        .collect::<Vec<_>>();
        args.push(path);
        let err = crate::parse_args(&args).unwrap_err();
        assert_eq!(err.details.as_ref(), Some(&row["details"]));
        assert_eq!(err.error_code.as_deref(), row["error"].as_str());
        *args.last_mut().unwrap() = format!(
            "frame{}",
            row["details"]["allowed_extensions"][0]
                .as_str()
                .unwrap()
                .to_uppercase()
        );
        assert!(crate::parse_args(&args).is_ok());
    }
}

/// Every info code `arbd` emits on a save outcome has a row, and every non-null row text is what
/// the human CLI (`emit_value`) and the MCP summary actually print for an outcome carrying it.
#[test]
fn info_code_rows_are_rendered_by_cli_and_mcp() {
    let rows = rows("info_code_rows");
    let codes: Vec<&str> = rows.iter().map(|r| r["code"].as_str().unwrap()).collect();
    assert_eq!(
        codes,
        arb_core::info_code::SAVE_INFO_CODES,
        "one row per emitted code, in order"
    );
    assert_eq!(info_notice::known_codes(), codes);
    for row in &rows {
        let code = row["code"].as_str().unwrap();
        let mut outcome = serde_json::json!({
            "bundle_id": "b<1>", "actual_video_duration_ms": 5000, "video_frame_count": 150,
            "log_count": 3, "warnings": [], "info_codes": [code, code],
        });
        if code == arb_core::info_code::NOT_GC_MANAGED {
            outcome["storage_scope"] = Value::from("unmanaged");
        }
        let cli = info_notice::lines(&outcome);
        match row["cli"].as_str() {
            Some(text) => assert_eq!(cli, [text.replace("<id>", "b<1>")], "{code}: CLI line"),
            None => assert!(cli.is_empty(), "{code}: CLI must stay silent"),
        }
        assert!(
            !cli.iter().any(|l| l.contains("<id>")),
            "{code}: placeholder replaced"
        );
        for line in &cli {
            assert!(
                mcp::has_japanese(line),
                "{code}: human CLI text is Japanese"
            );
        }
        let summary = mcp::summarize_tool_result("arb_save", &outcome);
        if let Some(text) = row["mcp"].as_str() {
            assert!(
                summary.contains(text),
                "{code}: MCP arb_save summary `{summary}`"
            );
        }
        assert!(!mcp::has_japanese(&summary), "{code}: MCP stays English");
        let inspected = serde_json::json!({"bundle_id":"b<1>","save":outcome,"crashes":[],"process_events":[],
            "error_logs":{"unique_count":0},"taps":[],"injected_inputs":[],"warnings":[]});
        let summary = mcp::summarize_tool_result("arb_save_and_inspect", &inspected);
        if let Some(text) = row["mcp"].as_str() {
            assert!(
                summary.contains(text),
                "{code}: MCP save_and_inspect summary `{summary}`"
            );
        }
    }
    // A failed_retryable save has no bundle: a text that names `<id>` must not be printed with
    // the placeholder (nothing was saved, so there is nothing to unregister), while a code
    // without `<id>` still shows.
    let failed = serde_json::json!({
        "bundle_id": null, "job": {"state": "failed_retryable"}, "storage_scope": "unmanaged",
        "info_codes": [arb_core::info_code::NOT_GC_MANAGED, arb_core::info_code::CREATED_DEST_DIR],
    });
    let created = rows
        .iter()
        .find(|r| r["code"] == arb_core::info_code::CREATED_DEST_DIR)
        .and_then(|r| r["cli"].as_str())
        .expect("created_dest_dir cli text");
    assert_eq!(
        info_notice::lines(&failed),
        [created],
        "failed_retryable + unmanaged: no `<id>` notice, created_dest_dir stays"
    );
    let only_unmanaged = serde_json::json!({
        "bundle_id": null, "job": {"state": "failed_retryable"}, "storage_scope": "unmanaged",
        "info_codes": [arb_core::info_code::NOT_GC_MANAGED],
    });
    assert_eq!(
        info_notice::lines(&only_unmanaged),
        Vec::<String>::new(),
        "failed_retryable + unmanaged alone prints nothing"
    );
    let managed = serde_json::json!({"bundle_id":"b1","info_codes":["future_code"]});
    assert!(
        info_notice::lines(&managed).is_empty(),
        "unknown codes print nothing"
    );
}

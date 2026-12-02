use super::super::{Failure, McpServer, ToolOutput};
use crate::mcp::args::{optional_abs_path, require_bundle_target};
use serde_json::{Map, Value, json};
impl McpServer {
    pub(in crate::mcp) fn tool_export_trim(
        &mut self,
        args: &Map<String, Value>,
    ) -> Result<ToolOutput, Failure> {
        let bundle_id = require_bundle_target(args)?;
        let format = args
            .get("format")
            .and_then(Value::as_str)
            .unwrap_or("share_mp4");
        let trash_original = args
            .get("trash_original")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let burn_taps = args
            .get("burn_taps")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        let include_share_mp4 = args
            .get("include_share_mp4")
            .and_then(Value::as_bool)
            .unwrap_or(true);

        let (mut resp, path_field) = match format {
            "share_mp4" => {
                let resp = self.call_daemon(
                    "export.share_mp4",
                    &json!({
                        "bundle_id": bundle_id,
                        "in_frame_index": args.get("in_frame_index"),
                        "out_frame_index": args.get("out_frame_index"),
                        "in_time_ns": args.get("in_time_ns"),
                        "out_time_ns": args.get("out_time_ns"),
                        "output_path": optional_abs_path(args, "output_path")?,
                        "dest_dir": optional_abs_path(args, "dest_dir")?,
                        "keep_bundle": args.get("keep_bundle").and_then(Value::as_bool).unwrap_or(false),
                        "burn_taps": burn_taps,
                        "trash_original": trash_original,
                        "holder_pid": std::process::id(),
                    }),
                )?;
                (resp, "share_mp4_path")
            }
            "bundle" => {
                let resp = self.call_daemon(
                    "export.trim",
                    &json!({
                        "bundle_id_or_path": bundle_id,
                        "in_frame_index": args.get("in_frame_index"),
                        "out_frame_index": args.get("out_frame_index"),
                        "in_time_ns": args.get("in_time_ns"),
                        "out_time_ns": args.get("out_time_ns"),
                        "include_share_mp4": include_share_mp4,
                        "share_output_path": optional_abs_path(args, "output_path")?,
                        "burn_taps": burn_taps,
                        "dest_dir": optional_abs_path(args, "dest_dir")?,
                        "trash_original": trash_original,
                        "holder_pid": std::process::id(),
                    }),
                )?;
                (resp, "bundle_path")
            }
            other => {
                return Err(Failure::invalid(format!(
                    "unsupported export format: {other}"
                )));
            }
        };
        let path = std::path::Path::new(
            resp[path_field]
                .as_str()
                .ok_or_else(|| Failure::unavailable("the export response has no output path"))?,
        );
        let uri = url::Url::from_file_path(path)
            .map_err(|()| Failure::unavailable("the export path is not absolute"))?;
        resp["file_uri"] = json!(uri.as_str());
        // MP4 files and bundle directories are local outputs, not `resources/read` streams; only
        // a new bundle's manifest is a readable resource.
        let links: Vec<_> = ["bundle_id", "trimmed_bundle_id"]
            .into_iter()
            .filter(|key| resp[*key].is_string())
            .map(|key| crate::mcp::resources::bundle_link(&resp[key], "manifest"))
            .collect();
        resp["output_path"] = resp[path_field].clone();
        let explicit_destination = args.contains_key("dest_dir")
            || (format == "share_mp4" && args.contains_key("output_path"));
        merge_info_codes(
            &mut resp,
            (!explicit_destination).then_some("default_export_dir"),
        );
        Ok(ToolOutput::new(resp).with_links(links))
    }

    pub(in crate::mcp) fn tool_export_frame_png(
        &mut self,
        args: &Map<String, Value>,
    ) -> Result<ToolOutput, Failure> {
        let bundle_id = require_bundle_target(args)?;
        let frame_index = args
            .get("frame_index")
            .and_then(Value::as_u64)
            .ok_or_else(|| "arb_export_frame_png requires integer `frame_index`".to_owned())?;
        // Exactly one destination (schema `oneOf`). Neither form replaces an existing file.
        let mut resp = self.call_daemon(
            "export.png",
            &json!({
                "bundle_id_or_path": bundle_id,
                "frame_index": frame_index,
                "output_path": optional_abs_path(args, "output_path")?,
                "output_dir": optional_abs_path(args, "output_dir")?,
            }),
        )?;
        let path = std::path::PathBuf::from(
            resp["output_path"]
                .as_str()
                .ok_or_else(|| Failure::unavailable("the export response has no output path"))?,
        );
        let uri = url::Url::from_file_path(&path)
            .map_err(|()| Failure::unavailable("the export path is not absolute"))?;
        resp["file_uri"] = json!(uri.as_str());
        // Like a screenshot, the written PNG is readable through `resources/read` in this
        // session, for exactly the bytes written now.
        let mut links = Vec::new();
        if let Some(digest) = crate::mcp::resources::png_digest(&path) {
            self.remember_png(&uri, &digest);
            links.push(crate::mcp::resources::ResourceLink::png(&path, uri));
        }
        Ok(ToolOutput::new(resp).with_links(links))
    }
}

/// The daemon's own `info_codes` stay in order; MCP only adds its code (`default_export_dir`
/// when the caller named no destination), each code once.
fn merge_info_codes(resp: &mut Value, added: Option<&str>) {
    let mut codes: Vec<Value> = resp["info_codes"].as_array().cloned().unwrap_or_default();
    if let Some(code) = added
        && !codes.iter().any(|c| c == code)
    {
        codes.push(json!(code));
    }
    resp["info_codes"] = Value::Array(codes);
}

#[cfg(test)]
mod tests {
    use super::merge_info_codes;
    use serde_json::json;

    #[test]
    fn daemon_info_codes_survive_the_mcp_destination_code() {
        for (daemon, explicit, expected) in [
            (json!({}), false, json!(["default_export_dir"])),
            (json!({}), true, json!([])),
            (
                json!({"info_codes":["overlay_split_held_frames"]}),
                false,
                json!(["overlay_split_held_frames", "default_export_dir"]),
            ),
            (
                json!({"info_codes":["default_export_dir","x"]}),
                false,
                json!(["default_export_dir", "x"]),
            ),
            (json!({"info_codes":["x"]}), true, json!(["x"])),
        ] {
            let mut resp = daemon;
            merge_info_codes(&mut resp, (!explicit).then_some("default_export_dir"));
            assert_eq!(resp["info_codes"], expected);
        }
    }
}

use super::super::{Failure, McpServer, ToolOutput};
use crate::mcp::{
    args::require_bundle_target,
    image_block,
    project::{self, logs::Fields, time::Zone},
    resources, take_png, typed_image_block,
};
use serde_json::{Map, Value, json};
impl McpServer {
    pub(in crate::mcp) fn tool_timeline_overview(
        &mut self,
        args: &Map<String, Value>,
    ) -> Result<ToolOutput, Failure> {
        let bundle_id = require_bundle_target(args)?;
        let params = project::overview::params(json!(bundle_id), args.get("max_error_logs"), args);
        let mut resp = self.call_daemon("timeline.overview", &params)?;
        let detail = project::overview::Detail::from_args(args);
        project::overview::project(&mut resp, self.version, Zone::from_args(args), detail);
        Ok(ToolOutput::new(resp))
    }

    pub(in crate::mcp) fn tool_query_logs(
        &mut self,
        args: &Map<String, Value>,
    ) -> Result<ToolOutput, Failure> {
        let bundle_id = require_bundle_target(args)?;
        let mut params = args.clone();
        params.insert(
            "bundle_id_or_path".to_owned(),
            Value::String(bundle_id.clone()),
        );
        for local in ["bundle_id", "fields", "time_zone"] {
            params.remove(local);
        }
        let package = package_arg(args);
        let applied = self.noise_exclusions(&bundle_id, &mut params)?;
        // The existing MCP schema advertises Android's legacy ASSERT abbreviation.
        if params
            .get("level")
            .and_then(Value::as_str)
            .is_some_and(|v| v.eq_ignore_ascii_case("A"))
        {
            params.insert("level".into(), Value::String("F".into()));
        }
        params.entry("limit").or_insert(json!(100));
        params.entry("bucket").or_insert(json!("main"));
        let page = self.call_daemon("bundle.query_logs", &Value::Object(params))?;
        let fields = Fields::from_args(args);
        let mut body = project::logs::project(page, fields, Zone::from_args(args));
        if let Some(tags) = applied {
            body["applied_exclude_tags"] = json!(tags);
        }
        self.warn_package_not_seen(&bundle_id, package.as_deref(), &mut body)?;
        Ok(ToolOutput::new(body))
    }

    /// An empty log page filtered by a `package` that appears nowhere in the bundle carries the
    /// overview's `package_not_seen` warning (same `known_packages_sample`), so a typo is never a
    /// silent empty result. A seen package with no rows in the range is not warned.
    pub(in crate::mcp) fn warn_package_not_seen(
        &mut self,
        bundle: &str,
        package: Option<&str>,
        body: &mut Value,
    ) -> Result<(), Failure> {
        let Some(package) = package.filter(|_| body["total_matched"] == 0) else {
            return Ok(());
        };
        let request = json!({"bundle_id":bundle,"package":package,"max_error_logs":0});
        let overview = self.call_daemon("timeline.overview", &request)?;
        let Some(seen) = overview["warnings"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|w| w["code"] == "package_not_seen")
        else {
            return Ok(());
        };
        let sample = seen["details"]["known_packages_sample"].clone();
        let tip = if sample.as_array().is_some_and(|a| !a.is_empty()) {
            " Pick a name from known_packages_sample."
        } else {
            ""
        };
        let warning = json!({
            "code": "package_not_seen",
            "message": format!("Package {package} does not appear in this bundle's logs, crashes, process events or screens, so no rows matched.{tip}"),
            "details": {"package": package, "known_packages_sample": sample},
        });
        match body.get_mut("warnings").and_then(Value::as_array_mut) {
            Some(warnings) => warnings.push(warning),
            None => body["warnings"] = json!([warning]),
        }
        Ok(())
    }

    /// Opt-in noise exclusion (#574 keeps it off by default). With `exclude_noise_candidates:
    /// true` the flag is consumed here: the bundle's `noise_candidates` for the same
    /// `package`/`tag`/`exclude_tags` are merged into `exclude_tags`. Candidates never include a
    /// tag with an F row or a crash origin, so no Fatal or crash row is hidden. Returns every tag
    /// the page excludes, or `None` when the flag is absent or false.
    pub(in crate::mcp) fn noise_exclusions(
        &mut self,
        bundle: &str,
        params: &mut Map<String, Value>,
    ) -> Result<Option<Vec<String>>, Failure> {
        if params.remove("exclude_noise_candidates") != Some(Value::Bool(true)) {
            return Ok(None);
        }
        let request = project::overview::params(json!(bundle), Some(&json!(0)), params);
        let overview = self.call_daemon("timeline.overview", &request)?;
        let candidates = overview["noise_candidates"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|c| c["tag"].as_str());
        let tags = project::overview::merge_tags(params.get("exclude_tags"), candidates);
        if !tags.is_empty() {
            params.insert("exclude_tags".into(), json!(tags));
        }
        Ok(Some(tags))
    }

    /// Metadata comes first and is never replaced; `include_images` only adds the rendered image:
    /// a JPEG tile by default (quality 80, longer edge at most 1024 px) or the lossless PNG with
    /// `image_format: "png"` (#586-G). The cached PNG and `png_path` are the same either way.
    pub(in crate::mcp) fn tool_inspect_frames(
        &mut self,
        args: &Map<String, Value>,
    ) -> Result<ToolOutput, Failure> {
        let bundle_id = require_bundle_target(args)?;
        let mut params = args.clone();
        params.insert("bundle_id".to_owned(), json!(bundle_id));
        let inline = params.remove("include_images") == Some(Value::Bool(true));
        let format = match params.remove("image_format") {
            Some(Value::String(f)) if f == "png" => ImageFormat::Png,
            _ => ImageFormat::Jpeg,
        };
        params.insert("metadata_only".into(), json!(true));
        let meta = self.call_daemon("media.inspect_frames", &Value::Object(params.clone()))?;
        if !meta["frames"].is_array() {
            return Err(Failure::new(
                -32601,
                "DAEMON_UNAVAILABLE",
                "update arbd to read frames lazily",
            ));
        }
        let resource_id = self.frame_resource_id(&bundle_id, &meta["bundle_id"])?;
        let links = meta["frame_indices_rendered"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|index| resources::bundle_link(&resource_id, &format!("frame/{index}")))
            .collect();
        let mut body = project::inspect::frames(meta);
        let image = if inline {
            params.insert("metadata_only".into(), json!(false));
            if format == ImageFormat::Jpeg {
                params.insert("image_format".into(), json!("jpeg"));
            }
            let mut rendered = self.call_daemon("media.inspect_frames", &Value::Object(params))?;
            project::inspect::attach_render(&mut body, &rendered);
            Some(match (format, rendered["jpeg"].take()) {
                (ImageFormat::Jpeg, tile @ Value::Object(_)) if tile["base64"].is_string() => {
                    project::inspect::attach_image(&mut body, "jpeg", &tile);
                    typed_image_block(tile["base64"].as_str().unwrap_or_default(), "image/jpeg")
                }
                (requested, _) => {
                    let png = take_png(&mut rendered)?;
                    let size = json!({
                        "bytes_len": rendered["png_bytes_len"],
                        "width": rendered["width"],
                        "height": rendered["height"],
                    });
                    project::inspect::attach_image(&mut body, "png", &size);
                    if requested == ImageFormat::Jpeg {
                        project::inspect::warn_jpeg_unavailable(&mut body);
                    }
                    image_block(&png)
                }
            })
        } else {
            None
        };
        let output = ToolOutput::new(body).with_links(links);
        Ok(match image {
            Some(image) => output.with_image(image),
            None => output,
        })
    }
}

/// The `package` filter as the daemon applies it: trimmed, and blank means no filter.
pub(in crate::mcp) fn package_arg(args: &Map<String, Value>) -> Option<String> {
    args.get("package")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
}

/// The inline image encoding `arb_inspect_frames` was asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ImageFormat {
    Jpeg,
    Png,
}

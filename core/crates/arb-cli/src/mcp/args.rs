//! The same argument groups govern discovery and execution.
use super::{
    catalog,
    validate::{self, Violation},
};
use crate::{absolutize_bundle_target, absolutize_path};
use serde::Deserialize;
use serde_json::{Map, Value, json};
use std::path::Path;

#[derive(Deserialize)]
pub(super) struct Group {
    tools: Vec<String>,
    names: Vec<String>,
    #[serde(default)]
    aliases: bool,
    #[serde(default, rename = "allowEqual")]
    allow_equal: bool,
    #[serde(default)]
    required: bool,
}

fn groups(name: &str) -> impl Iterator<Item = &'static Group> {
    catalog::TABLE
        .argument_groups
        .iter()
        .filter(move |g| g.tools.iter().any(|t| t == name))
}

/// Publishes each group's canonical name only. Deprecated aliases stay accepted by [`normalize`],
/// which folds them into the canonical name before the schema sees the arguments.
pub(super) fn describe(name: &str, schema: &mut Value) {
    let mut exclusions = Vec::new();
    for group in groups(name) {
        if group.required {
            let required = schema["required"]
                .as_array_mut()
                .map_or_else(Vec::new, std::mem::take);
            let canonical = json!(group.names[0]);
            schema["required"] = Value::Array(
                required
                    .into_iter()
                    .filter(|k| *k != canonical)
                    .chain(std::iter::once(canonical.clone()))
                    .collect(),
            );
        }
        // Aliases are not listed, and JSON Schema cannot compare two sibling values.
        if group.aliases {
            continue;
        }
        for (i, a) in group.names.iter().enumerate() {
            for b in &group.names[i + 1..] {
                exclusions.push(json!({"not":{"required":[a,b]}}));
            }
        }
    }
    if !exclusions.is_empty() {
        schema["allOf"] = Value::Array(exclusions);
    }
}

/// Checks every argument group, folds aliases into their canonical name, then validates.
///
/// Within a group, every supplied name is compared: equal values are one argument when the group
/// `allowEqual`s it; any other combination is reported with all supplied names.
pub(super) fn normalize(
    name: &str,
    schema: &Value,
    mut args: Value,
) -> Result<Map<String, Value>, Violation> {
    let props = &schema["properties"];
    // Report every submitted name even if another required argument is absent.
    for group in groups(name) {
        let canonical = &group.names[0];
        let present: Vec<&str> = group
            .names
            .iter()
            .map(String::as_str)
            .filter(|k| args.get(*k).is_some())
            .collect();
        for alias in present.iter().filter(|_| group.aliases) {
            validate::normalize_integers(&props[canonical], &mut args[*alias]);
        }
        if present.len() > 1 {
            let first = &args[present[0]];
            if !group.allow_equal || present.iter().any(|k| args[*k] != *first) {
                return Err(if group.allow_equal {
                    differing(&present)
                } else if canonical == "output_path" {
                    let dir = present[1];
                    let mut error = Violation::conflicts(&present);
                    error.hint = format!(
                        "Pass either an absolute output_path or {dir} (for automatic naming), not both."
                    );
                    error
                } else {
                    Violation::conflicts(&present)
                });
            }
        }
        if !group.aliases {
            continue;
        }
        for alias in present.iter().filter(|k| **k != canonical) {
            validate::validate(
                &props[canonical],
                &args[*alias],
                &format!("arguments.{alias}"),
            )?;
        }
        if let Some(obj) = args.as_object_mut() {
            for alias in &group.names[1..] {
                if let Some(value) = obj.remove(alias) {
                    obj.insert(canonical.clone(), value);
                }
            }
        }
    }
    validate::normalize_integers(schema, &mut args);
    if name == "arb_inspect_frames" {
        single_crop_target(&args)?;
    }
    if name == "arb_inspect_frames"
        && (args["mode"] == "single"
            || (args["mode"] == "tap_crop"
                && args.get("tap_x").is_some()
                && args.get("tap_y").is_some()))
        && let Some(indices) = args["frame_indices"].as_array()
    {
        if let Some(index) = args.get("frame_index") {
            if indices.as_slice() != std::slice::from_ref(index) {
                return Err(differing(&["frame_index", "frame_indices"]));
            }
        } else if args["mode"] == "single" && indices.len() > 1 {
            return Err(Violation::new(
                "mode single shows one frame.".into(),
                json!({"field":"frame_indices","maxItems":1,"got":indices.len()}),
                "Use mode contact_sheet for several frames.".into(),
            ));
        }
    }
    if name == "arb_export_trim" {
        validate_trim_selection(&args)?;
    }
    validate::validate(schema, &args, "arguments")
        .map_err(|error| argument_error(name, &args, error))?;
    if let Some(path) = args.get("output_path").and_then(Value::as_str)
        && !Path::new(path).is_absolute()
    {
        let dir = if name == "arb_export_trim" {
            "dest_dir"
        } else {
            "output_dir"
        };
        return Err(Violation::new(
            "output_path must be an absolute path.".into(),
            json!({"field":"output_path"}),
            format!("output_path must be an absolute path; or omit output_path and pass {dir}."),
        ));
    }
    let Value::Object(args) = args else {
        unreachable!("tool inputs are object schemas")
    };
    Ok(args)
}

fn validate_trim_selection(args: &Value) -> Result<(), Violation> {
    let frame = ["in_frame_index", "out_frame_index"];
    let time = ["in_time_ns", "out_time_ns"];
    let full = args["full_range"] == true;
    let has_frame = frame.iter().any(|k| args.get(*k).is_some());
    let has_time = time.iter().any(|k| args.get(*k).is_some());
    if (has_frame && has_time) || (full && (has_frame || has_time)) {
        let fields: Vec<_> = full
            .then_some("full_range")
            .into_iter()
            .chain(
                frame
                    .into_iter()
                    .chain(time)
                    .filter(|k| args.get(*k).is_some()),
            )
            .collect();
        let mut error = Violation::conflicts(&fields);
        error.hint = "Pass one frame range, one time range, or full_range: true.".into();
        return Err(error);
    }
    Ok(())
}

fn argument_error(name: &str, args: &Value, error: Violation) -> Violation {
    let format = match name {
        "arb_screenshot" | "arb_export_frame_png" => Some(arb_os::rpc::OutputExtension::Png),
        "arb_export_trim" => Some(arb_os::rpc::OutputExtension::Mp4),
        _ => None,
    };
    if let Some(format) = format
        && error.details["field"] == "output_path"
        && error.details.get("pattern").is_some()
        && let Some(details) = args["output_path"]
            .as_str()
            .and_then(|p| format.error(Path::new(p)))
    {
        let hint = super::english::error_hint("INVALID_PARAMS", Some(&details)).into_owned();
        return Violation::new(hint.clone(), details, hint);
    }
    if error.details.get("any_of_required").is_none()
        && !(name == "arb_export_trim" && error.details.get("one_of_required").is_some())
    {
        return error;
    }
    let (choices, hint) = match name {
        "arb_export_trim" => {
            return Violation::new(
                "Specify the range to export.".into(),
                json!({"one_of_required":["frame_range","time_range","full_range"]}),
                "Pass `full_range: true` for the whole recording, or a frame or time range.".into(),
            );
        }
        "arb_inspect_frames" if args["mode"] == "single" => (
            json!(["frame_index", "frame_indices"]),
            "Pass frame_index or frame_indices.",
        ),
        "arb_inspect_frames" if args.get("tap_x").is_some() && args.get("tap_y").is_some() => (
            json!(["frame_index"]),
            "Pass the target frame_index with direct tap_x/tap_y.",
        ),
        _ => return error,
    };
    Violation::new(
        "Specify the target frame.".into(),
        json!({"field":"frame_index","one_of_required":choices}),
        hint.into(),
    )
}

/// One `tap_crop` target: an injected input, an overview tap, or explicit video pixels.
fn single_crop_target(args: &Value) -> Result<(), Violation> {
    if args.get("injected_index").is_none() {
        return Ok(());
    }
    if let Some(mode) = args["mode"].as_str().filter(|m| *m != "tap_crop") {
        return Err(Violation::new(
            format!("injected_index selects a tap_crop target and is not used by mode {mode}."),
            json!({"field":"injected_index","mode":mode}),
            "Use mode tap_crop with injected_index, or drop it and pass include_tap_marker: true to draw injected inputs.".into(),
        ));
    }
    let present: Vec<&str> = ["injected_index", "tap_index", "tap_x", "tap_y"]
        .into_iter()
        .filter(|k| args.get(*k).is_some())
        .collect();
    if present.len() > 1 {
        let mut error = Violation::conflicts(&present);
        error.hint =
            "Pass injected_index alone, or drop it and pass tap_index or tap_x/tap_y.".into();
        return Err(error);
    }
    Ok(())
}

/// Aliases of one argument were supplied with different values.
fn differing(names: &[&str]) -> Violation {
    let fields = names.join(", ");
    Violation::new(
        format!("{fields} are aliases but have different values."),
        json!({ "conflicts": names }),
        format!(
            "Give {fields} the same value, or pass {} of them.",
            validate::one_of(names)
        ),
    )
}

/// Both save RPCs accept `duration_sec` and `note`, including `save.logs` via its serde alias.
pub(super) fn save_params(args: &Map<String, Value>) -> Result<Value, String> {
    let mut params = Map::new();
    for (public, rpc) in [
        ("duration_secs", "duration_sec"),
        ("note", "note"),
        ("drain_timeout_ms", "drain_timeout_ms"),
    ] {
        if let Some(value) = args.get(public) {
            params.insert(rpc.into(), value.clone());
        }
    }
    if let Some(path) = optional_abs_path(args, "dest_dir")? {
        params.insert("dest_dir".into(), json!(path));
    }
    Ok(Value::Object(params))
}
pub(super) fn require_str<'a>(args: &'a Map<String, Value>, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("missing required non-empty string `{key}`"))
}

pub(super) fn require_bundle_target(args: &Map<String, Value>) -> Result<String, String> {
    let raw = require_str(args, "bundle_id")?;
    absolutize_bundle_target(raw).map_err(|e| e.message)
}

pub(super) fn optional_abs_path(
    args: &Map<String, Value>,
    key: &str,
) -> Result<Option<String>, String> {
    let Some(val) = args.get(key) else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let Some(raw) = val.as_str() else {
        return Err(format!("`{key}` must be a string path"));
    };
    let abs = absolutize_path(Path::new(raw)).map_err(|e| e.message)?;
    Ok(Some(abs.to_string_lossy().into_owned()))
}

/// Resolve the two historical tool names before looking up their canonical catalog entry.
pub(super) fn tool_name<'a>(name: &'a str, args: &mut Value) -> Result<&'a str, Violation> {
    let format = match name {
        "arb_export_share_mp4" => "share_mp4",
        "arb_trim_bundle" => "bundle",
        _ => return Ok(name),
    };
    if let Some(obj) = args.as_object_mut() {
        if let Some(got) = obj.get("format").filter(|v| *v != format) {
            return Err(Violation::new(
                format!("{name} uses format {format}, got {got}."),
                json!({"field":"format","allowed":[format],"got":got}),
                format!("Pass format {format}."),
            ));
        }
        obj.insert("format".into(), json!(format));
    }
    Ok("arb_export_trim")
}

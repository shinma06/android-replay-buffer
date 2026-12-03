use std::collections::BTreeSet;

use std::io::Cursor;

use super::{
    LineRead, McpServer, base64_encode, catalog, is_retry_safe_method, read_bounded_line,
    version::ProtocolVersion,
};
use arb_os::paths::ArbPaths;
use serde_json::{Value, json};

#[test]
fn tool_registry_matches_known_tools_with_valid_schemas() {
    let defs = catalog::for_version(ProtocolVersion::default());
    assert_eq!(defs.len(), 10);
    let mut names = BTreeSet::new();
    for def in defs {
        let name = def["name"].as_str().expect("tool must have string name");
        assert!(
            names.insert(name.to_owned()),
            "duplicate tool name `{name}`"
        );
        assert!(
            !def["description"].as_str().unwrap_or_default().is_empty(),
            "tool `{name}` must have non-empty description"
        );
        assert_eq!(
            def["inputSchema"]["type"], "object",
            "tool `{name}` inputSchema must be a JSON Schema object"
        );
    }
}

/// The ten non-interfering tools, identical on every version, none destructive (Item #21).
const TOOLS: [&str; 10] = [
    "arb_status",
    "arb_list_bundles",
    "arb_save",
    "arb_save_and_inspect",
    "arb_screenshot",
    "arb_timeline_overview",
    "arb_query_logs",
    "arb_inspect_frames",
    "arb_export_trim",
    "arb_export_frame_png",
];

/// One `tools/list` frame stays at or below 13,800 bytes on every negotiated version and lists
/// exactly the ten non-interfering tools, all with `destructiveHint: false`. Output schemas are
/// served separately by `arb://schemas/{tool}`.
#[test]
fn tools_list_frame_fits_the_budget_on_every_version() {
    let expected: BTreeSet<&str> = TOOLS.into_iter().collect();
    for version in ProtocolVersion::ALL {
        let listed = catalog::listed(version);
        let frame = super::rpc_ok(&json!(2), &json!({ "tools": listed }));
        let bytes = frame.to_string().len() + 1;
        eprintln!("tools/list {}: {bytes} bytes", version.as_str());
        assert!(bytes <= 13_800, "{version:?}: {bytes} bytes");
        let names: BTreeSet<&str> = listed.iter().filter_map(|t| t["name"].as_str()).collect();
        assert_eq!(names, expected, "{version:?}");
        for tool in listed {
            assert_eq!(
                tool["annotations"]["destructiveHint"], false,
                "{}",
                tool["name"]
            );
            for removed in super::boundary::REMOVED_TOOLS {
                assert!(
                    !tool.to_string().contains(removed),
                    "{removed} in {}",
                    tool["name"]
                );
            }
        }
        let long: BTreeSet<&str> = TOOLS
            .into_iter()
            .filter(|t| catalog::long_running(t))
            .collect();
        assert_eq!(
            long,
            ["arb_export_trim", "arb_save", "arb_save_and_inspect"]
                .into_iter()
                .collect()
        );
        assert_eq!(listed.len(), 10);
        for (tool, full) in listed.iter().zip(catalog::for_version(version)) {
            assert!(tool.get("outputSchema").is_none(), "{}", tool["name"]);
            let mut expected = full.clone();
            expected.as_object_mut().unwrap().remove("outputSchema");
            assert_eq!(tool, &expected, "only outputSchema is left out");
        }
    }
}

/// Every reference in `node` resolves inside `root`.
fn assert_local_refs(node: &Value, root: &Value) {
    if let Some(reference) = node.get("$ref").and_then(Value::as_str) {
        let pointer = reference.strip_prefix('#').expect("local reference");
        assert!(root.pointer(pointer).is_some(), "{reference}");
    }
    match node {
        Value::Object(fields) => fields.values().for_each(|v| assert_local_refs(v, root)),
        Value::Array(items) => items.iter().for_each(|v| assert_local_refs(v, root)),
        _ => (),
    }
}

fn round5_args(
    tool: &str,
    args: Value,
) -> Result<serde_json::Map<String, Value>, super::validate::Violation> {
    let entry = catalog::listed(ProtocolVersion::default())
        .iter()
        .find(|t| t["name"] == tool)
        .unwrap();
    super::args::normalize(tool, &entry["inputSchema"], args)
}

#[test]
fn round5_mixed_trim_bounds() {
    let fields = [
        "in_frame_index",
        "out_frame_index",
        "in_time_ns",
        "out_time_ns",
    ];
    let error = round5_args("arb_export_trim", json!({"bundle_id":"b","in_frame_index":180,"out_frame_index":185,"in_time_ns":0,"out_time_ns":1_000_000_000})).unwrap_err();
    assert_eq!(error.details["conflicts"], json!(fields));
}

#[test]
fn round5_output_path_contract() {
    for (tool, args, dir) in [
        (
            "arb_export_trim",
            json!({"bundle_id":"b","full_range":true,"output_path":"file.mp4"}),
            "dest_dir",
        ),
        (
            "arb_export_frame_png",
            json!({"bundle_id":"b","frame_index":0,"output_path":"file.png"}),
            "output_dir",
        ),
        (
            "arb_screenshot",
            json!({"output_path":"file.png"}),
            "output_dir",
        ),
    ] {
        let mut both = args.clone();
        both[dir] = json!("folder");
        let conflict = round5_args(tool, both).unwrap_err();
        assert_eq!(conflict.details["conflicts"], json!(["output_path", dir]));
        assert!(
            conflict
                .hint
                .contains(&format!("either an absolute output_path or {dir}"))
        );
        assert!(
            round5_args(tool, args)
                .unwrap_err()
                .hint
                .contains("output_path must be an absolute path")
        );
    }
}

#[test]
fn round5_export_with_two_artifacts_still_requires_one_destination() {
    let path = std::env::temp_dir().join("clip.mp4");
    for mut args in [
        json!({"format":"bundle"}),
        json!({"format":"share_mp4","keep_bundle":true}),
    ] {
        args["bundle_id"] = json!("sample");
        args["full_range"] = json!(true);
        args["dest_dir"] = json!(std::env::temp_dir());
        args["output_path"] = json!(path);
        let error = round5_args("arb_export_trim", args).unwrap_err();
        assert_eq!(
            error.details["conflicts"],
            json!(["output_path", "dest_dir"])
        );
    }
}

#[test]
fn round5_argument_suggestions() {
    for (tool, wrong, right, mut args) in [
        ("arb_status", "verbse", "verbose", json!({})),
        (
            "arb_inspect_frames",
            "include_image",
            "include_images",
            json!({"bundle_id":"b","mode":"single","frame_index":0}),
        ),
    ] {
        args[wrong] = json!(true);
        let error = round5_args(tool, args).unwrap_err();
        assert_eq!(error.details["suggestions"], json!([right]));
        assert!(error.hint.contains(&format!("Did you mean '{right}'?")));
    }
}

#[test]
fn round5_discovery_and_resource_cost() {
    let mut server = McpServer::new(unit_paths("round5"));
    let templates = server
        .resource_request("resources/templates/list", &json!({}))
        .unwrap();
    let frame = templates["resourceTemplates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|t| t["uriTemplate"].as_str().unwrap().contains("/frame/"))
        .unwrap();
    for token in ["300-850 KB", "70-200 KB", "arb_inspect_frames"] {
        assert!(
            frame["description"].as_str().unwrap().contains(token),
            "{frame}"
        );
        assert!(super::SERVER_INSTRUCTIONS.contains(token));
    }
    for token in [
        "passive Android flight recorder",
        "never controls the device",
        "Android Studio, arb-tray or arb-cli",
        "crash_autosave.last_bundle_id",
        "capture.buffer.can_save",
        "retained_after_stop",
        "adb screencap",
        "ONE composite JPEG",
        "detail:summary",
        "synchronously by default",
        "params.task:{}",
        "tasks/get {taskId}",
        "tasks/result {taskId}",
        "structuredContent",
    ] {
        assert!(super::SERVER_INSTRUCTIONS.contains(token), "{token}");
    }
    let size = super::SERVER_INSTRUCTIONS.len();
    assert!((1_200..=1_600).contains(&size), "{size} B");
    for removed in super::boundary::REMOVED_TOOLS {
        assert!(!super::SERVER_INSTRUCTIONS.contains(removed), "{removed}");
    }
    for version in ProtocolVersion::ALL {
        for tool in catalog::listed(version)
            .iter()
            .filter(|t| t["name"] == "arb_screenshot" || t["name"] == "arb_export_trim")
        {
            assert_eq!(tool["annotations"]["destructiveHint"], false);
        }
    }
}

#[test]
fn round5_save_summary_reflects_created_directory_and_visible_warnings() {
    let saved =
        json!({"bundle_id":"id","info_codes":["created_dest_dir"],"warnings":["save warning"]});
    for tool in ["arb_save", "arb_save_and_inspect"] {
        let body = if tool == "arb_save_and_inspect" {
            json!({"bundle_id":"id","save":saved,"warnings":[]})
        } else {
            saved.clone()
        };
        let summary = super::summary::summarize_tool_result(tool, &body);
        if tool == "arb_save_and_inspect" {
            assert!(summary.contains("warnings=0, save_warnings=1"), "{summary}");
        }
        assert!(summary.contains("(created dest_dir)"), "{summary}");
        assert!(
            summary.contains(&format!(
                "warnings={}",
                body["warnings"].as_array().unwrap().len()
            )),
            "{summary}"
        );
    }
}

fn unit_paths(tag: &str) -> ArbPaths {
    ArbPaths {
        data_dir: std::env::temp_dir().join(format!("arb-mcp-unit-{tag}-d")),
        cache_dir: std::env::temp_dir().join(format!("arb-mcp-unit-{tag}-c")),
        runtime_dir: std::env::temp_dir().join(format!("arb-mcp-unit-{tag}-r")),
    }
}

/// `arb://schemas/{tool}` returns the same complete schema execution is checked against.
#[test]
fn schema_resources_serve_every_complete_output_schema() {
    let mut srv = McpServer::new(unit_paths("schemas"));
    for version in ProtocolVersion::ALL {
        srv.version = version;
        let templates = srv
            .resource_request("resources/templates/list", &json!({}))
            .unwrap();
        assert!(
            templates["resourceTemplates"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["uriTemplate"] == "arb://schemas/{tool}"
                    && t["mimeType"] == "application/schema+json")
        );
        for tool in catalog::for_version(version) {
            let name = tool["name"].as_str().unwrap();
            let uri = format!("arb://schemas/{name}");
            let read = srv
                .resource_request("resources/read", &json!({ "uri": uri }))
                .unwrap();
            let content = &read["contents"][0];
            assert_eq!(content["uri"], uri);
            assert_eq!(content["mimeType"], "application/schema+json");
            let mut schema: Value =
                serde_json::from_str(content["text"].as_str().unwrap()).unwrap();
            assert_eq!(
                schema["$schema"],
                "https://json-schema.org/draft/2020-12/schema"
            );
            assert_local_refs(&schema, &schema);
            schema.as_object_mut().unwrap().remove("$schema");
            assert_eq!(schema, tool["outputSchema"], "{version:?} {name}");
        }
        for uri in [
            "arb://schemas/",
            "arb://schemas/arb_unknown",
            "arb://schemas/../arb_status",
            "arb://schemas/%2e%2e",
            "arb://schemas/arb_status/extra",
            "arb://schemas/arb_export_share_mp4",
        ] {
            let error = srv
                .resource_request("resources/read", &json!({ "uri": uri }))
                .unwrap_err();
            assert_eq!(error.rpc_code, -32_602, "{uri}");
            assert_eq!(error.label, "INVALID_PARAMS", "{uri}");
        }
        let complete = |srv: &mut McpServer, arg: &str, value: &str| {
            srv.resource_request(
                "completion/complete",
                &json!({"ref":{"type":"ref/resource","uri":"arb://schemas/{tool}"},"argument":{"name":arg,"value":value}}),
            )
        };
        let names = complete(&mut srv, "tool", "arb_save").unwrap();
        assert_eq!(
            names["completion"],
            json!({"values":["arb_save","arb_save_and_inspect"],"total":2,"hasMore":false})
        );
        assert_eq!(
            complete(&mut srv, "tool", "").unwrap()["completion"]["total"],
            10
        );
        // A removed tool's schema names the human-managed surface instead of a bare unknown.
        for name in super::boundary::REMOVED_TOOLS {
            let error = srv
                .resource_request(
                    "resources/read",
                    &json!({ "uri": format!("arb://schemas/{name}") }),
                )
                .unwrap_err();
            assert_eq!(error.rpc_code, -32_602, "{name}");
            assert_eq!(
                error.message,
                super::boundary::removed_tool(name).unwrap(),
                "{name}"
            );
        }
        assert!(complete(&mut srv, "bundle_id", "").is_err());
    }
}

/// Arguments other than the group's, enough for `tool`'s schema to pass.
fn base_arguments(tool: &str) -> Value {
    match tool {
        "arb_inspect_frames" => json!({"mode":"single","frame_index":0}),
        "arb_export_trim" => json!({"full_range":true}),
        "arb_export_frame_png" => json!({"frame_index":0,"output_dir":"out"}),
        _ => json!({}),
    }
}

/// The alias groups of the shared table as (tools, names), canonical name first.
fn alias_groups() -> Vec<(Vec<String>, Vec<String>)> {
    let table: Value = serde_json::from_str(include_str!(
        "../../../../../docs/specs/mcp-tools-table.json"
    ))
    .unwrap();
    let strings = |group: &Value, key: &str| -> Vec<String> {
        group[key]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().to_owned())
            .collect()
    };
    let groups: Vec<_> = table["argumentGroups"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|g| g["aliases"] == true)
        .inspect(|g| {
            assert_eq!(
                g["allowEqual"], true,
                "every alias group allows equal values"
            );
        })
        .map(|g| (strings(g, "tools"), strings(g, "names")))
        .collect();
    assert_eq!(groups.len(), 3);
    assert!(
        groups
            .iter()
            .all(|(tools, _)| tools.iter().all(|t| TOOLS.contains(&t.as_str())))
    );
    for g in table["argumentGroups"].as_array().unwrap() {
        if g["aliases"] != true {
            assert_ne!(g["allowEqual"], true, "exclusive groups always conflict");
        }
    }
    groups
}

/// A valid value for the group's canonical argument; `k` picks one of three distinct values.
fn group_value(canonical: &str, k: u8) -> Value {
    match canonical {
        "duration_secs" => json!(5 + u64::from(k) * 7),
        _ => json!(format!("value-{k}")),
    }
}

fn input_schema(version: ProtocolVersion, tool: &str) -> &'static Value {
    &catalog::for_version(version)
        .iter()
        .find(|t| t["name"] == tool)
        .unwrap()["inputSchema"]
}

#[test]
fn round4_frame_selection_accepts_only_equivalent_single_targets() {
    let name = "arb_inspect_frames";
    for version in ProtocolVersion::ALL {
        let schema = input_schema(version, name);
        for mode in ["single", "tap_crop"] {
            let base = json!({"mode":mode,"frame_index":1,"tap_x":1,"tap_y":1,"bundle_id":"b"});
            for indices in [json!([1]), json!([0, 1]), json!([0]), json!([])] {
                let mut args = base.clone();
                args["frame_indices"] = indices.clone();
                let result = super::args::normalize(name, schema, args);
                if indices == json!([1]) {
                    assert!(result.is_ok());
                } else {
                    assert_eq!(
                        result.unwrap_err().details,
                        json!({"conflicts":["frame_index","frame_indices"]})
                    );
                }
            }
        }
    }
}

/// Aliases are accepted at run time but not listed; the exclusive groups stay listed.
#[test]
fn deprecated_aliases_are_hidden_but_accepted() {
    for version in ProtocolVersion::ALL {
        for (tools, names) in alias_groups() {
            for tool in &tools {
                let schema = input_schema(version, tool);
                assert!(schema["properties"].get(&names[0]).is_some(), "{tool}");
                for alias in &names[1..] {
                    assert!(
                        schema["properties"].get(alias).is_none(),
                        "{version:?} {tool}.{alias}"
                    );
                    let mut args = base_arguments(tool);
                    args[alias] = group_value(&names[0], 1);
                    let normalized = super::args::normalize(tool, schema, args).unwrap();
                    assert_eq!(normalized[&names[0]], group_value(&names[0], 1));
                    assert!(!normalized.contains_key(alias));
                    // A wrongly typed alias is reported under the name the caller used.
                    let mut args = base_arguments(tool);
                    args[alias] = json!({"wrong":"type"});
                    let error = super::args::normalize(tool, schema, args).unwrap_err();
                    assert_eq!(error.details["field"], alias.as_str(), "{tool}");
                }
            }
        }
        let logs = input_schema(version, "arb_query_logs");
        for exclusive in ["cursor", "after_seq", "level", "min_level"] {
            assert!(logs["properties"].get(exclusive).is_some());
        }
        // The bundle target is required under its canonical name only.
        assert!(
            logs["required"]
                .as_array()
                .unwrap()
                .contains(&json!("bundle_id"))
        );
    }
    // 10, 10.0 and 1e1 are the same integer once normalized.
    let save = input_schema(ProtocolVersion::default(), "arb_save");
    let args = json!({"duration_secs":10,"window_secs":10.0,"duration_sec":1e1});
    assert_eq!(
        super::args::normalize("arb_save", save, args).unwrap()["duration_secs"],
        10
    );
    // Three names with one different value: every supplied name is reported.
    let args = json!({"duration_secs":10,"window_secs":10,"duration_sec":20});
    assert_eq!(
        super::args::normalize("arb_save", save, args)
            .unwrap_err()
            .details,
        json!({"conflicts":["duration_secs","window_secs","duration_sec"]})
    );
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(96))]
    /// #587: for every alias group, any 2-3 supplied names are accepted exactly when all values
    /// are equal (and normalize to that value); otherwise every supplied name is reported.
    #[test]
    fn alias_groups_accept_only_equal_values(
        picks in proptest::collection::vec(0u8..3, 3),
        mask in 3u8..8,
        version in 0usize..4,
    ) {
        let version = ProtocolVersion::ALL[version];
        for (tools, names) in alias_groups() {
            let chosen: Vec<(usize, &String)> = names
                .iter()
                .enumerate()
                .filter(|(i, _)| mask & (1 << i) != 0)
                .collect();
            if chosen.len() < 2 {
                continue;
            }
            for tool in &tools {
                let mut args = base_arguments(tool);
                for (i, name) in &chosen {
                    args[name.as_str()] = group_value(&names[0], picks[*i]);
                }
                let first = picks[chosen[0].0];
                let equal = chosen.iter().all(|(i, _)| picks[*i] == first);
                let result = super::args::normalize(tool, input_schema(version, tool), args);
                if equal {
                    let normalized = result.unwrap();
                    proptest::prop_assert_eq!(&normalized[&names[0]], &group_value(&names[0], first));
                    for alias in &names[1..] {
                        proptest::prop_assert!(!normalized.contains_key(alias));
                    }
                } else {
                    let error = result.unwrap_err();
                    let supplied: Vec<_> = chosen.iter().map(|(_, n)| n.as_str()).collect();
                    proptest::prop_assert_eq!(&error.details, &json!({"conflicts":supplied}));
                }
            }
        }
    }
}

/// Every version shares one set of light defaults (#586-B), and the advertised `default` is the
/// value execution uses.
#[test]
fn light_defaults_are_the_same_on_every_version() {
    for version in ProtocolVersion::ALL {
        let tools = catalog::for_version(version);
        let tool = |name: &str| tools.iter().find(|t| t["name"] == name).unwrap();
        assert_eq!(
            tool("arb_screenshot")["inputSchema"]["properties"]["include_image"]["default"],
            false
        );
        let logs = &tool("arb_query_logs")["inputSchema"]["properties"];
        assert_eq!(logs["fields"]["default"], "compact");
        assert_eq!(
            super::project::logs::Fields::from_args(&serde_json::Map::new()),
            super::project::logs::Fields::Compact
        );
        assert_eq!(logs["limit"]["default"], 100);
        assert_eq!(logs["limit"]["minimum"], 1);
        assert_eq!(
            logs["limit"]["maximum"],
            super::project::logs::MAX_PAGE_ROWS
        );
        // The same ErrorGroups contract and filters on every version (#563).
        let save = tool("arb_save_and_inspect");
        let errors = &save["outputSchema"]["oneOf"][0]["properties"]["error_logs"];
        assert!(errors.to_string().contains("continuation"), "{version:?}");
        for key in ["package", "tag", "exclude_tags", "time_zone"] {
            assert_eq!(
                save["inputSchema"]["properties"][key],
                tool("arb_timeline_overview")["inputSchema"]["properties"][key],
                "{key}"
            );
        }
        assert_eq!(
            save["inputSchema"]["properties"]["max_errors"]["maximum"],
            200
        );
    }
}

/// #586-C: MCP pages stop at 500 rows with a paging remedy; the daemon RPC keeps 100,000.
#[test]
fn query_logs_limit_is_capped_for_mcp_only() {
    let schema = input_schema(ProtocolVersion::default(), "arb_query_logs");
    for ok in [1, 100, 500] {
        super::args::normalize(
            "arb_query_logs",
            schema,
            json!({"bundle_id":"b","limit":ok}),
        )
        .unwrap();
    }
    for got in [0, 501, 100_000] {
        let violation = super::args::normalize(
            "arb_query_logs",
            schema,
            json!({"bundle_id":"b","limit":got}),
        )
        .unwrap_err();
        assert_eq!(
            violation.details,
            json!({"field":"limit","min":1,"max":500,"got":got})
        );
        let failure = super::Failure::from_violation("arb_query_logs", violation);
        let body = failure.result(ProtocolVersion::default());
        let hint = body["structuredContent"]["hint"].as_str().unwrap();
        assert!(
            hint.contains("1..=500") && hint.contains("next_cursor"),
            "{hint}"
        );
    }
    assert_eq!(arbd::protocol::MAX_QUERY_LIMIT, 100_000);
}

/// #563: the parity table pairs each `arb_save_and_inspect` filter with the overview argument of
/// the same meaning, type and validation, and the projection forwards exactly those filters.
#[test]
fn investigation_parity_table_matches_both_schemas_and_the_projection() {
    use ProtocolVersion::{V2024_11_05, V2025_03_26, V2025_06_18, V2025_11_25};
    let table: Value = serde_json::from_str(include_str!(
        "../../../../../docs/specs/mcp-tools-table.json"
    ))
    .unwrap();
    let pairs = table["investigationParity"]["arguments"]
        .as_object()
        .unwrap();
    for version in [V2024_11_05, V2025_03_26, V2025_06_18, V2025_11_25] {
        let tools = catalog::for_version(version);
        let input = |name: &str| {
            tools.iter().find(|t| t["name"] == name).unwrap()["inputSchema"]["properties"].clone()
        };
        let (save, overview) = (
            input("arb_save_and_inspect"),
            input("arb_timeline_overview"),
        );
        assert!(
            save["dest_dir"]["description"]
                .as_str()
                .unwrap()
                .contains("not GC'd")
        );
        assert!(
            overview["max_error_logs"]["description"]
                .as_str()
                .unwrap()
                .contains("newest")
        );
        let investigation = tools
            .iter()
            .find(|tool| tool["name"] == "arb_save_and_inspect")
            .unwrap();
        let groups =
            &investigation["outputSchema"]["oneOf"][0]["properties"]["error_logs"]["properties"];
        assert!(
            groups["continuation"]["description"]
                .as_str()
                .unwrap()
                .contains("Not an offset cursor")
        );
        assert!(
            groups["raw_query"]["description"]
                .as_str()
                .unwrap()
                .contains("E/F")
        );
        for (save_arg, overview_arg) in pairs {
            let (a, b) = (&save[save_arg], &overview[overview_arg.as_str().unwrap()]);
            if save_arg == "max_errors" {
                // Same meaning and cap; the save tool asks for at least one group.
                assert_eq!(a["description"], b["description"]);
                assert_eq!(a["maximum"], b["maximum"]);
                assert!(a["minimum"].as_u64() >= b["minimum"].as_u64());
            } else {
                assert_eq!(a, b, "{version:?} {save_arg}");
            }
        }
    }
    let table_filters: BTreeSet<&str> = pairs
        .keys()
        .map(String::as_str)
        .filter(|k| !matches!(*k, "max_errors" | "detail"))
        .collect();
    assert_eq!(pairs["detail"], "detail");
    let forwarded: BTreeSet<&str> = super::project::overview::FILTERS.into_iter().collect();
    assert_eq!(table_filters, forwarded);
}

/// A mistyped tool name gets the closest listed tool, never one the human surfaces own.
#[test]
fn unknown_tool_suggests_only_a_listed_tool() {
    let mut srv = McpServer::new(unit_paths("unknown-tool"));
    srv.handle_line(
        &json!({"jsonrpc":"2.0","id":0,"method":"initialize","params":{"protocolVersion":"2025-11-25"}})
            .to_string(),
    )
    .expect("initialize");
    let mut call = |name: &str| {
        srv.handle_line(
            &json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":{}}})
                .to_string(),
        )
        .expect("tools/call must respond")["error"]
            .clone()
    };
    for (name, expected) in [
        ("arb_statsu", json!("arb_status")),
        ("arb_screenshots", json!("arb_screenshot")),
        ("arb_capture_starts", Value::Null),
        ("arb_jobz", Value::Null),
        ("arb_restore_bundles", Value::Null),
        ("totally_unrelated", Value::Null),
    ] {
        let error = call(name);
        assert_eq!(error["code"], -32_602, "{name}");
        assert_eq!(error["data"]["did_you_mean"], expected, "{name}: {error}");
        let message = error["message"].as_str().unwrap();
        assert!(message.contains(name), "{message}");
        assert!(super::boundary::removed_tool(name).is_none());
        for removed in super::boundary::REMOVED_TOOLS {
            assert!(!message.contains(&format!("'{removed}'")), "{message}");
        }
    }
}

/// Round 8 (E5): before a successful `initialize`, only `initialize`, `ping` and notifications are
/// served; `initialize` needs `params.protocolVersion` as a string, and any string still
/// negotiates (an unknown one gets the newest revision).
#[test]
fn mcp_lifecycle_requires_initialize_first() {
    let mut srv = McpServer::new(unit_paths("lifecycle"));
    let mut send = |message: Value| srv.handle_line(&message.to_string());
    for method in [
        "tools/list",
        "tools/call",
        "prompts/list",
        "prompts/get",
        "resources/list",
        "resources/templates/list",
        "resources/read",
        "completion/complete",
        "tasks/list",
        "logging/setLevel",
    ] {
        let reply = send(
            json!({"jsonrpc":"2.0","id":method,"method":method,"params":{"name":"arb_status"}}),
        )
        .expect("a request gets a response");
        assert_eq!(reply["id"], method);
        assert_eq!(reply["error"]["code"], -32_002, "{method}: {reply}");
        assert_eq!(
            reply["error"]["message"],
            "Server not initialized; send initialize first."
        );
    }
    let ping = send(json!({"jsonrpc":"2.0","id":"p","method":"ping"})).unwrap();
    assert_eq!(ping["result"], json!({}));
    assert!(
        send(json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{}})).is_none()
    );
    for params in [
        None,
        Some(json!(null)),
        Some(json!({})),
        Some(json!([])),
        Some(json!("2025-11-25")),
        Some(json!({"protocolVersion":null})),
        Some(json!({"protocolVersion":20_251_125})),
        Some(json!({"protocolVersion":""})),
        Some(json!({"protocolVersion":"  "})),
    ] {
        let mut request = json!({"jsonrpc":"2.0","id":"i","method":"initialize"});
        if let Some(params) = &params {
            request["params"] = params.clone();
        }
        let reply = send(request).unwrap();
        assert_eq!(reply["error"]["code"], -32_602, "{params:?}: {reply}");
        assert_eq!(
            reply["error"]["message"],
            "initialize requires params with protocolVersion"
        );
    }
    // Still uninitialized after the rejected attempts.
    let early = send(json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})).unwrap();
    assert_eq!(early["error"]["code"], -32_002);
    let init = send(json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}})).unwrap();
    assert_eq!(
        init["result"]["protocolVersion"],
        ProtocolVersion::default().as_str()
    );
    let listed = send(json!({"jsonrpc":"2.0","id":3,"method":"tools/list"})).unwrap();
    assert_eq!(listed["result"]["tools"].as_array().unwrap().len(), 10);
}

#[test]
fn mcp_protocol_initialize_ping_and_notification_silence() {
    let paths = ArbPaths {
        data_dir: std::env::temp_dir().join("arb-mcp-unit-d"),
        cache_dir: std::env::temp_dir().join("arb-mcp-unit-c"),
        runtime_dir: std::env::temp_dir().join("arb-mcp-unit-r"),
    };
    let mut srv = McpServer::new(paths);

    let init = srv
        .handle_line(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "protocolVersion": ProtocolVersion::V2024_11_05.as_str() }
            })
            .to_string(),
        )
        .expect("initialize must emit a response");
    assert_eq!(init["id"], 1, "echoed id");
    assert_eq!(
        init["result"]["protocolVersion"],
        ProtocolVersion::V2024_11_05.as_str(),
        "negotiated protocol version"
    );

    let notif = srv.handle_line(
        &json!({
            "jsonrpc": "2.0",
            "method": "notifications/initialized"
        })
        .to_string(),
    );
    assert!(
        notif.is_none(),
        "notifications/initialized must emit zero bytes to stdout"
    );

    let ping = srv
        .handle_line(&json!({ "jsonrpc": "2.0", "id": "p1", "method": "ping" }).to_string())
        .expect("ping must respond");
    assert_eq!(ping["id"], "p1", "ping id");
    assert_eq!(ping["result"], json!({}), "ping empty result");

    let bad = srv
        .handle_line("not valid json")
        .expect("parse error must respond");
    assert_eq!(bad["error"]["code"], -32_700, "parse error code");

    let unknown_tool = srv
        .handle_line(
            &json!({
                "jsonrpc": "2.0",
                "id": 9,
                "method": "tools/call",
                "params": { "name": "nonexistent_tool", "arguments": {} }
            })
            .to_string(),
        )
        .expect("unknown tool must respond");
    assert_eq!(
        unknown_tool["error"]["code"], -32_602,
        "unknown tool must return invalid params"
    );
}

#[test]
fn mcp_audio_reason_omits_stack_without_losing_cause() {
    let mut response = json!({"capture":{"audio_cause":"encoder_fatal","audio_reason":format!("録音に失敗; scrcpy stderr: {}","スタック\n".repeat(500))}});
    super::tools::capture::summarize_audio_reason(&mut response);
    assert_eq!(response["capture"]["audio_reason"], "録音に失敗");
    assert_eq!(response["capture"]["audio_cause"], "encoder_fatal");
}

#[test]
fn base64_encode_matches_standard_vectors() {
    assert_eq!(base64_encode(b""), "", "empty");
    assert_eq!(base64_encode(b"a"), "YQ==", "1 byte");
    assert_eq!(base64_encode(b"ab"), "YWI=", "2 bytes");
    assert_eq!(base64_encode(b"abc"), "YWJj", "3 bytes");
    let parsed: Value = json!({ "b64": base64_encode(b"\x89PNG\r\n\x1a\n") });
    assert_eq!(parsed["b64"], "iVBORw0KGgo=", "PNG signature base64");
}

#[test]
fn mutating_methods_are_never_retry_safe() {
    for m in [
        "save.trigger",
        "export.trim",
        "export.share_mp4",
        "bundle.trash",
        "capture.start",
        "save.screenshot",
    ] {
        assert!(!is_retry_safe_method(m), "{m} must not be auto-retried");
    }
    assert!(is_retry_safe_method("timeline.overview"));
}

#[test]
fn bounded_line_reader_survives_invalid_utf8_and_oversize() {
    let mut data: Vec<u8> = vec![0xFF, 0xFE, b'\n'];
    data.extend(std::iter::repeat_n(b'a', 64));
    data.extend_from_slice(b"\nok\n");
    let mut r = Cursor::new(data);
    let mut buf = Vec::new();
    assert!(matches!(
        read_bounded_line(&mut r, &mut buf, 16).unwrap(),
        LineRead::Line
    ));
    assert!(std::str::from_utf8(&buf).is_err());
    buf.clear();
    assert!(matches!(
        read_bounded_line(&mut r, &mut buf, 16).unwrap(),
        LineRead::TooLong
    ));
    buf.clear();
    assert!(matches!(
        read_bounded_line(&mut r, &mut buf, 16).unwrap(),
        LineRead::Line
    ));
    assert_eq!(buf, b"ok");
    buf.clear();
    assert!(matches!(
        read_bounded_line(&mut r, &mut buf, 16).unwrap(),
        LineRead::Eof
    ));
}

#[test]
fn json_rpc_batch_answers_each_request_and_omits_notifications() {
    let paths = ArbPaths {
        data_dir: std::env::temp_dir().join("arb-mcp-unit-bd"),
        cache_dir: std::env::temp_dir().join("arb-mcp-unit-bc"),
        runtime_dir: std::env::temp_dir().join("arb-mcp-unit-br"),
    };
    let mut srv = McpServer::new(paths);
    let batch = json!([
        { "jsonrpc": "2.0", "id": 1, "method": "ping" },
        { "jsonrpc": "2.0", "method": "notifications/initialized" },
        { "jsonrpc": "2.0", "id": 2, "method": "tools/list" }
    ]);
    for version in [
        ProtocolVersion::V2025_11_25.as_str(),
        ProtocolVersion::V2025_06_18.as_str(),
        ProtocolVersion::V2025_03_26.as_str(),
    ] {
        let init = srv
            .handle_message(&json!({
                "jsonrpc":"2.0","id":3,"method":"initialize","params":{"protocolVersion":version}
            }))
            .unwrap();
        assert_eq!(init["result"]["protocolVersion"], version);
        if version != ProtocolVersion::V2025_03_26.as_str() {
            assert_eq!(
                srv.handle_line(&batch.to_string()).unwrap()["error"]["code"],
                -32600
            );
        }
    }
    let resp = srv.handle_line(&batch.to_string()).expect("batch response");
    let arr = resp.as_array().expect("array response");
    assert_eq!(arr.len(), 2, "notification must not produce a response");
    assert_eq!(arr[0]["id"], 1);
    assert_eq!(arr[1]["id"], 2);
    let empty = srv.handle_line("[]").expect("empty batch error");
    assert_eq!(empty["error"]["code"], -32600);
}
/// An older daemon without `gc_dry_run` still yields a valid status in one shape for both forms,
/// and a removed tool is refused before any request reaches the daemon.
#[test]
fn previous_daemon_status_has_one_shape_and_removed_tools_never_reach_it() {
    use arb_os::ipc::{
        DEFAULT_MAX_IPC_LINE_BYTES, LocalIpcListener, read_frame_line, write_frame_line,
    };
    let tmp = tempfile::tempdir().unwrap();
    let paths = ArbPaths {
        data_dir: tmp.path().join("data"),
        cache_dir: tmp.path().join("cache"),
        runtime_dir: tmp.path().join("run"),
    };
    let endpoint = paths.ipc_endpoint();
    let listener = LocalIpcListener::bind(&endpoint).unwrap();
    let daemon = std::thread::spawn(move || {
        let mut reader = std::io::BufReader::new(listener.accept().unwrap());
        let replies = [
            (
                "system.hello",
                json!({"protocol_version":arb_os::rpc::EXPECTED_IPC_PROTOCOL_VERSION}),
            ),
            ("system.status", json!({"capture":{"buffer_state":"empty"}})),
            ("config.get", json!({"config":{"save_window_secs":30}})),
        ];
        for (method, result) in replies.iter().cycle().take(6) {
            let line = read_frame_line(&mut reader, DEFAULT_MAX_IPC_LINE_BYTES)
                .unwrap()
                .unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["method"], *method);
            let reply = json!({"jsonrpc":"2.0","id":req["id"],"result":result});
            write_frame_line(
                reader.get_mut(),
                &reply.to_string(),
                DEFAULT_MAX_IPC_LINE_BYTES,
            )
            .unwrap();
        }
        assert!(
            read_frame_line(&mut reader, DEFAULT_MAX_IPC_LINE_BYTES)
                .unwrap()
                .is_none(),
            "a removed tool must not reach the daemon"
        );
    });
    let mut mcp = McpServer::new(paths);
    mcp.client = Some(super::RpcClient::connect_endpoint(&endpoint).unwrap());
    let slim = mcp.tool_status(&serde_json::Map::new()).unwrap().body;
    let verbose = mcp
        .tool_status(json!({"verbose":true}).as_object().unwrap())
        .unwrap()
        .body;
    assert_eq!(verbose["daemon_hello"]["gc_dry_run"], false);
    let keys = |v: &Value| -> BTreeSet<String> { v.as_object().unwrap().keys().cloned().collect() };
    let mut extended = keys(&slim);
    extended.extend(["daemon_hello".to_owned(), "raw_status".to_owned()]);
    assert_eq!(keys(&verbose), extended, "verbose only adds the raw views");
    for (key, value) in slim.as_object().unwrap() {
        assert_eq!(&verbose[key], value, "{key}");
    }
    assert_eq!(slim["recording_control"], "human_managed");
    assert_eq!(slim["capture"]["buffer"]["can_save"], false);
    assert_eq!(slim["config_summary"]["save_window_secs"], 30);
    for name in super::boundary::REMOVED_TOOLS {
        let response = mcp.handle_tools_call(&json!(9), &json!({"name":name,"arguments":{}}));
        assert_eq!(response["error"]["code"], -32_602, "{name}");
        assert_eq!(
            response["error"]["message"],
            super::boundary::removed_tool(name).unwrap()
        );
    }
    drop(mcp);
    daemon.join().unwrap();
}

#[test]
fn cancelling_during_hello_prevents_the_first_mutation() {
    use arb_os::ipc::{
        DEFAULT_MAX_IPC_LINE_BYTES, LocalIpcListener, read_frame_line, write_frame_line,
    };
    use std::sync::mpsc;
    use std::time::Duration;
    let tmp = tempfile::tempdir().unwrap();
    let paths = ArbPaths {
        data_dir: tmp.path().join("data"),
        cache_dir: tmp.path().join("cache"),
        runtime_dir: tmp.path().join("run"),
    };
    let listener = LocalIpcListener::bind(paths.ipc_endpoint()).unwrap();
    let (began, hello) = mpsc::channel();
    let (release, cancelled) = mpsc::channel();
    let daemon = std::thread::spawn(move || {
        let stream = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = std::io::BufReader::new(stream);
        let line = read_frame_line(&mut reader, DEFAULT_MAX_IPC_LINE_BYTES)
            .unwrap()
            .unwrap();
        let request: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(request["method"], "system.hello");
        began.send(()).unwrap();
        cancelled.recv_timeout(Duration::from_secs(5)).unwrap();
        let response = json!({"jsonrpc":"2.0","id":request["id"],"result":{"protocol_version":arb_os::rpc::EXPECTED_IPC_PROTOCOL_VERSION}});
        write_frame_line(
            reader.get_mut(),
            &response.to_string(),
            DEFAULT_MAX_IPC_LINE_BYTES,
        )
        .unwrap();
        assert!(
            read_frame_line(&mut reader, DEFAULT_MAX_IPC_LINE_BYTES)
                .unwrap()
                .is_none()
        );
    });
    let mut mcp = McpServer::new(paths);
    let created = mcp.handle_tools_call(
        &json!(1),
        &json!({"name":"arb_save","arguments":{},"task":{}}),
    );
    hello.recv_timeout(Duration::from_secs(5)).unwrap();
    let task = &created["result"]["task"];
    let result = mcp
        .session
        .request("tasks/cancel", &json!(2), &json!({"taskId":task["taskId"]}))
        .unwrap();
    assert_eq!(result["result"]["status"], "cancelled");
    release.send(()).unwrap();
    daemon.join().unwrap();
}

#[test]
fn mutation_timeout_is_reported_without_connecting_again() {
    use arb_os::ipc::{DEFAULT_MAX_IPC_LINE_BYTES, LocalIpcListener, read_frame_line};
    use std::time::Duration;
    let tmp = tempfile::tempdir().unwrap();
    let paths = arb_os::paths::ArbPaths {
        data_dir: tmp.path().join("data"),
        cache_dir: tmp.path().join("cache"),
        runtime_dir: tmp.path().join("run"),
    };
    let endpoint = paths.ipc_endpoint();
    let listener = LocalIpcListener::bind(&endpoint).unwrap();
    let server = std::thread::spawn(move || {
        let stream = listener.accept().unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let mut reader = std::io::BufReader::new(stream);
        let req = read_frame_line(&mut reader, DEFAULT_MAX_IPC_LINE_BYTES)
            .unwrap()
            .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&req).unwrap()["method"],
            "save.trigger"
        );
        // Keep the listener alive while withholding the response.
        assert!(
            read_frame_line(&mut reader, DEFAULT_MAX_IPC_LINE_BYTES)
                .unwrap()
                .is_none()
        );
    });
    let mut client = super::RpcClient::connect_endpoint(&endpoint).unwrap();
    client.set_default_timeout(Duration::from_millis(250));
    client.set_long_timeout(Duration::from_millis(250));
    let mut mcp = super::McpServer {
        client: Some(client),
        ..McpServer::new(paths)
    };
    let result = mcp
        .call_daemon("save.trigger", &serde_json::json!({}))
        .unwrap_err();
    assert!(result.message.contains("timed out"), "{result:?}");
    assert!(mcp.client.is_none());
    server.join().unwrap();
}
#[test]
fn closed_client_reconnects_once_even_for_mutating_call() {
    use arb_os::ipc::{
        DEFAULT_MAX_IPC_LINE_BYTES, LocalIpcListener, read_frame_line, write_frame_line,
    };
    use std::time::Duration;

    let tmp = tempfile::tempdir().unwrap();
    let paths = arb_os::paths::ArbPaths {
        data_dir: tmp.path().join("data"),
        cache_dir: tmp.path().join("cache"),
        runtime_dir: tmp.path().join("run"),
    };
    let endpoint = paths.ipc_endpoint();
    let listener = LocalIpcListener::bind(&endpoint).unwrap();
    let server = std::thread::spawn(move || {
        // Connection 1: withhold reply so the client times out and marks itself Closed.
        let first = listener.accept().unwrap();
        let mut r1 = std::io::BufReader::new(first);
        let _ = read_frame_line(&mut r1, DEFAULT_MAX_IPC_LINE_BYTES).unwrap();
        let _ = read_frame_line(&mut r1, DEFAULT_MAX_IPC_LINE_BYTES);
        drop(r1);

        // Connection 2: MCP reconnects -> system.hello, then save.trigger.
        let second = listener.accept().unwrap();
        let mut r2 = std::io::BufReader::new(second);
        for expected in ["system.hello", "save.trigger"] {
            let line = read_frame_line(&mut r2, DEFAULT_MAX_IPC_LINE_BYTES)
                .unwrap()
                .unwrap();
            let req: Value = serde_json::from_str(&line).unwrap();
            assert_eq!(req["method"], expected);
            let result = if expected == "system.hello" {
                json!({ "protocol_version": arb_os::rpc::EXPECTED_IPC_PROTOCOL_VERSION })
            } else {
                json!({ "bundle_id": "b-reconnected", "job": { "state": "completed" } })
            };
            let resp = json!({ "jsonrpc": "2.0", "id": req["id"], "result": result });
            write_frame_line(r2.get_mut(), &resp.to_string(), DEFAULT_MAX_IPC_LINE_BYTES).unwrap();
        }
        r2.get_mut().drain().unwrap();
    });

    let mut closed_client = super::RpcClient::connect_endpoint(&endpoint).unwrap();
    assert!(matches!(
        closed_client.call_with_timeout("system.status", json!({}), Duration::from_millis(120)),
        Err(super::RpcClientError::Timeout)
    ));
    let mut mcp = super::McpServer {
        client: Some(closed_client),
        ..McpServer::new(paths)
    };
    let resp = mcp
        .call_daemon("save.trigger", &json!({}))
        .expect("Closed client sent nothing so mutating call may reconnect once");
    assert_eq!(resp["bundle_id"], "b-reconnected");
    server.join().unwrap();
}

#[test]
fn save_content_only_accepts_a_recovered_job_with_a_bundle() {
    let mut body = serde_json::json!({"job":{"job_id":"same-job","state":"failed_retryable","pinned_chunk_ids":["c1"]}, "bundle_id":"b1"});
    assert!(super::save_content(body.clone()).is_err());
    body["job"]["state"] = serde_json::json!("completed");
    let content = super::save_content(body.clone()).unwrap();
    assert_eq!(content.body["bundle_id"], body["bundle_id"]);
    body["bundle_id"] = serde_json::Value::Null;
    assert!(super::save_content(body.clone()).is_err());
}

#[test]
fn save_content_keeps_or_derives_warning_details_one_to_one() {
    // Current daemon: the canonical details pass through unchanged.
    let current = serde_json::json!({
        "job": {"job_id": "j", "state": "completed", "pinned_chunk_ids": []},
        "bundle_id": "b",
        "warning_codes": ["log_shortfall", "window_shortfall"],
        "warnings": ["ログが要求した保存時間に達していません", "要求した保存時間に達していない記録があります"],
        "warning_details": [
            {"code": "log_shortfall", "message": "ログが要求した保存時間に達していません", "details": {"log_coverage_ms": 500}},
            {"code": "window_shortfall", "message": "要求した保存時間に達していない記録があります"}
        ]
    });
    let out = super::save_content(current.clone()).unwrap().body;
    assert_eq!(out["warning_details"], current["warning_details"]);
    // Older daemon: codes and texts were not one to one (no text for window_shortfall).
    let legacy = serde_json::json!({
        "job": {"job_id": "j", "state": "completed", "pinned_chunk_ids": []},
        "bundle_id": "b",
        "warning_codes": ["log_shortfall", "window_shortfall"],
        "warnings": ["ログが要求した保存時間に達していません"]
    });
    let out = super::save_content(legacy).unwrap().body;
    let details = out["warning_details"].as_array().unwrap();
    assert_eq!(details.len(), 2);
    assert_eq!(
        details[1],
        serde_json::json!({"code": "window_shortfall", "message": "window_shortfall"})
    );
}

/// `injected_index` only selects a `tap_crop` target; `single` and `contact_sheet` must not
/// silently drop it.
#[test]
fn injected_index_outside_tap_crop_is_rejected() {
    let schema = input_schema(ProtocolVersion::default(), "arb_inspect_frames");
    for args in [
        json!({"bundle_id":"b","mode":"single","frame_index":3,"injected_index":0}),
        json!({"bundle_id":"b","mode":"contact_sheet","injected_index":0}),
    ] {
        let error = super::args::normalize("arb_inspect_frames", schema, args.clone()).unwrap_err();
        assert_eq!(error.details["field"], "injected_index", "{args}");
        assert!(error.hint.contains("mode tap_crop"), "{}", error.hint);
        assert!(error.hint.contains("include_tap_marker"), "{}", error.hint);
    }
    let crop = json!({"bundle_id":"b","mode":"tap_crop","injected_index":0});
    assert!(super::args::normalize("arb_inspect_frames", schema, crop).is_ok());
}

/// The result body of a tool call on any protocol revision (structured, or the JSON text).
fn tool_body(result: &Value) -> Value {
    result.get("structuredContent").cloned().unwrap_or_else(|| {
        serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap()
    })
}

/// L-2 (non-interference): with no daemon listening, a tool call on every protocol revision
/// returns the structured English "daemon not running" error that fits the tool's output schema,
/// and the server starts nothing (auto-start would create `<runtime_dir>/arbd.log` first). A
/// recorded human stop is told apart by `details.reason` only.
#[test]
fn missing_daemon_is_reported_and_never_started_on_every_version() {
    for version in ProtocolVersion::ALL {
        for stopped in [false, true] {
            let tmp = tempfile::tempdir().unwrap();
            let paths = ArbPaths {
                data_dir: tmp.path().join("data"),
                cache_dir: tmp.path().join("cache"),
                runtime_dir: tmp.path().join("run"),
            };
            if stopped {
                arb_os::rpc::record_user_stop(&paths).unwrap();
            }
            let mut srv = McpServer::new(paths.clone());
            let init = srv
                .handle_line(
                    &json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":version.as_str()}})
                        .to_string(),
                )
                .unwrap();
            assert_eq!(init["result"]["protocolVersion"], version.as_str());
            for (tool, arguments) in [
                ("arb_status", json!({})),
                ("arb_list_bundles", json!({})),
                ("arb_save", json!({})),
            ] {
                let reply = srv
                    .handle_line(
                        &json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":tool,"arguments":arguments}})
                            .to_string(),
                    )
                    .unwrap();
                let result = &reply["result"];
                assert_eq!(result["isError"], true, "{version:?} {tool}: {reply}");
                let body = tool_body(result);
                assert_eq!(body["error_code"], "DAEMON_UNAVAILABLE", "{tool}");
                assert_eq!(body["rpc_code"], -32_000);
                assert_eq!(body["kind"], "daemon_unavailable");
                assert_eq!(body["retryable"], false);
                let message = body["message"].as_str().unwrap();
                assert!(message.contains("daemon not running"), "{message}");
                assert!(message.contains("MCP never"), "{message}");
                let hint = body["hint"].as_str().unwrap();
                for way in ["Android Studio", "arb-tray", "arb-cli daemon start"] {
                    assert!(hint.contains(way), "{hint}");
                }
                assert_eq!(
                    body["details"]["reason"],
                    if stopped {
                        "stopped_by_user"
                    } else {
                        "daemon_not_running"
                    }
                );
                assert_eq!(body["details"]["daemon_running"], false);
                assert!(!super::english::has_japanese(&reply.to_string()), "{reply}");
                let schema = &catalog::for_version(version)
                    .iter()
                    .find(|t| t["name"] == tool)
                    .unwrap()["outputSchema"];
                if let Err(violation) = super::validate::validate(schema, &body, "result") {
                    panic!("{version:?} {tool}: error body breaks outputSchema: {violation}");
                }
            }
            assert!(srv.client.is_none());
            assert!(
                !paths.runtime_dir.join("arbd.log").exists(),
                "{version:?}: MCP reached spawn_daemon_process"
            );
            assert_eq!(
                arb_os::rpc::user_stopped(&paths),
                stopped,
                "MCP never changes the recorded stop"
            );
        }
    }
}

/// M-1 (differential): the verdict on an integer literal equals an exact reference that reads
/// the literal as an arbitrary-precision integer, and an accepted literal keeps its exact value.
/// `-9223372036854775809` parses to the f64 -2^63, which must not be coerced to `i64::MIN`.
#[test]
fn integer_literals_are_range_checked_before_coercion() {
    let schema = input_schema(ProtocolVersion::default(), "arb_query_logs");
    let edges: [i128; 9] = [
        0,
        1 << 53,
        i128::from(i64::MAX),
        i128::from(i64::MIN),
        i128::from(u64::MAX),
        -(1 << 53),
        1_000_000_000_000_000_000,
        -1_000_000_000_000_000_000,
        100_000_000_000_000_000_000,
    ];
    let literals = edges
        .iter()
        .flat_map(|edge| (-3..=3).map(move |delta| edge + delta))
        .chain([
            -(1_i128 << 63) - 1024,
            -(1_i128 << 63) - 1025,
            -(1_i128 << 64),
        ]);
    for (field, value) in [
        ("start_ns", "end_ns"),
        ("end_ns", "start_ns"),
        ("start_offset_ms", "end_offset_ms"),
        ("end_offset_ms", "start_offset_ms"),
    ]
    .into_iter()
    .flat_map(|(field, _)| literals.clone().map(move |n| (field, n)))
    {
        let min = schema["properties"][field]["minimum"].as_i64().unwrap();
        let max = schema["properties"][field]["maximum"].as_i64().unwrap();
        let expected = (i128::from(min)..=i128::from(max)).contains(&value);
        for literal in [value.to_string(), format!("{value}.0")] {
            let text = format!(r#"{{"bundle_id":"b","{field}":{literal}}}"#);
            let args: Value = serde_json::from_str(&text).unwrap();
            let verdict = super::args::normalize("arb_query_logs", schema, args);
            // Float notation is an f64 by definition, and serde_json's default float parser may
            // be one ULP off from 17 significant digits on; below 10^15 it is exact.
            let exact = !literal.ends_with(".0") || value.unsigned_abs() < 1_000_000_000_000_000;
            if expected && exact {
                let accepted = verdict.unwrap_or_else(|e| panic!("{text} rejected: {e}"));
                assert_eq!(
                    accepted[field].as_i64().map(i128::from),
                    Some(value),
                    "{text} changed value"
                );
            } else if !expected {
                let error = verdict.expect_err(&text);
                assert_eq!(error.details["field"], field, "{text}: {error}");
                assert!(
                    error.message.contains("outside") || error.message.contains("beyond"),
                    "{text}: {error}"
                );
                assert!(error.hint.contains(&min.to_string()), "{}", error.hint);
            } else if let Ok(accepted) = verdict {
                // An in-range float spelling that an f64 cannot hold exactly: never out of range.
                let got = accepted[field].as_i64().unwrap();
                assert!((min..=max).contains(&got), "{text} -> {got}");
            }
        }
    }
    // The exact probe of the audit, with its message.
    let args: Value =
        serde_json::from_str(r#"{"bundle_id":"b","start_ns":-9223372036854775809}"#).unwrap();
    let error = super::args::normalize("arb_query_logs", schema, args).unwrap_err();
    assert_eq!(
        error.message,
        "start_ns is an integer beyond the 64-bit range (received as -9.223372036854776e+18), outside -9223372036854775808..=9223372036854775807."
    );
    assert_eq!(
        error.details,
        json!({"field":"start_ns","got":-9_223_372_036_854_775_808.0_f64,"min":i64::MIN,"max":i64::MAX})
    );
    // Float notation of ordinary integers is still accepted and exact.
    for (literal, value) in [
        ("1.0", 1_i64),
        ("1e3", 1000),
        ("-0.0", 0),
        ("1.7e18", 1_700_000_000_000_000_000),
    ] {
        let args: Value =
            serde_json::from_str(&format!(r#"{{"bundle_id":"b","start_ns":{literal}}}"#)).unwrap();
        let accepted = super::args::normalize("arb_query_logs", schema, args).unwrap();
        assert_eq!(accepted["start_ns"], json!(value), "{literal}");
    }
}

/// M-2: one `tap_crop` target at a time, with the conflicting names and a remedy in the error.
#[test]
fn injected_index_excludes_every_other_crop_target() {
    let schema = input_schema(ProtocolVersion::default(), "arb_inspect_frames");
    for (extra, names) in [
        (json!({"tap_index":0}), vec!["injected_index", "tap_index"]),
        (
            json!({"tap_x":1,"tap_y":2,"frame_index":0}),
            vec!["injected_index", "tap_x", "tap_y"],
        ),
        (
            json!({"tap_index":0,"tap_x":1,"tap_y":2}),
            vec!["injected_index", "tap_index", "tap_x", "tap_y"],
        ),
    ] {
        let mut args = json!({"bundle_id":"b","mode":"tap_crop","injected_index":0});
        args.as_object_mut()
            .unwrap()
            .extend(extra.as_object().unwrap().clone());
        let error = super::args::normalize("arb_inspect_frames", schema, args.clone()).unwrap_err();
        assert_eq!(error.details["conflicts"], json!(names), "{args}");
        assert_eq!(
            error.message,
            format!("{} cannot be combined.", names.join(", "))
        );
        assert!(
            error.hint.contains("injected_index alone"),
            "{}",
            error.hint
        );
    }
}

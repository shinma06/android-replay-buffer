//! PDD SSOT `docs/specs/ui-feedback-contract-table.json` against the `arbd` wire types and the
//! `arb-storage` disk-state / forget gates. The Kotlin client checks the same rows.

use arb_storage::catalog::{
    BundleDiskState, Catalog, CatalogFormatVersion, NewBundleEntry, probe_bundle_disk_state,
};
use arbd::protocol::{
    BundleEntryView, BundleForgetResponse, BundleGcResponse, SaveOutcomeResponse,
};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};

const TABLE: &str = include_str!("../../../../docs/specs/ui-feedback-contract-table.json");

fn table() -> Value {
    serde_json::from_str(TABLE).expect("ui-feedback-contract-table.json must be valid JSON")
}

fn rows<'a>(doc: &'a Value, key: &str) -> &'a [Value] {
    doc[key]
        .as_array()
        .unwrap_or_else(|| panic!("`{key}` must be an array"))
}

/// The row's wire object must survive a Rust round trip unchanged: every field is a real
/// `arbd` field and none is dropped or renamed.
fn round_trip<T: DeserializeOwned + Serialize>(id: &str, wire: &Value) -> T {
    let parsed: T = serde_json::from_value(wire.clone())
        .unwrap_or_else(|e| panic!("{id}: not an arbd wire object: {e}"));
    assert_eq!(
        &serde_json::to_value(&parsed).expect("contract table"),
        wire,
        "{id}: wire round trip"
    );
    parsed
}

fn label_count(value: &Value) -> usize {
    value.as_array().map_or(0, Vec::len)
}

fn assert_buckets_surfaced(id: &str, labels: &Value, response: &Value, expected: &Value) {
    let tokens: Vec<&str> = expected["summary_tokens"]
        .as_array()
        .expect("contract table")
        .iter()
        .map(|t| t.as_str().expect("contract table"))
        .collect();
    for (field, label) in labels.as_object().expect("contract table") {
        let n = label_count(&response[field]);
        let token = format!("{}{n}", label.as_str().expect("contract table"));
        assert_eq!(
            tokens.contains(&token.as_str()),
            n > 0,
            "{id}: bucket `{field}` (count {n}) must be surfaced iff non-empty"
        );
    }
}

#[test]
fn gc_rows_are_arbd_responses_and_every_skip_or_failure_warns() {
    let doc = table();
    let labels = &doc["gc_bucket_labels"];
    let mut fields: Vec<&str> = labels
        .as_object()
        .expect("contract table")
        .keys()
        .map(String::as_str)
        .collect();
    fields.sort_unstable();
    let gc_rows = rows(&doc, "gc_rows");
    assert!(gc_rows.len() >= 10);
    for row in gc_rows {
        let id = row["id"].as_str().expect("contract table");
        let gc: BundleGcResponse = round_trip(id, &row["response"]);
        let mut wire_fields: Vec<String> = serde_json::to_value(&gc)
            .expect("contract table")
            .as_object()
            .expect("contract table")
            .keys()
            .cloned()
            .collect();
        wire_fields.sort_unstable();
        assert_eq!(wire_fields, fields, "{id}: labels must cover every bucket");
        let warns = !gc.skipped_leased_bundle_ids.is_empty()
            || !gc.skipped_active_job_bundle_ids.is_empty()
            || !gc.skipped_unmanaged_or_legacy_bundle_ids.is_empty()
            || !gc.skipped_in_grace_bundle_ids.is_empty()
            || !gc.failed.is_empty();
        let expected = &row["expected"];
        assert_eq!(
            expected["severity"],
            json!(if warns { "warning" } else { "info" }),
            "{id}: severity"
        );
        assert_buckets_surfaced(id, labels, &row["response"], expected);
    }
}

#[test]
fn forget_rows_are_arbd_responses_and_every_protection_warns() {
    let doc = table();
    let labels = &doc["forget_bucket_labels"];
    let forget_rows = rows(&doc, "forget_rows");
    assert!(forget_rows.len() >= 6);
    for row in forget_rows {
        let id = row["id"].as_str().expect("contract table");
        let res: BundleForgetResponse = round_trip(id, &row["response"]);
        let warns = !res.skipped_present_bundle_ids.is_empty()
            || !res.skipped_storage_unavailable_bundle_ids.is_empty()
            || !res.skipped_leased_bundle_ids.is_empty()
            || !res.skipped_active_job_bundle_ids.is_empty();
        let expected = &row["expected"];
        assert_eq!(
            expected["severity"],
            json!(if warns { "warning" } else { "info" }),
            "{id}: severity"
        );
        assert_buckets_surfaced(id, labels, &row["response"], expected);
    }
}

#[test]
fn save_rows_are_arbd_save_outcomes() {
    let doc = table();
    for row in rows(&doc, "save_rows") {
        let id = row["id"].as_str().expect("contract table");
        let outcome: SaveOutcomeResponse = round_trip(id, &row["response"]);
        assert_eq!(outcome.job.job_id, "job-42", "{id}");
    }
}

#[test]
fn disk_state_rows_match_probe_and_non_destructive_forget() {
    let doc = table();
    for row in rows(&doc, "disk_state_rows") {
        let id = row["id"].as_str().expect("contract table");
        let expected = &row["expected"];
        let view: BundleEntryView = serde_json::from_value(row["entry"].clone())
            .unwrap_or_else(|e| panic!("{id}: not a BundleEntryView: {e}"));
        let effective: BundleDiskState =
            serde_json::from_value(expected["effective_disk_state"].clone())
                .expect("contract table");
        assert_eq!(view.disk_state, effective, "{id}: wire disk_state");

        let tmp = tempfile::tempdir().expect("contract table");
        let managed = tmp.path().join("managed");
        let catalog =
            Catalog::open(tmp.path().join("catalog.sqlite"), &managed).expect("contract table");
        let bundle_path = match effective {
            BundleDiskState::Present => {
                let p = managed.join(&view.bundle_id);
                std::fs::create_dir_all(&p).expect("contract table");
                p
            }
            BundleDiskState::Missing => managed.join(&view.bundle_id),
            _ => tmp.path().join("unmounted").join(&view.bundle_id),
        };
        let entry = NewBundleEntry {
            bundle_id: view.bundle_id.clone(),
            path: bundle_path.clone(),
            format_version: CatalogFormatVersion::V2,
            parent_bundle_id: None,
            created_at_utc: view.created_at_utc.clone(),
        };
        catalog.register_bundle(&entry).expect("contract table");
        assert_eq!(
            probe_bundle_disk_state(&bundle_path),
            effective,
            "{id}: probe"
        );

        let now = "2026-11-25T01:00:00Z";
        let single = catalog
            .forget_missing_bundle(&view.bundle_id, now)
            .expect("contract table");
        let single = serde_json::to_value(BundleForgetResponse {
            forgotten_bundle_ids: single.forgotten_bundle_ids,
            skipped_present_bundle_ids: single.skipped_present_bundle_ids,
            skipped_storage_unavailable_bundle_ids: single.skipped_storage_unavailable_bundle_ids,
            skipped_leased_bundle_ids: single.skipped_leased_bundle_ids,
            skipped_active_job_bundle_ids: single.skipped_active_job_bundle_ids,
            reaped_lease_ids: single.reaped_lease_ids,
        })
        .expect("contract table");
        let bucket = expected["forget_bucket"].as_str().expect("contract table");
        assert_eq!(
            single[bucket],
            json!([view.bundle_id]),
            "{id}: bundle.forget bucket ({single})"
        );
        assert_eq!(
            expected["can_forget"],
            json!(bucket == "forgotten_bundle_ids"),
            "{id}: only a forgettable entry may be forgotten"
        );
        let bulk_catalog =
            Catalog::open(tmp.path().join("bulk.sqlite"), &managed).expect("catalog");
        bulk_catalog.register_bundle(&entry).expect("register");
        let bulk = bulk_catalog
            .prune_missing_bundles(now)
            .expect("bulk forget");
        let expected_ids = |field| {
            if bucket == field {
                vec![view.bundle_id.clone()]
            } else {
                vec![]
            }
        };
        assert_eq!(
            bulk.forgotten_bundle_ids,
            expected_ids("forgotten_bundle_ids"),
            "{id}: bulk forgotten"
        );
        assert_eq!(
            bulk.skipped_storage_unavailable_bundle_ids,
            expected_ids("skipped_storage_unavailable_bundle_ids"),
            "{id}: bulk unmounted"
        );
        assert!(
            bulk.skipped_present_bundle_ids.is_empty(),
            "{id}: all_missing excludes present entries from the report"
        );
        assert_eq!(expected["disk_untouched"], true);
        assert_eq!(
            bundle_path.is_dir(),
            effective == BundleDiskState::Present,
            "{id}: forget never creates or deletes bundle directories"
        );
    }
}

/// `info_code_rows` has exactly one row per code in `arb_core::info_code::SAVE_INFO_CODES`, so
/// the daemon cannot emit a save info code that no surface knows how to show, and every row says
/// what each surface shows (`null` = intentionally nothing; IDE/CLI Japanese, MCP English).
#[test]
fn every_save_info_code_has_a_surface_row() {
    let doc = table();
    let rows = rows(&doc, "info_code_rows");
    let codes: Vec<&str> = rows
        .iter()
        .map(|r| r["code"].as_str().expect("code"))
        .collect();
    assert_eq!(codes, arb_core::info_code::SAVE_INFO_CODES);
    let japanese = |s: &str| s.chars().any(|c| ('\u{3040}'..='\u{30ff}').contains(&c));
    for row in rows {
        let code = row["code"].as_str().expect("code");
        for surface in ["ide", "cli", "mcp"] {
            let cell = &row[surface];
            assert!(cell.is_null() || cell.is_string(), "{code}.{surface}");
            if let Some(text) = cell.as_str() {
                assert_eq!(
                    japanese(text),
                    surface != "mcp",
                    "{code}.{surface}: `{text}`"
                );
            }
        }
    }
    let forget = doc["unmanaged_gc_actions"][0].as_str().expect("action");
    let unmanaged = rows
        .iter()
        .find(|r| r["code"] == arb_core::info_code::NOT_GC_MANAGED)
        .expect("not_gc_managed row");
    for surface in ["ide", "cli"] {
        assert!(
            unmanaged[surface]
                .as_str()
                .is_some_and(|t| t.contains(forget)),
            "not_gc_managed.{surface} names the unregister action `{forget}`"
        );
    }
}

/// A text that names `<id>` (`bundles forget <id>`) describes a saved bundle, so the daemon adds
/// its code only when the outcome has a `bundle_id` (`SaveOutcomeResponse::note_storage_scope`)
/// and `arb-cli` / `client-core` print it only with one. A new code that names `<id>` must
/// decide the same, so it fails here until it is listed.
#[test]
fn info_code_texts_naming_an_id_belong_to_a_saved_bundle() {
    let doc = table();
    for row in rows(&doc, "info_code_rows") {
        let code = row["code"].as_str().expect("code");
        for surface in ["ide", "cli", "mcp"] {
            if row[surface].as_str().is_some_and(|t| t.contains("<id>")) {
                assert_eq!(
                    code,
                    arb_core::info_code::NOT_GC_MANAGED,
                    "{code}.{surface} names `<id>`: guard it on `bundle_id` in the daemon, \
                     `info_notice::lines` and `SaveInfoCodes.ideText`, then list it here"
                );
            }
        }
    }
}

/// The part of `text` before an inline test module (`#[cfg(test)]`, optionally followed by more
/// attributes, then `mod name {` on the same or a later line). `mod name;` declarations
/// do not open a block, so they do not end the production part.
fn production_part(text: &str) -> &str {
    for (at, marker) in text.match_indices("#[cfg(test)]") {
        let mut rest = text[at + marker.len()..].trim_start();
        while rest.starts_with("#[") {
            let Some(end) = rest.find(']') else { break };
            rest = rest[end + 1..].trim_start();
        }
        let rest = rest.strip_prefix("pub ").unwrap_or(rest);
        let rest = rest.strip_prefix("pub(crate) ").unwrap_or(rest);
        if rest.starts_with("mod ")
            && rest
                .lines()
                .next()
                .is_some_and(|l| l.trim_end().ends_with('{'))
        {
            return &text[..at];
        }
    }
    text
}

/// Expressions that mention `info_code…` and push into, extend or build a list, or carry a
/// string literal. The expression runs from the mention to the next `;`, `,`, `{` or `}`.
fn untyped_info_code_uses(production: &str) -> Vec<String> {
    const MUTATORS: [&str; 5] = [".push(", ".extend", ".insert(", ".append(", "vec!"];
    production
        .match_indices("info_code")
        .filter_map(|(at, _)| {
            let tail = &production[at..];
            let statement = &tail[..tail.find([';', ',', '{', '}']).unwrap_or(tail.len())];
            (statement.contains('"') || MUTATORS.iter().any(|m| statement.contains(m)))
                .then(|| statement.trim().to_owned())
        })
        .collect()
}

#[test]
fn untyped_info_code_uses_are_found() {
    for bad in [
        "codes.info_codes.push(\"new_code\".into());",
        "evidence.info_codes\n    .get_or_insert_with(Vec::new)\n    .push(code);",
        "let info_codes = vec![\"video_static_hold\".to_owned()];",
        "info_codes.extend(other);",
        "let x = info_code::NOT_GC_MANAGED.insert(\"a\");",
    ] {
        assert_eq!(untyped_info_code_uses(bad).len(), 1, "{bad}");
    }
    for good in [
        "evidence.push_info_code(SaveInfoCode::NotGcManaged);",
        "info_codes: dirs.finish(),",
        "use arb_core::info_code::SaveInfoCode;",
        "vec![arb_core::info_code::SaveInfoCode::VideoStaticHold]",
    ] {
        assert_eq!(untyped_info_code_uses(good), Vec::<String>::new(), "{good}");
    }
}

/// `info_codes` is typed (`arb_core::info_code::SaveInfoCode`), so a literal cannot be stored in
/// it. This guard keeps it that way: production `arbd` code adds to `info_codes` only through
/// `SaveEvidence::push_info_code` (anything else that pushes, extends or builds the list, or
/// puts a string literal next to it, is rejected), so a raw literal or an unregistered code has
/// no way in even if the field type were loosened to strings again.
#[test]
fn arbd_pushes_info_codes_only_through_the_typed_helper() {
    const HELPER: &str = "pub(crate) fn push_info_code(";
    let src = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
    let mut stack = vec![src];
    let mut offenders = Vec::new();
    let mut helpers = 0;
    while let Some(dir) = stack.pop() {
        for entry in std::fs::read_dir(&dir).expect("read src") {
            let path = entry.expect("entry").path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
            if path.extension().is_none_or(|e| e != "rs") || name.ends_with("_tests.rs") {
                continue;
            }
            // Windows checkouts may use CRLF.
            let text = std::fs::read_to_string(&path)
                .expect("read source")
                .replace("\r\n", "\n");
            let mut production = production_part(&text).to_owned();
            // The helper is the one allowed mutation: cut its body out before scanning.
            if let Some(start) = production.find(HELPER) {
                helpers += 1;
                let end = production[start..]
                    .find("\n    }\n")
                    .map_or(production.len(), |e| start + e + "\n    }\n".len());
                production.replace_range(start..end, "");
            }
            for statement in untyped_info_code_uses(&production) {
                offenders.push(format!("{}: {statement}", path.display()));
            }
        }
    }
    assert_eq!(helpers, 1, "exactly one `push_info_code` helper");
    assert!(
        offenders.is_empty(),
        "info codes must be added with `SaveEvidence::push_info_code(SaveInfoCode::…)`: {offenders:?}"
    );
}

#[test]
fn production_part_stops_at_an_inline_test_module_in_any_shape() {
    for shape in [
        "#[cfg(test)]\nmod tests {\n}\n",
        "#[cfg(test)] mod tests {\n}\n",
        "#[cfg(test)]\n#[allow(clippy::unwrap_used)]\nmod tests {\n}\n",
        "#[cfg(test)]\npub(crate) mod tests {\n}\n",
    ] {
        let text = format!("fn prod() {{}}\n{shape}");
        assert_eq!(production_part(&text), "fn prod() {}\n", "{shape:?}");
    }
    let declared = "#[cfg(test)]\nmod capture_tests;\nfn prod() {}\n";
    assert_eq!(
        production_part(declared),
        declared,
        "`mod x;` is not a block"
    );
}

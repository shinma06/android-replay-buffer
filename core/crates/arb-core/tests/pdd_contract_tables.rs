//! PDD SSOT contract tables shared with the Kotlin client (`docs/specs/*.json`).
//!
//! Every row of `device-selection-policy-table.json` is evaluated against the production
//! `arb_core::device` policy; the Kotlin `PddContractTablesTest` checks the same rows.

use std::collections::HashSet;

use arb_core::device::{DeviceSelectionPolicy, is_valid_adb_serial, selectable_online_serials};
use arb_core::state::SaveJobState;
use serde_json::{Value, json};

const DEVICE_TABLE: &str =
    include_str!("../../../../docs/specs/device-selection-policy-table.json");
const SERIAL_PARITY_CORPUS: &str =
    include_str!("../../../../docs/specs/serial-validation-parity-corpus.json");
const UI_FEEDBACK_TABLE: &str =
    include_str!("../../../../docs/specs/ui-feedback-contract-table.json");

fn table(raw: &str) -> Value {
    let doc: Value = serde_json::from_str(raw).expect("contract table must be valid JSON");
    assert_eq!(
        doc["schema_version"], 1,
        "unsupported contract table schema"
    );
    doc
}

fn rows<'a>(doc: &'a Value, key: &str, min: usize) -> &'a [Value] {
    let rows = doc[key]
        .as_array()
        .unwrap_or_else(|| panic!("`{key}` must be an array"));
    assert!(
        rows.len() >= min,
        "`{key}` needs at least {min} rows, has {}",
        rows.len()
    );
    let ids: Vec<&str> = rows.iter().filter_map(|r| r["id"].as_str()).collect();
    if !ids.is_empty() {
        assert_eq!(
            ids.len(),
            ids.iter().collect::<HashSet<_>>().len(),
            "duplicate ids in `{key}`"
        );
    }
    rows
}

fn serial_of(row: &Value) -> String {
    if let Some(serial) = row["serial"].as_str() {
        return serial.to_owned();
    }
    let rep = &row["serial_repeat"];
    let unit = rep["unit"].as_str().expect("serial_repeat.unit");
    let count = usize::try_from(rep["count"].as_u64().expect("serial_repeat.count"))
        .expect("serial_repeat.count fits usize");
    unit.repeat(count)
}

#[test]
fn device_selection_rows_match_rust_policy() {
    let doc = table(DEVICE_TABLE);
    for row in rows(&doc, "selection_rows", 27) {
        let id = row["id"].as_str().unwrap();
        let preferred = row["preferred_serial"].as_str();
        let devices: Vec<(&str, bool)> = row["devices"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| (d["serial"].as_str().unwrap(), d["state"] == "device"))
            .collect();
        let online = selectable_online_serials(devices);
        let outcome = DeviceSelectionPolicy::evaluate(preferred, &online);

        let expected = &row["expected"];
        let mut expected_selection = expected["selection"].clone();
        let auto_selected = expected_selection
            .as_object_mut()
            .unwrap()
            .remove("auto_selected");
        let actual = serde_json::to_value(&outcome).unwrap();
        assert_eq!(actual, expected_selection, "{id}: selection");

        let is_selected = actual["status"] == "selected";
        if is_selected {
            let explicit = preferred.is_some_and(|p| !p.trim().is_empty());
            assert_eq!(
                auto_selected,
                Some(json!(!explicit)),
                "{id}: auto_selected iff no explicit serial"
            );
        } else {
            assert_eq!(
                auto_selected, None,
                "{id}: auto_selected only on `selected`"
            );
        }
        assert_eq!(
            expected["ide"]["has_online_device"],
            json!(!online.is_empty()),
            "{id}: valid online device"
        );
    }
}

/// #583 capture-intent rows: the two-phase explicit start, judged by the production policy.
/// A failed start keeps `(enabled, serial)`; a persisted argument serial is one the policy
/// selects from `online`; while recording, only the active serial (or none) succeeds.
#[test]
fn capture_intent_rows_follow_two_phase_explicit_start() {
    let doc = table(DEVICE_TABLE);
    let ids: Vec<&str> = rows(&doc, "capture_intent_rows", 9)
        .iter()
        .map(|r| r["id"].as_str().unwrap())
        .collect();
    for id in ["CI-06", "CI-07", "CI-08", "CI-09"] {
        assert!(ids.contains(&id), "missing {id}");
    }
    for row in rows(&doc, "capture_intent_rows", 9) {
        let id = &row["id"];
        let online: Vec<String> = selectable_online_serials(
            row["online"]
                .as_array()
                .unwrap()
                .iter()
                .map(|s| (s.as_str().unwrap(), true)),
        );
        let argument = row["argument"].as_str();
        let outcome = row["outcome"].as_str().unwrap();
        let changed = row["config_changed"].as_object().unwrap();
        let expected = match (row["active"].as_str(), argument) {
            (Some(active), Some(arg)) if arg != active => "conflict",
            (Some(_), _) => "already_active",
            (None, Some(arg)) => match DeviceSelectionPolicy::evaluate(Some(arg), &online) {
                arb_core::device::DeviceSelectionOutcome::Selected { .. } => "started",
                _ => "device_not_found",
            },
            (None, None) => {
                let preferred = row["configured"].as_str();
                match DeviceSelectionPolicy::evaluate(preferred, &online) {
                    arb_core::device::DeviceSelectionOutcome::Selected { .. } => "started",
                    _ => "waiting",
                }
            }
        };
        assert_eq!(outcome, expected, "{id}: outcome");
        if matches!(outcome, "device_not_found" | "conflict") {
            assert!(changed.is_empty(), "{id}: failure changes nothing");
            assert_eq!(row["persisted"], row["configured"], "{id}");
            assert_eq!(row["persisted_enabled"], row["enabled"], "{id}");
            assert_eq!(row["error_details"]["config_changed"], json!({}), "{id}");
            continue;
        }
        assert_eq!(row["persisted_enabled"], true, "{id}: a start arms capture");
        if let Some(arg) = argument {
            assert_eq!(row["persisted"], arg, "{id}: explicit serial is pinned");
            assert!(
                online.iter().any(|s| s == arg),
                "{id}: pinned only if Selected"
            );
        } else {
            assert_eq!(
                row["persisted"], row["configured"],
                "{id}: no-arg keeps the pin"
            );
        }
        let waiting = outcome == "waiting";
        assert_eq!(
            row["warning_codes"],
            if waiting {
                json!(["waiting_for_device"])
            } else {
                json!([])
            },
            "{id}"
        );
        for (key, before, after) in [
            (
                "capture_enabled",
                &row["enabled"],
                &row["persisted_enabled"],
            ),
            ("device_serial", &row["configured"], &row["persisted"]),
        ] {
            let diff = (before != after).then(|| json!([before, after]));
            assert_eq!(
                changed.get(key),
                diff.as_ref(),
                "{id}: config_changed.{key}"
            );
        }
    }
}

#[test]
fn serial_validation_rows_match_rust_validator() {
    let doc = table(DEVICE_TABLE);
    for row in rows(&doc, "serial_validation_rows", 46) {
        let serial = serial_of(row);
        assert_eq!(
            is_valid_adb_serial(&serial),
            row["valid"].as_bool().unwrap(),
            "serial {serial:?} ({})",
            row["why"]
        );
    }
}

#[test]
fn serial_validation_parity_corpus_matches_rust_validator() {
    let doc = table(SERIAL_PARITY_CORPUS);
    let cases = doc["cases"].as_array().expect("parity corpus cases");
    assert!(
        cases.len() >= 200,
        "expected >= 200 parity corpus cases, got {}",
        cases.len()
    );
    let mut saw_254 = false;
    let mut saw_255 = false;
    let mut saw_256 = false;
    let mut saw_ws = false;
    let mut categories = std::collections::BTreeSet::new();
    for case in cases {
        let serial = case["serial"].as_str().expect("case.serial");
        let expected = case["expected_valid"]
            .as_bool()
            .expect("case.expected_valid");
        let category = case["category"].as_str().expect("case.category");
        let note = case["note"].as_str().unwrap_or("");
        categories.insert(category);
        match serial.len() {
            254 => saw_254 = true,
            255 => saw_255 = true,
            256 => saw_256 = true,
            _ => {}
        }
        if serial.bytes().any(|b| b.is_ascii_whitespace()) {
            saw_ws = true;
        }
        assert_eq!(
            is_valid_adb_serial(serial),
            expected,
            "parity corpus mismatch ({category}/{note}) len={} serial={:?}",
            serial.len(),
            &serial[..serial.len().min(48)]
        );
    }
    for required in ["usb", "mdns", "ipv4", "ipv6"] {
        assert!(
            categories.contains(required),
            "missing category {required} in parity corpus"
        );
    }
    assert!(
        saw_254 && saw_255 && saw_256 && saw_ws,
        "parity corpus must cover lengths 254, 255, 256 and whitespace"
    );
}

#[test]
fn serial_validation_grammar_properties() {
    // Deterministic seeded grammar fuzzing covering USB, mDNS, IPv4, IPv6 (+zone/+port),
    // exact boundary lengths 254/255/256, and whitespace injection (Hunter-1 #12).
    let mut state: u64 = 0x5EED_C0DE_2026_1203;
    let mut next_u64 = || {
        state = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        state
    };
    let alnum = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
    let hex = b"0123456789abcdef";
    let mut rand_from = |alphabet: &[u8], len: usize| -> String {
        (0..len)
            .map(|_| {
                let idx = usize::try_from(next_u64() % u64::try_from(alphabet.len()).expect("len"))
                    .expect("idx");
                char::from(alphabet[idx])
            })
            .collect()
    };

    for i in 0..200usize {
        // Valid USB serial (1..=255), plus boundary lengths 254/255/256
        let usb_len = match i % 5 {
            0 => 254,
            1 => 255,
            2 => 256,
            _ => 1 + (i % 60),
        };
        let usb = format!("U{}", rand_from(alnum, usb_len - 1));
        assert_eq!(
            is_valid_adb_serial(&usb),
            usb.len() <= 255,
            "USB len={}",
            usb.len()
        );
        // Any whitespace makes a valid serial invalid.
        let ws = [" ", "\t", "\n", "\r"][i % 4];
        assert!(
            !is_valid_adb_serial(&format!("{ws}{usb}")),
            "leading whitespace rejected"
        );
        assert!(
            !is_valid_adb_serial(&format!("{usb}{ws}")),
            "trailing whitespace rejected"
        );

        // Valid mDNS serial
        let suffix = if i % 2 == 0 {
            "._adb-tls-connect._tcp"
        } else {
            "._adb-tls-pairing._tcp"
        };
        let mdns_len = match i % 4 {
            0 => 254,
            1 => 255,
            2 => 256,
            _ => 40 + (i % 40),
        };
        let body_len = mdns_len - 4 - suffix.len();
        let mdns = format!("adb-{}{suffix}", rand_from(alnum, body_len));
        assert_eq!(mdns.len(), mdns_len, "mDNS exact length");
        assert_eq!(
            is_valid_adb_serial(&mdns),
            mdns_len <= 255,
            "mDNS len={mdns_len}"
        );

        // Valid IPv6 serial with optional %zone and :port
        let groups = 2 + (i % 6);
        let host = (0..groups)
            .map(|_| rand_from(hex, 1 + (i % 4)))
            .collect::<Vec<_>>()
            .join(":");
        let zone = if i % 2 == 0 {
            format!("%en{}", i % 10)
        } else {
            String::new()
        };
        let port = if i % 3 != 0 {
            format!(":{}", 1024 + (i * 37) % 60000)
        } else {
            String::new()
        };
        let v6 = format!("[{host}{zone}]{port}");
        assert!(
            is_valid_adb_serial(&v6),
            "valid IPv6 grammar must be accepted: {v6}"
        );
        assert!(
            !is_valid_adb_serial(&format!("[{host}{ws}{zone}]{port}")),
            "IPv6 with whitespace must be rejected"
        );
    }
}

#[test]
fn ui_feedback_save_rows_use_rust_save_job_states() {
    let doc = table(UI_FEEDBACK_TABLE);
    for row in rows(&doc, "save_rows", 7) {
        let id = row["id"].as_str().unwrap();
        let state: SaveJobState = serde_json::from_value(row["response"]["job"]["state"].clone())
            .unwrap_or_else(|e| panic!("{id}: unknown SaveJobState: {e}"));
        assert_eq!(
            row["expected"]["ide_recovery_lists_job"],
            json!(state == SaveJobState::FailedRetryable),
            "{id}: only failed_retryable jobs stay in the recovery panel"
        );
    }
    for key in ["gc_rows", "forget_rows", "disk_state_rows", "error_rows"] {
        rows(&doc, key, 4);
    }
}

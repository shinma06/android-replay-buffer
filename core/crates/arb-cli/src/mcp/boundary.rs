//! The shared-daemon non-interference boundary of the MCP surface.
//!
//! A human (Android Studio, `arb-tray`, `arb-cli`) and an agent (MCP) use the same `arbd` at the
//! same time. MCP therefore never toggles recording, switches devices, edits settings, deletes or
//! restores bundles, or recovers save jobs. Those daemon RPCs stay available to the human
//! surfaces. Clients that still call a tool or prompt removed from MCP get a `-32602` that names
//! the human-managed surface and the read-only MCP alternative.

/// Recording control, device selection and settings.
const HUMAN_CONTROL: &str = "recording control, device selection and settings are managed by the human in Android Studio, arb-tray or arb-cli, so agent and human never interfere. Read the recording state and config_summary with arb_status, or saved bundles with arb_list_bundles.";
/// Bundle deletion, restore and catalog cleanup.
const HUMAN_LIBRARY: &str = "bundle deletion, restore and cleanup are managed by the human in Android Studio or arb-cli, to protect shared bundles. Read the catalog with arb_list_bundles.";
/// Failed save job recovery.
const HUMAN_JOBS: &str = "failed save jobs are recovered by the human in Android Studio or with arb-cli jobs. Check arb_status.save.failed_jobs.";

/// Every tool name removed from MCP, in the order of the original catalog.
#[cfg(test)]
pub(super) const REMOVED_TOOLS: [&str; 11] = [
    "arb_capture_start",
    "arb_capture_stop",
    "arb_config_get",
    "arb_config_update",
    "arb_devices",
    "arb_jobs",
    "arb_save_logs",
    "arb_trash_bundle",
    "arb_restore_bundle",
    "arb_gc_bundles",
    "arb_forget_bundle",
];

/// Recognize control vocabulary in guessed tool names while keeping ordinary typo hints.
pub(super) fn guessed_control(name: &str) -> bool {
    const WORDS: &[&str] = &[
        "start",
        "stop",
        "record",
        "recording",
        "capture",
        "device",
        "devices",
        "config",
        "setting",
        "settings",
        "delete",
        "remove",
        "trash",
        "gc",
        "clean",
        "cleanup",
        "forget",
        "job",
        "jobs",
        "tap",
        "click",
        "swipe",
        "input",
        "type",
        "press",
        "launch",
    ];
    name.split('_').any(|word| WORDS.contains(&word))
}

/// The `-32602` message for a tool that MCP no longer exposes, or `None` for any other name.
pub(super) fn removed_tool(name: &str) -> Option<String> {
    let reason = match name {
        "arb_capture_start" | "arb_capture_stop" | "arb_devices" | "arb_config_update"
        | "arb_config_get" => HUMAN_CONTROL,
        "arb_trash_bundle" | "arb_restore_bundle" | "arb_gc_bundles" | "arb_forget_bundle" => {
            HUMAN_LIBRARY
        }
        "arb_jobs" => HUMAN_JOBS,
        "arb_save_logs" => {
            return Some(
                "arb_save_logs was removed; use arb_save with logs_only: true.".to_owned(),
            );
        }
        _ => return None,
    };
    Some(format!("{name} is not available over MCP: {reason}"))
}

/// The `-32602` message for a prompt that MCP no longer exposes, or `None` for any other name.
pub(super) fn removed_prompt(name: &str) -> Option<&'static str> {
    (name == "safe_cleanup_review").then_some(
        "safe_cleanup_review was removed: bundle cleanup is managed by the human in Android Studio or arb-cli. Use export_evidence_clip, investigate_crash or triage_recent_bug.",
    )
}

#[cfg(test)]
mod tests {
    use super::{REMOVED_TOOLS, removed_prompt, removed_tool};

    #[test]
    fn every_removed_tool_names_the_human_surface_and_a_read_only_alternative() {
        for name in REMOVED_TOOLS {
            let message = removed_tool(name).unwrap();
            assert!(message.starts_with(name), "{message}");
            assert!(
                message.contains("arb_save")
                    || message.contains("arb_status")
                    || message.contains("arb_list_bundles"),
                "{message}"
            );
            if name != "arb_save_logs" {
                assert!(message.contains("arb-cli"), "{message}");
                assert!(message.contains("human"), "{message}");
            }
            for other in REMOVED_TOOLS.iter().filter(|o| **o != name) {
                assert!(!message.contains(other), "{message}");
            }
        }
        assert!(removed_tool("arb_status").is_none());
        assert!(removed_tool("arb_unknown").is_none());
        assert!(removed_prompt("safe_cleanup_review").is_some());
        assert!(removed_prompt("investigate_crash").is_none());
    }
}

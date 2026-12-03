//! Selection of the end of a manual save window on the host continuous clock.
//!
//! The decisions are made by the Verus-verified kernel `arb_verified::select` (W1/W2 of
//! `docs/pdd/INTENT-002-time-selection-and-window-identity.md`); this module only maps its
//! values to the serde types.
use arb_verified::select::{self as kernel, AnchorKind};
use serde::{Deserialize, Serialize};

/// Which observation fixed the end of the save window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SaveWindowAnchorKind {
    /// Capture was active when the window was requested.
    LiveNow,
    /// Capture had stopped with evidence still retained.
    RetainedBufferEnd,
}

/// Decision persisted with the pinned window so retries report its original timing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveWindowAnchor {
    /// Source of the chosen endpoint.
    pub kind: SaveWindowAnchorKind,
    /// End of the closed window, in host continuous nanoseconds.
    pub anchor_pc_cont_ns: i64,
    /// Elapsed time since the retained endpoint when host time is available.
    pub retained_buffer_age_ns: Option<u64>,
}

/// Reason a manual save window cannot be established.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum SaveWindowAnchorError {
    /// No eligible clock or retained evidence is available.
    CaptureNotRunning,
}

/// Selects a live or retained endpoint from observations on one clock axis.
///
/// # Errors
/// Returns `SaveWindowAnchorError::CaptureNotRunning` if stopped without retained data
/// or if active with no usable timestamp.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the caller's capture activity is the single boolean input to the window contract"
)]
pub fn resolve_save_window_anchor(
    active: bool,
    host_now_ns: Option<i64>,
    observed_latest_ns: Option<i64>,
    retained_newest_ns: Option<i64>,
) -> Result<SaveWindowAnchor, SaveWindowAnchorError> {
    let anchor =
        kernel::resolve_anchor(active, host_now_ns, observed_latest_ns, retained_newest_ns)
            .ok_or(SaveWindowAnchorError::CaptureNotRunning)?;
    Ok(SaveWindowAnchor {
        kind: match anchor.kind {
            AnchorKind::LiveNow => SaveWindowAnchorKind::LiveNow,
            AnchorKind::RetainedBufferEnd => SaveWindowAnchorKind::RetainedBufferEnd,
        },
        anchor_pc_cont_ns: anchor.anchor_ns,
        retained_buffer_age_ns: anchor.retained_age_ns,
    })
}

/// Closed time bounds for a window ending at `end_ns`.
#[must_use]
pub const fn save_window_bounds(end_ns: i64, duration_ns: u64) -> (i64, i64) {
    kernel::save_window_bounds(end_ns, duration_ns)
}

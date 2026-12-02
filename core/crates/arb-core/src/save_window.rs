//! Selection of the end of a manual save window on the host continuous clock.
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
    if active {
        let anchor = host_now_ns
            .max(observed_latest_ns)
            .or(retained_newest_ns)
            .ok_or(SaveWindowAnchorError::CaptureNotRunning)?;
        return Ok(SaveWindowAnchor {
            kind: SaveWindowAnchorKind::LiveNow,
            anchor_pc_cont_ns: anchor,
            retained_buffer_age_ns: None,
        });
    }
    let retained = retained_newest_ns.ok_or(SaveWindowAnchorError::CaptureNotRunning)?;
    let anchor = host_now_ns.map_or(retained, |now| now.min(retained));
    Ok(SaveWindowAnchor {
        kind: SaveWindowAnchorKind::RetainedBufferEnd,
        anchor_pc_cont_ns: anchor,
        retained_buffer_age_ns: host_now_ns.map(|now| now.saturating_sub(anchor).unsigned_abs()),
    })
}

/// Closed time bounds for a window ending at `end_ns`.
#[must_use]
pub const fn save_window_bounds(end_ns: i64, duration_ns: u64) -> (i64, i64) {
    (end_ns.saturating_sub_unsigned(duration_ns), end_ns)
}

//! Media time coordinates used by the viewport. Frame intervals are half-open.

use arb_verified::timeline as kernel;

#[cfg(kani)]
pub(crate) use kernel::overlay_hold_end;
pub use kernel::{end_ns, frame_at_time_ns, out_frame, out_time, quantize_durations_ns_to_ticks};
pub(crate) use kernel::{overlay_schedule, picture_at, quantize_trim_durations};

/// Compatibility name for the displayed-frame lookup.
pub use frame_at_time_ns as frame_at_time;

/// Relative sample starts for the wire. An empty table selects estimated CFR on the client.
pub fn viewport_timestamps(pts: impl ExactSizeIterator<Item = i64>) -> Vec<i64> {
    if kernel::viewport_table_fits(pts.len()) {
        normalized_timestamps(pts)
    } else {
        Vec::new()
    }
}

pub(crate) fn normalized_timestamps(pts: impl ExactSizeIterator<Item = i64>) -> Vec<i64> {
    kernel::normalized_timestamps(pts.collect())
}

#[cfg(any(test, feature = "test-support"))]
pub(crate) fn frame_at_time_by<T>(
    samples: &[T],
    time: i64,
    pts: impl Fn(&T) -> i64,
) -> Option<usize> {
    let cut = kernel::display_cut(samples.len(), time, |i| pts(&samples[i]));
    kernel::preceding_frame(samples.len(), cut)
}

/// Normalized screen position. Quantization happens only at the drawing boundary.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "normalized display coordinate"
)]
pub fn time_to_fraction(time: i64, end: i64) -> f64 {
    if end <= 0 {
        return 0.0;
    }
    time.clamp(0, end) as f64 / end as f64
}

/// Inverse display coordinate, rounded to the nearest nanosecond.
#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "bounded rounded display coordinate"
)]
pub fn fraction_to_time(fraction: f64, end: i64) -> i64 {
    let end = end.max(0);
    ((fraction.clamp(0.0, 1.0) * end as f64).round() as i64).clamp(0, end)
}

/// Source frames intersecting the half-open selection, with their exact display durations.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TimeRangeTrim {
    /// First visible source frame.
    pub in_frame_index: usize,
    /// Last visible source frame (inclusive).
    pub out_frame_index: usize,
    /// Selected portion of each included frame, in presentation order.
    pub durations_ns: Vec<u64>,
}

/// Intersects the normalized K10 display intervals with a half-open nanosecond selection.
///
/// # Errors
/// Rejects empty, non-increasing or nonzero-origin timelines and selections outside the track.
pub fn plan_time_range_trim(
    pts_ns: &[u64],
    duration_ns: u64,
    in_time_ns: u64,
    out_time_ns: u64,
) -> Result<TimeRangeTrim, &'static str> {
    let (in_frame_index, out_frame_index, samples) =
        kernel::trim_intervals(pts_ns, duration_ns, in_time_ns, out_time_ns)?;
    Ok(TimeRangeTrim {
        in_frame_index,
        out_frame_index,
        durations_ns: samples,
    })
}

// Existing symbolic harnesses consume the public plan through an iterator.
#[cfg(kani)]
pub(crate) fn trim_intervals(
    pts_ns: &[u64],
    duration_ns: u64,
    in_time_ns: u64,
    out_time_ns: u64,
) -> Result<(usize, usize, std::vec::IntoIter<u64>), &'static str> {
    let plan = plan_time_range_trim(pts_ns, duration_ns, in_time_ns, out_time_ns)?;
    Ok((
        plan.in_frame_index,
        plan.out_frame_index,
        plan.durations_ns.into_iter(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timeline_subframe_limits() {
        let plan = plan_time_range_trim(&[0, 1, u64::MAX - 2], u64::MAX, 1, u64::MAX).unwrap();
        assert_eq!(plan.durations_ns, [u64::MAX - 3, 2]);
        assert!(quantize_durations_ns_to_ticks(&[u64::MAX, 1], 1).is_err());
        assert!(quantize_durations_ns_to_ticks(&[u64::MAX], u32::MAX).is_err());
        assert_eq!(
            quantize_durations_ns_to_ticks(&[1, 2998, 1], 1_000_000).unwrap(),
            [1, 1, 1]
        );
        assert_eq!(quantize_durations_ns_to_ticks(&[1], 1).unwrap(), [1]);
    }

    #[test]
    fn trimmed_timescale_is_raised_only_when_a_sample_would_lose_its_tick() {
        assert_eq!(
            quantize_trim_durations(&[1, 1], 1).unwrap(),
            (1_000_000_000, vec![1, 1])
        );
        assert_eq!(
            quantize_trim_durations(&[1, 2], 90_000).unwrap(),
            (666_666_667, vec![1, 1])
        );
        assert_eq!(
            quantize_trim_durations(&[40_000_000, 40_000_000], 90_000).unwrap(),
            (90_000, vec![3600, 3600])
        );
        assert_eq!(quantize_trim_durations(&[1], 1).unwrap(), (1, vec![1]));
        // Every sample lasts at least 1 ns, so the raised clock never exceeds 1 GHz.
        assert_eq!(
            quantize_trim_durations(&[1; 5], 1).unwrap(),
            (1_000_000_000, vec![1; 5])
        );
        assert!(quantize_trim_durations(&[], 90_000).is_err());
        assert!(quantize_trim_durations(&[u64::MAX, 1], 90_000).is_err());
    }

    #[test]
    fn overlay_track_splits_long_holds_and_respects_the_boundary_limit() {
        let long = 4_294_967_301;
        let track = [0, 5, 2_147_483_652, 4_294_967_299, long];
        assert_eq!(overlay_schedule(&[0, 5, 5], long, 5).unwrap(), track);
        assert_eq!(overlay_schedule(&[0, 5, 5], long, 4), None);
        assert_eq!(overlay_schedule(&[], 0, 1).unwrap(), [0]);
        assert_eq!(overlay_schedule(&[], 0, 0), None);
    }

    #[test]
    fn picture_on_screen_is_the_last_one_started() {
        assert_eq!(picture_at(&[], 0), None);
        assert_eq!(picture_at(&[0, 10, 20], 0), Some(0));
        assert_eq!(picture_at(&[0, 10, 20], 9), Some(0));
        assert_eq!(picture_at(&[0, 10, 20], 10), Some(1));
        assert_eq!(picture_at(&[0, 10, 20], u64::MAX), Some(2));
        assert_eq!(picture_at(&[5, 10], 0), Some(0));
    }
}

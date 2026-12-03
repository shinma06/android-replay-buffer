//! Deterministic PC-side `Tap` vs `Swipe` gesture classification (zero extra Android device
//! load: every classification below runs entirely on recorded host-side touch samples).
//!
//! Owner's real Android Studio trial feedback (T-6H item 2): a swipe used to be recorded as a
//! raw sequence of `DOWN`/`MOVE`/`UP` touch samples and rendered as a flood of individual taps.
//! [`classify_stroke`] takes one fully-captured touch stroke (`DOWN -> MOVE* -> UP`) and collapses
//! it into exactly one [`GestureKind::Tap`] or [`GestureKind::Swipe`] classification.

use arb_verified::stride;
use serde::{Deserialize, Serialize};

/// Maximum number of decimated trajectory points retained in a classified [`GestureKind::Swipe`]
/// path (`<= 24` keeps saved bundles and wire payloads compact regardless of sampling rate).
pub const MAX_PATH_POINTS: usize = 24;

/// Fallback touch slop (in pixels / raw touch-panel units) used when the display's physical
/// width/height are unknown at classification time.
pub const FALLBACK_TOUCH_SLOP: f64 = 24.0;

/// Minimum touch slop floor (in pixels), even on very small or unknown displays.
pub const MIN_TOUCH_SLOP: f64 = 20.0;

/// Fraction of `min(display_width, display_height)` used to derive a resolution-aware touch slop.
pub const TOUCH_SLOP_DISPLAY_FRACTION: f64 = 0.025;

/// High-level classification of one fully-captured touch stroke.
///
/// `#[serde(default)]`-friendly: [`Default`] resolves to [`GestureKind::Tap`] so every legacy
/// saved bundle (and every legacy schema 3/4 import) that predates this field deserializes
/// cleanly as a `Tap`, which matches that legacy data's single-point-sample shape exactly.
#[non_exhaustive]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GestureKind {
    /// A short touch with negligible travel distance; recorded as a single point.
    #[default]
    Tap,
    /// A touch that traveled at least [`touch_slop`] from its `DOWN` point; recorded with an
    /// end point and a decimated trajectory [`TouchPoint`] path.
    Swipe,
}

/// One sample along a classified [`GestureKind::Swipe`] trajectory.
///
/// `t_offset_ns` is nanoseconds elapsed since the stroke's `DOWN` sample (always `>= 0`), kept
/// relative so the path travels cleanly with the tap's existing device-boottime alignment without
/// needing a second independent time-alignment computation.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct TouchPoint {
    /// X coordinate (same unit/space as the owning tap's `x`/`y`, typically display pixels).
    pub x: f64,
    /// Y coordinate (same unit/space as the owning tap's `x`/`y`).
    pub y: f64,
    /// Nanoseconds elapsed since the stroke's `DOWN` sample.
    pub t_offset_ns: i64,
}

/// Result of classifying one complete `DOWN -> MOVE* -> UP` touch stroke.
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifiedStroke {
    /// `Tap` or `Swipe`.
    pub kind: GestureKind,
    /// Final sample's X coordinate.
    pub end_x: f64,
    /// Final sample's Y coordinate.
    pub end_y: f64,
    /// Final sample's `t_offset_ns` (nanoseconds since `DOWN`; i.e. the stroke's total duration).
    pub end_t_offset_ns: i64,
    /// Decimated trajectory (at most [`MAX_PATH_POINTS`] points), empty for `Tap`.
    pub path: Vec<TouchPoint>,
}

/// Maps physical display pixels (or normalized legacy coordinates) into video pixels.
/// Without display geometry only normalized coordinates are accepted.
#[must_use]
pub fn map_touch_to_frame(
    x: f64,
    y: f64,
    display_w: Option<u32>,
    display_h: Option<u32>,
    frame_w: u32,
    frame_h: u32,
) -> Option<(f64, f64)> {
    if frame_w == 0 || frame_h == 0 {
        return None;
    }
    let (dw, dh) = match (display_w, display_h) {
        (Some(w), Some(h)) if w > 0 && h > 0 => (f64::from(w), f64::from(h)),
        (None, None) => (1.0, 1.0),
        _ => return None,
    };
    if !(0.0..=dw).contains(&x) || !(0.0..=dh).contains(&y) {
        return None;
    }
    Some((
        (x / dw * f64::from(frame_w)).min(f64::from(frame_w - 1)),
        (y / dh * f64::from(frame_h)).min(f64::from(frame_h - 1)),
    ))
}

/// Resolution-aware touch slop threshold in the same unit as [`TouchPoint::x`]/`y`
/// (`max(MIN_TOUCH_SLOP, TOUCH_SLOP_DISPLAY_FRACTION * min(display_width, display_height))`
/// when both display dimensions are known and positive; otherwise [`FALLBACK_TOUCH_SLOP`]).
#[must_use]
pub fn touch_slop(display_width: Option<f64>, display_height: Option<f64>) -> f64 {
    match (display_width, display_height) {
        (Some(w), Some(h)) if w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0 => {
            (TOUCH_SLOP_DISPLAY_FRACTION * w.min(h)).max(MIN_TOUCH_SLOP)
        }
        _ => FALLBACK_TOUCH_SLOP,
    }
}

/// Classifies one complete touch stroke's ordered samples (first = `DOWN`, last = `UP`/`CANCEL`)
/// against [`slop`](touch_slop). `samples` MUST be non-empty; a single-sample stroke (no `MOVE`
/// at all) is always a [`GestureKind::Tap`].
///
/// Distance uses both the direct `DOWN -> UP` displacement AND the maximum excursion from `DOWN`
/// across every sample, so a swipe-and-return gesture (large excursion, small net displacement)
/// is still correctly classified as a [`GestureKind::Swipe`].
///
/// An empty stroke returns a tap at the origin.
#[must_use]
pub fn classify_stroke(samples: &[TouchPoint], slop: f64) -> ClassifiedStroke {
    let origin = TouchPoint {
        x: 0.0,
        y: 0.0,
        t_offset_ns: 0,
    };
    let start = samples.first().unwrap_or(&origin);
    let end = samples.last().unwrap_or(start);

    let net_dist = hypot(end.x - start.x, end.y - start.y);
    let max_excursion = samples
        .iter()
        .map(|p| hypot(p.x - start.x, p.y - start.y))
        .fold(0.0_f64, f64::max);

    let kind = if samples.len() <= 1
        || !slop.is_finite()
        || samples.iter().any(|p| !p.x.is_finite() || !p.y.is_finite())
        || (net_dist < slop && max_excursion < slop)
    {
        GestureKind::Tap
    } else {
        GestureKind::Swipe
    };

    let path = match kind {
        GestureKind::Tap => Vec::new(),
        GestureKind::Swipe => decimate(samples, MAX_PATH_POINTS),
    };

    ClassifiedStroke {
        kind,
        end_x: end.x,
        end_y: end.y,
        end_t_offset_ns: end.t_offset_ns,
        path,
    }
}

fn hypot(dx: f64, dy: f64) -> f64 {
    dx.hypot(dy)
}

/// Decimates `samples` down to at most `cap` points using an even stride, always keeping the
/// first and last sample so the trajectory's exact `DOWN`/`UP` endpoints are preserved.
///
/// The verified kernel `stride::decimate_indices` chooses the kept indices
/// (`docs/pdd/INTENT-008-touch-decimation.md`): strictly increasing, in range, and exactly
/// `cap` of them when there are more samples than a cap of at least two.
pub(crate) fn decimate(samples: &[TouchPoint], cap: usize) -> Vec<TouchPoint> {
    stride::decimate_indices(samples.len(), cap)
        .into_iter()
        .map(|index| samples[index])
        .collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn physical_and_legacy_coordinates_are_unambiguous() {
        let map = |x| super::map_touch_to_frame(x, x, Some(100), Some(200), 50, 100);
        assert_eq!(map(1.0), Some((0.5, 0.5)));
        assert!(map(1.001) > map(1.0));
        assert_eq!(
            super::map_touch_to_frame(1.0, 1.0, None, None, 50, 100),
            Some((49.0, 99.0))
        );
        assert_eq!(
            super::map_touch_to_frame(2.0, 1.0, None, None, 50, 100),
            None
        );
    }
    use super::{
        ClassifiedStroke, GestureKind, MAX_PATH_POINTS, TouchPoint, classify_stroke, touch_slop,
    };

    fn pt(x: f64, y: f64, t_offset_ns: i64) -> TouchPoint {
        TouchPoint { x, y, t_offset_ns }
    }

    #[test]
    fn gesture_kind_default_is_tap_for_backward_compatible_deserialize() {
        assert_eq!(GestureKind::default(), GestureKind::Tap);
    }

    #[test]
    fn touch_slop_scales_with_display_resolution_but_floors_at_min() {
        // 2.5% of min(1080, 2400) = 27.0, above the 20.0 floor.
        assert!((touch_slop(Some(1080.0), Some(2400.0)) - 27.0).abs() < 1e-9);
        // Tiny display: 2.5% of 100 = 2.5, floored to MIN_TOUCH_SLOP (20.0).
        assert!((touch_slop(Some(100.0), Some(100.0)) - 20.0).abs() < 1e-9);
    }

    #[test]
    fn touch_slop_falls_back_when_display_dims_unknown_or_invalid() {
        assert!((touch_slop(None, None) - 24.0).abs() < 1e-9);
        assert!((touch_slop(Some(1080.0), None) - 24.0).abs() < 1e-9);
        assert!((touch_slop(Some(0.0), Some(2400.0)) - 24.0).abs() < 1e-9);
        assert!((touch_slop(Some(-5.0), Some(2400.0)) - 24.0).abs() < 1e-9);
    }

    #[test]
    fn single_sample_stroke_is_always_a_tap() {
        let samples = [pt(100.0, 200.0, 0)];
        let result = classify_stroke(&samples, 24.0);
        assert_eq!(result.kind, GestureKind::Tap);
        assert_eq!(result.path, Vec::new());
        assert_eq!(result.end_t_offset_ns, 0);
    }

    #[test]
    fn small_jitter_within_slop_classifies_as_tap() {
        let samples = [
            pt(100.0, 200.0, 0),
            pt(105.0, 203.0, 20_000_000),
            pt(102.0, 198.0, 45_000_000),
        ];
        let result = classify_stroke(&samples, 24.0);
        assert_eq!(result.kind, GestureKind::Tap);
        assert_eq!(result.path, Vec::new(), "Tap must carry zero path points");
    }

    #[test]
    fn long_drag_classifies_as_swipe_with_endpoint_and_path() {
        let samples = [
            pt(50.0, 50.0, 0),
            pt(150.0, 50.0, 30_000_000),
            pt(300.0, 50.0, 60_000_000),
            pt(500.0, 50.0, 90_000_000),
        ];
        let result: ClassifiedStroke = classify_stroke(&samples, 24.0);
        assert_eq!(result.kind, GestureKind::Swipe);
        assert!((result.end_x - 500.0).abs() < 1e-9);
        assert!((result.end_y - 50.0).abs() < 1e-9);
        assert_eq!(result.end_t_offset_ns, 90_000_000);
        assert_eq!(result.path.len(), 4);
        assert_eq!(result.path.first().copied(), Some(samples[0]));
        assert_eq!(result.path.last().copied(), Some(samples[3]));
    }

    #[test]
    fn swipe_and_return_with_small_net_displacement_is_still_a_swipe() {
        // Finger travels far away and comes back close to the start: net displacement is small,
        // but the maximum excursion must still trigger Swipe classification.
        let samples = [
            pt(100.0, 100.0, 0),
            pt(100.0, 500.0, 40_000_000),
            pt(105.0, 103.0, 80_000_000),
        ];
        let result = classify_stroke(&samples, 24.0);
        assert_eq!(result.kind, GestureKind::Swipe);
    }

    #[test]
    fn path_is_decimated_to_the_cap_and_always_keeps_both_endpoints() {
        let samples: Vec<TouchPoint> = (0..200)
            .map(|i| pt(f64::from(i), 0.0, i64::from(i) * 1_000_000))
            .collect();
        let result = classify_stroke(&samples, 24.0);
        assert_eq!(result.kind, GestureKind::Swipe);
        assert!(result.path.len() <= MAX_PATH_POINTS);
        assert_eq!(result.path.first(), samples.first());
        assert_eq!(result.path.last(), samples.last());
    }

    #[test]
    fn path_under_cap_is_returned_untouched() {
        let samples = [pt(0.0, 0.0, 0), pt(50.0, 0.0, 10_000_000)];
        let result = classify_stroke(&samples, 10.0);
        assert_eq!(result.kind, GestureKind::Swipe);
        assert_eq!(result.path.len(), 2);
    }

    /// Complements Kani K7 (finite samples only): non-finite coordinates never panic and
    /// always classify as a tap, for single-sample and multi-sample strokes alike.
    #[test]
    fn non_finite_samples_classify_as_taps_without_panicking() {
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let single = classify_stroke(&[pt(bad, bad, 7)], 10.0);
            assert_eq!(single.kind, GestureKind::Tap);
            assert_eq!(single.path, Vec::new());
            assert_eq!(single.end_t_offset_ns, 7);
            let multi = classify_stroke(&[pt(0.0, 0.0, 0), pt(500.0, bad, 9)], 10.0);
            assert_eq!(multi.kind, GestureKind::Tap, "non-finite sample => tap");
            assert_eq!(multi.path, Vec::new());
        }
    }

    /// No failure-persistence file (Miri isolation forbids `getcwd`); fewer cases under Miri.
    fn miri_safe_proptest_config() -> proptest::test_runner::Config {
        let mut cfg = proptest::test_runner::Config {
            failure_persistence: None,
            ..proptest::test_runner::Config::default()
        };
        if cfg!(miri) {
            cfg.cases = 8;
        }
        cfg
    }

    proptest::proptest! {
        #![proptest_config(miri_safe_proptest_config())]

        /// TCB-29 (K6): the mapping never reorders two touches on either axis and stays inside
        /// the frame, for arbitrary display and frame sizes. The Kani K6 harnesses cover every
        /// `f64` on power-of-two displays and every integer pixel on the others; this samples
        /// fractional coordinates on the displays in between.
        #[test]
        fn map_touch_to_frame_is_monotone(
            display_w in 1u32..=16_384,
            display_h in 1u32..=16_384,
            frame_w in 1u32..=16_384,
            frame_h in 1u32..=16_384,
            x_fractions in (0.0f64..=1.0, 0.0f64..=1.0),
            y_fractions in (0.0f64..=1.0, 0.0f64..=1.0),
        ) {
            let (dw, dh) = (f64::from(display_w), f64::from(display_h));
            let (x1, x2) = (x_fractions.0.min(x_fractions.1) * dw, x_fractions.0.max(x_fractions.1) * dw);
            let (y1, y2) = (y_fractions.0.min(y_fractions.1) * dh, y_fractions.0.max(y_fractions.1) * dh);
            let map = |x, y| super::map_touch_to_frame(x, y, Some(display_w), Some(display_h), frame_w, frame_h);
            let (Some((fx1, fy1)), Some((fx2, fy_at_y1)), Some((fx_at_x1, fy2))) =
                (map(x1, y1), map(x2, y1), map(x1, y2))
            else {
                return Err(proptest::test_runner::TestCaseError::fail("in-range touches must map"));
            };
            proptest::prop_assert_eq!(fy_at_y1.to_bits(), fy1.to_bits(), "moving on X preserves Y");
            proptest::prop_assert_eq!(fx_at_x1.to_bits(), fx1.to_bits(), "moving on Y preserves X");
            proptest::prop_assert!(fx1 <= fx2, "x order: {x1} -> {fx1}, {x2} -> {fx2}");
            proptest::prop_assert!(fy1 <= fy2, "y order: {y1} -> {fy1}, {y2} -> {fy2}");
            proptest::prop_assert!(0.0 <= fx1 && fx2 <= f64::from(frame_w - 1), "x inside the frame");
            proptest::prop_assert!(0.0 <= fy1 && fy2 <= f64::from(frame_h - 1), "y inside the frame");
        }
    }
}

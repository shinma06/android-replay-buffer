//! K24 verifies production anchor selection and closed window arithmetic.
use crate::save_window::{
    SaveWindowAnchorError::CaptureNotRunning,
    SaveWindowAnchorKind::{LiveNow, RetainedBufferEnd},
    resolve_save_window_anchor, save_window_bounds,
};

#[kani::proof]
fn k24_live_anchor_and_monotonicity() {
    let now: Option<i64> = kani::any();
    let observed: Option<i64> = kani::any();
    let retained: Option<i64> = kani::any();
    let resolved = resolve_save_window_anchor(true, now, observed, retained);
    if now.is_some() || observed.is_some() || retained.is_some() {
        let anchor = resolved.unwrap();
        assert_eq!(anchor.kind, LiveNow);
        let end = anchor.anchor_pc_cont_ns;
        assert!(now.is_none_or(|t| end >= t));
        assert!(observed.is_none_or(|t| end >= t));
        if now.is_none() && observed.is_none() {
            assert_eq!(Some(end), retained);
        } else {
            assert!(Some(end) == now || Some(end) == observed);
        }
        assert!(anchor.retained_buffer_age_ns.is_none());
        if let Some(first) = now {
            let later = first.max(kani::any());
            let next = resolve_save_window_anchor(true, Some(later), observed, retained).unwrap();
            assert!(next.anchor_pc_cont_ns >= anchor.anchor_pc_cont_ns);
            kani::cover!(next.anchor_pc_cont_ns > anchor.anchor_pc_cont_ns);
        }
        kani::cover!(now.is_none() && observed.is_none());
    } else {
        assert_eq!(resolved, Err(CaptureNotRunning));
        kani::cover!(resolved.is_err());
    }
}

#[kani::proof]
fn k24_stopped_anchor_and_window() {
    let now: Option<i64> = kani::any();
    let retained: Option<i64> = kani::any();
    let resolved = resolve_save_window_anchor(false, now, kani::any(), retained);
    if let Some(newest) = retained {
        let anchor = resolved.unwrap();
        let end = anchor.anchor_pc_cont_ns;
        assert_eq!(anchor.kind, RetainedBufferEnd);
        assert_eq!(end, newest.min(now.unwrap_or(newest)));
        let age = now.map(|t| (i128::from(t) - i128::from(end)).min(i128::from(i64::MAX)));
        assert_eq!(anchor.retained_buffer_age_ns.map(i128::from), age);
        let duration: u64 = kani::any();
        let (w0, w1) = save_window_bounds(end, duration);
        assert_eq!(w1, end);
        assert_eq!(
            i128::from(w0),
            (i128::from(end) - i128::from(duration)).max(i128::from(i64::MIN))
        );
        assert!(w0 <= w1);
        if now.is_none_or(|t| newest <= t) {
            assert!(w0 <= newest && newest <= w1);
        }
        kani::cover!(now.is_some_and(|t| t < newest));
        kani::cover!(now.is_none() && w0 < newest);
        kani::cover!(age == Some(i128::from(i64::MAX)));
    } else {
        assert_eq!(resolved, Err(CaptureNotRunning));
        kani::cover!(resolved.is_err());
    }
}

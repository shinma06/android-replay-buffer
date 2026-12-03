//! Resolve wire bounds once on the exact media timeline used by the trimmer.
//!
//! The closed device-time window of a real-time trim is derived by the Verus-verified kernel
//! `arb_verified::select::realtime_closed_window` (T1/T2 of
//! `docs/pdd/INTENT-002-time-selection-and-window-identity.md`).
use crate::error::DaemonError;
use arb_core::bundle::FrameRecord;
use arb_core::selection::WindowSpec;
use arb_media::mp4::Mp4VideoTrack;
use arb_verified::select::{ClosedWindowError, realtime_closed_window};

#[derive(Clone, Copy, Debug)]
pub(super) struct TrimRange {
    pub first: u64,
    pub last: u64,
    pub start: u64,
    pub end: u64,
    pub reaches_end: bool,
    pub realtime: bool,
    /// An explicit frame cut uses acquisition instants for evidence selection.
    pub(super) explicit_frames: bool,
    pub head_offset: i64,
    /// Media-timeline start of the first selected frame.
    pts_first: u64,
    /// Media-timeline start of the last selected frame.
    pts_last: u64,
}

fn closed_window_error(error: ClosedWindowError) -> DaemonError {
    DaemonError::InvalidParams(
        match error {
            ClosedWindowError::EmptyRange => "選択区間が動画の範囲外です",
            ClosedWindowError::Overflow => "選択区間の時刻が表現できる範囲を超えています",
        }
        .into(),
    )
}

pub(super) fn time_pair(
    start: Option<u64>,
    end: Option<u64>,
) -> Result<Option<(u64, u64)>, DaemonError> {
    match (start, end) {
        (None, None) => Ok(None),
        (Some(a), Some(b)) if a < b => Ok(Some((a, b))),
        _ => Err(DaemonError::InvalidParams(
            "開始・終了時刻には開始 < 終了を満たすペアを指定してください".into(),
        )),
    }
}

impl TrimRange {
    pub(super) fn resolve(
        track: &Mp4VideoTrack,
        frames: (Option<u64>, Option<u64>),
        times: Option<(u64, u64)>,
    ) -> Result<Self, DaemonError> {
        let (pts, duration) = arb_media::trim::trim_timeline(track)?;
        let invalid = || DaemonError::InvalidParams("選択区間が動画の範囲外です".into());
        if pts.last().is_none_or(|&last| last >= duration) {
            return Err(invalid());
        }
        let (first, last, start, end) = if let Some((start, end)) = times {
            let plan = arb_media::timeline::plan_time_range_trim(&pts, duration, start, end)
                .map_err(|e| DaemonError::InvalidParams(e.into()))?;
            (plan.in_frame_index, plan.out_frame_index, start, end)
        } else {
            let (first, last) = match frames {
                (None, None) => (0, pts.len() - 1),
                (Some(a), Some(b)) if a <= b && b < track.frame_count() => (
                    usize::try_from(a).map_err(|_| invalid())?,
                    usize::try_from(b).map_err(|_| invalid())?,
                ),
                _ => return Err(invalid()),
            };
            (
                first,
                last,
                pts[first],
                pts.get(last + 1).copied().unwrap_or(duration),
            )
        };
        // Offsets of the selection from its first and last frames: the closed-window arithmetic
        // of the kernel with both frame times at zero. A negative offset means the selection does
        // not lie on those frames.
        let (head_offset, tail_offset) =
            realtime_closed_window(0, 0, pts[first], pts[last], start, end)
                .map_err(|_| invalid())?;
        if head_offset < 0 || tail_offset < 0 {
            return Err(invalid());
        }
        Ok(Self {
            first: u64::try_from(first).map_err(|_| invalid())?,
            last: u64::try_from(last).map_err(|_| invalid())?,
            start,
            end,
            reaches_end: end == duration,
            realtime: times.is_some(),
            explicit_frames: times.is_none() && frames.0.is_some(),
            head_offset,
            pts_first: pts[first],
            pts_last: pts[last],
        })
    }

    /// Old Studio clients send display-frame hints alongside the authoritative time range.
    pub(super) fn frame_warning(
        self,
        first: Option<u64>,
        last: Option<u64>,
    ) -> Option<crate::protocol::WarningDetail> {
        if !self.realtime
            || !(first.is_some_and(|i| i != self.first) || last.is_some_and(|i| i != self.last))
        {
            return None;
        }
        Some(crate::protocol::WarningDetail {
            code: "trim_frame_range_ignored".into(),
            message: "指定したフレーム範囲と時刻範囲が一致しないため、時刻範囲で書き出しました。"
                .into(),
            details: Some(serde_json::Map::from_iter([
                ("in_frame_index".into(), first.into()),
                ("out_frame_index".into(), last.into()),
                ("in_time_ns".into(), self.start.into()),
                ("out_time_ns".into(), self.end.into()),
                ("resolved_in_frame_index".into(), self.first.into()),
                ("resolved_out_frame_index".into(), self.last.into()),
            ])),
        })
    }

    pub(super) fn window(self, frames: &[FrameRecord]) -> Result<WindowSpec, DaemonError> {
        let window = WindowSpec::from_frame_indices(frames, self.first, self.last)?;
        if self.explicit_frames {
            return Ok(window);
        }
        // SelectionPolicy uses closed integer intervals: OUT - 1 is the last selected ns. The
        // kernel derives both endpoints on each clock axis and reports an endpoint outside `i64`
        // as an error; it is never clamped.
        let closed = |first_frame_ns: i64, last_frame_ns: i64| {
            realtime_closed_window(
                first_frame_ns,
                last_frame_ns,
                self.pts_first,
                self.pts_last,
                self.start,
                self.end,
            )
            .map_err(closed_window_error)
        };
        let (start_boottime_ns, end_boottime_ns) =
            closed(window.start_boottime_ns(), window.end_boottime_ns())?;
        let (ingest_start_cont_ns, ingest_end_cont_ns) =
            closed(window.ingest_start_cont_ns(), window.ingest_end_cont_ns())?;
        Ok(WindowSpec::RealElapsed {
            boot_id: window.boot_id().to_owned(),
            start_boottime_ns,
            end_boottime_ns,
            ingest_start_cont_ns,
            ingest_end_cont_ns,
        })
    }

    /// Exact cut boundaries for a second encoding pass, before MP4 tick rounding.
    pub(super) fn sample_boundaries(self, track: &Mp4VideoTrack) -> Result<Vec<u64>, DaemonError> {
        let (pts, _) = arb_media::trim::trim_timeline(track)?;
        let mut boundaries = vec![0];
        boundaries.extend(
            pts.into_iter()
                .take_while(|&t| t < self.end)
                .skip_while(|&t| t <= self.start)
                .map(|t| t - self.start),
        );
        boundaries.push(self.end - self.start);
        Ok(boundaries)
    }

    pub(super) fn trim_video(
        self,
        source: &std::path::Path,
        output: &std::path::Path,
        backend: &dyn arb_media::codec::VideoCodecBackend,
    ) -> Result<arb_media::trim::TrimReport, DaemonError> {
        Ok(if self.realtime {
            arb_media::trim::trim_video_time_range(source, output, self.start, self.end, backend)?
        } else {
            arb_media::trim::trim_video(source, output, self.first, self.last, backend)?
        })
    }
}

pub(super) fn shift_alignment(
    alignment: &arb_core::time::TimeAlignment,
    offset: i64,
) -> arb_core::time::TimeAlignment {
    use arb_core::time::TimeAlignment;
    let mut shifted = alignment.clone();
    match &mut shifted {
        TimeAlignment::Anchored { boottime_ns, .. } => {
            *boottime_ns = boottime_ns.saturating_add(offset);
        }
        TimeAlignment::Bounded {
            min_boottime_ns,
            max_boottime_ns,
            ..
        } => {
            *min_boottime_ns = min_boottime_ns.saturating_add(offset);
            *max_boottime_ns = max_boottime_ns.saturating_add(offset);
        }
        _ => {}
    }
    shifted
}

/// Clip known same-epoch gestures before the normal uncertainty/quarantine policy runs.
pub(super) fn clip_tap(tap: &mut arb_core::bundle::TapRecord, window: &WindowSpec) -> bool {
    use arb_core::time::TimeAlignment;
    let start = match &tap.alignment {
        TimeAlignment::Anchored {
            boot_id,
            boottime_ns,
            ..
        } if boot_id == window.boot_id() => *boottime_ns,
        _ => return true,
    };
    let duration = tap.end_t_offset_ns.unwrap_or(0).max(0);
    let first = window.start_boottime_ns().saturating_sub(start).max(0);
    let last = window
        .end_boottime_ns()
        .saturating_add(1)
        .saturating_sub(start)
        .min(duration);
    if start > window.end_boottime_ns()
        || (duration > 0 && start.saturating_add(duration) <= window.start_boottime_ns())
        || (duration == 0 && start < window.start_boottime_ns())
    {
        return false;
    }
    if first == 0 && last == duration {
        return true;
    }
    if tap.gesture_kind == arb_core::gesture::GestureKind::Swipe
        && let (Some(x), Some(y), Some(end_x), Some(end_y)) = (tap.x, tap.y, tap.end_x, tap.end_y)
    {
        use arb_core::gesture::TouchPoint;
        let mut points = vec![TouchPoint {
            x,
            y,
            t_offset_ns: 0,
        }];
        points.extend(
            tap.path
                .iter()
                .copied()
                .filter(|p| p.t_offset_ns > 0 && p.t_offset_ns < duration),
        );
        points.push(TouchPoint {
            x: end_x,
            y: end_y,
            t_offset_ns: duration,
        });
        points.sort_by_key(|p| p.t_offset_ns);
        let left = sample_path(&points, first);
        let right = sample_path(&points, last);
        tap.x = Some(left.x);
        tap.y = Some(left.y);
        tap.end_x = Some(right.x);
        tap.end_y = Some(right.y);
        tap.path = std::iter::once(left)
            .chain(
                points
                    .iter()
                    .copied()
                    .filter(|p| p.t_offset_ns > first && p.t_offset_ns < last),
            )
            .chain(std::iter::once(right))
            .map(|mut p| {
                p.t_offset_ns -= first;
                p
            })
            .collect();
    }
    tap.alignment = shift_alignment(&tap.alignment, first);
    tap.event_mono_ns = tap.event_mono_ns.map(|v| v.saturating_add(first));
    tap.end_t_offset_ns = Some(last - first);
    true
}

#[expect(
    clippy::as_conversions,
    clippy::cast_precision_loss,
    reason = "interpolating display coordinates between adjacent gesture samples"
)]
fn sample_path(
    points: &[arb_core::gesture::TouchPoint],
    time: i64,
) -> arb_core::gesture::TouchPoint {
    let i = points
        .partition_point(|p| p.t_offset_ns < time)
        .min(points.len() - 1);
    let a = points[i.saturating_sub(1)];
    let b = points[i];
    let f = (time - a.t_offset_ns) as f64 / (b.t_offset_ns - a.t_offset_ns).max(1) as f64;
    arb_core::gesture::TouchPoint {
        x: a.x + (b.x - a.x) * f,
        y: a.y + (b.y - a.y) * f,
        t_offset_ns: time,
    }
}

#[cfg(test)]
mod tests {
    use super::TrimRange;
    use crate::error::DaemonError;
    use arb_core::bundle::FrameRecord;
    use arb_core::selection::WindowSpec;
    use arb_core::time::{TimeAlignment, TimestampSemantics};

    fn frame(frame_index: u64, boottime_ns: i64, pc_ingest_cont_ns: i64) -> FrameRecord {
        FrameRecord {
            frame_index,
            boot_id: "boot-1".into(),
            pts_device_mono_ns: boottime_ns,
            pc_ingest_cont_ns,
            alignment: TimeAlignment::Anchored {
                boot_id: "boot-1".into(),
                boottime_ns,
                half_width_ns: 0,
                semantics: TimestampSemantics::VideoEncoderInputEstimate,
            },
            is_keyframe: frame_index == 0,
            gop_id: 0,
            mp4_sample_offset: 0,
            mp4_sample_size: 1,
        }
    }

    /// Real-time selection `[5, 15)` whose first and last frames start at media time 0 and 10.
    fn realtime_range() -> TrimRange {
        TrimRange {
            first: 0,
            last: 1,
            start: 5,
            end: 15,
            reaches_end: false,
            realtime: true,
            explicit_frames: false,
            head_offset: 5,
            pts_first: 0,
            pts_last: 10,
        }
    }

    fn bounds(window: &WindowSpec) -> [i64; 4] {
        [
            window.start_boottime_ns(),
            window.end_boottime_ns(),
            window.ingest_start_cont_ns(),
            window.ingest_end_cont_ns(),
        ]
    }

    #[test]
    fn realtime_window_is_closed_and_ends_one_nanosecond_before_out() {
        let window = realtime_range()
            .window(&[frame(0, 100, 1_000), frame(1, 110, 1_010)])
            .expect("the window fits i64");
        assert!(
            matches!(window, WindowSpec::RealElapsed { .. }),
            "a real-time trim selects by time"
        );
        assert_eq!(
            bounds(&window),
            [105, 114, 1_005, 1_014],
            "[IN, OUT) = [5, 15) is the closed window [first + 5, last + 4] on both axes"
        );
    }

    #[test]
    fn realtime_window_overflow_is_an_error_not_a_clamped_endpoint() {
        // OUT - 1 lies 4 ns after the last frame, so `i64::MAX - 4` is the last frame time that
        // still has a window.
        let at_limit = realtime_range()
            .window(&[frame(0, 100, 1_000), frame(1, i64::MAX - 4, 1_010)])
            .expect("an endpoint exactly at i64::MAX is representable");
        assert_eq!(
            at_limit.end_boottime_ns(),
            i64::MAX,
            "the endpoint is exact at the limit"
        );

        for (axis, first, last) in [
            (
                "device start",
                frame(0, i64::MAX - 4, 1_000),
                frame(1, 110, 1_010),
            ),
            (
                "device end",
                frame(0, 100, 1_000),
                frame(1, i64::MAX - 3, 1_010),
            ),
            (
                "ingest start",
                frame(0, 100, i64::MAX - 4),
                frame(1, 110, 1_010),
            ),
            (
                "ingest end",
                frame(0, 100, 1_000),
                frame(1, 110, i64::MAX - 3),
            ),
        ] {
            let error = realtime_range().window(&[first, last]).expect_err(axis);
            assert!(
                matches!(error, DaemonError::InvalidParams(_)),
                "{axis}: {error}"
            );
            assert_eq!(error.rpc_code(), -32_602, "{axis} overflow RPC code");
        }
    }
}

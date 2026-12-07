//! Kernel #1: three-valued time selection, the save/trim partition, the save window, the
//! boundary drain and the real-time trim closed window.
//!
//! Intent: INTENT-002. The invariant IDs in the comments (C1-C7, P1-P7, W1-W3, T1-T2) name the
//! `ensures` clauses below and the mutants in `docs/pdd/mutants/select.json`.
//!
//! Every proof holds for all `i64` / `u64` / `usize` inputs and for record sequences of any
//! length. Callers keep strings, clocks and serde: they reduce each record to a [`RecMeta`]
//! (`boot_id` equality becomes `same_boot`), call one function here and map the result back.
#[cfg(not(verus_keep_ghost))]
use vstd::prelude::verus;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

verus! {

// ==========================================================================================
// Values
// ==========================================================================================
/// Time alignment of one record, with its `boot_id` reduced to "is it the window's boot".
#[expect(
    clippy::exhaustive_enums,
    reason = "closed verified set: a new variant must break every caller's match"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlignMeta {
    /// Point estimate `boottime_ns ± half_width_ns`.
    Anchored {
        /// The record's boot epoch is the window's boot epoch.
        same_boot: bool,
        /// Centre on the device boot clock, in nanoseconds.
        boottime_ns: i64,
        /// Half-width of the uncertainty interval, in nanoseconds.
        half_width_ns: u64,
    },
    /// Interval between two bounds on the device boot clock, stored in either order.
    Bounded {
        /// The record's boot epoch is the window's boot epoch.
        same_boot: bool,
        /// One bound, in nanoseconds.
        lo_ns: i64,
        /// The other bound, in nanoseconds.
        hi_ns: i64,
    },
    /// No device time is known.
    Unanchored,
}

/// How a window selects video frames.
#[expect(
    clippy::exhaustive_enums,
    reason = "closed verified set: a new variant must break every caller's match"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WinKind {
    /// Save window or real-time trim: every stream is selected by time.
    RealElapsed,
    /// Frame trim: a record with a frame index is selected by `in_idx <= index <= out_idx`.
    FrameRange {
        /// First selected frame index.
        in_idx: u64,
        /// Last selected frame index.
        out_idx: u64,
    },
}

/// Selection window: the closed time interval between `start_ns` and `end_ns` (either order).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WinMeta {
    /// Selection rule for records that carry a frame index.
    pub kind: WinKind,
    /// One time bound on the device boot clock, in nanoseconds.
    pub start_ns: i64,
    /// The other time bound on the device boot clock, in nanoseconds.
    pub end_ns: i64,
    /// One bound of the host ingest interval, in nanoseconds.
    pub ingest_start_ns: i64,
    /// The other bound of the host ingest interval, in nanoseconds.
    pub ingest_end_ns: i64,
}

/// What the kernel needs to know about one record.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecMeta {
    /// Time alignment relative to the window's boot epoch.
    pub align: AlignMeta,
    /// Host ingest time, in nanoseconds.
    pub ingest_ns: i64,
    /// Size charged against the quarantine byte cap.
    pub bytes: usize,
    /// Frame index when the record is a video frame.
    pub frame_index: Option<u64>,
}

/// Three-valued membership of a record in a window.
#[expect(
    clippy::exhaustive_enums,
    reason = "closed verified set: a new variant must break every caller's match"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mem {
    /// Confirmed inside the window.
    InRange,
    /// Confirmed outside the window.
    OutOfRange,
    /// Same boot, but the record's interval only partly overlaps the window.
    UncertainPartial,
    /// Other boot or no device time: placed by host ingest proximity only.
    UncertainProximity,
}

/// Where a `main` record goes before the quarantine caps apply.
#[expect(
    clippy::exhaustive_enums,
    reason = "closed verified set: a new variant must break every caller's match"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// Confirmed inside: main timeline.
    Main,
    /// Confirmed outside, or uncertain and outside the ingest proximity.
    Excluded,
    /// Uncertain and inside the ingest proximity: competes for the quarantine caps.
    Candidate,
}

/// Final destination of one input record.
#[expect(
    clippy::exhaustive_enums,
    reason = "closed verified set: a new variant must break every caller's match"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decision {
    /// Main timeline.
    Main,
    /// Quarantine sidecar, within both caps.
    Quarantine,
    /// Not written: confirmed outside, or uncertain and outside the ingest proximity.
    Excluded,
    /// Not written: a quarantine candidate that did not fit the caps.
    Truncated,
}

/// Quarantine policy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Policy {
    /// Ingest proximity margin around the window's ingest interval, in nanoseconds.
    pub margin_ns: u64,
    /// Cap on the number of quarantined records.
    pub max_records: usize,
    /// Cap on the total bytes of quarantined records.
    pub max_bytes: usize,
}

/// Counters of one [`partition`] call.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tally {
    /// Records decided [`Decision::Main`].
    pub main_kept: usize,
    /// Records decided [`Decision::Quarantine`].
    pub quarantine_kept: usize,
    /// Total `bytes` of the records decided [`Decision::Quarantine`].
    pub quarantine_bytes: usize,
    /// Records decided [`Decision::Truncated`] by this call.
    pub newly_truncated: usize,
    /// `prior_truncated + newly_truncated`, held at `usize::MAX` if that sum does not fit.
    pub truncated: usize,
    /// Records decided [`Decision::Excluded`].
    pub excluded: usize,
}

/// Result of [`partition`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Partition {
    /// One decision per input record: the `prior` records first, then the `main` records.
    pub decisions: Vec<Decision>,
    /// Counters over `decisions`.
    pub tally: Tally,
}

/// Which observation fixed the end of a save window.
#[expect(
    clippy::exhaustive_enums,
    reason = "closed verified set: a new variant must break every caller's match"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AnchorKind {
    /// Capture was active: the latest host or observed time.
    LiveNow,
    /// Capture had stopped: the newest retained evidence, never after the host time.
    RetainedBufferEnd,
}

/// End of a save window chosen by [`resolve_anchor`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Anchor {
    /// Source of the endpoint.
    pub kind: AnchorKind,
    /// End of the closed window, in nanoseconds.
    pub anchor_ns: i64,
    /// Host time elapsed since the retained endpoint, held at `i64::MAX`; `None` when live or
    /// when no host time is known.
    pub retained_age_ns: Option<u64>,
}

/// Outcome of one boundary drain poll.
#[expect(
    clippy::exhaustive_enums,
    reason = "closed verified set: a new variant must break every caller's match"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrainOutcome {
    /// The stream's heartbeat reached the trigger: the tail is complete.
    DrainedComplete,
    /// Still within the timeout.
    Waiting,
    /// The timeout passed before the heartbeat reached the trigger.
    TimedOutTailIncomplete,
}

/// Why a real-time trim range has no closed device-time window.
#[expect(
    clippy::exhaustive_enums,
    reason = "closed verified set: a new variant must break every caller's match"
)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClosedWindowError {
    /// `in_ns >= out_ns`: the half-open range `[in_ns, out_ns)` holds no nanosecond.
    EmptyRange,
    /// An endpoint of the window does not fit `i64`.
    Overflow,
}

// ==========================================================================================
// Closed intervals over mathematical integers
// ==========================================================================================
/// Smaller of two integers.
pub open spec fn spec_min(a: int, b: int) -> int {
    if a <= b {
        a
    } else {
        b
    }
}

/// Larger of two integers.
pub open spec fn spec_max(a: int, b: int) -> int {
    if a >= b {
        a
    } else {
        b
    }
}

/// `p` lies in the closed interval `[lo, hi]`.
pub open spec fn spec_in(p: int, lo: int, hi: int) -> bool {
    lo <= p <= hi
}

/// The closed intervals `[a_lo, a_hi]` and `[b_lo, b_hi]` share at least one point.
pub open spec fn spec_meets(a_lo: int, a_hi: int, b_lo: int, b_hi: int) -> bool {
    exists|p: int| #[trigger] spec_in(p, a_lo, a_hi) && spec_in(p, b_lo, b_hi)
}

/// Every point of `[a_lo, a_hi]` lies in `[b_lo, b_hi]`.
pub open spec fn spec_within(a_lo: int, a_hi: int, b_lo: int, b_hi: int) -> bool {
    forall|p: int| #[trigger] spec_in(p, a_lo, a_hi) ==> spec_in(p, b_lo, b_hi)
}

/// Two non-empty closed intervals meet exactly when neither lies wholly before the other.
pub proof fn lemma_meets_iff(a_lo: int, a_hi: int, b_lo: int, b_hi: int)
    requires
        a_lo <= a_hi,
        b_lo <= b_hi,
    ensures
        spec_meets(a_lo, a_hi, b_lo, b_hi) <==> (a_lo <= b_hi && b_lo <= a_hi),
{
    if a_lo <= b_hi && b_lo <= a_hi {
        let p = spec_max(a_lo, b_lo);
        assert(spec_in(p, a_lo, a_hi) && spec_in(p, b_lo, b_hi));
    }
}

/// A non-empty closed interval lies within another exactly when both of its ends do.
pub proof fn lemma_within_iff(a_lo: int, a_hi: int, b_lo: int, b_hi: int)
    requires
        a_lo <= a_hi,
    ensures
        spec_within(a_lo, a_hi, b_lo, b_hi) <==> (b_lo <= a_lo && a_hi <= b_hi),
{
    if spec_within(a_lo, a_hi, b_lo, b_hi) {
        assert(spec_in(a_lo, a_lo, a_hi));
        assert(spec_in(a_hi, a_lo, a_hi));
    }
}

impl WinMeta {
    /// Earlier time bound: the window is `[lo, hi]` whichever way round its bounds are stored.
    pub open spec fn lo(self) -> int {
        spec_min(self.start_ns as int, self.end_ns as int)
    }

    /// Later time bound.
    pub open spec fn hi(self) -> int {
        spec_max(self.start_ns as int, self.end_ns as int)
    }

    /// Earlier bound of the host ingest interval.
    pub open spec fn ingest_lo(self) -> int {
        spec_min(self.ingest_start_ns as int, self.ingest_end_ns as int)
    }

    /// Later bound of the host ingest interval.
    pub open spec fn ingest_hi(self) -> int {
        spec_max(self.ingest_start_ns as int, self.ingest_end_ns as int)
    }

    /// The same window with its time bounds and its ingest bounds exchanged.
    pub open spec fn swapped(self) -> WinMeta {
        WinMeta {
            kind: self.kind,
            start_ns: self.end_ns,
            end_ns: self.start_ns,
            ingest_start_ns: self.ingest_end_ns,
            ingest_end_ns: self.ingest_start_ns,
        }
    }
}

impl AlignMeta {
    /// `Some(same_boot)` for a record with a device time, `None` for `Unanchored`.
    pub open spec fn boot(self) -> Option<bool> {
        match self {
            AlignMeta::Anchored { same_boot, .. } => Some(same_boot),
            AlignMeta::Bounded { same_boot, .. } => Some(same_boot),
            AlignMeta::Unanchored => None,
        }
    }
}

// ==========================================================================================
// C1-C7: classification of one record
// ==========================================================================================
/// C1-C3: membership of a time alignment in the window's time interval.
///
/// - Same-boot `Anchored`: `InRange` when `[t - h, t + h]` meets the window, else `OutOfRange`.
/// - Same-boot `Bounded`: `InRange` when the interval lies within the window, `OutOfRange` when
///   it does not meet the window, `UncertainPartial` otherwise.
/// - Other boot or `Unanchored`: always `UncertainProximity`.
pub open spec fn spec_classify_alignment(align: AlignMeta, w: WinMeta) -> Mem {
    match align {
        AlignMeta::Anchored { same_boot, boottime_ns, half_width_ns } => {
            if !same_boot {
                Mem::UncertainProximity
            } else if spec_meets(
                boottime_ns - half_width_ns,
                boottime_ns + half_width_ns,
                w.lo(),
                w.hi(),
            ) {
                Mem::InRange
            } else {
                Mem::OutOfRange
            }
        },
        AlignMeta::Bounded { same_boot, lo_ns, hi_ns } => {
            let lo = spec_min(lo_ns as int, hi_ns as int);
            let hi = spec_max(lo_ns as int, hi_ns as int);
            if !same_boot {
                Mem::UncertainProximity
            } else if spec_within(lo, hi, w.lo(), w.hi()) {
                Mem::InRange
            } else if !spec_meets(lo, hi, w.lo(), w.hi()) {
                Mem::OutOfRange
            } else {
                Mem::UncertainPartial
            }
        },
        AlignMeta::Unanchored => Mem::UncertainProximity,
    }
}

/// The comparison form of [`spec_classify_alignment`] (the reference oracle of Kani K1).
pub open spec fn spec_alignment_by_comparison(align: AlignMeta, w: WinMeta) -> Mem {
    match align {
        AlignMeta::Anchored { same_boot, boottime_ns, half_width_ns } => {
            if !same_boot {
                Mem::UncertainProximity
            } else if boottime_ns + half_width_ns < w.lo() || boottime_ns - half_width_ns > w.hi() {
                Mem::OutOfRange
            } else {
                Mem::InRange
            }
        },
        AlignMeta::Bounded { same_boot, lo_ns, hi_ns } => {
            let lo = spec_min(lo_ns as int, hi_ns as int);
            let hi = spec_max(lo_ns as int, hi_ns as int);
            if !same_boot {
                Mem::UncertainProximity
            } else if w.lo() <= lo && hi <= w.hi() {
                Mem::InRange
            } else if hi < w.lo() || lo > w.hi() {
                Mem::OutOfRange
            } else {
                Mem::UncertainPartial
            }
        },
        AlignMeta::Unanchored => Mem::UncertainProximity,
    }
}

/// C1-C4: the point-set definition equals the comparison form for every input, so the four
/// outcomes are mutually exclusive and exhaustive.
pub proof fn lemma_classify_alignment_by_comparison(align: AlignMeta, w: WinMeta)
    ensures
        spec_classify_alignment(align, w) == spec_alignment_by_comparison(align, w),
{
    match align {
        AlignMeta::Anchored { same_boot, boottime_ns, half_width_ns } => {
            lemma_meets_iff(
                boottime_ns - half_width_ns,
                boottime_ns + half_width_ns,
                w.lo(),
                w.hi(),
            );
        },
        AlignMeta::Bounded { same_boot, lo_ns, hi_ns } => {
            let lo = spec_min(lo_ns as int, hi_ns as int);
            let hi = spec_max(lo_ns as int, hi_ns as int);
            lemma_within_iff(lo, hi, w.lo(), w.hi());
            lemma_meets_iff(lo, hi, w.lo(), w.hi());
        },
        AlignMeta::Unanchored => {},
    }
}

/// C1-C3: membership of one record in a window.
///
/// - `RealElapsed` window, same-boot `Anchored`: the centre itself must lie in the window; a
///   record whose uncertainty interval merely reaches into the window is `OutOfRange`.
/// - `FrameRange` window, record with a frame index: same-boot frames are selected by
///   `in_idx <= index <= out_idx` alone; other-boot and `Unanchored` frames are uncertain.
/// - Everything else: [`spec_classify_alignment`].
pub open spec fn spec_classify_record(r: RecMeta, w: WinMeta) -> Mem {
    match w.kind {
        WinKind::RealElapsed => match r.align {
            AlignMeta::Anchored { same_boot, boottime_ns, half_width_ns } => {
                if same_boot && !spec_in(boottime_ns as int, w.lo(), w.hi()) {
                    Mem::OutOfRange
                } else {
                    spec_classify_alignment(r.align, w)
                }
            },
            _ => spec_classify_alignment(r.align, w),
        },
        WinKind::FrameRange { in_idx, out_idx } => match r.frame_index {
            Some(index) => match r.align.boot() {
                Some(true) => {
                    if in_idx <= index <= out_idx {
                        Mem::InRange
                    } else {
                        Mem::OutOfRange
                    }
                },
                _ => Mem::UncertainProximity,
            },
            None => spec_classify_alignment(r.align, w),
        },
    }
}

/// C1/C2: in a `RealElapsed` window a same-boot `Anchored` record is `InRange` exactly when its
/// centre lies in the window, and `OutOfRange` otherwise. It is never uncertain.
pub proof fn lemma_real_elapsed_anchored_is_centre_test(r: RecMeta, w: WinMeta)
    requires
        w.kind == WinKind::RealElapsed,
        r.align matches AlignMeta::Anchored { same_boot, .. } && same_boot,
    ensures
        r.align matches AlignMeta::Anchored { boottime_ns, .. } && spec_classify_record(r, w) == (
        if spec_in(boottime_ns as int, w.lo(), w.hi()) {
            Mem::InRange
        } else {
            Mem::OutOfRange
        }),
{
    lemma_classify_alignment_by_comparison(r.align, w);
}

/// C3: a record of another boot, or without device time, is `UncertainProximity` in every
/// window: it is never confirmed inside and never confirmed outside.
pub proof fn lemma_other_boot_is_always_uncertain(r: RecMeta, w: WinMeta)
    requires
        r.align.boot() != Some(true),
    ensures
        spec_classify_record(r, w) == Mem::UncertainProximity,
        spec_classify_alignment(r.align, w) == Mem::UncertainProximity,
{
}

/// `outer` selects at least what `inner` selects: the same kind, a time interval that contains
/// `inner`'s and, for `FrameRange`, an index range that contains `inner`'s.
pub open spec fn spec_window_contains(outer: WinMeta, inner: WinMeta) -> bool {
    &&& outer.lo() <= inner.lo()
    &&& inner.hi() <= outer.hi()
    &&& match (outer.kind, inner.kind) {
        (WinKind::RealElapsed, WinKind::RealElapsed) => true,
        (
            WinKind::FrameRange { in_idx: outer_in, out_idx: outer_out },
            WinKind::FrameRange { in_idx: inner_in, out_idx: inner_out },
        ) => outer_in <= inner_in && inner_out <= outer_out,
        _ => false,
    }
}

/// C5: widening a window never demotes `InRange`, and narrowing it never promotes
/// `OutOfRange`. This covers the `RealElapsed` centre rule and the `FrameRange` index rule.
pub proof fn lemma_classify_record_monotone(r: RecMeta, inner: WinMeta, outer: WinMeta)
    requires
        spec_window_contains(outer, inner),
    ensures
        spec_classify_record(r, inner) == Mem::InRange ==> spec_classify_record(r, outer)
            == Mem::InRange,
        spec_classify_record(r, outer) == Mem::OutOfRange ==> spec_classify_record(r, inner)
            == Mem::OutOfRange,
{
    lemma_classify_alignment_by_comparison(r.align, inner);
    lemma_classify_alignment_by_comparison(r.align, outer);
}

/// C5 for the time rule alone (the property Kani K1 checks for `classify_alignment`).
pub proof fn lemma_classify_alignment_monotone(align: AlignMeta, inner: WinMeta, outer: WinMeta)
    requires
        outer.lo() <= inner.lo(),
        inner.hi() <= outer.hi(),
    ensures
        spec_classify_alignment(align, inner) == Mem::InRange ==> spec_classify_alignment(
            align,
            outer,
        ) == Mem::InRange,
        spec_classify_alignment(align, outer) == Mem::OutOfRange ==> spec_classify_alignment(
            align,
            inner,
        ) == Mem::OutOfRange,
{
    lemma_classify_alignment_by_comparison(align, inner);
    lemma_classify_alignment_by_comparison(align, outer);
}

/// C6: exchanging the two time bounds of a window, or the two bounds of a `Bounded` record,
/// changes no membership.
pub proof fn lemma_endpoint_swap_invariant(r: RecMeta, w: WinMeta)
    ensures
        spec_classify_record(r, w.swapped()) == spec_classify_record(r, w),
        spec_classify_alignment(r.align, w.swapped()) == spec_classify_alignment(r.align, w),
        r.align matches AlignMeta::Bounded { same_boot, lo_ns, hi_ns } ==> spec_classify_record(
            RecMeta {
                align: AlignMeta::Bounded { same_boot, lo_ns: hi_ns, hi_ns: lo_ns },
                ingest_ns: r.ingest_ns,
                bytes: r.bytes,
                frame_index: r.frame_index,
            },
            w,
        ) == spec_classify_record(r, w),
{
    lemma_classify_alignment_by_comparison(r.align, w);
    lemma_classify_alignment_by_comparison(r.align, w.swapped());
    if let AlignMeta::Bounded { same_boot, lo_ns, hi_ns } = r.align {
        let flipped = AlignMeta::Bounded { same_boot, lo_ns: hi_ns, hi_ns: lo_ns };
        lemma_classify_alignment_by_comparison(flipped, w);
    }
}

/// Orders two bounds.
fn ordered(a: i64, b: i64) -> (r: (i64, i64))
    ensures
        r.0 as int == spec_min(a as int, b as int),
        r.1 as int == spec_max(a as int, b as int),
{
    if a <= b {
        (a, b)
    } else {
        (b, a)
    }
}

/// C1-C4, C7: classifies a time alignment against the window's time interval.
///
/// Sums are taken in `i128`, so no input can overflow.
pub fn classify_alignment(align: AlignMeta, w: WinMeta) -> (m: Mem)
    ensures
        m == spec_classify_alignment(align, w),
{
    let (w_lo, w_hi) = ordered(w.start_ns, w.end_ns);
    proof {
        lemma_classify_alignment_by_comparison(align, w);
    }
    match align {
        AlignMeta::Anchored { same_boot, boottime_ns, half_width_ns } => {
            if same_boot {
                let center = i128::from(boottime_ns);
                let half = i128::from(half_width_ns);
                if center - half <= i128::from(w_hi) && center + half >= i128::from(w_lo) {
                    Mem::InRange
                } else {
                    Mem::OutOfRange
                }
            } else {
                Mem::UncertainProximity
            }
        },
        AlignMeta::Bounded { same_boot, lo_ns, hi_ns } => {
            if same_boot {
                let (lo, hi) = ordered(lo_ns, hi_ns);
                if lo >= w_lo && hi <= w_hi {
                    Mem::InRange
                } else if hi < w_lo || lo > w_hi {
                    Mem::OutOfRange
                } else {
                    Mem::UncertainPartial
                }
            } else {
                Mem::UncertainProximity
            }
        },
        AlignMeta::Unanchored => Mem::UncertainProximity,
    }
}

/// C1-C4, C7: classifies one record against a window.
pub fn classify_record(r: RecMeta, w: WinMeta) -> (m: Mem)
    ensures
        m == spec_classify_record(r, w),
{
    match w.kind {
        WinKind::RealElapsed => match r.align {
            AlignMeta::Anchored { same_boot, boottime_ns, half_width_ns: _ } => {
                let (w_lo, w_hi) = ordered(w.start_ns, w.end_ns);
                let centre_inside = w_lo <= boottime_ns && boottime_ns <= w_hi;
                if same_boot && !centre_inside {
                    Mem::OutOfRange
                } else {
                    classify_alignment(r.align, w)
                }
            },
            AlignMeta::Bounded { .. } | AlignMeta::Unanchored => classify_alignment(r.align, w),
        },
        WinKind::FrameRange { in_idx, out_idx } => match r.frame_index {
            Some(index) => match r.align {
                AlignMeta::Anchored { same_boot, .. } | AlignMeta::Bounded { same_boot, .. } => {
                    let index_inside = in_idx <= index && index <= out_idx;
                    if !same_boot {
                        Mem::UncertainProximity
                    } else if index_inside {
                        Mem::InRange
                    } else {
                        Mem::OutOfRange
                    }
                },
                AlignMeta::Unanchored => Mem::UncertainProximity,
            },
            None => classify_alignment(r.align, w),
        },
    }
}

// ==========================================================================================
// P1-P7: partition of record sequences of any length
// ==========================================================================================
/// P4: the host ingest time lies within `margin_ns` of the window's ingest interval.
pub open spec fn spec_in_proximity(ingest_ns: i64, w: WinMeta, p: Policy) -> bool {
    spec_in(ingest_ns as int, w.ingest_lo() - p.margin_ns, w.ingest_hi() + p.margin_ns)
}

/// P2/P4: where a `main` record goes before the quarantine caps apply.
pub open spec fn spec_route(r: RecMeta, w: WinMeta, p: Policy) -> Route {
    match spec_classify_record(r, w) {
        Mem::InRange => Route::Main,
        Mem::OutOfRange => Route::Excluded,
        Mem::UncertainPartial | Mem::UncertainProximity => {
            if spec_in_proximity(r.ingest_ns, w, p) {
                Route::Candidate
            } else {
                Route::Excluded
            }
        },
    }
}

/// P3: a prior sidecar record is always a quarantine candidate. Only its `bytes` is read, so
/// it is never classified and can become neither `Main` nor `Excluded`.
pub open spec fn spec_prior_items(prior: Seq<RecMeta>) -> Seq<(Route, usize)> {
    Seq::new(prior.len(), |i: int| (Route::Candidate, prior[i].bytes))
}

/// Routes and sizes of the `main` records, in input order.
pub open spec fn spec_main_items(main: Seq<RecMeta>, w: WinMeta, p: Policy) -> Seq<(Route, usize)> {
    Seq::new(main.len(), |i: int| (spec_route(main[i], w, p), main[i].bytes))
}

/// P5: the quarantine pass sees the prior sidecar first, then `main`, each in input order.
pub open spec fn spec_items(prior: Seq<RecMeta>, main: Seq<RecMeta>, w: WinMeta, p: Policy) -> Seq<
    (Route, usize),
> {
    spec_prior_items(prior) + spec_main_items(main, w, p)
}

/// P5: a candidate of `bytes` fits a quarantine holding `kept = (records, bytes)`.
pub open spec fn spec_fits(kept: (nat, nat), bytes: usize, p: Policy) -> bool {
    kept.0 < p.max_records && kept.1 + bytes <= p.max_bytes
}

/// Quarantine occupancy after one item.
pub open spec fn spec_step(kept: (nat, nat), item: (Route, usize), p: Policy) -> (nat, nat) {
    if item.0 == Route::Candidate && spec_fits(kept, item.1, p) {
        ((kept.0 + 1) as nat, (kept.1 + item.1) as nat)
    } else {
        kept
    }
}

/// P5: quarantine occupancy after the greedy pass over `items`, starting from `start`.
pub open spec fn spec_kept_from(start: (nat, nat), items: Seq<(Route, usize)>, p: Policy) -> (
    nat,
    nat,
)
    decreases items.len(),
{
    if items.len() == 0 {
        start
    } else {
        spec_step(spec_kept_from(start, items.drop_last(), p), items.last(), p)
    }
}

/// Decision for one item when the quarantine holds `kept`.
pub open spec fn spec_decide(item: (Route, usize), kept: (nat, nat), p: Policy) -> Decision {
    match item.0 {
        Route::Main => Decision::Main,
        Route::Excluded => Decision::Excluded,
        Route::Candidate => {
            if spec_fits(kept, item.1, p) {
                Decision::Quarantine
            } else {
                Decision::Truncated
            }
        },
    }
}

/// P5: decision of every item; item `i` is judged against the occupancy left by items `0..i`.
pub open spec fn spec_decisions_from(start: (nat, nat), items: Seq<(Route, usize)>, p: Policy) -> Seq<
    Decision,
> {
    Seq::new(
        items.len(),
        |i: int| spec_decide(items[i], spec_kept_from(start, items.take(i), p), p),
    )
}

/// Quarantine occupancy after a whole pass that starts empty.
pub open spec fn spec_kept(items: Seq<(Route, usize)>, p: Policy) -> (nat, nat) {
    spec_kept_from((0, 0), items, p)
}

/// Decisions of a whole pass that starts empty.
pub open spec fn spec_decisions(items: Seq<(Route, usize)>, p: Policy) -> Seq<Decision> {
    spec_decisions_from((0, 0), items, p)
}

/// Number of decisions equal to `want`.
pub open spec fn spec_count(d: Seq<Decision>, want: Decision) -> nat
    decreases d.len(),
{
    if d.len() == 0 {
        0
    } else {
        spec_count(d.drop_last(), want) + if d.last() == want {
            1nat
        } else {
            0nat
        }
    }
}

/// The records whose decision is `want`, in input order: what a caller keeps when it walks the
/// records and the decisions together.
pub open spec fn spec_pick<T>(recs: Seq<T>, d: Seq<Decision>, want: Decision) -> Seq<T>
    decreases recs.len(),
{
    if recs.len() == 0 || d.len() == 0 {
        Seq::empty()
    } else {
        let rest = spec_pick(recs.drop_last(), d.drop_last(), want);
        if d.last() == want {
            rest.push(recs.last())
        } else {
            rest
        }
    }
}

/// P2: the predicate "confirmed inside `w`".
pub open spec fn spec_in_range_pred(w: WinMeta) -> spec_fn(RecMeta) -> bool {
    |r: RecMeta| spec_classify_record(r, w) == Mem::InRange
}

/// `prior_truncated + newly_truncated`, held at `usize::MAX`.
pub open spec fn spec_truncated_total(prior_truncated: usize, newly_truncated: nat) -> int {
    spec_min(prior_truncated + newly_truncated, usize::MAX as int)
}

/// Full contract of [`partition`]: the decisions and every counter are fixed by the inputs.
pub open spec fn spec_partition_ok(
    prior: Seq<RecMeta>,
    main: Seq<RecMeta>,
    prior_truncated: usize,
    w: WinMeta,
    p: Policy,
    out: Partition,
) -> bool {
    let items = spec_items(prior, main, w, p);
    let d = spec_decisions(items, p);
    &&& out.decisions@ == d
    &&& out.tally.main_kept == spec_count(d, Decision::Main)
    &&& out.tally.quarantine_kept == spec_count(d, Decision::Quarantine)
    &&& out.tally.quarantine_bytes == spec_kept(items, p).1
    &&& out.tally.newly_truncated == spec_count(d, Decision::Truncated)
    &&& out.tally.excluded == spec_count(d, Decision::Excluded)
    &&& out.tally.truncated == spec_truncated_total(
        prior_truncated,
        spec_count(d, Decision::Truncated),
    )
}

// ---- Sequence lemmas -----------------------------------------------------------------------
/// One more item extends the occupancy by one step and the decisions by one decision.
pub proof fn lemma_pass_step(start: (nat, nat), items: Seq<(Route, usize)>, p: Policy, i: int)
    requires
        0 <= i < items.len(),
    ensures
        spec_kept_from(start, items.take(i + 1), p) == spec_step(
            spec_kept_from(start, items.take(i), p),
            items[i],
            p,
        ),
        spec_decisions_from(start, items, p).take(i + 1) == spec_decisions_from(
            start,
            items,
            p,
        ).take(i).push(spec_decide(items[i], spec_kept_from(start, items.take(i), p), p)),
{
    assert(items.take(i + 1).drop_last() =~= items.take(i));
    let d = spec_decisions_from(start, items, p);
    assert(d.take(i + 1) =~= d.take(i).push(d[i]));
}

/// Counting distributes over `push`.
pub proof fn lemma_count_push(d: Seq<Decision>, last: Decision, want: Decision)
    ensures
        spec_count(d.push(last), want) == spec_count(d, want) + if last == want {
            1nat
        } else {
            0nat
        },
{
    assert(d.push(last).drop_last() =~= d);
}

/// Counting distributes over concatenation.
pub proof fn lemma_count_append(a: Seq<Decision>, b: Seq<Decision>, want: Decision)
    ensures
        spec_count(a + b, want) == spec_count(a, want) + spec_count(b, want),
    decreases b.len(),
{
    if b.len() == 0 {
        assert(a + b =~= a);
    } else {
        assert((a + b).drop_last() =~= a + b.drop_last());
        lemma_count_append(a, b.drop_last(), want);
    }
}

/// P1: every decision is exactly one of the four outcomes, so the four counts add up to the
/// number of decisions.
pub proof fn lemma_count_conservation(d: Seq<Decision>)
    ensures
        spec_count(d, Decision::Main) + spec_count(d, Decision::Quarantine) + spec_count(
            d,
            Decision::Truncated,
        ) + spec_count(d, Decision::Excluded) == d.len(),
    decreases d.len(),
{
    if d.len() > 0 {
        lemma_count_conservation(d.drop_last());
    }
}

/// A sequence of one repeated decision counts fully for that decision and not at all for any
/// other.
pub proof fn lemma_count_constant(n: nat, value: Decision, want: Decision)
    ensures
        spec_count(Seq::new(n, |i: int| value), want) == if value == want {
            n
        } else {
            0
        },
    decreases n,
{
    if n > 0 {
        let d = Seq::new(n, |i: int| value);
        assert(d.drop_last() =~= Seq::new((n - 1) as nat, |i: int| value));
        lemma_count_constant((n - 1) as nat, value, want);
    }
}

/// The occupancy after `a + b` is the occupancy after `b`, started from the one after `a`.
pub proof fn lemma_kept_append(
    start: (nat, nat),
    a: Seq<(Route, usize)>,
    b: Seq<(Route, usize)>,
    p: Policy,
)
    ensures
        spec_kept_from(start, a + b, p) == spec_kept_from(spec_kept_from(start, a, p), b, p),
    decreases b.len(),
{
    if b.len() == 0 {
        assert(a + b =~= a);
    } else {
        assert((a + b).drop_last() =~= a + b.drop_last());
        lemma_kept_append(start, a, b.drop_last(), p);
    }
}

/// The decisions of `a + b` are the decisions of `a`, then those of `b` started from the
/// occupancy after `a`.
pub proof fn lemma_decisions_append(
    start: (nat, nat),
    a: Seq<(Route, usize)>,
    b: Seq<(Route, usize)>,
    p: Policy,
)
    ensures
        spec_decisions_from(start, a + b, p) == spec_decisions_from(start, a, p)
            + spec_decisions_from(spec_kept_from(start, a, p), b, p),
{
    let mid = spec_kept_from(start, a, p);
    let whole = spec_decisions_from(start, a + b, p);
    let parts = spec_decisions_from(start, a, p) + spec_decisions_from(mid, b, p);
    assert forall|i: int| 0 <= i < whole.len() implies whole[i] == parts[i] by {
        if i < a.len() {
            assert((a + b).take(i) =~= a.take(i));
        } else {
            let j = i - a.len();
            assert((a + b).take(i) =~= a + b.take(j));
            lemma_kept_append(start, a, b.take(j), p);
        }
    }
    assert(whole =~= parts);
}

/// The decisions of a prefix are the prefix of the decisions: later items never change an
/// earlier decision.
pub proof fn lemma_decisions_prefix(start: (nat, nat), items: Seq<(Route, usize)>, p: Policy, n: int)
    requires
        0 <= n <= items.len(),
    ensures
        spec_decisions_from(start, items.take(n), p) == spec_decisions_from(start, items, p).take(
            n,
        ),
{
    let prefix = spec_decisions_from(start, items.take(n), p);
    let whole = spec_decisions_from(start, items, p).take(n);
    assert forall|i: int| 0 <= i < n implies prefix[i] == whole[i] by {
        assert(items.take(n).take(i) =~= items.take(i));
    }
    assert(prefix =~= whole);
}

/// P5: the caps hold after every pass that starts within them.
pub proof fn lemma_kept_within_caps(start: (nat, nat), items: Seq<(Route, usize)>, p: Policy)
    requires
        start.0 <= p.max_records,
        start.1 <= p.max_bytes,
    ensures
        spec_kept_from(start, items, p).0 <= p.max_records,
        spec_kept_from(start, items, p).1 <= p.max_bytes,
    decreases items.len(),
{
    if items.len() > 0 {
        lemma_kept_within_caps(start, items.drop_last(), p);
    }
}

/// P5: the record occupancy is the number of `Quarantine` decisions made so far.
pub proof fn lemma_kept_records_is_quarantine_count(
    start: (nat, nat),
    items: Seq<(Route, usize)>,
    p: Policy,
)
    ensures
        spec_kept_from(start, items, p).0 == start.0 + spec_count(
            spec_decisions_from(start, items, p),
            Decision::Quarantine,
        ),
    decreases items.len(),
{
    if items.len() > 0 {
        let n = items.len() - 1;
        lemma_kept_records_is_quarantine_count(start, items.drop_last(), p);
        lemma_decisions_prefix(start, items, p, n);
        lemma_pass_step(start, items, p, n);
        assert(items.take(n) =~= items.drop_last());
        assert(items.take(n + 1) =~= items);
        let d = spec_decisions_from(start, items, p);
        assert(d.take(n + 1) =~= d);
        lemma_count_push(d.take(n), d[n], Decision::Quarantine);
    }
}

/// Picking distributes over `push` on both sequences.
pub proof fn lemma_pick_push<T>(recs: Seq<T>, d: Seq<Decision>, rec: T, last: Decision, want: Decision)
    ensures
        spec_pick(recs.push(rec), d.push(last), want) == if last == want {
            spec_pick(recs, d, want).push(rec)
        } else {
            spec_pick(recs, d, want)
        },
{
    assert(recs.push(rec).drop_last() =~= recs);
    assert(d.push(last).drop_last() =~= d);
}

/// Picking distributes over concatenation when the first parts have equal length.
pub proof fn lemma_pick_append<T>(
    a: Seq<T>,
    b: Seq<T>,
    da: Seq<Decision>,
    db: Seq<Decision>,
    want: Decision,
)
    requires
        a.len() == da.len(),
        b.len() == db.len(),
    ensures
        spec_pick(a + b, da + db, want) == spec_pick(a, da, want) + spec_pick(b, db, want),
    decreases b.len(),
{
    if b.len() == 0 {
        assert(a + b =~= a);
        assert(da + db =~= da);
        assert(spec_pick(a, da, want) + spec_pick(b, db, want) =~= spec_pick(a, da, want));
    } else {
        assert((a + b).drop_last() =~= a + b.drop_last());
        assert((da + db).drop_last() =~= da + db.drop_last());
        lemma_pick_append(a, b.drop_last(), da, db.drop_last(), want);
        let head = spec_pick(a, da, want);
        let rest = spec_pick(b.drop_last(), db.drop_last(), want);
        if db.last() == want {
            assert((head + rest).push(b.last()) =~= head + rest.push(b.last()));
        }
    }
}

/// The picked records are as many as the decisions equal to `want`.
pub proof fn lemma_pick_len<T>(recs: Seq<T>, d: Seq<Decision>, want: Decision)
    requires
        recs.len() == d.len(),
    ensures
        spec_pick(recs, d, want).len() == spec_count(d, want),
    decreases recs.len(),
{
    if recs.len() > 0 {
        lemma_pick_len(recs.drop_last(), d.drop_last(), want);
    }
}

/// Picking the one decision every record has keeps every record; picking any other keeps none.
pub proof fn lemma_pick_constant<T>(recs: Seq<T>, value: Decision, want: Decision)
    ensures
        spec_pick(recs, Seq::new(recs.len(), |i: int| value), want) == if value == want {
            recs
        } else {
            Seq::empty()
        },
    decreases recs.len(),
{
    let d = Seq::new(recs.len(), |i: int| value);
    if recs.len() > 0 {
        assert(d.drop_last() =~= Seq::new(recs.drop_last().len(), |i: int| value));
        lemma_pick_constant(recs.drop_last(), value, want);
        if value == want {
            assert(recs.drop_last().push(recs.last()) =~= recs);
        }
    } else {
        assert(recs =~= Seq::empty());
    }
}

// ---- Exec -----------------------------------------------------------------------------------
/// P4: host ingest proximity, in `i128` so no input can overflow.
fn in_proximity(ingest_ns: i64, w: WinMeta, policy: Policy) -> (near: bool)
    ensures
        near == spec_in_proximity(ingest_ns, w, policy),
{
    let (ingest_lo, ingest_hi) = ordered(w.ingest_start_ns, w.ingest_end_ns);
    let margin = i128::from(policy.margin_ns);
    let ingest = i128::from(ingest_ns);
    let not_before = ingest >= i128::from(ingest_lo) - margin;
    let not_after = ingest <= i128::from(ingest_hi) + margin;
    not_before && not_after
}

/// P2/P4: routes one `main` record before the quarantine caps apply.
pub fn route_record(r: RecMeta, w: WinMeta, policy: Policy) -> (route: Route)
    ensures
        route == spec_route(r, w, policy),
{
    match classify_record(r, w) {
        Mem::InRange => Route::Main,
        Mem::OutOfRange => Route::Excluded,
        Mem::UncertainPartial | Mem::UncertainProximity => {
            if in_proximity(r.ingest_ns, w, policy) {
                Route::Candidate
            } else {
                Route::Excluded
            }
        },
    }
}

/// P5: both quarantine caps admit one more record of `rec_bytes`.
fn fits(kept_records: usize, kept_bytes: usize, rec_bytes: usize, policy: Policy) -> (ok: bool)
    ensures
        ok == spec_fits((kept_records as nat, kept_bytes as nat), rec_bytes, policy),
{
    kept_bytes <= policy.max_bytes && kept_records < policy.max_records && rec_bytes <= policy.max_bytes - kept_bytes
}

/// Running state of the quarantine pass.
#[derive(Clone, Copy, Debug)]
pub struct Pass {
    /// Admitted quarantine records in this prefix.
    pub kept_records: usize,
    /// Admitted quarantine bytes in this prefix.
    pub kept_bytes: usize,
    /// Confirmed records in this prefix.
    pub main_kept: usize,
    /// Quarantine candidates dropped in this prefix.
    pub newly_truncated: usize,
    /// Excluded records in this prefix.
    pub excluded: usize,
}

impl Pass {
    /// Empty prefix of a save or trim pass.
    pub fn empty() -> (st: Self)
        ensures
            st.kept() == (0nat, 0nat), st.total() == 0,
    {
        Pass { kept_records: 0, kept_bytes: 0, main_kept: 0, newly_truncated: 0, excluded: 0 }
    }

    /// Consumes one record using the same transition as the arbitrary-length partition proof.
    pub fn advance(self, source: Source, rec: RecMeta, w: WinMeta, policy: Policy) -> (out: (Self, Decision))
        ensures
            ({
                let item = (match source { Source::Prior => Route::Candidate, Source::Main => spec_route(rec, w, policy) }, rec.bytes);
                let d = out.1;
                &&& d == spec_decide(item, self.kept(), policy)
                &&& out.0.kept() == spec_step(self.kept(), item, policy)
                &&& out.0.main_kept == spec_min(self.main_kept + if d == Decision::Main { 1int } else { 0int }, usize::MAX as int)
                &&& out.0.newly_truncated == spec_min(self.newly_truncated + if d == Decision::Truncated { 1int } else { 0int }, usize::MAX as int)
                &&& out.0.excluded == spec_min(self.excluded + if d == Decision::Excluded { 1int } else { 0int }, usize::MAX as int)
            }),
    {
        let mut st = self;
        let route = match source {
            Source::Prior => Route::Candidate,
            Source::Main => route_record(rec, w, policy),
        };
        let decision = match route {
            Route::Main => Decision::Main,
            Route::Excluded => Decision::Excluded,
            Route::Candidate => {
                if fits(st.kept_records, st.kept_bytes, rec.bytes, policy) {
                    Decision::Quarantine
                } else {
                    Decision::Truncated
                }
            },
        };
        match decision {
            Decision::Main => {
                st.main_kept = st.main_kept.saturating_add(1);
            },
            Decision::Quarantine => {
                st.kept_records += 1;
                st.kept_bytes += rec.bytes;
            },
            Decision::Truncated => {
                st.newly_truncated = st.newly_truncated.saturating_add(1);
            },
            Decision::Excluded => {
                st.excluded = st.excluded.saturating_add(1);
            },
        }
        (st, decision)
    }

    /// Includes the inherited truncation count once, at the end of the pass.
    pub fn finish(self, prior_truncated: usize) -> (tally: Tally)
        ensures
            tally.quarantine_kept == self.kept_records, tally.quarantine_bytes == self.kept_bytes,
            tally.main_kept == self.main_kept, tally.excluded == self.excluded,
            tally.newly_truncated == self.newly_truncated,
            tally.truncated == spec_truncated_total(prior_truncated, self.newly_truncated as nat),
    {
        let truncated = if self.newly_truncated <= usize::MAX - prior_truncated {
            prior_truncated + self.newly_truncated
        } else {
            usize::MAX
        };
        Tally {
            main_kept: self.main_kept,
            quarantine_kept: self.kept_records,
            quarantine_bytes: self.kept_bytes,
            newly_truncated: self.newly_truncated,
            truncated,
            excluded: self.excluded,
        }
    }

    /// Quarantine occupancy `(records, bytes)`.
    pub open spec fn kept(self) -> (nat, nat) {
        (self.kept_records as nat, self.kept_bytes as nat)
    }

    /// Number of records this state accounts for.
    pub open spec fn total(self) -> int {
        self.kept_records + self.main_kept + self.newly_truncated + self.excluded
    }
}

/// Which input sequence a pass walks.
#[expect(clippy::exhaustive_enums, reason = "the two partition passes exhaust the possible sources")]
#[derive(Clone, Copy, Debug)]
pub enum Source {
    /// The sidecar quarantined by an earlier pass.
    Prior,
    /// The candidate records.
    Main,
}

/// Items of one pass: the prior sidecar is never classified (P3), `main` is routed (P2/P4).
spec fn spec_pass_items(recs: Seq<RecMeta>, source: Source, w: WinMeta, p: Policy) -> Seq<
    (Route, usize),
> {
    match source {
        Source::Prior => spec_prior_items(recs),
        Source::Main => spec_main_items(recs, w, p),
    }
}

/// Decides every record of `recs` in order, continuing from `start`, and appends the decisions.
fn run_pass(
    recs: &[RecMeta],
    source: Source,
    w: WinMeta,
    policy: Policy,
    start: Pass,
    decisions: Vec<Decision>,
) -> (r: (Pass, Vec<Decision>))
    requires
        start.kept_bytes <= policy.max_bytes,
        start.total() <= decisions@.len(),
    ensures
        ({
            let items = spec_pass_items(recs@, source, w, policy);
            let new = spec_decisions_from(start.kept(), items, policy);
            &&& r.1@ == decisions@ + new
            &&& r.0.kept() == spec_kept_from(start.kept(), items, policy)
            &&& r.0.kept_bytes <= policy.max_bytes
            &&& r.0.main_kept == start.main_kept + spec_count(new, Decision::Main)
            &&& r.0.kept_records == start.kept_records + spec_count(new, Decision::Quarantine)
            &&& r.0.newly_truncated == start.newly_truncated + spec_count(
                new,
                Decision::Truncated,
            )
            &&& r.0.excluded == start.excluded + spec_count(new, Decision::Excluded)
            &&& r.0.total() <= r.1@.len()
        }),
{
    let ghost items = spec_pass_items(recs@, source, w, policy);
    let ghost new = spec_decisions_from(start.kept(), items, policy);
    let mut st = start;
    let mut out = decisions;
    let mut i: usize = 0;
    proof {
        assert(new.take(0) =~= Seq::<Decision>::empty());
        assert(out@ =~= decisions@ + new.take(0));
        assert(items.take(0) =~= Seq::<(Route, usize)>::empty());
    }
    while i < recs.len()
        invariant
            i <= recs.len(),
            items == spec_pass_items(recs@, source, w, policy),
            items.len() == recs@.len(),
            new == spec_decisions_from(start.kept(), items, policy),
            out@ == decisions@ + new.take(i as int),
            st.kept() == spec_kept_from(start.kept(), items.take(i as int), policy),
            st.kept_bytes <= policy.max_bytes,
            st.main_kept == start.main_kept + spec_count(new.take(i as int), Decision::Main),
            st.kept_records == start.kept_records + spec_count(
                new.take(i as int),
                Decision::Quarantine,
            ),
            st.newly_truncated == start.newly_truncated + spec_count(
                new.take(i as int),
                Decision::Truncated,
            ),
            st.excluded == start.excluded + spec_count(new.take(i as int), Decision::Excluded),
            st.total() <= out@.len(),
        decreases recs.len() - i,
    {
        let rec = recs[i];
        let (next, decision) = st.advance(source, rec, w, policy);
        proof {
            let before = new.take(i as int);
            lemma_pass_step(start.kept(), items, policy, i as int);
            lemma_count_push(before, decision, Decision::Main);
            lemma_count_push(before, decision, Decision::Quarantine);
            lemma_count_push(before, decision, Decision::Truncated);
            lemma_count_push(before, decision, Decision::Excluded);
            assert(decisions@ + before.push(decision) =~= (decisions@ + before).push(decision));
        }
        out.push(decision);
        proof {
            // A successful push witnesses a representable prefix length and thus exact counters.
            assert(out@.len() == out.len());
        }
        st = next;
        i += 1;
    }
    proof {
        assert(items.take(i as int) =~= items);
        assert(new.take(i as int) =~= new);
    }
    (st, out)
}

/// P1-P7: decides every record of a save or a trim.
///
/// `prior` is the sidecar already quarantined by an earlier pass (empty for a save); `main`
/// holds the candidate records. The result has one decision per input record, `prior` first.
/// The function is total: it has no precondition and no counter can wrap.
pub fn partition(
    prior: &[RecMeta],
    main: &[RecMeta],
    prior_truncated: usize,
    w: WinMeta,
    policy: Policy,
) -> (out: Partition)
    ensures
        spec_partition_ok(prior@, main@, prior_truncated, w, policy, out),
        // P1: conservation.
        out.decisions@.len() == prior@.len() + main@.len(),
        out.tally.main_kept + out.tally.quarantine_kept + out.tally.newly_truncated
            + out.tally.excluded == prior@.len() + main@.len(),
        prior_truncated + prior@.len() + main@.len() <= usize::MAX ==> out.tally.truncated
            == prior_truncated + out.tally.newly_truncated,
        // P5: caps.
        out.tally.quarantine_kept <= policy.max_records,
        out.tally.quarantine_bytes <= policy.max_bytes,
{
    let start = Pass::empty();
    let (after_prior, decisions) = run_pass(prior, Source::Prior, w, policy, start, Vec::new());
    let (end, decisions) = run_pass(main, Source::Main, w, policy, after_prior, decisions);
    proof {
        let first = spec_prior_items(prior@);
        let second = spec_main_items(main@, w, policy);
        let d_first = spec_decisions_from((0, 0), first, policy);
        let d_second = spec_decisions_from(spec_kept_from((0, 0), first, policy), second, policy);
        lemma_kept_append((0, 0), first, second, policy);
        lemma_decisions_append((0, 0), first, second, policy);
        lemma_count_append(d_first, d_second, Decision::Main);
        lemma_count_append(d_first, d_second, Decision::Quarantine);
        lemma_count_append(d_first, d_second, Decision::Truncated);
        lemma_count_append(d_first, d_second, Decision::Excluded);
        lemma_count_conservation(d_first + d_second);
        lemma_kept_within_caps((0, 0), first + second, policy);
        lemma_kept_records_is_quarantine_count((0, 0), first + second, policy);
        assert(Seq::<Decision>::empty() + d_first =~= d_first);
    }
    Partition { decisions, tally: end.finish(prior_truncated) }
}

// ---- P2-P7: theorems about the contract ------------------------------------------------------
/// When no decision equals `want`, nothing is picked.
pub proof fn lemma_pick_none<T>(recs: Seq<T>, d: Seq<Decision>, want: Decision)
    requires
        forall|i: int| 0 <= i < d.len() ==> #[trigger] d[i] != want,
    ensures
        spec_pick(recs, d, want) == Seq::<T>::empty(),
    decreases recs.len(),
{
    if recs.len() > 0 && d.len() > 0 {
        lemma_pick_none(recs.drop_last(), d.drop_last(), want);
    }
}

/// P2 core: when a decision is `Main` exactly for the `InRange` records, the picked records
/// are the `InRange` filter of the input, in input order.
pub proof fn lemma_pick_main_is_filter(main: Seq<RecMeta>, d: Seq<Decision>, w: WinMeta)
    requires
        main.len() == d.len(),
        forall|i: int|
            0 <= i < main.len() ==> (#[trigger] d[i] == Decision::Main <==> spec_classify_record(
                main[i],
                w,
            ) == Mem::InRange),
    ensures
        spec_pick(main, d, Decision::Main) == main.filter(spec_in_range_pred(w)),
    decreases main.len(),
{
    reveal(Seq::filter);
    if main.len() == 0 {
        assert(main.filter(spec_in_range_pred(w)) =~= Seq::<RecMeta>::empty());
    } else {
        lemma_pick_main_is_filter(main.drop_last(), d.drop_last(), w);
    }
}

/// P2 and P3: the main output is exactly `main` filtered by "confirmed inside `w`", in input
/// order, for any number of records. No record is dropped or added, and no prior sidecar
/// record enters it.
pub proof fn lemma_main_is_exact_filter(
    prior: Seq<RecMeta>,
    main: Seq<RecMeta>,
    w: WinMeta,
    p: Policy,
)
    ensures
        ({
            let d = spec_decisions(spec_items(prior, main, w, p), p);
            let n = prior.len() as int;
            &&& d.len() == prior.len() + main.len()
            &&& spec_pick(main, d.skip(n), Decision::Main) == main.filter(spec_in_range_pred(w))
            &&& spec_pick(prior, d.take(n), Decision::Main) == Seq::<RecMeta>::empty()
            &&& spec_pick(prior + main, d, Decision::Main) == main.filter(spec_in_range_pred(w))
        }),
{
    let items = spec_items(prior, main, w, p);
    let d = spec_decisions(items, p);
    let n = prior.len() as int;
    lemma_pick_main_is_filter(main, d.skip(n), w);
    lemma_pick_none(prior, d.take(n), Decision::Main);
    lemma_pick_append(prior, main, d.take(n), d.skip(n), Decision::Main);
    assert(d.take(n) + d.skip(n) =~= d);
    assert(Seq::<RecMeta>::empty() + main.filter(spec_in_range_pred(w)) =~= main.filter(
        spec_in_range_pred(w),
    ));
}

/// P3: every prior sidecar record is decided `Quarantine` or `Truncated`, never `Main` and
/// never `Excluded`.
pub proof fn lemma_prior_is_quarantined_or_truncated(
    prior: Seq<RecMeta>,
    main: Seq<RecMeta>,
    w: WinMeta,
    p: Policy,
    i: int,
)
    requires
        0 <= i < prior.len(),
    ensures
        ({
            let d = spec_decisions(spec_items(prior, main, w, p), p);
            d[i] == Decision::Quarantine || d[i] == Decision::Truncated
        }),
{
}

/// P3: only the sizes of the prior sidecar records reach the decisions. Their alignment,
/// ingest time and frame index are never read, so they are never classified.
pub proof fn lemma_prior_only_bytes_matter(
    prior_a: Seq<RecMeta>,
    prior_b: Seq<RecMeta>,
    main: Seq<RecMeta>,
    w: WinMeta,
    p: Policy,
)
    requires
        prior_a.len() == prior_b.len(),
        forall|i: int| 0 <= i < prior_a.len() ==> (#[trigger] prior_a[i]).bytes == prior_b[i].bytes,
    ensures
        spec_items(prior_a, main, w, p) == spec_items(prior_b, main, w, p),
{
    assert(spec_prior_items(prior_a) =~= spec_prior_items(prior_b));
}

/// P2 and P4: the decision of a `main` record follows from its membership and its ingest
/// proximity. An uncertain record is `Excluded` exactly when it is outside the proximity.
pub proof fn lemma_main_decision_by_membership(
    prior: Seq<RecMeta>,
    main: Seq<RecMeta>,
    w: WinMeta,
    p: Policy,
    j: int,
)
    requires
        0 <= j < main.len(),
    ensures
        ({
            let decision = spec_decisions(spec_items(prior, main, w, p), p)[prior.len() + j];
            let m = spec_classify_record(main[j], w);
            let uncertain = m == Mem::UncertainPartial || m == Mem::UncertainProximity;
            let near = spec_in_proximity(main[j].ingest_ns, w, p);
            &&& decision == Decision::Main <==> m == Mem::InRange
            &&& decision == Decision::Excluded <==> m == Mem::OutOfRange || (uncertain && !near)
            &&& decision == Decision::Quarantine || decision == Decision::Truncated <==> uncertain
                && near
        }),
{
}

/// Total size of the items decided `Quarantine`.
pub open spec fn spec_quarantined_bytes(items: Seq<(Route, usize)>, d: Seq<Decision>) -> nat
    decreases items.len(),
{
    if items.len() == 0 || d.len() == 0 {
        0
    } else {
        spec_quarantined_bytes(items.drop_last(), d.drop_last()) + if d.last()
            == Decision::Quarantine {
            items.last().1 as nat
        } else {
            0nat
        }
    }
}

/// P5: the byte occupancy is the total size of the `Quarantine` decisions made so far.
pub proof fn lemma_kept_bytes_is_quarantined_bytes(
    start: (nat, nat),
    items: Seq<(Route, usize)>,
    p: Policy,
)
    ensures
        spec_kept_from(start, items, p).1 == start.1 + spec_quarantined_bytes(
            items,
            spec_decisions_from(start, items, p),
        ),
    decreases items.len(),
{
    if items.len() > 0 {
        let n = items.len() - 1;
        lemma_kept_bytes_is_quarantined_bytes(start, items.drop_last(), p);
        lemma_decisions_prefix(start, items, p, n);
        assert(items.take(n) =~= items.drop_last());
        let d = spec_decisions_from(start, items, p);
        assert(d.take(n) =~= d.drop_last());
    }
}

/// P5: greedy cap exactness, stated over the decisions alone.
///
/// Item `i` is quarantined exactly when it is a candidate and both caps still have room after
/// the records quarantined before it. So the caps always hold, records are admitted in input
/// order, and no candidate is truncated while it would fit.
pub proof fn lemma_greedy_cap_exact(items: Seq<(Route, usize)>, p: Policy, i: int)
    requires
        0 <= i < items.len(),
    ensures
        ({
            let d = spec_decisions(items, p);
            let records_before = spec_count(d.take(i), Decision::Quarantine);
            let bytes_before = spec_quarantined_bytes(items.take(i), d.take(i));
            let room = records_before < p.max_records && bytes_before + items[i].1 <= p.max_bytes;
            &&& records_before <= p.max_records
            &&& bytes_before <= p.max_bytes
            &&& d[i] == Decision::Quarantine <==> items[i].0 == Route::Candidate && room
            &&& d[i] == Decision::Truncated <==> items[i].0 == Route::Candidate && !room
            &&& d[i] == Decision::Main <==> items[i].0 == Route::Main
            &&& d[i] == Decision::Excluded <==> items[i].0 == Route::Excluded
        }),
{
    lemma_decisions_prefix((0, 0), items, p, i);
    lemma_kept_records_is_quarantine_count((0, 0), items.take(i), p);
    lemma_kept_bytes_is_quarantined_bytes((0, 0), items.take(i), p);
    lemma_kept_within_caps((0, 0), items.take(i), p);
}

/// P6: the contract fixes the whole result. Two results for the same inputs are equal, so a
/// save and a trim that pass the same records cannot disagree.
pub proof fn lemma_partition_deterministic(
    prior: Seq<RecMeta>,
    main: Seq<RecMeta>,
    prior_truncated: usize,
    w: WinMeta,
    p: Policy,
    a: Partition,
    b: Partition,
)
    requires
        spec_partition_ok(prior, main, prior_truncated, w, p, a),
        spec_partition_ok(prior, main, prior_truncated, w, p, b),
    ensures
        a.decisions@ == b.decisions@,
        a.tally == b.tally,
{
}

/// P6: a save is a trim with an empty sidecar and no earlier truncation. Both are the plain
/// pass over `main`, and the truncated total is the number truncated by this call.
pub proof fn lemma_save_is_trim_with_empty_sidecar(
    main: Seq<RecMeta>,
    w: WinMeta,
    p: Policy,
    save: Partition,
    trim: Partition,
)
    requires
        spec_partition_ok(Seq::empty(), main, 0, w, p, save),
        spec_partition_ok(Seq::empty(), main, 0, w, p, trim),
    ensures
        save.decisions@ == trim.decisions@,
        save.tally == trim.tally,
        save.decisions@ == spec_decisions(spec_main_items(main, w, p), p),
        save.tally.truncated == save.tally.newly_truncated,
{
    assert(spec_items(Seq::empty(), main, w, p) =~= spec_main_items(main, w, p));
}

/// Every picked record is an input record whose decision is `want`.
pub proof fn lemma_pick_source<T>(recs: Seq<T>, d: Seq<Decision>, want: Decision, k: int) -> (i: int)
    requires
        recs.len() == d.len(),
        0 <= k < spec_pick(recs, d, want).len(),
    ensures
        0 <= i < recs.len(),
        d[i] == want,
        recs[i] == spec_pick(recs, d, want)[k],
    decreases recs.len(),
{
    let rest = spec_pick(recs.drop_last(), d.drop_last(), want);
    if d.last() == want && k == rest.len() {
        recs.len() - 1
    } else {
        lemma_pick_source(recs.drop_last(), d.drop_last(), want, k)
    }
}

/// P7 hypothesis: no record of `main` confirmed inside `w_save` stops being confirmed in
/// `w_trim`. This is what "the trim window covers the save window" has to mean for the
/// records at hand; the two lemmas below give sufficient conditions on the windows.
pub open spec fn spec_keeps_confirmed(main: Seq<RecMeta>, w_save: WinMeta, w_trim: WinMeta) -> bool {
    forall|i: int|
        0 <= i < main.len() && spec_classify_record(#[trigger] main[i], w_save) == Mem::InRange
            ==> spec_classify_record(main[i], w_trim) == Mem::InRange
}

/// P7, same window kind: a window that contains the save window keeps every confirmed record
/// (C5). Covers a real-time trim of a save and a frame trim of a frame trim.
pub proof fn lemma_containing_window_keeps_confirmed(
    main: Seq<RecMeta>,
    w_save: WinMeta,
    w_trim: WinMeta,
)
    requires
        spec_window_contains(w_trim, w_save),
    ensures
        spec_keeps_confirmed(main, w_save, w_trim),
{
    assert forall|i: int|
        0 <= i < main.len() && spec_classify_record(#[trigger] main[i], w_save)
            == Mem::InRange implies spec_classify_record(main[i], w_trim) == Mem::InRange by {
        lemma_classify_record_monotone(main[i], w_save, w_trim);
    }
}

/// P7, frame trim of a save: a `FrameRange` window keeps every record confirmed by a
/// `RealElapsed` save window when its time interval contains the save window and its index
/// range holds the index of every frame record.
pub proof fn lemma_frame_trim_of_save_keeps_confirmed(
    main: Seq<RecMeta>,
    w_save: WinMeta,
    w_trim: WinMeta,
)
    requires
        w_save.kind == WinKind::RealElapsed,
        w_trim.kind is FrameRange,
        w_trim.lo() <= w_save.lo(),
        w_save.hi() <= w_trim.hi(),
        forall|i: int|
            0 <= i < main.len() && (#[trigger] main[i]).frame_index is Some ==> {
                &&& w_trim.kind->in_idx <= main[i].frame_index->Some_0
                &&& main[i].frame_index->Some_0 <= w_trim.kind->out_idx
            },
    ensures
        spec_keeps_confirmed(main, w_save, w_trim),
{
    assert forall|i: int|
        0 <= i < main.len() && spec_classify_record(#[trigger] main[i], w_save)
            == Mem::InRange implies spec_classify_record(main[i], w_trim) == Mem::InRange by {
        lemma_classify_alignment_by_comparison(main[i].align, w_save);
        lemma_classify_alignment_by_comparison(main[i].align, w_trim);
    }
}

/// A pass over items that are all `Main` leaves the quarantine untouched.
pub proof fn lemma_all_main_pass(start: (nat, nat), items: Seq<(Route, usize)>, p: Policy)
    requires
        forall|i: int| 0 <= i < items.len() ==> (#[trigger] items[i]).0 == Route::Main,
    ensures
        spec_kept_from(start, items, p) == start,
        spec_decisions_from(start, items, p) == Seq::new(items.len(), |i: int| Decision::Main),
    decreases items.len(),
{
    if items.len() > 0 {
        lemma_all_main_pass(start, items.drop_last(), p);
    }
    assert(spec_decisions_from(start, items, p) =~= Seq::new(
        items.len(),
        |i: int| Decision::Main,
    ));
}

/// P7 core: passing exactly the records a pass quarantined, in order, as the next sidecar
/// quarantines every one of them again and ends at the same occupancy.
pub proof fn lemma_replay_quarantined(items: Seq<(Route, usize)>, recs: Seq<RecMeta>, p: Policy)
    requires
        items.len() == recs.len(),
        forall|i: int| 0 <= i < items.len() ==> (#[trigger] items[i]).1 == recs[i].bytes,
    ensures
        ({
            let again = spec_prior_items(
                spec_pick(recs, spec_decisions(items, p), Decision::Quarantine),
            );
            &&& spec_kept(again, p) == spec_kept(items, p)
            &&& spec_decisions(again, p) == Seq::new(again.len(), |i: int| Decision::Quarantine)
        }),
    decreases items.len(),
{
    let d = spec_decisions(items, p);
    let again = spec_prior_items(spec_pick(recs, d, Decision::Quarantine));
    let all = Seq::new(again.len(), |i: int| Decision::Quarantine);
    if items.len() == 0 {
        assert(spec_decisions(again, p) =~= all);
    } else {
        let n = items.len() - 1;
        let items0 = items.drop_last();
        let recs0 = recs.drop_last();
        let again0 = spec_prior_items(
            spec_pick(recs0, spec_decisions(items0, p), Decision::Quarantine),
        );
        lemma_replay_quarantined(items0, recs0, p);
        lemma_decisions_prefix((0, 0), items, p, n);
        lemma_pass_step((0, 0), items, p, n);
        assert(items.take(n) =~= items0);
        assert(items.take(n + 1) =~= items);
        assert(d.take(n) =~= d.drop_last());
        if d.last() == Decision::Quarantine {
            let m = again0.len() as int;
            assert(again =~= again0.push((Route::Candidate, recs.last().bytes)));
            assert(again.take(m) =~= again0);
            assert(again.take(m + 1) =~= again);
            lemma_pass_step((0, 0), again, p, m);
            lemma_decisions_prefix((0, 0), again, p, m);
            let d_again = spec_decisions(again, p);
            assert forall|i: int| 0 <= i < again.len() implies d_again[i] == all[i] by {
                if i < m {
                    assert(d_again.take(m)[i] == Decision::Quarantine);
                }
            }
            assert(d_again =~= all);
        } else {
            assert(again =~= again0);
            assert(spec_decisions(again, p) =~= all);
        }
    }
}

/// P7: a full-range re-trim loses nothing.
///
/// Take the output of any pass over `w_save` (its `Main` records and its quarantine sidecar)
/// and pass it again over a window `w_trim` that keeps every confirmed record
/// ([`spec_keeps_confirmed`]), with the same policy and the same boot. Then every `Main`
/// record is `Main` again, every sidecar record is quarantined again, and nothing is truncated
/// or excluded: the main output, the sidecar and the occupancy are unchanged, for any number
/// of records. Production frame bounds can omit a confirmed log after the final frame; in
/// that case the premise does not hold and this theorem does not apply.
pub proof fn lemma_full_range_retrim_lossless(
    prior: Seq<RecMeta>,
    main: Seq<RecMeta>,
    w_save: WinMeta,
    w_trim: WinMeta,
    p: Policy,
)
    requires
        spec_keeps_confirmed(main, w_save, w_trim),
    ensures
        ({
            let items1 = spec_items(prior, main, w_save, p);
            let d1 = spec_decisions(items1, p);
            let kept_main = spec_pick(prior + main, d1, Decision::Main);
            let kept_quarantine = spec_pick(prior + main, d1, Decision::Quarantine);
            let items2 = spec_items(kept_quarantine, kept_main, w_trim, p);
            let d2 = spec_decisions(items2, p);
            &&& d2 == Seq::new(kept_quarantine.len(), |i: int| Decision::Quarantine) + Seq::new(
                kept_main.len(),
                |i: int| Decision::Main,
            )
            &&& spec_pick(kept_quarantine + kept_main, d2, Decision::Main) == kept_main
            &&& spec_pick(kept_quarantine + kept_main, d2, Decision::Quarantine)
                == kept_quarantine
            &&& spec_count(d2, Decision::Main) == spec_count(d1, Decision::Main)
            &&& spec_count(d2, Decision::Quarantine) == spec_count(d1, Decision::Quarantine)
            &&& spec_count(d2, Decision::Truncated) == 0
            &&& spec_count(d2, Decision::Excluded) == 0
            &&& spec_kept(items2, p) == spec_kept(items1, p)
        }),
{
    let all = prior + main;
    let items1 = spec_items(prior, main, w_save, p);
    let d1 = spec_decisions(items1, p);
    let kept_main = spec_pick(all, d1, Decision::Main);
    let kept_quarantine = spec_pick(all, d1, Decision::Quarantine);
    let first = spec_prior_items(kept_quarantine);
    let second = spec_main_items(kept_main, w_trim, p);
    let all_quarantine = Seq::new(kept_quarantine.len(), |i: int| Decision::Quarantine);
    let all_main = Seq::new(kept_main.len(), |i: int| Decision::Main);

    // The sidecar is quarantined again and ends at the same occupancy.
    lemma_replay_quarantined(items1, all, p);

    // Every kept main record is a `main` record confirmed inside `w_save` (a prior record is
    // never `Main`), so the hypothesis keeps it confirmed inside `w_trim`.
    assert forall|k: int| 0 <= k < second.len() implies (#[trigger] second[k]).0
        == Route::Main by {
        let i = lemma_pick_source(all, d1, Decision::Main, k);
        if i < prior.len() {
            lemma_prior_is_quarantined_or_truncated(prior, main, w_save, p, i);
        } else {
            let j = i - prior.len();
            lemma_main_decision_by_membership(prior, main, w_save, p, j);
            assert(all[i] == main[j]);
        }
    }
    lemma_all_main_pass(spec_kept(first, p), second, p);

    lemma_kept_append((0, 0), first, second, p);
    lemma_decisions_append((0, 0), first, second, p);
    assert(all_main =~= Seq::new(second.len(), |i: int| Decision::Main));

    lemma_pick_append(kept_quarantine, kept_main, all_quarantine, all_main, Decision::Main);
    lemma_pick_append(kept_quarantine, kept_main, all_quarantine, all_main, Decision::Quarantine);
    lemma_pick_constant(kept_quarantine, Decision::Quarantine, Decision::Main);
    lemma_pick_constant(kept_quarantine, Decision::Quarantine, Decision::Quarantine);
    lemma_pick_constant(kept_main, Decision::Main, Decision::Main);
    lemma_pick_constant(kept_main, Decision::Main, Decision::Quarantine);
    assert(Seq::<RecMeta>::empty() + kept_main =~= kept_main);
    assert(kept_quarantine + Seq::<RecMeta>::empty() =~= kept_quarantine);

    lemma_count_append(all_quarantine, all_main, Decision::Main);
    lemma_count_append(all_quarantine, all_main, Decision::Quarantine);
    lemma_count_append(all_quarantine, all_main, Decision::Truncated);
    lemma_count_append(all_quarantine, all_main, Decision::Excluded);
    lemma_count_constant(kept_quarantine.len(), Decision::Quarantine, Decision::Main);
    lemma_count_constant(kept_quarantine.len(), Decision::Quarantine, Decision::Quarantine);
    lemma_count_constant(kept_quarantine.len(), Decision::Quarantine, Decision::Truncated);
    lemma_count_constant(kept_quarantine.len(), Decision::Quarantine, Decision::Excluded);
    lemma_count_constant(kept_main.len(), Decision::Main, Decision::Main);
    lemma_count_constant(kept_main.len(), Decision::Main, Decision::Quarantine);
    lemma_count_constant(kept_main.len(), Decision::Main, Decision::Truncated);
    lemma_count_constant(kept_main.len(), Decision::Main, Decision::Excluded);
    lemma_pick_len(all, d1, Decision::Main);
    lemma_pick_len(all, d1, Decision::Quarantine);
}

/// P7 for the values [`partition`] returns: re-trimming the output of `first` over a window
/// that keeps every confirmed record gives the same main records, the same sidecar and the
/// same truncated total.
pub proof fn lemma_retrim_outputs_identical(
    prior: Seq<RecMeta>,
    main: Seq<RecMeta>,
    prior_truncated: usize,
    w_save: WinMeta,
    w_trim: WinMeta,
    p: Policy,
    first: Partition,
    again: Partition,
)
    requires
        spec_keeps_confirmed(main, w_save, w_trim),
        spec_partition_ok(prior, main, prior_truncated, w_save, p, first),
        spec_partition_ok(
            spec_pick(prior + main, first.decisions@, Decision::Quarantine),
            spec_pick(prior + main, first.decisions@, Decision::Main),
            first.tally.truncated,
            w_trim,
            p,
            again,
        ),
    ensures
        ({
            let kept_main = spec_pick(prior + main, first.decisions@, Decision::Main);
            let kept_quarantine = spec_pick(prior + main, first.decisions@, Decision::Quarantine);
            &&& spec_pick(kept_quarantine + kept_main, again.decisions@, Decision::Main)
                == kept_main
            &&& spec_pick(kept_quarantine + kept_main, again.decisions@, Decision::Quarantine)
                == kept_quarantine
            &&& again.tally.main_kept == first.tally.main_kept
            &&& again.tally.quarantine_kept == first.tally.quarantine_kept
            &&& again.tally.quarantine_bytes == first.tally.quarantine_bytes
            &&& again.tally.truncated == first.tally.truncated
            &&& again.tally.newly_truncated == 0
            &&& again.tally.excluded == 0
        }),
{
    lemma_full_range_retrim_lossless(prior, main, w_save, w_trim, p);
}

// ==========================================================================================
// W1-W3: save window, save anchor and boundary drain
// ==========================================================================================
/// W1: start of the closed save window `[end - duration, end]`, held at `i64::MIN`.
pub open spec fn spec_save_window_start(end_ns: i64, duration_ns: u64) -> int {
    spec_max(end_ns - duration_ns, i64::MIN as int)
}

/// W1: closed bounds `(start, end)` of the window that ends at `end_ns` and lasts
/// `duration_ns`. A start below `i64::MIN` is held at `i64::MIN`, which shortens the window.
pub const fn save_window_bounds(end_ns: i64, duration_ns: u64) -> (bounds: (i64, i64))
    ensures
        bounds.0 as int == spec_save_window_start(end_ns, duration_ns),
        bounds.1 == end_ns,
        bounds.0 <= bounds.1,
{
    match end_ns.checked_sub_unsigned(duration_ns) {
        Some(start_ns) => (start_ns, end_ns),
        None => (i64::MIN, end_ns),
    }
}

/// W2: latest of the host time and the observed time; the retained end when neither is known.
pub open spec fn spec_live_anchor(
    host_now_ns: Option<i64>,
    observed_latest_ns: Option<i64>,
    retained_newest_ns: Option<i64>,
) -> Option<i64> {
    match (host_now_ns, observed_latest_ns) {
        (Some(now), Some(observed)) => Some(
            if now >= observed {
                now
            } else {
                observed
            },
        ),
        (Some(now), None) => Some(now),
        (None, Some(observed)) => Some(observed),
        (None, None) => retained_newest_ns,
    }
}

/// W2: end of a save window.
///
/// - Capture active: [`spec_live_anchor`], with no retained age.
/// - Capture stopped: the newest retained evidence, never after the host time; the age is the
///   host time elapsed since then, held at `i64::MAX`.
/// - `None` when no endpoint exists (capture is not running and nothing is retained).
pub open spec fn spec_resolve_anchor(
    active: bool,
    host_now_ns: Option<i64>,
    observed_latest_ns: Option<i64>,
    retained_newest_ns: Option<i64>,
) -> Option<Anchor> {
    if active {
        match spec_live_anchor(host_now_ns, observed_latest_ns, retained_newest_ns) {
            Some(anchor_ns) => Some(
                Anchor { kind: AnchorKind::LiveNow, anchor_ns, retained_age_ns: None },
            ),
            None => None,
        }
    } else {
        match (retained_newest_ns, host_now_ns) {
            (None, _) => None,
            (Some(retained), None) => Some(
                Anchor {
                    kind: AnchorKind::RetainedBufferEnd,
                    anchor_ns: retained,
                    retained_age_ns: None,
                },
            ),
            (Some(retained), Some(now)) => {
                let anchor = spec_min(retained as int, now as int);
                Some(
                    Anchor {
                        kind: AnchorKind::RetainedBufferEnd,
                        anchor_ns: anchor as i64,
                        retained_age_ns: Some(spec_min(now - anchor, i64::MAX as int) as u64),
                    },
                )
            },
        }
    }
}

/// Host time elapsed since `anchor_ns`, held at `i64::MAX`.
fn elapsed_since(now_ns: i64, anchor_ns: i64) -> (age: u64)
    requires
        anchor_ns <= now_ns,
    ensures
        age as int == spec_min(now_ns - anchor_ns, i64::MAX as int),
{
    let held: u64 = u64::MAX / 2;
    match u64::try_from(i128::from(now_ns) - i128::from(anchor_ns)) {
        Ok(elapsed) => if elapsed <= held {
            elapsed
        } else {
            held
        },
        Err(_) => held,
    }
}

/// W2: chooses the end of a save window from observations on one clock axis.
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the caller's capture activity is the single boolean input to the window contract"
)]
pub fn resolve_anchor(
    active: bool,
    host_now_ns: Option<i64>,
    observed_latest_ns: Option<i64>,
    retained_newest_ns: Option<i64>,
) -> (anchor: Option<Anchor>)
    ensures
        anchor == spec_resolve_anchor(active, host_now_ns, observed_latest_ns, retained_newest_ns),
{
    if active {
        let anchor_ns = match (host_now_ns, observed_latest_ns) {
            (Some(now), Some(observed)) => if now >= observed {
                now
            } else {
                observed
            },
            (Some(now), None) => now,
            (None, Some(observed)) => observed,
            (None, None) => retained_newest_ns?,
        };
        Some(Anchor { kind: AnchorKind::LiveNow, anchor_ns, retained_age_ns: None })
    } else {
        match (retained_newest_ns, host_now_ns) {
            (None, _) => None,
            (Some(retained), None) => Some(
                Anchor {
                    kind: AnchorKind::RetainedBufferEnd,
                    anchor_ns: retained,
                    retained_age_ns: None,
                },
            ),
            (Some(retained), Some(now)) => {
                let anchor_ns = if retained <= now {
                    retained
                } else {
                    now
                };
                Some(
                    Anchor {
                        kind: AnchorKind::RetainedBufferEnd,
                        anchor_ns,
                        retained_age_ns: Some(elapsed_since(now, anchor_ns)),
                    },
                )
            },
        }
    }
}

/// W2: properties of the save anchor (the assertions of Kani K24, for all inputs).
pub proof fn lemma_anchor_properties(
    active: bool,
    host_now_ns: Option<i64>,
    later_now_ns: Option<i64>,
    observed_latest_ns: Option<i64>,
    retained_newest_ns: Option<i64>,
    duration_ns: u64,
)
    ensures
        ({
            let anchor = spec_resolve_anchor(
                active,
                host_now_ns,
                observed_latest_ns,
                retained_newest_ns,
            );
            let later = spec_resolve_anchor(
                active,
                later_now_ns,
                observed_latest_ns,
                retained_newest_ns,
            );
            // No endpoint exists exactly when there is nothing to anchor on.
            &&& active ==> (anchor is None <==> host_now_ns is None && observed_latest_ns is None
                && retained_newest_ns is None)
            &&& !active ==> (anchor is None <==> retained_newest_ns is None)
            // Live: never before the host time or the observed time, and it is one of them.
            &&& active && anchor is Some ==> {
                let a = anchor->Some_0;
                &&& a.kind == AnchorKind::LiveNow
                &&& a.retained_age_ns is None
                &&& host_now_ns matches Some(now) ==> a.anchor_ns >= now
                &&& observed_latest_ns matches Some(observed) ==> a.anchor_ns >= observed
                &&& host_now_ns is Some || observed_latest_ns is Some ==> Some(a.anchor_ns)
                    == host_now_ns || Some(a.anchor_ns) == observed_latest_ns
                &&& host_now_ns is None && observed_latest_ns is None ==> Some(a.anchor_ns)
                    == retained_newest_ns
            }
            // Live: monotone in the host time.
            &&& active && host_now_ns is Some && later_now_ns is Some && host_now_ns->Some_0
                <= later_now_ns->Some_0 ==> anchor->Some_0.anchor_ns <= later->Some_0.anchor_ns
            // Stopped: the retained end, never after the host time; the window holds it.
            &&& !active && anchor is Some ==> {
                let a = anchor->Some_0;
                let retained = retained_newest_ns->Some_0;
                &&& a.kind == AnchorKind::RetainedBufferEnd
                &&& a.anchor_ns <= retained
                &&& host_now_ns matches Some(now) ==> a.anchor_ns <= now && (a.anchor_ns == now
                    || a.anchor_ns == retained) && a.retained_age_ns == Some(
                    spec_min(now - a.anchor_ns, i64::MAX as int) as u64,
                )
                &&& host_now_ns is None ==> a.anchor_ns == retained && a.retained_age_ns is None
                &&& (host_now_ns matches Some(now) ==> retained <= now) ==> spec_in(
                    retained as int,
                    spec_save_window_start(a.anchor_ns, duration_ns),
                    a.anchor_ns as int,
                )
            }
        }),
{
}

/// W3: the heartbeat has reached the trigger.
pub open spec fn spec_drained(trigger_boottime_ns: i64, latest_heartbeat_ns: Option<i64>) -> bool {
    latest_heartbeat_ns matches Some(heartbeat) && heartbeat >= trigger_boottime_ns
}

/// W3: evaluates one poll of the boundary drain after a save trigger.
///
/// `DrainedComplete` exactly when the heartbeat has reached the trigger; otherwise
/// `TimedOutTailIncomplete` exactly when the timeout has passed; otherwise `Waiting`.
pub const fn evaluate_stream_drain(
    trigger_boottime_ns: i64,
    latest_heartbeat_ns: Option<i64>,
    elapsed_ms: u64,
    timeout_ms: u64,
) -> (outcome: DrainOutcome)
    ensures
        outcome == DrainOutcome::DrainedComplete <==> spec_drained(
            trigger_boottime_ns,
            latest_heartbeat_ns,
        ),
        outcome == DrainOutcome::TimedOutTailIncomplete <==> !spec_drained(
            trigger_boottime_ns,
            latest_heartbeat_ns,
        ) && elapsed_ms >= timeout_ms,
        outcome == DrainOutcome::Waiting <==> !spec_drained(
            trigger_boottime_ns,
            latest_heartbeat_ns,
        ) && elapsed_ms < timeout_ms,
{
    let drained = match latest_heartbeat_ns {
        Some(heartbeat_ns) => heartbeat_ns >= trigger_boottime_ns,
        None => false,
    };
    if drained {
        DrainOutcome::DrainedComplete
    } else if elapsed_ms >= timeout_ms {
        DrainOutcome::TimedOutTailIncomplete
    } else {
        DrainOutcome::Waiting
    }
}

// ==========================================================================================
// T1-T2: closed device-time window of a real-time trim
// ==========================================================================================
/// T1: device time of the first selected nanosecond `in_ns`, measured from the first frame.
pub open spec fn spec_closed_start(first_frame_ns: i64, pts_first_ns: u64, in_ns: u64) -> int {
    first_frame_ns + (in_ns - pts_first_ns)
}

/// T1: device time of the last selected nanosecond `out_ns - 1`, measured from the last frame.
pub open spec fn spec_closed_end(last_frame_ns: i64, pts_last_ns: u64, out_ns: u64) -> int {
    last_frame_ns + (out_ns - 1 - pts_last_ns)
}

/// `value` is representable as an `i64`.
pub open spec fn spec_fits_i64(value: int) -> bool {
    i64::MIN <= value <= i64::MAX
}

/// T1-T2: closed window of the half-open media range `[in_ns, out_ns)`.
///
/// `first_frame_ns` / `last_frame_ns` are the times of the first and last selected frames on
/// the target clock, and `pts_first_ns` / `pts_last_ns` their positions on the media timeline.
/// The window is exactly `[first + (in - pts_first), last + (out - 1 - pts_last)]`: the last
/// selected nanosecond is `out_ns - 1`. An endpoint outside `i64` is an error, never a
/// saturated value.
pub open spec fn spec_realtime_closed_window(
    first_frame_ns: i64,
    last_frame_ns: i64,
    pts_first_ns: u64,
    pts_last_ns: u64,
    in_ns: u64,
    out_ns: u64,
) -> Result<(i64, i64), ClosedWindowError> {
    let start = spec_closed_start(first_frame_ns, pts_first_ns, in_ns);
    let end = spec_closed_end(last_frame_ns, pts_last_ns, out_ns);
    if in_ns >= out_ns {
        Err(ClosedWindowError::EmptyRange)
    } else if spec_fits_i64(start) && spec_fits_i64(end) {
        Ok((start as i64, end as i64))
    } else {
        Err(ClosedWindowError::Overflow)
    }
}

/// T1-T2: derives the closed device-time window of a real-time trim.
///
/// # Errors
///
/// [`ClosedWindowError::EmptyRange`] when `in_ns >= out_ns`, and
/// [`ClosedWindowError::Overflow`] when an endpoint does not fit `i64`.
pub fn realtime_closed_window(
    first_frame_ns: i64,
    last_frame_ns: i64,
    pts_first_ns: u64,
    pts_last_ns: u64,
    in_ns: u64,
    out_ns: u64,
) -> (window: Result<(i64, i64), ClosedWindowError>)
    ensures
        window == spec_realtime_closed_window(
            first_frame_ns,
            last_frame_ns,
            pts_first_ns,
            pts_last_ns,
            in_ns,
            out_ns,
        ),
{
    if in_ns >= out_ns {
        return Err(ClosedWindowError::EmptyRange);
    }
    let start = i128::from(first_frame_ns) + i128::from(in_ns) - i128::from(pts_first_ns);
    let end = i128::from(last_frame_ns) + i128::from(out_ns) - 1 - i128::from(pts_last_ns);
    match (i64::try_from(start), i64::try_from(end)) {
        (Ok(start_ns), Ok(end_ns)) => Ok((start_ns, end_ns)),
        _ => Err(ClosedWindowError::Overflow),
    }
}

/// T1: when both frame times advance exactly as the media timeline does, the closed window
/// holds exactly `out_ns - in_ns` nanoseconds: the half-open range loses and gains nothing.
pub proof fn lemma_closed_window_keeps_duration(
    first_frame_ns: i64,
    last_frame_ns: i64,
    pts_first_ns: u64,
    pts_last_ns: u64,
    in_ns: u64,
    out_ns: u64,
)
    requires
        in_ns < out_ns,
        last_frame_ns - first_frame_ns == pts_last_ns - pts_first_ns,
    ensures
        spec_closed_end(last_frame_ns, pts_last_ns, out_ns) - spec_closed_start(
            first_frame_ns,
            pts_first_ns,
            in_ns,
        ) + 1 == out_ns - in_ns,
        spec_closed_start(first_frame_ns, pts_first_ns, in_ns) <= spec_closed_end(
            last_frame_ns,
            pts_last_ns,
            out_ns,
        ),
{
}

// ==========================================================================================
// Public contracts as seen by their callers
// ==========================================================================================
/// The public entry points accept every value, including empty and nonempty input slices.
pub proof fn lemma_kernel_accepts_all_inputs(
    prior: &[RecMeta], main: &[RecMeta], prior_truncated: usize, w: WinMeta, p: Policy,
    r: RecMeta, pass: Pass, source: Source, active: bool, host: Option<i64>,
    observed: Option<i64>, retained: Option<i64>, first: i64, last: i64,
    pts_first: u64, pts_last: u64, start: u64, end: u64,
)
    ensures
        classify_alignment.requires((r.align, w)),
        classify_record.requires((r, w)),
        route_record.requires((r, w, p)),
        Pass::empty.requires(()),
        Pass::advance.requires((pass, source, r, w, p)),
        Pass::finish.requires((pass, prior_truncated)),
        partition.requires((prior, main, prior_truncated, w, p)),
        save_window_bounds.requires((first, start)),
        resolve_anchor.requires((active, host, observed, retained)),
        evaluate_stream_drain.requires((first, host, start, end)),
        realtime_closed_window.requires((first, last, pts_first, pts_last, start, end)),
{
}

/// C1-C4: every returned membership matches the clock or frame rule for this record.
pub proof fn lemma_record_result(r: RecMeta, w: WinMeta, m: Mem)
    requires
        classify_record.ensures((r, w), m),
    ensures
        m == match (r.align, w.kind, r.frame_index) {
            (AlignMeta::Anchored { same_boot: true, boottime_ns, .. }, WinKind::RealElapsed, _) =>
                if w.lo() <= boottime_ns <= w.hi() { Mem::InRange } else { Mem::OutOfRange },
            (_, WinKind::FrameRange { in_idx, out_idx }, Some(index)) =>
                if r.align.boot() != Some(true) { Mem::UncertainProximity }
                else if in_idx <= index <= out_idx { Mem::InRange } else { Mem::OutOfRange },
            _ => spec_alignment_by_comparison(r.align, w),
        },
{
    lemma_classify_alignment_by_comparison(r.align, w);
    if r.align matches AlignMeta::Anchored { same_boot, .. } && same_boot && w.kind == WinKind::RealElapsed {
        lemma_real_elapsed_anchored_is_centre_test(r, w);
    }
}

/// P3-P5 at the production transition: a prior is always eligible. A new uncertain record
/// is eligible exactly within the ingest margin. Eligible records take the remaining budget.
pub proof fn lemma_stream_decision(
    before: Pass, source: Source, r: RecMeta, w: WinMeta, p: Policy, after: Pass, d: Decision,
)
    requires
        Pass::advance.ensures((before, source, r, w, p), (after, d)),
    ensures
        ({
            let t = r.ingest_ns as int;
            let margin = p.margin_ns as int;
            let a = w.ingest_start_ns as int;
            let b = w.ingest_end_ns as int;
            let near = a - margin <= t <= b + margin || b - margin <= t <= a + margin;
            let m = spec_classify_record(r, w);
            let candidate = source is Prior || (near && (m == Mem::UncertainProximity || m == Mem::UncertainPartial));
            let fits = before.kept_records < p.max_records && before.kept_bytes + r.bytes <= p.max_bytes;
            &&& d == Decision::Quarantine <==> candidate && fits
            &&& d == Decision::Truncated <==> candidate && !fits
            &&& d == Decision::Main <==> source is Main && m == Mem::InRange
            &&& d == Decision::Excluded <==> !candidate && source is Main && m != Mem::InRange
        }),
{
}

/// C5/C6 refer to actual endpoint permutations and containment, including the frame indices.
pub proof fn lemma_window_operations(outer: WinMeta, inner: WinMeta)
    ensures
        outer.swapped().start_ns == outer.end_ns,
        outer.swapped().end_ns == outer.start_ns,
        outer.swapped().ingest_start_ns == outer.ingest_end_ns,
        outer.swapped().ingest_end_ns == outer.ingest_start_ns,
        outer.swapped().kind == outer.kind,
        spec_window_contains(outer, inner) <==> spec_within(inner.lo(), inner.hi(), outer.lo(), outer.hi())
            && match (inner.kind, outer.kind) {
                (WinKind::RealElapsed, WinKind::RealElapsed) => true,
                (WinKind::FrameRange { in_idx: a, out_idx: b }, WinKind::FrameRange { in_idx: x, out_idx: y }) => x <= a && b <= y,
                _ => false,
            },
{
    lemma_within_iff(inner.lo(), inner.hi(), outer.lo(), outer.hi());
}

/// P1-P6 at the executable boundary: the decisions returned by any call select exactly the
/// confirmed subsequence. The full contract also supplies the premises of the P7 re-trim lemma.
pub proof fn lemma_partition_result(
    prior: &[RecMeta], main: &[RecMeta], prior_truncated: usize, w: WinMeta, p: Policy, out: Partition,
)
    requires
        partition.ensures((prior, main, prior_truncated, w, p), out),
    ensures
        spec_partition_ok(prior@, main@, prior_truncated, w, p, out),
        spec_pick(prior@ + main@, out.decisions@, Decision::Main)
            == main@.filter(|r: RecMeta| spec_classify_record(r, w) == Mem::InRange),
{
    lemma_main_is_exact_filter(prior@, main@, w, p);
}

/// W1 and W2 bind the public results to the requested duration and to the selected clocks.
pub proof fn lemma_save_result(
    end: i64, duration: u64, bounds: (i64, i64), active: bool, host: Option<i64>,
    observed: Option<i64>, retained: Option<i64>, anchor: Option<Anchor>,
)
    requires
        save_window_bounds.ensures((end, duration), bounds),
        resolve_anchor.ensures((active, host, observed, retained), anchor),
    ensures
        bounds.0 as int == if end - duration < i64::MIN { i64::MIN as int } else { end - duration },
        bounds.1 == end,
        anchor == spec_resolve_anchor(active, host, observed, retained),
{
}

/// W3 compares the observed heartbeat and the elapsed wait directly at the executable boundary.
pub proof fn lemma_drain_result(trigger: i64, heartbeat: Option<i64>, elapsed: u64, timeout: u64, out: DrainOutcome)
    requires
        evaluate_stream_drain.ensures((trigger, heartbeat, elapsed, timeout), out),
    ensures
        out == if heartbeat matches Some(t) && t >= trigger {
            DrainOutcome::DrainedComplete
        } else if elapsed >= timeout {
            DrainOutcome::TimedOutTailIncomplete
        } else {
            DrainOutcome::Waiting
        },
{
}

/// T1/T2 specify the public result independently of the closed-window helpers, on either axis.
pub proof fn lemma_closed_window_result(
    first: i64, last: i64, pts_first: u64, pts_last: u64, start: u64, end: u64,
    out: Result<(i64, i64), ClosedWindowError>,
)
    requires
        realtime_closed_window.ensures((first, last, pts_first, pts_last, start, end), out),
    ensures
        ({
            let lo = first + start - pts_first;
            let hi = last + end - pts_last - 1;
            if start >= end { out == Err(ClosedWindowError::EmptyRange) }
            else if lo < i64::MIN || lo > i64::MAX || hi < i64::MIN || hi > i64::MAX {
                out == Err(ClosedWindowError::Overflow)
            } else {
                out matches Ok((a,b)) && a as int == lo && b as int == hi
            }
        }),
{
}

// Worked examples: the contracts above are satisfiable and say what SPEC-02 says
// ==========================================================================================
/// A same-boot `RealElapsed` window `[start_ns, end_ns]` with no ingest interval.
pub open spec fn spec_example_window(start_ns: i64, end_ns: i64) -> WinMeta {
    WinMeta {
        kind: WinKind::RealElapsed,
        start_ns,
        end_ns,
        ingest_start_ns: 0,
        ingest_end_ns: 0,
    }
}

/// A same-boot `Anchored` log record.
pub open spec fn spec_example_anchored(boottime_ns: i64, half_width_ns: u64) -> RecMeta {
    RecMeta {
        align: AlignMeta::Anchored { same_boot: true, boottime_ns, half_width_ns },
        ingest_ns: 0,
        bytes: 1,
        frame_index: None,
    }
}

/// SPEC-02 rows of the selection table, checked on concrete values.
pub proof fn example_selection_table()
    ensures
        // An event exactly at the trigger `T = 30` is kept; one nanosecond later is not.
        spec_classify_record(spec_example_anchored(30, 0), spec_example_window(0, 30))
            == Mem::InRange,
        spec_classify_record(spec_example_anchored(31, 0), spec_example_window(0, 30))
            == Mem::OutOfRange,
        // A save does not publish a record whose centre is outside the window, although its
        // uncertainty interval reaches in; the shared time rule alone would accept it.
        spec_classify_record(spec_example_anchored(31, 5), spec_example_window(0, 30))
            == Mem::OutOfRange,
        spec_classify_alignment(
            spec_example_anchored(31, 5).align,
            spec_example_window(0, 30),
        ) == Mem::InRange,
        // Touching intervals meet; a gap of one nanosecond does not.
        spec_classify_alignment(
            spec_example_anchored(35, 5).align,
            spec_example_window(0, 30),
        ) == Mem::InRange,
        spec_classify_alignment(
            spec_example_anchored(36, 5).align,
            spec_example_window(0, 30),
        ) == Mem::OutOfRange,
        // Bounded: inside, partly inside, outside.
        spec_classify_alignment(
            AlignMeta::Bounded { same_boot: true, lo_ns: 0, hi_ns: 30 },
            spec_example_window(0, 30),
        ) == Mem::InRange,
        spec_classify_alignment(
            AlignMeta::Bounded { same_boot: true, lo_ns: 30, hi_ns: 31 },
            spec_example_window(0, 30),
        ) == Mem::UncertainPartial,
        spec_classify_alignment(
            AlignMeta::Bounded { same_boot: true, lo_ns: 31, hi_ns: 40 },
            spec_example_window(0, 30),
        ) == Mem::OutOfRange,
        // Another boot is never confirmed either way.
        spec_classify_alignment(
            AlignMeta::Anchored { same_boot: false, boottime_ns: 10, half_width_ns: 0 },
            spec_example_window(0, 30),
        ) == Mem::UncertainProximity,
{
    let w = spec_example_window(0, 30);
    lemma_classify_alignment_by_comparison(spec_example_anchored(30, 0).align, w);
    lemma_classify_alignment_by_comparison(spec_example_anchored(31, 5).align, w);
    lemma_classify_alignment_by_comparison(spec_example_anchored(35, 5).align, w);
    lemma_classify_alignment_by_comparison(spec_example_anchored(36, 5).align, w);
    lemma_classify_alignment_by_comparison(
        AlignMeta::Bounded { same_boot: true, lo_ns: 0, hi_ns: 30 },
        w,
    );
    lemma_classify_alignment_by_comparison(
        AlignMeta::Bounded { same_boot: true, lo_ns: 30, hi_ns: 31 },
        w,
    );
    lemma_classify_alignment_by_comparison(
        AlignMeta::Bounded { same_boot: true, lo_ns: 31, hi_ns: 40 },
        w,
    );
}

/// A frame trim keeps the IN and OUT frames and drops their neighbours, whatever the
/// timestamps say.
pub proof fn example_frame_range_is_by_index()
    ensures
        ({
            let w = WinMeta {
                kind: WinKind::FrameRange { in_idx: 1, out_idx: 3 },
                start_ns: 100,
                end_ns: 200,
                ingest_start_ns: 0,
                ingest_end_ns: 0,
            };
            let frame = |index: u64|
                RecMeta {
                    align: AlignMeta::Anchored {
                        same_boot: true,
                        boottime_ns: 150,
                        half_width_ns: 1000,
                    },
                    ingest_ns: 0,
                    bytes: 1,
                    frame_index: Some(index),
                };
            &&& spec_classify_record(frame(0), w) == Mem::OutOfRange
            &&& spec_classify_record(frame(1), w) == Mem::InRange
            &&& spec_classify_record(frame(3), w) == Mem::InRange
            &&& spec_classify_record(frame(4), w) == Mem::OutOfRange
        }),
{
}

/// The greedy quarantine on three candidates of 10 bytes under a 2-record, 25-byte policy:
/// the sidecar record is admitted first, the next candidate fits, the third is truncated.
pub proof fn example_greedy_quarantine()
    ensures
        ({
            let p = Policy { margin_ns: 0, max_records: 2, max_bytes: 25 };
            let items = seq![
                (Route::Candidate, 10usize),
                (Route::Main, 7usize),
                (Route::Candidate, 10usize),
                (Route::Excluded, 3usize),
                (Route::Candidate, 5usize),
            ];
            &&& spec_decisions(items, p) == seq![
                Decision::Quarantine,
                Decision::Main,
                Decision::Quarantine,
                Decision::Excluded,
                Decision::Truncated,
            ]
            &&& spec_kept(items, p) == (2nat, 20nat)
        }),
{
    let p = Policy { margin_ns: 0, max_records: 2, max_bytes: 25 };
    let items = seq![
        (Route::Candidate, 10usize),
        (Route::Main, 7usize),
        (Route::Candidate, 10usize),
        (Route::Excluded, 3usize),
        (Route::Candidate, 5usize),
    ];
    lemma_pass_step((0, 0), items, p, 0);
    lemma_pass_step((0, 0), items, p, 1);
    lemma_pass_step((0, 0), items, p, 2);
    lemma_pass_step((0, 0), items, p, 3);
    lemma_pass_step((0, 0), items, p, 4);
    assert(items.take(0) =~= Seq::<(Route, usize)>::empty());
    assert(items.take(5) =~= items);
    let d = spec_decisions(items, p);
    assert(d.take(5) =~= d);
    assert(d =~= seq![
        Decision::Quarantine,
        Decision::Main,
        Decision::Quarantine,
        Decision::Excluded,
        Decision::Truncated,
    ]);
}

/// Save window, drain and real-time trim window on concrete values.
pub proof fn example_windows()
    ensures
        spec_save_window_start(100, 30) == 70,
        spec_save_window_start(i64::MIN, 1) == i64::MIN,
        // [IN, OUT) = [5, 15) on frames at media 0 and 10, device 100 and 110: [105, 114].
        spec_realtime_closed_window(100, 110, 0, 10, 5, 15) == Ok::<
            (i64, i64),
            ClosedWindowError,
        >((105, 114)),
        spec_realtime_closed_window(100, 110, 0, 10, 15, 15) == Err::<
            (i64, i64),
            ClosedWindowError,
        >(ClosedWindowError::EmptyRange),
        spec_realtime_closed_window(i64::MAX, i64::MAX, 0, 0, 1, 3) == Err::<
            (i64, i64),
            ClosedWindowError,
        >(ClosedWindowError::Overflow),
        spec_drained(100, Some(100)),
        !spec_drained(100, Some(99)),
        !spec_drained(100, None),
{
}

} // verus!

#[cfg(test)]
mod tests {
    use super::{
        AlignMeta, Anchor, AnchorKind, ClosedWindowError, Decision, DrainOutcome, Mem, Policy,
        RecMeta, Route, WinKind, WinMeta, classify_alignment, classify_record,
        evaluate_stream_drain, partition, realtime_closed_window, resolve_anchor, route_record,
        save_window_bounds,
    };

    fn window(start_ns: i64, end_ns: i64) -> WinMeta {
        WinMeta {
            kind: WinKind::RealElapsed,
            start_ns,
            end_ns,
            ingest_start_ns: 1_000,
            ingest_end_ns: 1_030,
        }
    }

    fn record(align: AlignMeta, ingest_ns: i64, bytes: usize) -> RecMeta {
        RecMeta {
            align,
            ingest_ns,
            bytes,
            frame_index: None,
        }
    }

    const fn anchored(boottime_ns: i64, half_width_ns: u64) -> AlignMeta {
        AlignMeta::Anchored {
            same_boot: true,
            boottime_ns,
            half_width_ns,
        }
    }

    const fn bounded(lo_ns: i64, hi_ns: i64) -> AlignMeta {
        AlignMeta::Bounded {
            same_boot: true,
            lo_ns,
            hi_ns,
        }
    }

    #[test]
    fn classification_is_exact_at_the_window_edges() {
        let w = window(0, 30);
        for (align, time_rule, record_rule) in [
            (anchored(30, 0), Mem::InRange, Mem::InRange),
            (anchored(31, 0), Mem::OutOfRange, Mem::OutOfRange),
            // The uncertainty interval reaches in, the centre does not.
            (anchored(31, 5), Mem::InRange, Mem::OutOfRange),
            (anchored(36, 5), Mem::OutOfRange, Mem::OutOfRange),
            (bounded(0, 30), Mem::InRange, Mem::InRange),
            (bounded(30, 0), Mem::InRange, Mem::InRange),
            (
                bounded(30, 31),
                Mem::UncertainPartial,
                Mem::UncertainPartial,
            ),
            (bounded(31, 40), Mem::OutOfRange, Mem::OutOfRange),
            (
                AlignMeta::Unanchored,
                Mem::UncertainProximity,
                Mem::UncertainProximity,
            ),
            (
                AlignMeta::Anchored {
                    same_boot: false,
                    boottime_ns: 10,
                    half_width_ns: 0,
                },
                Mem::UncertainProximity,
                Mem::UncertainProximity,
            ),
        ] {
            assert_eq!(
                classify_alignment(align, w),
                time_rule,
                "time rule for {align:?}"
            );
            assert_eq!(
                classify_record(record(align, 0, 1), w),
                record_rule,
                "record rule for {align:?}"
            );
            assert_eq!(
                classify_record(record(align, 0, 1), window(30, 0)),
                record_rule,
                "a window stored end-first selects the same records ({align:?})"
            );
        }
    }

    #[test]
    fn classification_has_no_overflow_at_the_extremes_of_the_domain() {
        let whole = window(i64::MIN, i64::MAX);
        let point = window(i64::MAX, i64::MAX);
        assert_eq!(
            classify_alignment(anchored(i64::MIN, u64::MAX), point),
            Mem::InRange,
            "i64::MIN + u64::MAX reaches i64::MAX"
        );
        assert_eq!(
            classify_alignment(anchored(i64::MIN, u64::MAX - 1), point),
            Mem::OutOfRange,
            "one nanosecond short of i64::MAX"
        );
        assert_eq!(
            classify_alignment(anchored(i64::MAX, u64::MAX), whole),
            Mem::InRange,
            "the widest interval meets the widest window"
        );
        assert_eq!(
            classify_alignment(bounded(i64::MAX, i64::MIN), whole),
            Mem::InRange,
            "the widest bounded interval lies within the widest window"
        );
        assert_eq!(
            route_record(
                record(AlignMeta::Unanchored, i64::MIN, usize::MAX),
                WinMeta {
                    kind: WinKind::RealElapsed,
                    start_ns: 0,
                    end_ns: 0,
                    ingest_start_ns: i64::MAX,
                    ingest_end_ns: i64::MAX,
                },
                Policy {
                    margin_ns: u64::MAX,
                    max_records: 0,
                    max_bytes: 0,
                },
            ),
            Route::Candidate,
            "i64::MAX - u64::MAX is i64::MIN, so the margin reaches the record"
        );
    }

    #[test]
    fn frame_range_selects_frames_by_index_alone() {
        let w = WinMeta {
            kind: WinKind::FrameRange {
                in_idx: 1,
                out_idx: 3,
            },
            start_ns: 100,
            end_ns: 200,
            ingest_start_ns: 0,
            ingest_end_ns: 0,
        };
        let frame = |index: u64, align: AlignMeta| RecMeta {
            align,
            ingest_ns: 0,
            bytes: 1,
            frame_index: Some(index),
        };
        let inside_by_time = anchored(150, 1_000);
        let memberships: Vec<Mem> = (0..5)
            .map(|index| classify_record(frame(index, inside_by_time), w))
            .collect();
        assert_eq!(
            memberships,
            [
                Mem::OutOfRange,
                Mem::InRange,
                Mem::InRange,
                Mem::InRange,
                Mem::OutOfRange
            ],
            "neighbours of IN and OUT stay out although their timestamps reach in"
        );
        assert_eq!(
            classify_record(frame(2, AlignMeta::Unanchored), w),
            Mem::UncertainProximity,
            "a frame without device time is never confirmed"
        );
        assert_eq!(
            classify_record(record(anchored(150, 0), 0, 1), w),
            Mem::InRange,
            "a record without a frame index is selected by time"
        );
    }

    #[test]
    fn partition_admits_the_prior_sidecar_first_and_counts_every_record() {
        let w = window(0, 30);
        let policy = Policy {
            margin_ns: 5,
            max_records: 2,
            max_bytes: 25,
        };
        // Outside the window and far from its ingest interval: a prior record is kept anyway.
        let prior = [record(anchored(-1_000, 0), -1_000, 10)];
        let main = [
            record(anchored(10, 0), 1_010, 7),
            record(AlignMeta::Unanchored, 1_035, 10),
            record(anchored(40, 0), 1_010, 3),
            record(AlignMeta::Unanchored, 1_036, 1),
            record(bounded(20, 40), 1_000, 5),
            record(bounded(20, 40), 1_000, 6),
        ];
        let out = partition(&prior, &main, 7, w, policy);
        assert_eq!(
            out.decisions,
            [
                Decision::Quarantine,
                Decision::Main,
                Decision::Quarantine,
                Decision::Excluded,
                Decision::Excluded,
                Decision::Truncated,
                Decision::Truncated,
            ],
            "prior first; then main in input order under the 2-record cap"
        );
        assert_eq!(
            (
                out.tally.main_kept,
                out.tally.quarantine_kept,
                out.tally.quarantine_bytes,
                out.tally.newly_truncated,
                out.tally.truncated,
                out.tally.excluded,
            ),
            (1, 2, 20, 2, 9, 2),
            "counters over the decisions; truncated carries the earlier 7"
        );

        let bytes_cap = partition(
            &[],
            &main,
            usize::MAX,
            w,
            Policy {
                margin_ns: 5,
                max_records: 9,
                max_bytes: 15,
            },
        );
        assert_eq!(
            bytes_cap.decisions,
            [
                Decision::Main,
                Decision::Quarantine,
                Decision::Excluded,
                Decision::Excluded,
                Decision::Quarantine,
                Decision::Truncated,
            ],
            "10 + 5 bytes fill the 15-byte cap exactly; the next 6 bytes do not fit"
        );
        assert_eq!(
            bytes_cap.tally.truncated,
            usize::MAX,
            "the truncated total is held at usize::MAX"
        );
    }

    #[test]
    fn save_window_and_anchor_follow_the_latest_evidence() {
        assert_eq!(save_window_bounds(100, 30), (70, 100), "plain window");
        assert_eq!(
            save_window_bounds(i64::MIN + 5, 6),
            (i64::MIN, i64::MIN + 5),
            "a start below i64::MIN is held at i64::MIN"
        );
        assert_eq!(
            save_window_bounds(i64::MAX, u64::MAX),
            (i64::MIN, i64::MAX),
            "the widest duration"
        );
        assert_eq!(
            resolve_anchor(true, Some(10), Some(12), Some(99)),
            Some(Anchor {
                kind: AnchorKind::LiveNow,
                anchor_ns: 12,
                retained_age_ns: None,
            }),
            "live: the later of host and observed time"
        );
        assert_eq!(
            resolve_anchor(true, None, None, Some(99)).map(|anchor| anchor.anchor_ns),
            Some(99),
            "live without a clock falls back to the retained end"
        );
        assert_eq!(
            resolve_anchor(false, Some(i64::MAX), Some(1), Some(i64::MIN)),
            Some(Anchor {
                kind: AnchorKind::RetainedBufferEnd,
                anchor_ns: i64::MIN,
                retained_age_ns: Some(u64::MAX / 2),
            }),
            "stopped: the age is held at i64::MAX"
        );
        assert_eq!(
            resolve_anchor(false, Some(5), None, Some(9)),
            Some(Anchor {
                kind: AnchorKind::RetainedBufferEnd,
                anchor_ns: 5,
                retained_age_ns: Some(0),
            }),
            "stopped: never after the host time"
        );
        assert_eq!(
            resolve_anchor(false, Some(5), Some(7), None),
            None,
            "stopped with nothing retained"
        );
        assert_eq!(
            resolve_anchor(true, None, None, None),
            None,
            "active with nothing to anchor on"
        );
    }

    #[test]
    fn drain_completes_exactly_when_the_heartbeat_reaches_the_trigger() {
        for (heartbeat, elapsed_ms, expected) in [
            (Some(100), 0, DrainOutcome::DrainedComplete),
            (Some(100), 900, DrainOutcome::DrainedComplete),
            (Some(99), 499, DrainOutcome::Waiting),
            (Some(99), 500, DrainOutcome::TimedOutTailIncomplete),
            (None, 499, DrainOutcome::Waiting),
            (None, 500, DrainOutcome::TimedOutTailIncomplete),
        ] {
            assert_eq!(
                evaluate_stream_drain(100, heartbeat, elapsed_ms, 500),
                expected,
                "heartbeat {heartbeat:?} after {elapsed_ms} ms"
            );
        }
    }

    #[test]
    fn closed_window_ends_one_nanosecond_before_out_and_never_clamps() {
        assert_eq!(
            realtime_closed_window(100, 110, 0, 10, 5, 15),
            Ok((105, 114)),
            "[5, 15) on frames at media 0 / 10 and device 100 / 110"
        );
        assert_eq!(
            realtime_closed_window(100, 110, 0, 10, 15, 15),
            Err(ClosedWindowError::EmptyRange),
            "an empty half-open range has no closed window"
        );
        assert_eq!(
            realtime_closed_window(100, 110, 0, 10, 0, 0),
            Err(ClosedWindowError::EmptyRange),
            "OUT = 0 has no last nanosecond"
        );
        assert_eq!(
            realtime_closed_window(0, i64::MAX - 4, 0, 10, 5, 15),
            Ok((5, i64::MAX)),
            "an endpoint exactly at i64::MAX is representable"
        );
        assert_eq!(
            realtime_closed_window(0, i64::MAX - 3, 0, 10, 5, 15),
            Err(ClosedWindowError::Overflow),
            "one nanosecond past i64::MAX is an error, not i64::MAX"
        );
        assert_eq!(
            realtime_closed_window(i64::MIN, 0, u64::MAX, 0, 0, 1),
            Err(ClosedWindowError::Overflow),
            "below i64::MIN is an error, not i64::MIN"
        );
        assert_eq!(
            realtime_closed_window(i64::MAX, i64::MAX, u64::MAX, u64::MAX, 0, u64::MAX),
            Ok((i64::MIN, i64::MAX - 1)),
            "the intermediate sums exceed i64; both endpoints still fit exactly"
        );
    }
}

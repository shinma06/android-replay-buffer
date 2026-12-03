//! Integer decisions for stream coverage (INTENT-009).
#[cfg(not(verus_keep_ghost))]
use vstd::prelude::verus;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

verus! {

/// Start and end on the same nanosecond clock.
pub type Span = (i64, i64);

pub open spec fn cursor(p: Seq<Span>, lo: i64) -> i64 {
    if p.len() == 0 { lo } else { p.last().1 }
}

pub open spec fn length(p: Seq<Span>) -> int
    decreases p.len(),
{
    if p.len() == 0 { 0 } else { length(p.drop_last()) + p.last().1 - p.last().0 }
}

pub open spec fn clip(s: Span, after: i64, hi: i64) -> Span {
    (if s.0 > after { s.0 } else { after }, if s.1 < hi { s.1 } else { hi })
}

/// The pieces left by the sweep over the first n input intervals.
pub open spec fn pieces(s: Seq<Span>, n: nat, lo: i64, hi: i64) -> Seq<Span>
    decreases n,
{
    if n == 0 { Seq::empty() } else {
        let prev = pieces(s, (n - 1) as nat, lo, hi);
        let c = clip(s[n - 1], cursor(prev, lo), hi);
        if c.0 < c.1 { prev.push(c) } else { prev }
    }
}

pub open spec fn sorted(s: Seq<Span>) -> bool {
    forall|i: int, j: int| 0 <= i < j < s.len() ==> (#[trigger] s[i]).0 <= (#[trigger] s[j]).0
}

pub open spec fn member(s: Seq<Span>, n: int, t: int) -> bool {
    exists|i: int| 0 <= i < n && (#[trigger] s[i]).0 <= t < s[i].1
}

pub open spec fn sound(s: Seq<Span>, n: int, p: Seq<Span>, lo: i64, hi: i64) -> bool {
    &&& forall|i: int| 0 <= i < p.len() ==> lo <= (#[trigger] p[i]).0 < p[i].1 <= hi
    &&& forall|i: int, j: int| 0 <= i < j < p.len() ==> (#[trigger] p[i]).1 <= (#[trigger] p[j]).0
    &&& forall|i: int| 0 <= i < p.len() ==> exists|j: int| 0 <= j < n &&
        (#[trigger] s[j]).0 <= (#[trigger] p[i]).0 && p[i].1 <= s[j].1
}

proof fn lemma_piece_append(p: Seq<Span>, c: Span)
    ensures length(p.push(c)) == length(p) + c.1 - c.0,
{
    assert(p.push(c).drop_last() =~= p);
}

proof fn lemma_sound_step(s: Seq<Span>, n: int, p: Seq<Span>, lo: i64, hi: i64)
    requires 0 <= n < s.len(), sound(s, n, p, lo, hi),
    ensures ({
        let c = clip(s[n], cursor(p, lo), hi);
        sound(s, n + 1, if c.0 < c.1 { p.push(c) } else { p }, lo, hi)
    }),
{
    let c = clip(s[n], cursor(p, lo), hi);
    let next = if c.0 < c.1 { p.push(c) } else { p };
    assert forall|i: int| 0 <= i < next.len() implies exists|j: int| 0 <= j < n + 1 &&
        (#[trigger] s[j]).0 <= (#[trigger] next[i]).0 && next[i].1 <= s[j].1 by {
        if i == p.len() { assert(s[n].0 <= next[i].0 && next[i].1 <= s[n].1); }
        else {
            let j = choose|j: int| 0 <= j < n && (#[trigger] s[j]).0 <= p[i].0 && p[i].1 <= s[j].1;
            assert(s[j].0 <= next[i].0 && next[i].1 <= s[j].1);
        }
    }
    if p.len() > 0 { assert(p.last() == p[p.len() - 1]); }
}

proof fn lemma_exact_step(s: Seq<Span>, n: int, p: Seq<Span>, lo: i64, hi: i64, t: int)
    requires
        0 <= n < s.len(), sorted(s), sound(s, n, p, lo, hi),
        member(p, p.len() as int, t) == (lo <= t < hi && member(s, n, t)),
    ensures ({
        let c = clip(s[n], cursor(p, lo), hi);
        let q = if c.0 < c.1 { p.push(c) } else { p };
        member(q, q.len() as int, t) == (lo <= t < hi && member(s, n + 1, t))
    }),
{
    let c = clip(s[n], cursor(p, lo), hi);
    let q = if c.0 < c.1 { p.push(c) } else { p };
    if member(p, p.len() as int, t) {
        let i = choose|i: int| 0 <= i < p.len() && (#[trigger] p[i]).0 <= t < p[i].1;
        assert(q[i] == p[i]);
    }
    if lo <= t < hi && s[n].0 <= t < s[n].1 && t < cursor(p, lo) {
        let last = p.len() - 1;
        let j = choose|j: int| 0 <= j < n && (#[trigger] s[j]).0 <= p[last].0 && p[last].1 <= s[j].1;
        assert(s[j].0 <= s[n].0);
        assert(member(s, n, t));
    }
    if c.0 <= t < c.1 { assert(q[p.len() as int] == c); }
    if member(q, q.len() as int, t) {
        let i = choose|i: int| 0 <= i < q.len() && (#[trigger] q[i]).0 <= t < q[i].1;
        if i < p.len() { assert(p[i] == q[i]); }
    }
    if member(s, n + 1, t) {
        let j = choose|j: int| 0 <= j < n + 1 && (#[trigger] s[j]).0 <= t < s[j].1;
        if j < n { assert(member(s, n, t)); }
    }
}

/// Measures coverage for any order. Sorting by start gives the exact union.
pub fn covered_in_window(spans: &[Span], lo: i64, hi: i64) -> (out: u64)
    ensures ({
        let p = pieces(spans@, spans@.len(), lo, hi);
        &&& out == length(p)
        &&& out <= vstd::math::max(0, hi as int - lo)
        &&& sound(spans@, spans@.len() as int, p, lo, hi)
        &&& sorted(spans@) ==> forall|t: int| member(p, p.len() as int, t)
            == (lo <= t < hi && member(spans@, spans@.len() as int, t))
    }),
{
    let mut after = lo;
    let mut total = 0u64;
    let mut i = 0usize;
    let ghost mut p: Seq<Span> = Seq::empty();
    while i < spans.len()
        invariant
            i <= spans.len(), p == pieces(spans@, i as nat, lo, hi),
            after == cursor(p, lo), lo <= after, total == length(p), total <= after as int - lo,
            after <= hi || after == lo,
            sound(spans@, i as int, p, lo, hi),
            sorted(spans@) ==> forall|t: int| member(p, p.len() as int, t)
                == (lo <= t < hi && member(spans@, i as int, t)),
        decreases spans.len() - i,
    {
        let s = spans[i];
        let start = s.0.max(after);
        let end = s.1.min(hi);
        proof {
            lemma_sound_step(spans@, i as int, p, lo, hi);
            let q = pieces(spans@, (i + 1) as nat, lo, hi);
            if sorted(spans@) {
                assert forall|t: int| member(q, q.len() as int, t)
                    == (lo <= t < hi && member(spans@, i + 1, t)) by {
                    lemma_exact_step(spans@, i as int, p, lo, hi, t);
                }
            }
        }
        if start < end {
            total += u64::try_from(i128::from(end) - i128::from(start)).unwrap_or(0);
            after = end;
            proof { lemma_piece_append(p, (start, end)); p = p.push((start, end)); };
        }
        i += 1;
    }
    total
}

proof fn lemma_same_prefix(a: Seq<Span>, b: Seq<Span>, n: nat, lo: i64, hi: i64)
    requires n <= a.len(), n <= b.len(), forall|i: int| 0 <= i < n ==> a[i] == b[i],
    ensures pieces(a, n, lo, hi) == pieces(b, n, lo, hi),
    decreases n,
{
    if n > 0 { lemma_same_prefix(a, b, (n - 1) as nat, lo, hi); }
}

/// V-4 for two actual public results.
pub proof fn lemma_append_result(a: &[Span], b: &[Span], extra: Span, lo: i64, hi: i64, x: u64, y: u64)
    requires b@ == a@.push(extra), covered_in_window.ensures((a, lo, hi), x),
        covered_in_window.ensures((b, lo, hi), y),
    ensures x <= y,
{
    lemma_same_prefix(a@, b@, a@.len(), lo, hi);
    let p = pieces(a@, a@.len(), lo, hi);
    lemma_piece_append(p, clip(extra, cursor(p, lo), hi));
}

/// V-1..3. Quantify directly over the actual pieces and input endpoints.
pub proof fn lemma_coverage_result(s: &[Span], lo: i64, hi: i64, r: u64, t: int)
    requires covered_in_window.ensures((s, lo, hi), r),
    ensures
        hi <= lo ==> r == 0, lo < hi ==> r <= hi as int - lo,
        ({
            let p = pieces(s@, s@.len(), lo, hi);
            &&& length(p) == r
            &&& forall|i: int| 0 <= i < p.len() ==> lo <= (#[trigger] p[i]).0 < p[i].1 <= hi
            &&& forall|i: int, j: int| 0 <= i < j < p.len() ==> (#[trigger] p[i]).1 <= (#[trigger] p[j]).0
            &&& forall|i: int| 0 <= i < p.len() ==> exists|j: int| 0 <= j < s.len() &&
                (#[trigger] s@[j]).0 <= (#[trigger] p[i]).0 && p[i].1 <= s@[j].1
            &&& (forall|i: int, j: int| 0 <= i < j < s.len() ==> (#[trigger] s@[i]).0 <= (#[trigger] s@[j]).0) ==>
                (exists|i: int| 0 <= i < p.len() && (#[trigger] p[i]).0 <= t < p[i].1)
                == (lo <= t < hi && exists|j: int| 0 <= j < s.len() && (#[trigger] s@[j]).0 <= t < s@[j].1)
        }),
{
    let p = pieces(s@, s@.len(), lo, hi);
    if sorted(s@) {
        assert(member(p, p.len() as int, t) == (lo <= t < hi && member(s@, s@.len() as int, t)));
    }
}

/// Last index before the window, including for out-of-order evidence.
pub fn latest_before(ts: &[i64], w0: i64) -> (r: Option<usize>)
    ensures match r {
        Some(i) => i < ts.len() && ts@[i as int] < w0 &&
            forall|j: int| i < j < ts.len() ==> ts@[j] >= w0,
        None => forall|j: int| 0 <= j < ts.len() ==> ts@[j] >= w0,
    },
{
    let mut i = ts.len();
    while i > 0
        invariant i <= ts.len(), forall|j: int| i <= j < ts.len() ==> ts@[j] >= w0,
        decreases i,
    {
        i -= 1;
        if ts[i] < w0 { return Some(i); }
    }
    None
}

pub proof fn lemma_latest_result(ts: &[i64], w0: i64, r: Option<usize>)
    requires latest_before.ensures((ts, w0), r),
    ensures
        r.is_some() == (exists|i: int| 0 <= i < ts.len() && (#[trigger] ts@[i]) < w0),
        r matches Some(k) ==> k < ts.len() && ts@[k as int] < w0 &&
            (forall|i: int| 0 <= i < ts.len() && ts@[i] < w0 ==> i <= k) &&
            ((forall|i: int, j: int| 0 <= i < j < ts.len() ==> ts@[i] <= ts@[j]) ==>
                forall|i: int| 0 <= i < ts.len() && ts@[i] < w0 ==> ts@[i] <= ts@[k as int]),
{}

pub open spec fn contains_evidence(s: Seq<Span>, a: i64, b: i64) -> bool {
    exists|i: int| 0 <= i < s.len() && (#[trigger] s[i]).0 <= a <= b <= s[i].1
}

/// Inclusive scalar containment for readers of a single persisted interval.
pub const fn contains_span(s: Span, from: i64, to: i64) -> (r: bool)
    ensures r == (s.0 <= from <= to <= s.1),
{
    s.0 <= from && from <= to && to <= s.1
}

/// Inclusive containment, applied to intervals of the selected frame's key.
pub fn spans_cover(spans: &[Span], from: i64, to: i64) -> (r: bool)
    ensures r == contains_evidence(spans@, from, to),
{
    let mut i = 0;
    while i < spans.len()
        invariant i <= spans.len(), !(exists|j: int| 0 <= j < i && (#[trigger] spans@[j]).0 <= from <= to <= spans@[j].1),
        decreases spans.len() - i,
    {
        if contains_span(spans[i], from, to) { return true; }
        i += 1;
    }
    false
}

pub proof fn lemma_carry_result(ts: &[i64], w0: i64, index: usize, matching: &[Span], ok: bool)
    requires latest_before.ensures((ts, w0), Some(index)), index < ts.len(),
        spans_cover.ensures((matching, ts@[index as int], w0), ok),
    ensures
        ts@[index as int] < w0,
        forall|j: int| index < j < ts.len() ==> ts@[j] >= w0,
        ok == (exists|j: int| 0 <= j < matching.len() &&
            (#[trigger] matching@[j]).0 <= ts@[index as int] && matching@[j].1 >= w0),
{
    lemma_span_result(matching, ts@[index as int], w0, ok);
}

pub proof fn lemma_span_result(s: &[Span], a: i64, b: i64, r: bool)
    requires spans_cover.ensures((s, a, b), r),
    ensures r == (a <= b && exists|i: int| 0 <= i < s.len() && (#[trigger] s@[i]).0 <= a && b <= s@[i].1),
{}

/// Transition for a data observation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "the ledger must handle every verified data transition")]
pub enum DataStep {
    /// Keep the current interval unchanged.
    Keep,
    /// Set the current end to the observation time.
    Extend,
    /// Close any current interval and start at the observation time.
    Reopen,
}
/// Transition for a beacon. A beacon can never open a stream.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "the ledger must handle every verified beacon transition")]
pub enum AliveStep {
    /// Keep the current state, including absence of an open interval.
    Keep,
    /// Set the current end to the beacon time.
    Extend,
    /// Close the open interval at its last observed end.
    Close,
}

/// Whether the latest observation is fresh on this clock.
pub fn fresh_at(end: i64, t: i64, gap: i64) -> (r: bool)
    ensures r == (0 <= t as int - end <= gap),
{
    end <= t && i128::from(t) - i128::from(end) <= i128::from(gap)
}

/// Decide how a beacon updates the last observed end.
pub fn alive_step(end: Option<i64>, t: i64, gap: i64) -> (r: AliveStep)
    ensures r == match end {
        None => AliveStep::Keep,
        Some(e) => if t <= e { AliveStep::Keep } else if t as int - e <= gap {
            AliveStep::Extend
        } else { AliveStep::Close },
    },
{
    match end {
        None => AliveStep::Keep,
        Some(e) => if t <= e { AliveStep::Keep } else if fresh_at(e, t, gap) {
            AliveStep::Extend
        } else { AliveStep::Close },
    }
}

/// Data also supplies an identity and can open a new interval.
#[expect(clippy::fn_params_excessive_bools, reason = "same_key is the sole trusted equality result")]
pub fn ledger_step(end: Option<i64>, same_key: bool, t: i64, gap: i64) -> (r: DataStep)
    ensures r == match end {
        Some(e) if same_key => if t <= e { DataStep::Keep } else if t as int - e <= gap {
            DataStep::Extend
        } else { DataStep::Reopen },
        _ => DataStep::Reopen,
    },
{
    if !same_key || end.is_none() { return DataStep::Reopen; }
    match alive_step(end, t, gap) {
        AliveStep::Keep => DataStep::Keep,
        AliveStep::Extend => DataStep::Extend,
        AliveStep::Close => DataStep::Reopen,
    }
}

pub proof fn lemma_alive_result(end: Option<i64>, t: i64, gap: i64, r: AliveStep)
    requires alive_step.ensures((end, t, gap), r),
    ensures
        (r == AliveStep::Keep) == (end.is_none() || (end matches Some(e) && t <= e)),
        (r == AliveStep::Extend) == (end matches Some(e) && 0 < t as int - e <= gap),
        (r == AliveStep::Close) == (end matches Some(e) && e < t && gap < t as int - e),
{}

pub proof fn lemma_data_result(end: Option<i64>, same: bool, t: i64, gap: i64, r: DataStep)
    requires ledger_step.ensures((end, same, t, gap), r),
    ensures
        (r == DataStep::Keep) == (same && (end matches Some(e) && t <= e)),
        (r == DataStep::Extend) == (same && (end matches Some(e) && 0 < t as int - e <= gap)),
        (r == DataStep::Reopen) == (!same || end.is_none() ||
            (end matches Some(e) && e < t && gap < t as int - e)),
{}

/// Ghost state of the numeric ledger. Keys and the bounded container stay in arb-core.
pub type History = (vstd::seq::Seq<Span>, Option<Span>);

pub open spec fn closed(h: History) -> Seq<Span> {
    match h.1 { Some(v) => h.0.push(v), None => h.0 }
}

pub open spec fn data_state(h: History, t: i64, d: DataStep) -> History {
    match (d, h.1) {
        (DataStep::Reopen, _) => (closed(h), Some((t, t))),
        (DataStep::Extend, Some(s)) => (h.0, Some((s.0, t))),
        _ => h,
    }
}

pub open spec fn beacon_state(h: History, t: i64, d: AliveStep) -> History {
    match (d, h.1) {
        (AliveStep::Close, _) => (closed(h), None),
        (AliveStep::Extend, Some(s)) => (h.0, Some((s.0, t))),
        _ => h,
    }
}

pub open spec fn valid(h: History) -> bool {
    &&& forall|i: int| 0 <= i < h.0.len() ==> (#[trigger] h.0[i]).0 <= h.0[i].1
    &&& h.1 matches Some(s) ==> s.0 <= s.1
}

pub open spec fn ordered_at(h: History, last: i64) -> bool {
    &&& sorted(h.0)
    &&& forall|i: int| 0 <= i < h.0.len() ==> (#[trigger] h.0[i]).1 <= last
    &&& h.1 matches Some(s) ==> s.1 <= last &&
        forall|i: int| 0 <= i < h.0.len() ==> (#[trigger] h.0[i]).0 <= s.0
}

pub open spec fn end_of(h: History) -> Option<i64> {
    match h.1 { Some(s) => Some(s.1), None => None }
}

/// V-7 and V-8 induction on arbitrary event sequences, including explicit close.
pub proof fn lemma_history_result(h: History, last: i64, t: i64, same: bool, gap: i64,
    data: DataStep, beacon: AliveStep)
    requires valid(h), ledger_step.ensures((end_of(h), same, t, gap), data),
        alive_step.ensures((end_of(h), t, gap), beacon),
    ensures
        valid(data_state(h, t, data)), valid(beacon_state(h, t, beacon)), valid((closed(h), None)),
        ordered_at(h, last) && last <= t ==> ordered_at(data_state(h, t, data), t)
            && ordered_at(beacon_state(h, t, beacon), t) && ordered_at((closed(h), None), t),
        data == DataStep::Reopen ==> data_state(h, t, data) == (closed(h), Some((t, t))),
        beacon == AliveStep::Close ==> beacon_state(h, t, beacon) == (closed(h), None),
        h.1.is_none() ==> beacon_state(h, t, beacon) == h,
        data == DataStep::Keep ==> data_state(h, t, data) == h,
        beacon == AliveStep::Keep ==> beacon_state(h, t, beacon) == h,
        data == DataStep::Extend || beacon == AliveStep::Extend ==> (h.1 matches Some(s)
            && s.0 <= s.1 < t && t as int - s.1 <= gap
            && (data == DataStep::Extend ==> data_state(h, t, data) == (h.0, Some((s.0, t))))
            && (beacon == AliveStep::Extend ==> beacon_state(h, t, beacon) == (h.0, Some((s.0, t))))),
{}

/// Pins the predicates used by the induction to actual endpoints, the closed list and the end
/// that each step receives.
pub proof fn lemma_order_result(h: History, last: i64)
    ensures
        end_of(h) == match h.1 { None => None::<i64>, Some(s) => Some(s.1) },
        valid(h) == ((forall|i: int| 0 <= i < h.0.len() ==> (#[trigger] h.0[i]).0 <= h.0[i].1) &&
            (h.1 matches Some(s) ==> s.0 <= s.1)),
        ordered_at(h, last) == ((forall|i: int, j: int| 0 <= i < j < h.0.len() ==>
            (#[trigger] h.0[i]).0 <= (#[trigger] h.0[j]).0) &&
            (forall|i: int| 0 <= i < h.0.len() ==> (#[trigger] h.0[i]).1 <= last) &&
            (h.1 matches Some(s) ==> s.1 <= last &&
                forall|i: int| 0 <= i < h.0.len() ==> (#[trigger] h.0[i]).0 <= s.0)),
        closed(h) == match h.1 { None => h.0, Some(s) => h.0.push(s) },
{}

pub proof fn lemma_history_base(t: i64)
    ensures valid((Seq::empty(), None)), ordered_at((Seq::empty(), None), t),
{}

/// Eviction drops a prefix; pruning and snapshotting retain a subsequence.
/// An increasing map from retained indices to the original closed list covers all three.
pub proof fn lemma_retained_history_result(h: History, last: i64, kept: Seq<Span>, indices: Seq<int>)
    requires
        valid(h), ordered_at(h, last), kept.len() == indices.len(),
        forall|i: int| 0 <= i < kept.len() ==> 0 <= (#[trigger] indices[i]) < h.0.len() && kept[i] == h.0[indices[i]],
        forall|i: int, j: int| 0 <= i < j < indices.len() ==> (#[trigger] indices[i]) < (#[trigger] indices[j]),
    ensures valid((kept, h.1)), ordered_at((kept, h.1), last),
{
    assert forall|i: int| 0 <= i < kept.len() implies (#[trigger] kept[i]) == h.0[indices[i]] &&
        0 <= indices[i] < h.0.len() by { assert(0 <= indices[i] < h.0.len()); }
    assert forall|i: int, j: int| 0 <= i < j < kept.len() implies (#[trigger] kept[i]).0 <= (#[trigger] kept[j]).0 by {
        assert(0 <= indices[i] < indices[j] < h.0.len());
        assert(h.0[indices[i]].0 <= h.0[indices[j]].0);
    }
}

/// The ghost measure counts precisely the sum of half-open lengths, including the empty sum.
pub proof fn lemma_measure_result(p: Seq<Span>, s: Span)
    ensures length(Seq::empty()) == 0, length(p.push(s)) == length(p) + (s.1 as int - s.0),
{ lemma_piece_append(p, s); }

/// F2 at the caller boundary: reversing the two intervals must not claim exact union.
pub proof fn example_unsorted_result(a: &[Span], b: &[Span], x: u64, y: u64)
    requires a@ == seq![(5i64, 10i64), (0i64, 3i64)], b@ == seq![(0i64, 3i64), (5i64, 10i64)],
        covered_in_window.ensures((a, 0i64, 10i64), x), covered_in_window.ensures((b, 0i64, 10i64), y),
    ensures x == 5, y == 8,
{
    reveal_with_fuel(pieces, 3);
    reveal_with_fuel(length, 3);
    assert(a@[0] == (5i64, 10i64) && a@[1] == (0i64, 3i64));
    assert(b@[0] == (0i64, 3i64) && b@[1] == (5i64, 10i64));
}

pub proof fn lemma_scalar_result(s: Span, a: i64, b: i64, gap: i64, contained: bool, fresh: bool)
    requires contains_span.ensures((s, a, b), contained), fresh_at.ensures((a, b, gap), fresh),
    ensures contained == (s.0 <= a && a <= b && b <= s.1),
        fresh == (a <= b && b as int <= a as int + gap),
{}

pub proof fn lemma_coverage_domain(s: &[Span], ts: &[i64], a: i64, b: i64, one: Span, gap: i64, end: Option<i64>, same: bool)
    ensures covered_in_window.requires((s, a, b)), latest_before.requires((ts, a)),
        contains_span.requires((one, a, b)), fresh_at.requires((a, b, gap)),
        spans_cover.requires((s, a, b)), ledger_step.requires((end, same, a, b)), alive_step.requires((end, a, b)),
{}

} // verus!

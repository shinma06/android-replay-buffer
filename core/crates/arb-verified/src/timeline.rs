//! Integer presentation-time coordinates and MP4 sample boundaries.
#[cfg(not(verus_keep_ghost))]
use vstd::prelude::verus;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

verus! {

pub open spec fn hold_step(start: u64, end: u64) -> Option<u64> {
    if start < end {
        Some((start + vstd::math::min(end - start, 2_147_483_647)) as u64)
    } else {
        None
    }
}

/// Next sample boundary for an overlay encoded at a nanosecond timescale.
pub fn overlay_hold_end(start: u64, end: u64) -> (r: Option<u64>)
    ensures
        r == hold_step(start, end),
        r matches Some(next) ==> start < next <= end && next - start <= i32::MAX,
{
    if start < end {
        Some(start + (end - start).min(2_147_483_647))
    } else {
        None
    }
}

pub open spec fn ordered_boundaries(starts: Seq<u64>, end: u64) -> bool {
    &&& forall|i: int, j: int| 0 <= i < j < starts.len() ==> starts[i] <= starts[j]
    &&& forall|i: int| 0 <= i < starts.len() ==> starts[i] <= end
}

/// Index of the first picture or gesture start after `prev`, scanning from `i`.
pub open spec fn first_after(starts: Seq<u64>, prev: u64, i: int) -> int
    decreases starts.len() - i,
{
    if 0 <= i < starts.len() && starts[i] <= prev {
        first_after(starts, prev, i + 1)
    } else {
        i
    }
}

/// Where the current hold ends: the next later picture or gesture start, else the exclusive end.
pub open spec fn next_target(starts: Seq<u64>, end: u64, prev: u64) -> u64 {
    let k = first_after(starts, prev, 0);
    if 0 <= k < starts.len() {
        starts[k]
    } else {
        end
    }
}

/// The boundary handed to the encoder after `prev`. `None` before the first call.
pub open spec fn boundary_after(starts: Seq<u64>, end: u64, prev: Option<u64>) -> Option<u64> {
    match prev {
        None => Some(0u64),
        Some(p) => hold_step(p, next_target(starts, end, p)),
    }
}

/// The whole overlay track as a function of its inputs: the `n`-th boundary, or `None` once
/// the stream has ended.
pub open spec fn boundary_at(starts: Seq<u64>, end: u64, n: nat) -> Option<u64>
    decreases n,
{
    if n == 0 {
        boundary_after(starts, end, None)
    } else {
        match boundary_at(starts, end, (n - 1) as nat) {
            Some(p) => boundary_after(starts, end, Some(p)),
            None => None,
        }
    }
}

proof fn lemma_first_after(starts: Seq<u64>, prev: u64, i: int, k: int)
    requires
        0 <= i <= k <= starts.len(),
        forall|j: int| i <= j < k ==> starts[j] <= prev,
        k < starts.len() ==> starts[k] > prev,
    ensures
        first_after(starts, prev, i) == k,
    decreases k - i,
{
    if i < k {
        lemma_first_after(starts, prev, i + 1, k);
    }
}

proof fn lemma_first_after_is_first(starts: Seq<u64>, prev: u64, i: int)
    requires
        0 <= i <= starts.len(),
    ensures
        ({
            let k = first_after(starts, prev, i);
            &&& i <= k <= starts.len()
            &&& forall|j: int| i <= j < k ==> starts[j] <= prev
            &&& k < starts.len() ==> starts[k] > prev
        }),
    decreases starts.len() - i,
{
    if i < starts.len() && starts[i] <= prev {
        lemma_first_after_is_first(starts, prev, i + 1);
    }
}

/// Boundary stream behind `overlay_schedule`: one boundary per call.
struct OverlayBoundaries<'a> {
    starts: &'a [u64],
    end: u64,
    index: usize,
    cursor: Option<u64>,
}

impl<'a> OverlayBoundaries<'a> {
    spec fn pictures(&self) -> Seq<u64> {
        self.starts@
    }

    spec fn out(&self) -> u64 {
        self.end
    }

    /// The last boundary handed out. `None` before the first call.
    spec fn position(&self) -> Option<u64> {
        self.cursor
    }

    /// Strictly decreasing measure of the calls that can still return a boundary.
    spec fn remaining(&self) -> int {
        match self.position() {
            None => u64::MAX + 1,
            Some(t) => u64::MAX - t,
        }
    }

    spec fn valid(&self) -> bool {
        &&& self.index <= self.starts.len()
        &&& (self.cursor is None ==> self.index == 0)
        &&& forall|j: int| 0 <= j < self.index ==> self.starts@[j] <= self.cursor->Some_0
    }

    /// Include zero and the exclusive end, even when no picture or gesture changes.
    fn new(starts: &'a [u64], end: u64) -> (s: Self)
        ensures
            s.valid(),
            s.position() is None,
            s.pictures() == starts@,
            s.out() == end,
    {
        Self { starts, end, index: 0, cursor: None }
    }

    /// Emit the next sample start or exclusive end, exactly as `boundary_after` defines it.
    fn next_boundary(&mut self) -> (r: Option<u64>)
        requires
            old(self).valid(),
        ensures
            final(self).valid(),
            final(self).pictures() == old(self).pictures(),
            final(self).out() == old(self).out(),
            r == boundary_after(old(self).pictures(), old(self).out(), old(self).position()),
            final(self).position() == (if r is Some {
                r
            } else {
                old(self).position()
            }),
            r is Some ==> 0 <= final(self).remaining() < old(self).remaining(),
    {
        let Some(prev) = self.cursor else {
            self.cursor = Some(0);
            return Some(0);
        };
        while self.index < self.starts.len() && self.starts[self.index] <= prev
            invariant
                self.starts == old(self).starts,
                self.end == old(self).end,
                self.cursor == Some(prev),
                old(self).index <= self.index <= self.starts.len(),
                forall|j: int| 0 <= j < self.index ==> self.starts@[j] <= prev,
            decreases self.starts.len() - self.index,
        {
            self.index += 1;
        }
        let target = if self.index == self.starts.len() {
            self.end
        } else {
            self.starts[self.index]
        };
        proof {
            lemma_first_after(self.starts@, prev, 0, self.index as int);
        }
        let next = overlay_hold_end(prev, target);
        if let Some(t) = next {
            self.cursor = Some(t);
        }
        next
    }
}

/// Every boundary of the overlay track in order, from zero to the exclusive end. `None` when
/// the track needs more than `limit` boundaries, checked before each one is stored.
pub fn overlay_schedule(starts: &[u64], end: u64, limit: usize) -> (r: Option<Vec<u64>>)
    ensures
        r is None <==> boundary_at(starts@, end, limit as nat) is Some,
        r matches Some(v) ==> v.len() <= limit && is_schedule(starts@, end, v@),
{
    let mut stream = OverlayBoundaries::new(starts, end);
    let mut out = Vec::with_capacity(starts.len().saturating_add(1));
    loop
        invariant
            stream.valid(),
            stream.pictures() == starts@,
            stream.out() == end,
            out.len() <= limit,
            forall|i: int|
                0 <= i < out.len() ==> boundary_at(starts@, end, i as nat) == Some(#[trigger] out@[i]),
            stream.position() == (if out.len() == 0 {
                None
            } else {
                Some(out@[out.len() - 1])
            }),
        decreases stream.remaining(),
    {
        let Some(next) = stream.next_boundary() else {
            proof {
                if out.len() < limit && boundary_at(starts@, end, limit as nat) is Some {
                    lemma_boundary_order(starts@, end, out.len() as nat, limit as nat);
                }
            }
            return Some(out);
        };
        if out.len() >= limit {
            return None;
        }
        out.push(next);
    }
}

/// K25: a step never stands still and never exceeds the largest delta a signed reader accepts.
pub proof fn lemma_boundary_step(starts: Seq<u64>, end: u64, prev: u64)
    ensures
        boundary_after(starts, end, Some(prev)) matches Some(next) ==> prev < next && next - prev
            <= i32::MAX && next <= next_target(starts, end, prev),
        boundary_after(starts, end, Some(prev)) is None <==> next_target(starts, end, prev) <= prev,
{
}

/// With ordered boundaries a hold aims at the nearest later start and never past the end.
proof fn lemma_target_ordered(starts: Seq<u64>, end: u64, prev: u64)
    requires
        ordered_boundaries(starts, end),
        prev <= end,
    ensures
        prev <= next_target(starts, end, prev) <= end,
        next_target(starts, end, prev) == prev <==> prev == end,
        forall|j: int|
            0 <= j < starts.len() && starts[j] > prev ==> next_target(starts, end, prev)
                <= #[trigger] starts[j],
{
    lemma_first_after_is_first(starts, prev, 0);
}

/// Boundaries strictly increase, and nothing follows the end of the stream.
pub proof fn lemma_boundary_order(starts: Seq<u64>, end: u64, i: nat, j: nat)
    requires
        i < j,
        boundary_at(starts, end, j) is Some,
    ensures
        boundary_at(starts, end, i) is Some,
        boundary_at(starts, end, i)->Some_0 < boundary_at(starts, end, j)->Some_0,
    decreases j - i,
{
    if i + 1 < j {
        lemma_boundary_order(starts, end, i, (j - 1) as nat);
    }
}

proof fn lemma_reach_out(starts: Seq<u64>, end: u64, n: nat, p: u64) -> (m: nat)
    requires
        ordered_boundaries(starts, end),
        boundary_at(starts, end, n) == Some(p),
        p <= end,
    ensures
        n <= m,
        boundary_at(starts, end, m) == Some(end),
        boundary_at(starts, end, m + 1) is None,
    decreases end - p,
{
    lemma_target_ordered(starts, end, p);
    if p == end {
        n
    } else {
        let q = boundary_after(starts, end, Some(p))->Some_0;
        lemma_reach_out(starts, end, n + 1, q)
    }
}

/// K25: for ordered boundaries the stream ends, and its last boundary is exactly OUT.
pub proof fn lemma_boundaries_reach_out(starts: Seq<u64>, end: u64) -> (m: nat)
    requires
        ordered_boundaries(starts, end),
    ensures
        boundary_at(starts, end, m) == Some(end),
        boundary_at(starts, end, m + 1) is None,
{
    lemma_reach_out(starts, end, 0, 0)
}

proof fn lemma_visit(starts: Seq<u64>, end: u64, j: int, n: nat, p: u64) -> (m: nat)
    requires
        ordered_boundaries(starts, end),
        0 <= j < starts.len(),
        boundary_at(starts, end, n) == Some(p),
        p <= starts[j],
    ensures
        boundary_at(starts, end, m) == Some(starts[j]),
    decreases starts[j] - p,
{
    if p == starts[j] {
        n
    } else {
        lemma_target_ordered(starts, end, p);
        let q = boundary_after(starts, end, Some(p))->Some_0;
        lemma_visit(starts, end, j, n + 1, q)
    }
}

/// K25: every picture and gesture start is a boundary, so no sample straddles one.
pub proof fn lemma_boundaries_visit_start(starts: Seq<u64>, end: u64, j: int) -> (m: nat)
    requires
        ordered_boundaries(starts, end),
        0 <= j < starts.len(),
    ensures
        boundary_at(starts, end, m) == Some(starts[j]),
{
    lemma_visit(starts, end, j, 0, 0)
}

/// `v` lists every boundary of the overlay track, in order and up to its end.
pub open spec fn is_schedule(starts: Seq<u64>, end: u64, v: Seq<u64>) -> bool {
    &&& forall|i: int|
        0 <= i < v.len() ==> boundary_at(starts, end, i as nat) == Some(#[trigger] v[i])
    &&& boundary_at(starts, end, v.len()) is None
}

proof fn lemma_schedule_ends_at_out(starts: Seq<u64>, end: u64, v: Seq<u64>)
    requires
        ordered_boundaries(starts, end),
        is_schedule(starts, end, v),
    ensures
        v.len() >= 1,
        v[0] == 0,
        v[v.len() - 1] == end,
{
    let n = v.len();
    let m = lemma_boundaries_reach_out(starts, end);
    if m > n {
        lemma_boundary_order(starts, end, n, m);
    }
    if m + 1 < n {
        assert(boundary_at(starts, end, (m + 1) as nat) == Some(v[m as int + 1]));
    }
    assert(boundary_at(starts, end, m) == Some(v[m as int]));
    assert(boundary_at(starts, end, 0) == Some(v[0]));
}

proof fn lemma_schedule_step(starts: Seq<u64>, end: u64, v: Seq<u64>, i: int)
    requires
        is_schedule(starts, end, v),
        0 < i < v.len(),
    ensures
        v[i - 1] < v[i],
        v[i] - v[i - 1] <= i32::MAX,
        Some(v[i]) == boundary_after(starts, end, Some(v[i - 1])),
{
    assert(boundary_at(starts, end, (i - 1) as nat) == Some(v[i - 1]));
    assert(boundary_at(starts, end, i as nat) == Some(v[i]));
    lemma_boundary_step(starts, end, v[i - 1]);
}

proof fn lemma_schedule_contains(starts: Seq<u64>, end: u64, v: Seq<u64>, j: int)
    requires
        ordered_boundaries(starts, end),
        is_schedule(starts, end, v),
        0 <= j < starts.len(),
    ensures
        v.contains(starts[j]),
{
    let n = v.len();
    let k = lemma_boundaries_visit_start(starts, end, j);
    if k > n {
        lemma_boundary_order(starts, end, n, k);
    }
    assert(boundary_at(starts, end, k) == Some(v[k as int]));
    assert(v[k as int] == starts[j]);
}

proof fn lemma_schedule_no_straddle(starts: Seq<u64>, end: u64, v: Seq<u64>, i: int, j: int)
    requires
        ordered_boundaries(starts, end),
        is_schedule(starts, end, v),
        0 < i < v.len(),
        0 <= j < starts.len(),
    ensures
        !(v[i - 1] < starts[j] < v[i]),
{
    lemma_schedule_step(starts, end, v, i);
    assert(boundary_at(starts, end, i as nat) == Some(v[i]));
    let m = lemma_boundaries_reach_out(starts, end);
    if (i as nat) < m {
        lemma_boundary_order(starts, end, i as nat, m);
    } else if (i as nat) > m + 1 {
        lemma_boundary_order(starts, end, (m + 1) as nat, i as nat);
    }
    assert(v[i] <= end);
    lemma_target_ordered(starts, end, v[i - 1]);
    lemma_boundary_step(starts, end, v[i - 1]);
}

/// Sum of the sample durations written between consecutive boundaries.
pub open spec fn step_sum(v: Seq<u64>) -> int
    decreases v.len(),
{
    if v.len() <= 1 {
        0
    } else {
        step_sum(v.drop_last()) + (v.last() - v[v.len() - 2])
    }
}

proof fn lemma_step_sum(v: Seq<u64>)
    requires
        v.len() >= 1,
    ensures
        step_sum(v) == v.last() - v[0],
    decreases v.len(),
{
    if v.len() > 1 {
        lemma_step_sum(v.drop_last());
    }
}

fn signed_difference(stamp: i64, origin: i64) -> (d: i64)
    ensures
        d == vstd::math::min(i64::MAX as int, vstd::math::max(i64::MIN as int, stamp - origin)),
{
    match stamp.checked_sub(origin) {
        Some(d) => d,
        None if stamp < origin => i64::MIN,
        None => i64::MAX,
    }
}

pub open spec fn normalized_entry(raw: Seq<i64>, i: int) -> int
    decreases i,
{
    if i <= 0 {
        0
    } else {
        vstd::math::min(
            i64::MAX - (raw.len() - i),
            vstd::math::max(normalized_entry(raw, i - 1) + 1, raw[i] - raw[0]),
        )
    }
}

/// Whether the viewport wire format carries an explicit timestamp table.
pub fn viewport_table_fits(count: usize) -> (fits: bool)
    ensures
        fits == (count <= 100_000),
{
    count <= 100_000
}

/// Normalize an owned sample table in place and reserve one nanosecond for its exclusive end.
pub fn normalized_timestamps(mut stamps: Vec<i64>) -> (table: Vec<i64>)
    ensures
        table.len() == (if stamps.len() <= i64::MAX {
            stamps.len()
        } else {
            0
        }),
        table.len() > 0 ==> table@[0] == 0,
        forall|j: int|
            0 <= j < table.len() ==> 0 <= #[trigger] table@[j] <= i64::MAX - (table.len() - j),
        forall|j: int, k: int| 0 <= j < k < table.len() ==> table@[j] < table@[k],
        forall|j: int|
            0 <= j < table.len() ==> #[trigger] table@[j] == normalized_entry(stamps@, j),
{
    let Ok(count) = i64::try_from(stamps.len()) else {
        return Vec::new();
    };
    if stamps.is_empty() {
        return stamps;
    }
    let ghost raw = stamps@;
    let origin = stamps[0];
    stamps[0] = 0;
    let mut prev = 0i64;
    let mut i = 1usize;
    let mut remaining = count - 1;
    while i < stamps.len()
        invariant
            stamps.len() == raw.len() <= i64::MAX,
            1 <= i <= stamps.len(),
            origin == raw[0],
            remaining == stamps.len() - i,
            stamps@[0] == 0,
            prev == stamps@[i - 1],
            forall|j: int| i <= j < stamps.len() ==> #[trigger] stamps@[j] == raw[j],
            forall|j: int|
                0 <= j < i ==> 0 <= #[trigger] stamps@[j] <= i64::MAX - (stamps.len() - j),
            forall|j: int, k: int| 0 <= j < k < i ==> stamps@[j] < stamps@[k],
            forall|j: int| 0 <= j < i ==> #[trigger] stamps@[j] == normalized_entry(raw, j),
        decreases stamps.len() - i,
    {
        let stamp = signed_difference(stamps[i], origin);
        let next = stamp.max(prev + 1).min(i64::MAX - remaining);
        let ghost before = stamps@;
        stamps[i] = next;
        proof {
            assert forall|a: int, b: int| 0 <= a < b <= i implies stamps@[a] < stamps@[b] by {
                if b == i && a < i - 1 {
                    assert(before[a] < before[i - 1]);
                }
            }
            assert(before[i - 1] == normalized_entry(raw, i - 1));
            assert(next == normalized_entry(raw, i as int));
        }
        prev = next;
        i += 1;
        remaining -= 1;
    }
    stamps
}

pub open spec fn tail_duration(s: Seq<i64>, last: Option<i64>, fallback: i64) -> int {
    if last is Some && last->Some_0 > 0 {
        last->Some_0 as int
    } else if s.len() >= 2 {
        vstd::math::min(i64::MAX as int, vstd::math::max(1, s.last() - s[s.len() - 2]))
    } else {
        vstd::math::max(1, fallback as int)
    }
}

/// Exclusive end using a positive explicit tail, preceding interval or single-frame fallback.
pub fn end_ns(pts: &[i64], last_duration: Option<i64>, fallback: i64) -> (r: i64)
    ensures
        r == (if pts.len() == 0 {
            0
        } else {
            vstd::math::min(
                i64::MAX as int,
                pts@.last() + tail_duration(pts@, last_duration, fallback),
            )
        }),
{
    let n = pts.len();
    if n == 0 {
        return 0;
    }
    let last = pts[n - 1];
    let duration = match last_duration {
        Some(d) if d > 0 => d,
        _ if n > 1 => signed_difference(last, pts[n - 2]).max(1),
        _ => fallback.max(1),
    };
    last.checked_add(duration).unwrap_or(i64::MAX)
}

/// Binary search on a projected table without copying playback metadata.
/// For a partitioned predicate, the returned cut separates accepted and rejected elements.
fn partition_point<F: Fn(usize) -> bool>(n: usize, accepts: F) -> (cut: usize)
    requires
        forall|i: usize| i < n ==> call_requires(accepts, (i,)),
        forall|i: usize|
            i < n ==> !(call_ensures(accepts, (i,), false) && call_ensures(accepts, (i,), true)),
    ensures
        cut <= n,
        cut > 0 ==> call_ensures(accepts, ((cut - 1) as usize,), true),
        cut < n ==> call_ensures(accepts, (cut,), false),
{
    if n == 0 {
        return 0;
    }
    // Preserve slice::partition_point's probe order, including for legacy unordered tables.

    let mut base = 0usize;
    let mut width = n;
    let ghost mut rejected = n as int;
    while width > 1
        invariant
            1 <= width,
            base + width <= n,
            base + width - 1 <= rejected <= base + width,
            rejected < n ==> call_ensures(accepts, (rejected as usize,), false),
            base > 0 ==> call_ensures(accepts, (base,), true),
            forall|i: usize| i < n ==> call_requires(accepts, (i,)),
        decreases width,
    {
        let half = width / 2;
        let mid = base + half;
        let accepted = accepts(mid);
        proof {
            if !accepted {
                rejected = mid as int;
            }
        }
        if accepted {
            base = mid;
        }
        width -= half;
    }
    if accepts(base) {
        base + 1
    } else {
        base
    }
}

pub open spec fn selected(s: Seq<i64>, t: i64, inclusive: bool, frame: Option<usize>) -> bool {
    match frame {
        None => s.len() == 0,
        Some(k) => {
            &&& k < s.len()
            &&& (k == 0 || (if inclusive {
                s[k as int] <= t
            } else {
                s[k as int] < t
            }))
            &&& (k + 1 < s.len() ==> (if inclusive {
                s[k + 1] > t
            } else {
                s[k + 1] >= t
            }))
        },
    }
}

/// Turn a boundary cut into the preceding frame, clamping requests before the first sample.
pub fn preceding_frame(n: usize, cut: usize) -> (r: Option<usize>)
    requires
        cut <= n,
    ensures
        r == (if n == 0 {
            None
        } else {
            Some(vstd::math::max(0, cut - 1) as usize)
        }),
{
    if n == 0 {
        None
    } else {
        Some(cut.saturating_sub(1))
    }
}

/// Displayed-frame lookup over a projection, so seeking in a track takes logarithmic time.
pub fn display_cut<F: Fn(usize) -> i64 + Copy>(n: usize, time: i64, pts: F) -> (cut: usize)
    requires
        forall|i: usize| i < n ==> call_requires(pts, (i,)),
        forall|i: usize, p: i64, q: i64|
            i < n && call_ensures(pts, (i,), p) && call_ensures(pts, (i,), q) ==> p == q,
    ensures
        cut <= n,
        cut > 0 ==> (exists|p: i64| #[trigger]
            call_ensures(pts, ((cut - 1) as usize,), p) && p <= time),
        cut < n ==> (exists|p: i64| #[trigger] call_ensures(pts, (cut,), p) && p > time),
{
    let accepts = |i: usize| -> (b: bool)
        requires
            i < n,
        ensures
            exists|p: i64| #[trigger] call_ensures(pts, (i,), p) && b == (p <= time),
        { pts(i) <= time };
    let cut = partition_point(n, accepts);
    proof {
        if cut > 0 {
            assert(call_ensures(accepts, ((cut - 1) as usize,), true));
        }
        if cut < n {
            assert(call_ensures(accepts, (cut,), false));
        }
    }
    cut
}

/// Displayed frame at a media time, with equality assigned to the new frame.
pub fn frame_at_time_ns(pts: &[i64], time: i64) -> (r: Option<usize>)
    ensures
        sorted(pts@) ==> selected(pts@, time, true, r),
{
    let cut = display_cut(
        pts.len(),
        time,
        |i: usize| -> (p: i64)
            requires
                i < pts.len(),
            ensures
                p == pts@[i as int],
            { pts[i] },
    );
    preceding_frame(pts.len(), cut)
}

pub open spec fn sorted(s: Seq<i64>) -> bool {
    forall|i: int, j: int| 0 <= i < j < s.len() ==> s[i] <= s[j]
}

/// Inclusive OUT frame at a right boundary, with equality assigned to the preceding frame.
pub fn out_frame(pts: &[i64], time: i64) -> (r: Option<usize>)
    ensures
        sorted(pts@) ==> selected(pts@, time, false, r),
{
    let cut = partition_point(
        pts.len(),
        |i: usize| -> (b: bool)
            requires
                i < pts.len(),
            ensures
                b == (pts@[i as int] < time),
            { pts[i] < time },
    );
    preceding_frame(pts.len(), cut)
}

/// Exclusive right boundary of an inclusive OUT frame.
pub fn out_time(pts: &[i64], end: i64, index: usize) -> (r: i64)
    ensures
        r == (if index + 1 < pts.len() {
            pts@[index + 1]
        } else {
            end
        }),
{
    if index < pts.len().saturating_sub(1) {
        pts[index + 1]
    } else {
        end
    }
}

/// A later media time cannot display an earlier frame on an ordered track.
pub proof fn lemma_display_monotone(s: Seq<i64>, t: i64, u: i64, i: usize, j: usize)
    requires
        sorted(s),
        t <= u,
        selected(s, t, true, Some(i)),
        selected(s, u, true, Some(j)),
    ensures
        i <= j,
{
    if j < i && j + 1 < i {
        assert(s[j + 1] <= s[i as int]);
    }
}

/// Selecting the exclusive end of a frame as OUT recovers its inclusive index.
pub proof fn lemma_out_round_trip(s: Seq<i64>, end: i64, index: usize, frame: Option<usize>)
    requires
        index < s.len(),
        s.last() < end,
        forall|i: int, j: int| 0 <= i < j < s.len() ==> s[i] < s[j],
        selected(
            s,
            if index + 1 < s.len() {
                s[index + 1]
            } else {
                end
            },
            false,
            frame,
        ),
    ensures
        frame == Some(index),
{
    if let Some(k) = frame {
        if k < index && k + 1 < index + 1 && index + 1 < s.len() {
            assert(s[k + 1] < s[index + 1]);
        }
        if index + 1 < k {
            assert(s[index + 1] < s[k as int]);
        }
        if k + 1 < s.len() - 1 {
            assert(s[k + 1] < s.last());
        }
    }
}

pub open spec fn track_ok(s: Seq<u64>, end: u64) -> bool {
    &&& s.len() > 0 && s[0] == 0 && s.last() < end
    &&& forall|i: int, j: int| 0 <= i < j < s.len() ==> s[i] < s[j]
}

fn valid_track(pts: &[u64], end: u64) -> (ok: bool)
    ensures
        ok == track_ok(pts@, end),
{
    let n = pts.len();
    if n == 0 || pts[0] != 0 || pts[n - 1] >= end {
        return false;
    }
    let mut j = 1usize;
    while j < n
        invariant
            1 <= j <= n == pts.len(),
            pts@[0] == 0,
            pts@.last() < end,
            forall|a: int, b: int| 0 <= a < b < j ==> pts@[a] < pts@[b],
        decreases n - j,
    {
        if pts[j - 1] >= pts[j] {
            return false;
        }
        j += 1;
    }
    true
}

/// Source picture on screen at `time`: the last one starting at or before it, else the first.
pub fn picture_at(pts: &[u64], time: u64) -> (r: Option<usize>)
    ensures
        r is None <==> pts.len() == 0,
        r matches Some(k) ==> {
            &&& k < pts.len()
            &&& (forall|i: int, j: int| 0 <= i < j < pts.len() ==> pts@[i] <= pts@[j]) ==> {
                &&& (k == 0 || pts@[k as int] <= time)
                &&& (k + 1 < pts.len() ==> time < pts@[k + 1])
            }
        },
{
    let cut = partition_point(
        pts.len(),
        |i: usize| -> (b: bool)
            requires
                i < pts.len(),
            ensures
                b == (pts@[i as int] <= time),
            { pts[i] <= time },
    );
    preceding_frame(pts.len(), cut)
}

/// Total of the durations. Its definition stays hidden behind `ns_sum_none` and
/// `ns_sum_push`, so proofs reason about totals without unfolding the fold.
#[verifier::opaque]
pub open spec fn ns_sum(s: Seq<u64>) -> int {
    s.fold_left(0int, |a: int, d: u64| a + d)
}

proof fn ns_sum_none(s: Seq<u64>)
    requires
        s.len() == 0,
    ensures
        ns_sum(s) == 0,
{
    reveal(ns_sum);
}

proof fn ns_sum_push(s: Seq<u64>, d: u64)
    ensures
        ns_sum(s.push(d)) == ns_sum(s) + d,
{
    reveal(ns_sum);
    assert(s.push(d).drop_last() =~= s);
}

pub open spec fn right_edge(s: Seq<u64>, end: u64, k: int) -> int {
    if k + 1 < s.len() {
        s[k + 1] as int
    } else {
        end as int
    }
}

pub open spec fn clipped_end(s: Seq<u64>, end: u64, stop: u64, k: int) -> int {
    vstd::math::min(right_edge(s, end, k), stop as int)
}

/// Locate the output frame containing an arbitrary time in the selected interval.
proof fn prefix_frame(ds: Seq<u64>, n: int, time: int) -> (i: int)
    requires
        0 <= n <= ds.len(),
        0 <= time < ns_sum(ds.take(n)),
    ensures
        0 <= i < n,
        ns_sum(ds.take(i)) <= time < ns_sum(ds.take(i + 1)),
    decreases n,
{
    ns_sum_none(ds.take(0));
    if time < ns_sum(ds.take(n - 1)) {
        prefix_frame(ds, n - 1, time)
    } else {
        n - 1
    }
}

pub open spec fn same_picture(
    s: Seq<u64>,
    end: u64,
    start: u64,
    first: usize,
    ds: Seq<u64>,
    t: int,
) -> bool {
    exists|i: int|
        {
            &&& 0 <= i < ds.len()
            &&& #[trigger] ns_sum(ds.take(i)) <= t < ns_sum(ds.take(i + 1))
            &&& s[first + i] <= start + t < right_edge(s, end, first + i)
        }
}

/// Selected length of source frame `k`: its display interval cut to `[start, stop)`.
pub open spec fn clip_len(s: Seq<u64>, end: u64, start: u64, stop: u64, k: int) -> int {
    clipped_end(s, end, stop, k) - vstd::math::max(start as int, s[k] as int)
}

/// Every frame between the first and last selected one keeps a positive part of the window.
proof fn lemma_clip_positive(
    s: Seq<u64>,
    end: u64,
    start: u64,
    stop: u64,
    first: int,
    last: int,
    k: int,
)
    requires
        track_ok(s, end),
        start < stop,
        0 <= first <= k <= last < s.len(),
        start < right_edge(s, end, first),
        s[last] < stop,
    ensures
        clip_len(s, end, start, stop, k) > 0,
{
    if first < k {
        assert(s[first + 1] <= s[k]);
    }
    if k < last {
        assert(s[k] < s[last]);
    }
}

/// The selected lengths add up to the distance from IN to each clipped right edge.
proof fn lemma_clip_prefix(
    s: Seq<u64>,
    end: u64,
    start: u64,
    stop: u64,
    first: int,
    ds: Seq<u64>,
    n: int,
)
    requires
        track_ok(s, end),
        start < stop,
        0 <= first,
        0 <= n <= ds.len(),
        first + n <= s.len(),
        n > 0 ==> s[first] <= start < right_edge(s, end, first) && s[first + n - 1] < stop,
        forall|i: int| 0 <= i < n ==> #[trigger] ds[i] == clip_len(s, end, start, stop, first + i),
    ensures
        ns_sum(ds.take(n)) == (if n == 0 {
            0
        } else {
            clipped_end(s, end, stop, first + n - 1) - start
        }),
    decreases n,
{
    if n == 0 {
        ns_sum_none(ds.take(0));
    } else {
        if n > 1 {
            assert(s[first + n - 2] < s[first + n - 1]);
            if n > 2 {
                assert(s[first + 1] < s[first + n - 1]);
            }
        }
        lemma_clip_prefix(s, end, start, stop, first, ds, n - 1);
        ns_prefix_step(ds, n - 1);
        assert(ds[n - 1] == clip_len(s, end, start, stop, first + n - 1));
    }
}

/// At relative time `t` the output shows the source frame that is on screen at `start + t`.
proof fn lemma_trim_picture_at(
    s: Seq<u64>,
    end: u64,
    start: u64,
    stop: u64,
    first: usize,
    last: usize,
    ds: Seq<u64>,
    t: int,
)
    requires
        track_ok(s, end),
        start < stop <= end,
        first <= last < s.len(),
        s[first as int] <= start < right_edge(s, end, first as int),
        s[last as int] < stop <= right_edge(s, end, last as int),
        ds.len() == last - first + 1,
        forall|i: int|
            0 <= i < ds.len() ==> #[trigger] ds[i] == clip_len(s, end, start, stop, first + i),
        0 <= t < stop - start,
    ensures
        same_picture(s, end, start, first, ds, t),
{
    let n = ds.len() as int;
    assert(ds.take(n) =~= ds);
    lemma_clip_prefix(s, end, start, stop, first as int, ds, n);
    let i = prefix_frame(ds, n, t);
    if first + i < last {
        assert(s[first + i] < s[last as int]);
        assert(s[first + i + 1] <= s[last as int]);
    }
    lemma_clip_prefix(s, end, start, stop, first as int, ds, i);
    lemma_clip_prefix(s, end, start, stop, first as int, ds, i + 1);
    assert(ns_sum(ds.take(i)) <= t < ns_sum(ds.take(i + 1)));
    assert(s[first + i] <= start + t < right_edge(s, end, first + i));
}

/// K13 for the lengths chosen by `trim_intervals`: positive parts whose running total is the
/// distance from IN to each clipped right edge.
proof fn lemma_trim_part(
    s: Seq<u64>,
    end: u64,
    start: u64,
    stop: u64,
    first: usize,
    last: usize,
    ds: Seq<u64>,
    i: int,
)
    requires
        track_ok(s, end),
        start < stop <= end,
        first <= last < s.len(),
        s[first as int] <= start < right_edge(s, end, first as int),
        s[last as int] < stop <= right_edge(s, end, last as int),
        ds.len() == last - first + 1,
        forall|j: int|
            0 <= j < ds.len() ==> #[trigger] ds[j] == clip_len(s, end, start, stop, first + j),
        0 <= i < ds.len(),
    ensures
        ds[i] > 0,
        ns_sum(ds.take(i + 1)) == clipped_end(s, end, stop, first + i) - start,
{
    lemma_clip_positive(s, end, start, stop, first as int, last as int, first + i);
    if first + i < last {
        assert(s[first + i] < s[last as int]);
    }
    lemma_clip_prefix(s, end, start, stop, first as int, ds, i + 1);
}

/// Combine the per-frame intersection lengths into the public trim guarantees.
proof fn lemma_trim_durations(
    pts: Seq<u64>,
    end: u64,
    start: u64,
    stop: u64,
    first: usize,
    last: usize,
    ds: Seq<u64>,
)
    requires
        track_ok(pts, end),
        start < stop <= end,
        first <= last < pts.len(),
        pts[first as int] <= start < right_edge(pts, end, first as int),
        pts[last as int] < stop <= right_edge(pts, end, last as int),
        ds.len() == last - first + 1,
        forall|i: int|
            0 <= i < ds.len() ==> #[trigger] ds[i] == clip_len(pts, end, start, stop, first + i),
    ensures
        ns_sum(ds) == stop - start,
        forall|t: int| 0 <= t < stop - start ==> same_picture(pts, end, start, first, ds, t),
        forall|i: int| 0 <= i < ds.len() ==> {
            &&& #[trigger] ds[i] > 0
            &&& ds[i] == clip_len(pts, end, start, stop, first + i)
            &&& ns_sum(ds.take(i + 1)) == clipped_end(pts, end, stop, first + i) - start
        },
{
    let n = ds.len() as int;
    assert(ds.take(n) =~= ds);
    lemma_trim_part(pts, end, start, stop, first, last, ds, n - 1);
    assert forall|t: int| 0 <= t < stop - start implies same_picture(
        pts,
        end,
        start,
        first,
        ds,
        t,
    ) by {
        lemma_trim_picture_at(pts, end, start, stop, first, last, ds, t);
    }
    assert forall|i: int| 0 <= i < n implies {
        &&& #[trigger] ds[i] > 0
        &&& ns_sum(ds.take(i + 1)) == clipped_end(pts, end, stop, first + i) - start
    } by {
        lemma_trim_part(pts, end, start, stop, first, last, ds, i);
    }
}

/// The half-open window intersects precisely the returned consecutive source frames.
///
/// # Errors
/// Rejects an invalid track before checking the selection bounds.
pub fn trim_intervals(pts: &[u64], end: u64, start: u64, stop: u64) -> (r: Result<
    (usize, usize, Vec<u64>),
    &'static str,
>)
    ensures
        r is Ok <==> track_ok(pts@, end) && start < stop <= end,
        r matches Ok((first, last, ds)) ==> {
            &&& first <= last < pts.len()
            &&& pts@[first as int] <= start < right_edge(pts@, end, first as int)
            &&& pts@[last as int] < stop <= right_edge(pts@, end, last as int)
            &&& ds.len() == last - first + 1
            &&& ns_sum(ds@) == stop - start
            &&& forall|t: int|
                0 <= t < stop - start ==> same_picture(pts@, end, start, first, ds@, t)
            &&& forall|i: int|
                0 <= i < ds.len() ==> {
                    let k = first + i;
                    &&& #[trigger] ds@[i] > 0
                    &&& ds@[i] == clipped_end(pts@, end, stop, k) - vstd::math::max(
                        start as int,
                        pts@[k] as int,
                    )
                    &&& ns_sum(ds@.take(i + 1)) == clipped_end(pts@, end, stop, k) - start
                }
        },
{
    if !valid_track(pts, end) {
        return Err("expected strictly increasing sample starts from zero before track end");
    }
    if start >= stop || stop > end {
        return Err("expected 0 <= in_time_ns < out_time_ns <= duration_ns");
    }
    let left = partition_point(
        pts.len(),
        |i: usize| -> (b: bool)
            requires
                i < pts.len(),
            ensures
                b == (pts@[i as int] <= start),
            { pts[i] <= start },
    );
    let right = partition_point(
        pts.len(),
        |i: usize| -> (b: bool)
            requires
                i < pts.len(),
            ensures
                b == (pts@[i as int] < stop),
            { pts[i] < stop },
    );
    let first = left - 1;
    let last = right - 1;
    let mut k = first;
    let mut ds = Vec::with_capacity(right - first);
    while k < right
        invariant
            track_ok(pts@, end),
            start < stop <= end,
            first <= k <= right <= pts.len(),
            right == last + 1,
            pts@[first as int] <= start < right_edge(pts@, end, first as int),
            pts@[last as int] < stop <= right_edge(pts@, end, last as int),
            ds.len() == k - first,
            forall|i: int|
                0 <= i < ds.len() ==> #[trigger] ds@[i] == clip_len(
                    pts@,
                    end,
                    start,
                    stop,
                    first + i,
                ),
        decreases right - k,
    {
        proof {
            lemma_clip_positive(pts@, end, start, stop, first as int, last as int, k as int);
        }
        let boundary = if k + 1 < pts.len() {
            pts[k + 1]
        } else {
            end
        };
        let duration = boundary.min(stop) - pts[k].max(start);
        ds.push(duration);
        k += 1;
    }
    proof {
        lemma_trim_durations(pts@, end, start, stop, first, last, ds@);
    }
    Ok((first, last, ds))
}

proof fn ns_prefix_step(s: Seq<u64>, i: int)
    requires
        0 <= i < s.len(),
    ensures
        ns_sum(s.take(i + 1)) == ns_sum(s.take(i)) + s[i],
{
    assert(s.take(i + 1) =~= s.take(i).push(s[i]));
    ns_sum_push(s.take(i), s[i]);
}

proof fn ns_prefix_le_total(s: Seq<u64>, i: int, n: int)
    requires
        0 <= i <= n <= s.len(),
    ensures
        ns_sum(s.take(i)) <= ns_sum(s.take(n)),
    decreases n - i,
{
    if i < n {
        ns_prefix_le_total(s, i, n - 1);
        ns_prefix_step(s, n - 1);
    }
}

pub open spec fn rounded(ns: int, scale: u32) -> int {
    (ns * scale + 500_000_000) / 1_000_000_000
}

fn rounded_ticks(ns: u64, scale: u32) -> (t: u128)
    ensures
        t == rounded(ns as int, scale),
{
    proof {
        vstd::arithmetic::mul::lemma_mul_upper_bound(
            ns as int,
            u64::MAX as int,
            scale as int,
            u32::MAX as int,
        );
    }
    (u128::from(ns) * u128::from(scale) + 500_000_000) / 1_000_000_000
}


// A discontinuity starts a new contiguous run. Inside one run the deltas telescope:
// every packet boundary is the original elapsed time rounded once.
pub open spec fn run_origin(p: Seq<i64>, i: int) -> int
    decreases i,
{
    if i <= 0 || p[i] <= p[i - 1] { p[i] as int } else { run_origin(p, i - 1) }
}

pub open spec fn save_tail(last: Option<u32>, default: u32) -> u32 {
    match last { Some(value) => value, None => default }
}

pub open spec fn save_delta(p: Seq<i64>, i: int, scale: u32, factor: u32, default: u32, tail: u32) -> int {
    if i + 1 == p.len() {
        tail * factor
    } else if p[i + 1] <= p[i] {
        default * factor
    } else {
        let origin = run_origin(p, i);
        rounded(p[i + 1] - origin, scale) - rounded(p[i] - origin, scale)
    }
}

/// Signed PTS step between adjacent packets `j - 1` and `j`.
pub open spec fn save_step_ns(p: Seq<i64>, j: int) -> int {
    p[j] - p[j - 1]
}

/// Every positive PTS step spans at least one tick of `scale`.
pub open spec fn save_gaps_resolved(p: Seq<i64>, scale: int) -> bool {
    forall|j: int| 0 < j < p.len() && #[trigger] save_step_ns(p, j) > 0
        ==> save_step_ns(p, j) * scale >= 1_000_000_000
}

/// `scale` is `source` doubled zero or more times.
pub open spec fn save_doubled(source: int, scale: int) -> bool
    decreases scale,
{
    scale == source || (scale > source > 0 && scale % 2 == 0 && save_doubled(source, scale / 2))
}

/// The save clock is the first doubling of the source clock that resolves every positive
/// step. A track whose steps the source clock already resolves keeps the source clock.
pub open spec fn save_scale(p: Seq<i64>, source: u32, scale: u32) -> bool {
    &&& save_doubled(source as int, scale as int)
    &&& save_gaps_resolved(p, scale as int)
    &&& (scale == source || !save_gaps_resolved(p, scale as int / 2))
}

fn forward_ns(start: i64, end: i64) -> (r: u64)
    requires start <= end,
    ensures r == end - start,
{
    u64::try_from(i128::from(end) - i128::from(start)).unwrap_or(0)
}

fn widened_product(a: u32, b: u64) -> (r: u128)
    ensures r == a * b, a > 0 && b > 0 ==> r > 0,
{
    proof {
        vstd::arithmetic::mul::lemma_mul_upper_bound(a as int, u32::MAX as int, b as int, u64::MAX as int);
        if a > 0 { vstd::arithmetic::mul::lemma_mul_inequality(1, a as int, b as int); }
    }
    u128::from(a) * u128::from(b)
}

spec fn shortest_gap(p: Seq<i64>, n: int) -> int
    decreases n,
{
    if n <= 1 { 1_000_000_000 } else if p[n - 1] > p[n - 2] {
        vstd::math::min(shortest_gap(p, n - 1), p[n - 1] - p[n - 2])
    } else { shortest_gap(p, n - 1) }
}

proof fn lemma_shortest(p: Seq<i64>, n: int, j: int)
    requires 0 < j < n <= p.len(), p[j] > p[j - 1],
    ensures shortest_gap(p,n) <= p[j] - p[j - 1],
    decreases n - j,
{
    if j < n - 1 { lemma_shortest(p, n - 1, j); }
}

proof fn lemma_shortest_attained(p: Seq<i64>, n: int) -> (j: int)
    requires n <= p.len(), shortest_gap(p, n) != 1_000_000_000,
    ensures 0 < j < n, p[j] > p[j - 1], p[j] - p[j - 1] == shortest_gap(p, n),
    decreases n,
{
    if p[n - 1] > p[n - 2] && p[n - 1] - p[n - 2] <= shortest_gap(p, n - 1) {
        n - 1
    } else {
        lemma_shortest_attained(p, n - 1)
    }
}

fn shortest_positive_gap(pts: &[i64]) -> (r: u64)
    ensures 1 <= r <= 1_000_000_000,
        forall|j: int| 0 < j < pts.len() && #[trigger] pts@[j] > pts@[j - 1]
            ==> pts@[j] - pts@[j - 1] >= r,
        r != 1_000_000_000 ==> exists|j: int| 0 < j < pts.len() && #[trigger] pts@[j] > pts@[j - 1]
            && pts@[j] - pts@[j - 1] == r,
{
    let mut shortest = 1_000_000_000u64;
    let mut i = 1usize;
    while i < pts.len()
        invariant i >= 1, i <= pts.len() || i == 1, 1 <= shortest <= 1_000_000_000, shortest == shortest_gap(pts@, i as int),
        decreases pts.len() - i,
    {
        if pts[i] > pts[i - 1] {
            shortest = shortest.min(forward_ns(pts[i - 1], pts[i]));
        }
        i += 1;
    }
    assert forall|j: int| 0 < j < pts.len() && #[trigger] pts@[j] > pts@[j - 1]
        implies pts@[j] - pts@[j - 1] >= shortest by { lemma_shortest(pts@,i as int,j); }
    proof {
        if shortest != 1_000_000_000 {
            let j = lemma_shortest_attained(pts@, i as int);
            assert(0 < j < pts.len() && pts@[j] > pts@[j - 1] && pts@[j] - pts@[j - 1] == shortest);
        }
    }
    shortest
}

// Integer multiples preserve the duration of explicit holds in their original tick units.
fn save_clock(pts: &[i64], source: u32) -> (r: (u32, u32))
    requires source > 0,
    ensures
        r.0 == source * r.1, r.1 >= 1, r.0 >= source, r.0 == source || r.0 < 2_000_000_000,
        save_scale(pts@, source, r.0),
{
    let shortest = shortest_positive_gap(pts);
    let mut scale = source;
    let mut factor = 1u32;
    while widened_product(scale, shortest) < 1_000_000_000
        invariant
            shortest >= 1, shortest <= 1_000_000_000,
            factor >= 1, scale == source * factor, 1 <= factor <= scale,
            scale >= source, scale == source || scale < 2_000_000_000,
            source > 0, save_doubled(source as int, scale as int),
            scale == source || (scale / 2) * shortest < 1_000_000_000,
        decreases u32::MAX - scale,
    {
        proof {
            vstd::arithmetic::mul::lemma_mul_inequality(1, shortest as int, scale as int);
            assert(scale * shortest == shortest * scale) by (nonlinear_arith);
            assert(source * (factor * 2) == (source * factor) * 2) by (nonlinear_arith);
            assert((scale * 2) / 2 == scale);
        }
        scale *= 2;
        factor *= 2;
    }
    proof {
        assert forall|j: int| 0 < j < pts.len() && #[trigger] save_step_ns(pts@, j) > 0
            implies save_step_ns(pts@, j) * scale >= 1_000_000_000 by {
            vstd::arithmetic::mul::lemma_mul_is_commutative(scale as int, shortest as int);
            vstd::arithmetic::mul::lemma_mul_inequality(shortest as int, pts@[j] - pts@[j - 1], scale as int);
        }
        if scale != source {
            let half = scale as int / 2;
            assert(half >= 1);
            vstd::arithmetic::mul::lemma_mul_inequality(1, half, shortest as int);
            let j = choose|j: int| 0 < j < pts.len() && #[trigger] pts@[j] > pts@[j - 1]
                && pts@[j] - pts@[j - 1] == shortest;
            assert(save_step_ns(pts@, j) == shortest);
            assert(save_step_ns(pts@, j) * half == half * shortest) by (nonlinear_arith)
                requires save_step_ns(pts@, j) == shortest;
            assert(!save_gaps_resolved(pts@, half));
        }
    }
    (scale, factor)
}

/// Quantizing endpoints on the same run retains the fractional tick of the previous frame.
fn measured_delta(origin: i64, start: i64, end: i64, scale: u32) -> (r: u128)
    requires origin <= start < end, (end - start) * scale >= 1_000_000_000,
    ensures r > 0, r == rounded(end - origin, scale) - rounded(start - origin, scale),
{
    let a = forward_ns(origin, start);
    let b = forward_ns(origin, end);
    proof { lemma_rounded_step(a as int, end - start, scale); }
    rounded_ticks(b, scale) - rounded_ticks(a, scale)
}

/// Quantizes captured packet PTS while preserving the physical duration of the last hold.
///
/// The clock is `save_scale`: the source clock, doubled only until every positive step spans
/// one tick. A valid track is rejected only when a duration on that clock exceeds `i32::MAX`.
///
/// # Errors
/// Rejects an empty track, zero source scale or durations, and unrepresentable signed stts deltas.
pub fn quantize_save_pts(pts: &[i64], source: u32, default: u32, last: Option<u32>) -> (r: Result<(u32, Vec<u32>), &'static str>)
    ensures
        r is Err && pts.len() > 0 && source > 0 && default > 0 && last != Some(0u32)
            ==> exists|sc: u32, j: int| save_scale(pts@, source, sc) && 0 <= j < pts.len()
                && #[trigger] save_delta(pts@, j, sc, sc / source, default, save_tail(last, default)) > i32::MAX,
        r matches Ok((scale, ticks)) ==> {
            &&& pts.len() > 0 && source > 0 && default > 0 && last != Some(0u32)
            &&& scale >= source && scale % source == 0 && save_scale(pts@, source, scale)
            &&& ticks.len() == pts.len()
            &&& forall|j: int| 0 <= j < ticks.len() ==> {
                &&& 1 <= #[trigger] ticks@[j] <= i32::MAX
                &&& ticks@[j] == save_delta(pts@, j, scale, scale / source, default, save_tail(last, default))
            }
        },
{
    if pts.is_empty() || source == 0 || default == 0 || last == Some(0) {
        return Err("expected nonempty packets and positive timing");
    }
    let (scale, factor) = save_clock(pts, source);
    proof {
        vstd::arithmetic::mul::lemma_mul_is_commutative(source as int, factor as int);
        vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(scale as int, source as int, factor as int, 0);
    }
    let tail = last.unwrap_or(default);
    assert(tail == save_tail(last, default));
    match save_durations(pts, scale, factor, default, tail) {
        Ok(ticks) => Ok((scale, ticks)),
        Err(reason) => {
            proof {
                let j = choose|j: int| 0 <= j < pts.len() && #[trigger] save_delta(pts@, j, scale, factor, default, tail) > i32::MAX;
                assert(save_delta(pts@, j, scale, scale / source, default, save_tail(last, default)) > i32::MAX);
            }
            Err(reason)
        }
    }
}

/// One sample consumes either a measured gap or an explicit/default hold. The returned
/// origin is the first PTS of the run containing the following sample.
fn save_step(pts: &[i64], i: usize, origin: i64, scale: u32, factor: u32, default: u32, tail: u32) -> (r: (u128, i64))
    requires
        i < pts.len(), origin == run_origin(pts@, i as int), origin <= pts@[i as int],
        factor > 0, default > 0, tail > 0,
        i + 1 < pts.len() && pts@[i + 1] > pts@[i as int] ==> (pts@[i + 1] - pts@[i as int]) * scale >= 1_000_000_000,
    ensures
        r.0 >= 1, r.0 == save_delta(pts@, i as int, scale, factor, default, tail),
        i + 1 < pts.len() ==> r.1 == run_origin(pts@, i + 1) && r.1 <= pts@[i + 1],
{
    if i + 1 == pts.len() {
        (widened_product(tail, u64::from(factor)), origin)
    } else if pts[i + 1] <= pts[i] {
        (widened_product(default, u64::from(factor)), pts[i + 1])
    } else {
        (measured_delta(origin, pts[i], pts[i + 1], scale), origin)
    }
}

fn save_durations(pts: &[i64], scale: u32, factor: u32, default: u32, tail: u32) -> (r: Result<Vec<u32>, &'static str>)
    requires
        pts.len() > 0, default > 0, tail > 0, factor > 0,
        save_gaps_resolved(pts@, scale as int),
    ensures
        r is Err ==> exists|j: int| 0 <= j < pts.len() && #[trigger] save_delta(pts@, j, scale, factor, default, tail) > i32::MAX,
        r matches Ok(ticks) ==> ticks.len() == pts.len() && forall|j: int| 0 <= j < ticks.len()
            ==> 1 <= #[trigger] ticks@[j] <= i32::MAX && ticks@[j] == save_delta(pts@, j, scale, factor, default, tail),
{
    let mut origin = pts[0];
    let mut ticks = Vec::with_capacity(pts.len());
    let mut i = 0usize;
    while i < pts.len()
        invariant
            i <= pts.len(), ticks.len() == i,
            tail > 0, default > 0, factor >= 1,
            save_gaps_resolved(pts@, scale as int),
            i < pts.len() ==> origin == run_origin(pts@, i as int) && origin <= pts@[i as int],
            forall|j: int| 0 <= j < i ==> 1 <= #[trigger] ticks@[j] <= i32::MAX
                && ticks@[j] == save_delta(pts@, j, scale, factor, default, tail),
        decreases pts.len() - i,
    {
        proof {
            if i + 1 < pts.len() && pts@[i + 1] > pts@[i as int] {
                assert(save_step_ns(pts@, i + 1) == pts@[i + 1] - pts@[i as int]);
            }
        }
        let (duration, next_origin) = save_step(pts, i, origin, scale, factor, default, tail);
        origin = next_origin;
        if duration > 2_147_483_647 {
            assert(save_delta(pts@, i as int, scale, factor, default, tail) > i32::MAX);
            return Err("save sample duration exceeds signed stts limit");
        }
        ticks.push(u32::try_from(duration).unwrap_or(0));
        i += 1;
    }
    Ok(ticks)
}

/// The public contract exposes every adjacent delta as a difference of rounded boundaries.
pub proof fn example_save_cadence(p: &[i64], source: u32, default: u32, last: Option<u32>, r: Result<(u32, Vec<u32>), &'static str>)
    requires call_ensures(quantize_save_pts, (p, source, default, last), r),
    ensures r matches Ok((scale, ticks)) ==> forall|i: int| 0 <= i && i + 1 < p.len() && p@[i + 1] > p@[i]
        ==> #[trigger] ticks@[i] == rounded(p@[i + 1] - run_origin(p@, i), scale) - rounded(p@[i] - run_origin(p@, i), scale),
{}

/// In any increasing run, the prefix sum telescopes to the rounded boundary, independently
/// of the number of samples. The run may follow an earlier PTS discontinuity.
pub proof fn lemma_save_prefix(p: Seq<i64>, ticks: Seq<u32>, scale: u32, factor: u32, default: u32, tail: u32, start: int, end: int)
    requires
        0 <= start <= end < p.len() == ticks.len(),
        start == 0 || p[start] <= p[start - 1],
        forall|j: int| start < j <= end ==> #[trigger] p[j] > p[j - 1],
        forall|j: int| start <= j < end ==> #[trigger] ticks[j] == save_delta(p, j, scale, factor, default, tail),
    ensures
        run_origin(p, end) == p[start], p[end] >= p[start],
        tick_sum(ticks.subrange(start, end)) == rounded(p[end] - p[start], scale),
        -500_000_000 < 1_000_000_000 * tick_sum(ticks.subrange(start, end)) - (p[end] - p[start]) * scale <= 500_000_000,
    decreases end - start,
{
    if start == end {
        assert(rounded(0, scale) == 0);
        assert(ticks.subrange(start, end) =~= Seq::<u32>::empty());
    } else {
        lemma_save_prefix(p, ticks, scale, factor, default, tail, start, end - 1);
        assert(ticks.subrange(start, end).drop_last() =~= ticks.subrange(start, end - 1));
        assert(ticks.subrange(start, end).last() == ticks[end - 1]);
        assert(tick_sum(ticks.subrange(start, end)) == tick_sum(ticks.subrange(start, end - 1)) + ticks[end - 1]);
        assert(ticks[end - 1] == rounded(p[end] - p[start], scale) - rounded(p[end - 1] - p[start], scale));

    }
    lemma_rounded_half_tick(p[end] - p[start], scale);
}

/// Two doublings of one source clock are ordered by doubling: the smaller is at most half
/// of the larger.
proof fn lemma_save_doubled_ordered(source: int, a: int, b: int)
    requires save_doubled(source, a), save_doubled(source, b), a < b,
    ensures a <= b / 2, b % 2 == 0, save_doubled(source, b / 2),
    decreases a + b,
{
    assert(b > source > 0 && b % 2 == 0 && save_doubled(source, b / 2));
    if a > b / 2 {
        lemma_save_doubled_ordered(source, b / 2, a);
    }
}

/// The contract names one clock. Two clocks that both satisfy `save_scale` are equal, so the
/// clock of a rejected track is the clock an accepted track would have used.
pub proof fn lemma_save_scale_unique(p: Seq<i64>, source: u32, a: u32, b: u32)
    requires save_scale(p, source, a), save_scale(p, source, b),
    ensures a == b,
{
    if a != b {
        let (low, high) = if a < b { (a as int, b as int) } else { (b as int, a as int) };
        lemma_save_doubled_ordered(source as int, low, high);
        assert forall|j: int| 0 < j < p.len() && #[trigger] save_step_ns(p, j) > 0
            implies save_step_ns(p, j) * (high / 2) >= 1_000_000_000 by {
            vstd::arithmetic::mul::lemma_mul_inequality(low, high / 2, save_step_ns(p, j));
            vstd::arithmetic::mul::lemma_mul_is_commutative(low, save_step_ns(p, j));
            vstd::arithmetic::mul::lemma_mul_is_commutative(high / 2, save_step_ns(p, j));
        }
        assert(save_gaps_resolved(p, high / 2));
        assert(false);
    }
}

/// The clock is never raised further than the shortest positive step needs: it stays below
/// twice one tick per `gap` whenever every positive step is at least `gap` nanoseconds.
pub proof fn lemma_save_scale_bound(p: Seq<i64>, source: u32, scale: u32, gap: int)
    requires
        save_scale(p, source, scale), gap >= 1,
        forall|j: int| 0 < j < p.len() && #[trigger] save_step_ns(p, j) > 0 ==> save_step_ns(p, j) >= gap,
    ensures scale == source || scale * gap < 2_000_000_000,
{
    if scale != source {
        let half = scale as int / 2;
        assert(scale > source > 0 && scale % 2 == 0);
        let j = choose|j: int| 0 < j < p.len() && #[trigger] save_step_ns(p, j) > 0
            && save_step_ns(p, j) * half < 1_000_000_000;
        vstd::arithmetic::mul::lemma_mul_inequality(gap, save_step_ns(p, j), half);
        assert(scale * gap == 2 * (gap * half)) by (nonlinear_arith)
            requires scale == 2 * half;
    }
}

/// Save-mux quantization at the executable boundary. An accepted track has valid inputs, the
/// uniquely specified clock, one duration per packet, and only signed 32-bit positive deltas.
pub proof fn lemma_save_result(p: &[i64], source: u32, default: u32, last: Option<u32>, r: Result<(u32, Vec<u32>), &'static str>)
    requires call_ensures(quantize_save_pts, (p, source, default, last), r),
    ensures
        r matches Ok((scale, ticks)) ==> {
            &&& p.len() > 0 && source > 0 && default > 0 && last != Some(0u32)
            &&& save_scale(p@, source, scale)
            &&& ticks.len() == p.len()
            &&& forall|j: int| 0 <= j < ticks.len() ==> 1 <= #[trigger] ticks@[j] <= i32::MAX
        },
        r is Err && p.len() > 0 && source > 0 && default > 0 && last != Some(0u32)
            ==> exists|sc: u32, j: int| save_scale(p@, source, sc) && 0 <= j < p.len()
                && #[trigger] save_delta(p@, j, sc, sc / source, default, save_tail(last, default)) > i32::MAX,
{}

/// 90 kHz doubled four times is the save clock of a track whose shortest positive step is
/// one microsecond.
proof fn lemma_save_scale_one_microsecond(p: Seq<i64>, first: int)
    requires
        0 < first < p.len(), save_step_ns(p, first) == 1_000,
        forall|j: int| 0 < j < p.len() && #[trigger] save_step_ns(p, j) > 0 ==> save_step_ns(p, j) >= 1_000,
    ensures save_scale(p, 90_000, 1_440_000),
{
    reveal_with_fuel(save_doubled, 5);
    assert(save_doubled(90_000, 1_440_000));
    assert(save_step_ns(p, first) > 0 && save_step_ns(p, first) * 720_000 < 1_000_000_000);
    assert(!save_gaps_resolved(p, 720_000));
}

/// A positive step of one microsecond is kept as one tick of a raised clock, never as a
/// default frame. The following boundary is rounded from the first PTS, and the default
/// duration of the last sample is converted to the raised clock.
pub proof fn example_save_short_step(p: &[i64], r: Result<(u32, Vec<u32>), &'static str>)
    requires
        p@ == seq![0i64, 1_000i64, 33_334_000i64],
        call_ensures(quantize_save_pts, (p, 90_000u32, 3_000u32, None), r),
    ensures r matches Ok((scale, ticks)) && scale == 1_440_000 && ticks@ == seq![1u32, 48_000u32, 48_000u32],
{
    let s = p@;
    assert(s.len() == 3 && s[0] == 0 && s[1] == 1_000 && s[2] == 33_334_000);
    lemma_save_scale_one_microsecond(s, 1);
    reveal_with_fuel(run_origin, 3);
    assert(rounded(0, 1_440_000) == 0);
    assert(rounded(1_000, 1_440_000) == 1);
    assert(rounded(33_334_000, 1_440_000) == 48_001);
    assert(save_delta(s, 0, 1_440_000, 16, 3_000, 3_000) == 1);
    assert(save_delta(s, 1, 1_440_000, 16, 3_000, 3_000) == 48_000);
    assert(save_delta(s, 2, 1_440_000, 16, 3_000, 3_000) == 48_000);
    match r {
        Ok((scale, ticks)) => {
            lemma_save_scale_unique(s, 90_000, scale, 1_440_000);
            assert(1_440_000u32 / 90_000u32 == 16);
            assert(ticks@[0] == 1 && ticks@[1] == 48_000 && ticks@[2] == 48_000);
            assert(ticks@ =~= seq![1u32, 48_000u32, 48_000u32]);
        }
        Err(_) => {
            let (sc, j) = choose|sc: u32, j: int| save_scale(s, 90_000, sc) && 0 <= j < s.len()
                && #[trigger] save_delta(s, j, sc, sc / 90_000u32, 3_000, save_tail(None, 3_000)) > i32::MAX;
            lemma_save_scale_unique(s, 90_000, sc, 1_440_000);
            assert(1_440_000u32 / 90_000u32 == 16);
            assert(j == 0 || j == 1 || j == 2);
            assert(false);
        }
    }
}

/// A repeated and a backward PTS each take the default duration and restart the run, and the
/// explicit hold of the last sample replaces the default. Both are converted to the raised clock.
pub proof fn example_save_holds(p: &[i64], r: Result<(u32, Vec<u32>), &'static str>)
    requires
        p@ == seq![0i64, 1_000i64, 1_000i64, -1i64, 999i64],
        call_ensures(quantize_save_pts, (p, 90_000u32, 3_000u32, Some(9_000u32)), r),
    ensures r matches Ok((scale, ticks)) && scale == 1_440_000
        && ticks@ == seq![1u32, 48_000u32, 48_000u32, 1u32, 144_000u32],
{
    let s = p@;
    assert(s.len() == 5 && s[0] == 0 && s[1] == 1_000 && s[2] == 1_000 && s[3] == -1 && s[4] == 999);
    lemma_save_scale_one_microsecond(s, 1);
    reveal_with_fuel(run_origin, 3);
    assert(run_origin(s, 0) == 0 && run_origin(s, 3) == -1);
    assert(save_tail(Some(9_000u32), 3_000) == 9_000);
    assert(rounded(0, 1_440_000) == 0);
    assert(rounded(1_000, 1_440_000) == 1);
    assert(save_delta(s, 0, 1_440_000, 16, 3_000, 9_000) == 1);
    assert(save_delta(s, 1, 1_440_000, 16, 3_000, 9_000) == 48_000);
    assert(save_delta(s, 2, 1_440_000, 16, 3_000, 9_000) == 48_000);
    assert(save_delta(s, 3, 1_440_000, 16, 3_000, 9_000) == 1);
    assert(save_delta(s, 4, 1_440_000, 16, 3_000, 9_000) == 144_000);
    match r {
        Ok((scale, ticks)) => {
            lemma_save_scale_unique(s, 90_000, scale, 1_440_000);
            assert(1_440_000u32 / 90_000u32 == 16);
            assert(ticks@[0] == 1 && ticks@[1] == 48_000 && ticks@[2] == 48_000 && ticks@[3] == 1 && ticks@[4] == 144_000);
            assert(ticks@ =~= seq![1u32, 48_000u32, 48_000u32, 1u32, 144_000u32]);
        }
        Err(_) => {
            let (sc, j) = choose|sc: u32, j: int| save_scale(s, 90_000, sc) && 0 <= j < s.len()
                && #[trigger] save_delta(s, j, sc, sc / 90_000u32, 3_000, save_tail(Some(9_000u32), 3_000)) > i32::MAX;
            lemma_save_scale_unique(s, 90_000, sc, 1_440_000);
            assert(1_440_000u32 / 90_000u32 == 16);
            assert(j == 0 || j == 1 || j == 2 || j == 3 || j == 4);
            assert(false);
        }
    }
}

/// A cadence the source clock resolves keeps the source clock: 33.35 ms is 3001.5 ticks, and
/// the rounded boundaries alternate instead of adding half a tick to every sample.
pub proof fn example_save_keeps_source_clock(p: &[i64], r: Result<(u32, Vec<u32>), &'static str>)
    requires
        p@ == seq![0i64, 33_350_000i64, 66_700_000i64],
        call_ensures(quantize_save_pts, (p, 90_000u32, 3_000u32, None), r),
    ensures r matches Ok((scale, ticks)) && scale == 90_000 && ticks@ == seq![3_002u32, 3_001u32, 3_000u32],
{
    let s = p@;
    assert(s.len() == 3 && s[0] == 0 && s[1] == 33_350_000 && s[2] == 66_700_000);
    assert(save_scale(s, 90_000, 90_000));
    reveal_with_fuel(run_origin, 3);
    assert(rounded(0, 90_000) == 0);
    assert(rounded(33_350_000, 90_000) == 3_002);
    assert(rounded(66_700_000, 90_000) == 6_003);
    assert(save_delta(s, 0, 90_000, 1, 3_000, 3_000) == 3_002);
    assert(save_delta(s, 1, 90_000, 1, 3_000, 3_000) == 3_001);
    assert(save_delta(s, 2, 90_000, 1, 3_000, 3_000) == 3_000);
    match r {
        Ok((scale, ticks)) => {
            lemma_save_scale_unique(s, 90_000, scale, 90_000);
            assert(90_000u32 / 90_000u32 == 1);
            assert(ticks@[0] == 3_002 && ticks@[1] == 3_001 && ticks@[2] == 3_000);
            assert(ticks@ =~= seq![3_002u32, 3_001u32, 3_000u32]);
        }
        Err(_) => {
            let (sc, j) = choose|sc: u32, j: int| save_scale(s, 90_000, sc) && 0 <= j < s.len()
                && #[trigger] save_delta(s, j, sc, sc / 90_000u32, 3_000, save_tail(None, 3_000)) > i32::MAX;
            lemma_save_scale_unique(s, 90_000, sc, 90_000);
            assert(90_000u32 / 90_000u32 == 1);
            assert(j == 0 || j == 1 || j == 2);
            assert(false);
        }
    }
}

/// The largest signed 32-bit hold is written and one more tick is rejected.
pub proof fn example_save_signed_limit(p: &[i64], fits: Result<(u32, Vec<u32>), &'static str>, over: Result<(u32, Vec<u32>), &'static str>)
    requires
        p@ == seq![7i64],
        call_ensures(quantize_save_pts, (p, 90_000u32, 3_000u32, Some(2_147_483_647u32)), fits),
        call_ensures(quantize_save_pts, (p, 90_000u32, 3_000u32, Some(2_147_483_648u32)), over),
    ensures
        fits matches Ok((scale, ticks)) && scale == 90_000 && ticks@ == seq![2_147_483_647u32],
        over is Err,
{
    let s = p@;
    assert(s.len() == 1 && s[0] == 7);
    assert(save_scale(s, 90_000, 90_000));
    assert(90_000u32 / 90_000u32 == 1);
    match fits {
        Ok((scale, ticks)) => {
            lemma_save_scale_unique(s, 90_000, scale, 90_000);
            assert(ticks@[0] == save_delta(s, 0, 90_000, 1, 3_000, 2_147_483_647));
            assert(ticks@ =~= seq![2_147_483_647u32]);
        }
        Err(_) => {
            let (sc, j) = choose|sc: u32, j: int| save_scale(s, 90_000, sc) && 0 <= j < s.len()
                && #[trigger] save_delta(s, j, sc, sc / 90_000u32, 3_000, save_tail(Some(2_147_483_647u32), 3_000)) > i32::MAX;
            lemma_save_scale_unique(s, 90_000, sc, 90_000);
            assert(j == 0);
            assert(false);
        }
    }
    if let Ok((scale, ticks)) = over {
        lemma_save_scale_unique(s, 90_000, scale, 90_000);
        assert(ticks@[0] == save_delta(s, 0, 90_000, 1, 3_000, 2_147_483_648));
        assert(false);
    }
}

/// Empty tracks and zero timing parameters are always rejected.
pub proof fn example_save_invalid_inputs(
    empty: &[i64], one: &[i64],
    r_empty: Result<(u32, Vec<u32>), &'static str>,
    r_zero_scale: Result<(u32, Vec<u32>), &'static str>,
    r_zero_default: Result<(u32, Vec<u32>), &'static str>,
    r_zero_last: Result<(u32, Vec<u32>), &'static str>,
)
    requires
        empty.len() == 0,
        one@ == seq![0i64],
        call_ensures(quantize_save_pts, (empty, 90_000u32, 3_000u32, None), r_empty),
        call_ensures(quantize_save_pts, (one, 0u32, 3_000u32, None), r_zero_scale),
        call_ensures(quantize_save_pts, (one, 90_000u32, 0u32, Some(1u32)), r_zero_default),
        call_ensures(quantize_save_pts, (one, 90_000u32, 3_000u32, Some(0u32)), r_zero_last),
    ensures
        r_empty is Err,
        r_zero_scale is Err,
        r_zero_default is Err,
        r_zero_last is Err,
{}

pub open spec fn tick_target(s: Seq<u64>, scale: u32) -> int {
    vstd::math::max(1, rounded(ns_sum(s), scale))
}

/// Exact cumulative tick at each prefix, including reservation for sub-tick samples.
pub open spec fn tick_boundary(s: Seq<u64>, scale: u32, k: int) -> int
    decreases k,
{
    if k <= 0 {
        0
    } else {
        vstd::math::min(
            tick_target(s, scale) - (s.len() - k),
            vstd::math::max(tick_boundary(s, scale, k - 1) + 1, rounded(ns_sum(s.take(k)), scale)),
        )
    }
}

pub open spec fn ticks_fit(s: Seq<u64>, scale: u32) -> bool {
    &&& scale > 0 && s.len() > 0 && !s.contains(0) && ns_sum(s) <= u64::MAX
    &&& s.len() <= tick_target(s, scale) <= u64::MAX
    &&& forall|i: int|
        0 <= i < s.len() ==> #[trigger] tick_boundary(s, scale, i + 1) - tick_boundary(s, scale, i)
            <= u32::MAX
}

pub open spec fn within_rounding_bound(ns: int, scale: u32, ticks: int) -> bool {
    let error = 1_000_000_000 * ticks - ns * scale;
    if rounded(ns, scale) == 0 {
        500_000_000 < error < 1_000_000_000
    } else {
        -500_000_000 < error <= 500_000_000
    }
}

/// Nearest rounding includes the upper half-tick tie. Raising zero to one has a separate bound.
pub proof fn lemma_rounding_error(ns: int, scale: u32)
    requires
        ns > 0,
        scale > 0,
    ensures
        within_rounding_bound(ns, scale, vstd::math::max(1, rounded(ns, scale))),
{
    assert(ns * scale > 0) by (nonlinear_arith)
        requires
            ns > 0,
            scale > 0,
    ;
}

pub open spec fn tick_sum(s: Seq<u32>) -> int {
    s.fold_left(0int, |a: int, d: u32| a + d)
}

fn checked_total_ns(ds: &[u64]) -> (r: Option<u64>)
    ensures
        r is None <==> ns_sum(ds@) > u64::MAX,
        r matches Some(total) ==> total == ns_sum(ds@),
{
    let n = ds.len();
    proof {
        assert(ds@.take(n as int) =~= ds@);
        ns_sum_none(ds@.take(0));
    }
    let mut total_ns = 0u64;
    let mut i = 0usize;
    while i < n
        invariant
            i <= n == ds.len(),
            total_ns == ns_sum(ds@.take(i as int)),
        decreases n - i,
    {
        proof {
            ns_prefix_step(ds@, i as int);
        }
        let Some(t) = total_ns.checked_add(ds[i]) else {
            proof {
                ns_prefix_le_total(ds@, i + 1, n as int);
                assert(ds@.take(n as int) =~= ds@);
            }
            return None;
        };
        total_ns = t;
        i += 1;
    }
    Some(total_ns)
}

/// Cumulative nearest rounding, constrained to positive, representable MP4 sample deltas.
///
/// # Errors
/// Rejects zero durations or scale, overflowing totals, insufficient ticks or an oversized delta.
pub fn quantize_durations_ns_to_ticks(ds: &[u64], scale: u32) -> (r: Result<Vec<u32>, &'static str>)
    ensures
        r is Ok <==> ticks_fit(ds@, scale),
        r matches Ok(ts) ==> {
            &&& ts.len() == ds.len()
            &&& tick_sum(ts@) == tick_target(ds@, scale)
            &&& within_rounding_bound(ns_sum(ds@), scale, tick_sum(ts@))
            &&& forall|i: int|
                0 <= i < ts.len() ==> {
                    &&& #[trigger] ts@[i] >= 1
                    &&& ts@[i] == tick_boundary(ds@, scale, i + 1) - tick_boundary(ds@, scale, i)
                    &&& tick_sum(ts@.take(i + 1)) == tick_boundary(ds@, scale, i + 1)
                }
        },
{
    if scale == 0 || ds.is_empty() || ds.contains(&0) {
        return Err("expected nonzero durations and timescale");
    }
    let n = ds.len();
    let Some(total_ns) = checked_total_ns(ds) else {
        return Err("duration exceeds u64 nanoseconds");
    };
    proof {
        assert(ds@.take(n as int) =~= ds@);
        ns_sum_none(ds@.take(0));
    }
    let Ok(count) = u64::try_from(n) else {
        return Err("sample count overflow");
    };
    let target = rounded_ticks(total_ns, scale).max(1);
    if target < u128::from(count) || target > u128::from(u64::MAX) {
        return Err("total ticks cannot represent the selection at this timescale");
    }
    let mut elapsed = 0u64;
    let mut prev = 0u128;
    let mut remaining = count;
    let mut ticks = Vec::with_capacity(n);
    let mut i = 0usize;
    while i < n
        invariant
            0 < n == ds.len(),
            !ds@.contains(0),
            scale > 0,
            n <= target <= u64::MAX,
            i <= n,
            remaining == n - i,
            ticks.len() == i,
            ds@.take(n as int) == ds@,
            total_ns == ns_sum(ds@),
            elapsed == ns_sum(ds@.take(i as int)),
            target == tick_target(ds@, scale),
            prev == tick_boundary(ds@, scale, i as int),
            prev <= target - remaining,
            tick_sum(ticks@) == prev,
            i == n ==> prev == target,
            forall|j: int|
                0 <= j < i ==> {
                    &&& #[trigger] ticks@[j] >= 1
                    &&& ticks@[j] == tick_boundary(ds@, scale, j + 1) - tick_boundary(ds@, scale, j)
                    &&& tick_sum(ticks@.take(j + 1)) == tick_boundary(ds@, scale, j + 1)
                },
        decreases n - i,
    {
        proof {
            ns_prefix_step(ds@, i as int);
            ns_prefix_le_total(ds@, i + 1, n as int);
        }
        elapsed += ds[i];
        remaining -= 1;
        let end = rounded_ticks(elapsed, scale).max(prev + 1).min(target - u128::from(remaining));
        let Ok(delta) = u32::try_from(end - prev) else {
            assert(tick_boundary(ds@, scale, i + 1) - tick_boundary(ds@, scale, i as int)
                > u32::MAX);
            return Err("sample duration exceeds stts limit");
        };
        let ghost before = ticks@;
        ticks.push(delta);
        proof {
            assert(ticks@.drop_last() =~= before);
            assert(ticks@.take(ticks.len() as int) =~= ticks@);
            assert forall|j: int| 0 <= j < i implies #[trigger] ticks@.take(j + 1) == before.take(
                j + 1,
            ) by {
                assert(ticks@.take(j + 1) =~= before.take(j + 1));
            }
        }
        prev = end;
        i += 1;
    }
    proof {
        ns_prefix_step(ds@, 0);
        ns_prefix_le_total(ds@, 1, n as int);
        assert(ds@[0] > 0);
        lemma_rounding_error(ns_sum(ds@), scale);
        assert forall|j: int| 0 <= j < n implies #[trigger] tick_boundary(ds@, scale, j + 1)
            - tick_boundary(ds@, scale, j) <= u32::MAX by {
            assert(ticks@[j] == tick_boundary(ds@, scale, j + 1) - tick_boundary(ds@, scale, j));
        }
    }
    Ok(ticks)
}

/// Smallest timescale at which `count` samples spanning `total` ns get one tick each.
pub open spec fn raised_scale(total: int, count: int) -> int {
    let wanted = count * 1_000_000_000;
    wanted / total + if wanted % total == 0 {
        0int
    } else {
        1int
    }
}

/// Timescale of a trimmed track: the source clock unless it cannot give every sample a tick.
pub open spec fn trim_scale(s: Seq<u64>, source: u32) -> int {
    if s.len() > 1 && rounded(ns_sum(s), source) < s.len() {
        raised_scale(ns_sum(s), s.len() as int)
    } else {
        source as int
    }
}

/// What a successful quantization returns for `s` at `scale`.
pub open spec fn quantized(s: Seq<u64>, scale: u32, ts: Seq<u32>) -> bool {
    &&& ts.len() == s.len()
    &&& tick_sum(ts) == tick_target(s, scale)
    &&& within_rounding_bound(ns_sum(s), scale, tick_sum(ts))
    &&& forall|i: int|
        0 <= i < ts.len() ==> {
            &&& #[trigger] ts[i] >= 1
            &&& ts[i] == tick_boundary(s, scale, i + 1) - tick_boundary(s, scale, i)
            &&& tick_sum(ts.take(i + 1)) == tick_boundary(s, scale, i + 1)
        }
}

/// K13: the raised timescale is the least one whose exact total reaches one tick per sample,
/// so the rounded total can represent every sample.
pub proof fn lemma_raised_scale_suffices(total: int, count: int)
    requires
        total > 0,
        count >= 1,
    ensures
        ({
            let scale = raised_scale(total, count);
            &&& scale >= 1
            &&& total * scale >= count * 1_000_000_000
            &&& total * (scale - 1) < count * 1_000_000_000
            &&& (total * scale + 500_000_000) / 1_000_000_000 >= count
        }),
{
    let wanted = count * 1_000_000_000;
    let scale = raised_scale(total, count);
    vstd::arithmetic::div_mod::lemma_fundamental_div_mod(wanted, total);
    vstd::arithmetic::div_mod::lemma_mod_pos_bound(wanted, total);
    let q = wanted / total;
    let m = wanted % total;
    assert(wanted == total * q + m);
    assert(total * (q + 1) == total * q + total) by (nonlinear_arith);
    assert(total * (q - 1) == total * q - total) by (nonlinear_arith);
    assert(total * scale >= wanted);
    assert(total * (scale - 1) < wanted);
    assert(scale >= 1) by (nonlinear_arith)
        requires
            total > 0,
            wanted > 0,
            total * (scale - 1) < wanted,
            total * scale >= wanted,
    ;
    vstd::arithmetic::div_mod::lemma_div_is_ordered(
        wanted + 500_000_000,
        total * scale + 500_000_000,
        1_000_000_000,
    );
    vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(
        wanted + 500_000_000,
        1_000_000_000,
        count,
        500_000_000,
    );
}

/// Positive durations add up to at least their count.
proof fn ns_prefix_at_least_count(s: Seq<u64>, n: int)
    requires
        0 <= n <= s.len(),
        forall|i: int| 0 <= i < s.len() ==> #[trigger] s[i] >= 1,
    ensures
        ns_sum(s.take(n)) >= n,
    decreases n,
{
    if n == 0 {
        ns_sum_none(s.take(0));
    } else {
        ns_prefix_at_least_count(s, n - 1);
        ns_prefix_step(s, n - 1);
    }
}

/// K13: a raised timescale never exceeds the nanosecond clock, because every sample lasts
/// at least 1 ns. The trimmed timescale therefore always fits `u32`.
pub proof fn lemma_trim_scale_bounded(s: Seq<u64>, source: u32)
    requires
        s.len() > 0,
        forall|i: int| 0 <= i < s.len() ==> #[trigger] s[i] >= 1,
    ensures
        trim_scale(s, source) == source || trim_scale(s, source) <= 1_000_000_000,
        trim_scale(s, source) <= u32::MAX,
{
    let total = ns_sum(s);
    let count = s.len() as int;
    assert(s.take(count) =~= s);
    ns_prefix_at_least_count(s, count);
    lemma_raised_scale_suffices(total, count);
    let scale = raised_scale(total, count);
    assert(scale <= 1_000_000_000) by (nonlinear_arith)
        requires
            total >= count,
            count >= 1,
            total * (scale - 1) < count * 1_000_000_000,
    ;
}

/// Quantize a trimmed selection at the source timescale. When that clock cannot give every
/// sample one tick, use the least timescale whose exact total can.
///
/// # Errors
/// Rejects what `quantize_durations_ns_to_ticks` rejects. `lemma_trim_scale_bounded` shows
/// the raised timescale always fits `u32`, so "timescale overflow" only guards the narrowing.
pub fn quantize_trim_durations(ds: &[u64], source: u32) -> (r: Result<
    (u32, Vec<u32>),
    &'static str,
>)
    ensures
        r is Ok <==> trim_scale(ds@, source) <= u32::MAX && ticks_fit(
            ds@,
            trim_scale(ds@, source) as u32,
        ),
        r matches Ok((scale, ts)) ==> scale == trim_scale(ds@, source) && quantized(
            ds@,
            scale,
            ts@,
        ),
{
    if ds.is_empty() || ds.contains(&0) {
        return Err("expected nonzero durations and timescale");
    }
    let n = ds.len();
    let Some(total) = checked_total_ns(ds) else {
        return Err("duration exceeds u64 nanoseconds");
    };
    let Ok(count) = u64::try_from(n) else {
        return Err("sample count overflow");
    };
    proof {
        assert(ds@.take(n as int) =~= ds@);
        ns_sum_none(ds@.take(0));
        ns_prefix_step(ds@, 0);
        ns_prefix_le_total(ds@, 1, n as int);
        assert(ds@[0] > 0);
    }
    let mut scale = source;
    if count > 1 && rounded_ticks(total, source) < u128::from(count) {
        let wanted = u128::from(count) * 1_000_000_000;
        let span = u128::from(total);
        let mut raised = wanted / span;
        if wanted % span != 0 {
            raised += 1;
        }
        let Ok(raised) = u32::try_from(raised) else {
            return Err("timescale overflow");
        };
        scale = raised;
    }
    match quantize_durations_ns_to_ticks(ds, scale) {
        Ok(ticks) => Ok((scale, ticks)),
        Err(e) => Err(e),
    }
}

// ==========================================================================================
// Public contracts as seen by their callers
// ==========================================================================================
/// The entry points that take plain tables and scalars accept every value.
pub proof fn lemma_kernel_accepts_all_inputs(
    stamps: Vec<i64>,
    pts: &[i64],
    table: &[u64],
    tail: Option<i64>,
    fallback: i64,
    time: i64,
    index: usize,
    count: usize,
    a: u64,
    b: u64,
    c: u64,
    scale: u32,
    default_ticks: u32,
    last_ticks: Option<u32>,
)
    ensures
        overlay_hold_end.requires((a, b)),
        overlay_schedule.requires((table, a, count)),
        viewport_table_fits.requires((count,)),
        normalized_timestamps.requires((stamps,)),
        end_ns.requires((pts, tail, fallback)),
        frame_at_time_ns.requires((pts, time)),
        out_frame.requires((pts, time)),
        out_time.requires((pts, time, index)),
        picture_at.requires((table, a)),
        trim_intervals.requires((table, a, b, c)),
        quantize_durations_ns_to_ticks.requires((table, scale)),
        quantize_trim_durations.requires((table, scale)),
        quantize_save_pts.requires((pts, scale, default_ticks, last_ticks)),
{
}

/// K10 at the executable boundary. The wire carries an explicit table up to 100,000 samples.
pub proof fn lemma_viewport_result(count: usize, fits: bool)
    requires
        viewport_table_fits.ensures((count,), fits),
    ensures
        fits <==> count <= 100_000,
{
}

/// K25 at the executable boundary. For ascending starts at or before OUT, a returned track
/// starts at zero, ends at OUT, advances by `1..=i32::MAX`, passes every start and never
/// straddles one. Its sample durations add up to OUT. `None` means the track needs more
/// than `limit` boundaries.
pub proof fn lemma_overlay_result(starts: &[u64], end: u64, limit: usize, r: Option<Vec<u64>>)
    requires
        overlay_schedule.ensures((starts, end, limit), r),
        forall|i: int, j: int| 0 <= i < j < starts.len() ==> starts@[i] <= starts@[j],
        forall|i: int| 0 <= i < starts.len() ==> starts@[i] <= end,
    ensures
        r is None <==> boundary_at(starts@, end, limit as nat) is Some,
        limit == 0 ==> r is None,
        r matches Some(v) ==> {
            &&& 1 <= v.len() <= limit
            &&& v@[0] == 0
            &&& v@[v.len() - 1] == end
            &&& forall|i: int|
                0 < i < v.len() ==> v@[i - 1] < #[trigger] v@[i] && v@[i] - v@[i - 1] <= i32::MAX
            &&& forall|j: int| 0 <= j < starts.len() ==> v@.contains(#[trigger] starts@[j])
            &&& forall|i: int, j: int|
                0 < i < v.len() && 0 <= j < starts.len() ==> !(v@[i - 1] < #[trigger] starts@[j]
                    < #[trigger] v@[i])
            &&& step_sum(v@) == end
        },
{
    let s = starts@;
    if let Some(v) = r {
        lemma_schedule_ends_at_out(s, end, v@);
        assert forall|i: int| 0 < i < v.len() implies v@[i - 1] < #[trigger] v@[i] && v@[i] - v@[i
            - 1] <= i32::MAX by {
            lemma_schedule_step(s, end, v@, i);
        }
        assert forall|j: int| 0 <= j < starts.len() implies v@.contains(#[trigger] s[j]) by {
            lemma_schedule_contains(s, end, v@, j);
        }
        assert forall|i: int, j: int| 0 < i < v.len() && 0 <= j < starts.len() implies !(v@[i - 1]
            < #[trigger] s[j] < #[trigger] v@[i]) by {
            lemma_schedule_no_straddle(s, end, v@, i, j);
        }
        lemma_step_sum(v@);
    }
}

proof fn lemma_increasing_gap(raw: Seq<i64>, a: int, b: int)
    requires
        forall|i: int, j: int| 0 <= i < j < raw.len() ==> raw[i] < raw[j],
        0 <= a <= b < raw.len(),
    ensures
        raw[b] - raw[a] >= b - a,
    decreases b - a,
{
    if a < b {
        lemma_increasing_gap(raw, a, b - 1);
    }
}

/// K10: timestamps that already increase and span less than `i64::MAX` keep their exact
/// offsets from the first one.
pub proof fn lemma_normalization_exact(raw: Seq<i64>, j: int)
    requires
        0 <= j < raw.len(),
        forall|a: int, b: int| 0 <= a < b < raw.len() ==> raw[a] < raw[b],
        raw.last() - raw[0] < i64::MAX,
    ensures
        normalized_entry(raw, j) == raw[j] - raw[0],
    decreases j,
{
    if j > 0 {
        lemma_normalization_exact(raw, j - 1);
        lemma_increasing_gap(raw, j, raw.len() - 1);
    }
}

/// K10 at the executable boundary. The table starts at zero. Each later entry is the source
/// offset from the first stamp, held between the previous entry plus one and the ceiling
/// that leaves one nanosecond for every later sample and for the exclusive end.
pub proof fn lemma_normalized_result(stamps: Vec<i64>, table: Vec<i64>)
    requires
        normalized_timestamps.ensures((stamps,), table),
        stamps.len() <= i64::MAX,
    ensures
        table.len() == stamps.len(),
        table.len() > 0 ==> table@[0] == 0,
        forall|j: int|
            0 < j < table.len() ==> {
                let wanted = stamps@[j] - stamps@[0];
                let floor = table@[j - 1] + 1;
                let ceiling = i64::MAX - (table.len() - j);
                &&& floor <= ceiling
                &&& #[trigger] table@[j] == if wanted < floor {
                    floor
                } else if wanted > ceiling {
                    ceiling
                } else {
                    wanted
                }
            },
        table.len() > 0 ==> table@[table.len() - 1] < i64::MAX,
        (forall|a: int, b: int| 0 <= a < b < stamps.len() ==> stamps@[a] < stamps@[b])
            && stamps.len() > 0 && stamps@[stamps.len() - 1] - stamps@[0] < i64::MAX ==> forall|
            j: int,
        |
            0 <= j < table.len() ==> #[trigger] table@[j] == stamps@[j] - stamps@[0],
{
    if (forall|a: int, b: int| 0 <= a < b < stamps.len() ==> stamps@[a] < stamps@[b])
        && stamps.len() > 0 && stamps@[stamps.len() - 1] - stamps@[0] < i64::MAX {
        assert forall|j: int| 0 <= j < table.len() implies #[trigger] table@[j] == stamps@[j]
            - stamps@[0] by {
            lemma_normalization_exact(stamps@, j);
        }
    }
}

/// K10 at the executable boundary. An empty track ends at zero. Otherwise the end is the
/// last start plus a hold of at least one nanosecond, saturating at `i64::MAX`: a positive
/// explicit tail, else the preceding interval, else the single-sample fallback.
pub proof fn lemma_end_result(pts: &[i64], tail: Option<i64>, fallback: i64, end: i64)
    requires
        end_ns.ensures((pts, tail, fallback), end),
    ensures
        pts.len() == 0 ==> end == 0,
        pts.len() > 0 ==> {
            let last = pts@[pts.len() - 1];
            let hold: int = if tail matches Some(d) && d > 0 {
                tail->Some_0 as int
            } else if pts.len() >= 2 {
                if last - pts@[pts.len() - 2] < 1 {
                    1
                } else {
                    last - pts@[pts.len() - 2]
                }
            } else if fallback < 1 {
                1
            } else {
                fallback as int
            };
            &&& end == if last + hold > i64::MAX {
                i64::MAX as int
            } else {
                last + hold
            }
            &&& (last < i64::MAX ==> last < end)
        },
{
}

/// K10 at the executable boundary. On an ordered table the displayed frame is the last one
/// starting at or before `time`, and the inclusive OUT frame is the last one starting before
/// it. A time before every start selects the first frame. An empty table selects none.
pub proof fn lemma_frame_lookup_result(
    pts: &[i64],
    time: i64,
    shown: Option<usize>,
    out: Option<usize>,
)
    requires
        frame_at_time_ns.ensures((pts, time), shown),
        out_frame.ensures((pts, time), out),
        forall|i: int, j: int| 0 <= i < j < pts.len() ==> pts@[i] <= pts@[j],
    ensures
        shown is None <==> pts.len() == 0,
        out is None <==> pts.len() == 0,
        shown matches Some(k) ==> {
            &&& k < pts.len()
            &&& (k > 0 ==> pts@[k as int] <= time)
            &&& forall|i: int| 0 <= i < pts.len() && #[trigger] pts@[i] <= time ==> i <= k
        },
        out matches Some(k) ==> {
            &&& k < pts.len()
            &&& (k > 0 ==> pts@[k as int] < time)
            &&& forall|i: int| 0 <= i < pts.len() && #[trigger] pts@[i] < time ==> i <= k
        },
{
    assert(sorted(pts@));
    if let Some(k) = shown {
        assert forall|i: int| 0 <= i < pts.len() && #[trigger] pts@[i] <= time implies i <= k by {
            if i > k + 1 {
                assert(pts@[k + 1] <= pts@[i]);
            }
        }
    }
    if let Some(k) = out {
        assert forall|i: int| 0 <= i < pts.len() && #[trigger] pts@[i] < time implies i <= k by {
            if i > k + 1 {
                assert(pts@[k + 1] <= pts@[i]);
            }
        }
    }
}

/// K10 at the executable boundary. The right boundary of a frame is the next start, or the
/// track end for the last frame. On a strictly increasing table that ends before the track
/// end, that boundary selects the same frame again as the inclusive OUT.
pub proof fn lemma_out_round_trip_result(
    pts: &[i64],
    end: i64,
    index: usize,
    right: i64,
    back: Option<usize>,
)
    requires
        out_time.ensures((pts, end, index), right),
        out_frame.ensures((pts, right), back),
    ensures
        right == if index + 1 < pts.len() {
            pts@[index + 1]
        } else {
            end
        },
        index < pts.len() && pts@[pts.len() - 1] < end && (forall|i: int, j: int|
            0 <= i < j < pts.len() ==> pts@[i] < pts@[j]) ==> back == Some(index),
{
    if index < pts.len() && pts@[pts.len() - 1] < end && (forall|i: int, j: int|
        0 <= i < j < pts.len() ==> pts@[i] < pts@[j]) {
        assert(sorted(pts@));
        lemma_out_round_trip(pts@, end, index, back);
    }
}

/// K25 at the executable boundary. The picture under an overlay sample is the last one that
/// starts at or before the sample, and an empty table has none.
pub proof fn lemma_picture_result(pts: &[u64], time: u64, r: Option<usize>)
    requires
        picture_at.ensures((pts, time), r),
        forall|i: int, j: int| 0 <= i < j < pts.len() ==> pts@[i] <= pts@[j],
    ensures
        r is None <==> pts.len() == 0,
        r matches Some(k) ==> {
            &&& k < pts.len()
            &&& (k > 0 ==> pts@[k as int] <= time)
            &&& forall|i: int| 0 <= i < pts.len() && #[trigger] pts@[i] <= time ==> i <= k
        },
{
    if let Some(k) = r {
        assert forall|i: int| 0 <= i < pts.len() && #[trigger] pts@[i] <= time implies i <= k by {
            if i > k + 1 {
                assert(pts@[k + 1] <= pts@[i]);
            }
        }
    }
}

/// The output frame on screen at relative time `t` is the source frame shown at `start + t`:
/// the last one starting at or before it.
pub open spec fn shows_floor_frame(
    s: Seq<u64>,
    start: u64,
    first: usize,
    ds: Seq<u64>,
    t: int,
) -> bool {
    exists|i: int|
        {
            &&& 0 <= i < ds.len()
            &&& #[trigger] ns_sum(ds.take(i)) <= t < ns_sum(ds.take(i + 1))
            &&& s[first + i] <= start + t
            &&& forall|k: int| 0 <= k < s.len() && #[trigger] s[k] <= start + t ==> k <= first + i
        }
}

proof fn lemma_floor_from_picture(
    s: Seq<u64>,
    end: u64,
    start: u64,
    first: usize,
    ds: Seq<u64>,
    t: int,
)
    requires
        track_ok(s, end),
        first + ds.len() <= s.len(),
        same_picture(s, end, start, first, ds, t),
    ensures
        shows_floor_frame(s, start, first, ds, t),
{
    let i = choose|i: int|
        {
            &&& 0 <= i < ds.len()
            &&& #[trigger] ns_sum(ds.take(i)) <= t < ns_sum(ds.take(i + 1))
            &&& s[first + i] <= start + t < right_edge(s, end, first + i)
        };
    assert forall|k: int| 0 <= k < s.len() && #[trigger] s[k] <= start + t implies k <= first
        + i by {
        if k > first + i + 1 {
            assert(s[first + i + 1] < s[k]);
        }
    }
}

/// K13 at the executable boundary. A selection succeeds exactly on a nonempty table that
/// starts at zero, strictly increases and ends before the track end, with
/// `IN < OUT <= track end`. Every returned frame keeps a positive part of the window, the
/// parts add up to `OUT - IN`, and at every relative time the frame on screen is the source
/// frame shown at `IN + t`: the last one starting at or before it.
pub proof fn lemma_trim_result(
    pts: &[u64],
    end: u64,
    start: u64,
    stop: u64,
    r: Result<(usize, usize, Vec<u64>), &'static str>,
)
    requires
        trim_intervals.ensures((pts, end, start, stop), r),
    ensures
        r is Ok <==> {
            &&& pts.len() > 0 && pts@[0] == 0 && pts@[pts.len() - 1] < end
            &&& forall|i: int, j: int| 0 <= i < j < pts.len() ==> pts@[i] < pts@[j]
            &&& start < stop <= end
        },
        r matches Ok((first, last, ds)) ==> {
            &&& first <= last < pts.len()
            &&& ds.len() == last - first + 1
            &&& ns_sum(ds@) == stop - start
            &&& forall|i: int|
                0 <= i < ds.len() ==> {
                    let k = first + i;
                    let right: int = if k + 1 < pts.len() {
                        pts@[k + 1] as int
                    } else {
                        end as int
                    };
                    let to: int = if right < stop {
                        right
                    } else {
                        stop as int
                    };
                    let from: int = if pts@[k] > start {
                        pts@[k] as int
                    } else {
                        start as int
                    };
                    #[trigger] ds@[i] > 0 && ds@[i] == to - from
                }
            &&& forall|t: int|
                0 <= t < stop - start ==> shows_floor_frame(pts@, start, first, ds@, t)
        },
{
    if let Ok((first, last, ds)) = r {
        assert forall|t: int| 0 <= t < stop - start implies shows_floor_frame(
            pts@,
            start,
            first,
            ds@,
            t,
        ) by {
            lemma_floor_from_picture(pts@, end, start, first, ds@, t);
        }
    }
}

proof fn lemma_rounded_step(ns: int, d: int, scale: u32)
    requires
        ns >= 0,
        d >= 0,
        d * scale >= 1_000_000_000,
    ensures
        rounded(ns + d, scale) >= rounded(ns, scale) + 1,
{
    assert((ns + d) * scale == ns * scale + d * scale) by (nonlinear_arith);
    let x = ns * scale + 500_000_000;
    vstd::arithmetic::div_mod::lemma_div_is_ordered(
        x + 1_000_000_000,
        (ns + d) * scale + 500_000_000,
        1_000_000_000,
    );
    vstd::arithmetic::div_mod::lemma_fundamental_div_mod(x, 1_000_000_000);
    vstd::arithmetic::div_mod::lemma_mod_pos_bound(x, 1_000_000_000);
    vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(
        x + 1_000_000_000,
        1_000_000_000,
        x / 1_000_000_000 + 1,
        x % 1_000_000_000,
    );
}

proof fn lemma_rounded_gap(s: Seq<u64>, scale: u32, i: int, j: int)
    requires
        forall|k: int| 0 <= k < s.len() ==> #[trigger] s[k] * scale >= 1_000_000_000,
        0 <= i <= j <= s.len(),
    ensures
        rounded(ns_sum(s.take(j)), scale) - rounded(ns_sum(s.take(i)), scale) >= j - i,
    decreases j - i,
{
    if i < j {
        lemma_rounded_gap(s, scale, i, j - 1);
        ns_prefix_step(s, j - 1);
        ns_prefix_le_total(s, 0, j - 1);
        ns_sum_none(s.take(0));
        lemma_rounded_step(ns_sum(s.take(j - 1)), s[j - 1] as int, scale);
    }
}

/// K13: when every sample is at least one tick long, no tick is borrowed or reserved. Each
/// cumulative boundary is the cumulative time rounded to the nearest tick.
pub proof fn lemma_quantize_drift_free(s: Seq<u64>, scale: u32, k: int)
    requires
        forall|i: int| 0 <= i < s.len() ==> #[trigger] s[i] * scale >= 1_000_000_000,
        0 <= k <= s.len(),
    ensures
        tick_boundary(s, scale, k) == rounded(ns_sum(s.take(k)), scale),
    decreases k,
{
    if k == 0 {
        ns_sum_none(s.take(0));
        assert(0 * scale == 0) by (nonlinear_arith);
    } else {
        lemma_quantize_drift_free(s, scale, k - 1);
        lemma_rounded_gap(s, scale, k - 1, k);
        lemma_rounded_gap(s, scale, k, s.len() as int);
        assert(s.take(s.len() as int) =~= s);
    }
}

/// Nearest rounding stays within half a tick of the exact time.
pub proof fn lemma_rounded_half_tick(ns: int, scale: u32)
    requires
        ns >= 0,
    ensures
        -500_000_000 < 1_000_000_000 * rounded(ns, scale) - ns * scale <= 500_000_000,
{
    let x = ns * scale + 500_000_000;
    assert(ns * scale >= 0) by (nonlinear_arith)
        requires
            ns >= 0,
            scale >= 0,
    ;
    vstd::arithmetic::div_mod::lemma_fundamental_div_mod(x, 1_000_000_000);
    vstd::arithmetic::div_mod::lemma_mod_pos_bound(x, 1_000_000_000);
}

/// K13 at the executable boundary. A quantization succeeds exactly when `ticks_fit` holds.
/// Every sample then gets at least one tick, and the ticks add up to the total time rounded
/// to the nearest tick, raised to one when that is zero. The total stays within half a tick
/// of the exact time, or within one tick when it was raised. When every sample is at least
/// one tick long, every cumulative boundary stays within half a tick too.
pub proof fn lemma_quantize_result(ds: &[u64], scale: u32, r: Result<Vec<u32>, &'static str>)
    requires
        quantize_durations_ns_to_ticks.ensures((ds, scale), r),
    ensures
        r is Ok <==> ticks_fit(ds@, scale),
        r matches Ok(ts) ==> {
            let total = ns_sum(ds@);
            let nearest = (total * scale + 500_000_000) / 1_000_000_000;
            let ticks = tick_sum(ts@);
            let error = 1_000_000_000 * ticks - total * scale;
            &&& scale > 0
            &&& ts.len() == ds.len()
            &&& forall|i: int| 0 <= i < ts.len() ==> 1 <= #[trigger] ts@[i] <= u32::MAX
            &&& ticks == if nearest < 1 {
                1
            } else {
                nearest
            }
            &&& ds.len() <= ticks <= u64::MAX
            &&& if nearest < 1 {
                500_000_000 < error < 1_000_000_000
            } else {
                -500_000_000 < error <= 500_000_000
            }
            &&& (forall|i: int| 0 <= i < ds.len() ==> #[trigger] ds@[i] * scale >= 1_000_000_000)
                ==> forall|i: int|
                0 <= i < ts.len() ==> -500_000_000 < 1_000_000_000 * #[trigger] tick_sum(
                    ts@.take(i + 1),
                ) - ns_sum(ds@.take(i + 1)) * scale <= 500_000_000
        },
{
    if let Ok(ts) = r {
        if forall|i: int| 0 <= i < ds.len() ==> #[trigger] ds@[i] * scale >= 1_000_000_000 {
            assert forall|i: int| 0 <= i < ts.len() implies -500_000_000 < 1_000_000_000
                * #[trigger] tick_sum(ts@.take(i + 1)) - ns_sum(ds@.take(i + 1)) * scale
                <= 500_000_000 by {
                lemma_quantize_drift_free(ds@, scale, i + 1);
                ns_prefix_le_total(ds@, 0, i + 1);
                ns_sum_none(ds@.take(0));
                lemma_rounded_half_tick(ns_sum(ds@.take(i + 1)), scale);
                assert(ts@[i] >= 1);
            }
        }
    }
}

/// K13 at the executable boundary. The trimmed track keeps the source timescale whenever its
/// rounded total gives every sample one tick. Otherwise it uses the least timescale whose
/// exact total does. That timescale never exceeds the nanosecond clock and always passes the
/// tick-count check.
pub proof fn lemma_trim_quantize_result(
    ds: &[u64],
    source: u32,
    r: Result<(u32, Vec<u32>), &'static str>,
)
    requires
        quantize_trim_durations.ensures((ds, source), r),
    ensures
        r is Ok <==> ticks_fit(ds@, trim_scale(ds@, source) as u32),
        r matches Ok((scale, ts)) ==> {
            let total = ns_sum(ds@);
            let coarse = ds.len() > 1 && (total * source + 500_000_000) / 1_000_000_000
                < ds.len();
            &&& (!coarse ==> scale == source)
            &&& (coarse ==> scale <= 1_000_000_000)
            &&& (coarse ==> total * scale >= ds.len() * 1_000_000_000 && total * (scale - 1)
                < ds.len() * 1_000_000_000)
            &&& quantize_durations_ns_to_ticks.ensures((ds, scale), Ok(ts))
            &&& ts.len() == ds.len()
            &&& ds.len() <= tick_sum(ts@)
        },
{
    let s = ds@;
    if s.len() > 0 && !s.contains(0) {
        assert forall|i: int| 0 <= i < s.len() implies #[trigger] s[i] >= 1 by {
            assert(s.contains(s[i]));
        }
        lemma_trim_scale_bounded(s, source);
    }
    if let Ok((scale, ts)) = r {
        ns_prefix_step(s, 0);
        ns_prefix_le_total(s, 1, s.len() as int);
        assert(s.take(s.len() as int) =~= s);
        ns_sum_none(s.take(0));
        assert(s[0] > 0);
        lemma_raised_scale_suffices(ns_sum(s), s.len() as int);
    }
}

// Worked examples: the contracts above are satisfiable and say what INTENT-003 says
// ==========================================================================================
/// K25 on concrete values: OUT of zero, duplicate and terminal starts, and a hold longer
/// than `u32::MAX`.
pub proof fn example_overlay_boundaries()
    ensures
        boundary_at(Seq::<u64>::empty(), 0, 0) == Some(0u64),
        boundary_at(Seq::<u64>::empty(), 0, 1) is None,
        ordered_boundaries(seq![0u64, 5, 5, 9], 9),
        boundary_at(seq![0u64, 5, 5, 9], 9, 1) == Some(5u64),
        boundary_at(seq![0u64, 5, 5, 9], 9, 2) == Some(9u64),
        boundary_at(seq![0u64, 5, 5, 9], 9, 3) is None,
        boundary_at(Seq::<u64>::empty(), 4_294_967_301, 1) == Some(2_147_483_647u64),
        boundary_at(Seq::<u64>::empty(), 4_294_967_301, 2) == Some(4_294_967_294u64),
        boundary_at(Seq::<u64>::empty(), 4_294_967_301, 3) == Some(4_294_967_301u64),
        boundary_at(Seq::<u64>::empty(), 4_294_967_301, 4) is None,
        !ordered_boundaries(seq![5u64, 3], 9),
        !ordered_boundaries(seq![10u64], 9),
{
    let none = Seq::<u64>::empty();
    let some = seq![0u64, 5, 5, 9];
    reveal_with_fuel(boundary_at, 5);
    reveal_with_fuel(first_after, 5);
    assert(first_after(none, 0, 0) == 0);
    assert(first_after(some, 0, 0) == 1);
    assert(first_after(some, 5, 0) == 3);
    assert(first_after(some, 9, 0) == 4);
    assert(boundary_at(some, 9, 1) == Some(5u64));
    assert(boundary_at(some, 9, 2) == Some(9u64));
    assert(some[0] <= some[1] <= some[2] <= some[3] <= 9);
    assert(seq![5u64, 3][0] > seq![5u64, 3][1]);
    assert(seq![10u64][0] > 9);
}

/// K10 on concrete values: a static hold, reversed and duplicate stamps, and the integer ends.
pub proof fn example_normalization_and_end()
    ensures
        normalized_entry(seq![40i64, 50, 5_000_000_050], 1) == 10,
        normalized_entry(seq![40i64, 50, 5_000_000_050], 2) == 5_000_000_010,
        normalized_entry(seq![5i64, 5, 3], 1) == 1,
        normalized_entry(seq![5i64, 5, 3], 2) == 2,
        normalized_entry(seq![i64::MIN, i64::MAX, i64::MAX], 1) == i64::MAX - 2,
        normalized_entry(seq![i64::MIN, i64::MAX, i64::MAX], 2) == i64::MAX - 1,
        tail_duration(seq![0i64, 10], Some(3i64), 7) == 3,
        tail_duration(seq![0i64, 10], Some(0i64), 7) == 10,
        tail_duration(seq![0i64, 10], None, 7) == 10,
        tail_duration(seq![10i64, 10], None, 7) == 1,
        tail_duration(seq![4i64], None, 7) == 7,
        tail_duration(seq![4i64], None, 0) == 1,
{
    reveal_with_fuel(normalized_entry, 4);
}

/// K10 on concrete values: equality goes to the new frame for display and to the previous
/// one for the inclusive OUT. Equal starts are ordered, and the last of them is displayed.
pub proof fn example_frame_lookup()
    ensures
        sorted(seq![0i64, 5, 5, 9]),
        selected(seq![0i64, 5, 5, 9], 5, true, Some(2usize)),
        selected(seq![0i64, 5, 5, 9], 5, false, Some(0usize)),
        selected(seq![0i64, 5, 5, 9], -1i64, true, Some(0usize)),
        selected(seq![0i64, 5, 5, 9], 100, true, Some(3usize)),
        !selected(seq![0i64, 5, 5, 9], 5, true, Some(1usize)),
        selected(Seq::<i64>::empty(), 0, true, None),
        !sorted(seq![5i64, 3]),
{
    let s = seq![0i64, 5, 5, 9];
    assert(s[0] <= s[1] <= s[2] <= s[3]);
    assert(seq![5i64, 3][0] > seq![5i64, 3][1]);
}

/// K13 on concrete values: a selection cutting the first and last of three frames.
pub proof fn example_trim()
    ensures
        track_ok(seq![0u64, 10, 20], 30),
        !track_ok(seq![0u64, 10, 10], 30),
        !track_ok(seq![1u64, 10], 30),
        !track_ok(seq![0u64, 30], 30),
        !track_ok(Seq::<u64>::empty(), 30),
        clip_len(seq![0u64, 10, 20], 30, 5, 25, 0) == 5,
        clip_len(seq![0u64, 10, 20], 30, 5, 25, 1) == 10,
        clip_len(seq![0u64, 10, 20], 30, 5, 25, 2) == 5,
{
    let s = seq![0u64, 10, 20];
    assert(s[0] < s[1] < s[2]);
    assert(seq![0u64, 10, 10][1] >= seq![0u64, 10, 10][2]);
    assert(seq![1u64, 10][0] != 0);
    assert(seq![0u64, 30].last() >= 30);
}

proof fn lemma_ns_sum_1(a: u64)
    ensures
        ns_sum(seq![a]) == a,
{
    ns_sum_none(Seq::<u64>::empty());
    ns_sum_push(Seq::<u64>::empty(), a);
    assert(Seq::<u64>::empty().push(a) =~= seq![a]);
}

proof fn lemma_ns_sum_2(a: u64, b: u64)
    ensures
        ns_sum(seq![a, b]) == a + b,
        ns_sum(seq![a, b].take(1)) == a,
        seq![a, b].take(2) == seq![a, b],
{
    lemma_ns_sum_1(a);
    ns_sum_push(seq![a], b);
    assert(seq![a].push(b) =~= seq![a, b]);
    assert(seq![a, b].take(1) =~= seq![a]);
    assert(seq![a, b].take(2) =~= seq![a, b]);
}

proof fn lemma_ns_sum_3(a: u64, b: u64, c: u64)
    ensures
        ns_sum(seq![a, b, c]) == a + b + c,
        ns_sum(seq![a, b, c].take(1)) == a,
        ns_sum(seq![a, b, c].take(2)) == a + b,
        seq![a, b, c].take(3) == seq![a, b, c],
{
    lemma_ns_sum_2(a, b);
    ns_sum_push(seq![a, b], c);
    assert(seq![a, b].push(c) =~= seq![a, b, c]);
    assert(seq![a, b, c].take(1) =~= seq![a]);
    lemma_ns_sum_1(a);
    assert(seq![a, b, c].take(2) =~= seq![a, b]);
    assert(seq![a, b, c].take(3) =~= seq![a, b, c]);
}

/// K13 on the values of INTENT-003: sub-tick samples keep one tick each, a single sample is
/// raised to one tick, and the `stts` and `u64` limits reject instead of wrapping.
pub proof fn example_quantization()
    ensures
        ticks_fit(seq![1u64, 2998, 1], 1_000_000),
        tick_boundary(seq![1u64, 2998, 1], 1_000_000, 1) == 1,
        tick_boundary(seq![1u64, 2998, 1], 1_000_000, 2) == 2,
        tick_boundary(seq![1u64, 2998, 1], 1_000_000, 3) == 3,
        ticks_fit(seq![1u64], 1),
        tick_target(seq![1u64], 1) == 1,
        !ticks_fit(seq![1u64, 1], 1),
        ticks_fit(seq![4_294_967_295u64], 1_000_000_000),
        !ticks_fit(seq![4_294_967_296u64], 1_000_000_000),
        !ticks_fit(seq![u64::MAX, 1], 1),
        !ticks_fit(seq![u64::MAX], u32::MAX),
        trim_scale(seq![1u64, 1], 1) == 1_000_000_000,
        trim_scale(seq![10u64, 10], 1_000_000_000) == 1_000_000_000,
        within_rounding_bound(3, 1_000_000_000, 3),
        !within_rounding_bound(3, 1_000_000_000, 4),
        !within_rounding_bound(3, 1_000_000_000, 2),
        within_rounding_bound(1, 1, 1),
        !within_rounding_bound(1, 1, 2),
{
    reveal_with_fuel(tick_boundary, 4);
    lemma_ns_sum_3(1, 2998, 1);
    lemma_ns_sum_2(1, 1);
    lemma_ns_sum_2(10, 10);
    lemma_ns_sum_2(u64::MAX, 1);
    lemma_ns_sum_1(1);
    lemma_ns_sum_1(4_294_967_295);
    lemma_ns_sum_1(4_294_967_296);
    lemma_ns_sum_1(u64::MAX);
    let a = seq![1u64, 2998, 1];
    assert(a.take(3) == a);
    assert(rounded(1, 1_000_000) == 0);
    assert(rounded(2999, 1_000_000) == 3);
    assert(rounded(3000, 1_000_000) == 3);
    assert(tick_boundary(a, 1_000_000, 1) == 1);
    assert(tick_boundary(a, 1_000_000, 2) == 2);
    assert(tick_boundary(a, 1_000_000, 3) == 3);
    assert(!a.contains(0u64)) by {
        assert(a[0] != 0 && a[1] != 0 && a[2] != 0);
    }
    let one = seq![1u64];
    assert(one.take(1) =~= one);
    assert(rounded(1, 1) == 0);
    assert(tick_boundary(one, 1, 1) == 1);
    assert(!one.contains(0u64));
    assert(rounded(2, 1) == 0);
    let edge = seq![4_294_967_295u64];
    assert(edge.take(1) =~= edge);
    assert(rounded(4_294_967_295, 1_000_000_000) == 4_294_967_295);
    assert(tick_boundary(edge, 1_000_000_000, 1) == 4_294_967_295);
    assert(!edge.contains(0u64));
    let over = seq![4_294_967_296u64];
    assert(over.take(1) =~= over);
    assert(rounded(4_294_967_296, 1_000_000_000) == 4_294_967_296);
    assert(tick_boundary(over, 1_000_000_000, 1) - tick_boundary(over, 1_000_000_000, 0)
        == 4_294_967_296);
    assert(rounded(18_446_744_073_709_551_615, 4_294_967_295) > u64::MAX);
    assert(rounded(2, 1) < 2);
    assert(raised_scale(2, 2) == 1_000_000_000);
    assert(rounded(20, 1_000_000_000) == 20);
}

} // verus!

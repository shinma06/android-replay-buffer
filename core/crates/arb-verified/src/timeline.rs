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

/// Lazy boundary stream. The encoder can stop on its first output error, even for long holds.
#[derive(Debug)]
pub struct OverlayBoundaries<'a> {
    starts: &'a [u64],
    end: u64,
    index: usize,
    cursor: Option<u64>,
}

impl<'a> OverlayBoundaries<'a> {
    pub closed spec fn pictures(&self) -> Seq<u64> {
        self.starts@
    }

    pub closed spec fn out(&self) -> u64 {
        self.end
    }

    pub closed spec fn position(&self) -> Option<u64> {
        self.cursor
    }

    pub closed spec fn duration(&self) -> int {
        match self.cursor {
            None => 0int,
            Some(t) => t as int,
        }
    }

    pub open spec fn remaining(&self) -> int {
        match self.position() {
            None => u64::MAX + 1,
            Some(t) => u64::MAX - t,
        }
    }

    pub closed spec fn consumed(&self) -> usize {
        self.index
    }

    pub closed spec fn valid(&self) -> bool {
        &&& self.index <= self.starts.len()
        &&& (self.ordered() && self.cursor is Some ==> self.cursor->Some_0 <= self.end)
        &&& (self.cursor is None ==> self.index == 0)
        &&& forall|j: int| 0 <= j < self.index ==> self.starts@[j] <= self.cursor->Some_0
    }

    pub open spec fn ordered(&self) -> bool {
        ordered_boundaries(self.pictures(), self.out())
    }

    /// Include zero and the exclusive end, even when no picture or gesture changes.
    pub fn new(starts: &'a [u64], end: u64) -> (s: Self)
        ensures
            s.valid(),
            s.position() is None,
            s.pictures() == starts@,
            s.out() == end,
            s.duration() == 0,
    {
        Self { starts, end, index: 0, cursor: None }
    }

    /// Emit the next sample start or exclusive end. Each successful call after zero advances.
    pub fn next_boundary(&mut self) -> (r: Option<u64>)
        requires
            old(self).valid(),
        ensures
            final(self).valid(),
            final(self).pictures() == old(self).pictures(),
            final(self).out() == old(self).out(),
            old(self).position() is None ==> r == Some(0),
            r is Some ==> final(self).position() == r && 0 <= final(self).remaining() < old(
                self,
            ).remaining(),
            final(self).duration() == (match (old(self).position(), r) {
                (Some(prev), Some(next)) => old(self).duration() + (next - prev),
                _ => old(self).duration(),
            }),
            old(self).ordered() && r is None ==> final(self).duration() == old(self).out(),
            old(self).position() matches Some(prev) ==> {
                let k = final(self).consumed() as int;
                let starts = old(self).pictures();
                &&& old(self).consumed() <= k <= starts.len()
                &&& forall|j: int| old(self).consumed() <= j < k ==> starts[j] <= prev
                &&& (k < starts.len() ==> starts[k] > prev)
                &&& r == hold_step(
                    prev,
                    if k < starts.len() {
                        starts[k]
                    } else {
                        old(self).out()
                    },
                )
            },
            r is None ==> old(self).position() is Some && final(self).position() == old(
                self,
            ).position() && final(self).consumed() == old(self).pictures().len() && old(self).out()
                <= old(self).position()->Some_0,
            old(self).position() is Some && r is Some ==> old(self).position()->Some_0 < r->Some_0
                && r->Some_0 - old(self).position()->Some_0 <= i32::MAX,
            r matches Some(next) ==> old(self).ordered() ==> next <= old(self).out() && forall|
                j: int,
            |
                0 <= j < old(self).pictures().len() && old(self).pictures()[j] < next ==> old(
                    self,
                ).position() is Some && old(self).pictures()[j] <= old(self).position()->Some_0,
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
        assert(old(self).ordered() ==> prev <= self.end && target <= self.end);
        let next = overlay_hold_end(prev, target);
        if let Some(t) = next {
            self.cursor = Some(t);
        }
        next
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
            forall|j: int| i <= j < stamps.len() ==> stamps@[j] == raw[j],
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

pub open spec fn ns_sum(s: Seq<u64>) -> int {
    s.fold_left(0int, |a: int, d: u64| a + d)
}

proof fn ns_sum_push(s: Seq<u64>, d: u64)
    ensures
        ns_sum(s.push(d)) == ns_sum(s) + d,
{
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

proof fn lemma_trim_pictures(
    s: Seq<u64>,
    end: u64,
    start: u64,
    stop: u64,
    first: usize,
    last: usize,
    ds: Seq<u64>,
)
    requires
        track_ok(s, end),
        start < stop <= end,
        first <= last < s.len(),
        s[first as int] <= start,
        ds.len() == last - first + 1,
        ns_sum(ds) == stop - start,
        forall|k: int|
            0 < k <= ds.len() ==> #[trigger] ns_sum(ds.take(k)) == clipped_end(
                s,
                end,
                stop,
                first + k - 1,
            ) - start,
    ensures
        forall|t: int| 0 <= t < stop - start ==> same_picture(s, end, start, first, ds, t),
{
    assert(ds.take(ds.len() as int) =~= ds);
    assert forall|t: int| 0 <= t < stop - start implies same_picture(
        s,
        end,
        start,
        first,
        ds,
        t,
    ) by {
        let i = prefix_frame(ds, ds.len() as int, t);
        assert(ns_sum(ds.take(i + 1)) == clipped_end(s, end, stop, first + i) - start);
        if i > 0 {
            assert(ns_sum(ds.take(i)) == clipped_end(s, end, stop, first + i - 1) - start);
        }
        assert(s[first + i] <= start + t < right_edge(s, end, first + i));
    }
}

/// The half-open window intersects precisely the returned consecutive source frames.
///
/// # Errors
/// Rejects an invalid track before checking the selection bounds.
#[verifier::rlimit(5)]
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
            ns_sum(ds@) == (if k == first {
                0
            } else {
                clipped_end(pts@, end, stop, k - 1) - start
            }),
            forall|i: int|
                0 <= i < ds.len() ==> {
                    &&& #[trigger] ds@[i] > 0
                    &&& ds@[i] == clipped_end(pts@, end, stop, first + i) - vstd::math::max(
                        start as int,
                        pts@[first + i] as int,
                    )
                    &&& ns_sum(ds@.take(i + 1)) == clipped_end(pts@, end, stop, first + i) - start
                },
        decreases right - k,
    {
        let boundary = if k + 1 < pts.len() {
            pts[k + 1]
        } else {
            end
        };
        let duration = boundary.min(stop) - pts[k].max(start);
        let ghost before = ds@;
        ds.push(duration);
        proof {
            ns_sum_push(before, duration);
            assert(ds@.take(ds.len() as int) =~= ds@);
            assert forall|i: int| 0 <= i < before.len() implies #[trigger] ds@.take(i + 1)
                == before.take(i + 1) by {
                assert(ds@.take(i + 1) =~= before.take(i + 1));
            }
        }
        k += 1;
    }
    proof {
        assert forall|k: int| 0 < k <= ds.len() implies #[trigger] ns_sum(ds@.take(k))
            == clipped_end(pts@, end, stop, first + k - 1) - start by {
            assert(ds@[k - 1] > 0);
        }
        lemma_trim_pictures(pts@, end, start, stop, first, last, ds@);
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

} // verus!

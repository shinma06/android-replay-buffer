//! Device clock timeline: epoch ingest, monotonic mapping and logcat wall mapping (K3).
#[cfg(not(verus_keep_ghost))]
use vstd::prelude::verus;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

verus! {

/// One simultaneous reading of the three device clocks, taken within one boot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Triple {
    /// `CLOCK_BOOTTIME` in nanoseconds.
    pub boottime_ns: i64,
    /// `CLOCK_MONOTONIC` in nanoseconds.
    pub monotonic_ns: i64,
    /// `CLOCK_REALTIME` in nanoseconds since the Unix epoch.
    pub realtime_ns: i64,
}

/// Thresholds used by ingest and mapping.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockCfg {
    /// A growth of `boottime - monotonic` above this is a device sleep.
    pub sleep_threshold_ns: u64,
    /// A change of `realtime - boottime` above this is a wall-clock jump. Also the tolerance
    /// of the logcat read ceiling.
    pub wall_jump_threshold_ns: u64,
    /// Largest distance from a triple at which a timestamp is still placed.
    pub max_anchor_age_ns: u64,
}

/// Why a timestamp is bounded or not placed at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "the `time.rs` adapter maps every verified reason")]
pub enum Reason {
    /// No usable triple, or the mapped value is outside `i64`.
    NoClockAnchor,
    /// A device sleep lies between the bracketing triples.
    DeviceSleepSpanned,
    /// A wall-clock jump makes the logcat header ambiguous.
    DeviceWallJumpSpanned,
    /// The nearest triple is older than the anchor age limit.
    ClockSyncStale,
    /// The monotonic timestamp is outside every bracketing pair.
    UnbracketedMonotonicExtrapolation,
}

/// Which observation an anchored placement came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "the `time.rs` adapter maps both verified kinds")]
pub enum AnchorKind {
    /// A monotonic timestamp. The caller keeps its own semantics.
    Monotonic,
    /// A logcat header wall-clock timestamp.
    LogcatHeaderWall,
}

/// Placement of one timestamp on the boottime axis of its boot epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "the `time.rs` adapter maps every verified placement")]
pub enum Placement {
    /// A point estimate with a symmetric half-width.
    Anchored {
        /// Estimated boottime.
        boottime_ns: i64,
        /// Symmetric half-width of the estimate.
        half_width_ns: u64,
        /// Observation the estimate came from.
        kind: AnchorKind,
    },
    /// An inclusive interval.
    Bounded {
        /// Inclusive lower bound.
        min_boottime_ns: i64,
        /// Inclusive upper bound.
        max_boottime_ns: i64,
        /// Why no point estimate is given.
        reason: Reason,
    },
    /// No placement.
    Unanchored {
        /// Why the timestamp is not placed.
        reason: Reason,
    },
}

/// Accumulated suspend time `boottime - monotonic`.
pub open spec fn sleep_offset(t: Triple) -> int {
    t.boottime_ns - t.monotonic_ns
}

/// Wall-clock offset `realtime - boottime`.
pub open spec fn wall_offset(t: Triple) -> int {
    t.realtime_ns - t.boottime_ns
}

pub open spec fn fits_i64(v: int) -> bool {
    i64::MIN <= v <= i64::MAX
}

pub open spec fn magnitude(v: int) -> int {
    if v < 0 {
        -v
    } else {
        v
    }
}

/// A non-negative value as `u64`, saturating at `u64::MAX`.
pub open spec fn saturated(v: int) -> u64 {
    if v > u64::MAX {
        u64::MAX
    } else {
        v as u64
    }
}

fn sleep_offset_of(t: Triple) -> (r: i128)
    ensures
        r == sleep_offset(t),
{
    i128::from(t.boottime_ns) - i128::from(t.monotonic_ns)
}

fn wall_offset_of(t: Triple) -> (r: i128)
    ensures
        r == wall_offset(t),
{
    i128::from(t.realtime_ns) - i128::from(t.boottime_ns)
}

fn magnitude_of(v: i128) -> (r: i128)
    requires
        v > i128::MIN,
    ensures
        r == magnitude(v as int),
{
    if v < 0 {
        -v
    } else {
        v
    }
}

fn saturate(v: i128) -> (r: u64)
    requires
        v >= 0,
    ensures
        r == saturated(v as int),
{
    let Ok(narrow) = u64::try_from(v) else {
        return u64::MAX;
    };
    narrow
}

/// A value already proved to be inside `i64`.
#[expect(clippy::as_conversions, reason = "the caller proves the value fits `i64`")]
#[expect(clippy::cast_possible_truncation, reason = "the caller proves the value fits `i64`")]
fn narrow(v: i128) -> (r: i64)
    requires
        fits_i64(v as int),
    ensures
        r == v,
{
    v as i64
}

// ---------------------------------------------------------------------------------------------
// C-1: epoch ingest and history bounding
// ---------------------------------------------------------------------------------------------
/// What ingesting one triple does to its boot epoch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IngestDecision {
    /// The triple is appended. A triple whose monotonic or boottime clock ran backwards is
    /// dropped and nothing else is reported.
    pub accept: bool,
    /// `boottime - monotonic` grew by more than the sleep threshold.
    pub sleep: bool,
    /// Change of `boottime - monotonic` against the previous triple (`0` without one).
    pub sleep_delta_ns: i128,
    /// `realtime - boottime` changed by more than the wall-jump threshold in either direction.
    pub wall_jump: bool,
    /// Change of `realtime - boottime` against the previous triple (`0` without one).
    pub wall_delta_ns: i128,
}

pub open spec fn wall_jumped(before: Triple, after: Triple, threshold_ns: u64) -> bool {
    magnitude(wall_offset(after) - wall_offset(before)) > threshold_ns
}

pub open spec fn ingest_decision(prev: Option<Triple>, t: Triple, cfg: ClockCfg) -> IngestDecision {
    match prev {
        None => IngestDecision {
            accept: true,
            sleep: false,
            sleep_delta_ns: 0,
            wall_jump: false,
            wall_delta_ns: 0,
        },
        Some(p) => if t.monotonic_ns < p.monotonic_ns || t.boottime_ns < p.boottime_ns {
            IngestDecision {
                accept: false,
                sleep: false,
                sleep_delta_ns: 0,
                wall_jump: false,
                wall_delta_ns: 0,
            }
        } else {
            IngestDecision {
                accept: true,
                sleep: sleep_offset(t) - sleep_offset(p) > cfg.sleep_threshold_ns,
                sleep_delta_ns: (sleep_offset(t) - sleep_offset(p)) as i128,
                wall_jump: wall_jumped(p, t, cfg.wall_jump_threshold_ns),
                wall_delta_ns: (wall_offset(t) - wall_offset(p)) as i128,
            }
        },
    }
}

/// Both device clocks are non-decreasing along the epoch.
pub open spec fn epoch_ok(s: Seq<Triple>) -> bool {
    forall|i: int, j: int|
        0 <= i <= j < s.len() ==> {
            &&& (#[trigger] s[i]).monotonic_ns <= (#[trigger] s[j]).monotonic_ns
            &&& s[i].boottime_ns <= s[j].boottime_ns
        }
}

/// Wall-jump indices are strictly increasing and each names a pair `(j, j + 1)` of the epoch.
pub open spec fn jumps_ok(jumps: Seq<usize>, n: int) -> bool {
    &&& forall|k: int| 0 <= k < jumps.len() ==> (#[trigger] jumps[k]) + 1 < n
    &&& forall|a: int, b: int| 0 <= a < b < jumps.len() ==> (#[trigger] jumps[a]) < (#[trigger] jumps[b])
}

pub open spec fn last_triple(s: Seq<Triple>) -> Option<Triple> {
    if s.len() == 0 {
        None
    } else {
        Some(s[s.len() - 1])
    }
}

pub open spec fn ingested_triples(s: Seq<Triple>, t: Triple, d: IngestDecision) -> Seq<Triple> {
    if d.accept {
        s.push(t)
    } else {
        s
    }
}

/// A wall jump is recorded at the index of the triple before it.
pub open spec fn ingested_jumps(n: int, jumps: Seq<usize>, d: IngestDecision) -> Seq<usize> {
    if d.accept && d.wall_jump {
        jumps.push((n - 1) as usize)
    } else {
        jumps
    }
}

/// Jump indices after the oldest `drained` triples are removed: a jump whose first triple is
/// removed is forgotten, and the others move down by `drained`.
pub open spec fn rebased_jumps(jumps: Seq<usize>, drained: usize, n: int) -> Seq<usize>
    decreases n,
{
    if n <= 0 {
        Seq::empty()
    } else if jumps[n - 1] >= drained {
        rebased_jumps(jumps, drained, n - 1).push((jumps[n - 1] - drained) as usize)
    } else {
        rebased_jumps(jumps, drained, n - 1)
    }
}

pub open spec fn drained_triples(s: Seq<Triple>, count: usize) -> Seq<Triple> {
    if count < s.len() {
        s.skip(count as int)
    } else {
        Seq::empty()
    }
}

/// Whether the wall-clock offset moved by more than `threshold_ns` between two triples.
#[must_use]
pub fn wall_jump_between(before: Triple, after: Triple, threshold_ns: u64) -> (jump: bool)
    ensures
        jump == wall_jumped(before, after, threshold_ns),
{
    magnitude_of(wall_offset_of(after) - wall_offset_of(before)) > i128::from(threshold_ns)
}

/// Decide what ingesting `t` after `prev` does, without touching any state.
#[must_use]
pub fn ingest_step(prev: Option<Triple>, t: Triple, cfg: ClockCfg) -> (d: IngestDecision)
    ensures
        d == ingest_decision(prev, t, cfg),
{
    let quiet = IngestDecision {
        accept: true,
        sleep: false,
        sleep_delta_ns: 0,
        wall_jump: false,
        wall_delta_ns: 0,
    };
    let Some(p) = prev else {
        return quiet;
    };
    if t.monotonic_ns < p.monotonic_ns || t.boottime_ns < p.boottime_ns {
        return IngestDecision { accept: false, ..quiet };
    }
    let sleep_delta = sleep_offset_of(t) - sleep_offset_of(p);
    IngestDecision {
        accept: true,
        sleep: sleep_delta > i128::from(cfg.sleep_threshold_ns),
        sleep_delta_ns: sleep_delta,
        wall_jump: wall_jump_between(p, t, cfg.wall_jump_threshold_ns),
        wall_delta_ns: wall_offset_of(t) - wall_offset_of(p),
    }
}

/// Keep every surviving index in order, including repeated indices if a raw caller
/// supplies them. Comparing sequence contents also pins the multiplicity.
proof fn lemma_rebase_sequence(j: Seq<usize>, d: usize, n: int)
    requires
        0 <= n <= j.len(),
    ensures
        rebased_jumps(j, d, n) == j.take(n).filter_map(
            |x: usize|
                if x >= d {
                    Some((x - d) as usize)
                } else {
                    None
                },
        ),
    decreases n,
{
    if n > 0 {
        lemma_rebase_sequence(j, d, n - 1);
        let f = |x: usize|
            if x >= d {
                Some((x - d) as usize)
            } else {
                None
            };
        assert(j.take(n).drop_last() =~= j.take(n - 1));
        if j[n - 1] >= d {
            let prior = j.take(n - 1).filter_map(f);
            let x = (j[n - 1] - d) as usize;
            assert(prior + seq![x] =~= prior.push(x));
        }
    }
}

/// C-1: the pure re-indexing entry preserves exact order and multiplicity on every input.
pub proof fn lemma_rebase_result(j: &[usize], d: usize, out: Vec<usize>)
    requires
        rebase_jumps.ensures((j, d), out),
    ensures
        out@ == j@.filter_map(
            |x: usize|
                if x >= d {
                    Some((x - d) as usize)
                } else {
                    None
                },
        ),
{
    lemma_rebase_sequence(j@, d, j@.len() as int);
    assert(j@.take(j@.len() as int) =~= j@);
}

/// C-1: this public entry also accepts pairs whose clocks went backwards.
pub proof fn lemma_wall_jump_result(a: Triple, b: Triple, limit: u64, jump: bool)
    requires
        wall_jump_between.ensures((a, b, limit), jump),
    ensures
        jump == (vstd::math::abs((b.realtime_ns - b.boottime_ns) - (a.realtime_ns - a.boottime_ns))
            > limit),
{
}

/// The two columns of one boot's history. Rust callers can only borrow them together,
/// read-only. Every constructor and update must establish the Verus type invariant.
#[derive(Debug)]
pub struct Epoch {
    triples: Vec<Triple>,
    jumps: Vec<usize>,
}

impl Epoch {
    /// Logical view of the two columns, in storage order.
    pub closed spec fn model(&self) -> (Seq<Triple>, Seq<usize>) {
        (self.triples@, self.jumps@)
    }

    #[verifier::type_invariant]
    spec fn well_formed(&self) -> bool {
        epoch_ok(self.triples@) && jumps_ok(self.jumps@, self.triples@.len() as int)
    }
}

impl Clone for Epoch {
    fn clone(&self) -> (result: Self)
        ensures
            result.model() == self.model(),
    {
        proof {
            use_type_invariant(self);
        }
        let triples = self.triples.clone();
        let jumps = self.jumps.clone();
        assert(triples@ =~= self.triples@);
        assert(jumps@ =~= self.jumps@);
        Epoch { triples, jumps }
    }
}

/// Start a new boot with no observations or jumps.
#[must_use]
pub fn empty_epoch() -> (e: Epoch)
    ensures
        e.model() == (Seq::<Triple>::empty(), Seq::<usize>::empty()),
{
    Epoch { triples: Vec::new(), jumps: Vec::new() }
}

/// Borrow both columns without cloning. The jump indices refer to this exact slice.
#[must_use]
pub fn epoch_slices(e: &Epoch) -> (p: (&[Triple], &[usize]))
    ensures
        (p.0@, p.1@) == e.model(),
        epoch_ok(p.0@),
        jumps_ok(p.1@, p.0@.len() as int),
{
    proof {
        use_type_invariant(e);
    }
    (e.triples.as_slice(), e.jumps.as_slice())
}

// Move the two Vec headers together. An unwinding operation cannot expose a partially
// updated pair. No element is copied and the existing capacities travel with the vectors.
fn take_epoch_columns(e: &mut Epoch) -> (columns: (Vec<Triple>, Vec<usize>))
    ensures
        (columns.0@, columns.1@) == old(e).model(),
{
    let mut prior = empty_epoch();
    core::mem::swap(&mut prior, e);
    (prior.triples, prior.jumps)
}

/// Append to a live epoch using the same transition as the slice-level K3 checks.
pub fn ingest_epoch(e: &mut Epoch, t: Triple, cfg: ClockCfg) -> (d: IngestDecision)
    ensures
        d == ingest_decision(last_triple(old(e).model().0), t, cfg),
        final(e).model().0 == ingested_triples(old(e).model().0, t, d),
        final(e).model().1 == ingested_jumps(old(e).model().0.len() as int, old(e).model().1, d),
{
    proof {
        use_type_invariant(&*e);
    }
    let (mut triples, mut jumps) = take_epoch_columns(e);
    let d = ingest_triple(&mut triples, &mut jumps, t, cfg);
    *e = Epoch { triples, jumps };
    d
}

/// Crossing the live cap drops exactly its oldest half and rebases the surviving jumps.
pub fn bound_epoch_history(e: &mut Epoch, cap: usize)
    ensures
        ({
            let (s, j) = old(e).model();
            if s.len() > cap {
                &&& final(e).model().0 == s.skip((cap / 2) as int)
                &&& final(e).model().1 == rebased_jumps(j, (cap / 2) as usize, j.len() as int)
            } else {
                final(e).model() == (s, j)
            }
        }),
{
    proof {
        use_type_invariant(&*e);
    }
    if e.triples.len() > cap {
        let (mut triples, mut jumps) = take_epoch_columns(e);
        drain_oldest(&mut triples, &mut jumps, cap / 2);
        *e = Epoch { triples, jumps };
    }
}

/// C-1 at the production entry. Cap equality retains every row. Above the cap
/// each surviving jump moves by half the cap, in input order, with no duplicate.
pub fn live_history_contract(mut epoch: Epoch, cap: usize) -> (out: Epoch)
    ensures
        ({
            let (s, j) = epoch.model();
            let dropped = if s.len() <= cap {
                0
            } else {
                cap as int / 2
            };
            &&& out.model().0 == s.skip(dropped)
            &&& out.model().1 == j.filter_map(
                |x: usize|
                    if x >= dropped {
                        Some((x - dropped) as usize)
                    } else {
                        None
                    },
            )
        }),
{
    let ghost original = epoch.model();
    let ghost dropped = if original.0.len() <= cap {
        0usize
    } else {
        (cap / 2) as usize
    };
    proof {
        lemma_rebase_sequence(original.1, dropped, original.1.len() as int);
        assert(original.1.take(original.1.len() as int) =~= original.1);
        if original.0.len() <= cap {
            lemma_rebase_zero(original.1, original.1.len() as int);
            assert(original.0.skip(0) =~= original.0);
        }
    }
    bound_epoch_history(&mut epoch, cap);
    epoch
}

proof fn lemma_rebase_zero(j: Seq<usize>, n: int)
    requires
        0 <= n <= j.len(),
    ensures
        rebased_jumps(j, 0, n) == j.take(n),
    decreases n,
{
    if n > 0 {
        lemma_rebase_zero(j, n - 1);
        assert(j.take(n - 1).push(j[n - 1]) =~= j.take(n));
    }
}

/// C-1: an accepted triple keeps both clocks ordered, and a recorded jump index names the
/// pair it ends.
pub proof fn lemma_ingest_keeps_epoch(s: Seq<Triple>, jumps: Seq<usize>, t: Triple, cfg: ClockCfg)
    requires
        s.len() <= usize::MAX,
        epoch_ok(s),
        jumps_ok(jumps, s.len() as int),
    ensures
        ({
            let d = ingest_decision(last_triple(s), t, cfg);
            let after = ingested_triples(s, t, d);
            &&& epoch_ok(after)
            &&& jumps_ok(ingested_jumps(s.len() as int, jumps, d), after.len() as int)
        }),
{
    let d = ingest_decision(last_triple(s), t, cfg);
    let after = ingested_triples(s, t, d);
    let n = s.len() as int;
    if d.accept {
        assert forall|i: int, j: int| 0 <= i <= j < after.len() implies {
            &&& (#[trigger] after[i]).monotonic_ns <= (#[trigger] after[j]).monotonic_ns
            &&& after[i].boottime_ns <= after[j].boottime_ns
        } by {
            if j < n {
                assert(s[i].monotonic_ns <= s[j].monotonic_ns);
            } else if i < n {
                assert(s[i].monotonic_ns <= s[n - 1].monotonic_ns);
            }
        }
        if d.wall_jump {
            // A jump is only reported against a previous triple.
            assert(n >= 1);
            let last = (n - 1) as usize;
            let grown = jumps.push(last);
            assert forall|k: int| 0 <= k < grown.len() implies (#[trigger] grown[k]) + 1 < n + 1 by {
                if k < jumps.len() {
                    assert(jumps[k] + 1 < n);
                }
            }
            assert forall|a: int, b: int| 0 <= a < b < grown.len() implies (#[trigger] grown[a])
                < (#[trigger] grown[b]) by {
                assert(grown[a] == jumps[a]);
                assert(jumps[a] + 1 < n);
                if b < jumps.len() {
                    assert(grown[b] == jumps[b]);
                    assert(jumps[a] < jumps[b]);
                } else {
                    assert(grown[b] == last);
                }
            }
        }
    }
}

/// Append one triple to its boot epoch and record a wall jump at the previous index.
///
/// Returns the decision of [`ingest_step`] against the last stored triple. A rejected triple
/// leaves both vectors unchanged. Every input is accepted, and a well-formed epoch stays
/// well formed.
pub fn ingest_triple(
    triples: &mut Vec<Triple>,
    wall_jump_indices: &mut Vec<usize>,
    t: Triple,
    cfg: ClockCfg,
) -> (d: IngestDecision)
    ensures
        d == ingest_decision(last_triple(old(triples)@), t, cfg),
        final(triples)@ == ingested_triples(old(triples)@, t, d),
        final(wall_jump_indices)@ == ingested_jumps(
            old(triples)@.len() as int,
            old(wall_jump_indices)@,
            d,
        ),
        epoch_ok(old(triples)@) && jumps_ok(old(wall_jump_indices)@, old(triples)@.len() as int) ==> epoch_ok(
            final(triples)@,
        ) && jumps_ok(final(wall_jump_indices)@, final(triples)@.len() as int),
{
    let n = triples.len();
    proof {
        if epoch_ok(triples@) && jumps_ok(wall_jump_indices@, triples@.len() as int) {
            lemma_ingest_keeps_epoch(triples@, wall_jump_indices@, t, cfg);
        }
    }
    let prev = if n == 0 {
        None
    } else {
        Some(triples[n - 1])
    };
    let d = ingest_step(prev, t, cfg);
    if !d.accept {
        return d;
    }
    if d.wall_jump {
        wall_jump_indices.push(n - 1);
    }
    triples.push(t);
    d
}

proof fn lemma_rebased_bounds(jumps: Seq<usize>, drained: usize, total: int, n: int)
    requires
        jumps_ok(jumps, total),
        0 <= n <= jumps.len(),
    ensures
        ({
            let r = rebased_jumps(jumps, drained, n);
            &&& forall|k: int| 0 <= k < r.len() ==> (#[trigger] r[k]) + drained + 1 < total
            &&& forall|a: int, b: int| 0 <= a < b < r.len() ==> (#[trigger] r[a]) < (#[trigger] r[b])
            &&& n > 0 ==> forall|k: int| 0 <= k < r.len() ==> (#[trigger] r[k]) + drained <= jumps[n - 1]
        }),
    decreases n,
{
    if n > 0 {
        lemma_rebased_bounds(jumps, drained, total, n - 1);
        let head = rebased_jumps(jumps, drained, n - 1);
        let r = rebased_jumps(jumps, drained, n);
        let last = jumps[n - 1];
        assert(last + 1 < total);
        assert forall|k: int| 0 <= k < head.len() implies (#[trigger] head[k]) + drained < last by {
            // A non-empty head has an earlier jump, which is strictly below `last`.
            assert(n - 1 > 0);
            assert(head[k] + drained <= jumps[n - 2]);
            assert(jumps[n - 2] < jumps[n - 1]);
        }
        assert forall|k: int| 0 <= k < r.len() implies (#[trigger] r[k]) + drained + 1 < total && r[k]
            + drained <= last by {
            if k < head.len() {
                assert(head[k] + drained < last);
                assert(r[k] == head[k]);
            }
        }
        assert forall|a: int, b: int| 0 <= a < b < r.len() implies (#[trigger] r[a]) < (#[trigger] r[b]) by {
            if b < head.len() {
                assert(head[a] < head[b]);
            } else {
                assert(head[a] + drained < last);
            }
        }
    }
}

/// C-1: dropping the oldest triples and rebasing the jump indices keeps the epoch well formed.
pub proof fn lemma_drain_keeps_epoch(s: Seq<Triple>, jumps: Seq<usize>, count: usize)
    requires
        epoch_ok(s),
        jumps_ok(jumps, s.len() as int),
    ensures
        epoch_ok(drained_triples(s, count)),
        jumps_ok(
            rebased_jumps(jumps, count, jumps.len() as int),
            drained_triples(s, count).len() as int,
        ),
{
    let kept = drained_triples(s, count);
    let r = rebased_jumps(jumps, count, jumps.len() as int);
    lemma_rebased_bounds(jumps, count, s.len() as int, jumps.len() as int);
    assert forall|i: int, j: int| 0 <= i <= j < kept.len() implies {
        &&& (#[trigger] kept[i]).monotonic_ns <= (#[trigger] kept[j]).monotonic_ns
        &&& kept[i].boottime_ns <= kept[j].boottime_ns
    } by {
        assert(s[i + count].monotonic_ns <= s[j + count].monotonic_ns);
    }
    assert forall|k: int| 0 <= k < r.len() implies (#[trigger] r[k]) + 1 < kept.len() by {
        assert(r[k] + count + 1 < s.len());
    }
}

/// Jump indices after the oldest `drained` triples of the epoch are removed.
#[must_use]
pub fn rebase_jumps(wall_jump_indices: &[usize], drained: usize) -> (out: Vec<usize>)
    ensures
        out@ == rebased_jumps(wall_jump_indices@, drained, wall_jump_indices@.len() as int),
{
    let mut out = Vec::new();
    let mut k = 0usize;
    while k < wall_jump_indices.len()
        invariant
            k <= wall_jump_indices@.len(),
            out@ == rebased_jumps(wall_jump_indices@, drained, k as int),
        decreases wall_jump_indices@.len() - k,
    {
        let idx = wall_jump_indices[k];
        if idx >= drained {
            out.push(idx - drained);
        }
        k += 1;
    }
    out
}

/// Remove the oldest `count` triples of a boot epoch (all of them when it holds fewer) and
/// rebase its wall-jump indices. Every input is accepted, and a well-formed epoch stays well
/// formed.
pub fn drain_oldest(triples: &mut Vec<Triple>, wall_jump_indices: &mut Vec<usize>, count: usize)
    ensures
        final(triples)@ == drained_triples(old(triples)@, count),
        final(wall_jump_indices)@ == rebased_jumps(
            old(wall_jump_indices)@,
            count,
            old(wall_jump_indices)@.len() as int,
        ),
        epoch_ok(old(triples)@) && jumps_ok(old(wall_jump_indices)@, old(triples)@.len() as int) ==> epoch_ok(
            final(triples)@,
        ) && jumps_ok(final(wall_jump_indices)@, final(triples)@.len() as int),
{
    proof {
        if epoch_ok(triples@) && jumps_ok(wall_jump_indices@, triples@.len() as int) {
            lemma_drain_keeps_epoch(triples@, wall_jump_indices@, count);
        }
    }
    let n = triples.len();
    let start = if count < n {
        count
    } else {
        n
    };
    let kept = triples.split_off(start);
    let rebased = rebase_jumps(wall_jump_indices.as_slice(), count);
    assert(kept@ =~= drained_triples(old(triples)@, count));
    *triples = kept;
    *wall_jump_indices = rebased;
}

// ---------------------------------------------------------------------------------------------
// C-1 at the in-place boundary
// ---------------------------------------------------------------------------------------------
/// `x` is one of the first `n` jump indices at or after `drained`, moved down by `drained`.
spec fn kept_jump(jumps: Seq<usize>, drained: usize, n: int, x: usize) -> bool {
    exists|q: int| 0 <= q < n && (#[trigger] jumps[q]) >= drained && x == jumps[q] - drained
}

/// Every rebased index is a kept jump moved down by `drained`, and every kept jump appears.
proof fn lemma_rebased_members(jumps: Seq<usize>, drained: usize, n: int)
    requires
        0 <= n <= jumps.len(),
    ensures
        ({
            let r = rebased_jumps(jumps, drained, n);
            &&& forall|k: int| 0 <= k < r.len() ==> kept_jump(jumps, drained, n, #[trigger] r[k])
            &&& forall|q: int|
                0 <= q < n && (#[trigger] jumps[q]) >= drained ==> r.contains((jumps[q] - drained) as usize)
        }),
    decreases n,
{
    if n > 0 {
        lemma_rebased_members(jumps, drained, n - 1);
        let head = rebased_jumps(jumps, drained, n - 1);
        let r = rebased_jumps(jumps, drained, n);
        assert forall|k: int| 0 <= k < r.len() implies kept_jump(jumps, drained, n, #[trigger] r[k]) by {
            if k < head.len() {
                assert(kept_jump(jumps, drained, n - 1, head[k]));
            } else {
                assert(jumps[n - 1] >= drained && r[k] == jumps[n - 1] - drained);
            }
        }
        assert forall|q: int| 0 <= q < n && (#[trigger] jumps[q]) >= drained implies r.contains(
            (jumps[q] - drained) as usize,
        ) by {
            if q < n - 1 {
                let k = choose|k: int| 0 <= k < head.len() && head[k] == (jumps[q] - drained) as usize;
                assert(r[k] == head[k]);
            } else {
                assert(r[r.len() - 1] == (jumps[q] - drained) as usize);
            }
        }
    }
}

/// C-1 at the in-place boundary: what a caller holds after [`ingest_triple`], restated without
/// the specification functions, for every input.
///
/// A theorem cannot name the contract of a function that takes `&mut`, so this function makes
/// the call. Its proof fails when the contract of [`ingest_triple`] is weakened or gains a
/// precondition. Production calls [`ingest_triple`] itself.
pub fn ingest_triple_contract(
    triples: &mut Vec<Triple>,
    wall_jump_indices: &mut Vec<usize>,
    t: Triple,
    cfg: ClockCfg,
) -> (d: IngestDecision)
    ensures
        ({
            let before = old(triples)@;
            let jumps = old(wall_jump_indices)@;
            let quiet = !d.sleep && !d.wall_jump && d.sleep_delta_ns == 0 && d.wall_delta_ns == 0;
            // The first triple of an epoch is accepted without an event.
            &&& before.len() == 0 ==> d.accept && quiet
            &&& before.len() > 0 ==> ({
                let p = before[before.len() - 1];
                let sleep_delta = (t.boottime_ns - t.monotonic_ns) - (p.boottime_ns - p.monotonic_ns);
                let wall_delta = (t.realtime_ns - t.boottime_ns) - (p.realtime_ns - p.boottime_ns);
                // A triple is rejected, without an event, exactly when a device clock went
                // backwards.
                &&& d.accept == (p.monotonic_ns <= t.monotonic_ns && p.boottime_ns <= t.boottime_ns)
                &&& !d.accept ==> quiet
                // Both thresholds are exclusive, and a wall jump counts in either direction.
                &&& d.accept ==> {
                    &&& d.sleep_delta_ns == sleep_delta
                    &&& d.wall_delta_ns == wall_delta
                    &&& d.sleep == (sleep_delta > cfg.sleep_threshold_ns)
                    &&& d.wall_jump == (wall_delta > cfg.wall_jump_threshold_ns || -wall_delta
                        > cfg.wall_jump_threshold_ns)
                }
            })
            // Only an accepted triple is appended, and a jump is recorded at the triple
            // before it.
            &&& final(triples)@ == (if d.accept {
                before.push(t)
            } else {
                before
            })
            &&& final(wall_jump_indices)@ == (if d.accept && d.wall_jump {
                jumps.push((before.len() - 1) as usize)
            } else {
                jumps
            })
            &&& epoch_ok(before) && jumps_ok(jumps, before.len() as int) ==> epoch_ok(final(triples)@) && jumps_ok(
                final(wall_jump_indices)@,
                final(triples)@.len() as int,
            )
        }),
{
    ingest_triple(triples, wall_jump_indices, t, cfg)
}

/// C-1 at the in-place boundary: what a caller holds after [`drain_oldest`], restated without
/// the specification functions, for every input.
///
/// The oldest `count` triples are gone, or all of them when fewer are held. A jump whose
/// first triple is gone is forgotten, and every other jump moves down by `count`. Like
/// [`ingest_triple_contract`], this function exists because a theorem cannot name the
/// contract of [`drain_oldest`]. Production calls [`drain_oldest`] itself.
pub fn drain_oldest_contract(triples: &mut Vec<Triple>, wall_jump_indices: &mut Vec<usize>, count: usize)
    ensures
        ({
            let before = old(triples)@;
            let after = final(triples)@;
            let jumps = old(wall_jump_indices)@;
            let rebased = final(wall_jump_indices)@;
            &&& after.len() == (if count < before.len() {
                before.len() - count
            } else {
                0
            })
            &&& forall|i: int| #![trigger after[i]] 0 <= i < after.len() ==> after[i] == before[i + count]
            &&& forall|k: int|
                0 <= k < rebased.len() ==> (#[trigger] rebased[k]) + count <= usize::MAX && jumps.contains(
                    (rebased[k] + count) as usize,
                )
            &&& forall|q: int|
                0 <= q < jumps.len() && (#[trigger] jumps[q]) >= count ==> rebased.contains(
                    (jumps[q] - count) as usize,
                )
            &&& epoch_ok(before) && jumps_ok(jumps, before.len() as int) ==> epoch_ok(after) && jumps_ok(
                rebased,
                after.len() as int,
            )
        }),
{
    proof {
        lemma_rebased_members(wall_jump_indices@, count, wall_jump_indices@.len() as int);
    }
    drain_oldest(triples, wall_jump_indices, count);
}

// ---------------------------------------------------------------------------------------------
// C-3..C-7: monotonic mapping
// ---------------------------------------------------------------------------------------------
/// `cut` separates the triples before `m` from the ones at or after it at its own position.
/// On an ordered epoch this is the number of triples whose monotonic clock is before `m`.
pub open spec fn mono_cut(s: Seq<Triple>, m: i64, cut: int) -> bool {
    &&& 0 <= cut <= s.len()
    &&& cut > 0 ==> s[cut - 1].monotonic_ns < m
    &&& cut < s.len() ==> s[cut].monotonic_ns >= m
}

/// Placement inside the pair `(before, after)` that brackets `m`.
///
/// Without a sleep the anchor assumes the offset of `before`, and the half-width is the
/// whole offset change across the pair. A sleep leaves only the interval between "no sleep
/// before `m`" and "all of it before `m`".
pub open spec fn bracket_placement(before: Triple, after: Triple, cfg: ClockCfg, m: i64) -> Placement {
    let delta = sleep_offset(after) - sleep_offset(before);
    let mapped = m + sleep_offset(before);
    if delta > cfg.sleep_threshold_ns {
        Placement::Bounded {
            min_boottime_ns: mapped as i64,
            max_boottime_ns: (m + sleep_offset(after)) as i64,
            reason: Reason::DeviceSleepSpanned,
        }
    } else if fits_i64(mapped) {
        Placement::Anchored {
            boottime_ns: mapped as i64,
            half_width_ns: saturated(magnitude(delta)),
            kind: AnchorKind::Monotonic,
        }
    } else {
        Placement::Unanchored { reason: Reason::NoClockAnchor }
    }
}

pub open spec fn mono_distance(t: Triple, m: i64) -> int {
    magnitude(t.monotonic_ns - m)
}

/// Smallest monotonic distance from `m` among the first `n` triples (`n >= 1`).
pub open spec fn nearest_mono_distance(s: Seq<Triple>, m: i64, n: int) -> int
    decreases n,
{
    if n <= 1 {
        mono_distance(s[0], m)
    } else {
        let rest = nearest_mono_distance(s, m, n - 1);
        if mono_distance(s[n - 1], m) < rest {
            mono_distance(s[n - 1], m)
        } else {
            rest
        }
    }
}

/// Bound outside every bracketing pair. After the last triple the suspend offset can only
/// have grown. Before the first one it was between zero and the first offset.
pub open spec fn unbracketed_placement(s: Seq<Triple>, m: i64) -> Placement {
    let first = s[0];
    let last = s[s.len() - 1];
    if m >= last.monotonic_ns {
        if fits_i64(m + sleep_offset(last)) {
            Placement::Bounded {
                min_boottime_ns: (m + sleep_offset(last)) as i64,
                max_boottime_ns: i64::MAX,
                reason: Reason::UnbracketedMonotonicExtrapolation,
            }
        } else {
            Placement::Unanchored { reason: Reason::UnbracketedMonotonicExtrapolation }
        }
    } else if fits_i64(m + sleep_offset(first)) && sleep_offset(first) >= 0 {
        Placement::Bounded {
            min_boottime_ns: m,
            max_boottime_ns: (m + sleep_offset(first)) as i64,
            reason: Reason::UnbracketedMonotonicExtrapolation,
        }
    } else {
        Placement::Unanchored { reason: Reason::UnbracketedMonotonicExtrapolation }
    }
}

/// Placement of `m` once the cut is known.
pub open spec fn monotonic_at(s: Seq<Triple>, cfg: ClockCfg, m: i64, cut: int) -> Placement {
    let idx = if cut < 1 {
        1
    } else {
        cut
    };
    if s.len() == 0 {
        Placement::Unanchored { reason: Reason::NoClockAnchor }
    } else if idx < s.len() && s[idx - 1].monotonic_ns <= m <= s[idx].monotonic_ns {
        bracket_placement(s[idx - 1], s[idx], cfg, m)
    } else if s.len() == 1 && s[0].monotonic_ns == m {
        Placement::Anchored { boottime_ns: s[0].boottime_ns, half_width_ns: 0, kind: AnchorKind::Monotonic }
    } else if nearest_mono_distance(s, m, s.len() as int) > cfg.max_anchor_age_ns {
        Placement::Unanchored { reason: Reason::ClockSyncStale }
    } else {
        unbracketed_placement(s, m)
    }
}

pub open spec fn monotonic_placement(s: Seq<Triple>, cfg: ClockCfg, m: i64, r: Placement) -> bool {
    exists|cut: int| #[trigger] mono_cut(s, m, cut) && r == monotonic_at(s, cfg, m, cut)
}

/// Number of leading triples before `monotonic_ns` on an ordered epoch.
fn lower_bound_monotonic(triples: &[Triple], monotonic_ns: i64) -> (cut: usize)
    ensures
        mono_cut(triples@, monotonic_ns, cut as int),
{
    let n = triples.len();
    if n == 0 {
        return 0;
    }
    // The probe order of `slice::partition_point`, so an unordered slice picks the same pair.
    let mut base = 0usize;
    let mut width = n;
    let ghost mut rejected = n as int;
    while width > 1
        invariant
            n == triples@.len(),
            1 <= width,
            base + width <= n,
            base + width - 1 <= rejected <= base + width,
            rejected < n ==> triples@[rejected].monotonic_ns >= monotonic_ns,
            base > 0 ==> triples@[base as int].monotonic_ns < monotonic_ns,
        decreases width,
    {
        let half = width / 2;
        let mid = base + half;
        let before = triples[mid].monotonic_ns < monotonic_ns;
        proof {
            if !before {
                rejected = mid as int;
            }
        }
        if before {
            base = mid;
        }
        width -= half;
    }
    if triples[base].monotonic_ns < monotonic_ns {
        base + 1
    } else {
        base
    }
}

fn place_in_bracket(before: Triple, after: Triple, cfg: ClockCfg, monotonic_ns: i64) -> (r: Placement)
    requires
        before.monotonic_ns <= monotonic_ns <= after.monotonic_ns,
    ensures
        r == bracket_placement(before, after, cfg, monotonic_ns),
{
    let offset = sleep_offset_of(before);
    let sleep_delta = sleep_offset_of(after) - offset;
    let mapped = i128::from(monotonic_ns) + offset;
    if sleep_delta > i128::from(cfg.sleep_threshold_ns) {
        // `mapped >= before.boottime_ns`, `mapped + sleep_delta <= after.boottime_ns` and
        // `sleep_delta > 0`: both ends are `i64` values in this order.
        return Placement::Bounded {
            min_boottime_ns: narrow(mapped),
            max_boottime_ns: narrow(mapped + sleep_delta),
            reason: Reason::DeviceSleepSpanned,
        };
    }
    match i64::try_from(mapped) {
        Ok(boottime_ns) => Placement::Anchored {
            boottime_ns,
            half_width_ns: saturate(magnitude_of(sleep_delta)),
            kind: AnchorKind::Monotonic,
        },
        Err(_) => Placement::Unanchored { reason: Reason::NoClockAnchor },
    }
}

fn nearest_monotonic_distance(triples: &[Triple], monotonic_ns: i64) -> (best: i128)
    requires
        triples@.len() > 0,
    ensures
        best == nearest_mono_distance(triples@, monotonic_ns, triples@.len() as int),
{
    let mono = i128::from(monotonic_ns);
    let mut best = magnitude_of(i128::from(triples[0].monotonic_ns) - mono);
    let mut i = 1usize;
    while i < triples.len()
        invariant
            1 <= i <= triples@.len(),
            mono == monotonic_ns,
            best == nearest_mono_distance(triples@, monotonic_ns, i as int),
        decreases triples@.len() - i,
    {
        let distance = magnitude_of(i128::from(triples[i].monotonic_ns) - mono);
        if distance < best {
            best = distance;
        }
        i += 1;
    }
    best
}

fn bound_unbracketed(triples: &[Triple], monotonic_ns: i64) -> (r: Placement)
    requires
        triples@.len() > 0,
    ensures
        r == unbracketed_placement(triples@, monotonic_ns),
{
    let first = triples[0];
    let last = triples[triples.len() - 1];
    let mono = i128::from(monotonic_ns);
    let stale = Placement::Unanchored { reason: Reason::UnbracketedMonotonicExtrapolation };
    if monotonic_ns >= last.monotonic_ns {
        return match i64::try_from(mono + sleep_offset_of(last)) {
            Ok(min_boottime_ns) => Placement::Bounded {
                min_boottime_ns,
                max_boottime_ns: i64::MAX,
                reason: Reason::UnbracketedMonotonicExtrapolation,
            },
            Err(_) => stale,
        };
    }
    match i64::try_from(mono + sleep_offset_of(first)) {
        Ok(max_boottime_ns) if monotonic_ns <= max_boottime_ns => Placement::Bounded {
            min_boottime_ns: monotonic_ns,
            max_boottime_ns,
            reason: Reason::UnbracketedMonotonicExtrapolation,
        },
        _ => stale,
    }
}

/// Place a monotonic timestamp against the triples of one boot epoch.
///
/// Accepts any slice. The result is exact for the pair the search lands on, and on an ordered
/// epoch that pair is the only one bracketing `monotonic_ns`.
#[must_use]
pub fn map_monotonic(triples: &[Triple], cfg: ClockCfg, monotonic_ns: i64) -> (r: Placement)
    ensures
        monotonic_placement(triples@, cfg, monotonic_ns, r),
{
    let n = triples.len();
    if n == 0 {
        assert(mono_cut(triples@, monotonic_ns, 0));
        return Placement::Unanchored { reason: Reason::NoClockAnchor };
    }
    let cut = lower_bound_monotonic(triples, monotonic_ns);
    let idx = if cut < 1 {
        1
    } else {
        cut
    };
    if idx < n {
        let before = triples[idx - 1];
        let after = triples[idx];
        if before.monotonic_ns <= monotonic_ns && monotonic_ns <= after.monotonic_ns {
            return place_in_bracket(before, after, cfg, monotonic_ns);
        }
    }
    // A single triple has no pair: its own sample was read at one instant.
    if n == 1 && triples[0].monotonic_ns == monotonic_ns {
        return Placement::Anchored {
            boottime_ns: triples[0].boottime_ns,
            half_width_ns: 0,
            kind: AnchorKind::Monotonic,
        };
    }
    if nearest_monotonic_distance(triples, monotonic_ns) > i128::from(cfg.max_anchor_age_ns) {
        return Placement::Unanchored { reason: Reason::ClockSyncStale };
    }
    bound_unbracketed(triples, monotonic_ns)
}

// ---------------------------------------------------------------------------------------------
// C-8..C-10: logcat header wall-clock mapping
// ---------------------------------------------------------------------------------------------
/// A boottime estimate taken from one wall-stable run of triples.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WallFix {
    /// Estimated boottime.
    pub boottime_ns: i64,
    /// Symmetric half-width of the estimate.
    pub half_width_ns: u64,
    /// Boottime distance from the estimate to the nearest triple that produced it.
    pub distance_ns: i128,
}

/// An estimate that lies inside the window of its segment and under the read ceiling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Candidate {
    /// Estimated boottime.
    pub boottime_ns: i64,
    /// Symmetric half-width of the estimate.
    pub half_width_ns: u64,
}

/// The wall clocks of the pair enclose `header`, in either order.
pub open spec fn wall_brackets(before: Triple, after: Triple, header: i64) -> bool {
    ||| before.realtime_ns <= header <= after.realtime_ns
    ||| after.realtime_ns <= header <= before.realtime_ns
}

pub open spec fn wall_brackets_at(s: Seq<Triple>, header: i64, k: int) -> bool {
    wall_brackets(s[k], s[k + 1], header)
}

/// First index `i` in `[from, hi - 1)` whose pair `(i, i + 1)` encloses `header`.
pub open spec fn first_wall_bracket(s: Seq<Triple>, header: i64, from: int, hi: int) -> Option<int>
    decreases hi - from,
{
    if from + 1 >= hi {
        None
    } else if wall_brackets_at(s, header, from) {
        Some(from)
    } else {
        first_wall_bracket(s, header, from + 1, hi)
    }
}

/// Estimate inside an enclosing pair: the midpoint of the two boottimes the pair's wall
/// offsets give, rounded down, with the half-width rounded up so both are covered.
pub open spec fn bracket_fix(before: Triple, after: Triple, header: i64) -> Option<WallFix> {
    let a = header - wall_offset(before);
    let b = header - wall_offset(after);
    let boot_min = if a <= b {
        a
    } else {
        b
    };
    let boot_max = if a <= b {
        b
    } else {
        a
    };
    let span = boot_max - boot_min;
    let mid = boot_min + span / 2;
    let to_before = magnitude(before.boottime_ns - mid);
    let to_after = magnitude(after.boottime_ns - mid);
    if fits_i64(mid) {
        Some(
            WallFix {
                boottime_ns: mid as i64,
                half_width_ns: saturated((span + 1) / 2),
                distance_ns: (if to_before <= to_after {
                    to_before
                } else {
                    to_after
                }) as i128,
            },
        )
    } else {
        None
    }
}

pub open spec fn wall_distance(t: Triple, header: i64) -> int {
    magnitude(t.realtime_ns - header)
}

/// Index in `[lo, hi)` of the first triple at the smallest wall distance (`lo < hi`).
pub open spec fn nearest_wall_index(s: Seq<Triple>, header: i64, lo: int, hi: int) -> int
    decreases hi - lo,
{
    if hi - lo <= 1 {
        lo
    } else {
        let rest = nearest_wall_index(s, header, lo, hi - 1);
        if wall_distance(s[hi - 1], header) < wall_distance(s[rest], header) {
            hi - 1
        } else {
            rest
        }
    }
}

/// Estimate from the nearest triple of `[lo, hi)`. Its half-width is the larger wall-offset
/// change against its neighbours inside the range.
pub open spec fn nearest_fix(s: Seq<Triple>, header: i64, lo: int, hi: int) -> Option<WallFix> {
    let k = nearest_wall_index(s, header, lo, hi);
    let offset = wall_offset(s[k]);
    let mapped = header - offset;
    let prev_drift = if k > lo {
        magnitude(wall_offset(s[k - 1]) - offset)
    } else {
        0
    };
    let next_drift = if k + 1 < hi {
        magnitude(wall_offset(s[k + 1]) - offset)
    } else {
        0
    };
    if fits_i64(mapped) {
        Some(
            WallFix {
                boottime_ns: mapped as i64,
                half_width_ns: saturated(
                    if prev_drift >= next_drift {
                        prev_drift
                    } else {
                        next_drift
                    },
                ),
                distance_ns: magnitude(s[k].boottime_ns - mapped) as i128,
            },
        )
    } else {
        None
    }
}

/// Estimate inside the wall-stable range `[lo, hi)`: the first enclosing pair when there is
/// one, otherwise the nearest triple.
pub open spec fn segment_fix(s: Seq<Triple>, header: i64, lo: int, hi: int) -> Option<WallFix> {
    if lo >= hi {
        None
    } else {
        match first_wall_bracket(s, header, lo, hi) {
            Some(i) => bracket_fix(s[i], s[i + 1], header),
            None => nearest_fix(s, header, lo, hi),
        }
    }
}

/// A logcat line cannot be written after the device read it, up to the wall-jump tolerance.
pub open spec fn under_read_ceiling(boottime_ns: i64, read: Option<i64>, cfg: ClockCfg) -> bool {
    match read {
        Some(read_bt) => boottime_ns <= read_bt + cfg.wall_jump_threshold_ns,
        None => true,
    }
}

/// Placement in an epoch without wall jumps.
pub open spec fn stable_placement(s: Seq<Triple>, cfg: ClockCfg, header: i64, read: Option<i64>) -> Placement {
    match segment_fix(s, header, 0, s.len() as int) {
        None => Placement::Unanchored { reason: Reason::NoClockAnchor },
        Some(fix) => if fix.distance_ns > cfg.max_anchor_age_ns {
            match read {
                Some(read_bt) => Placement::Bounded {
                    min_boottime_ns: i64::MIN,
                    max_boottime_ns: read_bt,
                    reason: Reason::ClockSyncStale,
                },
                None => Placement::Unanchored { reason: Reason::ClockSyncStale },
            }
        } else if !under_read_ceiling(fix.boottime_ns, read, cfg) {
            Placement::Bounded {
                min_boottime_ns: i64::MIN,
                max_boottime_ns: read.unwrap(),
                reason: Reason::DeviceWallJumpSpanned,
            }
        } else {
            Placement::Anchored {
                boottime_ns: fix.boottime_ns,
                half_width_ns: fix.half_width_ns,
                kind: AnchorKind::LogcatHeaderWall,
            }
        },
    }
}

/// The device read the line while the wall clock was jumping across the pair `(j, j + 1)`.
pub open spec fn read_in_jump(s: Seq<Triple>, j: usize, read_bt: i64) -> bool {
    s[j as int].boottime_ns <= read_bt <= s[j + 1].boottime_ns
}

pub open spec fn read_in_any_jump(s: Seq<Triple>, jumps: Seq<usize>, read_bt: i64) -> bool {
    exists|k: int| 0 <= k < jumps.len() && read_in_jump(s, #[trigger] jumps[k], read_bt)
}

/// A candidate before the jump `(j, j + 1)` read after the jump began: the header may belong
/// to either side.
pub open spec fn spans_jump(s: Seq<Triple>, j: usize, candidate_bt: i64, read_bt: i64) -> bool {
    &&& candidate_bt <= s[j + 1].boottime_ns
    &&& read_bt >= s[j as int].boottime_ns
    &&& candidate_bt <= s[j as int].boottime_ns
}

pub open spec fn spans_any_jump(s: Seq<Triple>, jumps: Seq<usize>, candidate_bt: i64, read_bt: i64) -> bool {
    exists|k: int| 0 <= k < jumps.len() && spans_jump(s, #[trigger] jumps[k], candidate_bt, read_bt)
}

/// First triple index of wall-stable segment `seg`. Segment `0` starts the epoch and segment
/// `k + 1` starts after jump `k`.
pub open spec fn segment_start(jumps: Seq<usize>, seg: int) -> int {
    if seg <= 0 {
        0
    } else {
        jumps[seg - 1] + 1
    }
}

/// One past the last triple index of segment `seg` in an epoch of `n` triples.
pub open spec fn segment_end(jumps: Seq<usize>, n: int, seg: int) -> int {
    if seg < jumps.len() {
        jumps[seg] + 1
    } else {
        n
    }
}

/// The estimate of `[lo, hi)` when it is within the anchor age of that range and under the
/// read ceiling.
pub open spec fn range_candidate(
    s: Seq<Triple>,
    cfg: ClockCfg,
    header: i64,
    read: Option<i64>,
    lo: int,
    hi: int,
) -> Option<Candidate> {
    match segment_fix(s, header, lo, hi) {
        None => None,
        Some(fix) => if s[lo].boottime_ns - cfg.max_anchor_age_ns <= fix.boottime_ns <= s[hi
            - 1].boottime_ns + cfg.max_anchor_age_ns && under_read_ceiling(fix.boottime_ns, read, cfg) {
            Some(Candidate { boottime_ns: fix.boottime_ns, half_width_ns: fix.half_width_ns })
        } else {
            None
        },
    }
}

pub open spec fn segment_candidate(
    s: Seq<Triple>,
    jumps: Seq<usize>,
    cfg: ClockCfg,
    header: i64,
    read: Option<i64>,
    seg: int,
) -> Option<Candidate> {
    range_candidate(s, cfg, header, read, segment_start(jumps, seg), segment_end(jumps, s.len() as int, seg))
}

/// Candidates of the first `segs` segments, in segment order.
pub open spec fn candidates_upto(
    s: Seq<Triple>,
    jumps: Seq<usize>,
    cfg: ClockCfg,
    header: i64,
    read: Option<i64>,
    segs: int,
) -> Seq<Candidate>
    decreases segs,
{
    if segs <= 0 {
        Seq::empty()
    } else {
        let head = candidates_upto(s, jumps, cfg, header, read, segs - 1);
        match segment_candidate(s, jumps, cfg, header, read, segs - 1) {
            Some(c) => head.push(c),
            None => head,
        }
    }
}

/// Smallest boottime at or below `ceiling` among the first `n` candidates.
pub open spec fn lowest_until(c: Seq<Candidate>, ceiling: i64, n: int) -> Option<i64>
    decreases n,
{
    if n <= 0 {
        None
    } else {
        let rest = lowest_until(c, ceiling, n - 1);
        let bt = c[n - 1].boottime_ns;
        if bt > ceiling {
            rest
        } else {
            match rest {
                Some(low) => if low <= bt {
                    Some(low)
                } else {
                    Some(bt)
                },
                None => Some(bt),
            }
        }
    }
}

/// Largest boottime among the first `n` candidates.
pub open spec fn highest(c: Seq<Candidate>, n: int) -> Option<i64>
    decreases n,
{
    if n <= 0 {
        None
    } else {
        let bt = c[n - 1].boottime_ns;
        match highest(c, n - 1) {
            Some(high) => if high >= bt {
                Some(high)
            } else {
                Some(bt)
            },
            None => Some(bt),
        }
    }
}

/// Placement when the candidates do not single out one segment. A read ceiling is the only
/// upper bound. A lower bound exists only when several segments produced candidates.
pub open spec fn degraded_placement(c: Seq<Candidate>, read: Option<i64>) -> Placement {
    let n = c.len() as int;
    match read {
        Some(read_bt) => Placement::Bounded {
            min_boottime_ns: if n >= 2 {
                match lowest_until(c, read_bt, n) {
                    Some(low) => low,
                    None => i64::MIN,
                }
            } else {
                i64::MIN
            },
            max_boottime_ns: read_bt,
            reason: Reason::DeviceWallJumpSpanned,
        },
        None => if n >= 2 {
            match (lowest_until(c, i64::MAX, n), highest(c, n)) {
                (Some(low), Some(high)) => Placement::Bounded {
                    min_boottime_ns: low,
                    max_boottime_ns: high,
                    reason: Reason::DeviceWallJumpSpanned,
                },
                _ => Placement::Unanchored { reason: Reason::DeviceWallJumpSpanned },
            }
        } else {
            Placement::Unanchored { reason: Reason::DeviceWallJumpSpanned }
        },
    }
}

/// Placement of a logcat header wall-clock timestamp.
pub open spec fn logcat_placement(
    s: Seq<Triple>,
    jumps: Seq<usize>,
    cfg: ClockCfg,
    header: i64,
    read: Option<i64>,
) -> Placement {
    let c = candidates_upto(s, jumps, cfg, header, read, jumps.len() as int + 1);
    if s.len() == 0 {
        Placement::Unanchored { reason: Reason::NoClockAnchor }
    } else if jumps.len() == 0 {
        stable_placement(s, cfg, header, read)
    } else if read is Some && read_in_any_jump(s, jumps, read.unwrap()) {
        Placement::Bounded {
            min_boottime_ns: i64::MIN,
            max_boottime_ns: read.unwrap(),
            reason: Reason::DeviceWallJumpSpanned,
        }
    } else if c.len() == 1 && !(read is Some && spans_any_jump(s, jumps, c[0].boottime_ns, read.unwrap())) {
        Placement::Anchored {
            boottime_ns: c[0].boottime_ns,
            half_width_ns: c[0].half_width_ns,
            kind: AnchorKind::LogcatHeaderWall,
        }
    } else {
        degraded_placement(c, read)
    }
}

fn brackets_wall(before: Triple, after: Triple, header_wall_ns: i64) -> (r: bool)
    ensures
        r == wall_brackets(before, after, header_wall_ns),
{
    (before.realtime_ns <= header_wall_ns && header_wall_ns <= after.realtime_ns) || (after.realtime_ns
        <= header_wall_ns && header_wall_ns <= before.realtime_ns)
}

fn fix_in_bracket(before: Triple, after: Triple, header_wall_ns: i64) -> (r: Option<WallFix>)
    ensures
        r == bracket_fix(before, after, header_wall_ns),
{
    let header = i128::from(header_wall_ns);
    let from_before = header - wall_offset_of(before);
    let from_after = header - wall_offset_of(after);
    let (boot_min, boot_max) = if from_before <= from_after {
        (from_before, from_after)
    } else {
        (from_after, from_before)
    };
    let span = boot_max - boot_min;
    let mid = boot_min + span / 2;
    match i64::try_from(mid) {
        Ok(boottime_ns) => {
            let to_before = magnitude_of(i128::from(before.boottime_ns) - mid);
            let to_after = magnitude_of(i128::from(after.boottime_ns) - mid);
            Some(
                WallFix {
                    boottime_ns,
                    half_width_ns: saturate((span + 1) / 2),
                    distance_ns: if to_before <= to_after {
                        to_before
                    } else {
                        to_after
                    },
                },
            )
        },
        Err(_) => None,
    }
}

fn fix_at_nearest(triples: &[Triple], lo: usize, hi: usize, header_wall_ns: i64) -> (r: Option<WallFix>)
    requires
        lo < hi <= triples@.len(),
    ensures
        r == nearest_fix(triples@, header_wall_ns, lo as int, hi as int),
{
    let header = i128::from(header_wall_ns);
    let mut k = lo;
    let mut best = magnitude_of(i128::from(triples[lo].realtime_ns) - header);
    let mut i = lo + 1;
    while i < hi
        invariant
            lo < i <= hi <= triples@.len(),
            header == header_wall_ns,
            lo <= k < i,
            k == nearest_wall_index(triples@, header_wall_ns, lo as int, i as int),
            best == wall_distance(triples@[k as int], header_wall_ns),
        decreases hi - i,
    {
        let distance = magnitude_of(i128::from(triples[i].realtime_ns) - header);
        if distance < best {
            k = i;
            best = distance;
        }
        i += 1;
    }
    let nearest = triples[k];
    let offset = wall_offset_of(nearest);
    let mapped = header - offset;
    let mut drift = 0i128;
    if k > lo {
        drift = magnitude_of(wall_offset_of(triples[k - 1]) - offset);
    }
    if k + 1 < hi {
        let next = magnitude_of(wall_offset_of(triples[k + 1]) - offset);
        if next > drift {
            drift = next;
        }
    }
    match i64::try_from(mapped) {
        Ok(boottime_ns) => Some(
            WallFix {
                boottime_ns,
                half_width_ns: saturate(drift),
                distance_ns: magnitude_of(i128::from(nearest.boottime_ns) - mapped),
            },
        ),
        Err(_) => None,
    }
}

/// `map_wall_in_stable_segment` over the index range `[lo, hi)`.
fn fix_in_segment(triples: &[Triple], lo: usize, hi: usize, header_wall_ns: i64) -> (r: Option<WallFix>)
    requires
        lo <= hi <= triples@.len(),
    ensures
        r == segment_fix(triples@, header_wall_ns, lo as int, hi as int),
{
    if lo >= hi {
        return None;
    }
    let mut i = lo;
    while i + 1 < hi
        invariant
            lo <= i < hi <= triples@.len(),
            first_wall_bracket(triples@, header_wall_ns, lo as int, hi as int) == first_wall_bracket(
                triples@,
                header_wall_ns,
                i as int,
                hi as int,
            ),
        decreases hi - i,
    {
        if brackets_wall(triples[i], triples[i + 1], header_wall_ns) {
            return fix_in_bracket(triples[i], triples[i + 1], header_wall_ns);
        }
        i += 1;
    }
    fix_at_nearest(triples, lo, hi, header_wall_ns)
}

fn respects_read_ceiling(boottime_ns: i64, read_boottime_ns: Option<i64>, cfg: ClockCfg) -> (r: bool)
    ensures
        r == under_read_ceiling(boottime_ns, read_boottime_ns, cfg),
{
    match read_boottime_ns {
        Some(read_bt) => i128::from(boottime_ns) <= i128::from(read_bt) + i128::from(
            cfg.wall_jump_threshold_ns,
        ),
        None => true,
    }
}

/// `map_logcat_stable_epoch`: the whole epoch is one wall-stable segment.
fn place_in_stable_epoch(
    triples: &[Triple],
    cfg: ClockCfg,
    header_wall_ns: i64,
    read_boottime_ns: Option<i64>,
) -> (r: Placement)
    ensures
        r == stable_placement(triples@, cfg, header_wall_ns, read_boottime_ns),
{
    let Some(fix) = fix_in_segment(triples, 0, triples.len(), header_wall_ns) else {
        return Placement::Unanchored { reason: Reason::NoClockAnchor };
    };
    if fix.distance_ns > i128::from(cfg.max_anchor_age_ns) {
        // A delayed line can predate every triple: only the read bounds it.
        return match read_boottime_ns {
            Some(read_bt) => Placement::Bounded {
                min_boottime_ns: i64::MIN,
                max_boottime_ns: read_bt,
                reason: Reason::ClockSyncStale,
            },
            None => Placement::Unanchored { reason: Reason::ClockSyncStale },
        };
    }
    match read_boottime_ns {
        // Written after it was read: an unseen wall jump moved the header.
        Some(read_bt) if !respects_read_ceiling(fix.boottime_ns, read_boottime_ns, cfg) => Placement::Bounded {
            min_boottime_ns: i64::MIN,
            max_boottime_ns: read_bt,
            reason: Reason::DeviceWallJumpSpanned,
        },
        _ => Placement::Anchored {
            boottime_ns: fix.boottime_ns,
            half_width_ns: fix.half_width_ns,
            kind: AnchorKind::LogcatHeaderWall,
        },
    }
}

fn read_inside_jump(triples: &[Triple], wall_jump_indices: &[usize], read_bt: i64) -> (r: bool)
    requires
        jumps_ok(wall_jump_indices@, triples@.len() as int),
    ensures
        r == read_in_any_jump(triples@, wall_jump_indices@, read_bt),
{
    let mut k = 0usize;
    while k < wall_jump_indices.len()
        invariant
            k <= wall_jump_indices@.len(),
            jumps_ok(wall_jump_indices@, triples@.len() as int),
            forall|q: int| 0 <= q < k ==> !read_in_jump(triples@, #[trigger] wall_jump_indices@[q], read_bt),
        decreases wall_jump_indices@.len() - k,
    {
        assert(wall_jump_indices@[k as int] + 1 < triples@.len());
        let j = wall_jump_indices[k];
        let jump_start = triples[j].boottime_ns;
        let jump_end = triples[j + 1].boottime_ns;
        if jump_start <= read_bt && read_bt <= jump_end {
            return true;
        }
        k += 1;
    }
    false
}

fn candidate_spans_jump(triples: &[Triple], wall_jump_indices: &[usize], candidate_bt: i64, read_bt: i64) -> (r:
    bool)
    requires
        jumps_ok(wall_jump_indices@, triples@.len() as int),
    ensures
        r == spans_any_jump(triples@, wall_jump_indices@, candidate_bt, read_bt),
{
    let mut k = 0usize;
    while k < wall_jump_indices.len()
        invariant
            k <= wall_jump_indices@.len(),
            jumps_ok(wall_jump_indices@, triples@.len() as int),
            forall|q: int|
                0 <= q < k ==> !spans_jump(triples@, #[trigger] wall_jump_indices@[q], candidate_bt, read_bt),
        decreases wall_jump_indices@.len() - k,
    {
        assert(wall_jump_indices@[k as int] + 1 < triples@.len());
        let j = wall_jump_indices[k];
        let jump_start = triples[j].boottime_ns;
        let jump_end = triples[j + 1].boottime_ns;
        if candidate_bt <= jump_end && read_bt >= jump_start && candidate_bt <= jump_start {
            return true;
        }
        k += 1;
    }
    false
}

fn candidate_in_range(
    triples: &[Triple],
    lo: usize,
    hi: usize,
    cfg: ClockCfg,
    header_wall_ns: i64,
    read_boottime_ns: Option<i64>,
) -> (r: Option<Candidate>)
    requires
        lo < hi <= triples@.len(),
    ensures
        r == range_candidate(triples@, cfg, header_wall_ns, read_boottime_ns, lo as int, hi as int),
{
    let fix = fix_in_segment(triples, lo, hi, header_wall_ns)?;
    let at = i128::from(fix.boottime_ns);
    let age = i128::from(cfg.max_anchor_age_ns);
    let within_segment = i128::from(triples[lo].boottime_ns) - age <= at && at <= i128::from(
        triples[hi - 1].boottime_ns,
    ) + age;
    if within_segment && respects_read_ceiling(fix.boottime_ns, read_boottime_ns, cfg) {
        Some(Candidate { boottime_ns: fix.boottime_ns, half_width_ns: fix.half_width_ns })
    } else {
        None
    }
}

/// `collect_wall_segment_candidates`: one candidate at most per wall-stable segment.
fn collect_candidates(
    triples: &[Triple],
    wall_jump_indices: &[usize],
    cfg: ClockCfg,
    header_wall_ns: i64,
    read_boottime_ns: Option<i64>,
) -> (out: Vec<Candidate>)
    requires
        triples@.len() > 0,
        jumps_ok(wall_jump_indices@, triples@.len() as int),
    ensures
        out@ == candidates_upto(
            triples@,
            wall_jump_indices@,
            cfg,
            header_wall_ns,
            read_boottime_ns,
            wall_jump_indices@.len() as int + 1,
        ),
{
    let n = triples.len();
    let mut out = Vec::new();
    let mut lo = 0usize;
    let mut seg = 0usize;
    while seg < wall_jump_indices.len()
        invariant
            seg <= wall_jump_indices@.len(),
            n == triples@.len(),
            n > 0,
            jumps_ok(wall_jump_indices@, triples@.len() as int),
            lo == segment_start(wall_jump_indices@, seg as int),
            lo < triples@.len(),
            out@ == candidates_upto(
                triples@,
                wall_jump_indices@,
                cfg,
                header_wall_ns,
                read_boottime_ns,
                seg as int,
            ),
        decreases wall_jump_indices@.len() - seg,
    {
        assert(wall_jump_indices@[seg as int] + 1 < triples@.len());
        proof {
            if seg > 0 {
                assert(wall_jump_indices@[seg - 1] < wall_jump_indices@[seg as int]);
            }
        }
        let hi = wall_jump_indices[seg] + 1;
        if let Some(candidate) = candidate_in_range(triples, lo, hi, cfg, header_wall_ns, read_boottime_ns) {
            out.push(candidate);
        }
        lo = hi;
        seg += 1;
    }
    if let Some(candidate) = candidate_in_range(triples, lo, n, cfg, header_wall_ns, read_boottime_ns) {
        out.push(candidate);
    }
    out
}

fn lowest_boottime_until(candidates: &[Candidate], ceiling: i64) -> (r: Option<i64>)
    ensures
        r == lowest_until(candidates@, ceiling, candidates@.len() as int),
{
    let mut low: Option<i64> = None;
    let mut i = 0usize;
    while i < candidates.len()
        invariant
            i <= candidates@.len(),
            low == lowest_until(candidates@, ceiling, i as int),
        decreases candidates@.len() - i,
    {
        let bt = candidates[i].boottime_ns;
        if bt <= ceiling {
            low = match low {
                Some(seen) if seen <= bt => Some(seen),
                _ => Some(bt),
            };
        }
        i += 1;
    }
    low
}

fn highest_boottime(candidates: &[Candidate]) -> (r: Option<i64>)
    ensures
        r == highest(candidates@, candidates@.len() as int),
{
    let mut high: Option<i64> = None;
    let mut i = 0usize;
    while i < candidates.len()
        invariant
            i <= candidates@.len(),
            high == highest(candidates@, i as int),
        decreases candidates@.len() - i,
    {
        let bt = candidates[i].boottime_ns;
        high = match high {
            Some(seen) if seen >= bt => Some(seen),
            _ => Some(bt),
        };
        i += 1;
    }
    high
}

/// `degrade_ambiguous_logcat`: never invent a lower bound from the triples or the read.
fn degrade_ambiguous(candidates: &[Candidate], read_boottime_ns: Option<i64>) -> (r: Placement)
    ensures
        r == degraded_placement(candidates@, read_boottime_ns),
{
    let several = candidates.len() >= 2;
    if let Some(read_bt) = read_boottime_ns {
        let floor = if several {
            lowest_boottime_until(candidates, read_bt)
        } else {
            None
        };
        return Placement::Bounded {
            min_boottime_ns: floor.unwrap_or(i64::MIN),
            max_boottime_ns: read_bt,
            reason: Reason::DeviceWallJumpSpanned,
        };
    }
    let unplaced = Placement::Unanchored { reason: Reason::DeviceWallJumpSpanned };
    if !several {
        return unplaced;
    }
    match (lowest_boottime_until(candidates, i64::MAX), highest_boottime(candidates)) {
        (Some(low), Some(high)) => Placement::Bounded {
            min_boottime_ns: low,
            max_boottime_ns: high,
            reason: Reason::DeviceWallJumpSpanned,
        },
        _ => unplaced,
    }
}

/// Place a logcat header wall-clock timestamp against the triples of one boot epoch.
///
/// `wall_jump_indices[k]` marks a wall-clock jump between the triples at that index and the
/// next one. `read_boottime_ns` is the device boottime at which the line was read, a causal
/// ceiling for when it was written.
#[must_use]
pub fn map_logcat_wall(
    triples: &[Triple],
    wall_jump_indices: &[usize],
    cfg: ClockCfg,
    header_wall_ns: i64,
    read_boottime_ns: Option<i64>,
) -> (r: Placement)
    requires
        jumps_ok(wall_jump_indices@, triples@.len() as int),
    ensures
        r == logcat_placement(triples@, wall_jump_indices@, cfg, header_wall_ns, read_boottime_ns),
{
    if triples.is_empty() {
        return Placement::Unanchored { reason: Reason::NoClockAnchor };
    }
    if wall_jump_indices.is_empty() {
        return place_in_stable_epoch(triples, cfg, header_wall_ns, read_boottime_ns);
    }
    if let Some(read_bt) = read_boottime_ns {
        // A line read during a jump has no lower bound: logd may have buffered it.
        if read_inside_jump(triples, wall_jump_indices, read_bt) {
            return Placement::Bounded {
                min_boottime_ns: i64::MIN,
                max_boottime_ns: read_bt,
                reason: Reason::DeviceWallJumpSpanned,
            };
        }
    }
    let candidates = collect_candidates(triples, wall_jump_indices, cfg, header_wall_ns, read_boottime_ns);
    if candidates.len() == 1 {
        let only = candidates[0];
        let spans_jump = match read_boottime_ns {
            Some(read_bt) => candidate_spans_jump(triples, wall_jump_indices, only.boottime_ns, read_bt),
            None => false,
        };
        if !spans_jump {
            return Placement::Anchored {
                boottime_ns: only.boottime_ns,
                half_width_ns: only.half_width_ns,
                kind: AnchorKind::LogcatHeaderWall,
            };
        }
    }
    degrade_ambiguous(candidates.as_slice(), read_boottime_ns)
}

// ---------------------------------------------------------------------------------------------
// Theorems at the executable boundary
// ---------------------------------------------------------------------------------------------
/// C-2: every entry but the logcat mapping accepts every input ([`ingest_triple`] and
/// [`drain_oldest`] declare no precondition either), and the logcat mapping accepts every
/// epoch whose jump indices those two maintain.
pub proof fn lemma_kernel_accepts_all_inputs(
    prev: Option<Triple>,
    before: Triple,
    after: Triple,
    cfg: ClockCfg,
    triples: &[Triple],
    wall_jump_indices: &[usize],
    drained: usize,
    at_ns: i64,
    read: Option<i64>,
    probe_a: (u64, i64, i64),
    probe_b: (u64, i64, i64),
)
    ensures
        wall_jump_between.requires((before, after, cfg.wall_jump_threshold_ns)),
        ingest_step.requires((prev, after, cfg)),
        rebase_jumps.requires((wall_jump_indices, drained)),
        map_monotonic.requires((triples, cfg, at_ns)),
        jumps_ok(wall_jump_indices@, triples@.len() as int) ==> map_logcat_wall.requires(
            (triples, wall_jump_indices, cfg, at_ns, read),
        ),
        prefer_probe.requires((probe_a, probe_b)),
{
}

/// The pair `(i, i + 1)` encloses the monotonic timestamp `m`.
pub open spec fn mono_brackets(s: Seq<Triple>, m: i64, i: int) -> bool {
    &&& 0 <= i
    &&& i + 1 < s.len()
    &&& s[i].monotonic_ns <= m <= s[i + 1].monotonic_ns
}

/// `x` lies between `a` and `b`, in either order.
pub open spec fn between(x: int, a: int, b: int) -> bool {
    a <= x <= b || b <= x <= a
}

/// On an ordered epoch the cut is the number of triples before `m`, so it is unique.
pub proof fn lemma_cut_unique(s: Seq<Triple>, m: i64, a: int, b: int)
    requires
        epoch_ok(s),
        mono_cut(s, m, a),
        mono_cut(s, m, b),
    ensures
        a == b,
{
    if a < b {
        assert(s[a].monotonic_ns <= s[b - 1].monotonic_ns);
    } else if b < a {
        assert(s[b].monotonic_ns <= s[a - 1].monotonic_ns);
    }
}

/// On an ordered epoch the placement is a function of the timestamp.
pub proof fn lemma_monotonic_unique(s: Seq<Triple>, cfg: ClockCfg, m: i64, cut: int, r: Placement)
    requires
        epoch_ok(s),
        mono_cut(s, m, cut),
        monotonic_placement(s, cfg, m, r),
    ensures
        r == monotonic_at(s, cfg, m, cut),
{
    let chosen = choose|c: int| #[trigger] mono_cut(s, m, c) && r == monotonic_at(s, cfg, m, c);
    lemma_cut_unique(s, m, chosen, cut);
}

proof fn lemma_nearest_mono_distance(s: Seq<Triple>, m: i64, n: int)
    requires
        1 <= n <= s.len(),
    ensures
        forall|i: int| 0 <= i < n ==> nearest_mono_distance(s, m, n) <= mono_distance(#[trigger] s[i], m),
        exists|i: int| 0 <= i < n && nearest_mono_distance(s, m, n) == mono_distance(#[trigger] s[i], m),
    decreases n,
{
    if n > 1 {
        lemma_nearest_mono_distance(s, m, n - 1);
        let rest = nearest_mono_distance(s, m, n - 1);
        let k = choose|i: int| 0 <= i < n - 1 && rest == mono_distance(#[trigger] s[i], m);
        if mono_distance(s[n - 1], m) < rest {
            assert(nearest_mono_distance(s, m, n) == mono_distance(s[n - 1], m));
        } else {
            assert(nearest_mono_distance(s, m, n) == mono_distance(s[k], m));
        }
    } else {
        assert(nearest_mono_distance(s, m, n) == mono_distance(s[0], m));
    }
}

/// C-3, C-4: what a bracketing pair yields. The anchor covers every boottime the pair's two
/// suspend offsets allow, whichever way the offset moved.
proof fn lemma_bracket_placement(before: Triple, after: Triple, cfg: ClockCfg, m: i64)
    requires
        before.monotonic_ns <= m <= after.monotonic_ns,
    ensures
        ({
            let a = before.boottime_ns + (m - before.monotonic_ns);
            let b = after.boottime_ns - (after.monotonic_ns - m);
            bracket_placement(before, after, cfg, m) == if b - a > cfg.sleep_threshold_ns {
                Placement::Bounded { min_boottime_ns: a as i64, max_boottime_ns: b as i64, reason: Reason::DeviceSleepSpanned }
            } else if i64::MIN <= a <= i64::MAX {
                Placement::Anchored { boottime_ns: a as i64,
                    half_width_ns: vstd::math::min(vstd::math::abs(b - a) as int, u64::MAX as int) as u64,
                    kind: AnchorKind::Monotonic }
            } else {
                Placement::Unanchored { reason: Reason::NoClockAnchor }
            }
        }),
        match bracket_placement(before, after, cfg, m) {
            Placement::Anchored { boottime_ns, half_width_ns, kind } => {
                &&& kind == AnchorKind::Monotonic
                &&& boottime_ns == m + sleep_offset(before)
                &&& sleep_offset(after) - sleep_offset(before) <= cfg.sleep_threshold_ns
                &&& forall|x: i64| #[trigger]
                    between(x as int, m + sleep_offset(before), m + sleep_offset(after)) ==> boottime_ns
                        - half_width_ns <= x <= boottime_ns + half_width_ns
            },
            Placement::Bounded { min_boottime_ns, max_boottime_ns, reason } => {
                &&& reason == Reason::DeviceSleepSpanned
                &&& min_boottime_ns == m + sleep_offset(before)
                &&& max_boottime_ns == m + sleep_offset(after)
                &&& max_boottime_ns - min_boottime_ns > cfg.sleep_threshold_ns
            },
            Placement::Unanchored { reason } => reason == Reason::NoClockAnchor,
        },
{
}

/// C-3, C-4, C-6, C-7: the result of [`map_monotonic`] for any slice.
pub proof fn lemma_map_monotonic_result(triples: &[Triple], cfg: ClockCfg, monotonic_ns: i64, r: Placement)
    requires
        map_monotonic.ensures((triples, cfg, monotonic_ns), r),
    ensures
        triples@.len() == 0 ==> r == (Placement::Unanchored { reason: Reason::NoClockAnchor }),
        triples@.len() == 1 && triples@[0].monotonic_ns == monotonic_ns ==> r == (Placement::Anchored {
            boottime_ns: triples@[0].boottime_ns,
            half_width_ns: 0,
            kind: AnchorKind::Monotonic,
        }),
        match r {
            Placement::Anchored { boottime_ns, half_width_ns, kind } => {
                &&& kind == AnchorKind::Monotonic
                &&& triples@.len() == 1 ==> triples@[0].monotonic_ns == monotonic_ns
                &&& triples@.len() != 1 ==> exists|i: int|
                    {
                        &&& #[trigger] mono_brackets(triples@, monotonic_ns, i)
                        &&& boottime_ns == monotonic_ns + sleep_offset(triples@[i])
                        &&& sleep_offset(triples@[i + 1]) - sleep_offset(triples@[i]) <= cfg.sleep_threshold_ns
                        &&& forall|x: i64| #[trigger]
                            between(
                                x as int,
                                monotonic_ns + sleep_offset(triples@[i]),
                                monotonic_ns + sleep_offset(triples@[i + 1]),
                            ) ==> boottime_ns - half_width_ns <= x <= boottime_ns + half_width_ns
                    }
            },
            Placement::Bounded { min_boottime_ns, max_boottime_ns, reason } => {
                let first = triples@[0];
                let last = triples@[triples@.len() - 1];
                &&& min_boottime_ns <= max_boottime_ns
                &&& triples@.len() > 0
                &&& reason == Reason::DeviceSleepSpanned ==> exists|i: int|
                    {
                        &&& #[trigger] mono_brackets(triples@, monotonic_ns, i)
                        &&& min_boottime_ns == monotonic_ns + sleep_offset(triples@[i])
                        &&& max_boottime_ns == monotonic_ns + sleep_offset(triples@[i + 1])
                        &&& max_boottime_ns - min_boottime_ns > cfg.sleep_threshold_ns
                    }
                &&& reason != Reason::DeviceSleepSpanned ==> {
                    &&& reason == Reason::UnbracketedMonotonicExtrapolation
                    &&& monotonic_ns >= last.monotonic_ns ==> min_boottime_ns == monotonic_ns + sleep_offset(last)
                        && max_boottime_ns == i64::MAX
                    &&& monotonic_ns < last.monotonic_ns ==> min_boottime_ns == monotonic_ns && max_boottime_ns
                        == monotonic_ns + sleep_offset(first)
                    &&& exists|i: int|
                        0 <= i < triples@.len() && mono_distance(#[trigger] triples@[i], monotonic_ns)
                            <= cfg.max_anchor_age_ns
                }
            },
            Placement::Unanchored { reason } => {
                &&& reason == Reason::NoClockAnchor || reason == Reason::ClockSyncStale || reason
                    == Reason::UnbracketedMonotonicExtrapolation
                &&& reason == Reason::ClockSyncStale ==> forall|i: int|
                    0 <= i < triples@.len() ==> mono_distance(#[trigger] triples@[i], monotonic_ns)
                        > cfg.max_anchor_age_ns
            },
        },
{
    let s = triples@;
    let cut = choose|cut: int| #[trigger] mono_cut(s, monotonic_ns, cut) && r == monotonic_at(s, cfg, monotonic_ns, cut);
    let idx = if cut < 1 {
        1
    } else {
        cut
    };
    if s.len() > 0 {
        lemma_nearest_mono_distance(s, monotonic_ns, s.len() as int);
        if idx < s.len() && s[idx - 1].monotonic_ns <= monotonic_ns <= s[idx].monotonic_ns {
            assert(mono_brackets(s, monotonic_ns, idx - 1));
            lemma_bracket_placement(s[idx - 1], s[idx], cfg, monotonic_ns);
        }
    }
}

/// C-1 and C-2 use these predicates at the caller boundary. Pin their meaning for
/// arbitrary sequences, including long epochs that no concrete example enumerates.
pub proof fn lemma_epoch_shape(s: Seq<Triple>, j: Seq<usize>, n: int)
    ensures
        epoch_ok(s) == (forall|a: int, b: int|
            0 <= a < b < s.len() ==> {
                &&& (#[trigger] s[a]).boottime_ns <= (#[trigger] s[b]).boottime_ns
                &&& s[a].monotonic_ns <= s[b].monotonic_ns
            }),
        jumps_ok(j, n) == ((forall|k: int| 0 <= k < j.len() ==> (#[trigger] j[k]) + 1 < n) && (
        forall|a: int, b: int| 0 <= a < b < j.len() ==> (#[trigger] j[a]) < (#[trigger] j[b]))),
{
}

/// C-4: the selected pair fixes the variant, center, and exact (unsaturated) width.
/// Mathematical endpoints can be outside i64. Containment here is over integers.
pub proof fn lemma_selected_mono_pair(
    triples: &[Triple],
    cfg: ClockCfg,
    m: i64,
    i: int,
    r: Placement,
)
    requires
        epoch_ok(triples@),
        map_monotonic.ensures((triples, cfg, m), r),
        0 <= i,
        i + 1 < triples@.len(),
        triples@[i].monotonic_ns <= m <= triples@[i + 1].monotonic_ns,
        i == 0 || triples@[i].monotonic_ns < m,
    ensures
        ({
            let a = triples@[i].boottime_ns + (m - triples@[i].monotonic_ns);
            let b = triples@[i + 1].boottime_ns - (triples@[i + 1].monotonic_ns - m);
            if b - a > cfg.sleep_threshold_ns {
                r == (Placement::Bounded {
                    min_boottime_ns: a as i64,
                    max_boottime_ns: b as i64,
                    reason: Reason::DeviceSleepSpanned,
                })
            } else if i64::MIN <= a <= i64::MAX {
                &&& r == (Placement::Anchored {
                    boottime_ns: a as i64,
                    half_width_ns: vstd::math::abs(b - a) as u64,
                    kind: AnchorKind::Monotonic,
                })
                &&& r matches Placement::Anchored { boottime_ns, half_width_ns, .. } ==> {
                    &&& half_width_ns == vstd::math::abs(b - a)
                    &&& boottime_ns - half_width_ns <= a <= boottime_ns + half_width_ns
                    &&& boottime_ns - half_width_ns <= b <= boottime_ns + half_width_ns
                }
            } else {
                r == (Placement::Unanchored { reason: Reason::NoClockAnchor })
            }
        }),
{
    let s = triples@;
    let cut = if s[i].monotonic_ns < m {
        i + 1
    } else {
        0
    };
    assert(mono_cut(s, m, cut));
    lemma_monotonic_unique(s, cfg, m, cut, r);
    assert(s[i].boottime_ns <= s[i + 1].boottime_ns);
}

/// C-6: outside an ordered epoch the nearest endpoint fixes freshness, the other
/// bound, and the exact failure reason when a bound is unrepresentable.
pub proof fn lemma_outside_mono_epoch(triples: &[Triple], cfg: ClockCfg, m: i64, r: Placement)
    requires
        epoch_ok(triples@),
        map_monotonic.ensures((triples, cfg, m), r),
        triples@.len() > 0,
        m < triples@[0].monotonic_ns || m > triples@[triples@.len() - 1].monotonic_ns,
    ensures
        ({
            let first = triples@[0];
            let last = triples@[triples@.len() - 1];
            let before = m < first.monotonic_ns;
            let distance = if before {
                first.monotonic_ns - m
            } else {
                m - last.monotonic_ns
            };
            let edge = if before {
                first.boottime_ns - distance
            } else {
                last.boottime_ns + distance
            };
            if distance > cfg.max_anchor_age_ns {
                r == (Placement::Unanchored { reason: Reason::ClockSyncStale })
            } else if edge < i64::MIN || edge > i64::MAX || (before && edge < m) {
                r == (Placement::Unanchored { reason: Reason::UnbracketedMonotonicExtrapolation })
            } else {
                r == (Placement::Bounded {
                    min_boottime_ns: if before {
                        m
                    } else {
                        edge as i64
                    },
                    max_boottime_ns: if before {
                        edge as i64
                    } else {
                        i64::MAX
                    },
                    reason: Reason::UnbracketedMonotonicExtrapolation,
                })
            }
        }),
{
    let s = triples@;
    let n = s.len() as int;
    let before = m < s[0].monotonic_ns;
    let edge = if before {
        0
    } else {
        n - 1
    };
    let cut = if before {
        0
    } else {
        n
    };
    lemma_monotonic_unique(s, cfg, m, cut, r);
    lemma_nearest_mono_distance(s, m, n);
    let k = choose|k: int|
        0 <= k < n && nearest_mono_distance(s, m, n) == mono_distance(#[trigger] s[k], m);
    assert(s[0].monotonic_ns <= s[k].monotonic_ns <= s[n - 1].monotonic_ns);
    assert(nearest_mono_distance(s, m, n) == mono_distance(s[edge], m));
}

/// Index of the first triple of the pair that the search uses for a cut.
pub open spec fn bracket_index(cut: int) -> int {
    if cut < 1 {
        0
    } else {
        cut - 1
    }
}

/// C-5 on cuts. With `i1 < i2` the later anchor is at or after the triple that closes the
/// first pair, and the earlier anchor is at most one offset change of that pair before it.
/// Only the earlier cut has to be the search result: an anchor at `c2` already says that its
/// pair encloses `m2`.
proof fn lemma_order_at(s: Seq<Triple>, cfg: ClockCfg, m1: i64, m2: i64, c1: int, c2: int)
    requires
        epoch_ok(s),
        mono_cut(s, m1, c1),
        m1 <= m2,
    ensures
        match (monotonic_at(s, cfg, m1, c1), monotonic_at(s, cfg, m2, c2)) {
            (
                Placement::Anchored { boottime_ns: b1, half_width_ns: hw1, .. },
                Placement::Anchored { boottime_ns: b2, .. },
            ) => {
                let i1 = bracket_index(c1);
                &&& b1 - hw1 <= b2
                &&& s.len() >= 2 && sleep_offset(s[i1]) <= sleep_offset(s[i1 + 1]) ==> b1 <= b2
                &&& s.len() >= 2 ==> mono_brackets(s, m1, i1)
                &&& s.len() < 2 ==> b1 == b2
            },
            _ => true,
        },
{
    let r1 = monotonic_at(s, cfg, m1, c1);
    let r2 = monotonic_at(s, cfg, m2, c2);
    if r1 is Anchored && r2 is Anchored && s.len() >= 2 {
        let i1 = bracket_index(c1);
        let i2 = bracket_index(c2);
        assert(mono_brackets(s, m1, i1));
        assert(mono_brackets(s, m2, i2));
        // Both clocks are ordered across each pair, so neither half-width saturates.
        assert(s[i1].boottime_ns <= s[i1 + 1].boottime_ns && s[i1].monotonic_ns <= s[i1 + 1].monotonic_ns);
        if i1 < i2 {
            assert(s[i1 + 1].boottime_ns <= s[i2].boottime_ns);
        } else if i2 < i1 {
            // `m2 <= s[i2 + 1] <= s[i1] <= m1 <= m2` puts `m1` on triple `i1`, which the cut of
            // `m1` then has to exclude.
            assert(s[i2 + 1].monotonic_ns <= s[i1].monotonic_ns);
            assert(false);
        }
    }
}

/// C-5 (finding F1): anchors of ordered monotonic timestamps can step backwards, but never by
/// more than the half-width of the earlier one.
pub proof fn lemma_monotonic_order(
    triples: &[Triple],
    cfg: ClockCfg,
    m1: i64,
    m2: i64,
    r1: Placement,
    r2: Placement,
)
    requires
        epoch_ok(triples@),
        map_monotonic.ensures((triples, cfg, m1), r1),
        map_monotonic.ensures((triples, cfg, m2), r2),
        m1 <= m2,
    ensures
        match (r1, r2) {
            (
                Placement::Anchored { boottime_ns: b1, half_width_ns: hw1, .. },
                Placement::Anchored { boottime_ns: b2, .. },
            ) => b1 - hw1 <= b2,
            _ => true,
        },
{
    let s = triples@;
    let c1 = choose|c: int| #[trigger] mono_cut(s, m1, c) && r1 == monotonic_at(s, cfg, m1, c);
    let c2 = choose|c: int| #[trigger] mono_cut(s, m2, c) && r2 == monotonic_at(s, cfg, m2, c);
    lemma_order_at(s, cfg, m1, m2, c1, c2);
}

/// C-5, exact order: when the suspend offset does not decrease across any pair enclosing the
/// earlier timestamp, the anchors keep the order of the timestamps.
pub proof fn lemma_monotonic_order_exact(
    triples: &[Triple],
    cfg: ClockCfg,
    m1: i64,
    m2: i64,
    r1: Placement,
    r2: Placement,
)
    requires
        epoch_ok(triples@),
        map_monotonic.ensures((triples, cfg, m1), r1),
        map_monotonic.ensures((triples, cfg, m2), r2),
        m1 <= m2,
        forall|i: int| #[trigger]
            mono_brackets(triples@, m1, i) ==> sleep_offset(triples@[i]) <= sleep_offset(triples@[i + 1]),
    ensures
        match (r1, r2) {
            (Placement::Anchored { boottime_ns: b1, .. }, Placement::Anchored { boottime_ns: b2, .. }) => b1
                <= b2,
            _ => true,
        },
{
    let s = triples@;
    let c1 = choose|c: int| #[trigger] mono_cut(s, m1, c) && r1 == monotonic_at(s, cfg, m1, c);
    let c2 = choose|c: int| #[trigger] mono_cut(s, m2, c) && r2 == monotonic_at(s, cfg, m2, c);
    lemma_order_at(s, cfg, m1, m2, c1, c2);
}

/// C-5, one pair: two timestamps that the search places in the same pair keep their exact
/// distance and share one half-width. A timestamp equal to the first triple of the pair
/// belongs to the pair before it, except at the start of the epoch. The first pair needs no
/// lower bound: a timestamp before the first triple has no anchor.
pub proof fn lemma_monotonic_same_bracket(
    triples: &[Triple],
    cfg: ClockCfg,
    m1: i64,
    m2: i64,
    i: int,
    r1: Placement,
    r2: Placement,
)
    requires
        epoch_ok(triples@),
        map_monotonic.ensures((triples, cfg, m1), r1),
        map_monotonic.ensures((triples, cfg, m2), r2),
        m1 <= m2,
        0 <= i,
        i + 1 < triples@.len(),
        m2 <= triples@[i + 1].monotonic_ns,
        i == 0 || triples@[i].monotonic_ns < m1,
    ensures
        match (r1, r2) {
            (
                Placement::Anchored { boottime_ns: b1, half_width_ns: hw1, .. },
                Placement::Anchored { boottime_ns: b2, half_width_ns: hw2, .. },
            ) => b2 - b1 == m2 - m1 && hw1 == hw2,
            _ => true,
        },
{
    let s = triples@;
    let c1: int = if s[i].monotonic_ns < m1 {
        i + 1
    } else {
        0
    };
    let c2: int = if s[i].monotonic_ns < m2 {
        i + 1
    } else {
        0
    };
    assert(mono_cut(s, m1, c1));
    assert(mono_cut(s, m2, c2));
    lemma_monotonic_unique(s, cfg, m1, c1, r1);
    lemma_monotonic_unique(s, cfg, m2, c2, r2);
}

/// The first enclosing pair of `[from, hi)`, if any, and that no earlier pair encloses.
pub proof fn lemma_first_wall_bracket(s: Seq<Triple>, header: i64, from: int, hi: int)
    ensures
        match first_wall_bracket(s, header, from, hi) {
            Some(i) => {
                &&& from <= i
                &&& i + 1 < hi
                &&& wall_brackets_at(s, header, i)
                &&& forall|k: int| from <= k < i ==> !#[trigger] wall_brackets_at(s, header, k)
            },
            None => forall|k: int| from <= k && k + 1 < hi ==> !#[trigger] wall_brackets_at(s, header, k),
        },
    decreases hi - from,
{
    if from + 1 < hi && !wall_brackets_at(s, header, from) {
        lemma_first_wall_bracket(s, header, from + 1, hi);
    }
}

/// The nearest triple of `[lo, hi)` in wall time, the first one on a tie.
pub proof fn lemma_nearest_wall_index(s: Seq<Triple>, header: i64, lo: int, hi: int)
    requires
        lo < hi,
    ensures
        ({
            let k = nearest_wall_index(s, header, lo, hi);
            &&& lo <= k < hi
            &&& forall|i: int| lo <= i < hi ==> wall_distance(s[k], header) <= wall_distance(#[trigger] s[i], header)
            &&& forall|i: int| lo <= i < k ==> wall_distance(s[k], header) < wall_distance(#[trigger] s[i], header)
        }),
    decreases hi - lo,
{
    if hi - lo > 1 {
        lemma_nearest_wall_index(s, header, lo, hi - 1);
    }
}

/// C-9: the estimate inside a pair is the floor of the midpoint of the two boottimes its wall
/// offsets give, and its half-width is the ceiling of half their distance. It reaches the
/// upper one exactly and the lower one within a nanosecond, and never saturates.
pub proof fn lemma_bracket_fix(before: Triple, after: Triple, header: i64)
    ensures
        match bracket_fix(before, after, header) {
            Some(fix) => {
                let a = header - (before.realtime_ns - before.boottime_ns);
                let b = header - (after.realtime_ns - after.boottime_ns);
                let boot_min = if a <= b {
                    a
                } else {
                    b
                };
                let boot_max = if a <= b {
                    b
                } else {
                    a
                };
                &&& fix.boottime_ns == boot_min + (boot_max - boot_min) / 2
                &&& fix.half_width_ns == (boot_max - boot_min + 1) / 2
                &&& fix.boottime_ns + fix.half_width_ns == boot_max
                &&& boot_min - 1 <= fix.boottime_ns - fix.half_width_ns <= boot_min
                &&& fix.distance_ns == magnitude(before.boottime_ns - fix.boottime_ns) || fix.distance_ns
                    == magnitude(after.boottime_ns - fix.boottime_ns)
                &&& fix.distance_ns <= magnitude(before.boottime_ns - fix.boottime_ns)
                &&& fix.distance_ns <= magnitude(after.boottime_ns - fix.boottime_ns)
            },
            None => true,
        },
{
}

/// What an epoch without wall jumps yields.
proof fn lemma_stable_placement(s: Seq<Triple>, cfg: ClockCfg, header: i64, read: Option<i64>)
    ensures
        match stable_placement(s, cfg, header, read) {
            Placement::Anchored { boottime_ns, half_width_ns, kind } => {
                &&& kind == AnchorKind::LogcatHeaderWall
                &&& under_read_ceiling(boottime_ns, read, cfg)
                &&& segment_fix(s, header, 0, s.len() as int) matches Some(fix) && fix.boottime_ns == boottime_ns
                    && fix.half_width_ns == half_width_ns && fix.distance_ns <= cfg.max_anchor_age_ns
            },
            Placement::Bounded { min_boottime_ns, max_boottime_ns, reason } => {
                &&& min_boottime_ns == i64::MIN
                &&& read == Some(max_boottime_ns)
                &&& reason == Reason::ClockSyncStale || reason == Reason::DeviceWallJumpSpanned
            },
            Placement::Unanchored { reason } => reason == Reason::NoClockAnchor || (reason
                == Reason::ClockSyncStale && read is None),
        },
{
}

proof fn lemma_lowest_until(c: Seq<Candidate>, ceiling: i64, n: int)
    ensures
        match lowest_until(c, ceiling, n) {
            Some(low) => {
                &&& low <= ceiling
                &&& exists|q: int| 0 <= q < n && (#[trigger] c[q]).boottime_ns == low
                &&& forall|q: int| 0 <= q < n && (#[trigger] c[q]).boottime_ns <= ceiling ==> low <= c[q].boottime_ns
            },
            None => forall|q: int| 0 <= q < n ==> (#[trigger] c[q]).boottime_ns > ceiling,
        },
    decreases n,
{
    if n > 0 {
        lemma_lowest_until(c, ceiling, n - 1);
        let rest = lowest_until(c, ceiling, n - 1);
        let bt = c[n - 1].boottime_ns;
        if bt <= ceiling {
            match rest {
                Some(low) => {
                    let q = choose|q: int| 0 <= q < n - 1 && (#[trigger] c[q]).boottime_ns == low;
                    if low <= bt {
                        assert(c[q].boottime_ns == low);
                    } else {
                        assert(c[n - 1].boottime_ns == bt);
                    }
                },
                None => {
                    assert(c[n - 1].boottime_ns == bt);
                },
            }
        } else if let Some(low) = rest {
            let q = choose|q: int| 0 <= q < n - 1 && (#[trigger] c[q]).boottime_ns == low;
            assert(c[q].boottime_ns == low);
        }
    }
}

proof fn lemma_highest(c: Seq<Candidate>, n: int)
    requires
        0 <= n <= c.len(),
    ensures
        match highest(c, n) {
            Some(high) => {
                &&& exists|q: int| 0 <= q < n && (#[trigger] c[q]).boottime_ns == high
                &&& forall|q: int| 0 <= q < n ==> (#[trigger] c[q]).boottime_ns <= high
            },
            None => n == 0,
        },
    decreases n,
{
    if n > 0 {
        lemma_highest(c, n - 1);
        let bt = c[n - 1].boottime_ns;
        match highest(c, n - 1) {
            Some(high) => {
                let q = choose|q: int| 0 <= q < n - 1 && (#[trigger] c[q]).boottime_ns == high;
                if high >= bt {
                    assert(c[q].boottime_ns == high);
                } else {
                    assert(c[n - 1].boottime_ns == bt);
                }
            },
            None => {
                assert(c[n - 1].boottime_ns == bt);
            },
        }
    }
}

/// What ambiguous candidates yield: never a point, never a bound above the read, and without
/// a read exactly the hull of the candidates.
proof fn lemma_degraded_placement(c: Seq<Candidate>, read: Option<i64>)
    ensures
        read matches Some(t) ==> degraded_placement(c, read) == (Placement::Bounded {
            min_boottime_ns: if c.len() >= 2 && lowest_until(c, t, c.len() as int) is Some {
                lowest_until(c, t, c.len() as int).unwrap()
            } else { i64::MIN },
            max_boottime_ns: t, reason: Reason::DeviceWallJumpSpanned,
        }),
        match degraded_placement(c, read) {
            Placement::Anchored { .. } => false,
            Placement::Bounded { min_boottime_ns, max_boottime_ns, reason } => {
                &&& reason == Reason::DeviceWallJumpSpanned
                &&& min_boottime_ns <= max_boottime_ns
                &&& read is Some ==> {
                    &&& read == Some(max_boottime_ns)
                    &&& min_boottime_ns == i64::MIN || {
                        &&& c.len() >= 2
                        &&& exists|q: int| 0 <= q < c.len() && (#[trigger] c[q]).boottime_ns == min_boottime_ns
                        &&& forall|q: int|
                            0 <= q < c.len() && (#[trigger] c[q]).boottime_ns <= max_boottime_ns
                                ==> min_boottime_ns <= c[q].boottime_ns
                    }
                }
                &&& read is None ==> {
                    &&& c.len() >= 2
                    &&& exists|q: int| 0 <= q < c.len() && (#[trigger] c[q]).boottime_ns == min_boottime_ns
                    &&& exists|q: int| 0 <= q < c.len() && (#[trigger] c[q]).boottime_ns == max_boottime_ns
                    &&& forall|q: int|
                        0 <= q < c.len() ==> min_boottime_ns <= (#[trigger] c[q]).boottime_ns <= max_boottime_ns
                }
            },
            Placement::Unanchored { reason } => reason == Reason::DeviceWallJumpSpanned && read is None && c.len()
                < 2,
        },
{
    let n = c.len() as int;
    match read {
        Some(read_bt) => {
            lemma_lowest_until(c, read_bt, n);
        },
        None => {
            lemma_lowest_until(c, i64::MAX, n);
            lemma_highest(c, n);
            if n >= 2 {
                assert(c[0].boottime_ns <= i64::MAX);
            }
        },
    }
}

/// C-10: every candidate is the candidate of one of the segments.
proof fn lemma_candidates_sound(
    s: Seq<Triple>,
    jumps: Seq<usize>,
    cfg: ClockCfg,
    header: i64,
    read: Option<i64>,
    segs: int,
)
    requires
        0 <= segs,
    ensures
        ({
            let c = candidates_upto(s, jumps, cfg, header, read, segs);
            &&& c.len() <= segs
            &&& forall|q: int|
                0 <= q < c.len() ==> exists|seg: int|
                    0 <= seg < segs && #[trigger] segment_candidate(s, jumps, cfg, header, read, seg) == Some(
                        #[trigger] c[q],
                    )
        }),
    decreases segs,
{
    if segs > 0 {
        lemma_candidates_sound(s, jumps, cfg, header, read, segs - 1);
        let head = candidates_upto(s, jumps, cfg, header, read, segs - 1);
        let c = candidates_upto(s, jumps, cfg, header, read, segs);
        assert forall|q: int| 0 <= q < c.len() implies exists|seg: int|
            0 <= seg < segs && #[trigger] segment_candidate(s, jumps, cfg, header, read, seg) == Some(
                #[trigger] c[q],
            ) by {
            if q < head.len() {
                let seg = choose|seg: int|
                    0 <= seg < segs - 1 && #[trigger] segment_candidate(s, jumps, cfg, header, read, seg) == Some(
                        head[q],
                    );
                assert(c[q] == head[q]);
                assert(segment_candidate(s, jumps, cfg, header, read, seg) == Some(c[q]));
            } else {
                assert(segment_candidate(s, jumps, cfg, header, read, segs - 1) == Some(c[q]));
            }
        }
    }
}

/// C-10: every segment that has a candidate contributes it.
proof fn lemma_candidates_complete(
    s: Seq<Triple>,
    jumps: Seq<usize>,
    cfg: ClockCfg,
    header: i64,
    read: Option<i64>,
    segs: int,
)
    ensures
        ({
            let c = candidates_upto(s, jumps, cfg, header, read, segs);
            forall|seg: int|
                0 <= seg < segs && (#[trigger] segment_candidate(s, jumps, cfg, header, read, seg)) is Some
                    ==> exists|q: int|
                    0 <= q < c.len() && Some(#[trigger] c[q]) == segment_candidate(s, jumps, cfg, header, read, seg)
        }),
    decreases segs,
{
    if segs > 0 {
        lemma_candidates_complete(s, jumps, cfg, header, read, segs - 1);
        let head = candidates_upto(s, jumps, cfg, header, read, segs - 1);
        let c = candidates_upto(s, jumps, cfg, header, read, segs);
        assert forall|seg: int|
            0 <= seg < segs && (#[trigger] segment_candidate(s, jumps, cfg, header, read, seg)) is Some implies exists|
            q: int,
        |
            0 <= q < c.len() && Some(#[trigger] c[q]) == segment_candidate(s, jumps, cfg, header, read, seg) by {
            if seg < segs - 1 {
                let q = choose|q: int|
                    0 <= q < head.len() && Some(#[trigger] head[q]) == segment_candidate(
                        s,
                        jumps,
                        cfg,
                        header,
                        read,
                        seg,
                    );
                assert(c[q] == head[q]);
            } else {
                assert(Some(c[c.len() - 1]) == segment_candidate(s, jumps, cfg, header, read, seg));
            }
        }
    }
}

/// C-10: a single candidate comes from exactly one segment, and no other segment has one.
proof fn lemma_single_candidate(
    s: Seq<Triple>,
    jumps: Seq<usize>,
    cfg: ClockCfg,
    header: i64,
    read: Option<i64>,
    segs: int,
) -> (seg: int)
    requires
        candidates_upto(s, jumps, cfg, header, read, segs).len() == 1,
    ensures
        0 <= seg < segs,
        segment_candidate(s, jumps, cfg, header, read, seg) == Some(
            candidates_upto(s, jumps, cfg, header, read, segs)[0],
        ),
        forall|other: int|
            0 <= other < segs && other != seg ==> (#[trigger] segment_candidate(
                s,
                jumps,
                cfg,
                header,
                read,
                other,
            )) is None,
    decreases segs,
{
    let head = candidates_upto(s, jumps, cfg, header, read, segs - 1);
    if segment_candidate(s, jumps, cfg, header, read, segs - 1) is Some {
        assert(head.len() == 0);
        lemma_candidates_complete(s, jumps, cfg, header, read, segs - 1);
        segs - 1
    } else {
        lemma_single_candidate(s, jumps, cfg, header, read, segs - 1)
    }
}

/// C-3, C-8: the result of [`map_logcat_wall`].
///
/// A read bounds every result from above: an anchor lies at most the wall-jump tolerance
/// after it, and a bound ends exactly on it. A read during a wall jump is only ever that
/// bound, without a lower end.
pub proof fn lemma_map_logcat_result(
    triples: &[Triple],
    wall_jump_indices: &[usize],
    cfg: ClockCfg,
    header_wall_ns: i64,
    read: Option<i64>,
    r: Placement,
)
    requires
        jumps_ok(wall_jump_indices@, triples@.len() as int),
        map_logcat_wall.ensures((triples, wall_jump_indices, cfg, header_wall_ns, read), r),
    ensures
        triples@.len() == 0 ==> r == (Placement::Unanchored { reason: Reason::NoClockAnchor }),
        match r {
            Placement::Anchored { boottime_ns, kind, .. } => {
                &&& kind == AnchorKind::LogcatHeaderWall
                &&& read matches Some(read_bt) ==> boottime_ns <= read_bt + cfg.wall_jump_threshold_ns
            },
            Placement::Bounded { min_boottime_ns, max_boottime_ns, reason } => {
                &&& min_boottime_ns <= max_boottime_ns
                &&& read matches Some(read_bt) ==> max_boottime_ns == read_bt
                &&& read is None ==> wall_jump_indices@.len() > 0
                &&& reason == Reason::ClockSyncStale || reason == Reason::DeviceWallJumpSpanned
                &&& reason == Reason::ClockSyncStale ==> wall_jump_indices@.len() == 0 && min_boottime_ns
                    == i64::MIN
            },
            Placement::Unanchored { reason } => {
                &&& reason == Reason::NoClockAnchor || reason == Reason::ClockSyncStale || reason
                    == Reason::DeviceWallJumpSpanned
                &&& reason == Reason::DeviceWallJumpSpanned ==> read is None && wall_jump_indices@.len() > 0
                &&& reason == Reason::ClockSyncStale ==> read is None && wall_jump_indices@.len() == 0
                &&& reason == Reason::NoClockAnchor ==> wall_jump_indices@.len() == 0
            },
        },
        read matches Some(read_bt) ==> (triples@.len() > 0 && (exists|k: int| {
            let j = #[trigger] wall_jump_indices@[k];
            &&& 0 <= k < wall_jump_indices@.len()
            &&& triples@[j as int].boottime_ns <= read_bt <= triples@[j + 1].boottime_ns
        })
            ==> r == (Placement::Bounded {
            min_boottime_ns: i64::MIN,
            max_boottime_ns: read_bt,
            reason: Reason::DeviceWallJumpSpanned,
        })),
{
    let s = triples@;
    let jumps = wall_jump_indices@;
    let segs = jumps.len() as int + 1;
    let c = candidates_upto(s, jumps, cfg, header_wall_ns, read, segs);
    lemma_stable_placement(s, cfg, header_wall_ns, read);
    lemma_degraded_placement(c, read);
    if c.len() == 1 {
        let seg = lemma_single_candidate(s, jumps, cfg, header_wall_ns, read, segs);
        assert(under_read_ceiling(c[0].boottime_ns, read, cfg));
    }
}

/// C-9 at the boundary: an anchor in an epoch without wall jumps whose first enclosing pair
/// is `(i, i + 1)`.
pub proof fn lemma_logcat_stable_bracket(
    triples: &[Triple],
    wall_jump_indices: &[usize],
    cfg: ClockCfg,
    header_wall_ns: i64,
    read: Option<i64>,
    i: int,
    r: Placement,
)
    requires
        map_logcat_wall.ensures((triples, wall_jump_indices, cfg, header_wall_ns, read), r),
        wall_jump_indices@.len() == 0,
        0 <= i,
        i + 1 < triples@.len(),
        wall_brackets_at(triples@, header_wall_ns, i),
        forall|k: int| 0 <= k < i ==> !#[trigger] wall_brackets_at(triples@, header_wall_ns, k),
    ensures
        ({
            let a = header_wall_ns - (triples@[i].realtime_ns - triples@[i].boottime_ns);
            let b = header_wall_ns - (triples@[i + 1].realtime_ns - triples@[i + 1].boottime_ns);
            let boot_min = if a <= b {
                a
            } else {
                b
            };
            let boot_max = if a <= b {
                b
            } else {
                a
            };
            let mid = boot_min + (boot_max - boot_min) / 2;
            &&& r matches Placement::Anchored { boottime_ns, half_width_ns, kind } ==> {
                &&& kind == AnchorKind::LogcatHeaderWall
                &&& boottime_ns == mid
                &&& half_width_ns == (boot_max - boot_min + 1) / 2
                &&& boottime_ns + half_width_ns == boot_max
                &&& boot_min - 1 <= boottime_ns - half_width_ns <= boot_min
                &&& magnitude(triples@[i].boottime_ns - boottime_ns) <= cfg.max_anchor_age_ns || magnitude(
                    triples@[i + 1].boottime_ns - boottime_ns,
                ) <= cfg.max_anchor_age_ns
            }
            &&& r == (Placement::Unanchored { reason: Reason::NoClockAnchor }) <==> !(i64::MIN <= mid
                <= i64::MAX)
        }),
{
    let s = triples@;
    lemma_first_wall_bracket(s, header_wall_ns, 0, s.len() as int);
    assert(first_wall_bracket(s, header_wall_ns, 0, s.len() as int) == Some(i));
    lemma_bracket_fix(s[i], s[i + 1], header_wall_ns);
    lemma_stable_placement(s, cfg, header_wall_ns, read);
}

/// The nearest-triple path at the boundary: an anchor in an epoch without wall jumps where no
/// pair encloses the header.
pub proof fn lemma_logcat_stable_nearest(
    triples: &[Triple],
    wall_jump_indices: &[usize],
    cfg: ClockCfg,
    header_wall_ns: i64,
    read: Option<i64>,
    r: Placement,
)
    requires
        map_logcat_wall.ensures((triples, wall_jump_indices, cfg, header_wall_ns, read), r),
        wall_jump_indices@.len() == 0,
        forall|k: int| 0 <= k && k + 1 < triples@.len() ==> !#[trigger] wall_brackets_at(triples@, header_wall_ns, k),
    ensures
        r matches Placement::Anchored { boottime_ns, half_width_ns, .. } ==> exists|k: int|
            {
                &&& 0 <= k < triples@.len()
                &&& boottime_ns == header_wall_ns - wall_offset(#[trigger] triples@[k])
                &&& wall_distance(triples@[k], header_wall_ns) <= cfg.max_anchor_age_ns
                &&& forall|i: int|
                    0 <= i < triples@.len() ==> wall_distance(triples@[k], header_wall_ns) <= wall_distance(
                        #[trigger] triples@[i],
                        header_wall_ns,
                    )
                &&& k > 0 ==> half_width_ns == u64::MAX || half_width_ns >= magnitude(
                    wall_offset(triples@[k - 1]) - wall_offset(triples@[k]),
                )
                &&& k + 1 < triples@.len() ==> half_width_ns == u64::MAX || half_width_ns >= magnitude(
                    wall_offset(triples@[k + 1]) - wall_offset(triples@[k]),
                )
            },
{
    let s = triples@;
    let n = s.len() as int;
    lemma_first_wall_bracket(s, header_wall_ns, 0, n);
    lemma_stable_placement(s, cfg, header_wall_ns, read);
    if r is Anchored {
        assert(n > 0);
        assert(first_wall_bracket(s, header_wall_ns, 0, n) is None);
        lemma_nearest_wall_index(s, header_wall_ns, 0, n);
        let k = nearest_wall_index(s, header_wall_ns, 0, n);
        assert(0 <= k < n);
        assert(header_wall_ns - wall_offset(s[k]) == header_wall_ns - wall_offset(s[k]));
    }
}

/// C-10 at the boundary: with wall jumps, an anchor is the candidate of exactly one segment.
/// It lies within the anchor age of that segment, and with a read it is under the read
/// ceiling and not on the far side of a jump the read has passed.
pub proof fn lemma_logcat_anchor_single_segment(
    triples: &[Triple],
    wall_jump_indices: &[usize],
    cfg: ClockCfg,
    header_wall_ns: i64,
    read: Option<i64>,
    r: Placement,
)
    requires
        map_logcat_wall.ensures((triples, wall_jump_indices, cfg, header_wall_ns, read), r),
        wall_jump_indices@.len() > 0,
    ensures
        r matches Placement::Anchored { boottime_ns, half_width_ns, .. } ==> {
            &&& exists|seg: int|
                {
                    &&& 0 <= seg <= wall_jump_indices@.len()
                    &&& #[trigger] segment_candidate(triples@, wall_jump_indices@, cfg, header_wall_ns, read, seg)
                        == Some(Candidate { boottime_ns, half_width_ns })
                    &&& forall|other: int|
                        0 <= other <= wall_jump_indices@.len() && other != seg ==> (#[trigger] segment_candidate(
                            triples@,
                            wall_jump_indices@,
                            cfg,
                            header_wall_ns,
                            read,
                            other,
                        )) is None
                    &&& triples@[segment_start(wall_jump_indices@, seg)].boottime_ns - cfg.max_anchor_age_ns
                        <= boottime_ns <= triples@[segment_end(
                        wall_jump_indices@,
                        triples@.len() as int,
                        seg,
                    ) - 1].boottime_ns + cfg.max_anchor_age_ns
                }
            &&& read matches Some(read_bt) ==> {
                &&& boottime_ns <= read_bt + cfg.wall_jump_threshold_ns
                &&& forall|k: int|
                    0 <= k < wall_jump_indices@.len() ==> {
                        &&& !spans_jump(triples@, #[trigger] wall_jump_indices@[k], boottime_ns, read_bt)
                        &&& !read_in_jump(triples@, wall_jump_indices@[k], read_bt)
                    }
            }
        },
{
    let s = triples@;
    let jumps = wall_jump_indices@;
    let segs = jumps.len() as int + 1;
    let c = candidates_upto(s, jumps, cfg, header_wall_ns, read, segs);
    lemma_degraded_placement(c, read);
    if r is Anchored {
        assert(s.len() > 0);
        assert(c.len() == 1);
        let seg = lemma_single_candidate(s, jumps, cfg, header_wall_ns, read, segs);
        assert(segment_candidate(s, jumps, cfg, header_wall_ns, read, seg) == Some(c[0]));
    }
}

/// The first real-time bracket selects the segment fix. Both directions include
/// equality, also when the wall clock went backwards.
pub proof fn lemma_wall_segment_selection(s: Seq<Triple>, header: i64, lo: int, hi: int, k: int)
    requires
        0 <= lo < hi <= s.len(),
    ensures
        wall_brackets_at(s, header, k) == (s[k].realtime_ns <= header <= s[k + 1].realtime_ns || s[k
            + 1].realtime_ns <= header <= s[k].realtime_ns),
        first_wall_bracket(s, header, lo, hi) matches Some(i) ==> segment_fix(s, header, lo, hi)
            == bracket_fix(s[i], s[i + 1], header),
        first_wall_bracket(s, header, lo, hi) is None ==> segment_fix(s, header, lo, hi)
            == nearest_fix(s, header, lo, hi),
{
}

/// Counting along segment boundaries fixes the candidate sequence even when two
/// distinct segments produce identical times. Soundness and membership alone would
/// allow a duplicate or an omitted candidate.
pub proof fn lemma_candidates_per_segment(
    s: Seq<Triple>,
    j: Seq<usize>,
    cfg: ClockCfg,
    header: i64,
    read: Option<i64>,
    n: int,
)
    requires
        0 <= n <= j.len() + 1,
    ensures
        candidates_upto(s, j, cfg, header, read, n) == Seq::new(n as nat, |k: int| k).filter_map(
            |k: int| segment_candidate(s, j, cfg, header, read, k),
        ),
    decreases n,
{
    if n > 0 {
        lemma_candidates_per_segment(s, j, cfg, header, read, n - 1);
        let ids = Seq::new(n as nat, |k: int| k);
        let prior = Seq::new((n - 1) as nat, |k: int| k);
        assert(ids.drop_last() =~= prior);
        if let Some(c) = segment_candidate(s, j, cfg, header, read, n - 1) {
            let prefix = candidates_upto(s, j, cfg, header, read, n - 1);
            assert(prefix + seq![c] =~= prefix.push(c));
        }
    }
}

/// C-8: use the actual jump endpoints, independently of the predicates used in the loop.
pub proof fn lemma_wall_jump_tests(s: Seq<Triple>, j: usize, read: i64, bt: i64)
    requires
        j + 1 < s.len(),
    ensures
        read_in_jump(s, j, read) == (s[j as int].boottime_ns <= read <= s[j + 1].boottime_ns),
        spans_jump(s, j, bt, read) == (bt <= s[j + 1].boottime_ns && bt <= s[j as int].boottime_ns
            && s[j as int].boottime_ns <= read),
{
}

/// C-9: the segment estimate determines the result in both directions. Freshness
/// includes the threshold, then the causal ceiling includes its tolerance.
pub proof fn lemma_stable_logcat_cases(
    triples: &[Triple],
    jumps: &[usize],
    cfg: ClockCfg,
    header: i64,
    read: Option<i64>,
    r: Placement,
)
    requires
        map_logcat_wall.ensures((triples, jumps, cfg, header, read), r),
        jumps@.len() == 0,
    ensures
        match segment_fix(triples@, header, 0, triples@.len() as int) {
            None => r == (Placement::Unanchored { reason: Reason::NoClockAnchor }),
            Some(f) => if f.distance_ns > cfg.max_anchor_age_ns {
                r == match read {
                    Some(t) => Placement::Bounded {
                        min_boottime_ns: i64::MIN,
                        max_boottime_ns: t,
                        reason: Reason::ClockSyncStale,
                    },
                    None => Placement::Unanchored { reason: Reason::ClockSyncStale },
                }
            } else if read is Some && f.boottime_ns > read.unwrap() + cfg.wall_jump_threshold_ns {
                r == (Placement::Bounded {
                    min_boottime_ns: i64::MIN,
                    max_boottime_ns: read.unwrap(),
                    reason: Reason::DeviceWallJumpSpanned,
                })
            } else {
                r == (Placement::Anchored {
                    boottime_ns: f.boottime_ns,
                    half_width_ns: f.half_width_ns,
                    kind: AnchorKind::LogcatHeaderWall,
                })
            },
        },
{
}

/// C-9: the nearest sample's tie-break, exact uncertainty and fit, on any segment.
pub proof fn lemma_nearest_segment_fix(s: Seq<Triple>, header: i64, lo: int, hi: int)
    requires
        0 <= lo < hi <= s.len(),
    ensures
        ({
            let k = nearest_wall_index(s, header, lo, hi);
            let dist = vstd::math::abs(s[k].realtime_ns - header);
            let off = s[k].realtime_ns - s[k].boottime_ns;
            let left = if lo < k {
                vstd::math::abs(s[k - 1].realtime_ns - s[k - 1].boottime_ns - off) as int
            } else {
                0
            };
            let right = if k + 1 < hi {
                vstd::math::abs(s[k + 1].realtime_ns - s[k + 1].boottime_ns - off) as int
            } else {
                0
            };
            let width = vstd::math::min(u64::MAX as int, vstd::math::max(left, right));
            &&& lo <= k < hi
            &&& forall|i: int|
                lo <= i < hi ==> dist <= vstd::math::abs((#[trigger] s[i]).realtime_ns - header)
            &&& forall|i: int|
                lo <= i < k ==> dist < vstd::math::abs((#[trigger] s[i]).realtime_ns - header)
            &&& nearest_fix(s, header, lo, hi) == (if i64::MIN <= header - off <= i64::MAX {
                Some(
                    WallFix {
                        boottime_ns: (header - off) as i64,
                        half_width_ns: width as u64,
                        distance_ns: dist as i128,
                    },
                )
            } else {
                None
            })
        }),
{
    lemma_nearest_wall_index(s, header, lo, hi);
}

/// C-10: segment boundaries, both range limits, and the read ceiling determine
/// candidacy. Requiring membership in the range alone would allow dropping valid fixes.
pub proof fn lemma_segment_candidate_cases(
    s: Seq<Triple>,
    j: Seq<usize>,
    cfg: ClockCfg,
    header: i64,
    read: Option<i64>,
    k: int,
)
    requires
        0 <= k <= j.len(),
    ensures
        ({
            let lo = if k == 0 {
                0
            } else {
                j[k - 1] + 1
            };
            let hi = if k == j.len() {
                s.len() as int
            } else {
                j[k] + 1
            };
            segment_candidate(s, j, cfg, header, read, k) == match segment_fix(s, header, lo, hi) {
                Some(f) if s[lo].boottime_ns - cfg.max_anchor_age_ns <= f.boottime_ns <= s[hi
                    - 1].boottime_ns + cfg.max_anchor_age_ns && (read is None || f.boottime_ns
                    <= read.unwrap() + cfg.wall_jump_threshold_ns) => Some(
                    Candidate { boottime_ns: f.boottime_ns, half_width_ns: f.half_width_ns },
                ),
                _ => None,
            }
        }),
{
}

/// C-8/C-10: on a jump-bearing epoch, a lone candidate anchors if and only if no
/// jump contains the read or lies between the candidate and the read.
pub proof fn lemma_lone_logcat_candidate(
    triples: &[Triple],
    jumps: &[usize],
    cfg: ClockCfg,
    header: i64,
    read: Option<i64>,
    r: Placement,
)
    requires
        jumps_ok(jumps@, triples@.len() as int),
        jumps@.len() > 0,
        map_logcat_wall.ensures((triples, jumps, cfg, header, read), r),
        candidates_upto(triples@, jumps@, cfg, header, read, jumps@.len() as int + 1).len() == 1,
    ensures
        ({
            let c = candidates_upto(
                triples@,
                jumps@,
                cfg,
                header,
                read,
                jumps@.len() as int + 1,
            )[0];
            let blocked = read matches Some(t) && exists|k: int|
                {
                    let j = #[trigger] jumps@[k];
                    let start = triples@[j as int].boottime_ns;
                    let end = triples@[j + 1].boottime_ns;
                    &&& 0 <= k < jumps@.len()
                    &&& start <= t
                    &&& t <= end || (c.boottime_ns <= start && c.boottime_ns <= end)
                };
            r == if blocked {
                Placement::Bounded {
                    min_boottime_ns: i64::MIN,
                    max_boottime_ns: read.unwrap(),
                    reason: Reason::DeviceWallJumpSpanned,
                }
            } else {
                Placement::Anchored {
                    boottime_ns: c.boottime_ns,
                    half_width_ns: c.half_width_ns,
                    kind: AnchorKind::LogcatHeaderWall,
                }
            }
        }),
{
    assert(jumps@[0] + 1 < triples@.len());
}

/// C-10: when zero or multiple segments remain and the read was outside every
/// jump, use the ambiguous placement for exactly those candidates.
pub proof fn lemma_ambiguous_logcat_cases(
    triples: &[Triple],
    jumps: &[usize],
    cfg: ClockCfg,
    header: i64,
    read: Option<i64>,
    r: Placement,
)
    requires
        jumps_ok(jumps@, triples@.len() as int),
        jumps@.len() > 0,
        map_logcat_wall.ensures((triples, jumps, cfg, header, read), r),
        candidates_upto(triples@, jumps@, cfg, header, read, jumps@.len() as int + 1).len() != 1,
        read matches Some(t) ==> forall|k: int|
            {
                let j = #[trigger] jumps@[k];
                0 <= k < jumps@.len() ==> !(triples@[j as int].boottime_ns <= t <= triples@[j
                    + 1].boottime_ns)
            },
    ensures
        r == degraded_placement(
            candidates_upto(triples@, jumps@, cfg, header, read, jumps@.len() as int + 1),
            read,
        ),
{
    assert(jumps@[0] + 1 < triples@.len());
}

/// C-10: the segment a candidate came from.
proof fn lemma_candidate_segment(
    s: Seq<Triple>,
    jumps: Seq<usize>,
    cfg: ClockCfg,
    header: i64,
    read: Option<i64>,
    segs: int,
    q: int,
) -> (seg: int)
    requires
        0 <= q < candidates_upto(s, jumps, cfg, header, read, segs).len(),
    ensures
        0 <= seg < segs,
        segment_candidate(s, jumps, cfg, header, read, seg) == Some(
            candidates_upto(s, jumps, cfg, header, read, segs)[q],
        ),
{
    let c = candidates_upto(s, jumps, cfg, header, read, segs);
    lemma_candidates_sound(s, jumps, cfg, header, read, segs);
    choose|seg: int|
        0 <= seg < segs && #[trigger] segment_candidate(s, jumps, cfg, header, read, seg) == Some(c[q])
}

/// C-10: an interval holding every collected candidate holds the candidate of every segment.
proof fn lemma_hull_holds_every_segment(
    s: Seq<Triple>,
    jumps: Seq<usize>,
    cfg: ClockCfg,
    header: i64,
    read: Option<i64>,
    segs: int,
    low: i64,
    high: i64,
)
    requires
        0 <= segs,
        forall|q: int|
            0 <= q < candidates_upto(s, jumps, cfg, header, read, segs).len() ==> low <= (#[trigger] candidates_upto(
                s,
                jumps,
                cfg,
                header,
                read,
                segs,
            )[q]).boottime_ns <= high,
    ensures
        forall|seg: int|
            0 <= seg < segs ==> (#[trigger] segment_candidate(s, jumps, cfg, header, read, seg) matches Some(found)
                ==> low <= found.boottime_ns <= high),
{
    let c = candidates_upto(s, jumps, cfg, header, read, segs);
    lemma_candidates_complete(s, jumps, cfg, header, read, segs);
    assert forall|seg: int| 0 <= seg < segs implies (#[trigger] segment_candidate(
        s,
        jumps,
        cfg,
        header,
        read,
        seg,
    ) matches Some(found) ==> low <= found.boottime_ns <= high) by {
        if segment_candidate(s, jumps, cfg, header, read, seg) is Some {
            let q = choose|q: int|
                0 <= q < c.len() && Some(#[trigger] c[q]) == segment_candidate(s, jumps, cfg, header, read, seg);
            assert(low <= c[q].boottime_ns <= high);
        }
    }
}

/// C-10 at the boundary: without a read, a bound is the hull of at least two segment
/// candidates, so every segment that could hold the header is inside it.
pub proof fn lemma_logcat_ambiguous_bound(
    triples: &[Triple],
    wall_jump_indices: &[usize],
    cfg: ClockCfg,
    header_wall_ns: i64,
    r: Placement,
)
    requires
        map_logcat_wall.ensures((triples, wall_jump_indices, cfg, header_wall_ns, None::<i64>), r),
    ensures
        r matches Placement::Bounded { min_boottime_ns, max_boottime_ns, reason } ==> {
            &&& reason == Reason::DeviceWallJumpSpanned
            &&& forall|seg: int|
                0 <= seg <= wall_jump_indices@.len() ==> (#[trigger] segment_candidate(
                    triples@,
                    wall_jump_indices@,
                    cfg,
                    header_wall_ns,
                    None,
                    seg,
                ) matches Some(c) ==> min_boottime_ns <= c.boottime_ns <= max_boottime_ns)
            &&& exists|seg: int|
                0 <= seg <= wall_jump_indices@.len() && (#[trigger] segment_candidate(
                    triples@,
                    wall_jump_indices@,
                    cfg,
                    header_wall_ns,
                    None,
                    seg,
                ) matches Some(c) && c.boottime_ns == min_boottime_ns)
            &&& exists|seg: int|
                0 <= seg <= wall_jump_indices@.len() && (#[trigger] segment_candidate(
                    triples@,
                    wall_jump_indices@,
                    cfg,
                    header_wall_ns,
                    None,
                    seg,
                ) matches Some(c) && c.boottime_ns == max_boottime_ns)
        },
{
    let s = triples@;
    let jumps = wall_jump_indices@;
    let segs = jumps.len() as int + 1;
    let read = None::<i64>;
    let c = candidates_upto(s, jumps, cfg, header_wall_ns, read, segs);
    lemma_stable_placement(s, cfg, header_wall_ns, read);
    lemma_degraded_placement(c, read);
    if let Placement::Bounded { min_boottime_ns, max_boottime_ns, .. } = r {
        let q_min = choose|q: int| 0 <= q < c.len() && (#[trigger] c[q]).boottime_ns == min_boottime_ns;
        let q_max = choose|q: int| 0 <= q < c.len() && (#[trigger] c[q]).boottime_ns == max_boottime_ns;
        let seg_min = lemma_candidate_segment(s, jumps, cfg, header_wall_ns, read, segs, q_min);
        let seg_max = lemma_candidate_segment(s, jumps, cfg, header_wall_ns, read, segs, q_max);
        assert(segment_candidate(s, jumps, cfg, header_wall_ns, read, seg_min) == Some(c[q_min]));
        assert(segment_candidate(s, jumps, cfg, header_wall_ns, read, seg_max) == Some(c[q_max]));
        lemma_hull_holds_every_segment(
            s,
            jumps,
            cfg,
            header_wall_ns,
            read,
            segs,
            min_boottime_ns,
            max_boottime_ns,
        );
    }
}

// ---------------------------------------------------------------------------------------------
// Concrete examples
// ---------------------------------------------------------------------------------------------
/// Shorthand for the triples of the examples below.
pub open spec fn triple_at(boottime_ns: i64, monotonic_ns: i64, realtime_ns: i64) -> Triple {
    Triple { boottime_ns, monotonic_ns, realtime_ns }
}

/// Thresholds of the examples below: sleep above 1000, wall jump above 100, anchor age 1000.
pub open spec fn example_cfg() -> ClockCfg {
    ClockCfg { sleep_threshold_ns: 1000, wall_jump_threshold_ns: 100, max_anchor_age_ns: 1000 }
}

/// C-1 on concrete values: a new epoch is well formed, equal clocks are ordered, either clock
/// running backwards is not, and a jump index needs the triple after it and a strictly larger
/// successor.
pub proof fn example_epoch_invariants()
    ensures
        epoch_ok(Seq::<Triple>::empty()),
        epoch_ok(seq![triple_at(5, 5, 0), triple_at(5, 5, 0)]),
        !epoch_ok(seq![triple_at(5, 1, 0), triple_at(4, 2, 0)]),
        !epoch_ok(seq![triple_at(1, 5, 0), triple_at(2, 4, 0)]),
        jumps_ok(Seq::<usize>::empty(), 0),
        jumps_ok(seq![0usize], 2),
        jumps_ok(seq![0usize, 1], 3),
        !jumps_ok(seq![1usize], 2),
        !jumps_ok(seq![0usize, 0], 3),
{
    let equal = seq![triple_at(5, 5, 0), triple_at(5, 5, 0)];
    assert(equal[0] == triple_at(5, 5, 0) && equal[1] == triple_at(5, 5, 0));
    let boot_back = seq![triple_at(5, 1, 0), triple_at(4, 2, 0)];
    assert(boot_back[0].boottime_ns > boot_back[1].boottime_ns);
    let mono_back = seq![triple_at(1, 5, 0), triple_at(2, 4, 0)];
    assert(mono_back[0].monotonic_ns > mono_back[1].monotonic_ns);
    assert(seq![0usize][0] == 0);
    let pair = seq![0usize, 1];
    assert(pair[0] == 0 && pair[1] == 1);
    assert(seq![1usize][0] + 1 == 2);
    let twice = seq![0usize, 0];
    assert(twice[0] == twice[1]);
}

/// C-1 on concrete values: the first triple is accepted quietly, a backward clock is dropped,
/// and both thresholds are exclusive.
pub proof fn example_ingest()
    ensures
        ({
            let cfg = example_cfg();
            let p = triple_at(100, 100, 1000);
            let quiet = IngestDecision {
                accept: true,
                sleep: false,
                sleep_delta_ns: 0,
                wall_jump: false,
                wall_delta_ns: 0,
            };
            let dropped = IngestDecision { accept: false, ..quiet };
            &&& ingest_decision(None, p, cfg) == quiet
            &&& ingest_decision(Some(p), p, cfg) == quiet
            &&& ingest_decision(Some(p), triple_at(100, 99, 1000), cfg) == dropped
            &&& ingest_decision(Some(p), triple_at(99, 100, 1000), cfg) == dropped
            &&& ingest_decision(Some(p), triple_at(1200, 200, 2100), cfg) == IngestDecision {
                sleep_delta_ns: 1000,
                ..quiet
            }
            &&& ingest_decision(Some(p), triple_at(1201, 200, 2101), cfg) == IngestDecision {
                sleep: true,
                sleep_delta_ns: 1001,
                ..quiet
            }
            &&& ingest_decision(Some(p), triple_at(200, 200, 1200), cfg) == IngestDecision {
                wall_delta_ns: 100,
                ..quiet
            }
            &&& ingest_decision(Some(p), triple_at(200, 200, 1201), cfg) == IngestDecision {
                wall_jump: true,
                wall_delta_ns: 101,
                ..quiet
            }
            &&& ingest_decision(Some(p), triple_at(200, 200, 999), cfg) == IngestDecision {
                wall_jump: true,
                wall_delta_ns: -101i128,
                ..quiet
            }
            &&& last_triple(Seq::<Triple>::empty()) is None
            &&& last_triple(seq![p, triple_at(200, 200, 999)]) == Some(triple_at(200, 200, 999))
            &&& ingested_triples(seq![p], p, quiet) =~= seq![p, p]
            &&& ingested_triples(seq![p], p, dropped) =~= seq![p]
            &&& ingested_jumps(3, seq![0usize], IngestDecision { wall_jump: true, ..quiet }) =~= seq![0usize, 2]
            &&& ingested_jumps(3, seq![0usize], quiet) =~= seq![0usize]
            &&& ingested_jumps(3, seq![0usize], IngestDecision { wall_jump: true, ..dropped }) =~= seq![0usize]
        }),
{
}

/// C-1 on concrete values: a jump whose first triple is drained is forgotten, the others move
/// down, and draining past the end empties the epoch.
pub proof fn example_drain()
    ensures
        ({
            let a = triple_at(1, 1, 1);
            let b = triple_at(2, 2, 2);
            let c = triple_at(3, 3, 3);
            &&& rebased_jumps(seq![1usize, 5, 9], 5, 3) =~= seq![0usize, 4]
            &&& rebased_jumps(seq![1usize, 5, 9], 0, 3) =~= seq![1usize, 5, 9]
            &&& rebased_jumps(seq![1usize, 5, 9], 10, 3) =~= Seq::<usize>::empty()
            &&& drained_triples(seq![a, b, c], 0) =~= seq![a, b, c]
            &&& drained_triples(seq![a, b, c], 1) =~= seq![b, c]
            &&& drained_triples(seq![a, b, c], 3) =~= Seq::<Triple>::empty()
            &&& drained_triples(seq![a, b, c], 7) =~= Seq::<Triple>::empty()
        }),
{
    reveal_with_fuel(rebased_jumps, 4);
}

/// C-3, C-4, C-6, C-7 on concrete values: both thresholds are exclusive, a lone triple
/// anchors only its own instant, and outside every pair only a one-sided bound remains, as long
/// as some triple of the epoch is within the anchor age.
pub proof fn example_monotonic_mapping()
    ensures
        ({
            let cfg = example_cfg();
            let quiet = seq![triple_at(0, 0, 0), triple_at(2000, 1000, 0)];
            let slept = seq![triple_at(0, 0, 0), triple_at(2001, 1000, 0)];
            let one = seq![triple_at(7, 3, 0)];
            let behind = seq![triple_at(50, 100, 0)];
            let unbracketed = Reason::UnbracketedMonotonicExtrapolation;
            &&& epoch_ok(quiet) && epoch_ok(slept) && epoch_ok(one) && epoch_ok(behind)
            &&& mono_cut(quiet, 500, 1) && monotonic_at(quiet, cfg, 500, 1) == Placement::Anchored {
                boottime_ns: 500,
                half_width_ns: 1000,
                kind: AnchorKind::Monotonic,
            }
            &&& mono_cut(quiet, 0, 0) && monotonic_at(quiet, cfg, 0, 0) == Placement::Anchored {
                boottime_ns: 0,
                half_width_ns: 1000,
                kind: AnchorKind::Monotonic,
            }
            &&& mono_cut(quiet, -5i64, 0) && monotonic_at(quiet, cfg, -5i64, 0) == Placement::Bounded {
                min_boottime_ns: -5i64,
                max_boottime_ns: -5i64,
                reason: unbracketed,
            }
            &&& mono_cut(slept, 500, 1) && monotonic_at(slept, cfg, 500, 1) == Placement::Bounded {
                min_boottime_ns: 500,
                max_boottime_ns: 1501,
                reason: Reason::DeviceSleepSpanned,
            }
            &&& mono_cut(one, 3, 0) && monotonic_at(one, cfg, 3, 0) == Placement::Anchored {
                boottime_ns: 7,
                half_width_ns: 0,
                kind: AnchorKind::Monotonic,
            }
            &&& mono_cut(one, 4, 1) && monotonic_at(one, cfg, 4, 1) == Placement::Bounded {
                min_boottime_ns: 8,
                max_boottime_ns: i64::MAX,
                reason: unbracketed,
            }
            &&& mono_cut(one, 2, 0) && monotonic_at(one, cfg, 2, 0) == Placement::Bounded {
                min_boottime_ns: 2,
                max_boottime_ns: 6,
                reason: unbracketed,
            }
            &&& mono_cut(one, 1003, 1) && monotonic_at(one, cfg, 1003, 1) == Placement::Bounded {
                min_boottime_ns: 1007,
                max_boottime_ns: i64::MAX,
                reason: unbracketed,
            }
            &&& mono_cut(one, 1004, 1) && monotonic_at(one, cfg, 1004, 1) == Placement::Unanchored {
                reason: Reason::ClockSyncStale,
            }
            &&& mono_cut(behind, 90, 0) && monotonic_at(behind, cfg, 90, 0) == Placement::Unanchored {
                reason: unbracketed,
            }
            &&& mono_cut(Seq::<Triple>::empty(), 5, 0) && monotonic_at(Seq::<Triple>::empty(), cfg, 5, 0)
                == Placement::Unanchored { reason: Reason::NoClockAnchor }
        }),
{
    let quiet = seq![triple_at(0, 0, 0), triple_at(2000, 1000, 0)];
    let slept = seq![triple_at(0, 0, 0), triple_at(2001, 1000, 0)];
    assert(quiet[0] == triple_at(0, 0, 0) && quiet[1] == triple_at(2000, 1000, 0));
    assert(slept[0] == triple_at(0, 0, 0) && slept[1] == triple_at(2001, 1000, 0));
    reveal_with_fuel(nearest_mono_distance, 3);
}

/// Finding F1 on concrete values. `boottime - monotonic` shrinks across the first pair and
/// recovers across the second, so the anchor of the later timestamp (11) lies before the
/// anchor of the earlier one (19). The earlier half-width (10) still covers the step.
pub proof fn example_f1_offset_jitter()
    ensures
        ({
            let cfg = example_cfg();
            let s = seq![triple_at(0, 0, 0), triple_at(10, 20, 0), triple_at(40, 40, 0)];
            let earlier = Placement::Anchored { boottime_ns: 19, half_width_ns: 10, kind: AnchorKind::Monotonic };
            let later = Placement::Anchored { boottime_ns: 11, half_width_ns: 10, kind: AnchorKind::Monotonic };
            &&& epoch_ok(s)
            &&& monotonic_placement(s, cfg, 19, earlier)
            &&& monotonic_placement(s, cfg, 21, later)
            &&& forall|r: Placement| #[trigger] monotonic_placement(s, cfg, 19, r) ==> r == earlier
            &&& forall|r: Placement| #[trigger] monotonic_placement(s, cfg, 21, r) ==> r == later
            // The words of the theorems. Only a pair inside the epoch encloses a timestamp, and
            // both of its ends count.
            &&& mono_brackets(s, 19, 0) && mono_brackets(s, 20, 0) && mono_brackets(s, 20, 1) && mono_brackets(s, 40, 1)
            &&& !mono_brackets(s, 0, -1) && !mono_brackets(s, 19, 1) && !mono_brackets(s, 21, 0) && !mono_brackets(s, 40, 2)
            // `between` holds at both bounds and in either order of them. The two offsets of
            // the first pair put 19 at 19 or at 9, and the half-width 10 covers exactly that.
            &&& between(9, 19, 9) && between(11, 19, 9) && between(19, 19, 9)
            &&& between(9, 9, 19) && between(11, 9, 19) && between(19, 9, 19)
            &&& !between(8, 19, 9) && !between(20, 19, 9) && !between(8, 9, 19) && !between(20, 9, 19)
        }),
{
    let cfg = example_cfg();
    let s = seq![triple_at(0, 0, 0), triple_at(10, 20, 0), triple_at(40, 40, 0)];
    assert(s[0] == triple_at(0, 0, 0) && s[1] == triple_at(10, 20, 0) && s[2] == triple_at(40, 40, 0));
    assert(epoch_ok(s));
    assert(mono_cut(s, 19, 1));
    assert(mono_cut(s, 21, 2));
    assert forall|r: Placement| #[trigger] monotonic_placement(s, cfg, 19, r) implies r == monotonic_at(
        s,
        cfg,
        19,
        1,
    ) by {
        lemma_monotonic_unique(s, cfg, 19, 1, r);
    }
    assert forall|r: Placement| #[trigger] monotonic_placement(s, cfg, 21, r) implies r == monotonic_at(
        s,
        cfg,
        21,
        2,
    ) by {
        lemma_monotonic_unique(s, cfg, 21, 2, r);
    }
}

/// C-8, C-9 on concrete values in an epoch without wall jumps: the midpoint rounds down and
/// the half-width rounds up, the read ceiling and the anchor age are inclusive, a tie in wall
/// distance takes the first triple, and a pair encloses the header in either wall order.
pub proof fn example_logcat_stable()
    ensures
        ({
            let cfg = example_cfg();
            let s = seq![triple_at(100, 100, 1000), triple_at(200, 200, 1105)];
            let tied = seq![triple_at(100, 100, 1000), triple_at(200, 200, 1000)];
            let backwards = seq![triple_at(100, 100, 1105), triple_at(200, 200, 1000)];
            let stable = Seq::<usize>::empty();
            let wall = AnchorKind::LogcatHeaderWall;
            &&& logcat_placement(s, stable, cfg, 1050, None) == Placement::Anchored {
                boottime_ns: 147,
                half_width_ns: 3,
                kind: wall,
            }
            &&& logcat_placement(s, stable, cfg, 1050, Some(47)) == Placement::Anchored {
                boottime_ns: 147,
                half_width_ns: 3,
                kind: wall,
            }
            &&& logcat_placement(s, stable, cfg, 1050, Some(46)) == Placement::Bounded {
                min_boottime_ns: i64::MIN,
                max_boottime_ns: 46,
                reason: Reason::DeviceWallJumpSpanned,
            }
            &&& logcat_placement(s, stable, cfg, 2000, None) == Placement::Anchored {
                boottime_ns: 1095,
                half_width_ns: 5,
                kind: wall,
            }
            &&& logcat_placement(s, stable, cfg, 2105, None) == Placement::Anchored {
                boottime_ns: 1200,
                half_width_ns: 5,
                kind: wall,
            }
            &&& logcat_placement(s, stable, cfg, 2106, None) == Placement::Unanchored {
                reason: Reason::ClockSyncStale,
            }
            &&& logcat_placement(s, stable, cfg, 2106, Some(5000)) == Placement::Bounded {
                min_boottime_ns: i64::MIN,
                max_boottime_ns: 5000,
                reason: Reason::ClockSyncStale,
            }
            &&& logcat_placement(tied, stable, cfg, 900, None) == Placement::Anchored {
                boottime_ns: 0,
                half_width_ns: 100,
                kind: wall,
            }
            &&& logcat_placement(backwards, stable, cfg, 1050, None) == Placement::Anchored {
                boottime_ns: 147,
                half_width_ns: 103,
                kind: wall,
            }
            &&& logcat_placement(Seq::<Triple>::empty(), stable, cfg, 5, Some(5)) == Placement::Unanchored {
                reason: Reason::NoClockAnchor,
            }
        }),
{
    let s = seq![triple_at(100, 100, 1000), triple_at(200, 200, 1105)];
    let tied = seq![triple_at(100, 100, 1000), triple_at(200, 200, 1000)];
    let backwards = seq![triple_at(100, 100, 1105), triple_at(200, 200, 1000)];
    assert(s[0] == triple_at(100, 100, 1000) && s[1] == triple_at(200, 200, 1105));
    assert(tied[0] == triple_at(100, 100, 1000) && tied[1] == triple_at(200, 200, 1000));
    assert(backwards[0] == triple_at(100, 100, 1105) && backwards[1] == triple_at(200, 200, 1000));
    reveal_with_fuel(first_wall_bracket, 3);
    reveal_with_fuel(nearest_wall_index, 3);
}

/// C-8, C-10 on concrete values with one forward wall jump between triples 1 and 2. A header
/// that only the first segment explains is anchored there, unless the read fell into the jump
/// or passed it. A header that no segment explains has no anchor, and only a read bounds it.
pub proof fn example_logcat_jump_forward()
    ensures
        ({
            let cfg = example_cfg();
            let forward = seq![
                triple_at(100, 100, 1000),
                triple_at(200, 200, 1105),
                triple_at(300, 300, 51200),
                triple_at(400, 400, 51300),
            ];
            let jumps = seq![1usize];
            let jumped = Reason::DeviceWallJumpSpanned;
            let anchored = Placement::Anchored {
                boottime_ns: 147,
                half_width_ns: 3,
                kind: AnchorKind::LogcatHeaderWall,
            };
            &&& jumps_ok(jumps, 4)
            &&& logcat_placement(forward, jumps, cfg, 1050, None) == anchored
            &&& logcat_placement(forward, jumps, cfg, 1050, Some(180)) == anchored
            &&& logcat_placement(forward, jumps, cfg, 1050, Some(200)) == Placement::Bounded {
                min_boottime_ns: i64::MIN,
                max_boottime_ns: 200,
                reason: jumped,
            }
            &&& logcat_placement(forward, jumps, cfg, 1050, Some(300)) == Placement::Bounded {
                min_boottime_ns: i64::MIN,
                max_boottime_ns: 300,
                reason: jumped,
            }
            &&& logcat_placement(forward, jumps, cfg, 1050, Some(350)) == Placement::Bounded {
                min_boottime_ns: i64::MIN,
                max_boottime_ns: 350,
                reason: jumped,
            }
            &&& logcat_placement(forward, jumps, cfg, 900000, None) == Placement::Unanchored { reason: jumped }
            &&& logcat_placement(forward, jumps, cfg, 900000, Some(450)) == Placement::Bounded {
                min_boottime_ns: i64::MIN,
                max_boottime_ns: 450,
                reason: jumped,
            }
        }),
{
    let cfg = example_cfg();
    let forward = seq![
        triple_at(100, 100, 1000),
        triple_at(200, 200, 1105),
        triple_at(300, 300, 51200),
        triple_at(400, 400, 51300),
    ];
    let jumps = seq![1usize];
    assert(jumps[0] == 1 && jumps.len() == 1);
    assert(forward[0] == triple_at(100, 100, 1000) && forward[1] == triple_at(200, 200, 1105) && forward[2]
        == triple_at(300, 300, 51200) && forward[3] == triple_at(400, 400, 51300));
    reveal_with_fuel(first_wall_bracket, 3);
    reveal_with_fuel(nearest_wall_index, 3);
    reveal_with_fuel(candidates_upto, 3);
    // Segment 0 explains the header 1050 by its enclosing pair. Segment 1 maps it far outside
    // its own window.
    assert(segment_fix(forward, 1050, 0, 2) == Some(WallFix { boottime_ns: 147, half_width_ns: 3, distance_ns: 47 }));
    assert(segment_fix(forward, 1050, 2, 4) == Some(
        WallFix { boottime_ns: -49850i64, half_width_ns: 0, distance_ns: 50150 },
    ));
    assert(segment_fix(forward, 900000, 0, 2) == Some(
        WallFix { boottime_ns: 899095, half_width_ns: 5, distance_ns: 898895 },
    ));
    assert(segment_fix(forward, 900000, 2, 4) == Some(
        WallFix { boottime_ns: 849100, half_width_ns: 0, distance_ns: 848700 },
    ));
    let only = seq![Candidate { boottime_ns: 147, half_width_ns: 3 }];
    assert forall|read: Option<i64>|
        read is None || read == Some(180i64) || read == Some(200i64) || read == Some(300i64) || read == Some(
            350i64,
        ) implies #[trigger] candidates_upto(forward, jumps, cfg, 1050, read, 2) =~= only by {
        assert(segment_candidate(forward, jumps, cfg, 1050, read, 0) == Some(only[0]));
        assert(segment_candidate(forward, jumps, cfg, 1050, read, 1) is None);
    }
    assert forall|read: Option<i64>| read is None || read == Some(450i64) implies #[trigger] candidates_upto(
        forward,
        jumps,
        cfg,
        900000,
        read,
        2,
    ) =~= Seq::<Candidate>::empty() by {
        assert(segment_candidate(forward, jumps, cfg, 900000, read, 0) is None);
        assert(segment_candidate(forward, jumps, cfg, 900000, read, 1) is None);
    }
    // Reads inside the jump `[200, 300]`, and a candidate that the read has passed.
    assert(read_in_jump(forward, jumps[0], 200) && read_in_jump(forward, jumps[0], 300));
    assert(spans_jump(forward, jumps[0], 147, 350));
}

proof fn example_rollback_candidates(s: Seq<Triple>, jumps: Seq<usize>, cfg: ClockCfg,
    first: Seq<Candidate>, both: Seq<Candidate>)
    requires
        s == seq![triple_at(100, 100, 1000), triple_at(200, 200, 1100), triple_at(300, 300, 1000), triple_at(400, 400, 1100)],
        jumps == seq![1usize], cfg == example_cfg(),
        first == seq![Candidate { boottime_ns: 150, half_width_ns: 0 }],
        both == seq![Candidate { boottime_ns: 150, half_width_ns: 0 }, Candidate { boottime_ns: 350, half_width_ns: 0 }],
    ensures
        candidates_upto(s, jumps, cfg, 1050, None, 2) == both,
        candidates_upto(s, jumps, cfg, 1050, Some(500i64), 2) == both,
        candidates_upto(s, jumps, cfg, 1050, Some(320i64), 2) == both,
        candidates_upto(s, jumps, cfg, 1050, Some(130i64), 2) == first,
{
    assert(jumps[0] == 1 && jumps.len() == 1);
    assert(s[0] == triple_at(100, 100, 1000) && s[1] == triple_at(200, 200, 1100) && s[2]
        == triple_at(300, 300, 1000) && s[3] == triple_at(400, 400, 1100));
    reveal_with_fuel(first_wall_bracket, 3);
    reveal_with_fuel(nearest_wall_index, 3);
    reveal_with_fuel(candidates_upto, 3);
    // Each segment explains the header 1050 by its own enclosing pair.
    assert(segment_fix(s, 1050, 0, 2) == Some(WallFix { boottime_ns: 150, half_width_ns: 0, distance_ns: 50 }));
    assert(segment_fix(s, 1050, 2, 4) == Some(WallFix { boottime_ns: 350, half_width_ns: 0, distance_ns: 50 }));
    assert forall|read: Option<i64>|
        read is None || read == Some(500i64) || read == Some(320i64) implies #[trigger] candidates_upto(
        s,
        jumps,
        cfg,
        1050,
        read,
        2,
    ) =~= both by {
        assert(segment_candidate(s, jumps, cfg, 1050, read, 0) == Some(both[0]));
        assert(segment_candidate(s, jumps, cfg, 1050, read, 1) == Some(both[1]));
    }
    // The read ceiling of 130 + 100 drops the later candidate.
    assert(segment_candidate(s, jumps, cfg, 1050, Some(130i64), 0) == Some(first[0]));
    assert(segment_candidate(s, jumps, cfg, 1050, Some(130i64), 1) is None);
    assert(candidates_upto(s, jumps, cfg, 1050, Some(130i64), 2) =~= first);
}

/// C-8, C-10 on concrete values with one wall rollback between triples 1 and 2. Both segments
/// explain the header and only their hull remains, unless the read ceiling rules the later one
/// out.
pub proof fn example_logcat_jump_rollback()
    ensures
        ({
            let cfg = example_cfg();
            let rollback = seq![
                triple_at(100, 100, 1000),
                triple_at(200, 200, 1100),
                triple_at(300, 300, 1000),
                triple_at(400, 400, 1100),
            ];
            let near = seq![
                triple_at(100, 100, 1000),
                triple_at(200, 200, 1100),
                triple_at(205, 205, 1010),
                triple_at(305, 305, 1110),
            ];
            let jumps = seq![1usize];
            let jumped = Reason::DeviceWallJumpSpanned;
            &&& logcat_placement(rollback, jumps, cfg, 1050, None) == Placement::Bounded {
                min_boottime_ns: 150,
                max_boottime_ns: 350,
                reason: jumped,
            }
            &&& logcat_placement(rollback, jumps, cfg, 1050, Some(500)) == Placement::Bounded {
                min_boottime_ns: 150,
                max_boottime_ns: 500,
                reason: jumped,
            }
            &&& logcat_placement(rollback, jumps, cfg, 1050, Some(320)) == Placement::Bounded {
                min_boottime_ns: 150,
                max_boottime_ns: 320,
                reason: jumped,
            }
            &&& logcat_placement(rollback, jumps, cfg, 1050, Some(130)) == Placement::Anchored {
                boottime_ns: 150,
                half_width_ns: 0,
                kind: AnchorKind::LogcatHeaderWall,
            }
            &&& logcat_placement(near, jumps, cfg, 1050, Some(147)) == Placement::Bounded {
                min_boottime_ns: i64::MIN,
                max_boottime_ns: 147,
                reason: jumped,
            }
        }),
{
    let cfg = example_cfg();
    let rollback = seq![
        triple_at(100, 100, 1000),
        triple_at(200, 200, 1100),
        triple_at(300, 300, 1000),
        triple_at(400, 400, 1100),
    ];
    let jumps = seq![1usize];
    assert(jumps[0] == 1 && jumps.len() == 1);
    assert(rollback[0] == triple_at(100, 100, 1000) && rollback[1] == triple_at(200, 200, 1100) && rollback[2]
        == triple_at(300, 300, 1000) && rollback[3] == triple_at(400, 400, 1100));
    let first = seq![Candidate { boottime_ns: 150, half_width_ns: 0 }];
    let both = seq![Candidate { boottime_ns: 150, half_width_ns: 0 }, Candidate { boottime_ns: 350, half_width_ns: 0 }];
    assert(both.len() == 2 && first.len() == 1 && rollback.len() == 4);
    assert(both[0].boottime_ns == 150 && both[1].boottime_ns == 350);
    assert(!read_in_any_jump(rollback, jumps, 130));
    assert(!read_in_any_jump(rollback, jumps, 320));
    assert(!read_in_any_jump(rollback, jumps, 500));
    assert(!spans_any_jump(rollback, jumps, 150, 130));
    example_rollback_candidates(rollback, jumps, cfg, first, both);
    reveal_with_fuel(lowest_until, 3);
    reveal_with_fuel(highest, 3);
    // A candidate that the read has passed, and the hull of both.
    assert(spans_jump(rollback, jumps[0], 150, 320));
    assert(lowest_until(both, 500, 2) == Some(150i64));
    assert(lowest_until(both, 320, 2) == Some(150i64));
    assert(lowest_until(both, i64::MAX, 2) == Some(150i64));
    assert(highest(both, 2) == Some(350i64));
    example_logcat_rollback_before_both();
}

/// C-8, C-10: both rollback candidates fit the causal ceiling, but neither precedes the read.
/// The read bounds the interval above and there is no lower anchor.
pub proof fn example_logcat_rollback_before_both()
    ensures
        ({
            let cfg = example_cfg();
            let near = seq![
                triple_at(100, 100, 1000),
                triple_at(200, 200, 1100),
                triple_at(205, 205, 1010),
                triple_at(305, 305, 1110),
            ];
            let jumps = seq![1usize];
            logcat_placement(near, jumps, cfg, 1050, Some(147)) == Placement::Bounded {
                min_boottime_ns: i64::MIN,
                max_boottime_ns: 147,
                reason: Reason::DeviceWallJumpSpanned,
            }
        }),
{
    let cfg = example_cfg();
    let near = seq![
        triple_at(100, 100, 1000),
        triple_at(200, 200, 1100),
        triple_at(205, 205, 1010),
        triple_at(305, 305, 1110),
    ];
    let jumps = seq![1usize];
    assert(jumps[0] == 1 && jumps.len() == 1);
    assert(near[0] == triple_at(100, 100, 1000) && near[1] == triple_at(200, 200, 1100) && near[2] == triple_at(
        205,
        205,
        1010,
    ) && near[3] == triple_at(305, 305, 1110));
    reveal_with_fuel(first_wall_bracket, 3);
    reveal_with_fuel(nearest_wall_index, 3);
    reveal_with_fuel(candidates_upto, 3);
    reveal_with_fuel(lowest_until, 3);
    assert(segment_fix(near, 1050, 0, 2) == Some(WallFix { boottime_ns: 150, half_width_ns: 0, distance_ns: 50 }));
    assert(segment_fix(near, 1050, 2, 4) == Some(WallFix { boottime_ns: 245, half_width_ns: 0, distance_ns: 40 }));
    let close = seq![Candidate { boottime_ns: 150, half_width_ns: 0 }, Candidate { boottime_ns: 245, half_width_ns: 0 }];
    assert(close[0].boottime_ns == 150 && close[1].boottime_ns == 245);
    // Both candidates are under the ceiling of 147 + 100 and after the read itself.
    assert(segment_candidate(near, jumps, cfg, 1050, Some(147i64), 0) == Some(close[0]));
    assert(segment_candidate(near, jumps, cfg, 1050, Some(147i64), 1) == Some(close[1]));
    assert(candidates_upto(near, jumps, cfg, 1050, Some(147i64), 2) =~= close);
    assert(lowest_until(close, 147, 2) is None);
}

/// Prefer the tightest estimate, then the latest host sample, then the smallest offset.
pub fn prefer_probe(candidate: (u64, i64, i64), current: (u64, i64, i64)) -> (r: bool)
    ensures r == (candidate.0 < current.0 || (candidate.0 == current.0 &&
        (candidate.1 > current.1 || (candidate.1 == current.1 && candidate.2 < current.2)))),
{
    candidate.0 < current.0 || (candidate.0 == current.0 &&
        (candidate.1 > current.1 || (candidate.1 == current.1 && candidate.2 < current.2)))
}

/// Equal uncertainty and sample time select the lower offset independently of input order.
pub proof fn lemma_probe_tie(u: u64, t: i64, a: i64, b: i64, preferred: bool)
    requires call_ensures(prefer_probe, ((u, t, a), (u, t, b)), preferred),
    ensures preferred == (a < b),
{}

/// The preference is a strict total order on the keys: irreflexive, asymmetric/trichotomous,
/// and transitive. Folding with `prefer_probe` therefore selects the same key for every order.
pub proof fn lemma_probe_order(
    a: (u64, i64, i64), b: (u64, i64, i64), c: (u64, i64, i64),
    ab: bool, ba: bool, bc: bool, ac: bool,
)
    requires
        call_ensures(prefer_probe, (a, b), ab), call_ensures(prefer_probe, (b, a), ba),
        call_ensures(prefer_probe, (b, c), bc), call_ensures(prefer_probe, (a, c), ac),
    ensures
        a == b ==> !ab && !ba,
        a != b ==> ab != ba,
        ab && bc ==> ac,
{}

/// A tighter estimate wins whatever its age and offset. At equal uncertainty the later host
/// sample wins whatever its offset.
pub proof fn example_probe_priority(tighter: bool, looser: bool, later: bool, older: bool)
    requires
        call_ensures(prefer_probe, ((3u64, 10i64, 9i64), (4u64, 99i64, -9i64)), tighter),
        call_ensures(prefer_probe, ((4u64, 99i64, -9i64), (3u64, 10i64, 9i64)), looser),
        call_ensures(prefer_probe, ((3u64, 11i64, 9i64), (3u64, 10i64, -9i64)), later),
        call_ensures(prefer_probe, ((3u64, 10i64, -9i64), (3u64, 11i64, 9i64)), older),
    ensures tighter, !looser, later, !older,
{}

} // verus!

#[cfg(test)]
mod tests {
    use super::{
        AnchorKind, ClockCfg, Placement, Reason, Triple, drain_oldest, ingest_triple,
        map_logcat_wall, map_monotonic,
    };

    const CFG: ClockCfg = ClockCfg {
        sleep_threshold_ns: 1000,
        wall_jump_threshold_ns: 100,
        max_anchor_age_ns: 1000,
    };

    const fn triple(boottime_ns: i64, monotonic_ns: i64, realtime_ns: i64) -> Triple {
        Triple {
            boottime_ns,
            monotonic_ns,
            realtime_ns,
        }
    }

    #[test]
    fn offset_jitter_steps_back_within_the_earlier_half_width() {
        let triples = [triple(0, 0, 0), triple(10, 20, 0), triple(40, 40, 0)];
        let anchor = |boottime_ns| Placement::Anchored {
            boottime_ns,
            half_width_ns: 10,
            kind: AnchorKind::Monotonic,
        };
        assert_eq!(
            map_monotonic(&triples, CFG, 19),
            anchor(19),
            "earlier timestamp"
        );
        assert_eq!(
            map_monotonic(&triples, CFG, 21),
            anchor(11),
            "later timestamp, earlier anchor"
        );
    }

    #[test]
    fn ingest_records_the_jump_and_drain_rebases_it() {
        let mut triples = Vec::new();
        let mut jumps = Vec::new();
        for t in [
            triple(100, 100, 1000),
            triple(200, 200, 1100),
            triple(300, 300, 51_200),
        ] {
            assert!(
                ingest_triple(&mut triples, &mut jumps, t, CFG).accept,
                "ordered triple"
            );
        }
        assert!(
            !ingest_triple(&mut triples, &mut jumps, triple(299, 400, 51_300), CFG).accept,
            "backward clock"
        );
        assert_eq!(jumps, vec![1], "jump between triples 1 and 2");
        assert_eq!(
            map_logcat_wall(&triples, &jumps, CFG, 1050, Some(250)),
            Placement::Bounded {
                min_boottime_ns: i64::MIN,
                max_boottime_ns: 250,
                reason: Reason::DeviceWallJumpSpanned
            },
            "read during the jump"
        );
        drain_oldest(&mut triples, &mut jumps, 1);
        assert_eq!(
            (triples.len(), jumps.clone()),
            (2, vec![0]),
            "one triple drained"
        );
        drain_oldest(&mut triples, &mut jumps, 1);
        assert_eq!(
            (triples.len(), jumps.len()),
            (1, 0),
            "jump forgotten with its first triple"
        );
    }
}

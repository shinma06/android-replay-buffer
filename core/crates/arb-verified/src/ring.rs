//! Exact live-ring accounting, eviction planning and pin admission (REQ-04).
use vstd::prelude::int;
#[cfg(not(verus_keep_ghost))]
use vstd::prelude::verus;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

verus! {

/// Chunk information used by the budget and ledger, independent of its identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ChunkMeta {
    /// Payload bytes.
    pub bytes: u64,
    /// Covered time in nanoseconds.
    pub duration_ns: u64,
    /// Whether the writer has closed the chunk.
    pub closed: bool,
    /// Whether any active journal protects this chunk.
    pub pinned: bool,
}

/// Limits for the next write.
#[derive(Debug, Clone, Copy)]
pub struct BudgetPolicy {
    /// Hard byte quota.
    pub max_bytes: u64,
    /// Retention target while there are eligible chunks.
    pub max_duration_ns: u64,
    /// Bytes that must remain free after the write.
    pub min_free_bytes: u64,
}

/// Ring accounting for all tracked chunks, including open chunks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Totals {
    /// Sum of payload sizes.
    pub bytes: u128,
    /// Sum of covered durations.
    pub duration_ns: u128,
    /// Sum of payload sizes held by any pin.
    pub pinned_bytes: u128,
    /// Number of tracked chunks held by any pin.
    pub pinned_count: usize,
}

/// The action before a write. Only an allowed write authorizes deletion.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "both adapters must handle every verified decision")]
pub enum RingPlan {
    /// Delete the oldest eligible prefix and proceed.
    Allow {
        /// Number of oldest eligible chunks to delete.
        evict_count: usize,
    },
    /// Insufficient free disk space for the write plus the floor.
    StopStoragePressure,
    /// The write alone exceeds the hard ring quota.
    ChunkTooLarge,
    /// Even removing every eligible chunk would leave too many bytes.
    StopRingFullPinned {
        /// Bytes in protected and open chunks.
        remaining_bytes: u128,
    },
}

/// Whether the chunk may be removed from the live ring.
pub const fn evictable(c: ChunkMeta) -> (res: bool)
    ensures res == (c.closed && !c.pinned),
{
    c.closed && !c.pinned
}

/// Mathematical ledger, defined over unbounded integers.
#[expect(missing_debug_implementations, reason = "Verus mathematical integers only exist in specifications and have no Debug implementation")]
pub ghost struct Amounts {
    /// Sum of chunk sizes.
    pub ghost bytes: int,
    /// Sum of chunk durations.
    pub ghost duration: int,
    /// Sum of the sizes of pinned chunks.
    pub ghost pinned: int,
    /// Number of pinned chunks.
    pub ghost count: int,
}

impl Amounts {
    pub open spec fn plus(self, b: Self) -> Self {
        Self {
            bytes: self.bytes + b.bytes,
            duration: self.duration + b.duration,
            pinned: self.pinned + b.pinned,
            count: self.count + b.count,
        }
    }
}

pub open spec fn amount(c: ChunkMeta) -> Amounts {
    Amounts {
        bytes: c.bytes as int,
        duration: c.duration_ns as int,
        pinned: if c.pinned { c.bytes as int } else { 0 },
        count: if c.pinned { 1 } else { 0 },
    }
}

pub open spec fn with_pin(c: ChunkMeta, pinned: bool) -> ChunkMeta {
    ChunkMeta { pinned, ..c }
}

pub open spec fn measure(s: Seq<ChunkMeta>) -> Amounts
    decreases s.len(),
{
    if s.len() == 0 {
        Amounts { bytes: 0, duration: 0, pinned: 0, count: 0 }
    } else {
        measure(s.drop_last()).plus(amount(s.last()))
    }
}

impl Totals {
    pub open spec fn model(self) -> Amounts {
        Amounts {
            bytes: self.bytes as int,
            duration: self.duration_ns as int,
            pinned: self.pinned_bytes as int,
            count: self.pinned_count as int,
        }
    }

    /// Exact initial state for an empty ring.
    pub const fn empty() -> (r: Self)
        ensures r.model() == measure(Seq::empty()),
    {
        Totals { bytes: 0, duration_ns: 0, pinned_bytes: 0, pinned_count: 0 }
    }
}

proof fn measure_bounds(s: Seq<ChunkMeta>)
    ensures
        0 <= measure(s).pinned <= measure(s).bytes <= s.len() * u64::MAX,
        0 <= measure(s).duration <= s.len() * u64::MAX,
        0 <= measure(s).count <= s.len(),
    decreases s.len(),
{
    if s.len() > 0 {
        measure_bounds(s.drop_last());
    }
}

proof fn measure_join(a: Seq<ChunkMeta>, b: Seq<ChunkMeta>)
    ensures measure(a + b) == measure(a).plus(measure(b)),
    decreases b.len(),
{
    if b.len() > 0 {
        assert((a + b).drop_last() =~= a + b.drop_last());
        measure_join(a, b.drop_last());
    } else {
        assert(a + b =~= a);
    }
}

proof fn measure_push(s: Seq<ChunkMeta>, c: ChunkMeta)
    ensures measure(s.push(c)) == measure(s).plus(amount(c)),
{
    assert(s.push(c).drop_last() =~= s);
}

// A new descriptor may land at *any* position: the tail and the empty ring included.
pub proof fn ledger_insert_anywhere(s: Seq<ChunkMeta>, i: int, c: ChunkMeta)
    requires 0 <= i <= s.len(),
    ensures measure(s.insert(i, c)) == measure(s).plus(amount(c)),
{
    let a = s.take(i);
    let b = s.skip(i);
    assert(s =~= a + b);
    assert(s.insert(i, c) =~= a.push(c) + b);
    measure_push(a, c);
    measure_join(a, b);
    measure_join(a.push(c), b);
}

// Splitting the ghost ring proves the local ledger equations for deleting or re-pinning the
// member at *any* index. In particular the same deletion law can be iterated for an eviction.
pub proof fn ledger_edits(s: Seq<ChunkMeta>, i: int, pin: bool)
    requires 0 <= i < s.len(),
    ensures
        measure(s.remove(i)).plus(amount(s[i])) == measure(s),
        measure(s.update(i, with_pin(s[i], pin))).plus(amount(s[i]))
            == measure(s).plus(amount(with_pin(s[i], pin))),
{
    let a = s.take(i);
    let b = s.skip(i + 1);
    let new = with_pin(s[i], pin);
    assert(s =~= a.push(s[i]) + b);
    assert(s.remove(i) =~= a + b);
    assert(s.update(i, new) =~= a.push(new) + b);
    measure_push(a, s[i]);
    measure_push(a, new);
    measure_join(a.push(s[i]), b);
    measure_join(a, b);
    measure_join(a.push(new), b);
}

// From a consistent ring, every local arithmetic precondition is attainable
// without saturation. Together with ledger_insert_anywhere, ledger_edits and the
// transition postconditions these facts preserve consistency after any number of edits.
pub proof fn ledger_insert_fits(s: Seq<ChunkMeta>, t: Totals, c: ChunkMeta)
    requires s.len() < usize::MAX, t.model() == measure(s),
    ensures
        t.bytes + c.bytes <= u128::MAX,
        t.duration_ns + c.duration_ns <= u128::MAX,
        t.pinned_bytes + c.bytes <= u128::MAX,
        t.pinned_count < usize::MAX,
{
    measure_bounds(s);
    assert(usize::MAX <= u64::MAX);
}

pub proof fn ledger_member_fits(s: Seq<ChunkMeta>, i: int, t: Totals)
    requires 0 <= i < s.len() <= usize::MAX, t.model() == measure(s),
    ensures ({
        let c = s[i];
        &&& t.bytes >= c.bytes && t.duration_ns >= c.duration_ns
        &&& c.pinned ==> t.pinned_bytes >= c.bytes && t.pinned_count > 0
        &&& !c.pinned ==> t.pinned_bytes + c.bytes <= u128::MAX && t.pinned_count < usize::MAX
    }),
{
    ledger_edits(s, i, true);
    measure_bounds(s.remove(i));
    measure_bounds(s.update(i, with_pin(s[i], true)));
    assert(usize::MAX <= u64::MAX);
}

/// Add one new descriptor. A representable ring always has room in the wide counters.
pub fn ledger_insert(t: Totals, c: ChunkMeta) -> (r: Totals)
    requires
        t.bytes + c.bytes <= u128::MAX, t.duration_ns + c.duration_ns <= u128::MAX,
        c.pinned ==> t.pinned_count < usize::MAX && t.pinned_bytes + c.bytes <= u128::MAX,
    ensures r.model() == t.model().plus(amount(c)),
{
    Totals {
        bytes: t.bytes + u128::from(c.bytes),
        duration_ns: t.duration_ns + u128::from(c.duration_ns),
        pinned_bytes: if c.pinned { t.pinned_bytes + u128::from(c.bytes) } else { t.pinned_bytes },
        pinned_count: if c.pinned { t.pinned_count + 1 } else { t.pinned_count },
    }
}

/// Subtract a descriptor that belongs to the tracked ring.
pub fn ledger_remove(t: Totals, c: ChunkMeta) -> (r: Totals)
    requires
        t.bytes >= c.bytes, t.duration_ns >= c.duration_ns,
        c.pinned ==> t.pinned_bytes >= c.bytes && t.pinned_count > 0,
    ensures r.model().plus(amount(c)) == t.model(),
{
    Totals {
        bytes: t.bytes - u128::from(c.bytes),
        duration_ns: t.duration_ns - u128::from(c.duration_ns),
        pinned_bytes: if c.pinned { t.pinned_bytes - u128::from(c.bytes) } else { t.pinned_bytes },
        pinned_count: if c.pinned { t.pinned_count - 1 } else { t.pinned_count },
    }
}

/// Change the journal membership of one existing descriptor.
#[expect(clippy::fn_params_excessive_bools, reason = "new membership in the journal snapshot")]
pub fn ledger_set_pin(t: Totals, old: ChunkMeta, pinned: bool) -> (r: Totals)
    requires
        old.pinned ==> t.pinned_bytes >= old.bytes && t.pinned_count > 0,
        !old.pinned && pinned ==> t.pinned_bytes + old.bytes <= u128::MAX && t.pinned_count < usize::MAX,
    ensures r.model().plus(amount(old)) == t.model().plus(amount(with_pin(old, pinned))),
{
    if old.pinned == pinned {
        t
    } else if pinned {
        Totals {
            pinned_bytes: t.pinned_bytes + u128::from(old.bytes),
            pinned_count: t.pinned_count + 1,
            ..t
        }
    } else {
        Totals {
            pinned_bytes: t.pinned_bytes - u128::from(old.bytes),
            pinned_count: t.pinned_count - 1,
            ..t
        }
    }
}

/// Rebuild all four counters from descriptors in any order.
pub fn ledger_recover<C: OrderedChunks>(ordered: C) -> (r: Totals)
    requires ordered.rest().len() <= usize::MAX,
    ensures r.model() == measure(ordered.rest()),
{
    let ghost source = ordered.rest();
    let mut chunks = ordered;
    let mut totals = Totals::empty();
    let ghost mut i: int = 0;
    loop
        invariant
            source == ordered.rest(), 0 <= i <= source.len() <= usize::MAX,
            chunks.rest() == source.skip(i as int),
            totals.model() == measure(source.take(i as int)),
        decreases chunks.rest().len(),
    {
        let Some(chunk) = chunks.pop() else {
            assert(source.take(i as int) =~= source);
            return totals;
        };
        proof {
            ledger_insert_fits(source.take(i), totals, chunk);
            assert(source.take(i + 1) =~= source.take(i as int).push(chunk));
            assert(chunks.rest() =~= source.skip(i + 1));
            measure_push(source.take(i), chunk);
            i = i + 1;
        }
        totals = ledger_insert(totals, chunk);
    }
}

/// Charge the distinct union only when another job holds pins.
/// The journal adapter supplies None when there are no other pin owners.
pub fn chargeable_pin_bytes(other_job_union: Option<u128>) -> (bytes: u128)
    ensures match other_job_union { None => bytes == 0, Some(union) => bytes == union },
{
    other_job_union.unwrap_or(0)
}

/// Quota the pin fraction applies to. A zero byte quota counts as one byte.
pub open spec fn pin_quota(max_ring_bytes: u64) -> int {
    if max_ring_bytes == 0 { 1 } else { max_ring_bytes as int }
}

/// Integer pin admission, including equality, for every input: no ppm or quota is excluded.
pub fn check_pin_budget_ppm(
    pinned_bytes: u128,
    max_ring_bytes: u64,
    max_pinned_ppm: u32,
) -> (allowed: bool)
    ensures
        allowed == (pinned_bytes * 1_000_000 <= pin_quota(max_ring_bytes) * max_pinned_ppm),
        pinned_bytes == 0 ==> allowed,
{
    let quota = if max_ring_bytes == 0 { 1 } else { max_ring_bytes };
    assert(0 <= quota * max_pinned_ppm <= u64::MAX * u32::MAX) by(nonlinear_arith)
        requires 0 <= quota <= u64::MAX, 0 <= max_pinned_ppm <= u32::MAX;
    let limit = u128::from(quota) * u128::from(max_pinned_ppm);
    // Scaling would leave u128, so the charge already exceeds every representable limit.
    if pinned_bytes > u128::MAX / 1_000_000 {
        return false;
    }
    pinned_bytes * 1_000_000 <= limit
}

// Oldest first, preserving relative order across ineligible entries.
pub open spec fn eligible(s: Seq<ChunkMeta>) -> Seq<ChunkMeta>
    decreases s.len(),
{
    if s.len() == 0 { Seq::empty() }
    else if s[0].closed && !s[0].pinned { seq![s[0]] + eligible(s.drop_first()) }
    else { eligible(s.drop_first()) }
}

proof fn measure_one(c: ChunkMeta)
    ensures measure(seq![c]) == amount(c),
{
    measure_push(Seq::empty(), c);
    assert(seq![c] =~= Seq::empty().push(c));
}

proof fn eligible_bounds(s: Seq<ChunkMeta>)
    ensures eligible(s).len() <= s.len(),
        forall |j: int| 0 <= j < eligible(s).len() ==>
            (#[trigger] eligible(s)[j]).closed && !eligible(s)[j].pinned,
        measure(eligible(s)).bytes <= measure(s).bytes,
        measure(eligible(s)).duration <= measure(s).duration,
    decreases s.len(),
{
    if s.len() > 0 {
        let tail = s.drop_first();
        eligible_bounds(tail);
        assert(s =~= seq![s[0]] + tail);
        measure_one(s[0]);
        measure_join(seq![s[0]], tail);
        measure_join(seq![s[0]], eligible(tail));
        assert forall |j: int| 0 <= j < eligible(s).len() implies
            (#[trigger] eligible(s)[j]).closed && !eligible(s)[j].pinned by {
            if s[0].closed && !s[0].pinned && j > 0 {
                assert(eligible(s)[j] == eligible(tail)[j - 1]);
            }
        }
    }
}

// Physically removing the first k eligible chunks leaves every other descriptor
// in its original order. Induct over the whole ring, including protected entries.
pub open spec fn survivors(s: Seq<ChunkMeta>, k: nat) -> Seq<ChunkMeta>
    decreases s.len(),
{
    if k == 0 || s.len() == 0 { s }
    else if s[0].closed && !s[0].pinned { survivors(s.drop_first(), (k - 1) as nat) }
    else { seq![s[0]] + survivors(s.drop_first(), k) }
}

pub proof fn ledger_evict_prefix(s: Seq<ChunkMeta>, k: nat)
    requires k <= eligible(s).len(),
    ensures
        measure(survivors(s, k)).plus(measure(eligible(s).take(k as int))) == measure(s),
        eligible(survivors(s, k)) == eligible(s).skip(k as int),
    decreases s.len(),
{
    if k == 0 {
        assert(eligible(s).skip(0) =~= eligible(s));
    } else {
        let head = s[0];
        let tail = s.drop_first();
        assert(s =~= seq![head] + tail);
        measure_join(seq![head], tail);
        if head.closed && !head.pinned {
            ledger_evict_prefix(tail, (k - 1) as nat);
            assert(eligible(s).take(k as int) =~= seq![head] + eligible(tail).take(k - 1));
            measure_join(seq![head], eligible(tail).take(k - 1));
            assert(eligible(s).skip(k as int) =~= eligible(tail).skip(k - 1));
        } else {
            ledger_evict_prefix(tail, k);
            let kept = survivors(s, k);
            assert(kept.drop_first() =~= survivors(tail, k));
            measure_join(seq![head], survivors(tail, k));
        }
    }
}

// Open or pinned descriptors in ring order: the part no plan may delete (REQ-04).
pub open spec fn protected(s: Seq<ChunkMeta>) -> Seq<ChunkMeta>
    decreases s.len(),
{
    if s.len() == 0 { Seq::empty() }
    else if s[0].closed && !s[0].pinned { protected(s.drop_first()) }
    else { seq![s[0]] + protected(s.drop_first()) }
}

proof fn protected_survive(s: Seq<ChunkMeta>, k: nat)
    ensures protected(survivors(s, k)) == protected(s),
    decreases s.len(),
{
    if k != 0 && s.len() != 0 {
        let tail = s.drop_first();
        if s[0].closed && !s[0].pinned {
            protected_survive(tail, (k - 1) as nat);
        } else {
            protected_survive(tail, k);
            assert(survivors(s, k).drop_first() =~= survivors(tail, k));
        }
    }
}

proof fn only_protected_remain(s: Seq<ChunkMeta>)
    requires eligible(s).len() == 0,
    ensures protected(s) == s,
    decreases s.len(),
{
    if s.len() > 0 {
        let tail = s.drop_first();
        only_protected_remain(tail);
        assert(seq![s[0]] + tail =~= s);
    }
}

pub open spec fn fits(t: Totals, x: u64, p: BudgetPolicy, removed: Amounts) -> bool {
    t.bytes - removed.bytes + x <= p.max_bytes && t.duration_ns - removed.duration <= p.max_duration_ns
}

pub open spec fn valid_plan(s: Seq<ChunkMeta>, t: Totals, x: u64, f: u64, p: BudgetPolicy, plan: RingPlan) -> bool {
    let e = eligible(s);
    if f < p.min_free_bytes + x {
        plan == RingPlan::StopStoragePressure
    } else if x > p.max_bytes {
        plan == RingPlan::ChunkTooLarge
    } else if t.bytes - measure(e).bytes + x > p.max_bytes {
        plan matches RingPlan::StopRingFullPinned { remaining_bytes } && remaining_bytes == t.bytes - measure(e).bytes
    } else {
        plan matches RingPlan::Allow { evict_count: k } && {
            &&& k <= e.len()
            &&& forall |j: int| 0 <= j < k ==> (#[trigger] e[j]).closed && !e[j].pinned
            &&& t.bytes - measure(e.take(k as int)).bytes + x <= p.max_bytes
            &&& k == e.len() || fits(t, x, p, measure(e.take(k as int)))
            &&& k == 0 || !fits(t, x, p, measure(e.take(k - 1)))
        }
    }
}

// INTENT-001 restated over the ring that remains after deleting the planned prefix. With an
// exact ledger every decision of valid_plan implies its intent clause, so weakening the
// specification itself is a verification error and not only a weaker promise.
pub proof fn plan_meets_intent(s: Seq<ChunkMeta>, t: Totals, x: u64, f: u64, p: BudgetPolicy, plan: RingPlan)
    requires t.model() == measure(s), valid_plan(s, t, x, f, p, plan),
    ensures
        match plan {
            RingPlan::Allow { evict_count: k } => {
                let kept = survivors(s, k as nat);
                &&& f >= p.min_free_bytes + x
                &&& k <= eligible(s).len()
                &&& protected(kept) == protected(s)
                &&& eligible(kept) == eligible(s).skip(k as int)
                &&& measure(kept).bytes + x <= p.max_bytes
                &&& measure(kept).duration <= p.max_duration_ns || eligible(kept).len() == 0
                &&& k > 0 ==> {
                    let before = survivors(s, (k - 1) as nat);
                    measure(before).bytes + x > p.max_bytes || measure(before).duration > p.max_duration_ns
                }
            },
            RingPlan::StopStoragePressure => f < p.min_free_bytes + x,
            RingPlan::ChunkTooLarge => f >= p.min_free_bytes + x && x > p.max_bytes,
            RingPlan::StopRingFullPinned { remaining_bytes } => {
                &&& f >= p.min_free_bytes + x && x <= p.max_bytes
                &&& remaining_bytes == measure(protected(s)).bytes
                &&& measure(protected(s)).bytes + x > p.max_bytes
            },
        },
{
    let e = eligible(s);
    match plan {
        RingPlan::Allow { evict_count: k } => {
            ledger_evict_prefix(s, k as nat);
            protected_survive(s, k as nat);
            if k > 0 {
                ledger_evict_prefix(s, (k - 1) as nat);
            }
        },
        RingPlan::StopRingFullPinned { remaining_bytes } => {
            let all = e.len();
            ledger_evict_prefix(s, all);
            assert(e.take(all as int) =~= e);
            protected_survive(s, all);
            only_protected_remain(survivors(s, all));
        },
        _ => {},
    }
}

/// Ordered source of descriptors. A cursor pops exactly the oldest remaining entry.
/// Storage supplies its locked index lazily; a slice implements the same contract below.
pub trait OrderedChunks {
    spec fn rest(&self) -> Seq<ChunkMeta>;

    /// Consume one descriptor, or report that the sequence is exhausted.
    fn pop(&mut self) -> (item: Option<ChunkMeta>)
        ensures
            if old(self).rest().len() == 0 {
                item == None && final(self).rest() == old(self).rest()
            } else {
                item == Some(old(self).rest()[0]) && final(self).rest() == old(self).rest().drop_first()
            };
}

impl OrderedChunks for &[ChunkMeta] {
    open spec fn rest(&self) -> Seq<ChunkMeta> { (**self)@ }

    fn pop(&mut self) -> (item: Option<ChunkMeta>) {
        if self.is_empty() {
            return None;
        }
        let c = self[0];
        *self = &self[1..];
        Some(c)
    }
}

/// Decide before deleting. Only the visited prefix of the locked index is requested.
pub fn plan_eviction<C: OrderedChunks>(
    ordered: &mut C,
    totals: Totals,
    incoming: u64,
    host_free: u64,
    policy: BudgetPolicy,
) -> (plan: RingPlan)
    requires
        old(ordered).rest().len() <= usize::MAX,
        measure(eligible(old(ordered).rest())).bytes <= totals.bytes,
        measure(eligible(old(ordered).rest())).duration <= totals.duration_ns,
    ensures
        valid_plan(old(ordered).rest(), totals, incoming, host_free, policy, plan),
        plan matches RingPlan::Allow { evict_count: k } ==>
            eligible(final(ordered).rest()) == eligible(old(ordered).rest()).skip(k as int),
        plan == RingPlan::StopStoragePressure || plan == RingPlan::ChunkTooLarge ==>
            final(ordered).rest() == old(ordered).rest(),
{
    if u128::from(host_free) < u128::from(policy.min_free_bytes) + u128::from(incoming) {
        return RingPlan::StopStoragePressure;
    }
    if incoming > policy.max_bytes {
        return RingPlan::ChunkTooLarge;
    }
    let ghost all = eligible(ordered.rest());
    proof { eligible_bounds(ordered.rest()); }
    let capacity = u128::from(policy.max_bytes - incoming);
    let mut bytes = totals.bytes;
    let mut duration = totals.duration_ns;
    let mut k = 0usize;
    loop
        invariant
            host_free >= policy.min_free_bytes + incoming,
            incoming <= policy.max_bytes, capacity == policy.max_bytes - incoming,
            measure(all).bytes <= totals.bytes, measure(all).duration <= totals.duration_ns,
            forall |j: int| 0 <= j < all.len() ==> (#[trigger] all[j]).closed && !all[j].pinned,
            k <= all.len() <= usize::MAX,
            all == eligible(old(ordered).rest()),
            eligible(ordered.rest()) == all.skip(k as int),
            bytes == totals.bytes - measure(all.take(k as int)).bytes,
            duration == totals.duration_ns - measure(all.take(k as int)).duration,
            k == 0 || !fits(totals, incoming, policy, measure(all.take(k - 1))),
        decreases ordered.rest().len(),
    {
        proof {
            assert(all =~= all.take(k as int) + all.skip(k as int));
            measure_join(all.take(k as int), all.skip(k as int));
            measure_bounds(all.skip(k as int));
        }
        let over_bytes = bytes > capacity;
        let over_duration = duration > u128::from(policy.max_duration_ns);
        if !over_bytes && !over_duration {
            return RingPlan::Allow { evict_count: k };
        }
        let ghost before = ordered.rest();
        let Some(chunk) = ordered.pop() else {
            assert(all.take(k as int) =~= all);
            return if over_bytes {
                RingPlan::StopRingFullPinned { remaining_bytes: bytes }
            } else {
                RingPlan::Allow { evict_count: k }
            };
        };
        if evictable(chunk) {
            proof {
                assert(all[k as int] == chunk);
                assert(all.skip(k + 1) =~= eligible(before.drop_first()));
                assert(all.take(k + 1) =~= all.take(k as int).push(chunk));
                measure_push(all.take(k as int), chunk);
                measure_one(chunk);
                measure_join(seq![chunk], eligible(before.drop_first()));
                measure_bounds(eligible(before.drop_first()));
            }
            bytes -= u128::from(chunk.bytes);
            duration -= u128::from(chunk.duration_ns);
            k += 1;
        }
    }
}

/// Plan from a complete oldest-first slice, including open or pinned descriptors.
pub fn plan_eviction_from_all(
    mut ordered: &[ChunkMeta],
    incoming: u64,
    host_free: u64,
    policy: BudgetPolicy,
) -> (plan: RingPlan)
    ensures exists |t: Totals| #[trigger] t.model() == measure(ordered@) && valid_plan(ordered@, t, incoming, host_free, policy, plan),
{
    assert(ordered.len() <= usize::MAX);
    let totals = ledger_recover(ordered);
    proof { eligible_bounds(ordered@); }
    plan_eviction(&mut ordered, totals, incoming, host_free, policy)
}

} // verus!

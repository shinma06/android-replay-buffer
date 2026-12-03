//! Endpoint, anchor and evenly spaced contact-sheet selection (INTENT-010).
#[cfg(not(verus_keep_ghost))]
use vstd::prelude::verus;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

verus! {

/// Number of selected positions before n.
pub open spec fn count(bits: Seq<bool>, n: nat) -> nat
    decreases n,
{
    if n == 0 { 0 } else { count(bits, (n - 1) as nat) + if bits[n - 1] { 1nat } else { 0nat } }
}

proof fn lemma_mark(bits: Seq<bool>, at: int, n: nat)
    requires 0 <= at < bits.len(), n <= bits.len(), !bits[at],
    ensures count(bits.update(at, true), n) == count(bits, n) + if at < n { 1nat } else { 0nat },
    decreases n,
{
    if n > 0 { lemma_mark(bits, at, (n - 1) as nat); }
}

proof fn lemma_clear(bits: Seq<bool>, n: nat)
    requires n <= bits.len(), forall|i: int| 0 <= i < bits.len() ==> !bits[i],
    ensures count(bits, n) == 0,
    decreases n,
{
    if n > 0 { lemma_clear(bits, (n - 1) as nat); }
}

pub open spec fn endpoints(len: nat, budget: nat) -> Seq<int> {
    if len == 0 || budget == 0 { seq![] }
    else if len == 1 || budget == 1 { seq![0int] }
    else { seq![0int, len - 1] }
}

/// Ordered reservation list, independent of the mutable production bitmap.
pub open spec fn priority(start: int, len: nat, budget: nat, anchors: Seq<usize>, n: nat) -> Seq<int>
    decreases n,
{
    if n == 0 { endpoints(len, budget) } else {
        let prefix = priority(start, len, budget, anchors, (n - 1) as nat);
        let offset = anchors[n - 1] - start;
        if prefix.len() < budget && 0 <= offset < len && !prefix.contains(offset) {
            prefix.push(offset)
        } else { prefix }
    }
}

proof fn lemma_priority_prefix(start: int, len: nat, budget: nat, a: Seq<usize>, i: nat, n: nat)
    requires i <= n <= a.len(),
    ensures priority(start, len, budget, a, i).is_prefix_of(priority(start, len, budget, a, n)),
    decreases n - i,
{
    if i < n {
        lemma_priority_prefix(start, len, budget, a, i, (n - 1) as nat);
    }
}

proof fn lemma_priority_full(start: int, len: nat, b: nat, a: Seq<usize>, i: nat, n: nat)
    requires i <= n <= a.len(), priority(start, len, b, a, i).len() == b,
    ensures priority(start, len, b, a, n) == priority(start, len, b, a, i),
    decreases n - i,
{
    if i < n { lemma_priority_full(start, len, b, a, i, (n - 1) as nat); }
}

/// Credit before the kth unreserved position. Reserved positions do not advance the clock.
pub open spec fn spacing(f: int, g: int, k: nat) -> int
    decreases k,
{
    if k == 0 { f } else {
        let c = spacing(f, g, (k - 1) as nat);
        if c >= g { c - g } else { c + f + 1 }
    }
}

pub open spec fn marked(bits: Seq<bool>, list: Seq<int>) -> bool {
    forall|i: int| 0 <= i < bits.len() ==> bits[i] == list.contains(i)
}

proof fn lemma_marked_push(bits: Seq<bool>, list: Seq<int>, at: int)
    requires marked(bits, list), 0 <= at < bits.len(),
    ensures marked(bits.update(at, true), list.push(at)),
{
    assert forall|i: int| 0 <= i < bits.len() implies bits.update(at, true)[i] == list.push(at).contains(i) by {
        if i == at { assert(list.push(at)[list.len() as int] == i); }
        else if list.contains(i) {
            let j = choose|j: int| 0 <= j < list.len() && list[j] == i;
            assert(list.push(at)[j] == i);
        } else if list.push(at).contains(i) {
            let j = choose|j: int| 0 <= j < list.push(at).len() && list.push(at)[j] == i;
            assert(list[j] == i);
        }
    }
}

#[verifier::opaque]
spec fn balanced(c: int, f: int, g: int, taken: int, visited: int) -> bool {
    c + taken * (g + f + 1) == f + visited * (f + 1)
}

proof fn lemma_credit_init(f: int, g: int)
    ensures balanced(f, f, g, 0, 0),
{ reveal(balanced); }

proof fn lemma_credit_step(c: int, f: int, g: int, taken: int, visited: int)
    requires balanced(c, f, g, taken, visited),
    ensures balanced(c - g, f, g, taken + 1, visited + 1), balanced(c + f + 1, f, g, taken, visited + 1),
{
    reveal(balanced);
    assert((taken + 1) * (g + f + 1) == taken * (g + f + 1) + (g + f + 1)) by(nonlinear_arith);
    assert((visited + 1) * (f + 1) == visited * (f + 1) + (f + 1)) by(nonlinear_arith);
}

proof fn lemma_final_credit(c: int, f: int, g: int, taken: int)
    requires 0 <= f, 0 <= g, 0 <= c <= f + g, balanced(c, f, g, taken, f + g),
    ensures taken == f,
{
    reveal(balanced);
    let period = g + f + 1;
    assert(c + taken * period == f * period + (f + g)) by(nonlinear_arith)
        requires c + taken * (g + f + 1) == f + (g + f) * (f + 1), period == g + f + 1;
    if taken < f {
        vstd::arithmetic::mul::lemma_mul_inequality(taken + 1, f, period);
        assert((taken + 1) * period == taken * period + period) by(nonlinear_arith);
    } else if taken > f {
        vstd::arithmetic::mul::lemma_mul_inequality(f + 1, taken, period);
        assert((f + 1) * period == f * period + period) by(nonlinear_arith);
    }
}

pub open spec fn sample(mask: Seq<bool>, f: int, g: int, i: int) -> bool {
    mask[i] || spacing(f, g, (i - count(mask, i as nat)) as nat) >= g
}

/// Marks an initially clear bitmap in place. The caller visits its slots in ascending order.
pub fn select_slots(start: usize, slots: &mut [bool], max_tiles: usize, anchors: &[usize])
    requires forall|i: int| 0 <= i < old(slots)@.len() ==> !old(slots)@[i],
    ensures ({
        let bits = final(slots)@;
        let n = old(slots)@.len();
        let b = vstd::math::min(n as int, max_tiles as int) as nat;
        let reserved = priority(start as int, n, b, anchors@, anchors@.len());
        let mask = Seq::new(n, |i: int| reserved.contains(i));
        &&& bits.len() == n
        &&& count(bits, n) == b
        &&& reserved.len() == b ==> bits == mask
        &&& forall|i: int| 0 <= i < n ==> (#[trigger] bits[i]) == sample(mask, b - reserved.len(), n - b, i)
    }),
{
    let budget = slots.len().min(max_tiles);
    let free = reserve(start, slots, budget, anchors);
    fill(slots, budget, free);
}

fn reserve(start: usize, slots: &mut [bool], budget: usize, anchors: &[usize]) -> (free: usize)
    requires budget <= old(slots)@.len(), forall|i: int| 0 <= i < old(slots)@.len() ==> !old(slots)@[i],
    ensures ({
        let n = old(slots)@.len();
        let list = priority(start as int, n, budget as nat, anchors@, anchors@.len());
        &&& final(slots)@ == Seq::new(n, |i: int| list.contains(i))
        &&& free + list.len() == budget
        &&& count(final(slots)@, n) == list.len()
    }),
{
    let len = slots.len();
    let mut free = budget;
    proof { lemma_clear(slots@, len as nat); }
    if free > 0 {
        proof { lemma_mark(slots@, 0, len as nat); }
        slots[0] = true;
        free -= 1;
    }
    if free > 0 {
        proof { lemma_mark(slots@, len - 1, len as nat); }
        slots[len - 1] = true;
        free -= 1;
    }
    let mut j = 0;
    let ghost mut list = endpoints(len as nat, budget as nat);
    assert forall|k: int| 0 <= k < len implies slots@[k] == list.contains(k) by {
        if list.contains(k) {
            let x = choose|x: int| 0 <= x < list.len() && list[x] == k;
            if x != 0 { assert(x == 1); }
        } else if slots@[k] {
            if k == 0 { assert(list[0] == k); } else { assert(list[1] == k); }
        }
    }
    while j < anchors.len() && free > 0
        invariant
            slots@.len() == len, budget <= len, j <= anchors.len(),
            list == priority(start as int, len as nat, budget as nat, anchors@, j as nat),
            marked(slots@, list), free + list.len() == budget, count(slots@, len as nat) == list.len(),
        decreases anchors.len() - j,
    {
        let a = anchors[j];
        if start <= a && a - start < len && !slots[a - start] {
            let offset = a - start;
            proof {
                lemma_mark(slots@, offset as int, len as nat);
                lemma_marked_push(slots@, list, offset as int);
                list = list.push(offset as int);
            }
            slots[offset] = true;
            free -= 1;
        }
        j += 1;
    }
    if free == 0 { proof { lemma_priority_full(start as int, len as nat, budget as nat, anchors@, j as nat, anchors@.len()); } }
    assert(slots@ =~= Seq::new(len as nat, |i: int| list.contains(i)));
    free
}

fn fill(slots: &mut [bool], budget: usize, free: usize)
    requires budget <= old(slots)@.len(), free + count(old(slots)@, old(slots)@.len()) == budget,
    ensures ({
        let n = old(slots)@.len();
        let mask = old(slots)@;
        &&& final(slots)@.len() == n
        &&& count(final(slots)@, n) == budget
        &&& free == 0 ==> final(slots)@ == mask
        &&& forall|i: int| 0 <= i < n ==> (#[trigger] final(slots)@[i]) == sample(mask, free as int, n - budget, i)
    }),
{
    let len = slots.len();
    let gap = len - budget;
    let mut credit = free;
    let ghost mask = slots@;
    proof { lemma_credit_init(free as int, gap as int); }
    let ghost mut taken = 0int;
    let ghost mut visited = 0nat;
    let mut i = 0;
    while i < len
        invariant
            slots@.len() == len, i <= len, mask.len() == len,
            free + count(mask, len as nat) == budget, gap + budget == len,
            forall|k: int| i <= k < len ==> (#[trigger] slots@[k]) == mask[k],
            forall|k: int| 0 <= k < i ==> (#[trigger] slots@[k]) == sample(mask, free as int, gap as int, k),
            taken >= 0, taken == 0 ==> slots@ == mask,
            taken + count(mask, i as nat) == count(slots@, i as nat),
            visited + count(mask, i as nat) == i,
            credit == spacing(free as int, gap as int, visited), credit <= free + gap,
            balanced(credit as int, free as int, gap as int, taken, visited as int),
        decreases len - i,
    {
        assert(slots@[i as int] == mask[i as int]);
        if !slots[i] {
            proof { lemma_credit_step(credit as int, free as int, gap as int, taken, visited as int); }
            if credit >= gap {
                proof { lemma_mark(slots@, i as int, i as nat); taken = taken + 1; }
                slots[i] = true;
                credit -= gap;
            } else {
                credit += free + 1;
            }
            proof { visited = visited + 1; };
        }
        i += 1;
    }
    proof { lemma_final_credit(credit as int, free as int, gap as int, taken); };
}

/// Post-state as observed by a caller of the executable slice API.
#[verifier::prophetic]
pub open spec fn output(start: usize, n: nat, budget: usize, a: &[usize], bits: Seq<bool>) -> bool {
    exists|s: &mut [bool]| s@.len() == n && final(s)@ == bits &&
        #[trigger] select_slots.ensures((start, s, budget, a), ())
}

/// What a caller holds after [`select_slots`], for every clear slice.
///
/// A theorem cannot make the call, so this function does. Its proof fails when `output` stops
/// describing an actual call. Production calls [`select_slots`] itself.
pub fn select_slots_contract(start: usize, slots: &mut [bool], max_tiles: usize, anchors: &[usize])
    requires forall|i: int| 0 <= i < old(slots)@.len() ==> !old(slots)@[i],
    ensures output(start, old(slots)@.len(), max_tiles, anchors, final(slots)@),
{
    select_slots(start, slots, max_tiles, anchors);
}

pub proof fn lemma_contact_result(start: usize, n: nat, budget: usize, a: &[usize], bits: Seq<bool>)
    requires output(start, n, budget, a, bits),
    ensures
        bits.len() == n,
        count(bits, n) == if n <= budget { n } else { budget as nat },
        n > 0 && budget > 0 ==> bits[0],
        n >= 2 && budget >= 2 ==> bits[n - 1],
{
    let b = vstd::math::min(n as int, budget as int) as nat;
    let e = endpoints(n, b);
    let p = priority(start as int, n, b, a@, a@.len());
    lemma_priority_prefix(start as int, n, b, a@, 0, a@.len());
    if n > 0 && budget > 0 { assert(e[0] == 0); assert(p[0] == 0); assert(p.contains(0)); }
    if n >= 2 && budget >= 2 { assert(e[1] == n - 1); assert(p[1] == n - 1); assert(p.contains(n - 1)); }
}

pub proof fn lemma_anchor_result(start: usize, n: nat, budget: usize, a: &[usize], bits: Seq<bool>, j: int)
    requires output(start, n, budget, a, bits), 0 <= j < a.len(), 0 <= a@[j] - start < n,
    ensures ({
        let b = vstd::math::min(n as int, budget as int) as nat;
        let before = priority(start as int, n, b, a@, j as nat);
        let offset = a@[j] - start;
        bits[offset] == (before.contains(offset) || before.len() < b)
    }),
{
    let b = vstd::math::min(n as int, budget as int) as nat;
    let off = a@[j] - start;
    let before = priority(start as int, n, b, a@, j as nat);
    let next = priority(start as int, n, b, a@, (j + 1) as nat);
    let all = priority(start as int, n, b, a@, a@.len());
    lemma_priority_bounds(start as int, n, b, a@, j as nat);
    lemma_priority_prefix(start as int, n, b, a@, (j + 1) as nat, a@.len());
    if before.contains(off) || before.len() < b {
        if !before.contains(off) { assert(next[before.len() as int] == off); }
        let k = choose|k: int| 0 <= k < next.len() && next[k] == off;
        assert(all[k] == off);
        assert(all.contains(off));
    } else {
        lemma_priority_full(start as int, n, b, a@, j as nat, a@.len());
    }
}

proof fn lemma_priority_bounds(start: int, n: nat, b: nat, a: Seq<usize>, j: nat)
    requires j <= a.len(),
    ensures priority(start, n, b, a, j).len() <= b,
    decreases j,
{
    if j > 0 { lemma_priority_bounds(start, n, b, a, (j - 1) as nat); }
}

/// Pins the reservation model (including skipped/out-of-range and repeated anchors) to INTENT-010.
pub proof fn lemma_reservation_result(start: int, n: nat, b: nat, a: Seq<usize>, j: nat)
    requires j < a.len(),
    ensures
        priority(start, n, b, a, 0) == (if b == 0 || n == 0 { seq![] }
            else if b == 1 || n == 1 { seq![0int] } else { seq![0int, n - 1] }),
        ({
            let prior = priority(start, n, b, a, j);
            let off = a[j as int] - start;
            priority(start, n, b, a, j + 1) == if 0 <= off < n && !prior.contains(off) && prior.len() < b {
                prior.push(off)
            } else { prior }
        }),
{}

/// Every remaining choice is determined by its rank among unreserved slots.
pub proof fn lemma_spacing_result(start: usize, n: nat, budget: usize, a: &[usize], bits: Seq<bool>, i: int)
    requires output(start, n, budget, a, bits), 0 <= i < n,
    ensures ({
        let b = vstd::math::min(n as int, budget as int) as nat;
        let p = priority(start as int, n, b, a@, a@.len());
        let mask = Seq::new(n, |k: int| p.contains(k));
        bits[i] == (p.contains(i) || spacing(b - p.len(), n - b, (i - count(mask, i as nat)) as nat) >= n - b)
    }),
{}

pub proof fn lemma_credit_result(f: int, g: int, k: nat)
    ensures spacing(f, g, 0) == f,
        spacing(f, g, k + 1) == if spacing(f, g, k) < g { spacing(f, g, k) + f + 1 } else { spacing(f, g, k) - g },
{}

/// INTENT-010 C-4, including a maximum-width usize. Only the taken branch needs its arithmetic.
pub proof fn lemma_credit_bounds(f: nat, g: nat, k: nat)
    requires f + g <= usize::MAX,
    ensures ({
        let c = spacing(f as int, g as int, k);
        &&& 0 <= c <= f + g
        &&& c >= g ==> 0 <= c - g <= usize::MAX
        &&& c < g ==> f + 1 <= usize::MAX && c + f + 1 <= usize::MAX
    }),
    decreases k,
{
    if k > 0 { lemma_credit_bounds(f, g, (k - 1) as nat); }
}

proof fn lemma_count_bound(bits: Seq<bool>, n: nat, i: int)
    requires n <= bits.len(),
    ensures count(bits, n) <= n, 0 <= i < n ==> (bits[i] ==> count(bits, n) > 0)
        && (!bits[i] ==> count(bits, n) < n),
    decreases n,
{
    if n > 0 { lemma_count_bound(bits, (n - 1) as nat, i); }
}

pub proof fn lemma_budget_result(start: usize, n: nat, b: usize, a: &[usize], bits: Seq<bool>, i: int)
    requires output(start, n, b, a, bits),
    ensures n == 0 ==> bits.len() == 0,
        0 <= i < n && b == 0 ==> !bits[i],
        0 <= i < n && b >= n ==> bits[i],
{
    lemma_contact_result(start, n, b, a, bits);
    lemma_count_bound(bits, n, i);
}

pub proof fn lemma_count_result(bits: Seq<bool>, k: nat)
    requires k < bits.len(),
    ensures count(bits, 0) == 0, count(bits, k + 1) == count(bits, k) + if bits[k as int] { 1nat } else { 0nat },
{}

pub proof fn lemma_contact_domain(start: usize, slots: &mut [bool], b: usize, a: &[usize])
    requires forall|i: int| 0 <= i < old(slots)@.len() ==> !old(slots)@[i],
    ensures select_slots.requires((start, slots, b, a)),
{}

} // verus!

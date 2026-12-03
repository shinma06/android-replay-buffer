//! MP4 tick durations and timestamps in nanoseconds, saturated to their destination type.
#[cfg(not(verus_keep_ghost))]
use vstd::prelude::verus;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

verus! {

pub open spec fn quotient(magnitude: int, scale: u32) -> int {
    magnitude * 1_000_000_000 / (scale as int)
}

pub open spec fn truncated(t: i64, scale: u32) -> int {
    if t < 0 { -quotient(-(t as int), scale) } else { quotient(t as int, scale) }
}

/// Converts an unsigned duration. The MP4 reader supplies a positive timescale (TCB-31).
pub fn ticks_to_ns_unsigned(ticks: u64, timescale: u32) -> (ns: u64)
    requires timescale > 0,
    ensures ns == vstd::math::min(u64::MAX as int, quotient(ticks as int, timescale)),
{
    let q = (u128::from(ticks) * 1_000_000_000) / u128::from(timescale);
    u64::try_from(q).unwrap_or(u64::MAX)
}

/// Converts a signed timestamp, truncating toward zero before saturation.
pub fn ticks_to_ns_signed(ticks: i64, timescale: u32) -> (ns: i64)
    requires timescale > 0,
    ensures ns == vstd::math::max(i64::MIN as int,
        vstd::math::min(i64::MAX as int, truncated(ticks, timescale))),
{
    let wide = i128::from(ticks);
    let mag = u128::try_from(if ticks < 0 { -wide } else { wide }).unwrap_or(0);
    let q = (mag * 1_000_000_000) / u128::from(timescale);
    match i64::try_from(q) {
        Ok(n) => if ticks < 0 { -n } else { n },
        Err(_) => if ticks < 0 { i64::MIN } else { i64::MAX },
    }
}

/// Product bounds for both input types, before the division or saturation.
pub proof fn lemma_product_bounds(s: i64, u: u64)
    ensures
        (vstd::math::abs(s as int) as int) * 1_000_000_000 < 9_903_520_314_283_042_199_192_993_792int,
        (u as int) * 1_000_000_000 < 19_807_040_628_566_084_398_385_987_584int,
{}

proof fn lemma_floor(mag: int, ts: u32)
    requires mag >= 0, ts > 0,
    ensures ({
        let q = quotient(mag, ts);
        &&& mag == 0 ==> q == 0
        &&& ts == 1_000_000_000 ==> q == mag
        &&& q >= 0
        &&& q * ts <= mag * 1_000_000_000 < q * ts + ts
    }),
{
    if ts == 1_000_000_000 {
        vstd::arithmetic::div_mod::lemma_div_multiples_vanish(mag, 1_000_000_000);
    }
    if mag == 0 {
        vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(0, ts as int, 0, 0);
    }
    vstd::arithmetic::div_mod::lemma_fundamental_div_mod(mag * 1_000_000_000, ts as int);
    vstd::arithmetic::div_mod::lemma_mod_pos_bound(mag * 1_000_000_000, ts as int);
    vstd::arithmetic::mul::lemma_mul_is_commutative(ts as int, quotient(mag, ts));
}

/// Independent quotient inequalities also specify the exact instant saturation starts.
pub proof fn lemma_unsigned_result(t: u64, ts: u32, ns: u64)
    requires ts > 0, ticks_to_ns_unsigned.ensures((t, ts), ns),
    ensures ({
        let n = (t as int) * 1_000_000_000;
        let base = (ns as int) * ts;
        &&& base <= n
        &&& ns < u64::MAX ==> n < base + ts
        &&& t == 0 ==> ns == 0
        &&& ts == 1_000_000_000 ==> ns == t
    }),
{
    lemma_floor(t as int, ts);
    vstd::arithmetic::mul::lemma_mul_inequality(ns as int, quotient(t as int, ts), ts as int);
}

pub proof fn lemma_signed_result(t: i64, ts: u32, ns: i64)
    requires ts > 0, ticks_to_ns_signed.ensures((t, ts), ns),
    ensures ({
        let n = (t as int) * 1_000_000_000;
        let base = (ns as int) * ts;
        &&& t >= 0 ==> ns >= 0 && base <= n && (ns < i64::MAX ==> n < base + ts)
        &&& t < 0 ==> ns <= 0 && n <= base && (ns > i64::MIN ==> base - ts < n)
        &&& t == 0 ==> ns == 0
        &&& ts == 1_000_000_000 ==> ns == t
    }),
{
    if t < 0 {
        let mag = -(t as int);
        lemma_floor(mag, ts);
        vstd::arithmetic::mul::lemma_mul_inequality(-(ns as int), quotient(mag, ts), ts as int);
        assert((-(ns as int)) * ts == -((ns as int) * ts)) by (nonlinear_arith);
    } else {
        lemma_floor(t as int, ts);
        vstd::arithmetic::mul::lemma_mul_inequality(ns as int, quotient(t as int, ts), ts as int);
    }
}

pub proof fn lemma_unsigned_order_result(a: u64, b: u64, ts: u32, x: u64, y: u64)
    requires a <= b, ts > 0, ticks_to_ns_unsigned.ensures((a, ts), x), ticks_to_ns_unsigned.ensures((b, ts), y),
    ensures x <= y,
{
    vstd::arithmetic::div_mod::lemma_div_is_ordered(a * 1_000_000_000, b * 1_000_000_000, ts as int);
}

pub proof fn lemma_signed_order_result(a: i64, b: i64, ts: u32, x: i64, y: i64)
    requires a <= b, ts > 0, ticks_to_ns_signed.ensures((a, ts), x), ticks_to_ns_signed.ensures((b, ts), y),
    ensures x <= y,
{
    if b < 0 {
        vstd::arithmetic::div_mod::lemma_div_is_ordered(-b * 1_000_000_000, -a * 1_000_000_000, ts as int);
    } else if a >= 0 {
        vstd::arithmetic::div_mod::lemma_div_is_ordered(a * 1_000_000_000, b * 1_000_000_000, ts as int);
    } else {
        lemma_signed_result(a, ts, x);
        lemma_signed_result(b, ts, y);
    }
}

/// Connects truncation to the exact rounding rule used when writing MP4 durations.
pub proof fn lemma_round_trip_result(t: u64, ts: u32, ns: u64)
    requires 1 <= ts <= 500_000_000, quotient(t as int, ts) <= u64::MAX,
        ticks_to_ns_unsigned.ensures((t, ts), ns),
    ensures crate::timeline::rounded(ns as int, ts) == t,
{
    lemma_floor(t as int, ts);
    let biased = (ns as int) * ts + 500_000_000;
    vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(biased, 1_000_000_000, t as int,
        biased - t * 1_000_000_000);
}

pub proof fn lemma_public_domain(s: i64, u: u64, ts: u32)
    requires ts > 0,
    ensures ticks_to_ns_signed.requires((s, ts)), ticks_to_ns_unsigned.requires((u, ts)),
{}

/// In particular, -1/3 second truncates toward zero; both signed saturation limits are observable.
pub proof fn example_tick_result(frac: i64, low: i64, high: i64, duration: u64, cap: u64)
    requires
        ticks_to_ns_signed.ensures(((-1) as i64, 3), frac),
        ticks_to_ns_signed.ensures((i64::MIN, 1), low),
        ticks_to_ns_signed.ensures((i64::MAX, 1), high),
        ticks_to_ns_unsigned.ensures((1, 3), duration),
        ticks_to_ns_unsigned.ensures((u64::MAX, 1), cap),
    ensures frac == -333_333_333, low == i64::MIN, high == i64::MAX,
        duration == 333_333_333, cap == u64::MAX,
{}

/// Counterexamples to extending K9-6: 800 MHz, and 500,000,003 Hz, the first timescale at
/// which the round trip loses a tick (it still holds at 500,000,001 and 500,000,002).
pub proof fn example_round_trip_limit(ns: u64, first: u64)
    requires
        ticks_to_ns_unsigned.ensures((3, 800_000_000), ns),
        ticks_to_ns_unsigned.ensures((166_666_668, 500_000_003), first),
    ensures
        crate::timeline::rounded(ns as int, 800_000_000) == 2,
        crate::timeline::rounded(first as int, 500_000_003) == 166_666_667,
{}

} // verus!

//! Integral JPEG tile dimensions with nearest, half-up aspect-ratio rounding.
#[cfg(not(verus_keep_ghost))]
use vstd::prelude::verus;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

verus! {

pub open spec fn positive(n: u32) -> int {
    vstd::math::max(1, n as int)
}

pub open spec fn numerator(short: int, edge: int) -> int { short * edge }

pub open spec fn scaled_short(short: int, long: int, edge: int) -> int {
    vstd::math::max(1, (numerator(short, edge) + long / 2) / long)
}

pub open spec fn error(out: int, long: int, ideal: int) -> int {
    vstd::math::abs(out * long - ideal) as int
}

/// Common integer rounding facts for touch coordinates and JPEG dimensions.
pub(crate) proof fn lemma_half_up(n: int, d: int, limit: int)
    requires d > 0, limit >= 0, 0 <= n <= limit * d,
    ensures ({
        let q = (n + d / 2) / d;
        &&& 0 <= q <= limit
        &&& n == 0 ==> q == 0
        &&& n == limit * d ==> q == limit
        &&& -(d / 2) <= q * d - n <= d / 2
        &&& -d < 2 * (q * d - n) <= d
    }),
{
    let h = d / 2;
    let q = (n + h) / d;
    vstd::arithmetic::div_mod::lemma_fundamental_div_mod(n + h, d);
    vstd::arithmetic::div_mod::lemma_mod_pos_bound(n + h, d);
    vstd::arithmetic::mul::lemma_mul_is_commutative(d, q);
    vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(h, d, 0, h);
    vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(limit * d + h, d, limit, h);
    vstd::arithmetic::div_mod::lemma_div_is_ordered(h, n + h, d);
    vstd::arithmetic::div_mod::lemma_div_is_ordered(n + h, limit * d + h, d);
}

proof fn lemma_scaled_short(short: int, long: int, edge: int)
    requires 1 <= short <= long <= u32::MAX, 1 <= edge <= u32::MAX,
    ensures
        0 <= numerator(short, edge) + long / 2 <= u64::MAX,
        1 <= scaled_short(short, long, edge) <= edge,
{
    vstd::arithmetic::mul::lemma_mul_upper_bound(short, u32::MAX as int, edge, u32::MAX as int);
    vstd::arithmetic::mul::lemma_mul_inequality(0, short, edge);
    vstd::arithmetic::mul::lemma_mul_inequality(short, long, edge);
    vstd::arithmetic::mul::lemma_mul_is_commutative(long, edge);
    lemma_half_up(numerator(short, edge), long, edge);
}

/// Result of fitting one dimension, with the other dimension supplied for orientation.
pub open spec fn fitted(side: int, other: int, edge: int) -> int {
    if side <= edge && other <= edge {
        side
    } else if side >= other {
        edge
    } else {
        scaled_short(side, other, edge)
    }
}

/// Fits a JPEG tile inside the given edge. Each zero dimension denotes one pixel.
pub fn fit_within(width: u32, height: u32, max_edge: u32) -> (r: (u32, u32))
    ensures
        r.0 == fitted(positive(width), positive(height), positive(max_edge)),
        r.1 == fitted(positive(height), positive(width), positive(max_edge)),
{
    let w = width.max(1);
    let h = height.max(1);
    let edge = max_edge.max(1);
    if w <= edge && h <= edge {
        return (w, h);
    }
    let long = u64::from(w.max(h));
    let short = u64::from(w.min(h));
    let limit = u64::from(edge);
    proof {
        lemma_scaled_short(short as int, long as int, limit as int);
        if w == h {
            vstd::arithmetic::mul::lemma_mul_is_commutative(short as int, limit as int);
            lemma_half_up(numerator(short as int, limit as int), long as int, limit as int);
        }
    }
    let q = (short * limit + long / 2) / long;
    let scaled = u32::try_from(q.max(1).min(limit)).unwrap_or(edge);
    if w >= h { (edge, scaled) } else { (scaled, edge) }
}

pub proof fn lemma_fit_result(width: u32, height: u32, max_edge: u32, r: (u32, u32))
    requires fit_within.ensures((width, height, max_edge), r),
    ensures ({
        let w = positive(width);
        let h = positive(height);
        let edge = positive(max_edge);
        &&& 1 <= r.0 <= edge && 1 <= r.1 <= edge
        &&& w <= edge && h <= edge ==> r.0 == w && r.1 == h
        &&& w > edge && w >= h ==> r.0 == edge
        &&& h > edge && h >= w ==> r.1 == edge
        &&& w >= h ==> r.0 >= r.1
        &&& h >= w ==> r.1 >= r.0
    }),
{
    let w = positive(width);
    let h = positive(height);
    if w < h {
        lemma_scaled_short(w, h, positive(max_edge));
    }
    if h < w {
        lemma_scaled_short(h, w, positive(max_edge));
    }
}

/// For both orientations, only positive neighbours are candidate output dimensions.
pub proof fn lemma_nearest_result(width: u32, height: u32, max_edge: u32, r: (u32, u32))
    requires fit_within.ensures((width, height, max_edge), r),
        positive(width) > positive(max_edge) || positive(height) > positive(max_edge),
    ensures ({
        let long = vstd::math::max(positive(width), positive(height));
        let short = vstd::math::min(positive(width), positive(height));
        let out = vstd::math::min(r.0 as int, r.1 as int);
        let ideal = numerator(short, positive(max_edge));
        let e = error(out, long, ideal);
        &&& 2 * e <= long || (out == 1 && 2 * ideal < long)
        &&& e <= error(out + 1, long, ideal)
        &&& out > 1 ==> e <= error(out - 1, long, ideal)
        &&& -long < 2 * (out * long - ideal)
    }),
{
    let long = vstd::math::max(positive(width), positive(height));
    let short = vstd::math::min(positive(width), positive(height));
    let edge = positive(max_edge);
    let ideal = numerator(short, edge);
    let out = vstd::math::min(r.0 as int, r.1 as int);
    lemma_scaled_short(short, long, edge);
    vstd::arithmetic::mul::lemma_mul_inequality(0, short, edge);
    vstd::arithmetic::mul::lemma_mul_inequality(short, long, edge);
    vstd::arithmetic::mul::lemma_mul_is_commutative(long, edge);
    lemma_half_up(ideal, long, edge);
    assert(out == scaled_short(short, long, edge));
    vstd::arithmetic::mul::lemma_mul_is_distributive_add_other_way(long, out, 1);
    vstd::arithmetic::mul::lemma_mul_is_distributive_add_other_way(long, out, -1);
}

/// A fixed long edge and box preserve short-edge order, including normalization and clamping.
pub proof fn lemma_monotone_result(a: u32, b: u32, long: u32, edge: u32, x: (u32, u32), y: (u32, u32))
    requires a <= b <= long, fit_within.ensures((a, long, edge), x), fit_within.ensures((b, long, edge), y),
    ensures x.0 <= y.0,
{
    let l = positive(long);
    let m = positive(edge);
    vstd::arithmetic::mul::lemma_mul_inequality(positive(a), positive(b), m);
    vstd::arithmetic::div_mod::lemma_div_is_ordered(numerator(positive(a), m) + l / 2, numerator(positive(b), m) + l / 2, l);
    lemma_fit_result(a, long, edge, x);
}

pub proof fn lemma_public_domain(width: u32, height: u32, edge: u32)
    ensures fit_within.requires((width, height, edge)),
{}

/// Transposing the source swaps the output edges. This also transfers T-8 to portrait/landscape.
pub proof fn lemma_transpose_result(w: u32, h: u32, edge: u32, r: (u32, u32), s: (u32, u32))
    requires fit_within.ensures((w, h, edge), r), fit_within.ensures((h, w, edge), s),
    ensures r.0 == s.1, r.1 == s.0,
{}

pub proof fn example_tile_result(tie: (u32, u32), thin: (u32, u32), fits: (u32, u32))
    requires
        fit_within.ensures((4, 2, 3), tie),
        fit_within.ensures((1, 1000, 4), thin),
        fit_within.ensures((0, 2, 3), fits),
    ensures tie == (3u32, 2u32), thin == (1u32, 4u32), fits == (1u32, 2u32),
{}

} // verus!

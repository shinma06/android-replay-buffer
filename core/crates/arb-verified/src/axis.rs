//! Calibrated projection from an evdev absolute axis to a physical display pixel.
#[cfg(not(verus_keep_ghost))]
use vstd::prelude::verus;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

verus! {

pub open spec fn calibrated(min: i32, max: i32, pixels: i32, v: i32) -> bool {
    min < max && pixels > 0 && min <= v <= max
}

pub open spec fn pixel_axis(min: i32, max: i32, pixels: i32) -> bool {
    min == 0 && (max == pixels || max == pixels - 1)
}

pub open spec fn ideal(min: i32, pixels: i32, v: i32) -> int {
    (v - min) * (pixels - 1)
}

/// Invalid calibration or an out-of-range sample has no projected pixel.
pub fn project(min: i32, max: i32, pixels: i32, value: i32) -> (r: Option<i32>)
    ensures
        r.is_some() <==> calibrated(min, max, pixels, value),
        r matches Some(p) ==> (if pixel_axis(min, max, pixels) {
            p == vstd::math::min(value as int, pixels - 1)
        } else {
            p == (ideal(min, pixels, value) + (max - min) / 2) / (max - min)
        }),
{
    if min >= max || pixels < 1 || value < min || value > max {
        return None;
    }
    let last = pixels - 1;
    if min == 0 && (max == pixels || max == last) {
        return Some(value.min(last));
    }
    let span = i128::from(max) - i128::from(min);
    let offset = i128::from(value) - i128::from(min);
    proof {
        lemma_axis_ratio(min, max, pixels, value);
    }
    let p = (offset * i128::from(last) + span / 2) / span;
    i32::try_from(p).ok()
}

proof fn lemma_axis_ratio(min: i32, max: i32, pixels: i32, v: i32)
    requires calibrated(min, max, pixels, v),
    ensures ({
        let span = max - min;
        let n = ideal(min, pixels, v);
        let p = (n + span / 2) / span;
        &&& 0 <= n < 9_223_372_036_854_775_808int
        &&& 0 <= p <= pixels - 1
        &&& v == min ==> p == 0
        &&& v == max ==> p == pixels - 1
        &&& -(span / 2) <= p * span - n <= span / 2
        &&& -span < 2 * (p * span - n) <= span
    }),
{
    let span = max - min;
    let off = v - min;
    let last = pixels - 1;
    vstd::arithmetic::mul::lemma_mul_upper_bound(off, u32::MAX as int, last, i32::MAX as int);
    vstd::arithmetic::mul::lemma_mul_inequality(0, off, last);
    vstd::arithmetic::mul::lemma_mul_inequality(off, span, last);
    vstd::arithmetic::mul::lemma_mul_is_commutative(span, last);
    crate::tile::lemma_half_up(ideal(min, pixels, v), span, last);
}

/// States A-1..A-6 without the model predicates, so widening `pixel_axis` or changing `ideal`
/// together with the executable still breaks this theorem.
pub proof fn lemma_projection_result(min: i32, max: i32, pixels: i32, v: i32, r: Option<i32>)
    requires project.ensures((min, max, pixels, v), r),
    ensures
        r.is_some() <==> (min < max && pixels > 0 && min <= v <= max),
        r matches Some(p) ==> {
            let span = max - min;
            let delta = p * span - (v - min) * (pixels - 1);
            let driver = min == 0 && (max == pixels || max == pixels - 1);
            &&& 0 <= p < pixels
            &&& v == min ==> p == 0
            &&& v == max ==> p == pixels - 1
            &&& driver ==> p == vstd::math::min(v as int, pixels - 1)
            &&& !driver ==> -(span / 2) <= delta <= span / 2 && -span < 2 * delta <= span
        },
{
    if r.is_some() {
        lemma_axis_ratio(min, max, pixels, v);
    }
}

pub proof fn lemma_monotone_result(min: i32, max: i32, pixels: i32, a: i32, b: i32, x: i32, y: i32)
    requires a <= b, project.ensures((min, max, pixels, a), Some(x)),
        project.ensures((min, max, pixels, b), Some(y)),
    ensures x <= y,
{
    if !pixel_axis(min, max, pixels) {
        let span = max - min;
        vstd::arithmetic::mul::lemma_mul_inequality(a - min, b - min, pixels - 1);
        vstd::arithmetic::div_mod::lemma_div_is_ordered(ideal(min, pixels, a) + span / 2, ideal(min, pixels, b) + span / 2, span);
    }
}

/// The executable is total even for an invalid calibration supplied by a Rust caller.
pub proof fn lemma_public_domain(min: i32, max: i32, pixels: i32, v: i32)
    ensures project.requires((min, max, pixels, v)),
{}

/// Consumer observations for the inclusive upper bound, half ties and dimension-as-max drivers.
pub proof fn example_projection_result(
    invalid: Option<i32>,
    end: Option<i32>,
    tie: Option<i32>,
    quirk: Option<i32>,
)
    requires
        project.ensures((7, 7, 2, 7), invalid),
        project.ensures(((-1) as i32, 1, 2, 1), end),
        project.ensures(((-1) as i32, 1, 2, 0), tie),
        project.ensures((0, 3, 3, 2), quirk),
    ensures
        invalid == None::<i32>,
        end == Some(1i32),
        tie == Some(1i32),
        quirk == Some(2i32),
{}

/// A maximum one past the dimension is an ordinary axis: 1 of 0..=3 on 2 pixels rounds to pixel 0.
pub proof fn example_wide_axis_result(wide: Option<i32>)
    requires project.ensures((0, 3, 2, 1), wide),
    ensures wide == Some(0i32),
{}

} // verus!

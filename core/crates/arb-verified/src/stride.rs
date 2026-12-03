//! Even-stride index selection for decimating a touch trajectory (K7).
#[cfg(not(verus_keep_ghost))]
use vstd::prelude::verus;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

verus! {

/// Input index kept at output position `i` when the last input index is `last` and `cap`
/// points are kept: `floor(i * last / (cap - 1))` over unbounded integers.
pub open spec fn stride_at(i: int, last: int, cap: int) -> int {
    (i * last) / (cap - 1)
}

/// Decimation applies only when there are more samples than the cap and the cap can hold
/// both endpoints.
pub open spec fn decimates(len: usize, cap: usize) -> bool {
    len > cap && cap >= 2
}

/// The kept input indices in output order: an even stride when decimation applies, otherwise
/// every index.
pub open spec fn kept_indices(len: usize, cap: usize) -> Seq<usize> {
    if decimates(len, cap) {
        Seq::new(cap as nat, |i: int| stride_at(i, len - 1, cap as int) as usize)
    } else {
        Seq::new(len as nat, |i: int| i as usize)
    }
}

proof fn lemma_stride_fits(i: int, last: int, cap: int)
    requires
        2 <= cap <= last <= usize::MAX,
        0 <= i < cap,
    ensures
        0 <= i * last <= u128::MAX,
        0 <= stride_at(i, last, cap) <= last,
{
    let c = cap - 1;
    assert(usize::MAX <= u64::MAX);
    vstd::arithmetic::mul::lemma_mul_upper_bound(i, usize::MAX as int, last, usize::MAX as int);
    assert(0 <= i * last) by (nonlinear_arith)
        requires
            0 <= i,
            0 <= last,
    ;
    assert(usize::MAX * usize::MAX <= u128::MAX) by (nonlinear_arith)
        requires
            usize::MAX <= u64::MAX,
    ;
    vstd::arithmetic::mul::lemma_mul_inequality(i, c, last);
    vstd::arithmetic::div_mod::lemma_div_is_ordered(i * last, c * last, c);
    vstd::arithmetic::div_mod::lemma_div_multiples_vanish(last, c);
    vstd::arithmetic::div_mod::lemma_div_pos_is_pos(i * last, c);
}

/// One more output position moves at least one input index forward: `last >= cap - 1`.
proof fn lemma_stride_step(i: int, last: int, cap: int)
    requires
        2 <= cap <= last,
        0 <= i,
    ensures
        stride_at(i, last, cap) < stride_at(i + 1, last, cap),
{
    let c = cap - 1;
    assert((i + 1) * last == i * last + last) by (nonlinear_arith);
    vstd::arithmetic::div_mod::lemma_div_is_ordered(i * last + c, (i + 1) * last, c);
    vstd::arithmetic::div_mod::lemma_div_plus_one(i * last, c);
}

proof fn lemma_stride_increasing(i: int, j: int, last: int, cap: int)
    requires
        2 <= cap <= last,
        0 <= i < j,
    ensures
        stride_at(i, last, cap) < stride_at(j, last, cap),
    decreases j - i,
{
    lemma_stride_step(j - 1, last, cap);
    if i < j - 1 {
        lemma_stride_increasing(i, j - 1, last, cap);
    }
}

/// `floor(i * last / (cap - 1))` in `u128`, which holds every product of two `usize` values.
#[expect(clippy::as_conversions, reason = "usize widens losslessly to u128, and the quotient is proved to be at most `last`")]
fn stride_index(i: usize, last: usize, cap: usize) -> (idx: usize)
    requires
        2 <= cap <= last,
        i < cap,
    ensures
        idx == stride_at(i as int, last as int, cap as int),
        idx <= last,
{
    proof {
        lemma_stride_fits(i as int, last as int, cap as int);
    }
    ((i as u128 * last as u128) / ((cap - 1) as u128)) as usize
}

/// Input indices kept when `len` samples are decimated to at most `cap` points.
///
/// With `len > cap >= 2` the result has exactly `cap` strictly increasing indices
/// `floor(i * (len - 1) / (cap - 1))`, so the first is `0` and the last is `len - 1`.
/// Otherwise every index `0..len` is kept: nothing needs dropping, or the cap cannot hold
/// both endpoints.
#[must_use]
pub fn decimate_indices(len: usize, cap: usize) -> (out: Vec<usize>)
    ensures
        out@ == kept_indices(len, cap),
{
    let mut out = Vec::new();
    let mut i = 0usize;
    if len <= cap || cap <= 1 {
        while i < len
            invariant
                i <= len,
                out@ == Seq::new(i as nat, |j: int| j as usize),
            decreases len - i,
        {
            out.push(i);
            i += 1;
            assert(out@ =~= Seq::new(i as nat, |j: int| j as usize));
        }
        return out;
    }
    let last = len - 1;
    while i < cap
        invariant
            i <= cap,
            2 <= cap <= last,
            last == len - 1,
            out@ == Seq::new(i as nat, |j: int| stride_at(j, last as int, cap as int) as usize),
        decreases cap - i,
    {
        out.push(stride_index(i, last, cap));
        i += 1;
        assert(out@ =~= Seq::new(i as nat, |j: int| stride_at(j, last as int, cap as int) as usize));
    }
    out
}

/// K7 at the executable boundary, restated without the specification functions.
///
/// The length is exact, every index is in range, and the indices strictly increase. When
/// decimation applies, both endpoints are kept and every index is the floor of the even
/// stride. Otherwise the indices are exactly `0..len`.
pub proof fn lemma_decimate_result(len: usize, cap: usize, out: Vec<usize>)
    requires
        decimate_indices.ensures((len, cap), out),
    ensures
        out@.len() == (if len > cap && cap >= 2 { cap } else { len }),
        cap >= 2 ==> out@.len() == vstd::math::min(len as int, cap as int),
        forall|i: int| 0 <= i < out@.len() ==> #[trigger] out@[i] < len,
        forall|i: int, j: int| 0 <= i < j < out@.len() ==> #[trigger] out@[i] < #[trigger] out@[j],
        len > cap && cap >= 2 ==> {
            &&& out@[0] == 0
            &&& out@[cap - 1] == len - 1
            &&& forall|i: int| 0 <= i < cap ==> #[trigger] out@[i] as int == (i * (len - 1)) / (cap - 1)
        },
        !(len > cap && cap >= 2) ==> forall|i: int| 0 <= i < len ==> #[trigger] out@[i] == i,
{
    if decimates(len, cap) {
        let last = (len - 1) as int;
        assert forall|i: int| 0 <= i < cap implies #[trigger] out@[i] as int == stride_at(
            i,
            last,
            cap as int,
        ) && out@[i] < len by {
            lemma_stride_fits(i, last, cap as int);
        }
        assert forall|i: int, j: int| 0 <= i < j < out@.len() implies #[trigger] out@[i]
            < #[trigger] out@[j] by {
            lemma_stride_increasing(i, j, last, cap as int);
        }
        assert(0 * last == 0);
        vstd::arithmetic::div_mod::lemma_div_multiples_vanish(last, cap - 1);
    }
}

/// The public entry accepts every length and every cap, including `0` and `1`.
pub proof fn lemma_kernel_accepts_all_inputs(len: usize, cap: usize)
    ensures
        decimate_indices.requires((len, cap)),
{
}

/// K7 on concrete values: the production cap, an exact fit, and both pass-through shapes.
pub proof fn example_decimation()
    ensures
        kept_indices(5, 3) =~= seq![0usize, 2, 4],
        kept_indices(200, 24)[0] == 0,
        kept_indices(200, 24)[1] == 8,
        kept_indices(200, 24)[23] == 199,
        kept_indices(3, 3) =~= seq![0usize, 1, 2],
        kept_indices(2, 24) =~= seq![0usize, 1],
        kept_indices(3, 1) =~= seq![0usize, 1, 2],
        kept_indices(3, 0) =~= seq![0usize, 1, 2],
        kept_indices(0, 24) =~= Seq::<usize>::empty(),
{
    assert(stride_at(0, 4, 3) == 0 && stride_at(1, 4, 3) == 2 && stride_at(2, 4, 3) == 4);
    assert(stride_at(0, 199, 24) == 0 && stride_at(1, 199, 24) == 8 && stride_at(23, 199, 24) == 199);
}

} // verus!

#[cfg(test)]
mod tests {
    use super::decimate_indices;

    #[test]
    fn stride_keeps_both_endpoints_and_passes_small_inputs_through() {
        assert_eq!(decimate_indices(5, 3), vec![0, 2, 4], "even stride");
        assert_eq!(decimate_indices(3, 3), vec![0, 1, 2], "exact fit");
        assert_eq!(
            decimate_indices(3, 1),
            vec![0, 1, 2],
            "cap below two endpoints"
        );
        assert_eq!(decimate_indices(0, 24), Vec::<usize>::new(), "empty stroke");
        let kept = decimate_indices(200, 24);
        assert_eq!(
            (kept.len(), kept[0], kept[23]),
            (24, 0, 199),
            "production cap"
        );
    }
}

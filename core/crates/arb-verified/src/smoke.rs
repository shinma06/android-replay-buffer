//! Pipeline smoke module: one `spec fn`, two `exec fn`s and one unbounded `proof fn`.
//!
//! It carries no ARB domain logic. Its job is to prove that the whole PDD rail (standalone
//! Verus, `--no-cheating`, anti-cheat scan, mutation non-vacuity, plain `cargo test`) works.
#[cfg(not(verus_keep_ghost))]
use vstd::prelude::verus;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

verus! {

/// Mathematical triangular number `0 + 1 + ... + n` over unbounded naturals.
pub open spec fn triangular_spec(n: nat) -> nat
    decreases n,
{
    if n == 0 {
        0
    } else {
        n + triangular_spec((n - 1) as nat)
    }
}

/// Closed form of the triangular number, proved for every natural `n` (no bound).
pub proof fn lemma_triangular_closed_form(n: nat)
    ensures
        2 * triangular_spec(n) == n * (n + 1),
    decreases n,
{
    if n > 0 {
        let m = (n - 1) as nat;
        lemma_triangular_closed_form(m);
        assert(triangular_spec(n) == n + triangular_spec(m));
        assert(2 * triangular_spec(n) == n * (n + 1)) by (nonlinear_arith)
            requires
                n == m + 1,
                triangular_spec(n) == n + triangular_spec(m),
                2 * triangular_spec(m) == m * (m + 1),
        ;
    }
}

/// Midpoint of `lo..=hi` that cannot overflow for any `u64` pair.
pub fn midpoint(lo: u64, hi: u64) -> (mid: u64)
    requires
        lo <= hi,
    ensures
        lo <= mid <= hi,
        mid == lo + (hi - lo) / 2,
{
    lo + (hi - lo) / 2
}

/// Triangular number of a `u32`, summed with a loop; the sum never overflows `u64`.
pub fn triangular(n: u32) -> (sum: u64)
    ensures
        sum == triangular_spec(n as nat),
{
    let mut sum: u64 = 0;
    let mut i: u32 = 0;
    while i < n
        invariant
            i <= n,
            sum == triangular_spec(i as nat),
            sum <= 4294967296u64 * 4294967296u64 / 2,
        decreases n - i,
    {
        proof {
            lemma_triangular_closed_form((i + 1) as nat);
            assert(((i + 1) as nat) * ((i + 1) as nat + 1) <= 4294967296nat * 4294967296nat) by (nonlinear_arith)
                requires
                    i < n,
                    n <= 4294967295u32;
        }
        i += 1;
        sum += u64::from(i);
    }
    sum
}

} // verus!

#[cfg(test)]
mod tests {
    use super::{midpoint, triangular};

    #[test]
    fn midpoint_handles_full_range() {
        assert_eq!(
            midpoint(0, u64::MAX),
            u64::MAX / 2,
            "overflow-free midpoint of the full range"
        );
        assert_eq!(midpoint(7, 7), 7, "degenerate interval");
        assert_eq!(midpoint(10, 13), 11, "rounds toward lo");
    }

    #[test]
    fn triangular_matches_closed_form() {
        for n in [0u32, 1, 2, 10, 1000] {
            let wide = u64::from(n);
            assert_eq!(
                triangular(n),
                wide * (wide + 1) / 2,
                "closed form for n = {n}"
            );
        }
    }
}

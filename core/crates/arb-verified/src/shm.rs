//! Byte counts and offsets in the ARBSHM01 wire format.
#[cfg(not(verus_keep_ghost))]
use vstd::prelude::verus;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

verus! {

/// Storage geometry of one row of pixels.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub enum Format {
    /// Four bytes per pixel (RGBA or BGRA).
    Packed4,
    /// Three bytes per pixel.
    Packed3,
    /// Luma plus half-height interleaved chroma.
    Nv12,
}

pub open spec fn min_stride(format: Format, width: int) -> int {
    match format {
        Format::Packed4 => 4 * width,
        Format::Packed3 => 3 * width,
        Format::Nv12 => 2 * ((width + 1) / 2),
    }
}

pub open spec fn row_count(format: Format, height: int) -> int {
    match format {
        Format::Nv12 => height + (height + 1) / 2,
        _ => height,
    }
}

/// Required payload bytes for the complete image, including odd-size chroma padding.
#[expect(clippy::manual_div_ceil, reason = "the widened expression has a Verus integer specification")]
pub fn buffer_bytes(format: Format, width: u32, height: u32, stride: u32) -> (r: Option<u64>)
    ensures
        r.is_some() <==> width > 0 && height > 0 && stride >= min_stride(format, width as int)
            && stride * row_count(format, height as int) <= u64::MAX,
        r matches Some(n) ==> n == stride * row_count(format, height as int),
{
    let w = u64::from(width);
    let min_row = match format {
        Format::Packed4 => 4 * w,
        Format::Packed3 => 3 * w,
        Format::Nv12 => 2 * ((w + 1) / 2),
    };
    if width == 0 || height == 0 || u64::from(stride) < min_row {
        return None;
    }
    let h = u64::from(height);
    let rows = match format {
        Format::Nv12 => h + (h + 1) / 2,
        _ => h,
    };
    u64::from(stride).checked_mul(rows)
}

/// Least cache-line multiple that can hold the requested capacity.
pub fn aligned_stride(capacity: u64) -> (r: Option<u64>)
    ensures
        r.is_some() <==> 64 * ((capacity as int + 63) / 64) <= u64::MAX,
        r matches Some(n) ==> n == 64 * ((capacity as int + 63) / 64),
{
    let rem = capacity % 64;
    proof {
        let cap = capacity as int;
        let q = cap / 64;
        vstd::arithmetic::div_mod::lemma_fundamental_div_mod(cap, 64);
        if rem == 0 {
            vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(cap + 63, 64, q, 63);
        } else {
            vstd::arithmetic::div_mod::lemma_fundamental_div_mod_converse(cap + 63, 64, q + 1, rem - 1);
        }
    }
    if rem == 0 { Some(capacity) } else { capacity.checked_add(64 - rem) }
}

/// Aligned payload stride and total mapping length, including all four cache-line headers.
pub fn layout(capacity: u64) -> (r: Option<(u64, u64)>)
    ensures
        r.is_some() <==> capacity > 0 && 256 + 3 * (64 * ((capacity as int + 63) / 64)) <= u64::MAX,
        r matches Some((stride, total)) ==> stride == 64 * ((capacity as int + 63) / 64)
            && total == 256 + 3 * stride,
{
    if capacity == 0 { return None; }
    let stride = aligned_stride(capacity)?;
    let slots = stride.checked_mul(3)?;
    Some((stride, slots.checked_add(256)?))
}

/// Every occupied slot starts aligned, ends within the mapping and before the following slot.
pub proof fn lemma_layout_result(capacity: u64, r: Option<(u64, u64)>, slot: int)
    requires call_ensures(layout, (capacity,), r), 0 <= slot < 3,
    ensures
        r matches Some((stride, total)) ==> {
            let start = 256 + slot * stride;
            &&& start % 64 == 0
            &&& start + capacity <= 256 + (slot + 1) * stride <= total
        },
{
    if let Some((stride, total)) = r {
        assert(slot == 0 || slot == 1 || slot == 2);
    }
}

/// NV12 needs the last chroma row even at odd heights above the bounded Kani domain.
pub proof fn example_nv12_high_frame(r: Option<u64>)
    requires call_ensures(buffer_bytes, (Format::Nv12, 1u32, 2_147_483_647u32, 2u32), r),
    ensures r == Some(6_442_450_942u64),
{}
}

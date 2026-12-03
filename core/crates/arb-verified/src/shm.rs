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

/// Every public SHM layout entry point accepts all inputs without caller preconditions.
pub proof fn lemma_kernel_accepts_all_inputs(
    format: Format,
    width: u32,
    height: u32,
    stride: u32,
    capacity: u64,
)
    ensures
        buffer_bytes.requires((format, width, height, stride)),
        aligned_stride.requires((capacity,)),
        layout.requires((capacity,)),
{}

/// `aligned_stride` returns the least 64-byte multiple at or above `capacity` whenever it fits `u64`.
pub proof fn lemma_aligned_stride_result(capacity: u64, r: Option<u64>)
    requires call_ensures(aligned_stride, (capacity,), r),
    ensures
        r.is_some() <==> capacity <= u64::MAX - 63,
        r matches Some(n) ==> n >= capacity && n % 64 == 0 && n - capacity < 64,
{}

/// Every occupied slot starts aligned, ends within the mapping and before the following slot.
pub proof fn lemma_layout_result(capacity: u64, r: Option<(u64, u64)>, slot: int)
    requires call_ensures(layout, (capacity,), r), 0 <= slot < 3,
    ensures
        r.is_some() <==> capacity > 0 && 256 + 3 * (64 * ((capacity as int + 63) / 64)) <= u64::MAX,
        r matches Some((stride, total)) ==> {
            let start = 256 + slot * stride;
            &&& start % 64 == 0
            &&& stride - capacity < 64
            &&& start + capacity <= 256 + (slot + 1) * stride <= total
            &&& total == 256 + 3 * stride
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

/// Each format accepts its narrowest row and rejects one byte less. An odd NV12 width is
/// padded to an even row, packed formats have no extra row, and an empty frame has no buffer.
pub proof fn example_row_widths(
    bgra: Option<u64>, bgra_short: Option<u64>, rgb: Option<u64>, rgb_short: Option<u64>,
    nv12: Option<u64>, nv12_short: Option<u64>, no_width: Option<u64>, no_height: Option<u64>,
)
    requires
        call_ensures(buffer_bytes, (Format::Packed4, 3u32, 2u32, 12u32), bgra),
        call_ensures(buffer_bytes, (Format::Packed4, 3u32, 2u32, 11u32), bgra_short),
        call_ensures(buffer_bytes, (Format::Packed3, 3u32, 2u32, 9u32), rgb),
        call_ensures(buffer_bytes, (Format::Packed3, 3u32, 2u32, 8u32), rgb_short),
        call_ensures(buffer_bytes, (Format::Nv12, 3u32, 3u32, 4u32), nv12),
        call_ensures(buffer_bytes, (Format::Nv12, 3u32, 3u32, 3u32), nv12_short),
        call_ensures(buffer_bytes, (Format::Packed4, 0u32, 2u32, 12u32), no_width),
        call_ensures(buffer_bytes, (Format::Packed4, 3u32, 0u32, 12u32), no_height),
    ensures
        bgra == Some(24u64), bgra_short is None,
        rgb == Some(18u64), rgb_short is None,
        nv12 == Some(20u64), nv12_short is None,
        no_width is None, no_height is None,
{}

/// The largest packed frame still fits `u64`. NV12 at the same size does not.
pub proof fn example_u64_edge(packed: Option<u64>, planar: Option<u64>)
    requires
        call_ensures(buffer_bytes, (Format::Packed4, 1u32, 4_294_967_295u32, 4_294_967_295u32), packed),
        call_ensures(buffer_bytes, (Format::Nv12, 1u32, 4_294_967_295u32, 4_294_967_295u32), planar),
    ensures packed == Some(18_446_744_065_119_617_025u64), planar is None,
{}

/// A capacity is rounded up to the next cache line and no further, the mapping is exactly the
/// headers plus three slots, and both an empty slot and a mapping beyond `u64` are rejected.
pub proof fn example_layout_boundaries(
    zero: Option<(u64, u64)>, one: Option<(u64, u64)>, line: Option<(u64, u64)>,
    over: Option<(u64, u64)>, largest: Option<(u64, u64)>, too_large: Option<(u64, u64)>,
)
    requires
        call_ensures(layout, (0u64,), zero),
        call_ensures(layout, (1u64,), one),
        call_ensures(layout, (64u64,), line),
        call_ensures(layout, (65u64,), over),
        call_ensures(layout, (6_148_914_691_236_517_056u64,), largest),
        call_ensures(layout, (6_148_914_691_236_517_057u64,), too_large),
    ensures
        zero is None,
        one == Some((64u64, 448u64)),
        line == Some((64u64, 448u64)),
        over == Some((128u64, 640u64)),
        largest == Some((6_148_914_691_236_517_056u64, 18_446_744_073_709_551_424u64)),
        too_large is None,
{}
}

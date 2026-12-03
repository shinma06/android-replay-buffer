//! Pure-Rust single-file H.264 + AAC-LC `share.mp4` muxer.
//!
//! [`mux_share_mp4`] combines an ARB `video.mp4` (single-`stsd` `avc1`, in-band SPS/PPS on
//! IDR frames) and an optional `audio.m4a` (AAC-LC `mp4a`/`esds`) into ONE standalone,
//! universally playable ISO-BMFF file:
//!
//! - faststart layout (`ftyp` + `moov` + `mdat`), brands `isom`/`iso2`/`avc1`/`mp41`;
//! - video `trak` (`track_ID = 1`, `avc1`) and, when audio survives range selection, audio
//!   `trak` (`track_ID = 2`, `mp4a`/`esds`);
//! - **strictly zero `edts` / `elst` boxes**: both tracks start at media time `0`;
//! - samples are stream-copied (video keyframes keep their in-band SPS/PPS bit-for-bit) using
//!   reused scratch buffers without per-sample allocations (keyframes and non-4-byte-NAL samples
//!   are scanned without materialising output bytes during `stsz` sizing), and interleaved in ~1 s
//!   chunks so progressive players need no far seeks;
//! - published crash-safely **without replacing** an existing file and refusing to target an
//!   input file (symlink-safe), exactly like the other `arb-media` writers.
//!
//! # `audio_lead_in_offset_ns`
//!
//! The offset is the position of the *first sample of `audio.m4a`* on the video's timeline
//! (`0` = both start together). Because no `edts`/`elst` may be written, the muxer cannot shift a
//! track; it handles the offset honestly instead:
//!
//! - `offset < 0` (audio started earlier): leading AAC access units whose **end** falls at or
//!   before video time `0` are skipped, so the muxed audio starts at `>= 0` with no negative
//!   timestamps. The first retained access unit may straddle `0` by less than one packet; that
//!   sub-packet remainder is reported in [`AvMuxReport::audio_residual_offset_ns`].
//! - `offset > 0` (audio started later): the audio track still starts at media time `0` (no
//!   `elst` delay, no synthesized silence); the whole requested offset is reported in
//!   [`AvMuxReport::audio_residual_offset_ns`] so callers can surface the residual skew.
//!
//! Audio access units whose shifted start (`pts + offset`) is at or after the video's end
//! (`video_duration_ns`) are dropped uniformly for both negative and positive offsets, so the
//! selected packets are exactly those overlapping `[0, video_duration_ns)` on the shifted
//! timeline.

use std::io::Write;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::audio::{Mp4AudioTrack, build_mp4a_sample_entry};
use crate::error::MediaError;
use crate::mp4::{
    AvccConfig, ChunkOffsetMode, IndexedFrame, MAX_TRACK_SAMPLES, Mp4VideoTrack,
    avcc_with_4byte_lengths, box_wrap, build_avc1_entry, build_mdhd, build_mvhd_with_next_track_id,
    for_each_avcc_nal, full_box_wrap, normalize_avcc_nal_lengths_into, normalized_avcc_sample_len,
    prepend_param_sets_4byte_into, prepended_param_sets_4byte_len,
    require_supported_nal_length_size, sample_size_u32, ticks_to_ns_unsigned,
};
use crate::output::{Publish, ensure_output_is_not_input, write_verified};

/// Target interleave span (in each track's own timescale ticks per second) of one `mdat` chunk.
const CHUNK_SPAN_SECONDS: u64 = 1;

/// `track_ID` of the video `trak`.
const VIDEO_TRACK_ID: u32 = 1;

/// `track_ID` of the audio `trak`.
const AUDIO_TRACK_ID: u32 = 2;

/// Summary returned by [`mux_share_mp4`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvMuxReport {
    /// Video frame width in pixels (`avc1` / `tkhd`).
    pub width: u16,
    /// Video frame height in pixels (`avc1` / `tkhd`).
    pub height: u16,
    /// Number of H.264 samples muxed into the video track.
    pub video_frame_count: u64,
    /// Number of sync samples (`stss`) in the video track.
    pub video_keyframe_count: u64,
    /// Video track duration in nanoseconds.
    pub video_duration_ns: u64,
    /// `true` when an audio `trak` (`mp4a`/`esds`) was written.
    pub audio_included: bool,
    /// Number of AAC-LC access units muxed into the audio track (`0` when not included).
    pub audio_packet_count: u64,
    /// Leading access units skipped because they ended at or before video time `0`.
    pub audio_packets_skipped_leading: u64,
    /// Trailing access units dropped because they started at or after the video's end.
    pub audio_packets_dropped_trailing: u64,
    /// Audio track duration in nanoseconds (`0` when not included).
    pub audio_duration_ns: u64,
    /// Audio sample rate in Hz (`0` when not included).
    pub sample_rate_hz: u32,
    /// Audio channel count (`0` when not included).
    pub channels: u16,
    /// The caller-requested position of the first `audio.m4a` sample on the video timeline.
    pub requested_audio_lead_in_offset_ns: i64,
    /// Where the audio track starts on the shared movie timeline (`0` when included, because no
    /// `edts`/`elst` may shift it).
    pub audio_start_ns: i64,
    /// `ideal_start_of_first_muxed_audio_packet - audio_start_ns`: `> 0` means the audio plays
    /// that much **earlier** than ideal (audio began later than video and cannot be delayed
    /// without `elst`); `< 0` means up to one packet **later** than ideal (the first retained
    /// packet straddled video time `0`). `0` when exact or when audio is not included.
    pub audio_residual_offset_ns: i64,
    /// Number of `edts` boxes written (always `0`).
    pub edts_box_count: usize,
    /// Number of `elst` boxes written (always `0`).
    pub elst_box_count: usize,
    /// `true` when `moov` precedes `mdat` (always `true`).
    pub faststart: bool,
    /// Length of the published `share.mp4` in bytes.
    pub output_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TrackKind {
    Video,
    Audio,
}

/// Sample-table inputs shared by the video and audio `stbl` builders.
#[derive(Debug, Default)]
struct SampleTable {
    sizes: Vec<u32>,
    durations: Vec<u32>,
    /// 1-based sync sample numbers (video only).
    sync: Vec<u32>,
    /// Samples per chunk, in chunk order.
    chunk_counts: Vec<usize>,
    /// Chunk offsets relative to the `mdat` payload start, in chunk order.
    chunk_offsets: Vec<u64>,
}

impl SampleTable {
    fn total_ticks(&self) -> Result<u64, MediaError> {
        self.durations
            .iter()
            .try_fold(0u64, |acc, &d| acc.checked_add(u64::from(d)))
            .ok_or_else(|| MediaError::InvalidContainer("track duration overflow".to_owned()))
    }

    fn payload_bytes(&self) -> Result<u64, MediaError> {
        self.sizes
            .iter()
            .try_fold(0u64, |acc, &s| acc.checked_add(u64::from(s)))
            .ok_or_else(|| MediaError::InvalidContainer("mdat payload size overflow".to_owned()))
    }
}

struct VideoPlan {
    width: u16,
    height: u16,
    timescale: u32,
    avcc: Vec<u8>,
    table: SampleTable,
}

struct AudioPlan {
    timescale: u32,
    sample_rate_hz: u32,
    channels: u16,
    asc: Vec<u8>,
    max_bitrate: u32,
    avg_bitrate: u32,
    first_packet: usize,
    table: SampleTable,
}

/// One scheduled `mdat` chunk: `count` consecutive samples of `kind` starting at sample `first`.
#[derive(Debug, Clone, Copy)]
struct ChunkRef {
    kind: TrackKind,
    first: usize,
    count: usize,
}

/// Muxes `video_mp4` (and, when given, `audio_m4a`) into a single faststart zero-`elst`
/// `share.mp4` at `output_mp4`.
///
/// `audio_lead_in_offset_ns` is the position of the first `audio.m4a` sample on the video
/// timeline (see the [module docs](self) for the exact negative/positive handling). With
/// `audio_m4a == None`, or when no audio access unit remains inside the video's time range, a
/// clean video-only MP4 is written and [`AvMuxReport::audio_included`] is `false`.
///
/// # Errors
///
/// Returns [`MediaError::InvalidArgument`] if `output_mp4` is one of the input files (symlinks
/// included), or the video has no frames; [`MediaError::UnsupportedFeature`] for B-frame video
/// or unsupported `avcC` NAL length sizes; [`MediaError::InvalidContainer`] for malformed
/// inputs; and [`MediaError::Io`] (`AlreadyExists`) if `output_mp4` already exists or on any
/// filesystem failure. A failed mux leaves no output or temp file behind.
pub fn mux_share_mp4(
    video_mp4: impl AsRef<Path>,
    audio_m4a: Option<&Path>,
    audio_lead_in_offset_ns: i64,
    output_mp4: impl AsRef<Path>,
) -> Result<AvMuxReport, MediaError> {
    mux_share_mp4_for_span(
        video_mp4,
        audio_m4a,
        audio_lead_in_offset_ns,
        output_mp4,
        None,
    )
}

/// Mux and verify the staging file's playable sample duration against the original cut,
/// before publishing the file. An absent span uses the input video's sample duration.
///
/// # Errors
/// Returns the mux errors of [`mux_share_mp4`] or a duration integrity error.
pub fn mux_share_mp4_for_span(
    video_mp4: impl AsRef<Path>,
    audio_m4a: Option<&Path>,
    audio_lead_in_offset_ns: i64,
    output_mp4: impl AsRef<Path>,
    expected_ns: Option<u64>,
) -> Result<AvMuxReport, MediaError> {
    let video_path = video_mp4.as_ref();
    let out_path = output_mp4.as_ref();
    ensure_output_is_not_input(video_path, out_path)?;
    if let Some(audio_path) = audio_m4a {
        ensure_output_is_not_input(audio_path, out_path)?;
    }

    let video = Mp4VideoTrack::open(video_path)?;
    video.require_no_b_frames("share mux")?;
    let audio = audio_m4a.map(Mp4AudioTrack::open).transpose()?;

    let mut vplan = plan_video(&video)?;
    let video_ticks = vplan.table.total_ticks()?;
    let video_duration_ns = ticks_to_ns_unsigned(video_ticks, vplan.timescale);

    let selection = match &audio {
        Some(track) => select_audio(track, audio_lead_in_offset_ns, video_duration_ns),
        None => AudioSelection::default(),
    };
    let mut aplan = match (&audio, selection.count > 0) {
        (Some(track), true) => Some(plan_audio(track, &selection)?),
        _ => None,
    };

    let schedule = build_schedule(&mut vplan, aplan.as_mut())?;
    let (output_bytes, (actual_video_ns, actual_audio_ns)) = write_share_file(
        out_path,
        &video,
        &vplan,
        audio.as_ref().zip(aplan.as_ref()),
        &schedule,
        expected_ns.unwrap_or(video_duration_ns),
    )?;

    let video_keyframe_count = u64::try_from(vplan.table.sync.len()).unwrap_or(u64::MAX);
    let mut report = AvMuxReport {
        width: vplan.width,
        height: vplan.height,
        video_frame_count: u64::try_from(vplan.table.sizes.len()).unwrap_or(u64::MAX),
        video_keyframe_count,
        video_duration_ns: actual_video_ns,
        audio_included: false,
        audio_packet_count: 0,
        audio_packets_skipped_leading: selection.skipped_leading,
        audio_packets_dropped_trailing: selection.dropped_trailing,
        audio_duration_ns: 0,
        sample_rate_hz: 0,
        channels: 0,
        requested_audio_lead_in_offset_ns: audio_lead_in_offset_ns,
        audio_start_ns: 0,
        audio_residual_offset_ns: 0,
        edts_box_count: 0,
        elst_box_count: 0,
        faststart: true,
        output_bytes,
    };
    if let Some(plan) = &aplan {
        report.audio_included = true;
        report.audio_packet_count = u64::try_from(plan.table.sizes.len()).unwrap_or(u64::MAX);
        report.audio_duration_ns = actual_audio_ns.unwrap_or(0);
        report.sample_rate_hz = plan.sample_rate_hz;
        report.channels = plan.channels;
        report.audio_residual_offset_ns = selection.ideal_first_start_ns;
    }
    Ok(report)
}

// ---------------------------------------------------------------------------------------------
// Planning
// ---------------------------------------------------------------------------------------------

/// How [`render_video_sample`] rewrites a sample.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenderMode {
    /// First sample or keyframe: in-band SPS/PPS + 4-byte NAL lengths.
    WithParamSets,
    /// Other samples: 4-byte NAL lengths only.
    Plain,
}

impl RenderMode {
    fn for_sample(pos: usize, info: &IndexedFrame) -> Self {
        if pos == 0 || info.is_keyframe {
            Self::WithParamSets
        } else {
            Self::Plain
        }
    }
}

/// Whether the sample must be read and rewritten (otherwise it is copied verbatim).
fn video_sample_needs_render(cfg: &AvccConfig, mode: RenderMode) -> bool {
    mode == RenderMode::WithParamSets || cfg.nal_length_size != 4
}

fn has_inband_param_sets(sample: &[u8]) -> bool {
    let mut sps = false;
    let mut pps = false;
    let _ = for_each_avcc_nal(sample, 4, |nal| {
        match nal[0] & 0x1F {
            7 => sps = true,
            8 => pps = true,
            _ => {}
        }
        Ok(())
    });
    sps && pps
}

/// Computes the exact byte length [`render_video_sample`] will produce without materialising
/// rewritten bytes.
fn rendered_video_sample_len(
    cfg: &AvccConfig,
    raw: &[u8],
    mode: RenderMode,
) -> Result<usize, MediaError> {
    if mode == RenderMode::WithParamSets {
        if cfg.nal_length_size == 4 && has_inband_param_sets(raw) {
            Ok(raw.len())
        } else {
            prepended_param_sets_4byte_len(cfg, raw)
        }
    } else if cfg.nal_length_size == 4 {
        Ok(raw.len())
    } else {
        normalized_avcc_sample_len(raw, cfg.nal_length_size)
    }
}

/// Renders video sample `raw` into `out` (reusing its allocation): 4-byte NAL lengths and, for the
/// first sample and every keyframe, in-band SPS/PPS. Samples that already satisfy this are copied
/// bit-for-bit.
fn render_video_sample(
    cfg: &AvccConfig,
    raw: &[u8],
    mode: RenderMode,
    out: &mut Vec<u8>,
) -> Result<(), MediaError> {
    if mode == RenderMode::WithParamSets {
        if cfg.nal_length_size == 4 && has_inband_param_sets(raw) {
            out.clear();
            out.extend_from_slice(raw);
            Ok(())
        } else {
            prepend_param_sets_4byte_into(cfg, raw, out)
        }
    } else if cfg.nal_length_size == 4 {
        out.clear();
        out.extend_from_slice(raw);
        Ok(())
    } else {
        normalize_avcc_nal_lengths_into(raw, cfg.nal_length_size, out)
    }
}

fn plan_video(video: &Mp4VideoTrack) -> Result<VideoPlan, MediaError> {
    let cfg = video.avcc();
    require_supported_nal_length_size(cfg.nal_length_size)?;
    if video.frames().is_empty() {
        return Err(MediaError::InvalidArgument(
            "cannot mux a video track without frames".to_owned(),
        ));
    }
    if video.timescale() == 0 {
        return Err(MediaError::InvalidContainer(
            "video timescale must be non-zero".to_owned(),
        ));
    }

    let mut table = SampleTable::default();
    let mut raw = Vec::new();
    for (pos, info) in video.frames().iter().enumerate() {
        let mode = RenderMode::for_sample(pos, info);
        let size = if video_sample_needs_render(cfg, mode) {
            video.read_sample_into(info.frame_index, &mut raw)?;
            sample_size_u32(rendered_video_sample_len(cfg, &raw, mode)?)?
        } else {
            info.size
        };
        table.sizes.push(size);
        table.durations.push(info.duration_ticks);
        if info.is_keyframe {
            let number = u32::try_from(pos + 1).map_err(|_| {
                MediaError::InvalidContainer("sync sample index exceeds u32::MAX".to_owned())
            })?;
            table.sync.push(number);
        }
    }
    Ok(VideoPlan {
        width: video.width(),
        height: video.height(),
        timescale: video.timescale(),
        avcc: avcc_with_4byte_lengths(&cfg.raw_avcc),
        table,
    })
}

/// Result of applying the lead-in offset and the video time range to the audio packets.
#[derive(Debug, Default, Clone, Copy)]
struct AudioSelection {
    /// Index of the first retained packet.
    first: usize,
    /// Number of retained packets.
    count: usize,
    skipped_leading: u64,
    dropped_trailing: u64,
    /// Ideal start (on the video timeline) of the first retained packet, minus its placed start `0`.
    ideal_first_start_ns: i64,
}

fn select_audio(track: &Mp4AudioTrack, offset_ns: i64, video_duration_ns: u64) -> AudioSelection {
    let packets = track.packets();
    if video_duration_ns == 0 {
        return AudioSelection {
            dropped_trailing: u64::try_from(packets.len()).unwrap_or(u64::MAX),
            ..AudioSelection::default()
        };
    }
    let offset = i128::from(offset_ns);
    let video_end = i128::from(video_duration_ns);
    let mut first = 0usize;
    if offset < 0 {
        while let Some(p) = packets.get(first) {
            let end = i128::from(p.pts_ns) + i128::from(p.duration_ns) + offset;
            if end > 0 {
                break;
            }
            first += 1;
        }
    }
    let Some(first_packet) = packets.get(first) else {
        return AudioSelection {
            first,
            count: 0,
            skipped_leading: u64::try_from(packets.len()).unwrap_or(u64::MAX),
            ..AudioSelection::default()
        };
    };

    let mut count = 0usize;
    for p in &packets[first..] {
        let shifted_start = i128::from(p.pts_ns) + offset;
        if shifted_start >= video_end {
            break;
        }
        count += 1;
    }
    let dropped = packets.len() - first - count;
    let ideal_first_start_ns = if count > 0 {
        let ideal_first = i128::from(first_packet.pts_ns) + offset;
        i64::try_from(ideal_first).unwrap_or(if ideal_first < 0 { i64::MIN } else { i64::MAX })
    } else {
        0
    };
    AudioSelection {
        first,
        count,
        skipped_leading: u64::try_from(first).unwrap_or(u64::MAX),
        dropped_trailing: u64::try_from(dropped).unwrap_or(u64::MAX),
        ideal_first_start_ns,
    }
}

fn plan_audio(track: &Mp4AudioTrack, sel: &AudioSelection) -> Result<AudioPlan, MediaError> {
    if sel.count > MAX_TRACK_SAMPLES {
        return Err(MediaError::InvalidContainer(format!(
            "audio packet count {} exceeds the {MAX_TRACK_SAMPLES} sample limit",
            sel.count
        )));
    }
    let asc = track.audio_specific_config();
    let kept = &track.packets()[sel.first..sel.first + sel.count];
    let mut table = SampleTable::default();
    let mut total_bytes = 0u128;
    let mut total_ticks = 0u128;
    let mut max_bps = 0u128;
    let ts = u128::from(track.timescale());
    for p in kept {
        table.sizes.push(p.size);
        table.durations.push(p.duration_ticks);
        total_bytes += u128::from(p.size);
        total_ticks += u128::from(p.duration_ticks);
        if let Some(bps) = (u128::from(p.size) * 8 * ts).checked_div(u128::from(p.duration_ticks)) {
            max_bps = max_bps.max(bps);
        }
    }
    let avg_bps = (total_bytes * 8 * ts).checked_div(total_ticks).unwrap_or(0);
    let avg_bitrate = u32::try_from(avg_bps).unwrap_or(u32::MAX);
    let max_bitrate = u32::try_from(max_bps).unwrap_or(u32::MAX).max(avg_bitrate);
    Ok(AudioPlan {
        timescale: track.timescale(),
        sample_rate_hz: asc.sample_rate_hz,
        channels: asc.channel_count,
        asc: asc.raw_bytes.clone(),
        max_bitrate,
        avg_bitrate,
        first_packet: sel.first,
        table,
    })
}

/// Splits `durations` into ~1 s chunks, returning samples per chunk.
fn plan_chunk_counts(durations: &[u32], timescale: u32) -> Vec<usize> {
    let span = u64::from(timescale)
        .saturating_mul(CHUNK_SPAN_SECONDS)
        .max(1);
    let mut counts = Vec::new();
    let mut in_chunk = 0usize;
    let mut chunk_ticks = 0u64;
    for &d in durations {
        if in_chunk > 0 && chunk_ticks >= span {
            counts.push(in_chunk);
            in_chunk = 0;
            chunk_ticks = 0;
        }
        in_chunk += 1;
        chunk_ticks += u64::from(d);
    }
    if in_chunk > 0 {
        counts.push(in_chunk);
    }
    counts
}

/// Interleaves video and audio chunks by start time (video first on ties) and assigns each its
/// `mdat`-relative offset.
fn build_schedule(
    video: &mut VideoPlan,
    mut audio: Option<&mut AudioPlan>,
) -> Result<Vec<ChunkRef>, MediaError> {
    video.table.chunk_counts = plan_chunk_counts(&video.table.durations, video.timescale);
    if let Some(a) = audio.as_deref_mut() {
        a.table.chunk_counts = plan_chunk_counts(&a.table.durations, a.timescale);
    }

    // (start_ticks, timescale, chunk) per track, in start order.
    let starts = |table: &SampleTable| -> Vec<(u64, usize, usize)> {
        let mut out = Vec::with_capacity(table.chunk_counts.len());
        let mut first = 0usize;
        let mut ticks = 0u64;
        for &count in &table.chunk_counts {
            out.push((ticks, first, count));
            for d in &table.durations[first..first + count] {
                ticks += u64::from(*d);
            }
            first += count;
        }
        out
    };
    let v_chunks = starts(&video.table);
    let a_chunks = audio.as_deref().map_or_else(Vec::new, |a| starts(&a.table));
    let v_ts = u128::from(video.timescale);
    let a_ts = audio.as_deref().map_or(1u128, |a| u128::from(a.timescale));

    let mut schedule = Vec::with_capacity(v_chunks.len() + a_chunks.len());
    let (mut vi, mut ai) = (0usize, 0usize);
    while vi < v_chunks.len() || ai < a_chunks.len() {
        let take_video = match (v_chunks.get(vi), a_chunks.get(ai)) {
            (Some(v), Some(a)) => u128::from(v.0) * a_ts <= u128::from(a.0) * v_ts,
            (Some(_), None) => true,
            (None, _) => false,
        };
        if take_video {
            let (_, first, count) = v_chunks[vi];
            schedule.push(ChunkRef {
                kind: TrackKind::Video,
                first,
                count,
            });
            vi += 1;
        } else {
            let (_, first, count) = a_chunks[ai];
            schedule.push(ChunkRef {
                kind: TrackKind::Audio,
                first,
                count,
            });
            ai += 1;
        }
    }

    let mut offset = 0u64;
    for chunk in &schedule {
        let table = match (chunk.kind, audio.as_deref_mut()) {
            (TrackKind::Audio, Some(a)) => &mut a.table,
            _ => &mut video.table,
        };
        table.chunk_offsets.push(offset);
        for size in &table.sizes[chunk.first..chunk.first + chunk.count] {
            offset = offset
                .checked_add(u64::from(*size))
                .ok_or_else(|| MediaError::InvalidContainer("mdat offset overflow".to_owned()))?;
        }
    }
    Ok(schedule)
}

// ---------------------------------------------------------------------------------------------
// Box construction
// ---------------------------------------------------------------------------------------------

fn build_tkhd(
    track_id: u32,
    movie_duration: u64,
    kind: TrackKind,
    width: u16,
    height: u16,
) -> Result<Vec<u8>, MediaError> {
    let mut payload = Vec::with_capacity(96);
    let version = if let Ok(dur32) = u32::try_from(movie_duration) {
        payload.extend_from_slice(&0u32.to_be_bytes()); // creation_time
        payload.extend_from_slice(&0u32.to_be_bytes()); // modification_time
        payload.extend_from_slice(&track_id.to_be_bytes());
        payload.extend_from_slice(&0u32.to_be_bytes()); // reserved
        payload.extend_from_slice(&dur32.to_be_bytes());
        0u8
    } else {
        payload.extend_from_slice(&0u64.to_be_bytes());
        payload.extend_from_slice(&0u64.to_be_bytes());
        payload.extend_from_slice(&track_id.to_be_bytes());
        payload.extend_from_slice(&0u32.to_be_bytes());
        payload.extend_from_slice(&movie_duration.to_be_bytes());
        1u8
    };
    payload.extend_from_slice(&[0u8; 8]); // reserved[2]
    payload.extend_from_slice(&0u16.to_be_bytes()); // layer
    payload.extend_from_slice(&u16::from(kind == TrackKind::Audio).to_be_bytes()); // alternate_group
    payload.extend_from_slice(
        &(if kind == TrackKind::Audio {
            0x0100u16
        } else {
            0
        })
        .to_be_bytes(),
    ); // volume
    payload.extend_from_slice(&0u16.to_be_bytes()); // reserved
    for v in [0x0001_0000u32, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000] {
        payload.extend_from_slice(&v.to_be_bytes());
    }
    payload.extend_from_slice(&(u32::from(width) << 16).to_be_bytes());
    payload.extend_from_slice(&(u32::from(height) << 16).to_be_bytes());
    full_box_wrap(*b"tkhd", version, 3, &payload)
}

fn build_dinf() -> Result<Vec<u8>, MediaError> {
    let url_box = full_box_wrap(*b"url ", 0, 1, &[])?;
    let mut dref_p = Vec::with_capacity(4 + url_box.len());
    dref_p.extend_from_slice(&1u32.to_be_bytes());
    dref_p.extend_from_slice(&url_box);
    box_wrap(*b"dinf", &full_box_wrap(*b"dref", 0, 0, &dref_p)?)
}

fn build_hdlr(handler: [u8; 4], name: &[u8]) -> Result<Vec<u8>, MediaError> {
    let mut p = Vec::with_capacity(21 + name.len());
    p.extend_from_slice(&0u32.to_be_bytes());
    p.extend_from_slice(&handler);
    p.extend_from_slice(&[0u8; 12]);
    p.extend_from_slice(name);
    full_box_wrap(*b"hdlr", 0, 0, &p)
}

/// Builds `stbl` from an already built `stsd` box and the track's sample table.
fn build_stbl(
    sample_desc: &[u8],
    table: &SampleTable,
    kind: TrackKind,
    base_offset: u64,
    mode: ChunkOffsetMode,
) -> Result<Vec<u8>, MediaError> {
    let sample_count = u32::try_from(table.sizes.len())
        .map_err(|_| MediaError::InvalidContainer("sample count exceeds u32::MAX".to_owned()))?;

    // stts (run-length encoded).
    let mut runs: Vec<(u32, u32)> = Vec::new();
    for &d in &table.durations {
        if let Some(last) = runs.last_mut()
            && last.1 == d
        {
            last.0 += 1;
            continue;
        }
        runs.push((1, d));
    }
    let mut time_p = Vec::with_capacity(4 + runs.len() * 8);
    time_p.extend_from_slice(&u32::try_from(runs.len()).unwrap_or(u32::MAX).to_be_bytes());
    for (count, delta) in runs {
        time_p.extend_from_slice(&count.to_be_bytes());
        time_p.extend_from_slice(&delta.to_be_bytes());
    }
    let time_box = full_box_wrap(*b"stts", 0, 0, &time_p)?;

    // stsc (run-length encoded over chunks).
    let mut stsc_runs: Vec<(u32, u32)> = Vec::new(); // (first_chunk, samples_per_chunk)
    for (idx, &count) in table.chunk_counts.iter().enumerate() {
        let count = u32::try_from(count)
            .map_err(|_| MediaError::InvalidContainer("chunk sample count overflow".to_owned()))?;
        if stsc_runs.last().is_some_and(|last| last.1 == count) {
            continue;
        }
        let first_chunk = u32::try_from(idx + 1)
            .map_err(|_| MediaError::InvalidContainer("chunk index overflow".to_owned()))?;
        stsc_runs.push((first_chunk, count));
    }
    let mut chunk_map_p = Vec::with_capacity(4 + stsc_runs.len() * 12);
    chunk_map_p.extend_from_slice(
        &u32::try_from(stsc_runs.len())
            .unwrap_or(u32::MAX)
            .to_be_bytes(),
    );
    for (first_chunk, count) in stsc_runs {
        chunk_map_p.extend_from_slice(&first_chunk.to_be_bytes());
        chunk_map_p.extend_from_slice(&count.to_be_bytes());
        chunk_map_p.extend_from_slice(&1u32.to_be_bytes()); // sample_description_index
    }
    let chunk_map = full_box_wrap(*b"stsc", 0, 0, &chunk_map_p)?;

    // stsz (variable sizes).
    let mut size_p = Vec::with_capacity(8 + table.sizes.len() * 4);
    size_p.extend_from_slice(&0u32.to_be_bytes());
    size_p.extend_from_slice(&sample_count.to_be_bytes());
    for size in &table.sizes {
        size_p.extend_from_slice(&size.to_be_bytes());
    }
    let size_box = full_box_wrap(*b"stsz", 0, 0, &size_p)?;

    // stco / co64 (one entry per chunk).
    let chunk_total = u32::try_from(table.chunk_offsets.len())
        .map_err(|_| MediaError::InvalidContainer("chunk count exceeds u32::MAX".to_owned()))?;
    let mut off_p = Vec::with_capacity(4 + table.chunk_offsets.len() * 8);
    off_p.extend_from_slice(&chunk_total.to_be_bytes());
    for rel in &table.chunk_offsets {
        encode_chunk_offset(base_offset, *rel, mode, &mut off_p)?;
    }
    let offsets = match mode {
        ChunkOffsetMode::Co64 => full_box_wrap(*b"co64", 0, 0, &off_p)?,
        ChunkOffsetMode::Stco32 => full_box_wrap(*b"stco", 0, 0, &off_p)?,
    };

    let mut stbl_p = Vec::new();
    stbl_p.extend_from_slice(sample_desc);
    stbl_p.extend_from_slice(&time_box);
    if kind == TrackKind::Video {
        let mut sync_p = Vec::with_capacity(4 + table.sync.len() * 4);
        sync_p.extend_from_slice(
            &u32::try_from(table.sync.len())
                .unwrap_or(u32::MAX)
                .to_be_bytes(),
        );
        for n in &table.sync {
            sync_p.extend_from_slice(&n.to_be_bytes());
        }
        stbl_p.extend_from_slice(&full_box_wrap(*b"stss", 0, 0, &sync_p)?);
    }
    stbl_p.extend_from_slice(&chunk_map);
    stbl_p.extend_from_slice(&size_box);
    stbl_p.extend_from_slice(&offsets);
    box_wrap(*b"stbl", &stbl_p)
}

fn build_stsd(entry: &[u8]) -> Result<Vec<u8>, MediaError> {
    let mut p = Vec::with_capacity(4 + entry.len());
    p.extend_from_slice(&1u32.to_be_bytes());
    p.extend_from_slice(entry);
    full_box_wrap(*b"stsd", 0, 0, &p)
}

fn build_trak(
    tkhd: &[u8],
    mdhd: &[u8],
    hdlr: &[u8],
    media_header: &[u8],
    stbl: &[u8],
) -> Result<Vec<u8>, MediaError> {
    let mut minf_p = Vec::new();
    minf_p.extend_from_slice(media_header);
    minf_p.extend_from_slice(&build_dinf()?);
    minf_p.extend_from_slice(stbl);
    let minf = box_wrap(*b"minf", &minf_p)?;

    let mut mdia_p = Vec::new();
    mdia_p.extend_from_slice(mdhd);
    mdia_p.extend_from_slice(hdlr);
    mdia_p.extend_from_slice(&minf);
    let mdia = box_wrap(*b"mdia", &mdia_p)?;

    // Strictly ZERO `edts` / `elst` boxes inside `trak`.
    let mut trak_p = Vec::new();
    trak_p.extend_from_slice(tkhd);
    trak_p.extend_from_slice(&mdia);
    box_wrap(*b"trak", &trak_p)
}

fn build_share_moov(
    video: &VideoPlan,
    audio: Option<&AudioPlan>,
    base_offset: u64,
    mode: ChunkOffsetMode,
) -> Result<Vec<u8>, MediaError> {
    let movie_timescale = video.timescale;
    let video_ticks = video.table.total_ticks()?;
    let audio_movie_ticks = match audio {
        Some(a) => {
            let ticks = u128::from(a.table.total_ticks()?);
            let ts = u128::from(a.timescale);
            let scaled = (ticks * u128::from(movie_timescale)).div_ceil(ts);
            let duration = u64::try_from(scaled)
                .map_err(|_| MediaError::InvalidContainer("audio duration overflow".to_owned()))?;
            // An exact trim can retain a fractional final PCM sample. Its track
            // presentation in the movie ends at video OUT even on a finer video clock.
            if a.table.durations.first() == Some(&0) {
                duration.min(video_ticks)
            } else {
                duration
            }
        }
        None => 0,
    };
    let movie_duration = video_ticks.max(audio_movie_ticks);
    let next_track_id = if audio.is_some() {
        AUDIO_TRACK_ID + 1
    } else {
        VIDEO_TRACK_ID + 1
    };

    let mut moov_p = build_mvhd_with_next_track_id(movie_timescale, movie_duration, next_track_id)?;

    // Video trak.
    let avc1 = build_avc1_entry(video.width, video.height, &video.avcc)?;
    let v_stbl = build_stbl(
        &build_stsd(&avc1)?,
        &video.table,
        TrackKind::Video,
        base_offset,
        mode,
    )?;
    let v_trak = build_trak(
        &build_tkhd(
            VIDEO_TRACK_ID,
            video_ticks,
            TrackKind::Video,
            video.width,
            video.height,
        )?,
        &build_mdhd(video.timescale, video_ticks)?,
        &build_hdlr(*b"vide", b"VideoHandler\0")?,
        &full_box_wrap(*b"vmhd", 0, 1, &[0u8; 8])?,
        &v_stbl,
    )?;
    moov_p.extend_from_slice(&v_trak);

    // Audio trak.
    if let Some(a) = audio {
        let mp4a = build_mp4a_sample_entry(
            a.sample_rate_hz,
            a.channels,
            &a.asc,
            a.max_bitrate,
            a.avg_bitrate,
        )?;
        let a_ticks = a.table.total_ticks()?;
        let a_stbl = build_stbl(
            &build_stsd(&mp4a)?,
            &a.table,
            TrackKind::Audio,
            base_offset,
            mode,
        )?;
        let a_trak = build_trak(
            &build_tkhd(AUDIO_TRACK_ID, audio_movie_ticks, TrackKind::Audio, 0, 0)?,
            &build_mdhd(a.timescale, a_ticks)?,
            &build_hdlr(*b"soun", b"SoundHandler\0")?,
            &full_box_wrap(*b"smhd", 0, 0, &[0u8; 4])?,
            &a_stbl,
        )?;
        moov_p.extend_from_slice(&a_trak);
        if a.table.durations.first() == Some(&0) {
            moov_p.extend_from_slice(&crate::audio::aac_gapless_metadata(a_ticks)?);
        }
    }
    box_wrap(*b"moov", &moov_p)
}

// ---------------------------------------------------------------------------------------------
// Writing
// ---------------------------------------------------------------------------------------------

/// Appends one absolute chunk offset (`base_offset + rel`) to an `stco`/`co64` payload.
fn encode_chunk_offset(
    base_offset: u64,
    rel: u64,
    mode: ChunkOffsetMode,
    out: &mut Vec<u8>,
) -> Result<(), MediaError> {
    let absolute = base_offset
        .checked_add(rel)
        .ok_or_else(|| MediaError::InvalidContainer("chunk offset overflow".to_owned()))?;
    match mode {
        ChunkOffsetMode::Co64 => out.extend_from_slice(&absolute.to_be_bytes()),
        ChunkOffsetMode::Stco32 => {
            let off32 = u32::try_from(absolute).map_err(|_| {
                MediaError::InvalidContainer("stco offset exceeds u32::MAX".to_owned())
            })?;
            out.extend_from_slice(&off32.to_be_bytes());
        }
    }
    Ok(())
}

/// Whether the file end (`ftyp + mdat header + payload + moov_len`) or any relative chunk
/// offset can exceed `u32::MAX`, forcing 64-bit `co64` chunk offsets.
fn needs_co64(max_rel_offset: u64, end_without_moov: Option<u64>, moov_len: u64) -> bool {
    max_rel_offset > u64::from(u32::MAX)
        || end_without_moov
            .and_then(|end| end.checked_add(moov_len))
            .is_none_or(|end| end > u64::from(u32::MAX))
}

/// Chooses `stco` vs `co64` and builds the final faststart `moov` box with absolute chunk offsets.
///
/// Decides `Co64` up front whenever `total_payload` or any chunk's relative offset already exceeds
/// `u32::MAX` so multi-chunk >4 GiB layouts never fail inside a 32-bit `stco` probe.
fn layout_share_moov(
    ftyp_len: u64,
    mdat_header_len: u64,
    total_payload: u64,
    vplan: &VideoPlan,
    aplan: Option<&AudioPlan>,
) -> Result<(Vec<u8>, ChunkOffsetMode, u64), MediaError> {
    let max_rel_offset = vplan
        .table
        .chunk_offsets
        .iter()
        .chain(aplan.iter().flat_map(|a| a.table.chunk_offsets.iter()))
        .copied()
        .max()
        .unwrap_or(0);
    let min_end_without_moov = ftyp_len
        .checked_add(mdat_header_len)
        .and_then(|n| n.checked_add(total_payload));
    let needs_co64_upfront = needs_co64(max_rel_offset, min_end_without_moov, 0);

    // `moov` length depends only on the offset width, not on the offset values.
    let (mode, sized) = if needs_co64_upfront {
        (
            ChunkOffsetMode::Co64,
            build_share_moov(vplan, aplan, 0, ChunkOffsetMode::Co64)?,
        )
    } else {
        let probe = build_share_moov(vplan, aplan, 0, ChunkOffsetMode::Stco32)?;
        let probe_len = u64::try_from(probe.len())
            .map_err(|_| MediaError::InvalidContainer("moov length exceeds u64::MAX".to_owned()))?;
        if needs_co64(max_rel_offset, min_end_without_moov, probe_len) {
            (
                ChunkOffsetMode::Co64,
                build_share_moov(vplan, aplan, 0, ChunkOffsetMode::Co64)?,
            )
        } else {
            (ChunkOffsetMode::Stco32, probe)
        }
    };

    let moov_len = u64::try_from(sized.len())
        .map_err(|_| MediaError::InvalidContainer("moov length exceeds u64::MAX".to_owned()))?;
    let payload_offset = ftyp_len
        .checked_add(moov_len)
        .and_then(|n| n.checked_add(mdat_header_len))
        .ok_or_else(|| MediaError::InvalidContainer("mdat payload offset overflow".to_owned()))?;
    let moov = build_share_moov(vplan, aplan, payload_offset, mode)?;
    if moov.len() != sized.len() {
        return Err(MediaError::InvalidContainer(format!(
            "moov size changed from {} to {} after offset patching",
            sized.len(),
            moov.len()
        )));
    }
    Ok((moov, mode, payload_offset))
}

/// Measures the indexed stts deltas and rejects values commonly clipped by players.
///
/// # Errors
/// Returns an integrity error if any delta is unplayable or the track misses the cut.
pub fn verified_video_duration(
    track: &Mp4VideoTrack,
    requested_ns: u64,
) -> Result<u64, MediaError> {
    let mut ticks = 0_u64;
    for frame in track.frames() {
        if frame.duration_ticks == 0 || i32::try_from(frame.duration_ticks).is_err() {
            return Err(MediaError::VideoDurationIntegrity(format!(
                "unplayable stts sample delta {}",
                frame.duration_ticks
            )));
        }
        ticks = ticks
            .checked_add(u64::from(frame.duration_ticks))
            .ok_or_else(|| MediaError::VideoDurationIntegrity("video duration overflow".into()))?;
    }
    let actual = ticks_to_ns_unsigned(ticks, track.timescale());
    if actual.abs_diff(requested_ns) > 250_000_000 {
        return Err(MediaError::VideoDurationIntegrity(format!(
            "requested {requested_ns} ns, measured {actual} ns"
        )));
    }
    Ok(actual)
}

fn write_share_file(
    path: &Path,
    video: &Mp4VideoTrack,
    vplan: &VideoPlan,
    audio: Option<(&Mp4AudioTrack, &AudioPlan)>,
    schedule: &[ChunkRef],
    expected_ns: u64,
) -> Result<(u64, (u64, Option<u64>)), MediaError> {
    let aplan = audio.map(|(_, plan)| plan);
    // Core Audio honors the iTunes gapless metadata for an MPEG-4 video brand.
    let brand = if aplan.is_some_and(|a| a.table.durations.first() == Some(&0)) {
        b"M4V "
    } else {
        b"isom"
    };
    let mut ftyp_payload = Vec::with_capacity(24);
    ftyp_payload.extend_from_slice(brand);
    ftyp_payload.extend_from_slice(&0x0000_0200u32.to_be_bytes());
    ftyp_payload.extend_from_slice(b"isomiso2avc1mp41");
    let ftyp = box_wrap(*b"ftyp", &ftyp_payload)?;

    let total_payload = vplan
        .table
        .payload_bytes()?
        .checked_add(aplan.map_or(Ok(0), |a| a.table.payload_bytes())?)
        .ok_or_else(|| MediaError::InvalidContainer("mdat payload size overflow".to_owned()))?;
    let use_large_mdat = total_payload
        .checked_add(8)
        .is_none_or(|n| n > u64::from(u32::MAX));
    let mdat_header_len = if use_large_mdat { 16u64 } else { 8u64 };

    let ftyp_len = u64::try_from(ftyp.len())
        .map_err(|_| MediaError::InvalidContainer("ftyp length exceeds u64::MAX".to_owned()))?;
    let (moov, _, _) = layout_share_moov(ftyp_len, mdat_header_len, total_payload, vplan, aplan)?;

    let cfg = video.avcc();
    write_verified(
        path,
        Publish::NoReplace,
        |writer| {
            writer.write_all(&ftyp)?;
            writer.write_all(&moov)?;
            if use_large_mdat {
                let mdat_total = total_payload.checked_add(16).ok_or_else(|| {
                    MediaError::InvalidContainer("mdat 64-bit size overflow".to_owned())
                })?;
                writer.write_all(&1u32.to_be_bytes())?;
                writer.write_all(b"mdat")?;
                writer.write_all(&mdat_total.to_be_bytes())?;
            } else {
                let mdat_total = total_payload
                    .checked_add(8)
                    .and_then(|n| u32::try_from(n).ok())
                    .ok_or_else(|| {
                        MediaError::InvalidContainer("mdat 32-bit size overflow".to_owned())
                    })?;
                writer.write_all(&mdat_total.to_be_bytes())?;
                writer.write_all(b"mdat")?;
            }

            let mut raw = Vec::new();
            let mut rendered = Vec::new();
            let mut written = 0u64;
            for chunk in schedule {
                for sample in chunk.first..chunk.first + chunk.count {
                    if let (TrackKind::Audio, Some((track, plan))) = (chunk.kind, audio) {
                        let index = u64::try_from(plan.first_packet + sample).unwrap_or(u64::MAX);
                        track.read_packet_into(index, &mut raw)?;
                        write_checked(writer, &raw, plan.table.sizes[sample], "audio", sample)?;
                        written += u64::from(plan.table.sizes[sample]);
                    } else {
                        let info = video.frames()[sample];
                        video.read_sample_into(info.frame_index, &mut raw)?;
                        let mode = RenderMode::for_sample(sample, &info);
                        let out: &[u8] = if video_sample_needs_render(cfg, mode) {
                            render_video_sample(cfg, &raw, mode, &mut rendered)?;
                            &rendered
                        } else {
                            &raw
                        };
                        write_checked(writer, out, vplan.table.sizes[sample], "video", sample)?;
                        written += u64::from(vplan.table.sizes[sample]);
                    }
                }
            }
            if written != total_payload {
                return Err(MediaError::InvalidContainer(format!(
                    "mdat payload wrote {written} bytes but {total_payload} were indexed"
                )));
            }
            writer.flush()?;
            Ok(())
        },
        |tmp| {
            let atoms = crate::mp4::inspect_mp4_atoms(tmp)?;
            let verified = Mp4VideoTrack::open(tmp)?;
            if !atoms.faststart
                || atoms.edts_count != 0
                || atoms.elst_count != 0
                || verified.frames().len() != vplan.table.sizes.len()
            {
                return Err(MediaError::InvalidContainer(
                    "share.mp4 verification failed".into(),
                ));
            }
            let video_ns = verified_video_duration(&verified, expected_ns)?;
            let audio_ns = aplan
                .map(|_| Mp4AudioTrack::open(tmp).map(|t| t.sample_duration_ns()))
                .transpose()?;
            Ok((video_ns, audio_ns))
        },
    )
}

fn write_checked(
    writer: &mut impl Write,
    data: &[u8],
    expected: u32,
    what: &str,
    sample: usize,
) -> Result<(), MediaError> {
    if u64::try_from(data.len()).ok() != Some(u64::from(expected)) {
        return Err(MediaError::InvalidContainer(format!(
            "{what} sample {sample} produced {} bytes but {expected} were indexed",
            data.len()
        )));
    }
    writer.write_all(data)?;
    Ok(())
}

/// Layer-1 PDD (K9c): pure chunk-offset layout arithmetic for the share muxer.
#[cfg(kani)]
mod kani_proofs {
    use super::{ChunkOffsetMode, encode_chunk_offset, needs_co64};

    #[kani::proof]
    fn k9_encode_chunk_offset_never_truncates() {
        let (base, rel): (u64, u64) = (kani::any(), kani::any());
        let mode = if kani::any() {
            ChunkOffsetMode::Co64
        } else {
            ChunkOffsetMode::Stco32
        };
        let mut out = Vec::new();
        let r = encode_chunk_offset(base, rel, mode, &mut out);
        let exact = u128::from(base) + u128::from(rel);
        match mode {
            ChunkOffsetMode::Co64 => {
                assert_eq!(
                    r.is_ok(),
                    exact <= u128::from(u64::MAX),
                    "co64 overflow ⇒ Err"
                );
                if r.is_ok() {
                    let v = u64::from_be_bytes([
                        out[0], out[1], out[2], out[3], out[4], out[5], out[6], out[7],
                    ]);
                    assert_eq!(u128::from(v), exact);
                }
            }
            ChunkOffsetMode::Stco32 => {
                assert_eq!(
                    r.is_ok(),
                    exact <= u128::from(u32::MAX),
                    "stco > u32::MAX ⇒ Err"
                );
                if r.is_ok() {
                    let v = u32::from_be_bytes([out[0], out[1], out[2], out[3]]);
                    assert_eq!(u128::from(v), exact);
                }
            }
        }
        if r.is_err() {
            assert!(out.is_empty(), "failed encode writes nothing");
        }
    }

    #[kani::proof]
    fn k9_stco_chosen_only_when_every_offset_fits() {
        let (ftyp, mdat_hdr, total, moov): (u64, u64, u64, u64) =
            (kani::any(), kani::any(), kani::any(), kani::any());
        // Up to two video chunks and one audio chunk, all inside the payload.
        let offs: [u64; 3] = [kani::any(), kani::any(), kani::any()];
        kani::assume(offs.iter().all(|&o| o <= total));
        let max_rel = offs[0].max(offs[1]).max(offs[2]);
        let end = ftyp
            .checked_add(mdat_hdr)
            .and_then(|n| n.checked_add(total));
        if !needs_co64(max_rel, end, moov) {
            let base = ftyp + moov + mdat_hdr;
            for o in offs {
                let mut out = Vec::new();
                assert!(
                    encode_chunk_offset(base, o, ChunkOffsetMode::Stco32, &mut out).is_ok(),
                    "stco layout never needs an offset above u32::MAX"
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::build_aac_lc_audio_specific_config;
    use crate::mp4::{build_avcc_payload, find_box, iter_boxes, parse_chunk_offsets};

    fn sample_video_plan(chunk_offsets: Vec<u64>) -> VideoPlan {
        let count = chunk_offsets.len();
        let avcc = build_avcc_payload(&[0x67, 0x42, 0x00, 0x1E], &[0x68, 0xCE]).expect("avcc");
        VideoPlan {
            width: 128,
            height: 96,
            timescale: 90_000,
            avcc,
            table: SampleTable {
                sizes: vec![100; count],
                durations: vec![3_000; count],
                sync: vec![1],
                chunk_counts: vec![1; count],
                chunk_offsets,
            },
        }
    }

    fn sample_audio_plan(chunk_offsets: Vec<u64>) -> AudioPlan {
        let count = chunk_offsets.len();
        let asc = build_aac_lc_audio_specific_config(48_000, 2)
            .expect("asc")
            .to_vec();
        AudioPlan {
            timescale: 48_000,
            sample_rate_hz: 48_000,
            channels: 2,
            asc,
            max_bitrate: 128_000,
            avg_bitrate: 128_000,
            first_packet: 0,
            table: SampleTable {
                sizes: vec![64; count],
                durations: vec![1024; count],
                sync: Vec::new(),
                chunk_counts: vec![1; count],
                chunk_offsets,
            },
        }
    }

    /// Extracts `(has_stco, has_co64, parsed_offsets)` for each `trak` inside a built `moov` box.
    fn inspect_moov_chunk_tables(moov_box: &[u8]) -> Vec<(bool, bool, Vec<u64>)> {
        let moov_body = &moov_box[8..];
        let mut out = Vec::new();
        for (cc, trak) in iter_boxes(moov_body).expect("moov children") {
            if &cc != b"trak" {
                continue;
            }
            let mdia = find_box(trak, *b"mdia").expect("mdia").expect("mdia");
            let minf = find_box(mdia, *b"minf").expect("minf").expect("minf");
            let stbl = find_box(minf, *b"stbl").expect("stbl").expect("stbl");
            let has_stco = find_box(stbl, *b"stco").expect("stco").is_some();
            let has_co64 = find_box(stbl, *b"co64").expect("co64").is_some();
            let offsets = parse_chunk_offsets(stbl).expect("parse chunk offsets");
            out.push((has_stco, has_co64, offsets));
        }
        out
    }

    proptest::proptest! {
        #![proptest_config(proptest::test_runner::Config {
            cases: 32, failure_persistence: None,
            rng_seed: proptest::test_runner::RngSeed::Fixed(4), ..Default::default()
        })]
        #[test]
        fn historical_large_chunk_offsets_match_wide_oracle(ftyp in 16..128u64, long_header in proptest::bool::ANY, padding in 1..128u64, edge in proptest::sample::select(vec![-128i64,-16,-8,-1,0,1,8,16,128])) {
            let header = if long_header { 16 } else { 8 };
            // Measure the narrow table overhead using the same number of chunks and tracks.
            let (small, _, _) = layout_share_moov(
                ftyp,
                header,
                512,
                &sample_video_plan(vec![0, 64]),
                Some(&sample_audio_plan(vec![128, 256])),
            )
            .unwrap();
            let overhead = ftyp + header + u64::try_from(small.len()).unwrap();
            let payload = (1u64 << 32).checked_add_signed(edge).unwrap() - overhead;
            let video = [0, payload - padding];
            let audio = [100, payload - 1];
            let (moov, mode, _) = layout_share_moov(
                ftyp,
                header,
                payload,
                &sample_video_plan(video.to_vec()),
                Some(&sample_audio_plan(audio.to_vec())),
            )
            .unwrap();
            let wide = u128::from(payload) + u128::from(overhead) > u128::from(u32::MAX);
            proptest::prop_assert_eq!(mode == ChunkOffsetMode::Co64, wide);
            let base = u128::from(ftyp) + u128::from(header) + u128::try_from(moov.len()).unwrap();
            let tables = inspect_moov_chunk_tables(&moov);
            proptest::prop_assert_eq!(tables.len(), 2);
            for ((narrow, co64, offsets), rels) in tables.into_iter().zip([video, audio]) {
                proptest::prop_assert_eq!((narrow, co64), (!wide, wide));
                proptest::prop_assert_eq!(
                    offsets.into_iter().map(u128::from).collect::<Vec<_>>(),
                    rels.map(|r| base + u128::from(r))
                );
            }
            proptest::prop_assert!(
                layout_share_moov(
                    ftyp,
                    header,
                    u64::MAX,
                    &sample_video_plan(vec![u64::MAX]),
                    None
                )
                .is_err()
            );
        }
    }

    #[test]
    fn layout_share_moov_switches_to_co64_when_chunk_offsets_exceed_4gib() {
        let over_4gib = u64::from(u32::MAX) + 4096;
        let v_rel = vec![0, over_4gib];
        let a_rel = vec![1024, over_4gib + 2048];
        let vplan = sample_video_plan(v_rel.clone());
        let aplan = sample_audio_plan(a_rel.clone());
        let total_payload = 5u64 * 1024 * 1024 * 1024;

        let (moov, mode, payload_offset) =
            layout_share_moov(32, 16, total_payload, &vplan, Some(&aplan))
                .expect(">4 GiB multi-chunk layout must succeed with co64");
        assert_eq!(mode, ChunkOffsetMode::Co64);
        assert_eq!(
            payload_offset,
            32 + u64::try_from(moov.len()).expect("len") + 16
        );

        let tables = inspect_moov_chunk_tables(&moov);
        assert_eq!(tables.len(), 2, "video + audio tracks");
        assert_eq!(
            tables[0],
            (
                false,
                true,
                v_rel.iter().map(|r| payload_offset + r).collect()
            )
        );
        assert_eq!(
            tables[1],
            (
                false,
                true,
                a_rel.iter().map(|r| payload_offset + r).collect()
            )
        );
    }

    #[test]
    fn layout_share_moov_switches_to_co64_when_headers_push_payload_past_4gib() {
        // Relative offsets fit in u32, but adding ftyp + moov + mdat header exceeds u32::MAX.
        let near_4gib = u64::from(u32::MAX) - 128;
        let vplan = sample_video_plan(vec![0, near_4gib]);
        let (moov, mode, payload_offset) =
            layout_share_moov(32, 8, near_4gib + 16, &vplan, None).expect("boundary co64 layout");
        assert_eq!(mode, ChunkOffsetMode::Co64);
        let tables = inspect_moov_chunk_tables(&moov);
        assert_eq!(tables.len(), 1);
        assert!(!tables[0].0 && tables[0].1, "co64 must be written");
        assert_eq!(
            tables[0].2,
            vec![payload_offset, payload_offset + near_4gib]
        );
    }

    #[test]
    fn layout_share_moov_uses_stco32_for_small_payload() {
        let vplan = sample_video_plan(vec![0, 500]);
        let (moov, mode, payload_offset) =
            layout_share_moov(32, 8, 1000, &vplan, None).expect("small stco32 layout");
        assert_eq!(mode, ChunkOffsetMode::Stco32);
        let tables = inspect_moov_chunk_tables(&moov);
        assert_eq!(tables.len(), 1);
        assert!(tables[0].0 && !tables[0].1, "stco must be written");
        assert_eq!(tables[0].2, vec![payload_offset, payload_offset + 500]);
    }

    #[test]
    fn rendered_video_sample_len_matches_rendered_bytes() {
        let sps = vec![0x67, 0x42, 0x00, 0x1E, 0x99];
        let pps = vec![0x68, 0xCE, 0x38];
        let idr = vec![0x65, 0x88, 0x84, 0x21, 0xAA];
        let non_idr = vec![0x41, 0x9A, 0x01, 0x02];

        let pack = |nals: &[&[u8]], len_size: usize| -> Vec<u8> {
            let mut buf = Vec::new();
            for nal in nals {
                let len = u32::try_from(nal.len()).expect("len").to_be_bytes();
                buf.extend_from_slice(&len[4 - len_size..]);
                buf.extend_from_slice(nal);
            }
            buf
        };

        for len_size in [1usize, 2, 4] {
            let cfg = AvccConfig {
                raw_avcc: Vec::new(),
                nal_length_size: len_size,
                sps: vec![sps.clone()],
                pps: vec![pps.clone()],
            };
            let with_ps = pack(&[&sps, &pps, &idr], len_size);
            let without_ps = pack(&[&idr, &non_idr], len_size);
            let mut out = Vec::new();
            for (raw, mode) in [
                (&with_ps, RenderMode::WithParamSets),
                (&without_ps, RenderMode::WithParamSets),
                (&without_ps, RenderMode::Plain),
            ] {
                let expected = rendered_video_sample_len(&cfg, raw, mode).expect("len");
                render_video_sample(&cfg, raw, mode, &mut out).expect("render");
                assert_eq!(
                    expected,
                    out.len(),
                    "len mismatch for nal_length_size={len_size}, mode={mode:?}"
                );
            }
        }
    }
}

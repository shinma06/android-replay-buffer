//! Decodable video prefixes and the manifest/file/timeline commit contract (K15).
#[cfg(not(verus_keep_ghost))]
use vstd::prelude::verus;
#[cfg(verus_keep_ghost)]
use vstd::prelude::*;

verus! {

/// Find the earliest decodable frame, for any number of keyframe flags.
#[must_use]
#[expect(clippy::fn_params_excessive_bools, reason = "one recorded keyframe flag per sample plus preroll availability")]
pub fn decodable_start(keyframes: &[bool], has_reference: bool) -> (r: Option<usize>)
    ensures match r {
        Some(i) => i < keyframes.len() && (i == 0 && has_reference || keyframes@[i as int])
            && (has_reference ==> i == 0)
            && forall |j: int| 0 <= j < i ==> !keyframes@[j],
        None => (keyframes.len() == 0 || !has_reference)
            && forall |j: int| 0 <= j < keyframes.len() ==> !keyframes@[j],
    },
{
    if has_reference && !keyframes.is_empty() {
        return Some(0);
    }
    let mut i = 0usize;
    while i < keyframes.len()
        invariant keyframes.len() == 0 || !has_reference, i <= keyframes.len(), forall |j: int| 0 <= j < i ==> !keyframes@[j],
        decreases keyframes.len() - i,
    {
        if keyframes[i] {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Presence as declared in the bundle manifest.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[expect(clippy::exhaustive_enums, reason = "the manifest adapter exhaustively maps the four wire states")]
pub enum Track {
    /// All selected frames written.
    Present,
    /// Only a decodable suffix written.
    Partial,
    /// No track written.
    Absent,
    /// Track omitted by the selection policy.
    Excluded,
}

/// Translate the mux outcome and orphaned leading frame count into a manifest track.
#[must_use]
#[expect(clippy::fn_params_excessive_bools, reason = "the mux reports one written flag")]
pub fn saved_video_track(selected: u64, dropped_head: u64, written: bool) -> (r: (Track, u64))
    ensures
        if !written || dropped_head >= selected { r == (Track::Absent, 0u64) }
        else { r.1 == selected - dropped_head && r.0 == (if dropped_head == 0 { Track::Present } else { Track::Partial }) },
{
    if !written || dropped_head >= selected {
        (Track::Absent, 0)
    } else if dropped_head > 0 {
        (Track::Partial, selected - dropped_head)
    } else {
        (Track::Present, selected)
    }
}

/// First failed video consistency check for a committed bundle.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum VideoCommitViolation {
    /// The declared file is missing or empty.
    DeclaredWithoutFile,
    /// The declaration has no frames.
    DeclaredWithoutFrames,
    /// The timeline and manifest disagree on the frame count.
    RowCountMismatch,
    /// A file or timeline exists without a video declaration.
    UndeclaredVideo,
}

/// Check consistency of the manifest, file size and timeline.
///
/// # Errors
///
/// Returns the first failed invariant in declaration, frame, row order.
pub fn check_video_commit(
    status: Option<Track>,
    frame_count: u64,
    timeline_rows: u64,
    mp4_bytes: Option<u64>,
) -> (r: Result<(), VideoCommitViolation>)
    ensures ({
        let declared = frame_count > 0 || status == Some(Track::Present) || status == Some(Track::Partial);
        let file = mp4_bytes matches Some(b) && b > 0;
        &&& (r is Ok) == (if declared { file && frame_count > 0 && timeline_rows == frame_count }
            else { mp4_bytes == None && timeline_rows == 0 })
        &&& (r == Err::<(), _>(VideoCommitViolation::DeclaredWithoutFile)) == (declared && !file)
        &&& (r == Err::<(), _>(VideoCommitViolation::DeclaredWithoutFrames)) == (declared && file && frame_count == 0)
        &&& (r == Err::<(), _>(VideoCommitViolation::RowCountMismatch)) == (declared && file && frame_count > 0 && timeline_rows != frame_count)
        &&& (r == Err::<(), _>(VideoCommitViolation::UndeclaredVideo)) == (!declared && (mp4_bytes is Some || timeline_rows > 0))
    }),
{
    let declared = frame_count > 0 || matches!(status, Some(Track::Present | Track::Partial));
    if declared {
        if matches!(mp4_bytes, None | Some(0)) {
            return Err(VideoCommitViolation::DeclaredWithoutFile);
        }
        if frame_count == 0 {
            return Err(VideoCommitViolation::DeclaredWithoutFrames);
        }
        if timeline_rows != frame_count {
            return Err(VideoCommitViolation::RowCountMismatch);
        }
    } else if mp4_bytes.is_some() || timeline_rows > 0 {
        return Err(VideoCommitViolation::UndeclaredVideo);
    }
    Ok(())
}

} // verus!

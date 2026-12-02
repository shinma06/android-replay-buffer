//! WORM video commit consistency (K15).
//!
//! A saved window can start with P-frames whose IDR was already evicted from the ring. No
//! decoder can show them, so they are dropped up to the first decodable keyframe and the
//! survivors are written as an honest `Partial` track. A bundle may declare a video track only
//! when `video.mp4` was written and its sample count equals the timeline rows; otherwise the
//! track is committed as `Absent` with no frames.

use crate::bundle::StreamStatus;

use arb_verified::video_commit::{self as kernel, Track};
pub use arb_verified::video_commit::{VideoCommitViolation, decodable_start};

impl From<StreamStatus> for Track {
    fn from(status: StreamStatus) -> Self {
        match status {
            StreamStatus::Absent => Self::Absent,
            StreamStatus::Excluded => Self::Excluded,
            StreamStatus::Present => Self::Present,
            StreamStatus::Partial => Self::Partial,
        }
    }
}

impl From<Track> for StreamStatus {
    fn from(status: Track) -> Self {
        match status {
            Track::Absent => Self::Absent,
            Track::Excluded => Self::Excluded,
            Track::Present => Self::Present,
            Track::Partial => Self::Partial,
        }
    }
}

/// Status and frame count to record after muxing the decodable suffix.
#[must_use]
#[expect(
    clippy::fn_params_excessive_bools,
    reason = "the mux reports one written flag"
)]
pub fn saved_video_track(selected: u64, dropped_head: u64, written: bool) -> (StreamStatus, u64) {
    let (track, frames) = kernel::saved_video_track(selected, dropped_head, written);
    (track.into(), frames)
}

/// Checks the video invariant every committed WORM bundle must satisfy.
///
/// The manifest declares video when `status` is neither `Absent` nor `Excluded`, or when
/// `frame_count > 0`. A declared track needs a non-empty `video.mp4`, a positive
/// `frame_count`, and exactly `frame_count` timeline rows. An undeclared track needs no file,
/// no rows and `frame_count == 0`. `status: None` means the manifest has no video entry.
///
/// # Errors
///
/// Returns the first [`VideoCommitViolation`] found.
pub fn check_video_commit(
    status: Option<StreamStatus>,
    frame_count: u64,
    timeline_rows: u64,
    mp4_bytes: Option<u64>,
) -> Result<(), VideoCommitViolation> {
    kernel::check_video_commit(
        status.map(Into::into),
        frame_count,
        timeline_rows,
        mp4_bytes,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn orphan_head_is_dropped_to_the_first_keyframe() {
        let mut keys = vec![false; 43];
        keys.extend([true, false, false]);
        assert_eq!(decodable_start(&keys, false), Some(43));
        assert_eq!(decodable_start(&keys, true), Some(0));
        assert_eq!(decodable_start(&[false; 5], false), None);
        assert_eq!(decodable_start(&[], true), None);
    }

    #[test]
    fn saved_track_status_follows_the_written_file() {
        assert_eq!(
            saved_video_track(319, 43, true),
            (StreamStatus::Partial, 276)
        );
        assert_eq!(saved_video_track(30, 0, true), (StreamStatus::Present, 30));
        assert_eq!(saved_video_track(319, 0, false), (StreamStatus::Absent, 0));
        assert_eq!(saved_video_track(5, 5, true), (StreamStatus::Absent, 0));
    }

    #[test]
    fn commit_check_rejects_video_without_file() {
        assert_eq!(
            check_video_commit(Some(StreamStatus::Partial), 319, 319, None),
            Err(VideoCommitViolation::DeclaredWithoutFile)
        );
        assert_eq!(
            check_video_commit(Some(StreamStatus::Absent), 0, 3, None),
            Err(VideoCommitViolation::UndeclaredVideo)
        );
        assert_eq!(
            check_video_commit(Some(StreamStatus::Present), 3, 2, Some(10)),
            Err(VideoCommitViolation::RowCountMismatch)
        );
        assert_eq!(
            check_video_commit(Some(StreamStatus::Present), 0, 0, Some(10)),
            Err(VideoCommitViolation::DeclaredWithoutFrames)
        );
        assert!(check_video_commit(Some(StreamStatus::Partial), 276, 276, Some(1)).is_ok());
        assert!(check_video_commit(Some(StreamStatus::Absent), 0, 0, None).is_ok());
        assert!(check_video_commit(None, 0, 0, None).is_ok());
    }
}

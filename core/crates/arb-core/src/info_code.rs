//! Informational codes a save outcome may carry in `info_codes` (not warnings).
//!
//! `arbd` builds `info_codes` only from [`SaveInfoCode`], so an unregistered literal cannot be
//! emitted. Every code has a row in `info_code_rows` of
//! `docs/specs/ui-feedback-contract-table.json`, which says what the IDE, the human CLI and
//! MCP show for it; `arbd`, `arb-cli` and `client-core` tests check that table row by row.

use serde::{Deserialize, Serialize};

/// The operation created the destination directory.
pub const CREATED_DEST_DIR: &str = SaveInfoCode::CreatedDestDir.as_str();
/// The bundle was published outside the managed library, so GC never deletes it.
pub const NOT_GC_MANAGED: &str = SaveInfoCode::NotGcManaged.as_str();
/// The saved video holds a static frame at a window edge.
pub const VIDEO_STATIC_HOLD: &str = SaveInfoCode::VideoStaticHold.as_str();

/// Every info code `arbd` emits on a save outcome, as wire strings.
pub const SAVE_INFO_CODES: &[&str] = &[CREATED_DEST_DIR, NOT_GC_MANAGED, VIDEO_STATIC_HOLD];

/// An info code `arbd` may emit. The wire form is [`SaveInfoCode::as_str`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum SaveInfoCode {
    /// See [`CREATED_DEST_DIR`].
    CreatedDestDir,
    /// See [`NOT_GC_MANAGED`].
    NotGcManaged,
    /// See [`VIDEO_STATIC_HOLD`].
    VideoStaticHold,
}

impl SaveInfoCode {
    /// Every code, in the order of `info_code_rows`.
    pub const ALL: &'static [SaveInfoCode] = &[
        SaveInfoCode::CreatedDestDir,
        SaveInfoCode::NotGcManaged,
        SaveInfoCode::VideoStaticHold,
    ];

    /// The wire string (`info_codes` entry).
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            SaveInfoCode::CreatedDestDir => "created_dest_dir",
            SaveInfoCode::NotGcManaged => "not_gc_managed",
            SaveInfoCode::VideoStaticHold => "video_static_hold",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_enum_and_serde_agree() {
        let all: Vec<&str> = SaveInfoCode::ALL.iter().map(SaveInfoCode::as_str).collect();
        assert_eq!(all, SAVE_INFO_CODES);
        for code in SaveInfoCode::ALL {
            let wire = serde_json::to_value(code).unwrap();
            assert_eq!(wire, code.as_str());
            assert_eq!(serde_json::from_value::<SaveInfoCode>(wire).unwrap(), *code);
        }
    }
}

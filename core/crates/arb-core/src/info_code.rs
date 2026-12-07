//! Informational codes a save outcome may carry in `info_codes` (not warnings).
//!
//! `arbd` pushes only these constants. Every code has a row in `info_code_rows` of
//! `docs/specs/ui-feedback-contract-table.json`, which says what the IDE, the human CLI and
//! MCP show for it; `arbd`, `arb-cli` and `client-core` tests check that table row by row.

/// The operation created the destination directory.
pub const CREATED_DEST_DIR: &str = "created_dest_dir";
/// The bundle was published outside the managed library, so GC never deletes it.
pub const NOT_GC_MANAGED: &str = "not_gc_managed";
/// The saved video holds a static frame at a window edge.
pub const VIDEO_STATIC_HOLD: &str = "video_static_hold";

/// Every info code `arbd` emits on a save outcome.
pub const SAVE_INFO_CODES: &[&str] = &[CREATED_DEST_DIR, NOT_GC_MANAGED, VIDEO_STATIC_HOLD];

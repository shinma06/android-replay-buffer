//! Pure, Verus-verified kernels for Android Replay Buffer (ARB).
//!
//! Every non-test item lives inside a `verus! { ... }` block, so the standalone `verus` CLI
//! (`--no-cheating`) proves it and a stock `cargo build` erases the ghost code. The crate has
//! no IO, clock or OS code and depends only on `vstd`. `core/scripts/pdd-check.py` enforces
//! these rules and runs the verifier and the mutation non-vacuity gate.
#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]
#![cfg_attr(verus_keep_ghost, allow(missing_docs))]

pub mod axis;
pub mod clock;
pub mod contact;
pub mod coverage;
pub mod ring;
pub mod select;
pub mod shm;
pub mod smoke;
pub mod stride;
pub mod ticks;
pub mod tile;
pub mod timeline;
pub mod video_commit;

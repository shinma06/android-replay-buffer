#!/usr/bin/env python3
"""Layer-4 PDD Rust structural guards (RS-1..RS-7).

Pure stdlib + `cargo metadata`. Every rule reads Rust tokens (or a text view rebuilt from them),
never raw lines: comments are dropped, the text of a string or char literal is never code, and
only non-test production Rust is in view. A test-only `#[cfg(test)]` / `#[cfg(kani)]` strips an
item at module-item level only (the file and inline `mod` bodies); the same attribute on a field,
a variant, an array element, a match arm or a parameter hides nothing. `*tests.rs` files and
`tests/` directories are skipped.

`--self-test` proves every rule on synthetic sources and on the real wrappers with an injected
regression, without cargo and without touching the working tree. Each bypass a rule once had is
a case there.
"""

from __future__ import annotations

import dataclasses
import json
import re
import subprocess
import sys
from pathlib import Path

CORE = Path(__file__).resolve().parent.parent
REPO = CORE.parent
CRATES = CORE / "crates"

LIB_CRATES = ["arb-core", "arb-os", "arb-storage", "arb-media", "arb-adb", "arb-verified"]
FORBID_UNSAFE = {"arb-core": ["lib.rs"], "arb-storage": ["lib.rs"], "arb-adb": ["lib.rs"],
                 "arb-verified": ["lib.rs"],
                 "arb-cli": ["main.rs"], "arbd": ["lib.rs", "main.rs"]}
DENY_UNSAFE = {"arb-media": ["lib.rs"], "arb-tray": ["lib.rs", "main.rs"]}
UNSAFE_ALLOW_FILES = {"arb-media/src/codec/videotoolbox_backend.rs", "arb-tray/src/native_tray.rs"}
# Crates whose own code is the OS boundary (SPEC-01) and therefore may branch on the OS.
OS_CFG_ALLOWED_PREFIXES = ("arb-os/", "arb-media/src/codec/", "arb-tray/src/native_tray.rs")
RENAME_ALLOWED = {"arb-os/src/fs.rs"}
# RS-1: the crates that may depend on the verified kernels.
VERIFIED_CONSUMERS = {"arb-os", "arb-core", "arb-storage", "arb-media", "arbd"}
# RS-5: every method `arbd` dispatches is classified, exactly once. A method that is not listed, or
# a listed one that is no longer dispatched, fails the check, so a new RPC cannot reach a surface
# without a decision here.
#   mcp    - the agent surface. MCP calls exactly these and nothing else (Item #21).
#   human  - shared state only a human surface (IDE, arb-tray, arb-cli) changes: recording,
#            settings, the catalog, save jobs and the daemon's own lifetime.
#   viewer - interactive session state of the GUI and CLI viewers (leases, viewports, playback,
#            edit sessions, device list, raw timeline feeds). MCP reads through its own projections.
_RPC_SURFACE_ROWS = {
    "mcp": (
        "system.hello", "system.status", "config.get", "bundle.list", "bundle.manifest",
        "bundle.query_logs", "save.trigger", "save.logs", "save.screenshot", "export.png",
        "export.trim", "export.share_mp4", "media.inspect_frames", "timeline.summary",
        "timeline.overview", "timeline.query_logs", "timeline.screens", "timeline.crashes",
    ),
    "human": (
        "capture.start", "capture.stop", "config.update", "bundle.trash", "bundle.restore",
        "bundle.gc", "bundle.forget", "save.list_jobs", "save.retry", "save.retarget", "save.discard",
        "system.shutdown", "system.shutdown_for_handover", "edit.update_session",
    ),
    "viewer": (
        "device.list", "bundle.open", "bundle.close", "bundle.lease_renew", "edit.get_session",
        "media.open_viewport", "media.close_viewport", "media.scrub", "media.seek_frame",
        "media.filmstrip", "media.decode_audio_pcm", "export.frame_png",
        "timeline.discontinuities", "timeline.query_taps",
    ),
}
RPC_SURFACE: dict[str, str] = {m: surface for surface, rows in _RPC_SURFACE_ROWS.items() for m in rows}
# What `arb-tray` may send: the human controls of the menu and the reads its status line needs.
TRAY_RPC = {
    "system.status", "system.shutdown_for_handover", "config.get", "device.list", "bundle.list",
    "bundle.trash", "bundle.restore", "capture.start", "capture.stop", "save.trigger", "save.logs",
    "save.screenshot", "save.list_jobs", "save.retry", "save.discard",
}
# RS-5 (L-2): MCP connects to a running daemon and never starts, stops or revives one. None of
# these names may appear in its production sources; `RpcClient::connect` is the auto-start entry.
MCP_LIFECYCLE_IDENTS = {
    "AutoStartMode", "spawn_daemon_process", "wait_for_daemon", "stop_daemon", "record_user_stop",
    "clear_user_stop",
}
# Strings in client sources that look like RPC names but are not.
CLIENT_NON_RPC = {"timeline.sqlite"}

# RS-1 / RS-2 vocabulary.
IMPURE_STD_MODULES = {"fs", "net", "process", "thread", "env", "os"}
IMPURE_IDENTS = {"SystemTime", "Instant", "UNIX_EPOCH"}
STDIO_FUNCTIONS = {"stdin", "stdout", "stderr"}
OS_CFG_KEYS = {"target_os", "target_family", "target_vendor", "target_env", "unix", "windows"}
# Every other name a `cfg` predicate may use outside the OS boundary. A name that is not listed
# (for example an OS alias a build script sets) fails RS-2 until it is added here with a reason.
CFG_KEYS = {"all", "any", "not", "test", "kani", "miri", "feature", "debug_assertions", "doc",
            "verus_keep_ghost"}
RUNTIME_OS_CONSTS = {"OS", "FAMILY"}

# RS-7 (X1 seam, docs/proofs/tcb-axioms.md): production wrappers that delegate their decision or
# accounting arithmetic to the Verus-verified `arb-verified` kernel. Every registered wrapper item
# must still call its kernel entry in its own body (a comment, a string, a test, a same-named decoy
# elsewhere in the file and a nested helper do not count), and the file must not grow a
# hand-rolled copy of the delegated arithmetic. The patterns name what a decision reads or writes,
# not one spelling of it: an operator, an integer method, another operand order, parentheses, a
# cast, a shift, a respelled literal or a line break all match.
_CAST = r"(?:as\s+\w+[\s)]*)?"
_FROM = r"(?:\w+\s*::\s*(?:try_)?from\s*\(\s*)?"
_PATH = r"(?:\w+\s*\.\s*)*"
_INT_METHOD = (r"(?:(?:saturating|checked|wrapping|overflowing|strict|unchecked)_\w+|abs_diff|div_euclid"
               r"|rem_euclid|div_ceil|div_floor|pow|midpoint)")
_DIVIDE = r"(?:/|\.\s*(?:div_euclid|div_floor|div_ceil|checked_div|wrapping_div|saturating_div)\s*\()"
_MUL = r"(?:\*|\.\s*(?:(?:checked|wrapping|saturating|strict)_)?mul\s*\()"
# The left operand of a binary operator ends in a word, `)` or `]`, so a dereference, a negative
# literal, `->` and `=>` are not operators. A keyword that opens an expression is not an operand.
_LEFT = r"(?<=[\w)\]])" + "".join(rf"(?<!\b{kw})" for kw in ("mut", "as", "return", "in", "else", "match", "if", "while"))
_ORDER = r"[<>]=?"
# An operator that precedes its operand. rustfmt puts whitespace before a binary operator and
# never before the bracket of a generic argument list, so `f::<K>(w0_ns)` is not a comparison.
_ORDER_BEFORE = r"(?<=\s)[<>]=?"
_OPEN = r"[(&\s]*"
_CLOSE = r"[\s)]*(?:as\s+[iu]\d+[\s)]*)?"
_WIDEN = r"(?:[iu]\d+\s*::\s*(?:try_)?from\s*\(\s*)?"
_ORDER_FN = r"(?:cmp|partial_cmp|lt|le|gt|ge|min|max|clamp)"
_SUB_FN = r"(?:(?:saturating|checked|wrapping|overflowing|strict|unchecked)_sub|abs_diff|sub)"
_ASSIGN = r"(?![=>])"  # after `=`: not `==` and not a `=>` match arm
# Halving, however it is spelled: `/ 2`, `/ 2.0`, `>> 1`, `.div_euclid(2)`, `.div_ceil(2)`, `* 0.5`.
_HALVE = (r"(?:/\s*\(*\s*2(?:_?[iu]\d+|_?f\d+|\.0+)?(?![\w.])|>>\s*1\b"
          r"|\.\s*\w*div\w*\s*\(\s*2(?![\w.])|\*\s*0\.5\b)")


def binary(ops: str) -> str:
    """A binary or compound-assignment arithmetic operator out of `ops` (the body of a character
    class), or a shift by a literal."""
    return (rf"{_LEFT}\s*(?:[{ops}](?![>=])|[{ops}]=(?!=)|(?:<<|>>)=?(?=\s*\d))\s*(?=[\w(&*!-])")


def arithmetic_on(names: str, ops: str = "-+*/%") -> str:
    """`names` (an alternation) as an operand of arithmetic in either position: an operator out
    of `ops`, a shift or an integer method, through casts, parentheses, widening and field paths."""
    op = rf"(?:[{ops}](?![>=])|[{ops}]=(?!=))"
    name = rf"(?<!\w)(?:{names})(?!\w)"
    return (rf"(?:{name}[\s)]*{_CAST}(?:{op}|<<|>>|\.\s*{_INT_METHOD}\s*\()"
            rf"|(?:{_LEFT}\s*{op}|\b{_INT_METHOD}\s*\()\s*[(&*\s]*{_FROM}[(&*\s]*{_PATH}{name}(?!\s*:))")


def ordered(left: str, right: str) -> str:
    """`left` ordered against `right` by an operator or a comparison method."""
    return (rf"\b{left}\b{_CLOSE}(?:{_ORDER}\s*|\.\s*{_ORDER_FN}\s*\(\s*){_OPEN}{_WIDEN}{_OPEN}{right}\b(?!\s*:)")


def compared_on(names: str) -> str:
    """`names` ordered against anything, by an operator or a comparison method, in either position."""
    name = rf"(?<!\w)(?:{names})(?!\w)"
    return (rf"(?:{name}{_CLOSE}(?:{_ORDER}(?![<>])|\.\s*{_ORDER_FN}\s*\()"
            rf"|(?:{_ORDER_BEFORE}\s*|\b{_ORDER_FN}\s*\(\s*){_OPEN}{_WIDEN}{_OPEN}{_PATH}{name}(?!\s*:))")


# The widened byte accounting lives in the kernel: the wrapper names no `u128` at all (a cast, a
# conversion, a literal suffix or a plain `+`), and never does arithmetic on the free-space reading.
RING_ARITHMETIC = (r"\bsaturating_(?:add|sub)\s*\(\s*u128\s*::\s*from\b",
                   r"\bhost_free_bytes\s*\.\s*saturating_sub\s*\(",
                   r"(?<![A-Za-z])u128\b",
                   arithmetic_on("host_free_bytes", "-+"))
# Scaling by one second and then dividing, however it is spelled: `x * N /`, `(x * N) /`,
# `x.saturating_mul(N) /`, `N * x /`, a method division, an `as` cast or a literal suffix.
# The MP4 read path delegates tick-to-ns conversion, and its save path also delegates rounding
# packet PTS. `one_second_hits` (tokens) adds every other spelling of the literal.
_NS_LITERAL = r"1_000_000_000(?:_?[iu](?:64|128))?"
_NS = rf"(?:NANOS_PER_SEC(?:\s+as\s+[iu]\d+)?|{_NS_LITERAL})"
TICK_ARITHMETIC = (rf"(?:\*\s*{_NS}\s*\)?|\b{_NS}\s*\)|\b{_NS_LITERAL})\s*{_DIVIDE}",
                   rf"\b{_NS}\s*\*[^;]*?{_DIVIDE}",
                   # Multiplying by one second at all, even when the division is another statement.
                   rf"(?:{_MUL}\s*[(&\s]*{_FROM}[(&\s]*NANOS_PER_SEC\b|\bNANOS_PER_SEC\b[\s)]*{_CAST}{_MUL})",
                   # One second under another name, and a power built at run time.
                   rf"\b(?:const|static|let)\s+(?:mut\s+)?\w+\s*(?::[^=;]+)?=\s*[(&\s]*{_FROM}[(&\s]*NANOS_PER_SEC\b[\s)]*{_CAST};",
                   r"(?:\.|::)\s*(?:(?:checked|wrapping|saturating|overflowing|strict)_)?pow[if]?\s*\(",
                   # Save-path PTS rounding moved to `arb_verified::timeline::quantize_save_pts`.
                   rf"(?:\+\s*(?:{_NS}\s*/\s*2|500_000_000(?:_?[iu](?:64|128))?)|(?:{_NS}\s*/\s*2|500_000_000(?:_?[iu](?:64|128))?)\s*\+[^;)]*)\s*\)\s*{_DIVIDE}\s*{_NS}")
SHM_ARITHMETIC = (
    r"\b(?:aligned_slot_stride|slots|SHM_SLOT_COUNT|HEADER_REGION_BYTES|slot_capacity)\.checked_(?:mul|add|next_multiple_of)\(",
    r"\bnext_multiple_of\s*\(\s*(?:CACHE_LINE_BYTES|64)\b",
    r"(?:\bu64::from\(\s*stride\s*\)|\(\s*stride\s+as\s+u64\s*\)|\bstride\s+as\s+u64)\s*(?:\*|\.\s*(?:checked|saturating|wrapping)_mul\s*\()",
    r"\b(?:SHM_SLOT_COUNT\s*\*\s*(?:aligned_slot_stride|stride)|(?:aligned_slot_stride|stride)\s*\*\s*SHM_SLOT_COUNT)\b",
)


# The K3 mapping owns the device-clock search. K22's separate boottime search and offset
# comparison are scoped out below. The epoch's mutable state is private to arb-verified.
# Direct subtraction of raw readings can be written with widening conversions, casts,
# parentheses, or an integer method. Match the two fields, not the local variable names.
def clock_difference(left: str, right: str) -> str:
    return (rf"\.\s*{left}\b[\s)]*(?:as\s+[iu]\d+[\s)]*)?"
            rf"(?:-|\.\s*(?:(?:checked|wrapping|saturating|strict)_)?sub\s*\()[^;{{}}]*?\.\s*{right}\b")


CLOCK_ARITHMETIC = (
    r"(?:\.|::)\s*wall_offset_ns\s*\(",
    r"\b(?:partition_point|binary_search\w*)\s*\(",
    clock_difference("boottime_ns", "monotonic_ns"),
    clock_difference("realtime_ns", "boottime_ns"),
)
# Keep the stride out of gesture.rs, even if the product and quotient are split, parenthesized,
# widened to another type or spelled with integer methods: no widened product, and no arithmetic
# on the cap at all (`cap - 1`, `cap.saturating_sub(1)`, `(cap as u64) - 1`, `(cap - 1) as f64`).
# Unrelated floating-point scaling is legal.
_WIDE = r"(?:\bas\s+u128\b|\bu128\s*::\s*(?:from|try_from)\s*\()"
STRIDE_ARITHMETIC = (
    rf"\bas\s+u128\b[\s)]*{_DIVIDE}",
    rf"(?:{_WIDE}[^;{{}}]*?{_MUL}|{_MUL}[^;{{}}]*?{_WIDE})",
    r"(?:/|\.\s*(?:(?:checked|wrapping|saturating|strict)_)?div\w*\s*\()\s*\(*\s*cap\s*-\s*1\b",
    arithmetic_on("cap"),
)
# The wrapper supplies keys and scratch storage. Last-frame search, interval growth,
# gap checks, reservation and spacing belong to the verified kernels.
# Instants a coverage decision is about, the endpoints of an interval, and the allowed gap.
_POINT = r"(?:from_ns|to_ns|w0_ns|t_ns|now_ns|(?:\w+\s*\.\s*)?ts_ns)"
_BOUND = r"(?:\w+\s*\.\s*)?(?:start_ns|end_ns)"
_END = r"(?:\w+\s*\.\s*)?end_ns"
_GAP = r"(?:\w+\s*\.\s*)*max_gap_ns"
COVERAGE_DECISIONS = (
    # Searching from the back, however the iterator is finished.
    r"\b(?:rposition|next_back|nth_back|rfind|rfold|try_rfold)\s*\)*\s*\(",
    r"\brev\s*\)*\s*\(",
    # Which frame is before the window start.
    rf"(?:{_ORDER_BEFORE}\s*{_OPEN}{_WIDEN}{_OPEN}w0_ns\b(?!\s*:)|\bw0_ns\b{_CLOSE}{_ORDER}"
    rf"|\b{_ORDER_FN}\s*\(\s*{_OPEN}w0_ns\b|\bw0_ns\b{_CLOSE}\.\s*{_ORDER_FN}\s*\()",
    # Whether an interval contains an instant: an endpoint ordered against a point, or the two
    # points of a span against each other. `snapshot` and `prune_before` compare endpoints with
    # the window and the horizon, which are not points of a decision.
    rf"(?:{ordered(_BOUND, _POINT)}|{ordered(_POINT, _BOUND)}|{ordered('(?:from_ns|to_ns)', '(?:from_ns|to_ns)')})",
    # The sweep: its cursor, its running total and the clipping of an interval.
    rf"\b(?:cursor|after|total)\s*(?::\s*[iu]\d+\s*)?\)*\s*[-+*]?={_ASSIGN}",
    rf"\b(?:start_ns|end_ns)\b{_CLOSE}\.\s*(?:max|min|clamp)\s*\(\s*[^)\s]",
    # Distance from the last evidence of an interval.
    rf"(?:\b{_SUB_FN}\s*\)*\s*\(\s*{_OPEN}{_WIDEN}{_OPEN}{_END}\b|-=?\s*{_OPEN}{_WIDEN}{_OPEN}{_END}\b"
    rf"|\b{_END}\b{_CLOSE}-(?!>))",
    # The allowed gap is only stored and handed to the kernel: no comparison, range or arithmetic,
    # in either operand order, and no comparison against a local copy named `gap`.
    rf"(?:(?:{_ORDER_BEFORE}|\.\.=?|[-+])\s*{_OPEN}{_WIDEN}{_OPEN}{_GAP}\b(?!\s*:)"
    rf"|\b{_GAP}\b{_CLOSE}(?:{_ORDER}|\.\.|[-+](?!>)|\.\s*\w+\s*\()"
    rf"|\b(?:{_ORDER_FN}|contains|\w*_?add|{_SUB_FN})\s*\(\s*{_OPEN}{_GAP}\b"
    rf"|{_ORDER_BEFORE}\s*{_OPEN}gap\b(?!\s*:)|\bgap\b{_CLOSE}{_ORDER})",
)
CONTACT_DECISIONS = (
    # The spacing credit and the count of free slots live in the kernel only.
    r"\bcredit\b",
    rf"\bfree\s*(?::\s*usize\s*)?\)*\s*[-+]?={_ASSIGN}",
    # The callback only reads the selected bits. Writing one, or obtaining mutable access to
    # them in any way, duplicates the kernel.
    rf"\bselected\s*\)*\s*\[[^\]]+\]\s*\)*\s*[|&^]?={_ASSIGN}",
    r"\bselected\b[\s)]*\.\s*(?:\w+_mut|fill|fill_with|swap|reverse|rotate_\w+|copy_\w+|clone_from_slice|sort\w*)\s*\(",
    r"(?:&\s*mut\s*\*\s*selected\b|&\s*mut\s+selected\s*\[|\bin\s+\(*\s*selected\s*\)*\s*\{)",
    rf"\*\s*(?:keep|slot)\b\s*[|&^]?={_ASSIGN}",
)
# A file that only renames types around its kernel calls decides nothing: no arithmetic, no
# comparison, no integer or ordering method, no branch and no loop (`save_window.rs`,
# `video_commit.rs`). A `match` that maps one enum onto another stays legal.
PURE_DELEGATION = (
    binary("-+*/%"),
    r"(?<=\s)(?:[<>]=?|==|!=)\s",
    rf"(?:\.|::)\s*(?:{_INT_METHOD}|abs|signum|min|max|clamp|cmp|partial_cmp|lt|le|gt|ge)\s*\(",
    r"(?:\b(?:if|while|loop)\b|\bfor\b[^{;]*?\bin\b)",
)
# timeline.rs keeps two f64 display helpers (`*`, `/`, `clamp`, `max`, one `<=`). Everything the
# kernel proves is integer: no subtraction, addition or remainder, no integer method, and no
# iteration or search of its own.
_ITERATE = (r"(?:iter|into_iter|windows|chunks\w*|partition_point|binary_search\w*|r?position|rev|map|fold"
            r"|scan|zip|filter\w*|skip\w*|take\w*|r?find\w*|sum|last|first|sort\w*|dedup\w*|retain|enumerate)")
TIMELINE_DECISIONS = (
    binary("-+%"),
    rf"(?:\.|::)\s*{_INT_METHOD}\s*\(",
    r"(?:\b(?:while|loop)\b|\bfor\b[^{;]*?\bin\b)",
    rf"(?:\.|::)\s*{_ITERATE}\s*\(",
)
# selection.rs builds the kernel's inputs and maps its verdict back. The only ordering it does
# itself is the frame-range validation `in_frame_index > out_frame_index`; the only arithmetic is
# the byte estimate of a record (`saturating_add`) and the quota already spent (`saturating_sub`),
# neither on an instant. The time classification, margins and the drain decision are the kernel's.
_INSTANT = r"\w*_(?:ns|ms)"
SELECTION_DECISIONS = (
    r"(?<=\s)(?<!\bin_frame_index\s)[<>]=?\s",
    binary("-+/%"),
    arithmetic_on(_INSTANT),
    rf"(?:\.|::)\s*(?:abs_diff|abs|min|max|clamp|cmp|partial_cmp|lt|le|gt|ge|contains)\s*\(",
)
# capture.rs: the pin-budget admission is `check_pin_budget_ppm`. The configured fraction and its
# parts-per-million are only stored, converted and handed over; the ring size is never scaled.
PIN_BUDGET_DECISIONS = (
    rf"(?:{compared_on('max_pinned_fraction')}|{arithmetic_on('max_pinned_fraction')})",
    rf"(?:{compared_on('ppm')}|{arithmetic_on('ppm')})",
    rf"(?:\bmax_ring_bytes\b[\s)]*{_CAST}{_MUL}|{_MUL}\s*[(&\s]*{_FROM}[(&\s]*{_PATH}max_ring_bytes\b)",
)
# trim_range.rs: the realtime closed window and its two offsets come from
# `realtime_closed_window`. The frame instants and the media endpoints are only handed over.
_TRIM_POINT = r"(?:pts_first|pts_last|first_frame_ns|last_frame_ns|pts\s*\[\s*(?:first|last)\s*\])"
TRIM_WINDOW_DECISIONS = (
    arithmetic_on(_TRIM_POINT),
    compared_on(r"(?:pts_first|pts_last|first_frame_ns|last_frame_ns)"),
    rf"\b(?:head_offset|tail_offset)\s*(?::\s*[iu]\d+\s*)?[-+]?={_ASSIGN}",
)
# touch_calibration.rs: the projection rounds to nearest in the kernel. The wrapper halves
# nothing, whatever the operand is called.
AXIS_ARITHMETIC = (r"\bspan\s*/\s*2\b", _HALVE)
# jpeg.rs: the fitted size is `tile::fit_within`. `(acc + n / 2) / n` is the pixel average of the
# downscaler, not a size; the long edge and the box edge are never scaled here.
TILE_ARITHMETIC = (r"\blong\s*/\s*2\b",
                   rf"\blong\b[\s)]*{_CAST}(?:[-+*/%](?![>=])|<<|>>|\.\s*\w*(?:div|mul|sh[lr])\w*\s*\()",
                   arithmetic_on("max_edge", "*/%"))

# A wrapper may have multiple decisions, and one remaining call must not mask another. Each row is
# (wrapper item, kernel entry) or (wrapper item, kernel entry, kernel module): the item is named by
# its exact path in the file (`Type::method`, `module::function` or `function`), every declaration
# at that path must call the entry in its own body, and at least one must exist. Every S2C wrapper
# file has at least one row, so a single dead kernel call can never satisfy RS-7 for a file.
REQUIRED_ENTRIES: dict[str, tuple[tuple[str, ...], ...]] = {
    "arb-storage/src/ring.rs": (
        ("RingStore::open_with_disk_provider", "ledger_recover"),
        ("RingStore::insert_tracked_chunk", "ledger_insert"),
        ("RingStore::remove_tracked_chunk", "ledger_remove"),
        ("RingStore::sync_pin_state", "ledger_set_pin"),
        ("RingStore::enforce_budget_inner", "evictable"),
        ("RingStore::enforce_budget_inner", "plan_eviction"),
    ),
    "arb-core/src/state.rs": (
        ("RingChunkMeta::is_evictable", "evictable"),
        ("RingEvictionPlanner::plan_refs", "ledger_insert"),
        ("RingEvictionPlanner::plan_refs", "plan_eviction"),
    ),
    "arb-core/src/selection.rs": (
        ("classify_alignment", "classify_alignment"),
        ("classify_record", "classify_record"),
        ("evaluate_stream_drain", "evaluate_stream_drain"),
    ),
    "arb-core/src/save_window.rs": (
        ("resolve_save_window_anchor", "resolve_anchor"),
        ("save_window_bounds", "save_window_bounds"),
    ),
    "arb-core/src/video_commit.rs": (
        ("saved_video_track", "saved_video_track"),
        ("check_video_commit", "check_video_commit"),
    ),
    "arb-core/src/time.rs": (
        ("ClockTimeline::ingest_device_triple", "ingest_epoch"),
        ("ClockTimeline::bound_live_history", "bound_epoch_history"),
        ("ClockTimeline::map_monotonic_in_epoch", "map_monotonic"),
        ("ClockTimeline::map_logcat_wall_in_epoch", "map_logcat_wall"),
        ("best_sync_probe_offset", "prefer_probe"),
    ),
    "arb-core/src/gesture.rs": (("decimate", "decimate_indices"),),
    "arb-core/src/coverage.rs": (
        ("CoverageInterval::contains_span", "contains_span"),
        ("StreamCoverage::observe_data", "ledger_step"),
        ("StreamCoverage::observe_alive", "alive_step"),
        ("StreamCoverage::current_at", "fresh_at"),
        ("select_carry_in", "latest_before"),
        ("select_carry_in", "spans_cover"),
        ("coverage_duration_in_window", "covered_in_window"),
        ("coverage_duration_for_key", "covered_in_window"),
    ),
    "arb-os/src/shm.rs": (
        ("compute_layout", "layout"),
        ("PixelFormat::required_buffer_bytes", "buffer_bytes"),
    ),
    "arb-media/src/contact_sheet.rs": (("visit_contact_sheet_indices", "select_slots"),),
    "arb-media/src/jpeg.rs": (("fit_within", "fit_within"),),
    "arb-media/src/mp4.rs": (
        ("ticks_to_ns_signed", "ticks_to_ns_signed"),
        ("ticks_to_ns_unsigned", "ticks_to_ns_unsigned"),
        ("mux_raw_h264_to_mp4_with_last_duration", "quantize_save_pts", "timeline"),
    ),
    "arb-media/src/timeline.rs": (
        ("viewport_timestamps", "viewport_table_fits"),
        ("normalized_timestamps", "normalized_timestamps"),
        ("frame_at_time_by", "display_cut"),
        ("frame_at_time_by", "preceding_frame"),
        ("plan_time_range_trim", "trim_intervals"),
    ),
    "arbd/src/capture.rs": (
        ("CapturePipeline::check_pin_budget", "chargeable_pin_bytes"),
        ("CapturePipeline::check_pin_budget", "check_pin_budget_ppm"),
    ),
    "arbd/src/touch_calibration.rs": (("Axis::project", "project"),),
    "arbd/src/trim_range.rs": (
        ("TrimRange::resolve", "realtime_closed_window"),
        ("TrimRange::window", "realtime_closed_window"),
    ),
}

S2C_WRAPPERS: dict[str, tuple[str, tuple[str, ...]]] = {
    "arb-storage/src/ring.rs": ("ring", RING_ARITHMETIC),
    "arb-core/src/state.rs": ("ring", RING_ARITHMETIC[1:]),
    "arb-core/src/selection.rs": ("select", SELECTION_DECISIONS),
    "arb-core/src/save_window.rs": ("select", PURE_DELEGATION),
    "arb-core/src/video_commit.rs": ("video_commit", PURE_DELEGATION),
    "arb-core/src/time.rs": ("clock", CLOCK_ARITHMETIC),
    "arb-core/src/gesture.rs": ("stride", STRIDE_ARITHMETIC),
    "arb-core/src/coverage.rs": ("coverage", COVERAGE_DECISIONS),
    "arb-media/src/contact_sheet.rs": ("contact", CONTACT_DECISIONS),
    "arb-media/src/jpeg.rs": ("tile", TILE_ARITHMETIC),
    "arb-media/src/mp4.rs": ("ticks", TICK_ARITHMETIC),
    "arb-os/src/shm.rs": ("shm", SHM_ARITHMETIC),
    "arb-media/src/timeline.rs": ("timeline", TIMELINE_DECISIONS),
    "arbd/src/capture.rs": ("ring", PIN_BUDGET_DECISIONS),
    "arbd/src/touch_calibration.rs": ("axis", AXIS_ARITHMETIC),
    "arbd/src/trim_range.rs": ("select", TRIM_WINDOW_DECISIONS),
}
# Lints that would let a wrapper keep a kernel call nothing runs. No S2C wrapper file may switch
# them off: rustc then rejects a decoy the moment it stops being called.
DEAD_CODE_LINTS = (("dead_code",), ("unused",), ("unused_imports",), ("unused_variables",),
                   ("unreachable_code",))

RPC_LITERAL = re.compile(r'"([a-z][a-z_0-9]*\.[a-z][a-z_0-9]*)"')

failures: list[str] = []


def fail(rule: str, msg: str) -> None:
    failures.append(f"{rule}: {msg}")


# --------------------------------------------------------------------------------------------
# Rust lexer (the `pdd-check.py` tokenizer, with source offsets). Every rule reads tokens or a
# text view rebuilt from tokens, so a `//` or `/*` inside a string or raw string is never a
# comment, a quote inside a comment is never a string, and nothing in a literal is code.
# --------------------------------------------------------------------------------------------


class LexError(ValueError):
    """The source is not lexable Rust (unterminated comment or string)."""


@dataclasses.dataclass(frozen=True)
class Tok:
    kind: str  # ident | lifetime | num | str | char | punct
    text: str  # literal tokens keep their source text; rules that read code skip them
    line: int
    start: int
    end: int


_RAW_STR = re.compile(r'(?:br|cr|r)(#*)"')
_IDENT = re.compile(r"[^\W\d]\w*")
_NUM = re.compile(r"\d\w*")


def tokenize(src: str) -> list[Tok]:
    """Splits Rust source into tokens. Comments (nested block comments included) are dropped."""
    toks: list[Tok] = []
    i, n, line = 0, len(src), 1

    def push(kind: str, start: int, end: int, at: int) -> None:
        toks.append(Tok(kind, src[start:end], at, start, end))

    while i < n:
        c = src[i]
        if c == "\n":
            line += 1
            i += 1
        elif c.isspace():
            i += 1
        elif src.startswith("//", i):
            end = src.find("\n", i)
            i = n if end < 0 else end
        elif src.startswith("/*", i):
            depth, i = 1, i + 2
            while depth:
                if i >= n:
                    raise LexError(f"unterminated block comment (line {line})")
                if src.startswith("/*", i):
                    depth, i = depth + 1, i + 2
                elif src.startswith("*/", i):
                    depth, i = depth - 1, i + 2
                else:
                    line += src[i] == "\n"
                    i += 1
        elif m := _RAW_STR.match(src, i):
            close = '"' + m.group(1)
            end = src.find(close, m.end())
            if end < 0:
                raise LexError(f"unterminated raw string (line {line})")
            push("str", i, end + len(close), line)
            line += src.count("\n", i, end)
            i = end + len(close)
        elif c == '"' or (c in "bc" and src.startswith('"', i + 1)):
            start, start_line = i, line
            i += 1 if c == '"' else 2
            while True:
                if i >= n:
                    raise LexError(f"unterminated string (line {start_line})")
                if src[i] == "\\":
                    line += src[i + 1 : i + 2] == "\n"
                    i += 2
                elif src[i] == '"':
                    i += 1
                    break
                else:
                    line += src[i] == "\n"
                    i += 1
            push("str", start, i, start_line)
        elif c == "'" or (c == "b" and src.startswith("'", i + 1)):
            q = i if c == "'" else i + 1
            if src.startswith("\\", q + 1):
                end = src.find("'", q + 3)
                if end < 0:
                    raise LexError(f"unterminated char literal (line {line})")
                push("char", i, end + 1, line)
                i = end + 1
            elif src.startswith("'", q + 2) and not src.startswith("'", q + 1):
                push("char", i, q + 3, line)
                i = q + 3
            elif m := _IDENT.match(src, q + 1):
                push("lifetime", q, m.end(), line)
                i = m.end()
            else:
                push("punct", q, q + 1, line)
                i = q + 1
        elif src.startswith("r#", i) and (m := _IDENT.match(src, i + 2)):
            push("ident", i, m.end(), line)
            i = m.end()
        elif m := _IDENT.match(src, i):
            push("ident", i, m.end(), line)
            i = m.end()
        elif m := _NUM.match(src, i):
            push("num", i, m.end(), line)
            i = m.end()
        elif src.startswith("::", i):
            push("punct", i, i + 2, line)
            i += 2
        else:
            push("punct", i, i + 1, line)
            i += 1
    return toks


_OPENERS = {"(": ")", "[": "]", "{": "}"}
_CLOSERS = {")", "]", "}"}


def is_code(tok: Tok) -> bool:
    return tok.kind not in {"str", "char"}


def match_close(toks: list[Tok], i: int, hi: int | None = None) -> int:
    """Index of the bracket closing the one at `i` within `toks[:hi]` (or `hi - 1` if unbalanced)."""
    limit = len(toks) if hi is None else hi
    depth = 0
    for j in range(i, limit):
        if toks[j].kind == "punct":
            if toks[j].text in _OPENERS:
                depth += 1
            elif toks[j].text in _CLOSERS:
                depth -= 1
                if depth == 0:
                    return j
    return max(i, limit - 1)


def item_end(toks: list[Tok], i: int, hi: int | None = None) -> int:
    """Index just past the item starting at `i` within `toks[:hi]`: the first `;` or balanced
    `{...}` at depth 0. An item with an initializer (`const`, `static`, `type`, `use`, `let`) ends
    at its `;`, whatever blocks the initializer holds. Never walks past an enclosing closing
    delimiter."""
    limit = len(toks) if hi is None else hi
    k = _skip_vis(toks, i, limit)
    head = toks[k].text if k < limit and toks[k].kind == "ident" else ""
    after = toks[k + 1].text if k + 1 < limit else ""
    to_semicolon = head in {"static", "type", "use", "let"} or (
        head == "const" and after not in {"fn", "unsafe", "async", "extern"})
    depth = 0
    for j in range(i, limit):
        t = toks[j]
        if t.kind != "punct":
            continue
        if t.text == "{" and depth == 0 and not to_semicolon:
            end = match_close(toks, j, limit)
            return end + 2 if end + 1 < limit and toks[end + 1].text == ";" else end + 1
        if t.text in "([{":
            depth += 1
        elif t.text in ")]}":
            if depth == 0:
                return j
            depth -= 1
        elif t.text == ";" and depth == 0:
            return j + 1
    return limit


def attr_span(toks: list[Tok], i: int, hi: int | None = None) -> tuple[int, int, bool] | None:
    """If an attribute starts at `i` within `toks[:hi]`, returns (index of `[`, index of `]`, is_inner)."""
    limit = len(toks) if hi is None else hi
    if i >= limit or toks[i].text != "#" or toks[i].kind != "punct":
        return None
    j = i + 1
    inner = j < limit and toks[j].text == "!"
    if inner:
        j += 1
    if j < limit and toks[j].text == "[":
        return j, match_close(toks, j, limit), inner
    return None


def _skip_vis(toks: list[Tok], k: int, hi: int) -> int:
    if k < hi and toks[k].text == "pub":
        k += 1
        if k < hi and toks[k].text == "(":
            k = match_close(toks, k, hi) + 1
    return k


def _test_only(pred: list[Tok]) -> bool:
    """True when a `cfg(...)` predicate holds only under `test` or `kani` (never production)."""
    if len(pred) == 1:
        return pred[0].kind == "ident" and pred[0].text in {"test", "kani"}
    if len(pred) < 4 or pred[0].text not in {"all", "any"} or pred[1].text != "(" or pred[-1].text != ")":
        return False
    args: list[list[Tok]] = [[]]
    depth = 0
    for t in pred[2:-1]:
        if t.kind == "punct" and t.text in _OPENERS:
            depth += 1
        elif t.kind == "punct" and t.text in _CLOSERS:
            depth -= 1
        if t.kind == "punct" and t.text == "," and depth == 0:
            args.append([])
        else:
            args[-1].append(t)
    args = [a for a in args if a]
    if not args:
        return False
    return (any if pred[0].text == "all" else all)(_test_only(a) for a in args)


def _is_test_cfg_attr(toks: list[Tok], lb: int, rb: int) -> bool:
    """`#[cfg(<test-only predicate>)]` between the brackets at `lb` and `rb`."""
    body = toks[lb + 1 : rb]
    return (len(body) >= 4 and body[0].text == "cfg" and body[0].kind == "ident" and body[1].text == "("
            and match_close(toks, lb + 2, rb) == rb - 1 and _test_only(body[2:-1]))


def _test_item_spans(toks: list[Tok], lo: int, hi: int, out: list[tuple[int, int]]) -> None:
    """Token spans of the items gated by a test-only `#[cfg(...)]`, found ONLY at module-item
    level (the file itself and inline `mod name { ... }` bodies).

    An attribute inside a struct or enum body, an array, a match, a parameter list or any other
    expression is not an item gate: nothing is stripped there, so a `#[cfg(test)]` field cannot
    take the production code after it out of view (G-1)."""
    i = lo
    while i < hi:
        span = attr_span(toks, i, hi)
        if span and span[2]:
            i = span[1] + 1
            continue
        attrs: list[tuple[int, int]] = []
        j = i
        while (aspan := attr_span(toks, j, hi)) is not None and not aspan[2]:
            attrs.append((aspan[0], aspan[1]))
            j = aspan[1] + 1
        if j >= hi:
            break
        end = item_end(toks, j, hi)
        if end <= i:
            i += 1
            continue
        if any(_is_test_cfg_attr(toks, lb, rb) for lb, rb in attrs):
            out.append((i, end))
        else:
            k = _skip_vis(toks, j, end)
            if k + 2 < end and toks[k].text == "mod" and toks[k + 1].kind == "ident" and toks[k + 2].text == "{":
                _test_item_spans(toks, k + 3, match_close(toks, k + 2, hi), out)
        i = end


def production_tokens(raw: str) -> list[Tok]:
    """Tokens of the production code of one Rust file: no comments and no module-level item
    gated by a test-only `#[cfg(...)]`."""
    toks = tokenize(raw)
    spans: list[tuple[int, int]] = []
    _test_item_spans(toks, 0, len(toks), spans)
    if not spans:
        return toks
    out: list[Tok] = []
    pos = 0
    for lo, hi in spans:
        out.extend(toks[pos:lo])
        pos = hi
    out.extend(toks[pos:])
    return out


def text_view(raw: str, toks: list[Tok], *, literals: bool) -> str:
    """`raw` with everything but `toks` blanked. Offsets and newlines stay put, so a match keeps
    its line number; with `literals=False` the text of string and char literals is blanked too."""
    out = ["\n" if c == "\n" else " " for c in raw]
    for t in toks:
        if literals or is_code(t):
            out[t.start:t.end] = raw[t.start:t.end]
    return "".join(out)


def production_sources():
    for path in sorted(CRATES.glob("*/src/**/*.rs")):
        rel = path.relative_to(CRATES).as_posix()
        if path.name.endswith("tests.rs") or "/tests/" in rel or path.name == "kani_proofs.rs":
            continue
        yield rel, path.read_text(encoding="utf-8")


# --------------------------------------------------------------------------------------------
# RS-1..RS-6 on tokens
# --------------------------------------------------------------------------------------------

Hit = tuple[int, str]  # (line, what was found)


def _ident(tok: Tok) -> str:
    return tok.text[2:] if tok.text.startswith("r#") else tok.text


def _use_tree(toks: list[Tok], i: int, end: int, prefix: tuple[str, ...],
              out: list[tuple[tuple[str, ...], str, int]]) -> int:
    """Parses one `use` tree at `i` into (full path, bound name, line) rows; returns the index
    after it. `a::{self as b, c::*}` gives `(a) as b` and `(a, c, *)`."""
    segs = list(prefix)
    line = toks[i].line if i < end else 0
    if i < end and toks[i].text == "::":
        i += 1
    while i < end:
        t = toks[i]
        if t.kind == "ident" and t.text != "as":
            segs.append(_ident(t))
            i += 1
            if i < end and toks[i].text == "::":
                i += 1
                continue
            break
        if t.kind == "punct" and t.text == "{":
            close = match_close(toks, i, end)
            j = i + 1
            while j < close:
                nxt = _use_tree(toks, j, close, tuple(segs), out)
                j = max(nxt, j + 1)
                if j < close and toks[j].text == ",":
                    j += 1
            return close + 1
        if t.kind == "punct" and t.text == "*":
            out.append((tuple(segs) + ("*",), "*", t.line))
            return i + 1
        break
    path = tuple(segs[:-1] if segs and segs[-1] == "self" else segs)
    bound = path[-1] if path else ""
    if i + 1 < end and toks[i].text == "as":
        bound = _ident(toks[i + 1])
        i += 2
    if path:
        out.append((path, bound, line))
    return i


def use_bindings(toks: list[Tok]) -> list[tuple[tuple[str, ...], str, int]]:
    """Every `use` declaration, flattened: grouped, nested, aliased and glob imports alike."""
    out: list[tuple[tuple[str, ...], str, int]] = []
    i = 0
    while i < len(toks):
        if toks[i].kind == "ident" and toks[i].text == "use":
            end, depth = i + 1, 0
            while end < len(toks):
                t = toks[end]
                if t.kind == "punct":
                    if t.text == "{":
                        depth += 1
                    elif t.text == "}":
                        depth -= 1
                    elif t.text == ";" and depth <= 0:
                        break
                end += 1
            _use_tree(toks, i + 1, end, (), out)
            i = end
        i += 1
    return out


def code_paths(toks: list[Tok]):
    """Maximal `a::b::c` paths in code: (segments, index of the first segment, index after the last)."""
    i, n = 0, len(toks)
    while i < n:
        if toks[i].kind != "ident":
            i += 1
            continue
        segs, j = [_ident(toks[i])], i + 1
        while j + 1 < n and toks[j].text == "::" and toks[j].kind == "punct" and toks[j + 1].kind == "ident":
            segs.append(_ident(toks[j + 1]))
            j += 2
        yield tuple(segs), i, j
        i = j


def _pairs(path: tuple[str, ...]):
    return zip(path, path[1:])


def os_hits(toks: list[Tok]) -> list[Hit]:
    """Compile-time and run-time OS branching: `cfg` / `cfg_attr` / `cfg!` predicates that name an
    OS key (or a name this script does not know), `std::os`, and `std::env::consts::{OS, FAMILY}`."""
    hits: list[Hit] = []
    for i, t in enumerate(toks):
        if t.kind != "ident" or t.text not in {"cfg", "cfg_attr"}:
            continue
        j = i + 1
        if j < len(toks) and toks[j].text == "!":
            j += 1
        if j >= len(toks) or toks[j].text != "(":
            continue
        close = match_close(toks, j)
        pred = toks[j + 1:close]
        if t.text == "cfg_attr":  # the predicate is the first argument
            depth = 0
            for k, p in enumerate(pred):
                if p.kind == "punct" and p.text in _OPENERS:
                    depth += 1
                elif p.kind == "punct" and p.text in _CLOSERS:
                    depth -= 1
                elif p.kind == "punct" and p.text == "," and depth == 0:
                    pred = pred[:k]
                    break
        for p in pred:
            if p.kind != "ident":
                continue
            if p.text in OS_CFG_KEYS:
                hits.append((p.line, f"`{t.text}` predicate names `{p.text}`"))
            elif p.text not in CFG_KEYS:
                hits.append((p.line, f"`{t.text}` predicate uses the unknown key `{p.text}` "
                                     "(an OS alias would hide here; list it in CFG_KEYS with a reason)"))
    for path, i, _ in code_paths(toks):
        for a, b in _pairs(path):
            if (a, b) == ("std", "os"):
                hits.append((toks[i].line, "`std::os` is OS-specific"))
            elif a == "consts" and b in RUNTIME_OS_CONSTS:
                hits.append((toks[i].line, f"run-time OS branch on `consts::{b}`"))
    for path, _, line in use_bindings(toks):
        if path[:2] == ("std", "os"):
            hits.append((line, "`use std::os` is OS-specific"))
        if len(path) >= 2 and path[-2] == "consts" and path[-1] in RUNTIME_OS_CONSTS | {"*"}:
            hits.append((line, f"imports `consts::{path[-1]}` for a run-time OS branch"))
    return sorted(set(hits))


def purity_hits(toks: list[Tok]) -> list[Hit]:
    """RS-1: I/O, processes, threads, the environment and clocks in a pure crate."""
    hits: list[Hit] = []
    for path, i, _ in code_paths(toks):
        line = toks[i].line
        for a, b in _pairs(path):
            if a == "std" and b in IMPURE_STD_MODULES:
                hits.append((line, f"`std::{b}`"))
            elif a == "io" and b in STDIO_FUNCTIONS:
                hits.append((line, f"`io::{b}`"))
        for seg in path:
            if seg in IMPURE_IDENTS:
                hits.append((line, f"`{seg}`"))
    for path, _, line in use_bindings(toks):
        if len(path) >= 2 and path[0] == "std" and path[1] in IMPURE_STD_MODULES | {"*"}:
            hits.append((line, f"`use std::{path[1]}`"))
        if len(path) >= 2 and path[-2] == "io" and path[-1] in STDIO_FUNCTIONS | {"*"}:
            hits.append((line, f"`use io::{path[-1]}`"))
    return sorted(set(hits))


def rename_hits(toks: list[Tok]) -> list[Hit]:
    """RS-4: `fs::rename` however it is reached: a path, a module alias, an imported function
    (renamed or not) or a glob import of `fs`."""
    bindings = use_bindings(toks)
    fs_modules = {"fs"} | {bound for path, bound, _ in bindings if path[-1] == "fs"}
    hits: list[Hit] = []
    for path, _, line in bindings:
        if len(path) >= 2 and path[-2] == "fs" and path[-1] in {"rename", "*"}:
            hits.append((line, f"imports `fs::{path[-1]}`"))
    for path, i, _ in code_paths(toks):
        if any(a in fs_modules and b == "rename" for a, b in _pairs(path)):
            hits.append((toks[i].line, f"`{'::'.join(path)}`"))
    return sorted(set(hits))


def untyped_not_found_hits(toks: list[Tok]) -> list[Hit]:
    """RS-6: `DaemonError::NotFound(..)` built directly, through an alias, an imported variant or
    `Self::NotFound(..)` inside `impl DaemonError`."""
    bindings = use_bindings(toks)
    names = {"DaemonError"} | {bound for path, bound, _ in bindings if path[-1] == "DaemonError"}
    hits: list[Hit] = []
    for path, _, line in bindings:
        if len(path) >= 2 and path[-2] in names and path[-1] in {"NotFound", "*"}:
            hits.append((line, f"imports `DaemonError::{path[-1]}`"))
    impl_bodies: list[tuple[int, int]] = []
    for i, t in enumerate(toks):
        if t.kind == "ident" and t.text == "impl":
            j = i + 1
            while j < len(toks) and not (toks[j].kind == "punct" and toks[j].text in "{;"):
                j += 1
            if j < len(toks) and toks[j].text == "{" and any(_ident(h) in names for h in toks[i:j] if h.kind == "ident"):
                impl_bodies.append((j, match_close(toks, j)))
    for path, i, j in code_paths(toks):
        if j >= len(toks) or toks[j].text != "(":
            continue
        direct = any(a in names and b == "NotFound" for a, b in _pairs(path))
        through_self = path[-2:] == ("Self", "NotFound") and any(lo < i < hi for lo, hi in impl_bodies)
        if direct or through_self:
            hits.append((toks[i].line, f"`{'::'.join(path)}(`"))
    return sorted(set(hits))


def _attributes(toks: list[Tok]):
    """(tokens between the brackets, is_inner, line) of every attribute."""
    i = 0
    while i < len(toks):
        span = attr_span(toks, i)
        if span:
            yield toks[span[0] + 1:span[1]], span[2], toks[i].line
            i = span[0] + 1  # attributes nest inside `cfg_attr`, never inside one another
        else:
            i += 1


def _lint_levels(body: list[Tok], lint: tuple[str, ...]) -> set[str]:
    """Lint levels (`allow`, `deny`, ...) an attribute body sets for `lint`, wherever the lint
    stands in the list and whether or not the level is wrapped in `cfg_attr`."""
    levels: set[str] = set()
    for i, t in enumerate(body):
        if t.kind == "ident" and t.text in {"allow", "expect", "warn", "deny", "forbid"} \
                and i + 1 < len(body) and body[i + 1].text == "(":
            group = body[i + 2:match_close(body, i + 1)]
            if any(path == lint for path, _, _ in code_paths(group)):
                levels.add(t.text)
    return levels


def unsafe_allow_hits(toks: list[Tok]) -> list[Hit]:
    """RS-3: attributes that switch `unsafe_code` back on (`allow` or `expect`)."""
    return sorted({(line, "`unsafe_code` allowed")
                   for body, _, line in _attributes(toks)
                   if _lint_levels(body, ("unsafe_code",)) & {"allow", "expect"}})


def root_lint_level(toks: list[Tok], lint: tuple[str, ...]) -> set[str]:
    """Levels a crate root sets for `lint` with inner attributes that hold in every build."""
    levels: set[str] = set()
    for body, inner, _ in _attributes(toks):
        if inner and body and body[0].text != "cfg_attr":
            levels |= _lint_levels(body, lint)
    return levels


def has_unwrap_guard(toks: list[Tok]) -> bool:
    """`#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]` at a crate root."""
    for body, inner, _ in _attributes(toks):
        texts = [t.text for t in body]
        if inner and texts[:7] == ["cfg_attr", "(", "not", "(", "test", ")", ","] \
                and "deny" in _lint_levels(body, ("clippy", "unwrap_used")) \
                and "deny" in _lint_levels(body, ("clippy", "expect_used")):
            return True
    return False


def rpc_literals(toks: list[Tok]) -> set[str]:
    """String literals that are exactly an RPC-shaped name (`namespace.method`)."""
    return {m.group(1) for t in toks if t.kind == "str" and (m := RPC_LITERAL.fullmatch(t.text))}


def dispatched_methods(toks: list[Tok]) -> set[str]:
    """Methods of `arbd`'s `fn dispatch(.., method: &str, ..)`: every string match arm and every
    `method == "..."` comparison in its body."""
    for i, t in enumerate(toks):
        if not (t.kind == "ident" and t.text == "fn" and i + 2 < len(toks)
                and toks[i + 1].text == "dispatch" and toks[i + 2].text == "("):
            continue
        params_end = match_close(toks, i + 2)
        if not any(p.text == "method" for p in toks[i + 2:params_end]):
            continue
        j = params_end
        while j < len(toks) and toks[j].text != "{":
            j += 1
        end = match_close(toks, j)
        out: set[str] = set()
        for k in range(j, end):
            m = RPC_LITERAL.fullmatch(toks[k].text) if toks[k].kind == "str" else None
            if not m:
                continue
            arm = toks[k + 1].text in {"|", "="} and toks[k + 1].kind == "punct"
            compared = toks[k - 1].text == "=" and toks[k - 2].text == "=" and toks[k - 3].text == "method"
            if arm or compared:
                out.add(m.group(1))
        return out
    return set()


def mcp_lifecycle_hits(toks: list[Tok]) -> list[Hit]:
    """RS-5 (L-2): daemon lifecycle entry points named in MCP production code."""
    hits: list[Hit] = []
    for path, i, _ in code_paths(toks):
        for seg in path:
            if seg in MCP_LIFECYCLE_IDENTS:
                hits.append((toks[i].line, f"`{seg}`"))
        if any((a, b) == ("RpcClient", "connect") for a, b in _pairs(path)):
            hits.append((toks[i].line, "`RpcClient::connect` (the auto-start entry; use `connect_endpoint`)"))
    return sorted(set(hits))


@dataclasses.dataclass(frozen=True)
class FnDecl:
    path: str  # `Type::method`, `module::function` or `function`, from the root of the file
    line: int
    body: tuple[int, int] | None  # token indices of the body braces; None without a body


def _header_end(toks: list[Tok], i: int) -> int:
    """Index of the `{` or `;` that ends the item header starting at `i`."""
    depth = 0
    for j in range(i, len(toks)):
        t = toks[j]
        if t.kind != "punct":
            continue
        if t.text in "([":
            depth += 1
        elif t.text in ")]":
            depth -= 1
        elif depth <= 0 and t.text in "{;":
            return j
    return len(toks) - 1


def _impl_owner(header: list[Tok]) -> str:
    """The type an `impl` header implements for: `impl<K> Trait<K> for path::Type<K> where ..`
    gives `Type`."""
    def angle(k: int, depth: int) -> int:
        t = header[k]
        if t.kind == "punct" and t.text == "<":
            return depth + 1
        if t.kind == "punct" and t.text == ">" and not (k and header[k - 1].text == "-"):
            return depth - 1
        return depth

    start, depth = 0, 0
    if header and header[0].text == "<":  # the generic parameters of the impl itself
        for k in range(len(header)):
            depth = angle(k, depth)
            if depth == 0:
                start = k + 1
                break
    end, depth = len(header), 0
    for k in range(start, len(header)):
        depth = angle(k, depth)
        if depth == 0 and header[k].kind == "ident":
            if header[k].text == "for":
                start = k + 1
            elif header[k].text == "where":
                end = k
                break
    owner, depth = "", 0
    for k in range(start, end):
        depth = angle(k, depth)
        if depth == 0 and header[k].kind == "ident" and header[k].text not in {"dyn", "mut", "const", "unsafe"}:
            owner = _ident(header[k])
    return owner


def fn_declarations(toks: list[Tok]) -> list[FnDecl]:
    """Every `fn` item with the exact path it is declared at: inline modules, the type of the
    enclosing `impl` (or the trait), and enclosing functions for a nested one."""
    out: list[FnDecl] = []
    scopes: list[tuple[int, str]] = []  # (index of the closing brace, label)
    i, n = 0, len(toks)
    while i < n:
        while scopes and i > scopes[-1][0]:
            scopes.pop()
        t = toks[i]
        label = None
        if t.kind == "ident" and i + 1 < n:
            nxt = toks[i + 1]
            if t.text in {"mod", "trait"} and nxt.kind == "ident":
                label = _ident(nxt)
            elif t.text == "impl" and (i == 0 or toks[i - 1].text in {"}", ";", "]", "{", "unsafe"}):
                label = _impl_owner(toks[i + 1:_header_end(toks, i + 1)])
            elif t.text == "fn" and nxt.kind == "ident":
                end = _header_end(toks, i + 2)
                path = "::".join([s for _, s in scopes] + [_ident(nxt)])
                if toks[end].text == "{":
                    close = match_close(toks, end)
                    out.append(FnDecl(path, t.line, (end, close)))
                    scopes.append((close, _ident(nxt)))
                else:
                    out.append(FnDecl(path, t.line, None))
                i = end + 1
                continue
        if label is not None:
            end = _header_end(toks, i + 1)
            if toks[end].text == "{":
                scopes.append((match_close(toks, end), label))
            i = end + 1
            continue
        i += 1
    return out


def _own_body(src: str, toks: list[Tok], decl: FnDecl, decls: list[FnDecl]) -> str:
    """Text of `decl`'s body with the bodies of the functions nested in it blanked: a call that
    only a nested helper makes is not the wrapper's call."""
    lo, hi = decl.body  # type: ignore[misc]
    start, end = toks[lo].end, toks[hi].start
    body = list(src[start:end])
    for other in decls:
        if other.body and lo < other.body[0] and other.body[1] < hi:
            a, b = toks[other.body[0]].end - start, toks[other.body[1]].start - start
            body[a:b] = [c if c == "\n" else " " for c in body[a:b]]
    return "".join(body)


def split_top(text: str) -> list[str]:
    """Splits on commas outside braces."""
    parts, depth, start = [], 0, 0
    for k, ch in enumerate(text):
        depth += (ch == "{") - (ch == "}")
        if ch == "," and depth == 0:
            parts.append(text[start:k])
            start = k + 1
    parts.append(text[start:])
    return [p.strip() for p in parts if p.strip()]


def flatten_use(tree: str, prefix: tuple[str, ...] = ()) -> list[tuple[tuple[str, ...], str]]:
    """Flattens a `use` tree (`a::{b::{self as c, d}, e}`) to (full path, bound name) pairs."""
    out: list[tuple[tuple[str, ...], str]] = []
    for item in split_top(tree):
        brace = item.find("{")
        if brace >= 0 and item.endswith("}"):
            head = tuple(p.strip() for p in item[:brace].split("::") if p.strip())
            out += flatten_use(item[brace + 1:-1], prefix + head)
            continue
        leaf = re.fullmatch(r"([\w\s:]*?)(?:\s+as\s+(\w+))?", item)
        if not leaf:
            continue
        parts = tuple(p.strip() for p in leaf.group(1).split("::") if p.strip())
        if not parts:
            continue
        path = prefix + (parts[:-1] if parts[-1] == "self" else parts)
        out.append((path, leaf.group(2) or path[-1]))
    return out


def kernel_bindings(src: str, kernel: str, entry: str | None = None) -> tuple[set[str], set[str]]:
    """Names through which `src` reaches `arb_verified::<kernel>`.

    Returns (module bindings, imported function names). A function is an imported name that starts
    with a lowercase letter; `Type`s and `CONST`s are not calls.
    """
    modules: set[str] = set()
    functions: set[str] = set()
    for m in re.finditer(r"\buse\s+(?:::\s*)?(arb_verified\s*::[^;]*);", src):
        for path, bound in flatten_use(m.group(1)):
            if path[:2] != ("arb_verified", kernel):
                continue
            if len(path) == 2:
                modules.add(bound)
            elif len(path) == 3 and path[2][:1].islower() and (entry is None or path[2] == entry):
                functions.add(bound)
    return modules, functions


def _preceded_by_sep(src: str, pos: int, check_dot: bool) -> bool:
    """True when the nearest non-whitespace token before `pos` is `::` (or `.` if `check_dot`)."""
    i = pos - 1
    while i >= 0 and src[i].isspace():
        i -= 1
    if i < 0:
        return False
    if check_dot and src[i] == ".":
        return True
    return i >= 1 and src[i - 1:i + 1] == "::"


def _has_unqualified_call(code: str, pattern: str, check_dot: bool) -> bool:
    return any(
        not _preceded_by_sep(code, m.start(), check_dot)
        for m in re.finditer(pattern, code)
    )


def delegates_to_kernel(src: str, kernel: str, *, entry: str | None = None, imports: str | None = None) -> bool:
    """True when production code calls a function of `arb_verified::<kernel>`.

    An import, a re-export, a type or a string alone does not count: the decision must actually
    run in the kernel.
    """
    code = re.sub(r"\bfn\s+\w+", "fn", src)  # a declaration is not a call
    call = r"\s*(?:::\s*<(?:[^<>]|<[^>]*>)*>\s*)?\("
    name = re.escape(entry) if entry else r"[a-z_]\w*"
    if re.search(rf"\barb_verified\s*::\s*{kernel}\s*::\s*{name}{call}", code):
        return True
    modules, functions = kernel_bindings(imports if imports is not None else code, kernel, entry)
    if any(_has_unqualified_call(code, rf"(?<!\w){m}\s*::\s*{name}{call}", False) for m in modules):
        return True
    return any(_has_unqualified_call(code, rf"(?<!\w){f}{call}", True) for f in functions)


def _rs7_view(raw: str) -> tuple[list[Tok], str]:
    """Production tokens and the matching text view (no comments, no literal text). Applying it
    to a view it produced gives the same view."""
    toks = production_tokens(raw)
    return toks, text_view(raw, toks, literals=False)


def delegation_tokens(raw: str) -> list[Tok]:
    """Remove test-only statements, methods and arguments from positive call evidence.
    Keep commas and closing delimiters so a conditional argument cannot hide its sibling.
    Forbidden-code checks retain their conservative production_tokens view."""
    toks = production_tokens(raw)
    out: list[Tok] = []
    i, n = 0, len(toks)
    while i < n:
        attr = attr_span(toks, i)
        if not attr or attr[2] or not _is_test_cfg_attr(toks, attr[0], attr[1]):
            out.append(toks[i])
            i += 1
            continue
        i = attr[1] + 1
        end = item_end(toks, i)
        while i < end:
            if toks[i].kind == "punct":
                if toks[i].text in {",", ")", "]", "}"}:
                    break
                if toks[i].text in _OPENERS:
                    i = match_close(toks, i, end) + 1
                    continue
            i += 1
    return out


def entry_violations(rel: str, raw: str) -> list[str]:
    """Every registered wrapper item of `rel` exists and calls its kernel entry in its own body."""
    toks = delegation_tokens(raw)
    src = text_view(raw, toks, literals=False)
    decls = fn_declarations(toks)
    out = []
    rows = REQUIRED_ENTRIES.get(rel, ())
    if not rows:
        out.append(f"{rel}: no required entry is registered; name the wrapper items in REQUIRED_ENTRIES")
    for row in rows:
        wrapper, entry = row[0], row[1]
        kernel = row[2] if len(row) > 2 else S2C_WRAPPERS[rel][0]
        found = [d for d in decls if d.path == wrapper]
        if not found:
            out.append(f"{rel}: wrapper `{wrapper}` is missing (it must call arb_verified::{kernel}::{entry})")
        for decl in found:
            if not decl.body or not delegates_to_kernel(_own_body(src, toks, decl, decls), kernel, entry=entry, imports=src):
                out.append(f"{rel}:{decl.line}: {wrapper} must call arb_verified::{kernel}::{entry}")
    return out


def _number(text: str) -> float | None:
    """Value of a Rust numeric literal in any radix, grouping, suffix or exponent form."""
    body = text.replace("_", "").lower()
    try:
        if body[:2] in {"0x", "0o", "0b"}:
            digits = re.match(r"0x[0-9a-f]*?(?=(?:[iu](?:8|16|32|64|128|size))?$)|0[ob][0-9]+", body)
            return float(int(digits.group(), 0)) if digits and len(digits.group()) > 2 else None
        m = re.match(r"\d+(?:\.\d*)?(?:e[+-]?\d+)?", body)
        return float(m.group()) if m else None
    except (ValueError, OverflowError):
        return None


def _power_of_ten(value: float | None) -> bool:
    return value is not None and value >= 10 and any(value == 10.0 ** k for k in range(1, 39))


def one_second_hits(toks: list[Tok]) -> list[Hit]:
    """mp4.rs: one second in nanoseconds written as a literal (any radix, grouping, suffix or
    exponent) outside the `NANOS_PER_SEC` definition, or assembled from powers of ten."""
    hits: list[Hit] = []
    for i, t in enumerate(toks):
        if t.kind != "num":
            continue
        value = _number(t.text)
        defines = ([x.text for x in toks[max(i - 5, 0):i]][:3] == ["const", "NANOS_PER_SEC", ":"]
                   and toks[i - 1].text == "=" and i + 1 < len(toks) and toks[i + 1].text == ";")
        if value == 1e9 and not defines:
            hits.append((t.line, f"one second in nanoseconds spelled `{t.text}`"))
        if _power_of_ten(value) and i + 2 < len(toks) and toks[i + 1].text == "*" \
                and toks[i + 2].kind == "num" and _power_of_ten(_number(toks[i + 2].text)):
            hits.append((t.line, f"a product of powers of ten `{t.text} * {toks[i + 2].text}`"))
    return hits


# Rules that read tokens, not text: rel path -> function(production tokens) -> hits.
TOKEN_RULES = {"arb-media/src/mp4.rs": one_second_hits}


def rs7_violations(rel: str, raw: str) -> list[str]:
    """RS-7 for one delegated wrapper file: it still calls its kernel, it does not carry the
    delegated arithmetic, and it does not switch off the lints that expose a dead call."""
    kernel, forbidden = S2C_WRAPPERS[rel]
    toks, src = _rs7_view(raw)
    out: list[str] = []
    if not delegates_to_kernel(src, kernel):
        out.append(f"{rel} no longer calls a function of `arb_verified::{kernel}` in production code; "
                   "the verified kernel must make this decision (S2C=0)")
    # Whole-source match, so line breaks inside the expression do not hide it.
    code = src
    if rel == "arb-core/src/time.rs":
        # The offset-estimation algorithm in K22 owns this search and is outside K3.
        # DeviceClockTriple also exposes its public wall-clock offset accessor.
        for decl in fn_declarations(toks):
            if decl.body and decl.path.rsplit("::", 1)[-1] in {"best_sync_probe_offset", "wall_offset_ns"}:
                lo, hi = toks[decl.body[0]].end, toks[decl.body[1]].start
                code = code[:lo] + re.sub(r"[^\n]", " ", code[lo:hi]) + code[hi:]
    for pattern in forbidden:
        for m in re.finditer(pattern, code):
            n = code.count("\n", 0, m.start()) + 1
            out.append(f"{rel}:{n}: hand-rolled arithmetic duplicates `arb_verified::{kernel}`: "
                       f"{' '.join(m.group().split())}")
    for n, what in TOKEN_RULES.get(rel, lambda _: [])(toks):
        out.append(f"{rel}:{n}: hand-rolled arithmetic duplicates `arb_verified::{kernel}`: {what}")
    for body, _, line in _attributes(toks):
        for lint in DEAD_CODE_LINTS:
            if _lint_levels(body, lint) & {"allow", "expect"}:
                out.append(f"{rel}:{line}: `{'::'.join(lint)}` is allowed in an S2C wrapper file; "
                           "a kernel call nothing runs would then satisfy the delegation check")
    return out


def rs7_wrappers() -> None:
    for rel in sorted(set(REQUIRED_ENTRIES) - set(S2C_WRAPPERS)):
        fail("RS-7", f"REQUIRED_ENTRIES lists {rel}, which is not an S2C wrapper")
    for rel in S2C_WRAPPERS:
        path = CRATES / rel
        if not path.is_file():
            fail("RS-7", f"{rel} is missing; update S2C_WRAPPERS if the wrapper moved")
            continue
        raw = path.read_text(encoding="utf-8")
        for msg in rs7_violations(rel, raw) + entry_violations(rel, raw):
            fail("RS-7", msg)


def self_test() -> int:
    """Negative and positive cases for RS-1..RS-7 on synthetic sources and on the real wrappers
    with an injected regression. Needs no cargo and never writes to the working tree."""
    problems: list[str] = []

    def check(label: str, ok: bool, detail: object = "") -> None:
        if not ok:
            problems.append(f"{label}{f': {detail}' if detail != '' else ''}")

    def expect(label: str, rel: str, raw: str, violations: bool) -> None:
        got = rs7_violations(rel, raw)
        if bool(got) != violations:
            problems.append(f"{label}: expected {'a violation' if violations else 'no violation'}, got {got}")

    def rules(rel: str, raw: str) -> set[str]:
        return {rule for rule, _, _ in check_file(rel, raw)}

    def expect_rule(label: str, rel: str, raw: str, rule: str | None) -> None:
        got = rules(rel, raw)
        if (rule is None and got) or (rule is not None and rule not in got):
            problems.append(f"{label}: expected {rule or 'no violation'}, got {sorted(got) or 'no violation'}")

    # ---- lexer (G-4): nothing inside a literal is a comment, nothing inside a comment is code ----
    for label, src, idents in [
        ("`/*` in a string", 'const G: &str = "image/*"; fn after() {} const H: &str = "*/";', {"after"}),
        ("`//` in a string", 'fn f() { let u = "http://x"; after(); }', {"after"}),
        ("`//` in a raw string", 'const R: &str = r#"a // "b" /* c"#; fn after() {}', {"after"}),
        ("`\"` in a char literal", "const Q: char = '\"'; fn after() {} const P: char = '\"';", {"after"}),
        ("escaped quote in a string", r'const S: &str = "a\"// b"; fn after() {}', {"after"}),
        ("byte string and byte char", "const B: &[u8] = b\"//\"; const C: u8 = b'\\''; fn after() {}", {"after"}),
        ("lifetime is not a char literal", "fn f<'a>(x: &'a str) -> &'a str { after(x) }", {"after"}),
        ("nested block comment", "/* a /* b */ hidden() */ fn after() {}", {"after"}),
        ("line comment with a quote", "// don't \"open\nfn after() {}", {"after"}),
    ]:
        names = {t.text for t in tokenize(src) if t.kind == "ident"}
        check(f"lexer: {label}", idents <= names and "hidden" not in names, sorted(names))
    for label, src in [("unterminated block comment", "fn f() {} /* open"), ("unterminated string", 'const S: &str = "open;'),
                       ("unterminated raw string", 'const S: &str = r#"open";')]:
        try:
            tokenize(src)
            problems.append(f"lexer: {label} was accepted")
        except LexError:
            pass

    # ---- G-1: a test-only cfg strips an item only at module-item level ----
    def survives(src: str) -> bool:
        return any(t.text == "sentinel" for t in production_tokens(src))

    for label, src, kept in [
        ("multiline test gate", "#[cfg(\n test\n)] fn t() { sentinel(); }", False),
        ("nested cfg predicate", "#[cfg(any(kani, all(test, unix)))] fn t() { sentinel(); }", False),
        ("cfg text in a raw string", 'const T: &str = r#"#[cfg(test)]"#; fn real() { sentinel(); }', True),
        ("module-level fn", "#[cfg(test)]\nfn t() { sentinel(); }\nfn real() {}", False),
        ("module-level mod", "#[cfg(test)]\nmod tests { fn t() { sentinel(); } }", False),
        ("module-level impl", "#[cfg(test)]\nimpl S { fn t() { sentinel(); } }", False),
        ("module-level const after a block", "#[cfg(test)]\nconst T: u8 = { 1 } + sentinel();\nfn real() {}", False),
        ("item of an inline module", "mod m {\n    #[cfg(test)]\n    fn t() { sentinel(); }\n}", False),
        ("cfg(kani) item", "#[cfg(kani)]\nfn proof() { sentinel(); }", False),
        ("cfg(any(test, kani))", "#[cfg(any(test, kani))]\nfn t() { sentinel(); }", False),
        ("cfg(all(feature, test))", '#[cfg(all(feature = "x", test))]\nfn t() { sentinel(); }', False),
        ("second attribute", "#[allow(clippy::x)]\n#[cfg(test)]\nfn t() { sentinel(); }", False),
        ("cfg(not(test)) is production", "#[cfg(not(test))]\nfn real() { sentinel(); }", True),
        ("cfg(any(windows, test)) is production", "#[cfg(any(windows, test))]\nfn real() { sentinel(); }", True),
        ("cfg_attr(test, ..) is production", "#[cfg_attr(test, derive(Debug))]\nstruct S;\nfn real() { sentinel(); }", True),
        ("struct field (A1/D3)", "struct S {\n    #[cfg(test)]\n    probe: u8,\n    real: u8,\n}\nfn real() { sentinel(); }", True),
        ("enum variant (A2/D4)", "enum E {\n    #[cfg(test)]\n    Probe,\n    Real,\n}\nfn real() { sentinel(); }", True),
        ("array element (A3)", "const T: [u8; 2] = [\n    #[cfg(test)]\n    9,\n    1,\n];\nfn real() { sentinel(); }", True),
        ("match arm (A4)", "fn real(k: u8) -> u8 {\n    match k {\n        #[cfg(test)]\n        9 => 0,\n        _ => sentinel(),\n    }\n}", True),
        ("fn parameter (A5)", "fn real(#[cfg(test)] probe: u8, x: u8) -> u8 {\n    sentinel(x)\n}", True),
        ("field two levels deep (A6)", "mod m {\n    pub struct S {\n        #[cfg(test)]\n        probe: u8,\n    }\n}\nfn real() { sentinel(); }", True),
        ("statement in a fn body", "fn real() {\n    #[cfg(test)]\n    let probe = 1;\n    sentinel();\n}", True),
        ("method of an impl", "impl S {\n    #[cfg(test)]\n    fn probe(&self) {}\n    fn real(&self) { sentinel(); }\n}", True),
    ]:
        check(f"G-1: {label} {'stays in view' if kept else 'is stripped'}", survives(src) == kept)

    # ---- RS-7 on synthetic sources ----
    snippets = {
        COVERAGE_DECISIONS[0]: [".rposition(|x| x < w)", "(Iterator::rposition)\n(iter, f)", ".rfind(f)", ".next_back()",
                                "frames.iter().rfold(None, pick)"],
        COVERAGE_DECISIONS[1]: ["(ts.iter().rev())\n.find(f)", ".rev( ).position(f)", "frames.iter().rev().find_map(pick)",
                                "frames.iter().rev().enumerate().find(pick)", "(Iterator::rev)\n(frames.iter())"],
        COVERAGE_DECISIONS[2]: ["frames.iter().filter(|f| f.ts_ns < w0_ns).last()", "frames.iter().position(|f| (w0_ns)\n> f.ts_ns)",
                                "frames.iter().skip_while(|f| f.ts_ns >= i128::from(w0_ns))", "f.ts_ns.lt(&w0_ns)", "w0_ns.cmp(&f.ts_ns)"],
        COVERAGE_DECISIONS[3]: ["self.start_ns <= from_ns && to_ns <= self.end_ns", "c.start_ns <= ts_ns && ts_ns <= c.end_ns",
                                "(self.end_ns)\n>= (to_ns)", "from_ns <= to_ns", "to_ns.ge(&from_ns)", "t_ns <= open.end_ns",
                                "frame.ts_ns >= (c.start_ns as i128)", "c.end_ns.cmp(&w0_ns)"],
        COVERAGE_DECISIONS[4]: ["let mut cursor: i128 = lo", "(cursor)\n= end", "after = end", "(total) += end - start",
                                "total = (total).saturating_add(delta)", "{ total = delta + total; }", "{ let mut total = 0u64; total }"],
        COVERAGE_DECISIONS[5]: ["c.start_ns.max(seen)", "(c.end_ns)\n.min(hi_ns)", "i128::from(c.start_ns).max(seen)"],
        COVERAGE_DECISIONS[6]: ["t.saturating_sub(open.end_ns)", "t.checked_sub( (interval\n.end_ns) )", "t.wrapping_sub(c.end_ns)",
                                "now - interval.end_ns", "i128::from(t) - i128::from(open.end_ns)", "(c.end_ns)\n- c.start_ns"],
        COVERAGE_DECISIONS[7]: ["i128::from(t_ns) - i128::from(seen) <= i128::from(self.max_gap_ns)",
                                "(self.max_gap_ns as i128)\n>= (now as i128 - seen as i128)", "(0..=self.max_gap_ns).contains(&d)",
                                "d.cmp(&self.max_gap_ns)", "seen.saturating_add(self.max_gap_ns)", "i128::from(self.max_gap_ns) - d",
                                "d <= gap", "(gap)\n>= d"],
        CONTACT_DECISIONS[0]: ["(credit)\n>= gap", "credit += free + 1", "(credit).checked_sub(gap)", "credit.ge(&gap)",
                               "credit.cmp(&gap)", "credit.strict_sub(gap)", "usize::checked_add(credit, free + 1)",
                               "(Ord::cmp)\n(&(gap), &(credit))"],
        CONTACT_DECISIONS[1]: ["(free) -= 1", "free = (free).saturating_sub(1)", "{ let mut free = budget; free }",
                               "{ free = budget - used; }", "{ let mut free: usize = budget; free }"],
        CONTACT_DECISIONS[2]: ["(selected[0]) = (true)", "(selected)\n[len - 1] = true", "{ selected[offset] = wanted; }",
                               "{ selected[offset] |= true; }"],
        CONTACT_DECISIONS[3]: ["(selected).get_mut(slot)", "selected\n.iter_mut()", "(selected).fill(true)", "selected.first_mut()",
                               "selected.last_mut()", "selected.split_at_mut(1)", "selected.swap(0, 1)"],
        CONTACT_DECISIONS[4]: ["{ for bit in &mut *selected { set(bit); } }", "{ for bit in selected { set(bit); } }",
                               "set(&mut selected[1..])"],
        CONTACT_DECISIONS[5]: ["{ *keep = true; }", "{ *slot |= wanted; }"],
        AXIS_ARITHMETIC[0]: ["span / 2"],
        AXIS_ARITHMETIC[1]: ["span >> 1", "{ let s = span; s / 2 }", "span.div_euclid(2)", "(max - min) / 2", "range / 2i64",
                             "width as f64 / 2.0", "x.div_ceil(2)", "x.checked_div(2)", "w * 0.5", "(a + b)\n    / 2"],
        TILE_ARITHMETIC[0]: ["long / 2"],
        TILE_ARITHMETIC[1]: ["long >> 1", "long.div_ceil(2)", "long * 2", "(long as u64) / 2", "long.checked_mul(short)"],
        TILE_ARITHMETIC[2]: ["short * max_edge / long_edge", "u64::from(max_edge) * u64::from(short)",
                             "width.saturating_mul(max_edge)", "max_edge / 2", "h * max_edge", "(max_edge as u64)\n    * h"],
        TICK_ARITHMETIC[0]: ["ticks * NANOS_PER_SEC / timescale", "(ticks * NANOS_PER_SEC) / timescale",
                             "(ticks\n    * NANOS_PER_SEC\n)\n    / timescale",
                             "ticks.saturating_mul(NANOS_PER_SEC) / timescale",
                             "(ticks * NANOS_PER_SEC).div_euclid(timescale)",
                             "ticks * NANOS_PER_SEC as u128 / timescale",
                             "ticks * 1_000_000_000u128 / timescale", "ticks * 1_000_000_000 / timescale",
                             "(ticks * 1_000_000_000) / timescale", "ticks * 1_000_000_000_u128 / timescale",
                             "ticks.saturating_mul(1_000_000_000) / timescale",
                             "ticks * (1_000_000_000u128 / timescale)"],
        TICK_ARITHMETIC[1]: ["NANOS_PER_SEC * ticks / timescale", "1_000_000_000 * ticks / timescale",
                             "(1_000_000_000u128 * ticks).div_euclid(timescale)"],
        TICK_ARITHMETIC[2]: ["{ let scaled = ticks * NANOS_PER_SEC; scaled / timescale }",
                             "{ let s = ticks.checked_mul(NANOS_PER_SEC); s.map(|s| s / timescale) }",
                             "NANOS_PER_SEC * ticks", "ticks * i128::from(NANOS_PER_SEC)",
                             "(NANOS_PER_SEC as u128).saturating_mul(ticks)", "ticks.wrapping_mul((NANOS_PER_SEC))",
                             "ticks\n    * NANOS_PER_SEC"],
        TICK_ARITHMETIC[3]: ["{ const NS: u128 = NANOS_PER_SEC as u128; ticks * NS / timescale }",
                             "{ let one_second = NANOS_PER_SEC; ticks * one_second / timescale }",
                             "{ let ns: i128 = i128::from(NANOS_PER_SEC); ticks * ns / timescale }"],
        TICK_ARITHMETIC[4]: ["ticks * 10u128.pow(9) / timescale", "10_i128.checked_pow(9)", "u128::pow(10, 9)", "10f64.powi(9)"],
        TICK_ARITHMETIC[5]: [
            "(delta_ns * timescale + NANOS_PER_SEC / 2) / NANOS_PER_SEC",
            "(delta_ns * scale + 500_000_000) / 1_000_000_000",
            "(500_000_000u128 + delta_ns * scale) / 1_000_000_000u128",
            "(NANOS_PER_SEC / 2 + delta_ns * timescale).div_euclid(NANOS_PER_SEC)",
        ],
        SHM_ARITHMETIC[0]: [
            "aligned_slot_stride.checked_mul(SHM_SLOT_COUNT)",
            "slot_capacity.checked_next_multiple_of(CACHE_LINE_BYTES)",
            "SHM_SLOT_COUNT.checked_mul(stride)",
        ],
        SHM_ARITHMETIC[1]: [
            "slot_capacity.next_multiple_of(CACHE_LINE_BYTES)",
            "cap.next_multiple_of(64)",
        ],
        SHM_ARITHMETIC[2]: [
            "u64::from(stride).checked_mul(total_rows)",
            "(stride as u64) * total_rows",
            "u64::from(stride).saturating_mul(rows)",
        ],
        SHM_ARITHMETIC[3]: [
            "SHM_SLOT_COUNT * aligned_slot_stride",
            "stride * SHM_SLOT_COUNT",
        ],
        RING_ARITHMETIC[0]: ["t.saturating_add(u128::from(x))", "t.saturating_sub(\n    u128::from(x))",
                             "t.saturating_add\n    (u128\n    ::from(x))"],
        RING_ARITHMETIC[1]: ["host_free_bytes.saturating_sub(x)", "host_free_bytes\n    .saturating_sub(x)"],
        RING_ARITHMETIC[2]: ["ticks + (i as u128)", "ticks.checked_add(u128::from(i as u64))", "ticks.wrapping_sub(i as u128)",
                             "total + 0u128", "1_u128 + total", "{ let wide: u128 = total.into(); wide }"],
        RING_ARITHMETIC[3]: ["host_free_bytes - reserve", "host_free_bytes.checked_sub(reserve)", "(host_free_bytes as u64) + slack",
                             "limit - host_free_bytes", "limit.saturating_sub(self.host_free_bytes)",
                             "{ let mut h = 0; h += host_free_bytes; h }"],
        CLOCK_ARITHMETIC[0]: ["header - before.wall_offset_ns()", "DeviceClockTriple::\nwall_offset_ns(&t)"],
        CLOCK_ARITHMETIC[1]: ["triples.partition_point(|t| t.monotonic_ns < m)",
                              "triples.binary_search_by_key(&(m), |t| (t).monotonic_ns)",
                              "triples\n.partition_point(|t| { let k = (t).monotonic_ns; k < m })"],
        CLOCK_ARITHMETIC[2]: ["i128::from(t.boottime_ns) - i128::from(t.monotonic_ns)",
                              "(t.boottime_ns as i128)\n.checked_sub(t.monotonic_ns as i128)"],
        CLOCK_ARITHMETIC[3]: ["(t.realtime_ns as i128) - (t.boottime_ns as i128)"],
        STRIDE_ARITHMETIC[0]: ["i as u128\n / d", "((i as u128) * (last as u128)).checked_div(d)"],
        STRIDE_ARITHMETIC[1]: ["(i as u128) * (last as u128)", "u128::from(i).saturating_mul(last)",
                               "i.checked_mul(last as u128)"],
        STRIDE_ARITHMETIC[2]: ["i * last / (cap - 1)", "product\n.checked_div((cap - 1) as u128)"],
        STRIDE_ARITHMETIC[3]: ["(i as u64) * (last as u64) / ((cap as u64) - 1)", "i * last / (cap.saturating_sub(1))",
                               "((i as f64) * (last as f64) / ((cap - 1) as f64)) as usize", "len / cap", "cap >> 1",
                               "{ let mut n = len; n -= cap; n }", "len.div_ceil(cap)"],
        PURE_DELEGATION[0]: ["end_ns - duration", "a + b", "selected * 2", "x / y", "n % 2", "{ let mut n = 0; n += 1; n }",
                             "x >> 1", "(a) - (b)", "a\n    - b"],
        PURE_DELEGATION[1]: ["a < b", "frame_count != timeline_rows", "written == true", "a >= b", "a\n    <= b"],
        PURE_DELEGATION[2]: ["a.saturating_sub(b)", "end.checked_sub(duration)", "a.min(b)", "x.clamp(lo, hi)", "a.cmp(&b)",
                             "i64::max(a, b)", "Ord::min(a, b)", "x.abs_diff(y)"],
        PURE_DELEGATION[3]: ["{ if active { 1 } else { 0 } }", "{ while go() {} 0 }", "{ loop { break 0; } }",
                             "{ for x in xs { use_it(x); } 0 }", "match k { A if written => 1, _ => 0 }"],
        TIMELINE_DECISIONS[0]: ["pts[i] - pts[0]", "a + b", "n % 2", "{ let mut n = 0; n += 1; n }", "t - first", "t\n    - first"],
        TIMELINE_DECISIONS[1]: ["t.saturating_sub(first)", "a.checked_add(b)", "i64::wrapping_sub(a, b)", "a.abs_diff(b)"],
        TIMELINE_DECISIONS[2]: ["{ for p in pts { use_it(p); } 0 }", "{ while go() {} 0 }", "{ loop { break 0; } }"],
        TIMELINE_DECISIONS[3]: ["pts.partition_point(|&p| p <= time)", "pts.iter()", "pts.windows(2)", "pts.binary_search(&time)",
                                "xs.into_iter()", "pts.first()", "Iterator::rev(it)", "samples.last()", "pts\n    .rposition(pick)"],
        SELECTION_DECISIONS[0]: ["boottime < lo", "center >= hi", "a <= b", "out_frame_index > in_frame_index", "a\n    < b"],
        SELECTION_DECISIONS[1]: ["center - half_width", "a + b", "n % 2", "x / y", "{ let mut n = 0; n -= 1; n }"],
        SELECTION_DECISIONS[2]: ["boottime_ns.saturating_sub(half_width_ns)", "t.saturating_add(margin_ns)",
                                 "lo.checked_sub(policy.unanchored_ingest_margin_ns)", "elapsed_drain_ms.saturating_sub(timeout)",
                                 "i128::from(boottime_ns) << 1", "boottime_ns * 2"],
        SELECTION_DECISIONS[3]: ["a.min(b)", "t.clamp(lo, hi)", "(lo..=hi).contains(&t)", "a.cmp(&b)", "x.abs_diff(y)",
                                 "i64::max(a, b)"],
        PIN_BUDGET_DECISIONS[0]: ["fraction > self.max_pinned_fraction", "self.max_pinned_fraction * total",
                                  "max_pinned_fraction <= ratio", "ratio.gt(&self.max_pinned_fraction)",
                                  "(self.max_pinned_fraction as f64) * 1.0", "limit - max_pinned_fraction"],
        PIN_BUDGET_DECISIONS[1]: ["bytes * 1_000_000 > max * ppm", "u128::from(ppm) * total", "ppm >= limit",
                                  "ppm.saturating_mul(2)", "x / ppm"],
        PIN_BUDGET_DECISIONS[2]: ["max_ring_bytes * 3 / 4", "u128::from(max_ring_bytes) * u128::from(parts)",
                                  "bytes.saturating_mul(policy.max_ring_bytes)", "(max_ring_bytes as u128).checked_mul(parts)",
                                  "parts * policy.max_ring_bytes"],
        TRIM_WINDOW_DECISIONS[0]: ["start - self.pts_first", "(end as i64) - (pts[last] as i64)",
                                   "self.pts_last.saturating_sub(self.start)", "first_frame_ns + offset", "pts[first] - start",
                                   "last_frame_ns.checked_add(tail)"],
        TRIM_WINDOW_DECISIONS[1]: ["self.pts_first < start", "end > self.pts_last", "first_frame_ns.max(lo)",
                                   "last_frame_ns >= hi", "start.min(self.pts_first)"],
        TRIM_WINDOW_DECISIONS[2]: ["{ let head_offset = 0; head_offset }", "{ let tail_offset: i64 = end; tail_offset }",
                                   "{ let mut head_offset = 1; head_offset += 2; head_offset }"],
    }
    allowed = {
        "arb-core/src/coverage.rs": [
            "coverage::fresh_at(interval.end_ns, now_ns, self.max_gap_ns)",
            "coverage::ledger_step(end, same_key, t_ns, self.max_gap_ns)",
            "coverage::latest_before(&times, w0_ns)",
            "coverage::spans_cover(&matching, frame.ts_ns, w0_ns).then_some(idx)",
            "coverage::contains_span((self.start_ns, self.end_ns), from_ns, to_ns)",
            "self.closed.retain(|c| c.end_ns >= horizon_ns)",
            "c.end_ns >= lo_ns && c.start_ns <= hi_ns",
            "coverage.iter().map(|c| c.end_ns)\n.max()",
            "{ let gap = self.video.max_gap_ns; Self::new(gap) }",
            "{ interval.end_ns = t_ns; }",
            "Self { max_gap_ns, closed: Vec::new(), open: None }",
            "select_carry_in::<K>(w0_ns, frames)",
            "StreamCoverage::<K>::new(max_gap_ns)",
            "Self::new::<K>(gap)",
        ],
        "arb-media/src/contact_sheet.rs": [
            "selected.iter().enumerate()", "selected.get(slot)",
            "visit_contact_sheet_indices(start, &mut selected, max_tiles, anchors, visit)",
            "{ let mut selected = vec![false; len]; selected }",
            "{ if keep { kept.push(index); } }",
        ],
        "arb-core/src/time.rs": [
            "probe.pc_recv_sleep_offset_ns() - prev.pc_recv_sleep_offset_ns()",
            "epoch.valid_probes.push(probe.clone())",
        ],
        "arb-core/src/gesture.rs": ["x / dw * f64::from(frame_w)", "u128::from(a) / u128::from(b)",
                                    "stride::decimate_indices(samples.len(), cap)\n.into_iter()",
                                    "decimate(&samples, cap)"],
        "arb-media/src/mp4.rs": ["duration_ms * 1_000", "ns / 1_000_000", "u64::from(count) * 90_000",
                                 "arb_verified::ticks::ticks_to_ns_signed(ticks, timescale)"],
        "arb-os/src/shm.rs": ["arb_verified::shm::layout(slot_capacity)",
                              "arb_verified::shm::buffer_bytes(format, width, height, stride)"],
        "arb-storage/src/ring.rs": ["plan(incoming_bytes, host_free_bytes, policy)",
                                    "Stop { host_free_bytes, min_free_disk_bytes }", "u64::from(x).saturating_add(y)",
                                    "{ let host_free_bytes = disk.available_bytes(); host_free_bytes }"],
        "arb-core/src/state.rs": ["Stop { host_free_bytes, min_free_disk_bytes: self.min }", "a.saturating_add(b)"],
        "arb-media/src/jpeg.rs": ["(acc + n / 2) / n", "fit_within(width, height, max_edge)", "(a + b) / 2.0",
                                  "arb_verified::tile::fit_within(width, height, max_edge)"],
        "arbd/src/touch_calibration.rs": ["axis.project(value)", "(a + b) / 3", "x / 20", "w * 0.25", "y / 2.5"],
        "arb-core/src/save_window.rs": ["match kind { A::X => B::X, A::Y => B::Y }",
                                        "Ok(S { a: anchor.anchor_ns, b: anchor.retained_age_ns })",
                                        "kernel::save_window_bounds(end_ns, duration_ns)",
                                        "kernel::resolve_anchor(active, now, latest, newest)\n.ok_or(E::NotRunning)"],
        "arb-core/src/video_commit.rs": ["status.map(Into::into)", "(track.into(), frames)",
                                         "kernel::check_video_commit(status, frame_count, timeline_rows, mp4_bytes)"],
        "arb-media/src/timeline.rs": ["time.clamp(0, end) as f64 / end as f64",
                                      "(fraction.clamp(0.0, 1.0) * end as f64).round() as i64", "end.max(0)",
                                      "{ if end <= 0 { 0.0 } else { 1.0 } }", "pts.collect::<Vec<_>>()",
                                      "kernel::display_cut(samples.len(), time, |i| pts(&samples[i]))"],
        "arb-core/src/selection.rs": ["self.max_unanchored_records.saturating_sub(1)", "len.saturating_add(64)",
                                      "{ if in_frame_index > out_frame_index { 1 } else { 0 } }", "16 * 1024 * 1024",
                                      "boot_id == window_boot_id",
                                      "RecMeta { ingest_ns: record.pc_ingest_cont_ns(), bytes: record.estimated_bytes() }",
                                      "kernel::evaluate_stream_drain(trigger_boottime_ns, heartbeat, elapsed_drain_ms, timeout_ms)"],
        "arbd/src/capture.rs": ["pin_fraction_ppm(self.max_pinned_fraction)", "bytes as f64 / max_ring_bytes.max(1) as f64",
                                "E { max_fraction: self.max_pinned_fraction, failed: 0 }",
                                "arb_verified::ring::check_pin_budget_ppm(bytes, max_ring_bytes, ppm)", "ns / 1_000_000",
                                "{ self.max_pinned_fraction = config.max_pinned_ring_fraction; }"],
        "arbd/src/trim_range.rs": ["realtime_closed_window(0, 0, pts[first], pts[last], start, end)", "pts.len() - 1",
                                   "self.end - self.start", "{ if head_offset < 0 || tail_offset < 0 { 1 } else { 0 } }",
                                   "S { head_offset, pts_first: pts[first], pts_last: pts[last] }",
                                   "pts.get(last + 1).copied().unwrap_or(duration)",
                                   "closed(self.pts_first, self.pts_last)"],
    }
    for rel, literals in allowed.items():
        k = S2C_WRAPPERS[rel][0]
        for literal in literals:
            expect(f"{rel}: `{literal}` stays legal", rel,
                   f"use arb_verified::{k} as kernel;\nfn f() {{ kernel::go(); }}\nfn g() {{ let _ = {literal}; }}\n", False)
    for rel, (k, forbidden) in S2C_WRAPPERS.items():
        clean = {
            "module alias": f"use arb_verified::{k}::{{self as kernel, Type}};\nfn f() {{ kernel::go(); }}\n",
            "self import": f"use arb_verified::{k}::{{self, Type}};\nfn f() {{ {k}::go::<u8>(1); }}\n",
            "plain alias": f"use arb_verified::{k} as kernel;\nfn f() {{ kernel::go(); }}\n",
            "grouped crate import": f"use arb_verified::{{{k}, other}};\nfn f() {{ {k}::go(); }}\n",
            "function import": f"use arb_verified::{k}::{{Type, go}};\nfn f() {{ go(1); }}\n",
            "full path": f"fn f() {{ arb_verified::{k}::go(1); }}\n",
            "cfg(test) items beside a real call": f"#[cfg(test)]\nuse std::fmt;\n#[cfg(test)]\nconst T: u8 = 1;\nuse arb_verified::{k} as kernel;\nfn f() {{ kernel::go(); }}\n",
            "nested use group": f"use arb_verified::{{{k}::{{self as kernel, Type}}, other}};\nfn f() {{ kernel::go(); }}\n",
            "nested block comment around code": f"/* a /* b */ c */\nuse arb_verified::{k} as kernel;\nfn f() {{ kernel::go(); }}\n",
            "call after a URL literal": f'use arb_verified::{k} as kernel;\nconst U: &str = "https://example.test";\nfn f() {{ kernel::go(); }}\nconst V: &str = "x";\n',
            "call after a glob literal (D1)": f'use arb_verified::{k} as kernel;\nconst G: &str = "image/*";\nfn f() {{ kernel::go(); }}\n',
            "leading :: crate path in use": f"use ::arb_verified::{k} as kernel;\nfn f() {{ kernel::go(); }}\n",
            "nested turbofish call": f"use arb_verified::{k} as kernel;\nfn f() {{ kernel::go::<Option<u64>>(1); }}\n",
            "struct field initializer call": f"use arb_verified::{k} as kernel;\nfn f() {{ let _ = S {{ a:kernel::go() }}; }}\n",
            "inline block comment between tokens": f"use/*c*/arb_verified::{k} as kernel;\nfn f() {{ kernel::go(); }}\n",
            "cfg(any(windows, test)) stays production": f"#[cfg(any(windows, test))]\nfn f() {{ arb_verified::{k}::go(1); }}\n",
            "cfg(test) field before the only call (A7)": f"use arb_verified::{k} as kernel;\nstruct S {{\n    #[cfg(test)]\n    probe: u8,\n}}\nfn f() {{ kernel::go(); }}\n",
        }
        for label, raw in clean.items():
            expect(f"{rel}: delegating wrapper ({label}) is clean", rel, raw, False)
        base = clean["module alias"]
        bad = {
            "kernel never mentioned": "fn f() { local_copy(); }\n",
            "kernel only imported": f"use arb_verified::{k}::{{self as kernel, Type}};\nfn f() {{ local_copy(); }}\n",
            "kernel type used, never called": f"use arb_verified::{k}::{{self as kernel, Type}};\n"
                                              "fn f() { let _ = kernel::Type::A; local_copy(); }\n",
            "kernel function imported, never called": f"use arb_verified::{k}::{{go}};\nfn f() {{ local_copy(); }}\n",
            "call only in a comment": f"// arb_verified::{k}::go(1)\nfn f() {{ local_copy(); }}\n",
            "call only in a string": f'const S: &str = "arb_verified::{k}::go(1)";\nfn f() {{ local_copy(); }}\n',
            "call only under cfg(test)": f"#[cfg(test)]\nmod tests {{ fn t() {{ arb_verified::{k}::go(1); }} }}\n",
            "kernel function only re-exported": f"pub use arb_verified::{k}::{{Type, go}};\nfn f() {{ local_copy(); }}\n",
            "call only in a multi-line raw string": f'const S: &str = r#"\n"\narb_verified::{k}::go(1)\n"#;\nfn f() {{ local_copy(); }}\n',
            "call only in a multi-line raw C-string": f'const S: &CStr = cr#"\n"\narb_verified::{k}::go(1)\n"#;\nfn f() {{ local_copy(); }}\n',
            "call only between URL literals": f'const U: &str = "https://example.test";\nconst S: &str = "a // b arb_verified::{k}::go(1)";\nfn f() {{ local_copy(); }}\n',
            "call only in a nested block comment": f"/* a /* b */ arb_verified::{k}::go(1) */\nfn f() {{ local_copy(); }}\n",
            "function imported, same-named fn declared": f"pub use arb_verified::{k}::go;\nimpl Local {{ pub fn go() {{}} }}\n",
            "function imported, multi-line method call": f"use arb_verified::{k}::go;\nfn f(x: Foo) {{ x.\n    go(); }}\n",
            "function imported, multi-line qualified call": f"use arb_verified::{k}::go;\nfn f() {{ other::\n    go(); }}\n",
            "module imported, multi-line qualified call": f"use arb_verified::{k} as kernel;\nfn f() {{ other::\n    kernel::go(); }}\n",
            "call only in a cfg(test) const": f"#[cfg(test)]\nconst _: (i64, i64) = arb_verified::{k}::go(0);\nfn f() {{ local_copy(); }}\n",
            "call only in a cfg(test) const after block": f"#[cfg(test)]\nconst _: u128 = {{ 1 }} + arb_verified::{k}::go(0);\nfn f() {{ local_copy(); }}\n",
            "call only under cfg(any(test, kani))": f"#[cfg(any(test, kani))]\nfn t() {{ arb_verified::{k}::go(1); }}\nfn f() {{ local_copy(); }}\n",
            "call only under cfg(all(feature, test))": f'#[cfg(all(feature = "x", test))]\nfn t() {{ arb_verified::{k}::go(1); }}\nfn f() {{ local_copy(); }}\n',
            "call only under cfg( test ) with spaces": f"#[cfg( test )]\nfn t() {{ arb_verified::{k}::go(1); }}\nfn f() {{ local_copy(); }}\n",
            "import only under cfg(test)": f"#[cfg(test)]\nuse arb_verified::{k}::{{self as kernel}};\nfn f() {{ kernel::go(); }}\n",
            "other kernel called": "fn f() { arb_verified::other::go(1); }\n",
            "dead_code allowed on an item": f"{base}#[allow(dead_code)]\nfn keepalive() {{ kernel::go(); }}\n",
            "dead_code allowed for the file": f"#![allow(\n    dead_code,\n    reason = \"x\"\n)]\n{base}",
            "unused expected beside another lint": f"{base}#[expect(clippy::x, unused)]\nfn keepalive() {{ kernel::go(); }}\n",
            "dead_code allowed through cfg_attr": f'{base}#[cfg_attr(feature = "x", allow(dead_code))]\nfn keepalive() {{ kernel::go(); }}\n',
        }
        for label, raw in bad.items():
            expect(f"{rel}: {label}", rel, raw, True)
        for pattern in forbidden:
            if pattern not in snippets:
                problems.append(f"{rel}: forbidden pattern without a self-test snippet: {pattern[:60]}")
                continue
            for literal in snippets[pattern]:
                tag = literal.replace("\n", "⏎")
                expect(f"{rel}: `{tag}` in production", rel, f"{base}fn g() {{ let _ = {literal}; }}\n", True)
                expect(f"{rel}: `{tag}` in cfg(test)", rel,
                       f"{base}#[cfg(test)]\nmod tests {{ fn g() {{ let _ = {literal}; }} }}\n", False)
                expect(f"{rel}: `{tag}` in a cfg(test) const", rel,
                       f"{base}#[cfg(test)]\nconst T: u128 = {literal};\n", False)
                expect(f"{rel}: `{tag}` in a comment", rel, f"{base}/* {literal} */\n", False)
                expect(f"{rel}: `{tag}` in a nested block comment", rel, f"{base}/* a /* b */ {literal} */\n", False)
                expect(f"{rel}: `{tag}` in a string", rel, f'{base}const S: &str = "{literal}";\n', False)
                expect(f"{rel}: `{tag}` between URL literals", rel,
                       f'{base}const U: &str = "https://example.test";\nfn g() {{ let _ = {literal}; }}\nconst V: &str = "x";\n', True)
                expect(f"{rel}: `{tag}` after a glob literal", rel,
                       f'{base}const G: &str = "image/*";\nfn g() {{ let _ = {literal}; }}\nconst H: &str = "*/";\n', True)
                expect(f"{rel}: `{tag}` in a multi-line raw string", rel,
                       f'{base}const S: &str = r#"\n" {literal}\n"#;\n', False)
                # G-1 (A1..A6): a test-only attribute that is not on a module-level item hides nothing.
                for shape, prefix in [
                    ("struct field", "struct S {\n    #[cfg(test)]\n    probe: u8,\n    real: u8,\n}\n"),
                    ("enum variant", "enum E {\n    #[cfg(test)]\n    Probe,\n    Real,\n}\n"),
                    ("array element", "const A: [u8; 2] = [\n    #[cfg(test)]\n    9,\n    1,\n];\n"),
                    ("nested struct field", "mod m {\n    pub struct S {\n        #[cfg(test)]\n        probe: u8,\n    }\n}\n"),
                ]:
                    expect(f"{rel}: `{tag}` after a cfg(test) {shape}", rel,
                           f"{base}{prefix}fn g() {{ let _ = {literal}; }}\n", True)
                expect(f"{rel}: `{tag}` in the arm after a cfg(test) match arm", rel,
                       f"{base}fn g(k: u8) {{\n    match k {{\n        #[cfg(test)]\n        9 => {{}}\n        _ => {{ let _ = {literal}; }}\n    }}\n}}\n", True)
                expect(f"{rel}: `{tag}` after a cfg(test) fn parameter", rel,
                       f"{base}fn g(#[cfg(test)] probe: u8) {{ let _ = {literal}; }}\n", True)

    # One second in nanoseconds, however the literal is written (B1..B3), and the one definition.
    for literal, hit in [("1000000000", True), ("1_000_000_000u64", True), ("1e9", True), ("1E9_f64", True),
                         ("1_000_000_000.0", True), ("0x3B9A_CA00", True), ("0x3b9aca00u64", True),
                         ("1_000_000 * 1_000", True), ("1_000 * 1_000 * 1_000", True), ("10 * 100_000_000", True),
                         ("999_999_999", False), ("1_000_000", False), ("90_000 * 1_000", False), ("0x3B9A_CA01", False)]:
        expect(f"mp4.rs: `{literal}` {'is' if hit else 'is not'} one second", "arb-media/src/mp4.rs",
               f"use arb_verified::ticks as kernel;\nfn f() {{ kernel::go(); }}\nfn g(t: u128, s: u128) -> u128 {{ t * {literal} / s }}\n", hit)
    expect("mp4.rs: the NANOS_PER_SEC definition is legal", "arb-media/src/mp4.rs",
           "use arb_verified::ticks as kernel;\npub(crate) const NANOS_PER_SEC: i128 = 1_000_000_000;\nfn f() { kernel::go(); }\n", False)
    expect("mp4.rs: one second under another constant name (B2)", "arb-media/src/mp4.rs",
           "use arb_verified::ticks as kernel;\nconst NS: u128 = 1_000_000_000;\nfn f() { kernel::go(); }\n", True)

    # A different decision from the same module cannot satisfy a named entry point.
    for body, expected in [
        ("use arb_verified::coverage as c; c::\nledger_step(args)", True),
        ("use arb_verified::coverage::{ledger_step as decide}; decide(args)", True),
        ("use arb_verified::coverage::{alive_step as decide}; decide(args)", False),
        ("use arb_verified::coverage::ledger_step; other::\nledger_step(args)", False),
        ("consume(arb_verified::coverage::ledger_step)(args)", False),
    ]:
        if delegates_to_kernel(body, "coverage", entry="ledger_step") != expected:
            problems.append(f"named kernel call resolved incorrectly: {body}")

    # Exact items: the path a function is declared at, not the first `fn name` in the file.
    decl_src = ("mod decoy { fn observe() {} }\n"
                "impl<K: Ord> Ledger<K> { fn observe(&self) -> u8 { fn helper() {} 1 } }\n"
                "impl<T> From<T> for path::Wrapper<T> where T: Copy { fn from(t: T) -> Self { Self(t) } }\n"
                "trait Shape { fn area(&self) -> impl Fn(u8) -> u8; fn name() -> u8 { 1 } }\n"
                "fn free(f: impl Fn() -> u8, g: fn(u8) -> u8) -> u8 { f() }\n")
    got = [d.path for d in fn_declarations(production_tokens(decl_src))]
    want = ["decoy::observe", "Ledger::observe", "Ledger::observe::helper", "Wrapper::from", "Shape::area", "Shape::name", "free"]
    check("fn_declarations paths", got == want, got)

    entry_rel = "arb-core/src/coverage.rs"
    real_rows = REQUIRED_ENTRIES[entry_rel]
    imports = "use arb_verified::coverage;\n"

    def wrapper_file(observe_data: str, extra: str = "") -> str:
        """A coverage.rs in which every required wrapper delegates, except the given `observe_data`."""
        out = [imports, extra]
        entries: dict[str, list[str]] = {}
        for wrapper, entry in real_rows:
            entries.setdefault(wrapper, []).append(entry)
        for wrapper, names in entries.items():
            owner, _, name = wrapper.rpartition("::")
            calls = " ".join(f"coverage::{entry}();" for entry in names)
            body = observe_data if wrapper == "StreamCoverage::observe_data" else f"{{ {calls} }}"
            item = f"fn {name}() {body}"
            out.append(f"impl {owner} {{ {item} }}\n" if owner else f"{item}\n")
        return "".join(out)

    decoy = "mod decoy { use arb_verified::coverage; fn observe_data() { coverage::ledger_step(None, false, 0, 0); } }\n"
    for label, raw, violations in [
        ("every wrapper delegates", wrapper_file("{ coverage::ledger_step(); }"), False),
        ("test-only statement has no production call", wrapper_file("{ #[cfg(test)] coverage::ledger_step(); local_copy(); }"), True),
        ("production call after test-only block", wrapper_file("{ #[cfg(all(test, unix))] { probe(); } coverage::ledger_step(); }"), False),
        ("production call after test-only argument", wrapper_file("{ f(#[cfg(test)] 1, coverage::ledger_step()); }"), False),

        ("a wrapper lost its call", wrapper_file("{ local_copy(); }"), True),
        ("a wrapper calls another entry of the kernel", wrapper_file("{ coverage::alive_step(); }"), True),
        ("C1: a same-named decoy in another module delegates instead", wrapper_file("{ local_copy(); }", decoy), True),
        ("a decoy beside an intact wrapper changes nothing", wrapper_file("{ coverage::ledger_step(); }", decoy), False),
        ("a same-named free function delegates instead", wrapper_file("{ local_copy(); }", "fn observe_data() { coverage::ledger_step(); }\n"), True),
        ("a second impl of the same item does not delegate",
         wrapper_file("{ coverage::ledger_step(); }", "impl Other for StreamCoverage { fn observe_data() { local_copy(); } }\n"), True),
        ("only a nested helper makes the call", wrapper_file("{ fn _never() { coverage::ledger_step(); } local_copy(); }"), True),
        ("a nested helper beside the wrapper's own call", wrapper_file("{ fn pick() {} coverage::ledger_step(); }"), False),
        ("the call is inside a closure of the wrapper", wrapper_file("{ let go = || coverage::ledger_step(); go(); }"), False),
        ("the wrapper is only declared", wrapper_file(";"), True),
        ("the call is only in a comment", wrapper_file("{ /* coverage::ledger_step(); */ local_copy(); }"), True),
        ("the call is only in a string", wrapper_file('{ let _ = "coverage::ledger_step()"; local_copy(); }'), True),
    ]:
        got = entry_violations(entry_rel, raw)
        check(f"entry: {label}", bool(got) == violations, got)
    for rel in S2C_WRAPPERS:
        check(f"{rel}: has a required entry", bool(REQUIRED_ENTRIES.get(rel)))

    # ---- The real wrappers pass today, fail once the delegated arithmetic comes back, fail once
    # a single wrapper loses its call, and fail once every kernel call is replaced by a stand-in.
    injected = ("\nfn injected(ticks: u128, timescale: u128, i: usize, last: usize, cap: usize, span: i64, long: u32) "
                "{{ let _ = {body}; }}\n")
    attacks = {
        "arb-media/src/mp4.rs": [
            "ticks * NANOS_PER_SEC / timescale", "ticks * 1000000000 / timescale",
            "{ const NS: u128 = 1_000_000_000; ticks * NS / timescale }", "ticks * 1_000_000 * 1_000 / timescale",
            "{ let scaled = ticks * NANOS_PER_SEC; scaled / timescale }", "ticks * 10u128.pow(9) / timescale",
            "{ let s = ticks.checked_mul(NANOS_PER_SEC); s.map(|s| s / timescale) }",
            "ticks * 0x3B9A_CA00 / timescale", "(ticks as f64 * 1e9 / timescale as f64) as u128"],
        "arb-core/src/gesture.rs": [
            "(i as u128) * (last as u128)", "(i as u64) * (last as u64) / ((cap as u64) - 1)",
            "i * last / (cap.saturating_sub(1))", "((i as f64) * (last as f64) / ((cap - 1) as f64)) as usize"],
        "arbd/src/touch_calibration.rs": ["span / 2", "span >> 1", "{ let s = span; s / 2 }", "span.div_euclid(2)"],
        "arb-media/src/jpeg.rs": ["long / 2", "long >> 1", "long.div_ceil(2)"],
        "arb-storage/src/ring.rs": [
            "ticks.saturating_add(u128::from(i as u64))", "ticks + (i as u128)",
            "ticks.checked_add(u128::from(i as u64))", "ticks.wrapping_sub(i as u128)"],
    }
    for rel, (k, forbidden) in S2C_WRAPPERS.items():
        path = CRATES / rel
        if not path.is_file():
            problems.append(f"{rel}: wrapper file is missing")
            continue
        raw = path.read_text(encoding="utf-8")
        expect(f"{rel}: real wrapper", rel, raw, False)
        for pattern in forbidden:
            for literal in snippets.get(pattern, ()):
                expect(f"{rel}: real wrapper + injected `{literal.replace(chr(10), '⏎')}`", rel,
                       raw + f"\nfn injected() {{ let _ = {literal}; }}\n", True)
        for body in attacks.get(rel, ()):
            expect(f"{rel}: real wrapper + respelled `{body}` (B)", rel, raw + injected.format(body=body), True)
        toks, prod = _rs7_view(raw)
        check(f"{rel}: every required entry delegates", not entry_violations(rel, raw), entry_violations(rel, raw))
        decls = fn_declarations(toks)
        for row in REQUIRED_ENTRIES.get(rel, ()):
            wrapper, entry = row[0], row[1]
            for decl in (d for d in decls if d.path == wrapper and d.body):
                lo, hi = toks[decl.body[0]].end, toks[decl.body[1]].start
                changed = prod[:lo] + prod[lo:hi].replace(entry, "local_copy") + prod[hi:]
                if not entry_violations(rel, changed):
                    problems.append(f"{rel}: removing just {wrapper}'s call to {entry} went unnoticed")
                # C1 on the real file: a decoy that still calls the entry does not stand in for it.
                name = wrapper.rpartition("::")[2]
                decoy_mod = f"mod decoy {{ fn {name}() {{ arb_verified::{row[2] if len(row) > 2 else k}::{entry}(); }} }}\n"
                if not entry_violations(rel, decoy_mod + changed):
                    problems.append(f"{rel}: a decoy `fn {name}` satisfied the entry check for {wrapper}")
        modules, functions = kernel_bindings(prod, k)
        names = sorted(modules | functions)
        stripped = prod
        for name in names:
            stripped = re.sub(rf"(?<![\w:.]){name}(\s*::\s*[a-z_]\w*)?(\s*(?:::\s*<[^>]*>\s*)?\()", r"local_copy\2", stripped)
        stripped = re.sub(rf"\barb_verified\s*::\s*{k}\s*::\s*[a-z_]\w*", "local_copy", stripped)
        if not rs7_violations(rel, stripped):
            problems.append(f"{rel}: real wrapper with every kernel call replaced still passes RS-7")
        # C2: the whole file replaced by hand-rolled logic and one dead kernel call.
        fake = (f"fn decide(a: u64, b: u64) -> u64 {{ a.saturating_sub(b) }}\n"
                f"#[allow(dead_code)] fn _keepalive() {{ let _ = arb_verified::{k}::anything(); }}\n")
        check(f"{rel}: C2 hand-rolled file with one dead kernel call (allowed dead code)", bool(rs7_violations(rel, fake)))
        check(f"{rel}: C2 hand-rolled file with one dead kernel call (missing wrappers)",
              bool(entry_violations(rel, fake.replace("#[allow(dead_code)] ", ""))))

    # ---- RS-1 / RS-2 / RS-3 / RS-4 / RS-6 on tokens (D1..D23) ----
    rename = "fn f() {\n    std::fs::rename(a, b);\n}\n"
    for label, rel, raw, rule in [
        ("control: fs::rename", "arbd/src/x.rs", rename, "RS-4"),
        ("the OS layer may rename", "arb-os/src/fs.rs", rename, None),
        ("D1: `/*` in a string literal is not a comment", "arbd/src/x.rs",
         'const GLOB: &str = "image/*";\n' + rename + 'const G2: &str = "*/";\n', "RS-4"),
        ("D2: `//` in a string on the same line", "arbd/src/x.rs", 'fn f() { let u = "http://x"; std::fs::rename(a, b); }\n', "RS-4"),
        ("D3: a cfg(test) struct field hides nothing", "arbd/src/x.rs", "struct S {\n    #[cfg(test)]\n    probe: u8,\n}\n" + rename, "RS-4"),
        ("D4: a cfg(test) enum variant hides nothing", "arbd/src/x.rs", "enum E {\n    #[cfg(test)]\n    Probe,\n}\n" + rename, "RS-4"),
        ("D5: imported rename", "arbd/src/x.rs", "use std::fs::rename;\nfn f() {\n    rename(a, b);\n}\n", "RS-4"),
        ("D5: imported and renamed rename", "arbd/src/x.rs", "use std::fs::rename as mv;\nfn f() { mv(a, b); }\n", "RS-4"),
        ("D5: grouped import of rename", "arbd/src/x.rs", "use std::fs::{self, File, rename};\n", "RS-4"),
        ("D5: glob import of fs", "arbd/src/x.rs", "use std::fs::*;\nfn f() { rename(a, b); }\n", "RS-4"),
        ("D6: module alias", "arbd/src/x.rs", "use std::fs as sfs;\nfn f() {\n    sfs::rename(a, b);\n}\n", "RS-4"),
        ("D6: grouped module alias", "arbd/src/x.rs", "use std::{fs as disk, io};\nfn f() { disk::rename(a, b); }\n", "RS-4"),
        ("tokio fs::rename", "arbd/src/x.rs", "async fn f() { tokio::fs::rename(a, b).await; }\n", "RS-4"),
        ("rename split over lines", "arbd/src/x.rs", "fn f() {\n    std::fs\n        ::rename(a, b);\n}\n", "RS-4"),
        ("rename in a test module", "arbd/src/x.rs", "#[cfg(test)]\nmod tests { fn t() { std::fs::rename(a, b); } }\n", None),
        ("rename in a comment and a string", "arbd/src/x.rs", '// std::fs::rename(a, b)\nconst S: &str = "fs::rename(a, b)";\n', None),
        ("a method named rename", "arbd/src/x.rs", "fn f(x: X) { x.rename(a, b); arb_os::fs::replace_file(a, b); }\n", None),

        ("D7: cfg(target_os)", "arbd/src/x.rs", '#[cfg(target_os = "macos")]\nfn f() {}\n', "RS-2"),
        ("D7: cfg(target_os) in the OS layer", "arb-os/src/x.rs", '#[cfg(target_os = "macos")]\nfn f() {}\n', None),
        ("D7: cfg(target_os) in the codec boundary", "arb-media/src/codec/x.rs", '#[cfg(target_os = "macos")]\nfn f() {}\n', None),
        ("D7: cfg(target_os) in the pure core", "arb-core/src/x.rs", '#[cfg(target_os = "macos")]\nfn f() {}\n', "RS-1"),
        ("D8: run-time std::env::consts::OS", "arbd/src/x.rs", 'fn f() { if std::env::consts::OS == "windows" { a() } else { b() } }\n', "RS-2"),
        ("D8: imported consts::OS", "arbd/src/x.rs", 'use std::env::consts::{ARCH, OS};\nfn f() { if OS == "windows" { a() } }\n', "RS-2"),
        ("D8: consts module then OS", "arbd/src/x.rs", 'use std::env::consts;\nfn f() -> bool { consts::FAMILY == "unix" }\n', "RS-2"),
        ("D9: cfg(target_vendor)", "arbd/src/x.rs", '#[cfg(target_vendor = "apple")]\nfn f() {}\n', "RS-2"),
        ("D10: cfg(target_env)", "arbd/src/x.rs", '#[cfg(target_env = "msvc")]\nfn f() {}\n', "RS-2"),
        ("D11: cfg!(debug_assertions) is not an OS branch", "arbd/src/x.rs", "fn f() { if cfg!(debug_assertions) {} }\n", None),
        ("D12: std::os import", "arbd/src/x.rs", "use std::os::unix::fs::PermissionsExt;\n", "RS-2"),
        ("D12: std::os path", "arbd/src/x.rs", "fn f(m: M) -> u32 { std::os::unix::fs::MetadataExt::mode(&m) }\n", "RS-2"),
        ("D13: an OS alias a build script sets", "arbd/src/x.rs", "#[cfg(arb_macos)]\nfn f() {}\n", "RS-2"),
        ("cfg(unix) inside any()", "arbd/src/x.rs", '#[cfg(any(feature = "x", unix))]\nfn f() {}\n', "RS-2"),
        ("cfg!(windows)", "arbd/src/x.rs", "fn f() -> bool { cfg!(windows) }\n", "RS-2"),
        ("cfg_attr(windows, ..)", "arbd/src/x.rs", '#[cfg_attr(windows, path = "w.rs")]\nmod imp;\n', "RS-2"),
        ("cfg over several lines", "arbd/src/x.rs", '#[cfg(\n    not(\n        target_os = "linux"\n    )\n)]\nfn f() {}\n', "RS-2"),
        ("cfg(feature) and cfg(not(test))", "arbd/src/x.rs", '#[cfg(feature = "native-tray")]\nfn f() {}\n#[cfg(not(test))]\nfn g() {}\n', None),
        ("cfg_attr(not(test), deny(..))", "arbd/src/x.rs", "#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]\n", None),
        ("OS words in a string and a comment", "arbd/src/x.rs", '// #[cfg(target_os = "macos")]\nconst S: &str = "cfg(windows) std::os";\n', None),

        ("D14: allow(unsafe_code)", "arb-media/src/x.rs", "#[allow(unsafe_code)]\nunsafe fn f() {}\n", "RS-3"),
        ("D15: allow(dead_code, unsafe_code)", "arb-media/src/x.rs", "#[allow(dead_code, unsafe_code)]\nunsafe fn f() {}\n", "RS-3"),
        ("D16: expect(unsafe_code)", "arb-media/src/x.rs", "#[expect(unsafe_code)]\nunsafe fn f() {}\n", "RS-3"),
        ("multi-line inner allow with a reason", "arb-tray/src/x.rs",
         '#![allow(\n    unsafe_code,\n    reason = "FFI"\n)]\npub fn f(p: *const u8) -> u8 { unsafe { *p } }\n', "RS-3"),
        ("allow through cfg_attr", "arb-media/src/x.rs", '#[cfg_attr(feature = "x", allow(unsafe_code))]\nunsafe fn f() {}\n', "RS-3"),
        ("allow in the FFI boundary", "arb-media/src/codec/videotoolbox_backend.rs", "#![allow(unsafe_code)]\n", None),
        ("deny(unsafe_code) is not an allowance", "arb-media/src/x.rs", "#![deny(unsafe_code)]\n", None),
        ("allow(unsafe_code) in a comment and a string", "arb-media/src/x.rs",
         '// #[allow(unsafe_code)]\nconst S: &str = "#[allow(unsafe_code)]";\n', None),

        ("D17: control DaemonError::NotFound(", "arbd/src/x.rs", "fn f() { Err(DaemonError::NotFound(x)) }\n", "RS-6"),
        ("D18: imported variant", "arbd/src/x.rs", "use crate::DaemonError::NotFound;\nfn f() { Err(NotFound(x)) }\n", "RS-6"),
        ("D18: glob import of the variants", "arbd/src/x.rs", "use crate::error::DaemonError::*;\nfn f() { Err(NotFound(x)) }\n", "RS-6"),
        ("D19: Self::NotFound( in impl DaemonError", "arbd/src/x.rs", "impl DaemonError { fn nf(x: String) -> Self { Self::NotFound(x) } }\n", "RS-6"),
        ("D20: type alias", "arbd/src/x.rs", "use crate::DaemonError as E;\nfn f() { Err(E::NotFound(x)) }\n", "RS-6"),
        ("NotFound( split over lines", "arbd/src/x.rs", "fn f() {\n    Err(DaemonError::\n        NotFound(x))\n}\n", "RS-6"),
        ("the typed constructor", "arbd/src/x.rs", "fn f() { Err(DaemonError::not_found(Entity::Bundle, id)) }\n", None),
        ("another error's NotFound", "arbd/src/x.rs", "fn f() { Err(MediaError::NotFound(x)) }\nimpl Other { fn g() -> Self { Self::NotFound(1) } }\n", None),
        ("NotFound( in a test, a comment and a string", "arbd/src/x.rs",
         '#[cfg(test)]\nmod tests { fn t() { DaemonError::NotFound(x); } }\n// DaemonError::NotFound(x)\nconst S: &str = "DaemonError::NotFound(x)";\n', None),

        ("D21: use std::fs", "arb-core/src/x.rs", "use std::fs;\n", "RS-1"),
        ("D22: grouped use std::{fs, net}", "arb-core/src/x.rs", "use std::{fs, net};\nfn f() { fs::read(p); }\n", "RS-1"),
        ("D22: nested group", "arb-core/src/x.rs", "use std::{collections::BTreeMap, process::{Command, Stdio}};\n", "RS-1"),
        ("D23: std::env::var", "arb-core/src/x.rs", 'fn f() { std::env::var("X"); }\n', "RS-1"),
        ("D23: std::io::stdin", "arb-core/src/x.rs", "fn f() { std::io::stdin(); }\n", "RS-1"),
        ("D23: std::time::UNIX_EPOCH", "arb-core/src/x.rs", "fn f() { let _ = std::time::UNIX_EPOCH; }\n", "RS-1"),
        ("imported Instant", "arb-core/src/x.rs", "use std::time::{Duration, Instant};\n", "RS-1"),
        ("imported stdout", "arb-core/src/x.rs", "use std::io::{self, stdout};\n", "RS-1"),
        ("std::thread path", "arb-verified/src/x.rs", "fn f() { std::thread::sleep(d); }\n", "RS-1"),
        ("glob import of std", "arb-core/src/x.rs", "use std::*;\n", "RS-1"),
        ("pure imports", "arb-core/src/x.rs", "use std::time::Duration;\nuse std::io::Read;\nuse std::collections::BTreeMap;\n", None),
        ("impure names in a test, a comment and a string", "arb-core/src/x.rs",
         '#[cfg(test)]\nmod tests { use std::fs; }\n// std::env::var\nconst S: &str = "std::fs SystemTime";\n', None),
        ("the same imports outside the pure crates", "arbd/src/x.rs", "use std::{fs, net};\nuse std::time::Instant;\n", None),
    ]:
        expect_rule(f"{label} ({rel})", rel, raw, rule)

    # RS-3 is not vacuous: the detector sees the repository's own FFI headers, and the same header
    # in any other file of a deny(unsafe_code) crate is a violation.
    for rel in sorted(UNSAFE_ALLOW_FILES):
        raw = (CRATES / rel).read_text(encoding="utf-8")
        toks = production_tokens(raw)
        check(f"RS-3: the allowance in {rel} is visible", bool(unsafe_allow_hits(toks)))
        header = next((raw[toks[i].start:toks[span[1]].end] for i in range(len(toks))
                       if (span := attr_span(toks, i))
                       and _lint_levels(toks[span[0] + 1:span[1]], ("unsafe_code",)) & {"allow", "expect"}), "")
        crate = rel.split("/", 1)[0]
        expect_rule(f"RS-3: the allowance of {rel} transplanted into another file", f"{crate}/src/transplanted.rs",
                    header + "\npub fn f(p: *const u8) -> u8 { unsafe { *p } }\n", "RS-3")
    for label, src, level, held in [
        ("forbid at the root", "#![forbid(unsafe_code)]\n", "forbid", True),
        ("forbid over several lines", "#![forbid(\n    unsafe_code\n)]\n", "forbid", True),
        ("forbid beside another lint", "#![forbid(missing_docs, unsafe_code)]\n", "forbid", True),
        ("deny at the root", "#![deny(unsafe_code)]\n", "deny", True),
        ("deny is not forbid", "#![deny(unsafe_code)]\n", "forbid", False),
        ("forbid only under cfg_attr", "#![cfg_attr(test, forbid(unsafe_code))]\n", "forbid", False),
        ("forbid in a comment", "// #![forbid(unsafe_code)]\n", "forbid", False),
        ("forbid in a string", 'const S: &str = "#![forbid(unsafe_code)]";\n', "forbid", False),
        ("forbid on one item only", "#[forbid(unsafe_code)]\nmod m {}\n", "forbid", False),
        ("forbid of another lint", "#![forbid(unsafe_op_in_unsafe_fn)]\n", "forbid", False),
    ]:
        check(f"RS-3 root: {label}", (level in root_lint_level(production_tokens(src), ("unsafe_code",))) == held)
    guard = "#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]\n"
    for label, src, held in [
        ("the guard", guard, True),
        ("the guard over several lines", "#![cfg_attr(\n    not(test),\n    deny(clippy::expect_used, clippy::unwrap_used)\n)]\n", True),
        ("only unwrap_used", "#![cfg_attr(not(test), deny(clippy::unwrap_used))]\n", False),
        ("warn instead of deny", guard.replace("deny", "warn"), False),
        ("under another predicate", guard.replace("not(test)", 'feature = "strict"'), False),
        ("in a comment", "// " + guard, False),
        ("on an item", guard.replace("#!", "#") + "mod m {}\n", False),
    ]:
        check(f"RS-5 unwrap guard: {label}", has_unwrap_guard(production_tokens(src)) == held)

    # ---- RS-5: the RPC classification is exhaustive (G-5) ----
    dispatch = ('impl Server {\n    fn dispatch(&self, method: &str, params: Value) -> R {\n'
                '        if method == "system.shutdown_for_handover" { return self.handover(params); }\n'
                '        match method {\n'
                '            "system.hello" => self.hello(),\n'
                '            "export.share_mp4" => self.share(params),\n'
                '            "bundle.gc" | "bundle.forget" => self.catalog(method, params),\n'
                '            other => Err(unknown(other, "see bundle.list")),\n'
                '        }\n    }\n'
                '    fn other(&self) { let _ = "capture.start"; }\n}\n')
    got = dispatched_methods(production_tokens(dispatch))
    check("RS-5: dispatch arms, alternatives, digits and `method ==` comparisons are all seen",
          got == {"system.shutdown_for_handover", "system.hello", "export.share_mp4", "bundle.gc", "bundle.forget"}, sorted(got))
    check("RS-5: a test-only dispatch arm is not a method",
          "debug.crash" not in dispatched_methods(production_tokens(
              dispatch + '#[cfg(test)]\nfn dispatch(method: &str) { match method { "debug.crash" => {} _ => {} } }\n')))
    mcp_surface = {m for m, s in RPC_SURFACE.items() if s == "mcp"}
    every = set(RPC_SURFACE)
    for label, dispatched, mcp, tray, clients, needle in [
        ("the classification as it stands", every, mcp_surface, set(TRAY_RPC), every, None),
        ("a new RPC nobody classified", every | {"bundle.shred"}, mcp_surface, set(TRAY_RPC), every | {"bundle.shred"}, "`bundle.shred` is not classified"),
        ("a classified RPC arbd no longer dispatches", every - {"bundle.gc"}, mcp_surface, set(TRAY_RPC), every - {"bundle.gc"}, "`bundle.gc`, which arbd does not dispatch"),
        ("MCP calls a human RPC", every, mcp_surface | {"capture.start"}, set(TRAY_RPC), every, "MCP calls `capture.start` (human)"),
        ("MCP calls a viewer RPC", every, mcp_surface | {"bundle.open"}, set(TRAY_RPC), every, "MCP calls `bundle.open` (viewer)"),
        ("MCP calls the handover shutdown", every, mcp_surface | {"system.shutdown_for_handover"}, set(TRAY_RPC), every, "MCP calls `system.shutdown_for_handover` (human)"),
        ("MCP calls an RPC nobody classified", every | {"bundle.shred"}, mcp_surface | {"bundle.shred"}, set(TRAY_RPC), every | {"bundle.shred"}, "MCP calls `bundle.shred` (unclassified)"),
        ("an `mcp` row MCP stopped calling", every, mcp_surface - {"timeline.crashes"}, set(TRAY_RPC), every, "marks `timeline.crashes` as `mcp`"),
        ("the tray calls an RPC it is not listed for", every, mcp_surface, set(TRAY_RPC) | {"bundle.gc"}, every, "arb-tray calls `bundle.gc`"),
        ("a tray row the tray stopped calling", every, mcp_surface, set(TRAY_RPC) - {"capture.stop"}, every, "TRAY_RPC lists `capture.stop`"),
        ("an RPC without any caller", every, mcp_surface, set(TRAY_RPC), every - {"media.scrub"}, "`media.scrub` has no GUI"),
        ("a client calls an RPC arbd does not dispatch", every, mcp_surface, set(TRAY_RPC), every | {"bundle.shred"}, "client calls `bundle.shred`"),
    ]:
        got = rpc_surface_violations(dispatched, mcp, tray, clients)
        ok = not got if needle is None else any(needle in msg for msg in got)
        check(f"RS-5: {label}", ok, got)
    check("RS-5: every tray row is a classified RPC", TRAY_RPC <= every, sorted(TRAY_RPC - every))
    check("RS-5: every surface is one of mcp / human / viewer", set(RPC_SURFACE.values()) == {"mcp", "human", "viewer"})
    rows = [m for group in _RPC_SURFACE_ROWS.values() for m in group]
    check("RS-5: no RPC is classified twice", len(rows) == len(set(rows)), sorted(m for m in set(rows) if rows.count(m) > 1))
    for label, src, hit in [
        ("the auto-start connect", "fn c(p: &ArbPaths) { RpcClient::connect(p, mode); }\n", True),
        ("an auto-start mode", "fn c() -> AutoStartMode { AutoStartMode::Enabled }\n", True),
        ("spawning the daemon", "fn c(p: &ArbPaths) { arb_os::rpc::spawn_daemon_process(p); }\n", True),
        ("waiting for a daemon it started", "use arb_os::rpc::wait_for_daemon;\nfn c() {}\n", True),
        ("stopping the daemon", "fn c(p: &ArbPaths) { arb_os::rpc::stop_daemon(p); }\n", True),
        ("clearing the recorded stop", "fn c(p: &ArbPaths) { rpc::clear_user_stop(p); }\n", True),
        ("recording a stop", "fn c(p: &ArbPaths) { rpc::record_user_stop(p); }\n", True),
        ("connect split over lines", "fn c(p: &ArbPaths) {\n    RpcClient::\n        connect(p, mode);\n}\n", True),
        ("the plain endpoint connect", "fn c(e: &Endpoint) { RpcClient::connect_endpoint(e); client.verify_hello(); }\n", False),
        ("reading whether the user stopped it", "fn c(p: &ArbPaths) -> bool { arb_os::rpc::user_stopped(p) }\n", False),
        ("lifecycle names in a test, a comment and a string",
         '#[cfg(test)]\nmod tests { fn t() { RpcClient::connect(p, AutoStartMode::Enabled); } }\n// stop_daemon\nconst S: &str = "AutoStartMode";\n', False),
    ]:
        check(f"RS-5 (L-2): MCP source with {label}", bool(mcp_lifecycle_hits(production_tokens(src))) == hit)
    # The live dispatch table: every string arm is visible to RS-5 and every method is classified.
    live = production_tokens((CRATES / "arbd/src/lib.rs").read_text(encoding="utf-8"))
    live_methods = dispatched_methods(live)
    check("RS-5: the live dispatch table is found", len(live_methods) >= 40, len(live_methods))
    check("RS-5: every live RPC is classified and every row is live", live_methods == every,
          sorted(live_methods ^ every))
    check("RS-5: RPC names with digits are seen", "export.share_mp4" in live_methods)

    for p in problems:
        print(f"check-architecture self-test: {p}", file=sys.stderr)
    if problems:
        print(f"check-architecture self-test: FAILED ({len(problems)} case(s))", file=sys.stderr)
        return 1
    print("check-architecture self-test: OK (RS-1..RS-7)")
    return 0


def rs1_dag() -> None:
    meta = json.loads(subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--no-deps",
         "--manifest-path", str(CORE / "Cargo.toml")],
        check=True, capture_output=True, text=True, encoding="utf-8").stdout)
    deps = {p["name"]: {d["name"] for d in p["dependencies"] if d["kind"] is None}
            for p in meta["packages"]}
    extra = deps.get("arb-core", set()) - {"arb-verified", "serde", "serde_json", "thiserror"}
    if extra:
        fail("RS-1", f"arb-core has non-pure normal deps {sorted(extra)}")
    # arb-verified is the bottom-most layer: pure Verus kernels that depend on vstd only.
    extra = deps.get("arb-verified", set()) - {"vstd"}
    if extra:
        fail("RS-1", f"arb-verified has normal deps {sorted(extra)} (only vstd is allowed)")
    above = {name for name, d in deps.items() if name != "arb-verified" and "arb-verified" in d}
    bad = above - VERIFIED_CONSUMERS
    if bad:
        fail("RS-1", f"arb-verified is consumed by {sorted(bad)}; only {', '.join(sorted(VERIFIED_CONSUMERS))} may")
    for front in ("arb-cli", "arb-tray"):
        bad = deps.get(front, set()) & {"arbd", "arb-storage", "arb-media", "arb-adb"}
        if bad:
            fail("RS-1", f"{front} depends on engine crates {sorted(bad)} (must go through arbd IPC)")
    lateral = {"arb-storage", "arb-media", "arb-adb"}
    for c in lateral:
        bad = deps.get(c, set()) & (lateral - {c})
        if bad:
            fail("RS-1", f"lateral dependency {c} -> {sorted(bad)}")


def check_file(rel: str, raw: str) -> list[tuple[str, int, str]]:
    """RS-1..RS-4 and RS-6 for one production file: (rule, line, message) rows."""
    crate = rel.split("/", 1)[0]
    toks = production_tokens(raw)
    out: list[tuple[str, int, str]] = []
    if crate in {"arb-core", "arb-verified"}:
        out += [("RS-1", n, f"{crate} must stay pure: {what}") for n, what in purity_hits(toks) + os_hits(toks)]
    elif crate == "arb-os":
        code = text_view(raw, toks, literals=False)
        allowed = rel == "arb-os/src/shm.rs"
        stripped = re.sub(r"\barb_verified\s*::\s*shm\b", "", code) if allowed else code
        if re.search(r"\barb_verified\b", stripped):
            out.append(("RS-1", 1, "arb-os may only consume arb_verified::shm in shm.rs"))
    elif not rel.startswith(OS_CFG_ALLOWED_PREFIXES):
        out += [("RS-2", n, f"OS branch outside arb-os / codec / native tray: {what}") for n, what in os_hits(toks)]
    if crate in DENY_UNSAFE and rel not in UNSAFE_ALLOW_FILES:
        out += [("RS-3", n, f"{what} outside the FFI boundary") for n, what in unsafe_allow_hits(toks)]
    if rel not in RENAME_ALLOWED:
        out += [("RS-4", n, f"use arb_os::fs::{{replace_file,rename_no_replace}}: {what}") for n, what in rename_hits(toks)]
    out += [("RS-6", n, f"classify missing entities with a typed NotFound: {what}")
            for n, what in untyped_not_found_hits(toks)]
    return out


def rpc_surface_violations(dispatched: set[str], mcp: set[str], tray: set[str], clients: set[str]) -> list[str]:
    """RS-5: the classification is exhaustive and every surface stays inside its part of it."""
    out: list[str] = []
    for method in sorted(dispatched - set(RPC_SURFACE)):
        out.append(f"arbd RPC `{method}` is not classified in RPC_SURFACE (mcp / human / viewer)")
    for method in sorted(set(RPC_SURFACE) - dispatched):
        out.append(f"RPC_SURFACE lists `{method}`, which arbd does not dispatch")
    allowed = {m for m, surface in RPC_SURFACE.items() if surface == "mcp"}
    for method in sorted(mcp - allowed):
        out.append(f"MCP calls `{method}` ({RPC_SURFACE.get(method, 'unclassified')}); MCP may call only the `mcp` surface")
    for method in sorted(allowed - mcp):
        out.append(f"RPC_SURFACE marks `{method}` as `mcp`, but MCP does not call it")
    for method in sorted(tray - TRAY_RPC):
        out.append(f"arb-tray calls `{method}`, which TRAY_RPC does not list")
    for method in sorted(TRAY_RPC - tray):
        out.append(f"TRAY_RPC lists `{method}`, but arb-tray does not call it")
    for method in sorted(dispatched - clients):
        out.append(f"arbd RPC `{method}` has no GUI (ArbdRpcClient) / CLI / MCP / tray caller")
    for method in sorted(clients - dispatched):
        out.append(f"client calls `{method}` which arbd does not dispatch")
    return out


def _crate_sources(crate: str, *, under: str = "") -> list[tuple[str, list[Tok]]]:
    root = CRATES / crate / "src"
    out = []
    for path in sorted(root.rglob("*.rs")):
        rel = path.relative_to(root).as_posix()
        if path.name.endswith("tests.rs") or "/tests/" in f"/{rel}" or (under and not (rel == f"{under}.rs" or rel.startswith(f"{under}/"))):
            continue
        out.append((f"{crate}/src/{rel}", production_tokens(path.read_text(encoding="utf-8"))))
    return out


def rs3_roots_and_allowlist() -> None:
    for level, table in (("forbid", FORBID_UNSAFE), ("deny", DENY_UNSAFE)):
        for crate, roots in table.items():
            for root in roots:
                toks = production_tokens((CRATES / crate / "src" / root).read_text(encoding="utf-8"))
                if level not in root_lint_level(toks, ("unsafe_code",)):
                    fail("RS-3", f"{crate}/src/{root} lacks #![{level}(unsafe_code)]")
    for rel in sorted(UNSAFE_ALLOW_FILES):
        path = CRATES / rel
        if not path.is_file() or not unsafe_allow_hits(production_tokens(path.read_text(encoding="utf-8"))):
            fail("RS-3", f"{rel} is allow-listed for unsafe_code but does not allow it; drop the stale entry")


def rs5_rpc_surfaces() -> int:
    dispatched = dispatched_methods(production_tokens((CRATES / "arbd/src/lib.rs").read_text(encoding="utf-8")))
    if not dispatched:
        fail("RS-5", "could not locate arbd dispatch table in arbd/src/lib.rs")
        return 0
    namespaces = {m.split(".", 1)[0] for m in dispatched}

    def named(toks: list[Tok]) -> set[str]:
        return {m for m in rpc_literals(toks) if m.split(".", 1)[0] in namespaces} - CLIENT_NON_RPC

    mcp_sources = _crate_sources("arb-cli", under="mcp")
    mcp = set().union(*(named(toks) for _, toks in mcp_sources))
    for rel, toks in mcp_sources:
        for n, what in mcp_lifecycle_hits(toks):
            fail("RS-5", f"{rel}:{n}: MCP never starts or stops arbd: {what}")
    tray = set().union(*(named(toks) for _, toks in _crate_sources("arb-tray")))
    clients = mcp | tray
    for crate in ("arb-cli", "arb-os"):
        clients |= set().union(*(named(toks) for _, toks in _crate_sources(crate)))
    kotlin_rpc = re.compile(r'"((?:' + "|".join(sorted(namespaces)) + r')\.[a-z][a-z_0-9]*)"')
    gui: set[str] = set()
    for kt in (REPO / "ide-plugin").glob("**/src/main/kotlin/**/*.kt"):
        gui |= set(kotlin_rpc.findall(kt.read_text(encoding="utf-8")))
    clients |= gui - CLIENT_NON_RPC
    for msg in rpc_surface_violations(dispatched, mcp, tray, clients):
        fail("RS-5", msg)
    # The catalog reconciliation and purge operations are required on the GUI and CLI surfaces.
    cli_main = named(production_tokens((CRATES / "arb-cli/src/main.rs").read_text(encoding="utf-8")))
    rpc_client = set(kotlin_rpc.findall(
        next((REPO / "ide-plugin").rglob("src/main/kotlin/**/ArbdRpcClient.kt")).read_text(encoding="utf-8")))
    for name, calls in (("ArbdRpcClient.kt", rpc_client), ("arb-cli main.rs", cli_main)):
        for method in sorted({"bundle.gc", "bundle.forget"} - calls):
            fail("RS-5", f"{name} lacks catalog RPC `{method}`")
    return len(dispatched)


def main() -> int:
    if "--self-test" in sys.argv[1:]:
        return self_test()
    rs1_dag()
    rs7_wrappers()
    for rel, raw in production_sources():
        try:
            rows = check_file(rel, raw)
        except LexError as e:
            fail("RS-1", f"{rel}: not lexable Rust: {e}")
            continue
        for rule, n, msg in rows:
            fail(rule, f"{rel}:{n}: {msg}")
    rs3_roots_and_allowlist()
    for crate in LIB_CRATES:
        toks = production_tokens((CRATES / crate / "src" / "lib.rs").read_text(encoding="utf-8"))
        if not has_unwrap_guard(toks):
            fail("RS-5", f"{crate}/src/lib.rs lacks "
                         "`#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]`")
    rpc_count = rs5_rpc_surfaces()

    if failures:
        for f in failures:
            print(f"check-architecture: {f}", file=sys.stderr)
        print(f"check-architecture: FAILED ({len(failures)} violation(s))", file=sys.stderr)
        return 1
    print(f"check-architecture: OK (RS-1..RS-7; {rpc_count} RPC methods classified and in parity)")
    return 0


if __name__ == "__main__":
    sys.exit(main())

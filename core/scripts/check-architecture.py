#!/usr/bin/env python3
"""Layer-4 PDD Rust structural guards (RS-1..RS-7).

Pure stdlib + `cargo metadata`. Scans non-test production Rust only: `#[cfg(test)]` /
`#[cfg(kani)]` items and `*tests.rs` files are stripped before matching.

`--self-test` proves RS-7 (S2C wrapper purity) on synthetic sources and on the real wrappers
with an injected regression, without touching the working tree.
"""

from __future__ import annotations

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
# RPCs intentionally not exposed to GUI/CLI/MCP clients (none today; add with a reason).
RPC_EXCLUDED: dict[str, str] = {}
# Strings in client sources that look like RPC names but are not.
CLIENT_NON_RPC = {"timeline.sqlite"}
# Shared state that only the human surfaces (IDE, arb-tray, arb-cli) change. MCP must never call
# these, so an agent and a human on the same arbd never interfere (Item #21, RS-5).
HUMAN_MANAGED_RPC = {
    "capture.start", "capture.stop", "config.update", "bundle.trash", "bundle.restore",
    "bundle.gc", "bundle.forget", "save.list_jobs", "save.retry", "save.retarget", "save.discard",
}

# RS-7 (X1 seam, docs/proofs/tcb-axioms.md): production wrappers that delegate their decision or
# accounting arithmetic to the Verus-verified `arb-verified` kernel. Each must still call its kernel
# (a comment does not count) and must not grow a hand-rolled copy of the delegated arithmetic.
# rel path -> (kernel module, forbidden production patterns)
RING_ARITHMETIC = (r"\bsaturating_(?:add|sub)\s*\(\s*u128\s*::\s*from\b", r"\bhost_free_bytes\s*\.\s*saturating_sub\s*\(")
# Scaling by one second and then dividing, however it is spelled: `x * N /`, `(x * N) /`,
# `x.saturating_mul(N) /`, `N * x /`, a method division, an `as` cast or a literal suffix.
# The MP4 read path delegates tick-to-ns conversion. Its save path also delegates rounding packet PTS.
_NS_LITERAL = r"1_000_000_000(?:_?[iu](?:64|128))?"
_NS = rf"(?:NANOS_PER_SEC(?:\s+as\s+[iu]\d+)?|{_NS_LITERAL})"
_DIVIDE = r"(?:/|\.\s*(?:div_euclid|div_floor|div_ceil|checked_div|wrapping_div|saturating_div)\s*\()"
TICK_ARITHMETIC = (rf"(?:\*\s*{_NS}\s*\)?|\b{_NS}\s*\)|\b{_NS_LITERAL})\s*{_DIVIDE}",
                   rf"\b{_NS}\s*\*[^;]*?{_DIVIDE}")
# The K3 mapping owns the device-clock search. K22's separate boottime search and offset
# comparison are scoped out below. The epoch's mutable state is private to arb-verified.
# Direct subtraction of raw readings can be written with widening conversions, casts,
# parentheses, or an integer method. Match the two fields, not the local variable names.
def clock_difference(left: str, right: str) -> str:
    return (rf"\.\s*{left}\b[\s)]*(?:as\s+[iu]\d+[\s)]*)?"
            rf"(?:-|\.\s*(?:(?:checked|wrapping|saturating|strict)_)?sub\s*\()[^;{{}}]*?\.\s*{right}\b")


CLOCK_ARITHMETIC = (
    r"(?:\.|::)\s*sleep_offset_ns\s*\(",
    r"(?:\.|::)\s*wall_offset_ns\s*\(",
    r"\b(?:partition_point|binary_search\w*)\s*\(",
    clock_difference("boottime_ns", "monotonic_ns"),
    clock_difference("realtime_ns", "boottime_ns"),
)
# Keep the widened stride out of gesture.rs, even if the product and quotient are split,
# parenthesized, or spelled with integer methods. Unrelated floating-point scaling is legal.
_WIDE = r"(?:\bas\s+u128\b|\bu128\s*::\s*(?:from|try_from)\s*\()"
_MUL = r"(?:\*|\.\s*(?:(?:checked|wrapping|saturating|strict)_)?mul\s*\()"
STRIDE_ARITHMETIC = (
    rf"\bas\s+u128\b[\s)]*{_DIVIDE}",
    rf"(?:{_WIDE}[^;{{}}]*?{_MUL}|{_MUL}[^;{{}}]*?{_WIDE})",
    r"(?:/|\.\s*(?:(?:checked|wrapping|saturating|strict)_)?div\w*\s*\()\s*\(*\s*cap\s*-\s*1\b",
)
# The wrapper supplies keys and scratch storage. Last-frame search, interval growth,
# gap checks, reservation and spacing belong to the verified kernels. The rules name what a
# decision reads or writes, not one spelling of it: an operator, an integer method, another
# operand order, parentheses, a cast or a line break all match.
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


def ordered(left: str, right: str) -> str:
    """`left` ordered against `right` by an operator or a comparison method."""
    return (rf"\b{left}\b{_CLOSE}(?:{_ORDER}\s*|\.\s*{_ORDER_FN}\s*\(\s*){_OPEN}{_WIDEN}{_OPEN}{right}\b(?!\s*:)")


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

# A wrapper may have multiple decisions, and one remaining call must not mask another.
REQUIRED_ENTRIES = {
    "arb-core/src/time.rs": (
        ("ingest_device_triple", "ingest_epoch"),
        ("bound_live_history", "bound_epoch_history"),
        ("map_monotonic_in_epoch", "map_monotonic"),
        ("map_logcat_wall_in_epoch", "map_logcat_wall"),
        ("best_sync_probe_offset", "prefer_probe"),
    ),
    "arb-core/src/gesture.rs": (("decimate", "decimate_indices"),),
    "arb-core/src/coverage.rs": (
        ("contains_span", "contains_span"),
        ("observe_data", "ledger_step"),
        ("observe_alive", "alive_step"),
        ("current_at", "fresh_at"),
        ("select_carry_in", "latest_before"),
        ("select_carry_in", "spans_cover"),
        ("coverage_duration_in_window", "covered_in_window"),
        ("coverage_duration_for_key", "covered_in_window"),
    ),
    "arb-os/src/shm.rs": (("compute_layout", "layout"), ("required_buffer_bytes", "buffer_bytes")),
    "arb-media/src/mp4.rs": (
        ("ticks_to_ns_signed", "ticks_to_ns_signed"), ("ticks_to_ns_unsigned", "ticks_to_ns_unsigned"),
        ("mux_raw_h264_to_mp4_with_last_duration", "quantize_save_pts"),
    ),
    "arb-media/src/contact_sheet.rs": (("visit_contact_sheet_indices", "select_slots"),),
}

S2C_WRAPPERS: dict[str, tuple[str, tuple[str, ...]]] = {
    "arb-storage/src/ring.rs": ("ring", RING_ARITHMETIC),
    "arb-core/src/state.rs": ("ring", (RING_ARITHMETIC[1],)),
    "arb-core/src/selection.rs": ("select", ()),
    "arb-core/src/save_window.rs": ("select", ()),
    "arb-core/src/video_commit.rs": ("video_commit", ()),
    "arb-core/src/time.rs": ("clock", CLOCK_ARITHMETIC),
    "arb-core/src/gesture.rs": ("stride", STRIDE_ARITHMETIC),
    "arb-core/src/coverage.rs": ("coverage", COVERAGE_DECISIONS),
    "arb-media/src/contact_sheet.rs": ("contact", CONTACT_DECISIONS),
    "arb-media/src/jpeg.rs": ("tile", (r"\blong\s*/\s*2\b",)),
    "arb-media/src/mp4.rs": (
        "ticks",
        TICK_ARITHMETIC
        + (
            rf"(?:\+\s*(?:{_NS}\s*/\s*2|500_000_000(?:_?[iu](?:64|128))?)|(?:{_NS}\s*/\s*2|500_000_000(?:_?[iu](?:64|128))?)\s*\+[^;)]*)\s*\)\s*{_DIVIDE}\s*{_NS}",
        ),
    ),
    "arb-os/src/shm.rs": (
        "shm",
        (
            r"\b(?:aligned_slot_stride|slots|SHM_SLOT_COUNT|HEADER_REGION_BYTES|slot_capacity)\.checked_(?:mul|add|next_multiple_of)\(",
            r"\bnext_multiple_of\s*\(\s*(?:CACHE_LINE_BYTES|64)\b",
            r"(?:\bu64::from\(\s*stride\s*\)|\(\s*stride\s+as\s+u64\s*\)|\bstride\s+as\s+u64)\s*(?:\*|\.\s*(?:checked|saturating|wrapping)_mul\s*\()",
            r"\b(?:SHM_SLOT_COUNT\s*\*\s*(?:aligned_slot_stride|stride)|(?:aligned_slot_stride|stride)\s*\*\s*SHM_SLOT_COUNT)\b",
        ),
    ),
    "arb-media/src/timeline.rs": ("timeline", ()),
    "arbd/src/capture.rs": ("ring", ()),
    "arbd/src/touch_calibration.rs": ("axis", (r"\bspan\s*/\s*2\b",)),
    "arbd/src/trim_range.rs": ("select", ()),
}

OS_CFG = re.compile(r"\bcfg(?:_attr)?!?\(.*\b(?:target_os|target_family|unix|windows)\b")
CORE_IMPURE = re.compile(
    r"\bstd::(?:fs|net|process|thread)\b|\bSystemTime\b|\bInstant\b|"
    r"\bcfg(?:_attr)?!?\(.*\b(?:target_os|target_family|unix|windows)\b"
)
RPC_NAME = re.compile(r'"((?:system|config|device|capture|save|bundle|timeline|edit|export|media)\.[a-z_]+)"')

failures: list[str] = []


def fail(rule: str, msg: str) -> None:
    failures.append(f"{rule}: {msg}")


def strip_comments(src: str) -> str:
    src = re.sub(r"/\*.*?\*/", "", src, flags=re.S)
    return "\n".join(re.sub(r"//.*$", "", line) for line in src.split("\n"))


def strip_test_items(src: str) -> str:
    """Blank out items gated by `#[cfg(test)]` / `#[cfg(kani)]` (keeps line numbers)."""
    out = list(src)
    for m in re.finditer(r"#\[cfg\((?:test|kani|all\(test[^\]]*)\)\]", src):
        i = src.find("{", m.end())
        semi = src.find(";", m.end())
        if i < 0 or (0 <= semi < i):
            continue
        depth, j = 0, i
        while j < len(src):
            if src[j] == "{":
                depth += 1
            elif src[j] == "}":
                depth -= 1
                if depth == 0:
                    break
            j += 1
        for k in range(m.start(), min(j + 1, len(src))):
            if out[k] != "\n":
                out[k] = " "
    return "".join(out)


def join_cfg_predicates(src: str) -> str:
    """Folds each multi-line `cfg(...)` / `cfg_attr(...)` / `cfg!(...)` onto its first line.

    The removed newlines are re-inserted right after the closing parenthesis, so every later
    line keeps its number while line-based rules still see the whole OS predicate.
    """
    out: list[str] = []
    pos = 0
    for m in re.finditer(r"\bcfg(?:_attr)?!?\(", src):
        if m.start() < pos:
            continue
        depth, j = 0, m.end() - 1
        while j < len(src):
            if src[j] == "(":
                depth += 1
            elif src[j] == ")":
                depth -= 1
                if depth == 0:
                    break
            j += 1
        pred = src[m.start():j + 1]
        out.append(src[pos:m.start()])
        out.append(pred.replace("\n", " ") + "\n" * pred.count("\n"))
        pos = j + 1
    out.append(src[pos:])
    return "".join(out)


def production_text(raw: str) -> str:
    """Production view of one Rust file: no comments, no `#[cfg(test)]`/`#[cfg(kani)]` items."""
    return join_cfg_predicates(strip_test_items(strip_comments(raw)))


def production_sources():
    for path in sorted(CRATES.glob("*/src/**/*.rs")):
        rel = path.relative_to(CRATES).as_posix()
        if path.name.endswith("tests.rs") or "/tests/" in rel or path.name == "kani_proofs.rs":
            continue
        yield rel, production_text(path.read_text(encoding="utf-8"))


# Raw strings, strings and char literals, matched left to right so a quote inside one
# literal never pairs with code after it (e.g. `feature = "windows"`, `'"'`, `r#"'"'"#`).
LITERAL = re.compile(r'r(#*)".*?"\1|"(?:[^"\\]|\\.)*"' + r"|'(?:[^'\\]|\\.)'")


# RS-7 reads whole files, so comments and literals are recognised together in one left-to-right
# scan (a `//` inside "https://..." is not a comment, a quote inside a comment is not a string;
# block comments nest; raw strings and escaped newlines may span lines).
LITERAL_AT = re.compile(r'r(#*)(?s:".*?")\1|"(?:[^"\\]|(?s:\\.))*"' + r"|'(?:[^'\\]|\\.)'")


def blank_comments_and_literals(src: str) -> str:
    """Removes comments and literal text, keeping every newline so line numbers stay put."""
    out: list[str] = []
    i, n = 0, len(src)
    while i < n:
        c = src[i]
        if src.startswith("//", i):
            end = src.find("\n", i)
            i = n if end < 0 else end
        elif src.startswith("/*", i):
            depth, j = 0, i
            while j < n:
                if src.startswith("/*", j):
                    depth, j = depth + 1, j + 2
                elif src.startswith("*/", j):
                    depth, j = depth - 1, j + 2
                    if depth == 0:
                        break
                else:
                    j += 1
            nl = src.count("\n", i, j)
            out.append("\n" * nl if nl else " ")
            i = j
        else:
            raw_prefix = (
                c != "r"
                or i == 0
                or not (src[i - 1].isalnum() or src[i - 1] == "_")
                or (
                    src[i - 1] in "bc"
                    and (i == 1 or not (src[i - 2].isalnum() or src[i - 2] == "_"))
                )
            )
            m = LITERAL_AT.match(src, i) if c in "\"'r" and raw_prefix else None
            if m:
                nl = m.group().count("\n")
                out.append("\n" * nl if nl else " ")
                i = m.end()
            else:
                out.append(c)
                i += 1
    return "".join(out)


def _split_cfg_args(text: str) -> list[str]:
    parts, depth, start = [], 0, 0
    for k, ch in enumerate(text):
        if ch == "(":
            depth += 1
        elif ch == ")":
            depth -= 1
        elif ch == "," and depth == 0:
            parts.append(text[start:k])
            start = k + 1
    parts.append(text[start:])
    return [p.strip() for p in parts if p.strip()]


def _is_test_only_cfg(pred: str) -> bool:
    """True when a `#[cfg(...)]` predicate holds only under `test` or `kani` (never production)."""
    p = pred.strip()
    if p in {"test", "kani"}:
        return True
    m = re.fullmatch(r"(all|any)\s*\((.*)\)", p, re.S)
    if not m:
        return False
    args = _split_cfg_args(m.group(2))
    if not args:
        return False
    if m.group(1) == "all":
        return any(_is_test_only_cfg(a) for a in args)
    return all(_is_test_only_cfg(a) for a in args)


def _skip_ws_and_attrs(src: str, pos: int) -> int:
    n = len(src)
    while pos < n:
        while pos < n and src[pos].isspace():
            pos += 1
        if src.startswith("#[", pos):
            depth, pos = 0, pos + 1
            while pos < n:
                if src[pos] == "[":
                    depth += 1
                elif src[pos] == "]":
                    depth -= 1
                    if depth == 0:
                        pos += 1
                        break
                pos += 1
            continue
        break
    return pos


def _is_semicolon_item(src: str, pos: int) -> bool:
    """True for `use`, `static`, `type`, or `const` (not `const fn`) items that end at `;`."""
    pos = _skip_ws_and_attrs(src, pos)
    m = re.match(r"pub\b", src[pos:])
    if m:
        pos += m.end()
        while pos < len(src) and src[pos].isspace():
            pos += 1
        if pos < len(src) and src[pos] == "(":
            depth = 0
            while pos < len(src):
                if src[pos] == "(":
                    depth += 1
                elif src[pos] == ")":
                    depth -= 1
                    if depth == 0:
                        pos += 1
                        break
                pos += 1
        while pos < len(src) and src[pos].isspace():
            pos += 1
    m = re.match(r"(use|static|type|const)\b", src[pos:])
    if not m:
        return False
    if m.group(1) == "const":
        rest = src[pos + m.end():].lstrip()
        if re.match(r"(?:unsafe\s+|extern\s+)*fn\b", rest):
            return False
    return True


def strip_cfg_test_items(src: str) -> str:
    """Blanks every test/kani-only `#[cfg(...)]` item, including `use`, `const` and `static` items
    that end at a `;` (even with `{ ... }` blocks inside their initializer). Run after comments
    and literals are gone."""
    out = list(src)
    for m in re.finditer(r"#\s*\[\s*cfg\s*\(", src):
        if out[m.start()] == " ":
            continue  # inside an item that is already blanked
        depth, p = 1, m.end()
        while p < len(src) and depth > 0:
            if src[p] == "(":
                depth += 1
            elif src[p] == ")":
                depth -= 1
            p += 1
        pred = src[m.end():p - 1]
        q = p
        while q < len(src) and src[q].isspace():
            q += 1
        if q >= len(src) or src[q] != "]" or not _is_test_only_cfg(pred):
            continue
        semi_only = _is_semicolon_item(src, q + 1)
        depth, j = 0, q + 1
        while j < len(src):
            ch = src[j]
            if ch in "{[(":
                depth += 1
            elif ch in "}])":
                depth -= 1
                if not semi_only and depth == 0 and ch == "}":
                    k = j + 1
                    while k < len(src) and src[k].isspace():
                        k += 1
                    j = k if k < len(src) and src[k] == ";" else j
                    break
            elif ch == ";" and depth == 0:
                break
            j += 1
        for k in range(m.start(), min(j + 1, len(src))):
            if out[k] != "\n":
                out[k] = " "
    return "".join(out)


def rs7_text(raw: str) -> str:
    """Production view for RS-7: no comments, no literal text, no `#[cfg(test)]`/`#[cfg(kani)]` items."""
    return join_cfg_predicates(strip_cfg_test_items(blank_comments_and_literals(raw)))


def grep(src: str, pattern: re.Pattern[str]):
    for n, line in enumerate(src.split("\n"), 1):
        if pattern.search(LITERAL.sub("_", line)):
            yield n, line.strip()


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


def function_span(src: str, name: str) -> tuple[int, int] | None:
    """Bounds of a named wrapper's body in rs7_text (strings and comments already blanked)."""
    decl = re.search(rf"\bfn\s+{name}\b(?:\s*<[^{{;]*?>)?\s*\([^{{;]*\{{", src)
    if not decl:
        return None
    start = decl.end()
    depth = 1
    for brace in re.finditer(r"[{}]", src[start:]):
        depth += 1 if brace.group() == "{" else -1
        if depth == 0:
            return start, start + brace.start()
    return None


def entry_violations(rel: str, src: str) -> list[str]:
    out = []
    for wrapper, entry in REQUIRED_ENTRIES.get(rel, ()):
        kernel = S2C_WRAPPERS[rel][0]
        if rel == "arb-media/src/mp4.rs" and entry == "quantize_save_pts":
            kernel = "timeline"
        span = function_span(src, wrapper)
        if not span or not delegates_to_kernel(src[span[0]:span[1]], kernel, entry=entry, imports=src):
            out.append(f"{rel}: {wrapper} must call arb_verified::{kernel}::{entry}")
    return out


def rs7_violations(rel: str, src: str) -> list[str]:
    """RS-7 for one delegated wrapper; `src` is its production view (`rs7_text`)."""
    kernel, forbidden = S2C_WRAPPERS[rel]
    out: list[str] = []
    if not delegates_to_kernel(src, kernel):
        out.append(f"{rel} no longer calls a function of `arb_verified::{kernel}` in production code; "
                   "the verified kernel must make this decision (S2C=0)")
    # Whole-source match, so line breaks inside the expression do not hide it.
    code = src
    if rel == "arb-core/src/time.rs":
        # The offset-estimation algorithm in K22 owns this search and is outside K3.
        # DeviceClockTriple also exposes its two pre-existing public offset accessors.
        for name in ("best_sync_probe_offset", "sleep_offset_ns", "wall_offset_ns"):
            span = function_span(src, name)
            if span:
                lo, hi = span
                code = code[:lo] + re.sub(r"[^\n]", " ", code[lo:hi]) + code[hi:]
    for pattern in forbidden:
        for m in re.finditer(pattern, code):
            n = code.count("\n", 0, m.start()) + 1
            out.append(f"{rel}:{n}: hand-rolled arithmetic duplicates `arb_verified::{kernel}`: "
                       f"{' '.join(m.group().split())}")
    return out


def rs7_wrappers() -> None:
    for rel in S2C_WRAPPERS:
        path = CRATES / rel
        if not path.is_file():
            fail("RS-7", f"{rel} is missing; update S2C_WRAPPERS if the wrapper moved")
            continue
        src = rs7_text(path.read_text(encoding="utf-8"))
        for msg in rs7_violations(rel, src) + entry_violations(rel, src):
            fail("RS-7", msg)


def self_test() -> int:
    """RS-7 negative and positive cases. Needs no cargo and never writes to the working tree."""
    problems: list[str] = []

    def expect(label: str, rel: str, raw: str, violations: bool) -> None:
        got = rs7_violations(rel, rs7_text(raw))
        if bool(got) != violations:
            problems.append(f"{label}: expected {'a violation' if violations else 'no violation'}, got {got}")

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
        r"\bspan\s*/\s*2\b": ["span / 2"],
        r"\blong\s*/\s*2\b": ["long / 2"],
        TICK_ARITHMETIC[0]: ["ticks * NANOS_PER_SEC / timescale", "(ticks * NANOS_PER_SEC) / timescale",
                             "(ticks\n    * NANOS_PER_SEC\n)\n    / timescale",
                             "ticks.saturating_mul(NANOS_PER_SEC) / timescale",
                             "(ticks * NANOS_PER_SEC).div_euclid(timescale)",
                             "ticks * NANOS_PER_SEC as u128 / timescale",
                             "ticks * 1_000_000_000u128 / timescale", "ticks * 1_000_000_000 / timescale",
                             "(ticks * 1_000_000_000) / timescale", "ticks * 1_000_000_000_u128 / timescale",
                             "ticks.saturating_mul(1_000_000_000) / timescale",
                             "ticks * (1_000_000_000u128 / timescale)"],
        S2C_WRAPPERS["arb-media/src/mp4.rs"][1][-1]: [
            "(delta_ns * timescale + NANOS_PER_SEC / 2) / NANOS_PER_SEC",
            "(delta_ns * scale + 500_000_000) / 1_000_000_000",
            "(500_000_000u128 + delta_ns * scale) / 1_000_000_000u128",
            "(NANOS_PER_SEC / 2 + delta_ns * timescale).div_euclid(NANOS_PER_SEC)",
        ],
        S2C_WRAPPERS["arb-os/src/shm.rs"][1][0]: [
            "aligned_slot_stride.checked_mul(SHM_SLOT_COUNT)",
            "slot_capacity.checked_next_multiple_of(CACHE_LINE_BYTES)",
            "SHM_SLOT_COUNT.checked_mul(stride)",
        ],
        S2C_WRAPPERS["arb-os/src/shm.rs"][1][1]: [
            "slot_capacity.next_multiple_of(CACHE_LINE_BYTES)",
            "cap.next_multiple_of(64)",
        ],
        S2C_WRAPPERS["arb-os/src/shm.rs"][1][2]: [
            "u64::from(stride).checked_mul(total_rows)",
            "(stride as u64) * total_rows",
            "u64::from(stride).saturating_mul(rows)",
        ],
        S2C_WRAPPERS["arb-os/src/shm.rs"][1][3]: [
            "SHM_SLOT_COUNT * aligned_slot_stride",
            "stride * SHM_SLOT_COUNT",
        ],
        TICK_ARITHMETIC[1]: ["NANOS_PER_SEC * ticks / timescale", "1_000_000_000 * ticks / timescale",
                             "(1_000_000_000u128 * ticks).div_euclid(timescale)"],
        RING_ARITHMETIC[0]: ["t.saturating_add(u128::from(x))", "t.saturating_sub(\n    u128::from(x))",
                             "t.saturating_add\n    (u128\n    ::from(x))"],
        RING_ARITHMETIC[1]: ["host_free_bytes.saturating_sub(x)", "host_free_bytes\n    .saturating_sub(x)"],
        CLOCK_ARITHMETIC[0]: ["after.sleep_offset_ns() - before.sleep_offset_ns()", "DeviceClockTriple::sleep_offset_ns(&t)"],
        CLOCK_ARITHMETIC[1]: ["header - before.wall_offset_ns()", "DeviceClockTriple::\nwall_offset_ns(&t)"],
        CLOCK_ARITHMETIC[2]: ["triples.partition_point(|t| t.monotonic_ns < m)",
                              "triples.binary_search_by_key(&(m), |t| (t).monotonic_ns)",
                              "triples\n.partition_point(|t| { let k = (t).monotonic_ns; k < m })"],
        CLOCK_ARITHMETIC[3]: ["i128::from(t.boottime_ns) - i128::from(t.monotonic_ns)",
                              "(t.boottime_ns as i128)\n.checked_sub(t.monotonic_ns as i128)"],
        CLOCK_ARITHMETIC[4]: ["(t.realtime_ns as i128) - (t.boottime_ns as i128)"],
        STRIDE_ARITHMETIC[0]: ["i as u128\n / d", "((i as u128) * (last as u128)).checked_div(d)"],
        STRIDE_ARITHMETIC[1]: ["(i as u128) * (last as u128)", "u128::from(i).saturating_mul(last)",
                               "i.checked_mul(last as u128)"],
        STRIDE_ARITHMETIC[2]: ["i * last / (cap - 1)", "product\n.checked_div((cap - 1) as u128)"],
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
        "arb-core/src/gesture.rs": ["x / dw * f64::from(frame_w)", "u128::from(a) / u128::from(b)"],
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
            "leading :: crate path in use": f"use ::arb_verified::{k} as kernel;\nfn f() {{ kernel::go(); }}\n",
            "nested turbofish call": f"use arb_verified::{k} as kernel;\nfn f() {{ kernel::go::<Option<u64>>(1); }}\n",
            "struct field initializer call": f"use arb_verified::{k} as kernel;\nfn f() {{ let _ = S {{ a:kernel::go() }}; }}\n",
            "inline block comment between tokens": f"use/*c*/arb_verified::{k} as kernel;\nfn f() {{ kernel::go(); }}\n",
            "cfg(any(windows, test)) stays production": f"#[cfg(any(windows, test))]\nfn f() {{ arb_verified::{k}::go(1); }}\n",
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
        }
        for label, raw in bad.items():
            expect(f"{rel}: {label}", rel, raw, True)
        for pattern in forbidden:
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
                expect(f"{rel}: `{tag}` in a multi-line raw string", rel,
                       f'{base}const S: &str = r#"\n" {literal}\n"#;\n', False)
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
    # The real wrappers pass today, fail once the delegated arithmetic comes back, and fail once
    # every kernel call is replaced by a local stand-in.
    for rel, (k, forbidden) in S2C_WRAPPERS.items():
        path = CRATES / rel
        if not path.is_file():
            problems.append(f"{rel}: wrapper file is missing")
            continue
        raw = path.read_text(encoding="utf-8")
        expect(f"{rel}: real wrapper", rel, raw, False)
        for pattern in forbidden:
            for literal in snippets[pattern]:
                expect(f"{rel}: real wrapper + injected `{literal.replace(chr(10), '⏎')}`", rel,
                       raw + f"\nfn injected() {{ let _ = {literal}; }}\n", True)
        prod = rs7_text(raw)
        if entry_violations(rel, prod):
            problems.append(f"{rel}: a required entry does not delegate")
        for wrapper, entry in REQUIRED_ENTRIES.get(rel, ()):
            span = function_span(prod, wrapper)
            if span:
                lo, hi = span
                changed = prod[:lo] + prod[lo:hi].replace(entry, "local_copy") + prod[hi:]
                if not entry_violations(rel, changed):
                    problems.append(f"{rel}: removing just {wrapper}'s call to {entry} went unnoticed")
        modules, functions = kernel_bindings(prod, k)
        names = sorted(modules | functions)
        stripped = prod
        for name in names:
            stripped = re.sub(rf"(?<![\w:.]){name}(\s*::\s*[a-z_]\w*)?(\s*(?:::\s*<[^>]*>\s*)?\()", r"local_copy\2", stripped)
        stripped = re.sub(rf"\barb_verified\s*::\s*{k}\s*::\s*[a-z_]\w*", "local_copy", stripped)
        if not rs7_violations(rel, stripped):
            problems.append(f"{rel}: real wrapper with every kernel call replaced still passes RS-7")
    for p in problems:
        print(f"check-architecture self-test: {p}", file=sys.stderr)
    if problems:
        print(f"check-architecture self-test: FAILED ({len(problems)} case(s))", file=sys.stderr)
        return 1
    print("check-architecture self-test: OK (RS-7)")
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
    bad = above - {"arb-os", "arb-core", "arb-storage", "arb-media", "arbd"}
    if bad:
        fail("RS-1", f"arb-verified is consumed by {sorted(bad)}; only arb-os (shm arithmetic), arb-core, arb-storage, arb-media and arbd may")
    for front in ("arb-cli", "arb-tray"):
        bad = deps.get(front, set()) & {"arbd", "arb-storage", "arb-media", "arb-adb"}
        if bad:
            fail("RS-1", f"{front} depends on engine crates {sorted(bad)} (must go through arbd IPC)")
    lateral = {"arb-storage", "arb-media", "arb-adb"}
    for c in lateral:
        bad = deps.get(c, set()) & (lateral - {c})
        if bad:
            fail("RS-1", f"lateral dependency {c} -> {sorted(bad)}")


def main() -> int:
    if "--self-test" in sys.argv[1:]:
        return self_test()
    rs1_dag()
    rs7_wrappers()
    rpc_dispatched: set[str] = set()
    for rel, src in production_sources():
        crate = rel.split("/", 1)[0]
        if crate == "arb-os":
            code = rs7_text((CRATES / rel).read_text(encoding="utf-8"))
            allowed = rel == "arb-os/src/shm.rs"
            if re.search(r"\barb_verified\b", re.sub(r"\barb_verified\s*::\s*shm\b", "", code) if allowed else code):
                fail("RS-1", f"{rel}: arb-os may only consume arb_verified::shm in shm.rs")
        if crate in {"arb-core", "arb-verified"}:
            for n, line in grep(src, CORE_IMPURE):
                fail("RS-1", f"{rel}:{n}: {crate} must stay pure: {line}")
        elif not rel.startswith(OS_CFG_ALLOWED_PREFIXES):
            for n, line in grep(src, OS_CFG):
                fail("RS-2", f"{rel}:{n}: OS cfg outside arb-os / codec / native tray: {line}")
        code = LITERAL.sub(lambda m: "\n" * m.group().count("\n"), src)
        for match in re.finditer(r"\bDaemonError\s*::\s*NotFound\s*\(", code):
            line_number = code.count("\n", 0, match.start()) + 1
            fail("RS-6", f"{rel}:{line_number}: classify missing entities with a typed NotFound")
        if rel not in RENAME_ALLOWED:
            for n, line in grep(src, re.compile(r"\bfs::rename\s*\(")):
                fail("RS-4", f"{rel}:{n}: use arb_os::fs::{{replace_file,rename_no_replace}}: {line}")
        if rel not in UNSAFE_ALLOW_FILES and crate in DENY_UNSAFE:
            for n, line in grep(src, re.compile(r"allow\(\s*unsafe_code")):
                fail("RS-3", f"{rel}:{n}: unsafe_code allowed outside the FFI boundary: {line}")
        if rel == "arbd/src/lib.rs":
            m = re.search(r"fn dispatch\(\s*(?:&self|self: &Arc<Self>),\s*method: &str.*?\n    }\n", src, re.S)
            if m:
                rpc_dispatched = set(RPC_NAME.findall(m.group(0)))

    for crate, roots in FORBID_UNSAFE.items():
        for root in roots:
            if "#![forbid(unsafe_code)]" not in (CRATES / crate / "src" / root).read_text(encoding="utf-8"):
                fail("RS-3", f"{crate}/src/{root} lacks #![forbid(unsafe_code)]")
    for crate, roots in DENY_UNSAFE.items():
        for root in roots:
            if "#![deny(unsafe_code)]" not in (CRATES / crate / "src" / root).read_text(encoding="utf-8"):
                fail("RS-3", f"{crate}/src/{root} lacks #![deny(unsafe_code)]")

    guard = "#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used))]"
    for crate in LIB_CRATES:
        if guard not in (CRATES / crate / "src" / "lib.rs").read_text(encoding="utf-8"):
            fail("RS-5", f"{crate}/src/lib.rs lacks `{guard}`")

    if not rpc_dispatched:
        fail("RS-5", "could not locate arbd dispatch table in arbd/src/lib.rs")
    clients: set[str] = set()
    for kt in (REPO / "ide-plugin").glob("**/src/main/kotlin/**/*.kt"):
        clients |= set(RPC_NAME.findall(kt.read_text(encoding="utf-8")))
    for rs in (CRATES / "arb-cli" / "src").rglob("*.rs"):
        clients |= set(RPC_NAME.findall(rs.read_text(encoding="utf-8")))
    # The catalog reconciliation and purge operations are human-managed: required on the GUI and
    # CLI surfaces, and absent from MCP (shared-daemon non-interference, Item #21).
    for source in (
        next((REPO / "ide-plugin").rglob("src/main/kotlin/**/ArbdRpcClient.kt")),
        CRATES / "arb-cli/src/main.rs",
    ):
        for method in sorted({"bundle.gc", "bundle.forget"} - set(RPC_NAME.findall(source.read_text(encoding="utf-8")))):
            fail("RS-5", f"{source.name} lacks catalog RPC `{method}`")
    for rs in [CRATES / "arb-cli/src/mcp.rs", *(CRATES / "arb-cli/src/mcp").rglob("*.rs")]:
        if rs.name == "tests.rs":
            continue
        for method in sorted(HUMAN_MANAGED_RPC & set(RPC_NAME.findall(rs.read_text(encoding="utf-8")))):
            fail("RS-5", f"MCP {rs.relative_to(CRATES)} calls human-managed RPC `{method}`")
    clients -= CLIENT_NON_RPC
    for method in sorted(rpc_dispatched - clients - set(RPC_EXCLUDED)):
        fail("RS-5", f"arbd RPC `{method}` has no GUI (ArbdRpcClient) / CLI / MCP caller")
    for method in sorted(clients - rpc_dispatched):
        fail("RS-5", f"client calls `{method}` which arbd does not dispatch")

    if failures:
        for f in failures:
            print(f"check-architecture: {f}", file=sys.stderr)
        print(f"check-architecture: FAILED ({len(failures)} violation(s))", file=sys.stderr)
        return 1
    print(f"check-architecture: OK (RS-1..RS-7; {len(rpc_dispatched)} RPC methods in parity)")
    return 0


if __name__ == "__main__":
    sys.exit(main())

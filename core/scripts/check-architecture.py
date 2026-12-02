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
S2C_WRAPPERS: dict[str, tuple[str, tuple[str, ...]]] = {
    "arb-storage/src/ring.rs": ("ring", RING_ARITHMETIC),
    "arb-core/src/state.rs": ("ring", (RING_ARITHMETIC[1],)),
    "arb-core/src/selection.rs": ("select", ()),
    "arb-core/src/save_window.rs": ("select", ()),
    "arb-core/src/video_commit.rs": ("video_commit", ()),
    "arb-media/src/timeline.rs": ("timeline", ()),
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
            out.append("\n" * src.count("\n", i, j))
            i = j
        else:
            raw_prefix = c != "r" or i == 0 or not (src[i - 1].isalnum() or src[i - 1] == "_") or src[i - 1] == "b"
            m = LITERAL_AT.match(src, i) if c in "\"'r" and raw_prefix else None
            if m:
                out.append("\n" * m.group().count("\n"))
                i = m.end()
            else:
                out.append(c)
                i += 1
    return "".join(out)


def strip_cfg_test_items(src: str) -> str:
    """Blanks every `#[cfg(test)]`/`#[cfg(kani)]` item, including `use`, `const` and `static` items
    that end at a `;` (which `strip_test_items` leaves alone). Run after comments and literals are gone."""
    out = list(src)
    for m in re.finditer(r"#\[cfg\((?:test|kani|all\(test[^\]]*)\)\]", src):
        if out[m.start()] == " ":
            continue  # inside an item that is already blanked
        depth, j = 0, m.end()
        while j < len(src):
            ch = src[j]
            if ch in "{[(":
                depth += 1
            elif ch in "}])":
                depth -= 1
                if depth == 0 and ch == "}":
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


def kernel_bindings(src: str, kernel: str) -> tuple[set[str], set[str]]:
    """Names through which `src` reaches `arb_verified::<kernel>`.

    Returns (module bindings, imported function names). A function is an imported name that starts
    with a lowercase letter; `Type`s and `CONST`s are not calls.
    """
    modules: set[str] = set()
    functions: set[str] = set()
    for m in re.finditer(r"\buse\s+(arb_verified\s*::[^;]*);", src):
        for path, bound in flatten_use(m.group(1)):
            if path[:2] != ("arb_verified", kernel):
                continue
            if len(path) == 2:
                modules.add(bound)
            elif len(path) == 3 and path[2][:1].islower():
                functions.add(bound)
    return modules, functions


def delegates_to_kernel(src: str, kernel: str) -> bool:
    """True when production code calls a function of `arb_verified::<kernel>`.

    An import, a re-export, a type or a string alone does not count: the decision must actually
    run in the kernel.
    """
    code = re.sub(r"\bfn\s+\w+", "fn", src)  # a declaration is not a call
    call = r"\s*(?:::\s*<[^>]*>\s*)?\("
    if re.search(rf"\barb_verified\s*::\s*{kernel}\s*::\s*[a-z_]\w*{call}", code):
        return True
    modules, functions = kernel_bindings(code, kernel)
    if any(re.search(rf"(?<![\w:]){m}\s*::\s*[a-z_]\w*{call}", code) for m in modules):
        return True
    return any(re.search(rf"(?<![\w:.]){f}{call}", code) for f in functions)


def rs7_violations(rel: str, src: str) -> list[str]:
    """RS-7 for one delegated wrapper; `src` is its production view (`rs7_text`)."""
    kernel, forbidden = S2C_WRAPPERS[rel]
    out: list[str] = []
    if not delegates_to_kernel(src, kernel):
        out.append(f"{rel} no longer calls a function of `arb_verified::{kernel}` in production code; "
                   "the verified kernel must make this decision (S2C=0)")
    # Whole-source match, so line breaks inside the expression do not hide it.
    code = src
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
        for msg in rs7_violations(rel, rs7_text(path.read_text(encoding="utf-8"))):
            fail("RS-7", msg)


def self_test() -> int:
    """RS-7 negative and positive cases. Needs no cargo and never writes to the working tree."""
    problems: list[str] = []

    def expect(label: str, rel: str, raw: str, violations: bool) -> None:
        got = rs7_violations(rel, rs7_text(raw))
        if bool(got) != violations:
            problems.append(f"{label}: expected {'a violation' if violations else 'no violation'}, got {got}")

    snippets = {
        RING_ARITHMETIC[0]: ["t.saturating_add(u128::from(x))", "t.saturating_sub(\n    u128::from(x))",
                             "t.saturating_add\n    (u128\n    ::from(x))"],
        RING_ARITHMETIC[1]: ["host_free_bytes.saturating_sub(x)", "host_free_bytes\n    .saturating_sub(x)"],
    }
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
            "call only between URL literals": f'const U: &str = "https://example.test";\nconst S: &str = "a // b arb_verified::{k}::go(1)";\nfn f() {{ local_copy(); }}\n',
            "call only in a nested block comment": f"/* a /* b */ arb_verified::{k}::go(1) */\nfn f() {{ local_copy(); }}\n",
            "function imported, same-named fn declared": f"pub use arb_verified::{k}::go;\nimpl Local {{ pub fn go() {{}} }}\n",
            "call only in a cfg(test) const": f"#[cfg(test)]\nconst _: (i64, i64) = arb_verified::{k}::go(0);\nfn f() {{ local_copy(); }}\n",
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
    bad = above - {"arb-core", "arb-storage", "arb-media", "arbd"}
    if bad:
        fail("RS-1", f"arb-verified is consumed by {sorted(bad)}; only arb-core, arb-storage, arb-media and arbd may")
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

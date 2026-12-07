#!/usr/bin/env python3
"""Verify that every dependency ARB builds, ships or tests with is strictly GPL/AGPL-free and recorded.

Cargo (always): `cargo metadata --format-version 1` and SPDX license expressions.
- Fails with exit code 1 if any crate requires a GPL/AGPL/LGPL license or lacks an approved
  permissive satisfaction path.
- If a crate offers a permissive OR-clause alongside a copyleft clause
  (e.g., `MIT OR Apache-2.0 OR LGPL-2.1-or-later`), logs the elected permissive clause and passes.

pip (`--pip <requirements.txt>`, default `core/scripts/mcp-schema-requirements.txt`): every pinned
package has a recorded SPDX license in `PIP_LICENSES` (approved, no copyleft), and when the pinned
MCP venv exists (`--pip-venv`, default `core/target/mcp-schema-venv`) its installed metadata
(`License-Expression`, `License`, license classifiers) agrees, versions match the pins and nothing
unpinned is installed. `--pip-require-venv` makes a missing venv an error.

Gradle (`--gradle-report <json>`): the `runtimeClasspath` report written by the ide-plugin task
`checkRuntimeLicenses` (`ide-plugin/build/reports/runtime-licenses.json`); every license read from an
artifact's embedded POM must be approved and match the recorded license.

NOTICE coverage (`--notices <THIRD_PARTY_NOTICES.md>`, default the repository file): the generated
inventory blocks list exactly every non-workspace Cargo package (name, version, SPDX) and, with
`--gradle-report`, every Gradle runtime artifact. `--write-notices` regenerates them.
`--no-notices` / `--no-pip` skip those parts.
"""

from __future__ import annotations

import argparse
import json
import re
import subprocess
import sys
from pathlib import Path

# Approved permissive SPDX license IDs (and standard permissive WITH exceptions).
APPROVED_PERMISSIVE = frozenset(
    {
        "MIT",
        "Apache-2.0",
        "Apache-2.0 WITH LLVM-exception",
        "BSD-2-Clause",
        "BSD-3-Clause",
        "ISC",
        "Zlib",
        "CC0-1.0",
        "Unlicense",
        "0BSD",
        "BSL-1.0",
        "Unicode-3.0",
        "Unicode-DFS-2016",
        "PSF-2.0",
    }
)

SCRIPT_DIR = Path(__file__).resolve().parent
REPO = SCRIPT_DIR.parent.parent
DEFAULT_PIP_REQUIREMENTS = SCRIPT_DIR / "mcp-schema-requirements.txt"
DEFAULT_PIP_VENV = SCRIPT_DIR.parent / "target" / "mcp-schema-venv"
DEFAULT_NOTICES = REPO / "THIRD_PARTY_NOTICES.md"
DEFAULT_GRADLE_REPORT = REPO / "ide-plugin" / "build" / "reports" / "runtime-licenses.json"

# Pinned MCP schema tooling (test only, never shipped): PEP 503 name -> SPDX. A new pin needs a row.
PIP_LICENSES = {
    "attrs": "MIT",
    "jsonschema": "MIT",
    "jsonschema-specifications": "MIT",
    "referencing": "MIT",
    "rpds-py": "MIT",
    "typing-extensions": "PSF-2.0",
}
# Installers the venv always carries; they are not dependencies of the gate.
PIP_BOOTSTRAP = {"pip", "setuptools", "wheel"}

COPYLEFT_RE = re.compile(r"(^|[-.])(A?L?GPL)($|[-.])", re.IGNORECASE)
TOKEN_RE = re.compile(r"\(|\)|\bAND\b|\bOR\b|\bWITH\b|/|[A-Za-z0-9.+_-]+")


class SpdxParseError(ValueError):
    """Raised when an SPDX license expression cannot be parsed."""


def tokenize(expr: str) -> list[str]:
    tokens = TOKEN_RE.findall(expr)
    if not tokens:
        raise SpdxParseError(f"empty license expression: {expr!r}")
    return tokens


class Parser:
    """Recursive-descent parser for SPDX license expressions (with legacy `/` = OR)."""

    def __init__(self, tokens: list[str]) -> None:
        self.tokens = tokens
        self.pos = 0

    def peek(self) -> str | None:
        return self.tokens[self.pos] if self.pos < len(self.tokens) else None

    def consume(self, expected: str | None = None) -> str:
        tok = self.peek()
        if tok is None:
            raise SpdxParseError("unexpected end of SPDX expression")
        if expected is not None and tok != expected:
            raise SpdxParseError(f"expected {expected!r}, got {tok!r}")
        self.pos += 1
        return tok

    def parse(self) -> tuple:
        node = self.parse_or()
        if self.peek() is not None:
            raise SpdxParseError(f"unexpected trailing token: {self.peek()!r}")
        return node

    def parse_or(self) -> tuple:
        items = [self.parse_and()]
        while self.peek() in ("OR", "/"):
            self.consume()
            items.append(self.parse_and())
        return items[0] if len(items) == 1 else ("OR", items)

    def parse_and(self) -> tuple:
        items = [self.parse_atom()]
        while self.peek() == "AND":
            self.consume()
            items.append(self.parse_atom())
        return items[0] if len(items) == 1 else ("AND", items)

    def parse_atom(self) -> tuple:
        tok = self.peek()
        if tok == "(":
            self.consume("(")
            node = self.parse_or()
            self.consume(")")
            return node
        if tok in (None, ")", "AND", "OR", "/", "WITH"):
            raise SpdxParseError(f"unexpected token {tok!r}")
        ident = self.consume()
        if self.peek() == "WITH":
            self.consume("WITH")
            exc = self.consume()
            return ("LIC", f"{ident} WITH {exc}")
        return ("LIC", ident)


def collect_licenses(node: tuple) -> set[str]:
    kind = node[0]
    if kind == "LIC":
        return {node[1]}
    result: set[str] = set()
    for child in node[1]:
        result.update(collect_licenses(child))
    return result


def find_permissive_election(node: tuple) -> list[str] | None:
    """Return a list of approved permissive licenses satisfying `node`, or None."""
    kind = node[0]
    if kind == "LIC":
        lic = node[1]
        return [lic] if lic in APPROVED_PERMISSIVE else None
    if kind == "OR":
        for child in node[1]:
            elected = find_permissive_election(child)
            if elected is not None:
                return elected
        return None
    if kind == "AND":
        elected_all: list[str] = []
        for child in node[1]:
            elected = find_permissive_election(child)
            if elected is None:
                return None
            elected_all.extend(elected)
        return elected_all
    raise SpdxParseError(f"unknown AST node: {kind!r}")


def evaluate_expression(expr: str) -> tuple[bool, list[str], bool]:
    """Return (ok, elected_licenses, contains_copyleft)."""
    ast = Parser(tokenize(expr)).parse()
    all_lics = collect_licenses(ast)
    contains_copyleft = any(COPYLEFT_RE.search(lic) for lic in all_lics)
    elected = find_permissive_election(ast)
    if elected is None:
        return (False, [], contains_copyleft)
    return (True, sorted(set(elected)), contains_copyleft)


# --------------------------------------------------------------------------------------------
# Cargo
# --------------------------------------------------------------------------------------------


def cargo_metadata(manifest_path: Path) -> dict:
    # `cargo metadata` emits UTF-8 JSON; decoding via the OS default codepage
    # (cp1252 on Windows CI) raises UnicodeDecodeError and leaves stdout=None.
    proc = subprocess.run(
        ["cargo", "metadata", "--format-version", "1", "--manifest-path", str(manifest_path)],
        capture_output=True,
        text=True,
        encoding="utf-8",
        errors="replace",
        check=False,
    )
    if proc.returncode != 0:
        raise RuntimeError(proc.stderr)
    return json.loads(proc.stdout)


def cargo_violations(packages: list[dict]) -> tuple[list[str], list[str]]:
    """(failures, elected-clause notes) over `cargo metadata` packages."""
    failures: list[str] = []
    elected_notes: list[str] = []
    for pkg in sorted(packages, key=lambda p: (p["name"], p["version"])):
        name = pkg["name"]
        version = pkg["version"]
        expr = pkg.get("license")
        license_file = pkg.get("license_file")
        if not expr:
            failures.append(f"{name} {version}: missing SPDX `license` field (license_file={license_file!r})")
            continue
        try:
            ok, elected, has_copyleft = evaluate_expression(expr)
        except SpdxParseError as err:
            failures.append(f"{name} {version}: unparseable license {expr!r}: {err}")
            continue
        if not ok:
            reason = "forbidden GPL/AGPL/LGPL license" if has_copyleft else "unapproved license"
            failures.append(f"{name} {version}: {reason}: {expr}")
        elif has_copyleft:
            elected_notes.append(
                f"ELECTED permissive clause [{' AND '.join(elected)}] for {name} {version} (raw SPDX: {expr})"
            )
    return failures, elected_notes


def external_packages(metadata: dict) -> list[dict]:
    """Every package that is not a workspace member, sorted by (name, version)."""
    members = set(metadata.get("workspace_members", []))
    return sorted((p for p in metadata.get("packages", []) if p["id"] not in members),
                  key=lambda p: (p["name"], p["version"]))


# --------------------------------------------------------------------------------------------
# pip
# --------------------------------------------------------------------------------------------

_REQ_RE = re.compile(r"^\s*([A-Za-z0-9][A-Za-z0-9._-]*)\s*==\s*([A-Za-z0-9._+!-]+)\s*(?:;.*)?$")


def pep503(name: str) -> str:
    return re.sub(r"[-_.]+", "-", name).lower()


def parse_requirements(text: str) -> tuple[dict[str, str], list[str]]:
    """Pinned `name==version` lines -> {normalized name: version}; anything else unpinned is a problem."""
    pins: dict[str, str] = {}
    problems: list[str] = []
    for n, raw in enumerate(text.splitlines(), 1):
        line = raw.split("#", 1)[0].strip()
        if not line:
            continue
        m = _REQ_RE.match(line)
        if not m:
            problems.append(f"requirements line {n} is not an exact `name==version` pin: {raw.strip()!r}")
            continue
        pins[pep503(m.group(1))] = m.group(2)
    return pins, problems


# Trove classifiers -> SPDX, for packages without `License-Expression`.
CLASSIFIER_SPDX = {
    "MIT License": "MIT",
    "Apache Software License": "Apache-2.0",
    "BSD License": "BSD-3-Clause",
    "ISC License (ISCL)": "ISC",
    "Python Software Foundation License": "PSF-2.0",
    "The Unlicense (Unlicense)": "Unlicense",
    "Mozilla Public License 2.0 (MPL 2.0)": "MPL-2.0",
}


def parse_metadata(text: str) -> dict:
    """Name, version and license facts of one `*.dist-info/METADATA` (RFC 822 headers)."""
    head = text.split("\n\n", 1)[0]
    out: dict = {"classifiers": []}
    for line in head.splitlines():
        key, _, value = line.partition(":")
        value = value.strip()
        if key == "Name":
            out["name"] = pep503(value)
        elif key == "Version":
            out["version"] = value
        elif key == "License-Expression":
            out["expression"] = value
        elif key == "License":
            out["license"] = value
        elif key == "Classifier" and value.startswith("License ::"):
            out["classifiers"].append(value.rsplit("::", 1)[-1].strip())
    return out


def metadata_spdx(meta: dict) -> str | None:
    if meta.get("expression"):
        return meta["expression"]
    lic = (meta.get("license") or "").strip()
    if lic and len(lic) < 80 and "\n" not in lic:
        try:
            Parser(tokenize(lic)).parse()
            return lic
        except SpdxParseError:
            pass
    mapped = [CLASSIFIER_SPDX[c] for c in meta.get("classifiers", []) if c in CLASSIFIER_SPDX]
    return " OR ".join(mapped) if mapped else None


def read_venv_metadata(venv: Path) -> dict[str, dict]:
    out = {}
    for path in sorted(venv.rglob("*.dist-info/METADATA")):
        meta = parse_metadata(path.read_text(encoding="utf-8", errors="replace"))
        if "name" in meta:
            out[meta["name"]] = meta
    return out


def pip_violations(pins: dict[str, str], recorded: dict[str, str], installed: dict[str, dict] | None) -> list[str]:
    out = []
    for name in sorted(pins):
        expr = recorded.get(name)
        if expr is None:
            out.append(f"pip {name}=={pins[name]}: no recorded license in PIP_LICENSES (check-licenses.py)")
            continue
        ok, _, copyleft = evaluate_expression(expr)
        if not ok:
            out.append(f"pip {name}: {'forbidden GPL/AGPL/LGPL' if copyleft else 'unapproved'} license {expr}")
    for name in sorted(set(recorded) - set(pins)):
        out.append(f"PIP_LICENSES records {name}, which is not pinned; drop the stale row")
    if installed is None:
        return out
    for name in sorted(pins):
        meta = installed.get(name)
        if meta is None:
            continue  # an environment marker excluded it (e.g. typing-extensions on Python >= 3.13)
        if meta.get("version") != pins[name]:
            out.append(f"pip {name}: venv has {meta.get('version')}, pinned {pins[name]}")
        text = " ".join([meta.get("expression") or "", meta.get("license") or "", *meta.get("classifiers", [])])
        if COPYLEFT_RE.search(text.replace(" ", "-")) or re.search(r"General Public License|\bA?L?GPL", text):
            out.append(f"pip {name}: installed metadata declares a copyleft license ({text.strip()[:80]})")
            continue
        spdx = metadata_spdx(meta)
        if spdx is None:
            out.append(f"pip {name}: installed metadata declares no license")
        elif name in recorded and spdx != recorded[name]:
            ok, _, _ = evaluate_expression(spdx)
            if not ok or recorded[name] not in collect_licenses(Parser(tokenize(spdx)).parse()):
                out.append(f"pip {name}: installed metadata says {spdx!r}, PIP_LICENSES records {recorded[name]!r}")
    for name in sorted(set(installed) - set(pins) - PIP_BOOTSTRAP):
        out.append(f"pip {name}=={installed[name].get('version')} is installed in the venv but not pinned")
    return out


# --------------------------------------------------------------------------------------------
# Gradle runtimeClasspath report
# --------------------------------------------------------------------------------------------

# POM `<license><name>` spellings -> SPDX. An unknown spelling fails until it is added here.
POM_LICENSE_SPDX = (
    (re.compile(r"\bapache\b.*\b2(\.0)?\b|^apache-2\.0$|\basl\s*2", re.IGNORECASE), "Apache-2.0"),
    (re.compile(r"^(the\s+)?mit(\s+license)?$", re.IGNORECASE), "MIT"),
    (re.compile(r"\bbsd\b.*\b3\b|bsd-3-clause|new bsd", re.IGNORECASE), "BSD-3-Clause"),
    (re.compile(r"\bbsd\b.*\b2\b|bsd-2-clause|simplified bsd", re.IGNORECASE), "BSD-2-Clause"),
)
GPL_WORDING = re.compile(r"general public license|\bA?L?GPL\b|affero", re.IGNORECASE)


def pom_license_spdx(name: str) -> str | None:
    for pattern, spdx in POM_LICENSE_SPDX:
        if pattern.search(name.strip()):
            return spdx
    return None


def gradle_violations(report: dict) -> list[str]:
    """Approved licenses for every artifact of the report; copyleft wording fails."""
    out = []
    artifacts = report.get("artifacts")
    if not isinstance(artifacts, list) or not artifacts:
        return ["Gradle report has no `artifacts` (run `./gradlew checkRuntimeLicenses`)"]
    for art in artifacts:
        coord = f"{art.get('group')}:{art.get('name')}:{art.get('version')}"
        for lic in art.get("pom_licenses", []):
            if GPL_WORDING.search(lic):
                out.append(f"gradle {coord}: forbidden GPL/AGPL/LGPL license {lic!r}")
            elif pom_license_spdx(lic) is None:
                out.append(f"gradle {coord}: unrecognised POM license {lic!r}; add its SPDX to POM_LICENSE_SPDX")
    return out


# --------------------------------------------------------------------------------------------
# THIRD_PARTY_NOTICES.md generated inventory
# --------------------------------------------------------------------------------------------

CARGO_BLOCK = "cargo-inventory"
GRADLE_BLOCK = "gradle-runtime-inventory"
_BLOCK_RE = r"<!-- BEGIN GENERATED {name}[^>]*-->\n(.*?)<!-- END GENERATED {name} -->"


def _cell(text: str) -> str:
    return text.replace("|", "\\|")


def render_cargo_block(packages: list[dict]) -> str:
    lines = [
        f"<!-- BEGIN GENERATED {CARGO_BLOCK} (python3 core/scripts/check-licenses.py --write-notices; do not edit) -->",
        f"### Rust クレート（`core/Cargo.lock` のワークスペース外の全 {len(packages)} 件）",
        "",
        "| クレート | 版 | ライセンス（SPDX） |",
        "| --- | --- | --- |",
    ]
    lines += [f"| `{p['name']}` | {p['version']} | {_cell(p.get('license') or 'UNKNOWN')} |" for p in packages]
    lines += ["", f"<!-- END GENERATED {CARGO_BLOCK} -->"]
    return "\n".join(lines)


def gradle_rows(block: str) -> dict[str, tuple[str, str]]:
    """`group:name` -> (version, recorded license) from a rendered Gradle block."""
    rows = {}
    for m in re.finditer(r"^\| `([^`:]+:[^`]+)` \| ([^|]+?) \| (.+?) \|$", block, re.MULTILINE):
        rows[m.group(1)] = (m.group(2).strip(), m.group(3).strip())
    return rows


def render_gradle_block(report: dict, recorded: dict[str, tuple[str, str]]) -> str:
    """Rows of the report; the license is the embedded POM's, else the one recorded before."""
    arts = sorted(report.get("artifacts", []), key=lambda a: (a["group"], a["name"], a["version"]))
    lines = [
        f"<!-- BEGIN GENERATED {GRADLE_BLOCK} (python3 core/scripts/check-licenses.py --write-notices "
        "--gradle-report ide-plugin/build/reports/runtime-licenses.json; checked by ./gradlew checkRuntimeLicenses) -->",
        f"### IDE プラグインの実行時クラスパス（Gradle `runtimeClasspath` の全 {len(arts)} 件）",
        "",
        "| アーティファクト | 版 | ライセンス（SPDX） |",
        "| --- | --- | --- |",
    ]
    for a in arts:
        coord = f"{a['group']}:{a['name']}"
        mapped = [pom_license_spdx(x) for x in a.get("pom_licenses", [])]
        spdx = " OR ".join(dict.fromkeys(m for m in mapped if m)) or recorded.get(coord, ("", "UNKNOWN"))[1]
        lines.append(f"| `{coord}` | {a['version']} | {_cell(spdx)} |")
    lines += ["", f"<!-- END GENERATED {GRADLE_BLOCK} -->"]
    return "\n".join(lines)


def find_block(text: str, name: str) -> str | None:
    m = re.search(_BLOCK_RE.format(name=re.escape(name)), text, re.DOTALL)
    return m.group(0) if m else None


def notices_violations(text: str, packages: list[dict], report: dict | None) -> list[str]:
    """The generated blocks of THIRD_PARTY_NOTICES.md are current for Cargo (and Gradle)."""
    text = text.replace("\r\n", "\n")
    fix = "run `python3 core/scripts/check-licenses.py --write-notices`"
    out = []
    block = find_block(text, CARGO_BLOCK)
    if block is None:
        out.append(f"THIRD_PARTY_NOTICES.md has no generated {CARGO_BLOCK} block; {fix}")
    elif block != render_cargo_block(packages):
        listed = set(re.findall(r"^\| `([^`]+)` \| ([^|]+?) \|", block, re.MULTILINE))
        want = {(p["name"], p["version"]) for p in packages}
        missing = sorted(want - listed)
        stale = sorted(listed - want)
        detail = (f"missing {', '.join(f'{n} {v}' for n, v in missing[:8])}" if missing else "") + \
                 (f"{'; ' if missing else ''}stale {', '.join(f'{n} {v}' for n, v in stale[:8])}" if stale else "")
        out.append(f"THIRD_PARTY_NOTICES.md {CARGO_BLOCK} is not current ({detail or 'license text differs'}); {fix}")
    gblock = find_block(text, GRADLE_BLOCK)
    if gblock is None:
        out.append(f"THIRD_PARTY_NOTICES.md has no generated {GRADLE_BLOCK} block; {fix} --gradle-report ...")
    else:
        for coord, (version, lic) in sorted(gradle_rows(gblock).items()):
            try:
                ok, _, copyleft = evaluate_expression(lic)
            except SpdxParseError:
                ok, copyleft = False, False
            if not ok:
                out.append(f"THIRD_PARTY_NOTICES.md records {coord} {version} under "
                           f"{'a forbidden copyleft' if copyleft else 'an unapproved'} license {lic!r}")
        if report is not None and gblock != render_gradle_block(report, gradle_rows(gblock)):
            out.append(f"THIRD_PARTY_NOTICES.md {GRADLE_BLOCK} does not match the Gradle report; "
                       f"{fix} --gradle-report ide-plugin/build/reports/runtime-licenses.json")
    return out


def write_notices(path: Path, packages: list[dict], report: dict | None) -> None:
    text = path.read_text(encoding="utf-8").replace("\r\n", "\n")
    cargo = render_cargo_block(packages)
    old_gradle = find_block(text, GRADLE_BLOCK)
    if report is not None:
        gradle = render_gradle_block(report, gradle_rows(old_gradle or ""))
    else:
        gradle = old_gradle
    for name, block in ((CARGO_BLOCK, cargo), (GRADLE_BLOCK, gradle)):
        if block is None:
            continue
        current = find_block(text, name)
        if current is not None:
            text = text.replace(current, block)
        else:
            text = text.rstrip("\n") + "\n\n" + block + "\n"
    path.write_text(text, encoding="utf-8", newline="\n")


# --------------------------------------------------------------------------------------------
# self-test
# --------------------------------------------------------------------------------------------


def run_self_test() -> int:
    problems: list[str] = []

    def check(label: str, ok: bool, detail: object = "") -> None:
        if not ok:
            problems.append(f"{label}{f': {detail}' if detail != '' else ''}")

    cases = [
        ("MIT OR Apache-2.0", True, False),
        ("BSD-2-Clause", True, False),
        ("MIT OR Apache-2.0 OR LGPL-2.1-or-later", True, True),
        ("Unlicense/MIT", True, False),
        ("Apache-2.0 WITH LLVM-exception", True, False),
        ("GPL-3.0-only", False, True),
        ("AGPL-3.0-or-later", False, True),
        ("MIT AND GPL-2.0-or-later", False, True),
        ("(MIT OR Apache-2.0) AND GPL-3.0-only", False, True),
        ("LGPL-2.1-only", False, True),
    ]
    for expr, expect_ok, expect_copyleft in cases:
        ok, _, has_copyleft = evaluate_expression(expr)
        check(f"SPDX {expr!r}", ok == expect_ok and has_copyleft == expect_copyleft, (ok, has_copyleft))

    # ---- Cargo ----
    pkgs = [{"id": "a", "name": "good", "version": "1.0.0", "license": "MIT"},
            {"id": "b", "name": "gpl-crate", "version": "0.1.0", "license": "GPL-3.0-only"},
            {"id": "c", "name": "nolicense", "version": "0.2.0", "license": None, "license_file": "LICENSE"},
            {"id": "d", "name": "eula", "version": "1.0.0", "license": "LicenseRef-Proprietary"}]
    fails, _ = cargo_violations(pkgs)
    check("Cargo: a synthetic GPL crate fails", any("gpl-crate" in f and "forbidden" in f for f in fails), fails)
    check("Cargo: a crate without SPDX fails", any("nolicense" in f for f in fails), fails)
    check("Cargo: an unapproved license fails", any("eula" in f and "unapproved" in f for f in fails), fails)
    check("Cargo: a permissive crate passes", not any(f.startswith("good ") for f in fails), fails)

    # ---- pip ----
    reqs = "# comment\nattrs==26.1.0\njsonschema==4.26.0\ntyping-extensions==4.15.0; python_version < \"3.13\"\n"
    pins, bad = parse_requirements(reqs)
    check("pip: exact pins with markers parse", pins == {"attrs": "26.1.0", "jsonschema": "4.26.0",
                                                          "typing-extensions": "4.15.0"} and not bad, (pins, bad))
    _, bad = parse_requirements("attrs>=26\n")
    check("pip: an unpinned requirement fails", bool(bad), bad)
    recorded = {"attrs": "MIT", "jsonschema": "MIT", "typing-extensions": "PSF-2.0"}
    mit = parse_metadata("Metadata-Version: 2.4\nName: attrs\nVersion: 26.1.0\nLicense-Expression: MIT\n\nbody")
    js = parse_metadata("Metadata-Version: 2.1\nName: jsonschema\nVersion: 4.26.0\n"
                        "Classifier: License :: OSI Approved :: MIT License\n\nbody")
    check("pip: classifiers map to SPDX", metadata_spdx(js) == "MIT", metadata_spdx(js))
    installed = {"attrs": mit, "jsonschema": js, "pip": {"name": "pip", "version": "26", "classifiers": []}}
    got = pip_violations(pins, recorded, installed)
    check("pip: a clean venv passes", got == [], got)
    gpl = parse_metadata("Name: jsonschema\nVersion: 4.26.0\nLicense: GPL-3.0-or-later\n\n")
    got = pip_violations(pins, recorded, dict(installed, jsonschema=gpl))
    check("pip: synthetic GPL metadata fails", any("copyleft" in m for m in got), got)
    gpl_classifier = parse_metadata("Name: jsonschema\nVersion: 4.26.0\n"
                                    "Classifier: License :: OSI Approved :: GNU General Public License v3 (GPLv3)\n\n")
    got = pip_violations(pins, recorded, dict(installed, jsonschema=gpl_classifier))
    check("pip: a GPL classifier fails", any("copyleft" in m for m in got), got)
    got = pip_violations(pins, recorded | {"jsonschema": "GPL-3.0-only"}, None)
    check("pip: a GPL recorded license fails", any("forbidden" in m for m in got), got)
    got = pip_violations(pins | {"newpkg": "1.0"}, recorded, None)
    check("pip: a pin without a recorded license fails", any("newpkg" in m for m in got), got)
    got = pip_violations(pins, recorded, dict(installed, attrs=dict(mit, version="25.0.0")))
    check("pip: a version drift fails", any("venv has 25.0.0" in m for m in got), got)
    got = pip_violations(pins, recorded, dict(installed, extra={"name": "extra", "version": "1", "classifiers": []}))
    check("pip: an unpinned installed package fails", any("not pinned" in m for m in got), got)
    got = pip_violations(pins, recorded, dict(installed, attrs=parse_metadata("Name: attrs\nVersion: 26.1.0\nLicense-Expression: BSD-3-Clause\n\n")))
    check("pip: metadata that disagrees with the record fails", any("records 'MIT'" in m for m in got), got)
    live_pins, live_bad = parse_requirements(DEFAULT_PIP_REQUIREMENTS.read_text(encoding="utf-8"))
    check("pip: the live requirements are exact pins with recorded licenses",
          not live_bad and not pip_violations(live_pins, PIP_LICENSES, None), (live_bad, pip_violations(live_pins, PIP_LICENSES, None)))

    # ---- Gradle ----
    report = {"configuration": "runtimeClasspath", "artifacts": [
        {"group": "com.google.code.gson", "name": "gson", "version": "2.14.0", "pom_licenses": ["Apache-2.0"]},
        {"group": "org.jetbrains", "name": "annotations", "version": "13.0",
         "pom_licenses": ["The Apache Software License, Version 2.0"]},
        {"group": "org.jetbrains.kotlin", "name": "kotlin-stdlib", "version": "2.4.21", "pom_licenses": []},
    ]}
    check("Gradle: an approved report passes", gradle_violations(report) == [], gradle_violations(report))
    gpl_report = {"artifacts": report["artifacts"] + [
        {"group": "org.example", "name": "copyleft", "version": "1.0", "pom_licenses": ["GNU General Public License, version 3"]}]}
    check("Gradle: a synthetic GPL artifact fails",
          any("org.example:copyleft" in m and "forbidden" in m for m in gradle_violations(gpl_report)), gradle_violations(gpl_report))
    agpl = {"artifacts": [{"group": "o", "name": "a", "version": "1", "pom_licenses": ["AGPL-3.0"]}]}
    check("Gradle: an AGPL artifact fails", any("forbidden" in m for m in gradle_violations(agpl)), gradle_violations(agpl))
    odd = {"artifacts": [{"group": "o", "name": "a", "version": "1", "pom_licenses": ["Custom EULA"]}]}
    check("Gradle: an unrecognised POM license fails", any("unrecognised" in m for m in gradle_violations(odd)))
    check("Gradle: an empty report fails", bool(gradle_violations({"artifacts": []})))

    # ---- NOTICE inventory ----
    good_pkgs = [{"id": "x", "name": "adler2", "version": "2.0.1", "license": "0BSD OR MIT OR Apache-2.0"},
                 {"id": "y", "name": "serde", "version": "1.0.0", "license": "MIT OR Apache-2.0"}]
    recorded_rows = {"org.jetbrains.kotlin:kotlin-stdlib": ("2.4.0", "Apache-2.0")}
    notices = ("# Notices\n\n" + render_cargo_block(good_pkgs) + "\n\n" + render_gradle_block(report, recorded_rows) + "\n")
    check("NOTICE: current blocks pass", notices_violations(notices, good_pkgs, report) == [],
          notices_violations(notices, good_pkgs, report))
    check("NOTICE: CRLF line endings (Windows checkout) pass",
          notices_violations(notices.replace("\n", "\r\n"), good_pkgs, report) == [])
    check("NOTICE: a recorded license survives a version bump without an embedded POM",
          "| `org.jetbrains.kotlin:kotlin-stdlib` | 2.4.21 | Apache-2.0 |" in notices)
    got = notices_violations(notices, good_pkgs + [{"id": "z", "name": "newcrate", "version": "0.3.0", "license": "MIT"}], report)
    check("NOTICE: a Cargo package missing from the inventory fails", any("missing newcrate 0.3.0" in m for m in got), got)
    got = notices_violations(notices, good_pkgs[:1], report)
    check("NOTICE: a stale Cargo row fails", any("stale serde 1.0.0" in m for m in got), got)
    got = notices_violations(notices, good_pkgs, gpl_report)
    check("NOTICE: a Gradle artifact missing from the inventory fails", any(GRADLE_BLOCK in m for m in got), got)
    tampered = notices.replace("| `com.google.code.gson:gson` | 2.14.0 | Apache-2.0 |",
                               "| `com.google.code.gson:gson` | 2.14.0 | GPL-2.0-only |")
    got = notices_violations(tampered, good_pkgs, None)
    check("NOTICE: a recorded GPL license fails", any("forbidden copyleft" in m for m in got), got)
    got = notices_violations("# Notices\n", good_pkgs, None)
    check("NOTICE: missing blocks fail", len(got) == 2, got)
    check("NOTICE: the live file keeps the release-bundle needles",
          all(n in DEFAULT_NOTICES.read_text(encoding="utf-8") for n in ("scrcpy", "openh264", "rusty_aac", "sqlite")))

    for p in problems:
        print(f"check-licenses self-test: {p}", file=sys.stderr)
    if problems:
        print(f"check-licenses self-test: FAILED ({len(problems)} case(s))", file=sys.stderr)
        return 1
    print("check-licenses self-test: OK (SPDX parser, Cargo, pip pins + venv metadata, Gradle runtime report, "
          "THIRD_PARTY_NOTICES.md inventory; synthetic GPL/AGPL entries rejected on every source)")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description="Check Cargo, pip and Gradle dependency licenses and NOTICE coverage.")
    parser.add_argument("--manifest-path", type=Path, default=SCRIPT_DIR.parent / "Cargo.toml",
                        help="Path to workspace Cargo.toml")
    parser.add_argument("--self-test", action="store_true", help="Run the self-tests and exit")
    parser.add_argument("--pip", type=Path, default=DEFAULT_PIP_REQUIREMENTS, help="pinned requirements.txt")
    parser.add_argument("--pip-venv", type=Path, default=DEFAULT_PIP_VENV, help="venv holding the pins")
    parser.add_argument("--pip-require-venv", action="store_true", help="fail when --pip-venv does not exist")
    parser.add_argument("--no-pip", action="store_true", help="skip the pip check")
    parser.add_argument("--gradle-report", type=Path, help="runtime-licenses.json from ./gradlew checkRuntimeLicenses")
    parser.add_argument("--notices", type=Path, default=DEFAULT_NOTICES, help="THIRD_PARTY_NOTICES.md")
    parser.add_argument("--no-notices", action="store_true", help="skip the NOTICE inventory check")
    parser.add_argument("--write-notices", action="store_true", help="regenerate the NOTICE inventory blocks")
    args = parser.parse_args()

    if args.self_test:
        return run_self_test()

    try:
        metadata = cargo_metadata(args.manifest_path)
    except RuntimeError as err:
        print(err, file=sys.stderr)
        return 1
    packages = metadata.get("packages", [])
    external = external_packages(metadata)
    report = None
    if args.gradle_report is not None:
        if not args.gradle_report.is_file():
            print(f"license-check: Gradle report {args.gradle_report} is missing "
                  "(run `./gradlew checkRuntimeLicenses` in ide-plugin)", file=sys.stderr)
            return 1
        report = json.loads(args.gradle_report.read_text(encoding="utf-8"))

    if args.write_notices:
        write_notices(args.notices, external, report)
        print(f"license-check: wrote the generated inventory of {args.notices}")

    failures, elected_notes = cargo_violations(packages)
    summary = [f"{len(packages)} Cargo packages"]
    if not args.no_pip:
        pins, problems = parse_requirements(args.pip.read_text(encoding="utf-8"))
        failures += problems
        installed = read_venv_metadata(args.pip_venv) if args.pip_venv.is_dir() else None
        if installed is None and args.pip_require_venv:
            failures.append(f"pip venv {args.pip_venv} is missing (run core/scripts/check-mcp-schema.sh first)")
        failures += pip_violations(pins, PIP_LICENSES, installed)
        summary.append(f"{len(pins)} pip pins ({'venv metadata checked' if installed is not None else 'no venv: recorded licenses only'})")
    if report is not None:
        failures += gradle_violations(report)
        summary.append(f"{len(report.get('artifacts', []))} Gradle runtime artifacts")
    if not args.no_notices:
        failures += notices_violations(args.notices.read_text(encoding="utf-8"), external, report)
        summary.append(f"THIRD_PARTY_NOTICES.md lists all {len(external)} external crates"
                       + (" and the Gradle runtime" if report is not None else ""))

    for note in elected_notes:
        print(f"license-check: {note}")
    if failures:
        print("license-check: FAILED", file=sys.stderr)
        for item in failures:
            print(f"  - {item}", file=sys.stderr)
        return 1
    print(f"license-check: OK ({', '.join(summary)}; 0 GPL/AGPL violations)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

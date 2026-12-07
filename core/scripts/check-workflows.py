#!/usr/bin/env python3
"""Workflow and release single-source guards (WF-1..WF-3). Pure stdlib, no YAML library.

WF-1  `.github/workflows/ci.yml` keeps the check names the repository rulesets require: job `test`
      is named `test`, and job `os-parity` is named `os-parity (${{ matrix.os }})` over a matrix whose
      `os` holds `macos-latest` and `windows-latest`. No other job takes one of those names.
WF-2  No workflow hard-codes the release title or an asset name (`Android Replay Buffer v`,
      `Android Replay Buffer Early`, `arb-ide-plugin-`, `SHA256SUMS.txt`) outside a command that
      invokes `release_manifest.py` / `package_distribution.py` (the single source of both). Comments,
      step and job `name:` labels, and paths of the Gradle `buildPlugin` output
      (`ide-plugin/build/distributions/`, whose file name Gradle derives from the project name) are
      not release declarations.
WF-3  Pull request titles are `<type>(<scope>)?: <summary>` with a Japanese (non-ASCII) summary.
      `ci.yml` job `test` runs `check-workflows.py --pr-title` on every pull request; the regex lives
      here once and `--self-test` proves it.

Usage:
  check-workflows.py                 check the repository's workflows
  check-workflows.py --self-test     prove every rule on synthetic workflows
  check-workflows.py --pr-title T    check one pull request title (CI passes it through an env var)
"""

from __future__ import annotations

import re
import sys
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent.parent
WORKFLOWS = REPO / ".github" / "workflows"

REQUIRED_TEST_NAME = "test"
REQUIRED_PARITY_NAME = "os-parity (${{ matrix.os }})"
REQUIRED_PARITY_OSES = ("macos-latest", "windows-latest")

RELEASE_LITERALS = ("Android Replay Buffer v", "Android Replay Buffer Early", "arb-ide-plugin-", "SHA256SUMS.txt")
SINGLE_SOURCES = ("release_manifest.py", "package_distribution.py")
GRADLE_PLUGIN_OUTPUT = "ide-plugin/build/distributions/"

PR_TITLE_RE = re.compile(r"^(feat|fix|docs|refactor|test|chore|ci|perf)(\(.+\))?: .*[^\x00-\x7F]")


def pr_title_ok(title: str) -> bool:
    return PR_TITLE_RE.match(title) is not None


# ---- a minimal YAML view: top-level jobs and their direct keys, by indentation ----


def _indent(line: str) -> int:
    return len(line) - len(line.lstrip(" "))


def _unquote(value: str) -> str:
    value = value.strip()
    if len(value) >= 2 and value[0] == value[-1] and value[0] in "'\"":
        return value[1:-1]
    return value


def _strip_comment(value: str) -> str:
    """`value` without a trailing ` # comment` (outside quotes)."""
    quote = None
    for i, ch in enumerate(value):
        if quote:
            if ch == quote:
                quote = None
        elif ch in "'\"":
            quote = ch
        elif ch == "#" and (i == 0 or value[i - 1] in " \t"):
            return value[:i].rstrip()
    return value


def jobs(text: str) -> dict[str, list[str]]:
    """Job id -> the lines of its block, for the `jobs:` mapping of one workflow."""
    lines = text.splitlines()
    out: dict[str, list[str]] = {}
    in_jobs = False
    job_indent = None
    current = None
    for line in lines:
        if not line.strip() or line.lstrip().startswith("#"):
            if current is not None:
                out[current].append(line)
            continue
        indent = _indent(line)
        if indent == 0:
            in_jobs = line.rstrip() == "jobs:"
            current = None
            continue
        if not in_jobs:
            continue
        if job_indent is None:
            job_indent = indent
        if indent == job_indent and (m := re.match(r"^\s*([A-Za-z0-9_-]+):\s*$", line)):
            current = m.group(1)
            out[current] = []
        elif current is not None:
            out[current].append(line)
    return out


def job_key(block: list[str], key: str) -> str | None:
    """The scalar value of a direct key of a job block (the shallowest indentation)."""
    content = [ln for ln in block if ln.strip() and not ln.lstrip().startswith("#")]
    if not content:
        return None
    base = min(_indent(ln) for ln in content)
    for ln in content:
        if _indent(ln) == base and (m := re.match(rf"^\s*{re.escape(key)}:\s*(.*)$", ln)):
            return _unquote(_strip_comment(m.group(1)))
    return None


def matrix_values(block: list[str], key: str) -> list[str]:
    """Values of `strategy.matrix.<key>` in flow (`[a, b]`) or block (`- a`) form."""
    for i, ln in enumerate(block):
        m = re.match(rf"^(\s*){re.escape(key)}:\s*(.*)$", ln)
        if not m or not any(re.match(r"^\s*matrix:\s*$", prev) for prev in block[max(0, i - 3):i]):
            continue
        value = _strip_comment(m.group(2))
        if value.startswith("["):
            return [_unquote(v) for v in value.strip("[]").split(",") if v.strip()]
        out = []
        for nxt in block[i + 1:]:
            if not nxt.strip():
                continue
            item = re.match(r"^\s*-\s*(.+)$", nxt)
            if not item or _indent(nxt) <= len(m.group(1)) - 1:
                break
            out.append(_unquote(_strip_comment(item.group(1))))
        return out
    return []


def required_check_violations(ci: str) -> list[str]:
    """WF-1 over the text of `ci.yml`."""
    out = []
    found = jobs(ci)
    test = found.get("test")
    if test is None:
        out.append("ci.yml has no job `test` (a required check)")
    elif job_key(test, "name") != REQUIRED_TEST_NAME:
        out.append(f"ci.yml job `test` is named {job_key(test, 'name')!r}; the ruleset requires `{REQUIRED_TEST_NAME}`")
    parity = found.get("os-parity")
    if parity is None:
        out.append("ci.yml has no job `os-parity` (required checks os-parity (macos-latest|windows-latest))")
    else:
        if job_key(parity, "name") != REQUIRED_PARITY_NAME:
            out.append(f"ci.yml job `os-parity` is named {job_key(parity, 'name')!r}; "
                       f"the ruleset requires `{REQUIRED_PARITY_NAME}`")
        oses = matrix_values(parity, "os")
        for os_name in REQUIRED_PARITY_OSES:
            if os_name not in oses:
                out.append(f"ci.yml job `os-parity` matrix.os {oses} lacks `{os_name}` (required check os-parity ({os_name}))")
    for job_id, block in found.items():
        name = job_key(block, "name")
        if job_id not in {"test", "os-parity"} and name in {REQUIRED_TEST_NAME, REQUIRED_PARITY_NAME}:
            out.append(f"ci.yml job `{job_id}` reuses the required check name `{name}`")
    if test is not None:
        out += pr_title_step_violations(test)
    return out


def pr_title_step_violations(test_block: list[str]) -> list[str]:
    """WF-3: job `test` checks the PR title through this script, on pull requests only."""
    text = "\n".join(test_block)
    steps = re.split(r"\n\s*- (?=name:|uses:|run:|if:|id:|env:)", text)
    for step in steps:
        if "check-workflows.py --pr-title" in step:
            if "github.event_name == 'pull_request'" not in step:
                return ["ci.yml job `test`: the PR title step must run only on `pull_request`"]
            if "github.event.pull_request.title" not in step or "${{ github.event.pull_request.title }}\"" in step:
                return ["ci.yml job `test`: pass the PR title through an env var, never inline in `run:`"]
            return []
    return ["ci.yml job `test` lacks the PR title step (`check-workflows.py --pr-title`)"]


def release_literal_violations(workflows: dict[str, str]) -> list[str]:
    """WF-2 over `{file name: text}`."""
    out = []
    for name, text in sorted(workflows.items()):
        lines = text.splitlines()
        # A shell command continues onto the next line after a trailing backslash.
        command_of: list[int] = []
        start = 0
        for i, line in enumerate(lines):
            command_of.append(start)
            if not line.rstrip().endswith("\\"):
                start = i + 1
        for i, line in enumerate(lines, 0):
            stripped = line.strip()
            hits = [lit for lit in RELEASE_LITERALS if lit in line]
            if not hits or stripped.startswith("#"):
                continue
            if re.match(r"^(?:-\s+)?name:\s", stripped):
                continue
            first = command_of[i]
            last = i
            while last + 1 < len(lines) and lines[last].rstrip().endswith("\\"):
                last += 1
            command = "\n".join(lines[first:last + 1])
            if any(src in command for src in SINGLE_SOURCES) or GRADLE_PLUGIN_OUTPUT in line:
                continue
            out.append(f"{name}:{i + 1}: hard-codes {', '.join(repr(h) for h in hits)}; read it from "
                       f"release_manifest.py (e.g. --print-asset-names / --print-title)")
    return out


def read_workflows() -> dict[str, str]:
    return {p.name: p.read_text(encoding="utf-8") for p in sorted(WORKFLOWS.glob("*.yml")) + sorted(WORKFLOWS.glob("*.yaml"))}


def self_test() -> int:
    problems: list[str] = []

    def check(label: str, ok: bool, detail: object = "") -> None:
        if not ok:
            problems.append(f"{label}{f': {detail}' if detail != '' else ''}")

    pr_step = """      - name: PR title
        if: github.event_name == 'pull_request'
        env:
          PR_TITLE: ${{ github.event.pull_request.title }}
        run: python3 core/scripts/check-workflows.py --pr-title "$PR_TITLE"
"""
    good = """name: CI
on: [push]
jobs:
  test:
    if: ${{ !inputs.release_gate }}
    name: test
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
""" + pr_step + """
  os-parity:
    name: os-parity (${{ matrix.os }})
    strategy:
      fail-fast: false
      matrix:
        os: [macos-latest, windows-latest]
    runs-on: ${{ matrix.os }}
    steps:
      - run: echo ok
"""
    check("WF-1: the required names as they stand", required_check_violations(good) == [], required_check_violations(good))
    block = good.replace("        os: [macos-latest, windows-latest]", "        os:\n          - macos-latest\n          - windows-latest  # parity")
    check("WF-1: a block-style matrix list", required_check_violations(block) == [], required_check_violations(block))
    for label, text, needle in [
        ("a renamed test job", good.replace("    name: test\n", "    name: tests\n"), "named 'tests'"),
        ("a renamed os-parity job", good.replace("os-parity (${{ matrix.os }})", "parity (${{ matrix.os }})"), "named 'parity"),
        ("windows dropped from the matrix", good.replace("[macos-latest, windows-latest]", "[macos-latest]"), "lacks `windows-latest`"),
        ("macos replaced in the matrix", good.replace("[macos-latest, windows-latest]", "[macos-14, windows-latest]"), "lacks `macos-latest`"),
        ("the test job removed", good.replace("  test:\n", "  unit:\n"), "no job `test`"),
        ("another job named test", good + "  lint:\n    name: test\n    runs-on: ubuntu-latest\n", "reuses the required check name"),
        ("the PR title step removed", good.replace(pr_step, ""), "lacks the PR title step"),
        ("the PR title step on push too", good.replace("        if: github.event_name == 'pull_request'\n", ""), "only on `pull_request`"),
        ("the PR title inlined into run", good.replace('--pr-title "$PR_TITLE"', '--pr-title "${{ github.event.pull_request.title }}"'), "env var"),
    ]:
        got = required_check_violations(text)
        check(f"WF-1/WF-3: {label}", any(needle in m for m in got), got)

    wf = {
        "release.yml": """jobs:
  r:
    steps:
      # Title is `Android Replay Buffer vX.Y.Z` from release_manifest.py
      - name: Assemble the 5 release assets (4 ZIPs + SHA256SUMS.txt)
        run: |
          python3 core/scripts/release_manifest.py \\
            --channel stable --version "$V" \\
            --checksums-out dist/SHA256SUMS.txt
          cp "ide-plugin/build/distributions/arb-ide-plugin-${V}.zip" dist/
          python3 core/scripts/package_distribution.py --out-dir dist  # writes SHA256SUMS.txt
""",
    }
    check("WF-2: comments, step names, single-source commands and the Gradle output pass",
          release_literal_violations(wf) == [], release_literal_violations(wf))
    for label, line, needle in [
        ("a hard-coded stable title", '          gh release create "$T" --title "Android Replay Buffer v${V}"\n', "Android Replay Buffer v"),
        ("a hard-coded early title", '          TITLE="Android Replay Buffer Early (${V})"\n', "Android Replay Buffer Early"),
        ("a hard-coded asset list", '          for n in "arb-ide-plugin-${V}.zip" SHA256SUMS.txt; do test -f "dist/$n"; done\n', "arb-ide-plugin-"),
        ("a hard-coded checksum file", "          (cd dist && sha256sum -c SHA256SUMS.txt)\n", "SHA256SUMS.txt"),
        ("a literal continued after another command", '          gh release upload early \\\n            dist/SHA256SUMS.txt\n', "SHA256SUMS.txt"),
    ]:
        got = release_literal_violations({"x.yml": wf["release.yml"] + line})
        check(f"WF-2: {label} fails", any(needle in m for m in got), got)

    for title, ok in [
        ("feat: ログタイムラインを刷新する", True),
        ("fix(arbd): 保存ジョブの再試行を直す", True),
        ("docs: SPEC-02 の WORM 規則を更新する", True),
        ("refactor(ide): ArbIcons を整理", True),
        ("test: worm_sweep を追加", True),
        ("chore: 依存を更新", True),
        ("ci: PR タイトル検査を追加", True),
        ("perf(media): フィルムストリップ高速化", True),
        ("feat: add log timeline", False),
        ("fix(arbd): retry save jobs", False),
        ("Feat: ログを直す", False),
        ("feature: ログを直す", False),
        ("feat:ログを直す", False),
        ("ログタイムラインを刷新する", False),
        ("feat(): ログ", False),
        ("", False),
    ]:
        check(f"WF-3: PR title {title!r} {'passes' if ok else 'fails'}", pr_title_ok(title) == ok)

    live = read_workflows()
    check("live: ci.yml is found", "ci.yml" in live)
    check("live: WF-1/WF-3 hold on ci.yml", required_check_violations(live.get("ci.yml", "")) == [],
          required_check_violations(live.get("ci.yml", "")))

    for p in problems:
        print(f"check-workflows self-test: {p}", file=sys.stderr)
    if problems:
        print(f"check-workflows self-test: FAILED ({len(problems)} case(s))", file=sys.stderr)
        return 1
    print("check-workflows self-test: OK (WF-1..WF-3)")
    return 0


def main(argv: list[str]) -> int:
    if "--self-test" in argv:
        return self_test()
    if "--pr-title" in argv:
        i = argv.index("--pr-title")
        title = argv[i + 1] if i + 1 < len(argv) else ""
        if pr_title_ok(title):
            print(f"check-workflows: PR title OK: {title}")
            return 0
        print(f"check-workflows: PR title {title!r} must match {PR_TITLE_RE.pattern} "
              "(type, optional scope, then a Japanese summary)", file=sys.stderr)
        return 1
    workflows = read_workflows()
    failures = required_check_violations(workflows.get("ci.yml", "")) + release_literal_violations(workflows)
    for f in failures:
        print(f"check-workflows: {f}", file=sys.stderr)
    if failures:
        print(f"check-workflows: FAILED ({len(failures)} violation(s))", file=sys.stderr)
        return 1
    print(f"check-workflows: OK (WF-1..WF-3; {len(workflows)} workflows, required checks "
          f"`{REQUIRED_TEST_NAME}`, `os-parity ({'|'.join(REQUIRED_PARITY_OSES)})`, release names single-sourced)")
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))

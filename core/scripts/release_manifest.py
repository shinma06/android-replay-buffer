#!/usr/bin/env python3
"""Single source for the GitHub Release title, body and asset set of Android Replay Buffer (ARB).

Pure Python 3 stdlib (Linux / macOS / Windows, UTF-8 safe). Used by BOTH
`.github/workflows/release.yml` (Stable, `main`, tag `vX.Y.Z`) and the `early` job of
`.github/workflows/ci.yml` (Early, `develop`, rolling tag `early`), so the two channels cannot drift.

GitHub Releases always hold exactly two releases: the latest Stable and the rolling Early.

Title
  Stable  Android Replay Buffer v<X.Y.Z>
  Early   Android Replay Buffer Early (<base>-dev.<sha7>)

Assets (exactly five per release, same shape for both channels; <ver> is X.Y.Z or <base>-dev.<sha7>)
  arb-ide-plugin-<ver>.zip, arb-macos-arm64-<ver>.zip, arb-linux-x86_64-<ver>.zip,
  arb-windows-x86_64-<ver>.zip and SHA256SUMS.txt (`sha256sum -c` / `shasum -a 256 -c` format over the 4 ZIPs).

Body (the same four sections for both channels)
  1. リリース情報  2. 変更概要  3. 配布物（SHA-256）  4. クイックスタート

Examples
  release_manifest.py --channel stable --version 1.0.0 --print-title
  release_manifest.py --channel stable --version 1.0.0 --assets-dir dist --checksums-out dist/SHA256SUMS.txt
  release_manifest.py --channel stable --version 1.0.0 --validate-assets dist
  release_manifest.py --channel early --version 1.1.0-dev.d2750e3 --repo OWNER/REPO --sha <sha> \
      --run-url <url> --validate-assets dist --title-out title.txt --body-out body.md
  release_manifest.py --self-test
"""

from __future__ import annotations

import argparse
import contextlib
import hashlib
import io
import re
import subprocess
import sys
import tempfile
from pathlib import Path
from typing import Sequence

CHANNELS = ("stable", "early")
EARLY_TAG = "early"
CHECKSUMS_NAME = "SHA256SUMS.txt"
PRODUCT = "Android Replay Buffer"
# (os, arch) of the three OS bundles, in the order they appear in the body table.
OS_TARGETS = (("macos", "arm64"), ("linux", "x86_64"), ("windows", "x86_64"))
OS_LABELS = {"macos": "macOS", "linux": "Linux", "windows": "Windows"}
MAX_EARLY_CHANGES = 10
SUPPORTED_ENV = (
    "Android 9+（音声は Android 13+） / Android Studio 2026.2+ / "
    "macOS arm64・Linux x86_64 (glibc 2.35+)・Windows x86_64"
)

STABLE_VERSION_RE = re.compile(r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$")
EARLY_VERSION_RE = re.compile(r"^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)-dev\.([0-9a-f]{7})$")
STABLE_TAG_RE = re.compile(r"^v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$")
SHA256_RE = re.compile(r"^[0-9a-f]{64}$")
SHA_RE = re.compile(r"^[0-9a-f]{40}$")
CHECKSUM_LINE_RE = re.compile(r"^([0-9a-f]{64})  ([^\s/\\]+)$")
VER_DOC_RE = re.compile(r"^VER-(\d+)-.*\.md$")
BOT_MENTION_RE = re.compile(r"@[A-Za-z0-9_-]+\[bot\]")
PR_MERGE_RE = re.compile(r"^Merge pull request #(\d+) from \S+")
NOISE_SUBJECT_RE = re.compile(r"^(Merge (branch|remote-tracking branch)\b|entire\b|Entire-Checkpoint)", re.IGNORECASE)


def check_version(channel: str, version: str) -> None:
    if channel not in CHANNELS:
        raise ValueError(f"unknown channel {channel!r}: expected one of {CHANNELS}")
    if channel == "stable":
        if not STABLE_VERSION_RE.fullmatch(version):
            raise ValueError(f"stable version must be X.Y.Z (no pre-release suffix), got {version!r}")
    elif not EARLY_VERSION_RE.fullmatch(version):
        raise ValueError(f"early version must be <base>-dev.<sha7>, got {version!r}")


def release_tag(channel: str, version: str) -> str:
    check_version(channel, version)
    return f"v{version}" if channel == "stable" else EARLY_TAG


def render_title(channel: str, version: str) -> str:
    check_version(channel, version)
    if channel == "stable":
        return f"{PRODUCT} v{version}"
    return f"{PRODUCT} Early ({version})"


def plugin_zip_name(version: str) -> str:
    return f"arb-ide-plugin-{version}.zip"


def bundle_zip_name(target_os: str, arch: str, version: str) -> str:
    return f"arb-{target_os}-{arch}-{version}.zip"


def zip_asset_names(version: str) -> list[str]:
    """The four ZIPs, in body-table order: plugin, then the three OS bundles."""
    return [plugin_zip_name(version)] + [bundle_zip_name(o, a, version) for o, a in OS_TARGETS]


def asset_names(version: str) -> list[str]:
    """All five release assets, in body-table order."""
    return zip_asset_names(version) + [CHECKSUMS_NAME]


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def render_checksums(digests: dict[str, str]) -> str:
    """`sha256sum -c` format, sorted by file name so the output is deterministic."""
    for name, digest in digests.items():
        if not SHA256_RE.fullmatch(digest) or not CHECKSUM_LINE_RE.fullmatch(f"{digest}  {name}"):
            raise ValueError(f"cannot write checksum line for {name!r}: {digest!r}")
    return "".join(f"{digest}  {name}\n" for name, digest in sorted(digests.items()))


def zip_digests(assets_dir: Path, version: str) -> dict[str, str]:
    missing = [n for n in zip_asset_names(version) if not (assets_dir / n).is_file()]
    if missing:
        raise FileNotFoundError(f"missing release ZIP(s) in {assets_dir}: {', '.join(missing)}")
    return {n: sha256_file(assets_dir / n) for n in zip_asset_names(version)}


def write_text_lf(path: Path, text: str) -> None:
    """UTF-8 with LF newlines on every OS (Path.write_text(newline=) needs Python 3.10)."""
    with path.open("w", encoding="utf-8", newline="\n") as fh:
        fh.write(text)


def write_checksums(assets_dir: Path, version: str, out: Path) -> Path:
    """Writes SHA256SUMS.txt for exactly the four release ZIPs of `version`."""
    text = render_checksums(zip_digests(assets_dir, version))
    out.parent.mkdir(parents=True, exist_ok=True)
    write_text_lf(out, text)
    return out


def parse_checksums(text: str) -> tuple[dict[str, str], list[str]]:
    """Strictly parses SHA256SUMS.txt; returns (name -> digest, problems)."""
    digests: dict[str, str] = {}
    problems: list[str] = []
    if text and not text.endswith("\n"):
        problems.append("SHA256SUMS.txt must end with a newline")
    for number, line in enumerate(text.splitlines(), 1):
        match = CHECKSUM_LINE_RE.fullmatch(line)
        if not match:
            problems.append(f"SHA256SUMS.txt line {number} is not '<sha256>  <name>': {line!r}")
            continue
        digest, name = match.groups()
        if name in digests:
            problems.append(f"SHA256SUMS.txt lists {name} twice")
        digests[name] = digest
    return digests, problems


def validate_assets(assets_dir: Path, version: str) -> list[str]:
    """Returns the problems found in `assets_dir`; an empty list means it is a valid release asset set.

    Enforces exactly five files: the four versioned ZIPs plus SHA256SUMS.txt, no stale or extra entry
    (including sub-directories and temp files), and a SHA256SUMS.txt that equals the digests of the ZIPs.
    """
    if not assets_dir.is_dir():
        return [f"assets directory not found: {assets_dir}"]
    expected = asset_names(version)
    present = sorted(p.name for p in assets_dir.iterdir())
    problems = [f"missing asset: {n}" for n in expected if n not in present]
    problems += [f"stale or unexpected asset: {n}" for n in present if n not in expected]
    problems += [f"asset is not a regular file: {n}" for n in present if n in expected and not (assets_dir / n).is_file()]
    if problems:
        return problems
    for name in zip_asset_names(version):
        if (assets_dir / name).stat().st_size == 0:
            problems.append(f"empty asset: {name}")
    listed, parse_problems = parse_checksums((assets_dir / CHECKSUMS_NAME).read_text(encoding="utf-8"))
    problems += parse_problems
    wanted = set(zip_asset_names(version))
    problems += [f"SHA256SUMS.txt is missing {n}" for n in sorted(wanted - set(listed))]
    problems += [f"SHA256SUMS.txt lists unexpected {n}" for n in sorted(set(listed) - wanted)]
    for name in sorted(wanted & set(listed)):
        actual = sha256_file(assets_dir / name)
        if listed[name] != actual:
            problems.append(f"SHA-256 mismatch for {name}: SHA256SUMS.txt={listed[name][:12]} actual={actual[:12]}")
    if not problems and (assets_dir / CHECKSUMS_NAME).read_text(encoding="utf-8") != render_checksums(listed):
        problems.append("SHA256SUMS.txt is not sorted by file name")
    return problems


def format_size(size: int) -> str:
    if size < 1024:
        return f"{size} B"
    value = float(size)
    for unit in ("KiB", "MiB", "GiB"):
        value /= 1024
        if value < 1024 or unit == "GiB":
            return f"{value:.1f} {unit}"
    raise AssertionError("unreachable")


# ---------------------------------------------------------------------------------------------
# Section 2 (変更概要)
# ---------------------------------------------------------------------------------------------

def check_curated_notes(text: str, source: str) -> str:
    """Curated Stable notes sit under `## 2.`, so they must not carry H1/H2 headings or bot noise."""
    body = text.strip()
    if not body:
        raise ValueError(f"{source} is empty")
    for number, line in enumerate(body.splitlines(), 1):
        if re.match(r"^#{1,2}\s", line):
            raise ValueError(f"{source}:{number}: use '###' or deeper headings (the release body owns '#' / '##')")
        if BOT_MENTION_RE.search(line):
            raise ValueError(f"{source}:{number}: bot mention in curated release notes")
    if "<!--" in body:
        raise ValueError(f"{source}: remove the HTML comment left over from docs/releases/TEMPLATE.md")
    return body


def read_curated_notes(repo_root: Path, version: str, notes_file: Path | None = None) -> str:
    path = notes_file or (repo_root / "docs" / "releases" / f"v{version}.md")
    if not path.is_file():
        raise FileNotFoundError(
            f"missing curated release notes {path} (a Stable release requires docs/releases/v{version}.md; "
            "start from docs/releases/TEMPLATE.md)"
        )
    return check_curated_notes(path.read_text(encoding="utf-8"), str(path))


def parse_semver_tag(tag: str) -> tuple[int, int, int] | None:
    match = STABLE_TAG_RE.fullmatch(tag.strip())
    return (int(match.group(1)), int(match.group(2)), int(match.group(3))) if match else None


def find_previous_tag(tags: Sequence[str], current: str) -> str | None:
    """Greatest stable `vX.Y.Z` tag strictly below `current` (a `vX.Y.Z` tag)."""
    here = parse_semver_tag(current)
    if here is None:
        raise ValueError(f"not a stable release tag: {current!r}")
    older = [(parsed, tag.strip()) for tag in tags if (parsed := parse_semver_tag(tag)) is not None and parsed < here]
    return max(older)[1] if older else None


def git_tags(repo_root: Path) -> list[str]:
    out = subprocess.run(
        ["git", "tag", "--list", "v*"], cwd=repo_root, check=True, capture_output=True, text=True
    ).stdout
    return [line for line in out.splitlines() if line.strip()]


def find_ver_doc(repo_root: Path, version: str) -> str | None:
    """`docs/verifications/VER-<n>-v<version>-*.md` (highest VER number), repo-relative, or None."""
    found: list[tuple[int, str]] = []
    folder = repo_root / "docs" / "verifications"
    if folder.is_dir():
        for path in folder.glob(f"VER-*-v{version}-*.md"):
            match = VER_DOC_RE.fullmatch(path.name)
            if match:
                found.append((int(match.group(1)), f"docs/verifications/{path.name}"))
    return max(found)[1] if found else None


Commit = tuple[str, str, str, str]  # (sha, author, subject, body)


def summarize_commits(commits: Sequence[Commit], repo: str, limit: int = MAX_EARLY_CHANGES) -> tuple[list[str], int]:
    """Turns raw commits into at most `limit` Markdown bullets; returns (bullets, omitted_count).

    Merge-commit boilerplate, bot commits and Entire checkpoint noise are dropped; a
    `Merge pull request #N` commit is shown by the PR title (first body line) with a PR link.
    """
    bullets: list[str] = []
    seen: set[str] = set()
    for _sha, author, subject, body in commits:
        subject = subject.strip()
        if author.strip().endswith("[bot]") or BOT_MENTION_RE.search(subject) or not subject:
            continue
        pr_match = PR_MERGE_RE.match(subject)
        pr_number = pr_match.group(1) if pr_match else None
        if pr_match:
            title = next((ln.strip() for ln in body.splitlines() if ln.strip()), "")
            title = title or subject
        elif NOISE_SUBJECT_RE.match(subject):
            continue
        else:
            title = subject
        squash = re.search(r"\s\(#(\d+)\)$", title)
        if squash:
            pr_number, title = squash.group(1), title[: squash.start()]
        title = title.replace("|", "\\|").strip()
        if not title or title in seen or BOT_MENTION_RE.search(title):
            continue
        seen.add(title)
        link = f" ([#{pr_number}](https://github.com/{repo}/pull/{pr_number}))" if pr_number else ""
        bullets.append(f"- {title}{link}")
    return bullets[:limit], max(len(bullets) - limit, 0)


def collect_commits(repo_root: Path, base_ref: str = "origin/main") -> list[Commit]:
    """Commits in `base_ref..HEAD` (first-parent); falls back to recent history when the range is empty."""
    fmt = "%H%x1f%an%x1f%s%x1f%b%x1e"

    def log(args: list[str]) -> list[Commit]:
        proc = subprocess.run(
            ["git", "log", "--first-parent", f"--format={fmt}", *args],
            cwd=repo_root, capture_output=True, text=True,
        )
        if proc.returncode != 0:
            return []
        records = [r.strip("\n") for r in proc.stdout.split("\x1e") if r.strip()]
        commits: list[Commit] = []
        for record in records:
            parts = record.split("\x1f")
            if len(parts) == 4:
                commits.append((parts[0], parts[1], parts[2], parts[3]))
        return commits

    commits = log([f"{base_ref}..HEAD", "-n", "100"])
    return commits or log(["-n", "100", "HEAD"])


def render_early_changes(bullets: Sequence[str], omitted: int, repo: str, sha: str) -> str:
    lines = list(bullets) or ["- 直近の変更はありません。"]
    if omitted:
        lines.append(f"- ほか {omitted} 件")
    lines += ["", f"[Compare（main...{sha[:7]}）](https://github.com/{repo}/compare/main...{sha[:7]})"]
    return "\n".join(lines)


def render_stable_changes(notes: str, repo: str, version: str, previous_tag: str | None) -> str:
    text = notes
    if previous_tag:
        text += f"\n\n**Full Changelog**: https://github.com/{repo}/compare/{previous_tag}...v{version}"
    return text


# ---------------------------------------------------------------------------------------------
# Body
# ---------------------------------------------------------------------------------------------

def channel_blockquote(channel: str, repo: str) -> str:
    if channel == "stable":
        return "> main ブランチの正式リリースです。全配布ゲート（3-OS 実配布 ZIP・Plugin Verifier・Windows 実 GUI・OSS 法務）通過済み。"
    return (
        "> develop ブランチ最新の開発版プレリリースです。3-OS CI 通過済み"
        f"（安定版は [Latest](https://github.com/{repo}/releases/latest) を利用してください）。"
    )


def render_body(
    *,
    channel: str,
    version: str,
    repo: str,
    sha: str,
    run_url: str,
    assets_dir: Path,
    changes_markdown: str,
    ver_doc: str | None = None,
) -> str:
    """Renders the unified four-section release body. `assets_dir` must already be a valid asset set."""
    check_version(channel, version)
    if not SHA_RE.fullmatch(sha):
        raise ValueError(f"commit must be a full 40-character lowercase SHA, got {sha!r}")
    if channel == "early" and not version.endswith(f"-dev.{sha[:7]}"):
        raise ValueError(f"early version {version} does not end with -dev.{sha[:7]}")
    if not re.fullmatch(r"[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+", repo):
        raise ValueError(f"repo must be OWNER/NAME, got {repo!r}")
    if not run_url.startswith("https://"):
        raise ValueError(f"run URL must be https://, got {run_url!r}")
    problems = validate_assets(assets_dir, version)
    if problems:
        raise ValueError("invalid release assets: " + "; ".join(problems))

    tag = release_tag(channel, version)
    ref = tag if channel == "stable" else "develop"
    title = render_title(channel, version)
    verification = f"[Actions 実行]({run_url})"
    if ver_doc:
        match = re.search(r"VER-\d+", ver_doc)
        label = match.group(0) if match else ver_doc
        verification += f" · [{label}](https://github.com/{repo}/blob/{sha}/{ver_doc})"
    channel_label = "Stable (main)" if channel == "stable" else "Early (develop)"
    descriptions = {
        plugin_zip_name(version): "Android Studio プラグイン（3 OS ネイティブ・device-agent 同梱）",
        **{bundle_zip_name(o, a, version): f"{OS_LABELS[o]} {a} 単体版（IDE 不要）" for o, a in OS_TARGETS},
        CHECKSUMS_NAME: "上の 4 つの ZIP の SHA-256（`sha256sum -c` 形式）",
    }
    rows = []
    for name in asset_names(version):
        path = assets_dir / name
        url = f"https://github.com/{repo}/releases/download/{tag}/{name}"
        rows.append(f"| [`{name}`]({url}) | {descriptions[name]} | {format_size(path.stat().st_size)} | `{sha256_file(path)}` |")

    parts = [
        f"# {title}",
        "",
        channel_blockquote(channel, repo),
        "",
        "## 1. リリース情報",
        "",
        "| 項目 | 内容 |",
        "| --- | --- |",
        f"| チャネル | {channel_label} |",
        f"| バージョン | `{version}` |",
        f"| コミット | `{sha}` |",
        f"| 検証 / CI | {verification} |",
        f"| 対応環境 | {SUPPORTED_ENV} |",
        "",
        "## 2. 変更概要",
        "",
        changes_markdown.strip(),
        "",
        "## 3. 配布物（SHA-256）",
        "",
        "| ファイル | 内容 | サイズ | SHA-256 |",
        "| --- | --- | --- | --- |",
        *rows,
        "",
        f"ダウンロード後は `{CHECKSUMS_NAME}` を置いたフォルダーで "
        f"`sha256sum -c {CHECKSUMS_NAME}`（Linux）/ `shasum -a 256 -c {CHECKSUMS_NAME}`（macOS）/ "
        f"`Get-FileHash <ZIP>`（Windows）で照合できます。",
        "",
        "## 4. クイックスタート",
        "",
        f"- **Android Studio**: `Settings → Plugins → ⚙ → Install Plugin from Disk...` で `{plugin_zip_name(version)}` を選びます。",
        "- **IDE なしで使う**: OS 用の ZIP を展開し、ランチャーを起動します。",
        f"  - macOS: `./arb-macos-arm64/start-arb.sh`",
        f"  - Linux: `./arb-linux-x86_64/start-arb.sh`",
        f"  - Windows: `.\\arb-windows-x86_64\\start-arb.ps1`",
        f"- 署名なしの配布物を初めて起動するときの OS 側の確認は "
        f"[README.md の「使う」](https://github.com/{repo}/blob/{ref}/README.md#使う)（`first-run-os-permissions.md` への案内つき）を参照してください。",
        "",
    ]
    return "\n".join(parts)


# ---------------------------------------------------------------------------------------------
# CLI
# ---------------------------------------------------------------------------------------------

def run_self_test() -> int:
    checks = 0

    def quiet_main(argv: Sequence[str]) -> int:
        with contextlib.redirect_stdout(io.StringIO()), contextlib.redirect_stderr(io.StringIO()):
            return main(argv)

    def check(condition: bool, message: str) -> None:
        nonlocal checks
        assert condition, message
        checks += 1

    def raises(fn, *args, exc=ValueError, **kwargs) -> bool:  # type: ignore[no-untyped-def]
        try:
            fn(*args, **kwargs)
        except exc:
            return True
        return False

    # titles
    check(render_title("stable", "1.0.0") == "Android Replay Buffer v1.0.0", "stable title")
    check(render_title("early", "1.1.0-dev.d2750e3") == "Android Replay Buffer Early (1.1.0-dev.d2750e3)", "early title")
    for channel, bad in (("stable", "1.0.0-rc.1"), ("stable", "v1.0.0"), ("stable", "1.0"), ("stable", "1.0.0-alpha.1"),
                         ("stable", "01.0.0"), ("early", "1.1.0"), ("early", "1.1.0-dev.XYZ1234"), ("early", "1.1.0-dev.d2750e"),
                         ("beta", "1.0.0")):
        check(raises(render_title, channel, bad), f"title must reject {channel} {bad!r}")
    check(release_tag("stable", "1.0.0") == "v1.0.0" and release_tag("early", "1.1.0-dev.d2750e3") == "early", "tags")

    # asset names
    check(asset_names("1.0.0") == [
        "arb-ide-plugin-1.0.0.zip", "arb-macos-arm64-1.0.0.zip", "arb-linux-x86_64-1.0.0.zip",
        "arb-windows-x86_64-1.0.0.zip", "SHA256SUMS.txt"], "stable asset names")
    check(len(set(asset_names("1.1.0-dev.d2750e3"))) == 5, "five distinct early asset names")

    # sizes
    check(format_size(0) == "0 B" and format_size(1023) == "1023 B", "size bytes")
    check(format_size(1024) == "1.0 KiB" and format_size(1536) == "1.5 KiB", "size KiB")
    check(format_size(5 * 1024 * 1024) == "5.0 MiB" and format_size(3 * 1024 ** 3) == "3.0 GiB", "size MiB/GiB")

    # checksums: format, order, parsing
    text = render_checksums({"b.zip": "b" * 64, "a.zip": "a" * 64})
    check(text == f"{'a' * 64}  a.zip\n{'b' * 64}  b.zip\n", "checksums are sorted name order")
    check(raises(render_checksums, {"a.zip": "short"}), "short digest rejected")
    check(raises(render_checksums, {"sub/a.zip": "a" * 64}), "path separator rejected")
    parsed, problems = parse_checksums(text)
    check(not problems and parsed == {"a.zip": "a" * 64, "b.zip": "b" * 64}, "round trip")
    _, problems = parse_checksums(text + f"{'c' * 64}  a.zip\n")
    check(any("twice" in p for p in problems), "duplicate line detected")
    _, problems = parse_checksums("deadbeef  a.zip\n")
    check(bool(problems), "malformed line detected")
    _, problems = parse_checksums(text.rstrip("\n"))
    check(any("newline" in p for p in problems), "missing trailing newline detected")

    # asset directory validation
    def make_assets(root: Path, version: str) -> Path:
        root.mkdir(parents=True, exist_ok=True)
        for index, name in enumerate(zip_asset_names(version)):
            (root / name).write_bytes(f"zip-{index}-{name}".encode() * (index + 1) * 40)
        write_checksums(root, version, root / CHECKSUMS_NAME)
        return root

    sha = "d2750e33" + "0" * 32
    sha7 = sha[:7]
    early_version = f"1.1.0-dev.{sha7}"
    with tempfile.TemporaryDirectory(prefix="arb-release-manifest-") as tmp_str:
        tmp = Path(tmp_str)
        for version in ("1.0.0", early_version):
            assets = make_assets(tmp / f"assets-{version}", version)
            check(validate_assets(assets, version) == [], f"valid asset set for {version}")
            check((assets / CHECKSUMS_NAME).read_text(encoding="utf-8").count("\n") == 4, "4 checksum lines")
            # the file is verifiable by the standard tool format: every line names one of the 4 ZIPs
            listed, _ = parse_checksums((assets / CHECKSUMS_NAME).read_text(encoding="utf-8"))
            check(set(listed) == set(zip_asset_names(version)), "SHA256SUMS.txt covers exactly the 4 ZIPs")
            check(all(sha256_file(assets / n) == d for n, d in listed.items()), "digests match files")

            def broken(mutate, label: str) -> None:  # type: ignore[no-untyped-def]
                copy = tmp / f"broken-{label}-{version}"
                copy.mkdir()
                for item in assets.iterdir():
                    (copy / item.name).write_bytes(item.read_bytes())
                mutate(copy)
                found = validate_assets(copy, version)
                check(bool(found), f"{label} must be rejected ({version})")

            broken(lambda d: (d / zip_asset_names(version)[1]).unlink(), "missing zip")
            broken(lambda d: (d / CHECKSUMS_NAME).unlink(), "missing checksums")
            broken(lambda d: (d / "arb-linux-x86_64.zip").write_bytes(b"legacy"), "stale unversioned zip")
            broken(lambda d: (d / "SHA256SUMS-zips.txt").write_text("x"), "extra file")
            broken(lambda d: (d / "nested").mkdir(), "extra directory")
            broken(lambda d: (d / zip_asset_names(version)[2]).write_bytes(b"tampered"), "tampered zip")
            broken(lambda d: (d / CHECKSUMS_NAME).write_text(("0" if (d / CHECKSUMS_NAME).read_text(encoding="utf-8")[0] != "0" else "1") + (d / CHECKSUMS_NAME).read_text(encoding="utf-8")[1:]), "edited checksums")
            broken(lambda d: (d / CHECKSUMS_NAME).write_text("".join(sorted((d / CHECKSUMS_NAME).read_text(encoding="utf-8").splitlines(True), reverse=True))), "unsorted checksums")
            broken(lambda d: (d / CHECKSUMS_NAME).write_text((d / CHECKSUMS_NAME).read_text(encoding="utf-8") * 2), "duplicate checksum lines")
            broken(lambda d: (d / zip_asset_names(version)[0]).write_bytes(b""), "empty zip")
        check(validate_assets(tmp / "nope", "1.0.0") != [], "missing directory rejected")
        check(raises(write_checksums, tmp / "assets-1.0.0", "1.0.1", tmp / "x.txt", exc=FileNotFoundError), "checksums need all 4 zips")

        # previous tag
        tags = ["v0.1.0-dev.a49bef8", "v0.2.0", "v1.0.0", "v1.0.1", "v1.0.0-rc.1", "early", "v2-early", "legacy-ops-main", "v1.10.0", "v1.2.0"]
        check(find_previous_tag(tags, "v1.0.0") == "v0.2.0", "previous of v1.0.0")
        check(find_previous_tag(tags, "v1.10.0") == "v1.2.0", "semver ordering is numeric")
        check(find_previous_tag(tags, "v0.2.0") is None, "no previous tag")
        check(raises(find_previous_tag, tags, "early"), "current must be a stable tag")

        # curated notes
        check(check_curated_notes("\n### 主な変更\n- a\n", "t") == "### 主な変更\n- a", "curated notes accepted")
        check(raises(check_curated_notes, "# title\nx", "t"), "H1 rejected")
        check(raises(check_curated_notes, "## 2. x", "t"), "H2 rejected")
        check(raises(check_curated_notes, "thanks @entire[bot]", "t"), "bot mention rejected")
        check(raises(check_curated_notes, "  \n", "t"), "empty notes rejected")
        check(raises(check_curated_notes, "<!-- template -->\n### x", "t"), "template comment rejected")
        check(raises(read_curated_notes, tmp, "1.0.0", exc=FileNotFoundError), "missing curated notes fail fast")
        (tmp / "docs" / "releases").mkdir(parents=True)
        (tmp / "docs" / "releases" / "v1.0.0.md").write_text("### ハイライト\n- 初回正式版\n", encoding="utf-8")
        check(read_curated_notes(tmp, "1.0.0") == "### ハイライト\n- 初回正式版", "curated notes read")

        # VER doc discovery
        (tmp / "docs" / "verifications").mkdir(parents=True)
        for name in ("VER-34-main-release-gate.md", "VER-35-v1.0.0-main-release-gate.md", "VER-36-v1.0.0-rerun.md", "VER-37-v1.0.1-x.md"):
            (tmp / "docs" / "verifications" / name).write_text("x", encoding="utf-8")
        check(find_ver_doc(tmp, "1.0.0") == "docs/verifications/VER-36-v1.0.0-rerun.md", "highest VER for the version")
        check(find_ver_doc(tmp, "9.9.9") is None, "no VER doc")

        # commit summary
        commits: list[Commit] = [
            ("1" * 40, "shinma06", "Merge pull request #618 from shinma06/pdd-kit", "ci(pdd): Verus 軌を追加する\n\nbody"),
            ("2" * 40, "entire[bot]", "chore: checkpoint", ""),
            ("3" * 40, "shinma06", "Merge branch 'main' into develop", ""),
            ("4" * 40, "shinma06", "fix(ide): 保存の失敗表示を直す (#617)", ""),
            ("5" * 40, "shinma06", "Entire-Checkpoint: abc", ""),
            ("6" * 40, "shinma06", "docs: 手順を更新する", ""),
            ("7" * 40, "shinma06", "docs: 手順を更新する", ""),
            ("8" * 40, "shinma06", "feat: a | b", ""),
        ]
        bullets, omitted = summarize_commits(commits, "o/r")
        check(bullets == [
            "- ci(pdd): Verus 軌を追加する ([#618](https://github.com/o/r/pull/618))",
            "- fix(ide): 保存の失敗表示を直す ([#617](https://github.com/o/r/pull/617))",
            "- docs: 手順を更新する",
            "- feat: a \\| b",
        ] and omitted == 0, f"commit summary {bullets}")
        many: list[Commit] = [(f"{i:040x}", "u", f"feat: change {i}", "") for i in range(1, 15)]
        bullets, omitted = summarize_commits(many, "o/r")
        check(len(bullets) == 10 and omitted == 4, "limit 10 with omitted count")
        check(summarize_commits([], "o/r") == ([], 0), "empty commit list")
        check("ほか 4 件" in render_early_changes(bullets, omitted, "o/r", sha), "omitted line rendered")
        check("compare/main...d2750e3" in render_early_changes([], 0, "o/r", sha) and "直近の変更はありません" in render_early_changes([], 0, "o/r", sha), "empty early changes")
        check("compare/v0.2.0...v1.0.0" in render_stable_changes("n", "o/r", "1.0.0", "v0.2.0"), "stable compare link")
        check("Full Changelog" not in render_stable_changes("n", "o/r", "1.0.0", None), "no compare link without previous tag")

        # body: both channels share one four-section structure
        notes = check_curated_notes("### ハイライト\n- 初回正式版", "t")
        stable_assets = tmp / "assets-1.0.0"
        early_assets = tmp / f"assets-{early_version}"
        stable_body = render_body(
            channel="stable", version="1.0.0", repo="o/r", sha=sha, run_url="https://github.com/o/r/actions/runs/1",
            assets_dir=stable_assets, changes_markdown=render_stable_changes(notes, "o/r", "1.0.0", "v0.2.0"),
            ver_doc="docs/verifications/VER-35-v1.0.0-main-release-gate.md",
        )
        early_body = render_body(
            channel="early", version=early_version, repo="o/r", sha=sha, run_url="https://github.com/o/r/actions/runs/2",
            assets_dir=early_assets, changes_markdown=render_early_changes(bullets, omitted, "o/r", sha),
        )
        for body, heading in ((stable_body, "# Android Replay Buffer v1.0.0\n"), (early_body, f"# Android Replay Buffer Early ({early_version})\n")):
            check(body.startswith(heading), "heading")
            h2 = [ln for ln in body.splitlines() if ln.startswith("## ")]
            check(h2 == ["## 1. リリース情報", "## 2. 変更概要", "## 3. 配布物（SHA-256）", "## 4. クイックスタート"], f"four sections {h2}")
            check(sum(1 for ln in body.splitlines() if ln.startswith("> ")) == 1, "exactly one channel blockquote")
            check("@entire" not in body and "generate-notes" not in body, "no bot noise")
            check(SUPPORTED_ENV in body, "supported environment row")
        check("> main ブランチの正式リリースです。全配布ゲート（3-OS 実配布 ZIP・Plugin Verifier・Windows 実 GUI・OSS 法務）通過済み。" in stable_body, "stable blockquote")
        check("> develop ブランチ最新の開発版プレリリースです。3-OS CI 通過済み（安定版は [Latest](https://github.com/o/r/releases/latest) を利用してください）。" in early_body, "early blockquote")
        check("| チャネル | Stable (main) |" in stable_body and "| チャネル | Early (develop) |" in early_body, "channel row")
        check(f"| コミット | `{sha}` |" in stable_body and f"| コミット | `{sha}` |" in early_body, "full sha row")
        check("[VER-35](https://github.com/o/r/blob/" in stable_body and "VER-" not in early_body, "VER link only for stable when provided")
        check("compare/v0.2.0...v1.0.0" in stable_body and f"compare/main...{sha7}" in early_body, "compare links")
        for body, version, tag in ((stable_body, "1.0.0", "v1.0.0"), (early_body, early_version, "early")):
            table_rows = [ln for ln in body.split("## 3.")[1].split("## 4.")[0].splitlines() if ln.startswith("| [`")]
            check(len(table_rows) == 5, f"five asset rows, got {len(table_rows)}")
            for name, row in zip(asset_names(version), table_rows):
                check(f"https://github.com/o/r/releases/download/{tag}/{name}" in row, f"download URL for {name}")
                path = (stable_assets if tag == "v1.0.0" else early_assets) / name
                check(sha256_file(path) in row and format_size(path.stat().st_size) in row, f"size and sha256 for {name}")
        check("README.md#使う" in stable_body and "blob/v1.0.0/README.md" in stable_body and "blob/develop/README.md" in early_body, "quickstart README link")
        check("start-arb.sh" in stable_body and "start-arb.ps1" in stable_body, "quickstart launchers")
        check(raises(render_body, channel="early", version=early_version, repo="o/r", sha="a" * 40, run_url="https://x", assets_dir=early_assets, changes_markdown="x"), "early version must match the commit")
        check(raises(render_body, channel="stable", version="1.0.0", repo="o/r", sha="abc", run_url="https://x", assets_dir=stable_assets, changes_markdown="x"), "short sha rejected")
        (stable_assets / "extra.txt").write_text("x")
        check(raises(render_body, channel="stable", version="1.0.0", repo="o/r", sha=sha, run_url="https://x", assets_dir=stable_assets, changes_markdown="x"), "stale asset blocks the body")
        (stable_assets / "extra.txt").unlink()

        # CLI end to end
        out = tmp / "out"
        rc = quiet_main([
            "--channel", "stable", "--version", "1.0.0", "--repo", "o/r", "--sha", sha, "--run-url", "https://github.com/o/r/actions/runs/1",
            "--validate-assets", str(stable_assets), "--repo-root", str(tmp), "--prev-tag", "v0.2.0",
            "--title-out", str(out / "title.txt"), "--body-out", str(out / "body.md"),
        ])
        check(rc == 0 and (out / "title.txt").read_text(encoding="utf-8") == "Android Replay Buffer v1.0.0", "cli title")
        cli_body = (out / "body.md").read_text(encoding="utf-8")
        check("初回正式版" in cli_body and "VER-36" in cli_body and "compare/v0.2.0...v1.0.0" in cli_body, "cli body embeds curated notes")
        check(quiet_main(["--channel", "stable", "--version", "9.9.9", "--repo", "o/r", "--sha", sha, "--run-url", "https://x.test/r",
                    "--validate-assets", str(stable_assets), "--repo-root", str(tmp), "--body-out", str(out / "x.md")]) != 0,
              "cli fails fast without curated notes / matching assets")
        changes = tmp / "changes.txt"
        changes.write_text("- 変更 A\n変更 B\n\n", encoding="utf-8")
        rc = quiet_main([
            "--channel", "early", "--version", early_version, "--repo", "o/r", "--sha", sha, "--run-url", "https://github.com/o/r/actions/runs/2",
            "--validate-assets", str(early_assets), "--changes-file", str(changes), "--body-out", str(out / "early.md"),
        ])
        early_cli = (out / "early.md").read_text(encoding="utf-8")
        check(rc == 0 and "- 変更 A" in early_cli and "- 変更 B" in early_cli, "cli early body from --changes-file")
        fresh = tmp / "fresh"
        fresh.mkdir()
        for name in zip_asset_names("1.0.0"):
            (fresh / name).write_bytes((stable_assets / name).read_bytes())
        check(quiet_main(["--channel", "stable", "--version", "1.0.0", "--assets-dir", str(fresh), "--checksums-out", str(fresh / CHECKSUMS_NAME)]) == 0
              and validate_assets(fresh, "1.0.0") == [], "cli --checksums-out then --validate-assets")
        check(quiet_main(["--channel", "stable", "--version", "1.0.0", "--validate-assets", str(tmp / "assets-1.0.0")]) == 0, "cli validate ok")
        (fresh / "stale.zip").write_bytes(b"x")
        check(quiet_main(["--channel", "stable", "--version", "1.0.0", "--validate-assets", str(fresh)]) != 0, "cli validate rejects stale file")

    print(f"release_manifest.py --self-test: OK ({checks} checks: titles, 5-asset set, SHA256SUMS, stale/duplicate rejection, "
          "four-section body for stable and early, curated notes, commit summary, CLI)")
    return 0


def read_changes_file(path: Path) -> tuple[list[str], int]:
    bullets = []
    for line in path.read_text(encoding="utf-8").splitlines():
        text = re.sub(r"^\s*[-*]\s+", "", line).strip()
        if text:
            if BOT_MENTION_RE.search(text):
                raise ValueError(f"{path}: bot mention in changes: {text!r}")
            bullets.append(f"- {text}")
    return bullets[:MAX_EARLY_CHANGES], max(len(bullets) - MAX_EARLY_CHANGES, 0)


def parse_args(argv: Sequence[str] | None) -> argparse.Namespace:
    ap = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--self-test", action="store_true", help="run the built-in tests and exit")
    ap.add_argument("--channel", choices=CHANNELS, help="stable (main, tag vX.Y.Z) or early (develop, tag early)")
    ap.add_argument("--version", help="X.Y.Z (stable) or <base>-dev.<sha7> (early); the <ver> of every asset name")
    ap.add_argument("--repo", help="OWNER/NAME for links")
    ap.add_argument("--sha", help="full 40-character commit SHA the release was built from")
    ap.add_argument("--run-url", help="GitHub Actions run URL")
    ap.add_argument("--repo-root", type=Path, default=Path(__file__).resolve().parent.parent.parent, help="repository root (docs/releases, docs/verifications, git)")
    ap.add_argument("--assets-dir", type=Path, help="directory with the release assets (4 ZIPs [+ SHA256SUMS.txt])")
    ap.add_argument("--validate-assets", type=Path, metavar="DIR", help="require DIR to hold exactly the 5 release assets; also the default --assets-dir")
    ap.add_argument("--checksums-out", type=Path, help="write SHA256SUMS.txt for the 4 ZIPs in --assets-dir")
    ap.add_argument("--print-title", action="store_true", help="print the release title")
    ap.add_argument("--title-out", type=Path, help="write the release title (no trailing newline)")
    ap.add_argument("--body-out", type=Path, help="write the release body (needs --repo --sha --run-url and valid assets)")
    ap.add_argument("--print-asset-names", action="store_true", help="print the 5 expected asset names, one per line")
    ap.add_argument("--notes-file", type=Path, help="stable: curated notes (default docs/releases/v<ver>.md)")
    ap.add_argument("--ver-doc", help="stable: docs/verifications/VER-*.md to link, 'auto' (default) to discover it, 'none' to omit")
    ap.add_argument("--prev-tag", default="auto", help="stable: previous tag for the Full Changelog link: 'auto' (from git tags), 'none', or vX.Y.Z")
    ap.add_argument("--changes-file", type=Path, help="early: one change per line instead of reading git history")
    ap.add_argument("--base-ref", default="origin/main", help="early: base ref of the change range (default origin/main)")
    return ap.parse_args(argv)


def main(argv: Sequence[str] | None = None) -> int:
    args = parse_args(argv)
    if args.self_test:
        return run_self_test()
    try:
        if not args.channel or not args.version:
            raise ValueError("--channel and --version are required")
        check_version(args.channel, args.version)
        if args.print_asset_names:
            print("\n".join(asset_names(args.version)))
        if args.print_title:
            print(render_title(args.channel, args.version))
        if args.title_out:
            args.title_out.parent.mkdir(parents=True, exist_ok=True)
            write_text_lf(args.title_out, render_title(args.channel, args.version))
        assets_dir = args.assets_dir or args.validate_assets
        if args.checksums_out:
            if assets_dir is None:
                raise ValueError("--checksums-out needs --assets-dir")
            write_checksums(assets_dir, args.version, args.checksums_out)
            print(f"wrote {args.checksums_out}")
        if args.validate_assets or args.body_out:
            target = args.validate_assets or assets_dir
            if target is None:
                raise ValueError("--body-out needs --assets-dir or --validate-assets")
            problems = validate_assets(target, args.version)
            if problems:
                for problem in problems:
                    print(f"ERROR: {problem}", file=sys.stderr)
                return 1
            print(f"release assets OK: {', '.join(asset_names(args.version))}")
        if args.body_out:
            if not (args.repo and args.sha and args.run_url):
                raise ValueError("--body-out needs --repo, --sha and --run-url")
            repo_root: Path = args.repo_root
            ver_doc: str | None = None
            if args.channel == "stable":
                notes = read_curated_notes(repo_root, args.version, args.notes_file)
                if args.ver_doc in (None, "auto"):
                    ver_doc = find_ver_doc(repo_root, args.version)
                elif args.ver_doc != "none":
                    ver_doc = args.ver_doc
                previous = None
                if args.prev_tag == "auto":
                    previous = find_previous_tag(git_tags(repo_root), f"v{args.version}")
                elif args.prev_tag != "none":
                    if parse_semver_tag(args.prev_tag) is None:
                        raise ValueError(f"--prev-tag must be vX.Y.Z, got {args.prev_tag!r}")
                    previous = args.prev_tag
                changes = render_stable_changes(notes, args.repo, args.version, previous)
            else:
                if args.changes_file:
                    bullets, omitted = read_changes_file(args.changes_file)
                else:
                    bullets, omitted = summarize_commits(collect_commits(repo_root, args.base_ref), args.repo)
                changes = render_early_changes(bullets, omitted, args.repo, args.sha)
            body = render_body(
                channel=args.channel, version=args.version, repo=args.repo, sha=args.sha, run_url=args.run_url,
                assets_dir=target, changes_markdown=changes, ver_doc=ver_doc,
            )
            args.body_out.parent.mkdir(parents=True, exist_ok=True)
            write_text_lf(args.body_out, body)
            print(f"wrote {args.body_out}")
    except (ValueError, FileNotFoundError, subprocess.CalledProcessError) as err:
        print(f"ERROR: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

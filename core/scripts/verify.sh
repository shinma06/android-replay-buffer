#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CORE_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
REPO_ROOT="$(cd "${CORE_DIR}/.." && pwd)"

if command -v sara >/dev/null 2>&1; then
    SARA_BIN="$(command -v sara)"
elif [[ -x "${HOME}/.cargo/bin/sara" ]]; then
    SARA_BIN="${HOME}/.cargo/bin/sara"
else
    echo "ERROR: sara not found in PATH or ~/.cargo/bin/sara. Install with: cargo install sara-cli --no-default-features --locked" >&2
    exit 1
fi

echo "==> [1/12] cargo fmt --check"
cargo fmt --manifest-path "${CORE_DIR}/Cargo.toml" --all --check

echo "==> [2/12] cargo clippy --all-targets -- -D warnings"
cargo clippy --manifest-path "${CORE_DIR}/Cargo.toml" --workspace --all-targets -- -D warnings

echo "==> [3/12] cargo test"
cargo test --manifest-path "${CORE_DIR}/Cargo.toml" --workspace

echo "==> [4/12] license check (GPL/AGPL-free guard: Cargo + pip pins + Gradle runtime + NOTICE inventory)"
python3 "${CORE_DIR}/scripts/check-licenses.py" --self-test
python3 "${CORE_DIR}/scripts/check-licenses.py" --manifest-path "${CORE_DIR}/Cargo.toml"

echo "==> [5/12] architecture structural guards (RS-1..RS-12, self-test)"
python3 "${CORE_DIR}/scripts/check-architecture.py" --self-test
python3 "${CORE_DIR}/scripts/check-architecture.py"

echo "==> [6/12] workflow guards (WF-1 required checks, WF-2 release literals, WF-3 PR title; self-test)"
python3 "${CORE_DIR}/scripts/check-workflows.py" --self-test
python3 "${CORE_DIR}/scripts/check-workflows.py"

echo "==> [7/12] PDD Kit anti-cheat self-test (every rule catches its bypass)"
python3 "${CORE_DIR}/scripts/pdd-check.py" --self-test

echo "==> [8/12] PDD Kit static gates (manifest lockstep + arb-verified anti-cheat; no Verus needed)"
python3 "${CORE_DIR}/scripts/pdd-check.py" --static-only

echo "==> [9/12] sara check --strict"
(cd "${REPO_ROOT}" && "${SARA_BIN}" check --strict -c docs/sara.toml)

echo "==> [10/12] REQ -> downstream SPEC coverage check"
(cd "${REPO_ROOT}" && "${SARA_BIN}" report matrix --format json -c docs/sara.toml) | python3 -c '
import json, sys
data = json.load(sys.stdin)
reqs = {r["source_id"] for r in data.get("rows", []) if r.get("source_type") == "Requirement"}
satisfied = {
    t["id"]
    for r in data.get("rows", [])
    if r.get("source_type") == "Specification"
    for t in r.get("targets", [])
    if t.get("relationship") == "satisfies" and t.get("target_type") == "Requirement"
}
if not reqs:
    print("ERROR: no Requirement items found in sara traceability graph", file=sys.stderr)
    sys.exit(1)
orphans = sorted(reqs - satisfied)
if orphans:
    joined = ", ".join(orphans)
    print(f"ERROR: orphan REQ items without downstream SPEC: {joined}", file=sys.stderr)
    sys.exit(1)
print(f"req-coverage-check: OK ({len(reqs)}/{len(reqs)} REQ items satisfied by downstream SPEC)")
'

echo "==> [11/12] release assets: title/body/SHA256SUMS generator and packager self-tests"
python3 "${CORE_DIR}/scripts/release_manifest.py" --self-test
python3 "${CORE_DIR}/scripts/package_distribution.py" --self-test

echo "==> [12/12] MCP stdio catalog and schemas on the real arbd + arb-cli (4 protocol versions)"
"${CORE_DIR}/scripts/check-mcp-schema.sh"
# The schema check above installs the pinned venv; its installed METADATA must match the pin licenses.
python3 "${CORE_DIR}/scripts/check-licenses.py" --manifest-path "${CORE_DIR}/Cargo.toml" \
    --pip-venv "${ARB_MCP_SCHEMA_VENV:-${CORE_DIR}/target/mcp-schema-venv}" --pip-require-venv

echo "==> ALL VERIFICATION GATES PASSED"

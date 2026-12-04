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

echo "==> [1/11] cargo fmt --check"
cargo fmt --manifest-path "${CORE_DIR}/Cargo.toml" --all --check

echo "==> [2/11] cargo clippy --all-targets -- -D warnings"
cargo clippy --manifest-path "${CORE_DIR}/Cargo.toml" --workspace --all-targets -- -D warnings

echo "==> [3/11] cargo test"
cargo test --manifest-path "${CORE_DIR}/Cargo.toml" --workspace

echo "==> [4/11] license check (GPL/AGPL-free guard)"
python3 "${CORE_DIR}/scripts/check-licenses.py" --manifest-path "${CORE_DIR}/Cargo.toml"

echo "==> [5/11] architecture structural guards (RS-1..RS-7, RS-7 self-test)"
python3 "${CORE_DIR}/scripts/check-architecture.py" --self-test
python3 "${CORE_DIR}/scripts/check-architecture.py"

echo "==> [6/11] PDD Kit anti-cheat self-test (every rule catches its bypass)"
python3 "${CORE_DIR}/scripts/pdd-check.py" --self-test

echo "==> [7/11] PDD Kit static gates (manifest lockstep + arb-verified anti-cheat; no Verus needed)"
python3 "${CORE_DIR}/scripts/pdd-check.py" --static-only

echo "==> [8/11] sara check --strict"
(cd "${REPO_ROOT}" && "${SARA_BIN}" check --strict -c docs/sara.toml)

echo "==> [9/11] REQ -> downstream SPEC coverage check"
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

echo "==> [10/11] release assets: title/body/SHA256SUMS generator and packager self-tests"
python3 "${CORE_DIR}/scripts/release_manifest.py" --self-test
python3 "${CORE_DIR}/scripts/package_distribution.py" --self-test

echo "==> [11/11] MCP stdio catalog and schemas on the real arbd + arb-cli (4 protocol versions)"
"${CORE_DIR}/scripts/check-mcp-schema.sh"

echo "==> ALL VERIFICATION GATES PASSED"

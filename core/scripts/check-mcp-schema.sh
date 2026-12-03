#!/usr/bin/env bash
# Runs check-mcp-trim-schema.py with the pinned packages of mcp-schema-requirements.txt in a
# virtual environment of its own, so the gate behaves the same on every machine and never
# depends on the system Python packages.
#
# Needs the debug `arbd` and `arb-cli` (`cargo test --workspace` builds both, as does
# `cargo build -p arbd -p arb-cli`). Arguments are passed on to the Python script.
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
CORE_DIR="$(cd "${SCRIPT_DIR}/.." && pwd)"
VENV="${ARB_MCP_SCHEMA_VENV:-${CORE_DIR}/target/mcp-schema-venv}"

venv_python() {
    local candidate
    for candidate in "${VENV}/bin/python" "${VENV}/Scripts/python.exe"; do
        if [[ -x "${candidate}" ]] && "${candidate}" -c 'import sys' >/dev/null 2>&1; then
            echo "${candidate}"
            return 0
        fi
    done
    return 1
}

if ! PYTHON="$(venv_python)"; then
    python3 -m venv --clear "${VENV}"
    PYTHON="$(venv_python)"
fi
"${PYTHON}" -m pip install --quiet --disable-pip-version-check -r "${SCRIPT_DIR}/mcp-schema-requirements.txt"
exec "${PYTHON}" "${SCRIPT_DIR}/check-mcp-trim-schema.py" "$@"

#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

if [[ -z "${VIRTUAL_ENV:-}" ]]; then
    if [[ -f "$SCRIPT_DIR/.venv/bin/activate" ]]; then
        # shellcheck disable=SC1091
        source "$SCRIPT_DIR/.venv/bin/activate"
    elif [[ -f "$HOME/.venv/bin/activate" ]]; then
        # shellcheck disable=SC1091
        source "$HOME/.venv/bin/activate"
    fi
fi

PYTHON_BIN="python3"
if command -v python >/dev/null 2>&1; then
    PYTHON_BIN="python"
fi

exec "$PYTHON_BIN" "$SCRIPT_DIR/dictate.py" "$@"

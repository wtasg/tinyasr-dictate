#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DRY_RUN=1
APP_ARGS=()

usage() {
    cat <<EOF
Usage: $(basename "$0") [--dry-run | --execute] [-- <dictate.py args>]

Launches TinyASR Dictate using an active venv, .venv, \$HOME/.venv, or system python3.

Options:
  --dry-run   Print the command that would be executed (default).
  --execute   Actually launch dictate.py.
  -h, --help  Show this help message and exit.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run)
            DRY_RUN=1
            shift
            ;;
        --execute)
            DRY_RUN=0
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        --)
            shift
            APP_ARGS+=("$@")
            break
            ;;
        *)
            APP_ARGS+=("$1")
            shift
            ;;
    esac
done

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

CMD=("$PYTHON_BIN" "$SCRIPT_DIR/dictate.py" "${APP_ARGS[@]}")

if [[ "$DRY_RUN" -eq 1 ]]; then
    printf '[dry-run]'
    printf ' %q' "${CMD[@]}"
    printf '\n'
    echo "Re-run with --execute to launch."
    exit 0
fi

exec "${CMD[@]}"

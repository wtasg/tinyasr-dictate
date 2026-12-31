#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
DRY_RUN=1
APP_ARGS=()

usage() {
    cat <<EOF
Usage: $(basename "$0") [--dry-run | --execute] [-- <tinyasr-dictate args>]

Runs the tinyasr-dictate binary (prefers target/release, then PATH, then cargo run).

Options:
  --dry-run   Print the command without executing (default).
  --execute   Actually launch tinyasr-dictate.
  -h, --help  Show this help message and exit.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run) DRY_RUN=1; shift ;;
        --execute) DRY_RUN=0; shift ;;
        -h|--help) usage; exit 0 ;;
        --) shift; APP_ARGS+=("$@"); break ;;
        *) APP_ARGS+=("$1"); shift ;;
    esac
done

if [[ -x "$REPO_DIR/target/release/tinyasr-dictate" ]]; then
    CMD=("$REPO_DIR/target/release/tinyasr-dictate" "${APP_ARGS[@]}")
elif command -v tinyasr-dictate >/dev/null 2>&1; then
    CMD=("$(command -v tinyasr-dictate)" "${APP_ARGS[@]}")
else
    CMD=(cargo run --release --manifest-path "$REPO_DIR/Cargo.toml" -- "${APP_ARGS[@]}")
fi

if [[ "$DRY_RUN" -eq 1 ]]; then
    printf '[dry-run]'
    printf ' %q' "${CMD[@]}"
    printf '\n'
    echo "Re-run with --execute to launch."
    exit 0
fi

exec "${CMD[@]}"

#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DRY_RUN=1
RUN_SETUP=0
PACK="en-ru-uk"

usage() {
    cat <<EOF
Usage: $(basename "$0") [--dry-run | --execute] [--setup] [--pack NAME]

Builds and installs the tinyasr-dictate Rust binary via cargo install --path .

Options:
  --dry-run      Print commands without executing (default).
  --execute      Install tinyasr-dictate into ~/.cargo/bin.
  --setup        Also run \`tinyasr-dictate setup\` after installing.
  --pack NAME    TinyASR model pack for --setup (default: en-ru-uk).
  -h, --help     Show this help message and exit.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run) DRY_RUN=1; shift ;;
        --execute) DRY_RUN=0; shift ;;
        --setup) RUN_SETUP=1; shift ;;
        --pack) PACK="$2"; shift 2 ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Error: unknown argument '$1'" >&2; usage >&2; exit 1 ;;
    esac
done

run_cmd() {
    if [[ "$DRY_RUN" -eq 1 ]]; then
        printf '[dry-run]'
        printf ' %q' "$@"
        printf '\n'
    else
        "$@"
    fi
}

run_cmd cargo install --path "$SCRIPT_DIR" --force
if [[ "$RUN_SETUP" -eq 1 ]]; then
    run_cmd tinyasr-dictate setup --pack "$PACK"
fi

if [[ "$DRY_RUN" -eq 1 ]]; then
    echo "Dry run complete. Re-run with --execute to install."
fi

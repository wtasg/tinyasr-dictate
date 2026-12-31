#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
DRY_RUN=1
PROFILE="release"

usage() {
    cat <<EOF
Usage: $(basename "$0") [--dry-run | --execute] [--release | --debug]

Builds the tinyasr-dictate Rust binary.

Options:
  --dry-run   Print commands without executing (default).
  --execute   Actually run the build.
  --release   Build optimized release binary (default).
  --debug     Build debug binary.
  -h, --help  Show this help message and exit.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run) DRY_RUN=1; shift ;;
        --execute) DRY_RUN=0; shift ;;
        --release) PROFILE="release"; shift ;;
        --debug) PROFILE="debug"; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Error: unknown argument '$1'" >&2; usage >&2; exit 1 ;;
    esac
done

CMD=(cargo build)
if [[ "$PROFILE" == "release" ]]; then
    CMD+=(--release)
fi

if [[ "$DRY_RUN" -eq 1 ]]; then
    printf '[dry-run] (cd %q &&' "$REPO_DIR"
    printf ' %q' "${CMD[@]}"
    printf ')\n'
    echo "Re-run with --execute to build."
    exit 0
fi

cd "$REPO_DIR"
"${CMD[@]}"
echo "Built: $REPO_DIR/target/$PROFILE/tinyasr-dictate"

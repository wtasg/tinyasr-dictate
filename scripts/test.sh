#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_DIR="$(cd "$SCRIPT_DIR/.." && pwd)"
DRY_RUN=1
RUN_CLIPPY=0
RUN_RELEASE=0

usage() {
    cat <<EOF
Usage: $(basename "$0") [--dry-run | --execute] [--clippy] [--release]

Runs the tinyasr-dictate Rust test suite.

Options:
  --dry-run   Print commands without executing (default).
  --execute   Actually run tests.
  --clippy    Also run cargo clippy --all-targets.
  --release   Run tests with --release.
  -h, --help  Show this help message and exit.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run) DRY_RUN=1; shift ;;
        --execute) DRY_RUN=0; shift ;;
        --clippy) RUN_CLIPPY=1; shift ;;
        --release) RUN_RELEASE=1; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Error: unknown argument '$1'" >&2; usage >&2; exit 1 ;;
    esac
done

run_cmd() {
    if [[ "$DRY_RUN" -eq 1 ]]; then
        printf '[dry-run] (cd %q &&' "$REPO_DIR"
        printf ' %q' "$@"
        printf ')\n'
    else
        (cd "$REPO_DIR" && "$@")
    fi
}

TEST_CMD=(cargo test)
if [[ "$RUN_RELEASE" -eq 1 ]]; then
    TEST_CMD+=(--release)
fi

run_cmd "${TEST_CMD[@]}"
if [[ "$RUN_CLIPPY" -eq 1 ]]; then
    run_cmd cargo clippy --all-targets
fi

if [[ "$DRY_RUN" -eq 1 ]]; then
    echo "Re-run with --execute to run tests."
fi

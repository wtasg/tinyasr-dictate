#!/usr/bin/env bash
set -euo pipefail

DRY_RUN=1
SIGNAL="TERM"

usage() {
    cat <<EOF
Usage: $(basename "$0") [--dry-run | --execute] [--force]

Stops running tinyasr-dictate processes.

Options:
  --dry-run   Show matching processes and commands without stopping (default).
  --execute   Send signal to stop matching processes.
  --force     Send SIGKILL instead of SIGTERM.
  -h, --help  Show this help message and exit.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run) DRY_RUN=1; shift ;;
        --execute) DRY_RUN=0; shift ;;
        --force) SIGNAL="KILL"; shift ;;
        -h|--help) usage; exit 0 ;;
        *) echo "Error: unknown argument '$1'" >&2; usage >&2; exit 1 ;;
    esac
done

PIDS="$(pgrep -x tinyasr-dictate || true)"

if [[ -z "$PIDS" ]]; then
    echo "No running tinyasr-dictate processes found."
    exit 0
fi

echo "Matching processes:"
ps -p "$(echo "$PIDS" | paste -sd, -)" -o pid,stat,cmd || true

CMD=(kill "-$SIGNAL" $PIDS)

if [[ "$DRY_RUN" -eq 1 ]]; then
    printf '[dry-run]'
    printf ' %q' "${CMD[@]}"
    printf '\n'
    echo "Re-run with --execute to stop."
    exit 0
fi

"${CMD[@]}"
echo "Sent SIG$SIGNAL to: $(echo "$PIDS" | paste -sd' ' -)"

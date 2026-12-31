#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
UNIT_SRC="$SCRIPT_DIR/tinyasr-dictate.service"
UNIT_DST="$HOME/.config/systemd/user/tinyasr-dictate.service"
DRY_RUN=1
ACTION="install"

usage() {
    cat <<EOF
Usage: $(basename "$0") [--dry-run | --execute] [--remove]

Installs and enables the tinyasr-dictate systemd --user daemon unit.

Options:
  --dry-run   Print commands without executing (default).
  --execute   Actually copy unit file and enable/start (or remove).
  --remove    Disable, stop, and remove the unit file.
  -h, --help  Show this help message and exit.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run) DRY_RUN=1; shift ;;
        --execute) DRY_RUN=0; shift ;;
        --remove) ACTION="remove"; shift ;;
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

if [[ "$ACTION" == "remove" ]]; then
    run_cmd systemctl --user disable --now tinyasr-dictate.service
    run_cmd rm -f "$UNIT_DST"
    run_cmd systemctl --user daemon-reload
else
    run_cmd mkdir -p "$(dirname "$UNIT_DST")"
    run_cmd cp "$UNIT_SRC" "$UNIT_DST"
    run_cmd systemctl --user daemon-reload
    run_cmd systemctl --user enable --now tinyasr-dictate.service
fi

if [[ "$DRY_RUN" -eq 1 ]]; then
    echo "Re-run with --execute to apply changes."
fi

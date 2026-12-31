#!/usr/bin/env bash
set -euo pipefail

DRY_RUN=1
ACTION="set"
BINDING="<Super><Alt>d"
NAME="TinyASR Dictate Toggle"
COMMAND="$HOME/.cargo/bin/tinyasr-dictate toggle"
SLOT_PATH="/org/gnome/settings-daemon/plugins/media-keys/custom-keybindings/tinyasr-dictate/"
BACKUP_FILE="${XDG_DATA_HOME:-$HOME/.local/share}/tinyasr-dictate/gnome-keybindings-backup.txt"

usage() {
    cat <<EOF
Usage: $(basename "$0") [--dry-run | --execute] [--binding KEY] [--remove]

Idempotently registers a GNOME custom keyboard shortcut to toggle tinyasr-dictate.
Backs up the previous custom-keybindings list before modifying it.

Options:
  --dry-run       Show gsettings commands without changing anything (default).
  --execute       Apply the keybinding change (or remove with --remove).
  --binding KEY   GTK accelerator string (default: <Super><Alt>d).
  --remove        Remove the tinyasr-dictate shortcut entry.
  --restore       Restore the original custom-keybindings list from backup.
  -h, --help      Show this help message and exit.
EOF
}

while [[ $# -gt 0 ]]; do
    case "$1" in
        --dry-run) DRY_RUN=1; shift ;;
        --execute) DRY_RUN=0; shift ;;
        --binding) BINDING="$2"; shift 2 ;;
        --remove) ACTION="remove"; shift ;;
        --restore) ACTION="restore"; shift ;;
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

if ! command -v gsettings >/dev/null 2>&1; then
    echo "Error: gsettings not found (this helper is for GNOME desktops)." >&2
    exit 1
fi

CURRENT="$(gsettings get org.gnome.settings-daemon.plugins.media-keys custom-keybindings 2>/dev/null || echo "@as []")"
echo "Current custom-keybindings: $CURRENT"

NEW_LIST="$(python3 - "$CURRENT" "$SLOT_PATH" "$ACTION" <<'PY'
import ast, sys
raw, slot, action = sys.argv[1], sys.argv[2], sys.argv[3]
raw = raw.strip()
if raw.startswith("@as "):
    raw = raw[4:].strip()
items = ast.literal_eval(raw) if raw else []
if action == "remove":
    items = [x for x in items if x != slot]
else:
    if slot not in items:
        items.append(slot)
print(items)
PY
)"

KEY_SCHEMA="org.gnome.settings-daemon.plugins.media-keys.custom-keybinding:${SLOT_PATH}"

if [[ "$ACTION" == "restore" ]]; then
    if [[ ! -f "$BACKUP_FILE" ]]; then
        echo "Error: backup file not found at $BACKUP_FILE" >&2
        exit 1
    fi
    SAVED="$(cat "$BACKUP_FILE")"
    run_cmd gsettings set org.gnome.settings-daemon.plugins.media-keys custom-keybindings "$SAVED"
    if [[ "$DRY_RUN" -eq 1 ]]; then
        echo "Re-run with --execute to restore."
    fi
    exit 0
fi

if [[ "$ACTION" == "set" ]]; then
    if [[ -f "$BACKUP_FILE" ]]; then
        echo "Keeping existing backup: $BACKUP_FILE"
    elif [[ "$DRY_RUN" -eq 1 ]]; then
        echo "[dry-run] backup '$CURRENT' -> $BACKUP_FILE"
    else
        mkdir -p "$(dirname "$BACKUP_FILE")"
        printf '%s\n' "$CURRENT" > "$BACKUP_FILE"
        echo "Backed up previous list to $BACKUP_FILE"
    fi
fi

run_cmd gsettings set org.gnome.settings-daemon.plugins.media-keys custom-keybindings "$NEW_LIST"
if [[ "$ACTION" == "set" ]]; then
    run_cmd gsettings set "$KEY_SCHEMA" name "$NAME"
    run_cmd gsettings set "$KEY_SCHEMA" command "$COMMAND"
    run_cmd gsettings set "$KEY_SCHEMA" binding "$BINDING"
else
    run_cmd gsettings reset "$KEY_SCHEMA" name
    run_cmd gsettings reset "$KEY_SCHEMA" command
    run_cmd gsettings reset "$KEY_SCHEMA" binding
fi

if [[ "$DRY_RUN" -eq 1 ]]; then
    echo "Re-run with --execute to apply changes."
fi

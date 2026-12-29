#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

MODEL="${MODEL:-en-ru-uk}"
VENV_DIR="${VENV_DIR:-$HOME/.venv}"
DRY_RUN=1

usage() {
    cat <<EOF
Usage: $(basename "$0") [--dry-run | --execute]

Downloads TinyASR models from Hugging Face, clones dkaraush/tinyasr, and builds libtinyasr.so.

Options:
  --dry-run   Show the actions that would be performed (default).
  --execute   Actually download models, clone the runtime, and build libtinyasr.so.
  -h, --help  Show this help message and exit.

Environment:
  MODEL       TinyASR language pack name (default: en-ru-uk).
  VENV_DIR    Virtualenv to activate if present (default: \$HOME/.venv).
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
        *)
            echo "Error: unknown argument '$1'" >&2
            usage >&2
            exit 1
            ;;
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

if [[ -f "$VENV_DIR/bin/activate" ]]; then
    # shellcheck disable=SC1090
    source "$VENV_DIR/bin/activate"
fi

echo "==> Checking prerequisites..."
for cmd in git cargo gunzip python3 hf; do
    if command -v "$cmd" >/dev/null 2>&1; then
        echo "  ok: $cmd"
    else
        if [[ "$DRY_RUN" -eq 1 ]]; then
            echo "  missing: $cmd"
        else
            echo "Error: required command '$cmd' not found." >&2
            exit 1
        fi
    fi
done

if ! command -v pw-record >/dev/null 2>&1 && ! command -v arecord >/dev/null 2>&1; then
    echo "  warning: neither 'pw-record' nor 'arecord' found (needed for mic capture)." >&2
fi

if ! command -v wl-copy >/dev/null 2>&1 && ! command -v xclip >/dev/null 2>&1 && ! command -v xsel >/dev/null 2>&1; then
    echo "  warning: no clipboard tool found (install wl-clipboard or xclip)." >&2
fi

echo "==> Downloading TinyASR models from Hugging Face (pack: $MODEL)..."
run_cmd mkdir -p models
run_cmd hf download TelegramMessenger/TinyASR \
    "models/${MODEL}.tzf.gz" \
    models/silero_vad.onnx.gz \
    models/tinypar.tpar.gz \
    models/tinylid.bin.gz \
    --local-dir .

echo "==> Decompressing models..."
run_cmd gunzip -kf "models/${MODEL}.tzf.gz" models/silero_vad.onnx.gz models/tinypar.tpar.gz models/tinylid.bin.gz

if [[ ! -d vendor/tinyasr/.git ]]; then
    echo "==> Cloning dkaraush/tinyasr runtime (without upstream models/)..."
    run_cmd mkdir -p vendor
    run_cmd git clone --depth 1 --filter=blob:none --sparse https://github.com/dkaraush/tinyasr.git vendor/tinyasr
    run_cmd git -C vendor/tinyasr sparse-checkout set --no-cone '/*' '!/models/*'
else
    echo "==> vendor/tinyasr already cloned (skipping clone)."
fi

echo "==> Building libtinyasr.so..."
run_cmd env -C vendor/tinyasr cargo rustc --release --features c-api --crate-type cdylib
run_cmd cp vendor/tinyasr/target/release/libtinyasr.so "$SCRIPT_DIR/libtinyasr.so"

if [[ "$DRY_RUN" -eq 1 ]]; then
    echo "==> Dry run complete. Re-run with --execute to apply changes."
else
    echo "==> Done! Run ./run.sh --execute to start TinyASR Dictate."
fi

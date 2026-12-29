#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

MODEL="${MODEL:-en-ru-uk}"
VENV_DIR="${VENV_DIR:-$HOME/.venv}"

if [[ -f "$VENV_DIR/bin/activate" ]]; then
    # shellcheck disable=SC1090
    source "$VENV_DIR/bin/activate"
fi

echo "==> Checking prerequisites..."
for cmd in git cargo gunzip python3; do
    if ! command -v "$cmd" >/dev/null 2>&1; then
        echo "Error: required command '$cmd' not found." >&2
        exit 1
    fi
done

if ! command -v hf >/dev/null 2>&1; then
    echo "Error: 'hf' CLI not found. Install it with:" >&2
    echo "  curl -LsSf https://hf.co/cli/install.sh | bash -s" >&2
    echo "  (or: pip install -U huggingface_hub)" >&2
    exit 1
fi

for opt in pw-record arecord; do
    command -v "$opt" >/dev/null 2>&1 && HAVE_REC=1
done
if [[ "${HAVE_REC:-0}" -eq 0 ]]; then
    echo "Warning: neither 'pw-record' nor 'arecord' found. Microphone capture will not work until one is installed." >&2
fi

if ! command -v wl-copy >/dev/null 2>&1 && ! command -v xclip >/dev/null 2>&1 && ! command -v xsel >/dev/null 2>&1; then
    echo "Warning: no clipboard tool found (install wl-clipboard for Wayland or xclip for X11)." >&2
fi

echo "==> Downloading TinyASR models from Hugging Face (pack: $MODEL)..."
mkdir -p models
hf download TelegramMessenger/TinyASR \
    "models/${MODEL}.tzf.gz" \
    models/silero_vad.onnx.gz \
    models/tinypar.tpar.gz \
    models/tinylid.bin.gz \
    --local-dir .

echo "==> Decompressing models..."
gunzip -kf "models/${MODEL}.tzf.gz" models/silero_vad.onnx.gz models/tinypar.tpar.gz models/tinylid.bin.gz

if [[ ! -d vendor/tinyasr/.git ]]; then
    echo "==> Cloning dkaraush/tinyasr runtime (without upstream models/)..."
    mkdir -p vendor
    git clone --depth 1 --filter=blob:none --sparse https://github.com/dkaraush/tinyasr.git vendor/tinyasr
    (
        cd vendor/tinyasr
        git sparse-checkout set --no-cone '/*' '!/models/*'
    )
fi

echo "==> Building libtinyasr.so..."
(
    cd vendor/tinyasr
    cargo rustc --release --features c-api --crate-type cdylib
)
cp vendor/tinyasr/target/release/libtinyasr.so "$SCRIPT_DIR/libtinyasr.so"

echo "==> Done! Run ./run.sh to start TinyASR Dictate."

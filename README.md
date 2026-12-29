# TinyASR Dictate

Local, offline dictation app for Ubuntu (Wayland & X11) powered by [TelegramMessenger/TinyASR](https://huggingface.co/TelegramMessenger/TinyASR) (`libtinyasr.so` — INT4 quantized Zipformer + Silero VAD + `tinypar` paragraphing).

- **Zero Python package dependencies** — pure stdlib (`ctypes`, `tkinter`, `subprocess`).
- **Fast on-device CPU inference** — ~220 ms model load, multi-threaded SIMD via Rust.
- **Streaming + full-context second pass** — live partial words, punctuated final commits, and automatic paragraph formatting.
- **Wayland & X11 ready** — records via `pw-record --raw` (or `arecord`), copies via `wl-copy` (or `xclip`/`xsel`).

## Prerequisites

- Ubuntu / Linux with Python 3.10+ (and `python3-tk` for GUI mode)
- Rust toolchain (`cargo`) to build `libtinyasr.so`
- `git`, `gunzip`, and the Hugging Face CLI (`hf`)
- Optional: `ffmpeg` (for transcribing audio files), `wl-clipboard` (Wayland) or `xclip` (X11)

## Quick Start

```bash
git clone https://github.com/<your-username>/tinyasr-dictate.git
cd tinyasr-dictate
./setup.sh            # --dry-run (default): preview setup steps
./setup.sh --execute  # download models, clone runtime, build libtinyasr.so
./run.sh --execute    # launch the dictation app
```

`setup.sh` downloads the quantized `en-ru-uk` pack plus VAD/paragraph/LID models from Hugging Face into `models/`, shallow-clones `dkaraush/tinyasr` (without its bundled models) into `vendor/tinyasr`, and builds `libtinyasr.so`.

To choose a different language pack during setup:

```bash
MODEL=fr-de ./setup.sh --execute
```

## Usage

Both `setup.sh` and `run.sh` default to `--dry-run`. Pass `--execute` to run them:

```bash
# GUI app (F9 or button to record/stop, auto-copies to clipboard)
./run.sh --execute

# Headless terminal dictation (press Enter to stop and copy)
./run.sh --execute --cli

# Transcribe any audio file via ffmpeg
./run.sh --execute --file recording.mp3 --lang en
```

### CLI Options

| Flag | Default | Description |
| --- | --- | --- |
| `--lang CODE` | `en` | Language code from the loaded model (`en-ru-uk.tzf` supports `en`, `ru`, `uk`). |
| `--threads N` | `4` | CPU threads for inference. |
| `--beam N` | `4` | Beam width for the full-context pass (`1` = fastest greedy). |
| `--model PATH` | auto | Path to a specific `.tzf` model file in `models/`. |
| `--cli` | off | Run in headless terminal mode. |
| `--file PATH` | none | Transcribe an audio file and print the result to stdout. |

## Adding Other Languages

Download any additional pack from `TelegramMessenger/TinyASR` and decompress it into `models/`:

```bash
hf download TelegramMessenger/TinyASR models/fr-de.tzf.gz --local-dir .
gunzip -kf models/fr-de.tzf.gz
./run.sh --model models/fr-de.tzf --lang fr
```

## Project Layout

- `dictate.py` — GUI, CLI, and file-transcription app.
- `tinyasr_engine.py` — Zero-dependency Python `ctypes` wrapper around `libtinyasr.so`.
- `setup.sh` — Downloads models from Hugging Face and builds `libtinyasr.so`.
- `run.sh` — Launcher script (auto-detects `.venv` / `~/.venv` / system Python).

## Credits & License

- Models & runtime: [TelegramMessenger/TinyASR](https://huggingface.co/TelegramMessenger/TinyASR) and [dkaraush/tinyasr](https://github.com/dkaraush/tinyasr) (Apache-2.0).
- Voice activity detection: [Silero VAD](https://github.com/snakers4/silero-vad) (MIT).
- This repository is licensed under the [Apache License 2.0](LICENSE).

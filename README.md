# TinyASR Dictate

Fast, single-binary Rust dictation tool supporting **local on-device** [TelegramMessenger/TinyASR](https://huggingface.co/TelegramMessenger/TinyASR) models, **networked (LAN)** STT servers, and **internet (cloud)** OpenAI-compatible APIs (OpenAI, Groq, etc.).

- **Pure Rust binary** — native `tinyasr` engine compiled in (zero `ctypes`, zero Python runtime, zero `libtinyasr.so` needed).
- **Multi-backend profiles** — switch seamlessly between `local`, `lan`, `openai`, `groq`, or any custom OpenAI-compatible endpoint.
- **Built-in LAN server** — `tinyasr-dictate serve` exposes `/health`, `/v1/models`, and `/v1/audio/transcriptions`.
- **Fast WAV & streaming** — built-in 16 kHz mono WAV reader/writer (falls back to `ffmpeg` for other formats).
- **Wayland & X11 ready** — records via `pw-record` (or `arecord`), copies via `wl-copy` (or `xclip`/`xsel`).

The original Python prototype and scripts are archived in [`prototype/`](prototype/).

## What Models Are Used?

TinyASR is **strictly an ASR (speech-to-text) model — not an LLM**. It does not chat, summarize, or reason; it only turns speech into punctuated text on CPU.

The default local bundle (`en-ru-uk` pack) contains four small specialized models:

- **`en-ru-uk.tzf` (~36.5 MiB)** — INT4-quantized **Zipformer2** transducer for speech recognition (with an end-of-turn head to detect when you finish speaking).
- **`silero_vad.onnx` (~2.1 MiB)** — **Silero VAD** for detecting speech vs. silence.
- **`tinypar.tpar` (~0.8 MiB)** — lightweight paragraph and line-break formatting model.
- **`tinylid.bin` (~4.2 MiB)** — spoken language identification (used with `--lang auto`).

If you want a larger model (such as Whisper), switch profiles with `-p lan`, `-p openai`, or `-p groq`.

## Quick Install

```bash
git clone https://github.com/wtasg/tinyasr-dictate.git
cd tinyasr-dictate
cargo install --path .
```

Or use the helper script (defaults to `--dry-run`; pass `--execute` to install):

```bash
./install.sh --execute
```

## Scripts

All scripts in [`scripts/`](scripts/) default to `--dry-run`; pass `--execute` to run them:

```bash
./scripts/build.sh --execute             # build release binary (--debug for debug)
./scripts/run.sh --execute               # launch tinyasr-dictate (-- <args>)
./scripts/stop.sh --execute              # stop running tinyasr-dictate (--force for SIGKILL)
./scripts/test.sh --execute --clippy     # run cargo test (and optional clippy)
./scripts/install-service.sh --execute   # install & enable systemd --user daemon
./scripts/gnome-hotkey.sh --execute      # bind <Super><Alt>d -> tinyasr-dictate toggle
```

## OS-Wide Live Dictation (Daemon)

Keep local models warm in memory and toggle dictation from any app via a global shortcut:

```bash
tinyasr-dictate daemon         # start background daemon (Unix socket under $XDG_RUNTIME_DIR)
tinyasr-dictate toggle         # start/stop dictation
tinyasr-dictate status --json  # status snapshot for Waybar/GNOME/scripts
tinyasr-dictate switch-profile groq
tinyasr-dictate set-lang ru    # applies to next session (runtime-only)
```

- **GNOME:** run `./scripts/gnome-hotkey.sh --execute` (idempotent, preserves first backup, supports `--restore`).
- **KDE:** System Settings → Shortcuts → Custom Command → `~/.cargo/bin/tinyasr-dictate toggle`.
- **Sway:** `bindsym $mod+Alt+d exec ~/.cargo/bin/tinyasr-dictate toggle`
- **Hyprland:** `bind = SUPER ALT, D, exec, ~/.cargo/bin/tinyasr-dictate toggle`

> **Note on `tinypar` `Replace` in `commit` mode:** In live daemon mode, words are typed append-only as each sentence commits. When `tinypar` emits a final `Replace(formatted)` event on finish, it is never re-typed over already-injected text (`replace_policy = "ignore"` by default, or `"log_only"` to print the reformatted text to stderr).

### Optional Feature Flags & Power-User Config

- **Status / Tray watcher (`--features tray`):** `tinyasr-dictate tray` streams Waybar-compatible JSON status lines from the daemon Unix socket. (On GNOME, install the AppIndicator extension to show tray icons.)
- **Live HUD pill (`--features hud`):** `tinyasr-dictate hud` renders a minimal live ANSI status + partial-transcript pill (note: GNOME/Mutter does not implement `wlr-layer-shell`).
- **History (opt-in, off by default):** enable `[history] enabled = true` to log transcripts to `~/.local/share/tinyasr-dictate/history.jsonl` and manage them with `tinyasr-dictate history {list,copy,clear}`.
- **Voice commands & replacements (opt-in):** enable `[transforms] enabled = true, voice_commands = true` for `"new line"`, `"new paragraph"`, `"scratch that"`, and ordered literal `replacements`.
- **VAD-chunked remote streaming:** enabled by default (`[remote_streaming] vad_chunking = true`) when `silero_vad.onnx` is available; utterances are uploaded asynchronously and injected strictly in sequence order.
- **Push-to-talk (`[hotkey] mode = "evdev"`):** strictly opt-in; requires adding your user to the `input` group (which grants read access to `/dev/input/event*`). Desktop shortcuts calling `tinyasr-dictate toggle` (`mode = "ipc"`) remain the zero-privilege default.

## Setup & First Run

Download the default `en-ru-uk` TinyASR model pack (plus Silero VAD, `tinypar`, and `tinylid`) and initialize `~/.config/tinyasr-dictate/config.toml`:

```bash
tinyasr-dictate setup --dry-run   # preview downloads & config path
tinyasr-dictate setup             # download & decompress models in Rust
tinyasr-dictate doctor            # verify mic, clipboard, ffmpeg, models
```

Then start dictating:

```bash
# Live microphone dictation (press Enter to stop & auto-copy)
tinyasr-dictate

# Use a specific profile (local, lan, openai, groq, or custom)
tinyasr-dictate -p openai
tinyasr-dictate -p groq
tinyasr-dictate -p lan

# Transcribe any audio file
tinyasr-dictate transcribe recording.mp3 --lang en
tinyasr-dictate transcribe recording.wav --json --copy
```

## Networked & Internet Models

`tinyasr-dictate` works with both local-network STT servers and cloud APIs via OpenAI-compatible `/v1/audio/transcriptions`:

```bash
# Run a lightweight LAN transcription server backed by local TinyASR
tinyasr-dictate serve --bind 0.0.0.0:8765

# Point another machine at it
tinyasr-dictate config add-remote office-lan --base-url http://192.168.1.50:8765/v1 --model tinyasr
tinyasr-dictate -p office-lan

# Use cloud APIs via environment variables
export OPENAI_API_KEY="sk-..."
tinyasr-dictate -p openai

export GROQ_API_KEY="gsk_..."
tinyasr-dictate -p groq
```

## Configuration

Config lives at `~/.config/tinyasr-dictate/config.toml` (override with `--config` or `TINYASR_CONFIG`).

```bash
tinyasr-dictate config path
tinyasr-dictate config init
tinyasr-dictate config show
tinyasr-dictate config use local
```

Example `config.toml`:

```toml
active_profile = "local"

[audio]
backend = "auto" # auto | pw-record | arecord
sample_rate = 16000
chunk_ms = 100

[clipboard]
backend = "auto" # auto | wl-copy | xclip | xsel | none
auto_copy = true

[server]
bind = "127.0.0.1:8765"

[profiles.local]
kind = "local"
lang = "en"
pack = "en-ru-uk"
threads = 4
beam = 4
low_cpu = false

[profiles.lan]
kind = "openai_compat"
lang = "en"
base_url = "http://127.0.0.1:8765/v1"
model = "tinyasr"

[profiles.openai]
kind = "openai_compat"
lang = "en"
base_url = "https://api.openai.com/v1"
model = "whisper-1"
api_key_env = "OPENAI_API_KEY"

[profiles.groq]
kind = "openai_compat"
lang = "en"
base_url = "https://api.groq.com/openai/v1"
model = "whisper-large-v3-turbo"
api_key_env = "GROQ_API_KEY"
```

## Credits & License

- Models & runtime: [TelegramMessenger/TinyASR](https://huggingface.co/TelegramMessenger/TinyASR) and [dkaraush/tinyasr](https://github.com/dkaraush/tinyasr) (Apache-2.0).
- Voice activity detection: [Silero VAD](https://github.com/snakers4/silero-vad) (MIT).
- Licensed under the [Apache License 2.0](LICENSE).

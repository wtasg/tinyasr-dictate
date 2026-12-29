#!/usr/bin/env python3
"""Ubuntu dictation app powered by Telegram's TinyASR."""

from __future__ import annotations

import argparse
import math
import queue
import shutil
import struct
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Optional

from tinyasr_engine import TinyASRModels, TinyASRSession, join_words

SAMPLE_RATE = 16000
CHUNK_SAMPLES = 1600  # 100 ms chunks
CHUNK_BYTES = CHUNK_SAMPLES * 4  # float32 mono


def copy_to_clipboard(text: str) -> tuple[bool, str]:
    """Copy text to the Wayland or X11 clipboard."""
    if not text:
        return False, "Nothing to copy"
    if shutil.which("wl-copy"):
        try:
            subprocess.run(["wl-copy"], input=text.encode("utf-8"), check=True)
            return True, "Copied via wl-copy"
        except Exception as exc:
            return False, f"wl-copy failed: {exc}"
    if shutil.which("xclip"):
        try:
            subprocess.run(
                ["xclip", "-selection", "clipboard"],
                input=text.encode("utf-8"),
                check=True,
            )
            return True, "Copied via xclip"
        except Exception as exc:
            return False, f"xclip failed: {exc}"
    if shutil.which("xsel"):
        try:
            subprocess.run(
                ["xsel", "--clipboard", "--input"],
                input=text.encode("utf-8"),
                check=True,
            )
            return True, "Copied via xsel"
        except Exception as exc:
            return False, f"xsel failed: {exc}"
    return False, "No clipboard tool found (install wl-clipboard or xclip)"


def start_mic_process() -> tuple[subprocess.Popen[bytes], str]:
    """Start capturing 16 kHz mono float32 PCM from the default microphone."""
    if shutil.which("pw-record"):
        cmd = [
            "pw-record",
            "--raw",
            "--rate",
            str(SAMPLE_RATE),
            "--channels",
            "1",
            "--format",
            "f32",
            "-",
        ]
        return (
            subprocess.Popen(
                cmd,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                bufsize=0,
            ),
            "pw-record",
        )
    if shutil.which("arecord"):
        cmd = [
            "arecord",
            "-q",
            "-f",
            "FLOAT_LE",
            "-r",
            str(SAMPLE_RATE),
            "-c",
            "1",
            "-t",
            "raw",
            "-",
        ]
        return (
            subprocess.Popen(
                cmd,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                bufsize=0,
            ),
            "arecord",
        )
    raise RuntimeError("Neither pw-record nor arecord is installed.")


def pcm_rms(chunk: bytes) -> float:
    """Compute RMS level (0.0..1.0) for float32 LE PCM bytes."""
    n = len(chunk) // 4
    if n == 0:
        return 0.0
    samples = struct.unpack(f"<{n}f", chunk[: n * 4])
    acc = sum(s * s for s in samples)
    return min(1.0, math.sqrt(acc / n))


class DictationWorker:
    """Background worker that captures microphone audio and streams it into TinyASR."""

    def __init__(
        self,
        models: TinyASRModels,
        lang: str,
        beam: int,
        event_queue: "queue.Queue[tuple[str, object]]",
    ) -> None:
        self.models = models
        self.lang = lang
        self.beam = beam
        self.events = event_queue
        self._stop = threading.Event()
        self._thread: Optional[threading.Thread] = None
        self._proc: Optional[subprocess.Popen[bytes]] = None
        self.committed_words: list[dict] = []
        self.partial_words: list[dict] = []

    def start(self) -> None:
        self._stop.clear()
        self.committed_words = []
        self.partial_words = []
        self._thread = threading.Thread(target=self._run, daemon=True)
        self._thread.start()

    def stop(self) -> None:
        self._stop.set()
        proc = self._proc
        if proc and proc.poll() is None:
            try:
                proc.terminate()
            except OSError:
                pass

    def _apply_events(self, asr_events: list[dict]) -> None:
        changed = False
        for ev in asr_events:
            etype = ev.get("type")
            if etype == "commit":
                self.committed_words.extend(ev.get("words", []))
                self.partial_words = []
                changed = True
            elif etype == "replace":
                self.committed_words = list(ev.get("words", []))
                self.partial_words = []
                changed = True
            elif etype == "partial":
                self.partial_words = list(ev.get("open", [])) + list(ev.get("tail", []))
                changed = True
        if changed:
            self.events.put(
                (
                    "transcript",
                    (
                        join_words(self.committed_words),
                        join_words(self.partial_words),
                    ),
                )
            )

    def _run(self) -> None:
        session: Optional[TinyASRSession] = None
        proc: Optional[subprocess.Popen[bytes]] = None
        start_time = time.monotonic()
        try:
            session = self.models.new_session(lang=self.lang, beam=self.beam)
            proc, backend = start_mic_process()
            self._proc = proc
            self.events.put(("status", f"Listening ({backend}, lang={session.lang})…"))

            stdout = proc.stdout
            assert stdout is not None
            remainder = b""
            while not self._stop.is_set():
                data = stdout.read(CHUNK_BYTES - len(remainder))
                if not data:
                    if proc.poll() is not None:
                        stderr = proc.stderr.read().decode("utf-8", errors="replace").strip() if proc.stderr else ""
                        if not self._stop.is_set() and stderr:
                            self.events.put(("error", f"Audio capture stopped: {stderr}"))
                        break
                    continue
                buf = remainder + data
                aligned = (len(buf) // 4) * 4
                chunk, remainder = buf[:aligned], buf[aligned:]
                if not chunk:
                    continue

                level = pcm_rms(chunk)
                elapsed = time.monotonic() - start_time
                self.events.put(("level", (level, elapsed)))

                asr_events = session.push_bytes(chunk)
                if asr_events:
                    self._apply_events(asr_events)

            if session is not None:
                final_events = session.finish()
                if final_events:
                    self._apply_events(final_events)

            final_text = join_words(self.committed_words).strip()
            self.events.put(("done", final_text))
        except Exception as exc:
            self.events.put(("error", str(exc)))
            self.events.put(("done", join_words(self.committed_words).strip()))
        finally:
            if proc and proc.poll() is None:
                try:
                    proc.terminate()
                    proc.wait(timeout=2)
                except Exception:
                    try:
                        proc.kill()
                    except Exception:
                        pass
            if session is not None:
                session.close()
            self._proc = None


def run_cli(models: TinyASRModels, lang: str, beam: int) -> int:
    """Headless terminal dictation mode."""
    ev_q: "queue.Queue[tuple[str, object]]" = queue.Queue()
    worker = DictationWorker(models, lang=lang, beam=beam, event_queue=ev_q)
    print(f"TinyASR CLI dictation (lang={lang}, beam={beam}).")
    print("Speak into your microphone. Press Enter to stop and copy to clipboard.")
    worker.start()

    stop_input = threading.Event()

    def wait_enter() -> None:
        try:
            sys.stdin.readline()
        except Exception:
            pass
        stop_input.set()
        worker.stop()

    threading.Thread(target=wait_enter, daemon=True).start()

    final_text = ""
    last_line = ""
    try:
        while True:
            try:
                kind, payload = ev_q.get(timeout=0.1)
            except queue.Empty:
                continue
            if kind == "transcript":
                committed, partial = payload  # type: ignore[misc]
                combined = (committed + (" " + partial if committed and partial and not committed.endswith((" ", "\n")) else partial)).replace("\n", " ")
                if combined != last_line:
                    pad = max(0, len(last_line) - len(combined))
                    sys.stdout.write("\r" + combined + (" " * pad))
                    sys.stdout.flush()
                    last_line = combined
            elif kind == "error":
                print(f"\nError: {payload}", file=sys.stderr)
            elif kind == "done":
                final_text = str(payload)
                break
    except KeyboardInterrupt:
        worker.stop()
        while True:
            try:
                kind, payload = ev_q.get(timeout=1.0)
                if kind == "done":
                    final_text = str(payload)
                    break
            except queue.Empty:
                break

    print("\n---")
    print(final_text)
    if final_text:
        ok, msg = copy_to_clipboard(final_text)
        print(f"[{msg}]", file=sys.stderr)
    return 0


def run_gui(models: TinyASRModels, default_lang: str, beam: int) -> int:
    """Compact Ubuntu GUI dictation app using tkinter."""
    import tkinter as tk
    from tkinter import filedialog, ttk

    root = tk.Tk()
    root.title("TinyASR Dictate")
    root.geometry("680x440")
    root.minsize(480, 320)

    ev_q: "queue.Queue[tuple[str, object]]" = queue.Queue()
    worker: Optional[DictationWorker] = None
    is_recording = False
    current_committed = ""
    current_partial = ""

    # Layout
    style = ttk.Style()
    if "clam" in style.theme_names():
        style.theme_use("clam")

    top = ttk.Frame(root, padding=(12, 10, 12, 6))
    top.pack(fill="x")

    record_btn = ttk.Button(top, text="●  Record (F9)", width=16)
    record_btn.pack(side="left")

    ttk.Label(top, text="Language:").pack(side="left", padx=(14, 4))
    langs = models.languages or ["en"]
    lang_var = tk.StringVar(value=default_lang if default_lang in langs else langs[0])
    lang_combo = ttk.Combobox(
        top, textvariable=lang_var, values=langs, state="readonly", width=7
    )
    lang_combo.pack(side="left")

    auto_copy_var = tk.BooleanVar(value=True)
    ttk.Checkbutton(top, text="Auto-copy", variable=auto_copy_var).pack(
        side="left", padx=(14, 0)
    )

    on_top_var = tk.BooleanVar(value=False)

    def toggle_on_top() -> None:
        root.attributes("-topmost", on_top_var.get())

    ttk.Checkbutton(
        top, text="Always on top", variable=on_top_var, command=toggle_on_top
    ).pack(side="left", padx=(10, 0))

    # Level meter
    meter_frame = ttk.Frame(root, padding=(12, 0, 12, 6))
    meter_frame.pack(fill="x")
    meter = ttk.Progressbar(meter_frame, orient="horizontal", mode="determinate", maximum=100)
    meter.pack(side="left", fill="x", expand=True)
    timer_label = ttk.Label(meter_frame, text="00:00", width=6, anchor="e")
    timer_label.pack(side="left", padx=(8, 0))

    # Text area
    text_frame = ttk.Frame(root, padding=(12, 0, 12, 6))
    text_frame.pack(fill="both", expand=True)

    text_widget = tk.Text(
        text_frame,
        wrap="word",
        font=("Sans", 12),
        undo=True,
        padx=10,
        pady=8,
    )
    text_widget.tag_configure("partial", foreground="#6b7280", font=("Sans", 12, "italic"))
    scrollbar = ttk.Scrollbar(text_frame, orient="vertical", command=text_widget.yview)
    text_widget.configure(yscrollcommand=scrollbar.set)
    text_widget.pack(side="left", fill="both", expand=True)
    scrollbar.pack(side="right", fill="y")

    # Action bar
    actions = ttk.Frame(root, padding=(12, 4, 12, 6))
    actions.pack(fill="x")

    status_var = tk.StringVar(
        value=f"Ready • {models.asr_path.name} • {len(langs)} langs • para={'on' if models.para_loaded else 'off'}"
    )

    def render_transcript(committed: str, partial: str) -> None:
        nonlocal current_committed, current_partial
        current_committed = committed
        current_partial = partial
        text_widget.delete("1.0", "end")
        if committed:
            text_widget.insert("end", committed)
        if partial:
            sep = (
                " "
                if committed and not committed.endswith((" ", "\n"))
                else ""
            )
            text_widget.insert("end", sep + partial, "partial")
        text_widget.see("end")

    def copy_text() -> None:
        content = text_widget.get("1.0", "end-1c").strip()
        ok, msg = copy_to_clipboard(content)
        status_var.set(msg if ok else f"Copy failed: {msg}")

    def clear_text() -> None:
        nonlocal current_committed, current_partial
        current_committed = ""
        current_partial = ""
        text_widget.delete("1.0", "end")
        status_var.set("Cleared.")

    def transcribe_file_dialog() -> None:
        if is_recording:
            return
        path = filedialog.askopenfilename(
            title="Select audio file",
            filetypes=[
                ("Audio files", "*.wav *.mp3 *.m4a *.ogg *.opus *.flac *.webm *.mp4"),
                ("All files", "*.*"),
            ],
        )
        if not path:
            return
        status_var.set(f"Transcribing {Path(path).name}…")
        file_btn.configure(state="disabled")
        record_btn.configure(state="disabled")

        def run_file() -> None:
            try:
                text = models.transcribe_file(
                    path,
                    lang=lang_var.get(),
                    beam=beam,
                    on_progress=lambda prog, pos: ev_q.put(
                        ("status", f"Transcribing {Path(path).name}… {int(prog * 100)}% ({pos:.1f}s)")
                    ),
                )
                ev_q.put(("file_done", text))
            except Exception as exc:
                ev_q.put(("error", f"File transcription failed: {exc}"))
                ev_q.put(("file_done", None))

        threading.Thread(target=run_file, daemon=True).start()

    copy_btn = ttk.Button(actions, text="Copy", command=copy_text)
    copy_btn.pack(side="left")

    clear_btn = ttk.Button(actions, text="Clear", command=clear_text)
    clear_btn.pack(side="left", padx=(6, 0))

    file_btn = ttk.Button(actions, text="Transcribe File…", command=transcribe_file_dialog)
    file_btn.pack(side="left", padx=(6, 0))

    status_label = ttk.Label(actions, textvariable=status_var, anchor="e")
    status_label.pack(side="right", fill="x", expand=True, padx=(12, 0))

    def toggle_recording(_event: object = None) -> None:
        nonlocal worker, is_recording
        if not is_recording:
            is_recording = True
            record_btn.configure(text="■  Stop (F9)")
            lang_combo.configure(state="disabled")
            file_btn.configure(state="disabled")
            meter["value"] = 0
            timer_label.configure(text="00:00")
            worker = DictationWorker(
                models, lang=lang_var.get(), beam=beam, event_queue=ev_q
            )
            worker.start()
        else:
            status_var.set("Finalizing…")
            record_btn.configure(state="disabled")
            if worker:
                worker.stop()

    record_btn.configure(command=toggle_recording)
    root.bind("<F9>", toggle_recording)

    def poll_events() -> None:
        nonlocal is_recording, worker
        try:
            while True:
                kind, payload = ev_q.get_nowait()
                if kind == "status":
                    status_var.set(str(payload))
                elif kind == "level":
                    level, elapsed = payload  # type: ignore[misc]
                    meter["value"] = min(100, int(level * 400))
                    mins, secs = divmod(int(elapsed), 60)
                    timer_label.configure(text=f"{mins:02d}:{secs:02d}")
                elif kind == "transcript":
                    committed, partial = payload  # type: ignore[misc]
                    render_transcript(committed, partial)
                elif kind == "error":
                    status_var.set(f"Error: {payload}")
                elif kind == "done":
                    final_text = str(payload)
                    is_recording = False
                    worker = None
                    meter["value"] = 0
                    record_btn.configure(text="●  Record (F9)", state="normal")
                    lang_combo.configure(state="readonly")
                    file_btn.configure(state="normal")
                    if final_text:
                        render_transcript(final_text, "")
                        wc = len(final_text.split())
                        if auto_copy_var.get():
                            ok, msg = copy_to_clipboard(final_text)
                            status_var.set(f"Done ({wc} words) • {msg}")
                        else:
                            status_var.set(f"Done ({wc} words)")
                    else:
                        status_var.set("Done (no speech detected)")
                elif kind == "file_done":
                    file_btn.configure(state="normal")
                    record_btn.configure(state="normal")
                    if payload is not None:
                        text = str(payload)
                        render_transcript(text, "")
                        wc = len(text.split())
                        if auto_copy_var.get() and text:
                            ok, msg = copy_to_clipboard(text)
                            status_var.set(f"File done ({wc} words) • {msg}")
                        else:
                            status_var.set(f"File done ({wc} words)")
        except queue.Empty:
            pass
        root.after(40, poll_events)

    def on_close() -> None:
        if worker:
            worker.stop()
        models.close()
        root.destroy()

    root.protocol("WM_DELETE_WINDOW", on_close)
    poll_events()
    root.mainloop()
    return 0


def parse_args() -> argparse.Namespace:
    p = argparse.ArgumentParser(description="Ubuntu dictation app using Telegram TinyASR")
    p.add_argument("--lang", default="en", help="Language code (default: en)")
    p.add_argument("--threads", type=int, default=4, help="CPU threads (default: 4)")
    p.add_argument("--beam", type=int, default=4, help="Beam width for full-context pass (default: 4)")
    p.add_argument("--model", type=Path, default=None, help="Path to .tzf model file")
    p.add_argument("--cli", action="store_true", help="Run in headless terminal mode")
    p.add_argument("--file", type=Path, default=None, help="Transcribe an audio file and exit")
    return p.parse_args()


def main() -> int:
    args = parse_args()
    with TinyASRModels(asr_path=args.model, threads=args.threads) as models:
        if args.file:
            text = models.transcribe_file(args.file, lang=args.lang, beam=args.beam)
            print(text)
            return 0
        if args.cli:
            return run_cli(models, lang=args.lang, beam=args.beam)
        return run_gui(models, default_lang=args.lang, beam=args.beam)


if __name__ == "__main__":
    raise SystemExit(main())

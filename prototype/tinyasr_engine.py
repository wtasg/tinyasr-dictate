"""ctypes wrapper around libtinyasr.so (tinyasr + tinylid C APIs)."""

from __future__ import annotations

import array
import ctypes
import json
import os
import subprocess
from pathlib import Path
from typing import Callable, Optional


def _default_lib_path() -> Path:
    return Path(__file__).resolve().parent / "libtinyasr.so"


def _default_models_dir() -> Path:
    return Path(__file__).resolve().parent / "models"


class TinyASRError(RuntimeError):
    """Raised when libtinyasr reports an error."""


class TinyASRLibrary:
    """Thin ctypes binding for tinyasr.h and tinylid.h."""

    def __init__(self, lib_path: Optional[Path | str] = None) -> None:
        path = Path(lib_path) if lib_path else _default_lib_path()
        if not path.exists():
            raise FileNotFoundError(
                f"libtinyasr.so not found at {path}. Build it first."
            )
        self.lib = ctypes.CDLL(str(path))
        self._bind()

    def _bind(self) -> None:
        c = ctypes
        lib = self.lib

        # tinyasr_models
        lib.tinyasr_version.argtypes = []
        lib.tinyasr_version.restype = c.c_uint32

        lib.tinyasr_load_file.argtypes = [
            c.c_char_p,
            c.c_char_p,
            c.c_char_p,
            c.c_size_t,
        ]
        lib.tinyasr_load_file.restype = c.c_void_p

        lib.tinyasr_set_para_file.argtypes = [
            c.c_void_p,
            c.c_char_p,
            c.c_char_p,
            c.c_size_t,
        ]
        lib.tinyasr_set_para_file.restype = c.c_int

        lib.tinyasr_free.argtypes = [c.c_void_p]
        lib.tinyasr_free.restype = None

        lib.tinyasr_chunk_ms.argtypes = [c.c_void_p]
        lib.tinyasr_chunk_ms.restype = c.c_uint32

        lib.tinyasr_lang_count.argtypes = [c.c_void_p]
        lib.tinyasr_lang_count.restype = c.c_uint32

        lib.tinyasr_lang.argtypes = [c.c_void_p, c.c_uint32]
        lib.tinyasr_lang.restype = c.c_char_p

        lib.tinyasr_set_threads.argtypes = [c.c_void_p, c.c_uint32]
        lib.tinyasr_set_threads.restype = None

        # tinyasr_session
        lib.tinyasr_session_new.argtypes = [
            c.c_void_p,
            c.c_char_p,
            c.c_void_p,  # clock callback (unused / NULL)
            c.c_uint32,
            c.c_int,
            c.c_char_p,
            c.c_size_t,
        ]
        lib.tinyasr_session_new.restype = c.c_void_p

        lib.tinyasr_session_push.argtypes = [
            c.c_void_p,
            c.POINTER(c.c_float),
            c.c_size_t,
        ]
        lib.tinyasr_session_push.restype = c.c_char_p

        lib.tinyasr_session_finish.argtypes = [c.c_void_p]
        lib.tinyasr_session_finish.restype = c.c_char_p

        lib.tinyasr_session_lang.argtypes = [c.c_void_p]
        lib.tinyasr_session_lang.restype = c.c_char_p

        lib.tinyasr_session_set_context.argtypes = [
            c.c_void_p,
            c.c_char_p,
            c.c_char_p,
            c.c_char_p,
            c.c_float,
        ]
        lib.tinyasr_session_set_context.restype = None

        lib.tinyasr_session_free.argtypes = [c.c_void_p]
        lib.tinyasr_session_free.restype = None

        # tinyasr_file
        lib.tinyasr_file_new.argtypes = [
            c.c_void_p,
            c.c_char_p,
            c.c_uint32,
            c.c_char_p,
            c.c_size_t,
        ]
        lib.tinyasr_file_new.restype = c.c_void_p

        lib.tinyasr_file_push.argtypes = [
            c.c_void_p,
            c.POINTER(c.c_float),
            c.c_size_t,
        ]
        lib.tinyasr_file_push.restype = None

        lib.tinyasr_file_finish.argtypes = [c.c_void_p]
        lib.tinyasr_file_finish.restype = None

        lib.tinyasr_file_next.argtypes = [c.c_void_p]
        lib.tinyasr_file_next.restype = c.c_char_p

        lib.tinyasr_file_progress.argtypes = [c.c_void_p]
        lib.tinyasr_file_progress.restype = c.c_float

        lib.tinyasr_file_position.argtypes = [c.c_void_p]
        lib.tinyasr_file_position.restype = c.c_float

        lib.tinyasr_file_free.argtypes = [c.c_void_p]
        lib.tinyasr_file_free.restype = None

        # tinylid (optional spoken language identification)
        lib.tinylid_load.argtypes = [c.c_char_p, c.c_size_t]
        lib.tinylid_load.restype = c.c_void_p

        lib.tinylid_free.argtypes = [c.c_void_p]
        lib.tinylid_free.restype = None

        lib.tinylid_set_vad.argtypes = [c.c_void_p, c.c_char_p, c.c_size_t]
        lib.tinylid_set_vad.restype = c.c_int32

        lib.tinylid_set_threads.argtypes = [c.c_void_p, c.c_uint32]
        lib.tinylid_set_threads.restype = None

        lib.tinylid_detect.argtypes = [
            c.c_void_p,
            c.POINTER(c.c_float),
            c.c_size_t,
            c.c_char_p,
            c.c_char_p,
            c.c_size_t,
            c.POINTER(c.c_float),
        ]
        lib.tinylid_detect.restype = c.c_int32

    def version(self) -> int:
        return int(self.lib.tinyasr_version())


def join_words(words: list[dict]) -> str:
    """Join tinyasr word dicts into readable text, respecting join/paragraph markers."""
    parts: list[str] = []
    for w in words:
        text = w.get("text", "")
        if not text:
            continue
        is_break = text in ("\n", "\n\n") or bool(w.get("join"))
        if not parts:
            parts.append(text)
        elif is_break:
            parts.append(text)
        elif parts[-1].endswith("\n"):
            parts.append(text)
        else:
            parts.append(" " + text)
    return "".join(parts)


class TinyASRModels:
    """Loaded TinyASR model bundle (.tzf + silero_vad.onnx + optional .tpar/.bin)."""

    def __init__(
        self,
        asr_path: Optional[Path | str] = None,
        vad_path: Optional[Path | str] = None,
        para_path: Optional[Path | str] = None,
        lid_path: Optional[Path | str] = None,
        threads: int = 4,
        lib_path: Optional[Path | str] = None,
    ) -> None:
        models_dir = _default_models_dir()
        if asr_path is None:
            tzf_files = sorted(models_dir.glob("*.tzf"))
            if not tzf_files:
                raise FileNotFoundError(f"No .tzf model found in {models_dir}")
            asr_path = tzf_files[0]
        if vad_path is None:
            vad_path = models_dir / "silero_vad.onnx"
        if para_path is None:
            candidate = models_dir / "tinypar.tpar"
            para_path = candidate if candidate.exists() else None
        if lid_path is None:
            candidate = models_dir / "tinylid.bin"
            lid_path = candidate if candidate.exists() else None

        self.api = TinyASRLibrary(lib_path)
        self.lib = self.api.lib
        self.asr_path = Path(asr_path)
        self.vad_path = Path(vad_path)
        self.para_path = Path(para_path) if para_path else None
        self.lid_path = Path(lid_path) if lid_path else None
        self._ptr = None
        self._lid_ptr = None

        err = ctypes.create_string_buffer(512)
        self._ptr = self.lib.tinyasr_load_file(
            os.fsencode(self.asr_path),
            os.fsencode(self.vad_path),
            err,
            len(err),
        )
        if not self._ptr:
            msg = err.value.decode("utf-8", errors="replace") or "unknown error"
            raise TinyASRError(f"Failed to load model: {msg}")

        if threads > 1:
            self.lib.tinyasr_set_threads(self._ptr, threads)

        self.para_loaded = False
        if self.para_path and self.para_path.exists():
            ok = self.lib.tinyasr_set_para_file(
                self._ptr,
                os.fsencode(self.para_path),
                err,
                len(err),
            )
            if ok == 1:
                self.para_loaded = True

        self.lid_loaded = False
        if self.lid_path and self.lid_path.exists():
            lid_bytes = self.lid_path.read_bytes()
            self._lid_ptr = self.lib.tinylid_load(lid_bytes, len(lid_bytes))
            if self._lid_ptr:
                vad_bytes = self.vad_path.read_bytes()
                self.lib.tinylid_set_vad(self._lid_ptr, vad_bytes, len(vad_bytes))
                if threads > 1:
                    self.lib.tinylid_set_threads(self._lid_ptr, threads)
                self.lid_loaded = True

    @property
    def chunk_ms(self) -> int:
        return int(self.lib.tinyasr_chunk_ms(self._ptr)) if self._ptr else 0

    @property
    def languages(self) -> list[str]:
        if not self._ptr:
            return []
        count = int(self.lib.tinyasr_lang_count(self._ptr))
        out = []
        for i in range(count):
            raw = self.lib.tinyasr_lang(self._ptr, i)
            if raw:
                out.append(raw.decode("utf-8"))
        return out

    def detect_language(self, pcm_f32: list[float] | array.array) -> tuple[str, float]:
        """Detect which of this model's languages is spoken in 16 kHz mono float audio."""
        if not self._lid_ptr:
            langs = self.languages
            return (langs[0] if langs else "en", 0.0)
        n = len(pcm_f32)
        if n == 0:
            langs = self.languages
            return (langs[0] if langs else "en", 0.0)
        arr = pcm_f32 if isinstance(pcm_f32, array.array) and pcm_f32.typecode == "f" else array.array("f", pcm_f32)
        c_buf = (ctypes.c_float * n).from_buffer(arr)
        candidates = ",".join(self.languages).encode("utf-8")
        lang_out = ctypes.create_string_buffer(32)
        prob = ctypes.c_float(0.0)
        rc = self.lib.tinylid_detect(
            self._lid_ptr, c_buf, n, candidates, lang_out, len(lang_out), ctypes.byref(prob)
        )
        if rc == 1:
            return (lang_out.value.decode("utf-8"), float(prob.value))
        langs = self.languages
        return (langs[0] if langs else "en", 0.0)

    def new_session(
        self, lang: str = "en", beam: int = 4, low_cpu: bool = False
    ) -> "TinyASRSession":
        return TinyASRSession(self, lang=lang, beam=beam, low_cpu=low_cpu)

    def transcribe_pcm(
        self,
        pcm_bytes_f32le: bytes,
        lang: str = "en",
        beam: int = 4,
        on_progress: Optional[Callable[[float, float], None]] = None,
    ) -> list[dict]:
        """Transcribe raw 16 kHz mono float32 little-endian PCM bytes using tinyasr_file."""
        err = ctypes.create_string_buffer(512)
        f_ptr = self.lib.tinyasr_file_new(
            self._ptr, lang.encode("utf-8"), beam, err, len(err)
        )
        if not f_ptr:
            msg = err.value.decode("utf-8", errors="replace") or "unknown error"
            raise TinyASRError(f"Failed to start file transcription: {msg}")

        words: list[dict] = []
        try:
            n_total = len(pcm_bytes_f32le) // 4
            if n_total > 0:
                buf = (ctypes.c_float * n_total).from_buffer_copy(pcm_bytes_f32le[: n_total * 4])
                chunk = 16000 * 10  # 10 s chunks
                for offset in range(0, n_total, chunk):
                    count = min(chunk, n_total - offset)
                    sub = ctypes.cast(
                        ctypes.byref(buf, offset * 4), ctypes.POINTER(ctypes.c_float)
                    )
                    self.lib.tinyasr_file_push(f_ptr, sub, count)
                    while True:
                        raw = self.lib.tinyasr_file_next(f_ptr)
                        if not raw:
                            break
                        words.extend(json.loads(raw.decode("utf-8")))
                    if on_progress:
                        prog = float(self.lib.tinyasr_file_progress(f_ptr))
                        pos = float(self.lib.tinyasr_file_position(f_ptr))
                        on_progress(prog, pos)
            self.lib.tinyasr_file_finish(f_ptr)
            while True:
                raw = self.lib.tinyasr_file_next(f_ptr)
                if not raw:
                    break
                words.extend(json.loads(raw.decode("utf-8")))
        finally:
            self.lib.tinyasr_file_free(f_ptr)
        return words

    def transcribe_file(
        self,
        audio_path: Path | str,
        lang: str = "en",
        beam: int = 4,
        on_progress: Optional[Callable[[float, float], None]] = None,
    ) -> str:
        """Decode any audio file via ffmpeg to 16 kHz mono f32le and transcribe it."""
        cmd = [
            "ffmpeg",
            "-nostdin",
            "-loglevel",
            "error",
            "-i",
            str(audio_path),
            "-f",
            "f32le",
            "-acodec",
            "pcm_f32le",
            "-ac",
            "1",
            "-ar",
            "16000",
            "-",
        ]
        proc = subprocess.run(cmd, check=True, capture_output=True)
        words = self.transcribe_pcm(proc.stdout, lang=lang, beam=beam, on_progress=on_progress)
        return join_words(words)

    def close(self) -> None:
        if self._lid_ptr:
            self.lib.tinylid_free(self._lid_ptr)
            self._lid_ptr = None
        if self._ptr:
            self.lib.tinyasr_free(self._ptr)
            self._ptr = None

    def __enter__(self) -> "TinyASRModels":
        return self

    def __exit__(self, *_: object) -> None:
        self.close()


class TinyASRSession:
    """Streaming dictation session wrapping tinyasr_session."""

    def __init__(
        self,
        models: TinyASRModels,
        lang: str = "en",
        beam: int = 4,
        low_cpu: bool = False,
    ) -> None:
        self.models = models
        self.lib = models.lib
        err = ctypes.create_string_buffer(512)
        self._ptr = self.lib.tinyasr_session_new(
            models._ptr,
            lang.encode("utf-8"),
            None,
            beam,
            1 if low_cpu else 0,
            err,
            len(err),
        )
        if not self._ptr:
            msg = err.value.decode("utf-8", errors="replace") or "unknown error"
            raise TinyASRError(f"Failed to start session for lang={lang!r}: {msg}")

    @property
    def lang(self) -> str:
        raw = self.lib.tinyasr_session_lang(self._ptr)
        return raw.decode("utf-8") if raw else ""

    def set_context(
        self,
        title: Optional[str] = None,
        description: Optional[str] = None,
        caption: Optional[str] = None,
        score: float = 0.0,
    ) -> None:
        self.lib.tinyasr_session_set_context(
            self._ptr,
            title.encode("utf-8") if title else None,
            description.encode("utf-8") if description else None,
            caption.encode("utf-8") if caption else None,
            score,
        )

    def push_bytes(self, pcm_f32le: bytes) -> list[dict]:
        n = len(pcm_f32le) // 4
        if n == 0 or not self._ptr:
            return []
        buf = (ctypes.c_float * n).from_buffer_copy(pcm_f32le[: n * 4])
        raw = self.lib.tinyasr_session_push(self._ptr, buf, n)
        if not raw:
            return []
        return json.loads(raw.decode("utf-8"))

    def finish(self) -> list[dict]:
        if not self._ptr:
            return []
        raw = self.lib.tinyasr_session_finish(self._ptr)
        if not raw:
            return []
        return json.loads(raw.decode("utf-8"))

    def close(self) -> None:
        if self._ptr:
            self.lib.tinyasr_session_free(self._ptr)
            self._ptr = None

    def __enter__(self) -> "TinyASRSession":
        return self

    def __exit__(self, *_: object) -> None:
        self.close()

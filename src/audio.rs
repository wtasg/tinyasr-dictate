use std::io::Write;
use std::path::Path;
use std::process::{Child, Command, Stdio};

use anyhow::{Context, Result, bail};

use crate::config::DEFAULT_SAMPLE_RATE;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MicBackend {
    PwRecord,
    Arecord,
}

impl MicBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::PwRecord => "pw-record",
            Self::Arecord => "arecord",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipboardBackend {
    WlCopy,
    Xclip,
    Xsel,
}

impl ClipboardBackend {
    fn command(self) -> (&'static str, &'static [&'static str]) {
        match self {
            Self::WlCopy => ("wl-copy", &[]),
            Self::Xclip => ("xclip", &["-selection", "clipboard"]),
            Self::Xsel => ("xsel", &["--clipboard", "--input"]),
        }
    }
}

/// Check whether an executable is available on PATH.
pub fn which(bin: &str) -> bool {
    Command::new("which")
        .arg(bin)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

/// Detect the microphone capture backend to use.
pub fn detect_mic_backend(preferred: &str) -> Result<MicBackend> {
    match preferred {
        "pw-record" => {
            if which("pw-record") {
                Ok(MicBackend::PwRecord)
            } else {
                bail!("configured audio backend 'pw-record' not found on PATH")
            }
        }
        "arecord" => {
            if which("arecord") {
                Ok(MicBackend::Arecord)
            } else {
                bail!("configured audio backend 'arecord' not found on PATH")
            }
        }
        _ => {
            if which("pw-record") {
                Ok(MicBackend::PwRecord)
            } else if which("arecord") {
                Ok(MicBackend::Arecord)
            } else {
                bail!("neither 'pw-record' nor 'arecord' is installed")
            }
        }
    }
}

/// Spawn a microphone recording process outputting raw f32le mono PCM at `sample_rate`.
pub fn start_mic(preferred: &str, sample_rate: u32) -> Result<(Child, MicBackend)> {
    let backend = detect_mic_backend(preferred)?;
    let child = match backend {
        MicBackend::PwRecord => Command::new("pw-record")
            .args([
                "--raw",
                "--rate",
                &sample_rate.to_string(),
                "--channels",
                "1",
                "--format",
                "f32",
                "-",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to spawn pw-record")?,
        MicBackend::Arecord => Command::new("arecord")
            .args([
                "-q",
                "-f",
                "FLOAT_LE",
                "-r",
                &sample_rate.to_string(),
                "-c",
                "1",
                "-t",
                "raw",
                "-",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("failed to spawn arecord")?,
    };
    Ok((child, backend))
}

/// Copy text to the Wayland or X11 clipboard.
pub fn copy_to_clipboard(text: &str, preferred: &str) -> Result<String> {
    if text.is_empty() {
        return Ok("Nothing to copy".to_string());
    }
    if preferred == "none" {
        return Ok("Clipboard disabled".to_string());
    }

    let candidates: &[ClipboardBackend] = match preferred {
        "wl-copy" => &[ClipboardBackend::WlCopy],
        "xclip" => &[ClipboardBackend::Xclip],
        "xsel" => &[ClipboardBackend::Xsel],
        _ => &[
            ClipboardBackend::WlCopy,
            ClipboardBackend::Xclip,
            ClipboardBackend::Xsel,
        ],
    };

    for backend in candidates {
        let (bin, args) = backend.command();
        if !which(bin) {
            continue;
        }
        let mut child = Command::new(bin)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .with_context(|| format!("failed to spawn {bin}"))?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(text.as_bytes())?;
        }
        let output = child.wait_with_output()?;
        if output.status.success() {
            return Ok(format!("Copied via {bin}"));
        }
        let err = String::from_utf8_lossy(&output.stderr);
        bail!("{bin} failed: {}", err.trim());
    }

    bail!("no clipboard tool found (install wl-clipboard, xclip, or xsel)")
}

/// Compute RMS level (0.0..=1.0) of float32 PCM samples.
pub fn pcm_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f32 = samples.iter().map(|s| s * s).sum();
    (sum / samples.len() as f32).sqrt().min(1.0)
}

/// Convert raw little-endian float32 PCM bytes into `Vec<f32>`.
pub fn bytes_to_f32le(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect()
}

/// Encode mono f32 PCM samples (in `[-1.0, 1.0]`) into a standard 16-bit PCM WAV buffer.
pub fn encode_wav_i16(samples: &[f32], sample_rate: u32) -> Vec<u8> {
    let data_len = (samples.len() * 2) as u32;
    let riff_len = 36 + data_len;
    let byte_rate = sample_rate * 2;

    let mut buf = Vec::with_capacity((44 + data_len) as usize);
    buf.extend_from_slice(b"RIFF");
    buf.extend_from_slice(&riff_len.to_le_bytes());
    buf.extend_from_slice(b"WAVE");
    buf.extend_from_slice(b"fmt ");
    buf.extend_from_slice(&16u32.to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes()); // PCM format
    buf.extend_from_slice(&1u16.to_le_bytes()); // mono
    buf.extend_from_slice(&sample_rate.to_le_bytes());
    buf.extend_from_slice(&byte_rate.to_le_bytes());
    buf.extend_from_slice(&2u16.to_le_bytes()); // block align
    buf.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    buf.extend_from_slice(b"data");
    buf.extend_from_slice(&data_len.to_le_bytes());

    for &s in samples {
        let clamped = s.clamp(-1.0, 1.0);
        let q = (clamped * i16::MAX as f32).round() as i16;
        buf.extend_from_slice(&q.to_le_bytes());
    }
    buf
}

/// Try decoding a simple mono 16 kHz PCM (i16 or f32) WAV directly in memory without ffmpeg.
pub fn try_decode_wav_16k_mono(bytes: &[u8]) -> Option<Vec<f32>> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut offset = 12;
    let mut format: Option<u16> = None;
    let mut channels: Option<u16> = None;
    let mut sample_rate: Option<u32> = None;
    let mut bits_per_sample: Option<u16> = None;
    let mut data: Option<&[u8]> = None;

    while offset + 8 <= bytes.len() {
        let id = &bytes[offset..offset + 4];
        let size = u32::from_le_bytes(bytes[offset + 4..offset + 8].try_into().ok()?) as usize;
        let start = offset + 8;
        let end = start.checked_add(size)?;
        if end > bytes.len() {
            return None;
        }
        match id {
            b"fmt " if size >= 16 => {
                format = Some(u16::from_le_bytes(bytes[start..start + 2].try_into().ok()?));
                channels = Some(u16::from_le_bytes(
                    bytes[start + 2..start + 4].try_into().ok()?,
                ));
                sample_rate = Some(u32::from_le_bytes(
                    bytes[start + 4..start + 8].try_into().ok()?,
                ));
                bits_per_sample = Some(u16::from_le_bytes(
                    bytes[start + 14..start + 16].try_into().ok()?,
                ));
            }
            b"data" => {
                data = Some(&bytes[start..end]);
            }
            _ => {}
        }
        offset = end + (size % 2);
    }

    if channels != Some(1) || sample_rate != Some(DEFAULT_SAMPLE_RATE) {
        return None;
    }
    let payload = data?;
    match (format, bits_per_sample) {
        (Some(1), Some(16)) => Some(
            payload
                .chunks_exact(2)
                .map(|c| i16::from_le_bytes([c[0], c[1]]) as f32 / i16::MAX as f32)
                .collect(),
        ),
        (Some(3), Some(32)) => Some(bytes_to_f32le(payload)),
        _ => None,
    }
}

/// Decode any audio file to 16 kHz mono f32 PCM samples.
/// Uses the fast built-in WAV reader when possible and falls back to `ffmpeg`.
pub fn decode_audio_file(path: &Path) -> Result<Vec<f32>> {
    if !path.exists() {
        bail!("audio file not found: {}", path.display());
    }
    if path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("wav"))
    {
        let raw = std::fs::read(path)
            .with_context(|| format!("failed to read WAV file {}", path.display()))?;
        if let Some(samples) = try_decode_wav_16k_mono(&raw) {
            return Ok(samples);
        }
    }

    if !which("ffmpeg") {
        bail!(
            "ffmpeg is required to decode {} (not a 16 kHz mono PCM WAV)",
            path.display()
        );
    }
    let output = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-i",
            &path.to_string_lossy(),
            "-f",
            "f32le",
            "-acodec",
            "pcm_f32le",
            "-ac",
            "1",
            "-ar",
            &DEFAULT_SAMPLE_RATE.to_string(),
            "-",
        ])
        .output()
        .context("failed to run ffmpeg")?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        bail!("ffmpeg failed: {}", err.trim());
    }
    Ok(bytes_to_f32le(&output.stdout))
}

/// Decode arbitrary uploaded audio bytes (e.g. from HTTP `/v1/audio/transcriptions`) to 16 kHz mono f32.
pub fn decode_audio_bytes(bytes: &[u8]) -> Result<Vec<f32>> {
    if let Some(samples) = try_decode_wav_16k_mono(bytes) {
        return Ok(samples);
    }
    if !which("ffmpeg") {
        bail!("uploaded audio is not 16 kHz mono PCM WAV and ffmpeg is not installed");
    }
    let mut child = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-i",
            "pipe:0",
            "-f",
            "f32le",
            "-acodec",
            "pcm_f32le",
            "-ac",
            "1",
            "-ar",
            &DEFAULT_SAMPLE_RATE.to_string(),
            "-",
        ])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("failed to spawn ffmpeg")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(bytes)?;
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        bail!("ffmpeg decode failed: {}", err.trim());
    }
    Ok(bytes_to_f32le(&output.stdout))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wav_encode_decode_roundtrip() {
        let input = vec![0.0f32, 0.25, -0.25, 0.75, -0.75, 1.0, -1.0];
        let wav = encode_wav_i16(&input, DEFAULT_SAMPLE_RATE);
        let decoded = try_decode_wav_16k_mono(&wav).expect("valid wav");
        assert_eq!(decoded.len(), input.len());
        for (a, b) in input.iter().zip(decoded.iter()) {
            assert!((a - b).abs() < 0.001, "expected {a}, got {b}");
        }
    }

    #[test]
    fn wav_decodes_float32_mono_16k() {
        let samples = [0.0f32, 0.5, -0.5, 0.25];
        let data_len = (samples.len() * 4) as u32;
        let mut buf = Vec::with_capacity(44 + data_len as usize);
        buf.extend_from_slice(b"RIFF");
        buf.extend_from_slice(&(36 + data_len).to_le_bytes());
        buf.extend_from_slice(b"WAVEfmt ");
        buf.extend_from_slice(&16u32.to_le_bytes());
        buf.extend_from_slice(&3u16.to_le_bytes()); // IEEE float
        buf.extend_from_slice(&1u16.to_le_bytes()); // mono
        buf.extend_from_slice(&DEFAULT_SAMPLE_RATE.to_le_bytes());
        buf.extend_from_slice(&(DEFAULT_SAMPLE_RATE * 4).to_le_bytes());
        buf.extend_from_slice(&4u16.to_le_bytes());
        buf.extend_from_slice(&32u16.to_le_bytes());
        buf.extend_from_slice(b"data");
        buf.extend_from_slice(&data_len.to_le_bytes());
        for s in samples {
            buf.extend_from_slice(&s.to_le_bytes());
        }
        let decoded = try_decode_wav_16k_mono(&buf).expect("valid f32 wav");
        assert_eq!(decoded, samples);
    }

    #[test]
    fn wav_rejects_invalid_headers() {
        assert!(try_decode_wav_16k_mono(b"not a wav file").is_none());
        let mut wrong_rate = encode_wav_i16(&[0.0; 4], 44_100);
        assert!(try_decode_wav_16k_mono(&wrong_rate).is_none());
        wrong_rate.truncate(20);
        assert!(try_decode_wav_16k_mono(&wrong_rate).is_none());
    }

    #[test]
    fn pcm_rms_values() {
        assert_eq!(pcm_rms(&[]), 0.0);
        assert_eq!(pcm_rms(&[0.0, 0.0]), 0.0);
        assert!((pcm_rms(&[0.5, -0.5]) - 0.5).abs() < 1e-6);
    }
}

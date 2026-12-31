use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, bail};

use crate::audio;
use crate::config::ProfileConfig;

/// Build a `multipart/form-data` request body for OpenAI-compatible `/audio/transcriptions`.
pub fn build_multipart_body(
    boundary: &str,
    filename: &str,
    content_type: &str,
    audio_bytes: &[u8],
    profile: &ProfileConfig,
) -> Vec<u8> {
    let mut body = Vec::with_capacity(audio_bytes.len() + 1024);

    let mut push_field = |name: &str, value: &str| {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(
            format!("Content-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n").as_bytes(),
        );
    };

    let model = profile.model.as_deref().unwrap_or("whisper-1");
    push_field("model", model);

    if !profile.lang.is_empty() && profile.lang != "auto" {
        push_field("language", &profile.lang);
    }
    if let Some(prompt) = profile.prompt.as_deref()
        && !prompt.is_empty()
    {
        push_field("prompt", prompt);
    }
    let fmt = profile.response_format.as_deref().unwrap_or("json");
    push_field("response_format", fmt);

    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(
        format!(
            "Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: {content_type}\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(audio_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    body
}

/// Send encoded audio bytes to a networked or internet OpenAI-compatible transcription endpoint.
pub fn transcribe_bytes(
    profile: &ProfileConfig,
    audio_bytes: &[u8],
    filename: &str,
    content_type: &str,
) -> Result<String> {
    let url = profile.transcription_url()?;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let boundary = format!("----tinyasr-dictate-{nanos}");
    let body = build_multipart_body(&boundary, filename, content_type, audio_bytes, profile);

    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(profile.timeout_secs.max(5)))
        .build();

    let mut req = agent.post(&url).set(
        "Content-Type",
        &format!("multipart/form-data; boundary={boundary}"),
    );
    if let Some(key) = profile.resolve_api_key() {
        req = req.set("Authorization", &format!("Bearer {key}"));
    }

    let resp = match req.send_bytes(&body) {
        Ok(r) => r,
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            bail!("transcription request to {url} failed (HTTP {code}): {text}");
        }
        Err(ureq::Error::Transport(err)) => {
            bail!("transcription request to {url} failed: {err}");
        }
    };

    let raw = resp
        .into_string()
        .context("failed to read transcription response body")?;

    let fmt = profile.response_format.as_deref().unwrap_or("json");
    if fmt == "text" {
        return Ok(raw.trim().to_string());
    }

    if let Ok(json) = serde_json::from_str::<serde_json::Value>(&raw)
        && let Some(text) = json.get("text").and_then(|v| v.as_str())
    {
        return Ok(text.trim().to_string());
    }

    // Some whisper.cpp / custom servers return plain text even when json is requested.
    Ok(raw.trim().to_string())
}

/// Transcribe raw 16 kHz mono f32 PCM samples via an OpenAI-compatible HTTP endpoint.
pub fn transcribe_pcm(
    profile: &ProfileConfig,
    samples: &[f32],
    sample_rate: u32,
) -> Result<String> {
    let wav = audio::encode_wav_i16(samples, sample_rate);
    transcribe_bytes(profile, &wav, "dictation.wav", "audio/wav")
}

/// Transcribe an audio file on disk via an OpenAI-compatible HTTP endpoint.
pub fn transcribe_file(profile: &ProfileConfig, path: &Path) -> Result<String> {
    if !path.exists() {
        bail!("audio file not found: {}", path.display());
    }
    let bytes = std::fs::read(path)
        .with_context(|| format!("failed to read audio file {}", path.display()))?;
    let filename = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "audio.wav".to_string());
    let content_type = guess_content_type(path);
    transcribe_bytes(profile, &bytes, &filename, content_type)
}

fn guess_content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
    {
        Some("wav") => "audio/wav",
        Some("mp3") => "audio/mpeg",
        Some("m4a") | Some("mp4") => "audio/mp4",
        Some("ogg") | Some("opus") => "audio/ogg",
        Some("flac") => "audio/flac",
        Some("webm") => "audio/webm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn multipart_body_contains_expected_parts() {
        let profile = Config::default().profiles["openai"].clone();
        let body = build_multipart_body("BOUNDARY123", "test.wav", "audio/wav", b"RIFFDATA", &profile);
        let s = String::from_utf8_lossy(&body);
        assert!(s.contains("--BOUNDARY123\r\n"));
        assert!(s.contains("name=\"model\"\r\n\r\nwhisper-1"));
        assert!(s.contains("name=\"language\"\r\n\r\nen"));
        assert!(s.contains("filename=\"test.wav\""));
        assert!(s.contains("RIFFDATA"));
        assert!(s.contains("--BOUNDARY123--\r\n"));
    }
}

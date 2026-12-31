use std::sync::Arc;

use anyhow::{Context, Result, bail};
use tiny_http::{Header, Method, Response, Server, StatusCode};

use crate::audio;
use crate::backend::local::LocalEngine;
use crate::config::ProfileConfig;

/// Parsed multipart form data for `/v1/audio/transcriptions`.
#[derive(Debug, Default)]
pub struct ParsedTranscriptionForm {
    pub file_bytes: Vec<u8>,
    pub language: Option<String>,
    pub response_format: Option<String>,
}

/// Parse a `multipart/form-data` body without external dependencies.
pub fn parse_multipart_form(content_type: &str, body: &[u8]) -> Result<ParsedTranscriptionForm> {
    let boundary = extract_boundary(content_type)
        .context("missing multipart boundary in Content-Type header")?;
    let delim = format!("--{boundary}");
    let delim_bytes = delim.as_bytes();

    let mut form = ParsedTranscriptionForm::default();
    let mut pos = 0;

    while let Some(rel) = find_bytes(&body[pos..], delim_bytes) {
        let part_start = pos + rel + delim_bytes.len();
        if body[part_start..].starts_with(b"--") {
            break;
        }
        let content_start = if body[part_start..].starts_with(b"\r\n") {
            part_start + 2
        } else if body[part_start..].starts_with(b"\n") {
            part_start + 1
        } else {
            part_start
        };

        let next_rel = match find_bytes(&body[content_start..], delim_bytes) {
            Some(i) => i,
            None => break,
        };
        let mut part = &body[content_start..content_start + next_rel];
        if part.ends_with(b"\r\n") {
            part = &part[..part.len() - 2];
        } else if part.ends_with(b"\n") {
            part = &part[..part.len() - 1];
        }

        let (header_bytes, payload) = if let Some(idx) = find_bytes(part, b"\r\n\r\n") {
            (&part[..idx], &part[idx + 4..])
        } else if let Some(idx) = find_bytes(part, b"\n\n") {
            (&part[..idx], &part[idx + 2..])
        } else {
            pos = content_start + next_rel;
            continue;
        };

        let headers = String::from_utf8_lossy(header_bytes);
        let name = extract_disposition_field(&headers, "name");
        match name.as_deref() {
            Some("file") => {
                form.file_bytes = payload.to_vec();
            }
            Some("language") => {
                let val = String::from_utf8_lossy(payload).trim().to_string();
                if !val.is_empty() {
                    form.language = Some(val);
                }
            }
            Some("response_format") => {
                let val = String::from_utf8_lossy(payload).trim().to_string();
                if !val.is_empty() {
                    form.response_format = Some(val);
                }
            }
            _ => {}
        }

        pos = content_start + next_rel;
    }

    if form.file_bytes.is_empty() {
        bail!("multipart form is missing non-empty 'file' part");
    }
    Ok(form)
}

fn extract_boundary(content_type: &str) -> Option<String> {
    for part in content_type.split(';') {
        let part = part.trim();
        if let Some(rest) = part.strip_prefix("boundary=") {
            return Some(rest.trim_matches('"').to_string());
        }
    }
    None
}

fn extract_disposition_field(headers: &str, key: &str) -> Option<String> {
    let needle = format!("{key}=\"");
    let start = headers.find(&needle)? + needle.len();
    let end = headers[start..].find('"')? + start;
    Some(headers[start..end].to_string())
}

fn find_bytes(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || needle.len() > haystack.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn json_header() -> Header {
    Header::from_bytes(&b"Content-Type"[..], &b"application/json"[..]).unwrap()
}

fn text_header() -> Header {
    Header::from_bytes(&b"Content-Type"[..], &b"text/plain; charset=utf-8"[..]).unwrap()
}

/// Start an OpenAI-compatible HTTP transcription server backed by local TinyASR.
pub fn run_server(
    bind: &str,
    profile: &ProfileConfig,
    api_key: Option<String>,
) -> Result<()> {
    let engine = Arc::new(LocalEngine::load(profile)?);
    let default_lang = profile.lang.clone();
    let beam = profile.beam;
    let langs = engine.languages();

    let server = Server::http(bind)
        .map_err(|e| anyhow::anyhow!("failed to bind server on {bind}: {e}"))?;

    println!(
        "tinyasr-dictate server listening on http://{bind} (model={}, langs={}, load={} ms, auth={})",
        engine.paths.asr.display(),
        langs.join(","),
        engine.load_ms,
        if api_key.is_some() { "bearer" } else { "none" }
    );
    println!("Endpoints: GET /health, GET /v1/models, POST /v1/audio/transcriptions");

    for mut req in server.incoming_requests() {
        let url_path = req.url().split('?').next().unwrap_or("/");
        let method = req.method().clone();

        if let Some(expected_key) = api_key.as_deref()
            && url_path != "/health"
        {
            let authorized = req
                .headers()
                .iter()
                .find(|h| h.field.equiv("Authorization"))
                .is_some_and(|h| {
                    h.value.as_str().trim() == format!("Bearer {expected_key}")
                });
            if !authorized {
                let body = serde_json::json!({"error": {"message": "unauthorized"}}).to_string();
                let resp = Response::from_string(body)
                    .with_status_code(StatusCode(401))
                    .with_header(json_header());
                let _ = req.respond(resp);
                continue;
            }
        }

        match (method, url_path) {
            (Method::Get, "/health") => {
                let body = serde_json::json!({
                    "status": "ok",
                    "engine": "tinyasr",
                    "languages": langs,
                    "para_loaded": engine.para_loaded,
                })
                .to_string();
                let resp = Response::from_string(body).with_header(json_header());
                let _ = req.respond(resp);
            }
            (Method::Get, "/v1/models") => {
                let body = serde_json::json!({
                    "object": "list",
                    "data": [{
                        "id": "tinyasr",
                        "object": "model",
                        "owned_by": "local",
                        "languages": langs,
                    }]
                })
                .to_string();
                let resp = Response::from_string(body).with_header(json_header());
                let _ = req.respond(resp);
            }
            (Method::Post, "/v1/audio/transcriptions") => {
                let content_type = req
                    .headers()
                    .iter()
                    .find(|h| h.field.equiv("Content-Type"))
                    .map(|h| h.value.as_str().to_string())
                    .unwrap_or_default();

                let mut body = Vec::new();
                if let Err(e) = req.as_reader().read_to_end(&mut body) {
                    let msg = serde_json::json!({"error": {"message": e.to_string()}}).to_string();
                    let _ = req.respond(
                        Response::from_string(msg)
                            .with_status_code(StatusCode(400))
                            .with_header(json_header()),
                    );
                    continue;
                }

                let form = match parse_multipart_form(&content_type, &body) {
                    Ok(f) => f,
                    Err(e) => {
                        let msg = serde_json::json!({"error": {"message": e.to_string()}}).to_string();
                        let _ = req.respond(
                            Response::from_string(msg)
                                .with_status_code(StatusCode(400))
                                .with_header(json_header()),
                        );
                        continue;
                    }
                };

                let lang = form.language.as_deref().unwrap_or(&default_lang);
                let result = audio::decode_audio_bytes(&form.file_bytes)
                    .and_then(|samples| engine.transcribe_pcm(&samples, lang, beam));

                match result {
                    Ok(text) => {
                        let resp = if form.response_format.as_deref() == Some("text") {
                            Response::from_string(text).with_header(text_header())
                        } else {
                            let json = serde_json::json!({"text": text}).to_string();
                            Response::from_string(json).with_header(json_header())
                        };
                        let _ = req.respond(resp);
                    }
                    Err(e) => {
                        let msg = serde_json::json!({"error": {"message": e.to_string()}}).to_string();
                        let _ = req.respond(
                            Response::from_string(msg)
                                .with_status_code(StatusCode(500))
                                .with_header(json_header()),
                        );
                    }
                }
            }
            _ => {
                let msg = serde_json::json!({"error": {"message": "not found"}}).to_string();
                let _ = req.respond(
                    Response::from_string(msg)
                        .with_status_code(StatusCode(404))
                        .with_header(json_header()),
                );
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::remote::build_multipart_body;
    use crate::config::Config;

    #[test]
    fn multipart_roundtrip_with_remote_builder() {
        let profile = Config::default().profiles["lan"].clone();
        let raw_wav = b"RIFF1234WAVEfmt ";
        let body = build_multipart_body("TESTBOUNDARY", "clip.wav", "audio/wav", raw_wav, &profile);
        let parsed =
            parse_multipart_form("multipart/form-data; boundary=TESTBOUNDARY", &body).unwrap();
        assert_eq!(parsed.file_bytes, raw_wav);
        assert_eq!(parsed.language.as_deref(), Some("en"));
        assert_eq!(parsed.response_format.as_deref(), Some("json"));
    }
}

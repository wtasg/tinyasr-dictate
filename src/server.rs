use std::sync::Arc;
use std::thread;

use anyhow::{Context, Result, bail};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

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

fn error_response(status: u16, message: impl Into<String>) -> Response<std::io::Cursor<Vec<u8>>> {
    let body = serde_json::json!({"error": {"message": message.into()}}).to_string();
    Response::from_string(body)
        .with_status_code(StatusCode(status))
        .with_header(json_header())
}

struct ServerState {
    engine: LocalEngine,
    default_lang: String,
    beam: usize,
    langs: Vec<String>,
    api_key: Option<String>,
}

fn handle_request(mut req: Request, state: &ServerState) {
    let url_path = req.url().split('?').next().unwrap_or("/");
    let method = req.method().clone();

    if let Some(expected_key) = state.api_key.as_deref()
        && url_path != "/health"
    {
        let authorized = req
            .headers()
            .iter()
            .find(|h| h.field.equiv("Authorization"))
            .is_some_and(|h| h.value.as_str().trim() == format!("Bearer {expected_key}"));
        if !authorized {
            let _ = req.respond(error_response(401, "unauthorized"));
            return;
        }
    }

    match (method, url_path) {
        (Method::Get, "/health") => {
            let body = serde_json::json!({
                "status": "ok",
                "engine": "tinyasr",
                "languages": state.langs,
                "para_loaded": state.engine.para_loaded,
                "lid_loaded": state.engine.lid_loaded,
            })
            .to_string();
            let _ = req.respond(Response::from_string(body).with_header(json_header()));
        }
        (Method::Get, "/v1/models") => {
            let body = serde_json::json!({
                "object": "list",
                "data": [{
                    "id": "tinyasr",
                    "object": "model",
                    "owned_by": "local",
                    "languages": state.langs,
                }]
            })
            .to_string();
            let _ = req.respond(Response::from_string(body).with_header(json_header()));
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
                let _ = req.respond(error_response(400, e.to_string()));
                return;
            }

            let form = match parse_multipart_form(&content_type, &body) {
                Ok(f) => f,
                Err(e) => {
                    let _ = req.respond(error_response(400, e.to_string()));
                    return;
                }
            };

            let lang = form.language.as_deref().unwrap_or(&state.default_lang);
            let result = audio::decode_audio_bytes(&form.file_bytes)
                .and_then(|samples| state.engine.transcribe_pcm(&samples, lang, state.beam));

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
                    let _ = req.respond(error_response(500, e.to_string()));
                }
            }
        }
        _ => {
            let _ = req.respond(error_response(404, "not found"));
        }
    }
}

/// Start an OpenAI-compatible HTTP transcription server backed by local TinyASR.
pub fn run_server(bind: &str, profile: &ProfileConfig, api_key: Option<String>) -> Result<()> {
    let engine = LocalEngine::load(profile)?;
    let langs = engine.languages();
    let load_ms = engine.load_ms;
    let asr_display = engine.paths.asr.display().to_string();
    let has_auth = api_key.is_some();

    let state = Arc::new(ServerState {
        engine,
        default_lang: profile.lang.clone(),
        beam: profile.beam,
        langs: langs.clone(),
        api_key,
    });

    let server = Server::http(bind)
        .map_err(|e| anyhow::anyhow!("failed to bind server on {bind}: {e}"))?;

    println!(
        "tinyasr-dictate server listening on http://{bind} (model={asr_display}, langs={}, load={load_ms} ms, auth={})",
        langs.join(","),
        if has_auth { "bearer" } else { "none" }
    );
    println!("Endpoints: GET /health, GET /v1/models, POST /v1/audio/transcriptions");

    for req in server.incoming_requests() {
        let state = Arc::clone(&state);
        thread::spawn(move || handle_request(req, &state));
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

    #[test]
    fn multipart_errors_without_file() {
        let body = b"--B\r\nContent-Disposition: form-data; name=\"language\"\r\n\r\nen\r\n--B--\r\n";
        assert!(parse_multipart_form("multipart/form-data; boundary=B", body).is_err());
    }

    #[test]
    fn server_routes_health_auth_and_404() {
        let profile = Config::default().profiles["local"].clone();
        let Ok(engine) = LocalEngine::load(&profile) else {
            // Skip route test if local models aren't present in CI.
            return;
        };
        let state = Arc::new(ServerState {
            langs: engine.languages(),
            engine,
            default_lang: "en".into(),
            beam: 1,
            api_key: Some("secret-token".into()),
        });
        let server = Server::http("127.0.0.1:0").unwrap();
        let addr = server.server_addr().to_ip().unwrap();
        let base = format!("http://{addr}");

        let srv_state = Arc::clone(&state);
        let handle = thread::spawn(move || {
            for _ in 0..4 {
                if let Ok(Some(req)) = server.recv_timeout(std::time::Duration::from_secs(5)) {
                    handle_request(req, &srv_state);
                }
            }
        });

        // 1. /health works without auth
        let resp = ureq::get(&format!("{base}/health")).call().unwrap();
        assert_eq!(resp.status(), 200);
        let json: serde_json::Value = resp.into_json().unwrap();
        assert_eq!(json["status"], "ok");

        // 2. /v1/models without auth -> 401
        let err = ureq::get(&format!("{base}/v1/models")).call().unwrap_err();
        assert!(matches!(err, ureq::Error::Status(401, _)));

        // 3. /v1/models with valid bearer token -> 200
        let resp = ureq::get(&format!("{base}/v1/models"))
            .set("Authorization", "Bearer secret-token")
            .call()
            .unwrap();
        assert_eq!(resp.status(), 200);

        // 4. Unknown path with auth -> 404
        let err = ureq::get(&format!("{base}/nope"))
            .set("Authorization", "Bearer secret-token")
            .call()
            .unwrap_err();
        assert!(matches!(err, ureq::Error::Status(404, _)));

        handle.join().unwrap();
    }
}

use std::io::{BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use anyhow::{Context, Result};

use crate::audio;
use crate::backend::local::LocalEngine;
use crate::backend::remote;
use crate::config::{Config, ProfileConfig, ProfileKind};
use crate::injector::{self, TextInjector};
use crate::ipc::{self, DaemonState, IpcCommand, IpcResponse, StatusSnapshot};
use crate::text::format_inline;

struct ActiveMic {
    stop: Arc<AtomicBool>,
    child: Arc<Mutex<Option<Child>>>,
}

impl ActiveMic {
    fn new() -> Self {
        Self {
            stop: Arc::new(AtomicBool::new(false)),
            child: Arc::new(Mutex::new(None)),
        }
    }

    fn stop_and_kill(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Ok(mut guard) = self.child.lock()
            && let Some(mut child) = guard.take()
        {
            let _ = child.kill();
            let _ = child.wait();
        }
    }

    fn set_child(&self, child: Child) {
        if let Ok(mut guard) = self.child.lock() {
            *guard = Some(child);
        }
    }

    fn is_stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }
}

struct SharedState {
    config: Config,
    profile_name: String,
    lang_override: Option<String>,
    status: StatusSnapshot,
    local_engine: Option<Arc<LocalEngine>>,
    active_mic: Option<Arc<ActiveMic>>,
    shutdown: bool,
}

impl SharedState {
    fn effective_profile(&self) -> Result<ProfileConfig> {
        let (_, base) = self.config.resolve_profile(Some(&self.profile_name))?;
        let mut p = base.clone();
        if let Some(lang) = &self.lang_override {
            p.lang = lang.clone();
        }
        Ok(p)
    }

    fn transition(&mut self, next: DaemonState) {
        if self.status.state.can_transition_to(next) {
            self.status.state = next;
        } else {
            self.status.state = next;
        }
    }
}

fn play_cue(enabled: bool, kind: &str) {
    if !enabled {
        return;
    }
    let sound = match kind {
        "start" => "audio-volume-change",
        "stop" => "message",
        _ => return,
    };
    if audio::which("canberra-gtk-play") {
        let _ = Command::new("canberra-gtk-play")
            .args(["-i", sound])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

pub fn run_daemon(cfg: Config, profile_name: String, socket_override: Option<&Path>) -> Result<()> {
    let socket_path = ipc::default_socket_path(
        socket_override.or(cfg.daemon.socket_path.as_deref()),
    );
    let listener = ipc::bind_socket(&socket_path)?;
    let injector_box: Arc<Box<dyn TextInjector>> =
        Arc::from(injector::build_injector(&cfg.injection, &cfg.clipboard.backend));
    let injector_name = injector_box.name().to_string();

    let (_, base_profile) = cfg.resolve_profile(Some(&profile_name))?;
    let initial_lang = base_profile.lang.clone();
    let initial_kind = base_profile.kind.clone();

    let mut local_engine = None;
    if cfg.daemon.preload_local_model && initial_kind == ProfileKind::Local {
        match LocalEngine::load(base_profile) {
            Ok(engine) => {
                eprintln!(
                    "🎙️ Daemon preloaded local model ({}, load={} ms, para={}, lid={})",
                    engine.paths.asr.display(),
                    engine.load_ms,
                    engine.para_loaded,
                    engine.lid_loaded,
                );
                local_engine = Some(Arc::new(engine));
            }
            Err(e) => {
                eprintln!("warning: failed to preload local model: {e}");
            }
        }
    }

    let shared = Arc::new(Mutex::new(SharedState {
        config: cfg,
        profile_name: profile_name.clone(),
        lang_override: None,
        status: StatusSnapshot::new(&profile_name, &initial_lang, &injector_name),
        local_engine,
        active_mic: None,
        shutdown: false,
    }));

    eprintln!(
        "tinyasr-dictate daemon listening on {} (profile={profile_name}, lang={initial_lang}, injector={injector_name})",
        socket_path.display()
    );

    for stream in listener.incoming() {
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                eprintln!("IPC accept error: {e}");
                continue;
            }
        };
        handle_connection(stream, &shared, &injector_box);
        if shared.lock().is_ok_and(|g| g.shutdown) {
            break;
        }
    }

    if let Ok(mut guard) = shared.lock()
        && let Some(mic) = guard.active_mic.take()
    {
        mic.stop_and_kill();
    }
    let _ = std::fs::remove_file(&socket_path);
    eprintln!("🔇 Daemon stopped cleanly.");
    Ok(())
}

fn handle_connection(
    mut stream: UnixStream,
    shared: &Arc<Mutex<SharedState>>,
    injector: &Arc<Box<dyn TextInjector>>,
) {
    let line = {
        let Ok(cloned) = stream.try_clone() else {
            return;
        };
        let mut reader = BufReader::new(cloned);
        match ipc::read_bounded_line(&mut reader) {
            Ok(l) => l,
            Err(e) => {
                write_response(&mut stream, &IpcResponse::err(e.to_string()));
                return;
            }
        }
    };

    let req = match ipc::parse_request_line(&line) {
        Ok(r) => r,
        Err(e) => {
            write_response(&mut stream, &IpcResponse::err(e.to_string()));
            return;
        }
    };

    let resp = match req.command {
        IpcCommand::Status => {
            let guard = shared.lock().unwrap();
            IpcResponse::ok_status(guard.status.clone())
        }
        IpcCommand::Start => start_dictation(shared, injector),
        IpcCommand::Stop => stop_dictation(shared),
        IpcCommand::Toggle => {
            let is_active = shared.lock().unwrap().status.state.is_active();
            if is_active {
                stop_dictation(shared)
            } else {
                start_dictation(shared, injector)
            }
        }
        IpcCommand::SwitchProfile { name } => {
            let mut guard = shared.lock().unwrap();
            if !guard.config.profiles.contains_key(&name) {
                let known: Vec<&str> = guard.config.profiles.keys().map(String::as_str).collect();
                IpcResponse::err(format!(
                    "unknown profile '{name}'. Available: {}",
                    known.join(", ")
                ))
            } else {
                guard.profile_name = name.clone();
                guard.lang_override = None;
                let lang = guard.config.profiles[&name].lang.clone();
                guard.status.profile = name.clone();
                guard.status.lang = lang;
                guard.local_engine = None;
                IpcResponse::ok_msg(
                    format!("switched profile to '{name}' (runtime-only)"),
                    Some(guard.status.clone()),
                )
            }
        }
        IpcCommand::SetLang { lang } => {
            let mut guard = shared.lock().unwrap();
            guard.lang_override = Some(lang.clone());
            guard.status.lang = lang.clone();
            IpcResponse::ok_msg(
                format!("language set to '{lang}' for next session (runtime-only)"),
                Some(guard.status.clone()),
            )
        }
        IpcCommand::Shutdown => {
            let mut guard = shared.lock().unwrap();
            if let Some(mic) = guard.active_mic.take() {
                mic.stop_and_kill();
            }
            guard.shutdown = true;
            guard.transition(DaemonState::Idle);
            IpcResponse::ok_msg("shutting down", Some(guard.status.clone()))
        }
    };

    write_response(&mut stream, &resp);
}

fn write_response(stream: &mut UnixStream, resp: &IpcResponse) {
    if let Ok(encoded) = serde_json::to_string(resp) {
        let _ = stream.write_all(encoded.as_bytes());
        let _ = stream.write_all(b"\n");
        let _ = stream.flush();
    }
}

fn stop_dictation(shared: &Arc<Mutex<SharedState>>) -> IpcResponse {
    let mut guard = shared.lock().unwrap();
    let Some(mic) = guard.active_mic.as_ref().cloned() else {
        return IpcResponse::ok_msg("already idle", Some(guard.status.clone()));
    };
    guard.transition(DaemonState::Stopping);
    let cue = guard.config.daemon.audio_cues;
    drop(guard);

    mic.stop_and_kill();
    play_cue(cue, "stop");

    let guard = shared.lock().unwrap();
    IpcResponse::ok_msg("stopping dictation", Some(guard.status.clone()))
}

fn start_dictation(
    shared: &Arc<Mutex<SharedState>>,
    injector: &Arc<Box<dyn TextInjector>>,
) -> IpcResponse {
    let (profile, cfg, cached_engine) = {
        let mut guard = shared.lock().unwrap();
        if guard.status.state.is_active() {
            return IpcResponse::ok_msg("already active", Some(guard.status.clone()));
        }
        let profile = match guard.effective_profile() {
            Ok(p) => p,
            Err(e) => return IpcResponse::err(e.to_string()),
        };
        guard.transition(DaemonState::Loading);
        guard.status.last_error = None;
        guard.status.partial.clear();
        guard.status.detected_lang = None;
        guard.status.elapsed_secs = 0.0;
        (profile, guard.config.clone(), guard.local_engine.clone())
    };

    let mic = Arc::new(ActiveMic::new());
    {
        let mut guard = shared.lock().unwrap();
        guard.active_mic = Some(Arc::clone(&mic));
    }

    let shared_worker = Arc::clone(shared);
    let injector_worker = Arc::clone(injector);
    thread::spawn(move || {
        let res = match profile.kind {
            ProfileKind::Local => {
                run_local_worker(&shared_worker, &cfg, &profile, cached_engine, &mic, &injector_worker)
            }
            ProfileKind::OpenaiCompat => {
                run_remote_worker(&shared_worker, &cfg, &profile, &mic, &injector_worker)
            }
        };

        let mut guard = shared_worker.lock().unwrap();
        guard.active_mic = None;
        guard.status.elapsed_secs = 0.0;
        match res {
            Ok(()) => {
                guard.transition(DaemonState::Idle);
            }
            Err(e) => {
                guard.status.last_error = Some(e.to_string());
                guard.transition(DaemonState::Error);
                eprintln!("daemon worker error: {e}");
            }
        }
    });

    let guard = shared.lock().unwrap();
    IpcResponse::ok_msg("starting dictation", Some(guard.status.clone()))
}

fn run_local_worker(
    shared: &Arc<Mutex<SharedState>>,
    cfg: &Config,
    profile: &ProfileConfig,
    cached_engine: Option<Arc<LocalEngine>>,
    mic: &Arc<ActiveMic>,
    injector: &Arc<Box<dyn TextInjector>>,
) -> Result<()> {
    let engine = match cached_engine {
        Some(e) => e,
        None => {
            let loaded = Arc::new(LocalEngine::load(profile)?);
            let mut guard = shared.lock().unwrap();
            guard.local_engine = Some(Arc::clone(&loaded));
            loaded
        }
    };

    let (mut child, _backend) = audio::start_mic(&cfg.audio.backend, cfg.audio.sample_rate)?;
    let mut stdout = child.stdout.take().context("failed to open mic stdout pipe")?;
    mic.set_child(child);

    {
        let mut guard = shared.lock().unwrap();
        guard.transition(DaemonState::Listening);
    }
    play_cue(cfg.daemon.audio_cues, "start");

    let auto_lang = profile.lang == "auto" && engine.lid_loaded;
    let onset_samples = (cfg.audio.sample_rate as usize * cfg.lid.onset_ms as usize) / 1000;
    let mut onset_buf: Vec<f32> = Vec::new();
    let mut session = if auto_lang {
        None
    } else {
        let mut s = engine.new_session(&profile.lang, profile.beam, profile.low_cpu)?;
        s.set_context_phrases(&cfg.hotwords.phrases, cfg.hotwords.score);
        Some(s)
    };

    let start = Instant::now();
    let chunk_samples = (cfg.audio.sample_rate as usize * cfg.audio.chunk_ms as usize) / 1000;
    let chunk_bytes = chunk_samples.max(160) * 4;
    let mut buf = vec![0u8; chunk_bytes];
    let mut remainder: Vec<u8> = Vec::new();
    let mut injected_len = 0usize;

    while !mic.is_stopped() {
        let n = std::io::Read::read(&mut stdout, &mut buf)?;
        if n == 0 {
            if !mic.is_stopped() {
                anyhow::bail!("microphone capture ended unexpectedly");
            }
            break;
        }
        remainder.extend_from_slice(&buf[..n]);
        let aligned = (remainder.len() / 4) * 4;
        if aligned == 0 {
            continue;
        }
        let samples = audio::bytes_to_f32le(&remainder[..aligned]);
        remainder.drain(..aligned);

        if session.is_none() {
            onset_buf.extend_from_slice(&samples);
            if onset_buf.len() >= onset_samples {
                let (detected, _prob) =
                    engine.detect_language_with_confidence(&onset_buf, cfg.lid.min_confidence);
                {
                    let mut guard = shared.lock().unwrap();
                    guard.status.detected_lang = Some(detected.clone());
                }
                let mut s = engine.new_session(&detected, profile.beam, profile.low_cpu)?;
                s.set_context_phrases(&cfg.hotwords.phrases, cfg.hotwords.score);
                if let Some(update) = s.push(&onset_buf) {
                    if !injector.is_clipboard_only() && update.committed.len() > injected_len {
                        let delta = &update.committed[injected_len..];
                        let chunk =
                            injector::format_commit_chunk(delta, cfg.injection.trailing_space);
                        if !chunk.is_empty() {
                            injector.inject(&chunk)?;
                        }
                        injected_len = update.committed.len();
                    }
                    let mut guard = shared.lock().unwrap();
                    guard.status.elapsed_secs = start.elapsed().as_secs_f32();
                    guard.status.partial = format_inline(&update.committed, &update.partial);
                }
                onset_buf.clear();
                session = Some(s);
            }
            continue;
        }

        if let Some(s) = session.as_mut()
            && let Some(update) = s.push(&samples)
        {
            if !injector.is_clipboard_only() && update.committed.len() > injected_len {
                let delta = &update.committed[injected_len..];
                let chunk = injector::format_commit_chunk(delta, cfg.injection.trailing_space);
                if !chunk.is_empty() {
                    injector.inject(&chunk)?;
                }
                injected_len = update.committed.len();
            }
            let mut guard = shared.lock().unwrap();
            guard.status.elapsed_secs = start.elapsed().as_secs_f32();
            guard.status.partial = format_inline(&update.committed, &update.partial);
        }
    }

    mic.stop_and_kill();
    {
        let mut guard = shared.lock().unwrap();
        guard.transition(DaemonState::Finalizing);
    }

    let final_text = if let Some(mut s) = session {
        s.finish()
    } else if !onset_buf.is_empty() {
        let (detected, _) =
            engine.detect_language_with_confidence(&onset_buf, cfg.lid.min_confidence);
        let mut guard = shared.lock().unwrap();
        guard.status.detected_lang = Some(detected.clone());
        drop(guard);
        let mut s = engine.new_session(&detected, profile.beam, profile.low_cpu)?;
        s.set_context_phrases(&cfg.hotwords.phrases, cfg.hotwords.score);
        s.push(&onset_buf);
        s.finish()
    } else {
        String::new()
    };
    if injector.is_clipboard_only() {
        if !final_text.is_empty() {
            let _ = injector.inject(&final_text);
        }
    } else if final_text.len() > injected_len {
        let delta = &final_text[injected_len..];
        let chunk = injector::format_commit_chunk(delta, cfg.injection.trailing_space);
        if !chunk.is_empty() {
            let _ = injector.inject(&chunk);
        }
    } else if let Some(logged) =
        injector::handle_replace_for_injection(&cfg.injection.replace_policy, &final_text)
    {
        eprintln!("[tinypar replace ignored for injection: {logged}]");
    }

    let mut guard = shared.lock().unwrap();
    guard.status.partial = final_text;
    Ok(())
}

fn run_remote_worker(
    shared: &Arc<Mutex<SharedState>>,
    cfg: &Config,
    profile: &ProfileConfig,
    mic: &Arc<ActiveMic>,
    injector: &Arc<Box<dyn TextInjector>>,
) -> Result<()> {
    let (mut child, _backend) = audio::start_mic(&cfg.audio.backend, cfg.audio.sample_rate)?;
    let mut stdout = child.stdout.take().context("failed to open mic stdout pipe")?;
    mic.set_child(child);

    {
        let mut guard = shared.lock().unwrap();
        guard.transition(DaemonState::Listening);
    }
    play_cue(cfg.daemon.audio_cues, "start");

    let start = Instant::now();
    let chunk_samples = (cfg.audio.sample_rate as usize * cfg.audio.chunk_ms as usize) / 1000;
    let chunk_bytes = chunk_samples.max(160) * 4;
    let mut buf = vec![0u8; chunk_bytes];
    let mut remainder: Vec<u8> = Vec::new();
    let mut all_samples: Vec<f32> = Vec::new();

    while !mic.is_stopped() {
        let n = std::io::Read::read(&mut stdout, &mut buf)?;
        if n == 0 {
            if !mic.is_stopped() {
                anyhow::bail!("microphone capture ended unexpectedly");
            }
            break;
        }
        remainder.extend_from_slice(&buf[..n]);
        let aligned = (remainder.len() / 4) * 4;
        if aligned == 0 {
            continue;
        }
        let samples = audio::bytes_to_f32le(&remainder[..aligned]);
        remainder.drain(..aligned);
        all_samples.extend_from_slice(&samples);

        let mut guard = shared.lock().unwrap();
        guard.status.elapsed_secs = start.elapsed().as_secs_f32();
    }

    mic.stop_and_kill();
    if all_samples.is_empty() {
        return Ok(());
    }

    {
        let mut guard = shared.lock().unwrap();
        guard.transition(DaemonState::Uploading);
    }
    let text = remote::transcribe_pcm(profile, &all_samples, cfg.audio.sample_rate)?;
    let chunk = injector::format_commit_chunk(&text, cfg.injection.trailing_space);
    if !chunk.is_empty() {
        injector.inject(&chunk)?;
    }

    let mut guard = shared.lock().unwrap();
    guard.status.partial = text;
    Ok(())
}

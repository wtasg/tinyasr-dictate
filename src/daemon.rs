use std::io::{BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Instant;

use anyhow::{Context, Result};

use crate::audio;
use crate::backend::TranscriptUpdate;
use crate::backend::local::{LocalEngine, LocalSession};
use crate::backend::remote;
use crate::config::{Config, InjectionMode, ProfileConfig, ProfileKind};
use crate::history;
use crate::injector::{self, TextInjector};
use crate::ipc::{self, DaemonState, IpcCommand, IpcResponse, StatusSnapshot};
use crate::text::format_inline;
use crate::transform::{self, TransformResult};
use crate::vad_stream::{OrderedResults, UtteranceChunker};

#[derive(Debug, Clone, Copy)]
enum AudioCue {
    Start,
    Stop,
}

impl AudioCue {
    fn sound_name(self) -> &'static str {
        match self {
            Self::Start => "audio-volume-change",
            Self::Stop => "message",
        }
    }
}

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

impl Drop for ActiveMic {
    fn drop(&mut self) {
        self.stop_and_kill();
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
        if !self.status.state.can_transition_to(next) {
            eprintln!(
                "warning: unexpected daemon state transition {:?} -> {:?}",
                self.status.state, next
            );
            return;
        }
        self.status.state = next;
    }
}

fn play_cue(enabled: bool, cue: AudioCue) {
    if !enabled {
        return;
    }
    if audio::which("canberra-gtk-play") {
        let _ = Command::new("canberra-gtk-play")
            .args(["-i", cue.sound_name()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
    }
}

pub fn run_daemon(cfg: Config, profile_name: String, socket_override: Option<&Path>) -> Result<()> {
    let socket_path =
        ipc::default_socket_path(socket_override.or(cfg.daemon.socket_path.as_deref()));
    let bound = ipc::bind_socket(&socket_path)?;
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

    for stream in bound.listener.incoming() {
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
    ipc::cleanup_socket(&socket_path);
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
    play_cue(cue, AudioCue::Stop);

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
            ProfileKind::Local => run_local_worker(
                &shared_worker,
                &cfg,
                &profile,
                cached_engine,
                &mic,
                &injector_worker,
            ),
            ProfileKind::OpenaiCompat => {
                run_remote_worker(&shared_worker, &cfg, &profile, &mic, &injector_worker)
            }
        };

        mic.stop_and_kill();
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

fn stream_mic(
    shared: &Arc<Mutex<SharedState>>,
    cfg: &Config,
    mic: &Arc<ActiveMic>,
    mut on_samples: impl FnMut(&[f32], f32) -> Result<()>,
) -> Result<()> {
    let (mut child, _backend) = audio::start_mic(&cfg.audio.backend, cfg.audio.sample_rate)?;
    let mut stdout = child
        .stdout
        .take()
        .context("failed to open mic stdout pipe")?;
    mic.set_child(child);

    {
        let mut guard = shared.lock().unwrap();
        guard.transition(DaemonState::Listening);
    }
    play_cue(cfg.daemon.audio_cues, AudioCue::Start);

    let start = Instant::now();
    let chunk_samples = (cfg.audio.sample_rate as usize * cfg.audio.chunk_ms as usize) / 1000;
    let chunk_bytes = chunk_samples.max(160) * 4;
    let mut buf = vec![0u8; chunk_bytes];
    let mut remainder: Vec<u8> = Vec::new();

    while !mic.is_stopped() {
        let n = stdout.read(&mut buf)?;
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
        on_samples(&samples, start.elapsed().as_secs_f32())?;
    }

    mic.stop_and_kill();
    Ok(())
}

fn open_detected_session<'m>(
    engine: &'m LocalEngine,
    shared: &Arc<Mutex<SharedState>>,
    cfg: &Config,
    profile: &ProfileConfig,
    onset_buf: &[f32],
) -> Result<LocalSession<'m>> {
    let (detected, _prob) =
        engine.detect_language_with_confidence(onset_buf, cfg.lid.min_confidence);
    {
        let mut guard = shared.lock().unwrap();
        guard.status.detected_lang = Some(detected.clone());
    }
    let mut session = engine.new_session(&detected, profile.beam, profile.low_cpu)?;
    session.set_context_phrases(&cfg.hotwords.phrases, cfg.hotwords.score);
    Ok(session)
}

fn inject_with_transforms(
    cfg: &Config,
    injector: &Arc<Box<dyn TextInjector>>,
    raw_delta: &str,
    last_injected_chunk_len: &mut usize,
) -> Result<()> {
    match transform::apply_transforms(raw_delta, &cfg.transforms) {
        TransformResult::UndoLast => {
            if *last_injected_chunk_len > 0 {
                injector.inject_backspaces(*last_injected_chunk_len)?;
                *last_injected_chunk_len = 0;
            }
        }
        TransformResult::Text(transformed) => {
            let chunk = if transformed == "\n" || transformed == "\n\n" {
                transformed
            } else {
                injector::format_commit_chunk(&transformed, cfg.injection.trailing_space)
            };
            if !chunk.is_empty() {
                injector.inject(&chunk)?;
                *last_injected_chunk_len = chunk.chars().count();
            }
        }
    }
    Ok(())
}

fn inject_rewrite_diff(
    injector: &Arc<Box<dyn TextInjector>>,
    prev: &str,
    next: &str,
) -> Result<usize> {
    let (bs, append) = injector::compute_rewrite_diff(prev, next);
    if bs > 0 {
        injector.inject_backspaces(bs)?;
    }
    if !append.is_empty() {
        injector.inject(&append)?;
    }
    Ok(append.chars().count())
}

fn apply_transcript_update(
    shared: &Arc<Mutex<SharedState>>,
    cfg: &Config,
    injector: &Arc<Box<dyn TextInjector>>,
    update: TranscriptUpdate,
    injected_text: &mut String,
    last_chunk_len: &mut usize,
    elapsed: f32,
) -> Result<()> {
    if !injector.is_clipboard_only() {
        if cfg.injection.mode == InjectionMode::LiveRewrite {
            let target = format_inline(&update.committed, &update.partial);
            *last_chunk_len = inject_rewrite_diff(injector, injected_text, &target)?;
            *injected_text = target;
        } else {
            let delta = injector::commit_delta(&update.committed, injected_text);
            if !delta.is_empty() {
                inject_with_transforms(cfg, injector, delta, last_chunk_len)?;
                injected_text.push_str(delta);
            }
        }
    }
    let mut guard = shared.lock().unwrap();
    guard.status.elapsed_secs = elapsed;
    guard.status.partial = format_inline(&update.committed, &update.partial);
    Ok(())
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

    let auto_lang = profile.lang == "auto" && engine.lid_loaded;
    let onset_samples = (cfg.audio.sample_rate as usize * cfg.lid.onset_ms as usize) / 1000;
    let mut onset_buf: Vec<f32> = Vec::new();
    let mut injected_text = String::new();
    let mut last_chunk_len = 0usize;
    let started_at = Instant::now();
    let mut session = if auto_lang {
        None
    } else {
        let mut s = engine.new_session(&profile.lang, profile.beam, profile.low_cpu)?;
        s.set_context_phrases(&cfg.hotwords.phrases, cfg.hotwords.score);
        Some(s)
    };

    stream_mic(shared, cfg, mic, |samples, elapsed| {
        if session.is_none() {
            onset_buf.extend_from_slice(samples);
            if onset_buf.len() >= onset_samples {
                let mut s = open_detected_session(&engine, shared, cfg, profile, &onset_buf)?;
                if let Some(update) = s.push(&onset_buf) {
                    apply_transcript_update(
                        shared,
                        cfg,
                        injector,
                        update,
                        &mut injected_text,
                        &mut last_chunk_len,
                        elapsed,
                    )?;
                }
                onset_buf.clear();
                session = Some(s);
            }
            return Ok(());
        }

        if let Some(s) = session.as_mut()
            && let Some(update) = s.push(samples)
        {
            apply_transcript_update(
                shared,
                cfg,
                injector,
                update,
                &mut injected_text,
                &mut last_chunk_len,
                elapsed,
            )?;
        }
        Ok(())
    })?;

    {
        let mut guard = shared.lock().unwrap();
        guard.transition(DaemonState::Finalizing);
    }

    let final_text = if let Some(mut s) = session {
        s.finish()
    } else if !onset_buf.is_empty() {
        let mut s = open_detected_session(&engine, shared, cfg, profile, &onset_buf)?;
        s.push(&onset_buf);
        s.finish()
    } else {
        String::new()
    };

    if injector.is_clipboard_only() {
        if !final_text.is_empty() {
            let _ = injector.inject(&final_text);
        }
    } else if cfg.injection.mode == InjectionMode::LiveRewrite {
        let _ = inject_rewrite_diff(injector, &injected_text, &final_text)?;
    } else {
        let delta = injector::commit_delta(&final_text, &injected_text);
        if !delta.is_empty() {
            inject_with_transforms(cfg, injector, delta, &mut last_chunk_len)?;
        } else if final_text != injected_text
            && let Some(logged) =
                injector::handle_replace_for_injection(&cfg.injection.replace_policy, &final_text)
        {
            eprintln!("[tinypar replace ignored for injection: {logged}]");
        }
    }

    let mut guard = shared.lock().unwrap();
    let effective_lang = guard
        .status
        .detected_lang
        .clone()
        .unwrap_or_else(|| profile.lang.clone());
    let profile_name = guard.profile_name.clone();
    guard.status.partial = final_text.clone();
    drop(guard);

    let _ = history::append_entry(
        &cfg.history,
        &profile_name,
        &effective_lang,
        started_at.elapsed().as_secs_f32(),
        &final_text,
    );
    Ok(())
}

fn upload_with_retry(profile: &ProfileConfig, pcm: &[f32], sample_rate: u32, retries: u32) -> Result<String> {
    let mut attempt = 0;
    loop {
        match remote::transcribe_pcm(profile, pcm, sample_rate) {
            Ok(text) => return Ok(text),
            Err(e) if attempt < retries => {
                attempt += 1;
                eprintln!("remote upload retry {attempt}/{retries}: {e}");
            }
            Err(e) => return Err(e),
        }
    }
}

fn handle_upload_result(
    seq: u64,
    res: Result<String>,
    ordered: &mut OrderedResults<String>,
    collected: &mut String,
    cfg: &Config,
    injector: &Arc<Box<dyn TextInjector>>,
    last_chunk_len: &mut usize,
) {
    let text = match res {
        Ok(t) => t,
        Err(e) => {
            eprintln!("remote utterance #{seq} failed (skipping to keep ordering): {e}");
            String::new()
        }
    };
    for ready in ordered.insert(seq, text) {
        let trimmed = ready.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !collected.is_empty() {
            collected.push(' ');
        }
        collected.push_str(trimmed);
        if !injector.is_clipboard_only()
            && let Err(e) = inject_with_transforms(cfg, injector, &ready, last_chunk_len)
        {
            eprintln!("injection warning for utterance #{seq}: {e}");
        }
    }
}

fn run_remote_worker(
    shared: &Arc<Mutex<SharedState>>,
    cfg: &Config,
    profile: &ProfileConfig,
    mic: &Arc<ActiveMic>,
    injector: &Arc<Box<dyn TextInjector>>,
) -> Result<()> {
    let vad_path = cfg.remote_streaming.resolved_vad_path();
    let vad_model = if cfg.remote_streaming.vad_chunking && vad_path.exists() {
        std::fs::read(&vad_path)
            .ok()
            .and_then(|bytes| tinyasr::Vad::from_onnx(&bytes).ok())
    } else {
        None
    };

    if let Some(vad) = vad_model {
        run_remote_vad_worker(shared, cfg, profile, mic, injector, vad)
    } else {
        run_remote_batch_worker(shared, cfg, profile, mic, injector)
    }
}

fn run_remote_vad_worker(
    shared: &Arc<Mutex<SharedState>>,
    cfg: &Config,
    profile: &ProfileConfig,
    mic: &Arc<ActiveMic>,
    injector: &Arc<Box<dyn TextInjector>>,
    vad: tinyasr::Vad,
) -> Result<()> {
    let mut vad_state = tinyasr::VadState::new();
    let mut chunker = UtteranceChunker::new(
        cfg.audio.sample_rate,
        cfg.remote_streaming.preroll_ms,
        cfg.remote_streaming.silence_ms,
        cfg.remote_streaming.max_utterance_secs,
    );
    let mut vad_buf: Vec<f32> = Vec::new();
    let (tx, rx) = std::sync::mpsc::channel::<(u64, Result<String>)>();
    let mut in_flight = 0usize;
    let mut ordered = OrderedResults::new();
    let mut collected = String::new();
    let mut last_chunk_len = 0usize;
    let started_at = Instant::now();
    let retries = cfg.remote_streaming.max_retries;

    let spawn_upload = |seq: u64, pcm: Vec<f32>, in_flight: &mut usize| {
        *in_flight += 1;
        let tx_c = tx.clone();
        let p_c = profile.clone();
        let sr = cfg.audio.sample_rate;
        thread::spawn(move || {
            let res = upload_with_retry(&p_c, &pcm, sr, retries);
            let _ = tx_c.send((seq, res));
        });
    };

    stream_mic(shared, cfg, mic, |samples, elapsed| {
        vad_buf.extend_from_slice(samples);
        while vad_buf.len() >= 512 {
            let frame: Vec<f32> = vad_buf.drain(..512).collect();
            let is_speech = vad.chunk(&mut vad_state, &frame) >= 0.5;
            if let Some((seq, pcm)) = chunker.push(&frame, is_speech) {
                spawn_upload(seq, pcm, &mut in_flight);
            }
        }
        while let Ok((seq, res)) = rx.try_recv() {
            in_flight = in_flight.saturating_sub(1);
            handle_upload_result(
                seq,
                res,
                &mut ordered,
                &mut collected,
                cfg,
                injector,
                &mut last_chunk_len,
            );
        }
        let mut guard = shared.lock().unwrap();
        guard.status.elapsed_secs = elapsed;
        guard.status.queue_depth = in_flight;
        guard.status.partial = collected.clone();
        Ok(())
    })?;

    if let Some((seq, pcm)) = chunker.flush() {
        spawn_upload(seq, pcm, &mut in_flight);
    }
    {
        let mut guard = shared.lock().unwrap();
        guard.status.queue_depth = in_flight;
        guard.transition(DaemonState::Uploading);
    }
    drop(tx);
    while in_flight > 0 {
        if let Ok((seq, res)) = rx.recv() {
            in_flight = in_flight.saturating_sub(1);
            handle_upload_result(
                seq,
                res,
                &mut ordered,
                &mut collected,
                cfg,
                injector,
                &mut last_chunk_len,
            );
            let mut guard = shared.lock().unwrap();
            guard.status.queue_depth = in_flight;
        } else {
            break;
        }
    }
    if injector.is_clipboard_only() && !collected.is_empty() {
        let _ = injector.inject(&collected);
    }
    let mut guard = shared.lock().unwrap();
    guard.status.queue_depth = 0;
    guard.status.partial = collected.clone();
    let pname = guard.profile_name.clone();
    drop(guard);
    if let Err(e) = history::append_entry(
        &cfg.history,
        &pname,
        &profile.lang,
        started_at.elapsed().as_secs_f32(),
        &collected,
    ) {
        eprintln!("warning: failed to write history: {e}");
    }
    Ok(())
}

fn run_remote_batch_worker(
    shared: &Arc<Mutex<SharedState>>,
    cfg: &Config,
    profile: &ProfileConfig,
    mic: &Arc<ActiveMic>,
    injector: &Arc<Box<dyn TextInjector>>,
) -> Result<()> {
    let mut all_samples: Vec<f32> = Vec::new();
    let started_at = Instant::now();
    stream_mic(shared, cfg, mic, |samples, elapsed| {
        all_samples.extend_from_slice(samples);
        let mut guard = shared.lock().unwrap();
        guard.status.elapsed_secs = elapsed;
        Ok(())
    })?;

    if all_samples.is_empty() {
        return Ok(());
    }

    {
        let mut guard = shared.lock().unwrap();
        guard.transition(DaemonState::Uploading);
    }
    let text = upload_with_retry(
        profile,
        &all_samples,
        cfg.audio.sample_rate,
        cfg.remote_streaming.max_retries,
    )?;
    let mut last_chunk_len = 0usize;
    if !text.is_empty() {
        inject_with_transforms(cfg, injector, &text, &mut last_chunk_len)?;
    }

    let mut guard = shared.lock().unwrap();
    let pname = guard.profile_name.clone();
    guard.status.partial = text.clone();
    drop(guard);
    if let Err(e) = history::append_entry(
        &cfg.history,
        &pname,
        &profile.lang,
        started_at.elapsed().as_secs_f32(),
        &text,
    ) {
        eprintln!("warning: failed to write history: {e}");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::injector::TextInjector;
    use std::time::{SystemTime, UNIX_EPOCH};

    struct NoopInjector;
    impl TextInjector for NoopInjector {
        fn name(&self) -> &'static str {
            "noop"
        }
        fn inject(&self, _text: &str) -> Result<()> {
            Ok(())
        }
    }

    #[test]
    fn daemon_ipc_roundtrip_status_switch_lang_stop_shutdown() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let sock = std::path::PathBuf::from(format!("/tmp/tinyasr-daemon-test-{nanos}/daemon.sock"));
        let bound = ipc::bind_socket(&sock).unwrap();

        let shared = Arc::new(Mutex::new(SharedState {
            config: Config::default(),
            profile_name: "local".into(),
            lang_override: None,
            status: StatusSnapshot::new("local", "en", "noop"),
            local_engine: None,
            active_mic: None,
            shutdown: false,
        }));
        let injector: Arc<Box<dyn TextInjector>> = Arc::new(Box::new(NoopInjector));

        let shared_srv = Arc::clone(&shared);
        let inj_srv = Arc::clone(&injector);
        let handle = thread::spawn(move || {
            for stream in bound.listener.incoming() {
                if let Ok(s) = stream {
                    handle_connection(s, &shared_srv, &inj_srv);
                    if shared_srv.lock().is_ok_and(|g| g.shutdown) {
                        break;
                    }
                }
            }
        });

        let st = ipc::send_command(&sock, IpcCommand::Status).unwrap();
        assert!(st.ok);
        assert_eq!(st.status.unwrap().state, DaemonState::Idle);

        let sw = ipc::send_command(
            &sock,
            IpcCommand::SwitchProfile {
                name: "groq".into(),
            },
        )
        .unwrap();
        assert!(sw.ok);
        assert_eq!(sw.status.unwrap().profile, "groq");

        let sl = ipc::send_command(&sock, IpcCommand::SetLang { lang: "uk".into() }).unwrap();
        assert!(sl.ok);
        assert_eq!(sl.status.unwrap().lang, "uk");

        // Idempotent stop while idle.
        let stop = ipc::send_command(&sock, IpcCommand::Stop).unwrap();
        assert!(stop.ok);
        assert_eq!(stop.message.as_deref(), Some("already idle"));

        let sd = ipc::send_command(&sock, IpcCommand::Shutdown).unwrap();
        assert!(sd.ok);

        handle.join().unwrap();
        let _ = std::fs::remove_dir_all(sock.parent().unwrap());
    }
}

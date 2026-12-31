mod audio;
mod backend;
mod config;
mod daemon;
mod history;
#[cfg(feature = "hud")]
mod hud;
mod injector;
mod ipc;
mod server;
mod setup;
mod text;
mod transform;
#[cfg(feature = "tray")]
mod tray;
mod vad_stream;

use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::process::Child;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;

use anyhow::{Context, Result, bail};
use clap::{Parser, Subcommand};

use crate::backend::Overrides;
use crate::backend::local::{LocalEngine, LocalModelPaths};
use crate::backend::remote;
use crate::config::{Config, DEFAULT_MODEL_PACK, ProfileConfig, ProfileKind};
use crate::text::format_inline;

#[derive(Parser)]
#[command(
    name = "tinyasr-dictate",
    version,
    about = "Fast, configurable Rust dictation binary for local TinyASR, LAN, and cloud STT models"
)]
struct Cli {
    /// Path to config.toml (defaults to ~/.config/tinyasr-dictate/config.toml)
    #[arg(long, global = true, env = "TINYASR_CONFIG")]
    config: Option<PathBuf>,

    /// Profile name from config.toml (e.g. local, lan, openai, groq)
    #[arg(short, long, global = true, env = "TINYASR_PROFILE")]
    profile: Option<String>,

    /// Default runtime overrides (also usable without a subcommand)
    #[command(flatten)]
    flags: Overrides,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand)]
enum Commands {
    /// Live microphone dictation (default when no subcommand is given)
    Run {
        #[command(flatten)]
        flags: Overrides,

        /// Do not copy the final transcript to the clipboard
        #[arg(long)]
        no_copy: bool,
    },

    /// Transcribe an audio file and print the transcript to stdout
    Transcribe {
        /// Path to the audio file (WAV decoded natively; others via ffmpeg)
        file: PathBuf,

        #[command(flatten)]
        flags: Overrides,

        /// Emit JSON output ({"text": ..., "profile": ...})
        #[arg(long)]
        json: bool,

        /// Copy the transcript to the clipboard
        #[arg(long)]
        copy: bool,
    },

    /// Download TinyASR model files and initialize config.toml
    Setup {
        /// TinyASR language pack name on Hugging Face
        #[arg(long, default_value = DEFAULT_MODEL_PACK)]
        pack: String,

        /// Destination directory for model files
        #[arg(long)]
        dir: Option<PathBuf>,

        /// Overwrite existing models and config.toml
        #[arg(long)]
        force: bool,

        /// Preview actions without downloading or writing files
        #[arg(long)]
        dry_run: bool,
    },

    /// Serve local TinyASR as an OpenAI-compatible HTTP endpoint for LAN clients
    Serve {
        /// Address:port to bind (e.g. 127.0.0.1:8765 or 0.0.0.0:8765)
        #[arg(long)]
        bind: Option<String>,

        /// Optional bearer token required on /v1/* endpoints
        #[arg(long)]
        api_key: Option<String>,

        #[command(flatten)]
        flags: Overrides,
    },

    /// Inspect or modify configuration profiles
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },

    /// Run the background dictation daemon (keeps models warm, listens on Unix socket)
    Daemon {
        /// Override Unix socket path
        #[arg(long)]
        socket: Option<PathBuf>,
    },

    /// Toggle dictation on/off via the running daemon
    Toggle {
        #[arg(long)]
        socket: Option<PathBuf>,
    },

    /// Start dictation via the running daemon (idempotent)
    Start {
        #[arg(long)]
        socket: Option<PathBuf>,
    },

    /// Stop dictation via the running daemon (idempotent)
    Stop {
        #[arg(long)]
        socket: Option<PathBuf>,
    },

    /// Query running daemon status
    Status {
        #[arg(long)]
        socket: Option<PathBuf>,

        /// Emit JSON status snapshot (for Waybar/GNOME/scripts)
        #[arg(long)]
        json: bool,
    },

    /// Switch the running daemon's active profile (runtime-only)
    SwitchProfile {
        name: String,
        #[arg(long)]
        socket: Option<PathBuf>,
    },

    /// Set the running daemon's language for the next session (runtime-only)
    SetLang {
        lang: String,
        #[arg(long)]
        socket: Option<PathBuf>,
    },

    /// Manage opt-in local transcript history
    History {
        #[command(subcommand)]
        action: HistoryAction,
    },

    /// Stream Waybar/tray JSON status events (build with --features tray)
    #[cfg(feature = "tray")]
    Tray {
        #[arg(long)]
        socket: Option<PathBuf>,
        #[arg(long, default_value_t = 250)]
        interval_ms: u64,
    },

    /// Display a live status/partial-transcript pill HUD (build with --features hud)
    #[cfg(feature = "hud")]
    Hud {
        #[arg(long)]
        socket: Option<PathBuf>,
        #[arg(long, default_value_t = 200)]
        interval_ms: u64,
    },

    /// Inspect locally installed TinyASR models
    Models,

    /// Check system readiness (models, audio capture, clipboard, ffmpeg)
    Doctor,
}

#[derive(Subcommand)]
enum HistoryAction {
    /// List recorded history entries
    List {
        #[arg(long, default_value_t = 20)]
        limit: usize,
    },
    /// Copy a history entry by id to the clipboard
    Copy { id: u64 },
    /// Delete all recorded history entries
    Clear,
}

#[derive(Subcommand)]
enum ConfigAction {
    /// Print the resolved config.toml path
    Path,
    /// Write the default config.toml (use --force to overwrite)
    Init {
        #[arg(long)]
        force: bool,
    },
    /// Show the active configuration as TOML
    Show,
    /// Set the default active profile
    Use {
        /// Profile name
        name: String,
    },
    /// Add or update an OpenAI-compatible networked/internet profile
    AddRemote {
        /// Profile name (e.g. office-lan, openai, groq)
        name: String,
        /// Base URL (e.g. http://192.168.1.10:8765/v1)
        #[arg(long)]
        base_url: String,
        /// Model name sent in the multipart request
        #[arg(long, default_value = "whisper-1")]
        model: String,
        /// Optional environment variable holding the API key
        #[arg(long)]
        api_key_env: Option<String>,
        /// Language code (or 'auto')
        #[arg(long, default_value = "en")]
        lang: String,
    },
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    let (mut cfg, cfg_path) = Config::load(cli.config.as_deref())?;

    match cli.command {
        None => {
            let (name, base) = cfg.resolve_profile(cli.profile.as_deref())?;
            let profile = cli.flags.apply_to(base);
            run_dictation(&cfg, name, &profile, cfg.clipboard.auto_copy)
        }
        Some(Commands::Run { flags, no_copy }) => {
            let (name, base) = cfg.resolve_profile(cli.profile.as_deref())?;
            let profile = flags.apply_to(&cli.flags.apply_to(base));
            let auto_copy = !no_copy && cfg.clipboard.auto_copy;
            run_dictation(&cfg, name, &profile, auto_copy)
        }
        Some(Commands::Transcribe {
            file,
            flags,
            json,
            copy,
        }) => {
            let (name, base) = cfg.resolve_profile(cli.profile.as_deref())?;
            let profile = flags.apply_to(&cli.flags.apply_to(base));
            let text = backend::transcribe_file(&profile, &file)?;
            if json {
                println!(
                    "{}",
                    serde_json::json!({
                        "text": text,
                        "profile": name,
                        "lang": profile.lang,
                    })
                );
            } else {
                println!("{text}");
            }
            if copy {
                maybe_copy(&text, &cfg.clipboard.backend);
            }
            Ok(())
        }
        Some(Commands::Setup {
            pack,
            dir,
            force,
            dry_run,
        }) => {
            let target_dir = dir.unwrap_or_else(Config::default_models_dir);
            setup::run_setup(&pack, &target_dir, &cfg_path, force, dry_run)
        }
        Some(Commands::Serve {
            bind,
            api_key,
            flags,
        }) => {
            let (name, base) = cfg.resolve_profile(cli.profile.as_deref())?;
            if base.kind != ProfileKind::Local {
                bail!(
                    "profile '{name}' is not a local profile; `serve` requires a local TinyASR profile"
                );
            }
            let profile = flags.apply_to(&cli.flags.apply_to(base));
            let bind_addr = bind.unwrap_or_else(|| cfg.server.bind.clone());
            let key = api_key.or_else(|| cfg.resolve_server_api_key());
            server::run_server(&bind_addr, &profile, key)
        }
        Some(Commands::Config { action }) => match action {
            ConfigAction::Path => {
                println!("{}", cfg_path.display());
                Ok(())
            }
            ConfigAction::Init { force } => {
                if cfg_path.exists() && !force {
                    bail!(
                        "config already exists at {} (use --force to overwrite)",
                        cfg_path.display()
                    );
                }
                Config::default().save(&cfg_path)?;
                println!("Wrote default config to {}", cfg_path.display());
                Ok(())
            }
            ConfigAction::Show => {
                println!("{}", toml::to_string_pretty(&cfg)?);
                Ok(())
            }
            ConfigAction::Use { name } => {
                if !cfg.profiles.contains_key(&name) {
                    let known: Vec<&str> = cfg.profiles.keys().map(String::as_str).collect();
                    bail!("unknown profile '{name}'. Available: {}", known.join(", "));
                }
                cfg.active_profile = name.clone();
                cfg.save(&cfg_path)?;
                println!("Active profile set to '{name}' in {}", cfg_path.display());
                Ok(())
            }
            ConfigAction::AddRemote {
                name,
                base_url,
                model,
                api_key_env,
                lang,
            } => {
                cfg.profiles.insert(
                    name.clone(),
                    ProfileConfig::remote(&base_url, &model, &lang, api_key_env.as_deref()),
                );
                cfg.save(&cfg_path)?;
                println!("Saved remote profile '{name}' to {}", cfg_path.display());
                Ok(())
            }
        },
        Some(Commands::Daemon { socket }) => {
            let (name, _) = cfg.resolve_profile(cli.profile.as_deref())?;
            let profile_name = name.to_string();
            daemon::run_daemon(cfg, profile_name, socket.as_deref())
        }
        Some(Commands::Toggle { socket }) => {
            run_ipc_cmd(&cfg, socket.as_deref(), ipc::IpcCommand::Toggle, false)
        }
        Some(Commands::Start { socket }) => {
            run_ipc_cmd(&cfg, socket.as_deref(), ipc::IpcCommand::Start, false)
        }
        Some(Commands::Stop { socket }) => {
            run_ipc_cmd(&cfg, socket.as_deref(), ipc::IpcCommand::Stop, false)
        }
        Some(Commands::Status { socket, json }) => {
            run_ipc_cmd(&cfg, socket.as_deref(), ipc::IpcCommand::Status, json)
        }
        Some(Commands::SwitchProfile { name, socket }) => run_ipc_cmd(
            &cfg,
            socket.as_deref(),
            ipc::IpcCommand::SwitchProfile { name },
            false,
        ),
        Some(Commands::SetLang { lang, socket }) => run_ipc_cmd(
            &cfg,
            socket.as_deref(),
            ipc::IpcCommand::SetLang { lang },
            false,
        ),
        Some(Commands::History { action }) => {
            let path = history::default_history_path(cfg.history.path.as_deref());
            match action {
                HistoryAction::List { limit } => {
                    let entries = history::read_entries(&path)?;
                    if entries.is_empty() {
                        println!(
                            "No history entries at {} (history.enabled={})",
                            path.display(),
                            cfg.history.enabled
                        );
                    } else {
                        let start = entries.len().saturating_sub(limit);
                        for e in &entries[start..] {
                            println!(
                                "#{:<4} [{}/{} {:.1}s] {}",
                                e.id, e.profile, e.lang, e.duration_secs, e.text
                            );
                        }
                    }
                    Ok(())
                }
                HistoryAction::Copy { id } => {
                    let entries = history::read_entries(&path)?;
                    let entry = entries
                        .into_iter()
                        .find(|e| e.id == id)
                        .with_context(|| format!("history entry #{id} not found"))?;
                    let msg = audio::copy_to_clipboard(&entry.text, &cfg.clipboard.backend)?;
                    println!("{msg}");
                    Ok(())
                }
                HistoryAction::Clear => {
                    history::clear_history(&path)?;
                    println!("Cleared history at {}", path.display());
                    Ok(())
                }
            }
        }
        #[cfg(feature = "tray")]
        Some(Commands::Tray { socket, interval_ms }) => {
            let sock = ipc::default_socket_path(socket.as_deref().or(cfg.daemon.socket_path.as_deref()));
            tray::run_tray_watcher(&sock, interval_ms)
        }
        #[cfg(feature = "hud")]
        Some(Commands::Hud { socket, interval_ms }) => {
            let sock = ipc::default_socket_path(socket.as_deref().or(cfg.daemon.socket_path.as_deref()));
            hud::run_hud(&sock, interval_ms)
        }
        Some(Commands::Models) => run_models(&cfg, cli.profile.as_deref()),
        Some(Commands::Doctor) => run_doctor(&cfg, &cfg_path),
    }
}

fn run_ipc_cmd(
    cfg: &Config,
    socket_override: Option<&std::path::Path>,
    cmd: ipc::IpcCommand,
    json: bool,
) -> Result<()> {
    let sock = ipc::default_socket_path(socket_override.or(cfg.daemon.socket_path.as_deref()));
    let resp = ipc::send_command(&sock, cmd)?;
    print_ipc_response(&resp, json)
}

fn print_ipc_response(resp: &ipc::IpcResponse, json: bool) -> Result<()> {
    if json {
        if let Some(status) = &resp.status {
            println!("{}", serde_json::to_string(status)?);
        } else {
            println!("{}", serde_json::to_string(resp)?);
        }
    } else if !resp.ok {
        let msg = resp.error.as_deref().unwrap_or("daemon returned error");
        bail!("{msg}");
    } else if let Some(msg) = &resp.message {
        println!("{msg}");
    } else if let Some(status) = &resp.status {
        let icon = if status.state.is_active() { "🎙️" } else { "🔇" };
        println!(
            "{icon} {} (profile={}, lang={}, injector={}, elapsed={:.1}s)",
            status.state.as_str(),
            status.profile,
            status.lang,
            status.injector,
            status.elapsed_secs
        );
    }
    Ok(())
}

fn maybe_copy(text: &str, backend: &str) {
    if text.is_empty() {
        return;
    }
    match audio::copy_to_clipboard(text, backend) {
        Ok(msg) => eprintln!("[{msg}]"),
        Err(e) => eprintln!("[clipboard warning: {e}]"),
    }
}

fn kill_mic_child(slot: &Arc<Mutex<Option<Child>>>) {
    if let Ok(mut guard) = slot.lock()
        && let Some(mut child) = guard.take()
    {
        let _ = child.kill();
        let _ = child.wait();
    }
}

fn stream_mic(
    cfg: &Config,
    stop: &Arc<AtomicBool>,
    mic_child: &Arc<Mutex<Option<Child>>>,
    on_start: impl FnOnce(&str),
    mut on_samples: impl FnMut(&[f32]),
) -> Result<()> {
    let (mut child, backend) = audio::start_mic(&cfg.audio.backend, cfg.audio.sample_rate)?;
    let mut stdout = child
        .stdout
        .take()
        .context("failed to open mic stdout pipe")?;

    if let Ok(mut guard) = mic_child.lock() {
        *guard = Some(child);
    }

    on_start(backend.as_str());

    let chunk_samples = (cfg.audio.sample_rate as usize * cfg.audio.chunk_ms as usize) / 1000;
    let chunk_bytes = chunk_samples.max(160) * 4;
    let mut buf = vec![0u8; chunk_bytes];
    let mut remainder: Vec<u8> = Vec::new();

    while !stop.load(Ordering::SeqCst) {
        let n = stdout.read(&mut buf)?;
        if n == 0 {
            break;
        }
        remainder.extend_from_slice(&buf[..n]);
        let aligned = (remainder.len() / 4) * 4;
        if aligned == 0 {
            continue;
        }
        let samples = audio::bytes_to_f32le(&remainder[..aligned]);
        remainder.drain(..aligned);
        on_samples(&samples);
    }

    kill_mic_child(mic_child);
    Ok(())
}

fn run_dictation(
    cfg: &Config,
    profile_name: &str,
    profile: &ProfileConfig,
    auto_copy: bool,
) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    let mic_child: Arc<Mutex<Option<Child>>> = Arc::new(Mutex::new(None));
    let stop_input = Arc::clone(&stop);
    let child_input = Arc::clone(&mic_child);
    thread::spawn(move || {
        let stdin = io::stdin();
        let mut line = String::new();
        let _ = stdin.lock().read_line(&mut line);
        stop_input.store(true, Ordering::SeqCst);
        kill_mic_child(&child_input);
    });

    let final_text = match profile.kind {
        ProfileKind::Local => run_local_dictation(cfg, profile_name, profile, &stop, &mic_child)?,
        ProfileKind::OpenaiCompat => {
            run_remote_dictation(cfg, profile_name, profile, &stop, &mic_child)?
        }
    };

    eprintln!("\n🔇 Stopped\n---");
    println!("{final_text}");
    if auto_copy {
        maybe_copy(&final_text, &cfg.clipboard.backend);
    }
    Ok(())
}

fn run_local_dictation(
    cfg: &Config,
    profile_name: &str,
    profile: &ProfileConfig,
    stop: &Arc<AtomicBool>,
    mic_child: &Arc<Mutex<Option<Child>>>,
) -> Result<String> {
    let engine = LocalEngine::load(profile)?;
    let mut session = engine.new_session(&profile.lang, profile.beam, profile.low_cpu)?;
    let mut last_line = String::new();

    stream_mic(
        cfg,
        stop,
        mic_child,
        |backend_name| {
            eprintln!(
                "🎙️ Listening [profile={profile_name}, local, mic={backend_name}, lang={}, beam={}, load={} ms].",
                profile.lang, profile.beam, engine.load_ms
            );
            eprintln!("Speak into your microphone. Press Enter to stop.");
            eprint!("\r🎙️ ");
            let _ = io::stderr().flush();
        },
        |samples| {
            if let Some(update) = session.push(samples) {
                let line = format_inline(&update.committed, &update.partial);
                if line != last_line {
                    let pad = last_line.len().saturating_sub(line.len());
                    eprint!("\r🎙️ {line}{}", " ".repeat(pad));
                    let _ = io::stderr().flush();
                    last_line = line;
                }
            }
        },
    )?;

    Ok(session.finish())
}

fn run_remote_dictation(
    cfg: &Config,
    profile_name: &str,
    profile: &ProfileConfig,
    stop: &Arc<AtomicBool>,
    mic_child: &Arc<Mutex<Option<Child>>>,
) -> Result<String> {
    let url = profile.transcription_url()?;
    let mut all_samples: Vec<f32> = Vec::new();
    let sample_rate = cfg.audio.sample_rate as f32;

    stream_mic(
        cfg,
        stop,
        mic_child,
        |backend_name| {
            eprintln!(
                "🎙️ Listening [profile={profile_name}, remote={url}, mic={backend_name}, lang={}].",
                profile.lang
            );
            eprintln!("Speak into your microphone. Press Enter to stop and transcribe.");
        },
        |samples| {
            let level = audio::pcm_rms(samples);
            let bars = ((level * 40.0).round() as usize).min(20);
            let secs = all_samples.len() as f32 / sample_rate;
            eprint!(
                "\r🎙️ Recording {:05.1}s |{}{}|",
                secs,
                "█".repeat(bars),
                " ".repeat(20 - bars)
            );
            let _ = io::stderr().flush();
            all_samples.extend_from_slice(samples);
        },
    )?;

    if all_samples.is_empty() {
        return Ok(String::new());
    }
    eprint!(
        "\r🔇 Uploading {:.1}s of audio…          ",
        all_samples.len() as f32 / sample_rate
    );
    let _ = io::stderr().flush();
    remote::transcribe_pcm(profile, &all_samples, cfg.audio.sample_rate)
}

fn run_models(cfg: &Config, requested_profile: Option<&str>) -> Result<()> {
    let (_, profile) = cfg.resolve_profile(requested_profile)?;
    let dir = profile.model_dir_or_default();
    println!("Models directory: {}", dir.display());
    if !dir.is_dir() {
        println!("  (directory does not exist — run `tinyasr-dictate setup`)");
        return Ok(());
    }
    let mut entries: Vec<_> = std::fs::read_dir(&dir)?
        .filter_map(Result::ok)
        .map(|e| e.path())
        .collect();
    entries.sort();
    for path in entries {
        if let Ok(meta) = path.metadata()
            && meta.is_file()
        {
            println!(
                "  {:<28} {:>6.1} MiB",
                path.file_name().unwrap_or_default().to_string_lossy(),
                meta.len() as f64 / (1024.0 * 1024.0)
            );
        }
    }
    if let Ok(paths) = LocalModelPaths::resolve(profile) {
        println!("Active ASR model: {}", paths.asr.display());
        println!("Active VAD model: {}", paths.vad.display());
        println!(
            "Paragraph model:  {}",
            paths
                .para
                .as_ref()
                .map_or_else(|| "missing".to_string(), |p| p.display().to_string())
        );
        println!(
            "Language ID:      {}",
            paths
                .lid
                .as_ref()
                .map_or_else(|| "missing".to_string(), |p| p.display().to_string())
        );
    }
    Ok(())
}

fn run_doctor(cfg: &Config, cfg_path: &std::path::Path) -> Result<()> {
    println!("tinyasr-dictate doctor");
    println!(
        "  config: {} ({})",
        cfg_path.display(),
        if cfg_path.exists() {
            "found"
        } else {
            "using defaults"
        }
    );
    println!("  active profile: {}", cfg.active_profile);

    for (label, bin) in [
        ("mic: pw-record", "pw-record"),
        ("mic: arecord", "arecord"),
        ("clipboard: wl-copy", "wl-copy"),
        ("clipboard: xclip", "xclip"),
        ("clipboard: xsel", "xsel"),
        ("decoder: ffmpeg", "ffmpeg"),
    ] {
        println!(
            "  {:<20} {}",
            label,
            if audio::which(bin) { "ok" } else { "missing" }
        );
    }

    let probe = injector::EnvironmentProbe::detect();
    let selected = probe.select_backend(&cfg.injection);
    let injector_status = if selected == injector::InjectorKind::ClipboardOnly {
        if probe.has_clipboard {
            "clipboard only (no auto-typing)".to_string()
        } else {
            "unavailable (no injector or clipboard tool)".to_string()
        }
    } else {
        selected.as_str().to_string()
    };
    println!("  {:<20} {}", "injector: selected", injector_status);
    println!(
        "  {:<20} ydotool={} (uinput={}, ydotoold={}), wtype={}, xdotool={}",
        "injector: tools",
        if probe.has_ydotool { "ok" } else { "no" },
        if probe.uinput_writable { "rw" } else { "ro/missing" },
        if probe.ydotoold_reachable { "ok" } else { "no" },
        if probe.wtype_usable() { "ok" } else if probe.has_wtype { "unusable" } else { "no" },
        if probe.xdotool_usable() { "ok" } else if probe.has_xdotool { "unusable" } else { "no" },
    );

    let vad_path = cfg
        .remote_streaming
        .vad_path
        .clone()
        .unwrap_or_else(|| Config::default_models_dir().join("silero_vad.onnx"));
    println!(
        "  {:<20} {}",
        "remote VAD",
        if vad_path.exists() {
            format!("ok ({})", vad_path.display())
        } else {
            "missing (run `tinyasr-dictate setup` for VAD-chunked remote streaming)".to_string()
        }
    );
    if cfg.hotkey.mode == config::HotkeyMode::Evdev {
        let dev_input = std::path::Path::new("/dev/input").is_dir();
        println!(
            "  {:<20} {}",
            "hotkey: evdev",
            if dev_input {
                "opt-in (/dev/input present; ensure user is in `input` group)"
            } else {
                "unavailable (/dev/input not found)"
            }
        );
    }

    let sock = ipc::default_socket_path(cfg.daemon.socket_path.as_deref());
    let sock_dir_mode = sock
        .parent()
        .and_then(|p| std::fs::metadata(p).ok())
        .map(|m| {
            use std::os::unix::fs::PermissionsExt;
            format!("{:o}", m.permissions().mode() & 0o777)
        })
        .unwrap_or_else(|| "not created".to_string());
    println!(
        "  {:<20} {} (dir mode={sock_dir_mode})",
        "daemon socket",
        sock.display()
    );

    println!("\nProfiles:");
    for (name, p) in &cfg.profiles {
        let marker = if name == &cfg.active_profile { "*" } else { " " };
        match p.kind {
            ProfileKind::Local => match LocalModelPaths::resolve(p) {
                Ok(paths) => println!(
                    "  {marker} {name:<10} local   ok ({}, para={}, lid={})",
                    paths.asr.display(),
                    if paths.para.is_some() { "ok" } else { "missing" },
                    if paths.lid.is_some() { "ok" } else { "missing" },
                ),
                Err(e) => println!("  {marker} {name:<10} local   missing ({e})"),
            },
            ProfileKind::OpenaiCompat => {
                let url = p.base_url.as_deref().unwrap_or("<unset>");
                let warn = if p.is_non_loopback_http() {
                    " [warning: unencrypted http://]"
                } else {
                    ""
                };
                println!(
                    "  {marker} {name:<10} remote  {url} ({}){warn}",
                    p.auth_summary()
                );
            }
        }
    }
    Ok(())
}

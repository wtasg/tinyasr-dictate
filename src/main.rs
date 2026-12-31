mod audio;
mod backend;
mod config;
mod server;
mod setup;
mod text;

use std::io::{self, BufRead, Read, Write};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use anyhow::{Context, Result, bail};
use clap::{Args, Parser, Subcommand};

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

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Args, Default, Clone)]
struct RuntimeFlags {
    /// Language code (e.g. en, ru, uk, or auto for remote models)
    #[arg(long)]
    lang: Option<String>,

    /// Explicit path to a local .tzf model file
    #[arg(long)]
    model: Option<PathBuf>,

    /// Remote model name (e.g. whisper-1, whisper-large-v3-turbo)
    #[arg(long)]
    remote_model: Option<String>,

    /// Override base URL for networked/internet OpenAI-compatible profiles
    #[arg(long)]
    base_url: Option<String>,

    /// CPU threads for local TinyASR inference
    #[arg(long)]
    threads: Option<usize>,

    /// Beam width for local full-context pass (1 = fastest greedy)
    #[arg(long)]
    beam: Option<usize>,

    /// Save CPU during live local sessions
    #[arg(long)]
    low_cpu: bool,
}

impl RuntimeFlags {
    fn to_overrides(&self) -> Overrides {
        Overrides {
            lang: self.lang.clone(),
            model_path: self.model.clone(),
            threads: self.threads,
            beam: self.beam,
            base_url: self.base_url.clone(),
            model: self.remote_model.clone(),
            low_cpu: self.low_cpu,
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// Live microphone dictation (default when no subcommand is given)
    Run {
        #[command(flatten)]
        flags: RuntimeFlags,

        /// Do not copy the final transcript to the clipboard
        #[arg(long)]
        no_copy: bool,
    },

    /// Transcribe an audio file and print the transcript to stdout
    Transcribe {
        /// Path to the audio file (WAV decoded natively; others via ffmpeg)
        file: PathBuf,

        #[command(flatten)]
        flags: RuntimeFlags,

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
        flags: RuntimeFlags,
    },

    /// Inspect or modify configuration profiles
    Config {
        #[command(subcommand)]
        action: ConfigAction,
    },

    /// Inspect locally installed TinyASR models
    Models,

    /// Check system readiness (models, audio capture, clipboard, ffmpeg)
    Doctor,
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
            let profile = base.clone();
            run_dictation(&cfg, name, &profile, cfg.clipboard.auto_copy)
        }
        Some(Commands::Run { flags, no_copy }) => {
            let (name, base) = cfg.resolve_profile(cli.profile.as_deref())?;
            let profile = flags.to_overrides().apply_to(base);
            let auto_copy = if no_copy {
                false
            } else {
                cfg.clipboard.auto_copy
            };
            run_dictation(&cfg, name, &profile, auto_copy)
        }
        Some(Commands::Transcribe {
            file,
            flags,
            json,
            copy,
        }) => {
            let (name, base) = cfg.resolve_profile(cli.profile.as_deref())?;
            let profile = flags.to_overrides().apply_to(base);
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
            if copy && !text.is_empty() {
                match audio::copy_to_clipboard(&text, &cfg.clipboard.backend) {
                    Ok(msg) => eprintln!("[{msg}]"),
                    Err(e) => eprintln!("[clipboard warning: {e}]"),
                }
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
                bail!("profile '{name}' is not a local profile; `serve` requires a local TinyASR profile");
            }
            let profile = flags.to_overrides().apply_to(base);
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
                    ProfileConfig {
                        kind: ProfileKind::OpenaiCompat,
                        lang,
                        model_dir: None,
                        model_path: None,
                        vad_path: None,
                        para_path: None,
                        lid_path: None,
                        pack: None,
                        threads: 4,
                        beam: 4,
                        low_cpu: false,
                        base_url: Some(base_url),
                        model: Some(model),
                        api_key: None,
                        api_key_env,
                        timeout_secs: 60,
                        prompt: None,
                        response_format: Some("json".to_string()),
                    },
                );
                cfg.save(&cfg_path)?;
                println!("Saved remote profile '{name}' to {}", cfg_path.display());
                Ok(())
            }
        },
        Some(Commands::Models) => run_models(&cfg, cli.profile.as_deref()),
        Some(Commands::Doctor) => run_doctor(&cfg, &cfg_path),
    }
}

fn run_dictation(
    cfg: &Config,
    profile_name: &str,
    profile: &ProfileConfig,
    auto_copy: bool,
) -> Result<()> {
    let stop = Arc::new(AtomicBool::new(false));
    let stop_input = Arc::clone(&stop);
    thread::spawn(move || {
        let stdin = io::stdin();
        let mut line = String::new();
        let _ = stdin.lock().read_line(&mut line);
        stop_input.store(true, Ordering::SeqCst);
    });

    let final_text = match profile.kind {
        ProfileKind::Local => run_local_dictation(cfg, profile_name, profile, &stop)?,
        ProfileKind::OpenaiCompat => run_remote_dictation(cfg, profile_name, profile, &stop)?,
    };

    eprintln!("\n---");
    println!("{final_text}");
    if auto_copy && !final_text.is_empty() {
        match audio::copy_to_clipboard(&final_text, &cfg.clipboard.backend) {
            Ok(msg) => eprintln!("[{msg}]"),
            Err(e) => eprintln!("[clipboard warning: {e}]"),
        }
    }
    Ok(())
}

fn run_local_dictation(
    cfg: &Config,
    profile_name: &str,
    profile: &ProfileConfig,
    stop: &Arc<AtomicBool>,
) -> Result<String> {
    let engine = LocalEngine::load(profile)?;
    let mut session = engine.new_session(&profile.lang, profile.beam, profile.low_cpu)?;
    let (mut child, backend_name) =
        audio::start_mic(&cfg.audio.backend, cfg.audio.sample_rate)?;
    let mut stdout = child
        .stdout
        .take()
        .context("failed to open mic stdout pipe")?;

    eprintln!(
        "TinyASR dictation [profile={profile_name}, local, mic={backend_name}, lang={}, beam={}, load={} ms].",
        profile.lang, profile.beam, engine.load_ms
    );
    eprintln!("Speak into your microphone. Press Enter to stop.");

    let chunk_samples = (cfg.audio.sample_rate as usize * cfg.audio.chunk_ms as usize) / 1000;
    let chunk_bytes = chunk_samples.max(160) * 4;
    let mut buf = vec![0u8; chunk_bytes];
    let mut remainder: Vec<u8> = Vec::new();
    let mut last_line = String::new();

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

        if let Some((committed, partial)) = session.push(&samples) {
            let line = format_inline(&committed, &partial);
            if line != last_line {
                let pad = last_line.len().saturating_sub(line.len());
                eprint!("\r{line}{}", " ".repeat(pad));
                let _ = io::stderr().flush();
                last_line = line;
            }
        }
    }

    let _ = child.kill();
    let _ = child.wait();
    Ok(session.finish())
}

fn run_remote_dictation(
    cfg: &Config,
    profile_name: &str,
    profile: &ProfileConfig,
    stop: &Arc<AtomicBool>,
) -> Result<String> {
    let url = profile.transcription_url()?;
    let (mut child, backend_name) =
        audio::start_mic(&cfg.audio.backend, cfg.audio.sample_rate)?;
    let mut stdout = child
        .stdout
        .take()
        .context("failed to open mic stdout pipe")?;

    eprintln!(
        "TinyASR dictation [profile={profile_name}, remote={url}, mic={backend_name}, lang={}].",
        profile.lang
    );
    eprintln!("Speak into your microphone. Press Enter to stop and transcribe.");

    let chunk_samples = (cfg.audio.sample_rate as usize * cfg.audio.chunk_ms as usize) / 1000;
    let chunk_bytes = chunk_samples.max(160) * 4;
    let mut buf = vec![0u8; chunk_bytes];
    let mut remainder: Vec<u8> = Vec::new();
    let mut all_samples: Vec<f32> = Vec::new();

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

        let level = audio::pcm_rms(&samples);
        let bars = ((level * 40.0).round() as usize).min(20);
        let secs = all_samples.len() as f32 / cfg.audio.sample_rate as f32;
        eprint!(
            "\rRecording {:05.1}s |{}{}|",
            secs,
            "█".repeat(bars),
            " ".repeat(20 - bars)
        );
        let _ = io::stderr().flush();
        all_samples.extend_from_slice(&samples);
    }

    let _ = child.kill();
    let _ = child.wait();

    if all_samples.is_empty() {
        return Ok(String::new());
    }
    eprint!("\rUploading {:.1}s of audio…          ", all_samples.len() as f32 / cfg.audio.sample_rate as f32);
    let _ = io::stderr().flush();
    remote::transcribe_pcm(profile, &all_samples, cfg.audio.sample_rate)
}

fn run_models(cfg: &Config, requested_profile: Option<&str>) -> Result<()> {
    let (_, profile) = cfg.resolve_profile(requested_profile)?;
    let dir = profile
        .model_dir
        .clone()
        .unwrap_or_else(Config::default_models_dir);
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
    }
    Ok(())
}

fn run_doctor(cfg: &Config, cfg_path: &std::path::Path) -> Result<()> {
    println!("tinyasr-dictate doctor");
    println!("  config: {} ({})", cfg_path.display(), if cfg_path.exists() { "found" } else { "using defaults" });
    println!("  active profile: {}", cfg.active_profile);

    for (label, bin) in [
        ("mic: pw-record", "pw-record"),
        ("mic: arecord", "arecord"),
        ("clipboard: wl-copy", "wl-copy"),
        ("clipboard: xclip", "xclip"),
        ("clipboard: xsel", "xsel"),
        ("decoder: ffmpeg", "ffmpeg"),
    ] {
        println!("  {:<20} {}", label, if audio::which(bin) { "ok" } else { "missing" });
    }

    println!("\nProfiles:");
    for (name, p) in &cfg.profiles {
        let marker = if name == &cfg.active_profile { "*" } else { " " };
        match p.kind {
            ProfileKind::Local => match LocalModelPaths::resolve(p) {
                Ok(paths) => println!("  {marker} {name:<10} local   ok ({})", paths.asr.display()),
                Err(e) => println!("  {marker} {name:<10} local   missing ({e})"),
            },
            ProfileKind::OpenaiCompat => {
                let url = p.base_url.as_deref().unwrap_or("<unset>");
                let auth = if p.resolve_api_key().is_some() {
                    "key=set"
                } else if let Some(env) = &p.api_key_env {
                    if env.is_empty() { "key=none" } else { "key=env_unset" }
                } else {
                    "key=none"
                };
                println!("  {marker} {name:<10} remote  {url} ({auth})");
            }
        }
    }
    Ok(())
}

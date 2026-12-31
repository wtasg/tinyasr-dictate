use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

pub const DEFAULT_MODEL_PACK: &str = "en-ru-uk";
pub const DEFAULT_SAMPLE_RATE: u32 = 16_000;
pub const DEFAULT_CHUNK_MS: u32 = 100;
pub const DEFAULT_THREADS: usize = 4;
pub const DEFAULT_BEAM: usize = 4;
pub const DEFAULT_LANG: &str = "en";
pub const DEFAULT_SERVER_BIND: &str = "127.0.0.1:8765";

fn resolve_secret(direct: Option<&str>, env_name: Option<&str>) -> Option<String> {
    if let Some(key) = direct
        && !key.is_empty()
    {
        return Some(key.to_string());
    }
    if let Some(var) = env_name
        && !var.is_empty()
        && let Ok(val) = std::env::var(var)
        && !val.is_empty()
    {
        return Some(val);
    }
    None
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    #[serde(default = "default_active_profile")]
    pub active_profile: String,
    #[serde(default)]
    pub audio: AudioConfig,
    #[serde(default)]
    pub clipboard: ClipboardConfig,
    #[serde(default)]
    pub server: ServerConfig,
    #[serde(default)]
    pub daemon: DaemonConfig,
    #[serde(default)]
    pub injection: InjectionConfig,
    #[serde(default)]
    pub hotwords: HotwordsConfig,
    #[serde(default)]
    pub lid: LidConfig,
    #[serde(default)]
    pub remote_streaming: RemoteStreamingConfig,
    #[serde(default)]
    pub transforms: TransformsConfig,
    #[serde(default)]
    pub history: HistoryConfig,
    #[serde(default)]
    pub hotkey: HotkeyConfig,
    #[serde(default = "default_profiles")]
    pub profiles: BTreeMap<String, ProfileConfig>,
}

fn default_active_profile() -> String {
    "local".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioConfig {
    #[serde(default = "default_auto")]
    pub backend: String,
    #[serde(default = "default_sample_rate")]
    pub sample_rate: u32,
    #[serde(default = "default_chunk_ms")]
    pub chunk_ms: u32,
}

impl Default for AudioConfig {
    fn default() -> Self {
        Self {
            backend: default_auto(),
            sample_rate: DEFAULT_SAMPLE_RATE,
            chunk_ms: DEFAULT_CHUNK_MS,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardConfig {
    #[serde(default = "default_auto")]
    pub backend: String,
    #[serde(default = "default_true")]
    pub auto_copy: bool,
}

impl Default for ClipboardConfig {
    fn default() -> Self {
        Self {
            backend: default_auto(),
            auto_copy: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    #[serde(default = "default_server_bind")]
    pub bind: String,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            bind: DEFAULT_SERVER_BIND.to_string(),
            api_key: None,
            api_key_env: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DaemonConfig {
    #[serde(default)]
    pub socket_path: Option<PathBuf>,
    #[serde(default = "default_true")]
    pub preload_local_model: bool,
    #[serde(default = "default_true")]
    pub audio_cues: bool,
    #[serde(default = "default_cue_volume")]
    pub cue_volume: f32,
}

impl Default for DaemonConfig {
    fn default() -> Self {
        Self {
            socket_path: None,
            preload_local_model: true,
            audio_cues: true,
            cue_volume: default_cue_volume(),
        }
    }
}

fn default_cue_volume() -> f32 {
    0.25
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum InjectionMode {
    #[default]
    Commit,
    LiveRewrite,
    ClipboardOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReplacePolicy {
    #[default]
    Ignore,
    LogOnly,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InjectionConfig {
    #[serde(default)]
    pub mode: InjectionMode,
    #[serde(default = "default_auto")]
    pub backend: String,
    #[serde(default = "default_paste_shortcut")]
    pub paste_shortcut: String,
    #[serde(default = "default_true")]
    pub trailing_space: bool,
    #[serde(default)]
    pub prefer_clipboard_paste: bool,
    #[serde(default)]
    pub replace_policy: ReplacePolicy,
}

impl Default for InjectionConfig {
    fn default() -> Self {
        Self {
            mode: InjectionMode::Commit,
            backend: default_auto(),
            paste_shortcut: default_paste_shortcut(),
            trailing_space: true,
            prefer_clipboard_paste: false,
            replace_policy: ReplacePolicy::Ignore,
        }
    }
}

fn default_paste_shortcut() -> String {
    "ctrl+v".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HotwordsConfig {
    #[serde(default = "default_hotword_score")]
    pub score: f32,
    #[serde(default)]
    pub phrases: Vec<String>,
}

impl Default for HotwordsConfig {
    fn default() -> Self {
        Self {
            score: default_hotword_score(),
            phrases: Vec::new(),
        }
    }
}

fn default_hotword_score() -> f32 {
    1.5
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LidConfig {
    #[serde(default = "default_lid_min_confidence")]
    pub min_confidence: f32,
    #[serde(default = "default_lid_onset_ms")]
    pub onset_ms: u32,
}

impl Default for LidConfig {
    fn default() -> Self {
        Self {
            min_confidence: default_lid_min_confidence(),
            onset_ms: default_lid_onset_ms(),
        }
    }
}

fn default_lid_min_confidence() -> f32 {
    0.55
}

fn default_lid_onset_ms() -> u32 {
    1_500
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RemoteStreamingConfig {
    #[serde(default = "default_true")]
    pub vad_chunking: bool,
    #[serde(default = "default_silence_ms")]
    pub silence_ms: u32,
    #[serde(default = "default_max_utterance_secs")]
    pub max_utterance_secs: u32,
    #[serde(default = "default_preroll_ms")]
    pub preroll_ms: u32,
    #[serde(default)]
    pub vad_path: Option<PathBuf>,
    #[serde(default = "default_upload_retries")]
    pub max_retries: u32,
}

impl RemoteStreamingConfig {
    pub fn resolved_vad_path(&self) -> PathBuf {
        self.vad_path
            .clone()
            .unwrap_or_else(|| Config::default_models_dir().join("silero_vad.onnx"))
    }
}

impl Default for RemoteStreamingConfig {
    fn default() -> Self {
        Self {
            vad_chunking: true,
            silence_ms: default_silence_ms(),
            max_utterance_secs: default_max_utterance_secs(),
            preroll_ms: default_preroll_ms(),
            vad_path: None,
            max_retries: default_upload_retries(),
        }
    }
}

fn default_silence_ms() -> u32 {
    600
}

fn default_max_utterance_secs() -> u32 {
    20
}

fn default_preroll_ms() -> u32 {
    250
}

fn default_upload_retries() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TransformsConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub voice_commands: bool,
    #[serde(default)]
    pub replacements: Vec<ReplacementRule>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReplacementRule {
    pub from: String,
    pub to: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryConfig {
    #[serde(default)]
    pub enabled: bool,
    #[serde(default = "default_history_max_entries")]
    pub max_entries: usize,
    #[serde(default)]
    pub path: Option<PathBuf>,
}

impl Default for HistoryConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_entries: default_history_max_entries(),
            path: None,
        }
    }
}

fn default_history_max_entries() -> usize {
    1_000
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyMode {
    #[default]
    Ipc,
    Evdev,
    Portal,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct HotkeyConfig {
    #[serde(default)]
    pub mode: HotkeyMode,
    #[serde(default)]
    pub push_to_talk_key: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProfileKind {
    Local,
    OpenaiCompat,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProfileConfig {
    pub kind: ProfileKind,
    #[serde(default = "default_lang")]
    pub lang: String,

    // Local TinyASR options
    #[serde(default)]
    pub model_dir: Option<PathBuf>,
    #[serde(default)]
    pub model_path: Option<PathBuf>,
    #[serde(default)]
    pub vad_path: Option<PathBuf>,
    #[serde(default)]
    pub para_path: Option<PathBuf>,
    #[serde(default)]
    pub lid_path: Option<PathBuf>,
    #[serde(default)]
    pub pack: Option<String>,
    #[serde(default = "default_threads")]
    pub threads: usize,
    #[serde(default = "default_beam")]
    pub beam: usize,
    #[serde(default)]
    pub low_cpu: bool,

    // Networked / Internet (OpenAI-compatible) options
    #[serde(default)]
    pub base_url: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub api_key: Option<String>,
    #[serde(default)]
    pub api_key_env: Option<String>,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u64,
    #[serde(default)]
    pub prompt: Option<String>,
    #[serde(default)]
    pub response_format: Option<String>,
}

impl ProfileConfig {
    pub fn local(pack: &str, lang: &str) -> Self {
        Self {
            kind: ProfileKind::Local,
            lang: lang.to_string(),
            model_dir: None,
            model_path: None,
            vad_path: None,
            para_path: None,
            lid_path: None,
            pack: Some(pack.to_string()),
            threads: DEFAULT_THREADS,
            beam: DEFAULT_BEAM,
            low_cpu: false,
            base_url: None,
            model: None,
            api_key: None,
            api_key_env: None,
            timeout_secs: 60,
            prompt: None,
            response_format: None,
        }
    }

    pub fn remote(base_url: &str, model: &str, lang: &str, api_key_env: Option<&str>) -> Self {
        Self {
            kind: ProfileKind::OpenaiCompat,
            lang: lang.to_string(),
            model_dir: None,
            model_path: None,
            vad_path: None,
            para_path: None,
            lid_path: None,
            pack: None,
            threads: DEFAULT_THREADS,
            beam: DEFAULT_BEAM,
            low_cpu: false,
            base_url: Some(base_url.to_string()),
            model: Some(model.to_string()),
            api_key: None,
            api_key_env: api_key_env.map(ToOwned::to_owned),
            timeout_secs: 60,
            prompt: None,
            response_format: Some("json".to_string()),
        }
    }

    pub fn model_dir_or_default(&self) -> PathBuf {
        self.model_dir
            .clone()
            .unwrap_or_else(Config::default_models_dir)
    }

    pub fn resolve_api_key(&self) -> Option<String> {
        resolve_secret(self.api_key.as_deref(), self.api_key_env.as_deref())
    }

    pub fn auth_summary(&self) -> &'static str {
        if self.resolve_api_key().is_some() {
            "key=set"
        } else if self.api_key_env.as_deref().is_some_and(|e| !e.is_empty()) {
            "key=env_unset"
        } else {
            "key=none"
        }
    }

    pub fn response_format_or_default(&self) -> &str {
        self.response_format.as_deref().unwrap_or("json")
    }

    pub fn is_non_loopback_http(&self) -> bool {
        let Some(base) = self.base_url.as_deref() else {
            return false;
        };
        let lower = base.trim().to_ascii_lowercase();
        let Some(rest) = lower.strip_prefix("http://") else {
            return false;
        };
        let host_port = rest.split('/').next().unwrap_or("");
        let host = if let Some(stripped) = host_port.strip_prefix('[') {
            stripped.split(']').next().unwrap_or("")
        } else {
            host_port.split(':').next().unwrap_or("")
        };
        !matches!(host, "localhost" | "127.0.0.1" | "::1" | "")
    }

    pub fn transcription_url(&self) -> Result<String> {
        let base = self
            .base_url
            .as_deref()
            .context("profile is missing 'base_url'")?
            .trim_end_matches('/');
        if base.ends_with("/audio/transcriptions") {
            Ok(base.to_string())
        } else if base.ends_with("/v1") {
            Ok(format!("{base}/audio/transcriptions"))
        } else {
            Ok(format!("{base}/v1/audio/transcriptions"))
        }
    }
}

fn default_auto() -> String {
    "auto".to_string()
}

fn default_true() -> bool {
    true
}

fn default_sample_rate() -> u32 {
    DEFAULT_SAMPLE_RATE
}

fn default_chunk_ms() -> u32 {
    DEFAULT_CHUNK_MS
}

fn default_server_bind() -> String {
    DEFAULT_SERVER_BIND.to_string()
}

fn default_lang() -> String {
    DEFAULT_LANG.to_string()
}

fn default_threads() -> usize {
    DEFAULT_THREADS
}

fn default_beam() -> usize {
    DEFAULT_BEAM
}

fn default_timeout_secs() -> u64 {
    60
}

fn default_profiles() -> BTreeMap<String, ProfileConfig> {
    let mut map = BTreeMap::new();
    map.insert(
        "local".to_string(),
        ProfileConfig::local(DEFAULT_MODEL_PACK, DEFAULT_LANG),
    );
    map.insert(
        "lan".to_string(),
        ProfileConfig::remote("http://127.0.0.1:8765/v1", "tinyasr", DEFAULT_LANG, None),
    );
    map.insert(
        "openai".to_string(),
        ProfileConfig::remote(
            "https://api.openai.com/v1",
            "whisper-1",
            DEFAULT_LANG,
            Some("OPENAI_API_KEY"),
        ),
    );
    map.insert(
        "groq".to_string(),
        ProfileConfig::remote(
            "https://api.groq.com/openai/v1",
            "whisper-large-v3-turbo",
            DEFAULT_LANG,
            Some("GROQ_API_KEY"),
        ),
    );
    map
}

impl Default for Config {
    fn default() -> Self {
        Self {
            active_profile: default_active_profile(),
            audio: AudioConfig::default(),
            clipboard: ClipboardConfig::default(),
            server: ServerConfig::default(),
            daemon: DaemonConfig::default(),
            injection: InjectionConfig::default(),
            hotwords: HotwordsConfig::default(),
            lid: LidConfig::default(),
            remote_streaming: RemoteStreamingConfig::default(),
            transforms: TransformsConfig::default(),
            history: HistoryConfig::default(),
            hotkey: HotkeyConfig::default(),
            profiles: default_profiles(),
        }
    }
}

impl Config {
    pub fn default_config_path() -> PathBuf {
        if let Some(dir) = dirs::config_dir() {
            dir.join("tinyasr-dictate").join("config.toml")
        } else {
            PathBuf::from(".config/tinyasr-dictate/config.toml")
        }
    }

    pub fn default_models_dir() -> PathBuf {
        if let Ok(env_dir) = std::env::var("TINYASR_MODELS_DIR")
            && !env_dir.is_empty()
        {
            return PathBuf::from(env_dir);
        }
        if let Some(dir) = dirs::data_dir() {
            let xdg = dir.join("tinyasr-dictate").join("models");
            if xdg.is_dir() {
                return xdg;
            }
            let local_models = PathBuf::from("models");
            if local_models.is_dir()
                && let Ok(abs) = fs::canonicalize(&local_models)
            {
                return abs;
            }
            return xdg;
        }
        if let Ok(cwd) = std::env::current_dir() {
            cwd.join("models")
        } else {
            PathBuf::from("models")
        }
    }

    pub fn load(path: Option<&Path>) -> Result<(Self, PathBuf)> {
        let resolved = path
            .map(PathBuf::from)
            .unwrap_or_else(Self::default_config_path);
        if !resolved.exists() {
            return Ok((Self::default(), resolved));
        }
        let raw = fs::read_to_string(&resolved)
            .with_context(|| format!("failed to read config {}", resolved.display()))?;
        let cfg: Config = toml::from_str(&raw)
            .with_context(|| format!("failed to parse TOML config {}", resolved.display()))?;
        Ok((cfg, resolved))
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).with_context(|| {
                format!("failed to create config directory {}", parent.display())
            })?;
        }
        let raw = toml::to_string_pretty(self).context("failed to serialize config")?;
        fs::write(path, raw)
            .with_context(|| format!("failed to write config {}", path.display()))?;
        Ok(())
    }

    pub fn resolve_profile<'a>(
        &'a self,
        requested: Option<&'a str>,
    ) -> Result<(&'a str, &'a ProfileConfig)> {
        let name = requested.unwrap_or(self.active_profile.as_str());
        match self.profiles.get(name) {
            Some(p) => Ok((name, p)),
            None => {
                let known: Vec<&str> = self.profiles.keys().map(String::as_str).collect();
                bail!(
                    "unknown profile '{}'. Available profiles: {}",
                    name,
                    known.join(", ")
                );
            }
        }
    }

    pub fn resolve_server_api_key(&self) -> Option<String> {
        resolve_secret(
            self.server.api_key.as_deref(),
            self.server.api_key_env.as_deref(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_roundtrip() {
        let cfg = Config::default();
        let raw = toml::to_string_pretty(&cfg).unwrap();
        let parsed: Config = toml::from_str(&raw).unwrap();
        assert_eq!(parsed.active_profile, "local");
        assert!(parsed.profiles.contains_key("local"));
        assert!(parsed.profiles.contains_key("lan"));
        assert!(parsed.profiles.contains_key("openai"));
        assert!(parsed.profiles.contains_key("groq"));
    }

    #[test]
    fn partial_toml_fills_defaults() {
        let raw = r#"
active_profile = "custom"
[profiles.custom]
kind = "openai_compat"
base_url = "http://10.0.0.2:8765/v1"
"#;
        let parsed: Config = toml::from_str(raw).unwrap();
        assert_eq!(parsed.active_profile, "custom");
        assert_eq!(parsed.audio.sample_rate, DEFAULT_SAMPLE_RATE);
        assert!(parsed.clipboard.auto_copy);
        let p = &parsed.profiles["custom"];
        assert_eq!(p.lang, DEFAULT_LANG);
        assert_eq!(p.timeout_secs, 60);
        assert_eq!(p.auth_summary(), "key=none");
    }

    #[test]
    fn transcription_url_normalization() {
        let mut p = Config::default().profiles["openai"].clone();
        p.base_url = Some("https://api.openai.com".into());
        assert_eq!(
            p.transcription_url().unwrap(),
            "https://api.openai.com/v1/audio/transcriptions"
        );
        p.base_url = Some("https://api.openai.com/v1/".into());
        assert_eq!(
            p.transcription_url().unwrap(),
            "https://api.openai.com/v1/audio/transcriptions"
        );
        p.base_url = Some("http://192.168.1.50:8765/v1/audio/transcriptions".into());
        assert_eq!(
            p.transcription_url().unwrap(),
            "http://192.168.1.50:8765/v1/audio/transcriptions"
        );
    }

    #[test]
    fn unknown_profile_errors_cleanly() {
        let cfg = Config::default();
        let err = cfg.resolve_profile(Some("nonexistent")).unwrap_err();
        assert!(err.to_string().contains("nonexistent"));
        assert!(err.to_string().contains("local"));
    }

    #[test]
    fn resolve_secret_prefers_direct_over_env() {
        assert_eq!(
            resolve_secret(Some("direct-key"), Some("PATH")),
            Some("direct-key".to_string())
        );
        assert!(resolve_secret(Some(""), Some("TINYASR_DEFINITELY_UNSET_VAR")).is_none());
    }

    #[test]
    fn default_models_dir_is_absolute() {
        let dir = Config::default_models_dir();
        assert!(dir.is_absolute(), "expected absolute path, got {}", dir.display());
    }

    #[test]
    fn non_loopback_http_detection() {
        let mut p = ProfileConfig::remote("http://127.0.0.1:8765/v1", "tinyasr", "en", None);
        assert!(!p.is_non_loopback_http());
        p.base_url = Some("http://localhost:8765/v1".into());
        assert!(!p.is_non_loopback_http());
        p.base_url = Some("http://[::1]:8765/v1".into());
        assert!(!p.is_non_loopback_http());
        p.base_url = Some("https://api.openai.com/v1".into());
        assert!(!p.is_non_loopback_http());
        p.base_url = Some("http://192.168.1.50:8765/v1".into());
        assert!(p.is_non_loopback_http());
    }
}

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
    pub fn resolve_api_key(&self) -> Option<String> {
        if let Some(key) = self.api_key.as_deref()
            && !key.is_empty()
        {
            return Some(key.to_string());
        }
        if let Some(env_name) = self.api_key_env.as_deref()
            && !env_name.is_empty()
            && let Ok(val) = std::env::var(env_name)
            && !val.is_empty()
        {
            return Some(val);
        }
        None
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
        ProfileConfig {
            kind: ProfileKind::Local,
            lang: DEFAULT_LANG.to_string(),
            model_dir: None,
            model_path: None,
            vad_path: None,
            para_path: None,
            lid_path: None,
            pack: Some(DEFAULT_MODEL_PACK.to_string()),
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
        },
    );
    map.insert(
        "lan".to_string(),
        ProfileConfig {
            kind: ProfileKind::OpenaiCompat,
            lang: DEFAULT_LANG.to_string(),
            model_dir: None,
            model_path: None,
            vad_path: None,
            para_path: None,
            lid_path: None,
            pack: None,
            threads: DEFAULT_THREADS,
            beam: DEFAULT_BEAM,
            low_cpu: false,
            base_url: Some("http://127.0.0.1:8765/v1".to_string()),
            model: Some("tinyasr".to_string()),
            api_key: None,
            api_key_env: None,
            timeout_secs: 60,
            prompt: None,
            response_format: Some("json".to_string()),
        },
    );
    map.insert(
        "openai".to_string(),
        ProfileConfig {
            kind: ProfileKind::OpenaiCompat,
            lang: DEFAULT_LANG.to_string(),
            model_dir: None,
            model_path: None,
            vad_path: None,
            para_path: None,
            lid_path: None,
            pack: None,
            threads: DEFAULT_THREADS,
            beam: DEFAULT_BEAM,
            low_cpu: false,
            base_url: Some("https://api.openai.com/v1".to_string()),
            model: Some("whisper-1".to_string()),
            api_key: None,
            api_key_env: Some("OPENAI_API_KEY".to_string()),
            timeout_secs: 60,
            prompt: None,
            response_format: Some("json".to_string()),
        },
    );
    map.insert(
        "groq".to_string(),
        ProfileConfig {
            kind: ProfileKind::OpenaiCompat,
            lang: DEFAULT_LANG.to_string(),
            model_dir: None,
            model_path: None,
            vad_path: None,
            para_path: None,
            lid_path: None,
            pack: None,
            threads: DEFAULT_THREADS,
            beam: DEFAULT_BEAM,
            low_cpu: false,
            base_url: Some("https://api.groq.com/openai/v1".to_string()),
            model: Some("whisper-large-v3-turbo".to_string()),
            api_key: None,
            api_key_env: Some("GROQ_API_KEY".to_string()),
            timeout_secs: 60,
            prompt: None,
            response_format: Some("json".to_string()),
        },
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
        let local_models = PathBuf::from("models");
        if local_models.is_dir() {
            return local_models;
        }
        if let Some(dir) = dirs::data_dir() {
            dir.join("tinyasr-dictate").join("models")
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
        if let Some(key) = self.server.api_key.as_deref()
            && !key.is_empty()
        {
            return Some(key.to_string());
        }
        if let Some(env_name) = self.server.api_key_env.as_deref()
            && !env_name.is_empty()
            && let Ok(val) = std::env::var(env_name)
            && !val.is_empty()
        {
            return Some(val);
        }
        None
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
}

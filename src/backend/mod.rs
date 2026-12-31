pub mod local;
pub mod remote;

use std::path::{Path, PathBuf};

use anyhow::Result;
use clap::Args;

use crate::config::{ProfileConfig, ProfileKind};

/// CLI overrides merged on top of a configured profile.
#[derive(Args, Debug, Default, Clone)]
pub struct Overrides {
    /// Language code (e.g. en, ru, uk, or auto for tinylid / remote models)
    #[arg(long)]
    pub lang: Option<String>,

    /// Explicit path to a local .tzf model file
    #[arg(long)]
    pub model: Option<PathBuf>,

    /// Remote model name (e.g. whisper-1, whisper-large-v3-turbo)
    #[arg(long)]
    pub remote_model: Option<String>,

    /// Override base URL for networked/internet OpenAI-compatible profiles
    #[arg(long)]
    pub base_url: Option<String>,

    /// CPU threads for local TinyASR inference
    #[arg(long)]
    pub threads: Option<usize>,

    /// Beam width for local full-context pass (1 = fastest greedy)
    #[arg(long)]
    pub beam: Option<usize>,

    /// Save CPU during live local sessions
    #[arg(long)]
    pub low_cpu: bool,
}

impl Overrides {
    pub fn apply_to(&self, profile: &ProfileConfig) -> ProfileConfig {
        let mut p = profile.clone();
        if let Some(lang) = &self.lang {
            p.lang = lang.clone();
        }
        if let Some(model_path) = &self.model {
            p.model_path = Some(model_path.clone());
        }
        if let Some(threads) = self.threads {
            p.threads = threads;
        }
        if let Some(beam) = self.beam {
            p.beam = beam;
        }
        if let Some(base_url) = &self.base_url {
            p.base_url = Some(base_url.clone());
        }
        if let Some(model) = &self.remote_model {
            p.model = Some(model.clone());
        }
        if self.low_cpu {
            p.low_cpu = true;
        }
        p
    }
}

/// Streaming transcript update emitted by a live local session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscriptUpdate {
    pub committed: String,
    pub partial: String,
}

/// Transcribe an audio file using whichever backend the profile specifies.
pub fn transcribe_file(profile: &ProfileConfig, audio_path: &Path) -> Result<String> {
    match profile.kind {
        ProfileKind::Local => {
            let engine = local::LocalEngine::load(profile)?;
            engine.transcribe_file(audio_path, &profile.lang, profile.beam)
        }
        ProfileKind::OpenaiCompat => remote::transcribe_file(profile, audio_path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn overrides_merge_over_profile() {
        let base = Config::default().profiles["local"].clone();
        let overrides = Overrides {
            lang: Some("uk".into()),
            model: Some(PathBuf::from("/tmp/custom.tzf")),
            remote_model: Some("whisper-large-v3".into()),
            base_url: Some("http://10.0.0.1:8080/v1".into()),
            threads: Some(8),
            beam: Some(1),
            low_cpu: true,
        };
        let merged = overrides.apply_to(&base);
        assert_eq!(merged.lang, "uk");
        assert_eq!(merged.model_path.as_deref(), Some(Path::new("/tmp/custom.tzf")));
        assert_eq!(merged.model.as_deref(), Some("whisper-large-v3"));
        assert_eq!(merged.base_url.as_deref(), Some("http://10.0.0.1:8080/v1"));
        assert_eq!(merged.threads, 8);
        assert_eq!(merged.beam, 1);
        assert!(merged.low_cpu);
    }

    #[test]
    fn empty_overrides_preserve_profile() {
        let base = Config::default().profiles["local"].clone();
        let merged = Overrides::default().apply_to(&base);
        assert_eq!(merged.lang, base.lang);
        assert_eq!(merged.threads, base.threads);
        assert_eq!(merged.beam, base.beam);
        assert_eq!(merged.low_cpu, base.low_cpu);
    }
}

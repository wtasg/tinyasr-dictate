pub mod local;
pub mod remote;

use std::path::Path;

use anyhow::Result;

use crate::config::{ProfileConfig, ProfileKind};

/// Overrides supplied on the CLI for a single invocation.
#[derive(Debug, Default, Clone)]
pub struct Overrides {
    pub lang: Option<String>,
    pub model_path: Option<std::path::PathBuf>,
    pub threads: Option<usize>,
    pub beam: Option<usize>,
    pub base_url: Option<String>,
    pub model: Option<String>,
    pub low_cpu: bool,
}

impl Overrides {
    pub fn apply_to(&self, profile: &ProfileConfig) -> ProfileConfig {
        let mut p = profile.clone();
        if let Some(lang) = &self.lang {
            p.lang = lang.clone();
        }
        if let Some(model_path) = &self.model_path {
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
        if let Some(model) = &self.model {
            p.model = Some(model.clone());
        }
        if self.low_cpu {
            p.low_cpu = true;
        }
        p
    }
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

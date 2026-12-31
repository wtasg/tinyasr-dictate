use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{Context, Result, bail};
use tinyasr::{Event, Models, Options, Session, Transcription, Word};

use crate::audio;
use crate::config::{Config, ProfileConfig};
use crate::text::join_words;

/// Resolved file paths for a local TinyASR model bundle.
#[derive(Debug, Clone)]
pub struct LocalModelPaths {
    pub asr: PathBuf,
    pub vad: PathBuf,
    pub para: Option<PathBuf>,
}

impl LocalModelPaths {
    pub fn resolve(profile: &ProfileConfig) -> Result<Self> {
        let dir = profile
            .model_dir
            .clone()
            .unwrap_or_else(Config::default_models_dir);

        let asr = if let Some(p) = &profile.model_path {
            p.clone()
        } else if let Some(pack) = &profile.pack {
            let candidate = dir.join(format!("{pack}.tzf"));
            if candidate.exists() {
                candidate
            } else {
                find_first_tzf(&dir)?
            }
        } else {
            find_first_tzf(&dir)?
        };

        let vad = profile
            .vad_path
            .clone()
            .unwrap_or_else(|| dir.join("silero_vad.onnx"));

        if !asr.exists() {
            bail!(
                "ASR model not found at {} (run `tinyasr-dictate setup`)",
                asr.display()
            );
        }
        if !vad.exists() {
            bail!(
                "VAD model not found at {} (run `tinyasr-dictate setup`)",
                vad.display()
            );
        }

        let para = profile.para_path.clone().or_else(|| {
            let c = dir.join("tinypar.tpar");
            c.exists().then_some(c)
        });

        Ok(Self { asr, vad, para })
    }
}

fn find_first_tzf(dir: &Path) -> Result<PathBuf> {
    if !dir.is_dir() {
        bail!(
            "models directory {} does not exist (run `tinyasr-dictate setup`)",
            dir.display()
        );
    }
    let mut found = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if path.extension().is_some_and(|e| e == "tzf") {
            found.push(path);
        }
    }
    found.sort();
    found.into_iter().next().with_context(|| {
        format!(
            "no .tzf model found in {} (run `tinyasr-dictate setup`)",
            dir.display()
        )
    })
}

/// Loaded native Rust TinyASR engine.
pub struct LocalEngine {
    pub models: Models,
    pub paths: LocalModelPaths,
    pub para_loaded: bool,
    pub load_ms: u128,
}

impl LocalEngine {
    pub fn load(profile: &ProfileConfig) -> Result<Self> {
        let t0 = Instant::now();
        let paths = LocalModelPaths::resolve(profile)?;
        let mut models = Models::load_file(&paths.asr, &paths.vad)
            .map_err(|e| anyhow::anyhow!("failed to load TinyASR model: {e}"))?;

        if profile.threads > 1 {
            models.set_threads(profile.threads);
        }

        let mut para_loaded = false;
        if let Some(para_path) = &paths.para
            && para_path.exists()
        {
            models
                .set_para_file(Some(para_path))
                .map_err(|e| anyhow::anyhow!("failed to load tinypar model: {e}"))?;
            para_loaded = true;
        }

        Ok(Self {
            models,
            paths,
            para_loaded,
            load_ms: t0.elapsed().as_millis(),
        })
    }

    pub fn languages(&self) -> Vec<String> {
        self.models
            .langs()
            .into_iter()
            .map(ToOwned::to_owned)
            .collect()
    }

    /// Transcribe 16 kHz mono f32 PCM samples using full-context decoding.
    pub fn transcribe_pcm(&self, samples: &[f32], lang: &str, beam: usize) -> Result<String> {
        let mut tx = Transcription::new(&self.models, lang, beam)
            .map_err(|e| anyhow::anyhow!("failed to start transcription: {e}"))?;

        let chunk = 16_000 * 10;
        let mut words: Vec<Word> = Vec::new();
        for slice in samples.chunks(chunk) {
            tx.push(slice);
            for piece in tx.by_ref() {
                words.extend(piece);
            }
        }
        tx.finish();
        for piece in tx.by_ref() {
            words.extend(piece);
        }
        Ok(join_words(&words).trim().to_string())
    }

    /// Transcribe an audio file on disk (WAV decoded natively; others via ffmpeg).
    pub fn transcribe_file(&self, path: &Path, lang: &str, beam: usize) -> Result<String> {
        let samples = audio::decode_audio_file(path)?;
        self.transcribe_pcm(&samples, lang, beam)
    }

    /// Start a live streaming dictation session.
    pub fn new_session(
        &self,
        lang: &str,
        beam: usize,
        low_cpu: bool,
    ) -> Result<LocalSession<'_>> {
        let start = Instant::now();
        let opts = Options {
            clock: Some(Box::new(move || start.elapsed().as_secs_f64())),
            beam,
            low_cpu,
            ..Default::default()
        };
        let session = Session::new(&self.models, lang, opts)
            .map_err(|e| anyhow::anyhow!("failed to start session for lang='{lang}': {e}"))?;
        Ok(LocalSession {
            session,
            committed: Vec::new(),
            partial: Vec::new(),
        })
    }
}

pub struct LocalSession<'m> {
    session: Session<'m>,
    committed: Vec<Word>,
    partial: Vec<Word>,
}

impl<'m> LocalSession<'m> {
    pub fn push(&mut self, samples: &[f32]) -> Option<(String, String)> {
        let events = self.session.push(samples);
        self.apply_events(events)
    }

    pub fn finish(&mut self) -> String {
        let events = self.session.finish();
        self.apply_events(events);
        join_words(&self.committed).trim().to_string()
    }

    fn apply_events(&mut self, events: Vec<Event>) -> Option<(String, String)> {
        let mut changed = false;
        for ev in events {
            match ev {
                Event::Commit(words) => {
                    self.committed.extend(words);
                    self.partial.clear();
                    changed = true;
                }
                Event::Replace(words) => {
                    self.committed = words;
                    self.partial.clear();
                    changed = true;
                }
                Event::Partial { open, tail } => {
                    self.partial.clear();
                    self.partial.extend(open);
                    self.partial.extend(tail);
                    changed = true;
                }
                Event::Eou { .. } => {}
            }
        }
        if changed {
            Some((join_words(&self.committed), join_words(&self.partial)))
        } else {
            None
        }
    }
}

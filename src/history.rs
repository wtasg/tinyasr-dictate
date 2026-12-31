use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

use crate::config::HistoryConfig;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct HistoryEntry {
    pub id: u64,
    pub timestamp_secs: u64,
    pub profile: String,
    pub lang: String,
    pub duration_secs: f32,
    pub text: String,
}

pub fn default_history_path(configured: Option<&Path>) -> PathBuf {
    if let Some(p) = configured
        && !p.as_os_str().is_empty()
    {
        return p.to_path_buf();
    }
    if let Some(dir) = dirs::data_dir() {
        dir.join("tinyasr-dictate").join("history.jsonl")
    } else {
        PathBuf::from("history.jsonl")
    }
}

pub fn read_entries(path: &Path) -> Result<Vec<HistoryEntry>> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let raw = fs::read_to_string(path)
        .with_context(|| format!("failed to read history {}", path.display()))?;
    let mut entries = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(entry) = serde_json::from_str::<HistoryEntry>(trimmed) {
            entries.push(entry);
        }
    }
    Ok(entries)
}

pub fn append_entry(
    cfg: &HistoryConfig,
    profile: &str,
    lang: &str,
    duration_secs: f32,
    text: &str,
) -> Result<()> {
    if !cfg.enabled || text.trim().is_empty() {
        return Ok(());
    }
    let path = default_history_path(cfg.path.as_deref());
    append_entry_at(&path, cfg.max_entries, profile, lang, duration_secs, text)
}

pub fn append_entry_at(
    path: &Path,
    max_entries: usize,
    profile: &str,
    lang: &str,
    duration_secs: f32,
    text: &str,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut entries = read_entries(path)?;
    let next_id = entries.last().map_or(1, |e| e.id + 1);
    let ts = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let entry = HistoryEntry {
        id: next_id,
        timestamp_secs: ts,
        profile: profile.to_string(),
        lang: lang.to_string(),
        duration_secs,
        text: text.trim().to_string(),
    };
    entries.push(entry);
    if max_entries > 0 && entries.len() > max_entries {
        let excess = entries.len() - max_entries;
        entries.drain(..excess);
    }
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)?;
    for e in &entries {
        let line = serde_json::to_string(e)?;
        writeln!(file, "{line}")?;
    }
    Ok(())
}

pub fn get_entry_by_id(path: &Path, id: u64) -> Result<Option<HistoryEntry>> {
    let entries = read_entries(path)?;
    Ok(entries.into_iter().find(|e| e.id == id))
}

pub fn clear_history(path: &Path) -> Result<()> {
    if path.exists() {
        fs::remove_file(path)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn append_prune_lookup_and_clear() {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = PathBuf::from(format!("/tmp/tinyasr-history-test-{nanos}.jsonl"));

        append_entry_at(&path, 2, "local", "en", 1.2, "first").unwrap();
        append_entry_at(&path, 2, "local", "en", 2.3, "second").unwrap();
        append_entry_at(&path, 2, "groq", "ru", 3.4, "third").unwrap();

        let entries = read_entries(&path).unwrap();
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].id, 2);
        assert_eq!(entries[0].text, "second");
        assert_eq!(entries[1].id, 3);
        assert_eq!(entries[1].text, "third");

        assert!(get_entry_by_id(&path, 1).unwrap().is_none());
        assert_eq!(get_entry_by_id(&path, 2).unwrap().unwrap().text, "second");

        clear_history(&path).unwrap();
        assert!(read_entries(&path).unwrap().is_empty());
    }
}

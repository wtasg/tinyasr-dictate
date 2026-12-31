use std::fs::OpenOptions;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use crate::audio;
use crate::config::{InjectionConfig, InjectionMode, ReplacePolicy};

/// Text injector supporting append-only `commit` and opt-in `live_rewrite`.
pub trait TextInjector: Send + Sync {
    fn name(&self) -> &'static str;
    fn is_clipboard_only(&self) -> bool {
        false
    }
    fn inject(&self, text: &str) -> Result<()>;
    fn inject_backspaces(&self, _count: usize) -> Result<()> {
        Ok(())
    }
}

/// Compute `(backspaces, append)` to transform `prev` into `next` using Unicode chars
/// (safe for ASCII, accented Latin, Cyrillic, and emoji without byte-boundary panics).
pub fn compute_rewrite_diff(prev: &str, next: &str) -> (usize, String) {
    let prev_chars: Vec<char> = prev.chars().collect();
    let next_chars: Vec<char> = next.chars().collect();
    let common = prev_chars
        .iter()
        .zip(next_chars.iter())
        .take_while(|(a, b)| a == b)
        .count();
    let backspaces = prev_chars.len() - common;
    let append: String = next_chars[common..].iter().collect();
    (backspaces, append)
}

/// Snapshot of system capabilities used to select a *usable* injector (not merely installed).
#[derive(Debug, Clone, Default)]
pub struct EnvironmentProbe {
    pub has_ydotool: bool,
    pub uinput_writable: bool,
    pub ydotoold_reachable: bool,
    pub has_wtype: bool,
    pub wayland_display: bool,
    pub is_gnome: bool,
    pub has_xdotool: bool,
    pub has_x11_display: bool,
    pub has_clipboard: bool,
}

fn ydotoold_socket_exists() -> bool {
    if let Ok(custom) = std::env::var("YDOTOOL_SOCKET")
        && !custom.is_empty()
        && Path::new(&custom).exists()
    {
        return true;
    }
    if let Some(rt) = dirs::runtime_dir()
        && rt.join(".ydotool_socket").exists()
    {
        return true;
    }
    Path::new("/tmp/.ydotool_socket").exists()
}

impl EnvironmentProbe {
    pub fn detect() -> Self {
        let uinput_writable = Path::new("/dev/uinput").exists()
            && OpenOptions::new().write(true).open("/dev/uinput").is_ok();
        let wayland_display = std::env::var("WAYLAND_DISPLAY").is_ok_and(|v| !v.is_empty());
        let is_gnome = std::env::var("XDG_CURRENT_DESKTOP")
            .is_ok_and(|v| v.to_ascii_lowercase().contains("gnome"));
        let has_x11_display = std::env::var("DISPLAY").is_ok_and(|v| !v.is_empty());
        let has_clipboard =
            audio::which("wl-copy") || audio::which("xclip") || audio::which("xsel");

        Self {
            has_ydotool: audio::which("ydotool"),
            uinput_writable,
            ydotoold_reachable: ydotoold_socket_exists(),
            has_wtype: audio::which("wtype"),
            wayland_display,
            is_gnome,
            has_xdotool: audio::which("xdotool"),
            has_x11_display,
            has_clipboard,
        }
    }

    pub fn ydotool_usable(&self) -> bool {
        self.has_ydotool && (self.ydotoold_reachable || self.uinput_writable)
    }

    pub fn wtype_usable(&self) -> bool {
        self.has_wtype && self.wayland_display && !self.is_gnome
    }

    pub fn xdotool_usable(&self) -> bool {
        self.has_xdotool && self.has_x11_display
    }

    pub fn select_backend(&self, cfg: &InjectionConfig) -> InjectorKind {
        if cfg.mode == InjectionMode::ClipboardOnly || cfg.backend == "clipboard" {
            return InjectorKind::ClipboardOnly;
        }
        match cfg.backend.as_str() {
            "ydotool" if self.ydotool_usable() => InjectorKind::Ydotool,
            "wtype" if self.wtype_usable() => InjectorKind::Wtype,
            "xdotool" if self.xdotool_usable() => InjectorKind::Xdotool,
            "auto" => {
                if self.ydotool_usable() {
                    InjectorKind::Ydotool
                } else if self.wtype_usable() {
                    InjectorKind::Wtype
                } else if self.xdotool_usable() {
                    InjectorKind::Xdotool
                } else {
                    InjectorKind::ClipboardOnly
                }
            }
            _ => InjectorKind::ClipboardOnly,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InjectorKind {
    Ydotool,
    Wtype,
    Xdotool,
    ClipboardOnly,
}

impl InjectorKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Ydotool => "ydotool",
            Self::Wtype => "wtype",
            Self::Xdotool => "xdotool",
            Self::ClipboardOnly => "clipboard_only",
        }
    }
}

/// Safely compute the append-only delta between `committed` and `already_injected`
/// without risking a UTF-8 char-boundary panic if `tinypar` reformats earlier text.
pub fn commit_delta<'a>(committed: &'a str, already_injected: &str) -> &'a str {
    if already_injected.is_empty() {
        return committed;
    }
    if let Some(rest) = committed.strip_prefix(already_injected) {
        return rest;
    }
    // If `committed` no longer starts with `already_injected` (e.g. `tinypar`
    // inserted paragraph breaks into already-typed words), do not re-type or slice arbitrarily.
    ""
}

/// Format a finalized commit chunk for append-only injection.
pub fn format_commit_chunk(text: &str, trailing_space: bool) -> String {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trailing_space && !trimmed.ends_with('\n') {
        format!("{trimmed} ")
    } else {
        trimmed.to_string()
    }
}

/// Phase 1 policy for `tinypar`'s final `Replace(formatted)` event on `Session::finish()`.
/// Because `commit`-mode injection has already typed committed words into the focused app,
/// `Replace` is never re-typed by default.
pub fn handle_replace_for_injection(policy: &ReplacePolicy, formatted: &str) -> Option<String> {
    match policy {
        ReplacePolicy::Ignore => None,
        ReplacePolicy::LogOnly => {
            let trimmed = formatted.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(trimmed.to_string())
            }
        }
    }
}

pub fn build_injector(cfg: &InjectionConfig, clipboard_backend: &str) -> Box<dyn TextInjector> {
    let probe = EnvironmentProbe::detect();
    let kind = probe.select_backend(cfg);
    let paste_shortcut = cfg.paste_shortcut.clone();
    let prefer_paste = cfg.prefer_clipboard_paste;
    let cb = clipboard_backend.to_string();
    match kind {
        InjectorKind::Ydotool => Box::new(CommandInjector {
            kind,
            bin: "ydotool",
            prefix_args: &["type", "--key-delay", "0", "--"],
            clipboard_backend: cb,
            prefer_clipboard_paste: prefer_paste,
            paste_shortcut,
        }),
        InjectorKind::Wtype => Box::new(CommandInjector {
            kind,
            bin: "wtype",
            prefix_args: &["--"],
            clipboard_backend: cb,
            prefer_clipboard_paste: prefer_paste,
            paste_shortcut,
        }),
        InjectorKind::Xdotool => Box::new(CommandInjector {
            kind,
            bin: "xdotool",
            prefix_args: &["type", "--clearmodifiers", "--delay", "0", "--"],
            clipboard_backend: cb,
            prefer_clipboard_paste: prefer_paste,
            paste_shortcut,
        }),
        InjectorKind::ClipboardOnly => Box::new(ClipboardInjector { backend: cb }),
    }
}

struct CommandInjector {
    kind: InjectorKind,
    bin: &'static str,
    prefix_args: &'static [&'static str],
    clipboard_backend: String,
    prefer_clipboard_paste: bool,
    paste_shortcut: String,
}

impl CommandInjector {
    fn send_paste_shortcut(&self) -> Result<()> {
        let shift = self.paste_shortcut.to_ascii_lowercase().contains("shift");
        let status = match self.kind {
            InjectorKind::Xdotool => {
                let chord = if shift { "ctrl+shift+v" } else { "ctrl+v" };
                Command::new("xdotool")
                    .args(["key", "--clearmodifiers", chord])
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .status()
            }
            InjectorKind::Wtype => {
                let mut cmd = Command::new("wtype");
                cmd.args(["-M", "ctrl"]);
                if shift {
                    cmd.args(["-M", "shift"]);
                }
                cmd.args(["-k", "v", "-m", "ctrl"]);
                if shift {
                    cmd.args(["-m", "shift"]);
                }
                cmd.stdout(Stdio::null()).stderr(Stdio::piped()).status()
            }
            InjectorKind::Ydotool => {
                // Linux evdev keycodes: KEY_LEFTCTRL=29, KEY_LEFTSHIFT=42, KEY_V=47.
                let args: Vec<&str> = if shift {
                    vec!["key", "29:1", "42:1", "47:1", "47:0", "42:0", "29:0"]
                } else {
                    vec!["key", "29:1", "47:1", "47:0", "29:0"]
                };
                Command::new("ydotool")
                    .args(args)
                    .stdout(Stdio::null())
                    .stderr(Stdio::piped())
                    .status()
            }
            InjectorKind::ClipboardOnly => return Ok(()),
        }
        .with_context(|| format!("failed to send paste shortcut via {}", self.bin))?;
        if !status.success() {
            bail!("{} paste shortcut exited with {status}", self.bin);
        }
        Ok(())
    }
}

impl TextInjector for CommandInjector {
    fn name(&self) -> &'static str {
        self.kind.as_str()
    }

    fn inject(&self, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        if self.prefer_clipboard_paste
            && audio::copy_to_clipboard(text, &self.clipboard_backend).is_ok()
            && self.send_paste_shortcut().is_ok()
        {
            return Ok(());
        }
        let status = Command::new(self.bin)
            .args(self.prefix_args)
            .arg(text)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .status()
            .with_context(|| format!("failed to run {}", self.bin))?;
        if !status.success() {
            bail!("{} exited with {status}", self.bin);
        }
        Ok(())
    }

    fn inject_backspaces(&self, count: usize) -> Result<()> {
        if count == 0 {
            return Ok(());
        }
        let status = match self.kind {
            InjectorKind::Xdotool => Command::new("xdotool")
                .args(["key", "--repeat", &count.to_string(), "BackSpace"])
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .status(),
            InjectorKind::Wtype => {
                let mut cmd = Command::new("wtype");
                for _ in 0..count {
                    cmd.args(["-k", "BackSpace"]);
                }
                cmd.stdout(Stdio::null()).stderr(Stdio::piped()).status()
            }
            InjectorKind::Ydotool => {
                // Linux evdev KEY_BACKSPACE = 14.
                let mut cmd = Command::new("ydotool");
                cmd.arg("key");
                for _ in 0..count {
                    cmd.args(["14:1", "14:0"]);
                }
                cmd.stdout(Stdio::null()).stderr(Stdio::piped()).status()
            }
            InjectorKind::ClipboardOnly => return Ok(()),
        }
        .with_context(|| format!("failed to inject backspaces via {}", self.bin))?;
        if !status.success() {
            bail!("{} backspace exited with {status}", self.bin);
        }
        Ok(())
    }
}

struct ClipboardInjector {
    backend: String,
}

impl TextInjector for ClipboardInjector {
    fn name(&self) -> &'static str {
        "clipboard_only"
    }

    fn is_clipboard_only(&self) -> bool {
        true
    }

    fn inject(&self, text: &str) -> Result<()> {
        if text.trim().is_empty() {
            return Ok(());
        }
        let _ = audio::copy_to_clipboard(text.trim(), &self.backend)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn readiness_matrix_prefers_usable_backends() {
        let cfg = InjectionConfig::default();

        // ydotool installed but neither ydotoold nor writable /dev/uinput -> skip to xdotool.
        let p = EnvironmentProbe {
            has_ydotool: true,
            uinput_writable: false,
            ydotoold_reachable: false,
            has_wtype: true,
            wayland_display: true,
            is_gnome: true,
            has_xdotool: true,
            has_x11_display: true,
            has_clipboard: true,
        };
        assert_eq!(p.select_backend(&cfg), InjectorKind::Xdotool);

        // ydotoold reachable -> ydotool wins.
        let p2 = EnvironmentProbe {
            ydotoold_reachable: true,
            ..p.clone()
        };
        assert_eq!(p2.select_backend(&cfg), InjectorKind::Ydotool);

        // wlroots Wayland with wtype -> picks wtype when ydotool unusable.
        let p3 = EnvironmentProbe {
            is_gnome: false,
            has_xdotool: false,
            ..p.clone()
        };
        assert_eq!(p3.select_backend(&cfg), InjectorKind::Wtype);

        // Nothing usable -> clipboard-only fallback.
        let p4 = EnvironmentProbe {
            has_ydotool: false,
            has_wtype: false,
            has_xdotool: false,
            has_clipboard: true,
            ..Default::default()
        };
        assert_eq!(p4.select_backend(&cfg), InjectorKind::ClipboardOnly);
    }

    #[test]
    fn commit_delta_handles_utf8_and_tinypar_reformat() {
        assert_eq!(commit_delta("Hello", ""), "Hello");
        assert_eq!(commit_delta("Hello world", "Hello"), " world");
        assert_eq!(commit_delta("Привет мир", "Привет"), " мир");
        // tinypar inserted paragraph breaks into already-typed text -> safe empty delta.
        assert_eq!(commit_delta("Hello\n\nworld today", "Hello world"), "");
    }

    #[test]
    fn commit_spacing_and_replace_policy() {
        assert_eq!(format_commit_chunk("  Hello world. ", true), "Hello world. ");
        assert_eq!(format_commit_chunk("  Hello world. ", false), "Hello world.");
        assert_eq!(format_commit_chunk("   ", true), "");

        assert!(handle_replace_for_injection(&ReplacePolicy::Ignore, "A\n\nB").is_none());
        assert_eq!(
            handle_replace_for_injection(&ReplacePolicy::LogOnly, " A\n\nB ").as_deref(),
            Some("A\n\nB")
        );
    }

    #[test]
    fn rewrite_diff_handles_unicode_and_emoji() {
        assert_eq!(compute_rewrite_diff("hello worl", "hello world"), (0, "d".into()));
        assert_eq!(compute_rewrite_diff("café", "cafe"), (1, "e".into()));
        assert_eq!(compute_rewrite_diff("Привет мир", "Привет всем"), (3, "всем".into()));
        assert_eq!(compute_rewrite_diff("hi 🎙", "hi 🔇"), (1, "🔇".into()));
        assert_eq!(compute_rewrite_diff("same", "same"), (0, "".into()));
    }
}

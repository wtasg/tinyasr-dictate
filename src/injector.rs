use std::fs::OpenOptions;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail};

use crate::audio;
use crate::config::{InjectionConfig, InjectionMode, ReplacePolicy};

/// Append-only text injector for Phase 1 (`live_rewrite` is deferred to Phase 4).
pub trait TextInjector: Send + Sync {
    fn name(&self) -> &'static str;
    fn is_clipboard_only(&self) -> bool {
        false
    }
    fn inject(&self, text: &str) -> Result<()>;
}

/// Snapshot of system capabilities used to select a *usable* injector (not merely installed).
#[derive(Debug, Clone, Default)]
pub struct EnvironmentProbe {
    pub has_ydotool: bool,
    pub uinput_writable: bool,
    pub has_wtype: bool,
    pub wayland_display: bool,
    pub is_gnome: bool,
    pub has_xdotool: bool,
    pub has_x11_display: bool,
    pub has_clipboard: bool,
}

impl EnvironmentProbe {
    pub fn detect() -> Self {
        let uinput_writable = Path::new("/dev/uinput").exists()
            && OpenOptions::new().write(true).open("/dev/uinput").is_ok();
        let wayland_display = std::env::var("WAYLAND_DISPLAY")
            .is_ok_and(|v| !v.is_empty());
        let is_gnome = std::env::var("XDG_CURRENT_DESKTOP")
            .is_ok_and(|v| v.to_ascii_lowercase().contains("gnome"));
        let has_x11_display = std::env::var("DISPLAY").is_ok_and(|v| !v.is_empty());
        let has_clipboard =
            audio::which("wl-copy") || audio::which("xclip") || audio::which("xsel");

        Self {
            has_ydotool: audio::which("ydotool"),
            uinput_writable,
            has_wtype: audio::which("wtype"),
            wayland_display,
            is_gnome,
            has_xdotool: audio::which("xdotool"),
            has_x11_display,
            has_clipboard,
        }
    }

    pub fn ydotool_usable(&self) -> bool {
        self.has_ydotool && self.uinput_writable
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
    match probe.select_backend(cfg) {
        InjectorKind::Ydotool => Box::new(YdotoolInjector),
        InjectorKind::Wtype => Box::new(WtypeInjector),
        InjectorKind::Xdotool => Box::new(XdotoolInjector),
        InjectorKind::ClipboardOnly => Box::new(ClipboardInjector {
            backend: clipboard_backend.to_string(),
        }),
    }
}

struct YdotoolInjector;

impl TextInjector for YdotoolInjector {
    fn name(&self) -> &'static str {
        "ydotool"
    }

    fn inject(&self, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let status = Command::new("ydotool")
            .args(["type", "--key-delay", "0", "--", text])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .status()
            .context("failed to run ydotool")?;
        if !status.success() {
            bail!("ydotool type exited with {status}");
        }
        Ok(())
    }
}

struct WtypeInjector;

impl TextInjector for WtypeInjector {
    fn name(&self) -> &'static str {
        "wtype"
    }

    fn inject(&self, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let status = Command::new("wtype")
            .args(["--", text])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .status()
            .context("failed to run wtype")?;
        if !status.success() {
            bail!("wtype exited with {status}");
        }
        Ok(())
    }
}

struct XdotoolInjector;

impl TextInjector for XdotoolInjector {
    fn name(&self) -> &'static str {
        "xdotool"
    }

    fn inject(&self, text: &str) -> Result<()> {
        if text.is_empty() {
            return Ok(());
        }
        let status = Command::new("xdotool")
            .args(["type", "--clearmodifiers", "--delay", "0", "--", text])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .status()
            .context("failed to run xdotool")?;
        if !status.success() {
            bail!("xdotool type exited with {status}");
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

        // ydotool installed but /dev/uinput NOT writable -> skip to xdotool.
        let p = EnvironmentProbe {
            has_ydotool: true,
            uinput_writable: false,
            has_wtype: true,
            wayland_display: true,
            is_gnome: true,
            has_xdotool: true,
            has_x11_display: true,
            has_clipboard: true,
        };
        assert_eq!(p.select_backend(&cfg), InjectorKind::Xdotool);

        // ydotool usable -> wins.
        let p2 = EnvironmentProbe {
            uinput_writable: true,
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
}

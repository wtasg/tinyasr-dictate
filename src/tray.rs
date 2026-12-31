//! Optional status-subscriber tray output (`--features tray`).
//!
//! Emits compact single-line JSON compatible with Waybar `custom` modules and
//! external StatusNotifierItem wrappers. On GNOME, install the AppIndicator
//! extension to display system tray icons.

use std::io::{self, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

use anyhow::Result;

use crate::ipc::{self, IpcCommand};

pub fn run_tray_watcher(socket_path: &Path, interval_ms: u64) -> Result<()> {
    let sleep_dur = Duration::from_millis(interval_ms.max(100));
    let mut last_line = String::new();
    loop {
        let line = match ipc::send_command(socket_path, IpcCommand::Status) {
            Ok(resp) if resp.ok => {
                if let Some(st) = resp.status {
                    let icon = if st.state.is_active() { "🎙️" } else { "🔇" };
                    serde_json::json!({
                        "text": format!("{icon} {}", st.state.as_str()),
                        "tooltip": format!("profile={} lang={} injector={}", st.profile, st.lang, st.injector),
                        "class": st.state.as_str(),
                    })
                    .to_string()
                } else {
                    serde_json::json!({"text": "🔇 idle", "class": "idle"}).to_string()
                }
            }
            _ => serde_json::json!({"text": "🔇 offline", "class": "offline"}).to_string(),
        };
        if line != last_line {
            let mut out = io::stdout().lock();
            writeln!(out, "{line}")?;
            out.flush()?;
            last_line = line;
        }
        thread::sleep(sleep_dur);
    }
}

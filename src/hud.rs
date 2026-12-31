//! Optional floating/terminal pill HUD status subscriber (`--features hud`).
//!
//! Note: GNOME/Mutter does not implement `wlr-layer-shell`, so this subscriber
//! renders a minimal live ANSI status pill over the daemon's Unix socket IPC
//! without pulling in heavy windowing or C dependencies.

use std::io::{self, Write};
use std::path::Path;
use std::thread;
use std::time::Duration;

use anyhow::Result;

use crate::ipc::{self, IpcCommand};

pub fn run_hud(socket_path: &Path, interval_ms: u64) -> Result<()> {
    let sleep_dur = Duration::from_millis(interval_ms.max(100));
    let mut last_line = String::new();
    loop {
        let line = match ipc::send_command(socket_path, IpcCommand::Status) {
            Ok(resp) if resp.ok => {
                if let Some(st) = resp.status {
                    let icon = if st.state.is_active() { "🎙️" } else { "🔇" };
                    let queue = if st.queue_depth > 0 {
                        format!(" [q={}]", st.queue_depth)
                    } else {
                        String::new()
                    };
                    let partial = if st.partial.is_empty() {
                        String::new()
                    } else {
                        format!(" — {}", st.partial)
                    };
                    format!(
                        "{icon} {} {:04.1}s [{}/{}]{queue}{partial}",
                        st.state.as_str(),
                        st.elapsed_secs,
                        st.profile,
                        st.detected_lang.as_deref().unwrap_or(&st.lang),
                    )
                } else {
                    "🔇 idle".to_string()
                }
            }
            _ => "🔇 daemon offline".to_string(),
        };
        if line != last_line {
            let pad = last_line.len().saturating_sub(line.len());
            eprint!("\r{line}{}", " ".repeat(pad));
            let _ = io::stderr().flush();
            last_line = line;
        }
        thread::sleep(sleep_dur);
    }
}

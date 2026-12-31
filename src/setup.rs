use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use flate2::read::GzDecoder;

use crate::config::Config;

const HF_BASE_URL: &str = "https://huggingface.co/TelegramMessenger/TinyASR/resolve/main/models";

pub fn run_setup(
    pack: &str,
    target_dir: &Path,
    config_path: &Path,
    force: bool,
    dry_run: bool,
) -> Result<()> {
    let files = [
        (format!("{pack}.tzf.gz"), format!("{pack}.tzf")),
        ("silero_vad.onnx.gz".to_string(), "silero_vad.onnx".to_string()),
        ("tinypar.tpar.gz".to_string(), "tinypar.tpar".to_string()),
        ("tinylid.bin.gz".to_string(), "tinylid.bin".to_string()),
    ];

    println!("Models directory: {}", target_dir.display());
    println!("Config path:      {}", config_path.display());
    println!("Language pack:    {pack}");

    if dry_run {
        println!("\n[dry-run] Would perform:");
        println!("  mkdir -p {}", target_dir.display());
        for (gz_name, out_name) in &files {
            let out_path = target_dir.join(out_name);
            if out_path.exists() && !force {
                println!("  skip (already exists): {}", out_path.display());
            } else {
                println!(
                    "  download {HF_BASE_URL}/{gz_name} -> decompress to {}",
                    out_path.display()
                );
            }
        }
        if !config_path.exists() || force {
            println!("  write default config to {}", config_path.display());
        } else {
            println!("  keep existing config {}", config_path.display());
        }
        println!("\nRe-run with `tinyasr-dictate setup --pack {pack}` (without --dry-run) to execute.");
        return Ok(());
    }

    fs::create_dir_all(target_dir)
        .with_context(|| format!("failed to create {}", target_dir.display()))?;

    let agent = ureq::AgentBuilder::new()
        .timeout(Duration::from_secs(300))
        .build();

    for (gz_name, out_name) in &files {
        let out_path = target_dir.join(out_name);
        if out_path.exists() && !force {
            println!("  ok (exists): {}", out_path.display());
            continue;
        }
        let url = format!("{HF_BASE_URL}/{gz_name}");
        println!("  downloading {gz_name}...");
        let resp = match agent.get(&url).call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, _)) => {
                bail!("failed to download {url} (HTTP {code})");
            }
            Err(ureq::Error::Transport(e)) => {
                bail!("failed to download {url}: {e}");
            }
        };

        let tmp_path = out_path.with_extension("tmp");
        let mut decoder = GzDecoder::new(resp.into_reader());
        let file = File::create(&tmp_path)
            .with_context(|| format!("failed to create {}", tmp_path.display()))?;
        let mut writer = BufWriter::new(file);
        let mut buf = [0u8; 64 * 1024];
        let mut total: u64 = 0;
        loop {
            let n = decoder
                .read(&mut buf)
                .with_context(|| format!("failed to decompress {gz_name}"))?;
            if n == 0 {
                break;
            }
            writer.write_all(&buf[..n])?;
            total += n as u64;
        }
        writer.flush()?;
        drop(writer);
        fs::rename(&tmp_path, &out_path)
            .with_context(|| format!("failed to move {} -> {}", tmp_path.display(), out_path.display()))?;
        println!(
            "  saved {} ({:.1} MiB)",
            out_path.display(),
            total as f64 / (1024.0 * 1024.0)
        );
    }

    if !config_path.exists() || force {
        let mut cfg = Config::default();
        if let Some(local) = cfg.profiles.get_mut("local") {
            local.pack = Some(pack.to_string());
            local.model_dir = Some(target_dir.to_path_buf());
        }
        cfg.save(config_path)?;
        println!("  wrote config {}", config_path.display());
    } else {
        println!("  kept existing config {}", config_path.display());
    }

    println!("\nSetup complete! Run `tinyasr-dictate` to start dictating.");
    Ok(())
}

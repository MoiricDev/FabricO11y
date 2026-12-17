#![forbid(unsafe_code)]
//! `fabric-watchdog` — Independent Out-of-Band Liveness Probe (Invariant 6).
//!
//! Expects a `60s` heartbeat from the primary O11y pipeline and triggers an
//! out-of-band page (`exit 2`) within `180s` of silence, completely independent
//! of the primary alerting engine.

use clap::Parser;
use fabric_app::FabricApp;
use serde_json::json;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_HEARTBEAT_BYTES: usize = 4096;

#[derive(Debug, Parser)]
#[command(
    name = "fabric-watchdog",
    about = "Independent out-of-band liveness watchdog for FabricO11y (60s heartbeat / 180s page)",
    version
)]
struct WatchdogCli {
    /// Path to the primary pipeline's atomic heartbeat file containing a Unix-second timestamp.
    #[arg(long)]
    heartbeat_file: Option<PathBuf>,

    /// Explicit last heartbeat Unix second (deterministic testing override).
    #[arg(long)]
    last_heartbeat_s: Option<i64>,

    /// Explicit current Unix second (defaults to system UTC clock).
    #[arg(long)]
    now_s: Option<i64>,

    /// Observed ingest drop ratio in basis points (default 0).
    #[arg(long, default_value_t = 0)]
    ingest_drop_bps: u32,

    /// Emit machine-readable JSON output with 0 B stderr.
    #[arg(long)]
    json: bool,
}

fn read_safe_heartbeat_file(path: &Path) -> Result<Option<i64>, (&'static str, String, i32)> {
    let raw_s = path.to_string_lossy();
    if raw_s.is_empty() || raw_s.starts_with('-') {
        return Err((
            "wd-flag-smuggling",
            "invalid flag-like --heartbeat-file".into(),
            2,
        ));
    }
    let lmeta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(("wd-io-error", format!("stat heartbeat: {e}"), 1)),
    };
    let lft = lmeta.file_type();
    if lft.is_fifo()
        || lft.is_socket()
        || lft.is_symlink()
        || lft.is_dir()
        || lft.is_char_device()
        || lft.is_block_device()
    {
        return Err((
            "wd-unsafe-file",
            "refusing non-regular heartbeat file".into(),
            1,
        ));
    }
    let meta =
        fs::metadata(path).map_err(|e| ("wd-io-error", format!("stat heartbeat: {e}"), 1))?;
    if !meta.is_file() {
        return Err((
            "wd-unsafe-file",
            "refusing non-regular heartbeat target".into(),
            1,
        ));
    }
    let file =
        fs::File::open(path).map_err(|e| ("wd-io-error", format!("open heartbeat: {e}"), 1))?;
    let mut buf = Vec::new();
    file.take((MAX_HEARTBEAT_BYTES as u64) + 1)
        .read_to_end(&mut buf)
        .map_err(|e| ("wd-io-error", format!("read heartbeat: {e}"), 1))?;
    if buf.len() > MAX_HEARTBEAT_BYTES {
        return Err((
            "wd-file-too-large",
            "heartbeat file exceeds 4096 bytes".into(),
            2,
        ));
    }
    let text =
        String::from_utf8(buf).map_err(|_| ("wd-invalid-utf8", "non-UTF8 heartbeat".into(), 2))?;
    let parsed = text
        .trim()
        .parse::<i64>()
        .map_err(|_| ("wd-invalid-ts", "invalid integer timestamp".into(), 2))?;
    Ok(Some(parsed))
}

fn main() {
    let cli = WatchdogCli::parse();
    let now_s = cli.now_s.unwrap_or_else(|| {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64)
    });

    let last_hb = if let Some(hb) = cli.last_heartbeat_s {
        Some(hb)
    } else if let Some(path) = &cli.heartbeat_file {
        match read_safe_heartbeat_file(path) {
            Ok(v) => v,
            Err((code, msg, rc)) => {
                if cli.json {
                    let _ = serde_json::to_writer(
                        io::stdout().lock(),
                        &json!({ "ok": false, "error": { "code": code, "message": msg } }),
                    );
                    let _ = writeln!(io::stdout().lock());
                }
                std::process::exit(rc);
            }
        }
    } else {
        None
    };

    let status = FabricApp::evaluate_watchdog_liveness(last_hb, now_s, cli.ingest_drop_bps);
    if cli.json {
        let _ = serde_json::to_writer(io::stdout().lock(), &status);
        let _ = writeln!(io::stdout().lock());
    } else {
        let _ = writeln!(
            io::stdout().lock(),
            "WATCHDOG state={:?} silence_s={} ingest_drop_bps={} page={} reason={}",
            status.state,
            status.silence_s,
            status.ingest_drop_bps,
            status.should_page,
            status.reason
        );
    }

    if status.should_page {
        std::process::exit(2);
    }
}

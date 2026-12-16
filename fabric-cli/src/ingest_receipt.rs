//! `fabric ingest-receipt --input <path|-> [--output <path|->] [--json|--format json|ndjson|text]`
//! composable Unix-pipeable verifier and summary emitter for Signet receipts.

use super::OutputFormat;
use fabric_app::FabricApp;
use fabric_core::{CliEnvelope, MAX_RECEIPT_BYTES, sanitize_terminal_text};
use fabric_ports::PortError;
use fabric_store::now_unix_ms;
use serde::Serialize;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Input path or `-` to read Signet JSON, `SGNTSAT\0`, or `SGNTCOUN` bytes from stdin.
    #[arg(long, default_value = "-")]
    pub input: String,

    /// Output path or `-` to write structured summary output to stdout.
    #[arg(long, default_value = "-")]
    pub output: String,

    /// Output format override: json, ndjson, or text.
    #[arg(long)]
    pub format: Option<String>,
}

#[derive(Debug, Serialize)]
struct RejectedReceiptPayload {
    verified: bool,
    error: String,
}

fn read_bounded_bytes(input: &str) -> Result<Vec<u8>, String> {
    let limit = (MAX_RECEIPT_BYTES + 1) as u64;
    let mut buf = Vec::new();
    if input == "-" {
        io::stdin()
            .lock()
            .take(limit)
            .read_to_end(&mut buf)
            .map_err(|e| format!("failed reading stdin: {e}"))?;
    } else {
        let path = Path::new(input);
        let meta = std::fs::symlink_metadata(path)
            .map_err(|e| format!("failed inspecting input '{}': {e}", path.display()))?;
        if meta.file_type().is_symlink() {
            return Err(format!("refusing symlink input path '{}'", path.display()));
        }
        if !meta.file_type().is_file() {
            return Err(format!(
                "input path '{}' is not a regular file",
                path.display()
            ));
        }
        File::open(path)
            .map_err(|e| format!("failed opening input '{}': {e}", path.display()))?
            .take(limit)
            .read_to_end(&mut buf)
            .map_err(|e| format!("failed reading input '{}': {e}", path.display()))?;
    }
    Ok(buf)
}

fn write_output(output: &str, bytes: &[u8]) -> Result<(), String> {
    if output == "-" {
        let mut stdout = io::stdout().lock();
        stdout
            .write_all(bytes)
            .and_then(|()| stdout.flush())
            .map_err(|e| format!("failed writing stdout: {e}"))
    } else {
        std::fs::write(output, bytes).map_err(|e| format!("failed writing output '{output}': {e}"))
    }
}

pub fn run(args: &Args, default_format: OutputFormat) -> i32 {
    let mode = match args.format.as_deref() {
        Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
            "json" => "json",
            "ndjson" => "ndjson",
            "text" | "table" => "text",
            other => {
                eprintln!(
                    "fabric: unsupported --format '{}' (expected json, ndjson, or text)",
                    sanitize_terminal_text(other)
                );
                return 2;
            }
        },
        None => match default_format {
            OutputFormat::Json => "json",
            OutputFormat::Table => "text",
            OutputFormat::Arrow => {
                eprintln!(
                    "fabric: --arrow is not supported for `fabric ingest-receipt`; use --json, --format ndjson, or --table"
                );
                return 2;
            }
        },
    };

    let raw = match read_bounded_bytes(&args.input) {
        Ok(bytes) => bytes,
        Err(err) => {
            eprintln!("fabric: {}", sanitize_terminal_text(&err));
            return 1;
        }
    };

    match FabricApp::ingest_signet_receipt(&raw, None) {
        Ok((summary, _)) => {
            let rendered = match mode {
                "json" => {
                    let env = CliEnvelope::new(now_unix_ms(), "ingest-receipt", summary);
                    serde_json::to_string_pretty(&env).map(|mut s| {
                        s.push('\n');
                        s
                    })
                }
                "ndjson" => {
                    let env = CliEnvelope::new(now_unix_ms(), "ingest-receipt", summary);
                    serde_json::to_string(&env).map(|mut s| {
                        s.push('\n');
                        s
                    })
                }
                _ => Ok(format!(
                    "kind={} format={} verified={} verdict={} healthy={} sha256={}\n",
                    summary.kind,
                    summary.format,
                    summary.verified,
                    summary.verdict,
                    summary.healthy,
                    summary.receipt_sha256
                )),
            };
            match rendered
                .map_err(|e| e.to_string())
                .and_then(|s| write_output(&args.output, s.as_bytes()))
            {
                Ok(()) => 0,
                Err(err) => {
                    eprintln!("fabric: {}", sanitize_terminal_text(&err));
                    1
                }
            }
        }
        Err(PortError::VerificationFailed(reason)) | Err(PortError::InvalidInput(reason)) => {
            if mode == "json" || mode == "ndjson" {
                let env = CliEnvelope::new(
                    now_unix_ms(),
                    "ingest-receipt",
                    RejectedReceiptPayload {
                        verified: false,
                        error: reason.clone(),
                    },
                );
                let serialized = if mode == "json" {
                    serde_json::to_string_pretty(&env)
                } else {
                    serde_json::to_string(&env)
                };
                if let Ok(mut text) = serialized {
                    text.push('\n');
                    let _ = write_output(&args.output, text.as_bytes());
                }
            }
            eprintln!(
                "fabric: receipt verification rejected: {}",
                sanitize_terminal_text(&reason)
            );
            3
        }
        Err(other) => {
            eprintln!("fabric: {}", sanitize_terminal_text(&other.to_string()));
            1
        }
    }
}

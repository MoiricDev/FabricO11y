//! `fabric capabilities [--json|--format json|ndjson|text]` self-description command.

use super::ablation::GlobalFormatFlags;
use super::{OutputFormat, emit_json};
use fabric_app::{CapabilityDescriptor, FabricApp};
use fabric_core::sanitize_terminal_text;
use serde::Serialize;
use std::io::{self, Write};

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Output format override: json, ndjson, or text.
    #[arg(long)]
    pub format: Option<String>,
}

#[derive(Debug, Serialize)]
struct CapabilityEntry {
    id: &'static str,
    owner: &'static str,
    layer: &'static str,
    status: &'static str,
    api_surface: &'static str,
    cli_command: &'static str,
    input_formats: &'static [&'static str],
    output_formats: &'static [&'static str],
    complexity: &'static str,
}

impl From<&CapabilityDescriptor> for CapabilityEntry {
    fn from(d: &CapabilityDescriptor) -> Self {
        Self {
            id: d.id,
            owner: d.owner,
            layer: d.layer,
            status: d.status,
            api_surface: d.api_surface,
            cli_command: d.cli_command,
            input_formats: d.input_formats,
            output_formats: d.output_formats,
            complexity: d.complexity,
        }
    }
}

#[derive(Debug, Serialize)]
struct CapabilitiesPayload {
    count: usize,
    capabilities: Vec<CapabilityEntry>,
}

fn resolve_mode(
    explicit: Option<&str>,
    default_format: OutputFormat,
    global_flags: GlobalFormatFlags,
) -> Result<&'static str, String> {
    if global_flags.arrow {
        return Err(
            "--arrow is not supported for `fabric capabilities`; use --json, --format ndjson, or --table"
                .into(),
        );
    }
    match explicit {
        Some(raw) => {
            let mode = match raw.trim().to_ascii_lowercase().as_str() {
                "json" => "json",
                "ndjson" => "ndjson",
                "text" | "table" => "text",
                other => {
                    return Err(format!(
                        "unsupported --format '{other}' (expected json, ndjson, or text)"
                    ));
                }
            };
            if global_flags.json && mode != "json" {
                return Err(format!(
                    "conflicting format flags: --json cannot be combined with --format {}",
                    raw.trim()
                ));
            }
            if global_flags.table && mode != "text" {
                return Err(format!(
                    "conflicting format flags: --table cannot be combined with --format {}",
                    raw.trim()
                ));
            }
            Ok(mode)
        }
        None => match default_format {
            OutputFormat::Json => Ok("json"),
            OutputFormat::Table => Ok("text"),
            OutputFormat::Arrow => Err(
                "--arrow is not supported for `fabric capabilities`; use --json, --format ndjson, or --table"
                    .into(),
            ),
        },
    }
}

pub fn run(args: &Args, default_format: OutputFormat, global_flags: GlobalFormatFlags) -> i32 {
    let mode = match resolve_mode(args.format.as_deref(), default_format, global_flags) {
        Ok(m) => m,
        Err(err) => {
            eprintln!("fabric: {}", sanitize_terminal_text(&err));
            return 2;
        }
    };

    let entries: Vec<CapabilityEntry> = FabricApp::capabilities()
        .iter()
        .map(CapabilityEntry::from)
        .collect();

    let result = match mode {
        "json" => {
            let payload = CapabilitiesPayload {
                count: entries.len(),
                capabilities: entries,
            };
            emit_json("capabilities", &payload)
        }
        "ndjson" => {
            let mut stdout = io::stdout().lock();
            let mut write_res = Ok(());
            for entry in &entries {
                match serde_json::to_string(entry) {
                    Ok(line) => {
                        if let Err(e) = writeln!(stdout, "{line}") {
                            write_res = Err(e.to_string());
                            break;
                        }
                    }
                    Err(e) => {
                        write_res = Err(e.to_string());
                        break;
                    }
                }
            }
            write_res.and_then(|()| stdout.flush().map_err(|e| e.to_string()))
        }
        _ => {
            let mut stdout = io::stdout().lock();
            let mut write_res = writeln!(
                stdout,
                "{:<26} {:<8} {:<24} {:<44} FORMATS",
                "CAPABILITY", "LAYER", "CLI COMMAND", "API SURFACE"
            )
            .map_err(|e| e.to_string());
            if write_res.is_ok() {
                for entry in &entries {
                    if let Err(e) = writeln!(
                        stdout,
                        "{:<26} {:<8} {:<24} {:<44} in=[{}] out=[{}]",
                        entry.id,
                        entry.layer,
                        entry.cli_command,
                        entry.api_surface,
                        entry.input_formats.join(","),
                        entry.output_formats.join(",")
                    ) {
                        write_res = Err(e.to_string());
                        break;
                    }
                }
            }
            write_res.and_then(|()| stdout.flush().map_err(|e| e.to_string()))
        }
    };

    match result {
        Ok(()) => 0,
        Err(err) => {
            eprintln!("fabric: {}", sanitize_terminal_text(&err));
            1
        }
    }
}

//! `fabric capabilities [--json|--format json|ndjson|text]` self-description command.

use super::{OutputFormat, emit_json};
use fabric_app::{CapabilityDescriptor, FabricApp};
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

pub fn run(args: &Args, default_format: OutputFormat) -> Result<(), String> {
    let entries: Vec<CapabilityEntry> = FabricApp::capabilities()
        .iter()
        .map(CapabilityEntry::from)
        .collect();

    let mode = match args.format.as_deref() {
        Some(raw) => match raw.trim().to_ascii_lowercase().as_str() {
            "json" => "json",
            "ndjson" => "ndjson",
            "text" | "table" => "text",
            other => {
                return Err(format!(
                    "unsupported --format '{other}' (expected json, ndjson, or text)"
                ));
            }
        },
        None => match default_format {
            OutputFormat::Json => "json",
            OutputFormat::Table => "text",
            OutputFormat::Arrow => {
                return Err(
                    "--arrow is not supported for `fabric capabilities`; use --json, --format ndjson, or --table"
                        .into(),
                );
            }
        },
    };

    match mode {
        "json" => {
            let payload = CapabilitiesPayload {
                count: entries.len(),
                capabilities: entries,
            };
            emit_json("capabilities", &payload)
        }
        "ndjson" => {
            let mut stdout = io::stdout().lock();
            for entry in &entries {
                let line = serde_json::to_string(entry).map_err(|e| e.to_string())?;
                writeln!(stdout, "{line}").map_err(|e| e.to_string())?;
            }
            stdout.flush().map_err(|e| e.to_string())
        }
        _ => {
            let mut stdout = io::stdout().lock();
            writeln!(
                stdout,
                "{:<26} {:<8} {:<24} {:<44} FORMATS",
                "CAPABILITY", "LAYER", "CLI COMMAND", "API SURFACE"
            )
            .map_err(|e| e.to_string())?;
            for entry in &entries {
                writeln!(
                    stdout,
                    "{:<26} {:<8} {:<24} {:<44} in=[{}] out=[{}]",
                    entry.id,
                    entry.layer,
                    entry.cli_command,
                    entry.api_surface,
                    entry.input_formats.join(","),
                    entry.output_formats.join(",")
                )
                .map_err(|e| e.to_string())?;
            }
            stdout.flush().map_err(|e| e.to_string())
        }
    }
}

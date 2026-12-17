//! Composable stdin/stdout CLI subcommand for Wave 14 3-pipe edge appliance HUD
//! session projection (`fabric project-edge-hud`).

use super::OutputFormat;
use super::ablation::GlobalFormatFlags;
use fabric_app::{EdgeHudError, EdgeHudProjection, FabricApp, MAX_EDGE_HUD_INPUT_BYTES};
use fabric_core::{CliEnvelope, sanitize_terminal_text};
use fabric_store::now_unix_ms;
use rustix::fs::{Mode, OFlags, open};
use serde::Serialize;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Input path or `-` to read lossless JSON edge session telemetry from stdin.
    #[arg(long, default_value = "-")]
    pub input: String,

    /// Output path or `-` to write canonical JSON or compact HUD text to stdout.
    #[arg(long, default_value = "-")]
    pub output: String,

    /// Output format override: json, ndjson, hud, or text.
    #[arg(long)]
    pub format: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenderMode {
    Json,
    Ndjson,
    Hud,
}

#[derive(Debug, Serialize)]
struct ProjectSuccessPayload {
    ok: bool,
    projection: EdgeHudProjection,
}

#[derive(Debug, Serialize)]
struct DomainRejectedPayload {
    ok: bool,
    error_code: &'static str,
    error: String,
}

fn check_no_dangling_double_dash() -> Result<(), String> {
    if std::env::args_os().skip(1).any(|arg| arg == "--") {
        return Err("unexpected dangling '--' separator in `fabric project-edge-hud`".into());
    }
    Ok(())
}

fn validate_io_flags(input: &str, output: &str) -> Result<(), String> {
    let trimmed_in = input.trim();
    let trimmed_out = output.trim();
    if trimmed_in.is_empty() {
        return Err("--input must not be empty".into());
    }
    if trimmed_out.is_empty() {
        return Err("--output must not be empty".into());
    }
    if trimmed_in == "--" {
        return Err("--input must not be '--'".into());
    }
    if trimmed_out == "--" {
        return Err("--output must not be '--'".into());
    }
    if input != "-" && output != "-" && input == output {
        return Err("--input and --output must not reference the same path".into());
    }
    Ok(())
}

fn resolve_render_mode(
    explicit: Option<&str>,
    default_format: OutputFormat,
    global_flags: GlobalFormatFlags,
) -> Result<RenderMode, String> {
    if global_flags.arrow {
        return Err(
            "--arrow is not supported for `fabric project-edge-hud`; use --format json, ndjson, hud, or text"
                .into(),
        );
    }
    match explicit {
        Some(raw) => {
            let mode = match raw.trim().to_ascii_lowercase().as_str() {
                "json" => RenderMode::Json,
                "ndjson" => RenderMode::Ndjson,
                "hud" | "text" => RenderMode::Hud,
                other => {
                    return Err(format!(
                        "unsupported --format '{other}' (expected json, ndjson, hud, or text)"
                    ));
                }
            };
            if global_flags.json && mode != RenderMode::Json {
                return Err(format!(
                    "conflicting format flags: --json cannot be combined with --format {}",
                    raw.trim()
                ));
            }
            if global_flags.table && mode != RenderMode::Hud {
                return Err(format!(
                    "conflicting format flags: --table cannot be combined with --format {}",
                    raw.trim()
                ));
            }
            Ok(mode)
        }
        None => match default_format {
            OutputFormat::Json => Ok(RenderMode::Json),
            OutputFormat::Table => Ok(RenderMode::Hud),
            OutputFormat::Arrow => Err(
                "--arrow is not supported for `fabric project-edge-hud`; use --format json, ndjson, hud, or text"
                    .into(),
            ),
        },
    }
}

fn read_bounded_bytes(input: &str) -> Result<Vec<u8>, String> {
    let limit = (MAX_EDGE_HUD_INPUT_BYTES + 1) as u64;
    let mut buf = Vec::new();
    if input == "-" {
        io::stdin()
            .lock()
            .take(limit)
            .read_to_end(&mut buf)
            .map_err(|e| format!("failed reading stdin: {e}"))?;
    } else {
        let path = Path::new(input);
        let fd = open(
            path,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| format!("failed opening input '{}': {e}", path.display()))?;
        let file = File::from(fd);
        if !file
            .metadata()
            .map_err(|e| format!("failed inspecting input '{}': {e}", path.display()))?
            .is_file()
        {
            return Err(format!(
                "input path '{}' is not a regular file",
                path.display()
            ));
        }
        file.take(limit)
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
        let path = Path::new(output);
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            if meta.file_type().is_symlink() {
                return Err(format!("refusing symlink output path '{}'", path.display()));
            }
            if !meta.file_type().is_file() {
                return Err(format!(
                    "output path '{}' is not a regular file",
                    path.display()
                ));
            }
        }
        let fd = open(
            path,
            OFlags::WRONLY
                | OFlags::CREATE
                | OFlags::TRUNC
                | OFlags::NOFOLLOW
                | OFlags::NONBLOCK
                | OFlags::CLOEXEC,
            Mode::RUSR | Mode::WUSR | Mode::RGRP | Mode::ROTH,
        )
        .map_err(|e| format!("failed opening output '{}': {e}", path.display()))?;
        let mut file = File::from(fd);
        if !file
            .metadata()
            .map_err(|e| format!("failed inspecting output '{}': {e}", path.display()))?
            .is_file()
        {
            return Err(format!(
                "output path '{}' is not a regular file",
                path.display()
            ));
        }
        file.write_all(bytes)
            .and_then(|()| file.flush())
            .map_err(|e| format!("failed writing output '{}': {e}", path.display()))
    }
}

fn emit_domain_rejection(output: &str, mode: RenderMode, err: &EdgeHudError) -> i32 {
    let rendered = match mode {
        RenderMode::Json => {
            let env = CliEnvelope::new(
                now_unix_ms(),
                "project-edge-hud",
                DomainRejectedPayload {
                    ok: false,
                    error_code: err.code(),
                    error: err.message().to_owned(),
                },
            );
            serde_json::to_string_pretty(&env).map(|mut s| {
                s.push('\n');
                s
            })
        }
        RenderMode::Ndjson => {
            let env = CliEnvelope::new(
                now_unix_ms(),
                "project-edge-hud",
                DomainRejectedPayload {
                    ok: false,
                    error_code: err.code(),
                    error: err.message().to_owned(),
                },
            );
            serde_json::to_string(&env).map(|mut s| {
                s.push('\n');
                s
            })
        }
        RenderMode::Hud => Ok(format!(
            "ok=false error_code={} error={}\n",
            err.code(),
            sanitize_terminal_text(err.message())
        )),
    };
    match rendered
        .map_err(|e| e.to_string())
        .and_then(|text| write_output(output, text.as_bytes()))
    {
        Ok(()) => 3,
        Err(io_err) => {
            eprintln!("fabric: {}", sanitize_terminal_text(&io_err));
            1
        }
    }
}

pub fn run(args: &Args, default_format: OutputFormat, global_flags: GlobalFormatFlags) -> i32 {
    if let Err(err) = check_no_dangling_double_dash() {
        eprintln!("fabric: {}", sanitize_terminal_text(&err));
        return 2;
    }
    if let Err(err) = validate_io_flags(&args.input, &args.output) {
        eprintln!("fabric: {}", sanitize_terminal_text(&err));
        return 2;
    }
    let mode = match resolve_render_mode(args.format.as_deref(), default_format, global_flags) {
        Ok(m) => m,
        Err(err) => {
            eprintln!("fabric: {}", sanitize_terminal_text(&err));
            return 2;
        }
    };
    let raw = match read_bounded_bytes(&args.input) {
        Ok(bytes) => bytes,
        Err(err) => {
            eprintln!("fabric: {}", sanitize_terminal_text(&err));
            return 1;
        }
    };

    match FabricApp::project_edge_hud_json(&raw) {
        Ok(projection) => {
            let rendered = match mode {
                RenderMode::Json => {
                    let payload = ProjectSuccessPayload {
                        ok: true,
                        projection,
                    };
                    let env = CliEnvelope::new(now_unix_ms(), "project-edge-hud", payload);
                    serde_json::to_string_pretty(&env).map(|mut s| {
                        s.push('\n');
                        s
                    })
                }
                RenderMode::Ndjson => {
                    let payload = ProjectSuccessPayload {
                        ok: true,
                        projection,
                    };
                    let env = CliEnvelope::new(now_unix_ms(), "project-edge-hud", payload);
                    serde_json::to_string(&env).map(|mut s| {
                        s.push('\n');
                        s
                    })
                }
                RenderMode::Hud => Ok(projection.hud_text()),
            };
            match rendered
                .map_err(|e| e.to_string())
                .and_then(|text| write_output(&args.output, text.as_bytes()))
            {
                Ok(()) => 0,
                Err(err) => {
                    eprintln!("fabric: {}", sanitize_terminal_text(&err));
                    1
                }
            }
        }
        Err(err) if err.is_json_syntax_error() => {
            eprintln!("fabric: {}", sanitize_terminal_text(&err.to_string()));
            2
        }
        Err(err) => emit_domain_rejection(&args.output, mode, &err),
    }
}

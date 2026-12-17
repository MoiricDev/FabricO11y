//! Composable stdin/stdout CLI subcommand for Wave 15 Moiric promotion ratchet,
//! UI responsiveness evaluation, and empirical `MoE E_ext` escalation Pareto
//! ranking (`fabric evaluate-ratchet`).

use super::OutputFormat;
use super::ablation::GlobalFormatFlags;
use fabric_app::{FabricApp, MAX_MOIRIC_RATCHET_INPUT_BYTES, MoiricRatchetReport};
use fabric_core::{CliEnvelope, sanitize_terminal_text};
use fabric_store::now_unix_ms;
use rustix::fs::{Mode, OFlags, open};
use serde::Serialize;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

#[derive(Debug, clap::Args)]
pub struct Args {
    /// Input path or `-` to read lossless JSON ratchet request from stdin.
    #[arg(long, default_value = "-")]
    pub input: String,
    /// Output path or `-` to write canonical JSON, NDJSON, or compact text to stdout.
    #[arg(long, default_value = "-")]
    pub output: String,
    /// Output format override: json, ndjson, or text.
    #[arg(long)]
    pub format: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenderMode {
    Json,
    Ndjson,
    Text,
}

#[derive(Debug, Serialize)]
struct RatchetSuccessPayload {
    ok: bool,
    report: MoiricRatchetReport,
}

#[derive(Debug, Serialize)]
struct DomainRejectedPayload {
    ok: bool,
    error_code: &'static str,
    error: String,
}

enum InputReadFailure {
    Io(String),
    TooLarge(String),
}

fn validate_flags(args: &Args) -> Result<(), String> {
    if std::env::args_os().skip(1).any(|arg| arg == "--") {
        return Err("unexpected dangling '--' separator in `fabric evaluate-ratchet`".into());
    }
    let (tin, tout) = (args.input.trim(), args.output.trim());
    if tin.is_empty() || (tin != "-" && tin.starts_with('-')) {
        return Err("--input must be a valid path or '-' (dash-prefixed values rejected)".into());
    }
    if tout.is_empty() || (tout != "-" && tout.starts_with('-')) {
        return Err("--output must be a valid path or '-' (dash-prefixed values rejected)".into());
    }
    if args.input != "-" && args.output != "-" && args.input == args.output {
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
        return Err("--arrow is not supported for `fabric evaluate-ratchet`".into());
    }
    match explicit {
        Some(raw) => {
            let mode = match raw.trim().to_ascii_lowercase().as_str() {
                "json" => RenderMode::Json,
                "ndjson" => RenderMode::Ndjson,
                "text" => RenderMode::Text,
                other => {
                    return Err(format!(
                        "unsupported --format '{other}' (expected json, ndjson, or text)"
                    ));
                }
            };
            if global_flags.json && mode != RenderMode::Json {
                return Err(format!(
                    "conflicting format flags: --json with --format {}",
                    raw.trim()
                ));
            }
            if global_flags.table && mode != RenderMode::Text {
                return Err(format!(
                    "conflicting format flags: --table with --format {}",
                    raw.trim()
                ));
            }
            Ok(mode)
        }
        None => match default_format {
            OutputFormat::Json => Ok(RenderMode::Json),
            OutputFormat::Table => Ok(RenderMode::Text),
            OutputFormat::Arrow => {
                Err("--arrow is not supported for `fabric evaluate-ratchet`".into())
            }
        },
    }
}

fn reject_non_regular_preopen(path: &Path, role: &str, must_exist: bool) -> Result<(), String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            Err(format!("refusing symlink {role} path '{}'", path.display()))
        }
        Ok(meta) if !meta.file_type().is_file() => Err(format!(
            "refusing non-regular {role} path '{}' (FIFO/socket/dir rejected pre-open)",
            path.display()
        )),
        Ok(_) => Ok(()),
        Err(err) if !must_exist && err.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(err) => Err(format!(
            "failed inspecting {role} '{}': {err}",
            path.display()
        )),
    }
}

fn read_bounded_bytes(input: &str) -> Result<Vec<u8>, InputReadFailure> {
    let limit = (MAX_MOIRIC_RATCHET_INPUT_BYTES + 1) as u64;
    let mut buf = Vec::new();
    if input == "-" {
        io::stdin()
            .lock()
            .take(limit)
            .read_to_end(&mut buf)
            .map_err(|e| InputReadFailure::Io(format!("failed reading stdin: {e}")))?;
    } else {
        let path = Path::new(input);
        reject_non_regular_preopen(path, "input", true).map_err(InputReadFailure::Io)?;
        let fd = open(
            path,
            OFlags::RDONLY | OFlags::NONBLOCK | OFlags::NOFOLLOW | OFlags::CLOEXEC,
            Mode::empty(),
        )
        .map_err(|e| {
            InputReadFailure::Io(format!("failed opening input '{}': {e}", path.display()))
        })?;
        let file = File::from(fd);
        let meta = file.metadata().map_err(|e| {
            InputReadFailure::Io(format!("failed inspecting input '{}': {e}", path.display()))
        })?;
        if !meta.is_file() {
            return Err(InputReadFailure::Io(format!(
                "input path '{}' is not a regular file",
                path.display()
            )));
        }
        if meta.len() > MAX_MOIRIC_RATCHET_INPUT_BYTES as u64 {
            return Err(InputReadFailure::TooLarge(format!(
                "[input_too_large] input '{}' exceeds {} byte limit",
                path.display(),
                MAX_MOIRIC_RATCHET_INPUT_BYTES
            )));
        }
        file.take(limit).read_to_end(&mut buf).map_err(|e| {
            InputReadFailure::Io(format!("failed reading input '{}': {e}", path.display()))
        })?;
    }
    if buf.len() > MAX_MOIRIC_RATCHET_INPUT_BYTES {
        return Err(InputReadFailure::TooLarge(format!(
            "[input_too_large] input exceeds {} byte limit",
            MAX_MOIRIC_RATCHET_INPUT_BYTES
        )));
    }
    Ok(buf)
}

fn write_output(output: &str, bytes: &[u8]) -> Result<(), String> {
    if output == "-" {
        let mut stdout = io::stdout().lock();
        return stdout
            .write_all(bytes)
            .and_then(|()| stdout.flush())
            .map_err(|e| format!("failed writing stdout: {e}"));
    }
    let path = Path::new(output);
    reject_non_regular_preopen(path, "output", false)?;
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

fn encode_envelope<T: Serialize>(mode: RenderMode, payload: T) -> Result<String, String> {
    let env = CliEnvelope::new(now_unix_ms(), "evaluate-ratchet", payload);
    let mut s = if mode == RenderMode::Json {
        serde_json::to_string_pretty(&env)
    } else {
        serde_json::to_string(&env)
    }
    .map_err(|e| e.to_string())?;
    s.push('\n');
    Ok(s)
}

fn render_text(report: &MoiricRatchetReport) -> String {
    format!(
        "verdict={} deadband_bps={} ns_per_tok_bps={} dual_rail_uj_bps={} nll_delta_unats={} vram_free_mib={} vram_idle_mib={} ui_responsive={} winning_posture={} sha256={}\n",
        report.verdict.as_str(),
        report.deadband_bps,
        report.ns_per_tok.improvement_bps,
        report.dual_rail_uj_per_task.improvement_bps,
        report.eval_nll_delta_micro_nats,
        report.vram_free_serving_mib,
        report.vram_idle_parked_mib,
        report.ui_responsive,
        report.escalation_pareto.winning_posture.as_str(),
        report.report_sha256
    )
}

fn emit_structured_error(
    output: &str,
    mode: RenderMode,
    exit_code: i32,
    code: &'static str,
    message: &str,
) -> i32 {
    let rendered = match mode {
        RenderMode::Json | RenderMode::Ndjson => encode_envelope(
            mode,
            DomainRejectedPayload {
                ok: false,
                error_code: code,
                error: message.to_owned(),
            },
        ),
        RenderMode::Text => Ok(format!(
            "ok=false error_code={code} error={}\n",
            sanitize_terminal_text(message)
        )),
    };
    match rendered.and_then(|text| write_output(output, text.as_bytes())) {
        Ok(()) => exit_code,
        Err(io_err) => {
            eprintln!("fabric: {}", sanitize_terminal_text(&io_err));
            1
        }
    }
}

pub fn run(args: &Args, default_format: OutputFormat, global_flags: GlobalFormatFlags) -> i32 {
    if let Err(err) = validate_flags(args) {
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
        Err(InputReadFailure::TooLarge(err)) => {
            return match mode {
                RenderMode::Json | RenderMode::Ndjson => {
                    emit_structured_error(&args.output, mode, 2, "input_too_large", &err)
                }
                RenderMode::Text => {
                    eprintln!("fabric: {}", sanitize_terminal_text(&err));
                    2
                }
            };
        }
        Err(InputReadFailure::Io(err)) => {
            eprintln!("fabric: {}", sanitize_terminal_text(&err));
            return 1;
        }
    };

    match FabricApp::evaluate_moiric_ratchet_json(&raw) {
        Ok(report) => {
            let rendered = match mode {
                RenderMode::Json | RenderMode::Ndjson => {
                    encode_envelope(mode, RatchetSuccessPayload { ok: true, report })
                }
                RenderMode::Text => Ok(render_text(&report)),
            };
            match rendered.and_then(|text| write_output(&args.output, text.as_bytes())) {
                Ok(()) => 0,
                Err(err) => {
                    eprintln!("fabric: {}", sanitize_terminal_text(&err));
                    1
                }
            }
        }
        Err(err) if err.is_json_syntax_error() => match mode {
            RenderMode::Json | RenderMode::Ndjson => {
                emit_structured_error(&args.output, mode, 2, err.code(), err.message())
            }
            RenderMode::Text => {
                eprintln!("fabric: {}", sanitize_terminal_text(&err.to_string()));
                2
            }
        },
        Err(err) => emit_structured_error(&args.output, mode, 3, err.code(), err.message()),
    }
}

//! Composable stdin/stdout CLI subcommands for Wave 12 Non-Von-Neumann 4-rung
//! ablation record ingestion (`fabric ingest-ablation`) and pairwise hardware
//! interference matrix analysis (`fabric analyze-interference`).

use super::OutputFormat;
use fabric_app::{
    AblationError, FabricApp, InterferenceCoordinate, InterferenceMatrix, MAX_ABLATION_INPUT_BYTES,
    NormalizedAblationRecord,
};
use fabric_core::{CliEnvelope, sanitize_terminal_text};
use fabric_store::now_unix_ms;
use rustix::fs::{Mode, OFlags, open};
use serde::Serialize;
use std::fs::File;
use std::io::{self, Read, Write};
use std::path::Path;

#[derive(Debug, clap::Args)]
pub struct IngestArgs {
    /// Input path or `-` to read a JSON ablation record or array from stdin.
    #[arg(long, default_value = "-")]
    pub input: String,

    /// Output path or `-` to write structured output to stdout.
    #[arg(long, default_value = "-")]
    pub output: String,

    /// Output format override: json, ndjson, or text.
    #[arg(long)]
    pub format: Option<String>,
}

#[derive(Debug, clap::Args)]
pub struct AnalyzeArgs {
    /// Input path or `-` to read a JSON array of ablation records or request object from stdin.
    #[arg(long, default_value = "-")]
    pub input: String,

    /// Output path or `-` to write structured interference matrix output to stdout.
    #[arg(long, default_value = "-")]
    pub output: String,

    /// Output format override: json, ndjson, or text.
    #[arg(long)]
    pub format: Option<String>,

    /// Optional additive deadband override in basis points (0..=10000; default 50).
    #[arg(long)]
    pub additive_band_bps: Option<u32>,

    /// Analysis coordinate override: additive-ns (default), additive-raw-ns, throughput-tok-s, dual-rail-uj, or llc-load-misses.
    #[arg(long)]
    pub coordinate: Option<String>,

    /// Require live unpinned dual-rail NVML + RAPL silicon microjoules on all records.
    #[arg(long)]
    pub require_live_joules: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RenderMode {
    Json,
    Ndjson,
    Text,
}

#[derive(Debug, Serialize)]
struct IngestSuccessPayload {
    ok: bool,
    record_count: usize,
    records: Vec<NormalizedAblationRecord>,
}

#[derive(Debug, Serialize)]
struct AnalyzeSuccessPayload {
    ok: bool,
    matrix: InterferenceMatrix,
}

#[derive(Debug, Serialize)]
struct DomainRejectedPayload {
    ok: bool,
    error_code: &'static str,
    error: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GlobalFormatFlags {
    pub json: bool,
    pub table: bool,
    pub arrow: bool,
}

fn resolve_render_mode(
    command: &str,
    explicit: Option<&str>,
    default_format: OutputFormat,
    global_flags: GlobalFormatFlags,
) -> Result<RenderMode, String> {
    if global_flags.arrow {
        return Err(format!(
            "--arrow is not supported for `fabric {command}`; use --format json, ndjson, or text"
        ));
    }
    match explicit {
        Some(raw) => {
            let mode = match raw.trim().to_ascii_lowercase().as_str() {
                "json" => RenderMode::Json,
                "ndjson" => RenderMode::Ndjson,
                "text" | "table" => RenderMode::Text,
                other => {
                    return Err(format!(
                        "unsupported --format '{other}' (expected json, ndjson, or text)"
                    ));
                }
            };
            if global_flags.json && mode != RenderMode::Json {
                return Err(format!(
                    "conflicting format flags: --json cannot be combined with --format {}",
                    raw.trim()
                ));
            }
            if global_flags.table && mode != RenderMode::Text {
                return Err(format!(
                    "conflicting format flags: --table cannot be combined with --format {}",
                    raw.trim()
                ));
            }
            Ok(mode)
        }
        None => match default_format {
            OutputFormat::Json => Ok(RenderMode::Json),
            OutputFormat::Table => Ok(RenderMode::Text),
            OutputFormat::Arrow => Err(format!(
                "--arrow is not supported for `fabric {command}`; use --format json, ndjson, or text"
            )),
        },
    }
}

fn validate_io_flags(input: &str, output: &str) -> Result<(), String> {
    if input.trim().is_empty() {
        return Err("--input must not be empty".into());
    }
    if output.trim().is_empty() {
        return Err("--output must not be empty".into());
    }
    Ok(())
}

fn read_bounded_bytes(input: &str) -> Result<Vec<u8>, String> {
    let limit = (MAX_ABLATION_INPUT_BYTES + 1) as u64;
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
            OFlags::WRONLY | OFlags::CREATE | OFlags::TRUNC | OFlags::NOFOLLOW | OFlags::CLOEXEC,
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

fn emit_domain_rejection(
    command: &str,
    output: &str,
    mode: RenderMode,
    err: &AblationError,
) -> i32 {
    let rendered = match mode {
        RenderMode::Json => {
            let env = CliEnvelope::new(
                now_unix_ms(),
                command,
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
                command,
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
        RenderMode::Text => Ok(format!(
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

pub fn run_ingest(
    args: &IngestArgs,
    default_format: OutputFormat,
    global_flags: GlobalFormatFlags,
) -> i32 {
    if let Err(err) = validate_io_flags(&args.input, &args.output) {
        eprintln!("fabric: {}", sanitize_terminal_text(&err));
        return 2;
    }
    let mode = match resolve_render_mode(
        "ingest-ablation",
        args.format.as_deref(),
        default_format,
        global_flags,
    ) {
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

    match FabricApp::ingest_ablation_json(&raw) {
        Ok(records) => {
            let rendered = match mode {
                RenderMode::Json => {
                    let payload = IngestSuccessPayload {
                        ok: true,
                        record_count: records.len(),
                        records,
                    };
                    let env = CliEnvelope::new(now_unix_ms(), "ingest-ablation", payload);
                    serde_json::to_string_pretty(&env).map(|mut s| {
                        s.push('\n');
                        s
                    })
                }
                RenderMode::Ndjson => {
                    let payload = IngestSuccessPayload {
                        ok: true,
                        record_count: records.len(),
                        records,
                    };
                    let env = CliEnvelope::new(now_unix_ms(), "ingest-ablation", payload);
                    serde_json::to_string(&env).map(|mut s| {
                        s.push('\n');
                        s
                    })
                }
                RenderMode::Text => {
                    let mut out = String::new();
                    for rec in &records {
                        let pats = rec
                            .active_patterns
                            .iter()
                            .map(|p| p.code())
                            .collect::<Vec<_>>()
                            .join("+");
                        out.push_str(&format!(
                            "rung={} patterns=[{}] eff_micro_tok_s={} mj_micro={} yield_bps={} sha256={}\n",
                            rec.rung_id,
                            pats,
                            rec.effective_tok_s_micro,
                            rec.mj_per_verified_task_micro,
                            rec.verification_yield_bps,
                            rec.record_sha256
                        ));
                    }
                    Ok(out)
                }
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
        Err(err) => emit_domain_rejection("ingest-ablation", &args.output, mode, &err),
    }
}

pub fn run_analyze(
    args: &AnalyzeArgs,
    default_format: OutputFormat,
    global_flags: GlobalFormatFlags,
) -> i32 {
    if let Err(err) = validate_io_flags(&args.input, &args.output) {
        eprintln!("fabric: {}", sanitize_terminal_text(&err));
        return 2;
    }
    let mode = match resolve_render_mode(
        "analyze-interference",
        args.format.as_deref(),
        default_format,
        global_flags,
    ) {
        Ok(m) => m,
        Err(err) => {
            eprintln!("fabric: {}", sanitize_terminal_text(&err));
            return 2;
        }
    };
    let coordinate_override = match args.coordinate.as_deref() {
        Some(raw) => match raw.parse::<InterferenceCoordinate>() {
            Ok(coord) => Some(coord),
            Err(err) => {
                eprintln!(
                    "fabric: invalid --coordinate '{}': {}",
                    sanitize_terminal_text(raw),
                    err
                );
                return 2;
            }
        },
        None => None,
    };
    let raw = match read_bounded_bytes(&args.input) {
        Ok(bytes) => bytes,
        Err(err) => {
            eprintln!("fabric: {}", sanitize_terminal_text(&err));
            return 1;
        }
    };

    match FabricApp::analyze_interference_json_with_options(
        &raw,
        coordinate_override,
        args.additive_band_bps,
        args.require_live_joules,
    ) {
        Ok(matrix) => {
            let rendered = match mode {
                RenderMode::Json => {
                    let payload = AnalyzeSuccessPayload { ok: true, matrix };
                    let env = CliEnvelope::new(now_unix_ms(), "analyze-interference", payload);
                    serde_json::to_string_pretty(&env).map(|mut s| {
                        s.push('\n');
                        s
                    })
                }
                RenderMode::Ndjson => {
                    let payload = AnalyzeSuccessPayload { ok: true, matrix };
                    let env = CliEnvelope::new(now_unix_ms(), "analyze-interference", payload);
                    serde_json::to_string(&env).map(|mut s| {
                        s.push('\n');
                        s
                    })
                }
                RenderMode::Text => {
                    let mut out = format!(
                        "coordinate={} band_bps={} unpinned_power_verified={} pairs={} constructive={} destructive={} additive={} sha256={}\n",
                        matrix.coordinate.cli_name(),
                        matrix.additive_band_bps,
                        matrix.unpinned_power_verified,
                        matrix.pairs.len(),
                        matrix.constructive_pairs,
                        matrix.destructive_pairs,
                        matrix.additive_pairs,
                        matrix.matrix_sha256
                    );
                    for pair in &matrix.pairs {
                        out.push_str(&format!(
                            "  ({}, {}) overall={:?} delta_ab={} sigma_bps={:?} delta_log_bps={:?} constructive={} destructive={} additive={}\n",
                            pair.pattern_a.code(),
                            pair.pattern_b.code(),
                            pair.overall_classification,
                            pair.delta_ab,
                            pair.sigma_bps,
                            pair.delta_log_bps,
                            pair.constructive_metrics,
                            pair.destructive_metrics,
                            pair.additive_metrics
                        ));
                    }
                    Ok(out)
                }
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
        Err(err) => emit_domain_rejection("analyze-interference", &args.output, mode, &err),
    }
}

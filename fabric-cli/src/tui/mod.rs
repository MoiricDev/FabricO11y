#![forbid(unsafe_code)]
//! `fabric tui`: the live flight deck of an edge appliance.
//!
//! Without `--demo`, everything on screen was read from this host.

mod dashboard;
pub mod deck;
pub mod framebuffer;
mod interactive;
pub mod png_export;
pub mod source;
mod terminal;
pub mod theme;
mod widgets;

use clap::{Args as ClapArgs, ValueEnum};
use deck::{Focus, MIN_COLS, MIN_ROWS};
use fabric_app::{ChangeAnnotation, ChangeCategory, run_fault_injection_matrix};
use fabric_core::flight_deck::{
    FlightDeckSample, TelemetrySourcePort, demo_flight_deck_sample, project_flight_deck,
};
use fabric_store::ObservabilityBusStore;
use framebuffer::FrameBuffer;
use png_export::encode_framebuffer_png;
use serde_json::json;
use source::{LiveSource, SourcePaths};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Export size when there is no terminal to measure.
const EXPORT_SIZE: (usize, usize) = (160, 45);
const MAX_COLS: usize = 500;
const MAX_ROWS: usize = 200;
const COLLECTOR_SECTION: usize = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    Ansi,
    Json,
    Png,
}

#[derive(Debug, ClapArgs)]
pub struct Args {
    /// Run the live deck in this terminal. It follows the terminal's size.
    #[arg(long, conflicts_with_all = ["cols", "rows", "format", "output"])]
    pub interactive: bool,
    /// Show invented readings under a DEMO MODE badge instead of this host's.
    #[arg(long)]
    pub demo: bool,
    /// Open one section in detail: 1 silicon, 2 memory, 3 inference, 4 custody, 5 collector.
    #[arg(long, value_parser = clap::value_parser!(u8).range(1..=5))]
    pub section: Option<u8>,
    /// Format of a one-shot export.
    #[arg(long, value_enum, default_value = "ansi")]
    pub format: Format,
    /// Export width in columns. Defaults to this terminal, or 160 without one.
    #[arg(long, value_parser = size_parser(MIN_COLS, MAX_COLS))]
    pub cols: Option<usize>,
    /// Export height in rows. Defaults to this terminal, or 45 without one.
    #[arg(long, value_parser = size_parser(MIN_ROWS, MAX_ROWS))]
    pub rows: Option<usize>,
    /// Output path for the export (`-` or omitted writes to stdout).
    #[arg(long)]
    pub output: Option<PathBuf>,

    /// Validate a Dashboard-as-Code JSON file (`-` for stdin) against v1.0.0 invariants.
    #[arg(long)]
    pub validate_dashboard: Option<String>,

    /// Execute all 6 fault-injection acceptance tests (T-01..T-06) and write JSON receipt to path.
    #[arg(long)]
    pub run_fault_matrix: Option<PathBuf>,
}

fn size_parser(min: usize, max: usize) -> impl Fn(&str) -> Result<usize, String> + Clone {
    move |text| {
        text.parse()
            .ok()
            .filter(|size| (min..=max).contains(size))
            .ok_or_else(|| format!("expected a number from {min} to {max}"))
    }
}

/// Source behind `--demo`.
struct DemoSource;

impl TelemetrySourcePort for DemoSource {
    fn sample(&mut self) -> FlightDeckSample {
        demo_flight_deck_sample()
    }
}

/// Entrypoint for `fabric tui` returning deterministic process exit codes (`0`, `1`, `2`, `3`).
pub fn run(args: &Args, data_dir: Option<&Path>) -> i32 {
    if let Some(p) = &args.output
        && is_smuggled_flag(p.to_string_lossy().as_ref())
    {
        return emit_json_error("obs-flag-smuggling", "invalid flag-like --output path", 2);
    }
    if let Some(target) = &args.validate_dashboard {
        if is_smuggled_flag(target) {
            return emit_json_error("obs-flag-smuggling", "invalid flag-like input path", 2);
        }
        return dashboard::validate(target);
    }
    if let Some(receipt_path) = &args.run_fault_matrix {
        if is_smuggled_flag(receipt_path.to_string_lossy().as_ref()) {
            return emit_json_error("obs-flag-smuggling", "invalid flag-like receipt path", 2);
        }
        return run_fault_matrix(receipt_path);
    }

    let focus = Focus {
        section: args.section.map_or(0, |section| usize::from(section) - 1),
        open: args.section.is_some(),
        ..Focus::default()
    };
    let mut source: Box<dyn TelemetrySourcePort + Send> = if args.demo {
        Box::new(DemoSource)
    } else {
        let data_dir = data_dir.unwrap_or_else(|| Path::new(fabric_core::DEFAULT_DATA_DIR));
        Box::new(LiveSource::new(&SourcePaths::host(data_dir)))
    };
    if args.interactive {
        return interactive::run(source, focus);
    }
    if !args.demo {
        // Rates need two readings.
        source.sample();
        std::thread::sleep(Duration::from_secs(1));
    }
    export(args, &source.sample(), focus)
}

fn export(args: &Args, sample: &FlightDeckSample, focus: Focus) -> i32 {
    let view = project_flight_deck(sample);
    let (cols, rows) = terminal::size().unwrap_or(EXPORT_SIZE);
    let mut fb = FrameBuffer::new(
        args.cols.unwrap_or(cols.clamp(MIN_COLS, MAX_COLS)),
        args.rows.unwrap_or(rows.clamp(MIN_ROWS, MAX_ROWS)),
    );
    let payload = match args.format {
        Format::Json => {
            let envelope = json!({
                "schema_version": "fabric.cli.v1",
                "command": "tui",
                "ok": true,
                "data": { "demo": sample.demo, "sample": sample, "view": view },
            });
            match serde_json::to_vec_pretty(&envelope) {
                Ok(bytes) => bytes,
                Err(_) => return 1,
            }
        }
        Format::Ansi => {
            deck::render(&mut fb, &view, focus);
            format!("{}\r\n", fb.to_ansi()).into_bytes()
        }
        Format::Png => {
            deck::render(&mut fb, &view, focus);
            encode_framebuffer_png(&fb)
        }
    };
    write_output(args.output.as_deref(), &payload)
}

fn run_fault_matrix(receipt_path: &Path) -> i32 {
    let mut report = run_fault_injection_matrix();
    // Exercise real persistent ObservabilityBusStore + FrameBuffer for T-05/T-06.
    // The scratch store is deleted afterwards, so it is never the data directory.
    let root = receipt_path
        .parent()
        .unwrap_or_else(|| Path::new(""))
        .join(".bus_verify");
    let store = ObservabilityBusStore::new(&root);
    let hb_ok = store.write_heartbeat_s(1_000).is_ok()
        && store.read_heartbeat_s().ok().flatten() == Some(1_000);
    let ann = ChangeAnnotation {
        event_id: "01941234-5678-7006-8abc-012345678906".into(),
        timestamp_utc: "2026-12-17T17:39:55Z".into(),
        timestamp_unix_s: 1_797_527_995,
        category: ChangeCategory::Flag,
        env: "prod".into(),
        service: "inference-gw".into(),
        actor: "fault-injector".into(),
        artifact_ref: "flag-canary-99".into(),
        summary: "Synthetic fault-injection flag flip for T-06".into(),
    };
    let bus_ok = store.append_annotation(&ann).is_ok()
        && store.load_bus().is_ok_and(|b| {
            b.query(
                1_797_527_100,
                1_797_528_000,
                Some("prod"),
                Some("inference-gw"),
            )
            .iter()
            .any(|e| e.artifact_ref == "flag-canary-99")
        });
    let mut fb = FrameBuffer::new(EXPORT_SIZE.0, EXPORT_SIZE.1);
    let mut sample = demo_flight_deck_sample();
    sample.collector.changes.push(ann);
    let focus = Focus {
        section: COLLECTOR_SECTION,
        open: true,
        ..Focus::default()
    };
    deck::render(&mut fb, &project_flight_deck(&sample), focus);
    let rendered_marker = fb.to_ansi().contains("flag-canary-99");
    if !hb_ok || !bus_ok || !rendered_marker {
        report.all_passed = false;
    }
    let _ = fs::remove_dir_all(&root);

    let payload = match serde_json::to_vec_pretty(&report) {
        Ok(b) => b,
        Err(_) => return 1,
    };
    if let Some(parent) = receipt_path.parent()
        && !parent.as_os_str().is_empty()
        && fs::create_dir_all(parent).is_err()
    {
        return 1;
    }
    if fs::write(receipt_path, &payload).is_err() {
        return 1;
    }
    let _ = io::stdout().write_all(&payload);
    let _ = writeln!(io::stdout().lock());
    if report.all_passed { 0 } else { 3 }
}

fn is_smuggled_flag(val: &str) -> bool {
    val.is_empty() || (val != "-" && val.starts_with('-'))
}

fn write_output(path: Option<&Path>, bytes: &[u8]) -> i32 {
    match path {
        Some(p) if p != Path::new("-") => {
            if let Some(parent) = p.parent().filter(|p| !p.as_os_str().is_empty())
                && fs::create_dir_all(parent).is_err()
            {
                return 1;
            }
            i32::from(fs::write(p, bytes).is_err())
        }
        _ => i32::from(io::stdout().lock().write_all(bytes).is_err()),
    }
}

fn emit_json_error(code: &str, message: &str, exit_code: i32) -> i32 {
    let err = json!({
        "schema_version": "fabric.cli.v1",
        "command": "tui",
        "ok": false,
        "error": { "code": code, "message": message }
    });
    let _ = serde_json::to_writer(io::stdout().lock(), &err);
    let _ = writeln!(io::stdout().lock());
    exit_code
}

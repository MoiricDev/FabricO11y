#![forbid(unsafe_code)]
//! `fabric flight-deck`: the live flight deck of an edge appliance.
//!
//! Without `--demo`, everything on screen was read from this host.

pub mod deck;
pub mod framebuffer;
mod interactive;
pub mod source;
mod terminal;
pub mod theme;
mod widgets;

use clap::{Args as ClapArgs, ValueEnum};
use deck::{Focus, MIN_COLS, MIN_ROWS};
use fabric_core::flight_deck::{
    FlightDeckSample, TelemetrySourcePort, demo_flight_deck_sample, project_flight_deck,
};
use framebuffer::FrameBuffer;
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum Format {
    Ansi,
    Json,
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

/// Entrypoint for `fabric flight-deck` returning deterministic process exit codes (`0`, `1`, `2`).
pub fn run(args: &Args, data_dir: Option<&Path>) -> i32 {
    if let Some(p) = &args.output
        && is_smuggled_flag(p.to_string_lossy().as_ref())
    {
        return emit_json_error("obs-flag-smuggling", "invalid flag-like --output path", 2);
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
                "command": "flight-deck",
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
    };
    write_output(args.output.as_deref(), &payload)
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
        "command": "flight-deck",
        "ok": false,
        "error": { "code": code, "message": message }
    });
    let _ = serde_json::to_writer(io::stdout().lock(), &err);
    let _ = writeln!(io::stdout().lock());
    exit_code
}

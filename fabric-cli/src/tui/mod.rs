#![forbid(unsafe_code)]
//! `fabric tui`: a planet of servers at a glance, then three tiers of panels behind it.

mod ask;
mod canvas;
mod console;
mod deck;
pub mod framebuffer;
pub mod interactive;
mod keys;
pub mod live;
mod model_page;
mod models;
mod motion;
mod planet;
pub mod png_export;
pub mod render_t0;
pub mod render_t1;
pub mod render_t2;
mod render_t2_views;
pub mod theme;
mod world;

use clap::Args as ClapArgs;
use fabric_app::{
    ChangeAnnotation, ChangeCategory, FabricApp, MAX_OBSERVABILITY_INPUT_BYTES, Perspective,
    demo_observability_snapshot, run_fault_injection_matrix,
};
use fabric_core::StorageLayout;
use fabric_store::{ObservabilityBusStore, now_unix_ms};
use framebuffer::FrameBuffer;
use interactive::View;
use live::TuiSource;
use model_page::{Models, render_model};
use planet::{Stage, render_planet};
use png_export::encode_framebuffer_png;
use render_t0::render_tier0;
use render_t1::render_tier1;
use render_t2::{DrilldownKind, render_tier2};
use serde_json::json;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};
use world::Gardener;

#[derive(Debug, ClapArgs)]
pub struct Args {
    /// Panel tier: 0 (System Vital Signs), 1 (Perspective), or 2 (Diagnostic). Omit it for the
    /// home view, where every server on the planet is a part of this machine.
    #[arg(long)]
    pub tier: Option<u8>,
    /// Open the page of the running model, built from the facets its runtime describes.
    #[arg(long, conflicts_with = "tier")]
    pub model: bool,
    /// Tier 1 perspective: reliability, ai-ml, platform, infra, or o11y.
    #[arg(long, default_value = "reliability")]
    pub perspective: String,
    /// Tier 2 drilldown: trace, ai-trajectory, host-gpu, or release-diff.
    #[arg(long, default_value = "trace")]
    pub drilldown: String,
    /// Output format: ansi, json, or png.
    #[arg(long, default_value = "ansi")]
    pub format: String,
    /// Viewport width in terminal columns (default 160).
    #[arg(long, default_value_t = 160)]
    pub cols: usize,
    /// Viewport height in terminal rows (default 45; zero scroll for Tier 0).
    #[arg(long, default_value_t = 45)]
    pub rows: usize,
    /// Selected perspective row index (0..=4) in Tier 0.
    #[arg(long, default_value_t = 0)]
    pub selected_row: usize,
    /// Output path for ansi/json/png (`-` or omitted writes to stdout).
    #[arg(long)]
    pub output: Option<PathBuf>,

    /// Validate a Dashboard-as-Code JSON file (`-` for stdin) against v1.0.0 invariants.
    #[arg(long)]
    pub validate_dashboard: Option<String>,

    /// Execute all 6 fault-injection acceptance tests (T-01..T-06) and write JSON receipt to path.
    #[arg(long)]
    pub run_fault_matrix: Option<PathBuf>,

    /// Run live interactive raw-mode keyboard TUI loop (auto-detects terminal dimensions).
    #[arg(long, default_value_t = false)]
    pub interactive: bool,

    /// Render fixed illustrative data, labelled DEMO DATA, instead of this host's telemetry.
    #[arg(long, default_value_t = false)]
    pub demo: bool,
}

/// Entrypoint for `fabric tui` returning deterministic process exit codes (`0`, `1`, `2`, `3`).
///
/// `storage` resolves the configured storage layout and temporary directory; it is called only
/// when live telemetry is rendered.
pub fn run(
    args: &Args,
    data_dir: Option<&Path>,
    storage: impl FnOnce() -> Result<(StorageLayout, PathBuf), String>,
) -> i32 {
    if let Some(p) = &args.output
        && is_smuggled_flag(p.to_string_lossy().as_ref())
    {
        return emit_json_error("obs-flag-smuggling", "invalid flag-like --output path", 2);
    }
    if let Some(target) = &args.validate_dashboard {
        if is_smuggled_flag(target) {
            return emit_json_error("obs-flag-smuggling", "invalid flag-like input path", 2);
        }
        return run_validate_dashboard(target);
    }
    if let Some(receipt_path) = &args.run_fault_matrix {
        if is_smuggled_flag(receipt_path.to_string_lossy().as_ref()) {
            return emit_json_error("obs-flag-smuggling", "invalid flag-like receipt path", 2);
        }
        return run_fault_matrix(receipt_path, data_dir);
    }

    if args.tier.is_some_and(|tier| tier > 2) {
        return emit_json_error("obs-invalid-tier", "tier must be 0, 1, or 2", 2);
    }
    let Some(perspective) = Perspective::parse(&args.perspective) else {
        return emit_json_error("obs-invalid-perspective", "unknown perspective", 2);
    };
    let Some(drilldown) = DrilldownKind::parse(&args.drilldown) else {
        return emit_json_error("obs-invalid-drilldown", "unknown drilldown", 2);
    };

    let cols = args.cols.clamp(80, 240);
    let rows = args.rows.clamp(30, 120);

    let mut source = if args.demo {
        TuiSource::Demo
    } else {
        TuiSource::host(storage())
    };

    if args.interactive {
        return interactive::run_interactive(
            args.model
                .then_some(View::Model)
                .or(args.tier.map(View::Tier)),
            perspective,
            drilldown,
            args.selected_row.min(4),
            cols,
            rows,
            &mut source,
        );
    }

    match args.format.as_str() {
        "json" => {
            let snap = source.load();
            let envelope = json!({
                "schema_version": "fabric.cli.v1",
                "command": "tui",
                "ok": true,
                "data": {
                    "tier": args.tier.unwrap_or(0),
                    "perspective": perspective.as_str(),
                    "drilldown": args.drilldown,
                    "cols": cols,
                    "rows": rows,
                    "snapshot": snap,
                }
            });
            let payload = match serde_json::to_vec_pretty(&envelope) {
                Ok(b) => b,
                Err(_) => return 1,
            };
            write_output(args.output.as_deref(), &payload)
        }
        "ansi" | "png" => {
            let mut fb = FrameBuffer::new(cols, rows);
            match args.tier {
                None if args.model => {
                    let world = source.load_world();
                    let mut models = Models::default();
                    models.observe(world.models.clone(), now_unix_ms());
                    render_model(&mut fb, &world, &models);
                }
                None => {
                    let world = source.load_world();
                    render_planet(&mut fb, &world, Gardener::glance(&world), &Stage::default());
                }
                Some(0) => render_tier0(&mut fb, &source.load(), args.selected_row.min(4)),
                Some(1) => render_tier1(&mut fb, &source.load(), perspective),
                Some(_) => render_tier2(&mut fb, &source.load(), drilldown),
            }
            if args.format == "png" {
                write_output(args.output.as_deref(), &encode_framebuffer_png(&fb))
            } else {
                write_output(args.output.as_deref(), fb.to_ansi().as_bytes())
            }
        }
        _ => emit_json_error("obs-invalid-format", "format must be ansi, json, or png", 2),
    }
}

fn run_validate_dashboard(input: &str) -> i32 {
    let raw = match read_bounded_input(input, MAX_OBSERVABILITY_INPUT_BYTES) {
        Ok(bytes) => bytes,
        Err((code, msg, exit_code)) => return emit_json_error(code, &msg, exit_code),
    };

    match FabricApp::validate_dashboard_spec_json(&raw) {
        Ok(spec) => {
            let out = json!({
                "schema_version": "fabric.cli.v1",
                "command": "tui",
                "ok": true,
                "data": {
                    "validated": true,
                    "dashboard_id": spec.id,
                    "tier": spec.tier.as_u8(),
                    "panel_count": spec.panels.len(),
                    "annotations_enabled": spec.annotations_enabled,
                }
            });
            let _ = serde_json::to_writer_pretty(io::stdout().lock(), &out);
            let _ = writeln!(io::stdout().lock());
            0
        }
        Err(err) => {
            let exit_code = if err.is_syntax() { 2 } else { 3 };
            emit_json_error(err.code(), err.message(), exit_code)
        }
    }
}

fn run_fault_matrix(receipt_path: &Path, data_dir: Option<&Path>) -> i32 {
    let mut report = run_fault_injection_matrix();
    // Exercise real persistent ObservabilityBusStore + FrameBuffer for T-05/T-06.
    let store_root = data_dir.map(PathBuf::from).or_else(|| {
        receipt_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.join(".bus_verify"))
    });
    if let Some(root) = store_root {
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
        let mut fb = FrameBuffer::new(160, 45);
        let mut snap = demo_observability_snapshot();
        snap.annotations.push(ann);
        render_tier0(&mut fb, &snap, 0);
        let rendered_marker = fb.to_ansi().contains("flag-canary-99");
        if !hb_ok || !bus_ok || !rendered_marker {
            report.all_passed = false;
        }
        let _ = fs::remove_dir_all(&root);
    }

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

fn is_unsafe_file_type(ft: fs::FileType) -> bool {
    ft.is_fifo()
        || ft.is_socket()
        || ft.is_char_device()
        || ft.is_block_device()
        || ft.is_symlink()
        || ft.is_dir()
}

fn read_bounded_input(
    input: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, (&'static str, String, i32)> {
    if is_smuggled_flag(input) {
        return Err((
            "obs-flag-smuggling",
            "invalid flag-like input path".into(),
            2,
        ));
    }
    if input == "-" {
        let mut buf = Vec::new();
        io::stdin()
            .take((max_bytes as u64).saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| ("obs-io-error", format!("read stdin: {e}"), 1))?;
        if buf.len() > max_bytes {
            return Err((
                "obs-input-too-large",
                format!("stdin exceeds {max_bytes} bytes"),
                2,
            ));
        }
        return Ok(buf);
    }
    let path = Path::new(input);
    let lmeta =
        fs::symlink_metadata(path).map_err(|e| ("obs-io-error", format!("stat: {e}"), 1))?;
    if is_unsafe_file_type(lmeta.file_type()) {
        return Err((
            "obs-unsafe-input-file",
            "refusing non-regular file".into(),
            1,
        ));
    }
    let meta = fs::metadata(path).map_err(|e| ("obs-io-error", format!("stat: {e}"), 1))?;
    if !meta.is_file() || is_unsafe_file_type(meta.file_type()) {
        return Err((
            "obs-unsafe-input-file",
            "refusing non-regular target".into(),
            1,
        ));
    }
    let file = fs::File::open(path).map_err(|e| ("obs-io-error", format!("open: {e}"), 1))?;
    let mut buf = Vec::new();
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| ("obs-io-error", format!("read: {e}"), 1))?;
    if buf.len() > max_bytes {
        return Err((
            "obs-input-too-large",
            format!("file exceeds {max_bytes} bytes"),
            2,
        ));
    }
    Ok(buf)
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

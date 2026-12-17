#![forbid(unsafe_code)]
//! Safe-Rust interactive raw-mode keyboard loop for `fabric tui --interactive`.

use super::framebuffer::FrameBuffer;
use super::render_t0::render_tier0;
use super::render_t1::render_tier1;
use super::render_t2::{DrilldownKind, render_tier2};
use fabric_app::{ObservabilitySnapshot, Perspective, demo_observability_snapshot};
use fabric_store::ObservabilityBusStore;
use std::io::{self, Read, Write};
use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

struct RawTtyGuard {
    saved_stty: Option<String>,
}

impl RawTtyGuard {
    fn enter() -> Self {
        let saved = Command::new("stty")
            .arg("-g")
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .filter(|s| !s.is_empty());
        let _ = Command::new("stty")
            .args(["raw", "-echo", "min", "0", "time", "1"])
            .status();
        let mut out = io::stdout();
        let _ = write!(out, "\x1b[?1049h\x1b[?25l\x1b[2J\x1b[H");
        let _ = out.flush();
        Self { saved_stty: saved }
    }
}

impl Drop for RawTtyGuard {
    fn drop(&mut self) {
        let mut out = io::stdout();
        let _ = write!(out, "\x1b[0m\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
        if let Some(ref mode) = self.saved_stty {
            let _ = Command::new("stty").arg(mode).status();
        } else {
            let _ = Command::new("stty").arg("sane").status();
        }
    }
}

fn query_tty_size(fallback_cols: usize, fallback_rows: usize) -> (usize, usize) {
    if let Ok(out) = Command::new("stty").arg("size").output()
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        let mut parts = text.split_whitespace();
        if let (Some(r), Some(c)) = (parts.next(), parts.next())
            && let (Ok(rows), Ok(cols)) = (r.parse::<usize>(), c.parse::<usize>())
            && cols >= 80
            && rows >= 24
        {
            return (cols.clamp(80, 240), rows.clamp(30, 120));
        }
    }
    (fallback_cols.clamp(80, 240), fallback_rows.clamp(30, 120))
}

pub(super) fn load_snapshot(data_dir: Option<&Path>) -> ObservabilitySnapshot {
    let mut snap = demo_observability_snapshot();
    if let Some(dir) = data_dir
        && let Ok(bus) = ObservabilityBusStore::new(dir).load_bus()
    {
        for ann in bus.all() {
            if !snap.annotations.iter().any(|e| e.event_id == ann.event_id) {
                snap.annotations.push(ann.clone());
            }
        }
    }
    snap
}

fn perspective_for_row(row: usize) -> Perspective {
    match row {
        0 => Perspective::Reliability,
        1 => Perspective::AiMl,
        2 => Perspective::Platform,
        3 => Perspective::Infra,
        _ => Perspective::Observability,
    }
}

fn drilldown_for_perspective(p: Perspective) -> DrilldownKind {
    match p {
        Perspective::Reliability | Perspective::Observability => DrilldownKind::Trace,
        Perspective::AiMl => DrilldownKind::AiTrajectory,
        Perspective::Infra => DrilldownKind::HostGpu,
        Perspective::Platform => DrilldownKind::ReleaseDiff,
    }
}

/// Runs the live interactive raw-mode 3-tier TUI until `q` or `Ctrl-C`.
pub fn run_interactive(
    initial_tier: u8,
    initial_perspective: Perspective,
    initial_drilldown: DrilldownKind,
    initial_row: usize,
    fallback_cols: usize,
    fallback_rows: usize,
    data_dir: Option<&Path>,
) -> i32 {
    let _guard = RawTtyGuard::enter();
    let mut tier = initial_tier.min(2);
    let mut perspective = initial_perspective;
    let mut drilldown = initial_drilldown;
    let mut selected_row = initial_row.min(4);
    let mut dirty = true;
    let mut last_refresh = Instant::now();
    let mut snap = load_snapshot(data_dir);
    let mut stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut key_buf = [0u8; 8];

    loop {
        if last_refresh.elapsed() >= Duration::from_secs(2) {
            snap = load_snapshot(data_dir);
            last_refresh = Instant::now();
            dirty = true;
        }
        if dirty {
            let (cols, rows) = query_tty_size(fallback_cols, fallback_rows);
            let mut fb = FrameBuffer::new(cols, rows);
            match tier {
                0 => render_tier0(&mut fb, &snap, selected_row),
                1 => render_tier1(&mut fb, &snap, perspective),
                _ => render_tier2(&mut fb, &snap, drilldown),
            }
            let _ = write!(stdout, "\x1b[H{}", fb.to_ansi());
            let _ = stdout.flush();
            dirty = false;
        }

        match stdin.read(&mut key_buf) {
            Ok(0) => continue,
            Ok(n) => {
                let bytes = &key_buf[..n];
                match bytes {
                    [b'q'] | [b'Q'] | [3] => return 0,
                    [b'0'] | [0x7f] | [0x08] | [b'b'] | [b'B'] => {
                        tier = if bytes == b"0" {
                            0
                        } else {
                            tier.saturating_sub(1)
                        };
                        dirty = true;
                    }
                    [0x1b] => {
                        tier = tier.saturating_sub(1);
                        dirty = true;
                    }
                    [0x1b, b'[', b'B'] | [b'j'] | [b'J'] => {
                        selected_row = (selected_row + 1) % 5;
                        dirty = true;
                    }
                    [0x1b, b'[', b'A'] | [b'k'] | [b'K'] => {
                        selected_row = if selected_row == 0 {
                            4
                        } else {
                            selected_row - 1
                        };
                        dirty = true;
                    }
                    [b'\r'] | [b'\n'] => {
                        if tier == 0 {
                            perspective = perspective_for_row(selected_row);
                            tier = 1;
                        } else if tier == 1 {
                            drilldown = drilldown_for_perspective(perspective);
                            tier = 2;
                        }
                        dirty = true;
                    }
                    [b'1'] => {
                        selected_row = 0;
                        perspective = Perspective::Reliability;
                        tier = 1;
                        dirty = true;
                    }
                    [b'2'] => {
                        selected_row = 1;
                        perspective = Perspective::AiMl;
                        tier = 1;
                        dirty = true;
                    }
                    [b'3'] => {
                        selected_row = 2;
                        perspective = Perspective::Platform;
                        tier = 1;
                        dirty = true;
                    }
                    [b'4'] => {
                        selected_row = 3;
                        perspective = Perspective::Infra;
                        tier = 1;
                        dirty = true;
                    }
                    [b'5'] => {
                        selected_row = 4;
                        perspective = Perspective::Observability;
                        tier = 1;
                        dirty = true;
                    }
                    [b't'] | [b'T'] => {
                        drilldown = DrilldownKind::Trace;
                        tier = 2;
                        dirty = true;
                    }
                    [b'a'] | [b'A'] => {
                        drilldown = DrilldownKind::AiTrajectory;
                        tier = 2;
                        dirty = true;
                    }
                    [b'h'] | [b'H'] => {
                        drilldown = DrilldownKind::HostGpu;
                        tier = 2;
                        dirty = true;
                    }
                    [b'd'] | [b'D'] => {
                        drilldown = DrilldownKind::ReleaseDiff;
                        tier = 2;
                        dirty = true;
                    }
                    [b'r'] | [b'R'] => {
                        snap = load_snapshot(data_dir);
                        last_refresh = Instant::now();
                        dirty = true;
                    }
                    _ => {}
                }
            }
            Err(_) => return 0,
        }
    }
}

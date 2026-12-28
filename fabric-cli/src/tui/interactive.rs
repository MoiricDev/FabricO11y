#![forbid(unsafe_code)]
//! Safe-Rust interactive raw-mode keyboard loop for `fabric tui --interactive`.

use super::framebuffer::FrameBuffer;
use super::live::TuiSource;
use super::planet::render_planet;
use super::render_t0::render_tier0;
use super::render_t1::render_tier1;
use super::render_t2::{DrilldownKind, render_tier2};
use super::world::{Gardener, Mood, World};
use fabric_app::Perspective;
use fabric_core::ObservabilitySnapshot;
use std::io::{self, Read, Write};
use std::process::Command;
use std::time::{Duration, Instant};

/// How long one keyboard read waits, in tenths of a second. Keys still arrive at once; this only
/// sets how often an idle screen wakes up.
const READ_WAIT_DECISECONDS: &str = "10";
const REFRESH: Duration = Duration::from_secs(2);
/// Refresh while the terminal says another window has the focus.
const REFRESH_UNFOCUSED: Duration = Duration::from_secs(10);

/// The view on screen. Going back leads home.
#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Home,
    Tier(u8),
}

impl View {
    const fn back(self) -> Self {
        match self {
            Self::Home | Self::Tier(0) => Self::Home,
            Self::Tier(tier) => Self::Tier(tier - 1),
        }
    }
}

/// The data behind the view on screen, so the home view never loads the panels.
enum Loaded {
    World(World, Mood),
    Panels(Box<ObservabilitySnapshot>),
}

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
            .args(["raw", "-echo", "min", "0", "time", READ_WAIT_DECISECONDS])
            .status();
        let mut out = io::stdout();
        let _ = write!(out, "\x1b[?1049h\x1b[?25l\x1b[?1004h");
        let _ = out.flush();
        Self { saved_stty: saved }
    }
}

impl Drop for RawTtyGuard {
    fn drop(&mut self) {
        let mut out = io::stdout();
        let _ = write!(out, "\x1b[0m\x1b[?1004l\x1b[?25h\x1b[?1049l");
        let _ = out.flush();
        if let Some(ref mode) = self.saved_stty {
            let _ = Command::new("stty").arg(mode).status();
        } else {
            let _ = Command::new("stty").arg("sane").status();
        }
    }
}

fn query_tty_size(fallback_cols: usize, fallback_rows: usize) -> (usize, usize) {
    let (cols, rows) = rustix::termios::tcgetwinsize(io::stdout())
        .map(|size| (usize::from(size.ws_col), usize::from(size.ws_row)))
        .ok()
        .filter(|&(cols, rows)| cols > 0 && rows > 0)
        .unwrap_or((fallback_cols, fallback_rows));
    (cols.min(240), rows.min(120))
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

/// Runs the live interactive raw-mode TUI until `q` or `Ctrl-C`.
pub fn run_interactive(
    initial_tier: Option<u8>,
    initial_perspective: Perspective,
    initial_drilldown: DrilldownKind,
    initial_row: usize,
    fallback_cols: usize,
    fallback_rows: usize,
    source: &mut TuiSource,
) -> i32 {
    let _guard = RawTtyGuard::enter();
    let mut view = initial_tier.map_or(View::Home, |tier| View::Tier(tier.min(2)));
    let mut perspective = initial_perspective;
    let mut drilldown = initial_drilldown;
    let mut selected_row = initial_row.min(4);
    let mut focused = true;
    let mut gardener = Gardener::default();
    let mut loaded: Option<Loaded> = None;
    let mut last_refresh = Instant::now();
    let mut shown: Option<FrameBuffer> = None;
    let mut dirty = true;
    let mut stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut key_buf = [0u8; 8];

    loop {
        let every = if focused { REFRESH } else { REFRESH_UNFOCUSED };
        let fits = matches!(
            (&loaded, view),
            (Some(Loaded::World(..)), View::Home) | (Some(Loaded::Panels(_)), View::Tier(_))
        );
        if !fits || last_refresh.elapsed() >= every {
            loaded = Some(if view == View::Home {
                let world = source.load_world();
                let mood = gardener.look(&world);
                Loaded::World(world, mood)
            } else {
                Loaded::Panels(Box::new(source.load()))
            });
            last_refresh = Instant::now();
            dirty = true;
        }
        if dirty {
            let (cols, rows) = query_tty_size(fallback_cols, fallback_rows);
            // The views need 80x24; on a smaller terminal the rest is cut off.
            let mut fb = FrameBuffer::new(cols.max(80), rows.max(24));
            match (&loaded, view) {
                (Some(Loaded::World(world, mood)), _) => render_planet(&mut fb, world, *mood),
                (Some(Loaded::Panels(snap)), View::Tier(1)) => {
                    render_tier1(&mut fb, snap, perspective);
                }
                (Some(Loaded::Panels(snap)), View::Tier(2)) => {
                    render_tier2(&mut fb, snap, drilldown);
                }
                (Some(Loaded::Panels(snap)), _) => render_tier0(&mut fb, snap, selected_row),
                (None, _) => {}
            }
            let fb = fb.crop(cols, rows);
            let update = fb.to_ansi_update(shown.as_ref());
            if !update.is_empty() {
                let _ = stdout.write_all(update.as_bytes());
                let _ = stdout.flush();
            }
            shown = Some(fb);
            dirty = false;
        }

        match stdin.read(&mut key_buf) {
            Ok(0) => continue,
            Ok(n) => {
                let bytes = &key_buf[..n];
                match bytes {
                    [b'q'] | [b'Q'] | [3] => return 0,
                    [b'0'] | [0x7f] | [0x08] | [b'b'] | [b'B'] => {
                        view = if bytes == b"0" {
                            View::Tier(0)
                        } else {
                            view.back()
                        };
                        dirty = true;
                    }
                    // The terminal reports focus because `enter` asked it to.
                    [0x1b, b'[', b'I'] => {
                        focused = true;
                        dirty = true;
                    }
                    [0x1b, b'[', b'O'] => focused = false,
                    [0x1b] => {
                        view = view.back();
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
                        match view {
                            View::Home => view = View::Tier(0),
                            View::Tier(0) => {
                                perspective = perspective_for_row(selected_row);
                                view = View::Tier(1);
                            }
                            View::Tier(1) => {
                                drilldown = drilldown_for_perspective(perspective);
                                view = View::Tier(2);
                            }
                            View::Tier(_) => {}
                        }
                        dirty = true;
                    }
                    [b'1'] => {
                        selected_row = 0;
                        perspective = Perspective::Reliability;
                        view = View::Tier(1);
                        dirty = true;
                    }
                    [b'2'] => {
                        selected_row = 1;
                        perspective = Perspective::AiMl;
                        view = View::Tier(1);
                        dirty = true;
                    }
                    [b'3'] => {
                        selected_row = 2;
                        perspective = Perspective::Platform;
                        view = View::Tier(1);
                        dirty = true;
                    }
                    [b'4'] => {
                        selected_row = 3;
                        perspective = Perspective::Infra;
                        view = View::Tier(1);
                        dirty = true;
                    }
                    [b'5'] => {
                        selected_row = 4;
                        perspective = Perspective::Observability;
                        view = View::Tier(1);
                        dirty = true;
                    }
                    [b't'] | [b'T'] => {
                        drilldown = DrilldownKind::Trace;
                        view = View::Tier(2);
                        dirty = true;
                    }
                    [b'a'] | [b'A'] => {
                        drilldown = DrilldownKind::AiTrajectory;
                        view = View::Tier(2);
                        dirty = true;
                    }
                    [b'h'] | [b'H'] => {
                        drilldown = DrilldownKind::HostGpu;
                        view = View::Tier(2);
                        dirty = true;
                    }
                    [b'd'] | [b'D'] => {
                        drilldown = DrilldownKind::ReleaseDiff;
                        view = View::Tier(2);
                        dirty = true;
                    }
                    [b'r'] | [b'R'] => {
                        loaded = None;
                    }
                    _ => {}
                }
            }
            Err(_) => return 0,
        }
    }
}

#![forbid(unsafe_code)]
//! Safe-Rust interactive raw-mode keyboard loop for `fabric tui --interactive`.
//!
//! The loop sleeps until a key, the next sample, or the next step of a model that is moving.

use super::ask::{self, Page};
use super::console::Console;
use super::deck::render_deck;
use super::framebuffer::FrameBuffer;
use super::keys::{Key, parse};
use super::live::TuiSource;
use super::model_page::{Models, render_model};
use super::motion::{Motion, TICK};
use super::planet::{Stage, render_planet};
use super::render_t0::render_tier0;
use super::render_t1::render_tier1;
use super::render_t2::{DrilldownKind, render_tier2};
use super::world::{Gardener, Mood, World};
use fabric_app::Perspective;
use fabric_core::ObservabilitySnapshot;
use fabric_store::now_unix_ms;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::io::{self, Write};
use std::process::Command;
use std::time::{Duration, Instant};

const REFRESH: Duration = Duration::from_secs(2);
/// How often the model page reads the model's facets.
const MODEL_REFRESH: Duration = Duration::from_millis(500);
/// Refresh while the terminal says another window has the focus.
const REFRESH_UNFOCUSED: Duration = Duration::from_secs(10);

/// The view on screen. Going back leads home.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum View {
    Home,
    /// The running model, from the facets its runtime describes.
    Model,
    /// Large charts of what this host measured.
    Deck,
    Tier(u8),
}

impl View {
    const fn back(self) -> Self {
        match self {
            Self::Home | Self::Model | Self::Deck | Self::Tier(0) => Self::Home,
            Self::Tier(tier) => Self::Tier(tier - 1),
        }
    }
}

/// The data behind the view on screen, so the home view never loads the panels.
enum Loaded {
    World(Box<World>, Mood),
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
            .args(["raw", "-echo", "min", "0", "time", "0"])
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
    first: Option<View>,
    initial_perspective: Perspective,
    initial_drilldown: DrilldownKind,
    initial_row: usize,
    fallback_cols: usize,
    fallback_rows: usize,
    source: &mut TuiSource,
) -> i32 {
    let _guard = RawTtyGuard::enter();
    let started = Instant::now();
    let mut screen = Screen {
        view: first.unwrap_or(View::Home),
        models: Models::default(),
        perspective: initial_perspective,
        drilldown: initial_drilldown,
        selected_row: initial_row.min(4),
        picked: None,
        still: false,
        console: Console::default(),
    };
    let mut focused = true;
    let mut gardener = Gardener::default();
    let mut motion = Motion::default();
    let mut loaded: Option<Loaded> = None;
    let mut last_refresh = started;
    let mut last_models = started;
    let mut last_step = started;
    let mut shown: Option<FrameBuffer> = None;
    let mut dirty = true;
    let mut stdout = io::stdout();
    let mut key_buf = [0u8; 256];

    loop {
        let every = if focused { REFRESH } else { REFRESH_UNFOCUSED };
        let tick = (started.elapsed().as_millis() / TICK.as_millis()) as u64;
        let fits = matches!(
            (&loaded, screen.view),
            (
                Some(Loaded::World(..)),
                View::Home | View::Model | View::Deck
            ) | (Some(Loaded::Panels(_)), View::Tier(_))
        );
        if !fits || last_refresh.elapsed() >= every {
            loaded = Some(if matches!(screen.view, View::Tier(_)) {
                Loaded::Panels(Box::new(source.load()))
            } else {
                let world = source.load_world();
                let mood = gardener.look(&world);
                motion.retune(&world, tick);
                screen.models.observe(world.models.clone(), now_unix_ms());
                last_models = Instant::now();
                Loaded::World(Box::new(world), mood)
            });
            last_refresh = Instant::now();
            dirty = true;
        }
        // Between host samples the model's own readings are cheap to follow.
        let watching = screen.view == View::Model;
        if watching && focused && last_models.elapsed() >= MODEL_REFRESH {
            screen.models.observe(source.models(), now_unix_ms());
            last_models = Instant::now();
            dirty = true;
        }
        // Nothing moves while it is out of view, unfocused, or told to hold still.
        let lively = focused && !screen.still;
        let moving = lively && screen.view == View::Home;
        if moving && motion.advance(tick) {
            dirty = true;
        }
        let mut gliding = lively && watching;
        if gliding && last_step.elapsed() >= TICK {
            // After a pause the picture picks up where it was instead of catching up.
            let dt = last_step.elapsed().min(TICK * 2).as_secs_f64();
            gliding = screen.models.step(dt);
            dirty |= gliding;
            last_step = Instant::now();
        }
        if dirty {
            let (cols, rows) = query_tty_size(fallback_cols, fallback_rows);
            let fb = screen.draw(loaded.as_ref(), &motion, cols, rows);
            let update = fb.to_ansi_update(shown.as_ref());
            if !update.is_empty() {
                let _ = stdout.write_all(update.as_bytes());
                let _ = stdout.flush();
            }
            shown = Some(fb);
            dirty = false;
        }

        let mut wait = every.saturating_sub(last_refresh.elapsed());
        if moving && let Some(due) = motion.next() {
            let due = TICK.saturating_mul(u32::try_from(due).unwrap_or(u32::MAX));
            wait = wait.min(due.saturating_sub(started.elapsed()));
        }
        if watching && focused {
            wait = wait.min(MODEL_REFRESH.saturating_sub(last_models.elapsed()));
        }
        if gliding {
            wait = wait.min(TICK.saturating_sub(last_step.elapsed()));
        }
        let Some(n) = wait_for_input(wait, &mut key_buf) else {
            return 0;
        };
        for key in parse(&key_buf[..n]) {
            dirty = true;
            match key {
                Key::Focus(now) => {
                    focused = now;
                    dirty = now;
                }
                Key::Interrupt => return 0,
                key if screen.console.open => {
                    if key != Key::Enter {
                        screen.edit_question(key);
                    } else if let Some(question) = screen.console.submit()
                        && let Some(Loaded::World(world, _)) = &loaded
                    {
                        screen.ask(&question, world, source);
                    }
                }
                Key::Char('q' | 'Q') => return 0,
                Key::Char('r' | 'R') => loaded = None,
                Key::Enter if screen.view == View::Home => {
                    if let Some(Loaded::World(world, _)) = &loaded {
                        let picked = screen.picked.or_else(|| world.worst());
                        let about = picked.and_then(|i| world.servers.get(i));
                        // A model that describes itself has a page of its own.
                        if let Some(s) = about
                            && world.models.iter().any(|m| m.model == s.name)
                        {
                            screen.models.show(&s.name);
                            screen.view = View::Model;
                            continue;
                        }
                        let question = about.map_or("status", |s| s.name.as_str());
                        screen.ask(question, world, source);
                    }
                }
                Key::Left | Key::Right if screen.view == View::Home => {
                    if let Some(Loaded::World(world, _)) = &loaded {
                        screen.pick(key == Key::Right, world.servers.len());
                    }
                }
                Key::Left | Key::Right if screen.view == View::Model => {
                    screen.models.turn(key == Key::Right);
                }
                key => screen.navigate(key),
            }
        }
    }
}

/// Waits for input. Returns the bytes read, 0 on a timeout, or `None` once the terminal is gone.
fn wait_for_input(wait: Duration, buf: &mut [u8]) -> Option<usize> {
    let stdin = io::stdin();
    let mut ready = [PollFd::new(&stdin, PollFlags::IN)];
    let timeout = Timespec::try_from(wait).ok()?;
    match poll(&mut ready, Some(&timeout)) {
        Ok(0) | Err(rustix::io::Errno::INTR) => Some(0),
        Ok(_) => match rustix::io::read(&stdin, buf) {
            Ok(0) => None,
            Ok(n) => Some(n),
            Err(rustix::io::Errno::INTR | rustix::io::Errno::AGAIN) => Some(0),
            Err(_) => None,
        },
        Err(_) => None,
    }
}

/// Where the user is and what they picked.
struct Screen {
    view: View,
    perspective: Perspective,
    drilldown: DrilldownKind,
    selected_row: usize,
    /// The picked server on the planet.
    picked: Option<usize>,
    /// Holds every model still.
    still: bool,
    console: Console,
    models: Models,
}

impl Screen {
    fn draw(
        &self,
        loaded: Option<&Loaded>,
        motion: &Motion,
        cols: usize,
        rows: usize,
    ) -> FrameBuffer {
        // The views need 80x24; on a smaller terminal the rest is cut off.
        let mut fb = FrameBuffer::new(cols.max(80), rows.max(24));
        match (loaded, self.view) {
            (Some(Loaded::World(world, _)), View::Deck) => render_deck(&mut fb, world),
            (Some(Loaded::World(world, _)), View::Model) => {
                render_model(&mut fb, world, &self.models);
            }
            (Some(Loaded::World(world, mood)), _) => {
                let stage = Stage {
                    motion: Some(motion),
                    picked: self.picked,
                };
                render_planet(&mut fb, world, *mood, &stage);
            }
            (Some(Loaded::Panels(snap)), View::Tier(1)) => {
                render_tier1(&mut fb, snap, self.perspective);
            }
            (Some(Loaded::Panels(snap)), View::Tier(2)) => {
                render_tier2(&mut fb, snap, self.drilldown);
            }
            (Some(Loaded::Panels(snap)), _) => render_tier0(&mut fb, snap, self.selected_row),
            (None, _) => {}
        }
        if self.console.open {
            self.console.render(&mut fb);
        }
        fb.crop(cols, rows)
    }

    /// Answers in the floating terminal, or opens the page that was asked for.
    fn ask(&mut self, question: &str, world: &World, source: &TuiSource) {
        let reply = ask::answer(question, world, &|resource| source.blame(resource));
        self.console.open = reply.open.is_none();
        match reply.open {
            Some(Page::Dashboard) => self.view = View::Deck,
            Some(Page::Model) => self.view = View::Model,
            Some(Page::Panels) => self.view = View::Tier(0),
            Some(Page::Host) => self.drill(DrilldownKind::HostGpu),
            Some(Page::Traces) => self.drill(DrilldownKind::Trace),
            None => {}
        }
        self.console.record(question, reply);
    }

    fn edit_question(&mut self, key: Key) {
        match key {
            Key::Char(c) => self.console.type_char(c),
            Key::Backspace => self.console.backspace(),
            Key::Up => self.console.recall(true),
            Key::Down => self.console.recall(false),
            Key::Esc => self.console.open = false,
            _ => {}
        }
    }

    fn pick(&mut self, forward: bool, count: usize) {
        if count > 0 {
            self.picked = Some(match (self.picked, forward) {
                (None, true) => 0,
                (None, false) => count - 1,
                (Some(i), true) => (i + 1) % count,
                (Some(i), false) => (i + count - 1) % count,
            });
        }
    }

    fn drill(&mut self, kind: DrilldownKind) {
        self.drilldown = kind;
        self.view = View::Tier(2);
    }

    fn area(&mut self, row: usize) {
        self.selected_row = row;
        self.perspective = perspective_for_row(row);
        self.view = View::Tier(1);
    }

    fn navigate(&mut self, key: Key) {
        match key {
            Key::Char('/' | '?' | ':') => {
                // Questions are about the live readings, which the panels do not hold.
                if matches!(self.view, View::Tier(_)) {
                    self.view = View::Home;
                }
                self.console.open = true;
            }
            Key::Char(' ') => {
                self.view = match self.view {
                    View::Home if !self.models.is_empty() => View::Model,
                    View::Deck => View::Home,
                    _ => View::Deck,
                };
            }
            Key::Char('m' | 'M') => self.view = View::Model,
            Key::Char('p' | 'P') => self.still = !self.still,
            Key::Char('0') => self.view = View::Tier(0),
            Key::Char(c @ '1'..='5') => self.area(c as usize - '1' as usize),
            Key::Char('t' | 'T') => self.drill(DrilldownKind::Trace),
            Key::Char('a' | 'A') => self.drill(DrilldownKind::AiTrajectory),
            Key::Char('h' | 'H') => self.drill(DrilldownKind::HostGpu),
            Key::Char('d' | 'D') => self.drill(DrilldownKind::ReleaseDiff),
            Key::Esc if self.view == View::Home => self.picked = None,
            Key::Esc | Key::Backspace | Key::Char('b' | 'B') => self.view = self.view.back(),
            Key::Down | Key::Char('j' | 'J') => self.selected_row = (self.selected_row + 1) % 5,
            Key::Up | Key::Char('k' | 'K') => self.selected_row = (self.selected_row + 4) % 5,
            Key::Enter => match self.view {
                View::Tier(0) => self.area(self.selected_row),
                View::Tier(1) => self.drill(drilldown_for_perspective(self.perspective)),
                _ => {}
            },
            _ => {}
        }
    }
}

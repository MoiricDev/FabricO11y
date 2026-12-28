#![forbid(unsafe_code)]
//! Facets: how a model runtime describes itself, and the layout and motion solved from that.
//!
//! A producer names what matters and says how much of it there is. It never sends coordinates,
//! colors, or widgets. [`solve`] turns the facets into a [`Scene`] in which every instrument is
//! chosen, placed, and paced, so a renderer only draws. Both halves are pure and deterministic.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::fmt;

pub const FACETS_SCHEMA: &str = "fabric.facets.v1";
pub const MAX_FACETS: usize = 24;
pub const MAX_FACET_BYTES: usize = 64 * 1024;
/// A runtime that says nothing for this long is shown as silent.
pub const SILENT_AFTER_MS: i64 = 15_000;
/// Readings kept for drawing each facet's recent past.
const RECENT: usize = 120;
/// Seconds a value takes to glide most of the way to a new reading.
const SETTLE_S: f64 = 0.4;
/// Cycles per second at full pace.
const FULL_PACE_HZ: f64 = 0.5;
/// How slowly the learned usual follows a change, so a bad hour does not become normal at once.
const LEARN_S: f64 = 600.0;
/// Readings before a learned usual is trusted.
const LEARN_AFTER: u32 = 30;
/// A count with more places than this is drawn as a level.
const MAX_SLOTS: f64 = 32.0;

/// Which direction is bad news.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Worse {
    High,
    Low,
    /// Neither: the value is shown but never raises attention by itself.
    Never,
}

/// The producer's own verdict, which outranks anything worked out here.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Ok,
    Warn,
    Bad,
}

/// One thing worth knowing about a running model.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Facet {
    pub id: String,
    pub label: String,
    pub value: f64,
    /// `tok/s`, `s`, `ms`, `%`, `B`, `C`, or any short word. Empty means a plain count.
    #[serde(default)]
    pub unit: String,
    /// The value that means full, if there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    /// What is normal. Without it, the viewer learns this from recent readings.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usual: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub worse: Option<Worse>,
    #[serde(default)]
    pub state: State,
    /// A sentence to show when the state is not ok.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// Puts this facet at the center.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub hero: bool,
    /// Overrides the instrument chosen from the unit and limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub show: Option<Instrument>,
}

/// Everything a runtime says about one model at one moment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FacetSet {
    pub schema: String,
    pub model: String,
    /// Unix milliseconds. A reader shows an old set as silent, not as current.
    pub at_ms: i64,
    pub facets: Vec<Facet>,
}

/// New values for facets already described.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FacetDelta {
    pub model: String,
    pub at_ms: i64,
    pub set: BTreeMap<String, f64>,
}

/// One line of a facet feed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum FacetEvent {
    Snapshot(FacetSet),
    Delta(FacetDelta),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FacetError(pub String);

impl fmt::Display for FacetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for FacetError {}

fn check(ok: bool, reason: impl FnOnce() -> String) -> Result<(), FacetError> {
    if ok {
        Ok(())
    } else {
        Err(FacetError(reason()))
    }
}

/// Model names become file names, so they stay to a safe alphabet.
#[must_use]
pub fn is_model_name(name: &str) -> bool {
    (1..=64).contains(&name.len())
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

impl FacetSet {
    /// Parses and checks one snapshot.
    pub fn decode(bytes: &[u8]) -> Result<Self, FacetError> {
        check(bytes.len() <= MAX_FACET_BYTES, || {
            format!("a facet set is at most {MAX_FACET_BYTES} bytes")
        })?;
        let set: Self = serde_json::from_slice(bytes).map_err(|e| FacetError(e.to_string()))?;
        set.validate()?;
        Ok(set)
    }

    pub fn validate(&self) -> Result<(), FacetError> {
        check(self.schema == FACETS_SCHEMA, || {
            format!("schema must be \"{FACETS_SCHEMA}\"")
        })?;
        check(is_model_name(&self.model), || {
            "model must be 1 to 64 letters, digits, '.', '_', or '-'".into()
        })?;
        check((1..=MAX_FACETS).contains(&self.facets.len()), || {
            format!("send 1 to {MAX_FACETS} facets")
        })?;
        let mut seen = BTreeSet::new();
        for f in &self.facets {
            let id = &f.id;
            check(is_model_name(id), || {
                format!("facet id {id:?} is not a plain name")
            })?;
            check(seen.insert(id), || format!("facet id {id:?} is used twice"))?;
            let short = |text: &str, most: usize| {
                text.chars().count() <= most && crate::sanitize_terminal_text(text) == *text
            };
            check(!f.label.is_empty() && short(&f.label, 32), || {
                format!("{id}: label must be 1 to 32 characters")
            })?;
            check(short(&f.unit, 8), || {
                format!("{id}: unit is at most 8 characters")
            })?;
            check(short(&f.note, 160), || {
                format!("{id}: note is at most 160 characters")
            })?;
            check(f.value.is_finite(), || {
                format!("{id}: value must be a number")
            })?;
            check(f.max.is_none_or(|m| m.is_finite() && m > 0.0), || {
                format!("{id}: max must be above zero")
            })?;
            check(f.usual.is_none_or(f64::is_finite), || {
                format!("{id}: usual must be a number")
            })?;
        }
        check(
            self.facets.iter().all(|f| f.show != Some(Instrument::Core)),
            || "show cannot be \"core\"; set hero instead".into(),
        )?;
        check(self.facets.iter().filter(|f| f.hero).count() <= 1, || {
            "only one facet can be the hero".into()
        })
    }

    /// Index of the facet at the center: the one named hero, else the first rate, else the first.
    #[must_use]
    pub fn hero(&self) -> usize {
        self.facets
            .iter()
            .position(|f| f.hero)
            .or_else(|| self.facets.iter().position(|f| f.unit.ends_with("/s")))
            .unwrap_or(0)
    }

    /// Whether the runtime stopped talking, so its readings say nothing about now.
    #[must_use]
    pub const fn is_silent(&self, now_ms: i64) -> bool {
        now_ms.saturating_sub(self.at_ms) > SILENT_AFTER_MS
    }

    /// The most urgent thing in one line, and a second line about it.
    #[must_use]
    pub fn headline(&self, learned: &BTreeMap<String, f64>) -> (String, String) {
        let usual = |f: &Facet| f.usual.or_else(|| learned.get(&f.id).copied());
        self.facets
            .get(self.hero())
            .map(|core| headline(self, core, &usual))
            .unwrap_or_default()
    }

    /// Applies new values. Either all of them take effect or none does.
    pub fn apply(&mut self, delta: &FacetDelta) -> Result<(), FacetError> {
        check(delta.model == self.model, || {
            format!("the delta is for {:?}, not {:?}", delta.model, self.model)
        })?;
        for (id, value) in &delta.set {
            check(value.is_finite(), || {
                format!("{id}: value must be a number")
            })?;
            check(self.facets.iter().any(|f| f.id == *id), || {
                format!("facet {id:?} was never described; send a snapshot first")
            })?;
        }
        for f in &mut self.facets {
            if let Some(value) = delta.set.get(&f.id) {
                f.value = *value;
            }
        }
        self.at_ms = delta.at_ms;
        Ok(())
    }
}

/// How a facet is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Instrument {
    /// The centerpiece. There is one per scene.
    Core,
    /// A gauge that fills toward its limit.
    Level,
    /// One light per place, for small counts with a limit.
    Slots,
    /// Things waiting in line, for counts without a limit.
    Queue,
    /// A pulse whose rhythm is the duration.
    Beat,
    /// A line through recent readings.
    Trace,
}

impl Facet {
    #[must_use]
    pub fn instrument(&self) -> Instrument {
        if let Some(show) = self.show {
            return show;
        }
        match (self.unit.as_str(), self.max) {
            ("s" | "ms", _) => Instrument::Beat,
            ("", Some(max)) if max <= MAX_SLOTS && max.fract() == 0.0 => Instrument::Slots,
            (_, Some(_)) | ("%", None) => Instrument::Level,
            ("", None) => Instrument::Queue,
            _ => Instrument::Trace,
        }
    }

    /// How full it is, 0 to 1, when full means something.
    #[must_use]
    pub fn fraction(&self) -> Option<f64> {
        let max = self.max.or((self.unit == "%").then_some(100.0))?;
        Some((self.value / max).clamp(0.0, 1.0))
    }

    /// Durations are worse when long. Nothing else is assumed.
    #[must_use]
    pub fn worse(&self) -> Worse {
        self.worse.unwrap_or(match self.unit.as_str() {
            "s" | "ms" => Worse::High,
            _ => Worse::Never,
        })
    }

    /// How much this deserves a look, 0 to 1. Four times the usual, or a full gauge, is 1.
    #[must_use]
    pub fn heat(&self, learned: Option<f64>) -> f64 {
        let told: f64 = match self.state {
            State::Ok => 0.0,
            State::Warn => 0.6,
            State::Bad => 1.0,
        };
        // A rate of zero is a model at rest. Only the runtime knows whether it should be working.
        if self.value == 0.0 && self.unit.ends_with("/s") {
            return told;
        }
        let ratio = match (self.worse(), self.usual.or(learned)) {
            (Worse::High, Some(usual)) if usual > 0.0 => self.value.max(0.0) / usual,
            (Worse::Low, Some(usual)) if usual > 0.0 => usual / self.value.max(usual * 1e-6),
            _ => 1.0,
        };
        let unusual = (ratio.max(1.0).ln() / 4f64.ln()).min(1.0);
        let near = match (self.worse(), self.fraction()) {
            (Worse::High, Some(full)) => ((full - 0.9) / 0.1).clamp(0.0, 1.0),
            (Worse::Low, Some(full)) => ((0.1 - full) / 0.1).clamp(0.0, 1.0),
            _ => 0.0,
        };
        told.max(unusual).max(near)
    }

    /// How fast its instrument moves, 0 to 1. Zero means nothing is happening.
    #[must_use]
    pub fn pace(&self, learned: Option<f64>) -> f64 {
        if self.value <= 0.0 {
            return 0.0;
        }
        match self.instrument() {
            // A long wait beats slowly: a tenth of a second is quick, ten seconds is not.
            Instrument::Beat => {
                let seconds = if self.unit == "ms" {
                    self.value / 1_000.0
                } else {
                    self.value
                };
                (0.55 - 0.22 * seconds.max(1e-3).log10()).clamp(0.08, 1.0)
            }
            Instrument::Level | Instrument::Slots => self.fraction().unwrap_or(0.0).max(0.05),
            Instrument::Queue => (self.value / 8.0).clamp(0.1, 1.0),
            Instrument::Core | Instrument::Trace => {
                match self.usual.or(learned).filter(|u| *u > 0.0) {
                    Some(usual) => (self.value / usual * 0.5).clamp(0.05, 1.0),
                    None => 0.5,
                }
            }
        }
    }

    /// The value as a person would say it.
    #[must_use]
    pub fn text(&self) -> String {
        let v = self.value;
        let plain = |v: f64| {
            if v.abs() >= 1e4 {
                format!("{:.0}k", v / 1e3)
            } else if v.abs() >= 100.0 || (v * 10.0).round() % 10.0 == 0.0 {
                format!("{v:.0}")
            } else {
                format!("{v:.1}")
            }
        };
        match self.unit.as_str() {
            "s" if v < 1.0 => format!("{:.0} ms", v * 1_000.0),
            "ms" if v >= 1_000.0 => format!("{:.1} s", v / 1_000.0),
            "%" => format!("{v:.0}%"),
            "C" => format!("{v:.0}\u{b0}C"),
            "B" => {
                const GIB: f64 = 1_073_741_824.0;
                if v >= GIB {
                    format!("{:.1}G", v / GIB)
                } else {
                    format!("{:.0}M", v / 1_048_576.0)
                }
            }
            "" => match self.max {
                Some(max) => format!("{} of {}", plain(v), plain(max)),
                None => plain(v),
            },
            unit => format!("{} {unit}", plain(v)),
        }
    }
}

/// The drawing area in the renderer's own units, such as pixels or terminal cells.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Viewport {
    pub width: f64,
    pub height: f64,
    /// The smallest tile that stays readable.
    pub min_tile: (f64, f64),
    pub gap: f64,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    #[must_use]
    pub fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }

    #[must_use]
    pub fn overlaps(&self, o: &Self) -> bool {
        const SLACK: f64 = 1e-6;
        self.x + self.w > o.x + SLACK
            && o.x + o.w > self.x + SLACK
            && self.y + self.h > o.y + SLACK
            && o.y + o.h > self.y + SLACK
    }
}

/// A facet with every drawing decision made.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Placed {
    pub id: String,
    pub label: String,
    pub text: String,
    pub instrument: Instrument,
    pub rect: Rect,
    pub value: f64,
    pub fraction: Option<f64>,
    /// How much it deserves a look, 0 to 1. Tiles grow with it.
    pub heat: f64,
    /// How fast it moves, 0 to 1.
    pub pace: f64,
    /// What is normal for it, when that is known.
    pub usual: Option<f64>,
    pub usual_text: Option<String>,
    /// Where it is in its cycle, 0 to 1. Every motion repeats when this wraps.
    pub phase: f64,
    /// Recent readings, oldest first.
    pub recent: Vec<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Scene {
    pub model: String,
    pub headline: String,
    pub detail: String,
    pub core: Placed,
    pub tiles: Vec<Placed>,
    /// Facets that did not fit, least urgent first to go.
    pub hidden: Vec<String>,
}

/// Solves a facet set for one viewport. `learned` holds usual values for facets that name none.
///
/// Order on screen is the producer's order and never changes with the readings, so nothing jumps.
/// Attention changes size instead: a hot tile grows and its neighbors give way.
#[must_use]
pub fn solve(set: &FacetSet, learned: &BTreeMap<String, f64>, view: Viewport) -> Option<Scene> {
    let usual = |f: &Facet| f.usual.or_else(|| learned.get(&f.id).copied());
    let hero = set.hero();
    let core = set.facets.get(hero)?;
    let place = |f: &Facet, instrument: Instrument, rect: Rect| Placed {
        id: f.id.clone(),
        label: f.label.clone(),
        text: f.text(),
        instrument,
        rect,
        value: f.value,
        fraction: f.fraction(),
        heat: f.heat(usual(f)),
        pace: f.pace(usual(f)),
        usual: usual(f),
        usual_text: usual(f).map(|value| {
            let before = Facet {
                value,
                max: None,
                ..f.clone()
            };
            before.text()
        }),
        phase: 0.0,
        recent: Vec::new(),
    };

    let (min_w, min_h) = view.min_tile;
    let (gap, width, height) = (view.gap, view.width, view.height);
    // Beside the core when there is room for a tile on both sides of it, below it otherwise.
    let wide = width >= min_w * 3.0 + gap * 2.0;
    let per_column = |h: f64| (((h + gap) / (min_h + gap)).floor() as usize).max(1);
    let (core_rect, columns) = if wide {
        let side = ((width - gap * 2.0) * 0.28).max(min_w);
        let middle = width - 2.0 * (side + gap);
        let column = |x| Rect {
            x,
            y: 0.0,
            w: side,
            h: height,
        };
        (
            Rect {
                x: side + gap,
                y: 0.0,
                w: middle,
                h: height,
            },
            vec![column(0.0), column(width - side)],
        )
    } else {
        let top = (height * 0.42).max(min_h).min(height);
        let across = if width >= min_w * 2.0 + gap { 2 } else { 1 };
        let w = (width - gap * (across as f64 - 1.0)) / across as f64;
        let below = (height - top - gap).max(0.0);
        let columns = if below >= min_h {
            (0..across)
                .map(|i| Rect {
                    x: i as f64 * (w + gap),
                    y: top + gap,
                    w,
                    h: below,
                })
                .collect()
        } else {
            Vec::new()
        };
        (
            Rect {
                x: 0.0,
                y: 0.0,
                w: width,
                h: top,
            },
            columns,
        )
    };

    let room: usize = columns.iter().map(|c| per_column(c.h)).sum();
    let mut others: Vec<usize> = (0..set.facets.len()).filter(|&i| i != hero).collect();
    let mut urgency = others.clone();
    // Stable, so among equals the later ones give way.
    urgency.sort_by(|&a, &b| {
        let heat = |i: usize| set.facets[i].heat(usual(&set.facets[i]));
        heat(b).total_cmp(&heat(a))
    });
    let dropped: Vec<usize> = urgency.split_off(room.min(urgency.len()));
    others.retain(|i| !dropped.contains(i));

    let mut tiles = Vec::with_capacity(others.len());
    for (c, column) in columns.iter().enumerate() {
        let mine: Vec<&Facet> = others
            .iter()
            .skip(c)
            .step_by(columns.len())
            .map(|&i| &set.facets[i])
            .collect();
        if mine.is_empty() {
            continue;
        }
        let gaps = gap * (mine.len() - 1) as f64;
        let spare = (column.h - gaps - min_h * mine.len() as f64).max(0.0);
        // One hot tile among calm ones takes up to three shares of the spare room.
        let weight = |f: &Facet| 1.0 + 2.0 * f.heat(usual(f));
        let total: f64 = mine.iter().map(|f| weight(f)).sum();
        let mut y = column.y;
        for f in mine {
            let h = min_h + spare * weight(f) / total;
            let rect = Rect { y, h, ..*column };
            tiles.push(place(f, f.instrument(), rect));
            y += h + gap;
        }
    }
    let (headline, detail) = headline(set, core, &usual);
    Some(Scene {
        model: set.model.clone(),
        headline,
        detail,
        core: place(core, Instrument::Core, core_rect),
        tiles,
        hidden: dropped
            .iter()
            .rev()
            .map(|&i| set.facets[i].id.clone())
            .collect(),
    })
}

/// Says the most urgent thing first, or that all is well.
fn headline(
    set: &FacetSet,
    core: &Facet,
    usual: &dyn Fn(&Facet) -> Option<f64>,
) -> (String, String) {
    let mut hot: Vec<(f64, &Facet)> = set
        .facets
        .iter()
        .map(|f| (f.heat(usual(f)), f))
        .filter(|(heat, _)| *heat >= 0.5)
        .collect();
    hot.sort_by(|a, b| b.0.total_cmp(&a.0));
    let phrase = |f: &Facet| format!("{} {}", f.label, f.text());
    let Some((_, worst)) = hot.first() else {
        let head = if core.value > 0.0 {
            format!("{}: {}", set.model, phrase(core))
        } else {
            format!("{} is resting", set.model)
        };
        return (head, "Nothing needs a look.".into());
    };
    let detail = if !worst.note.is_empty() {
        worst.note.clone()
    } else if hot.len() > 1 {
        let rest: Vec<String> = hot.iter().skip(1).take(2).map(|(_, f)| phrase(f)).collect();
        format!("Also {}.", rest.join(", "))
    } else if let Some(usual) = usual(worst) {
        let before = Facet {
            value: usual,
            ..(*worst).clone()
        };
        format!("It is usually {}.", before.text())
    } else {
        String::new()
    };
    (phrase(worst), detail)
}

/// A value that glides to its target without overshooting, however uneven the frames are.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Glide {
    pub at: f64,
    speed: f64,
}

impl Glide {
    #[must_use]
    pub const fn resting(at: f64) -> Self {
        Self { at, speed: 0.0 }
    }

    /// Moves toward `target` for `dt` seconds. About two thirds of the way takes `settle` seconds.
    ///
    /// This is the exact solution of a critically damped spring, so a long frame is as stable as
    /// many short ones.
    pub fn step(&mut self, target: f64, dt: f64, settle: f64) {
        let k = 2.0 / settle.max(1e-3);
        let away = self.at - target;
        let push = self.speed + k * away;
        let decay = (-k * dt.max(0.0)).exp();
        self.at = target + (away + push * dt) * decay;
        self.speed = (self.speed - k * push * dt) * decay;
    }

    #[must_use]
    pub fn settled(&self, target: f64, tolerance: f64) -> bool {
        (self.at - target).abs() <= tolerance && self.speed.abs() <= tolerance * 4.0
    }
}

#[derive(Debug, Clone, Default)]
struct Body {
    glide: Glide,
    phase: f64,
    recent: VecDeque<f64>,
    mean: f64,
    seen: u32,
}

/// A facet set in motion. Feed it readings and time; ask it for a scene.
///
/// The readings glide and the layout is solved again from them, so tiles grow and shrink smoothly
/// and can never overlap on the way.
#[derive(Debug, Clone)]
pub struct Physics {
    set: FacetSet,
    bodies: BTreeMap<String, Body>,
}

impl Physics {
    #[must_use]
    pub fn new(set: FacetSet) -> Self {
        let mut physics = Self {
            set: set.clone(),
            bodies: BTreeMap::new(),
        };
        physics.learn(&set, 0.0);
        physics
    }

    #[must_use]
    pub const fn set(&self) -> &FacetSet {
        &self.set
    }

    /// Takes in a newer set. The same set again changes nothing.
    pub fn observe(&mut self, set: FacetSet) {
        if set.at_ms != self.set.at_ms {
            let dt = (set.at_ms - self.set.at_ms).max(0) as f64 / 1_000.0;
            self.learn(&set, dt);
        }
        self.set = set;
    }

    fn learn(&mut self, set: &FacetSet, dt: f64) {
        let mut before = std::mem::take(&mut self.bodies);
        for f in &set.facets {
            let mut body = before.remove(&f.id).unwrap_or_else(|| Body {
                glide: Glide::resting(f.value),
                ..Body::default()
            });
            body.seen = body.seen.saturating_add(1);
            let early = if body.seen <= LEARN_AFTER {
                1.0 / f64::from(body.seen)
            } else {
                0.0
            };
            let follow = early.max(1.0 - (-dt / LEARN_S).exp());
            body.mean += (f.value - body.mean) * follow;
            if body.recent.len() == RECENT {
                body.recent.pop_front();
            }
            body.recent.push_back(f.value);
            self.bodies.insert(f.id.clone(), body);
        }
    }

    /// The usual values learned so far.
    #[must_use]
    pub fn learned(&self) -> BTreeMap<String, f64> {
        self.bodies
            .iter()
            .filter(|(_, b)| b.seen >= LEARN_AFTER)
            .map(|(id, b)| (id.clone(), b.mean))
            .collect()
    }

    /// Moves everything on by `dt` seconds. Returns whether the picture changed.
    pub fn step(&mut self, dt: f64) -> bool {
        let learned = self.learned();
        let mut moved = false;
        for f in &self.set.facets {
            let Some(body) = self.bodies.get_mut(&f.id) else {
                continue;
            };
            let near = 1e-3 * f.value.abs().max(1e-3);
            if body.glide.settled(f.value, near) {
                body.glide = Glide::resting(f.value);
            } else {
                body.glide.step(f.value, dt, SETTLE_S);
                moved = true;
            }
            let pace = f.pace(f.usual.or_else(|| learned.get(&f.id).copied()));
            if pace > 0.0 {
                body.phase = (body.phase + pace * dt * FULL_PACE_HZ).fract();
                moved = true;
            }
        }
        moved
    }

    /// Everything a renderer needs for one frame.
    #[must_use]
    pub fn scene(&self, view: Viewport) -> Option<Scene> {
        let learned = self.learned();
        let mut gliding = self.set.clone();
        for f in &mut gliding.facets {
            if let Some(body) = self.bodies.get(&f.id) {
                f.value = body.glide.at;
            }
        }
        let mut scene = solve(&gliding, &learned, view)?;
        // Words state the reading itself, never a value on its way there.
        (scene.headline, scene.detail) = self.set.headline(&learned);
        for placed in scene.tiles.iter_mut().chain([&mut scene.core]) {
            if let Some(f) = self.set.facets.iter().find(|f| f.id == placed.id) {
                placed.text = f.text();
            }
            if let Some(body) = self.bodies.get(&placed.id) {
                placed.phase = body.phase;
                placed.recent = body.recent.iter().copied().collect();
            }
        }
        Some(scene)
    }
}

/// A made-up model that shows every instrument.
#[must_use]
pub fn example_facets(at_ms: i64) -> FacetSet {
    let facet = |id: &str, label: &str, value: f64, unit: &str| Facet {
        id: id.into(),
        label: label.into(),
        value,
        unit: unit.into(),
        max: None,
        usual: None,
        worse: None,
        state: State::Ok,
        note: String::new(),
        hero: false,
        show: None,
    };
    FacetSet {
        schema: FACETS_SCHEMA.into(),
        model: "example-32b".into(),
        at_ms,
        facets: vec![
            Facet {
                hero: true,
                usual: Some(140.0),
                worse: Some(Worse::Low),
                ..facet("tokens", "writing", 143.0, "tok/s")
            },
            Facet {
                max: Some(16.0),
                ..facet("running", "requests running", 6.0, "")
            },
            Facet {
                usual: Some(0.4),
                ..facet("first", "first token", 0.38, "s")
            },
            facet("waiting", "requests waiting", 2.0, ""),
            Facet {
                usual: Some(20.0),
                ..facet("between", "between tokens", 21.0, "ms")
            },
            Facet {
                worse: Some(Worse::High),
                ..facet("cache", "kv cache", 54.0, "%")
            },
            facet("prompt", "reading prompts", 2_300.0, "tok/s"),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    const TERMINAL: Viewport = Viewport {
        width: 156.0,
        height: 38.0,
        min_tile: (30.0, 5.0),
        gap: 1.0,
    };

    fn scene(set: &FacetSet, view: Viewport) -> Scene {
        solve(set, &BTreeMap::new(), view).unwrap()
    }

    #[test]
    fn units_and_limits_choose_the_instrument() {
        let s = scene(&example_facets(0), TERMINAL);
        assert_eq!(
            (s.core.id.as_str(), s.core.instrument),
            ("tokens", Instrument::Core)
        );
        let chosen: BTreeMap<&str, Instrument> = s
            .tiles
            .iter()
            .map(|t| (t.id.as_str(), t.instrument))
            .collect();
        assert_eq!(chosen["running"], Instrument::Slots);
        assert_eq!(chosen["first"], Instrument::Beat);
        assert_eq!(chosen["waiting"], Instrument::Queue);
        assert_eq!(chosen["cache"], Instrument::Level);
        assert_eq!(chosen["prompt"], Instrument::Trace);
        assert_eq!(s.headline, "example-32b: writing 143 tok/s");
    }

    #[test]
    fn a_hot_facet_grows_leads_the_headline_and_moves_nothing_else_out_of_order() {
        let calm = scene(&example_facets(0), TERMINAL);
        let mut set = example_facets(0);
        set.facets[2].value = 5.9;
        let hot = scene(&set, TERMINAL);
        assert_eq!(hot.headline, "first token 5.9 s");
        assert_eq!(hot.detail, "It is usually 400 ms.");
        let order = |s: &Scene| s.tiles.iter().map(|t| t.id.clone()).collect::<Vec<_>>();
        assert_eq!(order(&calm), order(&hot));
        let height = |s: &Scene| s.tiles.iter().find(|t| t.id == "first").unwrap().rect.h;
        assert!(height(&hot) > height(&calm) * 1.3);
    }

    #[test]
    fn the_producer_verdict_and_note_win() {
        let mut set = example_facets(0);
        set.facets[6].state = State::Bad;
        set.facets[6].note = "Prompt cache was evicted.".into();
        let s = scene(&set, TERMINAL);
        assert_eq!(s.headline, "reading prompts 2300 tok/s");
        assert_eq!(s.detail, "Prompt cache was evicted.");
    }

    #[test]
    fn busy_is_not_bad_unless_the_producer_says_so() {
        let mut set = example_facets(0);
        set.facets[1].value = 16.0;
        assert_eq!(set.facets[1].heat(Some(2.0)), 0.0);
        set.facets[1].worse = Some(Worse::High);
        assert!(set.facets[1].heat(None) > 0.99);
    }

    #[test]
    fn a_new_reading_glides_in_while_the_words_change_at_once() {
        let mut physics = Physics::new(example_facets(0));
        let mut next = example_facets(1_000);
        next.facets[5].value = 99.0;
        physics.observe(next);
        let cache = |p: &Physics| {
            let scene = p.scene(TERMINAL).unwrap();
            scene.tiles.into_iter().find(|t| t.id == "cache").unwrap()
        };
        assert_eq!(
            (cache(&physics).value, cache(&physics).text.as_str()),
            (54.0, "99%")
        );
        let mut before = cache(&physics);
        for _ in 0..40 {
            assert!(physics.step(0.125));
            let now = cache(&physics);
            assert!(now.value >= before.value && now.rect.h >= before.rect.h - 1e-9);
            before = now;
        }
        assert!((before.value - 99.0).abs() < 0.1);
    }

    #[test]
    fn a_resting_model_needs_no_frames() {
        let mut set = example_facets(0);
        for f in &mut set.facets {
            f.value = 0.0;
        }
        let mut physics = Physics::new(set);
        assert!(!physics.step(0.125));
        assert_eq!(
            physics.scene(TERMINAL).unwrap().headline,
            "example-32b is resting"
        );
    }

    #[test]
    fn the_usual_is_learned_and_a_spike_barely_moves_it() {
        let mut set = example_facets(0);
        let mut physics = Physics::new(set.clone());
        for i in 1..60 {
            set.at_ms = i * 1_000;
            physics.observe(set.clone());
        }
        set.at_ms += 1_000;
        set.facets[6].value *= 10.0;
        physics.observe(set);
        let usual = physics.learned()["prompt"];
        assert!((2_300.0..2_400.0).contains(&usual), "{usual}");
    }

    #[test]
    fn deltas_apply_whole_or_not_at_all() {
        let mut set = example_facets(1);
        let mut delta = FacetDelta {
            model: set.model.clone(),
            at_ms: 2,
            set: BTreeMap::from([("tokens".into(), 99.0)]),
        };
        set.apply(&delta).unwrap();
        assert_eq!((set.facets[0].value, set.at_ms), (99.0, 2));
        delta.set = BTreeMap::from([("tokens".into(), 1.0), ("surprise".into(), 1.0)]);
        assert!(set.apply(&delta).is_err());
        assert_eq!(set.facets[0].value, 99.0);
    }

    #[test]
    fn bad_input_is_refused_with_a_reason() {
        let ok = serde_json::to_value(example_facets(0)).unwrap();
        FacetSet::decode(ok.to_string().as_bytes()).unwrap();
        for (path, value, reason) in [
            ("/model", serde_json::json!("../etc"), "model must be"),
            ("/schema", serde_json::json!("v9"), "schema must be"),
            ("/facets/1/id", serde_json::json!("tokens"), "used twice"),
            ("/facets/1/max", serde_json::json!(0), "above zero"),
            (
                "/facets/1/label",
                serde_json::json!("a\u{1b}[31m"),
                "label must be",
            ),
            ("/facets/1/hero", serde_json::json!(true), "one facet"),
            ("/facets", serde_json::json!([]), "1 to 24"),
        ] {
            let mut bad = ok.clone();
            *bad.pointer_mut(path)
                .unwrap_or(&mut serde_json::Value::Null) = value.clone();
            if path.ends_with("hero") {
                bad["facets"][1]["hero"] = value;
            }
            let error = FacetSet::decode(bad.to_string().as_bytes()).unwrap_err();
            assert!(error.0.contains(reason), "{path}: {error}");
        }
    }

    proptest! {
        #[test]
        fn every_layout_fits_without_overlap(
            values in proptest::collection::vec((0.0f64..1e9, 0usize..5, proptest::option::of(1.0f64..1e6)), 1..=MAX_FACETS),
            width in 20.0f64..400.0,
            height in 8.0f64..200.0,
        ) {
            let mut set = example_facets(0);
            let template = set.facets[1].clone();
            set.facets = values.iter().enumerate().map(|(i, (value, unit, max))| Facet {
                id: format!("f{i}"),
                value: *value,
                unit: ["", "s", "%", "tok/s", "B"][*unit].into(),
                max: *max,
                ..template.clone()
            }).collect();
            let s = scene(&set, Viewport { width, height, ..TERMINAL });
            prop_assert_eq!(1 + s.tiles.len() + s.hidden.len(), set.facets.len());
            let all: Vec<Rect> = std::iter::once(s.core.rect).chain(s.tiles.iter().map(|t| t.rect)).collect();
            for (i, a) in all.iter().enumerate() {
                prop_assert!(a.x >= -1e-6 && a.y >= -1e-6 && a.w > 0.0 && a.h > 0.0);
                prop_assert!(a.x + a.w <= width + 1e-6 && a.y + a.h <= height + 1e-6);
                for b in &all[i + 1..] {
                    prop_assert!(!a.overlaps(b), "{:?} {:?}", a, b);
                }
            }
            for t in s.tiles.iter().chain([&s.core]) {
                prop_assert!((0.0..=1.0).contains(&t.heat) && (0.0..=1.0).contains(&t.pace));
            }
        }

        #[test]
        fn a_glide_arrives_without_overshoot_at_any_frame_rate(
            from in -1e3f64..1e3, to in -1e3f64..1e3, dt in 0.001f64..3.0,
        ) {
            let mut g = Glide::resting(from);
            let mut far = (from - to).abs();
            for _ in 0..(12.0 / dt).ceil() as usize {
                g.step(to, dt, 0.4);
                let now = (g.at - to).abs();
                prop_assert!(now <= far + 1e-9, "moved away");
                prop_assert!((g.at - to) * (from - to) >= -1e-9, "overshot");
                far = now;
            }
            prop_assert!(g.settled(to, 1e-3));
        }
    }
}

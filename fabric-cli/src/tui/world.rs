#![forbid(unsafe_code)]
//! What lives on the planet: one server for each part of this machine worth caring for, and the
//! gardener who looks after them.
//!
//! The gardener comes from kennedy.mosoti.dev. Here its mood is a health summary, so it only naps
//! when every reading is fine and the collector is watching.

use fabric_core::facet::{FacetSet, State};
use fabric_core::{
    AlertSeverity, GpuDeviceStats, HostSnapshot, MountUsage, ProcessSample, SnapshotSource,
    sanitize_terminal_text,
};
use std::collections::{BTreeMap, HashMap};

const MAX_MOUNTS: usize = 4;
const MAX_FAILED_UNITS: usize = 2;

/// Programs that serve models. Matched against the executable or the script it runs.
const MODEL_SERVERS: [&str; 10] = [
    "llama-server",
    "ollama",
    "vllm",
    "sglang",
    "text-generation-launcher",
    "text-generation-server",
    "tabbyapi",
    "koboldcpp",
    "lemonade-server",
    "local-ai",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Trouble {
    pub severity: AlertSeverity,
    pub complaint: String,
    pub remedy: &'static str,
    /// The command the duck suggests.
    pub ask: String,
}

/// What a server stands for, which decides how it looks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    /// A failed service.
    #[default]
    Unit,
    Gpu,
    Model,
    Memory,
    Cpu,
    DiskIo,
    Mount,
    Agent,
    /// Fabric's own daemon.
    Collector,
}

/// What two samples in a row say about the pace of work.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rates {
    /// Busy share of all CPUs, 0 to 100.
    pub cpu_busy: Option<f64>,
    /// Bytes per second read from and written to physical disks.
    pub disk: Option<(f64, f64)>,
    /// CPUs' worth of work per process: 1.0 is one CPU fully busy.
    pub cores: HashMap<u32, f64>,
    /// Change in available memory, in bytes per second.
    pub memory: f64,
    /// Bytes per second by which each mount's use grew.
    pub growth: HashMap<String, f64>,
}

impl Rates {
    #[must_use]
    pub fn cores_of(&self, pids: impl IntoIterator<Item = u32>) -> f64 {
        pids.into_iter().filter_map(|p| self.cores.get(&p)).sum()
    }
}

/// The readings behind the picture, kept to answer questions about it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Facts {
    pub host: HostSnapshot,
    pub rates: Rates,
    /// Bytes per second by which each mount grew across the whole window, when that window is
    /// long enough to say.
    pub trends: BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Server {
    pub kind: Kind,
    pub name: String,
    pub value: String,
    /// How full or busy it is, 0 to 100. `None` when it has no natural limit.
    pub load: Option<u8>,
    /// How hard it is working right now, 0 to 100, which sets how fast its model moves.
    pub motion: u8,
    /// Present, but nothing reports on it.
    pub asleep: bool,
    pub trouble: Option<Trouble>,
}

/// What a meter counts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Unit {
    /// Hundredths of a percent.
    #[default]
    Share,
    Bytes,
    BytesPerSecond,
}

/// One line of recent history on a fixed scale.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Meter {
    pub label: &'static str,
    pub now: String,
    pub series: Vec<u64>,
    /// The value that fills the meter.
    pub full: u64,
    pub unit: Unit,
    /// The lowest and highest of every sample in the window, including ones between two bars.
    pub range: Option<(u64, u64)>,
}

impl Meter {
    #[must_use]
    pub fn format(&self, value: u64) -> String {
        match self.unit {
            Unit::Share => format!("{}%", (value + 50) / 100),
            Unit::Bytes => bytes(value),
            Unit::BytesPerSecond => rate(value as f64),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct World {
    pub source: SnapshotSource,
    pub hostname: String,
    pub clock: String,
    pub servers: Vec<Server>,
    pub meters: Vec<Meter>,
    /// What Fabric itself costs, or why that is unknown.
    pub footprint: String,
    /// Why the host could not be read.
    pub error: Option<String>,
    /// Counts the collector's samples, so its model stops when it does.
    pub beat: u32,
    pub facts: Option<Box<Facts>>,
    /// What running models say about themselves.
    pub models: Vec<FacetSet>,
}

impl Default for World {
    fn default() -> Self {
        Self {
            source: SnapshotSource::Unavailable,
            hostname: String::new(),
            clock: String::new(),
            servers: Vec::new(),
            meters: Vec::new(),
            footprint: String::new(),
            error: None,
            beat: 0,
            facts: None,
            models: Vec::new(),
        }
    }
}

impl World {
    /// Puts each model that describes itself on the planet, next to the hardware.
    #[must_use]
    pub fn with_models(mut self, sets: Vec<FacetSet>, now_ms: i64) -> Self {
        let after = self
            .servers
            .iter()
            .take_while(|s| s.kind == Kind::Gpu)
            .count();
        let described = sets.iter().map(|set| described(set, now_ms));
        self.servers.splice(after..after, described);
        self.models = sets;
        self
    }

    /// The server in the most trouble; ties go to the first.
    #[must_use]
    pub fn worst(&self) -> Option<usize> {
        let rank = |s: &Server| {
            s.trouble
                .as_ref()
                .map(|t| t.severity == AlertSeverity::Page)
        };
        (0..self.servers.len())
            .filter(|&i| self.servers[i].trouble.is_some())
            .rev()
            .max_by_key(|&i| rank(&self.servers[i]))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    Wander,
    Notice,
    Help,
    Celebrate,
    Nap,
    Dizzy,
}

impl Mood {
    pub const ALL: [Self; 6] = [
        Self::Wander,
        Self::Notice,
        Self::Help,
        Self::Celebrate,
        Self::Nap,
        Self::Dizzy,
    ];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Wander => "Wander",
            Self::Notice => "Notice",
            Self::Help => "Help",
            Self::Celebrate => "Celebrate",
            Self::Nap => "Nap",
            Self::Dizzy => "Dizzy",
        }
    }
}

/// Remembers which server it was helping, so it can tell new trouble from old and enjoy a fix.
#[derive(Debug, Default)]
pub struct Gardener {
    helping: Option<String>,
}

impl Gardener {
    /// Looks at the world and says how it feels. Call once for every new sample.
    pub fn look(&mut self, world: &World) -> Mood {
        if world.source == SnapshotSource::Unavailable {
            return Mood::Dizzy;
        }
        let worst = world.worst().map(|i| world.servers[i].name.clone());
        let before = std::mem::replace(&mut self.helping, worst);
        match (&before, &self.helping) {
            (old, Some(new)) if old.as_ref() == Some(new) => Mood::Help,
            (_, Some(_)) => Mood::Notice,
            (Some(_), None) => Mood::Celebrate,
            (None, None) if world.source == SnapshotSource::Sampled => Mood::Wander,
            (None, None) => Mood::Nap,
        }
    }

    /// The mood for a single picture, where nothing came before.
    #[must_use]
    pub fn glance(world: &World) -> Mood {
        match Self::default().look(world) {
            Mood::Notice => Mood::Help,
            mood => mood,
        }
    }
}

#[must_use]
pub fn thought(mood: Mood, world: &World) -> String {
    let trouble = world
        .worst()
        .and_then(|i| world.servers[i].trouble.as_ref());
    match (mood, trouble) {
        (Mood::Notice, Some(t)) => t.complaint.clone(),
        (Mood::Help, Some(t)) => format!("{} {}", t.complaint, t.remedy),
        (Mood::Celebrate, _) => "All better. A small, dignified celebration.".into(),
        (Mood::Nap, _) => "Nothing is broken, so it's having a nap. This is the goal.".into(),
        (Mood::Dizzy, _) => format!(
            "It can't see the machine: {}.",
            world.error.as_deref().unwrap_or("no reading arrived")
        ),
        _ => "Nothing looks broken, but nobody is keeping watch.".into(),
    }
}

/// What the duck would run next.
#[must_use]
pub fn advice(world: &World) -> Option<String> {
    let worst = world
        .worst()
        .and_then(|i| world.servers[i].trouble.as_ref());
    match worst {
        Some(t) => Some(t.ask.clone()),
        None if world.source == SnapshotSource::Sampled => Some("fabric daemon".into()),
        None if world.source == SnapshotSource::Unavailable => Some("fabric doctor".into()),
        None => None,
    }
}

fn described(set: &FacetSet, now_ms: i64) -> Server {
    let asleep = set.is_silent(now_ms);
    let core = &set.facets[set.hero()];
    let worst = set
        .facets
        .iter()
        .map(|f| (f.heat(None), f))
        .max_by(|a, b| a.0.total_cmp(&b.0))
        .filter(|(heat, _)| *heat >= 0.5 && !asleep);
    Server {
        kind: Kind::Model,
        name: set.model.clone(),
        value: if asleep {
            "gone quiet".into()
        } else {
            core.text()
        },
        motion: if asleep {
            0
        } else {
            whole(core.pace(None) * 100.0)
        },
        load: core.fraction().map(|f| whole(f * 100.0)),
        asleep,
        trouble: worst.map(|(_, f)| Trouble {
            severity: if f.state == State::Bad {
                AlertSeverity::Page
            } else {
                AlertSeverity::Ticket
            },
            complaint: format!("{}: {} is {}.", set.model, f.label, f.text()),
            remedy: "Looking over its shoulder.",
            ask: "fabric tui --model".into(),
        }),
    }
}

/// One server for each part of the machine, hardware first.
#[must_use]
pub fn servers(host: &HostSnapshot, rates: &Rates, daemon: bool, now_ms: i64) -> Vec<Server> {
    let mut out: Vec<Server> = host
        .gpus
        .iter()
        .map(|g| gpu(g, host.gpus.len() > 1))
        .collect();
    out.extend(model_servers(&host.processes, rates));
    out.push(memory(host, rates));
    let mut cpu = pressure(
        Kind::Cpu,
        "cpu",
        host.psi.cpu_some.avg10,
        (60.0, 90.0),
        "cpu",
    );
    if let Some(busy) = rates.cpu_busy {
        cpu.value = format!("{busy:.0}% busy");
        (cpu.load, cpu.motion) = (Some(whole(busy)), whole(busy));
    }
    out.push(cpu);
    let mut disk = pressure(
        Kind::DiskIo,
        "disk io",
        host.psi.io_some.avg10,
        (10.0, 40.0),
        "memory",
    );
    if let Some((read, written)) = rates.disk {
        disk.value = rate(read + written);
        disk.motion = flow(read + written);
    }
    out.push(disk);
    out.extend(mounts(&host.mounts, rates));
    let mut agents: BTreeMap<&str, (u64, f64)> = BTreeMap::new();
    for a in host.agents.iter().filter(|a| a.agent_name != "fabric") {
        let sum = agents.entry(&a.agent_name).or_default();
        sum.0 += a.rss_bytes;
        sum.1 += rates.cores_of(a.pids.iter().copied());
    }
    out.extend(agents.into_iter().map(|(name, (rss, cores))| Server {
        kind: Kind::Agent,
        name: name.into(),
        value: bytes(rss),
        motion: whole(cores * 100.0),
        ..Server::default()
    }));
    let failed = host.units.iter().filter(|u| u.active_state == "failed");
    out.extend(failed.take(MAX_FAILED_UNITS).map(|u| Server {
        name: u.name.clone(),
        value: "failed".into(),
        trouble: Some(Trouble {
            severity: AlertSeverity::Ticket,
            complaint: format!("{} fell over. It says it's fine.", u.name),
            remedy: "Plugging it back in. It was not fine.",
            ask: format!("systemctl --user status {}", u.name),
        }),
        ..Server::default()
    }));
    out.push(collector(host, daemon, now_ms));
    for s in &mut out {
        // Unit names, mount points, and process names come from the host.
        s.name = sanitize_terminal_text(&s.name);
        if let Some(t) = &mut s.trouble {
            t.complaint = sanitize_terminal_text(&t.complaint);
            t.ask = sanitize_terminal_text(&t.ask);
        }
    }
    out
}

fn gpu(g: &GpuDeviceStats, several: bool) -> Server {
    let name = if several {
        format!("gpu {}", g.card.trim_start_matches("card"))
    } else {
        "gpu".into()
    };
    let vram = g.vram_used_bytes.zip(g.vram_total_bytes);
    let mut value: Vec<String> = Vec::new();
    value.extend(g.busy_pct.map(|b| format!("{b:.0}%")));
    value.extend(g.temperature_c.map(|t| format!("{t:.0}C")));
    if value.is_empty() {
        value.extend(vram.map(|(used, _)| format!("{} vram", bytes(used))));
    }
    let hot = g.temperature_c.and_then(|t| {
        Some(Trouble {
            severity: above(t, 90.0, 100.0)?,
            complaint: format!("{name} is overheating at {t:.0}C."),
            remedy: "Fanning a hot server.",
            ask: "fabric query metrics --since 15m --where name=gpu.temperature".into(),
        })
    });
    Server {
        kind: Kind::Gpu,
        asleep: value.is_empty(),
        value: if value.is_empty() {
            "no readings".into()
        } else {
            value.join(" ")
        },
        load: g.busy_pct.map(whole),
        motion: g.busy_pct.map_or(0, whole),
        trouble: hot,
        name,
    }
}

/// The model server a process belongs to, from its executable or the script an interpreter runs.
pub fn model_server(p: &ProcessSample) -> Option<&'static str> {
    let base = |arg: &str| {
        arg.rsplit('/')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase()
    };
    let mut args = p.cmdline.split_whitespace();
    let first = args.next().map(base).unwrap_or_default();
    let script = if first.starts_with("python") {
        match args.next() {
            Some("-m") => args
                .next()
                .map(|module| base(module.split('.').next().unwrap_or_default())),
            Some(arg) if !arg.starts_with('-') => Some(base(arg)),
            _ => None,
        }
    } else {
        None
    };
    let comm = p.comm.to_ascii_lowercase();
    MODEL_SERVERS
        .into_iter()
        .find(|&known| comm == known || first == known || script.as_deref() == Some(known))
}

fn model_servers(processes: &[ProcessSample], rates: &Rates) -> impl Iterator<Item = Server> {
    let mut found: BTreeMap<&'static str, (u64, f64)> = BTreeMap::new();
    for p in processes {
        if let Some(name) = model_server(p) {
            let sum = found.entry(name).or_default();
            sum.0 += p.rss_bytes;
            sum.1 += rates.cores_of([p.pid]);
        }
    }
    found.into_iter().map(|(name, (rss, cores))| Server {
        kind: Kind::Model,
        name: name.into(),
        value: bytes(rss),
        // Serving from a GPU still keeps about one CPU busy, so one is full speed.
        motion: whole(cores * 100.0),
        ..Server::default()
    })
}

fn memory(host: &HostSnapshot, rates: &Rates) -> Server {
    let m = &host.memory;
    if m.mem_total_bytes == 0 {
        return Server {
            kind: Kind::Memory,
            name: "memory".into(),
            value: "no readings".into(),
            asleep: true,
            ..Server::default()
        };
    }
    let used = 100.0 - m.mem_available_bytes as f64 * 100.0 / m.mem_total_bytes as f64;
    let free = bytes(m.mem_available_bytes);
    let stalled = host.psi.memory_some.avg10;
    let severity = above(used, 90.0, 95.0).max(above(stalled, 10.0, 40.0));
    Server {
        kind: Kind::Memory,
        name: "memory".into(),
        value: format!("{free} free"),
        load: Some(whole(used)),
        motion: flow(rates.memory.abs()),
        trouble: severity.map(|severity| Trouble {
            severity,
            complaint: if above(used, 90.0, 95.0).is_some() {
                format!("Memory is thirsty: {free} left.")
            } else {
                format!("Programs spend {stalled:.0}% of their time waiting for memory.")
            },
            remedy: "Watering a thirsty server.",
            ask: "fabric blame memory".into(),
        }),
        asleep: false,
    }
}

/// Share of time some program was waiting on a resource.
fn pressure(kind: Kind, name: &str, stalled: f64, limits: (f64, f64), blame: &str) -> Server {
    Server {
        kind,
        name: name.into(),
        value: format!("{stalled:.0}% wait"),
        load: Some(whole(stalled)),
        motion: 0,
        trouble: above(stalled, limits.0, limits.1).map(|severity| Trouble {
            severity,
            complaint: format!("Programs spend {stalled:.0}% of their time waiting for {name}."),
            remedy: "Fanning a hot server.",
            ask: format!("fabric blame {blame}"),
        }),
        asleep: false,
    }
}

fn mounts(mounts: &[MountUsage], rates: &Rates) -> impl Iterator<Item = Server> {
    // Subvolumes and bind mounts of one filesystem report the same numbers.
    let mut distinct: Vec<&MountUsage> = Vec::new();
    for m in mounts.iter().filter(|m| m.total_bytes > 0) {
        if !distinct
            .iter()
            .any(|d| (d.total_bytes, d.available_bytes) == (m.total_bytes, m.available_bytes))
        {
            distinct.push(m);
        }
    }
    distinct.sort_by(|a, b| b.used_pct.total_cmp(&a.used_pct));
    distinct.into_iter().take(MAX_MOUNTS).map(|m| Server {
        kind: Kind::Mount,
        name: m.mount_point.clone(),
        value: format!("{:.0}% full", m.used_pct),
        load: Some(whole(m.used_pct)),
        motion: flow(rates.growth.get(&m.mount_point).copied().unwrap_or(0.0)),
        trouble: above(m.used_pct, 90.0, 97.0).map(|severity| Trouble {
            severity,
            complaint: format!(
                "{} is {:.0}% full, with {} left.",
                m.mount_point,
                m.used_pct,
                bytes(m.available_bytes)
            ),
            remedy: "Finding it some room.",
            ask: format!("fabric blame disk:{}", m.mount_point),
        }),
        asleep: false,
    })
}

fn collector(host: &HostSnapshot, daemon: bool, now_ms: i64) -> Server {
    let age_s = (now_ms - host.timestamp_unix_ms).max(0) / 1_000;
    Server {
        kind: Kind::Collector,
        name: "fabric".into(),
        value: if daemon {
            bytes(host.self_health.rss_bytes)
        } else {
            "not running".into()
        },
        load: None,
        motion: 0,
        asleep: !daemon,
        trouble: above(age_s as f64, 15.0, 60.0)
            .filter(|_| daemon)
            .map(|severity| Trouble {
                severity,
                complaint: format!("Fabric last looked {age_s} seconds ago."),
                remedy: "Plugging it back in. It was not fine.",
                ask: "fabric doctor".into(),
            }),
    }
}

fn above(value: f64, ticket: f64, page: f64) -> Option<AlertSeverity> {
    if value >= page {
        Some(AlertSeverity::Page)
    } else if value >= ticket {
        Some(AlertSeverity::Ticket)
    } else {
        None
    }
}

fn whole(pct: f64) -> u8 {
    pct.clamp(0.0, 100.0).round() as u8
}

/// Pace for a flow of bytes. Rates span many orders of magnitude, so each tenfold step above
/// 100 kB/s adds a quarter, and less than that counts as rest.
fn flow(bytes_per_second: f64) -> u8 {
    if bytes_per_second < 1e5 {
        0
    } else {
        whole((bytes_per_second / 1e5).log10() * 25.0 + 5.0)
    }
}

#[must_use]
pub fn rate(bytes_per_second: f64) -> String {
    if bytes_per_second < 1024.0 {
        "idle".into()
    } else if bytes_per_second < 1024.0 * 1024.0 {
        format!("{:.0}K/s", bytes_per_second / 1024.0)
    } else {
        format!("{}/s", bytes(bytes_per_second as u64))
    }
}

#[must_use]
pub fn bytes(value: u64) -> String {
    const MIB: f64 = 1024.0 * 1024.0;
    let mib = value as f64 / MIB;
    if mib >= 10.0 * 1024.0 {
        format!("{:.0}G", mib / 1024.0)
    } else if mib >= 1024.0 {
        format!("{:.1}G", mib / 1024.0)
    } else {
        format!("{mib:.0}M")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn calm_host() -> HostSnapshot {
        let mut host = HostSnapshot::default();
        host.memory.mem_total_bytes = 100;
        host.memory.mem_available_bytes = 60;
        host
    }

    fn world(host: &HostSnapshot, source: SnapshotSource) -> World {
        World {
            source,
            servers: servers(host, &Rates::default(), source == SnapshotSource::Daemon, 0),
            ..World::default()
        }
    }

    fn full_disk() -> HostSnapshot {
        let mut host = calm_host();
        host.mounts = vec![MountUsage {
            mount_point: "/data".into(),
            total_bytes: 100,
            used_pct: 95.0,
            ..MountUsage::default()
        }];
        host
    }

    #[test]
    fn the_gardener_notices_helps_celebrates_and_then_naps() {
        let calm = world(&calm_host(), SnapshotSource::Daemon);
        let trouble = world(&full_disk(), SnapshotSource::Daemon);
        let mut gardener = Gardener::default();
        let moods = [&calm, &trouble, &trouble, &calm, &calm].map(|w| gardener.look(w));
        assert_eq!(
            moods,
            [
                Mood::Nap,
                Mood::Notice,
                Mood::Help,
                Mood::Celebrate,
                Mood::Nap
            ]
        );
        assert_eq!(advice(&trouble).as_deref(), Some("fabric blame disk:/data"));
        assert_eq!(advice(&calm), None);
    }

    #[test]
    fn it_never_naps_when_nobody_is_watching() {
        let sampled = world(&calm_host(), SnapshotSource::Sampled);
        assert_eq!(Gardener::glance(&sampled), Mood::Wander);
        assert_eq!(advice(&sampled).as_deref(), Some("fabric daemon"));
        let blind = world(&calm_host(), SnapshotSource::Unavailable);
        assert_eq!(Gardener::glance(&blind), Mood::Dizzy);
    }

    #[test]
    fn a_critical_server_outranks_an_earlier_warning() {
        let mut host = full_disk();
        host.memory.mem_available_bytes = 8;
        host.mounts[0].used_pct = 99.0;
        let w = world(&host, SnapshotSource::Daemon);
        assert_eq!(w.servers[w.worst().unwrap()].name, "/data");
        host.mounts[0].used_pct = 95.0;
        let w = world(&host, SnapshotSource::Daemon);
        assert_eq!(
            w.servers[w.worst().unwrap()].name,
            "memory",
            "ties go first"
        );
    }

    #[test]
    fn a_silent_gpu_sleeps_and_a_busy_one_is_not_trouble() {
        let silent = gpu(&GpuDeviceStats::default(), false);
        assert!(silent.asleep && silent.trouble.is_none() && silent.load.is_none());
        let busy = gpu(
            &GpuDeviceStats {
                busy_pct: Some(100.0),
                vram_used_bytes: Some(24),
                vram_total_bytes: Some(24),
                temperature_c: Some(80.0),
                ..GpuDeviceStats::default()
            },
            false,
        );
        assert_eq!((busy.value.as_str(), &busy.trouble), ("100% 80C", &None));
    }

    #[test]
    fn model_servers_are_matched_by_program_not_by_mention() {
        let process = |comm: &str, cmdline: &str| ProcessSample {
            comm: comm.into(),
            cmdline: cmdline.into(),
            ..ProcessSample::default()
        };
        for (comm, cmdline, expected) in [
            (
                "llama-server",
                "/opt/llama-server -m x",
                Some("llama-server"),
            ),
            ("python3", "python3 -m vllm.entrypoints.api", Some("vllm")),
            (
                "python3",
                "/usr/bin/python3 /venv/bin/vllm serve",
                Some("vllm"),
            ),
            ("ollama", "/usr/local/bin/ollama serve", Some("ollama")),
            ("vim", "vim /etc/ollama", None),
            ("python3", "python3 -c vllm", None),
            ("", "", None),
        ] {
            assert_eq!(model_server(&process(comm, cmdline)), expected, "{cmdline}");
        }
    }

    #[test]
    fn one_filesystem_mounted_twice_is_one_server() {
        let mut host = full_disk();
        let mut again = host.mounts[0].clone();
        again.mount_point = "/home".into();
        host.mounts.push(again);
        assert_eq!(mounts(&host.mounts, &Rates::default()).count(), 1);
    }

    #[test]
    fn models_move_with_their_own_reading() {
        let mut host = full_disk();
        host.agents = vec![fabric_core::AgentSessionRecord {
            agent_name: "codex".into(),
            pids: vec![7],
            ..Default::default()
        }];
        let rates = Rates {
            cpu_busy: Some(37.0),
            disk: Some((0.0, 1e8)),
            cores: HashMap::from([(7, 0.5)]),
            ..Rates::default()
        };
        let motion = |rates: &Rates, name: &str| {
            let all = servers(&host, rates, true, 0);
            all.iter().find(|s| s.name == name).unwrap().motion
        };
        let names = ["cpu", "disk io", "codex", "/data", "memory"];
        assert_eq!(names.map(|n| motion(&rates, n)), [37, 80, 50, 0, 0]);
        assert_eq!(names.map(|n| motion(&Rates::default(), n)), [0; 5]);
    }
}

#![forbid(unsafe_code)]
//! Answers questions about this machine from what Fabric measured, and nothing else.
//!
//! A question is matched by the words in it. When no known word appears, the reply says so and
//! lists what can be asked, because a guess would look just like a measurement.

use super::world::{Facts, Kind, Meter, World, bytes, model_server, rate};
use fabric_core::facet::Facet;
use fabric_core::{BlameReport, BlameResource, MountUsage};
use std::collections::BTreeMap;

const TOP: usize = 5;
const DAY_S: f64 = 86_400.0;
/// Further out than this, a steady pace is not a forecast.
const MAX_FORECAST_DAYS: f64 = 60.0;

pub const EXAMPLES: [&str; 4] = [
    "what is using memory?",
    "is the gpu busy?",
    "will any disk fill up?",
    "open dashboard",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Line {
    /// The answer itself.
    Lead(String),
    Text(String),
    /// A ranked entry with an optional share of the whole, 0 to 100.
    Item(String, String, Option<u8>),
    Hint(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    Dashboard,
    Panels,
    Model,
    Host,
    Traces,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub lines: Vec<Line>,
    /// A page the question asked to open.
    pub open: Option<Page>,
}

pub type Blame<'a> = &'a dyn Fn(&BlameResource) -> Result<BlameReport, String>;

#[must_use]
pub fn answer(question: &str, world: &World, blame: Blame<'_>) -> Reply {
    let question = question.to_lowercase();
    let words: Vec<&str> = question
        .split(|c: char| !(c.is_alphanumeric() || "/-_.@".contains(c)))
        .map(|w| w.trim_end_matches('.'))
        .filter(|w| !w.is_empty())
        .collect();
    let any = |known: &[&str]| words.iter().any(|w| known.contains(w));

    if let Some(page) = page(&any) {
        return Reply {
            open: Some(page),
            ..Reply::default()
        };
    }
    if any(&["help", "commands"]) {
        return say(help());
    }
    // What a model says about itself comes first, since it needs no host reading.
    let about = facets_asked(&words, world);
    if !about.is_empty() {
        return say(about);
    }
    let Some(facts) = world.facts.as_deref() else {
        return say(vec![
            Line::Lead(format!(
                "Fabric can't read this machine: {}.",
                world.error.as_deref().unwrap_or("no reading arrived")
            )),
            Line::Hint("fabric doctor".into()),
        ]);
    };

    // The longest match, so /data/models is not mistaken for /data.
    let mount = facts
        .host
        .mounts
        .iter()
        .filter(|m| words.contains(&m.mount_point.to_lowercase().as_str()))
        .max_by_key(|m| m.mount_point.len());
    if let Some(m) = mount {
        return say(one_mount(m, facts, blame));
    }
    // A name from the picture, such as an agent or a failed service.
    let named = world
        .servers
        .iter()
        .find(|s| words.contains(&s.name.to_lowercase().as_str()));
    let lines = match named.map(|s| s.kind) {
        Some(Kind::Gpu) => gpus(world, facts),
        Some(Kind::Model) => models(world, facts),
        Some(Kind::Memory) => memory(world, facts),
        Some(Kind::Cpu) => cpu(world, facts),
        Some(Kind::Agent) => agents(facts),
        Some(Kind::Unit) => services(facts),
        Some(Kind::Collector) => fabric(world, facts),
        _ if any(&["gpu", "gpus", "vram", "cuda", "graphics", "card"]) => gpus(world, facts),
        _ if any(&["swap", "zram"]) => swap(facts, blame),
        _ if any(&["memory", "mem", "ram", "oom"]) => memory(world, facts),
        _ if any(&["io", "iops", "throughput", "reads", "writes"]) => disk_io(world, facts),
        _ if any(&[
            "disk", "disks", "space", "storage", "full", "fill", "mounts",
        ]) =>
        {
            disks(facts, blame)
        }
        _ if any(&["cpu", "cpus", "core", "cores", "processor", "load", "busy"]) => {
            cpu(world, facts)
        }
        _ if any(&["model", "models", "llm", "inference", "serving", "tokens"]) => {
            models(world, facts)
        }
        _ if any(&["agent", "agents"]) => agents(facts),
        _ if any(&["service", "services", "unit", "units", "failed", "systemd"]) => services(facts),
        _ if any(&["fabric", "collector", "daemon", "overhead"]) => fabric(world, facts),
        _ if any(&["process", "processes", "top"]) => {
            let mut lines = cpu(world, facts);
            lines.push(Line::Lead("By memory:".into()));
            lines.extend(top_memory(facts, TOP));
            lines
        }
        _ if any(&[
            "ok",
            "okay",
            "wrong",
            "status",
            "health",
            "healthy",
            "slow",
            "problem",
            "problems",
            "broken",
            "summary",
            "happening",
            "up",
            "trouble",
            "fine",
        ]) =>
        {
            overview(world, facts)
        }
        _ => {
            let mut lines = vec![Line::Lead(
                "I don't know that one. I can only answer from what Fabric measures.".into(),
            )];
            lines.extend(help());
            lines
        }
    };
    say(lines)
}

fn say(lines: Vec<Line>) -> Reply {
    Reply { lines, open: None }
}

fn page(any: &dyn Fn(&[&str]) -> bool) -> Option<Page> {
    if any(&["dashboard", "charts", "graphs"]) {
        Some(Page::Dashboard)
    } else if any(&["open", "show"]) && any(&["model", "models"]) {
        Some(Page::Model)
    } else if any(&["panels"]) {
        Some(Page::Panels)
    } else if any(&["traces", "trace"]) {
        Some(Page::Traces)
    } else if any(&["open", "show"]) && any(&["host"]) {
        Some(Page::Host)
    } else {
        None
    }
}

fn help() -> Vec<Line> {
    vec![
        Line::Text("Ask about gpu, cpu, memory, swap, disks, io, models, agents,".into()),
        Line::Text("services, or fabric. Naming a mount or an agent works too.".into()),
        Line::Text("To open a page: open model, dashboard, panels, traces, or host.".into()),
    ]
}

/// "Between 12% and 88% in the last 15 minutes."
fn history(world: &World, label: &str) -> Option<Line> {
    let m: &Meter = world.meters.iter().find(|m| m.label == label)?;
    let (low, high) = m.range?;
    Some(Line::Text(format!(
        "Between {} and {} in the last 15 minutes.",
        m.format(low),
        m.format(high)
    )))
}

fn facet_line(f: &Facet) -> Line {
    let share = f.fraction().map(|full| (full * 100.0).round() as u8);
    Line::Item(f.label.clone(), f.text(), share)
}

/// Facets whose whole label is in the question. One-word labels are left to the topics below,
/// because a word like "memory" more often means the machine.
fn facets_asked(words: &[&str], world: &World) -> Vec<Line> {
    let mut lines = Vec::new();
    for set in &world.models {
        for f in &set.facets {
            let label = f.label.to_lowercase();
            let parts: Vec<&str> = label.split_whitespace().collect();
            if parts.len() < 2 || !parts.iter().all(|p| words.contains(p)) {
                continue;
            }
            lines.push(Line::Lead(format!(
                "{}: {} is {}.",
                set.model,
                f.label,
                f.text()
            )));
            if let Some(value) = f.usual {
                let usual = Facet {
                    value,
                    max: None,
                    ..f.clone()
                };
                lines.push(Line::Text(format!("It is usually {}.", usual.text())));
            }
            if !f.note.is_empty() {
                lines.push(Line::Text(f.note.clone()));
            }
        }
    }
    lines
}

/// What each model says about itself, the most urgent thing first.
fn described(world: &World) -> Vec<Line> {
    let mut lines = Vec::new();
    for set in &world.models {
        let (headline, detail) = set.headline(&BTreeMap::new());
        lines.push(Line::Lead(headline));
        if !detail.is_empty() {
            lines.push(Line::Text(detail));
        }
    }
    lines
}

fn overview(world: &World, facts: &Facts) -> Vec<Line> {
    let troubled: Vec<_> = world
        .servers
        .iter()
        .filter_map(|s| s.trouble.as_ref())
        .collect();
    let mut lines = described(world);
    if troubled.is_empty() {
        lines.push(Line::Lead("Nothing has crossed a limit.".into()));
    }
    for t in troubled {
        lines.push(Line::Lead(t.complaint.clone()));
        lines.push(Line::Hint(t.ask.clone()));
    }
    for m in &world.meters {
        let share = share(*m.series.last().unwrap_or(&0), m.full);
        lines.push(Line::Item(m.label.into(), m.now.clone(), share));
    }
    if let Some(Line::Item(name, value, _)) = top_cpu(facts, 1).into_iter().next() {
        lines.push(Line::Text(format!("Busiest program: {name}, {value}.")));
    }
    lines
}

fn gpus(world: &World, facts: &Facts) -> Vec<Line> {
    if facts.host.gpus.is_empty() {
        return vec![Line::Lead("Fabric found no GPU on this machine.".into())];
    }
    let mut lines = Vec::new();
    for g in &facts.host.gpus {
        let mut parts = Vec::new();
        parts.extend(g.busy_pct.map(|b| format!("{b:.0}% busy")));
        parts.extend(g.temperature_c.map(|t| format!("{t:.0}C")));
        if parts.is_empty() {
            parts.push("present, but its driver reports nothing Fabric can read".into());
        }
        lines.push(Line::Lead(format!("{} is {}.", g.card, parts.join(" at "))));
        if let (Some(used), Some(total)) = (g.vram_used_bytes, g.vram_total_bytes) {
            lines.push(Line::Item(
                "vram".into(),
                format!("{} of {}", bytes(used), bytes(total)),
                share(used, total),
            ));
        }
    }
    lines.extend(history(world, "gpu"));
    lines.push(Line::Text(
        "Which program uses how much of it is not measured.".into(),
    ));
    lines
}

fn cpu(world: &World, facts: &Facts) -> Vec<Line> {
    let waiting = facts.host.psi.cpu_some.avg10;
    let busy = facts.rates.cpu_busy.map_or_else(
        || "CPU use needs a second sample, so ask again in a moment.".into(),
        |b| {
            format!(
                "{b:.0}% of {} CPUs is in use. Programs wait for one {waiting:.0}% of the time.",
                facts.host.work.cpus
            )
        },
    );
    let mut lines = vec![Line::Lead(busy)];
    lines.extend(history(world, "cpu"));
    lines.extend(top_cpu(facts, TOP));
    lines.extend(sampling_note(facts));
    lines
}

fn memory(world: &World, facts: &Facts) -> Vec<Line> {
    let m = &facts.host.memory;
    let used = m.mem_total_bytes.saturating_sub(m.mem_available_bytes);
    let mut lines = vec![Line::Lead(format!(
        "{} of {} is in use, {} is free.",
        bytes(used),
        bytes(m.mem_total_bytes),
        bytes(m.mem_available_bytes)
    ))];
    lines.extend(history(world, "memory"));
    lines.extend(top_memory(facts, TOP));
    lines.extend(sampling_note(facts));
    lines
}

fn swap(facts: &Facts, blame: Blame<'_>) -> Vec<Line> {
    let m = &facts.host.memory;
    if m.swap_total_bytes == 0 {
        return vec![Line::Lead("This machine has no swap.".into())];
    }
    let mut lines = vec![Line::Lead(format!(
        "{} of {} swap is in use.",
        bytes(m.swap_used_bytes),
        bytes(m.swap_total_bytes)
    ))];
    lines.extend(ranked(&BlameResource::Swap, blame));
    lines
}

fn disks(facts: &Facts, blame: Blame<'_>) -> Vec<Line> {
    let mut mounts: Vec<&MountUsage> = facts
        .host
        .mounts
        .iter()
        .filter(|m| m.total_bytes > 0)
        .collect();
    mounts.sort_by(|a, b| b.used_pct.total_cmp(&a.used_pct));
    let Some(fullest) = mounts.first() else {
        return vec![Line::Lead("Fabric found no disks to report on.".into())];
    };
    let mut lines = one_mount(fullest, facts, blame);
    for m in mounts.iter().skip(1).take(TOP) {
        lines.push(Line::Item(
            m.mount_point.clone(),
            format!("{} free", bytes(m.available_bytes)),
            Some(m.used_pct.clamp(0.0, 100.0) as u8),
        ));
    }
    lines
}

fn one_mount(m: &MountUsage, facts: &Facts, blame: Blame<'_>) -> Vec<Line> {
    let mut lines = vec![
        Line::Lead(format!(
            "{} is {:.0}% full, with {} left.",
            m.mount_point,
            m.used_pct,
            bytes(m.available_bytes)
        )),
        Line::Text(forecast(m, facts.trends.get(&m.mount_point).copied())),
    ];
    lines.extend(ranked(&BlameResource::Disk(m.mount_point.clone()), blame));
    lines
}

/// Where a disk is heading if the last 15 minutes repeat.
fn forecast(m: &MountUsage, trend: Option<f64>) -> String {
    let Some(per_second) = trend else {
        return "Fabric needs five minutes of history to say where it is heading.".into();
    };
    if per_second < 1.0 {
        return "It has not grown in the last 15 minutes.".into();
    }
    let days = m.available_bytes as f64 / per_second / DAY_S;
    let pace = format!(
        "It is growing by {} an hour",
        bytes((per_second * 3_600.0) as u64)
    );
    if days > MAX_FORECAST_DAYS {
        format!("{pace}, which leaves plenty of time.")
    } else if days >= 2.0 {
        format!("{pace}. At that pace it fills up in about {days:.0} days.")
    } else {
        let hours = days * 24.0;
        let left = if hours >= 2.0 {
            format!("{hours:.0} hours")
        } else {
            format!("{:.0} minutes", (hours * 60.0).max(1.0))
        };
        format!("{pace}. At that pace it fills up in about {left}.")
    }
}

fn disk_io(world: &World, facts: &Facts) -> Vec<Line> {
    let waiting = facts.host.psi.io_some.avg10;
    let mut lines = vec![Line::Lead(facts.rates.disk.map_or_else(
        || "Disk traffic needs a second sample, so ask again in a moment.".into(),
        |(read, written)| {
            format!(
                "Disks are moving {}. Programs wait for them {waiting:.0}% of the time.",
                rate(read + written).replace("idle", "almost nothing")
            )
        },
    ))];
    lines.extend(history(world, "disk io"));
    lines
}

fn models(world: &World, facts: &Facts) -> Vec<Line> {
    if !world.models.is_empty() {
        let mut lines = described(world);
        lines.extend(world.models.iter().flat_map(|m| &m.facets).map(facet_line));
        lines.push(Line::Hint("open model".into()));
        return lines;
    }
    let mut lines: Vec<Line> = facts
        .host
        .processes
        .iter()
        .filter_map(|p| {
            let name = model_server(p)?;
            let cores = facts.rates.cores_of([p.pid]);
            Some(Line::Item(
                format!("{name} ({})", p.pid),
                format!("{}, {}", bytes(p.rss_bytes), in_cpus(cores)),
                None,
            ))
        })
        .collect();
    let lead = match lines.len() {
        0 => "No model server is running that Fabric recognizes.".into(),
        1 => "One model server is running.".into(),
        n => format!("{n} model server processes are running."),
    };
    lines.insert(0, Line::Lead(lead));
    if let [g] = facts.host.gpus.as_slice()
        && let Some(busy) = g.busy_pct
    {
        lines.push(Line::Text(format!("The GPU is {busy:.0}% busy.")));
        lines.extend(history(world, "gpu"));
    }
    lines.push(Line::Text(
        "No runtime has described its model yet, so its speed and queue are unknown.".into(),
    ));
    lines
}

fn agents(facts: &Facts) -> Vec<Line> {
    let mut lines: Vec<Line> = facts
        .host
        .agents
        .iter()
        .filter(|a| a.agent_name != "fabric")
        .map(|a| {
            let cores = facts.rates.cores_of(a.pids.iter().copied());
            Line::Item(
                a.agent_name.clone(),
                format!("{}, {}", bytes(a.rss_bytes), in_cpus(cores)),
                None,
            )
        })
        .collect();
    let lead = match lines.len() {
        0 => "No coding agent is running that Fabric recognizes.".into(),
        1 => "One agent is running.".into(),
        n => format!("{n} agents are running."),
    };
    lines.insert(0, Line::Lead(lead));
    lines
}

fn services(facts: &Facts) -> Vec<Line> {
    if facts.host.units.is_empty() {
        return vec![Line::Lead("Fabric sees no services here.".into())];
    }
    let failed: Vec<_> = facts
        .host
        .units
        .iter()
        .filter(|u| u.active_state == "failed")
        .collect();
    let mut lines = vec![Line::Lead(match failed.len() {
        0 => format!("None of {} services has failed.", facts.host.units.len()),
        n => format!("{n} of {} services failed.", facts.host.units.len()),
    })];
    lines.extend(
        failed
            .iter()
            .take(TOP)
            .map(|u| Line::Hint(format!("systemctl --user status {}", u.name))),
    );
    lines
}

fn fabric(world: &World, facts: &Facts) -> Vec<Line> {
    let own = facts.rates.cores_of([facts.host.self_health.pid]);
    let mut lines = vec![Line::Lead(format!("{}.", world.footprint))];
    if facts.rates.cores.contains_key(&facts.host.self_health.pid) {
        lines.push(Line::Text(format!(
            "Right now it uses {:.1}% of one CPU.",
            own * 100.0
        )));
    }
    if world.footprint == "collector off" {
        lines.push(Line::Hint("fabric daemon".into()));
    }
    lines
}

fn ranked(resource: &BlameResource, blame: Blame<'_>) -> Vec<Line> {
    match blame(resource) {
        Ok(report) if report.entries.is_empty() => {
            vec![Line::Text("Fabric could not trace who is using it.".into())]
        }
        Ok(report) => report
            .entries
            .iter()
            .take(TOP)
            .map(|e| {
                Line::Item(
                    e.label.clone(),
                    bytes(e.contribution_value),
                    Some(e.share_pct.clamp(0.0, 100.0) as u8),
                )
            })
            .collect(),
        Err(reason) => vec![Line::Text(format!("Fabric could not trace it: {reason}"))],
    }
}

/// Programs by CPU, adding up processes that share a name.
#[must_use]
pub fn top_cpu(facts: &Facts, count: usize) -> Vec<Line> {
    let mut by_name: BTreeMap<&str, f64> = BTreeMap::new();
    for p in &facts.host.processes {
        *by_name.entry(&p.comm).or_default() += facts.rates.cores_of([p.pid]);
    }
    let mut all: Vec<_> = by_name.into_iter().filter(|(_, c)| *c >= 0.005).collect();
    all.sort_by(|a, b| b.1.total_cmp(&a.1));
    let cpus = f64::from(facts.host.work.cpus.max(1));
    all.into_iter()
        .take(count)
        .map(|(name, cores)| {
            let share = (cores * 100.0 / cpus).clamp(0.0, 100.0);
            Line::Item(name.into(), in_cpus(cores), Some(share as u8))
        })
        .collect()
}

/// Programs by resident memory, adding up processes that share a name.
#[must_use]
pub fn top_memory(facts: &Facts, count: usize) -> Vec<Line> {
    let mut by_name: BTreeMap<&str, u64> = BTreeMap::new();
    for p in &facts.host.processes {
        *by_name.entry(&p.comm).or_default() += p.rss_bytes;
    }
    let mut all: Vec<_> = by_name.into_iter().filter(|(_, rss)| *rss > 0).collect();
    all.sort_by_key(|(_, rss)| std::cmp::Reverse(*rss));
    let total = facts.host.memory.mem_total_bytes;
    all.into_iter()
        .take(count)
        .map(|(name, rss)| Line::Item(name.into(), bytes(rss), share(rss, total)))
        .collect()
}

fn sampling_note(facts: &Facts) -> Option<Line> {
    let sampled = facts.host.processes.len() as u64;
    (sampled < facts.host.processes_total).then(|| {
        Line::Text(format!(
            "Based on {sampled} of {} processes.",
            facts.host.processes_total
        ))
    })
}

fn in_cpus(cores: f64) -> String {
    if cores >= 0.995 {
        format!("{cores:.1} CPUs")
    } else {
        format!("{:.0}% of a CPU", cores * 100.0)
    }
}

fn share(part: u64, whole: u64) -> Option<u8> {
    (whole > 0 && part <= whole).then(|| (u128::from(part) * 100 / u128::from(whole)) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::live::TuiSource;
    use fabric_core::facet::example_facets;

    fn ask(question: &str) -> Reply {
        let mut source = TuiSource::Demo;
        let mut world = source.load_world();
        // The demo model changes with the clock.
        let models = std::mem::take(&mut world.models);
        world
            .servers
            .retain(|s| models.iter().all(|m| m.model != s.name));
        answer(question, &world, &|r| source.blame(r))
    }

    fn lead(question: &str) -> String {
        match ask(question).lines.into_iter().next() {
            Some(Line::Lead(text)) => text,
            other => panic!("{question}: {other:?}"),
        }
    }

    #[test]
    fn a_model_answers_for_itself_even_when_the_host_cannot_be_read() {
        let mut set = example_facets(0);
        set.facets[2].value = 2.9;
        let world = World::default().with_models(vec![set], 0);
        let blame = |_: &BlameResource| Err(String::new());
        let reply = answer("why is the first token slow?", &world, &blame);
        assert_eq!(
            reply.lines,
            [
                Line::Lead("example-32b: first token is 2.9 s.".into()),
                Line::Text("It is usually 400 ms.".into()),
            ]
        );
        assert_eq!(
            answer("open the model", &world, &blame).open,
            Some(Page::Model)
        );
    }

    #[test]
    fn plain_questions_reach_the_right_reading() {
        for (question, expected) in [
            ("What's using all my memory?", "26G of 64G is in use"),
            ("is the GPU busy", "card0 is 88% busy at 71C."),
            ("will any disk fill up?", "/models is 98% full"),
            ("how full is /", "/ is 42% full"),
            ("fabric blame disk:/models", "/models is 98% full"),
            ("tell me about llama-server", "One model server is running."),
            ("codex", "One agent is running."),
            ("is anything wrong?", "/models is 98% full"),
            ("do I have swap", "This machine has no swap."),
        ] {
            let lead = lead(question);
            assert!(lead.starts_with(expected), "{question}: {lead}");
        }
        let top = ask("memory").lines;
        assert!(top.contains(&Line::Item("llama-server".into(), "6.0G".into(), Some(9))));
    }

    #[test]
    fn a_growing_disk_gets_a_forecast_and_an_unknown_one_does_not() {
        let text = format!("{:?}", ask("/models").lines);
        assert!(text.contains("fills up in about 11 minutes"), "{text}");
        let text = format!("{:?}", ask("how full is /").lines);
        assert!(text.contains("needs five minutes of history"), "{text}");
    }

    #[test]
    fn unknown_questions_are_admitted_not_guessed() {
        assert!(lead("what is the weather").starts_with("I don't know that one."));
        assert!(ask("what is the weather").open.is_none());
    }

    #[test]
    fn pages_open_by_name_and_a_blind_fabric_says_so() {
        assert_eq!(ask("open the dashboard").open, Some(Page::Dashboard));
        assert_eq!(ask("show traces").open, Some(Page::Traces));
        let blind = World {
            error: Some("permission denied".into()),
            ..World::default()
        };
        let reply = answer("memory", &blind, &|_| Err("unused".into()));
        assert!(format!("{reply:?}").contains("permission denied"));
    }
}

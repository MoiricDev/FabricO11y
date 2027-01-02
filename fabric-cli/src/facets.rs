#![forbid(unsafe_code)]
//! `fabric facets`: where a model runtime plugs in.
//!
//! The current facets of each model live in one small file, replaced atomically. A reader needs no
//! daemon and a runtime needs no client library: it can pipe JSON lines here or write the file.

use clap::{Args as ClapArgs, Subcommand};
use fabric_core::facet::{
    FacetEvent, FacetSet, MAX_FACET_BYTES, Viewport, example_facets, is_model_name, solve,
};
use fabric_core::{StorageLayout, facet::FacetError};
use fabric_store::now_unix_ms;
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Facets are for eyes, so writing them more often than this only costs disk.
const WRITE_EVERY: Duration = Duration::from_millis(250);
const MAX_MODELS: usize = 16;

#[derive(Debug, ClapArgs)]
pub struct Args {
    #[command(subcommand)]
    command: Action,
}

#[derive(Debug, Subcommand)]
enum Action {
    /// Read JSON lines from stdin, each a snapshot or a delta, until the input ends.
    Feed,
    /// Check one snapshot on stdin and say what is wrong with it.
    Check,
    /// Print a sample snapshot that uses every instrument.
    Example,
    /// Project one inference turn JSON object on stdin into a validated `fabric.facets.v1` snapshot.
    ProjectTurn,
    /// Print the solved scene of a model: every instrument chosen, placed, and paced.
    Scene {
        model: String,
        #[arg(long, default_value_t = 1280.0)]
        width: f64,
        #[arg(long, default_value_t = 720.0)]
        height: f64,
    },
}

pub fn run(args: &Args, layout: impl FnOnce() -> Result<StorageLayout, String>) -> i32 {
    let result = match &args.command {
        Action::Feed => layout().and_then(|l| feed(&dir(&l), io::stdin().lock())),
        Action::Check => read_bounded(io::stdin().lock())
            .and_then(|raw| FacetSet::decode(&raw).map_err(|e| e.to_string()))
            .map(|set| {
                println!("ok: {} facets for {}", set.facets.len(), set.model);
            }),
        Action::Example => print_json(&example_facets(now_unix_ms())),
        Action::ProjectTurn => Err("unimplemented".into()),
        Action::Scene {
            model,
            width,
            height,
        } => layout().and_then(|l| scene(&dir(&l), model, *width, *height)),
    };
    match result {
        Ok(()) => 0,
        Err(reason) => {
            eprintln!("fabric facets: {reason}");
            2
        }
    }
}

#[must_use]
pub fn dir(layout: &StorageLayout) -> PathBuf {
    layout.data_dir().join("facets")
}

fn print_json(value: &impl serde::Serialize) -> Result<(), String> {
    let text = serde_json::to_string_pretty(value).map_err(|e| e.to_string())?;
    writeln!(io::stdout(), "{text}").map_err(|e| e.to_string())
}

fn read_bounded(input: impl Read) -> Result<Vec<u8>, String> {
    let mut raw = Vec::new();
    input
        .take(MAX_FACET_BYTES as u64 + 1)
        .read_to_end(&mut raw)
        .map_err(|e| e.to_string())?;
    Ok(raw)
}

fn scene(dir: &Path, model: &str, width: f64, height: f64) -> Result<(), String> {
    if !is_model_name(model) {
        return Err(FacetError("not a model name".into()).to_string());
    }
    if !(100.0..=20_000.0).contains(&width) || !(100.0..=20_000.0).contains(&height) {
        return Err("width and height must be from 100 to 20000".into());
    }
    let set = read(&dir.join(format!("{model}.json")))
        .ok_or_else(|| format!("nothing has described {model} yet"))?;
    let view = Viewport {
        width,
        height,
        min_tile: (220.0, 96.0),
        gap: 16.0,
    };
    let scene = solve(&set, &BTreeMap::new(), view).ok_or("the set has no facets")?;
    print_json(&scene)
}

/// Keeps the files up to date with the feed. One bad line is reported and skipped, so a slip in
/// the runtime does not end its feed.
fn feed(dir: &Path, mut input: impl BufRead) -> Result<(), String> {
    fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut sets: BTreeMap<String, (FacetSet, Option<Instant>, bool)> = BTreeMap::new();
    let mut line = Vec::new();
    let mut number = 0u64;
    loop {
        line.clear();
        let n = (&mut input)
            .take(MAX_FACET_BYTES as u64 + 1)
            .read_until(b'\n', &mut line)
            .map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        number += 1;
        if n > MAX_FACET_BYTES {
            return Err(format!("line {number} is over {MAX_FACET_BYTES} bytes"));
        }
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let model = match take_line(&mut sets, &line) {
            Ok(model) => model,
            Err(reason) => {
                eprintln!("fabric facets: line {number}: {reason}");
                continue;
            }
        };
        if let Some((set, written, unsaved)) = sets.get_mut(&model) {
            *unsaved = true;
            if written.is_none_or(|at| at.elapsed() >= WRITE_EVERY) {
                write(dir, set)?;
                (*written, *unsaved) = (Some(Instant::now()), false);
            }
        }
    }
    // The last word always lands, even inside the quiet period.
    for (set, _, _) in sets.values().filter(|(_, _, unsaved)| *unsaved) {
        write(dir, set)?;
    }
    Ok(())
}

fn take_line(
    sets: &mut BTreeMap<String, (FacetSet, Option<Instant>, bool)>,
    line: &[u8],
) -> Result<String, String> {
    let value: serde_json::Value = serde_json::from_slice(line).map_err(|e| e.to_string())?;
    // Decoded by shape, so an error names the real problem and not "no variant matched".
    if value.get("facets").is_some() {
        let set = FacetSet::decode(line).map_err(|e| e.to_string())?;
        if sets.len() >= MAX_MODELS && !sets.contains_key(&set.model) {
            return Err(format!("one feed carries at most {MAX_MODELS} models"));
        }
        let model = set.model.clone();
        let written = sets.remove(&model).and_then(|(_, at, _)| at);
        sets.insert(model.clone(), (set, written, true));
        return Ok(model);
    }
    let FacetEvent::Delta(delta) = serde_json::from_value(value)
        .map_err(|_| "send either a snapshot with \"facets\" or a delta with \"set\"")?
    else {
        return Err("a snapshot needs \"facets\"".into());
    };
    let (set, _, _) = sets.get_mut(&delta.model).ok_or_else(|| {
        format!(
            "{:?} was never described; send a snapshot first",
            delta.model
        )
    })?;
    set.apply(&delta).map_err(|e| e.to_string())?;
    Ok(delta.model)
}

fn write(dir: &Path, set: &FacetSet) -> Result<(), String> {
    let path = dir.join(format!("{}.json", set.model));
    let part = dir.join(format!(".{}.{}.part", set.model, std::process::id()));
    let bytes = serde_json::to_vec(set).map_err(|e| e.to_string())?;
    // Losing this in a crash is fine, because the runtime will say it again. So no fsync.
    fs::write(&part, bytes)
        .and_then(|()| fs::rename(&part, &path))
        .map_err(|e| format!("{}: {e}", path.display()))
}

fn read(path: &Path) -> Option<FacetSet> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > MAX_FACET_BYTES as u64 {
        return None;
    }
    let set = FacetSet::decode(&fs::read(path).ok()?).ok()?;
    (path.file_stem()?.to_str()? == set.model).then_some(set)
}

/// Every model with readable facets, by name.
#[must_use]
pub fn read_all(dir: &Path) -> Vec<FacetSet> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "json"))
        .collect();
    paths.sort();
    paths
        .iter()
        .filter_map(|p| read(p))
        .take(MAX_MODELS)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_feed_survives_bad_lines_and_keeps_the_last_word() {
        let base = std::env::var("TMPDIR").unwrap_or_else(|_| "/data/tmp".into());
        let dir = Path::new(&base).join(format!("fabric-facets-{}", std::process::id()));
        let first = serde_json::to_string(&example_facets(1)).unwrap();
        let lines = format!(
            "{first}\nnot json\n{{\"model\":\"ghost\",\"at_ms\":2,\"set\":{{}}}}\n\n\
             {{\"model\":\"example-32b\",\"at_ms\":3,\"set\":{{\"tokens\":7}}}}\n\
             {{\"model\":\"example-32b\",\"at_ms\":4,\"set\":{{\"nope\":7}}}}"
        );
        feed(&dir, lines.as_bytes()).unwrap();
        fs::write(dir.join("renamed.json"), &first).unwrap();
        let sets = read_all(&dir);
        assert_eq!(sets.len(), 1, "a file must be named after its model");
        assert_eq!((sets[0].facets[0].value, sets[0].at_ms), (7.0, 3));
        assert_eq!(
            fs::read_dir(&dir).unwrap().count(),
            2,
            "no partial files stay"
        );
        fs::remove_dir_all(&dir).unwrap();
    }
}

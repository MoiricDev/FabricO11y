//! Decoding of the collector's files.

use fabric_core::flight_deck::LiveStateStatus;
use fabric_store::PersistedLiveState;
use std::path::Path;
use std::{fs, io};

const MAX_OLAP_ENTRIES: usize = 20_000;

pub(super) fn describe(error: &io::Error) -> LiveStateStatus {
    match error.kind() {
        io::ErrorKind::NotFound => LiveStateStatus::Missing,
        io::ErrorKind::PermissionDenied => LiveStateStatus::Unreadable("permission denied".into()),
        _ => LiveStateStatus::Unreadable(error.to_string()),
    }
}

pub(super) fn parse_state(bytes: &[u8]) -> Result<PersistedLiveState, LiveStateStatus> {
    serde_json::from_slice(bytes).map_err(|error| {
        LiveStateStatus::Unreadable(if error.is_eof() {
            "the file is cut short".into()
        } else {
            format!(
                "bad JSON at line {}, column {}",
                error.line(),
                error.column()
            )
        })
    })
}

/// Unix seconds from a heartbeat file, which may hold seconds or milliseconds.
#[must_use]
pub fn parse_heartbeat(text: &str) -> Option<i64> {
    const FIRST_MS_VALUE: i64 = 100_000_000_000;
    let value: i64 = text.trim().parse().ok().filter(|value| *value > 0)?;
    Some(if value >= FIRST_MS_VALUE {
        value / 1_000
    } else {
        value
    })
}

/// Bytes and files under the Parquet directory. None when it is absent or too
/// large to walk, because a partial total would read as a real one.
pub(super) fn olap_footprint(root: &Path) -> Option<(u64, u64)> {
    let mut pending = vec![root.to_owned()];
    let (mut bytes, mut files, mut entries) = (0_u64, 0_u64, 0_usize);
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(dir).ok()? {
            entries += 1;
            if entries > MAX_OLAP_ENTRIES {
                return None;
            }
            // A file may be compacted away between listing and reading it.
            let Ok(entry) = entry else { continue };
            let Ok(meta) = entry.metadata() else { continue };
            if meta.is_dir() {
                pending.push(entry.path());
            } else if meta.is_file() {
                bytes += meta.len();
                files += 1;
            }
        }
    }
    Some((bytes, files))
}

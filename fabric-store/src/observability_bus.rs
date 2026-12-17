#![forbid(unsafe_code)]
//! Persistent Change Annotation Bus and Watchdog Heartbeat store (non-tmpfs).

use fabric_core::{ChangeAnnotation, ChangeAnnotationBus, ObservabilityError};
use std::fs::{self, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

/// File-backed Change Annotation Bus & Watchdog Heartbeat record under a non-tmpfs directory.
#[derive(Debug, Clone)]
pub struct ObservabilityBusStore {
    annotations_path: PathBuf,
    heartbeat_path: PathBuf,
}

impl ObservabilityBusStore {
    #[must_use]
    pub fn new(root: &Path) -> Self {
        Self {
            annotations_path: root.join("change_annotations.jsonl"),
            heartbeat_path: root.join("watchdog_heartbeat.txt"),
        }
    }

    /// Appends a validated Change Annotation as a single JSONL line (`O(L)`).
    pub fn append_annotation(&self, ann: &ChangeAnnotation) -> Result<(), String> {
        ann.validate()
            .map_err(|e: ObservabilityError| e.to_string())?;
        if let Some(parent) = self.annotations_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create bus dir: {e}"))?;
        }
        let line = serde_json::to_string(ann).map_err(|e| format!("serialize annotation: {e}"))?;
        let mut f = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.annotations_path)
            .map_err(|e| format!("open annotations bus: {e}"))?;
        writeln!(f, "{line}").map_err(|e| format!("write annotation: {e}"))?;
        f.sync_data().map_err(|e| format!("sync annotation: {e}"))?;
        Ok(())
    }

    /// Loads all persisted Change Annotations into a [`ChangeAnnotationBus`].
    pub fn load_bus(&self) -> Result<ChangeAnnotationBus, String> {
        let mut bus = ChangeAnnotationBus::new();
        if !self.annotations_path.exists() {
            return Ok(bus);
        }
        let f = fs::File::open(&self.annotations_path)
            .map_err(|e| format!("open annotations bus: {e}"))?;
        for line in BufReader::new(f).lines() {
            let line = line.map_err(|e| format!("read annotation line: {e}"))?;
            if line.trim().is_empty() {
                continue;
            }
            let ann: ChangeAnnotation =
                serde_json::from_str(&line).map_err(|e| format!("parse annotation: {e}"))?;
            bus.publish(ann).map_err(|e| e.to_string())?;
        }
        Ok(bus)
    }

    /// Atomically records the primary pipeline's latest Unix-second heartbeat.
    pub fn write_heartbeat_s(&self, unix_s: i64) -> Result<(), String> {
        if let Some(parent) = self.heartbeat_path.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("create heartbeat dir: {e}"))?;
        }
        let tmp = self.heartbeat_path.with_extension("tmp");
        fs::write(&tmp, format!("{unix_s}\n")).map_err(|e| format!("write heartbeat tmp: {e}"))?;
        fs::rename(&tmp, &self.heartbeat_path).map_err(|e| format!("rename heartbeat: {e}"))?;
        Ok(())
    }

    /// Reads the latest recorded Unix-second heartbeat, if present.
    pub fn read_heartbeat_s(&self) -> Result<Option<i64>, String> {
        if !self.heartbeat_path.exists() {
            return Ok(None);
        }
        let raw =
            fs::read_to_string(&self.heartbeat_path).map_err(|e| format!("read heartbeat: {e}"))?;
        let parsed = raw
            .trim()
            .parse::<i64>()
            .map_err(|e| format!("parse heartbeat: {e}"))?;
        Ok(Some(parsed))
    }
}

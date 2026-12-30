//! Projection manifest, segment integrity, and private-filesystem helpers.

use crate::Result;
use fabric::private_fs;
use fabric::query::ProjectionProgress;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::Path,
};

pub(crate) const MANIFEST: &str = "manifest.json";
pub(crate) const MAX_MANIFEST_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const MAX_MANIFEST_DEPTH: usize = 16;
pub(crate) const RESERVE: u64 = 64 * 1024;

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Segment {
    pub(crate) file: String,
    pub(crate) digest: String,
    pub(crate) bytes: u64,
    pub(crate) rows: u32,
    pub(crate) origin: String,
    pub(crate) runs: Vec<String>,
    pub(crate) min_ns: u64,
    pub(crate) max_ns: u64,
    pub(crate) min_source: u64,
    pub(crate) max_source: u64,
    pub(crate) schemas: Vec<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Manifest {
    pub(crate) version: u32,
    #[serde(default)]
    pub(crate) authority: Option<String>,
    pub(crate) transform: String,
    pub(crate) progress: ProjectionProgress,
    pub(crate) segments: Vec<Segment>,
    pub(crate) cursor_key: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Envelope {
    pub(crate) digest: String,
    pub(crate) manifest: Manifest,
}

pub(crate) fn err(e: impl std::fmt::Display) -> String {
    e.to_string()
}

pub(crate) fn file_digest(path: &Path) -> Result<String> {
    let mut file = File::open(path).map_err(err)?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 65536];
    loop {
        let n = file.read(&mut buf).map_err(err)?;
        if n == 0 {
            break;
        }
        hash.update(&buf[..n]);
    }
    Ok(private_fs::hex_encode(&hash.finalize()))
}

pub(crate) fn valid_segment_name(s: &str) -> bool {
    s.starts_with("segment-")
        && s.ends_with(".parquet")
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.'))
}

/// Refuse a write before it can consume the publication/recovery reserve.
pub(crate) struct LimitedFile<'a> {
    pub(crate) file: &'a mut File,
    pub(crate) remaining: u64,
}

impl Write for LimitedFile<'_> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let len = bytes.len() as u64;
        if len > self.remaining {
            return Err(std::io::Error::other("projection quota exhausted"));
        }
        let written = self.file.write(bytes)?;
        self.remaining -= written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.file.flush()
    }
}

pub(crate) fn ensure_private_directory(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            private_fs::create_private_dir_0700(path, true, false)?;
        }
        Err(error) => return Err(err(error)),
    }
    let metadata = fs::symlink_metadata(path).map_err(err)?;
    if !private_fs::is_private_dir_metadata(&metadata, rustix::process::geteuid().as_raw()) {
        return Err("projection directory must be owned, private and nonsymlink".into());
    }
    Ok(())
}

/// State lives under an owned private directory with one exclusive writer. Path
/// validation precedes opens; concurrent hostile replacement by that same owner
/// is outside this local state API's trust boundary.
pub(crate) fn regular_metadata(path: &Path) -> Result<Option<fs::Metadata>> {
    use std::os::unix::fs::MetadataExt;
    match fs::symlink_metadata(path) {
        Ok(metadata) => {
            if !metadata.is_file()
                || metadata.file_type().is_symlink()
                || metadata.uid() != rustix::process::geteuid().as_raw()
            {
                return Err(format!(
                    "projection path must be an owned regular nonsymlink file: {}",
                    path.display()
                ));
            }
            Ok(Some(metadata))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(err(error)),
    }
}

pub(crate) fn read_manifest(path: &Path, expected: usize) -> Result<(File, Vec<u8>)> {
    if expected > MAX_MANIFEST_BYTES {
        return Err("projection manifest byte limit exceeded".into());
    }
    let mut file = File::open(path).map_err(err)?;
    let mut bytes = vec![0; expected];
    file.read_exact(&mut bytes).map_err(err)?;
    let mut extra = [0];
    if file.read(&mut extra).map_err(err)? != 0 {
        return Err("projection manifest changed size".into());
    }
    Ok((file, bytes))
}

struct ManifestHash {
    hash: Sha256,
    remaining: usize,
}

impl Write for ManifestHash {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len() > self.remaining {
            return Err(std::io::Error::other(
                "projection manifest byte limit exceeded",
            ));
        }
        self.hash.update(bytes);
        self.remaining -= bytes.len();
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) fn manifest_digest(manifest: &Manifest, limit: usize) -> Result<String> {
    let mut writer = ManifestHash {
        hash: Sha256::new(),
        remaining: limit.min(MAX_MANIFEST_BYTES),
    };
    serde_json::to_writer(&mut writer, manifest).map_err(err)?;
    Ok(private_fs::hex_encode(&writer.hash.finalize()))
}

pub(crate) struct ManifestBuffer {
    pub(crate) bytes: Vec<u8>,
    pub(crate) limit: usize,
}

impl Write for ManifestBuffer {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let length = self
            .bytes
            .len()
            .checked_add(bytes.len())
            .ok_or_else(|| std::io::Error::other("projection manifest byte limit exceeded"))?;
        if length > self.limit {
            return Err(std::io::Error::other(
                "projection manifest byte limit exceeded",
            ));
        }
        if length > self.bytes.capacity() {
            let capacity = length.next_power_of_two().min(self.limit);
            self.bytes
                .try_reserve_exact(capacity - self.bytes.len())
                .map_err(|error| std::io::Error::other(error.to_string()))?;
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub(crate) fn bounded_json(value: &impl Serialize, limit: usize) -> Result<Vec<u8>> {
    let mut writer = ManifestBuffer {
        bytes: Vec::new(),
        limit: limit.min(MAX_MANIFEST_BYTES),
    };
    serde_json::to_writer(&mut writer, value).map_err(err)?;
    Ok(writer.bytes)
}

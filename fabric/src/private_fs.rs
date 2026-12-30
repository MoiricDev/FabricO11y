//! Shared private filesystem, exclusive file-lock, and SHA-256 hex helpers.

use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::Path,
};

/// Releases an advisory `flock` on drop so sibling `fork()`s do not pin the lock inode.
pub struct ExclusiveLock(File);

impl ExclusiveLock {
    pub fn new(file: File) -> Self {
        Self(file)
    }
}

impl Drop for ExclusiveLock {
    fn drop(&mut self) {
        let _ = rustix::fs::flock(&self.0, rustix::fs::FlockOperation::Unlock);
    }
}

pub fn hex_encode(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(&Sha256::digest(bytes))
}

pub fn is_private_dir_metadata(meta: &fs::Metadata, expected_uid: u32) -> bool {
    meta.is_dir()
        && !meta.file_type().is_symlink()
        && meta.uid() == expected_uid
        && meta.permissions().mode() & 0o077 == 0
}

pub fn is_private_file_metadata(meta: &fs::Metadata, expected_uid: u32) -> bool {
    meta.is_file()
        && !meta.file_type().is_symlink()
        && meta.uid() == expected_uid
        && meta.permissions().mode() & 0o077 == 0
}

pub fn create_private_dir_0700(
    path: &Path,
    recursive: bool,
    sync_parent: bool,
) -> Result<(), String> {
    use rustix::fs::{Mode, OFlags, fchmod};
    let mut builder = DirBuilder::new();
    builder.recursive(recursive).mode(0o700);
    builder.create(path).map_err(|e| e.to_string())?;
    let dir_fd = rustix::fs::open(
        path,
        OFlags::RDONLY | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| e.to_string())?;
    fchmod(&dir_fd, Mode::from_raw_mode(0o700)).map_err(|e| e.to_string())?;
    if sync_parent && let Some(parent) = path.parent() {
        File::open(parent)
            .and_then(|f| f.sync_all())
            .map_err(|e| e.to_string())?;
    }
    Ok(())
}

pub fn enforce_private_file_mode(file: &File, label: &str) -> Result<(), String> {
    let st = rustix::fs::fstat(file).map_err(|e| e.to_string())?;
    if ((st.st_mode as u32) & 0o777) != 0o600 {
        rustix::fs::fchmod(file, rustix::fs::Mode::from_raw_mode(0o600))
            .map_err(|e| format!("failed setting 0600 on {label}: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_and_sha256_match_known_vectors() {
        assert_eq!(hex_encode(&[0x00, 0x0f, 0xa5, 0xff]), "000fa5ff");
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }

    #[test]
    fn create_private_dir_sets_0700_and_validates_metadata() {
        let scratch = std::env::var_os("TMPDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("/var/tmp"));
        let root = tempfile::tempdir_in(scratch).unwrap();
        let target = root.path().join("nested/private");
        create_private_dir_0700(&target, true, true).unwrap();
        let meta = fs::symlink_metadata(&target).unwrap();
        let uid = rustix::process::getuid().as_raw();
        assert!(is_private_dir_metadata(&meta, uid));
        assert!(!is_private_file_metadata(&meta, uid));
    }
}

//! Shared private filesystem, exclusive file-lock, and SHA-256 hex helpers.

use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File},
    io::{self, IoSliceMut, Read},
    os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt},
    path::Path,
};

// Linux 7.3+/7.4 RWF_DONTCACHE drops read pages from the page cache on completion.
const RWF_DONTCACHE: u32 = 0x80;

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
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    hex_encode(&Sha256::digest(bytes))
}

/// Computes SHA-256 while requesting `RWF_DONTCACHE` via `preadv2` so large
/// startup verification scans do not evict hot working-set pages. Falls back
/// cleanly to standard reads plus `fadvise(DontNeed)` on older kernels/filesystems.
pub fn sha256_file_dontcache(path: &Path) -> Result<String, String> {
    use rustix::fs::{Advice, fadvise};
    use rustix::io::{Errno, ReadWriteFlags, preadv2};

    let mut file = File::open(path).map_err(|e| e.to_string())?;
    let mut hash = Sha256::new();
    let mut buf = [0u8; 65536];
    let mut offset = 0u64;
    let mut use_dontcache = true;

    loop {
        if use_dontcache {
            let flags = ReadWriteFlags::from_bits_retain(RWF_DONTCACHE);
            let res = {
                let mut iov = [IoSliceMut::new(&mut buf)];
                preadv2(&file, &mut iov, offset, flags)
            };
            match res {
                Ok(0) => break,
                Ok(n) => {
                    hash.update(&buf[..n]);
                    offset = offset.saturating_add(n as u64);
                }
                Err(Errno::INTR) => continue,
                Err(Errno::OPNOTSUPP | Errno::INVAL | Errno::NOSYS) => {
                    use_dontcache = false;
                }
                Err(e) => return Err(io::Error::from(e).to_string()),
            }
        } else {
            let res = {
                let mut iov = [IoSliceMut::new(&mut buf)];
                preadv2(&file, &mut iov, offset, ReadWriteFlags::empty())
            };
            match res {
                Ok(0) => break,
                Ok(n) => {
                    hash.update(&buf[..n]);
                    offset = offset.saturating_add(n as u64);
                }
                Err(Errno::INTR) => continue,
                Err(Errno::NOSYS | Errno::OPNOTSUPP | Errno::INVAL) => {
                    // Fallback to sequential read from current offset if preadv2 itself is unavailable.
                    use std::io::{Seek, SeekFrom};
                    file.seek(SeekFrom::Start(offset))
                        .map_err(|e| e.to_string())?;
                    loop {
                        match file.read(&mut buf) {
                            Ok(0) => break,
                            Ok(n) => hash.update(&buf[..n]),
                            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                            Err(e) => return Err(e.to_string()),
                        }
                    }
                    break;
                }
                Err(e) => return Err(io::Error::from(e).to_string()),
            }
        }
    }

    if !use_dontcache {
        let _ = fadvise(&file, 0, None, Advice::DontNeed);
    }
    Ok(hex_encode(&hash.finalize()))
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
    match fs::symlink_metadata(path) {
        Ok(_) => return Err(format!("directory already exists: {}", path.display())),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.to_string()),
    }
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
    if rustix::fs::FileType::from_raw_mode(st.st_mode as _) != rustix::fs::FileType::RegularFile
        || st.st_uid != rustix::process::geteuid().as_raw()
    {
        return Err(format!(
            "{label} must be an owned regular file before enforcing 0600"
        ));
    }
    if ((st.st_mode as u32) & 0o7777) != 0o600 {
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
    fn create_private_dir_sets_0700_and_rejects_existing_path() {
        let scratch = std::env::var_os("TMPDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("/var/tmp"));
        let root = tempfile::tempdir_in(scratch).unwrap();
        let target = root.path().join("nested/private");
        create_private_dir_0700(&target, true, true).unwrap();
        let meta = fs::symlink_metadata(&target).unwrap();
        let uid = rustix::process::geteuid().as_raw();
        assert!(is_private_dir_metadata(&meta, uid));
        assert!(!is_private_file_metadata(&meta, uid));
        assert!(create_private_dir_0700(&target, true, false).is_err());
    }

    #[test]
    fn sha256_file_dontcache_matches_in_memory_hash() {
        let scratch = std::env::var_os("TMPDIR")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| std::path::PathBuf::from("/var/tmp"));
        let root = tempfile::tempdir_in(scratch).unwrap();

        for len in [0usize, 17, 65536, 150_000] {
            let path = root.path().join(format!("sample-{len}.bin"));
            let data: Vec<u8> = (0..len).map(|i| (i.wrapping_mul(31) % 251) as u8).collect();
            fs::write(&path, &data).unwrap();
            assert_eq!(sha256_file_dontcache(&path).unwrap(), sha256_hex(&data));
        }
    }
}

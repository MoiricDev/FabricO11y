//! `fabric tui --validate-dashboard`.

use super::{emit_json_error, is_smuggled_flag};
use fabric_app::{FabricApp, MAX_OBSERVABILITY_INPUT_BYTES};
use serde_json::json;
use std::fs;
use std::io::{self, Read, Write};
use std::os::unix::fs::FileTypeExt;
use std::path::Path;

pub(super) fn validate(input: &str) -> i32 {
    let raw = match read_bounded_input(input, MAX_OBSERVABILITY_INPUT_BYTES) {
        Ok(bytes) => bytes,
        Err((code, msg, exit_code)) => return emit_json_error(code, &msg, exit_code),
    };

    match FabricApp::validate_dashboard_spec_json(&raw) {
        Ok(spec) => {
            let out = json!({
                "schema_version": "fabric.cli.v1",
                "command": "tui",
                "ok": true,
                "data": {
                    "validated": true,
                    "dashboard_id": spec.id,
                    "tier": spec.tier.as_u8(),
                    "panel_count": spec.panels.len(),
                    "annotations_enabled": spec.annotations_enabled,
                }
            });
            let _ = serde_json::to_writer_pretty(io::stdout().lock(), &out);
            let _ = writeln!(io::stdout().lock());
            0
        }
        Err(err) => {
            let exit_code = if err.is_syntax() { 2 } else { 3 };
            emit_json_error(err.code(), err.message(), exit_code)
        }
    }
}

fn is_unsafe_file_type(ft: fs::FileType) -> bool {
    ft.is_fifo()
        || ft.is_socket()
        || ft.is_char_device()
        || ft.is_block_device()
        || ft.is_symlink()
        || ft.is_dir()
}

fn read_bounded_input(
    input: &str,
    max_bytes: usize,
) -> Result<Vec<u8>, (&'static str, String, i32)> {
    if is_smuggled_flag(input) {
        return Err((
            "obs-flag-smuggling",
            "invalid flag-like input path".into(),
            2,
        ));
    }
    if input == "-" {
        let mut buf = Vec::new();
        io::stdin()
            .take((max_bytes as u64).saturating_add(1))
            .read_to_end(&mut buf)
            .map_err(|e| ("obs-io-error", format!("read stdin: {e}"), 1))?;
        if buf.len() > max_bytes {
            return Err((
                "obs-input-too-large",
                format!("stdin exceeds {max_bytes} bytes"),
                2,
            ));
        }
        return Ok(buf);
    }
    let path = Path::new(input);
    let lmeta =
        fs::symlink_metadata(path).map_err(|e| ("obs-io-error", format!("stat: {e}"), 1))?;
    if is_unsafe_file_type(lmeta.file_type()) {
        return Err((
            "obs-unsafe-input-file",
            "refusing non-regular file".into(),
            1,
        ));
    }
    let meta = fs::metadata(path).map_err(|e| ("obs-io-error", format!("stat: {e}"), 1))?;
    if !meta.is_file() || is_unsafe_file_type(meta.file_type()) {
        return Err((
            "obs-unsafe-input-file",
            "refusing non-regular target".into(),
            1,
        ));
    }
    let file = fs::File::open(path).map_err(|e| ("obs-io-error", format!("open: {e}"), 1))?;
    let mut buf = Vec::new();
    file.take((max_bytes as u64).saturating_add(1))
        .read_to_end(&mut buf)
        .map_err(|e| ("obs-io-error", format!("read: {e}"), 1))?;
    if buf.len() > max_bytes {
        return Err((
            "obs-input-too-large",
            format!("file exceeds {max_bytes} bytes"),
            2,
        ));
    }
    Ok(buf)
}

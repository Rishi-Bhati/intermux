//! Embedded third-party notices (gzip-compressed at build time by `scripts/make-notices.py`).

use flate2::read::GzDecoder;
use std::io::Read;
use std::path::PathBuf;
use std::sync::OnceLock;

/// Gzip-compressed `THIRD_PARTY_NOTICES.md`; empty in a development build made without `INTERMUX_NOTICES_GZ`.
pub static NOTICES_GZ: &[u8] =
    include_bytes!(concat!(env!("OUT_DIR"), "/THIRD_PARTY_NOTICES.md.gz"));

const MISSING_MESSAGE: &str = "Third-party notices were not embedded in this build.";

/// The full uncompressed Markdown text, decompressed once on demand.
pub fn text() -> &'static str {
    static TEXT: OnceLock<String> = OnceLock::new();
    TEXT.get_or_init(|| {
        if NOTICES_GZ.is_empty() {
            return MISSING_MESSAGE.to_string();
        }
        let mut decoder = GzDecoder::new(NOTICES_GZ);
        let mut out = String::new();
        match decoder.read_to_string(&mut out) {
            Ok(_) if !out.is_empty() => out,
            _ => MISSING_MESSAGE.to_string(),
        }
    })
}

/// Whether a compressed notices file was embedded at build time.
pub fn is_embedded() -> bool {
    !NOTICES_GZ.is_empty()
}

/// Short licence-group summary lines parsed from the top of `THIRD_PARTY_NOTICES.md`.
pub fn summary_lines() -> Vec<String> {
    if NOTICES_GZ.is_empty() {
        return vec![MISSING_MESSAGE.to_string()];
    }
    let mut lines = Vec::new();
    for raw in text().lines() {
        if raw.starts_with("---") {
            break;
        }
        if let Some(rest) = raw.strip_prefix("- [")
            && let Some(end) = rest.find("](")
        {
            let group = &rest[..end];
            let tail = rest
                .find(") — ")
                .map(|i| &rest[i + ") — ".len()..])
                .unwrap_or("");
            if tail.is_empty() {
                lines.push(group.to_string());
            } else {
                lines.push(format!("{group} — {tail}"));
            }
        }
    }
    if lines.is_empty() {
        lines.push("Open the full file to read all notices and licence texts.".to_string());
    }
    lines
}

/// Locate an installed `THIRD_PARTY_NOTICES.md` on disk, or write the embedded text to a temp file.
pub fn local_file() -> Result<PathBuf, String> {
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for rel in ["THIRD_PARTY_NOTICES.md", "licenses/THIRD_PARTY_NOTICES.md"] {
            let candidate = dir.join(rel);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }
    #[cfg(unix)]
    for path in [
        "/usr/share/licenses/intermux/THIRD_PARTY_NOTICES.md",
        "/usr/share/doc/intermux/THIRD_PARTY_NOTICES.md",
    ] {
        let candidate = PathBuf::from(path);
        if candidate.is_file() {
            return Ok(candidate);
        }
    }
    if !is_embedded() {
        return Err(MISSING_MESSAGE.to_string());
    }
    let path = std::env::temp_dir().join("intermux-THIRD_PARTY_NOTICES.md");
    std::fs::write(&path, text().as_bytes())
        .map_err(|e| format!("Could not write {}: {e}", path.display()))?;
    Ok(path)
}

/// Open the full notices text with the system's default viewer (offline, no network).
pub fn open_full_text() -> Result<PathBuf, String> {
    let path = local_file()?;
    #[cfg(target_os = "windows")]
    let status = std::process::Command::new("cmd")
        .args(["/C", "start", ""])
        .arg(&path)
        .spawn()
        .map_err(|e| format!("Could not open {}: {e}", path.display()))?;
    #[cfg(not(target_os = "windows"))]
    let status = {
        let mut command = std::process::Command::new("xdg-open");
        intermux_common::env::apply_clean_env(&mut command);
        command
            .arg(&path)
            .spawn()
            .map_err(|e| format!("Could not open {}: {e}", path.display()))?
    };
    let _ = status;
    Ok(path)
}

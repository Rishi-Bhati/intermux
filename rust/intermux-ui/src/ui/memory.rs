//! What the window remembers between runs (`ui.json`): its size, the page, whether Details is
//! open, the selected row, the lane order, the last notice shown and the last custom DNS.
//! A missing or unreadable file means defaults; writes go through a temporary file and a rename.

use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct UiMemory {
    pub window: Option<[f32; 2]>,
    pub page: String,
    pub details_open: Option<bool>,
    pub selected: Option<String>,
    pub lane_order: Vec<String>,
    pub last_notice: Option<u64>,
    pub last_dns: Option<String>,
    /// How many times the window was opened, whether a route has ever worked, and the release
    /// ("3.0") that last showed the newsletter card: it waits until InterMux has been useful.
    pub opens: u32,
    pub routed: bool,
    pub newsletter_asked: Option<String>,
}

/// `%LOCALAPPDATA%\InterMux\ui.json` on Windows, `$XDG_CONFIG_HOME/intermux/ui.json` (or
/// `~/.config/intermux/ui.json`) elsewhere. A file location, so it follows the OS.
pub fn default_path() -> Option<PathBuf> {
    if cfg!(windows) {
        let base = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
        return Some(PathBuf::from(base).join("InterMux").join("ui.json"));
    }
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            std::env::var_os("HOME")
                .filter(|v| !v.is_empty())
                .map(|home| PathBuf::from(home).join(".config"))
        })?;
    Some(base.join("intermux").join("ui.json"))
}

/// The remembered state, or defaults when the file is missing, unreadable or not valid JSON.
pub fn load(path: &Path) -> UiMemory {
    let Ok(text) = std::fs::read(path) else {
        return UiMemory::default();
    };
    if text.len() > 256 * 1024 {
        return UiMemory::default();
    }
    let mut memory: UiMemory = serde_json::from_slice(&text).unwrap_or_default();
    // Keep only sizes a window can have.
    memory.window = memory.window.filter(|[w, h]| {
        w.is_finite()
            && h.is_finite()
            && (200.0..=16_384.0).contains(w)
            && (200.0..=16_384.0).contains(h)
    });
    memory.lane_order.truncate(256);
    memory
}

/// Writes the file atomically: a temporary file in the same folder, flushed, then renamed over.
pub fn save(path: &Path, memory: &UiMemory) -> io::Result<()> {
    let dir = path.parent().ok_or_else(|| io::Error::other("no folder"))?;
    std::fs::create_dir_all(dir)?;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = dir.join(format!(".ui.json.{}.{n}.tmp", std::process::id()));
    let result = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(&serde_json::to_vec_pretty(memory).map_err(io::Error::other)?)?;
        file.write_all(b"\n")?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("intermux-ui-memory-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn saves_and_loads_through_a_new_folder() {
        let dir = folder("roundtrip");
        let path = dir.join("intermux").join("ui.json");
        let memory = UiMemory {
            window: Some([1100.0, 700.0]),
            page: "settings".into(),
            details_open: Some(false),
            selected: Some("lane:wlan0".into()),
            lane_order: vec!["eth0".into(), "wlan0".into()],
            last_notice: Some(17),
            last_dns: Some("9.9.9.9".into()),
            opens: 4,
            routed: true,
            newsletter_asked: Some("3.0".into()),
        };
        save(&path, &memory).unwrap();
        assert_eq!(load(&path), memory);
        // No temporary file is left behind.
        let names: Vec<_> = std::fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("ui.json")]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_corrupt_or_odd_files_mean_defaults() {
        let dir = folder("corrupt");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("ui.json");
        assert_eq!(load(&path), UiMemory::default());
        std::fs::write(&path, b"{\"page\": \"routes\", \"window\": [").unwrap();
        assert_eq!(load(&path), UiMemory::default());
        std::fs::write(&path, b"[1, 2, 3]").unwrap();
        assert_eq!(load(&path), UiMemory::default());
        std::fs::write(
            &path,
            b"{\"page\": \"vpn\", \"window\": [5, 99999], \"unknown\": true}",
        )
        .unwrap();
        let memory = load(&path);
        assert_eq!(memory.page, "vpn");
        assert_eq!(memory.window, None);
        // A corrupt file is replaced by the next save.
        std::fs::write(&path, b"\xff\xfe garbage").unwrap();
        save(
            &path,
            &UiMemory {
                page: "settings".into(),
                ..UiMemory::default()
            },
        )
        .unwrap();
        assert_eq!(load(&path).page, "settings");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

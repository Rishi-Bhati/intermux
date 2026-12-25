//! "Ask in the window": the tray leaves a small file naming the app and the network, then opens the
//! window, which takes the file and shows its usual "Application running" question. The file only
//! opens a question; nothing is changed until the user answers it.
use serde::{Deserialize, Serialize};
use std::{
    io,
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// A request the window did not take by then is dropped, so an old one never pops up later.
pub const MAX_AGE_SECS: u64 = 60;
const MAX_BYTES: u64 = 64 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MoveRequest {
    pub iface: String,
    pub app: String,
    pub to: String,
    /// UTC seconds.
    pub at: u64,
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl MoveRequest {
    pub fn new(iface: &str, app: &str, to: &str) -> Self {
        Self {
            iface: iface.into(),
            app: app.into(),
            to: to.into(),
            at: now(),
        }
    }
}

/// `%LOCALAPPDATA%\InterMux\move-request.json` on Windows, else
/// `$XDG_RUNTIME_DIR/intermux/move-request.json`: folders only this user can write to.
pub fn default_path() -> Option<PathBuf> {
    let (variable, folder) = if cfg!(windows) {
        ("LOCALAPPDATA", "InterMux")
    } else {
        ("XDG_RUNTIME_DIR", "intermux")
    };
    let base = std::env::var_os(variable).filter(|v| !v.is_empty())?;
    Some(PathBuf::from(base).join(folder).join("move-request.json"))
}

pub fn write(path: &Path, request: &MoveRequest) -> io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec(request)?)?;
    std::fs::rename(&tmp, path)
}

/// Reads and deletes the request; `None` when there is none, or it is unreadable or too old.
pub fn take(path: &Path, now: u64) -> Option<MoveRequest> {
    let size = std::fs::metadata(path).ok()?.len();
    let text = (size <= MAX_BYTES)
        .then(|| std::fs::read(path).ok())
        .flatten();
    std::fs::remove_file(path).ok()?;
    let request: MoveRequest = serde_json::from_slice(&text?).ok()?;
    (now.abs_diff(request.at) <= MAX_AGE_SECS).then_some(request)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_taken_once_and_only_while_it_is_fresh() {
        let dir = std::env::temp_dir().join(format!("intermux-request-{}", std::process::id()));
        let path = dir.join("move-request.json");
        let request = MoveRequest::new("wlan0", "/usr/bin/vlc", "wg0");
        assert_eq!(take(&path, request.at), None);
        write(&path, &request).unwrap();
        assert_eq!(take(&path, request.at + 5), Some(request.clone()));
        assert_eq!(take(&path, request.at + 5), None);
        write(&path, &request).unwrap();
        assert_eq!(take(&path, request.at + MAX_AGE_SECS + 1), None);
        assert!(!path.exists());
        std::fs::write(&path, "nonsense").unwrap();
        assert_eq!(take(&path, 0), None);
        assert!(!path.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

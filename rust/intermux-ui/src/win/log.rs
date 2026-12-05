//! A small append-only log file (`bridge.log`, `setup.log`).

use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;

const MAX_BYTES: u64 = 2 * 1024 * 1024;

pub struct Log {
    path: PathBuf,
}

impl Log {
    pub fn new(path: PathBuf) -> Self {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Keep one previous file once it grows large.
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > MAX_BYTES) {
            let _ = std::fs::rename(&path, path.with_extension("log.1"));
        }
        Self { path }
    }

    pub fn line(&self, text: &str) {
        let Ok(mut file) = OpenOptions::new().create(true).append(true).open(&self.path) else {
            return;
        };
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let (y, mo, d, h, mi, s) = crate::wincore::report::civil_from_unix(secs);
        let _ = writeln!(file, "{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}Z {text}");
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }
}

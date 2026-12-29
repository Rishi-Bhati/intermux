//! A small append-only log file (`bridge.log`, `setup.log`).

use super::security;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

const MAX_BYTES: u64 = 2 * 1024 * 1024;

pub struct Log(Target);

enum Target {
    /// Opened for every line.
    Path(PathBuf),
    /// Opened once, so that nothing can take its place.
    File(File),
    Nothing,
}

impl Log {
    /// A log in the user's own folder.
    pub fn new(path: PathBuf) -> Self {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        keep_short(&path);
        Self(Target::Path(path))
    }

    /// A log in the engine's folder, which was made safe before. A file there that is not
    /// InterMux's own gets no line.
    pub fn in_engine_folder(path: &Path) -> Self {
        keep_short(path);
        match security::open_append(path) {
            Ok(file) => Self(Target::File(file)),
            Err(error) => {
                eprintln!("setup writes no log: {error}");
                Self::none()
            }
        }
    }

    pub fn none() -> Self {
        Self(Target::Nothing)
    }

    pub fn line(&self, text: &str) {
        let secs = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let (y, mo, d, h, mi, s) = crate::wincore::report::civil_from_unix(secs);
        // One write, so that a line stays whole beside those of another process.
        let line = format!("{y:04}-{mo:02}-{d:02} {h:02}:{mi:02}:{s:02}Z {text}\n");
        let _ = match &self.0 {
            Target::Path(path) => OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
                .and_then(|mut file| file.write_all(line.as_bytes())),
            Target::File(file) => (&*file).write_all(line.as_bytes()),
            Target::Nothing => Ok(()),
        };
    }
}

/// Keeps one previous file once a log grows large.
fn keep_short(path: &Path) {
    if std::fs::symlink_metadata(path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let _ = std::fs::rename(path, path.with_extension("log.1"));
    }
}

/// These need an administrator, as GitHub's runner is.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::win::security::RealDisk;
    use crate::wincore::trust::secure;
    use std::fs;

    #[test]
    fn a_log_in_the_engine_folder_follows_no_link() {
        if !super::super::token::is_elevated() {
            return;
        }
        let base = std::env::temp_dir().join(format!("intermux-log-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let folder = base.join("InterMux");
        assert_eq!(secure(&RealDisk, &folder, 1), Ok(None));

        let path = folder.join("setup.log");
        for text in ["one", "two"] {
            Log::in_engine_folder(&path).line(text);
        }
        let log = Log::in_engine_folder(&path);
        // What takes its name later gets nothing.
        fs::rename(&path, folder.join("moved.log")).unwrap();
        log.line("three");
        assert!(!path.exists());
        let text = fs::read_to_string(folder.join("moved.log")).unwrap();
        let ends: Vec<_> = text
            .lines()
            .map(|l| l.rsplit(' ').next().unwrap())
            .collect();
        assert_eq!(ends, ["one", "two", "three"]);
        drop(log);

        let other = base.join("other.txt");
        fs::write(&other, "other").unwrap();
        fs::hard_link(&other, &path).unwrap();
        Log::in_engine_folder(&path).line("four");
        fs::remove_file(&path).unwrap();
        std::os::windows::fs::symlink_file(&other, &path).unwrap();
        Log::in_engine_folder(&path).line("five");
        assert_eq!(fs::read_to_string(&other).unwrap(), "other");
        fs::remove_dir_all(base).unwrap();
    }
}

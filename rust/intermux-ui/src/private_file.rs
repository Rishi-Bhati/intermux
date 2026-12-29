//! A small text file only its owner can read, for what the newsletter keeps on this computer.
//! The text is held in memory too, so a full or read-only disk changes nothing for the running
//! window. Writes go through a temporary file and a rename.

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

#[derive(Default)]
pub struct PrivateFile {
    /// `None` keeps the text in memory only.
    path: Option<PathBuf>,
    text: Mutex<Option<String>>,
}

impl PrivateFile {
    /// Reads the file. Its folder must be InterMux's own: like the file, it is closed to other
    /// users of the computer, also when an older version left it open to them.
    pub fn open(path: PathBuf) -> Self {
        if let Some(dir) = path.parent() {
            let _ = fs::create_dir_all(dir);
            only_owner(dir, 0o700);
            remove_leftovers(dir, &path);
        }
        only_owner(&path, 0o600);
        Self {
            text: Mutex::new(fs::read_to_string(&path).ok()),
            path: Some(path),
        }
    }

    pub fn text(&self) -> Option<String> {
        self.lock().clone()
    }

    pub fn write(&self, text: &str) {
        let mut held = self.lock();
        *held = Some(text.into());
        if let Some(path) = &self.path {
            let _ = replace(path, text);
        }
    }

    /// Deletes the file if its text is still the one `matches` knows. Both copies are asked:
    /// a new window may have written the file while this one was closing.
    pub fn remove_if(&self, matches: impl Fn(&str) -> bool) {
        let mut held = self.lock();
        if held.as_deref().is_some_and(&matches) {
            *held = None;
        }
        if let Some(path) = &self.path
            && fs::read_to_string(path).is_ok_and(|text| matches(&text))
        {
            let _ = fs::remove_file(path);
        }
    }

    fn lock(&self) -> MutexGuard<'_, Option<String>> {
        self.text.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// Restricts a file or folder to its owner (and Administrators/SYSTEM on Windows).
fn only_owner(path: &Path, mode: u32) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(path, fs::Permissions::from_mode(mode));
    }
    #[cfg(windows)]
    {
        let _ = mode;
        let _ = crate::win::security::lock_to_current_user(path);
    }
    #[cfg(not(any(unix, windows)))]
    let _ = (path, mode);
}

fn temporary_prefix(path: &Path) -> String {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    format!("{name}.tmp-")
}

/// A crash in the middle of a write leaves the temporary file, with an address in it.
fn remove_leftovers(dir: &Path, path: &Path) {
    let prefix = temporary_prefix(path);
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(&prefix) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn replace(path: &Path, text: &str) -> io::Result<()> {
    let tmp = path.with_file_name(format!("{}{}", temporary_prefix(path), std::process::id()));
    let result = write_new(&tmp, text)
        // Something may hold the old file open; losing the change would be worse.
        .and_then(|()| fs::rename(&tmp, path).or_else(|_| fs::write(path, text)));
    // Already gone after the rename.
    let _ = fs::remove_file(&tmp);
    result
}

fn write_new(path: &Path, text: &str) -> io::Result<()> {
    let _ = fs::remove_file(path);
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options.open(path)?;
    file.write_all(text.as_bytes())?;
    file.sync_all()
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// An empty folder of its own for one test.
    pub fn folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("intermux-private-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_file_survives_a_restart_and_leaves_nothing_else_behind() {
        let dir = folder("restart");
        let path = dir.join("intermux").join("newsletter.json");
        let file = PrivateFile::open(path.clone());
        assert_eq!(file.text(), None);
        file.write("one");
        file.write("two");
        // A crash of another run, in the middle of a write.
        fs::write(
            path.with_file_name("newsletter.json.tmp-1"),
            "you@example.com",
        )
        .unwrap();
        fs::write(path.with_file_name("ui.json"), "{}").unwrap();
        assert_eq!(
            PrivateFile::open(path.clone()).text().as_deref(),
            Some("two")
        );
        let mut names: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        names.sort();
        assert_eq!(names, ["newsletter.json", "ui.json"]);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn only_the_text_that_was_meant_is_removed() {
        let dir = folder("remove");
        let path = dir.join("intent.json");
        let closing = PrivateFile::open(path.clone());
        closing.write("old");
        closing.remove_if(|text| text == "other");
        assert_eq!(closing.text().as_deref(), Some("old"));
        let new = PrivateFile::open(path.clone());
        new.write("new");
        closing.remove_if(|text| text == "old");
        assert_eq!(closing.text(), None);
        assert_eq!(
            PrivateFile::open(path.clone()).text().as_deref(),
            Some("new")
        );
        new.remove_if(|text| text == "new");
        assert!(!path.exists());
        let _ = fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn other_users_cannot_read_it_even_if_they_could_before() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |path: &Path| fs::metadata(path).unwrap().permissions().mode() & 0o777;
        let dir = folder("rights");
        let own = dir.join("intermux");
        let path = own.join("newsletter.json");
        // As an older version, or the client's own storage, left them.
        fs::create_dir_all(&own).unwrap();
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&own, fs::Permissions::from_mode(0o755)).unwrap();
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        if mode(&path) != 0o644 {
            return; // This disk keeps no rights, NTFS for one.
        }
        let file = PrivateFile::open(path.clone());
        assert_eq!((mode(&own), mode(&path)), (0o700, 0o600));
        assert_eq!(
            mode(&dir),
            0o755,
            "the folder above holds other programs' files"
        );
        // Every write makes a new file.
        file.write("new");
        assert_eq!(mode(&path), 0o600);
        let _ = fs::remove_dir_all(dir);
    }
}

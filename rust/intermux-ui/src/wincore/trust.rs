//! Which owners InterMux trusts on Windows, how setup makes the engine's folder safe, and how long
//! InterMux waits for the engine.

use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// What the engine's folder and the files in it get: only SYSTEM and administrators get in. The
/// owner is written out, because which one Windows takes by itself depends on a setting.
pub const FOLDER_SDDL: &str = "O:BAD:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
pub const FILE_SDDL: &str = "O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)";

/// SYSTEM and Administrators. Making something that belongs to them takes administrator rights.
const TRUSTED_OWNERS: [&str; 2] = ["S-1-5-18", "S-1-5-32-544"];

pub fn is_trusted_owner(sid: &str) -> bool {
    TRUSTED_OWNERS
        .iter()
        .any(|trusted| sid.eq_ignore_ascii_case(trusted))
}

/// What is known about a file or folder itself, never about what a link points to.
#[derive(Clone, Default)]
pub struct Facts {
    pub folder: bool,
    /// A junction or symbolic link.
    pub link: bool,
    /// How many names a file has; more than one is a hard link.
    pub names: u32,
    pub owner: String,
    /// Somebody else who may change it.
    pub writer: Option<String>,
}

/// One entry of an access list, as Windows has it.
#[cfg_attr(test, derive(serde::Deserialize))]
pub struct Entry {
    #[cfg_attr(test, serde(rename = "type"))]
    pub kind: u8,
    pub flags: u8,
    pub mask: u32,
    pub sid: String,
}

impl Entry {
    /// An entry that gives rights, plain or under a condition.
    pub fn allows(&self) -> bool {
        matches!(self.kind, 0 | 9)
    }
}

/// The first besides SYSTEM and administrators whom an access list lets change the file or folder.
/// Without a list everyone may do everything. A denial is no reason to trust a right: whom it covers
/// depends on groups. An entry that is only passed on says nothing about the thing itself, but a
/// folder passes it on to every new file. tests/data/folder_access.json has the cases, for the
/// engine too.
pub fn writer(folder: bool, list: Option<&[Entry]>) -> Option<String> {
    /// The rights with which a file or folder can be changed: write, append, write
    /// attributes and extra attributes, delete, delete what is in it, change the list, become the
    /// owner, and the generic ones for all and for writing.
    const WRITE: u32 = 0x500d_0156;
    const ONLY_PASSED_ON: u8 = 0x08;
    /// The owner, who is looked at before the list.
    const OWNER_RIGHTS: &str = "S-1-3-4";
    let Some(list) = list else {
        return Some("S-1-1-0".into());
    };
    list.iter().find_map(|entry| match entry.kind {
        1 | 6 | 10 | 12 => None, // denials
        _ if !entry.allows() => Some(format!("an entry of type {}", entry.kind)),
        _ if entry.flags & ONLY_PASSED_ON != 0 && !folder => None,
        _ if entry.mask & WRITE == 0 => None,
        _ if is_trusted_owner(&entry.sid) || entry.sid.eq_ignore_ascii_case(OWNER_RIGHTS) => None,
        _ => Some(entry.sid.clone()),
    })
}

impl Facts {
    /// Why this is not InterMux's own, or can be changed by others.
    pub fn problem(&self) -> Option<String> {
        if self.link {
            Some("is a link".into())
        } else if !self.folder && self.names > 1 {
            Some("has a second name".into())
        } else if !is_trusted_owner(&self.owner) {
            Some(format!("belongs to {}", self.owner))
        } else {
            self.writer
                .as_ref()
                .map(|writer| format!("can be changed by {writer}"))
        }
    }

    /// The same for a file that is written next.
    pub fn file_problem(&self) -> Option<String> {
        if self.folder {
            Some("is a folder".into())
        } else {
            self.problem()
        }
    }
}

/// The file system. Nothing in it follows a link.
pub trait Disk {
    /// Makes a folder with its owner and permissions in one step.
    fn create(&self, folder: &Path) -> io::Result<()>;
    fn look(&self, path: &Path) -> io::Result<Facts>;
    /// Gives a file or folder the permissions of the engine's folder.
    fn lock(&self, path: &Path, folder: bool) -> io::Result<()>;
    fn list(&self, folder: &Path) -> io::Result<Vec<PathBuf>>;
    /// Renames; what is at `to` stays.
    fn rename(&self, from: &Path, to: &Path) -> io::Result<()>;
}

/// Between the reason and the new place in the answer of `secure`.
const NOW_AT: &str = ", so the folder is now ";

/// Where the folder is now, from the answer of `secure`.
pub fn old_folder(replaced: &str) -> Option<&str> {
    replaced.rsplit_once(NOW_AT).map(|(_, folder)| folder)
}

enum Refused {
    /// Somebody else's, with the reason.
    Foreign(String),
    Failed(io::Error),
}

impl From<io::Error> for Refused {
    fn from(error: io::Error) -> Self {
        Self::Failed(error)
    }
}

/// Makes sure that `folder` exists and that it and everything in it belongs to administrators and
/// can be changed only by them. A folder that is somebody else's or that others can change, or has
/// such a file or a link in it, is moved aside and `folder` starts empty; the answer then says why.
/// The engine does the same at every start (windows/engine/internal/safedir). `now` is a number
/// for the name of the old folder.
pub fn secure(disk: &impl Disk, folder: &Path, now: u64) -> Result<Option<String>, String> {
    let mut replaced = None;
    let mut misses = 0;
    for attempt in 0..10 {
        // A new folder is looked at too: Windows also makes the missing target of a link.
        match disk.create(folder) {
            // A link whose target cannot be made fails in other ways, and is moved aside too.
            Err(error)
                if error.kind() != ErrorKind::AlreadyExists && disk.look(folder).is_err() =>
            {
                return Err(format!("could not create {}: {error}", folder.display()));
            }
            _ => {}
        }
        let reason = match adopt(disk, folder) {
            Ok(()) => return Ok(replaced),
            Err(Refused::Foreign(reason)) => reason,
            // It went away in the meantime.
            Err(Refused::Failed(error)) if error.kind() == ErrorKind::NotFound => continue,
            Err(Refused::Failed(error)) => {
                // The engine may be replacing one of its files at this moment.
                misses += 1;
                if misses == 3 {
                    return Err(format!("could not secure {}: {error}", folder.display()));
                }
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        let mut aside = folder.as_os_str().to_owned();
        aside.push(format!(".replaced-{}", now + attempt));
        let aside = PathBuf::from(aside);
        match disk.rename(folder, &aside) {
            Ok(()) => {
                replaced = Some(format!("{reason}{NOW_AT}{}", aside.display()));
            }
            Err(error)
                if matches!(error.kind(), ErrorKind::AlreadyExists | ErrorKind::NotFound) => {}
            Err(error) => {
                return Err(format!(
                    "{reason}, and the folder could not be moved away: {error}"
                ));
            }
        }
    }
    Err(format!(
        "{} is made again and again by another program",
        folder.display()
    ))
}

/// Locks `folder` and looks at everything in it. The folder comes first, then what is in it.
fn adopt(disk: &impl Disk, folder: &Path) -> Result<(), Refused> {
    let facts = disk.look(folder)?;
    if !facts.folder && !facts.link {
        return Err(Refused::Foreign(format!("{} is a file", folder.display())));
    }
    check(folder, &facts)?;
    disk.lock(folder, true)?;
    for path in disk.list(folder)? {
        let one = || {
            let facts = disk.look(&path)?;
            check(&path, &facts)?;
            if facts.folder {
                adopt(disk, &path)
            } else {
                Ok(disk.lock(&path, false)?)
            }
        };
        match one() {
            // A temporary file of the engine.
            Err(Refused::Failed(error)) if error.kind() == ErrorKind::NotFound => {}
            result => result?,
        }
    }
    Ok(())
}

fn check(path: &Path, facts: &Facts) -> Result<(), Refused> {
    match facts.problem() {
        Some(problem) => Err(Refused::Foreign(format!("{} {problem}", path.display()))),
        None => Ok(()),
    }
}

/// How long the engine may take for an answer, far above what it needs: making its adapter is the
/// slowest thing it does.
pub fn answer_time(action: &str) -> Duration {
    Duration::from_secs(match action {
        "ping" => 5,
        "interfaces" | "status" | "events" | "counters" => 20,
        _ => 90,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::{cell::RefCell, collections::HashMap, fs};

    /// The real file system with made-up owners, and changes between two steps.
    #[cfg(unix)]
    #[derive(Default)]
    struct TestDisk {
        owners: RefCell<HashMap<PathBuf, String>>,
        writers: RefCell<HashMap<PathBuf, String>>,
        /// `create` makes the missing target of a link and says that it worked, as Windows does.
        through_links: bool,
        /// Runs before a rename; a kind of error to answer with ends it there.
        before_rename: Option<Box<dyn Fn() -> Option<ErrorKind>>>,
        no_look: bool,
        /// Made right after the next rename.
        again: RefCell<Vec<PathBuf>>,
        locked: RefCell<Vec<PathBuf>>,
    }

    #[cfg(unix)]
    impl Disk for TestDisk {
        fn create(&self, folder: &Path) -> io::Result<()> {
            match fs::read_link(folder) {
                Ok(target) if self.through_links && !target.exists() => fs::create_dir(target),
                _ => fs::create_dir(folder),
            }
        }
        fn look(&self, path: &Path) -> io::Result<Facts> {
            use std::os::unix::fs::MetadataExt;
            if self.no_look {
                return Err(io::Error::other("no answer"));
            }
            let meta = fs::symlink_metadata(path)?;
            Ok(Facts {
                folder: meta.is_dir(),
                link: meta.is_symlink(),
                names: meta.nlink() as u32,
                owner: self
                    .owners
                    .borrow()
                    .get(path)
                    .cloned()
                    .unwrap_or_else(|| "S-1-5-32-544".into()),
                writer: self.writers.borrow().get(path).cloned(),
            })
        }
        fn lock(&self, path: &Path, folder: bool) -> io::Result<()> {
            assert_eq!(fs::symlink_metadata(path)?.is_dir(), folder);
            self.locked.borrow_mut().push(path.into());
            Ok(())
        }
        fn list(&self, folder: &Path) -> io::Result<Vec<PathBuf>> {
            fs::read_dir(folder)?.map(|e| Ok(e?.path())).collect()
        }
        fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
            if let Some(kind) = self.before_rename.as_ref().and_then(|f| f()) {
                return Err(kind.into());
            }
            fs::rename(from, to)?;
            match self.again.borrow_mut().pop() {
                Some(folder) => fs::create_dir(folder)?,
                None => {
                    self.owners.borrow_mut().clear();
                    self.writers.borrow_mut().clear();
                }
            }
            Ok(())
        }
    }

    /// A folder like the engine's, in a new place.
    #[cfg(unix)]
    fn engine_folder(name: &str) -> PathBuf {
        let base =
            std::env::temp_dir().join(format!("intermux-trust-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let folder = base.join("InterMux");
        fs::create_dir_all(folder.join("logs")).unwrap();
        fs::write(folder.join("routes-state.json"), "routes").unwrap();
        fs::write(folder.join("logs/engine.log"), "log").unwrap();
        folder
    }

    #[cfg(unix)]
    fn names(folder: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(folder)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[cfg(unix)]
    #[test]
    fn an_update_keeps_what_the_engine_saved() {
        let folder = engine_folder("update");
        let disk = TestDisk::default();
        assert_eq!(secure(&disk, &folder, 1), Ok(None));
        assert_eq!(names(&folder), ["logs", "routes-state.json"]);
        assert_eq!(names(folder.parent().unwrap()), ["InterMux"]);
        assert_eq!(disk.locked.borrow().len(), 4);
        assert_eq!(disk.locked.borrow()[0], folder);
        // After an uninstall the folder is made new.
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(secure(&disk, &folder, 1), Ok(None));
        assert!(names(&folder).is_empty());
        fs::remove_dir_all(folder.parent().unwrap()).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_that_is_not_ours_is_moved_aside() {
        use std::os::unix::fs::symlink;
        const ANOTHER: &str = "S-1-5-21-1-2-3-1001";
        type Change = fn(&Path, &TestDisk);
        fn own(disk: &TestDisk, path: PathBuf) {
            disk.owners.borrow_mut().insert(path, ANOTHER.into());
        }
        fn open(disk: &TestDisk, path: PathBuf) {
            disk.writers.borrow_mut().insert(path, ANOTHER.into());
        }
        let cases: [(&str, Change); 13] = [
            ("owner", |folder, disk| own(disk, folder.into())),
            ("others-write", |folder, disk| open(disk, folder.into())),
            ("others-write-state", |folder, disk| {
                open(disk, folder.join("routes-state.json"))
            }),
            ("others-write-logs", |folder, disk| {
                open(disk, folder.join("logs"))
            }),
            ("link-to-nothing", |folder, _| {
                fs::remove_dir_all(folder).unwrap();
                symlink(folder.with_file_name("nothing"), folder).unwrap();
            }),
            ("link-to-nowhere", |folder, _| {
                fs::remove_dir_all(folder).unwrap();
                symlink(folder.with_file_name("no").join("nothing"), folder).unwrap();
            }),
            ("link", |folder, _| {
                let elsewhere = folder.with_file_name("elsewhere");
                fs::rename(folder, &elsewhere).unwrap();
                symlink(elsewhere, folder).unwrap();
            }),
            ("file", |folder, _| {
                fs::remove_dir_all(folder).unwrap();
                fs::write(folder, "").unwrap();
            }),
            ("state", |folder, disk| {
                own(disk, folder.join("routes-state.json"))
            }),
            ("log", |folder, disk| {
                own(disk, folder.join("logs/engine.log"))
            }),
            ("logs", |folder, disk| own(disk, folder.join("logs"))),
            ("linked-log", |folder, _| {
                symlink("/etc/hostname", folder.join("setup.log")).unwrap();
            }),
            ("hard-link", |folder, _| {
                let other = folder.with_file_name("other");
                fs::write(&other, "other").unwrap();
                fs::hard_link(other, folder.join("setup.log")).unwrap();
            }),
        ];
        for (name, change) in cases {
            let folder = engine_folder(name);
            let disk = TestDisk {
                through_links: true,
                ..Default::default()
            };
            change(&folder, &disk);
            let replaced = secure(&disk, &folder, 7).unwrap().expect(name);
            let aside = folder.with_file_name("InterMux.replaced-7");
            assert_eq!(old_folder(&replaced), aside.to_str(), "{name}: {replaced}");
            if name.starts_with("others-write") {
                let reason = format!("can be changed by {ANOTHER}");
                assert!(replaced.contains(&reason), "{name}: {replaced}");
            }
            // Its access list is read before it is locked: only the new one is locked.
            if name == "others-write" {
                assert!(disk.locked.borrow().iter().eq([&folder]), "{name}");
            }
            assert!(fs::symlink_metadata(&folder).unwrap().is_dir(), "{name}");
            assert!(names(&folder).is_empty(), "{name}");
            let base = folder.parent().unwrap();
            assert!(
                names(base).contains(&"InterMux.replaced-7".into()),
                "{name}"
            );
            fs::remove_dir_all(base).unwrap();
        }
    }

    #[cfg(unix)]
    #[test]
    fn setup_stops_when_the_folder_cannot_be_made_safe() {
        let folder = engine_folder("fails");
        let another_owner = |disk: &TestDisk| {
            disk.owners
                .borrow_mut()
                .insert(folder.clone(), "S-1-5-21-9".into());
        };
        let disk = TestDisk {
            before_rename: Some(Box::new(|| Some(ErrorKind::PermissionDenied))),
            ..Default::default()
        };
        another_owner(&disk);
        let error = secure(&disk, &folder, 1).unwrap_err();
        assert!(
            error.contains("S-1-5-21-9") && error.contains("moved away"),
            "{error}"
        );
        let disk = TestDisk {
            no_look: true,
            ..Default::default()
        };
        assert!(secure(&disk, &folder, 1).unwrap_err().contains("no answer"));
        assert_eq!(names(&folder), ["logs", "routes-state.json"]);

        // No folder can be made, and nothing is in its place.
        let nowhere = folder.with_file_name("no").join("InterMux");
        let error = secure(&TestDisk::default(), &nowhere, 1).unwrap_err();
        assert!(error.contains("could not create"), "{error}");

        // There is a new folder at once: that one is moved away too.
        let disk = TestDisk::default();
        another_owner(&disk);
        disk.again.borrow_mut().push(folder.clone());
        assert!(secure(&disk, &folder, 1).unwrap().is_some());
        assert_eq!(names(folder.parent().unwrap()).len(), 3);
        fs::remove_dir_all(folder.parent().unwrap()).unwrap();
    }

    /// One of the cases that the engine's tests run too.
    #[derive(serde::Deserialize)]
    struct ListCase {
        name: String,
        folder: bool,
        entries: Option<Vec<Entry>>,
        writer: String,
    }

    #[test]
    fn who_may_write() {
        #[derive(serde::Deserialize)]
        struct File {
            cases: Vec<ListCase>,
        }
        let text = include_str!("../../../../tests/data/folder_access.json");
        let file: File = serde_json::from_str(text).unwrap();
        assert!(file.cases.len() >= 30);
        for case in file.cases {
            let got = writer(case.folder, case.entries.as_deref()).unwrap_or_default();
            assert_eq!(got, case.writer, "{}", case.name);
        }
    }

    #[test]
    fn a_log_is_a_file_of_ones_own() {
        let own = || Facts {
            names: 1,
            owner: "S-1-5-32-544".into(),
            ..Default::default()
        };
        assert_eq!(own().file_problem(), None);
        let folder = Facts {
            folder: true,
            ..own()
        };
        let link = Facts {
            link: true,
            ..own()
        };
        let second_name = Facts { names: 2, ..own() };
        let open = Facts {
            writer: Some("S-1-1-0".into()),
            ..own()
        };
        for facts in [folder, link, second_name, open] {
            assert!(facts.file_problem().is_some());
        }
    }

    #[test]
    fn only_the_system_and_administrators_are_trusted() {
        for sid in ["S-1-5-18", "S-1-5-32-544", "s-1-5-32-544"] {
            assert!(is_trusted_owner(sid), "{sid}");
        }
        for sid in [
            "",
            "S-1-5-21-1-2-3-1001",
            "S-1-5-32-545",
            "S-1-5-11",
            "S-1-5-19",
            "S-1-5-180",
        ] {
            assert!(!is_trusted_owner(sid), "{sid}");
        }
    }

    #[test]
    fn a_ping_is_given_up_first() {
        assert!(answer_time("ping") < answer_time("status"));
        assert!(answer_time("status") < answer_time("bind_register"));
    }
}

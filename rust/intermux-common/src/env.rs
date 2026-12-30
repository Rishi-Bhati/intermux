//! Clean a PyInstaller-tainted environment before starting external system tools.
//!
//! When a frozen PyInstaller bundle runs, it sets `LD_LIBRARY_PATH` to its `_internal` / `_MEI*`
//! directory and saves the previous value (if any) in `LD_LIBRARY_PATH_ORIG`. External system
//! tools (such as `ip`, `pkexec`, `xdg-open`, `gio`) or child binaries that inherit that
//! environment can load the bundle's shared libraries instead of the system's and crash.

use std::{ffi::OsString, process::Command};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvChange {
    Set(OsString, OsString),
    Remove(OsString),
}

fn looks_like_pyinstaller_path(value: &str) -> bool {
    value.contains("/_internal") || value.contains("_MEI")
}

/// Computes the environment adjustments needed to strip PyInstaller bundle paths from `vars`.
pub fn clean_env_changes(vars: impl IntoIterator<Item = (OsString, OsString)>) -> Vec<EnvChange> {
    let entries: Vec<(OsString, OsString)> = vars.into_iter().collect();
    let mut ld_orig: Option<OsString> = None;
    let mut ld_cur: Option<OsString> = None;
    let mut has_pyi = false;
    let mut bundle_dir: Option<String> = None;

    for (k, v) in &entries {
        let key = k.to_string_lossy();
        if key == "LD_LIBRARY_PATH_ORIG" {
            ld_orig = Some(v.clone());
        } else if key == "LD_LIBRARY_PATH" {
            ld_cur = Some(v.clone());
        } else if key.starts_with("_PYI") {
            has_pyi = true;
            if key == "_PYI_APPLICATION_HOME_DIR" {
                let text = v.to_string_lossy();
                if !text.is_empty() {
                    bundle_dir = Some(text.into_owned());
                }
            }
        }
    }

    let mut changes = Vec::new();
    if let Some(orig) = ld_orig {
        changes.push(EnvChange::Remove(OsString::from("LD_LIBRARY_PATH_ORIG")));
        if orig.is_empty() {
            changes.push(EnvChange::Remove(OsString::from("LD_LIBRARY_PATH")));
        } else {
            changes.push(EnvChange::Set(OsString::from("LD_LIBRARY_PATH"), orig));
        }
    } else if let Some(cur) = ld_cur {
        if has_pyi || looks_like_pyinstaller_path(&cur.to_string_lossy()) {
            changes.push(EnvChange::Remove(OsString::from("LD_LIBRARY_PATH")));
        }
    }

    for (k, v) in &entries {
        let key = k.to_string_lossy();
        if key == "LD_LIBRARY_PATH" || key == "LD_LIBRARY_PATH_ORIG" {
            continue;
        }
        if key.starts_with("_PYI") {
            changes.push(EnvChange::Remove(k.clone()));
        } else if let Some(dir) = &bundle_dir {
            if v.to_string_lossy().contains(dir.as_str()) {
                changes.push(EnvChange::Remove(k.clone()));
            }
        }
    }
    changes
}

/// Applies the cleaned environment changes to a child `Command` without mutating the parent process.
pub fn apply_clean_env(command: &mut Command) {
    for change in clean_env_changes(std::env::vars_os()) {
        match change {
            EnvChange::Set(k, v) => {
                command.env(k, v);
            }
            EnvChange::Remove(k) => {
                command.env_remove(k);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pairs(items: &[(&str, &str)]) -> Vec<(OsString, OsString)> {
        items
            .iter()
            .map(|(k, v)| (OsString::from(k), OsString::from(v)))
            .collect()
    }

    #[test]
    fn restores_original_ld_library_path_and_drops_pyinstaller_keys() {
        let vars = pairs(&[
            ("LD_LIBRARY_PATH", "/usr/lib/intermux/_internal"),
            ("LD_LIBRARY_PATH_ORIG", "/opt/lib"),
            ("_PYI_APPLICATION_HOME_DIR", "/usr/lib/intermux/_internal"),
            ("TCL_LIBRARY", "/usr/lib/intermux/_internal/_tcl_data"),
            ("HOME", "/home/u"),
        ]);
        let changes = clean_env_changes(vars);
        assert_eq!(
            changes,
            vec![
                EnvChange::Remove(OsString::from("LD_LIBRARY_PATH_ORIG")),
                EnvChange::Set(
                    OsString::from("LD_LIBRARY_PATH"),
                    OsString::from("/opt/lib")
                ),
                EnvChange::Remove(OsString::from("_PYI_APPLICATION_HOME_DIR")),
                EnvChange::Remove(OsString::from("TCL_LIBRARY")),
            ]
        );
    }

    #[test]
    fn drops_ld_library_path_when_orig_is_empty() {
        let vars = pairs(&[
            ("LD_LIBRARY_PATH", "/usr/lib/intermux/_internal"),
            ("LD_LIBRARY_PATH_ORIG", ""),
            ("HOME", "/home/u"),
        ]);
        let changes = clean_env_changes(vars);
        assert_eq!(
            changes,
            vec![
                EnvChange::Remove(OsString::from("LD_LIBRARY_PATH_ORIG")),
                EnvChange::Remove(OsString::from("LD_LIBRARY_PATH")),
            ]
        );
    }

    #[test]
    fn drops_bundle_ld_library_path_without_orig() {
        for bundle in ["/usr/lib/intermux/_internal", "/tmp/_MEI12345"] {
            let vars = pairs(&[("LD_LIBRARY_PATH", bundle), ("HOME", "/home/u")]);
            assert_eq!(
                clean_env_changes(vars),
                vec![EnvChange::Remove(OsString::from("LD_LIBRARY_PATH"))]
            );
        }
    }

    #[test]
    fn leaves_non_bundle_ld_library_path_alone() {
        let vars = pairs(&[("LD_LIBRARY_PATH", "/opt/custom/lib"), ("HOME", "/home/u")]);
        assert!(clean_env_changes(vars).is_empty());
    }
}

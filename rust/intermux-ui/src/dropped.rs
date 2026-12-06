//! Files dropped on the window, as the paths `resolve_app` takes.
//!
//! Windows drops `.exe` and `.lnk` paths, and file managers drop `.desktop` files and
//! executables; those pass through. Two KDE Plasma drags need mapping to the .desktop file the
//! backend's app list knows:
//! - an `applications:<desktop file id>` link (the task manager's launchers), which the Wayland
//!   drop target hands on as a path that reads `applications:firefox.desktop`;
//! - an app icon on the desktop, a copy of (or link to) the app's .desktop file in `~/Desktop`.

use std::path::{Path, PathBuf};

/// How the Wayland drop target names an `applications:` link.
const APPLICATIONS: &str = "applications:";

/// `paths` dropped on the window, mapped for `resolve_app`, in order and without repeats. An
/// `applications:` link to an app that isn't installed is left out.
#[allow(dead_code)] // The UI's file drop calls it.
pub fn app_paths(paths: &[PathBuf]) -> Vec<PathBuf> {
    let var = |name: &str| {
        std::env::var_os(name)
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    };
    let dirs = app_dirs(
        var("HOME").as_deref(),
        var("XDG_DATA_HOME").as_deref(),
        var("XDG_DATA_DIRS").as_deref(),
    );
    map_paths(paths, &dirs, &|p| p.is_file())
}

/// The directories the backend reads .desktop files from, first one first, as
/// `desktop_entries.desktop_dirs` lists them.
fn app_dirs(
    home: Option<&Path>,
    data_home: Option<&Path>,
    data_dirs: Option<&Path>,
) -> Vec<PathBuf> {
    let home = home.map(Path::to_path_buf).unwrap_or_default();
    let data_home = data_home.map_or_else(|| home.join(".local/share"), Path::to_path_buf);
    let data_dirs = data_dirs.map_or_else(
        || "/usr/local/share:/usr/share".into(),
        |d| d.to_string_lossy().into_owned(),
    );
    let mut dirs = vec![data_home.join("applications")];
    dirs.extend(
        data_dirs
            .split(':')
            .filter(|d| !d.is_empty())
            .map(|d| Path::new(d).join("applications")),
    );
    dirs.push("/var/lib/flatpak/exports/share/applications".into());
    dirs.push(home.join(".local/share/flatpak/exports/share/applications"));
    dirs.push("/var/lib/snapd/desktop/applications".into());
    let mut unique = Vec::new();
    for dir in dirs {
        if !unique.contains(&dir) {
            unique.push(dir);
        }
    }
    unique
}

/// `paths` mapped against the app directories `dirs`, with `exists` saying which files are there.
fn map_paths(paths: &[PathBuf], dirs: &[PathBuf], exists: &dyn Fn(&Path) -> bool) -> Vec<PathBuf> {
    let installed = |name: &str| {
        dirs.iter()
            .map(|dir| dir.join(name))
            .find(|path| exists(path))
    };
    let mut out: Vec<PathBuf> = Vec::new();
    for path in paths {
        let mapped = if let Some(id) = path.to_str().and_then(|s| s.strip_prefix(APPLICATIONS)) {
            let id = id.trim_start_matches('/');
            if id.is_empty() || id.contains('/') {
                continue;
            }
            let name = if id.ends_with(".desktop") {
                id.to_owned()
            } else {
                format!("{id}.desktop")
            };
            match installed(&name) {
                Some(found) => found,
                None => continue,
            }
        } else if path.extension().is_some_and(|e| e == "desktop")
            && !path
                .parent()
                .is_some_and(|parent| dirs.iter().any(|dir| dir == parent))
        {
            // A desktop icon: the app's own .desktop file, when it is installed.
            path.file_name()
                .and_then(|n| n.to_str())
                .and_then(installed)
                .unwrap_or_else(|| path.clone())
        } else {
            path.clone()
        };
        if !out.contains(&mapped) {
            out.push(mapped);
        }
    }
    out
}

/// The Wayland drop target's `text/uri-list` reader, tested here as it is in the vendored winit.
#[cfg(all(test, unix))]
#[path = "../../vendor/winit-rune/src/platform_impl/linux/wayland/seat/dnd/uri.rs"]
mod wayland_uri;

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(list: &[&str]) -> Vec<PathBuf> {
        list.iter().map(PathBuf::from).collect()
    }

    fn dirs() -> Vec<PathBuf> {
        app_dirs(Some(Path::new("/home/u")), None, None)
    }

    fn fake_fs(files: &'static [&'static str]) -> impl Fn(&Path) -> bool {
        move |p| files.iter().any(|f| Path::new(f) == p)
    }

    #[test]
    fn app_dirs_follow_the_backend_order() {
        assert_eq!(
            dirs(),
            paths(&[
                "/home/u/.local/share/applications",
                "/usr/local/share/applications",
                "/usr/share/applications",
                "/var/lib/flatpak/exports/share/applications",
                "/home/u/.local/share/flatpak/exports/share/applications",
                "/var/lib/snapd/desktop/applications",
            ])
        );
        let custom = app_dirs(
            Some(Path::new("/home/u")),
            Some(Path::new("/data")),
            Some(Path::new("/a::/usr/share:/a")),
        );
        assert_eq!(
            &custom[..3],
            &paths(&[
                "/data/applications",
                "/a/applications",
                "/usr/share/applications"
            ])[..]
        );
    }

    #[test]
    fn applications_links_map_to_the_installed_desktop_file() {
        let fs = fake_fs(&[
            "/usr/share/applications/firefox.desktop",
            "/home/u/.local/share/applications/firefox.desktop",
            "/usr/share/applications/org.kde.dolphin.desktop",
        ]);
        assert_eq!(
            map_paths(
                &paths(&[
                    "applications:firefox.desktop",
                    "applications:org.kde.dolphin"
                ]),
                &dirs(),
                &fs
            ),
            paths(&[
                "/home/u/.local/share/applications/firefox.desktop",
                "/usr/share/applications/org.kde.dolphin.desktop"
            ])
        );
        assert!(
            map_paths(
                &paths(&[
                    "applications:missing.desktop",
                    "applications:",
                    "applications:a/b.desktop"
                ]),
                &dirs(),
                &fs
            )
            .is_empty()
        );
    }

    #[test]
    fn desktop_icons_map_to_the_installed_app() {
        let fs = fake_fs(&["/usr/share/applications/firefox.desktop"]);
        assert_eq!(
            map_paths(
                &paths(&[
                    "/home/u/Desktop/firefox.desktop",
                    "/home/u/Desktop/own.desktop"
                ]),
                &dirs(),
                &fs
            ),
            paths(&[
                "/usr/share/applications/firefox.desktop",
                "/home/u/Desktop/own.desktop"
            ])
        );
    }

    #[test]
    fn other_paths_pass_through_once() {
        let fs = fake_fs(&["/usr/share/applications/firefox.desktop"]);
        let dropped = paths(&[
            "/usr/share/applications/firefox.desktop",
            r"C:\Users\u\Desktop\Firefox.lnk",
            r"C:\Program Files\App\app.exe",
            "/opt/tool/tool.AppImage",
            "/usr/bin/curl",
            "applications:firefox.desktop",
            "/usr/bin/curl",
        ]);
        assert_eq!(map_paths(&dropped, &dirs(), &fs), dropped[..5].to_vec());
    }

    #[cfg(unix)]
    mod uri_list {
        use super::super::wayland_uri::parse_uri_list;
        use super::paths;

        #[test]
        fn reads_file_uris_with_crlf() {
            let list =
                b"file:///usr/share/applications/firefox.desktop\r\nfile:///usr/bin/curl\r\n";
            assert_eq!(
                parse_uri_list(list),
                paths(&["/usr/share/applications/firefox.desktop", "/usr/bin/curl"])
            );
        }

        #[test]
        fn decodes_percent_escapes() {
            let list = b"file:///home/u/My%20Apps/caf%C3%A9.desktop\nfile:///tmp/100%25\nfile:///tmp/a%zz%4";
            assert_eq!(
                parse_uri_list(list),
                paths(&["/home/u/My Apps/café.desktop", "/tmp/100%", "/tmp/a%zz%4"])
            );
        }

        #[test]
        fn skips_comments_blank_lines_and_padding() {
            let list = b"# from Dolphin\r\n\r\n  file:///a.desktop  \r\n#file:///b\r\nfile:///c\0";
            assert_eq!(parse_uri_list(list), paths(&["/a.desktop", "/c"]));
        }

        #[test]
        fn takes_local_hosts_only() {
            let list = b"file://localhost/a\r\nFILE:///b\r\nfile:/c\r\nfile://otherhost/d\r\nfile:relative";
            assert_eq!(parse_uri_list(list), paths(&["/a", "/b", "/c"]));
        }

        #[test]
        fn ignores_other_schemes() {
            let list = b"https://example.com/a.desktop\r\nsmb://nas/share/app.exe\r\npreferred://browser\r\ntrash:/x\r\nfile:///kept";
            assert_eq!(parse_uri_list(list), paths(&["/kept"]));
        }

        #[test]
        fn keeps_applications_links() {
            let list = b"applications:firefox.desktop\r\napplications:org.kde%2Edolphin.desktop\r\napplications:/systemsettings\r\napplications:\r\napplications:a/b";
            assert_eq!(
                parse_uri_list(list),
                paths(&[
                    "applications:firefox.desktop",
                    "applications:org.kde.dolphin.desktop",
                    "applications:systemsettings.desktop"
                ])
            );
        }
    }
}

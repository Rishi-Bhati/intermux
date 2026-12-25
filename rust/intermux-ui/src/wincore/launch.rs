//! Windows path rules, browser profile arguments and command lines, as plain string work.
//! Paths here are text in Windows form (`C:\dir\file.exe`), so the same code runs under test on Linux.

/// Drive-absolute (`C:\x`, `C:/x`) or UNC (`\\server\share`).
pub fn is_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
    {
        return true;
    }
    if path.starts_with(r"\\?\") {
        return path.len() > 4;
    }
    path.starts_with(r"\\") && path.len() > 2
}

fn is_separator(c: char) -> bool {
    c == '\\' || c == '/'
}

/// The final component (`firefox.exe`).
pub fn file_name(path: &str) -> &str {
    path.rsplit(is_separator).next().unwrap_or(path)
}

/// The final component without its extension (`firefox`).
pub fn file_stem(path: &str) -> &str {
    let name = file_name(path);
    match name.rfind('.') {
        Some(0) | None => name,
        Some(dot) => &name[..dot],
    }
}

/// Everything before the final component, without a trailing separator.
pub fn parent(path: &str) -> &str {
    match path.rfind(is_separator) {
        Some(index) => &path[..index],
        None => "",
    }
}

pub fn extension_is(path: &str, extension: &str) -> bool {
    file_name(path)
        .rsplit_once('.')
        .is_some_and(|(_, ext)| ext.eq_ignore_ascii_case(extension))
}

/// Joins `base` and `child` with a backslash. An absolute `child` wins.
pub fn join(base: &str, child: &str) -> String {
    if is_absolute(child) || base.is_empty() {
        return child.to_string();
    }
    if base.ends_with(is_separator) {
        format!("{base}{child}")
    } else {
        format!("{base}\\{child}")
    }
}

/// Resolves `.` and `..` and converts `/` to `\`, without touching the file system.
pub fn normalize(path: &str) -> String {
    let path = path.replace('/', "\\");
    let (prefix, rest) = if let Some(rest) = path.strip_prefix(r"\\") {
        (r"\\", rest)
    } else if path.len() >= 2 && path.as_bytes()[1] == b':' {
        (&path[..2], path[2..].trim_start_matches('\\'))
    } else {
        ("", path.trim_start_matches('\\'))
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in rest.split('\\') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    let joined = parts.join("\\");
    match prefix {
        "" => joined,
        r"\\" => format!("\\\\{joined}"),
        drive => format!("{drive}\\{joined}"),
    }
}

/// True when `path` is `dir` itself or lies below it, compared without case and without `..` tricks.
pub fn is_inside(dir: &str, path: &str) -> bool {
    let dir = normalize(dir).to_lowercase();
    let path = normalize(path).to_lowercase();
    if dir.is_empty() {
        return false;
    }
    let dir = dir.trim_end_matches('\\');
    path == dir
        || path
            .strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('\\'))
}

/// Expands `%NAME%` references with `lookup`; unknown names stay as written, like the shell does.
pub fn expand_env(text: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find('%') {
        out.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        match after.find('%') {
            Some(end) if end > 0 => match lookup(&after[..end]) {
                Some(value) => {
                    out.push_str(&value);
                    rest = &after[end + 1..];
                }
                None => {
                    out.push('%');
                    rest = after;
                }
            },
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Browser {
    Chromium,
    Firefox,
}

const CHROMIUM_EXES: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "brave.exe",
    "vivaldi.exe",
    "opera.exe",
    "chromium.exe",
];

pub fn browser_kind(exe: &str) -> Option<Browser> {
    let name = file_name(exe).to_ascii_lowercase();
    if CHROMIUM_EXES.contains(&name.as_str()) {
        Some(Browser::Chromium)
    } else if name == "firefox.exe" {
        Some(Browser::Firefox)
    } else {
        None
    }
}

/// An adapter name made safe for one folder name: letters, digits, `.`, `_`, `-`; the rest
/// becomes `_`, repeats collapse, and the result is never empty or longer than 48 characters.
pub fn sanitize_iface(iface: &str) -> String {
    let mut out = String::new();
    for c in iface.chars() {
        let c = if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
            c
        } else {
            '_'
        };
        if c == '_' && out.ends_with('_') {
            continue;
        }
        out.push(c);
    }
    let trimmed = out.trim_matches(|c| c == '_' || c == '.');
    let cut: String = trimmed.chars().take(48).collect();
    if cut.is_empty() {
        "adapter".into()
    } else {
        cut
    }
}

/// The separate profile folder of a browser on one adapter, so two adapters never share a session.
pub fn profile_dir(local_app_data: &str, exe: &str, iface: &str) -> String {
    let stem = file_stem(exe).to_ascii_lowercase();
    join(
        &join(&join(local_app_data, "InterMux"), "profiles"),
        &format!("{stem}-{}", sanitize_iface(iface)),
    )
}

/// The extra arguments that give a browser its own profile on `iface`; empty for other apps.
pub fn profile_args(local_app_data: &str, exe: &str, iface: &str) -> Vec<String> {
    let dir = profile_dir(local_app_data, exe, iface);
    match browser_kind(exe) {
        Some(Browser::Chromium) => vec![format!("--user-data-dir={dir}")],
        Some(Browser::Firefox) => vec!["-no-remote".into(), "-profile".into(), dir],
        None => Vec::new(),
    }
}

/// Quotes one argument the way `CommandLineToArgvW` reads it back.
pub fn quote_arg(arg: &str) -> String {
    if !arg.is_empty() && !arg.contains([' ', '\t', '\n', '\x0b', '"']) {
        return arg.to_string();
    }
    let mut out = String::from("\"");
    let mut backslashes = 0;
    for c in arg.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                out.push_str(&"\\".repeat(backslashes * 2 + 1));
                out.push('"');
                backslashes = 0;
            }
            other => {
                out.push_str(&"\\".repeat(backslashes));
                out.push(other);
                backslashes = 0;
            }
        }
    }
    out.push_str(&"\\".repeat(backslashes * 2));
    out.push('"');
    out
}

/// `"exe" <shortcut arguments> <extra...>`. The shortcut's own argument text is a ready command
/// line fragment and is kept as written.
pub fn command_line(exe: &str, shortcut_args: &str, extra: &[String]) -> String {
    let mut line = quote_arg(exe);
    if !shortcut_args.trim().is_empty() {
        line.push(' ');
        line.push_str(shortcut_args.trim());
    }
    for arg in extra {
        line.push(' ');
        line.push_str(&quote_arg(arg));
    }
    line
}

/// Shortcuts that remove software rather than start it.
pub fn is_uninstaller(name: &str, target: &str) -> bool {
    let name = name.to_lowercase();
    let file = file_name(target).to_lowercase();
    name.contains("uninstall")
        || name.contains("remove ")
        || file.contains("uninstall")
        || file.starts_with("unins")
        || file == "msiexec.exe"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn absolute_paths_are_drive_or_unc() {
        for ok in [r"C:\a", "c:/a", r"\\srv\share\a.exe", r"\\?\C:\a"] {
            assert!(is_absolute(ok), "{ok}");
        }
        for bad in ["a.exe", r"\a", "/usr/bin/a", "C:a", r"\\", ""] {
            assert!(!is_absolute(bad), "{bad}");
        }
    }

    #[test]
    fn components_split_on_either_separator() {
        assert_eq!(file_name(r"C:\Program Files\App\app.exe"), "app.exe");
        assert_eq!(file_name("C:/x/y.exe"), "y.exe");
        assert_eq!(file_stem(r"C:\x\Firefox.EXE"), "Firefox");
        assert_eq!(file_stem(r"C:\x\.hidden"), ".hidden");
        assert_eq!(parent(r"C:\a\b.exe"), r"C:\a");
        assert!(extension_is(r"C:\a\B.EXE", "exe"));
        assert!(!extension_is(r"C:\a\b.exe.txt", "exe"));
        assert_eq!(join(r"C:\a", "b"), r"C:\a\b");
        assert_eq!(join(r"C:\a\", "b"), r"C:\a\b");
        assert_eq!(join(r"C:\a", r"D:\b"), r"D:\b");
    }

    #[test]
    fn normalize_resolves_dots_lexically() {
        assert_eq!(normalize(r"C:\a\b\..\c\.\d"), r"C:\a\c\d");
        assert_eq!(normalize("C:/a//b"), r"C:\a\b");
        assert_eq!(normalize(r"C:\..\..\x"), r"C:\x");
        assert_eq!(normalize(r"\\srv\share\..\x"), r"\\srv\x");
    }

    #[test]
    fn is_inside_ignores_case_and_dot_dot() {
        let reports = r"C:\Users\Me\AppData\Local\InterMux\reports";
        assert!(is_inside(reports, &format!(r"{reports}\r.zip")));
        assert!(is_inside(
            reports,
            r"c:\users\me\appdata\local\intermux\REPORTS"
        ));
        assert!(!is_inside(reports, &format!(r"{reports}\..\history.json")));
        assert!(!is_inside(reports, &format!(r"{reports}2\r.zip")));
        assert!(!is_inside("", r"C:\x"));
    }

    #[test]
    fn env_references_expand_and_unknown_ones_stay() {
        let lookup =
            |name: &str| (name.eq_ignore_ascii_case("windir")).then(|| r"C:\Windows".to_string());
        assert_eq!(
            expand_env(r"%windir%\system32\x.exe", lookup),
            r"C:\Windows\system32\x.exe"
        );
        assert_eq!(expand_env(r"%nothing%\x", lookup), r"%nothing%\x");
        assert_eq!(expand_env("100%", lookup), "100%");
        assert_eq!(expand_env("%%a%windir%", lookup), r"%%aC:\Windows");
    }

    #[test]
    fn browsers_get_a_profile_per_adapter() {
        let local = r"C:\Users\Me\AppData\Local";
        assert_eq!(
            profile_args(
                local,
                r"C:\Program Files\Google\Chrome\Application\chrome.exe",
                "Wi-Fi"
            ),
            vec![r"--user-data-dir=C:\Users\Me\AppData\Local\InterMux\profiles\chrome-Wi-Fi"]
        );
        assert_eq!(
            profile_args(
                local,
                r"C:\Program Files\Mozilla Firefox\Firefox.exe",
                "Ethernet 2"
            ),
            vec![
                "-no-remote",
                "-profile",
                r"C:\Users\Me\AppData\Local\InterMux\profiles\firefox-Ethernet_2"
            ]
        );
        for exe in [
            "msedge.exe",
            "brave.exe",
            "vivaldi.exe",
            "opera.exe",
            "chromium.exe",
        ] {
            assert_eq!(browser_kind(exe), Some(Browser::Chromium), "{exe}");
        }
        assert!(profile_args(local, r"C:\Windows\notepad.exe", "Wi-Fi").is_empty());
    }

    #[test]
    fn adapter_names_become_safe_folder_names() {
        assert_eq!(sanitize_iface("vEthernet (WSL)"), "vEthernet_WSL");
        assert_eq!(sanitize_iface("Wi-Fi"), "Wi-Fi");
        assert_eq!(sanitize_iface("  "), "adapter");
        assert_eq!(sanitize_iface("..\\x"), "x");
        assert_eq!(sanitize_iface(&"a".repeat(100)).len(), 48);
        assert_eq!(sanitize_iface("Ünï"), "n");
    }

    #[test]
    fn arguments_are_quoted_for_the_windows_parser() {
        assert_eq!(quote_arg("plain"), "plain");
        assert_eq!(quote_arg("two words"), "\"two words\"");
        assert_eq!(quote_arg(""), "\"\"");
        assert_eq!(quote_arg(r#"say "hi""#), r#""say \"hi\"""#);
        assert_eq!(quote_arg(r"C:\dir with space\"), r#""C:\dir with space\\""#);
        assert_eq!(quote_arg(r"C:\plain\"), r"C:\plain\");
    }

    #[test]
    fn command_lines_keep_shortcut_arguments_as_written() {
        let extra = vec!["--user-data-dir=C:\\p q".to_string()];
        assert_eq!(
            command_line(r"C:\Program Files\App\app.exe", " --profile x ", &extra),
            "\"C:\\Program Files\\App\\app.exe\" --profile x \"--user-data-dir=C:\\p q\""
        );
        assert_eq!(command_line(r"C:\a.exe", "", &[]), r"C:\a.exe");
    }

    #[test]
    fn uninstallers_are_recognised() {
        assert!(is_uninstaller("Uninstall Foo", r"C:\Foo\foo.exe"));
        assert!(is_uninstaller("Foo", r"C:\Foo\unins000.exe"));
        assert!(is_uninstaller("Foo", r"C:\Windows\System32\msiexec.exe"));
        assert!(!is_uninstaller("Foo", r"C:\Foo\foo.exe"));
    }
}

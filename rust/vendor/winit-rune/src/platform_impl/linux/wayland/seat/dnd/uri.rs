//! InterMux: Wayland drop target. Reads a `text/uri-list` (RFC 2483) into paths.
//!
//! Only the standard library is used, so InterMux's own tests can include this file as it is.

use std::path::PathBuf;

/// The scheme KDE Plasma uses for application links (`applications:firefox.desktop`).
pub const APPLICATIONS_SCHEME: &str = "applications:";

/// The paths a `text/uri-list` names, in order.
///
/// Lines end in CRLF (a bare LF is taken too) and lines starting with `#` are comments.
/// `file:` URIs (no host or `localhost`) become local paths, percent-decoded. KDE Plasma's
/// `applications:` URIs are kept as paths that read `applications:<desktop file id>` (ending in
/// `.desktop`), which the app maps to the .desktop file. Every other scheme, and `file:` URIs
/// naming another host, are skipped (the X11 backend refuses the whole list instead).
pub fn parse_uri_list(data: &[u8]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    for line in data.split(|&b| b == b'\n') {
        let line = trim(line);
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        if let Some(path) = parse_uri(line) {
            paths.push(path);
        }
    }
    paths
}

/// One URI of the list as a path, if it names a local file or an application.
fn parse_uri(uri: &[u8]) -> Option<PathBuf> {
    if let Some(rest) = strip_prefix_ignore_case(uri, b"file:") {
        let path = if let Some(rest) = rest.strip_prefix(b"//") {
            // `file://host/path`: only this machine.
            let slash = rest.iter().position(|&b| b == b'/')?;
            let host = &rest[..slash];
            if !host.is_empty() && !host.eq_ignore_ascii_case(b"localhost") {
                return None;
            }
            &rest[slash..]
        } else if rest.first() == Some(&b'/') {
            // `file:/path`, which some apps write.
            rest
        } else {
            return None;
        };
        return Some(bytes_to_path(percent_decode(path)));
    }
    if let Some(rest) = strip_prefix_ignore_case(uri, APPLICATIONS_SCHEME.as_bytes()) {
        let id = percent_decode(rest);
        let id = String::from_utf8(id).ok()?;
        let id = id.trim_start_matches('/');
        if id.is_empty() || id.contains('/') {
            return None;
        }
        // Always a `.desktop` name, so a check by extension takes it.
        let suffix = if id.ends_with(".desktop") {
            ""
        } else {
            ".desktop"
        };
        return Some(PathBuf::from(format!("{APPLICATIONS_SCHEME}{id}{suffix}")));
    }
    None
}

/// The line without the spaces, CR and NUL bytes some apps leave around it.
fn trim(mut line: &[u8]) -> &[u8] {
    while let [first, rest @ ..] = line {
        if first.is_ascii_whitespace() || *first == 0 {
            line = rest;
        } else {
            break;
        }
    }
    while let [rest @ .., last] = line {
        if last.is_ascii_whitespace() || *last == 0 {
            line = rest;
        } else {
            break;
        }
    }
    line
}

fn strip_prefix_ignore_case<'a>(s: &'a [u8], prefix: &[u8]) -> Option<&'a [u8]> {
    (s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix))
        .then(|| &s[prefix.len()..])
}

/// `%XX` escapes as bytes; a `%` not followed by two hex digits stays as it is.
fn percent_decode(s: &[u8]) -> Vec<u8> {
    let hex = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Vec::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        let escape = (s[i] == b'%' && i + 2 < s.len())
            .then(|| hex(s[i + 1]).zip(hex(s[i + 2])))
            .flatten();
        if let Some((hi, lo)) = escape {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(s[i]);
        i += 1;
    }
    out
}

#[cfg(unix)]
fn bytes_to_path(bytes: Vec<u8>) -> PathBuf {
    use std::os::unix::ffi::OsStringExt;
    PathBuf::from(std::ffi::OsString::from_vec(bytes))
}

#[cfg(not(unix))]
fn bytes_to_path(bytes: Vec<u8>) -> PathBuf {
    PathBuf::from(String::from_utf8_lossy(&bytes).into_owned())
}

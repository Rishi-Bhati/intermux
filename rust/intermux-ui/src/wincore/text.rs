//! Small string helpers shared by the Windows modules.

use crate::wincore::clean::{Cleaner, Who};

/// The last `max_lines` lines of `text`, for showing the end of a log in an error message.
pub fn tail_lines(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
}

/// The permissions of the file that tells the user `sid` why setup failed: administrators may do
/// everything, that user may read it, nobody else gets in. `None` when `sid` is not a SID; it comes
/// from a command line and must not add rules of its own.
pub fn result_sddl(sid: &str) -> Option<String> {
    let numbers = sid.strip_prefix("S-1-")?;
    let valid = sid.len() <= 184
        && numbers.split('-').count() >= 2
        && numbers
            .split('-')
            .all(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    valid.then(|| format!("O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;{sid})"))
}

/// What the window shows about a failed setup: the error and the last lines the engine wrote.
/// The engine's lines may be about other users, so they are cleaned.
pub fn setup_failure(message: &str, engine_log: &str) -> String {
    let tail = tail_lines(engine_log, 3);
    if tail.trim().is_empty() {
        return message.to_string();
    }
    let mut cleaner = Cleaner::new(&Who::default());
    cleaner.learn(&tail);
    let tail = cleaner.clean(&tail);
    format!("{message}\nThe engine's log ends with:\n{tail}")
}

/// Compares dotted versions with an optional `-pre` suffix; `None` when either is unreadable.
/// A release is newer than its own pre-releases.
pub fn compare_versions(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    fn split(version: &str) -> Option<(Vec<u64>, Option<String>)> {
        let version = version.trim().trim_start_matches('v');
        let (core, pre) = match version.split_once('-') {
            Some((core, pre)) => (core, Some(pre.to_string())),
            None => (version, None),
        };
        let numbers = core
            .split('.')
            .map(|part| part.parse::<u64>().ok())
            .collect::<Option<Vec<_>>>()?;
        (!numbers.is_empty()).then_some((numbers, pre))
    }
    let (left, left_pre) = split(a)?;
    let (right, right_pre) = split(b)?;
    let width = left.len().max(right.len());
    for index in 0..width {
        let l = left.get(index).copied().unwrap_or(0);
        let r = right.get(index).copied().unwrap_or(0);
        if l != r {
            return Some(l.cmp(&r));
        }
    }
    fn compare_pre(left: &str, right: &str) -> std::cmp::Ordering {
        let left_parts: Vec<&str> = left.split('.').collect();
        let right_parts: Vec<&str> = right.split('.').collect();
        for (l, r) in left_parts.iter().zip(right_parts.iter()) {
            let ord = match (l.parse::<u64>(), r.parse::<u64>()) {
                (Ok(ln), Ok(rn)) => ln.cmp(&rn),
                (Ok(_), Err(_)) => std::cmp::Ordering::Less,
                (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
                (Err(_), Err(_)) => l.cmp(r),
            };
            if ord != std::cmp::Ordering::Equal {
                return ord;
            }
        }
        left_parts.len().cmp(&right_parts.len())
    }
    Some(match (left_pre, right_pre) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(l), Some(r)) => compare_pre(&l, &r),
    })
}

/// True when the `intermux-net.exe version` output names exactly `expected` as its version word.
/// The output looks like `intermux-net 3.0.0-beta.1 (windows/amd64)`.
pub fn engine_version_matches(output: &str, expected: &str) -> bool {
    !expected.is_empty() && output.split_whitespace().any(|word| word == expected)
}

/// The version word of `intermux-net.exe version` output.
pub fn engine_version_of(output: &str) -> Option<String> {
    let mut words = output.split_whitespace();
    words.next()?;
    words.next().map(str::to_string)
}

/// Lower-cases the way the Windows file system compares names (ASCII is enough for paths we handle).
pub fn fold(path: &str) -> String {
    path.to_lowercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cmp::Ordering;

    #[test]
    fn tail_keeps_the_last_lines() {
        assert_eq!(tail_lines("a\nb\nc\nd", 2), "c\nd");
        assert_eq!(tail_lines("a", 5), "a");
        assert_eq!(tail_lines("", 3), "");
    }

    #[test]
    fn the_setup_result_is_for_one_user() {
        assert_eq!(
            result_sddl("S-1-5-21-1000-2000-3000-1001").as_deref(),
            Some("O:BAD:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FR;;;S-1-5-21-1000-2000-3000-1001)")
        );
        for bad in [
            "",
            "WD",
            "S-1-",
            "S-1-5",
            "S-1-1-0)(A;;FA;;;WD",
            "S-1-5--21",
        ] {
            assert_eq!(result_sddl(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_failed_setup_says_what_the_engine_wrote() {
        assert_eq!(setup_failure("could not write x", ""), "could not write x");
        assert_eq!(
            setup_failure(
                "the service did not start",
                "old\nstarting\nopen C:\\Users\\otto\\x: denied\nfailed for 192.0.2.10\n"
            ),
            "the service did not start\nThe engine's log ends with:\nstarting\nopen C:\\Users\\USER\\x: denied\nfailed for IPv4-1"
        );
    }

    #[test]
    fn versions_compare_with_pre_releases() {
        assert_eq!(
            compare_versions("3.0.0-beta.2", "3.0.0-beta.2.1"),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare_versions("3.0.0-beta.2.1", "3.0.0-rc.1"),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare_versions("3.0.0-rc.1", "3.0.0"),
            Some(Ordering::Less)
        );
        assert_eq!(
            compare_versions("3.0.0-beta.10", "3.0.0-beta.2"),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_versions("3.0.0-rc.10", "3.0.0-rc.2"),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_versions("3.0.0", "3.0.0-beta.1"),
            Some(Ordering::Greater)
        );
        assert_eq!(
            compare_versions("3.0.0-beta.1", "3.0.0-beta.1"),
            Some(Ordering::Equal)
        );
        assert_eq!(compare_versions("3.1", "3.0.9"), Some(Ordering::Greater));
        assert_eq!(compare_versions("v3.0.0", "3.0.0"), Some(Ordering::Equal));
        assert_eq!(compare_versions("x", "3.0.0"), None);
    }

    #[test]
    fn engine_version_is_read_from_the_version_command() {
        let output = "intermux-net 3.0.0-beta.1 (windows/amd64)\n";
        assert!(engine_version_matches(output, "3.0.0-beta.1"));
        assert!(!engine_version_matches(output, "3.0.0"));
        assert!(!engine_version_matches(output, ""));
        assert_eq!(engine_version_of(output).as_deref(), Some("3.0.0-beta.1"));
        assert_eq!(engine_version_of(""), None);
    }
}

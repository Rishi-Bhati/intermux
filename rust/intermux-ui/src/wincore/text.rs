//! Small string helpers shared by the Windows modules.

/// The last `max_lines` lines of `text`, for showing the end of a log in an error message.
pub fn tail_lines(text: &str, max_lines: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(max_lines);
    lines[start..].join("\n")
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
    Some(match (left_pre, right_pre) {
        (None, None) => std::cmp::Ordering::Equal,
        (None, Some(_)) => std::cmp::Ordering::Greater,
        (Some(_), None) => std::cmp::Ordering::Less,
        (Some(l), Some(r)) => l.cmp(&r),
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
    fn versions_compare_with_pre_releases() {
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

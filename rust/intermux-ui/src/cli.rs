//! The command line of `InterMux`, parsed without touching the system so tests cover it everywhere.

/// What the process was started to do.
#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    /// Print the version and exit.
    Version,
    /// Run the NDJSON bridge on stdin and stdout (Windows).
    Bridge,
    /// One-time elevated installation (Windows).
    Setup,
    /// Remove an installation (Windows).
    Uninstall,
    /// Show the notification-area icon (Windows).
    Tray,
    /// Open the window.
    Window,
}

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

pub fn version_line() -> String {
    format!("InterMux {VERSION}")
}

/// Looks at the first argument only: the mode flags never combine, and every other argument
/// (such as `--scene`) belongs to the window.
pub fn parse(args: impl IntoIterator<Item = String>) -> Command {
    match args.into_iter().next().as_deref() {
        Some("--version") => Command::Version,
        Some("--bridge") => Command::Bridge,
        Some("--setup") => Command::Setup,
        Some("--uninstall") => Command::Uninstall,
        Some("--tray") => Command::Tray,
        _ => Command::Window,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse_args(args: &[&str]) -> Command {
        parse(args.iter().map(|arg| arg.to_string()))
    }

    #[test]
    fn mode_flags_select_a_command() {
        assert_eq!(parse_args(&["--version"]), Command::Version);
        assert_eq!(parse_args(&["--bridge"]), Command::Bridge);
        assert_eq!(parse_args(&["--setup"]), Command::Setup);
        assert_eq!(parse_args(&["--uninstall"]), Command::Uninstall);
        assert_eq!(parse_args(&["--tray"]), Command::Tray);
    }

    #[test]
    fn other_arguments_open_the_window() {
        assert_eq!(parse_args(&[]), Command::Window);
        assert_eq!(parse_args(&["--scene=dashboard"]), Command::Window);
        assert_eq!(parse_args(&["--other", "--bridge"]), Command::Window);
    }

    #[test]
    fn version_line_names_the_crate_version() {
        assert_eq!(
            version_line(),
            format!("InterMux {}", env!("CARGO_PKG_VERSION"))
        );
    }
}

//! "Move to": runs through the same bridge as the window, so the saved routes stay right.
use intermux_common::tray::{
    bridge,
    ops::{self, Outcome},
    Action,
};
use std::{ffi::OsString, path::PathBuf, process::Command};

/// `$XDG_CONFIG_HOME/intermux/routes.json`, with the XDG default `~/.config`; where the bridge
/// keeps this user's saved routes.
pub fn routes_path(config_home: Option<OsString>, home: Option<OsString>) -> Option<PathBuf> {
    let base = config_home
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            home.map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|h| h.join(".config"))
        })?;
    Some(base.join("intermux").join("routes.json"))
}

fn bridge_command() -> Command {
    let program = std::env::var_os("INTERMUX_GUI_BRIDGE")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| crate::helper::DEFAULT_HELPER.into());
    let mut command = Command::new(program);
    intermux_common::env::apply_clean_env(&mut command);
    command.arg("gui-bridge");
    command
}

/// Blocking: a password prompt may be part of it.
pub fn run(action: &Action) -> Result<Outcome, String> {
    let routes = routes_path(
        std::env::var_os("XDG_CONFIG_HOME"),
        std::env::var_os("HOME"),
    )
    .and_then(|path| std::fs::read_to_string(path).ok())
    .unwrap_or_default();
    ops::run_move(action, &routes, false, |op, args| {
        bridge::call(bridge_command(), op, args, bridge::TIMEOUT)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_saved_routes_file() {
        let p =
            |c: Option<&str>, h: Option<&str>| routes_path(c.map(Into::into), h.map(Into::into));
        assert_eq!(
            p(Some("/c"), Some("/h")),
            Some("/c/intermux/routes.json".into())
        );
        for unset in [None, Some(""), Some("rel")] {
            assert_eq!(
                p(unset, Some("/h")),
                Some("/h/.config/intermux/routes.json".into())
            );
        }
        assert_eq!(p(None, None), None);
    }
}

//! What a menu action asks for: the operation and its arguments, and how a move treats an app that
//! is already running.
use super::{bridge::Failure, request::MoveRequest, Action};
use serde_json::{json, Value};

/// The operation and its arguments, in the names both the Linux helper and the bridge use. `None`
/// for what the tray does itself, and for a move, which [`run_move`] decides.
pub fn request(action: &Action) -> Option<(&'static str, Value)> {
    Some(match action {
        Action::Stop { iface, app, .. } => ("stop_app", json!({"iface": iface, "app": app})),
        Action::Restart { iface, app, .. } => ("restart_app", json!({"iface": iface, "app": app})),
        Action::Release { id, .. } => ("release_adoption", json!({"id": id})),
        Action::SetLimit { iface, down, up } => {
            ("set_limit", json!({"iface": iface, "down": down, "up": up}))
        }
        _ => return None,
    })
}

/// The network an action changes (only one call per network at a time).
pub fn busy_key(action: &Action) -> Option<&str> {
    match action {
        Action::Stop { iface, .. }
        | Action::Restart { iface, .. }
        | Action::Release { iface, .. }
        | Action::Move { iface, .. }
        | Action::MoveToDefault { iface, .. }
        | Action::SetLimit { iface, .. } => Some(iface),
        Action::OpenGui | Action::ToggleAutostart | Action::Quit => None,
    }
}

/// Notification summary when an action fails.
pub fn failure_summary(action: &Action) -> String {
    match action {
        Action::Stop { name, .. } => format!("InterMux: could not stop {name}"),
        Action::Restart { name, .. } => format!("InterMux: could not restart {name}"),
        Action::Release { name, .. } => format!("InterMux: could not release {name}"),
        Action::Move { name, .. } | Action::MoveToDefault { name, .. } => {
            format!("InterMux: could not move {name}")
        }
        Action::SetLimit { iface, .. } => {
            format!("InterMux: could not set the speed limit on {iface}")
        }
        _ => "InterMux: the action failed".into(),
    }
}

/// The remembered "already running" choice of a saved route, from the text of the user's
/// `routes.json` (the same fields on both systems). `ask` when nothing usable is saved.
/// `windows` compares app paths the way Windows does.
pub fn saved_choice(routes_json: &str, iface: &str, app: &str, windows: bool) -> String {
    let same = |saved: &str| {
        if windows {
            let fold = |path: &str| path.replace('/', "\\").to_lowercase();
            fold(saved) == fold(app)
        } else {
            saved == app
        }
    };
    let data: Value = serde_json::from_str(routes_json).unwrap_or(Value::Null);
    data["routes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| r["iface"] == iface && r["app"].as_str().is_some_and(same))
        .and_then(|r| r["running_choice"].as_str())
        .unwrap_or("ask")
        .into()
}

/// The `running_policy` for a move, or `None` to ask. The window decides the same way: an app that
/// is not running has nothing to ask about, and only Close and reopen and Move without restarting
/// apply to a move.
pub fn move_policy(running: bool, choice: &str) -> Option<&'static str> {
    match choice {
        _ if !running => Some("close"),
        "close" => Some("close"),
        "adopt" => Some("adopt"),
        _ => None,
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Done,
    /// The user has to choose: open the window on this app's move question.
    AskInWindow(MoveRequest),
}

/// Runs `Move` or `MoveToDefault` through `call(op, args)`. A running app without a remembered
/// choice, or one that turns out to need a restart, is never restarted from here.
pub fn run_move(
    action: &Action,
    routes_json: &str,
    windows: bool,
    call: impl FnOnce(&str, Value) -> Result<Value, Failure>,
) -> Result<Outcome, String> {
    match action {
        Action::MoveToDefault { iface, app, .. } => {
            call("remove_route", json!({"iface": iface, "app": app}))
                .map(|_| Outcome::Done)
                .map_err(|e| e.message)
        }
        Action::Move {
            iface,
            app,
            to,
            running,
            ..
        } => {
            let ask = || Outcome::AskInWindow(MoveRequest::new(iface, app, to));
            let choice = saved_choice(routes_json, iface, app, windows);
            let Some(policy) = move_policy(*running, &choice) else {
                return Ok(ask());
            };
            let args = json!({"iface": iface, "app": app, "to": to, "running_policy": policy});
            match call("move_app", args) {
                Ok(_) => Ok(Outcome::Done),
                Err(e) if e.code == "needs_restart" => Ok(ask()),
                Err(e) => Err(e.message),
            }
        }
        _ => Err("not a move".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn routes(choice: &str) -> String {
        json!({"routes": [
            {"iface": "eth0", "app": "/usr/bin/vlc", "running_choice": "close"},
            {"iface": "wlan0", "app": "/usr/bin/vlc", "running_choice": choice},
        ]})
        .to_string()
    }
    fn mv(running: bool) -> Action {
        Action::Move {
            iface: "wlan0".into(),
            app: "/usr/bin/vlc".into(),
            name: "vlc".into(),
            to: "wg0".into(),
            running,
        }
    }

    #[test]
    fn requests() {
        let (iface, app, name) = ("wlan0".to_string(), "/a".to_string(), "a".to_string());
        let stop = Action::Stop {
            iface: iface.clone(),
            app: app.clone(),
            name: name.clone(),
        };
        assert_eq!(
            request(&stop),
            Some(("stop_app", json!({"iface": "wlan0", "app": "/a"})))
        );
        assert_eq!(busy_key(&stop), Some("wlan0"));
        assert_eq!(failure_summary(&stop), "InterMux: could not stop a");
        let none = Action::SetLimit {
            iface,
            down: None,
            up: None,
        };
        assert_eq!(
            request(&none).unwrap().1.to_string(),
            r#"{"down":null,"iface":"wlan0","up":null}"#
        );
        assert_eq!(request(&mv(true)), None);
        assert_eq!(request(&Action::Quit), None);
        assert_eq!(busy_key(&Action::OpenGui), None);
        assert_eq!(busy_key(&mv(true)), Some("wlan0"));
        assert_eq!(failure_summary(&mv(true)), "InterMux: could not move vlc");
    }

    #[test]
    fn the_saved_choice_belongs_to_one_app_on_one_network() {
        let text = routes("adopt");
        assert_eq!(saved_choice(&text, "wlan0", "/usr/bin/vlc", false), "adopt");
        assert_eq!(saved_choice(&text, "eth0", "/usr/bin/vlc", false), "close");
        assert_eq!(saved_choice(&text, "wlan0", "/usr/bin/VLC", false), "ask");
        assert_eq!(saved_choice("", "wlan0", "/usr/bin/vlc", false), "ask");
        assert_eq!(saved_choice("[1]", "wlan0", "/usr/bin/vlc", false), "ask");
        let text = json!({"routes": [
            {"iface": "Wi-Fi", "app": r"C:\Apps\VLC.exe", "running_choice": "close"}]})
        .to_string();
        assert_eq!(
            saved_choice(&text, "Wi-Fi", "c:/apps/vlc.exe", true),
            "close"
        );
    }

    #[test]
    fn only_a_remembered_choice_moves_a_running_app() {
        assert_eq!(move_policy(true, "close"), Some("close"));
        assert_eq!(move_policy(true, "adopt"), Some("adopt"));
        for choice in ["ask", "separate", ""] {
            assert_eq!(move_policy(true, choice), None, "{choice}");
            assert_eq!(move_policy(false, choice), Some("close"), "{choice}");
        }
    }

    #[test]
    fn a_move_runs_with_the_saved_choice() {
        let done = run_move(&mv(true), &routes("adopt"), false, |op, args| {
            assert_eq!(op, "move_app");
            assert_eq!(
                args,
                json!({"iface": "wlan0", "app": "/usr/bin/vlc", "to": "wg0", "running_policy": "adopt"})
            );
            Ok(json!({}))
        });
        assert_eq!(done, Ok(Outcome::Done));
        let failed = run_move(&mv(true), &routes("close"), false, |_, _| {
            Err(Failure::new("not_bindable", "wg0 is not connected"))
        });
        assert_eq!(failed, Err("wg0 is not connected".into()));
    }

    #[test]
    fn ask_and_needs_restart_leave_the_app_alone_and_open_the_window() {
        let asked = run_move(&mv(true), &routes("ask"), false, |_, _| {
            panic!("nothing may run before the user chose")
        });
        let Ok(Outcome::AskInWindow(request)) = asked else {
            panic!("{asked:?}")
        };
        assert_eq!(
            (&*request.iface, &*request.app, &*request.to),
            ("wlan0", "/usr/bin/vlc", "wg0")
        );
        let shared = run_move(&mv(true), &routes("adopt"), false, |_, _| {
            Err(Failure::new("needs_restart", "it shares its network"))
        });
        assert!(matches!(shared, Ok(Outcome::AskInWindow(_))));
    }

    #[test]
    fn the_default_network_takes_the_route_off_without_asking() {
        let action = Action::MoveToDefault {
            iface: "wlan0".into(),
            app: "/usr/bin/vlc".into(),
            name: "vlc".into(),
        };
        let done = run_move(&action, &routes("ask"), false, |op, args| {
            assert_eq!(op, "remove_route");
            assert_eq!(args, json!({"iface": "wlan0", "app": "/usr/bin/vlc"}));
            Ok(Value::Null)
        });
        assert_eq!(done, Ok(Outcome::Done));
    }
}

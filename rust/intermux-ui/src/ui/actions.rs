//! What row buttons, menus, keys and drops do. Every context-menu item runs through
//! [`app_action`] or [`lane_action`], the same as the visible buttons, so Linux (no native
//! menu) reaches everything too.

use crate::model::{
    Anchor, App, Binding, ConfirmAction, DragSource, DragState, DropOutcome, Popover, RouteStatus,
    Selection, State, hit_target,
};
use rune::{Drag, Key, KeyEvent, Phase, PopupItem, PopupMenu, Tx, popup_menu_supported};
use serde_json::json;
use std::path::Path;
use std::time::Instant;

/// The running-app choices, as stored and as named.
pub(super) const CHOICES: [(&str, &str); 4] = [
    ("ask", "Ask"),
    ("close", "Close and reopen"),
    ("adopt", "Move without restarting"),
    ("separate", "Separate profile"),
];

/// Whether the "When already running" menu lists `choice` for this route: "Separate profile"
/// only for apps with profiles, and "Move without restarting" only while a live move works
/// (or while it is the remembered choice, so the menu still shows what is set).
pub(super) fn shows_choice(binding: &Binding, choice: &str, profiles: bool) -> bool {
    match choice {
        "separate" => profiles,
        "adopt" => binding.offers(choice) || binding.choice() == choice,
        _ => true,
    }
}

/// Routes `app` through `iface` now (Windows) or with the adds of the next second (Linux).
pub(super) fn route(state: &mut State, app: App, iface: &str, tx: &mut Tx) {
    if !state.picker_check() {
        return;
    }
    let name = app.name.clone();
    let options = state.picker_options();
    let now = Instant::now();
    match state.route_app(app, iface, options, now) {
        Ok(wait) => {
            state.picker = None;
            if wait.is_zero() {
                state.flush_routes(now);
            } else {
                tx.wake_after(wait);
            }
        }
        Err(reason) => {
            let lane = state.lane_title(iface);
            state.status = Some((format!("{name} was not routed through {lane}: {reason}."), true));
        }
    }
}

/// Starts a move; a running app with no remembered choice asks at `anchor` first.
pub(super) fn begin_move(state: &mut State, key: &str, to: &str, anchor: Anchor) {
    let Some(binding) = state.binding(key).cloned() else {
        return;
    };
    state.popover = None;
    match state.move_policy(&binding) {
        Some(policy) => state.move_route(key, to, policy, false),
        None => {
            state.remember = true;
            state.popover = Some(Popover::MoveChoice {
                key: key.into(),
                to: to.into(),
                anchor,
            });
        }
    }
}

pub(super) fn move_targets(state: &State, key: &str) -> Vec<(String, String)> {
    let from = state.binding(key).map(|b| b.iface.clone()).unwrap_or_default();
    state
        .lanes()
        .into_iter()
        .filter(|lane| lane.routable() && lane.name != from)
        .map(|lane| (lane.name.clone(), lane.title().to_string()))
        .collect()
}

/// Move ▾: a native menu of lanes where there is one, else the in-app list.
pub(super) fn open_move(state: &mut State, key: &str, anchor: &str, tx: &mut Tx) {
    let targets = move_targets(state, key);
    if targets.is_empty() {
        state.status = Some(("No other network is connected.".into(), true));
        return;
    }
    if popup_menu_supported() {
        let menu = PopupMenu::new().items(
            targets
                .into_iter()
                .map(|(name, title)| PopupItem::new(format!("move:{name}"), title)),
        );
        let key = key.to_string();
        let at = anchor.to_string();
        tx.popup_menu(menu, anchor, move |s: &mut State, picked, tx| {
            if let Some(id) = picked {
                app_action(s, &key, id, Anchor::Key(at.clone()), tx);
            }
        });
    } else {
        state.popover = Some(Popover::Move {
            key: key.into(),
            anchor: Anchor::Key(anchor.into()),
        });
    }
}

fn app_menu(state: &State, key: &str) -> PopupMenu {
    let Some(b) = state.binding(key) else {
        return PopupMenu::new();
    };
    let saved = state.saved_routes();
    let status = b.route_status();
    let start = if status == RouteStatus::Routed { "Restart" } else { "Start" };
    let mut moves = PopupMenu::new();
    for (name, title) in move_targets(state, key) {
        moves = moves.item(PopupItem::new(format!("move:{name}"), title));
    }
    let profiles = state
        .apps
        .iter()
        .find(|a| a.path == b.app)
        .map_or_else(|| crate::model::is_browser(&b.app, &b.name), App::supports_profiles);
    let mut choices = PopupMenu::new();
    for (id, title) in CHOICES {
        if !shows_choice(b, id, profiles) {
            continue;
        }
        choices = choices.item(
            PopupItem::new(format!("choice:{id}"), title).checked(b.choice() == id),
        );
    }
    PopupMenu::new()
        .item(PopupItem::new("start", start).enabled(status != RouteStatus::Starting && status != RouteStatus::Waiting))
        .item(PopupItem::new("close", "Close").enabled(b.running))
        .submenu_enabled("Move to", moves, !move_targets(state, key).is_empty())
        .item(PopupItem::new("remove", "Remove route").enabled(state.can_remove(b)))
        .separator()
        .submenu_enabled("When already running", choices, saved)
        .item(PopupItem::new("restore", "Restore automatically").checked(b.restore).enabled(saved))
        .separator()
        .item(PopupItem::new("open_log", "Open log").enabled(b.log_path.is_some()))
        .item(PopupItem::new("force_quit", "Force quit…").enabled(b.running))
        .item(PopupItem::new("forget", "Forget route").enabled(saved))
}

fn lane_menu(state: &State, iface: &str) -> PopupMenu {
    let Some(lane) = state.interface(iface) else {
        return PopupMenu::new();
    };
    let has_routes = state.bindings().iter().any(|b| b.iface == iface);
    PopupMenu::new()
        .item(PopupItem::new("add", "Add app…").enabled(lane.routable()))
        .item(PopupItem::new("dns", "DNS…").enabled(lane.dns_editable()))
        .item(PopupItem::new("limit", "Speed limit…").enabled(lane.limit_editable()))
        .item(PopupItem::new("check_ip", "Check public IP").enabled(can_check_ip(state, iface)))
        .item(PopupItem::new("restore_now", "Restore now").enabled(waiting(state, iface) && state.saved_routes()))
        .item(PopupItem::new("remove_all", "Remove all routes here…").enabled(has_routes))
        .separator()
        .item(PopupItem::new("up", "Move lane up"))
        .item(PopupItem::new("down", "Move lane down"))
}

/// The row's context menu: native where the platform has one, else the in-app menu at `at`.
pub(super) fn context_menu(state: &mut State, key: &str, at: Anchor, tx: &mut Tx) {
    state.select(Selection::App(key.into()));
    if popup_menu_supported() {
        let menu = app_menu(state, key);
        let key = key.to_string();
        let back = at.clone();
        tx.popup_menu(menu, anchor_of(&at), move |s: &mut State, picked, tx| {
            if let Some(id) = picked {
                app_action(s, &key, id, back.clone(), tx);
            }
        });
    } else {
        state.popover = Some(Popover::AppMenu { key: key.into(), anchor: at });
    }
}

pub(super) fn lane_context_menu(state: &mut State, iface: &str, at: Anchor, tx: &mut Tx) {
    state.choose_interface(iface.into());
    if popup_menu_supported() {
        let menu = lane_menu(state, iface);
        let iface = iface.to_string();
        let back = at.clone();
        tx.popup_menu(menu, anchor_of(&at), move |s: &mut State, picked, tx| {
            if let Some(id) = picked {
                lane_action(s, &iface, id, back.clone(), tx);
            }
        });
    } else {
        state.popover = Some(Popover::LaneMenu { iface: iface.into(), anchor: at });
    }
}

fn anchor_of(at: &Anchor) -> rune::PopupAnchor {
    match at {
        Anchor::Key(key) => rune::PopupAnchor::Key(key.clone()),
        Anchor::Point(x, y) => rune::PopupAnchor::Point(*x, *y),
    }
}

pub(super) fn waiting(state: &State, iface: &str) -> bool {
    state.interface(iface).is_some_and(|i| i.waiting)
        || state
            .bindings()
            .iter()
            .any(|b| b.iface == iface && b.route_status() == RouteStatus::Waiting)
}

pub(super) fn can_check_ip(state: &State, iface: &str) -> bool {
    let Some(lane) = state.interface(iface) else {
        return false;
    };
    lane.can_check_ip.unwrap_or_else(|| {
        state
            .bindings()
            .iter()
            .any(|b| b.iface == iface && b.running && b.kind == "bound")
    })
}

/// Before a row button acts: keep keyboard focus in the table, on the row, or on its lane when
/// the row goes away, so Ctrl+Z and the row keys work right after the click. Without this the
/// clicked button kept focus and was disabled or removed by its own change.
pub(super) fn keep_focus(state: &State, key: &str, action: &str, tx: &mut Tx) {
    let lane = state.binding(key).map(|b| b.iface.clone()).or_else(|| {
        state.jobs.iter().find(|j| j.key() == key).map(|j| j.iface.clone())
    });
    let target = match action {
        "remove" | "dismiss" | "forget" => lane.map(|lane| Selection::Interface(lane).encode()),
        _ => Some(key.to_string()),
    };
    if let Some(target) = target {
        tx.focus(target, false);
    }
}

/// One action on an app row, from a button, a menu or a key.
pub(super) fn app_action(state: &mut State, key: &str, action: &str, at: Anchor, tx: &mut Tx) {
    state.popover = None;
    if let Some(id) = key.strip_prefix("job:").and_then(|id| id.parse::<u64>().ok()) {
        match action {
            "retry" => {
                let wait = state.retry_job(id, Instant::now());
                if wait.is_zero() {
                    state.flush_routes(Instant::now());
                } else {
                    tx.wake_after(wait);
                }
            }
            "dismiss" | "remove" => state.dismiss_job(id),
            _ => {}
        }
        return;
    }
    let Some(binding) = state.binding(key).cloned() else {
        return;
    };
    let args = json!({"iface": binding.iface, "app": binding.app});
    match action {
        "start" => state.start_or_restart(key),
        "retry" => state.retry_row(key),
        "close" => {
            state.request_row("stop_app", args, key.into(), Vec::new());
        }
        "remove" => state.remove_route(key),
        "forget" => {
            state.request_row("forget_route", args, key.into(), Vec::new());
        }
        "open_log" => {
            state.request_row("open_log", args, key.into(), Vec::new());
        }
        "force_quit" => state.confirm(
            format!("Force quit {}?", binding.name),
            format!(
                "All your running copies of {} close at once, including those outside InterMux. Unsaved work is lost.",
                binding.name
            ),
            "Force quit",
            true,
            ConfirmAction::Ops(vec![(
                "kill_app".into(),
                json!({"app": binding.app, "force": true}),
            )]),
        ),
        "restore" => state.set_route_option(key, "restore", json!(!binding.restore)),
        "details" => {
            state.details_open = true;
            state.select(Selection::App(key.into()));
            state.remember_later();
        }
        _ => {
            if let Some(choice) = action.strip_prefix("choice:") {
                state.set_route_option(key, "running_choice", json!(choice));
            } else if let Some(to) = action.strip_prefix("move:") {
                begin_move(state, key, to, at);
            } else if action == "move"
                && let Anchor::Key(anchor) = &at
            {
                open_move(state, key, anchor, tx);
            }
        }
    }
}

/// One action on a lane row.
pub(super) fn lane_action(state: &mut State, iface: &str, action: &str, at: Anchor, tx: &mut Tx) {
    state.popover = None;
    let Some(lane) = state.interface(iface).cloned() else {
        return;
    };
    match action {
        "add" => {
            let anchor = match at {
                Anchor::Key(key) => key,
                Anchor::Point(..) => format!("lane:{iface}"),
            };
            state.open_picker(iface, anchor);
            tx.focus("app-search", true);
        }
        "dns" => state.edit_interface(lane, true),
        "limit" => state.edit_interface(lane, false),
        "check_ip" => {
            state.request("verify", json!({"iface": iface}));
        }
        "restore_now" => {
            state.request("restore_now", json!({"iface": iface}));
        }
        "remove_all" => {
            let ops = state.remove_all_ops(iface);
            let running: Vec<_> = state
                .bindings()
                .iter()
                .filter(|b| b.iface == iface && b.running)
                .map(|b| b.name.clone())
                .collect();
            let title = lane.title().to_string();
            if running.is_empty() {
                state.run_ops(ops);
            } else {
                let detail = if state.saved_routes() {
                    format!(
                        "{} keep running and use the default network. Undo puts each route back.",
                        running.join(", ")
                    )
                } else {
                    format!(
                        "{} may need to be closed first. DNS and speed limits for {title} are removed too.",
                        running.join(", ")
                    )
                };
                state.confirm(
                    format!("Remove all routes on {title}?"),
                    detail,
                    "Remove all routes",
                    true,
                    ConfirmAction::Ops(ops),
                );
            }
        }
        "up" => state.move_lane(iface, -1),
        "down" => state.move_lane(iface, 1),
        _ => {}
    }
}

/// Rows in the order the table shows them, for ↑/↓.
pub(super) fn visible_rows(state: &State) -> Vec<Selection> {
    let mut rows = Vec::new();
    for lane in state.lanes() {
        rows.push(Selection::Interface(lane.name.clone()));
        for binding in state.bindings().iter().filter(|b| b.iface == lane.name) {
            rows.push(Selection::App(binding.key()));
        }
        for job in state.jobs.iter().filter(|j| j.iface == lane.name) {
            rows.push(Selection::App(job.key()));
        }
    }
    rows
}

fn selected_lane(state: &State) -> Option<String> {
    match state.selection.as_ref()? {
        Selection::Interface(name) => Some(name.clone()),
        Selection::App(key) => state
            .binding(key)
            .map(|b| b.iface.clone())
            .or_else(|| state.jobs.iter().find(|j| j.key() == *key).map(|j| j.iface.clone())),
    }
}

/// The Routes page's keys (spec 2.3).
pub(super) fn key(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    let app = match &state.selection {
        Some(Selection::App(key)) => Some(key.clone()),
        _ => None,
    };
    match &event.key {
        Key::Up | Key::Down => {
            let rows = visible_rows(state);
            if rows.is_empty() {
                return false;
            }
            let at = state
                .selection
                .as_ref()
                .and_then(|s| rows.iter().position(|r| r == s));
            let next = match (at, event.key == Key::Down) {
                (None, _) => 0,
                (Some(i), true) => (i + 1).min(rows.len() - 1),
                (Some(i), false) => i.saturating_sub(1),
            };
            let row = rows[next].clone();
            tx.focus(row.encode(), true);
            state.select(row);
            true
        }
        Key::Enter => {
            state.details_open = true;
            state.remember_later();
            true
        }
        Key::Delete => {
            if let Some(key) = app {
                if key.starts_with("job:") {
                    app_action(state, &key, "dismiss", Anchor::Key(key.clone()), tx);
                } else {
                    state.remove_route(&key);
                }
                return true;
            }
            false
        }
        Key::Function(5) => {
            state.request("snapshot", json!({"force": true}));
            state.request("apps", json!({}));
            true
        }
        Key::Command(c) => match c {
            'r' => app.is_some_and(|key| {
                state.start_or_restart(&key);
                true
            }),
            'w' => app.is_some_and(|key| {
                if state.binding(&key).is_some_and(|b| b.running) {
                    app_action(state, &key, "close", Anchor::Key(key.clone()), tx);
                }
                true
            }),
            'z' => {
                state.undo();
                true
            }
            'n' => {
                let Some(iface) = selected_lane(state).or_else(|| {
                    state.lanes().into_iter().find(|l| l.routable()).map(|l| l.name.clone())
                }) else {
                    return false;
                };
                lane_action(state, &iface, "add", Anchor::Key(format!("add:{iface}")), tx);
                true
            }
            '1'..='9' => {
                let Some(key) = app.filter(|k| !k.starts_with("job:")) else {
                    return false;
                };
                let index = *c as usize - '1' as usize;
                let lanes: Vec<String> = state.lanes().iter().map(|l| l.name.clone()).collect();
                if let Some(to) = lanes.get(index) {
                    if state.binding(&key).is_some_and(|b| b.iface == *to) {
                        return true;
                    }
                    if state.interface(to).is_some_and(|l| l.routable()) {
                        begin_move(state, &key, to, Anchor::Key(key.clone()));
                    } else {
                        state.status = Some((format!("{} is not connected.", state.lane_title(to)), true));
                    }
                }
                true
            }
            _ => false,
        },
        _ => false,
    }
}

// ---- in-app drag and drop -------------------------------------------------------------------

/// How far the pointer travels before a press becomes a drag.
const DRAG_START: f32 = 6.0;

pub(super) fn drag(state: &mut State, source: &DragSource, name: &str, drag: &mut Drag, tx: &mut Tx) {
    let point = drag.window_point();
    match drag.phase {
        Phase::Down => {
            state.drag = Some(DragState {
                source: source.clone(),
                name: name.into(),
                at: point,
                active: false,
                target: None,
            });
            tx.live_only();
        }
        Phase::Move => {
            let rects = state.lane_rects.clone();
            let Some(current) = state.drag.as_mut() else {
                return;
            };
            current.at = point;
            if !current.active && drag.dx.hypot(drag.dy) < DRAG_START {
                tx.live_only();
                return;
            }
            current.active = true;
            current.target = hit_target(&rects, point);
        }
        Phase::Up => {
            let Some(done) = state.drag.take() else {
                return;
            };
            if drag.cancelled() || !done.active {
                return;
            }
            let Some(target) = done.target.clone() else {
                return;
            };
            let [x, y] = point;
            match state.drop_outcome(&done.source, &target) {
                DropOutcome::Move { key, to } => begin_move(state, &key, &to, Anchor::Point(x, y)),
                DropOutcome::Remove { key } => state.remove_route(&key),
                DropOutcome::Route { app, iface } => route(state, app, &iface, tx),
                DropOutcome::Reject(reason) => {
                    state.status = Some((format!("{} was not dropped: {reason}.", done.name), true))
                }
                DropOutcome::Nothing => {}
            }
        }
    }
}

/// Files the lane takes from a file manager: `.exe`/`.lnk` on Windows, `.desktop` files or
/// executables elsewhere.
pub(super) fn is_app_file(windows: bool, path: &Path, executable: impl Fn(&Path) -> bool) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase);
    if windows {
        matches!(ext.as_deref(), Some("exe" | "lnk"))
    } else {
        ext.as_deref() == Some("desktop") || executable(path)
    }
}

#[cfg(unix)]
pub(super) fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
pub(super) fn is_executable(_: &Path) -> bool {
    false
}

pub(super) fn drop_files(state: &mut State, iface: &str, files: &[std::path::PathBuf]) {
    state.file_hover = None;
    if !state.interface(iface).is_some_and(|l| l.routable()) {
        state.status = Some((format!("{} is not connected.", state.lane_title(iface)), true));
        return;
    }
    for file in files {
        state.route_file(file.to_string_lossy().into_owned(), iface);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::route_key;
    use std::path::PathBuf;

    #[test]
    fn file_drops_take_only_applications() {
        let never = |_: &Path| false;
        let always = |_: &Path| true;
        assert!(is_app_file(true, &PathBuf::from(r"C:\Apps\Firefox.EXE"), never));
        assert!(is_app_file(true, &PathBuf::from(r"C:\Users\me\Desktop\Zoom.lnk"), never));
        assert!(!is_app_file(true, &PathBuf::from(r"C:\notes.txt"), always));
        assert!(is_app_file(false, &PathBuf::from("/usr/share/applications/firefox.desktop"), never));
        assert!(is_app_file(false, &PathBuf::from("/usr/bin/vlc"), always));
        assert!(!is_app_file(false, &PathBuf::from("/home/me/notes.txt"), never));
        assert!(!is_app_file(false, &PathBuf::from("/home/me/setup.exe"), never));
    }

    #[cfg(unix)]
    #[test]
    fn executables_are_files_with_an_execute_bit() {
        assert!(is_executable(Path::new("/bin/sh")));
        assert!(!is_executable(Path::new("/")));
        assert!(!is_executable(Path::new("/nonexistent/x")));
    }

    #[test]
    fn keys_walk_rows_and_ctrl_digits_move_to_a_lane() {
        use crate::model::{Binding, Interface, Settings, Snapshot};
        let mut state = State::default();
        let (send, requests) = std::sync::mpsc::channel();
        state.attach(send);
        let lane = |name: &str| Interface {
            name: name.into(),
            state: "up".into(),
            bindable: true,
            ..Interface::default()
        };
        state.snapshot = Some(Snapshot {
            interfaces: vec![lane("eth0"), lane("wlan0")],
            bindings: vec![Binding {
                iface: "wlan0".into(),
                app: "/usr/bin/vlc".into(),
                name: "VLC".into(),
                running: false,
                status: "not_running".into(),
                ..Binding::default()
            }],
            settings: Some(Settings::default()),
            ..Snapshot::default()
        });
        let mut tx = Tx::default();
        let press = |state: &mut State, key: Key, tx: &mut Tx| {
            super::key(state, &KeyEvent { key, mods: rune::Mods::default() }, tx)
        };
        assert!(press(&mut state, Key::Down, &mut tx));
        assert_eq!(state.selection, Some(Selection::Interface("eth0".into())));
        press(&mut state, Key::Down, &mut tx);
        press(&mut state, Key::Down, &mut tx);
        let vlc = route_key("wlan0", "/usr/bin/vlc");
        assert_eq!(state.selection, Some(Selection::App(vlc.clone())));
        press(&mut state, Key::Down, &mut tx);
        assert_eq!(state.selection, Some(Selection::App(vlc.clone())));
        assert!(press(&mut state, Key::Command('1'), &mut tx));
        let crate::bridge::Input::Request(mv) = requests.try_recv().unwrap() else {
            panic!("expected a move");
        };
        assert_eq!(mv.op, "move_app");
        assert_eq!(mv.args["to"], "eth0");
        assert_eq!(mv.args["running_policy"], "close");
        assert!(press(&mut state, Key::Delete, &mut tx));
        let crate::bridge::Input::Request(rm) = requests.try_recv().unwrap() else {
            panic!("expected a removal");
        };
        assert_eq!(rm.op, "remove_route");
        assert!(press(&mut state, Key::Command('n'), &mut tx));
        assert_eq!(state.picker.as_ref().unwrap().iface, "wlan0");
    }
}

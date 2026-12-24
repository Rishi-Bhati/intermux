//! What the Details panel's buttons, the context menu, keys and drops do. Every context-menu
//! item runs through [`app_action`] or [`lane_action`], the same as the visible buttons in the
//! Details panel, so Linux (no native menu) reaches everything too.

use crate::model::{
    App, Binding, ConfirmAction, Dialog, DragSource, DragState, DropOutcome, DropTarget, Page,
    RouteStatus, Selection, State, hit_target,
};
use rune::{Drag, Key, KeyEvent, Phase, PopupItem, PopupMenu, Tx, popup_menu_supported};
use serde_json::json;
use std::path::Path;
use std::time::{Duration, Instant};

/// The running-app choices, as stored and as named.
pub(super) const CHOICES: [(&str, &str); 4] = [
    ("ask", "Ask each time"),
    ("close", "Close and reopen"),
    ("adopt", "Move without restarting"),
    ("separate", "Separate profile"),
];

/// Whether the "When already running" choices list `choice` for this route: "Separate profile"
/// only for apps with profiles, and "Move without restarting" only while a live move works
/// (or while it is the remembered choice, so the panel still shows what is set).
pub(super) fn shows_choice(binding: &Binding, choice: &str, profiles: bool) -> bool {
    match choice {
        "separate" => profiles,
        "adopt" => binding.offers(choice) || binding.choice() == choice,
        _ => true,
    }
}

/// Whether the app can open a separate profile.
pub(super) fn has_profiles(state: &State, path: &str, name: &str) -> bool {
    state.apps.iter().find(|a| a.path == path).map_or_else(
        || crate::model::is_browser(path, name),
        App::supports_profiles,
    )
}

/// Sends the adds that are due now, or asks to be woken when the batch window closes.
pub(super) fn flush_after(state: &mut State, wait: Duration, tx: &mut Tx) {
    if wait.is_zero() {
        state.flush_routes(Instant::now());
    } else {
        tx.wake_after(wait);
    }
}

/// Routes `app` through `iface` now (Windows) or with the adds of the next second (Linux).
pub(super) fn route(state: &mut State, app: App, iface: &str, tx: &mut Tx) {
    let name = app.name.clone();
    match state.route_app(app, iface, Default::default(), Instant::now()) {
        Ok(wait) => flush_after(state, wait, tx),
        Err(reason) => {
            let lane = state.lane_title(iface);
            state.status = Some((
                format!("{name} was not routed through {lane}: {reason}."),
                true,
            ));
        }
    }
}

/// Starts a move; a running app with no remembered choice asks first.
pub(super) fn begin_move(state: &mut State, key: &str, to: &str) {
    let Some(binding) = state.binding(key).cloned() else {
        return;
    };
    match state.move_policy(&binding) {
        Some(policy) => {
            state.dialog = None;
            state.move_route(key, to, policy, false);
        }
        None => {
            state.remember = true;
            state.dialog = Some(Dialog::MoveChoice {
                key: key.into(),
                to: to.into(),
            });
        }
    }
}

pub(super) fn move_targets(state: &State, key: &str) -> Vec<(String, String)> {
    let from = state
        .binding(key)
        .map(|b| b.iface.clone())
        .unwrap_or_default();
    state
        .lanes()
        .into_iter()
        .filter(|lane| lane.routable() && lane.name != from)
        .map(|lane| (lane.name.clone(), lane.title().to_string()))
        .collect()
}

fn app_menu(state: &State, key: &str) -> PopupMenu {
    let Some(b) = state.binding(key) else {
        return PopupMenu::new();
    };
    let saved = state.saved_routes();
    let status = b.route_status();
    let start = if status == RouteStatus::Routed {
        "Restart"
    } else {
        "Start"
    };
    let mut moves = PopupMenu::new();
    for (name, title) in move_targets(state, key) {
        moves = moves.item(PopupItem::new(format!("move:{name}"), title));
    }
    let profiles = has_profiles(state, &b.app, &b.name);
    let mut choices = PopupMenu::new();
    for (id, title) in CHOICES {
        if shows_choice(b, id, profiles) {
            choices = choices
                .item(PopupItem::new(format!("choice:{id}"), title).checked(b.choice() == id));
        }
    }
    PopupMenu::new()
        .item(PopupItem::new("start", start).enabled(!matches!(
            status,
            RouteStatus::Starting | RouteStatus::Waiting
        )))
        .item(PopupItem::new("close", "Stop").enabled(b.running))
        .submenu_enabled("Move to", moves, !move_targets(state, key).is_empty())
        .item(PopupItem::new("remove", "Remove route").enabled(state.can_remove(b)))
        .separator()
        .submenu_enabled("When already running", choices, saved)
        .item(
            PopupItem::new("restore", "Restore automatically")
                .checked(b.restore)
                .enabled(saved),
        )
        .separator()
        .item(PopupItem::new("open_log", "Open log").enabled(b.log_path.is_some()))
        .item(PopupItem::new("force_quit", "Force quit…").enabled(b.running))
}

fn lane_menu(state: &State, iface: &str) -> PopupMenu {
    let Some(lane) = state.interface(iface) else {
        return PopupMenu::new();
    };
    let has_routes = state.bindings().iter().any(|b| b.iface == iface);
    PopupMenu::new()
        .item(PopupItem::new("add", "Route an app here…").enabled(lane.routable()))
        .item(PopupItem::new("dns", "Edit DNS").enabled(lane.dns_editable()))
        .item(PopupItem::new("limit", "Speed limit").enabled(lane.limit_editable()))
        .item(PopupItem::new("check_ip", "Check public IP").enabled(can_check_ip(state, iface)))
        .item(
            PopupItem::new("restore_now", "Restore now")
                .enabled(waiting(state, iface) && state.saved_routes()),
        )
        .item(PopupItem::new("remove_all", remove_all_label(state)).enabled(has_routes))
        .separator()
        .item(PopupItem::new("up", "Move up"))
        .item(PopupItem::new("down", "Move down"))
}

/// The lane's "remove everything" button: namespaces are a Linux idea.
pub(super) fn remove_all_label(state: &State) -> &'static str {
    if state.windows() {
        "Remove all routes here"
    } else {
        "Remove namespace"
    }
}

/// Right-click on an app row: the native menu where the platform has one. Elsewhere the row is
/// selected and the Details panel holds the same actions.
pub(super) fn context_menu(state: &mut State, key: &str, tx: &mut Tx) {
    state.select(Selection::App(key.into()));
    if popup_menu_supported() {
        let menu = app_menu(state, key);
        let key = key.to_string();
        tx.popup_menu(menu, key.clone(), move |s: &mut State, picked, tx| {
            if let Some(id) = picked {
                app_action(s, &key, id, tx);
            }
        });
    }
}

pub(super) fn lane_context_menu(state: &mut State, iface: &str, tx: &mut Tx) {
    state.choose_interface(iface.into());
    if popup_menu_supported() {
        let menu = lane_menu(state, iface);
        let iface = iface.to_string();
        tx.popup_menu(
            menu,
            format!("iface:{iface}"),
            move |s: &mut State, picked, tx| {
                if let Some(id) = picked {
                    lane_action(s, &iface, id, tx);
                }
            },
        );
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

/// The element a selection's row is drawn as, for keyboard focus.
pub(super) fn focus_key(selection: &Selection) -> String {
    match selection {
        Selection::Interface(name) => format!("iface:{name}"),
        Selection::App(key) => key.clone(),
    }
}

/// Before a Details button acts: keep keyboard focus on the app's row, or on its network when
/// the row goes away, so Ctrl+Z and the row keys work right after the click. Without this the
/// clicked button kept focus and was disabled or removed by its own change.
pub(super) fn keep_focus(state: &State, key: &str, action: &str, tx: &mut Tx) {
    let lane = state.binding(key).map(|b| b.iface.clone()).or_else(|| {
        state
            .jobs
            .iter()
            .find(|j| j.key() == key)
            .map(|j| j.iface.clone())
    });
    let target = match action {
        "remove" | "dismiss" | "forget" => lane.map(|lane| focus_key(&Selection::Interface(lane))),
        _ => Some(key.to_string()),
    };
    if let Some(target) = target {
        tx.focus(target, false);
    }
}

/// One action on an app, from a Details button, a menu or a key.
pub(super) fn app_action(state: &mut State, key: &str, action: &str, tx: &mut Tx) {
    if let Some(id) = key
        .strip_prefix("job:")
        .and_then(|id| id.parse::<u64>().ok())
    {
        match action {
            "retry" => {
                let wait = state.retry_job(id, Instant::now());
                flush_after(state, wait, tx);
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
        "move" => {
            if move_targets(state, key).is_empty() {
                state.status = Some(("No other network is connected.".into(), true));
            } else {
                state.dialog = Some(Dialog::Move(key.into()));
            }
        }
        "force_quit" => state.confirm(
            "Force quit this application?",
            format!(
                "All your running copies of {} will close, including those outside InterMux.",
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
        _ => {
            if let Some(choice) = action.strip_prefix("choice:") {
                state.set_route_option(key, "running_choice", json!(choice));
            } else if let Some(to) = action.strip_prefix("move:") {
                begin_move(state, key, to);
            }
        }
    }
}

/// One action on a network card.
pub(super) fn lane_action(state: &mut State, iface: &str, action: &str, tx: &mut Tx) {
    let Some(lane) = state.interface(iface).cloned() else {
        return;
    };
    match action {
        "add" => {
            state.compose(lane.routable().then(|| iface.to_string()));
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
                        "Remove the routing, DNS and limits for {title}. {} may need to be stopped first.",
                        running.join(", ")
                    )
                };
                state.confirm(
                    format!("Remove all routes on {title}?"),
                    detail,
                    remove_all_label(state),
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

/// Rows in the order the cards show them, for ↑/↓.
pub(super) fn visible_rows(state: &State) -> Vec<Selection> {
    let mut rows = Vec::new();
    for lane in state.lanes() {
        rows.push(Selection::Interface(lane.name.clone()));
        for binding in state.bindings().iter().filter(|b| b.iface == lane.name) {
            rows.push(Selection::App(binding.key()));
        }
        for job in state
            .jobs
            .iter()
            .filter(|j| j.iface == lane.name && !j.queued)
        {
            rows.push(Selection::App(job.key()));
        }
    }
    rows
}

fn selected_lane(state: &State) -> Option<String> {
    match state.selection.as_ref()? {
        Selection::Interface(name) => Some(name.clone()),
        Selection::App(key) => state.binding(key).map(|b| b.iface.clone()).or_else(|| {
            state
                .jobs
                .iter()
                .find(|j| j.key() == *key)
                .map(|j| j.iface.clone())
        }),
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
            tx.focus(focus_key(&row), true);
            state.select(row);
            true
        }
        // The Details panel always shows the selection; Enter keeps focus on the row.
        Key::Enter => state.selection.is_some(),
        Key::Delete => {
            if let Some(key) = app {
                if key.starts_with("job:") {
                    app_action(state, &key, "dismiss", tx);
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
                    app_action(state, &key, "close", tx);
                }
                true
            }),
            'z' => {
                state.undo();
                true
            }
            'n' => {
                let iface = selected_lane(state).filter(|name| {
                    state
                        .interface(name)
                        .is_some_and(crate::model::Interface::routable)
                });
                state.compose(iface);
                tx.focus("app-search", true);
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
                        begin_move(state, &key, to);
                    } else {
                        state.status =
                            Some((format!("{} is not connected.", state.lane_title(to)), true));
                    }
                }
                true
            }
            _ => false,
        },
        _ => false,
    }
}

/// Esc: cancels a drag, then leaves Route an app.
pub(super) fn escape(state: &mut State, tx: &mut Tx) -> bool {
    if state.drag.take().is_some() {
        return true;
    }
    if state.page == Page::Compose && state.dialog.is_none() {
        tx.instant();
        state.change_page(Page::Routes);
        tx.focus("route-app", true);
        return true;
    }
    false
}

// ---- in-app drag and drop -------------------------------------------------------------------

/// How far the pointer travels before a press becomes a drag.
const DRAG_START: f32 = 6.0;

/// An app row dragged onto another card moves it; dropped anywhere that is not a card (or on the
/// Default network zone) its route is removed; dropped on its own card nothing happens.
pub(super) fn drag(
    state: &mut State,
    source: &DragSource,
    name: &str,
    drag: &mut Drag,
    tx: &mut Tx,
) {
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
            current.target = Some(hit_target(&rects, point).unwrap_or(DropTarget::Default));
        }
        Phase::Up => {
            let Some(done) = state.drag.take() else {
                return;
            };
            if drag.cancelled() || !done.active {
                return;
            }
            let target = done.target.clone().unwrap_or(DropTarget::Default);
            match state.drop_outcome(&done.source, &target) {
                DropOutcome::Move { key, to } => begin_move(state, &key, &to),
                DropOutcome::Remove { key } => state.remove_route(&key),
                DropOutcome::Reject(reason) => {
                    state.status = Some((format!("{} was not moved: {reason}.", done.name), true))
                }
                DropOutcome::Nothing => {}
            }
        }
    }
}

// ---- files dropped from the desktop, a file manager or the app menu --------------------------

/// Files InterMux takes: `.exe`/`.lnk` on Windows, `.desktop` files or executables elsewhere.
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

/// Files dropped on a card (`Some(iface)`) are routed through it; files dropped anywhere else
/// ask which network to use. Each file goes through `resolve_app` first.
pub(super) fn drop_files(state: &mut State, iface: Option<&str>, files: &[std::path::PathBuf]) {
    state.file_hover = None;
    if let Some(iface) = iface
        && !state.interface(iface).is_some_and(|l| l.routable())
    {
        state.status = Some((
            format!("{} is not connected.", state.lane_title(iface)),
            true,
        ));
        return;
    }
    if state.page != Page::Routes && iface.is_none() && state.page != Page::Compose {
        state.change_page(Page::Routes);
    }
    // KDE's `applications:` links and desktop icons become the installed .desktop file.
    for file in crate::dropped::app_paths(files) {
        state.route_file(file.to_string_lossy().into_owned(), iface);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Binding, Interface, Settings, Snapshot, route_key};
    use std::path::PathBuf;

    #[test]
    fn file_drops_take_only_applications() {
        let never = |_: &Path| false;
        let always = |_: &Path| true;
        assert!(is_app_file(
            true,
            &PathBuf::from(r"C:\Apps\Firefox.EXE"),
            never
        ));
        assert!(is_app_file(
            true,
            &PathBuf::from(r"C:\Users\me\Desktop\Zoom.lnk"),
            never
        ));
        assert!(!is_app_file(true, &PathBuf::from(r"C:\notes.txt"), always));
        assert!(is_app_file(
            false,
            &PathBuf::from("/usr/share/applications/firefox.desktop"),
            never
        ));
        assert!(is_app_file(false, &PathBuf::from("/usr/bin/vlc"), always));
        assert!(!is_app_file(
            false,
            &PathBuf::from("/home/me/notes.txt"),
            never
        ));
        assert!(!is_app_file(
            false,
            &PathBuf::from("/home/me/setup.exe"),
            never
        ));
    }

    #[cfg(unix)]
    #[test]
    fn executables_are_files_with_an_execute_bit() {
        assert!(is_executable(Path::new("/bin/sh")));
        assert!(!is_executable(Path::new("/")));
        assert!(!is_executable(Path::new("/nonexistent/x")));
    }

    fn two_lanes() -> (State, std::sync::mpsc::Receiver<crate::bridge::Input>) {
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
        (state, requests)
    }

    fn sent(requests: &std::sync::mpsc::Receiver<crate::bridge::Input>) -> crate::model::Request {
        let crate::bridge::Input::Request(request) = requests.try_recv().unwrap() else {
            panic!("expected a request");
        };
        request
    }

    #[test]
    fn keys_walk_rows_and_ctrl_digits_move_to_a_lane() {
        let (mut state, requests) = two_lanes();
        let mut tx = Tx::default();
        let press = |state: &mut State, key: Key, tx: &mut Tx| {
            super::key(
                state,
                &KeyEvent {
                    key,
                    mods: rune::Mods::default(),
                },
                tx,
            )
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
        let mv = sent(&requests);
        assert_eq!(mv.op, "move_app");
        assert_eq!(mv.args["to"], "eth0");
        assert_eq!(mv.args["running_policy"], "close");
        assert!(press(&mut state, Key::Delete, &mut tx));
        assert_eq!(sent(&requests).op, "remove_route");
        assert!(press(&mut state, Key::Command('n'), &mut tx));
        assert_eq!(state.page, Page::Compose);
        assert_eq!(state.composer.iface, "wlan0");
        assert!(state.composer.interface_chosen);
    }

    #[test]
    fn a_running_app_without_a_remembered_choice_asks_before_it_moves() {
        let (mut state, requests) = two_lanes();
        let snapshot = state.snapshot.as_mut().unwrap();
        snapshot.bindings[0].running = true;
        snapshot.bindings[0].status = "routed".into();
        let vlc = route_key("wlan0", "/usr/bin/vlc");
        begin_move(&mut state, &vlc, "eth0");
        assert!(matches!(&state.dialog, Some(Dialog::MoveChoice { to, .. }) if to == "eth0"));
        assert!(requests.try_recv().is_err());
        // A remembered choice moves at once.
        state.dialog = None;
        state.snapshot.as_mut().unwrap().bindings[0].running_choice = "adopt".into();
        begin_move(&mut state, &vlc, "eth0");
        assert!(state.dialog.is_none());
        let mv = sent(&requests);
        assert_eq!(mv.args["running_policy"], "adopt");
    }

    #[test]
    fn drops_off_the_cards_remove_the_route_and_files_off_the_cards_ask_for_a_network() {
        let (mut state, requests) = two_lanes();
        let vlc = route_key("wlan0", "/usr/bin/vlc");
        // No card under the pointer counts as the Default network.
        state
            .lane_rects
            .insert("eth0".into(), [0.0, 0.0, 100.0, 50.0]);
        let target = hit_target(&state.lane_rects, [500.0, 500.0]).unwrap_or(DropTarget::Default);
        assert_eq!(
            state.drop_outcome(&DragSource::Route(vlc.clone()), &target),
            DropOutcome::Remove { key: vlc.clone() }
        );
        assert!(requests.try_recv().is_err());
        // A file dropped off the cards resolves, then opens "Route <app> through…".
        state.demo = true;
        drop_files(&mut state, None, &[PathBuf::from("/usr/bin/mpv")]);
        assert!(
            matches!(&state.dialog, Some(Dialog::RouteThrough(app)) if app.path == "/usr/bin/mpv")
        );
        // A file dropped on a card is routed through it.
        state.dialog = None;
        drop_files(&mut state, Some("eth0"), &[PathBuf::from("/usr/bin/mpv")]);
        assert!(
            state
                .jobs
                .iter()
                .any(|j| j.iface == "eth0" && j.app.path == "/usr/bin/mpv")
        );
    }

    #[test]
    fn live_files_go_through_resolve_app_with_their_card() {
        let (mut state, requests) = two_lanes();
        drop_files(
            &mut state,
            Some("eth0"),
            &[PathBuf::from("/usr/share/applications/mpv.desktop")],
        );
        let resolve = sent(&requests);
        assert_eq!(resolve.op, "resolve_app");
        assert_eq!(resolve.args["path"], "/usr/share/applications/mpv.desktop");
        state.receive(
            resolve,
            Ok(json!({"name": "mpv", "path": "/usr/bin/mpv", "bindable": true})),
        );
        assert!(
            state
                .jobs
                .iter()
                .any(|j| j.iface == "eth0" && j.app.name == "mpv")
        );
        // Dropped on a card that is down: refused before anything is sent.
        state.snapshot.as_mut().unwrap().interfaces[0].state = "down".into();
        drop_files(&mut state, Some("eth0"), &[PathBuf::from("/usr/bin/mpv")]);
        assert!(requests.try_recv().is_err());
        assert!(
            state
                .status
                .as_ref()
                .is_some_and(|(text, _)| text.contains("not connected"))
        );
    }
}

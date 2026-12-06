//! Things drawn over the page: the Add app popup, the in-app menus (where the platform has no
//! native one), the "already running" chooser of a move, and the row a drag carries.

use super::actions::{self, CHOICES};
use super::routes::app_icon;
use super::*;
use crate::model::{Anchor, App, DragSource, Popover, RouteStatus, is_browser};
use rune::FileDialogOptions;

const PICKER_W: f32 = 430.0;
const PICKER_H: f32 = 500.0;
const MENU_W: f32 = 250.0;
const ITEM_H: f32 = 26.0;

/// The height of an in-app menu with `rows` entries and `rules` separators.
fn menu_height(rows: usize, rules: usize) -> f32 {
    16.0 + rows as f32 * (ITEM_H + 2.0) + rules as f32 * 3.0
}

/// Where a popover of `size` opens for `anchor`: under an element's left edge (above it when
/// there is no room below), or with its corner at a point, kept inside the window.
pub(super) fn place(anchor: Option<[f32; 4]>, size: [f32; 2], window: [f32; 2]) -> [f32; 2] {
    let [w, h] = size;
    let [ww, wh] = window;
    let [ax, ay, aw, ah] = anchor.unwrap_or([(ww - w) / 2.0, 80.0, 0.0, 0.0]);
    let mut x = if aw > 0.0 { ax + aw - w } else { ax };
    let mut y = ay + ah + 4.0;
    if y + h > wh - 8.0 {
        let above = ay - h - 4.0;
        y = if above >= 8.0 { above } else { (wh - 8.0 - h).max(8.0) };
    }
    x = x.min(ww - 8.0 - w).max(8.0);
    [x, y]
}

fn anchor_rect(ctx: &mut Cx<State>, anchor: &Anchor) -> Option<[f32; 4]> {
    match anchor {
        Anchor::Key(key) if !key.is_empty() => ctx.window_layout(key),
        Anchor::Key(_) => None,
        Anchor::Point(x, y) => Some([*x, *y, 0.0, 0.0]),
    }
}

fn layer(key: &str, at: [f32; 2], card: El) -> El {
    el().key(key.to_string())
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .child(card.absolute(at[0], at[1]))
}

fn card(width: f32) -> El {
    col()
        .w(width)
        .padding(8.0)
        .gap(2.0)
        .radius(5.0)
        .fill(ink(RAIL))
        .border(1.0, ink(BORDER))
}

fn close_popover(state: &mut State) {
    state.popover = None;
}

/// A full-width plain menu entry.
fn item(
    key: impl Into<String>,
    label: &str,
    enabled: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let entry = pressable(
        row()
            .key(key.into())
            .w_full()
            .h(ITEM_H)
            .px(8.0)
            .center_y()
            .radius(3.0)
            .hover(ink(if enabled { HOVER } else { RAIL }))
            .child(copy(label, 13.0, 550.0, if enabled { TEXT } else { FAINT })),
        label,
        enabled,
    )
    .role("menuitem");
    if enabled {
        entry.on_press_tx(move |s, tx| {
            tx.instant();
            action(s, tx);
        })
    } else {
        entry
    }
}

fn menu_title(text: impl Into<String>) -> El {
    copy(text, 11.5, 650.0, FAINT).px(8.0).py(2.0)
}

fn app_menu(state: &State, key: &str) -> El {
    let Some(b) = state.binding(key).cloned() else {
        return card(MENU_W);
    };
    let saved = state.saved_routes();
    let status = b.route_status();
    let act = |id: &'static str| {
        let key = key.to_string();
        move |s: &mut State, tx: &mut Tx| {
            actions::app_action(s, &key, id, Anchor::Key(format!("more:{key}")), tx)
        }
    };
    let mut menu = card(MENU_W)
        .role("menu")
        .label(format!("{} actions", b.name))
        .child(menu_title(b.name.clone()))
        .child(item(
            "menu-start",
            if status == RouteStatus::Routed { "Restart" } else { "Start" },
            !matches!(status, RouteStatus::Starting | RouteStatus::Waiting),
            act("start"),
        ))
        .child(item("menu-close", "Close", b.running, act("close")))
        .child(item("menu-remove", "Remove route", state.can_remove(&b), act("remove")));
    let targets = actions::move_targets(state, key);
    if !targets.is_empty() {
        menu = menu.child(rule()).child(menu_title("Move to"));
        for (name, title) in targets {
            let key = key.to_string();
            menu = menu.child(item(format!("menu-move-{name}"), &title, true, move |s, _| {
                actions::begin_move(s, &key, &name, Anchor::Key(format!("more:{key}")))
            }));
        }
    }
    if saved {
        let profiles = state
            .apps
            .iter()
            .find(|a| a.path == b.app)
            .map_or_else(|| is_browser(&b.app, &b.name), App::supports_profiles);
        menu = menu.child(rule()).child(menu_title("When already running"));
        for (id, title) in CHOICES {
            if !actions::shows_choice(&b, id, profiles) {
                continue;
            }
            let key = key.to_string();
            let checked = b.choice() == id;
            menu = menu.child(
                checkbox(format!("menu-choice-{id}"), title, checked, true, move |s, tx| {
                    actions::app_action(s, &key, &format!("choice:{id}"), Anchor::Key(String::new()), tx)
                })
                .role("menuitemradio")
                .px(8.0)
                .h(ITEM_H),
            );
        }
        let key2 = key.to_string();
        menu = menu.child(
            checkbox("menu-restore", "Restore automatically", b.restore, true, move |s, tx| {
                actions::app_action(s, &key2, "restore", Anchor::Key(String::new()), tx)
            })
            .role("menuitemcheckbox")
            .px(8.0)
            .h(ITEM_H),
        );
    }
    menu.child(rule())
        .child(item("menu-log", "Open log", b.log_path.is_some(), act("open_log")))
        .child(item("menu-kill", "Force quit…", b.running, act("force_quit")))
        .child(item("menu-forget", "Forget route", saved, act("forget")))
}

fn lane_menu(state: &State, iface: &str) -> El {
    let Some(lane) = state.interface(iface).cloned() else {
        return card(MENU_W);
    };
    let act = |id: &'static str| {
        let iface = iface.to_string();
        move |s: &mut State, tx: &mut Tx| {
            actions::lane_action(s, &iface, id, Anchor::Key(format!("lanemore:{iface}")), tx)
        }
    };
    let has_routes = state.bindings().iter().any(|b| b.iface == iface);
    card(MENU_W)
        .role("menu")
        .label(format!("{} actions", lane.title()))
        .child(menu_title(lane.title().to_string()))
        .child(item("menu-add", "Add app…", lane.routable(), act("add")))
        .child(item("menu-dns", "DNS…", lane.dns_editable(), act("dns")))
        .child(item("menu-limit", "Speed limit…", lane.limit_editable(), act("limit")))
        .child(item("menu-ip", "Check public IP", actions::can_check_ip(state, iface), act("check_ip")))
        .child(item(
            "menu-restore-now",
            "Restore now",
            actions::waiting(state, iface) && state.saved_routes(),
            act("restore_now"),
        ))
        .child(item("menu-remove-all", "Remove all routes here…", has_routes, act("remove_all")))
        .child(rule())
        .child(item("menu-up", "Move lane up", true, act("up")))
        .child(item("menu-down", "Move lane down", true, act("down")))
}

fn move_list(state: &State, key: &str) -> El {
    let name = state.binding(key).map(|b| b.name.clone()).unwrap_or_default();
    let mut menu = card(MENU_W)
        .role("menu")
        .label(format!("Move {name} to"))
        .child(menu_title(format!("Move {name} to")));
    for (lane, title) in actions::move_targets(state, key) {
        let key = key.to_string();
        menu = menu.child(item(format!("move-to-{lane}"), &title, true, move |s, _| {
            actions::begin_move(s, &key, &lane, Anchor::Key(format!("move:{key}")))
        }));
    }
    menu.child(item("move-cancel", "Cancel", true, |s, _| s.popover = None))
}

/// A running app with no remembered choice, moved to `to`.
fn move_choice(state: &State, key: &str, to: &str) -> El {
    let binding = state.binding(key);
    let name = binding.map(|b| b.name.clone()).unwrap_or_default();
    let live = binding.is_none_or(|b| b.live_move);
    let lane = state.lane_title(to);
    let mut menu = card(300.0)
        .role("dialog")
        .label(format!("{name} is running"))
        .child(copy(format!("{name} is running"), 14.0, 700.0, TEXT).px(8.0))
        .child(copy(format!("How should it move to {lane}?"), 12.5, 450.0, MUTED).px(8.0).wrap());
    for (policy, label) in [("close", "Close and reopen"), ("adopt", "Move without restarting")] {
        if policy == "adopt" && !live {
            continue;
        }
        let key = key.to_string();
        let to = to.to_string();
        menu = menu.child(item(format!("choice-{policy}"), label, true, move |s, _| {
            let remember = s.remember;
            s.popover = None;
            s.move_route(&key, &to, policy, remember);
        }));
    }
    menu.child(
        checkbox("choice-remember", &format!("Remember for {name}"), state.remember, true, |s, _| {
            s.remember = !s.remember
        })
        .px(8.0)
        .py(4.0),
    )
    .child(item("choice-cancel", "Cancel", true, |s, _| s.popover = None))
}

fn browse(windows: bool) -> El {
    small_tx("app-browse", "Browse…", "Choose a program file", true, move |_, tx| {
        let mut options = FileDialogOptions {
            title: "Choose an application".into(),
            ..Default::default()
        };
        if windows {
            options = options.filter("Applications", &["exe", "lnk"]);
        }
        tx.open_file(options, |s: &mut State, answer, _| {
            let Some(iface) = s.picker.as_ref().map(|p| p.iface.clone()) else {
                return;
            };
            match answer {
                Ok(Some(path)) => s.route_file(path.to_string_lossy().into_owned(), &iface),
                Ok(None) => {}
                Err(_) => {
                    if let Some(p) = s.picker.as_mut() {
                        p.error = Some("The file picker is unavailable. Type the program's path in the search box.".into());
                    }
                }
            }
        });
    })
}

fn looks_like_path(text: &str) -> bool {
    text.starts_with('/') || text.starts_with("\\\\") || text.get(1..3) == Some(":\\") || text.get(1..3) == Some(":/")
}

fn picker_app(state: &State, app: &App, index: usize, iface: &str) -> El {
    let chosen = state
        .picker
        .as_ref()
        .and_then(|p| p.chosen.as_deref())
        == Some(app.path.as_str());
    let detail = if app.bindable {
        if app.description.is_empty() { app.path.clone() } else { app.description.clone() }
    } else {
        app.reason.clone().filter(|r| !r.is_empty()).unwrap_or_else(|| "This app cannot be routed".into())
    };
    let entry = app.clone();
    let route_app = app.clone();
    let lane = iface.to_string();
    let path = app.path.clone();
    let source = DragSource::App(app.clone());
    let name = app.name.clone();
    let line = row()
        .key(format!("pick-{index}"))
        .w_full()
        .h(40.0)
        .px(6.0)
        .gap(8.0)
        .center_y()
        .radius(3.0)
        .fill(ink(if chosen { ACTIVE } else { RAIL }))
        .hover(ink(if chosen { ACTIVE } else { HOVER }))
        .child(app_icon(state, &app.path, FOCUS, 24.0))
        .child(
            col()
                .gap(1.0)
                .grow(1.0)
                .min_w(0.0)
                .child(copy(app.name.clone(), 13.5, 630.0, if app.bindable { TEXT } else { MUTED }).truncate())
                .child(copy(detail.clone(), 11.0, 450.0, FAINT).truncate()),
        );
    let line = pressable(line, &format!("{}. {detail}", app.name), app.bindable).role("option");
    if !app.bindable {
        return line;
    }
    let _ = entry;
    line.on_press(move |s: &mut State| {
        if let Some(p) = s.picker.as_mut() {
            p.chosen = Some(path.clone());
        }
    })
    .on_double_press_tx(move |s: &mut State, tx| actions::route(s, route_app.clone(), &lane, tx))
    .on_drag(move |s: &mut State, drag, tx| actions::drag(s, &source, &name, drag, tx))
}

fn picker(state: &State, ctx: &mut Cx<State>, window: [f32; 2]) -> Option<El> {
    let picker = state.picker.as_ref()?;
    let iface = picker.iface.clone();
    let lane = state.lane_title(&iface);
    let height = PICKER_H.min(window[1] - 16.0);
    let anchor = ctx.window_layout(&picker.anchor);
    let at = place(anchor, [PICKER_W, height], window);
    let query = picker.search.text.trim().to_lowercase();
    let windows = state.windows();
    let mut body = card(PICKER_W)
        .h(height)
        .gap(8.0)
        .padding(12.0)
        .role("dialog")
        .label(format!("Add app to {lane}"))
        .modal(true, |s: &mut State| s.picker = None)
        .child(
            row()
                .center_y()
                .child(copy(format!("Add app to {lane}"), 15.0, 700.0, TEXT).grow(1.0).min_w(0.0).truncate())
                .child(small_tx("picker-close", "×", "Close (Esc)", true, |s, _| s.picker = None)),
        )
        .child(field(
            "app-search",
            "",
            if windows { "Search apps, or type C:\\…\\app.exe" } else { "Search apps, or type /usr/bin/app" },
            &picker.search,
            |s| s.picker_field(|p| &mut p.search),
        ));
    let typed = picker.search.text.trim().to_string();
    if looks_like_path(&typed) {
        let lane_name = iface.clone();
        body = body.child(small_tx("route-path", &format!("Route {typed}"), "Route this program file", true, move |s, _| {
            s.route_file(typed.clone(), &lane_name)
        }));
    }
    // "Add Firefox to mist again" for recent apps last routed through a connected lane.
    let again: Vec<_> = state
        .apps
        .iter()
        .filter(|a| a.recent && a.bindable)
        .filter_map(|a| {
            let to = a.recent_iface.as_ref()?;
            state.interface(to).filter(|l| l.routable())?;
            Some((a.clone(), to.clone()))
        })
        .take(3)
        .collect();
    if query.is_empty() && !again.is_empty() {
        let mut shortcuts = row().gap(6.0).flex_wrap();
        for (index, (app, to)) in again.into_iter().enumerate() {
            let label = format!("Add {} to {} again", app.name, state.lane_title(&to));
            shortcuts = shortcuts.child(small_tx(format!("again-{index}"), &label, "Route it the way you did last time", true, move |s, tx| {
                actions::route(s, app.clone(), &to, tx)
            }));
        }
        body = body.child(shortcuts);
    }
    let matches: Vec<(usize, &App)> = state
        .apps
        .iter()
        .enumerate()
        .filter(|(_, app)| {
            query.is_empty()
                || app.name.to_lowercase().contains(&query)
                || app.path.to_lowercase().contains(&query)
        })
        .collect();
    let mut list = col().w_full().gap(2.0);
    if matches.is_empty() {
        list = list.child(
            copy(
                if state.apps_loaded {
                    "No matching apps. Type the program's path, or use Browse…"
                } else {
                    "Looking for installed apps…"
                },
                12.5,
                450.0,
                MUTED,
            )
            .wrap()
            .padding(8.0),
        );
    } else if query.is_empty() {
        let recent: Vec<_> = matches.iter().filter(|(_, a)| a.recent).take(crate::model::RECENT_APPS).collect();
        if !recent.is_empty() {
            list = list.child(menu_title("Recent"));
            for (index, app) in &recent {
                list = list.child(picker_app(state, app, *index, &iface));
            }
            list = list.child(menu_title("Installed apps"));
        }
        let recent: Vec<usize> = recent.iter().map(|(i, _)| *i).collect();
        for (index, app) in matches.iter().filter(|(i, _)| !recent.contains(i)) {
            list = list.child(picker_app(state, app, *index, &iface));
        }
    } else {
        for (index, app) in &matches {
            list = list.child(picker_app(state, app, *index, &iface));
        }
    }
    body = body.child(scroll(list).grow(1.0).h(0.0).key("picker-list"));
    if picker.options {
        let mut presets = row().gap(5.0).flex_wrap();
        let mut names = vec![
            ("auto", "Automatic"),
            ("cloudflare", "Cloudflare"),
            ("google", "Google"),
            ("quad9", "Quad9"),
        ]
        .into_iter()
        .map(|(v, l)| (v.to_string(), l.to_string()))
        .collect::<Vec<_>>();
        if let Some(last) = &state.memory.last_dns {
            names.push((last.clone(), last.clone()));
        }
        for (index, (value, label)) in names.into_iter().enumerate() {
            presets = presets.child(small_tx(format!("picker-dns-{index}"), &label, "Use these DNS servers", true, move |s, _| {
                if let Some(p) = s.picker.as_mut() {
                    p.dns.text = value.clone();
                }
            }));
        }
        body = body
            .child(field("picker-dns", "DNS", "Keep the network's DNS", &picker.dns, |s| {
                s.picker_field(|p| &mut p.dns)
            }))
            .child(presets)
            .child(
                row()
                    .gap(8.0)
                    .child(field("picker-down", "Download limit", "Mbit/s", &picker.down, |s| {
                        s.picker_field(|p| &mut p.down)
                    }).grow(1.0))
                    .child(field("picker-up", "Upload limit", "Mbit/s", &picker.up, |s| {
                        s.picker_field(|p| &mut p.up)
                    }).grow(1.0)),
            );
    }
    if let Some(error) = &picker.error {
        body = body.child(copy(error.clone(), 12.5, 550.0, AMBER).role("alert").wrap());
    }
    let chosen = picker
        .chosen
        .as_ref()
        .and_then(|path| state.apps.iter().find(|a| &a.path == path))
        .cloned();
    let route_lane = iface.clone();
    body = body
        .child(
            row()
                .gap(6.0)
                .center_y()
                .child(browse(windows))
                .child(small_tx(
                    "picker-options",
                    if picker.options { "Options ▾" } else { "Options ▸" },
                    "DNS and speed limit for this app",
                    true,
                    |s, _| {
                        if let Some(p) = s.picker.as_mut() {
                            p.options = !p.options;
                        }
                    },
                ))
                .child(spacer())
                .child(button_tx(
                    "picker-route",
                    "Route",
                    Button::Primary,
                    chosen.is_some(),
                    move |s, tx| {
                        if let Some(app) = chosen.clone() {
                            actions::route(s, app, &route_lane, tx);
                        }
                    },
                )),
        )
        .child(copy(
            "Double-click an app to route it now, or drag it onto a network.",
            11.5,
            450.0,
            FAINT,
        ));
    Some(layer("picker-layer", at, body))
}

fn ghost(state: &State) -> Option<El> {
    let drag = state.drag.as_ref().filter(|d| d.active)?;
    let path = match &drag.source {
        DragSource::Route(key) => state.binding(key).map(|b| b.app.clone()).unwrap_or_default(),
        DragSource::App(app) => app.path.clone(),
    };
    let [x, y] = drag.at;
    Some(
        row()
            .key("drag-ghost")
            .absolute(x + 14.0, y + 8.0)
            .h(34.0)
            .px(10.0)
            .gap(8.0)
            .center_y()
            .radius(4.0)
            .fill(ink(ACTIVE))
            .border(1.0, ink(ACCENT))
            .opacity(0.92)
            .a11y_hidden()
            .child(app_icon(state, &path, FOCUS, 22.0))
            .child(copy(drag.name.clone(), 13.0, 650.0, TEXT)),
    )
}

/// The layers over the page, bottom to top.
pub(super) fn layers(state: &State, ctx: &mut Cx<State>) -> Vec<El> {
    let window = ctx
        .window_layout("intermux")
        .map_or_else(|| state.memory.window.unwrap_or([1240.0, 775.0]), |r| [r[2], r[3]]);
    let mut layers = Vec::new();
    if let Some(picker) = picker(state, ctx, window) {
        layers.push(picker);
    }
    if let Some(popover) = &state.popover {
        let (body, anchor) = match popover {
            Popover::Move { key, anchor } => (move_list(state, key), anchor),
            Popover::MoveChoice { key, to, anchor } => (move_choice(state, key, to), anchor),
            Popover::AppMenu { key, anchor } => (app_menu(state, key), anchor),
            Popover::LaneMenu { iface, anchor } => (lane_menu(state, iface), anchor),
        };
        let height = match popover {
            Popover::AppMenu { key, .. } => {
                let moves = actions::move_targets(state, key).len();
                let choices = if state.saved_routes() { 1 + CHOICES.len() + 1 } else { 0 };
                menu_height(1 + 3 + if moves > 0 { 1 + moves } else { 0 } + choices + 3, 3)
            }
            Popover::LaneMenu { .. } => menu_height(9, 1),
            Popover::MoveChoice { .. } => 200.0,
            Popover::Move { key, .. } => menu_height(2 + actions::move_targets(state, key).len(), 0),
        };
        let rect = anchor_rect(ctx, anchor);
        let at = place(rect, [MENU_W.max(300.0), height], window);
        layers.push(layer("popover-layer", at, body.modal(true, close_popover)));
    }
    if let Some(ghost) = ghost(state) {
        layers.push(ghost);
    }
    layers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn popovers_open_under_their_anchor_and_stay_in_the_window() {
        let window = [1000.0, 700.0];
        // Right-aligned under a button.
        assert_eq!(place(Some([600.0, 100.0, 80.0, 26.0]), [300.0, 200.0], window), [380.0, 130.0]);
        // No room below: above the button.
        assert_eq!(place(Some([600.0, 600.0, 80.0, 26.0]), [300.0, 200.0], window), [380.0, 396.0]);
        // At a point near the right edge: pulled in.
        assert_eq!(place(Some([950.0, 50.0, 0.0, 0.0]), [300.0, 200.0], window), [692.0, 54.0]);
        // Taller than the room above and below: pinned to the bottom edge.
        assert_eq!(place(Some([10.0, 300.0, 0.0, 0.0]), [300.0, 600.0], window), [10.0, 92.0]);
    }

    #[test]
    fn typed_paths_are_recognised() {
        assert!(looks_like_path("/usr/bin/vlc"));
        assert!(looks_like_path(r"C:\Program Files\VLC\vlc.exe"));
        assert!(!looks_like_path("firefox"));
    }
}

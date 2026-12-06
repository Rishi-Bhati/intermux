//! The Routes page: one table in a group box. The Default network row sits on top; each lane is
//! a parent row with its apps nested under it. Details below is information only.

use super::actions::{self, can_check_ip, waiting};
use super::*;
use crate::model::{
    Anchor, Binding, DragSource, DropTarget, Interface, Job, JobPhase, Rate, RouteStatus,
    NEEDS_RESTART, Selection, rate_text, status_word,
};
use rune::{LineCap, Shape, canvas};
use std::collections::VecDeque;

const STATUS_W: f32 = 165.0;
const TRAFFIC_W: f32 = 104.0;
const RESTORE_W: f32 = 58.0;
const ACTIONS_W: f32 = 324.0;
const INDENT: f32 = 30.0;

pub(super) fn kind(iface: &Interface) -> &'static str {
    match iface.kind.as_str() {
        "ethernet" => "Ethernet",
        "wifi" => "Wi-Fi",
        "usb" => "USB tether",
        "vpn" => "VPN tunnel",
        "mobile" => "Mobile",
        "bluetooth" => "Bluetooth",
        "virtual" => "Virtual",
        _ => "Network",
    }
}

pub(super) fn route_color(iface: &Interface) -> &'static str {
    match iface.kind.as_str() {
        "wifi" => VIOLET,
        "usb" | "mobile" => GREEN,
        "vpn" => "#e7a8d8",
        _ => CYAN,
    }
}

/// "Wi-Fi 2 · Wi-Fi · 192.168.1.8": the adapter, its kind and its address.
pub(super) fn sub_line(iface: &Interface) -> String {
    let mut parts = vec![iface.name.clone(), kind(iface).to_string()];
    if let Some(ip) = iface.ipv4.first() {
        parts.push(ip.split('/').next().unwrap_or(ip).to_string());
    }
    parts.join(" · ")
}

fn lane_state(state: &State, iface: &Interface) -> (String, &'static str) {
    if waiting(state, &iface.name) && !iface.is_up() {
        return (format!("Waiting for {}", iface.title()), AMBER);
    }
    match iface.state.as_str() {
        "missing" | "down" => ("Not connected".into(), AMBER),
        _ if !iface.bindable => ("No usable route".into(), AMBER),
        _ if waiting(state, &iface.name) => (format!("Waiting for {}", iface.title()), AMBER),
        _ => ("Connected".into(), GREEN),
    }
}

fn mark(iface: &Interface, side: f32) -> El {
    let color = route_color(iface);
    let glyph = match iface.kind.as_str() {
        "wifi" => "◉",
        "usb" | "mobile" => "↥",
        "vpn" => "◇",
        _ => "↔",
    };
    el().size(side, side)
        .radius(4.0)
        .center()
        .fill(ink(color).alpha(if iface.is_up() { 0.11 } else { 0.05 }))
        .border(1.0, ink(color).alpha(0.17))
        .child(mono(glyph, side * 0.5, if iface.is_up() { color } else { FAINT }))
}

pub(super) fn app_icon(state: &State, path: &str, color: &str, size: f32) -> El {
    let square = el()
        .size(size, size)
        .radius(4.0)
        .center()
        .fill(ink(color).alpha(0.11));
    if let Some(icon) = state.icons.get(path).filter(|image| image.is_ready()) {
        return square.child(el().size(size * 0.8, size * 0.8).pixels(icon.pixels()));
    }
    let ink = ink(color).alpha(0.74);
    square.child(
        col()
            .size(size * 0.5, size * 0.41)
            .radius(2.0)
            .border(1.25, ink)
            .child(
                el().w_full()
                    .h(size * 0.12)
                    .border_sides([0.0, 0.0, 1.0, 0.0], ink),
            ),
    )
}

/// A small download sparkline with the current rates under it.
fn sparkline(values: Option<&VecDeque<f64>>, rates: Option<&Rate>, color: &str) -> El {
    const W: f32 = 96.0;
    const H: f32 = 18.0;
    let mut shape = Shape::new().line([0.0, H - 0.5], [W, H - 0.5], 1.0, LineCap::Butt, ink(LINE));
    if let Some(values) = values.filter(|v| v.len() > 1) {
        let peak = values.iter().copied().fold(32_768_f64, f64::max);
        let span = W / 41.0;
        let line: Vec<[f32; 2]> = values
            .iter()
            .enumerate()
            .map(|(i, value)| {
                let remaining = values.len() - 1 - i;
                [W - span * remaining as f32, H - 1.5 - (value / peak) as f32 * (H - 3.0)]
            })
            .collect();
        shape = shape.stroke(line, 1.3, ink(color));
    }
    col()
        .gap(2.0)
        .child(canvas(shape).size(W, H).a11y_hidden())
        .child(mono(
            format!(
                "↓ {}  ↑ {}",
                rate_text(rates.and_then(|r| r.down)),
                rate_text(rates.and_then(|r| r.up))
            ),
            9.5,
            MUTED,
        ))
}

/// A table row: selectable and focusable, Enter shows it in Details.
fn table_row(key: String, selected: bool, label: String, selection: Selection) -> El {
    let select = selection.clone();
    row()
        .key(key)
        .w_full()
        .min_h(44.0)
        .py(6.0)
        .px(10.0)
        .gap(10.0)
        .center_y()
        .fill(ink(if selected { ACTIVE } else { PANEL }))
        .hover(ink(if selected { ACTIVE } else { HOVER }))
        .role("row")
        .label(label)
        .focusable(true)
        .focus_ring(2.0, -2.0, ink(FOCUS))
        .on_press_tx(move |s: &mut State, tx| {
            tx.instant();
            s.popover = None;
            s.select(select.clone());
        })
        .on_key(move |s: &mut State, key, _| {
            if key.key == Key::Enter {
                s.select(selection.clone());
                s.details_open = true;
                s.remember_later();
                return true;
            }
            false
        })
}

fn cell(width: f32, child: El) -> El {
    row().w(width).min_w(0.0).center_y().child(child)
}

fn status_cell(state: &State, text: String, color: &str) -> El {
    let width = if state.narrow { 150.0 } else { STATUS_W };
    cell(
        width,
        copy(text.clone(), 12.5, 600.0, color)
            .truncate()
            .min_w(0.0)
            .help(text),
    )
}

fn actions_cell(state: &State, actions: El) -> El {
    if state.narrow {
        actions.flex_wrap()
    } else {
        row().w(ACTIONS_W).justify_end().child(actions)
    }
}

/// The table's columns over the rows.
fn header(state: &State) -> El {
    let label = |text: &str| copy(text, 11.5, 650.0, FAINT);
    let mut head = row()
        .w_full()
        .px(12.0)
        .py(6.0)
        .gap(10.0)
        .center_y()
        .border_sides([0.0, 0.0, 1.0, 0.0], ink(LINE))
        .child(label("Name").grow(1.0).min_w(0.0))
        .child(cell(if state.narrow { 150.0 } else { STATUS_W }, label("Status")));
    if !state.narrow {
        head = head
            .child(cell(TRAFFIC_W, label("↓↑ Traffic")))
            .child(cell(RESTORE_W, label("Restore")).help(
                "Route the app again automatically when its network comes back",
            ))
            .child(row().w(ACTIONS_W).justify_end().child(label("Actions")));
    }
    head
}

fn default_row(state: &State) -> El {
    let target = DropTarget::Default;
    let hint = state.drop_hint(&target);
    let over = state.drag.as_ref().is_some_and(|d| d.active && d.target == Some(DropTarget::Default));
    let (title, color) = match &hint {
        Some((text, ok)) => (text.clone(), if *ok { FOCUS } else { AMBER }),
        None => ("Default network".to_string(), TEXT),
    };
    let dragging = state.drag.as_ref().is_some_and(|d| d.active);
    let sub = if dragging {
        "Drop an app here to remove its route"
    } else {
        "Apps without a route use the system's own network"
    };
    let row = row()
        .key("default-network")
        .w_full()
        .min_h(44.0)
        .py(6.0)
        .px(10.0)
        .gap(10.0)
        .center_y()
        .role("row")
        .label("Default network")
        .child(
            el().size(26.0, 26.0)
                .radius(4.0)
                .center()
                .border(1.0, ink(BORDER))
                .child(mono("⌂", 13.0, MUTED)),
        )
        .child(
            col()
                .gap(1.0)
                .grow(1.0)
                .min_w(0.0)
                .child(copy(title, 14.0, 680.0, color).truncate())
                .child(copy(sub, 11.5, 480.0, FAINT).truncate()),
        )
        .child(status_cell(state, "Not routed".into(), FAINT));
    let row = if state.narrow {
        row
    } else {
        row.child(el().w(TRAFFIC_W + RESTORE_W + ACTIONS_W + 30.0))
    };
    col()
        .key("drop:default")
        .w_full()
        .on_layout_tx(|s: &mut State, rect, tx| {
            s.lane_rects.insert(String::new(), rect);
            tx.live_only();
        })
        .child(row)
        .children(over.then(drop_frame))
}

/// The 2 pt accent frame over the drop target, drawn above its rows.
fn drop_frame() -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .border(2.0, ink(ACCENT))
        .a11y_hidden()
}

fn lane_buttons(state: &State, iface: &Interface) -> El {
    let name = iface.name.clone();
    let blocked = state.blocked();
    let mut buttons = row().gap(6.0).center_y();
    if waiting(state, &name) {
        let n = name.clone();
        buttons = buttons.child(small_tx(
            format!("restorenow:{name}"),
            "Restore now",
            "Route the apps waiting for this network again now",
            !blocked && state.saved_routes(),
            move |s, _| {
                s.request("restore_now", json!({"iface": n}));
            },
        ));
    }
    for (action, label, help, enabled) in [
        ("add", "Add app…", "Route an app through this network", iface.routable()),
        ("dns", "DNS…", "Choose the DNS servers for apps on this network", iface.dns_editable()),
        ("limit", "Limit…", "Limit the speed of apps on this network", iface.limit_editable()),
    ] {
        let n = name.clone();
        let key = format!("{action}:{name}");
        let anchor = key.clone();
        buttons = buttons.child(small_tx(key, label, help, enabled && !blocked, move |s, tx| {
            actions::lane_action(s, &n, action, Anchor::Key(anchor.clone()), tx)
        }));
    }
    let n = name.clone();
    let key = format!("lanemore:{name}");
    let anchor = key.clone();
    buttons.child(small_tx(key, "⋯", "More: check public IP, remove all routes, lane order", true, move |s, tx| {
        actions::lane_context_menu(s, &n, Anchor::Key(anchor.clone()), tx)
    }))
}

fn lane_row(state: &State, iface: &Interface) -> El {
    let name = iface.name.clone();
    let selection = Selection::Interface(name.clone());
    let selected = state.selection.as_ref() == Some(&selection);
    let target = DropTarget::Lane(name.clone());
    let file = state.file_hover.as_ref().filter(|h| h.iface == name);
    let hint = state.drop_hint(&target).or_else(|| {
        file.map(|h| match (h.accepted, iface.routable()) {
            (true, true) => ("Drop to route it here".to_string(), true),
            (true, false) => ("Not connected".to_string(), false),
            (false, _) => ("Not an application".to_string(), false),
        })
    });
    let (title, title_color) = match &hint {
        Some((text, ok)) => (text.clone(), if *ok { FOCUS } else { AMBER }),
        None => (
            iface.title().to_string(),
            if iface.is_up() { TEXT } else { MUTED },
        ),
    };
    let (status, status_color) = lane_state(state, iface);
    let label = format!("{}. {}. {status}", iface.title(), sub_line(iface));
    let n = name.clone();
    let m = name.clone();
    let mut line = table_row(format!("lane:{name}"), selected, label, selection)
        .on_double_press_tx(move |s: &mut State, tx| {
            if s.interface(&n).is_some_and(Interface::routable) {
                actions::lane_action(s, &n, "add", Anchor::Key(format!("lane:{n}")), tx);
            }
        })
        .on_secondary_press(move |s: &mut State, p, tx| {
            actions::lane_context_menu(s, &m, Anchor::Point(p.x, p.y), tx)
        })
        .child(mark(iface, 26.0))
        .child(
            col()
                .gap(1.0)
                .grow(1.0)
                .min_w(0.0)
                .child(copy(title, 14.5, 700.0, title_color).truncate())
                .child(mono(sub_line(iface), 10.5, FAINT).truncate()),
        )
        .child(status_cell(state, status, status_color));
    if state.narrow {
        return col()
            .w_full()
            .child(line)
            .child(row().px(INDENT + 10.0).pb(8.0).child(lane_buttons(state, iface).flex_wrap()));
    }
    line = line
        .child(cell(
            TRAFFIC_W,
            if iface.is_up() {
                sparkline(state.histories.get(&name), iface.rates.as_ref(), route_color(iface))
            } else {
                el()
            },
        ))
        .child(el().w(RESTORE_W))
        .child(actions_cell(state, lane_buttons(state, iface)));
    line
}

fn app_buttons(state: &State, binding: &Binding) -> El {
    let key = binding.key();
    let status = binding.route_status();
    let work = state.row_work.contains_key(&key);
    let failed = state.row_errors.contains_key(&key) || status == RouteStatus::Failed;
    let blocked = state.blocked() || work;
    let mut buttons = row().gap(6.0).center_y();
    let (first, first_help, first_action, first_enabled) = if let Some(error) = state.row_errors.get(&key) {
        let (label, help) = error.retry_button();
        (label, help, "retry", true)
    } else if failed {
        ("Retry", "Try this again", "retry", true)
    } else if status == RouteStatus::Routed {
        ("Restart", "Close the app and start it again through this route (Ctrl+R)", "start", true)
    } else {
        (
            "Start",
            "Start the app through this route",
            "start",
            matches!(status, RouteStatus::NotRunning),
        )
    };
    let button = |id: &'static str, label: &str, help: &str, enabled: bool| {
        let row_key = key.clone();
        let element = format!("{id}:{key}");
        let anchor = element.clone();
        small_tx(element, label, help, enabled && !blocked, move |s, tx| {
            if id != "move" {
                actions::keep_focus(s, &row_key, id, tx);
            }
            actions::app_action(s, &row_key, id, Anchor::Key(anchor.clone()), tx)
        })
    };
    buttons = buttons
        .child(button(first_action, first, first_help, first_enabled))
        .child(button("close", "Close", "Close the app. Its route is kept (Ctrl+W)", binding.running))
        .child(button(
            "move",
            "Move ▾",
            "Move the app to another network (Ctrl+1…9)",
            !actions::move_targets(state, &key).is_empty(),
        ))
        .child(button(
            "remove",
            "Remove route",
            if state.can_remove(binding) {
                "The app keeps running and uses the default network (Delete)"
            } else {
                "Update InterMux to remove a route without closing the app"
            },
            state.can_remove(binding),
        ));
    let row_key = key.clone();
    let more = format!("more:{key}");
    let anchor = more.clone();
    buttons.child(small_tx(more, "⋯", "More: running-app choice, open log, force quit, forget", true, move |s, tx| {
        actions::context_menu(s, &row_key, Anchor::Key(anchor.clone()), tx)
    }))
}

fn app_row(state: &State, binding: &Binding, lane: &Interface) -> El {
    let key = binding.key();
    let selection = Selection::App(key.clone());
    let selected = state.selection.as_ref() == Some(&selection);
    let status = binding.route_status();
    let (word, color) = if let Some(work) = state.row_work.get(&key) {
        (work.clone(), FOCUS)
    } else if let Some(error) = state.row_errors.get(&key) {
        (error.text(), if error.needs_restart() { AMBER } else { RED })
    } else {
        let color = match status {
            RouteStatus::Routed => route_color(lane),
            RouteStatus::NotRunning => FAINT,
            RouteStatus::Waiting => AMBER,
            RouteStatus::Starting => FOCUS,
            RouteStatus::Failed => RED,
        };
        (status_word(binding, lane.title()), color)
    };
    let dimmed = matches!(status, RouteStatus::Waiting | RouteStatus::NotRunning);
    let dragging = state
        .drag
        .as_ref()
        .is_some_and(|d| d.active && d.source == DragSource::Route(key.clone()));
    let sub = if binding.kind == "shifted" {
        "Moved without restarting".to_string()
    } else {
        binding.app.clone()
    };
    let source = DragSource::Route(key.clone());
    let name = binding.name.clone();
    let k1 = key.clone();
    let k2 = key.clone();
    let mut line = table_row(key.clone(), selected, format!("{}, {word}", binding.name), selection)
        .opacity(if dragging { 0.45 } else { 1.0 })
        .on_double_press_tx(move |s: &mut State, _| {
            // Start if not running; never restarts.
            if s.binding(&k1).is_some_and(|b| b.route_status() == RouteStatus::NotRunning) {
                s.start_or_restart(&k1);
            }
        })
        .on_secondary_press(move |s: &mut State, p, tx| {
            actions::context_menu(s, &k2, Anchor::Point(p.x, p.y), tx)
        })
        .on_drag(move |s: &mut State, drag, tx| actions::drag(s, &source, &name, drag, tx))
        .child(el().w(INDENT - 10.0))
        .child(app_icon(state, &binding.app, route_color(lane), 24.0))
        .child(
            col()
                .gap(1.0)
                .grow(1.0)
                .min_w(0.0)
                .child(copy(binding.name.clone(), 13.5, 630.0, if dimmed { MUTED } else { TEXT }).truncate())
                .child(copy(sub, 10.5, 450.0, FAINT).truncate()),
        )
        .child(status_cell(state, word, color));
    let restore_key = key.clone();
    let restore = checkbox(
        format!("restore:{key}"),
        if state.narrow { "Restore" } else { "" },
        binding.restore,
        state.saved_routes(),
        move |s, tx| actions::app_action(s, &restore_key, "restore", Anchor::Key(String::new()), tx),
    )
    .label(format!("Restore {} automatically", binding.name))
    .help("Route the app again automatically when its network comes back");
    if state.narrow {
        return col().w_full().child(line).child(
            row()
                .px(INDENT + 10.0)
                .pb(8.0)
                .gap(10.0)
                .center_y()
                .flex_wrap()
                .children(state.saved_routes().then_some(restore))
                .child(app_buttons(state, binding).flex_wrap()),
        );
    }
    line = line
        .child(el().w(TRAFFIC_W))
        .child(cell(RESTORE_W, if state.saved_routes() { restore } else { el() }))
        .child(actions_cell(state, app_buttons(state, binding)));
    line
}

fn job_row(state: &State, job: &Job, lane: &Interface) -> El {
    let key = job.key();
    let selection = Selection::App(key.clone());
    let selected = state.selection.as_ref() == Some(&selection);
    let failed = job.phase == JobPhase::Failed;
    let restart = job.code == NEEDS_RESTART;
    let (word, color) = if failed && restart {
        (job.error.clone().unwrap_or_default(), AMBER)
    } else if failed {
        (
            format!("Failed: {}", job.error.as_deref().unwrap_or("the route was not made")),
            RED,
        )
    } else {
        ("Starting…".to_string(), FOCUS)
    };
    let mut buttons = row().gap(6.0);
    if failed {
        let retry = if restart {
            ("retry", "Close and reopen", "Close the app and open it again through this network")
        } else {
            ("retry", "Retry", "Try routing the app again")
        };
        for (id, label, help) in [
            retry,
            ("dismiss", "Dismiss", "Forget this failed add"),
        ] {
            let row_key = key.clone();
            buttons = buttons.child(small_tx(format!("{id}:{key}"), label, help, true, move |s, tx| {
                actions::keep_focus(s, &row_key, id, tx);
                actions::app_action(s, &row_key, id, Anchor::Key(String::new()), tx)
            }));
        }
    }
    let line = table_row(key.clone(), selected, format!("{}, {word}", job.app.name), selection)
        .child(el().w(INDENT - 10.0))
        .child(app_icon(state, &job.app.path, route_color(lane), 24.0))
        .child(
            col()
                .gap(1.0)
                .grow(1.0)
                .min_w(0.0)
                .child(copy(job.app.name.clone(), 13.5, 630.0, TEXT).truncate())
                .child(copy(job.app.path.clone(), 10.5, 450.0, FAINT).truncate()),
        )
        .child(status_cell(state, word, color));
    if state.narrow {
        return col()
            .w_full()
            .child(line)
            .child(row().px(INDENT + 10.0).pb(8.0).child(buttons));
    }
    line.child(el().w(TRAFFIC_W + RESTORE_W))
        .child(actions_cell(state, buttons))
}

fn lane_group(state: &State, iface: &Interface) -> El {
    let name = iface.name.clone();
    let over = state.drag.as_ref().is_some_and(|d| {
        d.active && d.target == Some(DropTarget::Lane(name.clone()))
    }) || state.file_hover.as_ref().is_some_and(|h| h.iface == name);
    let windows = state.windows();
    let lane_name = name.clone();
    let hover_name = name.clone();
    let reject_name = name.clone();
    let mut group = col()
        .key(format!("group:{name}"))
        .w_full()
        .on_layout_tx(move |s: &mut State, rect, tx| {
            s.lane_rects.insert(lane_name.clone(), rect);
            tx.live_only();
        })
        .on_drop_files({
            let name = name.clone();
            move |s: &mut State, files, _| actions::drop_files(s, &name, files)
        })
        .accepts_files(move |path| actions::is_app_file(windows, path, actions::is_executable))
        .on_drop_hover(move |s: &mut State, over, _| {
            s.file_hover = over.then(|| crate::model::FileHover {
                iface: hover_name.clone(),
                accepted: true,
            });
        })
        .on_drop_rejected(|s: &mut State, _, _| {
            s.file_hover = None;
            s.status = Some(("Not an application. Drop a program or its shortcut.".into(), true));
        })
        .on_drop_rejected_hover(move |s: &mut State, over, _| {
            s.file_hover = over.then(|| crate::model::FileHover {
                iface: reject_name.clone(),
                accepted: false,
            });
        })
        .child(lane_row(state, iface));
    let apps: Vec<_> = state.bindings().iter().filter(|b| b.iface == name).collect();
    let jobs: Vec<_> = state.jobs.iter().filter(|j| j.iface == name).collect();
    if apps.is_empty() && jobs.is_empty() {
        let hint = if iface.routable() {
            "No apps routed here. Use Add app…, or drag an app onto this network."
        } else {
            "No apps routed here."
        };
        group = group.child(
            row()
                .px(INDENT + 10.0)
                .pb(8.0)
                .child(copy(hint, 12.0, 450.0, FAINT)),
        );
    }
    for binding in apps {
        group = group.child(app_row(state, binding, iface));
    }
    for job in jobs {
        group = group.child(job_row(state, job, iface));
    }
    if over {
        group = group.child(drop_frame());
    }
    group
}

fn graph(values: Option<&VecDeque<f64>>, color: &str) -> El {
    const WIDTH: f32 = 242.0;
    const HEIGHT: f32 = 88.0;
    // One canvas holds the gridlines, area and line, so a traffic tick rebuilds three
    // elements instead of one per sample.
    let mut shape = Shape::new();
    for i in 1..4 {
        let y = HEIGHT / 4.0 * i as f32 + 0.5;
        shape = shape.line([1.0, y], [WIDTH - 1.0, y], 1.0, LineCap::Butt, ink(LINE));
    }
    let chart = el()
        .size(WIDTH, HEIGHT)
        .radius(4.0)
        .clip_rounded(4.0)
        .fill(ink(BG))
        .border(1.0, ink(LINE));
    let Some(values) = values.filter(|series| series.len() > 1) else {
        return chart
            .child(
                canvas(shape)
                    .size(WIDTH, HEIGHT)
                    .absolute(0.0, 0.0)
                    .a11y_hidden(),
            )
            .child(el().w_full().h_full().center().child(copy(
                "Waiting for traffic samples",
                11.0,
                500.0,
                FAINT,
            )));
    };
    let peak = values.iter().copied().fold(32_768_f64, f64::max);
    let span = (WIDTH - 14.0) / 41.0;
    let line: Vec<[f32; 2]> = values
        .iter()
        .enumerate()
        .map(|(i, value)| {
            let remaining = values.len() - 1 - i;
            [
                WIDTH - 7.0 - span * remaining as f32,
                HEIGHT - 9.0 - (value / peak) as f32 * (HEIGHT - 19.0),
            ]
        })
        .collect();
    let [first_x, _] = line[0];
    let [x, y] = line[line.len() - 1];
    let mut area = Vec::with_capacity(line.len() + 2);
    area.push([first_x, HEIGHT - 1.0]);
    area.extend_from_slice(&line);
    area.push([x, HEIGHT - 1.0]);
    shape = shape
        .fill(area, ink(color).alpha(0.10))
        .stroke(line, 1.7, ink(color));
    chart
        .child(
            canvas(shape)
                .size(WIDTH, HEIGHT)
                .absolute(0.0, 0.0)
                .a11y_hidden(),
        )
        .child(
            el().size(5.0, 5.0)
                .radius(3.0)
                .absolute(x - 2.0, y - 2.0)
                .fill(ink(color)),
        )
        .label(format!(
            "Download traffic. Peak scale {}.",
            rate_text(Some(peak))
        ))
}

fn data_row(label: &str, value: impl Into<String>) -> El {
    row()
        .gap(8.0)
        .center_y()
        .child(copy(label, 12.0, 550.0, FAINT).w(130.0))
        .child(mono(value, 11.0, TEXT).truncate().min_w(0.0).grow(1.0))
}

fn interface_details(state: &State, iface: &Interface) -> El {
    let (status, status_color) = lane_state(state, iface);
    let color = route_color(iface);
    let limit = iface.limit.as_ref().map(|r| {
        let rate = |v: Option<f64>| v.map_or("—".into(), |v| format!("{v}"));
        format!("↓ {} / ↑ {} Mbit/s", rate(r.down), rate(r.up))
    });
    let dns = if iface.dns.is_empty() {
        "Automatic".into()
    } else {
        iface.dns.join(", ")
    };
    let routes = state.bindings().iter().filter(|b| b.iface == iface.name).count();
    let facts = col()
        .gap(7.0)
        .grow(1.0)
        .min_w(0.0)
        .child(
            row()
                .gap(9.0)
                .center_y()
                .child(mark(iface, 34.0))
                .child(
                    col()
                        .gap(2.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(copy(iface.title().to_string(), 17.0, 720.0, TEXT).truncate())
                        .child(copy(status, 12.0, 600.0, status_color)),
                ),
        )
        .child(data_row("Adapter", iface.name.clone()))
        .child(data_row("Kind", kind(iface)))
        .child(data_row("Wi-Fi network", iface.ssid.clone().unwrap_or_else(|| "—".into())))
        .child(data_row("IPv4 address", iface.ipv4.first().cloned().unwrap_or_else(|| "—".into())))
        .child(data_row("Gateway", iface.gateway.clone().unwrap_or_else(|| "—".into())))
        .child(data_row("DNS", dns))
        .child(data_row("Speed limit", limit.unwrap_or_else(|| "Unlimited".into())))
        .child(data_row(
            "Public IP",
            state.public_ips.get(&iface.name).cloned().unwrap_or_else(|| {
                if can_check_ip(state, &iface.name) {
                    "Not checked (lane ⋯ → Check public IP)".into()
                } else {
                    "Not checked".into()
                }
            }),
        ))
        .child(data_row("Routes", routes.to_string()));
    let chart = col()
        .gap(6.0)
        .child(copy("Download traffic", 12.0, 650.0, MUTED))
        .child(graph(state.histories.get(&iface.name), color))
        .child(mono(
            format!(
                "↓ {}   ↑ {}",
                rate_text(iface.rates.as_ref().and_then(|r| r.down)),
                rate_text(iface.rates.as_ref().and_then(|r| r.up))
            ),
            11.0,
            TEXT,
        ));
    if state.narrow {
        col().gap(12.0).child(facts).child(chart)
    } else {
        row().gap(18.0).items_start().child(facts).child(chart)
    }
}

fn app_details(state: &State, app: &Binding) -> El {
    let lane = state.lane_title(&app.iface);
    let choice = super::actions::CHOICES
        .iter()
        .find(|(id, _)| *id == app.choice())
        .map_or("Ask", |(_, label)| label);
    let mut info = col()
        .gap(7.0)
        .child(
            row()
                .gap(10.0)
                .center_y()
                .child(app_icon(state, &app.app, FOCUS, 34.0))
                .child(
                    col()
                        .gap(2.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(copy(app.name.clone(), 17.0, 700.0, TEXT).truncate())
                        .child(copy(status_word(app, &lane), 12.0, 600.0, MUTED)),
                ),
        )
        .child(data_row("Routed through", lane))
        .child(data_row("Adapter", app.iface.clone()))
        .child(data_row(
            "Processes",
            if app.pids.is_empty() {
                "—".to_string()
            } else {
                app.pids
                    .iter()
                    .map(u32::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            },
        ));
    if state.saved_routes() {
        info = info
            .child(data_row("Restore automatically", if app.restore { "Yes" } else { "No" }))
            .child(data_row("When already running", choice))
            .child(data_row("Network", app.network.clone().unwrap_or_else(|| "Any".into())));
    }
    if let Some(log) = &app.log_path {
        info = info.child(data_row("Log", log.clone()));
    }
    info.child(copy(app.app.clone(), 11.5, 480.0, MUTED).wrap_anywhere())
}

fn details(state: &State) -> Option<El> {
    match state.selection.as_ref()? {
        Selection::App(key) => state.binding(key).map(|app| app_details(state, app)),
        Selection::Interface(name) => state
            .interface(name)
            .map(|iface| interface_details(state, iface)),
    }
}

pub(super) fn routes(state: &State) -> El {
    if state.interfaces().is_empty() {
        let (title, detail) = if state.snapshot.is_some() {
            (
                "No networks available",
                "Connect to a network, then refresh to see it here.",
            )
        } else {
            (
                "Reading your network",
                "Your networks and routed apps will appear here.",
            )
        };
        return group_box(
            "routes-table",
            "Routes",
            None,
            col()
                .gap(6.0)
                .padding(8.0)
                .child(copy(title, 16.0, 650.0, TEXT))
                .child(copy(detail, 13.0, 450.0, MUTED).wrap()),
        );
    }
    let routed = state
        .bindings()
        .iter()
        .filter(|app| app.route_status() == RouteStatus::Routed)
        .count();
    let saved = state.bindings().len();
    let summary = mono(
        format!("{} networks · {routed} running · {saved} routes", state.interfaces().len()),
        11.0,
        MUTED,
    );
    let toggle = small_tx(
        "toggle-details",
        if state.details_open { "Hide details" } else { "Show details" },
        "Show information about the selected row",
        true,
        |s, _| {
            s.details_open = !s.details_open;
            s.remember_later();
        },
    );
    let mut table = col()
        .key("routes-rows")
        .w_full()
        .border(1.0, ink(LINE))
        .radius(3.0)
        .clip_rounded(3.0)
        .fill(ink(PANEL))
        .child(header(state))
        .child(default_row(state));
    for iface in state.lanes() {
        table = table.child(rule()).child(lane_group(state, iface));
    }
    let mut page = col().w_full().gap(14.0).child(group_box(
        "routes-table",
        "Routes",
        Some(row().gap(12.0).center_y().child(summary).child(toggle)),
        table,
    ));
    if state.details_open
        && let Some(details) = details(state)
    {
        page = page.child(group_box("details", "Details", None, details));
    }
    page
}

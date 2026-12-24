use super::actions;
use super::*;
use crate::model::{
    Binding, DragSource, DropTarget, Interface, Job, JobPhase, Rate, RouteStatus, Selection,
    rate_text, status_word,
};
use rune::{LineCap, Shape, canvas};
use std::collections::VecDeque;

pub(super) fn kind(iface: &Interface) -> &'static str {
    match iface.kind.as_str() {
        "ethernet" => "Ethernet",
        "wifi" => "Wi-Fi",
        "usb" => "USB tether",
        "vpn" => "VPN tunnel",
        "mobile" => "Mobile",
        "bluetooth" => "Bluetooth",
        "virtual" => "Virtual",
        _ => "Interface",
    }
}

/// The card's second line: the network's name (Wi-Fi name, else the adapter) and, when that is
/// not the adapter, the adapter after it.
pub(super) fn subtitle(iface: &Interface) -> String {
    let title = iface.title();
    if title == iface.name {
        iface.name.clone()
    } else {
        format!("{title}  /  {}", iface.name)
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

fn interface_state(iface: &Interface) -> (&'static str, &'static str) {
    match iface.state.as_str() {
        "missing" => ("Missing", AMBER),
        "down" => ("Disconnected", AMBER),
        _ if !iface.bindable => ("No usable route", AMBER),
        _ => ("Connected", GREEN),
    }
}

fn mark(iface: &Interface, large: bool) -> El {
    let color = route_color(iface);
    let side = if large { 42.0 } else { 33.0 };
    let glyph = match iface.kind.as_str() {
        "wifi" => "◉",
        "usb" | "mobile" => "↥",
        "vpn" => "◇",
        _ => "↔",
    };
    el().size(side, side)
        .radius(6.0)
        .center()
        .fill(ink(color).alpha(0.11))
        .border(1.0, ink(color).alpha(0.17))
        .child(mono(glyph, if large { 20.0 } else { 17.0 }, color))
}

pub(super) fn app_icon(state: &State, path: &str, color: &str, size: f32) -> El {
    let square = el()
        .size(size, size)
        .radius(5.0)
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

fn rates_line(rates: Option<&Rate>) -> El {
    row()
        .gap(12.0)
        .center_y()
        .child(mono(
            format!("↓ {}", rate_text(rates.and_then(|v| v.down))),
            11.5,
            TEXT,
        ))
        .child(mono(
            format!("↑ {}", rate_text(rates.and_then(|v| v.up))),
            11.5,
            MUTED,
        ))
}

/// What a card says while something is dragged over it, and whether it takes the drop.
fn drop_hint(state: &State, name: &str) -> Option<(String, bool)> {
    if let Some(hover) = state.file_hover.as_ref().filter(|h| h.iface == name) {
        let routable = state.interface(name).is_some_and(Interface::routable);
        return Some(match (hover.accepted, routable) {
            (false, _) => ("Not an application".into(), false),
            (true, false) => ("Not connected".into(), false),
            (true, true) => ("Drop to route the app here".into(), true),
        });
    }
    state.drop_hint(&DropTarget::Lane(name.to_string()))
}

/// The 2 pt frame over a drop target, drawn above its rows.
fn drop_frame(ok: bool) -> El {
    el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(7.0)
        .border(2.0, ink(if ok { ACCENT } else { AMBER }))
        .a11y_hidden()
}

fn group(state: &State, iface: &Interface) -> El {
    let name = iface.name.clone();
    let selected = state.selection.as_ref() == Some(&Selection::Interface(name.clone()));
    let color = route_color(iface);
    let (status, status_color) = interface_state(iface);
    let hint = drop_hint(state, &name);
    let apps: Vec<_> = state
        .bindings()
        .iter()
        .filter(|app| app.iface == name)
        .collect();
    let jobs: Vec<_> = state
        .jobs
        .iter()
        .filter(|job| job.iface == name && !job.queued)
        .collect();
    let windows = state.windows();
    let (rects, hover, reject) = (name.clone(), name.clone(), name.clone());
    let (twice, menu) = (name.clone(), name.clone());
    let header = pressable(
        row()
            .key(format!("iface:{name}"))
            .w_full()
            .h(59.0)
            .gap(10.0)
            .px(12.0)
            .center_y()
            .border_sides([0.0, 0.0, 0.0, 2.0], ink(color))
            .fill(ink(if selected { ACTIVE } else { PANEL }))
            .hover(ink(HOVER))
            .child(mark(iface, false))
            .child(
                col()
                    .gap(2.0)
                    .min_w(0.0)
                    .grow(1.0)
                    .child(copy(kind(iface), 16.0, 700.0, TEXT))
                    .child(mono(subtitle(iface), 11.0, MUTED).truncate()),
            )
            .child(match &hint {
                Some((text, ok)) => {
                    copy(text.clone(), 12.0, 650.0, if *ok { FOCUS } else { AMBER })
                        .truncate()
                        .min_w(0.0)
                }
                None if state.narrow => el(),
                None => rates_line(iface.rates.as_ref()),
            })
            .child(badge(status, status_color)),
        &format!("{} {}. {status}", kind(iface), subtitle(iface)),
        true,
    )
    .on_press(move |s: &mut State| s.choose_interface(name.clone()))
    // Double-click a card: route an app through it.
    .on_double_press_tx(move |s: &mut State, tx| {
        if s.interface(&twice).is_some_and(Interface::routable) {
            actions::lane_action(s, &twice, "add", tx);
        }
    })
    .on_secondary_press(move |s: &mut State, _, tx| actions::lane_context_menu(s, &menu, tx));
    let name = iface.name.clone();
    let mut card = panel()
        .w_full()
        .key(format!("group:{name}"))
        .clip_rounded(7.0)
        .on_layout_tx(move |s: &mut State, rect, tx| {
            s.lane_rects.insert(rects.clone(), rect);
            tx.live_only();
        })
        // An app dropped from the desktop, a file manager or the app menu routes through it.
        .on_drop_files({
            let name = name.clone();
            move |s: &mut State, files, _| actions::drop_files(s, Some(&name), files)
        })
        .accepts_files(move |path| actions::is_app_file(windows, path, actions::is_executable))
        .on_drop_hover(move |s: &mut State, over, _| {
            s.file_hover = over.then(|| crate::model::FileHover {
                iface: hover.clone(),
                accepted: true,
            });
        })
        .on_drop_rejected(|s: &mut State, _, _| {
            s.file_hover = None;
            s.status = Some((
                "Not an application. Drop a program or its shortcut.".into(),
                true,
            ));
        })
        .on_drop_rejected_hover(move |s: &mut State, over, _| {
            s.file_hover = over.then(|| crate::model::FileHover {
                iface: reject.clone(),
                accepted: false,
            });
        })
        .child(header);
    if apps.is_empty() && jobs.is_empty() {
        card = card
            .child(rule())
            .child(row().h(41.0).px(14.0).center_y().child(copy(
                "No apps routed through this interface",
                13.0,
                450.0,
                FAINT,
            )));
    } else {
        for app in apps {
            card = card.child(rule()).child(app_row(state, app, iface));
        }
        for job in jobs {
            card = card.child(rule()).child(job_row(state, job, color));
        }
    }
    if let Some((_, ok)) = hint {
        card = card.child(drop_frame(ok));
    }
    card
}

/// An app's status on its card: the words and their colour. Work on the row ("Moving…") and a
/// failed change on it come first.
fn app_status(state: &State, app: &Binding, color: &'static str) -> (String, &'static str) {
    let key = app.key();
    if let Some(work) = state.row_work.get(&key) {
        return (work.clone(), FAINT);
    }
    if let Some(error) = state.row_errors.get(&key) {
        return (error.text(), AMBER);
    }
    let lane = state.lane_title(&app.iface);
    let word = status_word(app, &lane);
    let color = match app.route_status() {
        RouteStatus::Routed => color,
        RouteStatus::Waiting | RouteStatus::Failed => AMBER,
        RouteStatus::NotRunning | RouteStatus::Starting => FAINT,
    };
    (word, color)
}

/// The one button an app's card row shows when it needs a hand: Retry (or Close and reopen) on a
/// failed change, Restore now while it waits for its network.
fn row_fix(state: &State, app: &Binding) -> Option<El> {
    let key = app.key();
    let idle = state.busy().is_none();
    if state.row_work.contains_key(&key) {
        return None;
    }
    if let Some(error) = state.row_errors.get(&key) {
        let (label, help) = error.retry_button();
        return Some(
            button_tx(
                format!("retry:{key}"),
                label,
                Button::Quiet,
                idle,
                move |s, tx| {
                    actions::keep_focus(s, &key, "retry", tx);
                    actions::app_action(s, &key, "retry", tx);
                },
            )
            .help(help),
        );
    }
    match app.route_status() {
        RouteStatus::Failed => Some(button_tx(
            format!("retry:{key}"),
            "Retry",
            Button::Quiet,
            idle,
            move |s, tx| {
                actions::keep_focus(s, &key, "retry", tx);
                actions::app_action(s, &key, "retry", tx);
            },
        )),
        RouteStatus::Waiting if state.saved_routes() => {
            let iface = app.iface.clone();
            Some(button(
                format!("restore-now:{key}"),
                "Restore now",
                Button::Quiet,
                idle,
                move |s| {
                    s.request("restore_now", json!({"iface": iface}));
                },
            ))
        }
        _ => None,
    }
}

fn app_row(state: &State, app: &Binding, iface: &Interface) -> El {
    let key = app.key();
    let color = route_color(iface);
    let (status, status_color) = app_status(state, app, color);
    let selected = state.selection.as_ref() == Some(&Selection::App(key.clone()));
    let dragging = state
        .drag
        .as_ref()
        .is_some_and(|d| d.active && d.source == DragSource::Route(key.clone()));
    let source = DragSource::Route(key.clone());
    let name = app.name.clone();
    let (twice, menu) = (key.clone(), key.clone());
    let mut line = row()
        .key(key.clone())
        .w_full()
        .h(46.0)
        .gap(9.0)
        .center_y()
        .px(14.0)
        .fill(ink(if selected { ACTIVE } else { PANEL }))
        .hover(ink(HOVER))
        .child(app_icon(state, &app.app, color, 26.0))
        .child(
            copy(app.name.clone(), 14.0, 630.0, TEXT)
                .truncate()
                .min_w(0.0)
                .grow(1.0),
        )
        .child(
            copy(status.clone(), 12.0, 600.0, status_color)
                .truncate()
                .max_w(280.0)
                .help_when_truncated(status.clone()),
        );
    if let Some(fix) = row_fix(state, app) {
        line = line.child(fix);
    }
    line = line.child(copy("›", 19.0, 450.0, FAINT));
    pressable(line, &format!("{}, {status}", app.name), true)
        .opacity(if dragging { 0.45 } else { 1.0 })
        .on_press(move |s: &mut State| s.select(Selection::App(key.clone())))
        // Double-click: start the app if it isn't running (never restarts it).
        .on_double_press_tx(move |s: &mut State, _| {
            if s.binding(&twice)
                .is_some_and(|b| b.route_status() == RouteStatus::NotRunning)
            {
                s.start_or_restart(&twice);
            }
        })
        .on_secondary_press(move |s: &mut State, _, tx| actions::context_menu(s, &menu, tx))
        .on_drag(move |s: &mut State, drag, tx| actions::drag(s, &source, &name, drag, tx))
}

/// What an add on its way to a card says.
fn job_status(job: &Job) -> (String, &'static str) {
    match job.phase {
        JobPhase::Held | JobPhase::Queued => ("Waiting to start".into(), FAINT),
        JobPhase::Checking => ("Checking…".into(), FAINT),
        JobPhase::Sending => ("Starting…".into(), FAINT),
        JobPhase::Done => (
            job.outcome.clone().unwrap_or_else(|| "Started".into()),
            GREEN,
        ),
        JobPhase::Failed => {
            let error = job.error.clone().unwrap_or_else(|| "Not routed".into());
            if job.code == crate::model::NEEDS_RESTART {
                (error, AMBER)
            } else {
                (format!("Failed: {error}"), AMBER)
            }
        }
    }
}

fn retry_label(job: &Job) -> &'static str {
    if job.code == crate::model::NEEDS_RESTART {
        "Close and reopen"
    } else {
        "Retry"
    }
}

fn job_row(state: &State, job: &Job, color: &str) -> El {
    let key = job.key();
    let (status, status_color) = job_status(job);
    let selected = state.selection.as_ref() == Some(&Selection::App(key.clone()));
    let mut line = row()
        .key(key.clone())
        .w_full()
        .h(46.0)
        .gap(9.0)
        .center_y()
        .px(14.0)
        .fill(ink(if selected { ACTIVE } else { PANEL }))
        .hover(ink(HOVER))
        .child(app_icon(state, &job.app.path, color, 26.0))
        .child(
            copy(job.app.name.clone(), 14.0, 630.0, TEXT)
                .truncate()
                .min_w(0.0)
                .grow(1.0),
        )
        .child(
            copy(status.clone(), 12.0, 600.0, status_color)
                .truncate()
                .max_w(280.0)
                .help_when_truncated(status.clone()),
        );
    if job.phase == JobPhase::Failed {
        let (retry, dismiss) = (key.clone(), key.clone());
        line = line
            .child(button_tx(
                format!("retry:{key}"),
                retry_label(job),
                Button::Quiet,
                true,
                move |s, tx| actions::app_action(s, &retry, "retry", tx),
            ))
            .child(button_tx(
                format!("dismiss:{key}"),
                "Dismiss",
                Button::Quiet,
                true,
                move |s, tx| {
                    actions::keep_focus(s, &dismiss, "dismiss", tx);
                    actions::app_action(s, &dismiss, "dismiss", tx);
                },
            ));
    }
    line = line.child(copy("›", 19.0, 450.0, FAINT));
    pressable(line, &format!("{}, {status}", job.app.name), true)
        .on_press(move |s: &mut State| s.select(Selection::App(key.clone())))
}

/// While an app row is dragged: the row under the pointer, and the Default network zone at the
/// bottom of the window (drop there, or anywhere that is not a card, to remove the route).
pub(super) fn drag_layers(state: &State) -> Vec<El> {
    let Some(drag) = state.drag.as_ref().filter(|d| d.active) else {
        return Vec::new();
    };
    let DragSource::Route(key) = &drag.source;
    let path = state
        .binding(key)
        .map(|b| b.app.clone())
        .unwrap_or_default();
    let target = drag.target.clone().unwrap_or(DropTarget::Default);
    let over = target == DropTarget::Default;
    let (title, title_color) = match state.drop_hint(&DropTarget::Default).filter(|_| over) {
        Some((text, ok)) => (text, if ok { FOCUS } else { AMBER }),
        None => ("Default network".to_string(), TEXT),
    };
    let inset = if state.narrow { 19.0 } else { 28.0 };
    let zone = row()
        .key("drop:default")
        .pin(Some(184.0 + inset), None, Some(inset), Some(inset))
        .h(59.0)
        .gap(10.0)
        .px(12.0)
        .center_y()
        .radius(8.0)
        .fill(ink(if over { ACTIVE } else { PANEL }))
        .border(if over { 2.0 } else { 1.0 }, ink(if over { ACCENT } else { BORDER }))
        .on_layout_tx(|s: &mut State, rect, tx| {
            s.lane_rects.insert(String::new(), rect);
            tx.live_only();
        })
        .child(
            el().size(33.0, 33.0)
                .radius(6.0)
                .center()
                .fill(ink(MUTED).alpha(0.11))
                .border(1.0, ink(MUTED).alpha(0.17))
                .child(mono("⌂", 17.0, MUTED)),
        )
        .child(
            col()
                .gap(2.0)
                .min_w(0.0)
                .grow(1.0)
                .child(copy(title, 16.0, 700.0, title_color).truncate())
                .child(copy(
                    "Drop an app here to remove its route. It keeps running on the default network.",
                    12.0,
                    500.0,
                    MUTED,
                ).truncate()),
        );
    let [x, y] = drag.at;
    let ghost = row()
        .key("drag-ghost")
        .absolute(x + 14.0, y + 8.0)
        .h(36.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(5.0)
        .fill(ink(ACTIVE))
        .border(1.0, ink(ACCENT))
        .opacity(0.92)
        .a11y_hidden()
        .child(app_icon(state, &path, FOCUS, 22.0))
        .child(copy(drag.name.clone(), 13.0, 650.0, TEXT));
    vec![zone, ghost]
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
        .radius(5.0)
        .clip_rounded(5.0)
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
        .child(copy(label, 12.0, 550.0, FAINT))
        .child(spacer())
        .child(mono(value, 11.0, TEXT).truncate().min_w(0.0))
}

fn details(state: &State) -> Option<El> {
    match &state.selection {
        Some(Selection::App(key)) if key.starts_with("job:") => state
            .jobs
            .iter()
            .find(|job| job.key() == *key)
            .map(|job| job_details(state, job)),
        Some(Selection::App(key)) => state.binding(key).map(|app| app_details(state, app)),
        Some(Selection::Interface(name)) => state
            .interface(name)
            .map(|iface| interface_details(state, iface)),
        None => None,
    }
}

fn interface_details(state: &State, iface: &Interface) -> El {
    let (status, status_color) = interface_state(iface);
    let color = route_color(iface);
    let busy = state.busy().is_some();
    let name = iface.name.clone();
    let rate = iface.rates.as_ref();
    let has_routes = iface.has_namespace || state.bindings().iter().any(|b| b.iface == iface.name);
    let checkable = !busy && actions::can_check_ip(state, &iface.name);
    let limit = iface.limit.as_ref().map(|r| {
        let rate = |v: Option<f64>| v.map_or("—".into(), |v| format!("{v}"));
        format!("↓ {} / ↑ {} Mbit/s", rate(r.down), rate(r.up))
    });
    let dns = if iface.dns.is_empty() {
        "Automatic".into()
    } else {
        iface.dns.join(", ")
    };
    let mut actions = row().gap(7.0).flex_wrap();
    if actions::waiting(state, &name) && state.saved_routes() {
        let name = name.clone();
        actions = actions.child(
            button(
                "interface-restore-now",
                "Restore now",
                Button::Quiet,
                !busy,
                move |s| {
                    s.request("restore_now", json!({"iface": name}));
                },
            )
            .help("Route the apps waiting for this network again now"),
        );
    }
    actions = actions
        .child(button(
            "interface-verify",
            "Check public IP",
            Button::Quiet,
            checkable,
            {
                let name = name.clone();
                move |s| {
                    s.request("verify", json!({"iface": name}));
                }
            },
        ))
        .child(button(
            "interface-dns",
            "Edit DNS",
            Button::Quiet,
            !busy && iface.dns_editable(),
            {
                let iface = iface.clone();
                move |s| s.edit_interface(iface.clone(), true)
            },
        ))
        .child(button(
            "interface-limit",
            "Speed limit",
            Button::Quiet,
            !busy && iface.limit_editable(),
            {
                let iface = iface.clone();
                move |s| s.edit_interface(iface.clone(), false)
            },
        ))
        .child(button_tx(
            "interface-remove",
            actions::remove_all_label(state),
            Button::Quiet,
            !busy && has_routes,
            move |s, tx| {
                actions::lane_action(s, &name, "remove_all", tx);
            },
        ));
    panel()
        .padding(15.0)
        .gap(13.0)
        .child(
            row()
                .gap(9.0)
                .center_y()
                .child(mark(iface, true))
                .child(
                    col()
                        .gap(2.0)
                        .grow(1.0)
                        .min_w(0.0)
                        .child(copy(kind(iface), 20.0, 720.0, TEXT))
                        .child(mono(subtitle(iface), 11.0, MUTED).truncate()),
                )
                .child(badge(status, status_color)),
        )
        .child(rule())
        .child(
            col()
                .gap(8.0)
                .child(
                    row()
                        .justify_between()
                        .center_y()
                        .child(copy("Interface traffic", 13.0, 680.0, TEXT))
                        .child(mono("Download", 10.0, color)),
                )
                .child(graph(state.histories.get(&iface.name), color))
                .child(rates_line(rate)),
        )
        .child(if iface.namespace_rates.is_some() {
            col()
                .gap(6.0)
                .child(copy("Shared traffic from routed apps", 12.0, 610.0, MUTED))
                .child(rates_line(iface.namespace_rates.as_ref()))
        } else {
            el()
        })
        .child(rule())
        .child(
            col()
                .gap(8.0)
                .child(data_row(
                    "IPv4 address",
                    iface.ipv4.first().cloned().unwrap_or_else(|| "—".into()),
                ))
                .child(data_row("DNS", dns))
                .child(data_row(
                    "Speed limit",
                    limit.unwrap_or_else(|| "Unlimited".into()),
                ))
                .child(data_row(
                    "Public IP",
                    state
                        .public_ips
                        .get(&iface.name)
                        .cloned()
                        .unwrap_or_else(|| "Unchecked".into()),
                )),
        )
        .child(actions)
}

/// A Details button acting on the selected app; focus stays on its row (see `keep_focus`).
fn app_action(key: &str, label: &str, action: &'static str, app: &Binding, enabled: bool) -> El {
    let row = app.key();
    button_tx(key, label, Button::Quiet, enabled, move |s, tx| {
        actions::keep_focus(s, &row, action, tx);
        actions::app_action(s, &row, action, tx);
    })
}

/// The badge at the top of an app's Details.
fn app_badge(app: &Binding) -> (&'static str, &'static str) {
    match app.route_status() {
        RouteStatus::Routed => ("Routed", GREEN),
        RouteStatus::NotRunning => ("Not running", FAINT),
        RouteStatus::Waiting => ("Waiting", AMBER),
        RouteStatus::Starting => ("Starting", FAINT),
        RouteStatus::Failed => ("Failed", AMBER),
    }
}

/// The route's remembered choices: Restore automatically and When already running.
fn remembered(state: &State, app: &Binding) -> El {
    let key = app.key();
    let profiles = actions::has_profiles(state, &app.app, &app.name);
    let restore_key = key.clone();
    let mut choices = row().gap(7.0).flex_wrap();
    for (code, label) in actions::CHOICES {
        if !actions::shows_choice(app, code, profiles) {
            continue;
        }
        let selected = app.choice() == code;
        let key = key.clone();
        choices = choices.child(
            button(
                format!("choice-{code}"),
                label,
                if selected {
                    Button::Primary
                } else {
                    Button::Quiet
                },
                true,
                move |s| s.set_route_option(&key, "running_choice", json!(code)),
            )
            .role("radio")
            .checked(selected),
        );
    }
    col()
        .gap(9.0)
        .child(checkbox(
            "route-restore",
            "Restore automatically",
            app.restore,
            true,
            move |s| {
                let restore = s.binding(&restore_key).is_some_and(|b| b.restore);
                s.set_route_option(&restore_key, "restore", json!(!restore));
            },
        ))
        .child(
            copy(
                "Route the app again when its network comes back.",
                12.0,
                440.0,
                MUTED,
            )
            .wrap(),
        )
        .child(copy("When already running", 13.0, 650.0, TEXT))
        .child(choices)
}

fn app_details(state: &State, app: &Binding) -> El {
    let busy = state.busy().is_some();
    let key = app.key();
    let working = state.row_work.contains_key(&key);
    let idle = !busy && !working;
    let iface = app.iface.clone();
    let lane = state.interface(&app.iface);
    let (title, title_color) = app_badge(app);
    let mut info = panel()
        .padding(15.0)
        .gap(13.0)
        .child(
            row()
                .gap(10.0)
                .center_y()
                .child(app_icon(state, &app.app, FOCUS, 41.0))
                .child(
                    copy(app.name.clone(), 18.0, 700.0, TEXT)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(badge(title, title_color)),
        )
        .child(rule())
        .child(
            col()
                .gap(10.0)
                .child(data_row(
                    "Interface",
                    lane.map_or_else(|| app.iface.clone(), subtitle),
                ))
                .child(data_row(
                    "Processes",
                    app.pids
                        .iter()
                        .map(u32::to_string)
                        .collect::<Vec<_>>()
                        .join(", "),
                ))
                .child(copy(app.app.clone(), 12.0, 480.0, MUTED).wrap_anywhere()),
        );
    let (status, status_color) = app_status(state, app, lane.map_or(CYAN, route_color));
    if status_color == AMBER {
        let mut line = col()
            .gap(8.0)
            .child(copy(status, 13.0, 600.0, AMBER).wrap());
        if let Some(fix) = row_fix(state, app) {
            line = line.child(row().child(fix));
        }
        info = info.child(line);
    }
    info = info.child(button(
        "show-interface",
        "Show interface details",
        Button::Quiet,
        true,
        move |s| s.choose_interface(iface.clone()),
    ));
    let saved = state.saved_routes();
    let status = app.route_status();
    let routed = status == RouteStatus::Routed;
    let mut buttons = row().flex_wrap().gap(7.0);
    if app.kind != "shifted" || saved {
        // Start when the app is not running (it starts through this route), else Restart.
        buttons = buttons
            .child(app_action(
                "restart-app",
                if routed || !saved { "Restart" } else { "Start" },
                "start",
                app,
                idle && !matches!(status, RouteStatus::Starting | RouteStatus::Waiting),
            ))
            .child(app_action(
                "stop-app",
                "Stop",
                "close",
                app,
                idle && app.running,
            ))
            .child(app_action(
                "open-log",
                "Open log",
                "open_log",
                app,
                idle && app.log_path.is_some(),
            ))
            .child(app_action(
                "move-app",
                "Move…",
                "move",
                app,
                idle && !actions::move_targets(state, &key).is_empty(),
            ));
    }
    buttons = buttons.child(app_action(
        "remove-route",
        "Remove route",
        "remove",
        app,
        idle && state.can_remove(app),
    ));
    if app.kind != "shifted" || saved {
        let k = key.clone();
        buttons = buttons.child(button_tx(
            "force-quit",
            "Force quit…",
            Button::Danger,
            idle && app.running,
            move |s, tx| {
                actions::app_action(s, &k, "force_quit", tx);
            },
        ));
    }
    info = info.child(buttons);
    if saved {
        info = info.child(rule()).child(remembered(state, app));
    }
    info
}

fn job_details(state: &State, job: &Job) -> El {
    let (status, status_color) = job_status(job);
    let color = state.interface(&job.iface).map_or(FOCUS, route_color);
    let key = job.key();
    let mut info = panel()
        .padding(15.0)
        .gap(13.0)
        .child(
            row()
                .gap(10.0)
                .center_y()
                .child(app_icon(state, &job.app.path, color, 41.0))
                .child(
                    copy(job.app.name.clone(), 18.0, 700.0, TEXT)
                        .grow(1.0)
                        .min_w(0.0)
                        .truncate(),
                )
                .child(badge(
                    if job.phase == JobPhase::Failed {
                        "Not routed"
                    } else {
                        "Starting"
                    },
                    if job.phase == JobPhase::Failed {
                        AMBER
                    } else {
                        FAINT
                    },
                )),
        )
        .child(rule())
        .child(
            col()
                .gap(10.0)
                .child(data_row(
                    "Interface",
                    state
                        .interface(&job.iface)
                        .map_or_else(|| job.iface.clone(), subtitle),
                ))
                .child(copy(job.app.path.clone(), 12.0, 480.0, MUTED).wrap_anywhere()),
        )
        .child(copy(status, 13.0, 600.0, status_color).wrap());
    if job.phase == JobPhase::Failed {
        let (retry, dismiss) = (key.clone(), key.clone());
        info = info.child(
            row()
                .gap(7.0)
                .flex_wrap()
                .child(button_tx(
                    "job-retry",
                    retry_label(job),
                    Button::Quiet,
                    true,
                    move |s, tx| actions::app_action(s, &retry, "retry", tx),
                ))
                .child(button_tx(
                    "job-dismiss",
                    "Dismiss",
                    Button::Quiet,
                    true,
                    move |s, tx| {
                        actions::keep_focus(s, &dismiss, "dismiss", tx);
                        actions::app_action(s, &dismiss, "dismiss", tx)
                    },
                )),
        );
    }
    info
}

pub(super) fn routes(state: &State) -> El {
    if state.interfaces().is_empty() {
        let (title, detail) = if state.snapshot.is_some() {
            (
                "No network interfaces available",
                "Connect to a network, then refresh to see available routes.",
            )
        } else {
            (
                "Reading your network",
                "The available interfaces and routed applications will appear here.",
            )
        };
        return panel()
            .w_full()
            .padding(25.0)
            .gap(7.0)
            .child(copy(title, 18.0, 650.0, TEXT))
            .child(copy(detail, 14.0, 450.0, MUTED).wrap());
    }
    let routed = state.bindings().iter().filter(|app| app.running).count();
    let num_interfaces = state.interfaces().len();
    let mut list = col().gap(11.0).grow(1.0).min_w(0.0).child(
        row()
            .gap(8.0)
            .center_y()
            .child(copy("Interfaces", 17.0, 690.0, TEXT))
            .child(spacer())
            .child(mono(
                format!("{num_interfaces} interfaces  /  {routed} routed"),
                11.0,
                MUTED,
            )),
    );
    for iface in state.lanes() {
        list = list.child(group(state, iface));
    }
    let inspector = details(state).or_else(|| {
        state
            .lanes()
            .first()
            .map(|iface| interface_details(state, iface))
    });
    if let Some(inspector) = inspector {
        let inspector = col()
            .gap(11.0)
            .child(copy("Details", 17.0, 690.0, TEXT))
            .child(inspector);
        if state.narrow {
            col().w_full().gap(19.0).child(list).child(inspector)
        } else {
            row()
                .w_full()
                .gap(19.0)
                .items_start()
                .child(list)
                .child(inspector.w(304.0))
        }
    } else {
        list
    }
}

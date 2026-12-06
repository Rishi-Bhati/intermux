mod actions;
mod dialogs;
mod fixtures;
pub(crate) mod memory;
mod overlays;
mod pages;
mod routes;

use crate::model::{Page, State};
use rune::{
    Color, Cursor, Cx, El, Key, KeyEvent, ScrollSpec, TextEdit, TextStyle, Tx, col, el, row, text,
    text_input,
};
use serde_json::json;
use std::time::Instant;

pub use fixtures::SCENES;
pub(crate) use fixtures::load_demo_icons;

const BG: &str = "#0c0d0e";
const RAIL: &str = "#101113";
const PANEL: &str = "#121416";
const HOVER: &str = "#1b1e22";
const ACTIVE: &str = "#1b2138";
const LINE: &str = "#282c32";
const BORDER: &str = "#383e48";
const TEXT: &str = "#e9eaeb";
const MUTED: &str = "#a8afb9";
const FAINT: &str = "#89939e";
const ACCENT: &str = "#3a5aff";
const FOCUS: &str = "#a9b7ff";
const GREEN: &str = "#3fd69a";
const RED: &str = "#ff9898";
const AMBER: &str = "#ffbc68";
const CYAN: &str = "#55d4f3";
const VIOLET: &str = "#b299ff";

fn ink(color: &str) -> Color {
    rune::color::hex(color).expect("valid palette color")
}

fn copy(label: impl Into<String>, size: f32, weight: f32, color: &str) -> El {
    text(label.into())
        .font(TextStyle::new(size, weight))
        .color(ink(color))
}

fn mono(label: impl Into<String>, size: f32, color: &str) -> El {
    text(label.into())
        .font(TextStyle::new(size, 500.0).mono())
        .color(ink(color))
}

fn rule() -> El {
    el().w_full().h(1.0).fill(ink(LINE))
}
fn spacer() -> El {
    el().grow(1.0).min_w(0.0)
}
fn panel() -> El {
    col().fill(ink(PANEL)).border(1.0, ink(LINE)).radius(6.0)
}
fn scroll(contents: El) -> El {
    contents
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .min_h(0.0)
        .shrink()
}

/// A titled group box: a plain bordered frame with its title on top.
fn group_box(key: &str, title: &str, header: Option<El>, body: El) -> El {
    let mut top = row()
        .gap(8.0)
        .center_y()
        .child(copy(title, 14.0, 680.0, TEXT).role("heading"));
    if let Some(header) = header {
        top = top.child(spacer()).child(header);
    }
    col()
        .key(key.to_string())
        .w_full()
        .gap(10.0)
        .padding(12.0)
        .radius(4.0)
        .border(1.0, ink(BORDER))
        .fill(ink(PANEL))
        .child(top)
        .child(body)
}

#[derive(Clone, Copy)]
enum Button {
    Primary,
    Quiet,
    Danger,
}

fn pressable(surface: El, label: &str, enabled: bool) -> El {
    surface
        .role("button")
        .label(label)
        .disabled(!enabled)
        .focusable(enabled)
        .focus_ring(2.0, 2.0, ink(FOCUS))
        .cursor(if enabled {
            Cursor::Pointer
        } else {
            Cursor::Default
        })
}

fn colors(appearance: Button, enabled: bool) -> (&'static str, &'static str, &'static str, &'static str) {
    match (appearance, enabled) {
        (_, false) => (PANEL, LINE, FAINT, PANEL),
        (Button::Primary, true) => (ACCENT, "#6278ff", "#ffffff", "#4966ff"),
        (Button::Quiet, true) => (PANEL, BORDER, TEXT, HOVER),
        (Button::Danger, true) => ("#261719", "#6c393c", RED, "#402322"),
    }
}

fn button_tx(
    key: impl Into<String>,
    label: &str,
    appearance: Button,
    enabled: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let (fill, edge, color, hover) = colors(appearance, enabled);
    let button = pressable(
        row()
            .key(key.into())
            .h(34.0)
            .px(12.0)
            .center()
            .radius(4.0)
            .border(1.0, ink(edge))
            .fill(ink(fill))
            .hover(ink(hover))
            .child(copy(label, 13.0, 600.0, color)),
        label,
        enabled,
    );
    if enabled {
        button.on_press_tx(move |state, tx| {
            tx.instant();
            action(state, tx);
        })
    } else {
        button
    }
}

fn button(
    key: impl Into<String>,
    label: &str,
    appearance: Button,
    enabled: bool,
    action: impl Fn(&mut State) + 'static,
) -> El {
    button_tx(key, label, appearance, enabled, move |state, _| {
        action(state)
    })
}

/// A 26 pt plain row button with a tooltip naming what it does.
fn small_tx(
    key: impl Into<String>,
    label: &str,
    help: &str,
    enabled: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let (fill, edge, color, hover) = colors(Button::Quiet, enabled);
    let button = pressable(
        row()
            .key(key.into())
            .h(26.0)
            .px(8.0)
            .center()
            .radius(4.0)
            .border(1.0, ink(edge))
            .fill(ink(fill))
            .hover(ink(hover))
            .child(copy(label, 12.0, 600.0, color)),
        label,
        enabled,
    )
    .help(help);
    if enabled {
        button.on_press_tx(move |state, tx| {
            tx.instant();
            action(state, tx);
        })
    } else {
        button
    }
}

fn checkbox(
    key: impl Into<String>,
    label: &str,
    checked: bool,
    enabled: bool,
    action: impl Fn(&mut State, &mut Tx) + 'static,
) -> El {
    let mut item = row().key(key.into()).gap(8.0).center_y().child(
        el().size(16.0, 16.0)
            .radius(3.0)
            .center()
            .border(1.0, ink(if enabled { BORDER } else { LINE }))
            .fill(ink(if checked && enabled { ACCENT } else { BG }))
            .child(copy(if checked { "✓" } else { "" }, 11.0, 700.0, TEXT)),
    );
    if !label.is_empty() {
        item = item.child(copy(label, 13.0, 550.0, if enabled { TEXT } else { FAINT }).wrap().min_w(0.0).shrink());
    }
    let item = pressable(item, label, enabled).role("checkbox").checked(checked);
    if enabled {
        item.on_press_tx(move |state, tx| {
            tx.instant();
            action(state, tx);
        })
    } else {
        item
    }
}

fn field(
    key: &str,
    label: &str,
    placeholder: &str,
    edit: &TextEdit,
    access: fn(&mut State) -> &mut TextEdit,
) -> El {
    let mut column = col().gap(6.0).min_w(0.0);
    if !label.is_empty() {
        column = column.child(copy(label, 13.0, 600.0, TEXT));
    }
    column.child(
        text_input(edit, TextStyle::new(14.0, 400.0))
            .key(key.to_string())
            .label(if label.is_empty() { placeholder } else { label })
            .single_line()
            .h(34.0)
            .w_full()
            .padding(8.0)
            .radius(4.0)
            .border(1.0, ink(BORDER))
            .fill(ink(BG))
            .color(ink(TEXT))
            .placeholder(placeholder, ink(FAINT))
            .caret(ink(TEXT), ink(ACCENT))
            .focus_ring(2.0, 2.0, ink(FOCUS))
            .on_edit(access),
    )
}

fn heading(label: &str, detail: &str) -> El {
    col()
        .gap(5.0)
        .min_w(0.0)
        .child(copy(label, 28.0, 700.0, TEXT).role("heading"))
        .child(copy(detail, 14.0, 400.0, MUTED).wrap())
}

fn page_title(page: Page) -> (&'static str, &'static str) {
    match page {
        Page::Routes => (
            "Routes",
            "Each app uses the network it is routed through. Drag an app onto another network to move it.",
        ),
        Page::Vpn => (
            "VPN connections",
            "Connect a tunnel and choose which apps use it.",
        ),
        Page::Settings => ("Settings", "Saved routes, authorization and diagnostics."),
    }
}

fn nav_item(key: &str, label: &str, glyph: &str, page: Page, current: Page) -> El {
    let selected = page == current;
    let item = row()
        .key(key.to_string())
        .h(38.0)
        .w_full()
        .px(10.0)
        .gap(9.0)
        .center_y()
        .radius(4.0)
        .fill(if selected {
            ink(ACTIVE)
        } else {
            Color::TRANSPARENT
        })
        .hover(ink(HOVER))
        .child(mono(glyph, 15.0, if selected { FOCUS } else { FAINT }).w(18.0))
        .child(copy(
            label,
            13.0,
            650.0,
            if selected { TEXT } else { MUTED },
        ));
    pressable(item, label, true).on_press_tx(move |state: &mut State, tx| {
        tx.instant();
        state.change_page(page);
    })
}

fn brand(state: &State) -> El {
    let mut mark = el().size(25.0, 25.0);
    if let Some(logo) = &state.logo {
        mark = mark.pixels(logo.pixels());
    }
    row()
        .gap(9.0)
        .center_y()
        .child(mark)
        .child(copy("InterMux", 22.0, 740.0, TEXT))
}

fn sidebar(state: &State) -> El {
    let windows = state.windows();
    let mut nav = col()
        .gap(5.0)
        .child(nav_item("nav-routes", "Routes", "⇄", Page::Routes, state.page));
    if !windows {
        nav = nav.child(nav_item("nav-vpn", "VPN", "◇", Page::Vpn, state.page));
    }
    nav = nav.child(nav_item(
        "nav-settings",
        "Settings",
        "⚙",
        Page::Settings,
        state.page,
    ));
    let (label, color) = match state.snapshot.as_ref() {
        _ if state.demo => ("Sample data", FAINT),
        _ if state.snapshot_error.is_some() => ("Reconnecting", AMBER),
        Some(s) if s.daemon_connected => ("Live updates", GREEN),
        Some(_) => ("Local updates", FAINT),
        None => ("Connecting", FAINT),
    };
    col()
        .w(184.0)
        .h_full()
        .padding(16.0)
        .gap(22.0)
        .fill(ink(RAIL))
        .border_sides([0.0, 1.0, 0.0, 0.0], ink(LINE))
        .child(brand(state))
        .child(nav)
        .child(spacer())
        .child(rule())
        .child(
            row()
                .gap(7.0)
                .center_y()
                .child(el().size(6.0, 6.0).radius(3.0).fill(ink(color)))
                .child(copy(label, 12.0, 600.0, color)),
        )
}

fn status_line(message: &str, color: &str) -> El {
    copy(message, 13.0, 500.0, color)
        .grow(1.0)
        .min_w(0.0)
        .wrap()
}

fn status(state: &State) -> Option<El> {
    let mut lines = Vec::new();
    if let Some(error) = &state.snapshot_error {
        lines.push(row().center_y().gap(10.0).child(status_line(error, AMBER)));
    }
    if let Some(offer) = &state.offer {
        let mut line = row()
            .key("offer")
            .center_y()
            .gap(10.0)
            .child(status_line(&offer.text, FOCUS));
        if !offer.undo.is_empty() {
            line = line.child(small_tx("undo", "Undo", "Undo this change (Ctrl+Z)", true, |s, _| s.undo()));
        }
        lines.push(line.child(small_tx("dismiss-offer", "Dismiss", "Hide this message", true, |s, _| {
            s.offer = None
        })));
    }
    if let Some(busy) = state.busy() {
        lines.push(row().center_y().gap(10.0).child(status_line(busy, FOCUS)));
    } else if let Some((message, problem)) = &state.status {
        lines.push(
            row()
                .center_y()
                .gap(10.0)
                .child(status_line(message, if *problem { AMBER } else { FOCUS }))
                .child(small_tx("dismiss-status", "Dismiss", "Hide this message", true, |s, _| {
                    s.status = None
                })),
        );
    }
    if lines.is_empty() {
        return None;
    }
    let problem = state.snapshot_error.is_some()
        || (state.offer.is_none()
            && state.busy().is_none()
            && state.status.as_ref().is_some_and(|(_, p)| *p));
    let color = if problem { AMBER } else { FOCUS };
    Some(
        col()
            .gap(6.0)
            .padding(8.0)
            .radius(4.0)
            .border(1.0, ink(color).alpha(0.18))
            .fill(ink(color).alpha(0.065))
            .role("status")
            .children(lines),
    )
}

pub fn view(state: &State, ctx: &mut Cx<State>) -> El {
    ctx.foreground(ink(TEXT));
    ctx.focus_ring(2.0, 2.0, ink(FOCUS));
    if state.snapshot.as_ref().is_some_and(|s| s.is_windows() && s.engine.needs_setup) {
        return pages::setup(state);
    }
    let (title, detail) = page_title(state.page);
    let title_block = heading(title, detail);
    let header = if state.page != Page::Routes {
        title_block
    } else {
        let actions = row().gap(8.0).child(button("refresh", "Refresh", Button::Quiet, true, |s| {
            s.request("snapshot", json!({"force": true}));
            s.request("apps", json!({}));
        }));
        if state.narrow {
            col().gap(13.0).child(title_block).child(actions)
        } else {
            row()
                .center_y()
                .gap(12.0)
                .child(title_block.grow(1.0))
                .child(actions)
        }
    };
    let content = match state.page {
        Page::Routes => routes::routes(state),
        Page::Vpn => pages::vpn(state),
        Page::Settings => pages::settings(state),
    };
    let mut body = col()
        .w_full()
        .padding(if state.narrow { 19.0 } else { 28.0 })
        .gap(18.0)
        .child(header);
    if let Some(snapshot) = &state.snapshot
        && !snapshot.dependencies.is_empty()
        && state.page == Page::Routes
    {
        body = body.child(
            copy(
                format!(
                    "Required tools missing: {}",
                    snapshot.dependencies.join(", ")
                ),
                13.0,
                550.0,
                AMBER,
            )
            .wrap(),
        );
    }
    let mut main = col().w(0.0).grow(1.0).min_w(0.0).h_full().child(
        scroll(body.child(content))
            .w_full()
            .h(0.0)
            .grow(1.0)
            .transition(rune::Transition::none())
            .key(format!("page-{title}")),
    );
    if let Some(status) = status(state) {
        let inset = if state.narrow { 19.0 } else { 28.0 };
        main = main.child(col().w_full().px(inset).py(10.0).child(status));
    }
    let screen = row()
        .size(0.0, 0.0)
        .w_full()
        .h_full()
        .fill(ink(BG))
        .child(sidebar(state))
        .child(main);
    let mut root = col()
        .key("intermux")
        .w_full()
        .h_full()
        .on_window_focus(|s: &mut State, focused, tx| {
            s.window_focused = Some(focused);
            tx.live_only();
        })
        .on_layout_tx(|s: &mut State, [_, _, width, height], tx| {
            s.window_resized(width, height);
            if let Some(due) = s.memory_due() {
                tx.wake_after(due.saturating_duration_since(Instant::now()));
            }
            let narrow = width < 1030.0;
            if s.narrow == narrow {
                tx.live_only();
            } else {
                s.narrow = narrow;
            }
        })
        .child(screen);
    for layer in overlays::layers(state, ctx) {
        root = root.child(layer);
    }
    if state.dialog.is_some() {
        root = root.child(dialogs::overlay(state));
    }
    root
}

/// Asks for wake-ups for the timed things: the next batch, the Undo offer and the ui.json write.
pub(crate) fn schedule(state: &State, tx: &mut Tx) {
    let now = Instant::now();
    let dues = [
        state.batch_due().filter(|due| *due > now),
        state.offer.as_ref().map(|offer| offer.until),
        state.memory_due(),
    ];
    for due in dues.into_iter().flatten() {
        tx.wake_after(due.saturating_duration_since(now));
    }
}

pub fn poll(state: &mut State, _clock: f64, tx: &mut Tx) -> bool {
    let now = Instant::now();
    let mut changed = state.flush_routes(now);
    changed |= state.expire_offer(now);
    state.save_memory_if_due(now);
    schedule(state, tx);
    changed
}

pub fn on_key(state: &mut State, event: &KeyEvent, tx: &mut Tx) -> bool {
    if event.key == Key::Escape {
        if state.picker.is_some() || state.popover.is_some() {
            tx.instant();
            state.picker = None;
            state.popover = None;
            return true;
        }
        if state.drag.take().is_some() {
            return true;
        }
        return false;
    }
    if state.dialog.is_some() || state.page != Page::Routes {
        if matches!(event.key, Key::Function(5)) {
            state.request("snapshot", json!({"force": true}));
            return true;
        }
        return false;
    }
    actions::key(state, event, tx)
}

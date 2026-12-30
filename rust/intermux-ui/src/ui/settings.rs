//! The Settings page, built from the same panels, rows, type and buttons as the Routes page.
//!
//! Wide windows get two equal columns, filled so that both end at about the same height (see
//! `split`); narrow windows stack every section in one column. Only the palette and the generic
//! helpers of `ui/mod.rs` are used; the few pieces Settings needs on top of them live here.

use super::*;
use crate::model::{
    Binding, ConfirmAction, Dialog, Engine, Interface, Page, Removed, Settings, Snapshot, State,
};

/// The space between the columns, and between the sections of a column.
const GAP: f32 = 19.0;
/// How many removed routes are listed before "Show all".
const SHORT_LIST: usize = 5;
/// Columns this close in height look even.
const EVEN: f32 = 45.0;
/// Sections change column under the user's eyes only when the columns have grown this far apart.
const UNEVEN: f32 = 190.0;

// ---- pure logic ---------------------------------------------------------------------------

/// The sections of the page, in reading order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Section {
    SavedRoutes,
    RecentlyRemoved,
    Authorization,
    Recovery,
    Diagnostics,
    Updates,
    Newsletter,
    About,
}

/// Which sections a platform shows. Passwordless routing is a Linux (polkit) setting only.
/// Newsletter sits right after RecentlyRemoved so it stays in the upper half of a narrow window;
/// on wide ones it opens the right column.
pub(super) fn sections(windows: bool) -> Vec<Section> {
    let mut list = vec![
        Section::SavedRoutes,
        Section::RecentlyRemoved,
        Section::Newsletter,
    ];
    if !windows {
        list.push(Section::Authorization);
    }
    list.extend([
        Section::Recovery,
        Section::Diagnostics,
        Section::Updates,
        Section::About,
    ]);
    list
}

/// The column a section belongs to, unless moving it evens the columns out.
fn at_home_on_the_right(section: Section) -> bool {
    matches!(
        section,
        Section::Newsletter | Section::Updates | Section::Diagnostics | Section::About
    )
}

/// Which sections go in the right column, given each one's height, so that both columns end at
/// about the same height. Saved routes, Recently removed and Newsletter always stay where they
/// are; of the arrangements that look even, the one that moves the fewest sections wins.
/// `before` is kept while the columns are no further apart than the height beside it, so nothing
/// jumps while the page is in use.
fn split(sections: &[(Section, f32)], before: Option<(&[Section], f32)>) -> Vec<Section> {
    let uneven = |right: &[Section]| {
        sections
            .iter()
            .map(|(section, height)| {
                if right.contains(section) {
                    height + GAP
                } else {
                    -height - GAP
                }
            })
            .sum::<f32>()
            .abs()
    };
    if let Some((before, spare)) = before
        && uneven(before) <= spare
    {
        return before.to_vec();
    }
    let movable: Vec<Section> = sections
        .iter()
        .map(|(section, _)| *section)
        .filter(|section| {
            !matches!(
                section,
                Section::SavedRoutes | Section::RecentlyRemoved | Section::Newsletter
            )
        })
        .collect();
    (0..1_u32 << movable.len())
        .map(|moves| {
            let right: Vec<Section> = sections
                .iter()
                .map(|(section, _)| *section)
                .filter(|section| {
                    let moved = movable
                        .iter()
                        .position(|other| other == section)
                        .is_some_and(|index| moves & 1 << index != 0);
                    at_home_on_the_right(*section) != moved
                })
                .collect();
            (uneven(&right).max(EVEN), moves.count_ones(), right)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)))
        .map_or_else(Vec::new, |(_, _, right)| right)
}

/// Whether this is Windows. Before the first snapshot, the build target answers: the
/// window always talks to a backend on its own machine.
fn on_windows(snapshot: Option<&Snapshot>) -> bool {
    snapshot.map_or(cfg!(windows), Snapshot::is_windows)
}

/// "removed 5 min ago" for a route removed at `then`, both in Unix seconds.
pub(super) fn removed_text(then: f64, now: f64) -> String {
    if then.is_nan() || then <= 0.0 {
        return "removed earlier".into();
    }
    match crate::model::ago(then, now).as_str() {
        "1 days ago" => "removed 1 day ago".into(),
        text => format!("removed {text}"),
    }
}

/// The engine line of About on Windows, and its colour.
pub(super) fn engine_text(engine: &Engine) -> (String, &'static str) {
    let version = engine
        .version
        .as_deref()
        .filter(|v| !v.is_empty())
        .map(|v| format!(" · {v}"))
        .unwrap_or_default();
    if engine.needs_setup && engine.installed {
        (format!("Update needed{version}"), AMBER)
    } else if engine.needs_setup || !engine.installed {
        ("Not set up".into(), AMBER)
    } else if engine.running {
        (format!("Running{version}"), GREEN)
    } else {
        (format!("Stopped{version}"), AMBER)
    }
}

/// The rows of About: label, value and value colour.
pub(super) fn about_rows(
    snapshot: Option<&Snapshot>,
    demo: bool,
) -> Vec<(&'static str, String, &'static str)> {
    let windows = on_windows(snapshot);
    let mut rows = vec![
        ("Version", crate::cli::VERSION.to_string(), TEXT),
        (
            "Platform",
            if windows { "Windows" } else { "Linux" }.to_string(),
            TEXT,
        ),
    ];
    let Some(snapshot) = snapshot else {
        rows.push(if windows {
            ("Engine", "Checking…".into(), FAINT)
        } else {
            ("Service", "Connecting…".into(), FAINT)
        });
        return rows;
    };
    if windows {
        let (text, color) = engine_text(&snapshot.engine);
        rows.push(("Engine", text, color));
    } else if demo {
        rows.push(("Service", "Sample data".into(), FAINT));
    } else if snapshot.daemon_connected {
        rows.push(("Service", "Connected".into(), GREEN));
    } else {
        rows.push(("Service", "Not connected".into(), AMBER));
    }
    rows
}

fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

// ---- pieces -------------------------------------------------------------------------------

/// A section title above its panel, with an optional mono count on the right, as "Interfaces"
/// is drawn on the Routes page.
fn section_head(title: &str, meta: Option<String>) -> El {
    let mut head = row()
        .gap(8.0)
        .center_y()
        .child(copy(title, 17.0, 690.0, TEXT).role("heading"));
    if let Some(meta) = meta {
        head = head.child(spacer()).child(mono(meta, 11.0, MUTED));
    }
    head
}

pub(super) fn section_block(key: &str, title: &str, meta: Option<String>, card: El) -> El {
    col()
        .key(key.to_string())
        .w_full()
        .gap(11.0)
        .child(section_head(title, meta))
        .child(card)
}

/// A status word with a dot on a faint tint of its colour.
pub(super) fn status_pill(label: &str, color: &str) -> El {
    row()
        .h(22.0)
        .px(7.0)
        .gap(6.0)
        .center_y()
        .radius(4.0)
        .fill(ink(color).alpha(0.09))
        .child(el().size(5.0, 5.0).radius(3.0).fill(ink(color)))
        .child(copy(label, 11.0, 700.0, color))
}

/// A row title with its one-line hint below.
pub(super) fn caption(title: &str, hint: &str, enabled: bool) -> El {
    col()
        .gap(3.0)
        .grow(1.0)
        .min_w(0.0)
        .child(copy(title, 14.0, 630.0, if enabled { TEXT } else { FAINT }).wrap())
        .child(copy(hint, 12.0, 450.0, FAINT).wrap())
}

/// A panel row: title and hint on the left, a control on the right.
fn setting_row(key: &str, title: &str, hint: &str, enabled: bool, control: El) -> El {
    row()
        .key(key.to_string())
        .w_full()
        .gap(14.0)
        .px(14.0)
        .py(12.0)
        .center_y()
        .child(caption(title, hint, enabled))
        .child(control)
}

/// The on/off track drawn on the right of a switch row.
fn track(on: bool, enabled: bool) -> El {
    let fill = match (on, enabled) {
        (true, true) => ink(ACCENT),
        (true, false) => ink(ACCENT).alpha(0.35),
        (false, _) => ink(BG),
    };
    let knob = match (on, enabled) {
        (_, false) => ink(FAINT),
        (true, true) => ink("#ffffff"),
        (false, true) => ink(MUTED),
    };
    let mut track = row()
        .size(36.0, 20.0)
        .px(3.0)
        .center_y()
        .radius(10.0)
        .border(1.0, ink(if on && enabled { "#6278ff" } else { BORDER }))
        .fill(fill)
        .a11y_hidden();
    if on {
        track = track.justify_end();
    }
    track.child(el().size(13.0, 13.0).radius(7.0).fill(knob))
}

/// A whole panel row that flips a setting: the row is the switch, the track shows its state.
pub(super) fn switch_row(
    key: &str,
    title: &str,
    hint: &str,
    on: bool,
    enabled: bool,
    action: impl Fn(&mut State) + 'static,
) -> El {
    let surface = setting_row(key, title, hint, enabled, track(on, enabled))
        .hover(ink(if enabled { HOVER } else { PANEL }));
    let item = pressable(surface, title, enabled)
        .role("switch")
        .checked(on);
    if enabled {
        item.on_press_tx(move |state: &mut State, tx| {
            tx.instant();
            action(state);
        })
    } else {
        item
    }
}

/// A compact plain button for list rows.
fn row_button(
    key: String,
    label: &str,
    help: &str,
    enabled: bool,
    action: impl Fn(&mut State) + 'static,
) -> El {
    let (fill, edge, color, hover) = if enabled {
        (PANEL, BORDER, TEXT, HOVER)
    } else {
        (PANEL, LINE, FAINT, PANEL)
    };
    let button = pressable(
        row()
            .key(key)
            .h(30.0)
            .px(10.0)
            .center()
            .radius(5.0)
            .border(1.0, ink(edge))
            .fill(ink(fill))
            .hover(ink(hover))
            .child(copy(label, 12.0, 600.0, color)),
        label,
        enabled,
    )
    .help(help);
    if enabled {
        button.on_press_tx(move |state: &mut State, tx| {
            tx.instant();
            action(state);
        })
    } else {
        button
    }
}

/// The colour a network's apps are drawn in on the Routes page.
fn network_color(iface: Option<&Interface>) -> &'static str {
    match iface.map(|i| i.kind.as_str()) {
        Some("wifi") => VIOLET,
        Some("usb" | "mobile") => GREEN,
        Some("vpn") => "#e7a8d8",
        _ => CYAN,
    }
}

/// An app's icon on a faint square of its network's colour, or a plain window outline.
fn app_mark(state: &State, path: &str, color: &str) -> El {
    const SIZE: f32 = 26.0;
    let square = el()
        .size(SIZE, SIZE)
        .radius(5.0)
        .center()
        .fill(ink(color).alpha(0.11))
        .a11y_hidden();
    if let Some(icon) = state.icons.get(path).filter(|image| image.is_ready()) {
        return square.child(el().size(SIZE * 0.8, SIZE * 0.8).pixels(icon.pixels()));
    }
    let line = ink(color).alpha(0.74);
    square.child(
        col()
            .size(SIZE * 0.5, SIZE * 0.41)
            .radius(2.0)
            .border(1.25, line)
            .child(
                el().w_full()
                    .h(SIZE * 0.12)
                    .border_sides([0.0, 0.0, 1.0, 0.0], line),
            ),
    )
}

/// A one-line message inside a panel, as "No apps routed through this interface" is drawn.
fn quiet_row(message: &str, color: &str) -> El {
    row()
        .w_full()
        .min_h(41.0)
        .px(14.0)
        .py(10.0)
        .center_y()
        .child(
            copy(message, 13.0, 450.0, color)
                .wrap()
                .min_w(0.0)
                .grow(1.0),
        )
}

/// Panel rows separated by rules.
pub(super) fn rows(card: El, items: Vec<El>) -> El {
    let mut card = card;
    for (index, item) in items.into_iter().enumerate() {
        if index > 0 {
            card = card.child(rule());
        }
        card = card.child(item);
    }
    card
}

fn data_row(label: &str, value: String, color: &str) -> El {
    row()
        .gap(8.0)
        .center_y()
        .child(copy(label, 12.0, 550.0, FAINT))
        .child(spacer())
        .child(mono(value, 11.0, color).truncate().min_w(0.0))
}

// ---- sections -----------------------------------------------------------------------------

fn saved_routes(state: &State, enabled: bool) -> El {
    let supported = state.saved_routes();
    let ready = enabled && supported;
    let settings = state
        .snapshot
        .as_ref()
        .and_then(|s| s.settings.clone())
        .unwrap_or_default();
    let Settings {
        auto_restore,
        route_on_start,
        reconnect_on_move,
    } = settings;
    // Before the first snapshot the values are unknown: show both off.
    let known = state.snapshot.is_some();
    let mut items = vec![
        switch_row(
            "setting-auto-restore",
            "Restore routes automatically when their network comes back",
            "While a network is away its apps are paused, never sent through another one.",
            known && auto_restore,
            ready,
            move |s| {
                s.request("set_settings", json!({"auto_restore": !auto_restore}));
                if let Some(settings) = s.snapshot.as_mut().and_then(|s| s.settings.as_mut()) {
                    settings.auto_restore = !auto_restore;
                }
            },
        ),
        switch_row(
            "setting-route-on-start",
            "Route saved apps when they start, even if started outside InterMux",
            "Applies to saved routes that restore automatically.",
            known && route_on_start,
            ready,
            move |s| {
                s.request("set_settings", json!({"route_on_start": !route_on_start}));
                if let Some(settings) = s.snapshot.as_mut().and_then(|s| s.settings.as_mut()) {
                    settings.route_on_start = !route_on_start;
                }
            },
        ),
        switch_row(
            "setting-reconnect-on-move",
            "Reconnect open connections when moving an app",
            "Open connections end and the app reconnects on its new network. Turn off to keep downloads and SSH sessions going on the old network until they close.",
            known && reconnect_on_move,
            ready,
            move |s| {
                s.request(
                    "set_settings",
                    json!({"reconnect_on_move": !reconnect_on_move}),
                );
                if let Some(settings) = s.snapshot.as_mut().and_then(|s| s.settings.as_mut()) {
                    settings.reconnect_on_move = !reconnect_on_move;
                }
            },
        ),
    ];
    if state.snapshot.is_some() && !supported {
        items.push(quiet_row(
            "The InterMux service in use does not save routes yet. Update it to use these settings.",
            AMBER,
        ));
    }
    let meta = supported.then(|| {
        let saved = state
            .bindings()
            .iter()
            .filter(|b: &&Binding| b.restore)
            .count();
        format!("{saved} saved")
    });
    section_block(
        "saved-routes",
        "Saved routes",
        meta,
        rows(panel().w_full().clip_rounded(7.0), items),
    )
}

fn removed_row(state: &State, item: &Removed, index: usize, now: f64, enabled: bool) -> El {
    let iface = state.interface(&item.iface);
    let network = item
        .network
        .clone()
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| state.lane_title(&item.iface));
    let color = network_color(iface);
    let args = json!({"iface": item.iface, "app": item.app});
    let forget = args.clone();
    let when = removed_text(item.removed_at, now);
    let tight = state.narrow || column_width(state) < 450.0;
    let mut line = row()
        .key(format!("removed-{index}"))
        .w_full()
        .min_h(50.0)
        .gap(10.0)
        .px(14.0)
        .py(8.0)
        .center_y()
        .label(format!("{}, through {network}, {when}", item.name))
        .child(app_mark(state, &item.app, color))
        .child(
            col()
                .gap(2.0)
                .grow(1.0)
                .min_w(0.0)
                .child(copy(item.name.clone(), 14.0, 630.0, TEXT).truncate())
                .child(if tight {
                    // No room for its own column: the time goes under the network.
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(mono(network, 11.0, MUTED).truncate().min_w(0.0))
                        .child(copy(when.clone(), 11.5, 500.0, FAINT))
                } else {
                    mono(network, 11.0, MUTED).truncate()
                }),
        );
    if !tight {
        line = line.child(copy(when.clone(), 12.0, 500.0, FAINT));
    }
    line.child(
        row()
            .gap(6.0)
            .child(row_button(
                format!("restore-removed-{index}"),
                "Restore",
                "Route the app through this network again",
                enabled,
                move |s| {
                    s.request("restore_route", args.clone());
                },
            ))
            .child(row_button(
                format!("forget-removed-{index}"),
                "Forget",
                "Delete this saved route",
                enabled,
                move |s| {
                    s.request("forget_route", forget.clone());
                },
            )),
    )
}

/// How many removed routes the list shows now.
fn shown_removed(state: &State) -> usize {
    let removed = state
        .snapshot
        .as_ref()
        .map_or(0, |s| s.recently_removed.len());
    if state.all_removed {
        removed
    } else {
        removed.min(SHORT_LIST)
    }
}

fn recently_removed(state: &State, enabled: bool) -> El {
    let removed = state
        .snapshot
        .as_ref()
        .map_or(&[][..], |s| &s.recently_removed[..]);
    let now = unix_now();
    let items: Vec<El> = if state.snapshot.is_none() {
        vec![quiet_row("Loading…", FAINT)]
    } else if removed.is_empty() {
        vec![quiet_row(
            "Nothing removed lately. Routes you remove stay here for a while, so you can bring them back.",
            FAINT,
        )]
    } else {
        // Newest first.
        let mut items: Vec<El> = removed
            .iter()
            .rev()
            .take(shown_removed(state))
            .enumerate()
            .map(|(index, item)| removed_row(state, item, index, now, enabled))
            .collect();
        if removed.len() > SHORT_LIST {
            let all = state.all_removed;
            items.push(row().w_full().px(14.0).py(8.0).child(row_button(
                "removed-more".into(),
                &if all {
                    "Show fewer".to_string()
                } else {
                    format!("Show all {}", removed.len())
                },
                "Recently removed routes",
                true,
                move |s| s.all_removed = !all,
            )));
        }
        items
    };
    let meta = (!removed.is_empty()).then(|| format!("{} removed", removed.len()));
    section_block(
        "recently-removed",
        "Recently removed",
        meta,
        rows(
            panel().w_full().clip_rounded(7.0).key("removed-table"),
            items,
        ),
    )
}

fn authorization(state: &State, enabled: bool) -> El {
    let passwordless = state.snapshot.as_ref().is_some_and(|s| s.passwordless);
    let (status, color) = match (state.snapshot.is_some(), passwordless) {
        (false, _) => ("Checking", FAINT),
        (true, true) => ("On", AMBER),
        (true, false) => ("Off", GREEN),
    };
    let card = panel()
        .w_full()
        .padding(15.0)
        .gap(13.0)
        .child(
            row()
                .gap(9.0)
                .center_y()
                .child(
                    copy("Passwordless routing", 16.0, 700.0, TEXT)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                )
                .child(status_pill(status, color)),
        )
        .child(rule())
        .child(
            copy(
                "By default, InterMux asks for an administrator password before changing routes. With passwordless routing, programs running as you can change InterMux routes without one. Changing this always asks for the password.",
                12.5,
                450.0,
                MUTED,
            )
            .wrap(),
        )
        .child(row().child(button(
            "change-passwordless",
            if passwordless {
                "Require password"
            } else {
                "Enable passwordless…"
            },
            Button::Quiet,
            enabled,
            move |s| {
                s.request("passwordless", json!({"on": !passwordless}));
            },
        )));
    section_block("authorization", "Authorization", None, card)
}

fn recovery(state: &State, enabled: bool) -> El {
    let mut items = vec![setting_row(
        "recovery-reapply",
        "Re-apply saved routes",
        "Puts every saved route back in place after a problem.",
        enabled,
        button("recover-routes", "Re-apply", Button::Quiet, enabled, |s| {
            s.request("reconnect", json!({}));
        }),
    )];
    if state.snapshot.is_some() && !state.saved_routes() {
        items.push(setting_row(
            "recovery-cleanup",
            "Remove routes without running apps",
            "Clears routes whose apps have all closed.",
            enabled,
            button("cleanup-routes", "Remove", Button::Quiet, enabled, |s| {
                s.request("teardown_idle", json!({}));
            }),
        ));
    }
    items.push(setting_row(
        "recovery-reset",
        "Reset everything",
        "Removes every InterMux route, DNS and speed setting, and firewall rule.",
        enabled,
        button("reset-routes", "Reset…", Button::Danger, enabled, |s| {
            s.reset_kill_apps = false;
            s.confirm(
                "Reset everything?",
                "This removes every InterMux route, DNS and speed setting, and firewall rule. Apps you leave running keep working on the default network.".into(),
                "Reset everything",
                true,
                ConfirmAction::Reset,
            );
        }),
    ));
    section_block(
        "recovery",
        "Recovery",
        None,
        rows(panel().w_full().clip_rounded(7.0), items),
    )
}

fn diagnostics(state: &State, enabled: bool) -> El {
    let mut card = panel()
        .w_full()
        .padding(15.0)
        .gap(12.0)
        .child(
            copy(
                "Save a local report with logs and system details. You decide whether to share it.",
                12.5,
                450.0,
                MUTED,
            )
            .wrap(),
        )
        .child(
            row()
                .gap(8.0)
                .flex_wrap()
                .child(button(
                    "save-report",
                    "Save report",
                    Button::Quiet,
                    enabled,
                    |s| {
                        s.request("save_report", json!({}));
                    },
                ))
                .child(button(
                    "report-portal",
                    "Open reporting portal",
                    Button::Quiet,
                    enabled,
                    |s| {
                        s.request("open_report", json!({}));
                    },
                )),
        );
    if let Some(path) = &state.report {
        let saved = path.clone();
        card = card
            .child(rule())
            .child(
                col()
                    .gap(4.0)
                    .child(copy("Last report", 12.0, 550.0, FAINT))
                    .child(mono(saved.clone(), 11.0, TEXT).wrap_anywhere()),
            )
            .child(row().child(button(
                "report-folder",
                "Open report folder",
                Button::Quiet,
                enabled,
                move |s| {
                    s.request("open_report_folder", json!({"path": saved}));
                },
            )));
    }
    section_block("diagnostics", "Diagnostics", None, card)
}

fn about(state: &State) -> El {
    let mut card = panel().w_full().padding(15.0).gap(9.0);
    for (label, value, color) in about_rows(state.snapshot.as_ref(), state.demo) {
        card = card.child(data_row(label, value, color));
    }
    card = card.child(rule()).child(
        row()
            .gap(8.0)
            .center_y()
            .child(copy("Open-source licences", 12.0, 550.0, FAINT))
            .child(spacer())
            .child(button("licences-open", "View", Button::Quiet, true, |s| {
                s.dialog = Some(Dialog::Licences)
            })),
    );
    section_block("about", "About", None, card)
}

/// Shown above the sections until the first snapshot arrives.
fn waiting() -> El {
    panel()
        .key("settings-waiting")
        .w_full()
        .padding(18.0)
        .gap(6.0)
        .role("status")
        .child(copy("Waiting for the InterMux service", 16.0, 650.0, TEXT))
        .child(
            copy(
                "These settings become available as soon as it answers.",
                13.0,
                450.0,
                MUTED,
            )
            .wrap(),
        )
}

/// The width of each of the two columns: they share what the 184 pt sidebar and the page's 28 pt
/// padding leave of the window.
fn column_width(state: &State) -> f32 {
    let window = state.memory.window.map_or(1240.0, |[width, _]| width);
    ((window - 184.0 - 56.0 - GAP) / 2.0).max(300.0)
}

/// About how high a section is in a column of `width`, title included. Only `split` uses it, so a
/// line more or less doesn't matter; `both_columns_end_at_about_the_same_height` keeps it honest.
fn height(state: &State, section: Section, width: f32) -> f32 {
    /// Lines of about `chars` characters of 12 to 12.5 pt text in `width`.
    fn lines(chars: f32, width: f32) -> f32 {
        (chars * 5.9 / width).ceil().max(1.0)
    }
    const HEAD: f32 = 33.0;
    let snapshot = state.snapshot.as_ref();
    let inside = width - 30.0;
    let switch = |title: f32, hint: f32| {
        let room = width - 78.0;
        27.0 + 18.0 * (title * 7.2 / room).ceil() + 15.0 * lines(hint, room)
    };
    HEAD + match section {
        Section::SavedRoutes => {
            let old = snapshot.is_some() && !state.saved_routes();
            switch(58.0, 77.0)
                + switch(66.0, 53.0)
                + switch(48.0, 152.0)
                + if old { 58.0 } else { 0.0 }
        }
        Section::RecentlyRemoved => {
            let removed = snapshot.map_or(0, |s| s.recently_removed.len());
            match shown_removed(state) {
                0 if snapshot.is_none() => 42.0,
                0 => 25.0 + 17.0 * lines(98.0, width - 28.0),
                rows => rows as f32 * 51.0 + if removed > SHORT_LIST { 47.0 } else { 0.0 },
            }
        }
        Section::Recovery => {
            let room = width - 120.0;
            let row = |hint: f32| 45.0 + 15.0 * lines(hint, room);
            let old = snapshot.is_some() && !state.saved_routes();
            row(52.0) + row(71.0) + if old { row(41.0) } else { 0.0 }
        }
        Section::Authorization => 125.0 + 16.0 * lines(217.0, inside),
        Section::Diagnostics => {
            let report = if state.report.is_some() { 106.0 } else { 0.0 };
            78.0 + 16.0 * lines(82.0, inside) + report
        }
        Section::Updates => 105.0 + switch(38.0, 107.0) + switch(21.0, 41.0),
        Section::Newsletter => newsletter::settings_height(state, inside),
        Section::About => 147.0,
    }
}

/// The Settings page body, drawn below the page heading.
pub(super) fn settings_page(state: &State) -> El {
    let snapshot = state.snapshot.as_ref();
    let enabled = snapshot.is_some() && !state.blocked();
    let build = |section: Section| match section {
        Section::SavedRoutes => saved_routes(state, enabled),
        Section::RecentlyRemoved => recently_removed(state, enabled),
        Section::Authorization => authorization(state, enabled),
        Section::Recovery => recovery(state, enabled),
        Section::Diagnostics => diagnostics(state, enabled),
        Section::Updates => updates::section(state),
        Section::Newsletter => section_block(
            "newsletter",
            "Newsletter",
            None,
            newsletter::settings_card(state),
        ),
        Section::About => about(state),
    };
    let list = sections(on_windows(snapshot));
    let mut page = col().key("settings-page").w_full().gap(19.0);
    if snapshot.is_none() {
        page = page.child(waiting());
    }
    if state.narrow {
        return page.children(list.into_iter().map(build));
    }
    let width = column_width(state);
    let heights: Vec<(Section, f32)> = list
        .iter()
        .map(|section| (*section, height(state, *section, width)))
        .collect();
    let right = {
        let mut columns = state.settings_right.borrow_mut();
        let before = columns.take().map(|(at, right)| {
            let spare = if at == width { UNEVEN } else { EVEN };
            (right, spare)
        });
        let right = split(
            &heights,
            before.as_ref().map(|(right, spare)| (&right[..], *spare)),
        );
        // Before the first snapshot the lists are empty: that arrangement isn't one to keep.
        *columns = snapshot.map(|_| (width, right.clone()));
        right
    };
    let column = |on_the_right: bool| {
        col()
            .key(if on_the_right {
                "settings-right"
            } else {
                "settings-left"
            })
            .w(0.0)
            .gap(GAP)
            .grow(1.0)
            .min_w(0.0)
            .children(
                list.iter()
                    .filter(|section| right.contains(section) == on_the_right)
                    .map(|section| build(*section)),
            )
    };
    page.child(
        row()
            .w_full()
            .gap(GAP)
            .items_start()
            .child(column(false))
            .child(column(true)),
    )
}

// ---- demo scenes --------------------------------------------------------------------------

fn demo_iface(name: &str, kind: &str, title: &str) -> Interface {
    Interface {
        name: name.into(),
        kind: kind.into(),
        state: "up".into(),
        bindable: true,
        title: Some(title.into()),
        ..Interface::default()
    }
}

fn demo_route(iface: &str, app: &str, name: &str) -> Binding {
    Binding {
        iface: iface.into(),
        app: app.into(),
        name: name.into(),
        restore: true,
        ..Binding::default()
    }
}

fn demo_snapshot() -> Snapshot {
    Snapshot {
        interfaces: vec![
            demo_iface("enp3s0", "ethernet", "Ethernet"),
            demo_iface("wlan0", "wifi", "gnx64"),
            demo_iface("usb0", "usb", "USB tether"),
        ],
        bindings: vec![
            demo_route("enp3s0", "/usr/bin/qbittorrent", "qBittorrent"),
            demo_route("wlan0", "/usr/lib/firefox/firefox", "Firefox"),
            demo_route("usb0", "/opt/zoom/zoom", "Zoom"),
        ],
        daemon_connected: true,
        vpn_available: true,
        settings: Some(Settings::default()),
        ..Snapshot::default()
    }
}

fn demo_removed() -> Vec<Removed> {
    let now = unix_now();
    vec![
        Removed {
            app: "/usr/bin/vlc".into(),
            name: "VLC".into(),
            iface: "wlan0".into(),
            network: Some("gnx64".into()),
            removed_at: now - 7300.0,
        },
        Removed {
            app: "/usr/bin/spotify".into(),
            name: "Spotify".into(),
            iface: "usb0".into(),
            network: None,
            removed_at: now - 1500.0,
        },
        Removed {
            app: "/usr/bin/steam".into(),
            name: "Steam".into(),
            iface: "enp3s0".into(),
            network: None,
            removed_at: now - 300.0,
        },
    ]
}

/// Linux with three recently removed routes and a saved report.
pub(super) fn scene_linux(s: &mut State) {
    s.demo = true;
    s.page = Page::Settings;
    let mut snapshot = demo_snapshot();
    snapshot.recently_removed = demo_removed();
    s.snapshot = Some(snapshot);
    s.report = Some("/home/you/intermux-report-2026-12-06-1412.tar.gz".into());
}

/// Linux with nothing removed and passwordless routing on.
pub(super) fn scene_empty(s: &mut State) {
    s.demo = true;
    s.page = Page::Settings;
    let mut snapshot = demo_snapshot();
    snapshot.passwordless = true;
    snapshot.settings = Some(Settings {
        auto_restore: true,
        route_on_start: true,
        reconnect_on_move: true,
    });
    s.snapshot = Some(snapshot);
}

/// Linux: Settings with the Open-source licences dialog open.
pub(super) fn scene_licences(s: &mut State) {
    scene_linux(s);
    s.dialog = Some(Dialog::Licences);
}

/// Windows: no Authorization section, the engine in About.
pub(super) fn scene_windows(s: &mut State) {
    s.demo = true;
    s.page = Page::Settings;
    let mut snapshot = demo_snapshot();
    snapshot.platform = "windows".into();
    snapshot.vpn_available = false;
    snapshot.daemon_connected = false;
    snapshot.engine = Engine {
        installed: true,
        running: true,
        version: Some("3.0.0-beta.2".into()),
        needs_setup: false,
    };
    snapshot.recently_removed = demo_removed().into_iter().take(1).collect();
    s.snapshot = Some(snapshot);
}

pub(super) fn scene_linux_six_routes(s: &mut State) {
    scene_linux(s);
    if let Some(snap) = s.snapshot.as_mut() {
        snap.bindings = (0..6)
            .map(|i| demo_route("enp3s0", &format!("/usr/bin/app-{i}"), &format!("App {i}")))
            .collect();
        snap.recently_removed = (0..6)
            .map(|i| Removed {
                iface: "wlan0".into(),
                app: format!("/usr/bin/old-{i}"),
                name: format!("Old {i}"),
                network: Some("Wi-Fi".into()),
                removed_at: unix_now() - (i as f64 + 1.0) * 60.0,
            })
            .collect();
    }
}

/// Before the first snapshot: every control disabled.
pub(super) fn scene_loading(s: &mut State) {
    s.page = Page::Settings;
    s.snapshot = None;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::Input;
    use crate::model::{Dialog, Request};
    use rune::{Env, Runtime};
    use std::sync::mpsc;

    #[test]
    fn removed_text_reads_naturally() {
        let now = 1_000_000.0;
        assert_eq!(removed_text(now - 5.0, now), "removed just now");
        assert_eq!(removed_text(now + 30.0, now), "removed just now");
        assert_eq!(removed_text(now - 60.0, now), "removed 1 min ago");
        assert_eq!(removed_text(now - 300.0, now), "removed 5 min ago");
        assert_eq!(removed_text(now - 3599.0, now), "removed 59 min ago");
        assert_eq!(removed_text(now - 7300.0, now), "removed 2 h ago");
        assert_eq!(removed_text(now - 90_000.0, now), "removed 1 day ago");
        assert_eq!(
            removed_text(now - 3.0 * 86_400.0, now),
            "removed 3 days ago"
        );
        assert_eq!(removed_text(0.0, now), "removed earlier");
        assert_eq!(removed_text(f64::NAN, now), "removed earlier");
    }

    #[test]
    fn authorization_is_linux_only() {
        let linux = sections(false);
        let windows = sections(true);
        assert!(linux.contains(&Section::Authorization));
        assert!(!windows.contains(&Section::Authorization));
        for section in [
            Section::SavedRoutes,
            Section::RecentlyRemoved,
            Section::Recovery,
            Section::Diagnostics,
            Section::Updates,
            Section::Newsletter,
            Section::About,
        ] {
            assert!(linux.contains(&section) && windows.contains(&section));
        }
        assert_eq!(linux.first(), Some(&Section::SavedRoutes));
        assert_eq!(linux.last(), Some(&Section::About));
        // Newsletter is near the top in narrow single-column order and first in the wide side column.
        assert_eq!(linux.get(2), Some(&Section::Newsletter));
        assert_eq!(windows.get(2), Some(&Section::Newsletter));
    }

    fn with_removed(state: &mut State, count: usize) {
        if let Some(snapshot) = state.snapshot.as_mut() {
            snapshot.recently_removed = (0..count)
                .map(|i| Removed {
                    iface: "wlan0".into(),
                    app: format!("/usr/bin/old-{i}"),
                    name: format!("Old {i}"),
                    network: Some("Wi-Fi".into()),
                    removed_at: unix_now() - (i as f64 + 1.0) * 60.0,
                })
                .collect();
        }
    }

    /// The place of an element: left, top, width, height.
    fn rect(runtime: &Runtime<State>, key: &str) -> [f32; 4] {
        let elements = runtime.elements();
        let found = elements.iter().find(|e| e.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("no element {key}")).rect
    }

    #[test]
    fn both_columns_end_at_about_the_same_height() {
        let scenes: [fn(&mut State); 5] = [
            scene_linux,
            scene_empty,
            scene_windows,
            newsletter::scene_linux_subscribed_token,
            newsletter::scene_windows_subscribed_token,
        ];
        for (index, scene) in scenes.into_iter().enumerate() {
            for removed in [0, 1, 3, 20] {
                for width in [1030.0, 1240.0, 1560.0, 2560.0] {
                    let mut state = State::default();
                    scene(&mut state);
                    with_removed(&mut state, removed);
                    state.memory.window = Some([width, 1500.0]);
                    let runtime = runtime(state, width);
                    let [left, right] =
                        ["settings-left", "settings-right"].map(|key| rect(&runtime, key));
                    let apart = (left[3] - right[3]).abs();
                    assert!(
                        // less than the lowest card
                        apart <= 120.0,
                        "scene {index}, {removed} removed, {width} wide: {} and {}",
                        left[3],
                        right[3]
                    );
                    assert!((left[2] - right[2]).abs() < 1.0, "equal widths");
                }
            }
        }
    }

    #[test]
    fn sections_stay_in_their_column_while_the_page_is_in_use() {
        let (mut runtime, _) = live(scene_linux);
        let columns = |runtime: &Runtime<State>| {
            let settings = runtime.state.settings_right.borrow();
            settings.clone().expect("columns").1
        };
        let before = columns(&runtime);
        runtime.state.report = None;
        click(&mut runtime, "setting-auto-restore");
        assert_eq!(columns(&runtime), before, "a shorter card moves nothing");
        click(&mut runtime, "nav-vpn");
        assert!(runtime.state.settings_right.borrow().is_none());
    }

    #[test]
    fn the_columns_even_out_when_the_first_snapshot_arrives() {
        let (mut runtime, _) = live(scene_loading);
        assert!(runtime.state.settings_right.borrow().is_none());
        scene_linux(&mut runtime.state);
        click(&mut runtime, "nav-settings");
        assert!(runtime.state.settings_right.borrow().is_some());
    }

    #[test]
    fn a_long_list_of_removed_routes_opens_on_request() {
        let mut state = State::default();
        scene_linux(&mut state);
        with_removed(&mut state, 12);
        let mut runtime = runtime(state, 1240.0);
        assert!(runtime.find("removed-4").is_some());
        assert!(runtime.find("removed-5").is_none());
        assert!(texts(&runtime).contains("Show all 12"));
        click(&mut runtime, "removed-more");
        assert!(runtime.find("removed-11").is_some());
        click(&mut runtime, "removed-more");
        assert!(!runtime.state.all_removed);
    }

    #[test]
    fn newsletter_is_visible_without_scrolling_at_default_size() {
        for (windows, saved_count) in [
            (false, 0usize),
            (false, 6usize),
            (true, 0usize),
            (true, 6usize),
        ] {
            let mut state = State::default();
            if windows {
                scene_windows(&mut state);
            } else {
                scene_linux(&mut state);
            }
            if let Some(snap) = state.snapshot.as_mut() {
                snap.bindings = (0..saved_count)
                    .map(|i| {
                        demo_route("enp3s0", &format!("/usr/bin/app-{i}"), &format!("App {i}"))
                    })
                    .collect();
                if saved_count == 6 {
                    snap.recently_removed = (0..6)
                        .map(|i| Removed {
                            iface: "wlan0".into(),
                            app: format!("/usr/bin/old-{i}"),
                            name: format!("Old {i}"),
                            network: Some("Wi-Fi".into()),
                            removed_at: unix_now() - (i as f64 + 1.0) * 60.0,
                        })
                        .collect();
                }
            }
            let env = Env {
                system_dark: true,
                ..Env::default()
            };
            let mut rt = Runtime::new(state, view, (1240.0, 775.0), env);
            rt.frame(1.0 / 60.0);
            rt.frame(1.0 / 60.0);
            let (_, btn_y) = rt
                .find("newsletter-subscribe")
                .expect("newsletter-subscribe visible");
            let (_, head_y) = rt.find("newsletter").expect("newsletter section");
            assert!(
                head_y < 775.0 && btn_y < 740.0,
                "windows={windows} saved={saved_count}: newsletter head_y={head_y}, btn_y={btn_y}"
            );
        }
    }

    #[test]
    fn newsletter_and_updates_cards_fit_with_longer_update_messages() {
        use crate::updates::CheckError;

        for error in [
            CheckError::NotPublished,
            CheckError::Unreachable,
            CheckError::Unusable,
        ] {
            for (name, scene) in [
                ("linux", scene_linux as fn(&mut State)),
                ("windows", scene_windows as fn(&mut State)),
            ] {
                for width in [1030.0, 1240.0, 1560.0] {
                    let mut state = State::default();
                    scene(&mut state);
                    state.updates.failed = Some(error);
                    state.memory.window = Some([width, 1500.0]);
                    let rt = runtime(state, width);
                    let [left, right] =
                        ["settings-left", "settings-right"].map(|key| rect(&rt, key));
                    let apart = (left[3] - right[3]).abs();
                    assert!(
                        apart <= 120.0,
                        "{name} {error:?} at {width}: columns {} vs {} (apart {apart})",
                        left[3],
                        right[3]
                    );
                    assert!((left[2] - right[2]).abs() < 1.0, "equal column widths");
                    let updates = rect(&rt, "update-status");
                    assert!(
                        updates[2] <= left[2] + 1.0,
                        "{name} {error:?} at {width}: update-status overflows column ({} > {})",
                        updates[2],
                        left[2]
                    );
                    let news = rect(&rt, "newsletter");
                    assert!(
                        news[2] <= right[2] + 1.0,
                        "{name} {error:?} at {width}: newsletter overflows column ({} > {})",
                        news[2],
                        right[2]
                    );
                }

                // Newsletter stays visible without scrolling at default 1240x775 even with longer update copy.
                let mut state = State::default();
                scene(&mut state);
                state.updates.failed = Some(error);
                let mut rt = Runtime::new(
                    state,
                    view,
                    (1240.0, 775.0),
                    Env {
                        system_dark: true,
                        ..Env::default()
                    },
                );
                rt.frame(1.0 / 60.0);
                rt.frame(1.0 / 60.0);
                let (_, btn_y) = rt
                    .find("newsletter-subscribe")
                    .expect("newsletter-subscribe visible");
                let (_, head_y) = rt.find("newsletter").expect("newsletter section");
                assert!(
                    head_y < 775.0 && btn_y < 740.0,
                    "{name} {error:?} at 1240x775: newsletter head_y={head_y}, btn_y={btn_y}"
                );
            }
        }
    }

    #[test]
    fn about_opens_and_closes_licences_dialog() {
        let (mut runtime, _) = live(scene_linux);
        assert!(runtime.state.dialog.is_none());
        let place = |rt: &Runtime<State>, key: &str| {
            rt.find(key).unwrap_or_else(|| panic!("no element {key}"))
        };
        for _ in 0..40 {
            if place(&runtime, "licences-open").1 < 1480.0 {
                break;
            }
            runtime.wheel(800.0, 500.0, -120.0);
            for _ in 0..30 {
                runtime.frame(1.0 / 60.0);
            }
        }
        let (x, y) = place(&runtime, "licences-open");
        assert!(y < 1480.0, "licences-open offscreen at {y}");
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.frame(1.0 / 60.0);
        runtime.pointer_up(x, y);
        runtime.frame(1.0 / 60.0);
        assert!(matches!(runtime.state.dialog, Some(Dialog::Licences)));
        let (cx, cy) = place(&runtime, "licences-close");
        runtime.pointer_move(cx, cy);
        runtime.pointer_down(cx, cy);
        runtime.frame(1.0 / 60.0);
        runtime.pointer_up(cx, cy);
        runtime.frame(1.0 / 60.0);
        assert!(runtime.state.dialog.is_none());
    }

    #[test]
    fn about_names_the_engine_on_windows_and_the_service_on_linux() {
        let mut snapshot = demo_snapshot();
        let rows = about_rows(Some(&snapshot), false);
        assert_eq!(rows[0].1, crate::cli::VERSION);
        assert_eq!(rows[1].1, "Linux");
        assert_eq!((rows[2].0, rows[2].1.as_str()), ("Service", "Connected"));
        snapshot.daemon_connected = false;
        assert_eq!(about_rows(Some(&snapshot), false)[2].1, "Not connected");
        assert_eq!(about_rows(Some(&snapshot), true)[2].1, "Sample data");

        snapshot.platform = "windows".into();
        snapshot.engine = Engine {
            installed: true,
            running: true,
            version: Some("3.0.0".into()),
            needs_setup: false,
        };
        let rows = about_rows(Some(&snapshot), false);
        assert_eq!(rows[1].1, "Windows");
        assert_eq!(
            (rows[2].0, rows[2].1.as_str()),
            ("Engine", "Running · 3.0.0")
        );
    }

    #[test]
    fn engine_text_covers_each_state() {
        let engine = |installed, running, needs_setup| Engine {
            installed,
            running,
            version: None,
            needs_setup,
        };
        assert_eq!(engine_text(&engine(false, false, true)).0, "Not set up");
        assert_eq!(engine_text(&engine(true, false, true)).0, "Update needed");
        assert_eq!(
            engine_text(&engine(true, true, false)),
            ("Running".into(), GREEN)
        );
        assert_eq!(
            engine_text(&engine(true, false, false)),
            ("Stopped".into(), AMBER)
        );
    }

    fn runtime(state: State, width: f32) -> Runtime<State> {
        let mut runtime = Runtime::new(
            state,
            super::super::view,
            (width, 1500.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        runtime
    }

    fn live(scene: fn(&mut State)) -> (Runtime<State>, mpsc::Receiver<Input>) {
        let mut state = State::default();
        scene(&mut state);
        state.demo = false;
        let (send, requests) = mpsc::channel();
        state.attach(send);
        (runtime(state, 1240.0), requests)
    }

    fn requests_of(requests: &mpsc::Receiver<Input>) -> Vec<Request> {
        std::iter::from_fn(|| requests.try_recv().ok())
            .filter_map(|input| match input {
                Input::Request(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    fn click(runtime: &mut Runtime<State>, key: &str) {
        let (x, y) = runtime
            .find(key)
            .unwrap_or_else(|| panic!("no element {key}"));
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.frame(1.0 / 60.0);
        runtime.pointer_up(x, y);
        runtime.frame(1.0 / 60.0);
    }

    fn texts(runtime: &Runtime<State>) -> String {
        runtime
            .elements()
            .iter()
            .map(|e| format!("{:?} {:?}", e.label, e.text))
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn switches_send_set_settings() {
        let (mut runtime, requests) = live(scene_linux);
        click(&mut runtime, "setting-auto-restore");
        let sent = requests_of(&requests);
        let set = sent
            .iter()
            .find(|r| r.op == "set_settings")
            .expect("settings sent");
        assert_eq!(set.args, json!({"auto_restore": false}));
        click(&mut runtime, "setting-reconnect-on-move");
        let sent = requests_of(&requests);
        let set = sent
            .iter()
            .rev()
            .find(|r| r.op == "set_settings")
            .expect("settings sent");
        assert_eq!(set.args, json!({"reconnect_on_move": false}));
        assert!(
            !runtime
                .state
                .snapshot
                .as_ref()
                .unwrap()
                .settings
                .as_ref()
                .unwrap()
                .reconnect_on_move
        );
        click(&mut runtime, "setting-route-on-start");
        let sent = requests_of(&requests);
        let set = sent
            .iter()
            .find(|r| r.op == "set_settings")
            .expect("settings sent");
        assert_eq!(set.args, json!({"route_on_start": true}));
    }

    #[test]
    fn removed_rows_restore_and_forget_newest_first() {
        let (mut runtime, requests) = live(scene_linux);
        assert!(texts(&runtime).contains("removed 5 min ago"));
        click(&mut runtime, "restore-removed-0");
        let sent = requests_of(&requests);
        let restore = sent
            .iter()
            .find(|r| r.op == "restore_route")
            .expect("restore sent");
        assert_eq!(
            restore.args,
            json!({"iface": "enp3s0", "app": "/usr/bin/steam"})
        );
        click(&mut runtime, "forget-removed-2");
        let sent = requests_of(&requests);
        let forget = sent
            .iter()
            .find(|r| r.op == "forget_route")
            .expect("forget sent");
        assert_eq!(
            forget.args,
            json!({"iface": "wlan0", "app": "/usr/bin/vlc"})
        );
    }

    #[test]
    fn recovery_and_diagnostics_send_their_ops() {
        let (mut runtime, requests) = live(scene_linux);
        click(&mut runtime, "reset-routes");
        assert!(matches!(
            runtime.state.dialog,
            Some(Dialog::Confirm {
                action: ConfirmAction::Reset,
                ..
            })
        ));
        runtime.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        });
        runtime.frame(1.0 / 60.0);
        assert!(runtime.state.dialog.is_none());
        click(&mut runtime, "recover-routes");
        click(&mut runtime, "save-report");
        click(&mut runtime, "change-passwordless");
        let ops: Vec<_> = requests_of(&requests)
            .into_iter()
            .map(|r| (r.op, r.args))
            .collect();
        assert!(ops.contains(&("reconnect".into(), json!({}))));
        assert!(ops.contains(&("save_report".into(), json!({}))));
        assert!(ops.contains(&("passwordless".into(), json!({"on": true}))));
    }

    #[test]
    fn empty_state_is_friendly() {
        let mut state = State::default();
        scene_empty(&mut state);
        let runtime = runtime(state, 1240.0);
        assert!(texts(&runtime).contains("Nothing removed lately"));
        assert!(runtime.find("restore-removed-0").is_none());
    }

    #[test]
    fn windows_shows_the_engine_and_no_authorization() {
        let mut state = State::default();
        scene_windows(&mut state);
        let runtime = runtime(state, 1240.0);
        assert!(runtime.find("authorization").is_none());
        assert!(runtime.find("change-passwordless").is_none());
        assert!(runtime.find("about").is_some());
        assert!(texts(&runtime).contains("Running · 3.0.0-beta.2"));
    }

    #[test]
    fn without_a_snapshot_every_control_is_disabled() {
        let (mut runtime, requests) = live(scene_loading);
        assert!(runtime.find("settings-waiting").is_some());
        for key in [
            "setting-auto-restore",
            "recover-routes",
            "reset-routes",
            "save-report",
        ] {
            click(&mut runtime, key);
        }
        assert!(requests_of(&requests).is_empty());
        assert!(runtime.state.dialog.is_none());
    }

    #[test]
    fn narrow_windows_stack_every_section() {
        for scene in [scene_linux, scene_empty, scene_windows, scene_loading] {
            let mut state = State::default();
            scene(&mut state);
            state.narrow = true;
            let runtime = runtime(state, 900.0);
            assert!(runtime.find("settings-page").is_some());
            assert!(runtime.find("about").is_some());
        }
    }
}

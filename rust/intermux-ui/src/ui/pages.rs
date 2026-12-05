use super::*;
use crate::model::{ConfirmAction, Dialog, ago};

fn badge(label: &str, color: &str) -> El {
    row()
        .gap(6.0)
        .center_y()
        .child(el().size(6.0, 6.0).radius(3.0).fill(ink(color)))
        .child(copy(label, 12.0, 650.0, color))
}

fn section(title: &str, detail: &str) -> El {
    col()
        .gap(4.0)
        .child(copy(title, 18.0, 700.0, TEXT))
        .child(copy(detail, 13.0, 420.0, MUTED).wrap())
}

pub(super) fn vpn(state: &State) -> El {
    let available = state.snapshot.as_ref().is_some_and(|s| s.vpn_available);
    let idle = state.busy().is_none();
    let mut list = panel().w_full().clip_rounded(8.0);
    if !available {
        list = list.child(
            section(
                "NetworkManager unavailable",
                "Bring the VPN up with its own tool. Its network will appear in Routes.",
            )
            .padding(17.0),
        );
    } else if state.vpns.is_empty() {
        let title = if state.vpn_loaded {
            "No saved VPN connections"
        } else {
            "Reading VPN connections…"
        };
        list = list.child(
            section(
                title,
                "Import a WireGuard .conf or OpenVPN .ovpn profile to start.",
            )
            .padding(17.0),
        );
    } else {
        for (index, vpn) in state.vpns.iter().enumerate() {
            if index != 0 {
                list = list.child(rule());
            }
            let uuid = vpn.uuid.clone();
            let active = vpn.active;
            let kind = if vpn.kind == "wireguard" {
                "WireGuard"
            } else {
                "VPN"
            };
            let device = vpn.device.as_deref().filter(|name| !name.is_empty());
            let detail =
                device.map_or_else(|| kind.to_string(), |name| format!("{kind}  /  {name}"));
            list = list.child(
                row()
                    .key(format!("vpn-{}", vpn.uuid))
                    .w_full()
                    .center_y()
                    .gap(11.0)
                    .padding(14.0)
                    .child(
                        el().size(34.0, 34.0)
                            .center()
                            .radius(6.0)
                            .fill(ink(VIOLET).alpha(0.12))
                            .child(mono("◇", 22.0, VIOLET)),
                    )
                    .child(
                        col()
                            .gap(3.0)
                            .grow(1.0)
                            .min_w(0.0)
                            .child(copy(vpn.name.clone(), 16.0, 680.0, TEXT).truncate())
                            .child(mono(detail, 11.0, MUTED).truncate()),
                    )
                    .child(badge(
                        if active { "Connected" } else { "Disconnected" },
                        if active { GREEN } else { FAINT },
                    ))
                    .child(button(
                        format!("vpn-action-{}", vpn.uuid),
                        if active { "Disconnect" } else { "Connect" },
                        if active {
                            Button::Quiet
                        } else {
                            Button::Primary
                        },
                        idle,
                        move |s| {
                            if active {
                                s.request("vpn_disconnect", json!({"uuid": uuid}));
                            } else {
                                s.request(
                                    "vpn_connect",
                                    json!({"uuid": uuid, "apps_only": s.apps_only}),
                                );
                            }
                        },
                    )),
            );
        }
    }
    col()
        .w_full()
        .gap(14.0)
        .child(
            row()
                .center_y()
                .gap(8.0)
                .child(copy("Saved profiles", 17.0, 690.0, TEXT))
                .child(spacer())
                .child(button(
                    "vpn-refresh",
                    "Refresh",
                    Button::Quiet,
                    available && idle,
                    |s| {
                        s.request("vpn_list", json!({}));
                    },
                ))
                .child(button(
                    "vpn-import",
                    "Import VPN…",
                    Button::Primary,
                    available && idle,
                    |s| {
                        s.field = TextEdit::default();
                        s.form_error = None;
                        s.dialog = Some(Dialog::Import);
                    },
                )),
        )
        .child(list)
        .child(
            panel()
                .padding(14.0)
                .gap(7.0)
                .child(
                    pressable(
                        row()
                            .key("vpn-apps-only")
                            .center_y()
                            .gap(8.0)
                            .child(
                                el().size(18.0, 18.0)
                                    .radius(4.0)
                                    .center()
                                    .border(1.0, ink(BORDER))
                                    .fill(ink(if state.apps_only { ACCENT } else { BG }))
                                    .child(copy(
                                        if state.apps_only { "✓" } else { "" },
                                        12.0,
                                        700.0,
                                        TEXT,
                                    )),
                            )
                            .child(copy(
                                "Use VPN only for apps I route through it",
                                14.0,
                                650.0,
                                TEXT,
                            )),
                        "Use VPN only for apps I route through it",
                        available && idle,
                    )
                    .role("checkbox")
                    .checked(state.apps_only)
                    .on_press(|s: &mut State| {
                        if s.busy().is_none() {
                            s.apps_only = !s.apps_only;
                        }
                    }),
                )
                .child(
                    copy(
                        "Keeps your normal system route when connecting the VPN.",
                        13.0,
                        440.0,
                        MUTED,
                    )
                    .wrap(),
                ),
        )
}

/// The one screen shown on Windows until the engine service is installed or updated.
pub(super) fn setup(state: &State) -> El {
    let working = state.busy() == Some("setup_engine");
    let updating = state.snapshot.as_ref().is_some_and(|s| s.engine.installed);
    let detail = if updating {
        "This version of InterMux carries a newer engine. Updating it takes one administrator approval."
    } else {
        "InterMux needs a one-time setup to route apps. Windows will ask for administrator permission."
    };
    let mut card = panel()
        .w(520.0)
        .padding(22.0)
        .gap(14.0)
        .child(copy("Set up InterMux", 24.0, 700.0, TEXT).role("heading"))
        .child(copy(detail, 14.0, 420.0, MUTED).wrap())
        .child(copy(
            "Setup installs a small background service in Program Files. Apps you do not route are never touched.",
            13.0,
            420.0,
            FAINT,
        ).wrap())
        .child(row().child(button(
            "setup-engine",
            if working { "Setting up…" } else { "Set up InterMux" },
            Button::Primary,
            !working,
            |s| {
                s.status = None;
                s.request("setup_engine", json!({}));
            },
        )));
    if let Some((message, problem)) = &state.status {
        card = card.child(copy(message.clone(), 13.0, 500.0, if *problem { AMBER } else { FOCUS }).wrap());
    }
    row()
        .key("intermux-setup")
        .w_full()
        .h_full()
        .fill(ink(BG))
        .center()
        .child(card)
}

fn recently_removed(state: &State) -> El {
    let removed = state
        .snapshot
        .as_ref()
        .map_or(&[][..], |s| &s.recently_removed[..]);
    let idle = !state.blocked();
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let label = |text: &str| copy(text, 11.5, 650.0, FAINT);
    let mut table = col()
        .key("removed-table")
        .w_full()
        .border(1.0, ink(LINE))
        .radius(3.0)
        .clip_rounded(3.0)
        .child(
            row()
                .px(10.0)
                .py(6.0)
                .gap(10.0)
                .border_sides([0.0, 0.0, 1.0, 0.0], ink(LINE))
                .child(label("App").grow(1.0).min_w(0.0))
                .child(label("Network").w(170.0))
                .child(label("Removed").w(100.0))
                .child(el().w(150.0)),
        );
    if removed.is_empty() {
        table = table.child(
            copy("Routes you remove appear here for a while.", 12.5, 450.0, FAINT).padding(10.0),
        );
    }
    // Newest first.
    for (index, item) in removed.iter().rev().enumerate() {
        let network = item
            .network
            .clone()
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| state.lane_title(&item.iface));
        let args = json!({"iface": item.iface, "app": item.app});
        let forget = args.clone();
        table = table.child(
            row()
                .key(format!("removed-{index}"))
                .px(10.0)
                .py(5.0)
                .gap(10.0)
                .center_y()
                .border_sides([0.0, 0.0, if index + 1 < removed.len() { 1.0 } else { 0.0 }, 0.0], ink(LINE))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .child(copy(item.name.clone(), 13.0, 620.0, TEXT).truncate())
                        .child(copy(item.app.clone(), 10.5, 450.0, FAINT).truncate()),
                )
                .child(copy(network, 12.5, 500.0, MUTED).truncate().w(170.0))
                .child(copy(ago(item.removed_at, now), 12.0, 500.0, MUTED).w(100.0))
                .child(
                    row()
                        .w(150.0)
                        .gap(6.0)
                        .justify_end()
                        .child(small_tx(
                            format!("restore-removed-{index}"),
                            "Restore",
                            "Route the app through this network again",
                            idle,
                            move |s, _| {
                                s.request("restore_route", args.clone());
                            },
                        ))
                        .child(small_tx(
                            format!("forget-removed-{index}"),
                            "Forget",
                            "Delete this saved route",
                            idle,
                            move |s, _| {
                                s.request("forget_route", forget.clone());
                            },
                        )),
                ),
        );
    }
    table
}

fn saved_routes(state: &State) -> El {
    let supported = state.saved_routes();
    let settings = state
        .snapshot
        .as_ref()
        .and_then(|s| s.settings.clone())
        .unwrap_or_default();
    let idle = !state.blocked();
    let restore = settings.auto_restore;
    let on_start = settings.route_on_start;
    let mut body = col()
        .gap(10.0)
        .child(checkbox(
            "setting-auto-restore",
            "Restore routes automatically when their network comes back",
            restore,
            supported && idle,
            move |s, _| {
                s.request("set_settings", json!({"auto_restore": !restore}));
                if let Some(settings) = s.snapshot.as_mut().and_then(|s| s.settings.as_mut()) {
                    settings.auto_restore = !restore;
                }
            },
        ))
        .child(
            copy(
                "While the network is away, its apps' traffic is paused, never sent through another network. Off: the routes are removed and the apps use the default network.",
                12.0,
                450.0,
                FAINT,
            )
            .wrap()
            .px(24.0),
        )
        .child(checkbox(
            "setting-route-on-start",
            "Route saved apps when they start, even if started outside InterMux",
            on_start,
            supported && idle,
            move |s, _| {
                s.request("set_settings", json!({"route_on_start": !on_start}));
                if let Some(settings) = s.snapshot.as_mut().and_then(|s| s.settings.as_mut()) {
                    settings.route_on_start = !on_start;
                }
            },
        ))
        .child(
            copy(
                "Applies to routes with Restore checked.",
                12.0,
                450.0,
                FAINT,
            )
            .wrap()
            .px(24.0),
        );
    if !supported && state.snapshot.is_some() {
        body = body.child(
            copy(
                "The InterMux service in use does not save routes yet. Update it to use these settings.",
                12.5,
                550.0,
                AMBER,
            )
            .wrap(),
        );
    }
    body = body
        .child(copy("Recently removed", 13.0, 650.0, TEXT).pt(6.0))
        .child(recently_removed(state));
    group_box("saved-routes", "Saved routes", None, body)
}

pub(super) fn settings(state: &State) -> El {
    let idle = !state.blocked();
    let passwordless = state.snapshot.as_ref().is_some_and(|s| s.passwordless);
    let windows = state.windows();
    let mut diagnostics = col()
        .gap(10.0)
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
                .child(button("save-report", "Save report", Button::Quiet, idle, |s| {
                    s.request("save_report", json!({}));
                }))
                .child(button(
                    "report-portal",
                    "Open reporting portal",
                    Button::Quiet,
                    idle,
                    |s| {
                        s.request("open_report", json!({}));
                    },
                )),
        );
    if let Some(path) = &state.report {
        let saved = path.clone();
        diagnostics = diagnostics
            .child(mono(saved.clone(), 11.0, MUTED).wrap_anywhere())
            .child(row().child(button(
                "report-folder",
                "Open report folder",
                Button::Quiet,
                idle,
                move |s| {
                    s.request("open_report_folder", json!({"path": saved}));
                },
            )));
    }
    let mut recovery = row().gap(8.0).flex_wrap().child(button(
        "recover-routes",
        "Re-apply saved routes",
        Button::Quiet,
        idle,
        |s| {
            s.request("reconnect", json!({}));
        },
    ));
    if !state.saved_routes() {
        recovery = recovery.child(button(
            "cleanup-routes",
            "Remove routes without running apps",
            Button::Quiet,
            idle,
            |s| {
                s.request("teardown_idle", json!({}));
            },
        ));
    }
    recovery = recovery.child(button(
        "reset-routes",
        "Reset everything…",
        Button::Danger,
        idle,
        |s| {
            s.reset_kill_apps = false;
            s.confirm(
                "Reset everything?",
                "This removes every InterMux route, DNS and speed setting, and firewall rule. Apps you leave running keep working on the default network.".into(),
                "Reset everything",
                true,
                ConfirmAction::Reset,
            );
        },
    ));
    let mut page = col().w_full().gap(14.0).child(saved_routes(state));
    if !windows {
        page = page.child(group_box(
            "authorization",
            "Authorization",
            None,
            col()
                .gap(10.0)
                .child(copy("By default, InterMux asks for an administrator password before changing routes. With passwordless routing, programs running as you can change InterMux routes without one. Changing this always asks for the password.", 12.5, 450.0, MUTED).wrap())
                .child(
                    row()
                        .gap(9.0)
                        .center_y()
                        .flex_wrap()
                        .child(copy(
                            if passwordless { "Passwordless routing is on" } else { "A password is required" },
                            13.0,
                            600.0,
                            if passwordless { AMBER } else { GREEN },
                        ))
                        .child(button(
                            "change-passwordless",
                            if passwordless { "Require password" } else { "Enable passwordless…" },
                            Button::Quiet,
                            idle && state.snapshot.is_some(),
                            move |s| {
                                s.request("passwordless", json!({"on": !passwordless}));
                            },
                        )),
                ),
        ));
    }
    page.child(group_box(
        "recovery",
        "Recovery",
        None,
        col()
            .gap(10.0)
            .child(copy("Re-apply saved routes after a problem, or start over.", 12.5, 450.0, MUTED).wrap())
            .child(recovery),
    ))
    .child(group_box("diagnostics", "Diagnostics", None, diagnostics))
}

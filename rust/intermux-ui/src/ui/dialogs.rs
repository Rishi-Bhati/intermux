use super::actions;
use super::dashboard::kind;
use super::*;
use crate::model::{ConfirmAction, Dialog, Selection};
use rune::FileDialogOptions;

pub(super) fn dismiss(state: &mut State) {
    if let Some(Dialog::Running { id, .. }) = state.dialog {
        state.running_choice(id, None);
    } else {
        state.dialog = None;
    }
    state.form_error = None;
}

/// "Remember for <app>": the answer becomes the route's "When already running" choice.
fn remember(state: &State, name: &str) -> El {
    checkbox(
        "dialog-remember",
        &format!("Remember for {name}"),
        state.remember,
        true,
        |s| s.remember = !s.remember,
    )
}

/// The DNS presets, and the last custom DNS used.
pub(super) fn dns_presets(state: &State) -> El {
    let mut presets = row().gap(6.0).flex_wrap();
    for (key, label, value) in [
        ("dns-auto", "Automatic", "auto"),
        ("dns-cloudflare", "Cloudflare", "cloudflare"),
        ("dns-google", "Google", "google"),
        ("dns-quad9", "Quad9", "quad9"),
    ] {
        presets = presets.child(button(key, label, Button::Quiet, true, move |s| {
            s.field.text = value.into()
        }));
    }
    if let Some(last) = state.memory.last_dns.clone().filter(|dns| !dns.is_empty()) {
        presets = presets.child(button(
            "dns-last",
            &last.clone(),
            Button::Quiet,
            true,
            move |s| s.field.text = last.clone(),
        ));
    }
    presets
}

fn cancel() -> El {
    button("dialog-cancel", "Cancel", Button::Quiet, true, dismiss).autofocus()
}

/// What "Move without restarting" does to the connections the app has open, following the setting
/// "Reconnect open connections when moving an app" (on until a snapshot says otherwise).
fn move_note(state: &State) -> &'static str {
    let reconnect = state
        .snapshot
        .as_ref()
        .and_then(|s| s.settings.as_ref())
        .is_none_or(|s| s.reconnect_on_move);
    if reconnect {
        "Move without restarting ends its open connections, so it reconnects on the new network."
    } else {
        "Move without restarting keeps its open connections on the old network until they close."
    }
}

pub(super) fn title(label: &str, detail: impl Into<String>) -> El {
    col()
        .gap(6.0)
        .child(copy(label, 24.0, 700.0, TEXT).role("heading"))
        .child(copy(detail, 14.0, 450.0, MUTED).wrap())
}

fn form_error(state: &State) -> El {
    state
        .form_error
        .as_ref()
        .map_or_else(el, |error| copy(error.clone(), 13.0, 550.0, AMBER).wrap())
}

fn import_browse() -> El {
    button_tx("vpn-browse", "Browse…", Button::Quiet, true, |_, tx| {
        let options = FileDialogOptions {
            title: "Choose a VPN configuration".into(),
            ..Default::default()
        }
        .filter("VPN configuration", &["conf", "ovpn"]);
        tx.open_file(options, |s: &mut State, answer, _| {
            if !matches!(s.dialog, Some(Dialog::Import)) {
                return;
            }
            match answer {
                Ok(Some(path)) => {
                    s.field.text = path.to_string_lossy().into_owned();
                    s.form_error = None;
                }
                Ok(None) => {}
                Err(_) => {
                    s.form_error =
                        Some("The file picker is unavailable. Enter the configuration path.".into())
                }
            }
        });
    })
}

pub(super) fn overlay(state: &State) -> El {
    let Some(dialog) = state.dialog.as_ref() else {
        return el();
    };
    let mut card = panel()
        .w(490.0)
        .padding(22.0)
        .gap(16.0)
        .border(1.0, ink(BORDER))
        .role("dialog")
        .modal(false, dismiss);
    card = match dialog {
        Dialog::Confirm {
            title: prompt,
            detail,
            label,
            danger,
            action,
        } => {
            let reset = matches!(action, ConfirmAction::Reset);
            let action = action.clone();
            let mut confirm = card
                .label(prompt.clone())
                .child(title(prompt, detail.clone()));
            if reset {
                confirm = confirm.child(
                    button(
                        "reset-kill",
                        if state.reset_kill_apps {
                            "Also close routed apps: on"
                        } else {
                            "Also close routed apps: off"
                        },
                        Button::Quiet,
                        true,
                        |s| s.reset_kill_apps = !s.reset_kill_apps,
                    )
                    .role("checkbox")
                    .checked(state.reset_kill_apps),
                );
            }
            confirm.child(row().gap(8.0).justify_end().child(cancel()).child(button(
                "dialog-apply",
                label,
                if *danger {
                    Button::Danger
                } else {
                    Button::Primary
                },
                true,
                move |s| {
                    s.dialog = None;
                    match &action {
                        ConfirmAction::Reset => {
                            s.request("reset", json!({"kill_apps": s.reset_kill_apps}));
                        }
                        ConfirmAction::Ops(ops) => s.run_ops(ops.clone()),
                        ConfirmAction::UnsubscribeNewsletter => s.newsletter_cancel(),
                    }
                },
            )))
        }
        Dialog::Running { id, count } => {
            let id = *id;
            let job = state.jobs.iter().find(|job| job.id == id);
            let name = job.map_or("This application", |job| job.app.name.as_str());
            let profiles = job.is_some_and(|job| job.app.supports_profiles());
            let plural = if *count == 1 { "process" } else { "processes" };
            card = card.label("Application already running")
                .child(title("Application already running", format!(
                    "{name} has {count} running {plural}. Choose how it should use the new connection. {}",
                    move_note(state)
                )));
            let mut choices = vec![("running-close", "Close and reopen", "close")];
            if profiles {
                choices.push(("running-separate", "Open separate profile", "separate"));
            }
            choices.push(("running-adopt", "Move without restarting", "adopt"));
            for (key, label, policy) in choices {
                card = card.child(button(key, label, Button::Quiet, true, move |s| {
                    s.running_choice(id, Some(policy))
                }));
            }
            card.child(remember(state, name))
                .child(row().justify_end().child(cancel()))
        }
        Dialog::Move(key) => {
            let name = state.binding(key).map_or("the app", |b| b.name.as_str());
            let mut move_card = card.label("Move application").child(title(
                "Move application",
                format!("Choose a different interface for {name}."),
            ));
            for (to, _) in actions::move_targets(state, key) {
                let Some(iface) = state.interface(&to) else {
                    continue;
                };
                let label = format!("{}  /  {}", kind(iface), iface.title());
                let key = key.clone();
                move_card = move_card.child(button(
                    format!("move-to-{to}"),
                    &label,
                    Button::Quiet,
                    true,
                    move |s| {
                        s.dialog = None;
                        s.selection = Some(Selection::App(key.clone()));
                        actions::begin_move(s, &key, &to);
                    },
                ));
            }
            move_card.child(row().justify_end().child(cancel()))
        }
        Dialog::MoveChoice { key, to } => {
            let binding = state.binding(key);
            let name = binding.map_or("The app", |b| b.name.as_str());
            let lane = state.lane_title(to);
            let note = if binding.is_some_and(|b| b.offers("adopt")) {
                format!(" {}", move_note(state))
            } else {
                String::new()
            };
            let mut choice = card.label("Application running").child(title(
                "Application running",
                format!("{name} is running. Choose how it moves to {lane}.{note}"),
            ));
            let mut policies = vec![("move-close", "Close and reopen", "close")];
            if binding.is_some_and(|b| b.offers("adopt")) {
                policies.push(("move-adopt", "Move without restarting", "adopt"));
            }
            for (button_key, label, policy) in policies {
                let (key, to) = (key.clone(), to.clone());
                choice = choice.child(button(button_key, label, Button::Quiet, true, move |s| {
                    let remember = s.remember;
                    s.dialog = None;
                    s.move_route(&key, &to, policy, remember);
                }));
            }
            choice
                .child(remember(state, name))
                .child(row().justify_end().child(cancel()))
        }
        Dialog::RouteThrough(app) => {
            let mut chooser = card.label("Route an app").child(title(
                &format!("Route {} through…", app.name),
                "Choose the connection it should use.",
            ));
            let routable: Vec<_> = state.lanes().into_iter().filter(|i| i.routable()).collect();
            if routable.is_empty() {
                chooser = chooser.child(
                    copy(
                        "Connect to a network before creating a route.",
                        13.0,
                        450.0,
                        MUTED,
                    )
                    .wrap(),
                );
            }
            for iface in routable {
                let label = format!("{}  /  {}", kind(iface), iface.title());
                let (app, to) = (app.clone(), iface.name.clone());
                chooser = chooser.child(button_tx(
                    format!("route-through-{to}"),
                    &label,
                    Button::Quiet,
                    true,
                    move |s, tx| {
                        s.dialog = None;
                        actions::route(s, app.clone(), &to, tx);
                    },
                ));
            }
            chooser.child(row().justify_end().child(cancel()))
        }
        Dialog::Dns(iface) | Dialog::Limit(iface) => {
            let dns = matches!(dialog, Dialog::Dns(_));
            let iface = iface.clone();
            let label = if dns { "DNS servers" } else { "Speed limit" };
            let detail = if state.windows() {
                format!(
                    "These settings apply to apps routed through {}.",
                    state.lane_title(&iface)
                )
            } else {
                format!("These settings apply to routed apps that share the {iface} namespace.")
            };
            let card = card.label(label).child(title(label, detail));
            let card = if dns {
                card.child(field(
                    "dns-servers",
                    "IPv4 nameservers",
                    "Automatic",
                    &state.field,
                    |s| &mut s.field,
                ))
                .child(dns_presets(state))
            } else {
                card.child(
                    row()
                        .gap(10.0)
                        .child(
                            field(
                                "speed-down",
                                "Download limit",
                                "Mbit/s",
                                &state.field,
                                |s| &mut s.field,
                            )
                            .grow(1.0),
                        )
                        .child(
                            field("speed-up", "Upload limit", "Mbit/s", &state.field2, |s| {
                                &mut s.field2
                            })
                            .grow(1.0),
                        ),
                )
            };
            card.child(form_error(state))
                .child(row().gap(8.0).justify_end().child(cancel()).child(button(
                    "dialog-apply",
                    "Save changes",
                    Button::Primary,
                    true,
                    move |s| s.apply_interface(iface.clone(), dns),
                )))
        }
        Dialog::Import => card
            .label("Import VPN")
            .child(title(
                "Import VPN",
                "Choose a WireGuard .conf or OpenVPN .ovpn file.",
            ))
            .child(field(
                "vpn-file",
                "Configuration file",
                "/path/to/profile.conf",
                &state.field,
                |s| &mut s.field,
            ))
            .child(row().child(import_browse()))
            .child(form_error(state))
            .child(row().gap(8.0).justify_end().child(cancel()).child(button(
                "dialog-apply",
                "Import",
                Button::Primary,
                true,
                |s| {
                    let path = s.field.text.trim().to_string();
                    if !std::path::Path::new(&path).is_absolute() {
                        s.form_error =
                            Some("Enter the absolute path to the VPN configuration.".into());
                    } else {
                        s.dialog = None;
                        s.request("vpn_import", json!({"path": path}));
                    }
                },
            ))),
        Dialog::Update(update) => updates::dialog(state, update, card),
        Dialog::Licences => {
            let mut list = col().gap(6.0).w_full();
            for line in crate::notices::summary_lines() {
                list = list.child(mono(line, 11.5, TEXT).wrap_anywhere());
            }
            let can_open = crate::notices::is_embedded() || crate::notices::local_file().is_ok();
            card.label("Open-source licences")
                .child(title(
                    "Open-source licences",
                    "Included with this build for offline viewing.",
                ))
                .child(
                    el().w_full()
                        .max_h(260.0)
                        .radius(5.0)
                        .border(1.0, ink(LINE))
                        .fill(ink(BG))
                        .padding(12.0)
                        .child(scroll(list)),
                )
                .child(
                    row()
                        .gap(8.0)
                        .justify_end()
                        .child(button(
                            "licences-open-file",
                            "Open full text",
                            Button::Quiet,
                            can_open,
                            |s| {
                                if let Err(err) = crate::notices::open_full_text() {
                                    s.form_error = Some(err);
                                }
                            },
                        ))
                        .child(button(
                            "licences-close",
                            "Close",
                            Button::Primary,
                            true,
                            |s| s.dialog = None,
                        )),
                )
        }
    };
    el().key("modal-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color::BLACK.alpha(0.74))
        .center()
        .child(card.key("modal"))
}

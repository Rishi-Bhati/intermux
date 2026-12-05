use super::*;
use crate::model::{ConfirmAction, Dialog};
use rune::FileDialogOptions;

fn dismiss(state: &mut State) {
    if let Some(Dialog::Running { id, .. }) = state.dialog {
        state.running_choice(id, None);
    } else {
        state.dialog = None;
    }
    state.form_error = None;
}

fn cancel(label: &str) -> El {
    button("dialog-cancel", label, Button::Quiet, true, dismiss).autofocus()
}

fn title(label: &str, detail: impl Into<String>) -> El {
    col()
        .gap(6.0)
        .child(copy(label, 20.0, 700.0, TEXT).role("heading"))
        .child(copy(detail, 13.5, 450.0, MUTED).wrap())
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
    let mut card = col()
        .w(470.0)
        .padding(20.0)
        .gap(14.0)
        .radius(6.0)
        .fill(ink(PANEL))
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
            let mut confirm = card.label(prompt.clone()).child(title(prompt, detail.clone()));
            if reset {
                confirm = confirm.child(checkbox(
                    "reset-kill",
                    "Also close routed apps",
                    state.reset_kill_apps,
                    true,
                    |s, _| s.reset_kill_apps = !s.reset_kill_apps,
                ));
            }
            confirm.child(row().gap(8.0).justify_end().child(cancel("Cancel")).child(button(
                "dialog-apply",
                label,
                if *danger { Button::Danger } else { Button::Primary },
                true,
                move |s| {
                    s.dialog = None;
                    match &action {
                        ConfirmAction::Reset => {
                            s.request("reset", json!({"kill_apps": s.reset_kill_apps}));
                        }
                        ConfirmAction::Ops(ops) => s.run_ops(ops.clone()),
                    }
                },
            )))
        }
        Dialog::Running { id, count } => {
            let id = *id;
            let job = state.jobs.iter().find(|job| job.id == id);
            let name = job.map_or("This app", |job| job.app.name.as_str());
            let lane = job.map(|job| state.lane_title(&job.iface)).unwrap_or_default();
            let profiles = job.is_some_and(|job| job.app.supports_profiles());
            let plural = if *count == 1 { "copy is" } else { "copies are" };
            card = card.label(format!("{name} is already running")).child(title(
                &format!("{name} is already running"),
                format!("{count} {plural} running outside {lane}. How should {name} use {lane}?"),
            ));
            let mut choices = vec![
                ("running-close", "Close and reopen", "close"),
                ("running-adopt", "Move without restarting", "adopt"),
            ];
            if profiles {
                choices.push(("running-separate", "Separate profile", "separate"));
            }
            let mut column = col().gap(6.0);
            for (key, label, policy) in choices {
                column = column.child(button(key, label, Button::Quiet, true, move |s| {
                    s.running_choice(id, Some(policy))
                }));
            }
            card.child(column)
                .child(checkbox(
                    "running-remember",
                    &format!("Remember for {name}"),
                    state.remember,
                    true,
                    |s, _| s.remember = !s.remember,
                ))
                .child(
                    copy(
                        "Unchecked, InterMux asks each time. You can change this later in the row's ⋯ menu.",
                        12.0,
                        450.0,
                        FAINT,
                    )
                    .wrap(),
                )
                .child(row().justify_end().child(cancel("Don't route it")))
        }
        Dialog::Dns(iface) | Dialog::Limit(iface) => {
            let dns = matches!(dialog, Dialog::Dns(_));
            let iface = iface.clone();
            let lane = state.lane_title(&iface);
            let label = if dns { "DNS servers" } else { "Speed limit" };
            let card = card.label(label).child(title(
                label,
                format!("Applies to the apps routed through {lane}."),
            ));
            let card = if dns {
                let mut presets = row().gap(6.0).flex_wrap();
                let mut names: Vec<(String, String)> = [
                    ("auto", "Automatic"),
                    ("cloudflare", "Cloudflare"),
                    ("google", "Google"),
                    ("quad9", "Quad9"),
                ]
                .into_iter()
                .map(|(v, l)| (v.to_string(), l.to_string()))
                .collect();
                if let Some(last) = &state.memory.last_dns {
                    names.push((last.clone(), last.clone()));
                }
                for (index, (value, label)) in names.into_iter().enumerate() {
                    presets = presets.child(small_tx(
                        format!("dns-preset-{index}"),
                        &label,
                        "Use these DNS servers",
                        true,
                        move |s, _| s.field.text = value.clone(),
                    ));
                }
                let mut card = card
                    .child(field(
                        "dns-servers",
                        "IPv4 name servers",
                        "Automatic",
                        &state.field,
                        |s| &mut s.field,
                    ))
                    .child(presets);
                if state.windows() {
                    card = card.child(
                        copy(
                            "Apps that use the Windows DNS service resolve names through your default network; apps with their own DNS use this network.",
                            12.0,
                            420.0,
                            FAINT,
                        )
                        .wrap(),
                    );
                }
                card
            } else {
                card.child(
                    row()
                        .gap(10.0)
                        .child(
                            field("speed-down", "Download limit", "Mbit/s", &state.field, |s| {
                                &mut s.field
                            })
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
                .child(row().gap(8.0).justify_end().child(cancel("Cancel")).child(button(
                    "dialog-apply",
                    "Save",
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
            .child(row().gap(8.0).justify_end().child(cancel("Cancel")).child(button(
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
    };
    el().key("modal-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(Color::BLACK.alpha(0.6))
        .center()
        .child(card.key("modal"))
}

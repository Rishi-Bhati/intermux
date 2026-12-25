//! A newer InterMux: the line at the bottom of the window, the "how to update" dialog and the
//! Updates section of Settings. InterMux only says so; the user updates it.

use super::settings::{caption, rows, section_block, switch_row};
use super::*;
use crate::model::Dialog;
use crate::updates::{Update, demo, update_command};

fn open(state: &mut State, tx: &mut Tx, url: &str) {
    if tx.open_url(url).is_err() {
        state.status = Some((format!("Could not open {url}"), true));
    }
}

fn notes_button(key: &str, label: &str, look: Button, update: &Update) -> El {
    let url = update.notes_url.clone();
    button_tx(key, label, look, true, move |s, tx| open(s, tx, &url)).help(&update.notes_url)
}

fn update_button(key: &str, look: Button, update: &Update) -> El {
    let update = update.clone();
    button(key, "Update…", look, true, move |s| {
        s.updates.copied = false;
        s.dialog = Some(Dialog::Update(update.clone()));
    })
    .help("How to update this copy of InterMux")
}

/// The line at the bottom of the window. Settings has its own section, so not there.
pub(super) fn notice(state: &State) -> Option<El> {
    let update = state
        .updates
        .notice()
        .filter(|_| state.page != Page::Settings)?;
    let message = copy(
        format!("InterMux {} is available.", update.version),
        13.0,
        500.0,
        FOCUS,
    )
    .wrap()
    .min_w(0.0);
    let actions = row()
        .gap(8.0)
        .flex_wrap()
        .child(notes_button(
            "update-notes",
            "What's new",
            Button::Quiet,
            update,
        ))
        .child(update_button("update-how", Button::Quiet, update))
        .child(button(
            "update-skip",
            "Skip this version",
            Button::Quiet,
            true,
            |s| {
                s.updates.skip();
            },
        ));
    let bar = if state.narrow {
        col().gap(9.0).child(message).child(actions)
    } else {
        row()
            .center_y()
            .gap(12.0)
            .child(message.grow(1.0))
            .child(actions)
    };
    Some(
        bar.key("update-notice")
            .padding(9.0)
            .radius(5.0)
            .border(1.0, ink(FOCUS).alpha(0.18))
            .fill(ink(FOCUS).alpha(0.065))
            .role("status"),
    )
}

/// What to do, for each way InterMux can be installed.
fn instruction(platform: &str, method: &str) -> &'static str {
    match (platform, method) {
        ("windows", "script") => {
            "Paste this into PowerShell. Then open InterMux and approve the administrator prompt."
        }
        ("windows", _) => {
            "Download the new InterMux.exe from the release page and open it. Windows asks for an administrator once."
        }
        (_, "script" | "tarball") => "Run this in a terminal. It asks for your password.",
        (_, "deb" | "rpm") => {
            "Run this in a terminal, or install the new package from the release page."
        }
        (_, "aur") => "Update it with your AUR helper, or build the package again.",
        _ => "Get the new version from the release page.",
    }
}

/// How to update this copy, in the dialog card `overlay` made.
pub(super) fn dialog(state: &State, update: &Update, card: El) -> El {
    let updates = &state.updates;
    let mut card = card.label("Update InterMux").child(dialogs::title(
        "Update InterMux",
        format!(
            "Version {} is available. You have {}.",
            update.version,
            updates.current()
        ),
    ));
    if !update.summary.is_empty() {
        card = card.child(copy(update.summary.clone(), 14.0, 450.0, TEXT).wrap_anywhere());
    }
    let how = instruction(updates.platform, &updates.method);
    card = card.child(copy(how, 13.0, 450.0, MUTED).wrap());
    if let Some(command) = update_command(updates.platform, &updates.method, &update.version) {
        let label = if updates.copied { "Copied" } else { "Copy" };
        card = card.child(
            row()
                .w_full()
                .gap(10.0)
                .padding(10.0)
                .center_y()
                .radius(5.0)
                .border(1.0, ink(LINE))
                .fill(ink(BG))
                .child(
                    mono(command.clone(), 12.0, TEXT)
                        .wrap_anywhere()
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(button_tx(
                    "update-copy",
                    label,
                    Button::Quiet,
                    true,
                    move |s, tx| {
                        tx.copy(command.clone());
                        s.updates.copied = true;
                    },
                )),
        );
    }
    card.child(
        row()
            .gap(8.0)
            .justify_end()
            .child(
                button(
                    "dialog-cancel",
                    "Close",
                    Button::Quiet,
                    true,
                    dialogs::dismiss,
                )
                .autofocus(),
            )
            .child(notes_button(
                "update-page",
                "Open release page",
                Button::Primary,
                update,
            )),
    )
}

/// "Last checked 5 min ago", with times in Unix seconds.
fn checked_text(last_check: Option<i64>, now: i64) -> String {
    let Some(then) = last_check else {
        return "Not checked yet".into();
    };
    match crate::model::ago(then as f64, now as f64).as_str() {
        "1 days ago" => "Last checked 1 day ago".into(),
        text => format!("Last checked {text}"),
    }
}

/// The Updates section of Settings.
pub(super) fn section(state: &State) -> El {
    let updates = &state.updates;
    let title = if updates.checking {
        "Checking…".to_string()
    } else if let Some(update) = &updates.found {
        format!("InterMux {} is available", update.version)
    } else if updates.failed {
        "Could not check for updates".into()
    } else if updates.last_check().is_some() {
        "InterMux is up to date".into()
    } else {
        format!("InterMux {}", updates.current())
    };
    let mut hint = checked_text(updates.last_check(), crate::updates::unix_now());
    if updates.failed && updates.found.is_some() {
        hint = format!("Could not check just now. {hint}");
    }
    if updates
        .found
        .as_ref()
        .is_some_and(|update| updates.skipped(update))
    {
        hint += ". You skipped this version.";
    }
    let mut actions = row().gap(8.0).flex_wrap();
    if let Some(update) = &updates.found {
        actions = actions
            .child(update_button(
                "settings-update-how",
                Button::Primary,
                update,
            ))
            .child(notes_button(
                "settings-update-notes",
                "What's new",
                Button::Quiet,
                update,
            ));
    }
    let ready = !updates.checking;
    actions = actions.child(button(
        "check-updates",
        "Check now",
        Button::Quiet,
        ready,
        |s| s.updates.check(),
    ));
    let status = col()
        .key("update-status")
        .w_full()
        .gap(12.0)
        .px(14.0)
        .py(14.0)
        .child(row().w_full().child(caption(&title, &hint, true)))
        .child(actions);
    let (on, beta) = (updates.checks_on_open(), updates.includes_beta());
    let items = vec![
        status,
        switch_row(
            "setting-check-updates",
            "Check for updates when InterMux opens",
            "Reads one public file on GitHub, at most once a day. It sends nothing about you or this computer.",
            on,
            true,
            move |s| s.updates.set_check_on_open(!on),
        ),
        switch_row(
            "setting-include-beta",
            "Include beta versions",
            "Betas arrive earlier and are tested less.",
            beta,
            true,
            move |s| s.updates.set_include_beta(!beta),
        ),
    ];
    section_block(
        "updates",
        "Updates",
        None,
        rows(panel().w_full().clip_rounded(7.0), items),
    )
}

// ---- demo scenes --------------------------------------------------------------------------

const SUMMARY: &str =
    "Update notices on Linux, Windows and Android, and fixes for moving running apps.";

pub(super) fn scene_notice(s: &mut State) {
    fixtures::dashboard(s);
    demo(&mut s.updates, "3.0.0-beta.3", SUMMARY);
}

fn scene_how(s: &mut State, platform: &'static str, method: &str) {
    scene_notice(s);
    s.updates.platform = platform;
    s.updates.method = method.into();
    s.dialog = s.updates.found.clone().map(Dialog::Update);
}

pub(super) fn scene_dialog(s: &mut State) {
    scene_how(s, "linux", "script");
}

pub(super) fn scene_dialog_package(s: &mut State) {
    scene_how(s, "linux", "deb");
}

pub(super) fn scene_dialog_windows(s: &mut State) {
    scene_how(s, "windows", "script");
}

pub(super) fn scene_dialog_portable(s: &mut State) {
    scene_how(s, "windows", "portable");
}

pub(super) fn scene_settings(s: &mut State) {
    settings::scene_linux(s);
    demo(&mut s.updates, "3.0.0-beta.3", SUMMARY);
}

pub(super) fn scene_settings_current(s: &mut State) {
    settings::scene_linux(s);
    demo(&mut s.updates, "3.0.0-beta.2.1", SUMMARY);
}

pub(super) fn scene_settings_failed(s: &mut State) {
    scene_settings_current(s);
    s.updates.failed = true;
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    fn runtime(scene: fn(&mut State), width: f32) -> Runtime<State> {
        let mut state = State::default();
        scene(&mut state);
        let mut runtime = Runtime::new(
            state,
            super::super::view,
            (width, 900.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        runtime.frame(2.0 / 60.0);
        runtime
    }

    /// Clicks an element as a user would: after scrolling it into the window with the wheel.
    fn click(runtime: &mut Runtime<State>, key: &str) {
        let place = |runtime: &Runtime<State>| {
            runtime
                .find(key)
                .unwrap_or_else(|| panic!("no element {key}"))
        };
        for _ in 0..40 {
            if place(runtime).1 < 880.0 {
                break;
            }
            runtime.wheel(800.0, 500.0, -120.0);
            for _ in 0..30 {
                runtime.frame(1.0 / 60.0);
            }
        }
        let (x, y) = place(runtime);
        assert!(y < 880.0, "{key} cannot be scrolled into the window: {y}");
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.frame(1.0 / 60.0);
        runtime.pointer_up(x, y);
        runtime.frame(1.0 / 60.0);
    }

    fn shows(runtime: &Runtime<State>, words: &str) -> bool {
        let found = |e: &_| format!("{e:?}").contains(words);
        runtime
            .elements()
            .iter()
            .any(|e| found(&(&e.label, &e.text)))
    }

    #[test]
    fn the_notice_opens_the_dialog_and_the_release_page() {
        for width in [1240.0, 660.0] {
            let mut runtime = runtime(scene_notice, width);
            assert!(shows(&runtime, "InterMux 3.0.0-beta.3 is available."));
            click(&mut runtime, "update-notes");
            click(&mut runtime, "update-how");
            assert!(matches!(runtime.state.dialog, Some(Dialog::Update(_))));
            click(&mut runtime, "update-page");
            let page = "https://github.com/Rishi-Bhati/intermux/releases/tag/v3.0.0-beta.3";
            assert_eq!(runtime.take_url_requests(), [page, page]);
            click(&mut runtime, "dialog-cancel");
            assert!(runtime.state.dialog.is_none());
        }
    }

    #[test]
    fn a_skipped_version_leaves_the_bar_but_not_settings() {
        let mut runtime = runtime(scene_notice, 1240.0);
        click(&mut runtime, "update-skip");
        assert!(runtime.find("update-notice").is_none());
        click(&mut runtime, "nav-settings");
        assert!(shows(&runtime, "InterMux 3.0.0-beta.3 is available"));
        assert!(shows(&runtime, "You skipped this version."));
    }

    #[test]
    fn a_message_about_routes_comes_before_the_notice() {
        let runtime = runtime(
            |s| {
                scene_notice(s);
                s.status = Some(("Route failed".into(), true));
            },
            1240.0,
        );
        assert!(runtime.find("update-notice").is_none());
        assert!(shows(&runtime, "Route failed"));
    }

    #[test]
    fn the_dialog_shows_the_command_for_each_install() {
        for (scene, command) in [
            (
                scene_dialog as fn(&mut State),
                Some("install.sh | sh -s -- --version 3.0.0-beta.3"),
            ),
            (
                scene_dialog_package,
                Some("sudo apt install --only-upgrade intermux"),
            ),
            (
                scene_dialog_windows,
                Some("install.ps1))) -Version 3.0.0-beta.3"),
            ),
            (scene_dialog_portable, None),
        ] {
            let mut runtime = runtime(scene, 1240.0);
            assert_eq!(runtime.find("update-copy").is_some(), command.is_some());
            if let Some(command) = command {
                assert!(shows(&runtime, command), "{command}");
                click(&mut runtime, "update-copy");
                assert!(runtime.state.updates.copied);
            }
        }
    }

    #[test]
    fn settings_show_the_state_and_flip_the_switches() {
        let mut runtime = runtime(scene_settings, 1240.0);
        assert!(shows(&runtime, "InterMux 3.0.0-beta.3 is available"));
        assert!(shows(&runtime, "Last checked 5 min ago"));
        click(&mut runtime, "setting-include-beta");
        assert!(!runtime.state.updates.includes_beta());
        assert!(shows(&runtime, "InterMux is up to date"));
        click(&mut runtime, "setting-check-updates");
        assert!(!runtime.state.updates.checks_on_open());
        assert!(shows(
            &narrow_page(scene_settings_failed),
            "Could not check for updates"
        ));
        assert!(shows(
            &narrow_page(settings::scene_loading),
            "Not checked yet"
        ));
    }

    fn narrow_page(scene: fn(&mut State)) -> Runtime<State> {
        runtime(scene, 900.0)
    }

    #[test]
    fn last_checked_reads_naturally() {
        assert_eq!(checked_text(None, 100), "Not checked yet");
        assert_eq!(checked_text(Some(100), 110), "Last checked just now");
        assert_eq!(checked_text(Some(100), 90_100), "Last checked 1 day ago");
    }
}

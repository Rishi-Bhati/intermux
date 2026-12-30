//! The newsletter card on the Routes page and its section in Settings, built from the same
//! panels, fields and buttons as the rest of the window. The rules are in `crate::newsletter`.

use super::*;
use crate::model::ConfirmAction;
use crate::newsletter::{self, Stage};

const EMAIL: &str = "newsletter-email";
const NAME: &str = "newsletter-name";

pub(super) fn is_field(key: &str) -> bool {
    key == EMAIL || key == NAME
}

fn email_box(state: &State) -> El {
    text_box(
        EMAIL,
        "Email",
        "you@example.com",
        &state.newsletter.email,
        |s| &mut s.newsletter.email,
    )
    .on_submit(|s: &mut State, _| s.newsletter_subscribe())
}

fn name_box(state: &State) -> El {
    text_box(
        NAME,
        "Name (optional)",
        "Name (optional)",
        &state.newsletter.name,
        |s| &mut s.newsletter.name,
    )
    .on_submit(|s: &mut State, _| s.newsletter_subscribe())
}

fn subscribe_button(state: &State) -> El {
    let label = if state.newsletter.sending {
        "Subscribing…"
    } else {
        "Subscribe"
    };
    button(
        "newsletter-subscribe",
        label,
        Button::Primary,
        state.newsletter_can_subscribe(),
        State::newsletter_subscribe,
    )
}

/// A text link in the size of a hint.
fn link(key: &str, label: &str, url: &'static str) -> El {
    pressable(
        row()
            .key(key.to_string())
            .child(copy(label, 12.0, 600.0, FOCUS)),
        label,
        true,
    )
    .role("link")
    .on_press_tx(move |s: &mut State, tx| {
        tx.instant();
        s.open_page(url);
    })
}

/// How an address is used, beside every form.
fn promise() -> El {
    row()
        .gap(6.0)
        .flex_wrap()
        .center_y()
        .child(copy("Used only for this list.", 12.0, 450.0, FAINT))
        .child(link(
            "newsletter-privacy",
            "Privacy",
            newsletter::PRIVACY_URL,
        ))
}

fn problem(state: &State) -> Option<El> {
    let error = state.newsletter.error.clone()?;
    Some(copy(error, 13.0, 550.0, AMBER).role("alert").wrap())
}

/// The one-time card above the networks. It never takes focus or covers anything.
pub(super) fn card(state: &State) -> El {
    let idle = !state.newsletter.sending;
    let fields = if state.narrow {
        col()
            .w_full()
            .gap(8.0)
            .child(email_box(state))
            .child(name_box(state))
    } else {
        el().equal_columns(2)
            .w_full()
            .gap(8.0)
            .child(email_box(state))
            .child(name_box(state))
    };
    let answers = row()
        .gap(8.0)
        .flex_wrap()
        .child(button(
            "newsletter-never",
            "Don't ask again",
            Button::Quiet,
            idle,
            State::newsletter_never,
        ))
        .child(button(
            "newsletter-later",
            "Maybe later",
            Button::Quiet,
            idle,
            State::newsletter_later,
        ))
        .child(subscribe_button(state));
    let mut card = panel()
        .key("newsletter-card")
        .w_full()
        .padding(15.0)
        .gap(12.0)
        .label("Newsletter")
        .child(
            col()
                .gap(4.0)
                .child(copy("Hear about new versions", 16.0, 700.0, TEXT).role("heading"))
                .child(
                    copy(
                        "A few emails a year, when InterMux has something new. Unsubscribe any time.",
                        13.0,
                        450.0,
                        MUTED,
                    )
                    .wrap(),
                ),
        )
        .child(fields);
    if let Some(problem) = problem(state) {
        card = card.child(problem);
    }
    card.child(if state.narrow {
        col().gap(12.0).child(answers).child(promise())
    } else {
        row()
            .w_full()
            .center_y()
            .gap(12.0)
            .child(promise())
            .child(spacer())
            .child(answers)
    })
}

/// About how high `settings_card` is with `inside` for its text.
pub(super) fn settings_height(state: &State, inside: f32) -> f32 {
    let form = state.newsletter.stage == Stage::Off || state.newsletter.again;
    let text = 16.0 * (76.0 * 5.9 / inside).ceil();
    if form { 257.0 + text } else { 127.0 + text }
}

/// The Newsletter panel in Settings: the form, or where the sign-up stands.
pub(super) fn settings_card(state: &State) -> El {
    let stage = state.newsletter.stage;
    let (word, color, detail) = if state.newsletter.unsubscribing {
        (
            "Unsubscribing",
            AMBER,
            "InterMux will unsubscribe you when it can reach the server.",
        )
    } else {
        match stage {
            Stage::Off => (
                "Off",
                FAINT,
                "A few emails a year, when InterMux has something new. Unsubscribe any time.",
            ),
            Stage::Queued => (
                "Waiting",
                AMBER,
                "InterMux will finish signing you up when it can reach the server.",
            ),
            Stage::Browser => ("One more step", AMBER, "Finish signing up in your browser."),
            Stage::Confirm => (
                "Confirm by email",
                AMBER,
                "Open the email we sent you and confirm. If you don't, you won't be signed up.",
            ),
            Stage::Subscribed if state.newsletter.has_token => (
                "On",
                GREEN,
                "You get InterMux news by email. You can unsubscribe here any time.",
            ),
            Stage::Subscribed => (
                "On",
                GREEN,
                "To change what you get or to unsubscribe, use the link in any of our emails.",
            ),
        }
    };
    let mut card = panel()
        .w_full()
        .padding(15.0)
        .gap(13.0)
        .child(
            row()
                .gap(9.0)
                .center_y()
                .child(
                    copy("News by email", 16.0, 700.0, TEXT)
                        .grow(1.0)
                        .min_w(0.0)
                        .wrap(),
                )
                .child(settings::status_pill(word, color)),
        )
        .child(rule())
        .child(copy(detail, 12.5, 450.0, MUTED).wrap());
    if stage == Stage::Off || state.newsletter.again {
        card = card.child(email_box(state)).child(name_box(state));
        if let Some(problem) = problem(state) {
            card = card.child(problem);
        }
        let mut actions = row().gap(8.0).flex_wrap().child(subscribe_button(state));
        if state.newsletter.again {
            actions = actions.child(button(
                "newsletter-back",
                "Cancel",
                Button::Quiet,
                !state.newsletter.sending,
                |s| {
                    s.newsletter.again = false;
                    s.newsletter.error = None;
                },
            ));
        }
        return card.child(actions).child(promise());
    }
    let cancelling = state.newsletter.cancelling;
    let another = || {
        button_tx(
            "newsletter-again",
            "Use another address",
            Button::Quiet,
            !cancelling,
            |s, tx| {
                s.newsletter.again = true;
                tx.focus(EMAIL, true);
            },
        )
    };
    let cancel = || {
        button(
            "newsletter-cancel",
            if cancelling {
                "Cancelling…"
            } else {
                "Cancel sign-up"
            },
            Button::Quiet,
            !cancelling,
            State::newsletter_cancel,
        )
    };
    let unsubscribing = state.newsletter.unsubscribing;
    card.child(if unsubscribing {
        row()
            .gap(8.0)
            .flex_wrap()
            .child(button(
                "newsletter-retry",
                if cancelling { "Trying…" } else { "Try again" },
                Button::Quiet,
                !cancelling,
                State::newsletter_cancel,
            ))
            .child(another())
    } else {
        match stage {
            Stage::Queued => row().child(cancel()),
            Stage::Browser => row()
                .gap(8.0)
                .flex_wrap()
                .child(button(
                    "newsletter-browser",
                    "Open sign-up page",
                    Button::Quiet,
                    !cancelling,
                    |s| {
                        let page = s.newsletter.sign_up_page.clone();
                        s.open_page(&page);
                    },
                ))
                .child(another())
                .child(cancel()),
            Stage::Confirm => row().gap(8.0).flex_wrap().child(another()).child(cancel()),
            Stage::Subscribed if state.newsletter.has_token => row().child(button(
                "newsletter-unsubscribe",
                if cancelling {
                    "Unsubscribing…"
                } else {
                    "Unsubscribe"
                },
                Button::Quiet,
                !cancelling,
                |s| {
                    s.confirm(
                        "Unsubscribe?",
                        "You'll stop getting InterMux news emails.".into(),
                        "Unsubscribe",
                        false,
                        ConfirmAction::UnsubscribeNewsletter,
                    );
                },
            )),
            Stage::Subscribed => row().child(button(
                "newsletter-manage",
                "How to unsubscribe",
                Button::Quiet,
                true,
                |s| s.open_page(&newsletter::manage_page()),
            )),
            _ => row().child(another()),
        }
    })
}

// ---- demo scenes --------------------------------------------------------------------------

pub(super) fn scene_settings(s: &mut State) {
    settings::scene_linux(s);
}

pub(super) fn scene_confirm(s: &mut State) {
    settings::scene_linux(s);
    s.newsletter.stage = Stage::Confirm;
}

pub(super) fn scene_browser(s: &mut State) {
    settings::scene_linux(s);
    s.newsletter.stage = Stage::Browser;
}

pub(super) fn scene_queued(s: &mut State) {
    settings::scene_linux(s);
    s.newsletter.stage = Stage::Queued;
}

pub(super) fn scene_subscribed(s: &mut State) {
    settings::scene_windows(s);
    s.newsletter.stage = Stage::Subscribed;
}

pub(super) fn scene_settings_six(s: &mut State) {
    settings::scene_linux_six_routes(s);
}

pub(super) fn scene_linux_subscribed_token(s: &mut State) {
    settings::scene_linux(s);
    s.newsletter.stage = Stage::Subscribed;
    s.newsletter.has_token = true;
}

pub(super) fn scene_linux_subscribed_notoken(s: &mut State) {
    settings::scene_linux(s);
    s.newsletter.stage = Stage::Subscribed;
    s.newsletter.has_token = false;
}

pub(super) fn scene_windows_settings(s: &mut State) {
    settings::scene_windows(s);
}

pub(super) fn scene_windows_subscribed_token(s: &mut State) {
    settings::scene_windows(s);
    s.newsletter.stage = Stage::Subscribed;
    s.newsletter.has_token = true;
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::newsletter::{Command, Intent};
    use rune::{Env, Runtime};
    use std::sync::mpsc;

    fn runtime_with(
        scene: &str,
        width: f32,
        edit: impl FnOnce(&mut State),
    ) -> (Runtime<State>, mpsc::Receiver<Command>) {
        let mut state = State::default();
        let (_, set) = SCENES
            .iter()
            .find(|(name, _)| *name == scene)
            .expect("scene");
        set(&mut state);
        state.demo = false;
        edit(&mut state);
        let (tx, sent) = mpsc::channel();
        state.newsletter_attach(tx);
        let env = Env {
            system_dark: true,
            scale: 1.0,
        };
        let mut runtime = Runtime::new(state, super::super::view, (width, 1600.0), env);
        runtime.on_key = Some(super::super::on_key);
        for frame in 0..3 {
            runtime.frame(f64::from(frame) / 60.0);
        }
        (runtime, sent)
    }

    fn runtime(scene: &str, width: f32) -> (Runtime<State>, mpsc::Receiver<Command>) {
        runtime_with(scene, width, |_| {})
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

    fn press(runtime: &mut Runtime<State>, key: Key) {
        runtime.key(KeyEvent {
            key,
            mods: rune::Mods::default(),
        });
        runtime.frame(1.0 / 60.0);
    }

    #[test]
    fn the_card_subscribes_with_enter() {
        let (mut runtime, sent) = runtime("newsletter", 1240.0);
        click(&mut runtime, "newsletter-subscribe");
        assert_eq!(sent.try_iter().count(), 0, "nothing to send yet");
        runtime.state.newsletter.email.text = "you@example.com".into();
        click(&mut runtime, EMAIL);
        press(&mut runtime, Key::Enter);
        assert_eq!(
            runtime.state.newsletter.intents.waiting(),
            Some(Intent::Subscribe {
                email: "you@example.com".into(),
                name: String::new()
            })
        );
        assert_eq!(sent.try_iter().collect::<Vec<_>>(), [Command::Act]);
    }

    #[test]
    fn typing_an_address_never_reaches_the_routes() {
        let (mut runtime, _sent) = runtime("newsletter", 1240.0);
        let app = crate::model::Selection::App(runtime.state.bindings()[1].key());
        runtime.state.selection = Some(app.clone());
        let (tx, requests) = mpsc::channel();
        runtime.state.attach(tx);
        for field in [EMAIL, NAME] {
            click(&mut runtime, field);
            for key in [
                Key::Delete,
                Key::Down,
                Key::Command('w'),
                Key::Command('r'),
                Key::Command('2'),
            ] {
                press(&mut runtime, key);
            }
        }
        assert_eq!(runtime.state.selection, Some(app));
        assert_eq!(requests.try_iter().count(), 0);
    }

    #[test]
    fn both_ways_out_take_one_click() {
        for (key, command) in [
            ("newsletter-later", Command::Later),
            ("newsletter-never", Command::Never),
        ] {
            let (mut runtime, sent) = runtime("newsletter", 1240.0);
            click(&mut runtime, key);
            assert_eq!(sent.try_iter().collect::<Vec<_>>(), [command]);
            assert!(runtime.find("newsletter-card").is_none());
            assert!(
                runtime
                    .a11y_json()
                    .contains("You can subscribe any time in Settings.")
            );
        }
    }

    #[test]
    fn the_card_fits_a_narrow_window() {
        let (runtime, _sent) = runtime("newsletter", 700.0);
        assert!(runtime.state.narrow);
        for key in [
            "newsletter-never",
            "newsletter-later",
            "newsletter-subscribe",
        ] {
            let (x, _) = runtime.find(key).expect("button");
            assert!(x < 660.0, "{key} at {x}");
        }
    }

    #[test]
    fn settings_offers_the_right_step_for_each_stage() {
        for (scene, shown, hidden) in [
            (
                "newsletter-settings",
                "newsletter-subscribe",
                "newsletter-again",
            ),
            ("newsletter-confirm", "newsletter-again", EMAIL),
            ("newsletter-confirm", "newsletter-cancel", EMAIL),
            ("newsletter-queued", "newsletter-cancel", EMAIL),
            ("newsletter-browser", "newsletter-browser", EMAIL),
            ("newsletter-browser", "newsletter-cancel", EMAIL),
            ("newsletter-subscribed", "newsletter-manage", EMAIL),
        ] {
            let (runtime, _sent) = runtime(scene, 1240.0);
            assert!(runtime.find(shown).is_some(), "{scene}: {shown}");
            assert!(runtime.find(hidden).is_none(), "{scene}: {hidden}");
        }
        // Subscribed with a token offers Unsubscribe behind the confirmation dialog.
        {
            let (mut runtime, sent) = runtime_with("newsletter-subscribed", 1240.0, |s| {
                s.newsletter.has_token = true
            });
            assert!(runtime.find("newsletter-unsubscribe").is_some());
            assert!(runtime.find("newsletter-manage").is_none());
            let a11y = runtime.a11y_json();
            assert!(
                a11y.contains("You get InterMux news by email. You can unsubscribe here any time.")
            );
            assert!(!a11y.contains("link in any of our emails"));
            click(&mut runtime, "newsletter-unsubscribe");
            assert!(runtime.state.dialog.is_some(), "asks for confirmation");
            assert_eq!(sent.try_iter().count(), 0);
            runtime.state.newsletter_cancel();
            assert_eq!(sent.try_iter().collect::<Vec<_>>(), [Command::Act]);
        }
        // Subscribed without a token keeps the email-link guidance and How to unsubscribe.
        {
            let (runtime, _sent) = runtime_with("newsletter-subscribed", 1240.0, |s| {
                s.newsletter.has_token = false
            });
            let a11y = runtime.a11y_json();
            assert!(a11y.contains("use the link in any of our emails"));
            assert!(runtime.find("newsletter-manage").is_some());
        }
        // Pending unsubscribe survives restart and shows Unsubscribing with Try again.
        {
            let (mut runtime, sent) = runtime_with("newsletter-subscribed", 1240.0, |s| {
                s.newsletter.unsubscribing = true;
            });
            assert!(runtime.a11y_json().contains("Unsubscribing"));
            assert!(runtime.find("newsletter-retry").is_some());
            click(&mut runtime, "newsletter-retry");
            assert_eq!(sent.try_iter().collect::<Vec<_>>(), [Command::Act]);
        }
        for scene in ["newsletter-queued", "newsletter-browser"] {
            let (mut runtime, sent) = runtime(scene, 1240.0);
            click(&mut runtime, "newsletter-cancel");
            assert_eq!(
                runtime.state.newsletter.intents.waiting(),
                Some(Intent::Cancel)
            );
            assert_eq!(sent.try_iter().collect::<Vec<_>>(), [Command::Act]);
            assert!(runtime.a11y_json().contains("Cancelling…"));
            assert!(
                runtime.find(EMAIL).is_none(),
                "{scene}: not off before the cancel has answered"
            );
        }
        let (mut runtime, _sent) = self::runtime("newsletter-confirm", 1240.0);
        click(&mut runtime, "newsletter-again");
        assert!(runtime.find(EMAIL).is_some());
        click(&mut runtime, "newsletter-back");
        assert!(runtime.find(EMAIL).is_none());
    }

    #[test]
    fn privacy_link_shows_address_when_browser_cannot_open() {
        let expected = format!(
            "Could not open your browser. Open this page yourself: {}",
            newsletter::PRIVACY_URL
        );
        for scene in ["newsletter", "newsletter-settings"] {
            let (mut runtime, _sent) = runtime_with(scene, 1240.0, |s| {
                s.newsletter.fail_open_url = true;
            });
            click(&mut runtime, "newsletter-privacy");
            assert_eq!(
                runtime.state.newsletter.opened_urls,
                [newsletter::PRIVACY_URL],
                "{scene}"
            );
            assert_eq!(
                runtime.state.status,
                Some((expected.clone(), true)),
                "{scene}"
            );
            assert!(
                runtime.a11y_json().contains(&expected),
                "{scene}: status bar must show the address"
            );
        }
    }
}

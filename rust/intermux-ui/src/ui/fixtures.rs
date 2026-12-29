use crate::model::{
    App, Binding, Dialog, DragSource, DragState, DropTarget, Interface, Offer, Page, Rate, Removed,
    Selection, Settings, Snapshot, State, Vpn, route_key,
};
use std::time::{Duration, Instant};

type Scene = (&'static str, fn(&mut State));

pub const SCENES: &[Scene] = &[
    // The PR #9 scenes, unchanged at rest.
    ("dashboard", dashboard),
    ("composer", composer),
    ("vpn", vpn),
    ("queue", queue),
    ("empty", empty),
    ("running-choice", running_choice),
    // The saved-route features in the same design.
    ("app-details", app_details),
    ("waiting", waiting),
    ("not-running", not_running),
    ("failed", failed),
    ("undo", undo),
    ("drag", drag),
    ("move-choice", move_choice),
    ("route-through", route_through),
    ("settings", settings),
    ("settings-linux", super::settings::scene_linux),
    ("settings-licences", super::settings::scene_licences),
    ("settings-empty", super::settings::scene_empty),
    ("settings-windows", super::settings::scene_windows),
    ("settings-loading", super::settings::scene_loading),
    ("windows", windows),
    ("newsletter", newsletter),
    ("newsletter-error", newsletter_error),
    ("newsletter-settings", super::newsletter::scene_settings),
    ("newsletter-confirm", super::newsletter::scene_confirm),
    ("newsletter-browser", super::newsletter::scene_browser),
    ("newsletter-queued", super::newsletter::scene_queued),
    ("newsletter-subscribed", super::newsletter::scene_subscribed),
    (
        "newsletter-settings-six",
        super::newsletter::scene_settings_six,
    ),
    (
        "newsletter-linux-subscribed-token",
        super::newsletter::scene_linux_subscribed_token,
    ),
    (
        "newsletter-linux-subscribed-notoken",
        super::newsletter::scene_linux_subscribed_notoken,
    ),
    (
        "newsletter-windows-settings",
        super::newsletter::scene_windows_settings,
    ),
    (
        "newsletter-windows-subscribed-token",
        super::newsletter::scene_windows_subscribed_token,
    ),
    ("update-notice", super::updates::scene_notice),
    ("update-dialog", super::updates::scene_dialog),
    (
        "update-dialog-package",
        super::updates::scene_dialog_package,
    ),
    (
        "update-dialog-windows",
        super::updates::scene_dialog_windows,
    ),
    (
        "update-dialog-portable",
        super::updates::scene_dialog_portable,
    ),
    ("update-settings", super::updates::scene_settings),
    (
        "update-settings-current",
        super::updates::scene_settings_current,
    ),
    (
        "update-settings-failed",
        super::updates::scene_settings_failed,
    ),
];

/// Drawn-in-code SVG tiles for the demo scenes (no third-party app logos in shipped binaries).
const DEMO_APPS: &[(&str, &str, &str, &str, &str)] = &[
    (
        "Firefox",
        "/usr/lib/firefox/firefox",
        "Web browser",
        "#D95D2B",
        "<path d=\"M23 18h20v6H30v6h11v6H30v12h-7z\" fill=\"#fff\"/>",
    ),
    (
        "qBittorrent",
        "/usr/bin/qbittorrent",
        "Download and manage torrents",
        "#2D72B8",
        "<path d=\"M32 16a15 15 0 1 0 0 30 15 15 0 0 0 0-30zm0 6.5a8.5 8.5 0 1 1 0 17 8.5 8.5 0 0 1 0-17z\" fill=\"#fff\"/><rect x=\"36\" y=\"36\" width=\"11\" height=\"6\" rx=\"3\" transform=\"rotate(45 36 36)\" fill=\"#fff\"/>",
    ),
    (
        "Zoom",
        "/opt/zoom/zoom",
        "Video meetings",
        "#2B6CB0",
        "<path d=\"M20 18h24v5.5L28 40h16v6H20v-5.5L36 24H20z\" fill=\"#fff\"/>",
    ),
    (
        "Visual Studio Code",
        "/usr/share/code/code",
        "Source code editor",
        "#1E78B4",
        "<path d=\"M44 22.5a11.5 11.5 0 1 0 0 19v-6.8a6 6 0 1 1 0-5.4z\" fill=\"#fff\"/>",
    ),
    (
        "Spotify",
        "/usr/bin/spotify",
        "Music and podcasts",
        "#1E9B55",
        "<path d=\"M41 21c-2.5-2.1-5.8-3.2-9.5-3.2-6 0-10.5 3.3-10.5 8.2 0 4.5 3.2 6.8 9.2 8.1 4.5 1 6 2 6 3.7 0 2-2.1 3.3-5.2 3.3-3.1 0-5.8-1.1-8.2-3.2l-3.4 4.6c2.8 2.5 6.8 3.9 11.5 3.9 6.8 0 11.4-3.5 11.4-8.8 0-4.7-3.1-7-9.2-8.4-4.5-1-6-1.9-6-3.5 0-1.6 1.6-2.7 4.4-2.7 2.4 0 4.5.7 6.3 2.1z\" fill=\"#fff\"/>",
    ),
    (
        "VLC",
        "/usr/bin/vlc",
        "Media player",
        "#CC6418",
        "<path d=\"M19 18h7.5l5.5 20.5L37.5 18H45L35.4 46h-6.8z\" fill=\"#fff\"/>",
    ),
    (
        "Steam",
        "/usr/bin/steam",
        "Games and downloads",
        "#2C4A70",
        "<path d=\"M45 31H32v5.8h6.7c-.8 2.7-3.3 4.3-6.6 4.3-5 0-8.6-3.7-8.6-9.1s3.6-9.1 8.5-9.1c3.2 0 5.6 1.4 6.9 3.6l5.6-3.2C42.2 19.2 37.7 17 31.9 17 23.1 17 16.8 23.2 16.8 32s6.3 15 15.1 15c8.4 0 13.7-5.5 13.7-14.2 0-.6 0-1.2-.1-1.8z\" fill=\"#fff\"/>",
    ),
];

fn demo_tile_svg(bg: &str, glyph: &str) -> String {
    format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 64 64\"><rect width=\"64\" height=\"64\" rx=\"14\" fill=\"{bg}\"/>{glyph}</svg>"
    )
}

pub(crate) fn load_demo_icons(state: &mut State, cache: &rune::ImageCache) {
    for &(_, path, _, bg, glyph) in DEMO_APPS {
        let svg = demo_tile_svg(bg, glyph);
        let image = cache.svg(svg.into_bytes(), 32.0, 2.0);
        let _ = image.wait();
        state.icons.insert(path.into(), image);
    }
}

fn rate(down: f64, up: f64) -> Option<Rate> {
    Some(Rate {
        down: Some(down),
        up: Some(up),
    })
}

pub(super) fn dashboard(s: &mut State) {
    s.demo = true;
    s.apps_loaded = true;
    s.apps_only = true;
    s.apps = DEMO_APPS
        .iter()
        .map(|&(name, path, description, _, _)| App {
            name: name.into(),
            path: path.into(),
            description: description.into(),
            bindable: true,
            recent: matches!(name, "Firefox" | "qBittorrent"),
            ..App::default()
        })
        .collect();
    let make_iface = |name: &str, kind: &str, ipv4: &str, down, up| Interface {
        name: name.into(),
        kind: kind.into(),
        state: "up".into(),
        bindable: true,
        ipv4: vec![ipv4.into()],
        rates: rate(down, up),
        namespace_rates: rate(down * 0.92, up * 0.85),
        has_namespace: true,
        ..Interface::default()
    };
    let mut ethernet = make_iface(
        "enp3s0",
        "ethernet",
        "192.168.0.24/24",
        8_420_000.0,
        740_000.0,
    );
    ethernet.dns = vec!["1.1.1.1".into()];
    let wifi = make_iface("wlan0", "wifi", "192.168.1.42/24", 2_170_000.0, 298_000.0);
    let usb = make_iface("usb0", "usb", "172.20.10.4/28", 682_000.0, 384_000.0);
    let binding = |iface: &str, index: usize, pid| Binding {
        iface: iface.into(),
        app: s.apps[index].path.clone(),
        name: s.apps[index].name.clone(),
        kind: "bound".into(),
        running: true,
        pids: vec![pid],
        log_path: Some(format!("/home/demo/.local/state/intermux/logs/{iface}.log")),
        ..Binding::default()
    };
    let mut firefox = binding("wlan0", 0, 48377);
    firefox.running_choice = "adopt".into();
    s.snapshot = Some(Snapshot {
        interfaces: vec![ethernet, wifi, usb],
        bindings: vec![
            binding("enp3s0", 1, 48211),
            firefox,
            binding("usb0", 2, 48502),
        ],
        daemon_connected: true,
        vpn_available: true,
        settings: Some(Settings::default()),
        ..Snapshot::default()
    });
    s.selection = Some(Selection::Interface("enp3s0".into()));
    s.histories.insert(
        "enp3s0".into(),
        [
            3.0, 3.7, 3.3, 4.0, 4.6, 4.3, 3.9, 4.9, 4.0, 4.6, 5.9, 5.2, 6.2, 5.1, 5.3, 4.1, 5.2,
            6.3, 7.7, 7.5, 8.2, 6.7, 6.9, 6.6, 6.3, 7.9, 6.8, 6.3, 7.2, 6.5, 6.6, 6.0, 6.8, 8.7,
            8.0, 7.9, 6.6, 7.6, 7.5, 7.2, 8.9, 8.42,
        ]
        .into_iter()
        .map(|value| value * 1_000_000.0)
        .collect(),
    );
    s.public_ips.insert("enp3s0".into(), "198.51.100.24".into());
}

fn composer(s: &mut State) {
    dashboard(s);
    s.compose(Some("wlan0".into()));
    s.composer.app = s.apps.first().cloned();
}

fn vpn(s: &mut State) {
    dashboard(s);
    s.page = Page::Vpn;
    s.vpn_loaded = true;
    s.vpns = vec![
        Vpn {
            name: "Work WireGuard".into(),
            uuid: "11111111-1111-1111-1111-111111111111".into(),
            kind: "wireguard".into(),
            active: true,
            device: Some("wg0".into()),
        },
        Vpn {
            name: "Travel VPN".into(),
            uuid: "22222222-2222-2222-2222-222222222222".into(),
            kind: "vpn".into(),
            active: false,
            device: None,
        },
    ];
}

fn queue(s: &mut State) {
    dashboard(s);
    for (app, iface) in [(3, "wlan0"), (4, "usb0")] {
        s.compose(Some(iface.into()));
        s.composer.app = Some(s.apps[app].clone());
        s.submit(false);
    }
}

fn running_choice(s: &mut State) {
    queue(s);
    if let Some(job) = s.jobs.first() {
        s.remember = true;
        s.dialog = Some(crate::model::Dialog::Running {
            id: job.id,
            count: 2,
        });
    }
}

fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

fn snapshot(s: &mut State) -> &mut Snapshot {
    s.snapshot
        .as_mut()
        .expect("the dashboard scene has a snapshot")
}

/// An app's Details: Remove route beside the PR #9 buttons, and its remembered choices.
fn app_details(s: &mut State) {
    dashboard(s);
    s.selection = Some(Selection::App(route_key("wlan0", DEMO_APPS[0].1)));
}

/// Wi-Fi "mist" is gone: Firefox waits for it, its traffic paused.
fn waiting(s: &mut State) {
    dashboard(s);
    let snap = snapshot(s);
    let wifi = &mut snap.interfaces[1];
    wifi.state = "down".into();
    wifi.ssid = Some("mist".into());
    wifi.title = Some("mist".into());
    wifi.waiting = true;
    wifi.rates = None;
    wifi.namespace_rates = None;
    let firefox = &mut snap.bindings[1];
    firefox.status = "waiting".into();
    firefox.network = Some("mist".into());
    s.histories.remove("wlan0");
    s.selection = Some(Selection::App(route_key("wlan0", DEMO_APPS[0].1)));
}

/// Saved routes whose apps are closed: Not running, with Start.
fn not_running(s: &mut State) {
    dashboard(s);
    let snap = snapshot(s);
    let mut spotify = Binding {
        iface: "wlan0".into(),
        app: DEMO_APPS[4].1.into(),
        name: DEMO_APPS[4].0.into(),
        kind: "bound".into(),
        status: "not_running".into(),
        saved: true,
        ..Binding::default()
    };
    spotify.running_choice = "close".into();
    snap.bindings.push(spotify);
    let zoom = &mut snap.bindings[2];
    zoom.running = false;
    zoom.pids.clear();
    zoom.status = "not_running".into();
    s.selection = Some(Selection::App(route_key("wlan0", DEMO_APPS[4].1)));
}

/// A route that could not be applied: Failed, with Retry on its row.
fn failed(s: &mut State) {
    dashboard(s);
    let zoom = &mut snapshot(s).bindings[2];
    zoom.running = false;
    zoom.pids.clear();
    zoom.status = "failed".into();
    zoom.error = Some("usb0 has no gateway".into());
    s.selection = Some(Selection::App(route_key("usb0", DEMO_APPS[2].1)));
}

/// A change that can be undone, in the status line.
fn undo(s: &mut State) {
    dashboard(s);
    s.offer = Some(Offer {
        text: "Firefox moved to Ethernet.".into(),
        undo: vec![(
            "move_app".into(),
            serde_json::json!({"iface": "enp3s0", "app": DEMO_APPS[0].1, "to": "wlan0"}),
        )],
        until: Instant::now() + Duration::from_secs(3600),
    });
}

/// Firefox dragged from its card onto USB tether.
fn drag(s: &mut State) {
    dashboard(s);
    s.drag = Some(DragState {
        source: DragSource::Route(route_key("wlan0", DEMO_APPS[0].1)),
        name: "Firefox".into(),
        at: [560.0, 420.0],
        active: true,
        target: Some(DropTarget::Lane("usb0".into())),
    });
}

/// A running app with no remembered choice, moved: Close and reopen or Move without restarting.
fn move_choice(s: &mut State) {
    dashboard(s);
    let key = route_key("enp3s0", DEMO_APPS[1].1);
    s.selection = Some(Selection::App(key.clone()));
    s.remember = true;
    s.dialog = Some(Dialog::MoveChoice {
        key,
        to: "wlan0".into(),
    });
}

/// An app dropped from the desktop outside the network cards.
fn route_through(s: &mut State) {
    dashboard(s);
    s.dialog = Some(Dialog::RouteThrough(s.apps[5].clone()));
}

/// Settings with saved routes and two recently removed routes.
fn settings(s: &mut State) {
    dashboard(s);
    s.page = Page::Settings;
    let now = unix_now();
    let snap = snapshot(s);
    snap.recently_removed = vec![
        Removed {
            app: DEMO_APPS[5].1.into(),
            name: DEMO_APPS[5].0.into(),
            iface: "wlan0".into(),
            network: Some("mist".into()),
            removed_at: now - 180.0,
        },
        Removed {
            app: DEMO_APPS[6].1.into(),
            name: DEMO_APPS[6].0.into(),
            iface: "enp3s0".into(),
            network: None,
            removed_at: now - 7_200.0,
        },
    ];
}

/// The same dashboard on Windows: no VPN page, Remove all routes here.
fn windows(s: &mut State) {
    dashboard(s);
    let snap = snapshot(s);
    snap.platform = "windows".into();
    snap.vpn_available = false;
}

/// The one-time newsletter card above the networks.
fn newsletter(s: &mut State) {
    dashboard(s);
    s.newsletter.card = true;
}

fn newsletter_error(s: &mut State) {
    newsletter(s);
    s.newsletter.email.text = "you@example".into();
    s.newsletter.error = Some("Check the email address.".into());
}

fn empty(s: &mut State) {
    s.demo = true;
    s.snapshot = Some(Snapshot::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::Input;
    use crate::model::{JobPhase, Request};
    use rune::{Env, Runtime};
    use serde_json::json;
    use std::sync::mpsc;

    fn runtime(state: State) -> Runtime<State> {
        let mut runtime = Runtime::new(
            state,
            super::super::view,
            (1240.0, 775.0),
            Env {
                system_dark: true,
                scale: 1.0,
            },
        );
        runtime.on_key = Some(super::super::on_key);
        runtime.frame(0.0);
        runtime.frame(1.0 / 60.0);
        runtime
    }

    /// The dashboard scene against a live (captured) bridge.
    fn live() -> (Runtime<State>, mpsc::Receiver<Input>) {
        let mut state = State::default();
        dashboard(&mut state);
        state.demo = false;
        let (send, requests) = mpsc::channel();
        state.attach(send);
        (runtime(state), requests)
    }

    fn requests_of(requests: &mpsc::Receiver<Input>) -> Vec<Request> {
        std::iter::from_fn(|| requests.try_recv().ok())
            .filter_map(|input| match input {
                Input::Request(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    fn press_key(runtime: &mut Runtime<State>, key: rune::Key) {
        runtime.key(rune::KeyEvent {
            key,
            mods: rune::Mods::default(),
        });
        runtime.frame(1.0 / 60.0);
    }

    #[test]
    fn every_scene_builds() {
        for (name, scene) in SCENES {
            let mut state = State::default();
            scene(&mut state);
            let mut runtime = runtime(state);
            runtime.frame(0.5);
            assert!(runtime.find("intermux").is_some(), "scene {name}");
        }
    }

    #[test]
    fn route_button_and_queue_actions_use_the_real_view() {
        let mut state = State::default();
        dashboard(&mut state);
        let mut runtime = runtime(state);
        click(&mut runtime, "route-app");
        assert!(matches!(runtime.state.page, Page::Compose));
        // Firefox is routed through Wi-Fi already; queue Visual Studio Code.
        click(&mut runtime, "choose-app-3");
        click(&mut runtime, "compose-interface-wlan0");
        click(&mut runtime, "queue-app");
        assert!(matches!(runtime.state.page, Page::Queue));
        assert_eq!(runtime.state.jobs[0].iface, "wlan0");
        click(&mut runtime, "start-queue");
        assert_eq!(runtime.state.jobs[0].outcome.as_deref(), Some("Started"));
    }

    #[test]
    fn route_now_stays_on_routes_with_the_new_app_selected() {
        let (mut runtime, requests) = live();
        click(&mut runtime, "iface:usb0");
        click(&mut runtime, "route-app");
        assert_eq!(runtime.state.composer.iface, "usb0");
        let vlc = runtime
            .state
            .apps
            .iter()
            .position(|a| a.name == "VLC")
            .unwrap();
        click(&mut runtime, &format!("choose-app-{vlc}"));
        click(&mut runtime, "start-app");
        assert_eq!(runtime.state.page, Page::Routes);
        let job = runtime.state.jobs.first().expect("on its way").clone();
        assert_eq!((job.iface.as_str(), job.phase), ("usb0", JobPhase::Queued));
        assert_eq!(runtime.state.selection, Some(Selection::App(job.key())));
        // It shows on its card at once, and goes out with the adds of the next second.
        assert!(runtime.find(&job.key()).is_some());
        runtime.update(|s, _| {
            s.flush_routes(Instant::now() + Duration::from_secs(2));
        });
        assert!(
            requests_of(&requests)
                .iter()
                .any(|r| r.op == "running_apps")
        );
    }

    #[test]
    fn remove_route_needs_no_confirmation_and_the_status_line_offers_undo() {
        let (mut runtime, requests) = live();
        click(&mut runtime, &route_key("wlan0", DEMO_APPS[0].1));
        click(&mut runtime, "remove-route");
        assert!(runtime.state.dialog.is_none());
        let remove = requests_of(&requests)
            .into_iter()
            .find(|r| r.op == "remove_route")
            .expect("remove sent");
        assert_eq!(
            remove.args,
            json!({"iface": "wlan0", "app": DEMO_APPS[0].1})
        );
        runtime.update(move |s, _| {
            s.receive(remove, Ok(json!({})));
        });
        runtime.frame(1.0 / 60.0);
        let text = runtime.a11y_json();
        assert!(text.contains("Removed the route for Firefox"), "{text}");
        click(&mut runtime, "undo");
        assert!(
            requests_of(&requests)
                .iter()
                .any(|r| r.op == "restore_route")
        );
    }

    #[test]
    fn ctrl_z_works_right_after_a_details_button() {
        let (mut runtime, requests) = live();
        let firefox = route_key("wlan0", DEMO_APPS[0].1);
        click(&mut runtime, &firefox);
        click(&mut runtime, "remove-route");
        let remove = requests_of(&requests)
            .into_iter()
            .find(|r| r.op == "remove_route")
            .unwrap();
        runtime.update(move |s, _| {
            s.receive(remove, Ok(json!({})));
            if let Some(snapshot) = s.snapshot.as_mut() {
                snapshot
                    .bindings
                    .retain(|b| b.key() != route_key("wlan0", DEMO_APPS[0].1));
            }
        });
        runtime.frame(1.0 / 60.0);
        runtime.frame(1.0 / 60.0);
        runtime.update(|_, tx| assert_eq!(tx.focused(), Some("iface:wlan0")));
        runtime.key(rune::KeyEvent {
            key: rune::Key::Command('z'),
            mods: rune::Mods {
                ctrl: true,
                ..rune::Mods::default()
            },
        });
        runtime.frame(1.0 / 60.0);
        assert!(
            requests_of(&requests)
                .iter()
                .any(|r| r.op == "restore_route")
        );
    }

    #[test]
    fn start_replaces_restart_for_a_saved_route_that_is_not_running() {
        let mut state = State::default();
        not_running(&mut state);
        state.demo = false;
        let (send, requests) = mpsc::channel();
        state.attach(send);
        let mut runtime = runtime(state);
        let text = runtime.a11y_json();
        assert!(text.contains("Spotify, Not running"), "{text}");
        click(&mut runtime, "restart-app");
        assert!(requests_of(&requests).iter().any(|r| r.op == "start_app"));
        // Double-click a row that is not running starts it (and never restarts a running one).
        let zoom = route_key("usb0", DEMO_APPS[2].1);
        let (x, y) = runtime.find(&zoom).unwrap();
        for _ in 0..2 {
            runtime.pointer_move(x, y);
            runtime.pointer_down(x, y);
            runtime.pointer_up(x, y);
        }
        runtime.frame(1.0 / 60.0);
        assert!(
            requests_of(&requests)
                .iter()
                .any(|r| r.op == "start_app" && r.args["iface"] == "usb0")
        );
    }

    #[test]
    fn a_waiting_card_says_so_in_amber_and_offers_restore_now() {
        let mut state = State::default();
        waiting(&mut state);
        state.demo = false;
        let (send, requests) = mpsc::channel();
        state.attach(send);
        let mut runtime = runtime(state);
        let text = runtime.a11y_json();
        assert!(text.contains("\"t\":\"Waiting for mist\""), "{text}");
        let key = route_key("wlan0", DEMO_APPS[0].1);
        click(&mut runtime, &format!("restore-now:{key}"));
        let sent = requests_of(&requests);
        let restore = sent
            .iter()
            .find(|r| r.op == "restore_now")
            .expect("restore_now");
        assert_eq!(restore.args, json!({"iface": "wlan0"}));
    }

    #[test]
    fn a_move_that_needs_a_restart_shows_close_and_reopen_on_the_row() {
        let (mut runtime, requests) = live();
        let firefox = route_key("wlan0", DEMO_APPS[0].1);
        let key = firefox.clone();
        runtime.update(move |s, _| s.move_route(&key, "enp3s0", "adopt", false));
        let mv = requests_of(&requests)
            .into_iter()
            .find(|r| r.op == "move_app")
            .unwrap();
        runtime.update(move |s, _| {
            s.receive(
                mv,
                Err(crate::model::Failure {
                    code: "needs_restart".into(),
                    message: "cannot move without restarting".into(),
                    ..Default::default()
                }),
            );
        });
        runtime.frame(1.0 / 60.0);
        let text = runtime.a11y_json();
        assert!(text.contains("Firefox must restart to move"), "{text}");
        click(&mut runtime, &format!("retry:{firefox}"));
        let again = requests_of(&requests)
            .into_iter()
            .find(|r| r.op == "move_app")
            .unwrap();
        assert_eq!(again.args["running_policy"], "close");
    }

    #[test]
    fn without_live_move_the_move_choice_offers_only_close_and_reopen() {
        let mut state = State::default();
        move_choice(&mut state);
        let mut runtime = runtime(state);
        assert!(runtime.find("move-adopt").is_some());
        runtime.update(|s, _| {
            for b in &mut s.snapshot.as_mut().unwrap().bindings {
                b.live_move = false;
            }
        });
        runtime.frame(1.0 / 60.0);
        assert!(runtime.find("move-adopt").is_none());
        assert!(runtime.find("move-close").is_some());
    }

    fn dialog_text(runtime: &Runtime<State>) -> String {
        runtime
            .elements()
            .iter()
            .filter_map(|e| e.text.clone())
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn the_move_dialogs_say_what_happens_to_open_connections() {
        for scene in [move_choice as fn(&mut State), running_choice] {
            let mut state = State::default();
            scene(&mut state);
            let mut runtime = runtime(state);
            let on = "ends its open connections, so it reconnects on the new network";
            let off = "keeps its open connections on the old network until they close";
            assert!(dialog_text(&runtime).contains(on), "on by default");
            runtime.update(|s, _| {
                s.snapshot
                    .as_mut()
                    .unwrap()
                    .settings
                    .as_mut()
                    .unwrap()
                    .reconnect_on_move = false
            });
            runtime.frame(1.0 / 60.0);
            let text = dialog_text(&runtime);
            assert!(text.contains(off) && !text.contains(on), "off: {text}");
        }
    }

    #[test]
    fn the_move_dialog_lists_other_networks_and_a_remembered_choice_moves_at_once() {
        let (mut runtime, requests) = live();
        click(&mut runtime, &route_key("wlan0", DEMO_APPS[0].1));
        click(&mut runtime, "move-app");
        assert!(matches!(runtime.state.dialog, Some(Dialog::Move(_))));
        assert!(runtime.find("move-to-wlan0").is_none());
        click(&mut runtime, "move-to-usb0");
        assert!(runtime.state.dialog.is_none());
        let moved = requests_of(&requests)
            .into_iter()
            .find(|r| r.op == "move_app")
            .expect("move sent");
        // Firefox remembers "move without restarting".
        assert_eq!(moved.args["running_policy"], "adopt");
        assert_eq!(moved.args["to"], "usb0");
    }

    fn drag_to(runtime: &mut Runtime<State>, from: (f32, f32), to: (f32, f32)) {
        let ((x, y), (tx, ty)) = (from, to);
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.frame(1.0 / 60.0);
        for step in 1..=6 {
            let t = step as f32 / 6.0;
            runtime.pointer_move(x + (tx - x) * t, y + (ty - y) * t);
            runtime.frame(1.0 / 60.0);
        }
    }

    #[test]
    fn dragging_an_app_onto_another_card_moves_it() {
        let (mut runtime, requests) = live();
        let firefox = route_key("wlan0", DEMO_APPS[0].1);
        let from = runtime.find(&firefox).unwrap();
        let to = runtime.find("iface:enp3s0").unwrap();
        drag_to(&mut runtime, (from.0 - 200.0, from.1), (to.0 - 200.0, to.1));
        let drag = runtime.state.drag.clone().expect("dragging");
        assert!(drag.active);
        assert_eq!(drag.target, Some(DropTarget::Lane("enp3s0".into())));
        assert!(runtime.find("drag-ghost").is_some());
        assert!(runtime.find("drop:default").is_some());
        assert_eq!(
            runtime.state.drop_hint(&DropTarget::Lane("enp3s0".into())),
            Some(("Drop to move Firefox here".into(), true))
        );
        runtime.pointer_up(to.0 - 200.0, to.1);
        runtime.frame(1.0 / 60.0);
        assert!(runtime.state.drag.is_none());
        assert!(
            runtime.find("drop:default").is_none(),
            "the zone shows only while dragging"
        );
        let moved = requests_of(&requests)
            .into_iter()
            .find(|r| r.op == "move_app")
            .expect("move sent");
        assert_eq!(moved.args["to"], "enp3s0");
        assert_eq!(moved.args["running_policy"], "adopt");
    }

    #[test]
    fn dropping_an_app_on_the_default_network_zone_removes_its_route() {
        let (mut runtime, requests) = live();
        let qbit = route_key("enp3s0", DEMO_APPS[1].1);
        let from = runtime.find(&qbit).unwrap();
        // The zone sits along the bottom of the window while a drag lasts.
        drag_to(
            &mut runtime,
            (from.0 - 200.0, from.1),
            (from.0 - 200.0, 740.0),
        );
        assert_eq!(
            runtime.state.drag.as_ref().unwrap().target,
            Some(DropTarget::Default)
        );
        runtime.pointer_up(from.0 - 200.0, 740.0);
        runtime.frame(1.0 / 60.0);
        assert!(
            requests_of(&requests)
                .iter()
                .any(|r| r.op == "remove_route")
        );
        assert!(runtime.state.dialog.is_none());
    }

    #[test]
    fn esc_cancels_a_drag() {
        let (mut runtime, requests) = live();
        let firefox = route_key("wlan0", DEMO_APPS[0].1);
        let from = runtime.find(&firefox).unwrap();
        let to = runtime.find("iface:enp3s0").unwrap();
        drag_to(&mut runtime, (from.0 - 200.0, from.1), (to.0 - 200.0, to.1));
        press_key(&mut runtime, rune::Key::Escape);
        runtime.pointer_up(to.0 - 200.0, to.1);
        runtime.frame(1.0 / 60.0);
        assert!(!requests_of(&requests).iter().any(|r| r.op == "move_app"));
    }

    #[test]
    fn route_through_routes_a_dropped_app_through_the_chosen_network() {
        let mut state = State::default();
        route_through(&mut state);
        let mut runtime = runtime(state);
        assert!(runtime.find("route-through-usb0").is_some());
        click(&mut runtime, "route-through-usb0");
        assert!(runtime.state.dialog.is_none());
        assert!(
            runtime
                .state
                .jobs
                .iter()
                .any(|j| j.iface == "usb0" && j.app.name == "VLC")
        );
    }

    #[test]
    fn force_quit_asks_first() {
        let (mut runtime, requests) = live();
        click(&mut runtime, &route_key("wlan0", DEMO_APPS[0].1));
        click(&mut runtime, "force-quit");
        assert!(matches!(runtime.state.dialog, Some(Dialog::Confirm { .. })));
        click(&mut runtime, "dialog-apply");
        assert!(requests_of(&requests).iter().any(|r| r.op == "kill_app"));
    }

    #[test]
    fn details_change_the_remembered_choices() {
        let (mut runtime, requests) = live();
        click(&mut runtime, &route_key("wlan0", DEMO_APPS[0].1));
        click(&mut runtime, "route-restore");
        click(&mut runtime, "choice-close");
        let sent = requests_of(&requests);
        let options: Vec<_> = sent
            .iter()
            .filter(|r| r.op == "set_route_options")
            .collect();
        assert_eq!(options[0].args["restore"], false);
        assert_eq!(options[1].args["running_choice"], "close");
    }

    #[test]
    fn settings_toggles_saved_route_options_and_restores_removed_routes() {
        let mut state = State::default();
        settings(&mut state);
        state.demo = false;
        let (send, requests) = mpsc::channel();
        state.attach(send);
        let mut runtime = runtime(state);
        click(&mut runtime, "setting-route-on-start");
        let sent = requests_of(&requests);
        let set = sent
            .iter()
            .find(|r| r.op == "set_settings")
            .expect("settings sent");
        assert_eq!(set.args, json!({"route_on_start": true}));
        // Settings lists Recently removed newest first; the bridges keep the newest last.
        let newest = runtime
            .state
            .snapshot
            .as_ref()
            .unwrap()
            .recently_removed
            .last()
            .unwrap()
            .app
            .clone();
        click(&mut runtime, "restore-removed-0");
        let sent = requests_of(&requests);
        let restore = sent
            .into_iter()
            .find(|r| r.op == "restore_route")
            .expect("restore sent");
        assert_eq!(restore.args["app"], newest.as_str());
        runtime.update(move |s, _| {
            s.receive(restore, Ok(json!({})));
        });
        runtime.frame(1.0 / 60.0);
        click(&mut runtime, "forget-removed-1");
        assert!(
            requests_of(&requests)
                .iter()
                .any(|r| r.op == "forget_route")
        );
    }

    #[test]
    fn vpn_navigation_and_settings_are_accessible_controls() {
        let mut state = State::default();
        dashboard(&mut state);
        let mut runtime = runtime(state);
        click(&mut runtime, "nav-vpn");
        assert!(matches!(runtime.state.page, Page::Vpn));
        click(&mut runtime, "nav-settings");
        click(&mut runtime, "reset-routes");
        assert!(matches!(
            runtime.state.dialog,
            Some(Dialog::Confirm {
                action: crate::model::ConfirmAction::Reset,
                ..
            })
        ));
        press_key(&mut runtime, rune::Key::Escape);
        assert!(runtime.state.dialog.is_none());
    }

    fn windows_runtime(needs_setup: bool) -> Runtime<State> {
        let mut state = State::default();
        windows(&mut state);
        state.demo = false;
        state.snapshot.as_mut().unwrap().engine.needs_setup = needs_setup;
        runtime(state)
    }

    #[test]
    fn windows_shows_one_setup_button_until_the_engine_is_installed() {
        let mut runtime = windows_runtime(true);
        let (send, requests) = mpsc::channel();
        runtime.state.attach(send);
        click(&mut runtime, "setup-engine");
        let crate::bridge::Input::Request(request) = requests.try_recv().unwrap() else {
            panic!("expected a request");
        };
        assert_eq!(request.op, "setup_engine");
    }

    #[test]
    fn windows_hides_the_vpn_page_and_the_passwordless_switch() {
        let mut runtime = windows_runtime(false);
        assert!(runtime.find("nav-vpn").is_none());
        click(&mut runtime, "nav-settings");
        assert!(runtime.find("change-passwordless").is_none());
        assert!(runtime.find("save-report").is_some());
    }

    #[test]
    fn windows_says_remove_all_routes_and_lets_dns_and_limits_change() {
        let mut state = State::default();
        windows(&mut state);
        for iface in &mut state.snapshot.as_mut().unwrap().interfaces {
            iface.has_namespace = false;
            iface.can_set_dns = Some(true);
            iface.can_set_limit = Some(true);
        }
        let runtime = runtime(state);
        let text = runtime.a11y_json();
        assert!(text.contains("Remove all routes here"), "{text}");
        assert!(!text.contains("Remove namespace"));
        assert!(runtime.find("interface-dns").is_some());
        assert!(!runtime.state.interfaces()[0].has_namespace);
        assert!(runtime.state.interfaces()[0].dns_editable());
    }

    #[test]
    fn queue_keeps_order_and_failed_items_after_an_already_running_choice() {
        let mut state = State::default();
        queue(&mut state);
        state.demo = false;
        let (send, requests) = mpsc::channel();
        state.attach(send);
        let ids = state.queue_pending();
        let app = state.jobs[0].app.path.clone();
        state.start_queue(&ids, Instant::now());
        state.flush_routes(Instant::now());
        let crate::bridge::Input::Request(check) = requests.try_recv().unwrap() else {
            panic!("expected a request");
        };
        assert_eq!(check.op, "running_apps");
        state.receive(check, Ok(json!({(app.clone()): 1})));
        assert!(matches!(state.dialog, Some(Dialog::Running { id, count: 1 }) if id == ids[0]));
        state.running_choice(ids[0], Some("adopt"));
        let crate::bridge::Input::Request(batch) = requests.try_recv().unwrap() else {
            panic!("expected a request");
        };
        // An old peer (no saved routes) gets the old adopt op.
        state.snapshot.as_mut().unwrap().settings = None;
        assert_eq!(batch.args["ops"][0]["running_policy"], "adopt");
        assert_eq!(batch.args["ops"][0]["app"], app);
        assert_eq!(batch.args["ops"][1]["op"], "bind");
        state.receive(
            batch,
            Ok(json!([
                {"ok": true, "data": {}},
                {"ok": false, "error": {"code": "failed", "message": "Interface disappeared"}}
            ])),
        );
        assert_eq!(
            state.jobs[0].outcome.as_deref(),
            Some("Moved without restarting")
        );
        assert_eq!(
            state.jobs[1].error.as_deref(),
            Some("Interface disappeared")
        );
        assert_eq!(state.jobs[1].outcome, None);
    }

    #[test]
    fn status_message_keeps_route_controls_in_place() {
        let mut state = State::default();
        dashboard(&mut state);
        let mut runtime = runtime(state);
        let route = runtime.find("iface:wlan0").expect("Wi-Fi row");
        runtime.update(|state, _| {
            state.status = Some(("The route was updated.".into(), false));
        });
        runtime.frame(1.0 / 60.0);
        assert!(runtime.find("dismiss-status").is_some());
        assert_eq!(runtime.find("iface:wlan0"), Some(route));
    }

    #[test]
    fn refresh_runs_a_force_scan_after_an_inflight_snapshot_finishes() {
        let mut state = State::default();
        let (send, requests) = mpsc::channel();
        state.attach(send);
        state.request("snapshot", json!({}));
        let Input::Request(inflight) = requests.try_recv().unwrap() else {
            panic!("expected periodic snapshot");
        };
        for _ in 0..2 {
            state.request("snapshot", json!({"force": true}));
        }
        assert!(requests.try_recv().is_err());
        state.receive(inflight, Ok(json!({})));
        let Input::Request(forced) = requests.try_recv().unwrap() else {
            panic!("expected forced snapshot");
        };
        assert_eq!(forced.op, "snapshot");
        assert_eq!(forced.args, json!({"force": true}));
        state.receive(forced, Ok(json!({})));
        assert!(requests.try_recv().is_err());
    }

    #[test]
    fn repeated_snapshot_skips_the_redraw_and_a_new_value_requests_one() {
        let mut state = State::default();
        let (send, requests) = mpsc::channel();
        state.attach(send);
        let reply = |state: &mut State, value: serde_json::Value| {
            state.request("snapshot", json!({}));
            let Input::Request(request) = requests.try_recv().unwrap() else {
                panic!("expected snapshot request");
            };
            state.receive(request, Ok(value))
        };
        let idle = json!({"interfaces": [{"name": "eth0", "state": "up", "rates": {"down": 0.0}}]});
        assert!(reply(&mut state, idle.clone()));
        // The chart keeps 42 samples, so an idle link stops changing once its history is full.
        for _ in 0..41 {
            reply(&mut state, idle.clone());
        }
        assert!(!reply(&mut state, idle.clone()));
        let busy =
            json!({"interfaces": [{"name": "eth0", "state": "up", "rates": {"down": 4096.0}}]});
        assert!(reply(&mut state, busy));
        assert!(reply(
            &mut state,
            json!({"bogus": "not a snapshot", "interfaces": 3})
        ));
    }

    fn click(runtime: &mut Runtime<State>, key: &str) {
        let (x, y) = runtime
            .find(key)
            .unwrap_or_else(|| panic!("no element {key}"));
        assert!(
            runtime.element_at(x, y).is_some(),
            "{key} is offscreen at {x},{y}"
        );
        runtime.pointer_move(x, y);
        runtime.pointer_down(x, y);
        runtime.frame(1.0 / 60.0);
        runtime.pointer_up(x, y);
        runtime.frame(1.0 / 60.0);
    }

    #[test]
    fn demo_icons_are_drawn_in_code_with_no_third_party_png_assets() {
        let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let banned_dir = concat!("demo", "-icons");
        assert!(
            !manifest.join("assets").join(banned_dir).exists(),
            "assets/{banned_dir} must not exist"
        );
        let banned_exts = [
            concat!(".p", "ng\""),
            concat!(".j", "pg\""),
            concat!(".jp", "eg\""),
            concat!(".we", "bp\""),
            concat!(".g", "if\""),
        ];
        fn scan_dir(dir: &std::path::Path, banned_dir: &str, banned_exts: &[&str]) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    scan_dir(&path, banned_dir, banned_exts);
                    continue;
                }
                if path.extension().and_then(|e| e.to_str()) != Some("rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).unwrap();
                assert!(
                    !text.contains(banned_dir),
                    "{} references {banned_dir}",
                    path.display()
                );
                for ext in banned_exts {
                    assert!(
                        !(text.contains("include_bytes!") && text.contains(ext)),
                        "{} embeds a raster image ({ext})",
                        path.display()
                    );
                }
            }
        }
        scan_dir(&manifest.join("src"), banned_dir, &banned_exts);

        let mut state = State::default();
        let cache = rune::ImageCache::new(std::sync::Arc::new(|| {}));
        load_demo_icons(&mut state, &cache);
        assert_eq!(state.icons.len(), DEMO_APPS.len());
        for &(_, path, _, _, _) in DEMO_APPS {
            let img = state.icons.get(path).expect("demo icon present");
            assert!(img.is_ready(), "demo icon {path} ready");
        }
    }
}

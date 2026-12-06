use crate::model::{
    Anchor, App, Binding, JobPhase, DragSource, DragState, DropTarget, Interface, Offer, Page, Popover, Rate,
    Removed, RouteOptions, Selection, Settings, Snapshot, State, Vpn, route_key,
};
use std::time::{Duration, Instant};

type Scene = (&'static str, fn(&mut State));

pub const SCENES: &[Scene] = &[
    ("dashboard", dashboard),
    ("add-app", add_app),
    ("drag", drag),
    ("move-choice", move_choice),
    ("app-menu", app_menu),
    ("running-choice", running_choice),
    ("settings", settings),
    ("old-peer", old_peer),
    ("vpn", vpn),
    ("empty", empty),
];

const DEMO_APPS: &[(&str, &str, &str, &[u8])] = &[
    (
        "Firefox",
        "/usr/lib/firefox/firefox",
        "Web browser",
        include_bytes!("../../assets/demo-icons/firefox.png"),
    ),
    (
        "qBittorrent",
        "/usr/bin/qbittorrent",
        "Download and manage torrents",
        include_bytes!("../../assets/demo-icons/qbittorrent.png"),
    ),
    (
        "Zoom",
        "/opt/zoom/zoom",
        "Video meetings",
        include_bytes!("../../assets/demo-icons/zoom.png"),
    ),
    (
        "Visual Studio Code",
        "/usr/share/code/code",
        "Source code editor",
        include_bytes!("../../assets/demo-icons/code.png"),
    ),
    (
        "Spotify",
        "/usr/bin/spotify",
        "Music and podcasts",
        include_bytes!("../../assets/demo-icons/spotify.png"),
    ),
    (
        "VLC",
        "/usr/bin/vlc",
        "Media player",
        include_bytes!("../../assets/demo-icons/vlc.png"),
    ),
    (
        "Steam",
        "/usr/bin/steam",
        "Games and downloads",
        include_bytes!("../../assets/demo-icons/steam.png"),
    ),
];

pub(crate) fn load_demo_icons(state: &mut State, cache: &rune::ImageCache) {
    for &(_, path, _, bytes) in DEMO_APPS {
        let image = cache.load(bytes);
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

fn unix_now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64())
}

/// Routed, not running, a waiting lane, a failed route with Retry, an add in progress and an
/// Undo notice.
fn dashboard(s: &mut State) {
    s.demo = true;
    s.apps_loaded = true;
    s.apps_only = true;
    s.details_open = true;
    s.apps = DEMO_APPS
        .iter()
        .map(|&(name, path, description, _)| App {
            name: name.into(),
            path: path.into(),
            description: description.into(),
            bindable: true,
            recent: matches!(name, "Firefox" | "qBittorrent" | "Spotify"),
            recent_iface: match name {
                "Firefox" => Some("wlan0".into()),
                "Spotify" => Some("enp3s0".into()),
                _ => None,
            },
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
        can_set_dns: Some(true),
        can_set_limit: Some(true),
        can_check_ip: Some(true),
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
    ethernet.gateway = Some("192.168.0.1".into());
    let mut wifi = make_iface("wlan0", "wifi", "192.168.1.42/24", 2_170_000.0, 298_000.0);
    wifi.ssid = Some("gnx64".into());
    wifi.title = Some("gnx64".into());
    let mut away = make_iface("wlan1", "wifi", "", 0.0, 0.0);
    away.state = "missing".into();
    away.ipv4.clear();
    away.rates = None;
    away.ssid = Some("mist".into());
    away.title = Some("mist".into());
    away.waiting = true;
    let usb = make_iface("usb0", "usb", "172.20.10.4/28", 682_000.0, 384_000.0);
    let app = |index: usize| (DEMO_APPS[index].1.to_string(), DEMO_APPS[index].0.to_string());
    let binding = |iface: &str, index: usize, status: &str, pid: Option<u32>| {
        let (path, name) = app(index);
        Binding {
            iface: iface.into(),
            app: path,
            name,
            kind: "bound".into(),
            running: pid.is_some(),
            pids: pid.into_iter().collect(),
            log_path: Some(format!("/home/demo/.local/state/intermux/logs/{iface}.log")),
            status: status.into(),
            saved: true,
            ..Binding::default()
        }
    };
    let mut firefox = binding("wlan0", 0, "routed", Some(48377));
    firefox.running_choice = "adopt".into();
    firefox.network = Some("gnx64".into());
    let mut zoom = binding("wlan1", 2, "waiting", None);
    zoom.network = Some("mist".into());
    let mut code = binding("usb0", 3, "failed", None);
    code.error = Some("usb0 has no default gateway".into());
    let mut spotify = binding("wlan0", 4, "not_running", None);
    spotify.restore = false;
    s.snapshot = Some(Snapshot {
        interfaces: vec![ethernet, wifi, away, usb],
        bindings: vec![
            binding("enp3s0", 1, "routed", Some(48211)),
            firefox,
            spotify,
            zoom,
            code,
        ],
        daemon_connected: true,
        vpn_available: true,
        settings: Some(Settings::default()),
        recently_removed: vec![
            Removed {
                app: DEMO_APPS[6].1.into(),
                name: "Steam".into(),
                iface: "enp3s0".into(),
                network: None,
                removed_at: unix_now() - 240.0,
            },
            Removed {
                app: DEMO_APPS[5].1.into(),
                name: "VLC".into(),
                iface: "wlan0".into(),
                network: Some("gnx64".into()),
                removed_at: unix_now() - 7300.0,
            },
        ],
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
    s.histories.insert(
        "wlan0".into(),
        (0..42)
            .map(|i| (1.2 + ((i as f64) * 0.7).sin().abs() * 1.4) * 1_000_000.0)
            .collect(),
    );
    s.public_ips.insert("enp3s0".into(), "198.51.100.24".into());
    // An add on its way: VLC through the USB tether.
    let _ = s.route_app(
        App {
            name: "VLC".into(),
            path: DEMO_APPS[5].1.into(),
            bindable: true,
            ..App::default()
        },
        "usb0",
        RouteOptions::default(),
        Instant::now(),
    );
    // Hold it at "Starting…": demo mode answers a sent batch at once.
    for job in &mut s.jobs {
        job.phase = JobPhase::Sending;
    }
    s.selection = Some(Selection::Interface("enp3s0".into()));
    s.offer = Some(Offer {
        text: "mist is back. Zoom is routed through it again.".into(),
        undo: vec![(
            "remove_route".into(),
            serde_json::json!({"iface": "wlan1", "app": DEMO_APPS[2].1}),
        )],
        until: Instant::now() + Duration::from_secs(3600),
    });
}

fn add_app(s: &mut State) {
    dashboard(s);
    s.offer = None;
    s.open_picker("enp3s0", "add:enp3s0".into());
    if let Some(picker) = s.picker.as_mut() {
        picker.chosen = Some(DEMO_APPS[5].1.into());
    }
}

fn drag(s: &mut State) {
    dashboard(s);
    s.offer = None;
    s.drag = Some(DragState {
        source: DragSource::Route(route_key("wlan0", DEMO_APPS[0].1)),
        name: "Firefox".into(),
        at: [560.0, 262.0],
        active: true,
        target: Some(DropTarget::Lane("enp3s0".into())),
    });
}

fn move_choice(s: &mut State) {
    dashboard(s);
    s.offer = None;
    let key = route_key("enp3s0", DEMO_APPS[1].1);
    s.remember = true;
    s.popover = Some(Popover::MoveChoice {
        key,
        to: "wlan0".into(),
        anchor: Anchor::Point(640.0, 330.0),
    });
}

fn app_menu(s: &mut State) {
    dashboard(s);
    s.offer = None;
    let key = route_key("wlan0", DEMO_APPS[0].1);
    s.selection = Some(Selection::App(key.clone()));
    s.popover = Some(Popover::AppMenu {
        key: key.clone(),
        anchor: Anchor::Key(format!("more:{key}")),
    });
}

fn running_choice(s: &mut State) {
    dashboard(s);
    s.offer = None;
    s.jobs.clear();
    let _ = s.route_app(
        App {
            name: "Firefox".into(),
            path: "/usr/lib/firefox/firefox-esr".into(),
            bindable: true,
            ..App::default()
        },
        "enp3s0",
        RouteOptions::default(),
        Instant::now(),
    );
    if let Some(job) = s.jobs.first() {
        s.remember = true;
        s.dialog = Some(crate::model::Dialog::Running {
            id: job.id,
            count: 2,
        });
    }
}

fn settings(s: &mut State) {
    dashboard(s);
    s.offer = None;
    s.page = Page::Settings;
}

/// A bridge from before saved routes: no status, settings or notices.
fn old_peer(s: &mut State) {
    dashboard(s);
    s.offer = None;
    s.jobs.clear();
    let snapshot = s.snapshot.as_mut().unwrap();
    snapshot.settings = None;
    snapshot.recently_removed.clear();
    snapshot.interfaces.retain(|i| i.state == "up");
    for iface in &mut snapshot.interfaces {
        iface.title = None;
        iface.ssid = None;
        iface.can_set_dns = None;
        iface.can_set_limit = None;
        iface.can_check_ip = None;
        iface.has_namespace = iface.name == "enp3s0";
    }
    snapshot.bindings.retain(|b| b.iface != "wlan1");
    for b in &mut snapshot.bindings {
        b.status.clear();
        b.running_choice.clear();
        b.error = None;
        b.restore = true;
    }
}

fn vpn(s: &mut State) {
    dashboard(s);
    s.offer = None;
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

fn empty(s: &mut State) {
    s.demo = true;
    s.snapshot = Some(Snapshot::default());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::Input;
    use crate::model::{Dialog, Request};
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
        state.offer = None;
        state.jobs.clear();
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
    fn add_app_popup_routes_and_stays_on_routes() {
        let (mut runtime, requests) = live();
        click(&mut runtime, "add:enp3s0");
        assert_eq!(runtime.state.picker.as_ref().map(|p| p.iface.as_str()), Some("enp3s0"));
        let vlc = runtime.state.apps.iter().position(|a| a.name == "VLC").unwrap();
        click(&mut runtime, &format!("pick-{vlc}"));
        click(&mut runtime, "picker-route");
        assert!(runtime.state.picker.is_none());
        assert_eq!(runtime.state.page, Page::Routes);
        let job = runtime.state.jobs.first().expect("queued").clone();
        assert_eq!((job.iface.as_str(), job.phase), ("enp3s0", JobPhase::Queued));
        // The row shows under its lane at once.
        assert!(runtime.find(&job.key()).is_some());
        runtime.update(|s, _| {
            s.flush_routes(Instant::now() + Duration::from_secs(2));
        });
        let sent = requests_of(&requests);
        assert!(sent.iter().any(|r| r.op == "running_apps"));
    }

    #[test]
    fn row_buttons_act_at_once_and_remove_offers_undo() {
        let (mut runtime, requests) = live();
        let firefox = route_key("wlan0", DEMO_APPS[0].1);
        click(&mut runtime, &format!("remove:{firefox}"));
        let sent = requests_of(&requests);
        let remove = sent.into_iter().find(|r| r.op == "remove_route").expect("remove sent");
        assert_eq!(remove.args, json!({"iface": "wlan0", "app": DEMO_APPS[0].1}));
        assert!(runtime.state.dialog.is_none());
        runtime.update(move |s, _| {
            s.receive(remove, Ok(json!({})));
        });
        runtime.frame(1.0 / 60.0);
        assert!(runtime.find("undo").is_some());
        click(&mut runtime, "undo");
        let sent = requests_of(&requests);
        assert!(sent.iter().any(|r| r.op == "restore_route"));
        // Close keeps the route; Start on a saved route uses start_app.
        let spotify = route_key("wlan0", DEMO_APPS[4].1);
        click(&mut runtime, &format!("start:{spotify}"));
        assert!(requests_of(&requests).iter().any(|r| r.op == "start_app"));
    }

    #[test]
    fn ctrl_z_works_right_after_a_row_button() {
        let (mut runtime, requests) = live();
        let firefox = route_key("wlan0", DEMO_APPS[0].1);
        click(&mut runtime, &format!("remove:{firefox}"));
        let remove = requests_of(&requests).into_iter().find(|r| r.op == "remove_route").unwrap();
        runtime.update(move |s, _| {
            s.receive(remove, Ok(json!({})));
            // The row leaves the table with its route.
            if let Some(snapshot) = s.snapshot.as_mut() {
                snapshot.bindings.retain(|b| b.key() != route_key("wlan0", DEMO_APPS[0].1));
            }
        });
        runtime.frame(1.0 / 60.0);
        runtime.frame(1.0 / 60.0);
        runtime.update(|_, tx| assert_eq!(tx.focused(), Some("lane:wlan0")));
        runtime.key(rune::KeyEvent {
            key: rune::Key::Command('z'),
            mods: rune::Mods { ctrl: true, ..rune::Mods::default() },
        });
        runtime.frame(1.0 / 60.0);
        assert!(requests_of(&requests).iter().any(|r| r.op == "restore_route"));
        // A button that stays keeps focus on its row.
        let spotify = route_key("wlan0", DEMO_APPS[4].1);
        click(&mut runtime, &format!("start:{spotify}"));
        runtime.frame(1.0 / 60.0);
        runtime.update(move |_, tx| assert_eq!(tx.focused(), Some(spotify.as_str())));
    }

    #[test]
    fn a_move_that_needs_a_restart_shows_close_and_reopen_on_the_row() {
        let (mut runtime, requests) = live();
        let firefox = route_key("wlan0", DEMO_APPS[0].1);
        let key = firefox.clone();
        runtime.update(move |s, _| s.move_route(&key, "enp3s0", "adopt", false));
        let mv = requests_of(&requests).into_iter().find(|r| r.op == "move_app").unwrap();
        runtime.update(move |s, _| {
            s.receive(mv, Err(crate::model::Failure {
                code: "needs_restart".into(),
                message: "cannot move without restarting".into(),
                ..Default::default()
            }));
        });
        runtime.frame(1.0 / 60.0);
        let text = runtime.a11y_json();
        assert!(text.contains("Firefox must restart to move"), "{text}");
        assert!(text.contains("Close and reopen"));
        click(&mut runtime, &format!("retry:{firefox}"));
        let again = requests_of(&requests).into_iter().find(|r| r.op == "move_app").unwrap();
        assert_eq!(again.args["running_policy"], "close");
    }

    #[test]
    fn without_live_move_the_move_chooser_offers_only_close_and_reopen() {
        let mut state = State::default();
        move_choice(&mut state);
        let mut runtime = runtime(state);
        assert!(runtime.find("choice-adopt").is_some());
        runtime.update(|s, _| {
            for b in &mut s.snapshot.as_mut().unwrap().bindings {
                b.live_move = false;
            }
        });
        runtime.frame(1.0 / 60.0);
        assert!(runtime.find("choice-adopt").is_none());
        assert!(runtime.find("choice-close").is_some());
        let key = route_key("enp3s0", DEMO_APPS[1].1);
        let b = runtime.state.binding(&key).unwrap().clone();
        assert!(!super::super::actions::shows_choice(&b, "adopt", false));
        assert!(super::super::actions::shows_choice(&b, "close", false));
    }

    #[test]
    fn dragging_a_row_onto_another_lane_moves_it() {
        let (mut runtime, requests) = live();
        let firefox = route_key("wlan0", DEMO_APPS[0].1);
        let (x, y) = runtime.find(&firefox).unwrap();
        let (_, ty) = runtime.find("lane:enp3s0").unwrap();
        runtime.pointer_move(x - 200.0, y);
        runtime.pointer_down(x - 200.0, y);
        runtime.frame(1.0 / 60.0);
        for step in 1..=6 {
            let py = y + (ty - y) * step as f32 / 6.0;
            runtime.pointer_move(x - 200.0, py);
            runtime.frame(1.0 / 60.0);
        }
        let drag = runtime.state.drag.clone().expect("dragging");
        assert!(drag.active);
        assert_eq!(drag.target, Some(DropTarget::Lane("enp3s0".into())));
        assert!(runtime.find("drag-ghost").is_some());
        runtime.pointer_up(x - 200.0, ty);
        runtime.frame(1.0 / 60.0);
        assert!(runtime.state.drag.is_none());
        let moved = requests_of(&requests)
            .into_iter()
            .find(|r| r.op == "move_app")
            .expect("move sent");
        // Firefox remembers "move without restarting".
        assert_eq!(moved.args["to"], "enp3s0");
        assert_eq!(moved.args["running_policy"], "adopt");
    }

    #[test]
    fn dropping_on_the_default_network_removes_the_route() {
        let (mut runtime, requests) = live();
        let qbit = route_key("enp3s0", DEMO_APPS[1].1);
        let (x, y) = runtime.find(&qbit).unwrap();
        let (_, ty) = runtime.find("default-network").unwrap();
        runtime.pointer_move(x - 200.0, y);
        runtime.pointer_down(x - 200.0, y);
        runtime.frame(1.0 / 60.0);
        runtime.pointer_move(x - 200.0, (y + ty) / 2.0);
        runtime.frame(1.0 / 60.0);
        runtime.pointer_move(x - 200.0, ty);
        runtime.frame(1.0 / 60.0);
        assert_eq!(runtime.state.drag.as_ref().unwrap().target, Some(DropTarget::Default));
        runtime.pointer_up(x - 200.0, ty);
        runtime.frame(1.0 / 60.0);
        assert!(requests_of(&requests).iter().any(|r| r.op == "remove_route"));
    }

    #[test]
    fn linux_more_menu_reaches_force_quit_with_a_confirmation() {
        let (mut runtime, requests) = live();
        let firefox = route_key("wlan0", DEMO_APPS[0].1);
        click(&mut runtime, &format!("more:{firefox}"));
        if rune::popup_menu_supported() {
            return;
        }
        assert!(matches!(runtime.state.popover, Some(Popover::AppMenu { .. })));
        click(&mut runtime, "menu-kill");
        assert!(matches!(runtime.state.dialog, Some(Dialog::Confirm { .. })));
        click(&mut runtime, "dialog-apply");
        assert!(requests_of(&requests).iter().any(|r| r.op == "kill_app"));
    }

    #[test]
    fn settings_toggles_saved_route_options_and_restores_removed_routes() {
        let (mut runtime, requests) = live();
        click(&mut runtime, "nav-settings");
        click(&mut runtime, "setting-route-on-start");
        let sent = requests_of(&requests);
        let set = sent.iter().find(|r| r.op == "set_settings").expect("settings sent");
        assert_eq!(set.args, json!({"route_on_start": true}));
        click(&mut runtime, "restore-removed-0");
        let sent = requests_of(&requests);
        let restore = sent.iter().find(|r| r.op == "restore_route").expect("restore sent");
        assert_eq!(restore.args["app"], DEMO_APPS[5].1);
        click(&mut runtime, "reset-routes");
        assert!(matches!(runtime.state.dialog, Some(Dialog::Confirm { .. })));
        runtime.key(rune::KeyEvent {
            key: rune::Key::Escape,
            mods: rune::Mods::default(),
        });
        runtime.frame(1.0 / 60.0);
        assert!(runtime.state.dialog.is_none());
    }

    #[test]
    fn no_namespace_wording_is_left_in_the_ui() {
        for (name, scene) in SCENES {
            let mut state = State::default();
            scene(&mut state);
            let runtime = runtime(state);
            for element in runtime.elements() {
                let text = format!("{:?} {:?}", element.label, element.text).to_lowercase();
                for word in ["namespace", "shifted", "shift current", "launch queue", "release session"] {
                    assert!(!text.contains(word), "scene {name} says {word}: {text}");
                }
            }
        }
    }

    fn windows_runtime(needs_setup: bool) -> Runtime<State> {
        let mut state = State::default();
        dashboard(&mut state);
        state.demo = false;
        state.offer = None;
        let snapshot = state.snapshot.as_mut().unwrap();
        snapshot.platform = "windows".into();
        snapshot.vpn_available = false;
        snapshot.engine.needs_setup = needs_setup;
        runtime(state)
    }

    #[test]
    fn windows_shows_one_setup_button_until_the_engine_is_installed() {
        let mut runtime = windows_runtime(true);
        let (send, requests) = mpsc::channel();
        runtime.state.attach(send);
        click(&mut runtime, "setup-engine");
        let Input::Request(request) = requests.try_recv().unwrap() else {
            panic!("expected a request");
        };
        assert_eq!(request.op, "setup_engine");
    }

    #[test]
    fn windows_hides_the_vpn_page_and_the_passwordless_switch() {
        let mut runtime = windows_runtime(false);
        assert!(runtime.find("nav-vpn").is_none());
        // DNS and limits follow the capability fields, not a namespace.
        assert!(runtime.find("dns:wlan0").is_some());
        click(&mut runtime, "nav-settings");
        assert!(runtime.find("change-passwordless").is_none());
        assert!(runtime.find("save-report").is_some());
    }

    #[test]
    fn status_message_keeps_route_controls_in_place() {
        let mut state = State::default();
        dashboard(&mut state);
        state.offer = None;
        let mut runtime = runtime(state);
        let route = runtime.find("lane:wlan0").expect("Wi-Fi row");
        runtime.update(|state, _| {
            state.status = Some(("The route was updated.".into(), false));
        });
        runtime.frame(1.0 / 60.0);
        assert!(runtime.find("dismiss-status").is_some());
        assert_eq!(runtime.find("lane:wlan0"), Some(route));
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
}

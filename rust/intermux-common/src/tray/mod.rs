//! The tray's pure model, shared by the Linux and the Windows tray: what the system looks like in,
//! a plain description of the icon, tooltip and menu out. No D-Bus and no Win32 in here.
pub mod bridge;
pub mod format;
pub mod ops;
pub mod request;

use crate::state::Limit;
use std::{
    collections::{BTreeSet, HashMap},
    time::{Duration, Instant},
};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub const LIMIT_PRESETS: [f64; 6] = [1.0, 5.0, 10.0, 25.0, 50.0, 100.0];
/// What an app without a route uses, in the window's words.
pub const DEFAULT_NETWORK: &str = "Default network";
/// Shown while the daemon (Linux) or the engine (Windows) does not answer.
const NOT_RUNNING: &str = "InterMux's background service is not running";

/// One network the tray lists.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Network {
    pub name: String,
    pub kind: String,
    /// `connected`, `no_route`, `down` or `missing`.
    pub state: String,
    /// An app can be routed through it right now.
    pub available: bool,
    /// Running routed apps of every user.
    pub routed: usize,
    pub limit: Option<Limit>,
    /// Bytes per second.
    pub down: f64,
    pub up: f64,
}

/// One routed app of this user.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct App {
    pub iface: String,
    pub app: String,
    pub name: String,
    pub running: bool,
    pub pid: Option<i64>,
    /// Set for an app that was moved onto its route while it ran: the id Release takes.
    pub release_id: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Snapshot {
    /// The background service answers.
    pub connected: bool,
    pub networks: Vec<Network>,
    /// This user's apps only.
    pub apps: Vec<App>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Stop {
        iface: String,
        app: String,
        name: String,
    },
    Restart {
        iface: String,
        app: String,
        name: String,
    },
    Release {
        iface: String,
        id: String,
        name: String,
    },
    /// Move the app to the network `to`.
    Move {
        iface: String,
        app: String,
        name: String,
        to: String,
        running: bool,
    },
    /// Take the app off its route; it keeps running and uses the default network.
    MoveToDefault {
        iface: String,
        app: String,
        name: String,
    },
    SetLimit {
        iface: String,
        down: Option<f64>,
        up: Option<f64>,
    },
    OpenGui,
    ToggleAutostart,
    Quit,
}

#[derive(Debug, Clone, PartialEq)]
pub struct RadioOption {
    pub label: String,
    pub enabled: bool,
    pub action: Option<Action>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    /// Disabled, informational.
    Label(String),
    Separator,
    Item {
        label: String,
        enabled: bool,
        action: Action,
    },
    Check {
        label: String,
        checked: bool,
        action: Action,
    },
    Sub {
        label: String,
        children: Vec<Node>,
    },
    Radio {
        selected: usize,
        options: Vec<RadioOption>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconState {
    Idle,
    Active,
    Attention,
}

#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub icon: IconState,
    pub title: String,
    pub tooltip: String,
    pub menu: Vec<Node>,
}

impl Snapshot {
    fn apps_on<'a>(&'a self, iface: &'a str) -> impl Iterator<Item = &'a App> {
        self.apps.iter().filter(move |a| a.iface == iface)
    }
    /// This user's routed apps on `iface`, running or not.
    pub fn app_count(&self, iface: &str) -> usize {
        self.apps_on(iface).count()
    }
}

fn speeds(network: &Network, sep: &str) -> String {
    if let Some(word) = format::state_word(&network.state) {
        return word.into();
    }
    format!(
        "↓ {}{sep}↑ {}",
        format::rate(network.down),
        format::rate(network.up)
    )
}

/// Index of the checked radio option and, for a non-preset limit, the custom label.
pub fn limit_selection(limit: Option<&Limit>) -> (usize, Option<String>) {
    let (down, up) = limit.map(|l| (l.down, l.up)).unwrap_or((None, None));
    match (down, up) {
        (None, None) => (0, None),
        (Some(d), Some(u)) if d == u => match LIMIT_PRESETS.iter().position(|p| *p == d) {
            Some(i) => (i + 1, None),
            None => (LIMIT_PRESETS.len() + 1, Some(custom_label(down, up))),
        },
        _ => (LIMIT_PRESETS.len() + 1, Some(custom_label(down, up))),
    }
}
fn custom_label(down: Option<f64>, up: Option<f64>) -> String {
    let side = |v: Option<f64>| v.map(format::mbit).unwrap_or_else(|| "-".into());
    format!("Custom ({} / {} Mbit/s)", side(down), side(up))
}

fn limit_menu(iface: &Network, busy: bool) -> Node {
    let (selected, custom) = limit_selection(iface.limit.as_ref());
    let set = |v: Option<f64>| Action::SetLimit {
        iface: iface.name.clone(),
        down: v,
        up: v,
    };
    let mut options = vec![RadioOption {
        label: "No limit".into(),
        enabled: !busy,
        action: Some(set(None)),
    }];
    options.extend(LIMIT_PRESETS.iter().map(|p| RadioOption {
        label: format!("{} Mbit/s", format::mbit(*p)),
        enabled: !busy,
        action: Some(set(Some(*p))),
    }));
    if let Some(label) = custom {
        options.push(RadioOption {
            label,
            enabled: false,
            action: None,
        });
    }
    Node::Sub {
        label: "Speed limit".into(),
        children: vec![Node::Radio { selected, options }],
    }
}

/// "Move to": the networks that can take the app, then the default network. The network the app is
/// on is checked and always listed; other networks that are not available are left out, as in the
/// window's Move list.
fn move_menu(snap: &Snapshot, app: &App, busy: bool) -> Node {
    let networks: Vec<&Network> = snap
        .networks
        .iter()
        .filter(|n| n.available || n.name == app.iface)
        .collect();
    let selected = networks
        .iter()
        .position(|n| n.name == app.iface)
        .unwrap_or(networks.len());
    let mut options: Vec<RadioOption> = networks
        .iter()
        .map(|n| RadioOption {
            label: format::network_label(&n.name, &n.kind),
            enabled: !busy && n.available,
            action: (n.name != app.iface).then(|| Action::Move {
                iface: app.iface.clone(),
                app: app.app.clone(),
                name: app.name.clone(),
                to: n.name.clone(),
                running: app.running,
            }),
        })
        .collect();
    options.push(RadioOption {
        label: DEFAULT_NETWORK.into(),
        enabled: !busy,
        action: Some(Action::MoveToDefault {
            iface: app.iface.clone(),
            app: app.app.clone(),
            name: app.name.clone(),
        }),
    });
    Node::Sub {
        label: "Move to".into(),
        children: vec![Node::Radio { selected, options }],
    }
}

fn app_menu(snap: &Snapshot, app: &App, busy: bool) -> Node {
    let (iface, path, name) = (app.iface.clone(), app.app.clone(), app.name.clone());
    if let Some(id) = &app.release_id {
        return Node::Sub {
            label: format!("{} (shifted)", app.name),
            children: vec![
                Node::Item {
                    label: "Release".into(),
                    enabled: !busy,
                    action: Action::Release {
                        iface,
                        id: id.clone(),
                        name,
                    },
                },
                move_menu(snap, app, busy),
            ],
        };
    }
    let label = match (app.running, app.pid) {
        (true, Some(pid)) => format!("{} (pid {pid})", app.name),
        (true, None) => app.name.clone(),
        (false, _) => format!("{} (not running)", app.name),
    };
    Node::Sub {
        label,
        children: vec![
            Node::Item {
                label: "Restart".into(),
                enabled: !busy,
                action: Action::Restart {
                    iface: iface.clone(),
                    app: path.clone(),
                    name: name.clone(),
                },
            },
            Node::Item {
                label: "Stop".into(),
                enabled: !busy,
                action: Action::Stop {
                    iface,
                    app: path,
                    name,
                },
            },
            move_menu(snap, app, busy),
        ],
    }
}

fn network_menu(snap: &Snapshot, network: &Network, busy: bool) -> Node {
    let mut children: Vec<Node> = snap
        .apps_on(&network.name)
        .map(|app| app_menu(snap, app, busy))
        .collect();
    if children.is_empty() {
        children.push(Node::Label("No apps".into()));
    }
    children.push(Node::Separator);
    children.push(limit_menu(network, busy));
    Node::Sub {
        label: format!(
            "{} — {}",
            format::network_label(&network.name, &network.kind),
            speeds(network, " ")
        ),
        children,
    }
}

pub fn build(snap: &Snapshot, busy: &BTreeSet<String>, autostart: bool) -> View {
    let mut menu = vec![Node::Label(format!("InterMux {VERSION}"))];
    let mut icon = IconState::Idle;
    let mut lines = Vec::new();
    let mut attention = Vec::new();
    let mut running = 0;
    if snap.connected {
        for iface in &snap.networks {
            menu.push(network_menu(snap, iface, busy.contains(&iface.name)));
            let mut line = format!("{}  {}", iface.name, speeds(iface, "  "));
            if iface.routed > 0 {
                line.push_str(&format!("  · {}", format::apps(iface.routed)));
            }
            lines.push(line);
            running += snap.apps_on(&iface.name).filter(|a| a.running).count();
            if iface.state != "connected" && snap.app_count(&iface.name) > 0 {
                attention.push(iface.name.clone());
            }
        }
        if running > 0 {
            icon = IconState::Active;
        }
        if !attention.is_empty() {
            icon = IconState::Attention;
        }
    } else {
        menu.push(Node::Label(NOT_RUNNING.into()));
        lines.push(NOT_RUNNING.into());
    }
    menu.extend([
        Node::Separator,
        Node::Item {
            label: "Open InterMux".into(),
            enabled: true,
            action: Action::OpenGui,
        },
        Node::Check {
            label: "Start at sign-in".into(),
            checked: autostart,
            action: Action::ToggleAutostart,
        },
        Node::Item {
            label: "Quit".into(),
            enabled: true,
            action: Action::Quit,
        },
    ]);
    let title = match icon {
        IconState::Idle => "InterMux".into(),
        IconState::Active => format!("InterMux — {} routed", format::apps(running)),
        IconState::Attention => format!("InterMux — {} needs attention", attention.join(", ")),
    };
    View {
        icon,
        title,
        tooltip: lines.join("\n"),
        menu,
    }
}

/// Something that happened to a network or a routed app.
#[derive(Debug, Clone, PartialEq)]
pub enum Change {
    /// A network with routed apps lost its connection.
    Lost(String),
    /// A network that was lost is back, and apps are still routed through it.
    Restored(String),
    /// A routed app of this user ended.
    Exited { iface: String, name: String },
}

/// The notification for a change, keyed by network; `None` if this user should not see one.
pub fn notification(change: &Change, snap: &Snapshot) -> Option<(String, String)> {
    match change {
        Change::Lost(iface) => {
            let count = snap.app_count(iface);
            let verb = if count == 1 { "lost its" } else { "lost their" };
            (count > 0).then(|| {
                (
                    iface.clone(),
                    format!(
                        "{iface} is down — {} {verb} connection",
                        format::apps(count)
                    ),
                )
            })
        }
        Change::Restored(iface) => {
            (snap.app_count(iface) > 0).then(|| (iface.clone(), format!("{iface} is back")))
        }
        Change::Exited { iface, name } => {
            Some((iface.clone(), format!("{name} on {iface} has exited")))
        }
    }
}

/// At most one notification per key per interval.
pub struct RateLimiter {
    interval: Duration,
    last: HashMap<String, Instant>,
}
impl RateLimiter {
    pub fn new(interval: Duration) -> Self {
        Self {
            interval,
            last: HashMap::new(),
        }
    }
    pub fn allow(&mut self, key: &str, now: Instant) -> bool {
        match self.last.get(key) {
            Some(t) if now.duration_since(*t) < self.interval => false,
            _ => {
                self.last.insert(key.into(), now);
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn network(name: &str, state: &str, routed: usize, limit: Option<Limit>) -> Network {
        Network {
            name: name.into(),
            kind: if name.starts_with("wg") {
                "vpn"
            } else {
                "wifi"
            }
            .into(),
            state: state.into(),
            available: state == "connected",
            routed,
            limit,
            ..Network::default()
        }
    }
    fn app(iface: &str, name: &str, pid: i64) -> App {
        App {
            iface: iface.into(),
            app: format!("/usr/bin/{name}"),
            name: name.into(),
            running: true,
            pid: Some(pid),
            release_id: None,
        }
    }
    fn snap() -> Snapshot {
        let mut wlan = network("wlan0", "connected", 3, None);
        (wlan.down, wlan.up) = (4.1 * 1024.0 * 1024.0, 120.0 * 1024.0);
        Snapshot {
            connected: true,
            networks: vec![wlan, network("wg0", "connected", 0, None)],
            apps: vec![
                app("wlan0", "firefox", 4242),
                App {
                    release_id: Some("a87f9e9dfa6450ab".into()),
                    ..app("wlan0", "sleep", 192)
                },
            ],
        }
    }
    fn view(snap: &Snapshot) -> View {
        build(snap, &BTreeSet::new(), false)
    }
    fn sub<'a>(nodes: &'a [Node], prefix: &str) -> &'a [Node] {
        nodes
            .iter()
            .find_map(|n| match n {
                Node::Sub { label, children } if label.starts_with(prefix) => {
                    Some(children.as_slice())
                }
                _ => None,
            })
            .unwrap_or_else(|| panic!("no submenu {prefix}"))
    }
    fn labels(nodes: &[Node]) -> Vec<String> {
        nodes
            .iter()
            .map(|n| match n {
                Node::Label(l)
                | Node::Item { label: l, .. }
                | Node::Check { label: l, .. }
                | Node::Sub { label: l, .. } => l.clone(),
                Node::Separator => "-".into(),
                Node::Radio { .. } => "radio".into(),
            })
            .collect()
    }
    fn radio(nodes: &[Node], label: &str) -> (usize, Vec<RadioOption>) {
        match &sub(nodes, label)[0] {
            Node::Radio { selected, options } => (*selected, options.clone()),
            other => panic!("{other:?}"),
        }
    }
    fn names(options: &[RadioOption]) -> Vec<&str> {
        options.iter().map(|o| o.label.as_str()).collect()
    }

    #[test]
    fn menu_and_tooltip() {
        let view = view(&snap());
        assert_eq!(
            labels(&view.menu),
            [
                format!("InterMux {VERSION}"),
                "wlan0 — Wi-Fi — ↓ 4.1 MB/s ↑ 120 KB/s".into(),
                "wg0 — VPN — ↓ 0 B/s ↑ 0 B/s".into(),
                "-".into(),
                "Open InterMux".into(),
                "Start at sign-in".into(),
                "Quit".into(),
            ]
        );
        let wlan = sub(&view.menu, "wlan0");
        assert_eq!(
            labels(wlan),
            ["firefox (pid 4242)", "sleep (shifted)", "-", "Speed limit"]
        );
        assert_eq!(labels(sub(wlan, "firefox")), ["Restart", "Stop", "Move to"]);
        assert_eq!(labels(sub(wlan, "sleep")), ["Release", "Move to"]);
        assert_eq!(
            sub(wlan, "sleep")[0],
            Node::Item {
                label: "Release".into(),
                enabled: true,
                action: Action::Release {
                    iface: "wlan0".into(),
                    id: "a87f9e9dfa6450ab".into(),
                    name: "sleep".into()
                },
            }
        );
        assert_eq!(
            labels(sub(&view.menu, "wg0")),
            ["No apps", "-", "Speed limit"]
        );
        assert_eq!(
            view.tooltip,
            "wlan0  ↓ 4.1 MB/s  ↑ 120 KB/s  · 3 apps\nwg0  ↓ 0 B/s  ↑ 0 B/s"
        );
        assert_eq!(view.icon, IconState::Active);
        assert_eq!(view.title, "InterMux — 2 apps routed");
    }

    #[test]
    fn move_to_lists_available_networks_and_marks_the_current_one() {
        let mut s = snap();
        s.networks.push(network("wg1", "down", 0, None));
        let menu = view(&s).menu;
        let wlan = sub(&menu, "wlan0");
        let (selected, options) = radio(sub(wlan, "firefox"), "Move to");
        assert_eq!(selected, 0);
        // wg1 is down, so it is left out.
        assert_eq!(
            names(&options),
            ["wlan0 — Wi-Fi", "wg0 — VPN", "Default network"]
        );
        assert!(options.iter().all(|o| o.enabled));
        assert_eq!(options[0].action, None);
        assert_eq!(
            options[1].action,
            Some(Action::Move {
                iface: "wlan0".into(),
                app: "/usr/bin/firefox".into(),
                name: "firefox".into(),
                to: "wg0".into(),
                running: true,
            })
        );
        assert_eq!(
            options[2].action,
            Some(Action::MoveToDefault {
                iface: "wlan0".into(),
                app: "/usr/bin/firefox".into(),
                name: "firefox".into(),
            })
        );
        // An app that was moved while running can move on too.
        assert_eq!(radio(sub(wlan, "sleep"), "Move to").1.len(), 3);
    }

    #[test]
    fn move_to_keeps_the_current_network_when_it_is_lost() {
        let mut s = snap();
        s.networks[0] = network("wlan0", "missing", 0, None);
        let menu = view(&s).menu;
        let (selected, options) = radio(sub(sub(&menu, "wlan0"), "firefox"), "Move to");
        assert_eq!(selected, 0);
        assert_eq!(
            names(&options),
            ["wlan0 — Wi-Fi", "wg0 — VPN", "Default network"]
        );
        let enabled: Vec<bool> = options.iter().map(|o| o.enabled).collect();
        assert_eq!(enabled, [false, true, true]);
    }

    #[test]
    fn app_labels() {
        let mut s = snap();
        s.apps[0].pid = None;
        assert_eq!(labels(sub(&view(&s).menu, "wlan0"))[0], "firefox");
        s.apps[0].running = false;
        assert_eq!(
            labels(sub(&view(&s).menu, "wlan0"))[0],
            "firefox (not running)"
        );
    }

    #[test]
    fn icon_states() {
        let mut s = snap();
        s.apps.clear();
        assert_eq!(view(&s).icon, IconState::Idle);
        // Someone else's app on a lost link does not need this user's attention.
        s.networks[0].state = "down".into();
        assert_eq!(view(&s).icon, IconState::Idle);

        for state in ["down", "no_route", "missing"] {
            let mut s = snap();
            s.networks[0].state = state.into();
            let view = view(&s);
            assert_eq!(view.icon, IconState::Attention, "{state}");
            assert_eq!(view.title, "InterMux — wlan0 needs attention");
            assert!(view
                .tooltip
                .starts_with(&format!("wlan0  {}", format::state_word(state).unwrap())));
        }
        let mut s = snap();
        s.networks[0].state = "no_route".into();
        assert_eq!(labels(&view(&s).menu)[1], "wlan0 — Wi-Fi — No gateway");
    }

    #[test]
    fn disconnected() {
        let view = build(&Snapshot::default(), &BTreeSet::new(), true);
        assert_eq!(view.icon, IconState::Idle);
        assert_eq!(
            labels(&view.menu)[1],
            "InterMux's background service is not running"
        );
        assert_eq!(view.tooltip, NOT_RUNNING);
        assert!(matches!(view.menu[4], Node::Check { checked: true, .. }));
    }

    #[test]
    fn limit_radio() {
        let lim = |d, u| Some(Limit { down: d, up: u });
        assert_eq!(limit_selection(None), (0, None));
        assert_eq!(limit_selection(lim(None, None).as_ref()), (0, None));
        assert_eq!(
            limit_selection(lim(Some(1.0), Some(1.0)).as_ref()),
            (1, None)
        );
        assert_eq!(
            limit_selection(lim(Some(100.0), Some(100.0)).as_ref()),
            (6, None)
        );
        assert_eq!(
            limit_selection(lim(Some(20.0), None).as_ref()),
            (7, Some("Custom (20 / - Mbit/s)".into()))
        );
        assert_eq!(
            limit_selection(lim(Some(5.0), Some(2.5)).as_ref()),
            (7, Some("Custom (5 / 2.5 Mbit/s)".into()))
        );
        assert_eq!(
            limit_selection(lim(Some(7.0), Some(7.0)).as_ref()),
            (7, Some("Custom (7 / 7 Mbit/s)".into()))
        );

        let mut s = snap();
        s.networks[0].limit = lim(Some(10.0), Some(10.0));
        s.networks[1].limit = lim(Some(20.0), None);
        let view = view(&s);
        let (selected, options) = radio(sub(&view.menu, "wlan0"), "Speed limit");
        assert_eq!(selected, 3);
        assert_eq!(
            names(&options),
            [
                "No limit",
                "1 Mbit/s",
                "5 Mbit/s",
                "10 Mbit/s",
                "25 Mbit/s",
                "50 Mbit/s",
                "100 Mbit/s"
            ]
        );
        assert_eq!(
            options[0].action,
            Some(Action::SetLimit {
                iface: "wlan0".into(),
                down: None,
                up: None
            })
        );
        assert_eq!(
            options[4].action,
            Some(Action::SetLimit {
                iface: "wlan0".into(),
                down: Some(25.0),
                up: Some(25.0)
            })
        );
        let (selected, options) = radio(sub(&view.menu, "wg0"), "Speed limit");
        assert_eq!(selected, 7);
        assert_eq!(
            options[7],
            RadioOption {
                label: "Custom (20 / - Mbit/s)".into(),
                enabled: false,
                action: None
            }
        );
    }

    #[test]
    fn busy_network_disables_its_actions() {
        let busy = BTreeSet::from(["wlan0".to_string()]);
        let view = build(&snap(), &busy, false);
        let wlan = sub(&view.menu, "wlan0");
        for name in ["firefox", "sleep"] {
            for node in sub(wlan, name) {
                match node {
                    Node::Item { enabled, .. } => assert!(!enabled),
                    Node::Sub { .. } => {
                        assert!(radio(sub(wlan, name), "Move to")
                            .1
                            .iter()
                            .all(|o| !o.enabled));
                    }
                    other => panic!("{other:?}"),
                }
            }
        }
        assert!(radio(wlan, "Speed limit").1.iter().all(|o| !o.enabled));
        assert!(radio(sub(&view.menu, "wg0"), "Speed limit")
            .1
            .iter()
            .all(|o| o.enabled));
    }

    #[test]
    fn notifications() {
        let s = snap();
        let wlan = || "wlan0".to_string();
        assert_eq!(
            notification(&Change::Lost(wlan()), &s),
            Some((
                wlan(),
                "wlan0 is down — 2 apps lost their connection".into()
            ))
        );
        assert_eq!(
            notification(&Change::Restored(wlan()), &s),
            Some((wlan(), "wlan0 is back".into()))
        );
        assert_eq!(notification(&Change::Lost("wg0".into()), &s), None);
        assert_eq!(notification(&Change::Restored("wg0".into()), &s), None);
        let exited = Change::Exited {
            iface: wlan(),
            name: "firefox".into(),
        };
        assert_eq!(
            notification(&exited, &s),
            Some((wlan(), "firefox on wlan0 has exited".into()))
        );
        let mut one = snap();
        one.apps.pop();
        assert_eq!(
            notification(&Change::Lost(wlan()), &one).unwrap().1,
            "wlan0 is down — 1 app lost its connection"
        );
    }

    #[test]
    fn rate_limit() {
        let mut limiter = RateLimiter::new(Duration::from_secs(10));
        let t = Instant::now();
        assert!(limiter.allow("wg0", t));
        assert!(!limiter.allow("wg0", t + Duration::from_secs(9)));
        assert!(limiter.allow("wlan0", t + Duration::from_secs(9)));
        assert!(limiter.allow("wg0", t + Duration::from_secs(10)));
    }
}

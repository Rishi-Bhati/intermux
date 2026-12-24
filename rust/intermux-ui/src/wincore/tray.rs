//! The Windows tray's own logic: the shared tray model filled from the engine's replies, the menu
//! as numbered entries, and the texts cut to what Windows takes. `crate::win::tray` draws it.

use crate::wincore::engine_api::{EngineNic, EngineStatus};
use crate::wincore::routes::{Store, records_of, same_app};
use crate::wincore::snapshot::{Proc, RateTracker, adapter_rows, binding_rows};
use intermux_common::state::Limit;
use intermux_common::tray::{Action, App, Change, Network, Node, Snapshot, View};
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};
use std::time::Duration;

/// The value under the user's `Run` key while "Start at sign-in" is on.
pub const RUN_VALUE: &str = "InterMux tray";
/// How long pointing at the icon keeps the speeds fresh.
pub const WATCHED: Duration = Duration::from_secs(10);

// ---- the snapshot --------------------------------------------------------------------------------

/// What the tray read from the engine and from Windows.
pub struct Inputs<'a> {
    pub nics: &'a [EngineNic],
    pub status: &'a EngineStatus,
    pub store: &'a Store,
    pub rates: &'a RateTracker,
    pub procs: &'a [Proc],
    pub user_sid: &'a str,
}

/// The networks and this user's routed apps. Like the Linux tray it lists the routes that are in
/// effect; a saved route whose app is closed belongs to the window.
pub fn snapshot(inputs: &Inputs) -> Snapshot {
    let Inputs {
        nics,
        status,
        store,
        rates,
        procs,
        user_sid,
    } = *inputs;
    let live = records_of(status, user_sid);
    let mut apps: Vec<App> = binding_rows(status, store, user_sid, procs, &HashMap::new(), &[])
        .iter()
        .filter_map(|row| {
            let text = |key: &str| row[key].as_str().unwrap_or_default().to_string();
            let (iface, app) = (text("iface"), text("app"));
            let running = row["running"] == true;
            let in_effect = running
                || live
                    .iter()
                    .any(|b| b.iface.eq_ignore_ascii_case(&iface) && same_app(&b.app, &app));
            in_effect.then(|| App {
                name: text("name"),
                running,
                pid: row["pids"][0].as_i64(),
                release_id: row["id"].as_str().map(str::to_string),
                iface,
                app,
            })
        })
        .collect();
    // Apps that were moved while running come last, as on Linux.
    apps.sort_by_key(|app| app.release_id.is_some());
    let networks: Vec<Network> = adapter_rows(nics, status, store, rates, user_sid)
        .iter()
        .filter_map(|row| network(row, status, &mut apps, procs))
        .collect();
    Snapshot {
        connected: true,
        networks,
        apps,
    }
}

/// One adapter; `None` for one that is away and has no routes in effect.
fn network(
    row: &Value,
    status: &EngineStatus,
    apps: &mut [App],
    procs: &[Proc],
) -> Option<Network> {
    let name = row["name"].as_str()?;
    let bindable = row["bindable"] == true;
    let state = match row["state"].as_str() {
        Some("up") if bindable => "connected",
        Some("up") => "no_route",
        Some("missing") => "missing",
        _ => "down",
    };
    let mut used = false;
    // The engine and the saved routes may spell an adapter's name differently.
    for app in apps
        .iter_mut()
        .filter(|a| a.iface.eq_ignore_ascii_case(name))
    {
        app.iface = name.to_string();
        used = true;
    }
    if !used && matches!(state, "missing" | "down") {
        return None;
    }
    let alive = |pids: Vec<u32>| pids.iter().any(|pid| procs.iter().any(|p| p.pid == *pid));
    let speed = |key: &str| row["rates"][key].as_f64().unwrap_or(0.0);
    Some(Network {
        name: name.to_string(),
        kind: row["kind"].as_str().unwrap_or_default().to_string(),
        state: state.into(),
        available: state == "connected",
        routed: status
            .bindings
            .iter()
            .chain(&status.adoptions)
            .filter(|b| b.iface.eq_ignore_ascii_case(name) && alive(b.all_pids()))
            .count(),
        limit: row["limit"].is_object().then(|| Limit {
            down: row["limit"]["down"].as_f64(),
            up: row["limit"]["up"].as_f64(),
        }),
        down: speed("down"),
        up: speed("up"),
    })
}

/// Finds what the user is told about by comparing two snapshots, by the Linux daemon's rules.
#[derive(Default)]
pub struct Watch {
    last: Option<Snapshot>,
    lost: BTreeSet<String>,
}

impl Watch {
    /// `busy` networks are being changed from the tray: an app that ends there was asked to.
    pub fn update(&mut self, new: &Snapshot, busy: &BTreeSet<String>) -> Vec<Change> {
        if !new.connected {
            *self = Self::default();
            return Vec::new();
        }
        let mut changes = Vec::new();
        if let Some(old) = &self.last {
            for network in &new.networks {
                let was_connected = old
                    .networks
                    .iter()
                    .any(|o| o.name == network.name && o.state == "connected");
                let connected = network.state == "connected";
                if was_connected && !connected && network.routed > 0 {
                    self.lost.insert(network.name.clone());
                    changes.push(Change::Lost(network.name.clone()));
                }
                if network.routed == 0 {
                    self.lost.remove(&network.name);
                } else if connected && self.lost.remove(&network.name) {
                    changes.push(Change::Restored(network.name.clone()));
                }
            }
            self.lost
                .retain(|name| new.networks.iter().any(|n| n.name == *name));
            for app in new
                .apps
                .iter()
                .filter(|a| !a.running && a.release_id.is_none() && !busy.contains(&a.iface))
            {
                if old
                    .apps
                    .iter()
                    .any(|o| o.running && o.iface == app.iface && o.app == app.app)
                {
                    changes.push(Change::Exited {
                        iface: app.iface.clone(),
                        name: app.name.clone(),
                    });
                }
            }
        }
        self.last = Some(new.clone());
        changes
    }
}

/// How long to wait before asking the engine again. Speeds only need to be fresh while someone
/// looks; otherwise a network that drops is noticed within five seconds.
pub fn poll_wait(watched: bool, snapshot: &Snapshot) -> Duration {
    Duration::from_secs(match () {
        _ if watched => 1,
        _ if !snapshot.connected || !snapshot.apps.is_empty() => 5,
        _ => 15,
    })
}

// ---- the menu --------------------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mark {
    None,
    Check,
    Radio,
}

/// A menu entry ready for Win32: labels escaped, commands numbered from 1.
#[derive(Debug, Clone, PartialEq)]
pub enum Entry {
    /// `command` 0 does nothing when it is picked.
    Item {
        label: String,
        enabled: bool,
        mark: Mark,
        command: u32,
    },
    Separator,
    Sub {
        label: String,
        children: Vec<Entry>,
    },
}

/// The entries, and the action of command `n` at index `n - 1`.
pub fn entries(menu: &[Node]) -> (Vec<Entry>, Vec<Action>) {
    let mut actions = Vec::new();
    let entries = convert(menu, &mut actions);
    (entries, actions)
}

/// `&` would underline the next letter in a Win32 menu.
fn label(text: &str) -> String {
    text.replace('&', "&&")
}

fn number(action: &Action, actions: &mut Vec<Action>) -> u32 {
    actions.push(action.clone());
    actions.len() as u32
}

fn convert(menu: &[Node], actions: &mut Vec<Action>) -> Vec<Entry> {
    let mut out = Vec::new();
    for node in menu {
        match node {
            Node::Label(text) => out.push(Entry::Item {
                label: label(text),
                enabled: false,
                mark: Mark::None,
                command: 0,
            }),
            Node::Separator => out.push(Entry::Separator),
            Node::Item {
                label: text,
                enabled,
                action,
            } => {
                let command = number(action, actions);
                out.push(Entry::Item {
                    label: label(text),
                    enabled: *enabled,
                    mark: Mark::None,
                    command,
                });
            }
            Node::Check {
                label: text,
                checked,
                action,
            } => {
                let mark = if *checked { Mark::Check } else { Mark::None };
                out.push(Entry::Item {
                    label: label(text),
                    enabled: true,
                    mark,
                    command: number(action, actions),
                });
            }
            Node::Radio { selected, options } => {
                for (index, option) in options.iter().enumerate() {
                    // Picking what is already set does nothing.
                    let (mark, action) = if index == *selected {
                        (Mark::Radio, None)
                    } else {
                        (Mark::None, option.action.as_ref())
                    };
                    let command = action.map_or(0, |action| number(action, actions));
                    out.push(Entry::Item {
                        label: label(&option.label),
                        enabled: option.enabled,
                        mark,
                        command,
                    });
                }
            }
            Node::Sub {
                label: text,
                children,
            } => {
                out.push(Entry::Sub {
                    label: label(text),
                    children: convert(children, actions),
                });
            }
        }
    }
    out
}

// ---- texts and the icon ------------------------------------------------------------------------------

fn units(text: &str) -> usize {
    text.encode_utf16().count()
}

/// `text` within `max` UTF-16 units, ending in "…" when it was cut.
fn cut(text: &str, max: usize) -> String {
    if units(text) <= max {
        return text.to_string();
    }
    let mut out = String::new();
    let mut used = 1;
    for c in text.chars() {
        used += c.len_utf16();
        if used > max {
            break;
        }
        out.push(c);
    }
    out.push('…');
    out
}

/// The tooltip: the title, then one line per network while they fit. Windows takes 127 characters.
pub fn tooltip(view: &View) -> String {
    const MAX: usize = 127;
    let mut out = cut(&view.title, MAX);
    let lines: Vec<&str> = view.tooltip.lines().collect();
    for (index, line) in lines.iter().enumerate() {
        // Leave room for the "…" line unless this is the last one.
        let reserve = if index + 1 < lines.len() { 2 } else { 0 };
        if units(&out) + 1 + units(line) + reserve > MAX {
            if units(&out) + 2 <= MAX {
                out.push_str("\n…");
            }
            break;
        }
        out.push('\n');
        out.push_str(line);
    }
    out
}

/// A notification's `(title, text)`. Windows needs a text and cuts titles at 63 characters and
/// texts at 255; Linux summaries are often the whole message.
pub fn balloon(summary: &str, body: &str) -> (String, String) {
    if body.is_empty() {
        (String::new(), cut(summary, 255))
    } else if units(summary) <= 63 {
        (summary.to_string(), cut(body, 255))
    } else {
        (String::new(), cut(&format!("{summary}\n{body}"), 255))
    }
}

/// Paints the "needs attention" dot of the Linux tray over a square BGRA image, bottom right.
pub fn attention_dot(bgra: &mut [u8], size: usize) {
    let scale = size as f32 / 16.0;
    for (index, pixel) in bgra
        .as_chunks_mut::<4>()
        .0
        .iter_mut()
        .take(size * size)
        .enumerate()
    {
        let (x, y) = ((index % size) as f32 + 0.5, (index / size) as f32 + 0.5);
        let (dx, dy) = (x / scale - 12.0, y / scale - 12.0);
        if dx * dx + dy * dy <= 16.0 {
            *pixel = [11, 158, 245, 255];
        }
    }
}

// ---- Start at sign-in ----------------------------------------------------------------------------------

/// The command line under the `Run` key.
pub fn run_command(exe: &str) -> String {
    format!("\"{exe}\" --tray")
}

/// Whether Windows runs the entry: Task Manager's Startup page keeps its own switch, whose first
/// byte is odd while the entry is turned off there.
pub fn approved(startup_approved: Option<&[u8]>) -> bool {
    startup_approved
        .and_then(|data| data.first())
        .is_none_or(|first| first % 2 == 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wincore::engine_api::EngineBinding;
    use crate::wincore::routes::SavedRoute;
    use intermux_common::tray::{self, IconState, RadioOption};
    use std::collections::BTreeMap;

    const ME: &str = "S-1-5-21-1";
    const FIREFOX: &str = r"C:\Apps\firefox.exe";
    const VLC: &str = r"C:\Apps\vlc.exe";

    fn nic(name: &str, kind: &str, up: bool) -> EngineNic {
        EngineNic {
            name: name.into(),
            kind: kind.into(),
            up,
            bindable: up,
            ..EngineNic::default()
        }
    }
    fn record(id: &str, iface: &str, app: &str, pids: &[u32], sid: &str) -> EngineBinding {
        EngineBinding {
            id: id.into(),
            iface: iface.into(),
            app: app.into(),
            app_name: app.rsplit('\\').next().unwrap().into(),
            live_pids: pids.to_vec(),
            owner_sid: sid.into(),
            ..EngineBinding::default()
        }
    }
    struct World {
        nics: Vec<EngineNic>,
        status: EngineStatus,
        store: Store,
        rates: RateTracker,
        pids: Vec<u32>,
    }
    impl World {
        fn new() -> Self {
            let mut store = Store::default();
            store.upsert(SavedRoute::new(FIREFOX, "Firefox", "wi-fi"));
            store.upsert(SavedRoute::new(r"C:\Apps\closed.exe", "Closed", "USB"));
            let mut rates = RateTracker::default();
            rates.update(&BTreeMap::from([("Wi-Fi".to_string(), (0, 0))]), 0.0);
            rates.update(&BTreeMap::from([("Wi-Fi".to_string(), (4096, 2048))]), 2.0);
            let mut status = EngineStatus {
                bindings: vec![
                    record("b1", "Wi-Fi", FIREFOX, &[10], ME),
                    record("b2", "Wi-Fi", r"C:\other.exe", &[20], "S-1-5-21-2"),
                ],
                adoptions: vec![record("a1", "Wi-Fi", VLC, &[30], ME)],
                ..EngineStatus::default()
            };
            status.limits.insert(
                "Wi-Fi".into(),
                crate::wincore::engine_api::EngineLimit {
                    down: Some(10.0),
                    up: Some(10.0),
                },
            );
            Self {
                nics: vec![
                    nic("Wi-Fi", "wifi", true),
                    nic("Ethernet", "ethernet", true),
                    nic("USB", "usb", false),
                ],
                status,
                store,
                rates,
                pids: vec![10, 20, 30],
            }
        }
        fn snapshot(&self) -> Snapshot {
            let procs: Vec<Proc> = self
                .pids
                .iter()
                .map(|&pid| Proc {
                    pid,
                    ppid: 1,
                    exe: String::new(),
                })
                .collect();
            snapshot(&Inputs {
                nics: &self.nics,
                status: &self.status,
                store: &self.store,
                rates: &self.rates,
                procs: &procs,
                user_sid: ME,
            })
        }
    }
    fn network<'a>(snapshot: &'a Snapshot, name: &str) -> &'a Network {
        snapshot.networks.iter().find(|n| n.name == name).unwrap()
    }

    #[test]
    fn the_snapshot_lists_routes_in_effect_and_only_the_users_apps() {
        let snapshot = World::new().snapshot();
        let apps: Vec<_> = snapshot
            .apps
            .iter()
            .map(|a| {
                (
                    a.name.as_str(),
                    a.iface.as_str(),
                    a.pid,
                    a.release_id.as_deref(),
                )
            })
            .collect();
        // The saved spelling "wi-fi" becomes the adapter's name; the closed app is left to the window.
        assert_eq!(
            apps,
            [
                ("Firefox", "Wi-Fi", Some(10), None),
                ("vlc.exe", "Wi-Fi", Some(30), Some("a1"))
            ]
        );
        // USB is down and has no route in effect.
        let names: Vec<_> = snapshot.networks.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["Ethernet", "Wi-Fi"]);
        let wifi = network(&snapshot, "Wi-Fi");
        assert_eq!(
            (wifi.state.as_str(), wifi.available, wifi.routed),
            ("connected", true, 3)
        );
        assert_eq!((wifi.down, wifi.up), (2048.0, 1024.0));
        assert_eq!(
            wifi.limit,
            Some(Limit {
                down: Some(10.0),
                up: Some(10.0)
            })
        );
    }

    #[test]
    fn a_lost_adapter_with_apps_stays_and_needs_attention() {
        let mut world = World::new();
        world.nics.remove(0);
        let snapshot = world.snapshot();
        assert_eq!(network(&snapshot, "Wi-Fi").state, "missing");
        let view = tray::build(&snapshot, &BTreeSet::new(), false);
        assert_eq!(view.icon, IconState::Attention);
        world.nics.push(EngineNic {
            bindable: false,
            ..nic("Wi-Fi", "wifi", true)
        });
        assert_eq!(network(&world.snapshot(), "Wi-Fi").state, "no_route");
    }

    #[test]
    fn the_menu_reads_like_the_linux_one() {
        let view = tray::build(&World::new().snapshot(), &BTreeSet::new(), true);
        let (menu, actions) = entries(&view.menu);
        let text = |entry: &Entry| match entry {
            Entry::Item { label, .. } | Entry::Sub { label, .. } => label.clone(),
            Entry::Separator => "-".into(),
        };
        let labels = |menu: &[Entry]| menu.iter().map(text).collect::<Vec<_>>();
        let sub = |menu: &[Entry], at: usize| match &menu[at] {
            Entry::Sub { children, .. } => children.clone(),
            other => panic!("{other:?}"),
        };
        assert_eq!(
            labels(&menu),
            [
                &format!("InterMux {}", env!("CARGO_PKG_VERSION")),
                "Ethernet — ↓ 0 B/s ↑ 0 B/s",
                "Wi-Fi — ↓ 2.0 KB/s ↑ 1.0 KB/s",
                "-",
                "Open InterMux",
                "Start at sign-in",
                "Quit"
            ]
        );
        let wifi = sub(&menu, 2);
        assert_eq!(
            labels(&wifi),
            ["Firefox (pid 10)", "vlc.exe (shifted)", "-", "Speed limit"]
        );
        let firefox = sub(&wifi, 0);
        assert_eq!(labels(&firefox), ["Restart", "Stop", "Move to"]);
        let moves = sub(&firefox, 2);
        assert_eq!(labels(&moves), ["Ethernet", "Wi-Fi", "Default network"]);
        let Entry::Item { mark, command, .. } = moves[1] else {
            panic!()
        };
        assert_eq!((mark, command), (Mark::Radio, 0));
        let action = |entry: &Entry| match entry {
            Entry::Item { command, .. } => actions[*command as usize - 1].clone(),
            other => panic!("{other:?}"),
        };
        assert!(
            matches!(action(&moves[0]), Action::Move { ref to, ref name, .. } if to == "Ethernet" && name == "Firefox")
        );
        assert!(matches!(action(&moves[2]), Action::MoveToDefault { .. }));
        assert!(
            matches!(action(&firefox[0]), Action::Restart { ref name, .. } if name == "Firefox")
        );
        assert!(matches!(action(&menu[5]), Action::ToggleAutostart));
        assert!(matches!(
            menu[5],
            Entry::Item {
                mark: Mark::Check,
                ..
            }
        ));
        assert_eq!(action(&menu[6]), Action::Quit);
        // Every command has its own number.
        fn commands(menu: &[Entry], out: &mut Vec<u32>) {
            for entry in menu {
                match entry {
                    Entry::Item { command, .. } if *command > 0 => out.push(*command),
                    Entry::Sub { children, .. } => commands(children, out),
                    _ => {}
                }
            }
        }
        let mut found = Vec::new();
        commands(&menu, &mut found);
        assert_eq!(found, (1..=actions.len() as u32).collect::<Vec<_>>());
    }

    #[test]
    fn labels_escape_the_mnemonic_mark() {
        let (menu, _) = entries(&[Node::Radio {
            selected: 9,
            options: vec![RadioOption {
                label: "A & B".into(),
                enabled: false,
                action: None,
            }],
        }]);
        assert_eq!(
            menu,
            [Entry::Item {
                label: "A && B".into(),
                enabled: false,
                mark: Mark::None,
                command: 0
            }]
        );
    }

    #[test]
    fn changes_are_told_once() {
        let mut world = World::new();
        let mut watch = Watch::default();
        let quiet = BTreeSet::new();
        assert!(watch.update(&world.snapshot(), &quiet).is_empty());
        world.nics[0].up = false;
        assert_eq!(
            watch.update(&world.snapshot(), &quiet),
            [Change::Lost("Wi-Fi".into())]
        );
        assert!(watch.update(&world.snapshot(), &quiet).is_empty());
        world.nics[0].up = true;
        assert_eq!(
            watch.update(&world.snapshot(), &quiet),
            [Change::Restored("Wi-Fi".into())]
        );
        world.pids.retain(|p| *p != 10);
        let exited = Change::Exited {
            iface: "Wi-Fi".into(),
            name: "Firefox".into(),
        };
        assert_eq!(watch.update(&world.snapshot(), &quiet), [exited]);
        // An adapter without routed apps is nobody's business.
        world.nics[1].up = false;
        assert!(watch.update(&world.snapshot(), &quiet).is_empty());
    }

    #[test]
    fn an_app_stopped_from_the_tray_and_an_engine_restart_are_not_news() {
        let mut world = World::new();
        let mut watch = Watch::default();
        watch.update(&world.snapshot(), &BTreeSet::new());
        world.pids.retain(|p| *p != 10);
        assert!(
            watch
                .update(&world.snapshot(), &BTreeSet::from(["Wi-Fi".to_string()]))
                .is_empty()
        );
        assert!(
            watch
                .update(&Snapshot::default(), &BTreeSet::new())
                .is_empty()
        );
        world.nics[0].up = false;
        assert!(watch.update(&world.snapshot(), &BTreeSet::new()).is_empty());
    }

    #[test]
    fn polling_is_slow_unless_someone_looks() {
        let snapshot = World::new().snapshot();
        let idle = Snapshot {
            connected: true,
            ..Snapshot::default()
        };
        assert_eq!(poll_wait(true, &idle).as_secs(), 1);
        assert_eq!(poll_wait(false, &snapshot).as_secs(), 5);
        assert_eq!(poll_wait(false, &Snapshot::default()).as_secs(), 5);
        assert_eq!(poll_wait(false, &idle).as_secs(), 15);
    }

    #[test]
    fn texts_fit_what_windows_takes() {
        let mut view = tray::build(&World::new().snapshot(), &BTreeSet::new(), false);
        assert_eq!(
            tooltip(&view),
            "InterMux — 2 apps routed\nEthernet  ↓ 0 B/s  ↑ 0 B/s\nWi-Fi  ↓ 2.0 KB/s  ↑ 1.0 KB/s  · 3 apps"
        );
        view.tooltip = ["a network with a long name  ↓ 0 B/s  ↑ 0 B/s"; 6].join("\n");
        let text = tooltip(&view);
        assert!(units(&text) <= 127 && text.ends_with("\n…"), "{text}");
        assert_eq!(
            balloon("Wi-Fi is back", ""),
            (String::new(), "Wi-Fi is back".into())
        );
        assert_eq!(
            balloon("could not move", "why"),
            ("could not move".into(), "why".into())
        );
        let (title, text) = balloon(&"s".repeat(64), &"b".repeat(300));
        assert!(title.is_empty() && units(&text) == 255 && text.ends_with('…'));
        assert_eq!(cut("😀😀😀", 4), "😀…");
    }

    #[test]
    fn the_dot_covers_the_bottom_right_corner_at_any_size() {
        for size in [16, 20, 24, 32, 48] {
            let mut image = vec![0u8; size * size * 4];
            attention_dot(&mut image, size);
            let at = |x: usize, y: usize| &image[(y * size + x) * 4..][..4];
            assert_eq!(
                at(size * 3 / 4, size * 3 / 4),
                [11, 158, 245, 255],
                "{size}"
            );
            assert_eq!(at(0, 0), [0; 4]);
            assert_eq!(at(size / 4, size / 4), [0; 4]);
        }
    }

    #[test]
    fn start_at_sign_in() {
        assert_eq!(
            run_command(r"C:\Program Files\InterMux\InterMux.exe"),
            r#""C:\Program Files\InterMux\InterMux.exe" --tray"#
        );
        assert!(approved(None));
        assert!(approved(Some(&[2, 0, 0])));
        assert!(!approved(Some(&[3, 0, 0])));
    }
}

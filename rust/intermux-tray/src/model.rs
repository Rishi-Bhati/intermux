//! What the daemon says, turned into the shared tray model (`intermux_common::tray`).
use intermux_common::{
    interface::Interface,
    state::{AdoptionView, BindingView},
    traffic::TrafficSample,
    tray::{App, Change, Network, Snapshot},
};
use serde_json::Value;

/// The latest answers and events of the daemon.
#[derive(Debug, Clone, Default)]
pub struct Daemon {
    pub connected: bool,
    pub interfaces: Vec<Interface>,
    pub bindings: Vec<BindingView>,
    pub adoptions: Vec<AdoptionView>,
    pub traffic: TrafficSample,
}

impl Daemon {
    /// The tray's view for one user: all networks, but only this user's apps.
    pub fn snapshot(&self, uid: i64) -> Snapshot {
        let networks = self
            .interfaces
            .iter()
            .map(|i| {
                let rate = self
                    .traffic
                    .interfaces
                    .get(&i.name)
                    .cloned()
                    .unwrap_or_default();
                Network {
                    name: i.name.clone(),
                    kind: i.kind.clone(),
                    state: i.state.clone(),
                    available: i.bindable && i.state == "connected",
                    routed: i.routed,
                    limit: i.limit.clone(),
                    down: rate.down,
                    up: rate.up,
                }
            })
            .collect();
        let bound = self
            .bindings
            .iter()
            .filter(|b| b.uid == Some(uid))
            .map(|b| App {
                iface: b.iface.clone(),
                app: b.app.clone(),
                name: b.app_name.clone(),
                running: b.running,
                pid: b.pids.first().map(|p| i64::from(*p)).or(b.pid),
                release_id: None,
            });
        let shifted = self.adoptions.iter().filter(|a| a.uid == uid).map(|a| App {
            iface: a.iface.clone(),
            app: a.app.clone(),
            name: a.app_name.clone(),
            running: a.running,
            pid: a.pids.first().map(|p| i64::from(*p)),
            release_id: Some(a.id.clone()),
        });
        Snapshot {
            connected: self.connected,
            networks,
            apps: bound.chain(shifted).collect(),
        }
    }
}

/// The change a daemon event reports, `None` when it is not one the tray tells this user about.
pub fn change(event: &str, data: &Value, uid: i64) -> Option<Change> {
    let text = |key: &str| data[key].as_str().map(str::to_string);
    match event {
        "route.lost" => text("interface").map(Change::Lost),
        "route.restored" => text("interface").map(Change::Restored),
        "app.exited" if data["uid"].as_i64() == Some(uid) => Some(Change::Exited {
            iface: text("iface")?,
            name: text("app_name")?,
        }),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use intermux_common::{traffic::Rate, tray};
    use serde_json::json;
    use std::collections::BTreeSet;

    const ME: i64 = 1000;

    fn iface(name: &str, state: &str, routed: usize) -> Interface {
        serde_json::from_value(json!({
            "name": name, "kind": if name.starts_with("wg") { "vpn" } else { "wifi" },
            "up": state != "down", "bindable": state == "connected", "ipv4": [], "gateway": null,
            "state": state, "routed": routed, "link_speed": null, "dns": [],
            "limit": {"down": 5.0, "up": null},
        }))
        .unwrap()
    }
    fn binding(iface: &str, name: &str, uid: i64, pid: u32) -> BindingView {
        serde_json::from_value(json!({
            "iface": iface, "app": format!("/usr/bin/{name}"), "app_name": name, "namespace": "ns_1",
            "pid": pid, "uid": uid, "running": true, "pids": [pid], "log_path": "/x.log",
        }))
        .unwrap()
    }
    fn daemon() -> Daemon {
        let mut traffic = TrafficSample::default();
        traffic
            .interfaces
            .insert("wlan0".into(), Rate { down: 7.0, up: 3.0 });
        Daemon {
            connected: true,
            interfaces: vec![iface("wlan0", "connected", 3), iface("wg0", "down", 0)],
            bindings: vec![
                binding("wlan0", "firefox", ME, 4242),
                binding("wlan0", "chromium", 1001, 99),
            ],
            adoptions: vec![serde_json::from_value(json!({
                "id": "a87f9e9dfa6450ab", "iface": "wlan0", "app": "/usr/bin/sleep",
                "app_name": "sleep", "uid": ME, "running": true, "pids": [192],
            }))
            .unwrap()],
            traffic,
        }
    }

    #[test]
    fn only_this_users_apps() {
        let snap = daemon().snapshot(ME);
        assert!(snap.connected);
        let apps: Vec<_> = snap
            .apps
            .iter()
            .map(|a| (&*a.name, a.pid, a.release_id.is_some()))
            .collect();
        assert_eq!(
            apps,
            [("firefox", Some(4242), false), ("sleep", Some(192), true)]
        );
        let other = daemon().snapshot(1001);
        assert_eq!(other.apps.len(), 1);
        assert_eq!(other.apps[0].name, "chromium");
        // The other user's app still counts in `routed`.
        assert_eq!(snap.networks[0].routed, 3);
    }

    #[test]
    fn networks() {
        let snap = daemon().snapshot(ME);
        let wlan = &snap.networks[0];
        assert_eq!((wlan.down, wlan.up, wlan.available), (7.0, 3.0, true));
        assert_eq!(wlan.limit.as_ref().unwrap().down, Some(5.0));
        assert!(!snap.networks[1].available);
        // The whole way to a menu.
        let view = tray::build(&snap, &BTreeSet::new(), false);
        assert_eq!(view.title, "InterMux — 2 apps routed");
    }

    #[test]
    fn a_dead_binding_keeps_its_last_pid_and_is_not_running() {
        let mut d = daemon();
        d.bindings[0].running = false;
        d.bindings[0].pids.clear();
        let app = &d.snapshot(ME).apps[0];
        assert_eq!((app.running, app.pid), (false, Some(4242)));
    }

    #[test]
    fn events() {
        assert_eq!(
            change("route.lost", &json!({"interface": "wlan0"}), ME),
            Some(Change::Lost("wlan0".into()))
        );
        assert_eq!(
            change("route.restored", &json!({"interface": "wlan0"}), ME),
            Some(Change::Restored("wlan0".into()))
        );
        let exited = json!({"iface": "wlan0", "app_name": "firefox", "uid": ME, "expected": false});
        assert_eq!(
            change("app.exited", &exited, ME),
            Some(Change::Exited {
                iface: "wlan0".into(),
                name: "firefox".into()
            })
        );
        assert_eq!(change("app.exited", &exited, 1001), None);
        assert_eq!(change("binding.started", &json!({}), ME), None);
    }
}

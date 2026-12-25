//! Builds the bridge's `snapshot` reply from plain data: adapters from the engine (or the
//! operating system when the engine is not there), bindings filtered to one user, and the engine
//! setup state. Nothing here calls Windows, so the shapes are tested on any host.

use crate::wincore::engine_api::{Counters, EngineBinding, EngineNic, EngineStatus};
use crate::wincore::routes::{SavedRoute, Store, same_app};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};

/// The Wintun adapter InterMux creates; it is plumbing, not a route to pick.
pub const WINTUN_ADAPTER: &str = "InterMux";

/// An adapter as the operating system lists it (the fallback when the engine is unreachable).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OsAdapter {
    pub name: String,
    pub description: String,
    pub if_type: u32,
    pub up: bool,
    pub ipv4: Vec<String>,
    pub gateway: Option<String>,
    pub dns: Vec<String>,
}

/// A running process, from a Toolhelp32 snapshot.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Proc {
    pub pid: u32,
    pub ppid: u32,
    pub exe: String,
}

/// The state of the engine service as the window shows it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct EngineState {
    pub installed: bool,
    pub running: bool,
    pub version: Option<String>,
    pub needs_setup: bool,
}

impl EngineState {
    /// `needs_setup` when the service is missing, or the installed engine is not the embedded version.
    pub fn assess(installed: bool, running: bool, version: Option<String>, embedded: &str) -> Self {
        let needs_setup = !installed || version.as_deref().is_some_and(|v| v != embedded);
        Self {
            installed,
            running,
            version,
            needs_setup,
        }
    }

    pub fn to_json(&self) -> Value {
        json!({
            "installed": self.installed, "running": self.running,
            "version": self.version, "needs_setup": self.needs_setup,
        })
    }
}

const KIND_ORDER: &[&str] = &["ethernet", "wifi", "usb", "mobile", "bluetooth", "vpn"];

/// Rates from successive byte totals, per name.
#[derive(Debug, Default)]
pub struct RateTracker {
    last: HashMap<String, (f64, u64, u64)>,
    rates: HashMap<String, (Option<f64>, Option<f64>)>,
}

impl RateTracker {
    /// Records one `(download, upload)` byte total per name at time `now` (seconds). Names that
    /// are absent are forgotten. A total that went backwards (adapter reset) restarts the series.
    pub fn update(&mut self, samples: &BTreeMap<String, (u64, u64)>, now: f64) {
        self.last.retain(|name, _| samples.contains_key(name));
        self.rates.retain(|name, _| samples.contains_key(name));
        for (name, &(down, up)) in samples {
            let rate = match self.last.get(name) {
                Some(&(then, d0, u0)) if now > then && down >= d0 && up >= u0 => {
                    let elapsed = now - then;
                    (
                        Some((down - d0) as f64 / elapsed),
                        Some((up - u0) as f64 / elapsed),
                    )
                }
                _ => (None, None),
            };
            self.rates.insert(name.clone(), rate);
            self.last.insert(name.clone(), (now, down, up));
        }
    }

    /// `{"down", "up"}` bytes per second, or `None` for a name that was not sampled.
    pub fn rate(&self, name: &str) -> Option<Value> {
        self.rates
            .get(name)
            .map(|&(down, up)| json!({"down": down, "up": up}))
    }
}

/// A rough adapter kind from the Windows interface type and the adapter's names.
pub fn guess_kind(if_type: u32, name: &str, description: &str) -> &'static str {
    // Inside a Hyper-V or Azure machine this card is the real network, not a virtual switch.
    let text = format!("{name} {description}")
        .to_lowercase()
        .replace("microsoft hyper-v network adapter", "");
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if has(&[
        "wireguard",
        "wintun",
        "openvpn",
        "tap-windows",
        "nordlynx",
        "tailscale",
        "vpn",
        "wan miniport",
    ]) || matches!(if_type, 131 | 23)
    {
        "vpn"
    } else if has(&[
        "hyper-v",
        "vethernet",
        "vmware",
        "virtualbox",
        "vbox",
        "wsl",
        "docker",
        "loopback",
    ]) || if_type == 24
    {
        "virtual"
    } else if if_type == 71 || has(&["wi-fi", "wifi", "wlan", "802.11", "wireless"]) {
        "wifi"
    } else if matches!(if_type, 243 | 244) || has(&["cellular", "mobile broadband", "wwan"]) {
        "mobile"
    } else if has(&["rndis", "usb", "tether"]) {
        "usb"
    } else if has(&["bluetooth"]) {
        "bluetooth"
    } else if if_type == 6 {
        "ethernet"
    } else {
        "other"
    }
}

/// Adapters the window lists: from the engine when it answered, else from the operating system.
pub fn nics(engine: Option<Vec<EngineNic>>, os: &[OsAdapter]) -> Vec<EngineNic> {
    engine.unwrap_or_else(|| {
        os.iter()
            .map(|adapter| {
                let kind = guess_kind(adapter.if_type, &adapter.name, &adapter.description);
                EngineNic {
                    name: adapter.name.clone(),
                    description: adapter.description.clone(),
                    kind: kind.into(),
                    up: adapter.up,
                    bindable: adapter.up && !adapter.ipv4.is_empty() && kind != "virtual",
                    ipv4_cidrs: adapter.ipv4.clone(),
                    gateways: adapter.gateway.iter().cloned().collect(),
                    dns_servers: adapter.dns.clone(),
                    ..EngineNic::default()
                }
            })
            .collect()
    })
}

/// The `(download, upload)` byte totals the rate tracker needs, keyed by adapter name, and by
/// `bound/<name>` for what the engine moved for routed apps.
pub fn rate_samples(
    nics: &[EngineNic],
    counters: Option<&Counters>,
) -> BTreeMap<String, (u64, u64)> {
    let mut samples = BTreeMap::new();
    for nic in nics {
        samples.insert(nic.name.clone(), (nic.rx_bytes, nic.tx_bytes));
    }
    if let Some(counters) = counters {
        for (name, stats) in &counters.interfaces {
            samples.insert(format!("bound/{name}"), (stats.rx_bytes, stats.tx_bytes));
        }
    }
    samples
}

fn is_hidden(name: &str) -> bool {
    name.eq_ignore_ascii_case(WINTUN_ADAPTER)
}

fn kind_rank(kind: &str) -> usize {
    KIND_ORDER
        .iter()
        .position(|k| *k == kind)
        .unwrap_or(KIND_ORDER.len())
}

/// The user's bindings and adoptions (not pins).
fn records<'a>(status: &'a EngineStatus, user_sid: &str) -> Vec<&'a EngineBinding> {
    status
        .bindings
        .iter()
        .chain(&status.adoptions)
        .filter(|b| owned_by(b, user_sid))
        .collect()
}

/// One lane before it becomes JSON.
struct Lane<'a> {
    name: String,
    nic: Option<&'a EngineNic>,
    kind: String,
    ssid: Option<String>,
    remembered: bool,
}

/// The rows of the Routes page: adapters worth a lane (physical or VPN links that are up, plus any
/// link the user has a route on, live or saved). Lanes sort routable first, then by kind and name;
/// a lane that is down or missing but has routes sorts as if it were up, so it keeps its place.
/// A missing adapter keeps the kind and Wi-Fi name it was last seen with.
pub fn adapter_rows(
    nics: &[EngineNic],
    status: &EngineStatus,
    store: &Store,
    rates: &RateTracker,
    user_sid: &str,
) -> Vec<Value> {
    let live = records(status, user_sid);
    let mut remembered: Vec<&str> = Vec::new();
    for iface in live
        .iter()
        .map(|b| b.iface.as_str())
        .chain(store.routes.iter().map(|r| r.iface.as_str()))
    {
        if !remembered.iter().any(|r| r.eq_ignore_ascii_case(iface)) {
            remembered.push(iface);
        }
    }
    let is_remembered = |name: &str| remembered.iter().any(|r| r.eq_ignore_ascii_case(name));
    let mut lanes: Vec<Lane> = nics
        .iter()
        .filter(|nic| !is_hidden(&nic.name))
        .filter(|nic| nic.kind != "virtual" || is_remembered(&nic.name))
        .filter(|nic| nic.up || is_remembered(&nic.name))
        .map(|nic| {
            let memo = store.adapters.get(&nic.name);
            // A Wi-Fi adapter that dropped its network still reads as the network it was on.
            let ssid = nic.ssid.clone().or_else(|| {
                (!nic.up)
                    .then(|| memo.and_then(|m| m.ssid.clone()))
                    .flatten()
            });
            Lane {
                name: nic.name.clone(),
                nic: Some(nic),
                kind: if nic.kind.is_empty() {
                    "other".into()
                } else {
                    nic.kind.clone()
                },
                ssid,
                remembered: is_remembered(&nic.name),
            }
        })
        .collect();
    for name in &remembered {
        if !nics.iter().any(|nic| nic.name.eq_ignore_ascii_case(name)) && !is_hidden(name) {
            let memo = store.adapters.get(*name).cloned().unwrap_or_default();
            lanes.push(Lane {
                name: (*name).to_string(),
                nic: None,
                kind: if memo.kind.is_empty() {
                    "other".into()
                } else {
                    memo.kind
                },
                ssid: memo.ssid,
                remembered: true,
            });
        }
    }
    lanes.sort_by_key(|lane| {
        let bindable = lane.nic.is_some_and(|n| n.bindable) || lane.remembered;
        (!bindable, kind_rank(&lane.kind), lane.name.to_lowercase())
    });
    lanes
        .iter()
        .map(|lane| lane_row(lane, status, store, &live, rates))
        .collect()
}

fn limit(status: &EngineStatus, name: &str) -> Value {
    status.limits.get(name).map_or(
        Value::Null,
        |limit| json!({"down": limit.down, "up": limit.up}),
    )
}

fn lane_row(
    lane: &Lane,
    status: &EngineStatus,
    store: &Store,
    live: &[&EngineBinding],
    rates: &RateTracker,
) -> Value {
    let usable = lane.nic.is_some_and(|n| n.up && n.bindable);
    let on_lane: Vec<&&EngineBinding> = live
        .iter()
        .filter(|b| b.iface.eq_ignore_ascii_case(&lane.name))
        .collect();
    let saved_waiting = !usable
        && store
            .routes
            .iter()
            .any(|r| r.iface.eq_ignore_ascii_case(&lane.name) && store.effective_restore(r));
    let waiting = on_lane.iter().any(|b| b.waiting) || saved_waiting;
    let live_route = usable && on_lane.iter().any(|b| !b.waiting);
    let state = match lane.nic {
        None => "missing",
        Some(nic) if nic.up => "up",
        Some(_) => "down",
    };
    let title = lane
        .ssid
        .clone()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| lane.name.clone());
    json!({
        "name": lane.name,
        "kind": lane.kind,
        "state": state,
        "bindable": lane.nic.is_some_and(|n| n.bindable),
        "ipv4": lane.nic.map(|n| n.ipv4_cidrs.clone()).unwrap_or_default(),
        "gateway": lane.nic.and_then(|n| n.gateways.first()),
        "dns": status.dns.get(&lane.name).cloned().unwrap_or_default(),
        "limit": limit(status, &lane.name),
        "rates": lane.nic.and_then(|n| rates.rate(&n.name)),
        "namespace_rates": lane.nic.and_then(|n| rates.rate(&format!("bound/{}", n.name))),
        // The engine applies DNS and limits per adapter at any time; there is no namespace to wait for.
        "has_namespace": true,
        "ssid": lane.ssid,
        "title": title,
        "waiting": waiting,
        "can_set_dns": true,
        "can_set_limit": true,
        "can_check_ip": live_route,
    })
}

fn owned_by(binding: &EngineBinding, user_sid: &str) -> bool {
    !binding.owner_sid.is_empty() && binding.owner_sid.eq_ignore_ascii_case(user_sid)
}

/// `pids` plus every live descendant of them in `procs`, in ascending order.
pub fn with_descendants(pids: &[u32], procs: &[Proc]) -> Vec<u32> {
    let mut found: HashSet<u32> = pids
        .iter()
        .copied()
        .filter(|pid| procs.iter().any(|p| p.pid == *pid))
        .collect();
    loop {
        let before = found.len();
        for proc in procs {
            // A process whose parent is already collected joins the set; a self-parent is ignored.
            if found.contains(&proc.ppid) && proc.pid != proc.ppid {
                found.insert(proc.pid);
            }
        }
        if found.len() == before {
            break;
        }
    }
    let mut out: Vec<u32> = found.into_iter().collect();
    out.sort_unstable();
    out
}

/// The window's binding rows for one user: every saved route (with its live state, or
/// `not_running`), then live routes that are not saved (made by an older window). `names` maps a
/// lower-cased app path to the name shown for it; `starting` lists `(iface, app)` being started.
pub fn binding_rows(
    status: &EngineStatus,
    store: &Store,
    user_sid: &str,
    procs: &[Proc],
    names: &HashMap<String, String>,
    starting: &[(String, String)],
) -> Vec<Value> {
    let live = records(status, user_sid);
    let pins: Vec<&EngineBinding> = status
        .pins
        .iter()
        .filter(|p| owned_by(p, user_sid))
        .collect();
    let name_of = |binding: &EngineBinding| {
        names
            .get(&binding.app.to_lowercase())
            .cloned()
            .or_else(|| (!binding.app_name.is_empty()).then(|| binding.app_name.clone()))
            .unwrap_or_else(|| binding.app.clone())
    };
    let mut used: Vec<&str> = Vec::new();
    let mut rows = Vec::new();
    for route in &store.routes {
        let matching: Vec<&&EngineBinding> = live
            .iter()
            .filter(|b| b.iface.eq_ignore_ascii_case(&route.iface) && same_app(&b.app, &route.app))
            .collect();
        used.extend(matching.iter().map(|b| b.id.as_str()));
        let mut roots: Vec<u32> = matching.iter().flat_map(|b| b.all_pids()).collect();
        for pin in pins
            .iter()
            .filter(|p| p.iface.eq_ignore_ascii_case(&route.iface) && same_app(&p.app, &route.app))
        {
            roots.extend(&pin.live_pids);
        }
        let pids = with_descendants(&roots, procs);
        let waiting = matching.iter().any(|b| b.waiting);
        let adoption = matching
            .iter()
            .find(|b| status.adoptions.iter().any(|a| a.id == b.id));
        let shifted = adoption.is_some()
            && !matching
                .iter()
                .any(|b| status.bindings.iter().any(|x| x.id == b.id));
        let is_starting = starting.iter().any(|(iface, app)| route.is(iface, app));
        let state = if is_starting {
            "starting"
        } else if waiting {
            "waiting"
        } else if !pids.is_empty() {
            "routed"
        } else if route.error.is_some() {
            "failed"
        } else {
            "not_running"
        };
        rows.push(route_row(
            route,
            store,
            shifted.then(|| adoption.map(|a| a.id.clone())).flatten(),
            &pids,
            state,
        ));
    }
    for binding in live.iter().filter(|b| !used.contains(&b.id.as_str())) {
        let pids = with_descendants(&binding.all_pids(), procs);
        let shifted = status.adoptions.iter().any(|a| a.id == binding.id);
        let state = if binding.waiting {
            "waiting"
        } else if pids.is_empty() {
            "not_running"
        } else {
            "routed"
        };
        rows.push(json!({
            "iface": binding.iface, "app": binding.app, "name": name_of(binding),
            "kind": if shifted { "shifted" } else { "bound" },
            "id": if shifted { json!(binding.id) } else { Value::Null },
            "running": !pids.is_empty(), "pids": pids, "log_path": null,
            "status": state, "restore": binding.restore.unwrap_or(true), "network": binding.network,
            "running_choice": "ask", "error": null, "saved": false,
        }));
    }
    rows
}

fn route_row(
    route: &SavedRoute,
    _store: &Store,
    adoption_id: Option<String>,
    pids: &[u32],
    state: &str,
) -> Value {
    json!({
        "iface": route.iface, "app": route.app, "name": route.display_name(),
        "kind": if adoption_id.is_some() { "shifted" } else { "bound" },
        "id": adoption_id,
        "running": !pids.is_empty(), "pids": pids, "log_path": null,
        "status": state, "restore": route.restore, "network": route.network,
        "running_choice": route.running_choice, "error": route.error, "saved": true,
    })
}

/// The user's settings, with "reconnect on move" as the engine has it: it counts for every user of
/// the computer, so another user or an administrator may have set it.
fn settings_json(store: &Store, status: &EngineStatus) -> Value {
    let mut settings = store.settings_json();
    if let Some(engine) = status.settings {
        settings["reconnect_on_move"] = json!(engine.reconnect_on_move);
    }
    settings
}

/// Everything a snapshot needs, gathered by the bridge.
pub struct Inputs<'a> {
    pub nics: &'a [EngineNic],
    pub status: &'a EngineStatus,
    pub store: &'a Store,
    pub starting: &'a [(String, String)],
    pub rates: &'a RateTracker,
    pub procs: &'a [Proc],
    pub names: &'a HashMap<String, String>,
    pub user_sid: &'a str,
    pub daemon_connected: bool,
    pub engine: &'a EngineState,
}

pub fn assemble(inputs: &Inputs) -> Value {
    json!({
        "interfaces": adapter_rows(inputs.nics, inputs.status, inputs.store, inputs.rates, inputs.user_sid),
        "bindings": binding_rows(inputs.status, inputs.store, inputs.user_sid, inputs.procs, inputs.names, inputs.starting),
        "settings": settings_json(inputs.store, inputs.status),
        "recently_removed": inputs.store.recently_removed_json(),
        "notices": inputs.store.notices_json(),
        "daemon_connected": inputs.daemon_connected,
        "passwordless": false,
        "vpn_available": false,
        "dependencies": [],
        "platform": "windows",
        "engine": inputs.engine.to_json(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wincore::engine_api::{DirectionStats, EngineLimit, EngineSettings};

    fn nic(name: &str, kind: &str, up: bool, bindable: bool) -> EngineNic {
        EngineNic {
            name: name.into(),
            kind: kind.into(),
            up,
            bindable,
            ipv4_cidrs: vec!["192.168.1.4/24".into()],
            gateways: vec!["192.168.1.1".into()],
            ..EngineNic::default()
        }
    }

    fn binding(id: &str, iface: &str, app: &str, pids: &[u32], sid: &str) -> EngineBinding {
        EngineBinding {
            id: id.into(),
            iface: iface.into(),
            app: app.into(),
            app_name: app.rsplit('\\').next().unwrap().into(),
            pids: pids.to_vec(),
            owner_sid: sid.into(),
            ..EngineBinding::default()
        }
    }

    fn proc(pid: u32, ppid: u32) -> Proc {
        Proc {
            pid,
            ppid,
            exe: String::new(),
        }
    }

    #[test]
    fn rates_come_from_successive_totals_and_survive_resets() {
        let mut tracker = RateTracker::default();
        let sample = |down, up| BTreeMap::from([("Wi-Fi".to_string(), (down, up))]);
        tracker.update(&sample(1000, 100), 10.0);
        assert_eq!(
            tracker.rate("Wi-Fi"),
            Some(json!({"down": null, "up": null}))
        );
        tracker.update(&sample(3000, 300), 12.0);
        assert_eq!(
            tracker.rate("Wi-Fi"),
            Some(json!({"down": 1000.0, "up": 100.0}))
        );
        tracker.update(&sample(10, 10), 13.0);
        assert_eq!(
            tracker.rate("Wi-Fi"),
            Some(json!({"down": null, "up": null}))
        );
        tracker.update(&BTreeMap::new(), 14.0);
        assert_eq!(tracker.rate("Wi-Fi"), None);
    }

    #[test]
    fn the_wintun_adapter_and_idle_virtual_adapters_are_hidden() {
        let nics = vec![
            nic("Wi-Fi", "wifi", true, true),
            nic("InterMux", "vpn", true, true),
            nic("vEthernet (WSL)", "virtual", true, false),
            nic("Ethernet", "ethernet", false, false),
            nic("Ethernet 2", "ethernet", true, true),
            nic("Work VPN", "vpn", true, true),
        ];
        let rows = adapter_rows(
            &nics,
            &EngineStatus::default(),
            &Store::default(),
            &RateTracker::default(),
            "S-1-5-21-1",
        );
        let names: Vec<&str> = rows.iter().map(|r| r["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Ethernet 2", "Wi-Fi", "Work VPN"]);
        assert_eq!(rows[1]["state"], "up");
        assert_eq!(rows[1]["gateway"], "192.168.1.1");
        assert_eq!(rows[1]["has_namespace"], true);
        assert_eq!(
            (
                rows[1]["can_set_dns"].as_bool(),
                rows[1]["can_set_limit"].as_bool()
            ),
            (Some(true), Some(true))
        );
        assert_eq!(rows[1]["can_check_ip"], false);
    }

    #[test]
    fn a_bound_adapter_stays_listed_even_when_it_disappears() {
        let status = EngineStatus {
            bindings: vec![binding(
                "b1",
                "USB Ethernet",
                r"C:\a.exe",
                &[10],
                "S-1-5-21-1",
            )],
            ..EngineStatus::default()
        };
        let rows = adapter_rows(
            &[nic("Wi-Fi", "wifi", true, true)],
            &status,
            &Store::default(),
            &RateTracker::default(),
            "S-1-5-21-1",
        );
        assert_eq!(rows.len(), 2);
        assert_eq!(
            (rows[1]["name"].as_str(), rows[1]["state"].as_str()),
            (Some("USB Ethernet"), Some("missing"))
        );
        // another user's binding does not keep an adapter listed
        let rows = adapter_rows(
            &[nic("Wi-Fi", "wifi", true, true)],
            &status,
            &Store::default(),
            &RateTracker::default(),
            "S-1-5-21-2",
        );
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn dns_limits_and_rates_are_attached_to_their_adapter() {
        let mut status = EngineStatus::default();
        status.dns.insert("Wi-Fi".into(), vec!["1.1.1.1".into()]);
        status.limits.insert(
            "Wi-Fi".into(),
            EngineLimit {
                down: Some(5.0),
                up: None,
            },
        );
        let mut nics = vec![nic("Wi-Fi", "wifi", true, true)];
        nics[0].rx_bytes = 100;
        let counters = Counters {
            interfaces: HashMap::from([(
                "Wi-Fi".to_string(),
                DirectionStats {
                    rx_bytes: 7,
                    ..Default::default()
                },
            )]),
            ..Counters::default()
        };
        let mut tracker = RateTracker::default();
        tracker.update(&rate_samples(&nics, Some(&counters)), 1.0);
        nics[0].rx_bytes = 300;
        let counters = Counters {
            interfaces: HashMap::from([(
                "Wi-Fi".to_string(),
                DirectionStats {
                    rx_bytes: 27,
                    ..Default::default()
                },
            )]),
            ..Counters::default()
        };
        tracker.update(&rate_samples(&nics, Some(&counters)), 3.0);
        let row = &adapter_rows(&nics, &status, &Store::default(), &tracker, "S")[0];
        assert_eq!(row["dns"], json!(["1.1.1.1"]));
        assert_eq!(row["limit"], json!({"down": 5.0, "up": null}));
        assert_eq!(row["rates"]["down"], json!(100.0));
        assert_eq!(row["namespace_rates"]["down"], json!(10.0));
    }

    #[test]
    fn bindings_are_filtered_to_the_user_and_list_live_descendants() {
        let me = "S-1-5-21-1000";
        let status = EngineStatus {
            bindings: vec![
                binding("b1", "Wi-Fi", r"C:\Firefox\firefox.exe", &[100], me),
                binding(
                    "b2",
                    "Wi-Fi",
                    r"C:\Other\other.exe",
                    &[200],
                    "S-1-5-21-2000",
                ),
                binding("b3", "Wi-Fi", r"C:\Gone\gone.exe", &[300], me),
            ],
            adoptions: vec![binding(
                "deadbeef",
                "Ethernet",
                r"C:\Tool\tool.exe",
                &[400],
                me.to_lowercase().as_str(),
            )],
            ..EngineStatus::default()
        };
        let procs = [
            proc(100, 1),
            proc(101, 100),
            proc(102, 101),
            proc(200, 1),
            proc(400, 1),
            proc(500, 400),
            proc(600, 1),
        ];
        let names = HashMap::from([(r"c:\firefox\firefox.exe".to_string(), "Firefox".to_string())]);
        let rows = binding_rows(&status, &Store::default(), me, &procs, &names, &[]);
        assert_eq!(rows.len(), 3);
        assert_eq!(
            (rows[0]["name"].as_str(), rows[0]["kind"].as_str()),
            (Some("Firefox"), Some("bound"))
        );
        assert_eq!(rows[0]["pids"], json!([100, 101, 102]));
        assert_eq!(rows[0]["running"], true);
        assert_eq!(rows[0]["id"], Value::Null);
        assert_eq!(
            (
                rows[1]["name"].as_str(),
                rows[1]["running"].as_bool(),
                rows[1]["pids"].clone()
            ),
            (Some("gone.exe"), Some(false), json!([]))
        );
        assert_eq!(
            (rows[2]["kind"].as_str(), rows[2]["id"].as_str()),
            (Some("shifted"), Some("deadbeef"))
        );
        assert_eq!(rows[2]["pids"], json!([400, 500]));
    }

    #[test]
    fn an_app_whose_launcher_exited_is_still_running() {
        let me = "S-1-5-21-1000";
        let mut firefox = binding("b1", "Wi-Fi 2", r"C:\Firefox\firefox.exe", &[100], me);
        firefox.live_pids = vec![200];
        let status = EngineStatus {
            bindings: vec![firefox],
            ..EngineStatus::default()
        };
        let rows = binding_rows(
            &status,
            &Store::default(),
            me,
            &[proc(200, 100), proc(201, 200)],
            &HashMap::new(),
            &[],
        );
        assert_eq!(rows[0]["running"], true);
        assert_eq!(rows[0]["pids"], json!([200, 201]));
    }

    fn saved(app: &str, iface: &str) -> SavedRoute {
        SavedRoute::new(app, crate::wincore::launch::file_stem(app), iface)
    }

    #[test]
    fn lanes_with_saved_routes_keep_their_place_kind_and_wifi_name() {
        let me = "S-1-5-21-1";
        let mut store = Store::default();
        let mut firefox = saved(r"C:\Firefox\firefox.exe", "Wi-Fi");
        firefox.network = Some("mist".into());
        store.upsert(firefox);
        store.upsert(saved(r"C:\chat.exe", "USB LAN"));
        store.remember_adapter("Wi-Fi", "wifi", Some("mist"));
        store.remember_adapter("USB LAN", "usb", None);
        let mut usb = nic("USB LAN", "usb", false, false);
        usb.ipv4_cidrs.clear();
        let nics = vec![
            nic("Ethernet", "ethernet", true, true),
            usb,
            nic("Work VPN", "vpn", true, true),
            nic("Spare", "ethernet", false, false),
        ];
        let rows = adapter_rows(
            &nics,
            &EngineStatus::default(),
            &store,
            &RateTracker::default(),
            me,
        );
        let names: Vec<&str> = rows.iter().map(|r| r["name"].as_str().unwrap()).collect();
        // Wi-Fi is gone and USB LAN is down, yet both sort as if they were up; idle Spare is hidden.
        assert_eq!(names, ["Ethernet", "Wi-Fi", "USB LAN", "Work VPN"]);
        let wifi = &rows[1];
        assert_eq!(
            (wifi["state"].as_str(), wifi["kind"].as_str()),
            (Some("missing"), Some("wifi"))
        );
        assert_eq!(
            (wifi["ssid"].as_str(), wifi["title"].as_str()),
            (Some("mist"), Some("mist"))
        );
        assert_eq!(wifi["waiting"], true);
        assert_eq!(wifi["can_set_dns"], true);
        assert_eq!(wifi["can_check_ip"], false);
        let usb = &rows[2];
        assert_eq!(
            (
                usb["state"].as_str(),
                usb["title"].as_str(),
                usb["waiting"].as_bool()
            ),
            (Some("down"), Some("USB LAN"), Some(true))
        );
        assert_eq!(rows[0]["title"], "Ethernet");
        assert_eq!(rows[0]["ssid"], Value::Null);

        // With auto_restore off nothing waits: those routes are removed when the network goes.
        store.settings.auto_restore = false;
        let rows = adapter_rows(
            &nics,
            &EngineStatus::default(),
            &store,
            &RateTracker::default(),
            me,
        );
        assert_eq!(rows[1]["waiting"], false);
    }

    #[test]
    fn a_connected_wifi_lane_is_titled_by_its_network_and_can_check_ip_with_a_live_route() {
        let me = "S";
        let mut wifi = nic("Wi-Fi 2", "wifi", true, true);
        wifi.ssid = Some("mist".into());
        let mut status = EngineStatus::default();
        let rows = adapter_rows(
            std::slice::from_ref(&wifi),
            &status,
            &Store::default(),
            &RateTracker::default(),
            me,
        );
        assert_eq!(
            (rows[0]["title"].as_str(), rows[0]["can_check_ip"].as_bool()),
            (Some("mist"), Some(false))
        );
        status
            .bindings
            .push(binding("bind-1", "Wi-Fi 2", r"C:\a.exe", &[1], me));
        let rows = adapter_rows(
            std::slice::from_ref(&wifi),
            &status,
            &Store::default(),
            &RateTracker::default(),
            me,
        );
        assert_eq!(rows[0]["can_check_ip"], true);
        status.bindings[0].waiting = true;
        let rows = adapter_rows(
            &[wifi],
            &status,
            &Store::default(),
            &RateTracker::default(),
            me,
        );
        assert_eq!(
            (
                rows[0]["can_check_ip"].as_bool(),
                rows[0]["waiting"].as_bool()
            ),
            (Some(false), Some(true))
        );
    }

    #[test]
    fn binding_rows_merge_saved_routes_with_live_state() {
        let me = "S-1";
        let mut store = Store::default();
        let mut firefox = saved(r"C:\Firefox\firefox.exe", "Wi-Fi");
        firefox.name = "Firefox".into();
        firefox.network = Some("mist".into());
        firefox.running_choice = "adopt".into();
        store.routes.push(firefox);
        store.routes.push(saved(r"C:\Idle\idle.exe", "Wi-Fi"));
        let mut broken = saved(r"C:\Broken\broken.exe", "Ethernet");
        broken.error = Some("Could not start".into());
        store.routes.push(broken);
        store.routes.push(saved(r"C:\Tool\tool.exe", "Ethernet"));
        store.routes.push(saved(r"C:\Waits\waits.exe", "Wi-Fi"));
        store.routes.push(saved(r"C:\Pinned\pinned.exe", "Wi-Fi"));
        store.routes.push(saved(r"C:\New\new.exe", "Wi-Fi"));

        let mut status = EngineStatus::default();
        status.bindings.push(binding(
            "bind-1",
            "Wi-Fi",
            r"c:\firefox\FIREFOX.exe",
            &[100],
            me,
        ));
        let mut waiting = binding("bind-2", "Wi-Fi", r"C:\Waits\waits.exe", &[300], me);
        waiting.waiting = true;
        status.bindings.push(waiting);
        status.bindings.push(binding(
            "bind-3",
            "Wi-Fi",
            r"C:\Legacy\legacy.exe",
            &[400],
            me,
        ));
        status.bindings.push(binding(
            "bind-4",
            "Wi-Fi",
            r"C:\Firefox\firefox.exe",
            &[999],
            "S-other",
        ));
        status.adoptions.push(binding(
            "deadbeef",
            "Ethernet",
            r"C:\Tool\tool.exe",
            &[200],
            me,
        ));
        let mut pin = binding("pin-1", "Wi-Fi", r"C:\Pinned\pinned.exe", &[], me);
        pin.live_pids = vec![500];
        status.pins.push(pin);
        let procs = [
            proc(100, 1),
            proc(101, 100),
            proc(200, 1),
            proc(300, 1),
            proc(400, 1),
            proc(500, 1),
        ];
        let starting = [("Wi-Fi".to_string(), r"C:\New\new.exe".to_string())];
        let rows = binding_rows(&status, &store, me, &procs, &HashMap::new(), &starting);
        let summary: Vec<(String, String, bool)> = rows
            .iter()
            .map(|r| {
                (
                    r["name"].as_str().unwrap().to_string(),
                    r["status"].as_str().unwrap().to_string(),
                    r["saved"].as_bool().unwrap(),
                )
            })
            .collect();
        let expect = |n: &str, s: &str, saved: bool| (n.to_string(), s.to_string(), saved);
        assert_eq!(
            summary,
            vec![
                expect("Firefox", "routed", true),
                expect("idle", "not_running", true),
                expect("broken", "failed", true),
                expect("tool", "routed", true),
                expect("waits", "waiting", true),
                expect("pinned", "routed", true),
                expect("new", "starting", true),
                expect("legacy.exe", "routed", false),
            ]
        );
        assert_eq!(rows[0]["pids"], json!([100, 101]));
        assert_eq!(
            (
                rows[0]["network"].as_str(),
                rows[0]["running_choice"].as_str()
            ),
            (Some("mist"), Some("adopt"))
        );
        assert_eq!(
            (rows[0]["restore"].as_bool(), rows[0]["kind"].as_str()),
            (Some(true), Some("bound"))
        );
        assert_eq!(
            (rows[1]["running"].as_bool(), rows[1]["pids"].clone()),
            (Some(false), json!([]))
        );
        assert_eq!(rows[2]["error"], "Could not start");
        assert_eq!(
            (rows[3]["kind"].as_str(), rows[3]["id"].as_str()),
            (Some("shifted"), Some("deadbeef"))
        );
        assert_eq!(rows[5]["pids"], json!([500]));
        assert_eq!(rows[7]["running_choice"], "ask");
    }

    #[test]
    fn the_snapshot_carries_settings_recently_removed_and_notices() {
        let engine = EngineState::assess(true, true, Some("3.0.0-beta.1".into()), "3.0.0-beta.1");
        let mut store = Store::default();
        store.settings.route_on_start = true;
        let mut firefox = saved(r"C:\Firefox\firefox.exe", "Wi-Fi");
        firefox.network = Some("mist".into());
        store.upsert(firefox);
        store.remove_to_recent("Wi-Fi", r"C:\Firefox\firefox.exe", 1_765_000_000);
        store.push_notice(
            "mist is back. Firefox is routed through it again.".into(),
            None,
        );
        store.push_notice(
            "Firefox route removed.".into(),
            Some(json!({"op": "restore_route", "args": {"iface": "Wi-Fi", "app": "x"}})),
        );
        let value = assemble(&Inputs {
            nics: &[],
            status: &EngineStatus::default(),
            store: &store,
            starting: &[],
            rates: &RateTracker::default(),
            procs: &[],
            names: &HashMap::new(),
            user_sid: "S",
            daemon_connected: true,
            engine: &engine,
        });
        assert_eq!(
            value["settings"],
            json!({"auto_restore": true, "route_on_start": true, "reconnect_on_move": true})
        );
        assert_eq!(
            value["recently_removed"],
            json!([{"app": r"C:\Firefox\firefox.exe", "name": "firefox", "iface": "Wi-Fi", "network": "mist", "removed_at": 1_765_000_000}])
        );
        assert_eq!(
            value["notices"][0],
            json!({"id": 1, "text": "mist is back. Firefox is routed through it again.", "undo": null})
        );
        assert_eq!(value["notices"][1]["id"], 2);
        assert_eq!(value["notices"][1]["undo"]["op"], "restore_route");
    }

    #[test]
    fn descendants_handle_cycles_and_missing_parents() {
        let procs = [proc(1, 2), proc(2, 1), proc(3, 3)];
        assert_eq!(with_descendants(&[1], &procs), [1, 2]);
        assert_eq!(with_descendants(&[9], &procs), Vec::<u32>::new());
        assert_eq!(with_descendants(&[3], &procs), [3]);
    }

    #[test]
    fn engine_state_needs_setup_when_missing_or_outdated() {
        let current = EngineState::assess(true, true, Some("3.0.0-beta.1".into()), "3.0.0-beta.1");
        assert!(!current.needs_setup);
        assert!(EngineState::assess(false, false, None, "3.0.0-beta.1").needs_setup);
        assert!(
            EngineState::assess(true, true, Some("3.0.0-beta.0".into()), "3.0.0-beta.1")
                .needs_setup
        );
        // installed but not answering yet: not a reason to ask for setup
        assert!(!EngineState::assess(true, false, None, "3.0.0-beta.1").needs_setup);
        // installed, stopped, and older than this exe: the next setup replaces it
        assert!(
            EngineState::assess(true, false, Some("3.0.0-beta.0".into()), "3.0.0-beta.1")
                .needs_setup
        );
        assert_eq!(current.to_json()["version"], "3.0.0-beta.1");
    }

    #[test]
    fn os_adapters_are_a_fallback_with_guessed_kinds() {
        let os = [
            OsAdapter {
                name: "Wi-Fi".into(),
                description: "Intel Wireless".into(),
                if_type: 71,
                up: true,
                ipv4: vec!["10.0.0.2/24".into()],
                gateway: Some("10.0.0.1".into()),
                dns: vec![],
            },
            OsAdapter {
                name: "vEthernet".into(),
                description: "Hyper-V".into(),
                if_type: 6,
                up: true,
                ipv4: vec!["172.1.1.1/24".into()],
                ..OsAdapter::default()
            },
            OsAdapter {
                name: "Down".into(),
                if_type: 6,
                up: false,
                ..OsAdapter::default()
            },
        ];
        let list = nics(None, &os);
        assert_eq!((list[0].kind.as_str(), list[0].bindable), ("wifi", true));
        assert_eq!(
            (list[1].kind.as_str(), list[1].bindable),
            ("virtual", false)
        );
        assert!(!list[2].bindable);
        assert_eq!(nics(Some(vec![nic("X", "vpn", true, true)]), &os).len(), 1);
    }

    #[test]
    fn a_shared_setting_is_shown_as_the_engine_has_it() {
        let store = Store::default();
        let mut status = EngineStatus::default();
        assert_eq!(settings_json(&store, &status)["reconnect_on_move"], true);
        status.settings = Some(EngineSettings {
            reconnect_on_move: false,
        });
        let shown = settings_json(&store, &status);
        assert_eq!(shown["reconnect_on_move"], false);
        assert_eq!(shown["auto_restore"], true);
    }

    #[test]
    fn the_snapshot_carries_the_windows_fields() {
        let engine = EngineState::assess(true, true, Some("3.0.0-beta.1".into()), "3.0.0-beta.1");
        let status = EngineStatus::default();
        let value = assemble(&Inputs {
            nics: &[nic("Wi-Fi", "wifi", true, true)],
            status: &status,
            store: &Store::default(),
            starting: &[],
            rates: &RateTracker::default(),
            procs: &[],
            names: &HashMap::new(),
            user_sid: "S",
            daemon_connected: true,
            engine: &engine,
        });
        assert_eq!(value["platform"], "windows");
        assert_eq!(value["passwordless"], false);
        assert_eq!(value["vpn_available"], false);
        assert_eq!(value["dependencies"], json!([]));
        assert_eq!(value["engine"]["needs_setup"], false);
        assert_eq!(value["daemon_connected"], true);
        assert_eq!(value["interfaces"].as_array().unwrap().len(), 1);
    }
}

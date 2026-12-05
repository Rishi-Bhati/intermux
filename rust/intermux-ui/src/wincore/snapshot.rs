//! Builds the bridge's `snapshot` reply from plain data: adapters from the engine (or the
//! operating system when the engine is not there), bindings filtered to one user, and the engine
//! setup state. Nothing here calls Windows, so the shapes are tested on any host.

use crate::wincore::engine_api::{Counters, EngineBinding, EngineNic, EngineStatus};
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
                    (Some((down - d0) as f64 / elapsed), Some((up - u0) as f64 / elapsed))
                }
                _ => (None, None),
            };
            self.rates.insert(name.clone(), rate);
            self.last.insert(name.clone(), (now, down, up));
        }
    }

    /// `{"down", "up"}` bytes per second, or `None` for a name that was not sampled.
    pub fn rate(&self, name: &str) -> Option<Value> {
        self.rates.get(name).map(|&(down, up)| json!({"down": down, "up": up}))
    }
}

/// A rough adapter kind from the Windows interface type and the adapter's names.
pub fn guess_kind(if_type: u32, name: &str, description: &str) -> &'static str {
    let text = format!("{name} {description}").to_lowercase();
    let has = |words: &[&str]| words.iter().any(|w| text.contains(w));
    if has(&["wireguard", "wintun", "openvpn", "tap-windows", "nordlynx", "tailscale", "vpn", "wan miniport"])
        || matches!(if_type, 131 | 23)
    {
        "vpn"
    } else if has(&["hyper-v", "vethernet", "vmware", "virtualbox", "vbox", "wsl", "docker", "loopback"]) || if_type == 24 {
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
pub fn rate_samples(nics: &[EngineNic], counters: Option<&Counters>) -> BTreeMap<String, (u64, u64)> {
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

/// The rows of the Routes page: adapters worth a lane (physical or VPN links that are up, plus any
/// link an app is bound to), routable ones first, then by kind and name.
pub fn adapter_rows(nics: &[EngineNic], status: &EngineStatus, rates: &RateTracker, user_sid: &str) -> Vec<Value> {
    let mut remembered: Vec<&str> = Vec::new();
    for binding in status.bindings.iter().chain(&status.adoptions).filter(|b| owned_by(b, user_sid)) {
        if !remembered.contains(&binding.iface.as_str()) {
            remembered.push(&binding.iface);
        }
    }
    let mut chosen: Vec<&EngineNic> = nics
        .iter()
        .filter(|nic| !is_hidden(&nic.name))
        .filter(|nic| nic.kind != "virtual" || remembered.contains(&nic.name.as_str()))
        .filter(|nic| nic.up || remembered.contains(&nic.name.as_str()))
        .collect();
    chosen.sort_by_key(|nic| {
        let rank = KIND_ORDER.iter().position(|k| *k == nic.kind).unwrap_or(KIND_ORDER.len());
        (!nic.bindable, rank, nic.name.to_lowercase())
    });
    let mut rows: Vec<Value> = chosen.iter().map(|nic| row(nic, status, rates)).collect();
    for name in remembered {
        if !nics.iter().any(|nic| nic.name.eq_ignore_ascii_case(name)) && !is_hidden(name) {
            rows.push(json!({
                "name": name, "kind": "other", "state": "missing", "bindable": false,
                "ipv4": [], "gateway": null, "dns": status.dns.get(name).cloned().unwrap_or_default(),
                "limit": limit(status, name), "rates": null, "namespace_rates": null,
                "has_namespace": false,
            }));
        }
    }
    rows
}

fn limit(status: &EngineStatus, name: &str) -> Value {
    status
        .limits
        .get(name)
        .map_or(Value::Null, |limit| json!({"down": limit.down, "up": limit.up}))
}

fn row(nic: &EngineNic, status: &EngineStatus, rates: &RateTracker) -> Value {
    json!({
        "name": nic.name,
        "kind": if nic.kind.is_empty() { "other" } else { nic.kind.as_str() },
        "state": if nic.up { "up" } else { "down" },
        "bindable": nic.bindable,
        "ipv4": nic.ipv4_cidrs,
        "gateway": nic.gateways.first(),
        "dns": status.dns.get(&nic.name).cloned().unwrap_or_default(),
        "limit": limit(status, &nic.name),
        "rates": rates.rate(&nic.name),
        "namespace_rates": rates.rate(&format!("bound/{}", nic.name)),
        "has_namespace": false,
    })
}

fn owned_by(binding: &EngineBinding, user_sid: &str) -> bool {
    !binding.owner_sid.is_empty() && binding.owner_sid.eq_ignore_ascii_case(user_sid)
}

/// `pids` plus every live descendant of them in `procs`, in ascending order.
pub fn with_descendants(pids: &[u32], procs: &[Proc]) -> Vec<u32> {
    let mut found: HashSet<u32> = pids.iter().copied().filter(|pid| procs.iter().any(|p| p.pid == *pid)).collect();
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

/// The window's binding rows for one user: routed apps (`bound`) and shifted sessions (`shifted`).
/// `names` maps a lower-cased app path to the name shown for it.
pub fn binding_rows(status: &EngineStatus, user_sid: &str, procs: &[Proc], names: &HashMap<String, String>) -> Vec<Value> {
    let mut rows = Vec::new();
    for (list, kind) in [(&status.bindings, "bound"), (&status.adoptions, "shifted")] {
        for binding in list.iter().filter(|b| owned_by(b, user_sid)) {
            let pids = with_descendants(&binding.all_pids(), procs);
            let name = names
                .get(&binding.app.to_lowercase())
                .cloned()
                .or_else(|| (!binding.app_name.is_empty()).then(|| binding.app_name.clone()))
                .unwrap_or_else(|| binding.app.clone());
            rows.push(json!({
                "iface": binding.iface, "app": binding.app, "name": name,
                "kind": kind, "id": if kind == "shifted" { json!(binding.id) } else { Value::Null },
                "running": !pids.is_empty(), "pids": pids, "log_path": null,
            }));
        }
    }
    rows
}

/// Everything a snapshot needs, gathered by the bridge.
pub struct Inputs<'a> {
    pub nics: &'a [EngineNic],
    pub status: &'a EngineStatus,
    pub rates: &'a RateTracker,
    pub procs: &'a [Proc],
    pub names: &'a HashMap<String, String>,
    pub user_sid: &'a str,
    pub daemon_connected: bool,
    pub engine: &'a EngineState,
}

pub fn assemble(inputs: &Inputs) -> Value {
    json!({
        "interfaces": adapter_rows(inputs.nics, inputs.status, inputs.rates, inputs.user_sid),
        "bindings": binding_rows(inputs.status, inputs.user_sid, inputs.procs, inputs.names),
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
    use crate::wincore::engine_api::{DirectionStats, EngineLimit};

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
        Proc { pid, ppid, exe: String::new() }
    }

    #[test]
    fn rates_come_from_successive_totals_and_survive_resets() {
        let mut tracker = RateTracker::default();
        let sample = |down, up| BTreeMap::from([("Wi-Fi".to_string(), (down, up))]);
        tracker.update(&sample(1000, 100), 10.0);
        assert_eq!(tracker.rate("Wi-Fi"), Some(json!({"down": null, "up": null})));
        tracker.update(&sample(3000, 300), 12.0);
        assert_eq!(tracker.rate("Wi-Fi"), Some(json!({"down": 1000.0, "up": 100.0})));
        tracker.update(&sample(10, 10), 13.0);
        assert_eq!(tracker.rate("Wi-Fi"), Some(json!({"down": null, "up": null})));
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
        let rows = adapter_rows(&nics, &EngineStatus::default(), &RateTracker::default(), "S-1-5-21-1");
        let names: Vec<&str> = rows.iter().map(|r| r["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["Ethernet 2", "Wi-Fi", "Work VPN"]);
        assert_eq!(rows[1]["state"], "up");
        assert_eq!(rows[1]["gateway"], "192.168.1.1");
        assert_eq!(rows[1]["has_namespace"], false);
    }

    #[test]
    fn a_bound_adapter_stays_listed_even_when_it_disappears() {
        let status = EngineStatus {
            bindings: vec![binding("b1", "USB Ethernet", r"C:\a.exe", &[10], "S-1-5-21-1")],
            ..EngineStatus::default()
        };
        let rows = adapter_rows(&[nic("Wi-Fi", "wifi", true, true)], &status, &RateTracker::default(), "S-1-5-21-1");
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[1]["name"].as_str(), rows[1]["state"].as_str()), (Some("USB Ethernet"), Some("missing")));
        // another user's binding does not keep an adapter listed
        let rows = adapter_rows(&[nic("Wi-Fi", "wifi", true, true)], &status, &RateTracker::default(), "S-1-5-21-2");
        assert_eq!(rows.len(), 1);
    }

    #[test]
    fn dns_limits_and_rates_are_attached_to_their_adapter() {
        let mut status = EngineStatus::default();
        status.dns.insert("Wi-Fi".into(), vec!["1.1.1.1".into()]);
        status.limits.insert("Wi-Fi".into(), EngineLimit { down: Some(5.0), up: None });
        let mut nics = vec![nic("Wi-Fi", "wifi", true, true)];
        nics[0].rx_bytes = 100;
        let counters = Counters {
            interfaces: HashMap::from([("Wi-Fi".to_string(), DirectionStats { rx_bytes: 7, ..Default::default() })]),
            ..Counters::default()
        };
        let mut tracker = RateTracker::default();
        tracker.update(&rate_samples(&nics, Some(&counters)), 1.0);
        nics[0].rx_bytes = 300;
        let counters = Counters {
            interfaces: HashMap::from([("Wi-Fi".to_string(), DirectionStats { rx_bytes: 27, ..Default::default() })]),
            ..Counters::default()
        };
        tracker.update(&rate_samples(&nics, Some(&counters)), 3.0);
        let row = &adapter_rows(&nics, &status, &tracker, "S")[0];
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
                binding("b2", "Wi-Fi", r"C:\Other\other.exe", &[200], "S-1-5-21-2000"),
                binding("b3", "Wi-Fi", r"C:\Gone\gone.exe", &[300], me),
            ],
            adoptions: vec![binding("deadbeef", "Ethernet", r"C:\Tool\tool.exe", &[400], me.to_lowercase().as_str())],
            ..EngineStatus::default()
        };
        let procs = [proc(100, 1), proc(101, 100), proc(102, 101), proc(200, 1), proc(400, 1), proc(500, 400), proc(600, 1)];
        let names = HashMap::from([(r"c:\firefox\firefox.exe".to_string(), "Firefox".to_string())]);
        let rows = binding_rows(&status, me, &procs, &names);
        assert_eq!(rows.len(), 3);
        assert_eq!((rows[0]["name"].as_str(), rows[0]["kind"].as_str()), (Some("Firefox"), Some("bound")));
        assert_eq!(rows[0]["pids"], json!([100, 101, 102]));
        assert_eq!(rows[0]["running"], true);
        assert_eq!(rows[0]["id"], Value::Null);
        assert_eq!((rows[1]["name"].as_str(), rows[1]["running"].as_bool(), rows[1]["pids"].clone()), (Some("gone.exe"), Some(false), json!([])));
        assert_eq!((rows[2]["kind"].as_str(), rows[2]["id"].as_str()), (Some("shifted"), Some("deadbeef")));
        assert_eq!(rows[2]["pids"], json!([400, 500]));
    }

    #[test]
    fn an_app_whose_launcher_exited_is_still_running() {
        let me = "S-1-5-21-1000";
        let mut firefox = binding("b1", "Wi-Fi 2", r"C:\Firefox\firefox.exe", &[100], me);
        firefox.live_pids = vec![200];
        let status = EngineStatus { bindings: vec![firefox], ..EngineStatus::default() };
        let rows = binding_rows(&status, me, &[proc(200, 100), proc(201, 200)], &HashMap::new());
        assert_eq!(rows[0]["running"], true);
        assert_eq!(rows[0]["pids"], json!([200, 201]));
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
        assert!(EngineState::assess(true, true, Some("3.0.0-beta.0".into()), "3.0.0-beta.1").needs_setup);
        // installed but not answering yet: not a reason to ask for setup
        assert!(!EngineState::assess(true, false, None, "3.0.0-beta.1").needs_setup);
        // installed, stopped, and older than this exe: the next setup replaces it
        assert!(EngineState::assess(true, false, Some("3.0.0-beta.0".into()), "3.0.0-beta.1").needs_setup);
        assert_eq!(current.to_json()["version"], "3.0.0-beta.1");
    }

    #[test]
    fn os_adapters_are_a_fallback_with_guessed_kinds() {
        let os = [
            OsAdapter { name: "Wi-Fi".into(), description: "Intel Wireless".into(), if_type: 71, up: true, ipv4: vec!["10.0.0.2/24".into()], gateway: Some("10.0.0.1".into()), dns: vec![] },
            OsAdapter { name: "vEthernet".into(), description: "Hyper-V".into(), if_type: 6, up: true, ipv4: vec!["172.1.1.1/24".into()], ..OsAdapter::default() },
            OsAdapter { name: "Down".into(), if_type: 6, up: false, ..OsAdapter::default() },
        ];
        let list = nics(None, &os);
        assert_eq!((list[0].kind.as_str(), list[0].bindable), ("wifi", true));
        assert_eq!((list[1].kind.as_str(), list[1].bindable), ("virtual", false));
        assert!(!list[2].bindable);
        assert_eq!(nics(Some(vec![nic("X", "vpn", true, true)]), &os).len(), 1);
    }

    #[test]
    fn the_snapshot_carries_the_windows_fields() {
        let engine = EngineState::assess(true, true, Some("3.0.0-beta.1".into()), "3.0.0-beta.1");
        let status = EngineStatus::default();
        let value = assemble(&Inputs {
            nics: &[nic("Wi-Fi", "wifi", true, true)],
            status: &status,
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

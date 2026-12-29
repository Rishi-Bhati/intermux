//! The engine pipe's request and reply formats, and typed readers for the replies the bridge uses.

use crate::wincore::protocol::BridgeError;
use serde::{Deserialize, Deserializer};
use serde_json::{Value, json};
use std::collections::HashMap;

/// Windows lets only administrators and SYSTEM make a pipe under this prefix.
pub const PIPE_NAME: &str = r"\\.\pipe\ProtectedPrefix\Administrators\InterMux\engine";
/// FILE_GENERIC_READ | FILE_WRITE_DATA | FILE_WRITE_ATTRIBUTES. `GENERIC_WRITE` is refused by the pipe's ACL.
pub const CLIENT_ACCESS: u32 = 0x0012_018B;
pub const SERVICE_NAME: &str = "InterMuxEngine";
/// The largest reply line read from the engine.
pub const MAX_REPLY: usize = 8 * 1024 * 1024;

/// One request line: `{"v":1,"action":...,"params":...}` and a newline.
pub fn request_line(action: &str, params: Value) -> Vec<u8> {
    let mut line = json!({"v": 1, "action": action, "params": params})
        .to_string()
        .into_bytes();
    line.push(b'\n');
    line
}

/// The engine's error body.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineError {
    pub code: String,
    pub message: String,
    pub data: Value,
}

impl From<EngineError> for BridgeError {
    fn from(error: EngineError) -> Self {
        let mut out = BridgeError::new(&error.code, error.message);
        if !error.data.is_null() {
            out = out.with_data(error.data);
        }
        out
    }
}

/// Reads one reply line: `Ok(data)` for `{"ok":true,...}`, the error body for `{"ok":false,...}`.
pub fn parse_response(line: &[u8]) -> Result<Value, EngineError> {
    let bad = |message: &str| EngineError {
        code: "internal".into(),
        message: message.into(),
        data: Value::Null,
    };
    let value: Value = serde_json::from_slice(line)
        .map_err(|_| bad("The InterMux engine sent an unreadable reply."))?;
    match value.get("ok").and_then(Value::as_bool) {
        Some(true) => Ok(value.get("data").cloned().unwrap_or(Value::Null)),
        Some(false) => {
            let error = value.get("error").cloned().unwrap_or(Value::Null);
            Err(EngineError {
                code: error["code"].as_str().unwrap_or("internal").to_string(),
                message: error["message"]
                    .as_str()
                    .unwrap_or("The InterMux engine reported an error.")
                    .to_string(),
                data: error["data"].clone(),
            })
        }
        None => Err(bad("The InterMux engine sent an unexpected reply.")),
    }
}

fn null_default<'de, D, T>(deserializer: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Default + Deserialize<'de>,
{
    Ok(Option::<T>::deserialize(deserializer)?.unwrap_or_default())
}

/// One adapter from the engine's `interfaces` reply.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct EngineNic {
    pub name: String,
    pub description: String,
    pub kind: String,
    pub up: bool,
    pub bindable: bool,
    #[serde(deserialize_with = "null_default")]
    pub ipv4_cidrs: Vec<String>,
    #[serde(deserialize_with = "null_default")]
    pub gateways: Vec<String>,
    #[serde(deserialize_with = "null_default")]
    pub dns_servers: Vec<String>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub default_route: bool,
    /// The Wi-Fi network the adapter is on; `None` when not Wi-Fi, not connected or unknown.
    pub ssid: Option<String>,
}

pub fn parse_interfaces(data: &Value) -> Vec<EngineNic> {
    serde_json::from_value(data["interfaces"].clone()).unwrap_or_default()
}

/// A binding or an adoption from the engine's `status` reply.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct EngineBinding {
    pub id: String,
    pub iface: String,
    pub app: String,
    pub app_name: String,
    #[serde(deserialize_with = "null_default")]
    pub pids: Vec<u32>,
    pub owner_sid: String,
    pub created_at: String,
    /// Every process the engine routes for this record right now (launched PIDs, processes
    /// running the bound executable, and their children). Older engines do not send it.
    #[serde(deserialize_with = "null_default")]
    pub live_pids: Vec<u32>,
    /// Per-route flags; older engines do not send them (`None`).
    pub restore: Option<bool>,
    pub network: Option<String>,
    /// The route's network is gone and its traffic is blocked until it returns.
    pub waiting: bool,
}

impl EngineBinding {
    /// The launched PIDs and the live ones, sorted and without duplicates. A launcher that exits
    /// at once (Firefox) leaves only the live list pointing at the real app.
    pub fn all_pids(&self) -> Vec<u32> {
        let mut pids: Vec<u32> = self.pids.iter().chain(&self.live_pids).copied().collect();
        pids.sort_unstable();
        pids.dedup();
        pids
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct EngineLimit {
    pub down: Option<f64>,
    pub up: Option<f64>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct EngineSettings {
    pub reconnect_on_move: bool,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct EngineStatus {
    #[serde(deserialize_with = "null_default")]
    pub bindings: Vec<EngineBinding>,
    #[serde(deserialize_with = "null_default")]
    pub adoptions: Vec<EngineBinding>,
    /// Persistent executable rules (route_on_start), same shape without `pids`.
    #[serde(deserialize_with = "null_default")]
    pub pins: Vec<EngineBinding>,
    #[serde(deserialize_with = "null_default")]
    pub dns: HashMap<String, Vec<String>>,
    #[serde(deserialize_with = "null_default")]
    pub limits: HashMap<String, EngineLimit>,
    /// Persisted engine settings; older engines omit this (`None`).
    pub settings: Option<EngineSettings>,
    /// The engine's run id and newest event id, so the bridge asks for events only when there are new ones.
    pub events_boot: String,
    pub events_last: u64,
}

pub fn parse_status(data: &Value) -> EngineStatus {
    serde_json::from_value(data.clone()).unwrap_or_default()
}

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct DirectionStats {
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub rx_bps: f64,
    pub tx_bps: f64,
    pub active_flows: i64,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Counters {
    #[serde(deserialize_with = "null_default")]
    pub interfaces: HashMap<String, DirectionStats>,
    #[serde(deserialize_with = "null_default")]
    pub bindings: HashMap<String, DirectionStats>,
}

pub fn parse_counters(data: &Value) -> Counters {
    serde_json::from_value(data.clone()).unwrap_or_default()
}

/// An event from the engine's `events` reply: what happened to a route (network lost, back, moved,
/// removed), or that the engine began with a new folder.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct EngineEvent {
    pub id: u64,
    pub time: i64,
    pub kind: String,
    pub route_id: String,
    pub route_kind: String,
    pub app: String,
    pub app_name: String,
    pub iface: String,
    pub from_iface: String,
    pub network: Option<String>,
    pub owner_sid: String,
    /// Where the replaced folder is now.
    pub folder: String,
}

/// `(boot, events)` from an `events` reply.
pub fn parse_events(data: &Value) -> (String, Vec<EngineEvent>) {
    let boot = data["boot"].as_str().unwrap_or_default().to_string();
    let events = serde_json::from_value(data["events"].clone()).unwrap_or_default();
    (boot, events)
}

/// The engine's version from a `ping` reply.
pub fn ping_version(data: &Value) -> Option<String> {
    data["version"].as_str().map(str::to_string)
}

/// The `bind_register` params for a process started suspended.
pub fn bind_register_params(iface: &str, app: &str, pid: u32, dns: &Value, limit: &Value) -> Value {
    let mut params = json!({"iface": iface, "app": app, "pids": [pid], "dns": dns});
    if !limit.is_null() {
        params["limit"] = limit.clone();
    }
    params
}

/// Adds the per-route flags to `bind_register` / `adopt_pids` / `move_route` params.
pub fn with_route_flags(mut params: Value, restore: bool, network: Option<&str>) -> Value {
    params["restore"] = json!(restore);
    params["network"] = json!(network);
    params
}

/// The `move_route` params for moving a live route to `iface` in one step.
pub fn move_route_params(
    id: &str,
    iface: &str,
    pids: &[u32],
    restore: bool,
    network: Option<&str>,
) -> Value {
    with_route_flags(
        json!({"id": id, "iface": iface, "pids": pids}),
        restore,
        network,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_are_one_json_line() {
        let line = request_line("ping", json!({}));
        assert!(line.ends_with(b"\n"));
        let value: Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(value, json!({"v": 1, "action": "ping", "params": {}}));
        assert_eq!(line.iter().filter(|&&b| b == b'\n').count(), 1);
    }

    #[test]
    fn replies_split_into_data_and_error() {
        let ok = parse_response(br#"{"ok":true,"data":{"pong":true,"version":"3.0.0-beta.1"}}"#)
            .unwrap();
        assert_eq!(ping_version(&ok).as_deref(), Some("3.0.0-beta.1"));
        let error = parse_response(
            br#"{"ok":false,"error":{"code":"not_found","message":"no such adapter","data":null}}"#,
        )
        .unwrap_err();
        assert_eq!(
            (error.code.as_str(), error.message.as_str()),
            ("not_found", "no such adapter")
        );
        let bridged: BridgeError = error.into();
        assert_eq!(bridged.code, "not_found");
        assert!(bridged.data.is_none());
        assert_eq!(parse_response(b"{}").unwrap_err().code, "internal");
        assert_eq!(parse_response(b"garbage").unwrap_err().code, "internal");
        assert_eq!(parse_response(br#"{"ok":true}"#).unwrap(), Value::Null);
    }

    #[test]
    fn interfaces_tolerate_null_lists() {
        let data = json!({"interfaces": [
            {"name": "Wi-Fi", "kind": "wifi", "up": true, "bindable": true,
             "ipv4_cidrs": ["192.168.1.4/24"], "gateways": ["192.168.1.1"], "dns_servers": null,
             "rx_bytes": 10, "tx_bytes": 20, "default_route": true},
            {"name": "Loop", "ipv4_cidrs": null},
        ]});
        let nics = parse_interfaces(&data);
        assert_eq!(nics.len(), 2);
        assert_eq!(nics[0].gateways, ["192.168.1.1"]);
        assert!(nics[0].dns_servers.is_empty());
        assert_eq!((nics[0].rx_bytes, nics[0].tx_bytes), (10, 20));
        assert!(nics[1].ipv4_cidrs.is_empty());
        assert!(parse_interfaces(&json!({"interfaces": null})).is_empty());
        assert!(parse_interfaces(&Value::Null).is_empty());
    }

    #[test]
    fn status_and_counters_read_the_engine_shapes() {
        let status = parse_status(&json!({
            "bindings": [{"id": "bind-1", "iface": "Wi-Fi", "app": "C:\\a.exe", "app_name": "a.exe", "pids": [4, 8], "owner_sid": "S-1-5-21-1"}],
            "adoptions": null,
            "dns": {"Wi-Fi": ["1.1.1.1"]},
            "limits": {"Wi-Fi": {"down": 5.0, "up": null}},
        }));
        assert_eq!(status.bindings[0].pids, [4, 8]);
        assert!(status.adoptions.is_empty());
        assert_eq!(status.dns["Wi-Fi"], ["1.1.1.1"]);
        assert_eq!(
            status.limits["Wi-Fi"],
            EngineLimit {
                down: Some(5.0),
                up: None
            }
        );
        let counters = parse_counters(
            &json!({"t_ms": 1, "interfaces": {"Wi-Fi": {"rx_bytes": 5, "tx_bytes": 6, "rx_bps": 1.5, "tx_bps": 2.5, "active_flows": 3}}, "bindings": {}, "pids": {}}),
        );
        assert_eq!(counters.interfaces["Wi-Fi"].rx_bytes, 5);
        assert_eq!(counters.interfaces["Wi-Fi"].active_flows, 3);
    }

    #[test]
    fn bind_register_carries_the_pid_and_optional_limit() {
        let params = bind_register_params("Wi-Fi", r"C:\a.exe", 42, &json!("auto"), &Value::Null);
        assert_eq!(params["pids"], json!([42]));
        assert!(params.get("limit").is_none());
        let params = bind_register_params(
            "Wi-Fi",
            r"C:\a.exe",
            42,
            &json!(["1.1.1.1"]),
            &json!({"down": 5.0, "up": null}),
        );
        assert_eq!(params["limit"], json!({"down": 5.0, "up": null}));
    }

    #[test]
    fn flags_pins_ssid_and_events_are_read() {
        let nics = parse_interfaces(
            &json!({"interfaces": [{"name": "Wi-Fi", "ssid": "mist"}, {"name": "Ethernet", "ssid": null}]}),
        );
        assert_eq!(nics[0].ssid.as_deref(), Some("mist"));
        assert_eq!(nics[1].ssid, None);
        let status = parse_status(&json!({
            "bindings": [{"id": "bind-1", "iface": "Wi-Fi", "app": "C:\\a.exe", "restore": false, "network": "mist", "waiting": true}],
            "pins": [{"id": "pin-1", "iface": "Wi-Fi", "app": "C:\\a.exe", "live_pids": [7], "restore": true, "network": null}],
        }));
        let b = &status.bindings[0];
        assert_eq!(
            (b.restore, b.network.as_deref(), b.waiting),
            (Some(false), Some("mist"), true)
        );
        assert_eq!(status.pins[0].live_pids, [7]);
        // an old engine sends no flags
        assert_eq!(
            parse_status(&json!({"bindings": [{"id": "b"}]})).bindings[0].restore,
            None
        );
        let status = parse_status(&json!({"events_boot": "ab", "events_last": 4}));
        assert_eq!((status.events_boot.as_str(), status.events_last), ("ab", 4));
        let (boot, events) = parse_events(&json!({"boot": "ab", "last_id": 2, "events": [
            {"id": 2, "time": 5, "kind": "moved", "app": "C:\\a.exe", "iface": "Wi-Fi 2", "from_iface": "Wi-Fi", "network": "mist"}]}));
        assert_eq!(boot, "ab");
        assert_eq!((events[0].id, events[0].from_iface.as_str()), (2, "Wi-Fi"));
        assert!(parse_events(&Value::Null).1.is_empty());
        let params = with_route_flags(json!({"iface": "Wi-Fi"}), true, Some("mist"));
        assert_eq!(
            (params["restore"].clone(), params["network"].clone()),
            (json!(true), json!("mist"))
        );
        let move_params = move_route_params("b1", "Cellular", &[10, 20], false, None);
        assert_eq!(
            move_params,
            json!({"id": "b1", "iface": "Cellular", "pids": [10, 20], "restore": false, "network": null})
        );
        let with_settings = parse_status(&json!({"settings": {"reconnect_on_move": false}}));
        assert_eq!(
            with_settings.settings,
            Some(EngineSettings {
                reconnect_on_move: false
            })
        );
    }

    #[test]
    fn the_pipe_access_mask_leaves_out_append_data() {
        assert_eq!(CLIENT_ACCESS & 0x0004, 0);
        assert_eq!(CLIENT_ACCESS & 0x0002, 0x0002);
    }
}

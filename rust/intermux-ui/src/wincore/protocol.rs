//! The window <-> bridge protocol (NDJSON, version 1): request validation, error replies and queue
//! routing. A port of `intermux/gui_bridge.py` with the Windows path and adapter-name rules.

use crate::wincore::launch::is_absolute;
use serde_json::{Map, Value, json};
use std::net::Ipv4Addr;

pub const VERSION: i64 = 1;
/// One request line, newline included.
pub const MAX_LINE: usize = 512 * 1024;
pub const MAX_BATCH_OPS: usize = 50;
const MAX_TEXT_BYTES: usize = 4096;
const MAX_SERVERS: usize = 4;
const MIN_MBIT: f64 = 0.064;
const MAX_MBIT: f64 = 100_000.0;

/// Operations the bridge forwards to the engine, one request each.
pub const HELPER_OPS: &[&str] = &[
    "stop_app",
    "restart_app",
    "move_app",
    "kill_app",
    "release_adoption",
    "verify",
    "set_dns",
    "set_limit",
    "remove_namespace",
    "reconnect",
    "teardown_idle",
    "reset",
    "remove_route",
    "restore_route",
    "forget_route",
    "start_app",
    "set_settings",
    "set_route_options",
    "restore_now",
];
/// The longest network identity (an SSID is at most 32 bytes; display text may be longer).
pub const MAX_NETWORK_BYTES: usize = 128;
/// Operations that take no arguments.
pub const EMPTY_OPS: &[&str] = &["apps", "vpn_list", "save_report", "open_report"];
/// Operations that change nothing; they run on the read queue.
pub const READ_OPS: &[&str] = &["apps", "resolve_app", "running_apps", "vpn_list"];

/// The engine's error code when another user's routes, or missing rights, forbid a request.
pub const PERMISSION_DENIED: &str = "permission_denied";

/// An error as the window sees it: `{"code", "message"}` plus optional data.
#[derive(Debug, Clone, PartialEq)]
pub struct BridgeError {
    pub code: String,
    pub message: String,
    pub data: Option<Value>,
}

impl BridgeError {
    pub fn new(code: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            data: None,
        }
    }

    pub fn with_data(mut self, data: Value) -> Self {
        self.data = Some(data);
        self
    }

    /// Bad request: the Python bridge's `ValidationError`.
    pub fn invalid(message: impl Into<String>) -> Self {
        Self::new("invalid_request", message)
    }

    pub fn internal() -> Self {
        Self::new("internal", "Operation failed. See the bridge log.")
    }

    pub fn busy() -> Self {
        Self::new("busy", "Too many pending requests")
    }
}

type Check<T> = Result<T, BridgeError>;

/// The three worker queues of the bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Queue {
    Snapshot,
    Read,
    Action,
}

pub fn queue_for(op: &str) -> Queue {
    if op == "snapshot" {
        Queue::Snapshot
    } else if READ_OPS.contains(&op) {
        Queue::Read
    } else {
        Queue::Action
    }
}

/// A validated request.
#[derive(Debug, Clone, PartialEq)]
pub struct Request {
    pub id: i64,
    pub op: String,
    pub args: Value,
}

pub fn result_message(id: i64, result: Value) -> Value {
    json!({"v": VERSION, "id": id, "result": result})
}

pub fn error_message(id: Option<i64>, error: &BridgeError) -> Value {
    let mut body = Map::new();
    body.insert("code".into(), json!(error.code));
    body.insert("message".into(), json!(error.message));
    if let Some(data) = &error.data {
        body.insert("data".into(), data.clone());
    }
    json!({"v": VERSION, "id": id, "error": Value::Object(body)})
}

pub fn event_message(name: &str, data: Value) -> Value {
    json!({"v": VERSION, "event": name, "data": data})
}

/// Decodes one request line. The request id is reported even when the rest is invalid, so the
/// error reply can carry it.
pub fn parse_line(line: &[u8]) -> (Option<i64>, Check<Request>) {
    if line.len() > MAX_LINE {
        return (
            None,
            Err(BridgeError::invalid("request exceeds the size limit")),
        );
    }
    let Ok(text) = std::str::from_utf8(line) else {
        return (
            None,
            Err(BridgeError::invalid("request must be valid UTF-8 JSON")),
        );
    };
    let object: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => {
            return (
                None,
                Err(BridgeError::invalid("request must be valid UTF-8 JSON")),
            );
        }
    };
    let id = object.get("id").and_then(strict_int);
    (id, parse_request(&object))
}

fn strict_int(value: &Value) -> Option<i64> {
    // `1.0` is a float in JSON text and not an int here, like Python's `type(x) is int`.
    match value {
        Value::Number(number) if number.is_i64() => number.as_i64(),
        _ => None,
    }
}

pub fn parse_request(object: &Value) -> Check<Request> {
    let Some(map) = object.as_object() else {
        return Err(BridgeError::invalid("request must be an object"));
    };
    fields(map, &["v", "id", "op", "args"])?;
    if map["v"].as_i64() != Some(VERSION) || !map["v"].is_i64() {
        return Err(BridgeError::invalid(format!(
            "unsupported protocol version; expected {VERSION}"
        )));
    }
    let Some(id) = strict_int(&map["id"]) else {
        return Err(BridgeError::invalid("id must be an integer"));
    };
    let (Some(op), Some(args)) = (map["op"].as_str(), map["args"].as_object()) else {
        return Err(BridgeError::invalid(
            "op must be a string and args must be an object",
        ));
    };
    Ok(Request {
        id,
        op: op.to_string(),
        args: validate_args(op, args)?,
    })
}

fn fields(args: &Map<String, Value>, required: &[&str]) -> Check<()> {
    if let Some(missing) = required
        .iter()
        .filter(|name| !args.contains_key(**name))
        .min()
    {
        return Err(BridgeError::invalid(format!("missing argument: {missing}")));
    }
    if let Some(extra) = args
        .keys()
        .filter(|key| !required.contains(&key.as_str()))
        .min()
    {
        return Err(BridgeError::invalid(format!("unknown argument: {extra}")));
    }
    Ok(())
}

fn text(value: &Value, name: &str) -> Check<String> {
    if let Value::String(text) = value
        && !text.is_empty()
        && !text.contains(['\0', '\r', '\n'])
        && text.len() <= MAX_TEXT_BYTES
    {
        return Ok(text.clone());
    }
    Err(BridgeError::invalid(format!(
        "{name} must be a non-empty string of up to 4096 UTF-8 bytes without control characters"
    )))
}

fn validate_args(op: &str, args: &Map<String, Value>) -> Check<Value> {
    if HELPER_OPS.contains(&op) {
        return helper_args(op, args);
    }
    if EMPTY_OPS.contains(&op) {
        fields(args, &[])?;
        return Ok(Value::Object(args.clone()));
    }
    match op {
        "snapshot" => {
            if !args.is_empty()
                && !(args.len() == 1 && args.get("force").is_some_and(Value::is_boolean))
            {
                return Err(BridgeError::invalid(
                    "snapshot accepts only a boolean force argument",
                ));
            }
            Ok(Value::Object(args.clone()))
        }
        "batch" => {
            fields(args, &["ops"])?;
            let ops = match &args["ops"] {
                Value::Array(ops) if (1..=MAX_BATCH_OPS).contains(&ops.len()) => ops,
                _ => {
                    return Err(BridgeError::invalid(format!(
                        "ops must be a list of 1 to {MAX_BATCH_OPS} operations"
                    )));
                }
            };
            let mut clean = Vec::new();
            for item in ops {
                let kind = item
                    .get("op")
                    .and_then(Value::as_str)
                    .filter(|k| matches!(*k, "bind" | "adopt"));
                let (Some(kind), Some(item)) = (kind, item.as_object()) else {
                    return Err(BridgeError::invalid(
                        "each batch operation must be bind or adopt",
                    ));
                };
                let fields: Map<String, Value> = item
                    .iter()
                    .filter(|(key, _)| key.as_str() != "op")
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                let mut checked = helper_args(kind, &fields)?;
                checked["op"] = json!(kind);
                clean.push(checked);
            }
            Ok(json!({"ops": clean}))
        }
        "resolve_app" | "vpn_import" | "open_report_folder" => {
            fields(args, &["path"])?;
            let path = text(&args["path"], "path")?;
            if op != "resolve_app" && !is_absolute(&path) {
                return Err(BridgeError::invalid("path must be absolute"));
            }
            Ok(json!({"path": path}))
        }
        "running_apps" => {
            fields(args, &["paths"])?;
            let paths = match &args["paths"] {
                Value::Array(paths) if paths.len() <= MAX_BATCH_OPS => paths,
                _ => {
                    return Err(BridgeError::invalid(format!(
                        "paths must be a list of up to {MAX_BATCH_OPS} paths"
                    )));
                }
            };
            for path in paths {
                let mut probe = Map::new();
                probe.insert("app".into(), path.clone());
                helper_args("kill_app", &probe)?;
            }
            Ok(Value::Object(args.clone()))
        }
        "open_log" => helper_args("stop_app", args),
        "passwordless" => {
            fields(args, &["on"])?;
            if !args["on"].is_boolean() {
                return Err(BridgeError::invalid("on must be a boolean"));
            }
            Ok(Value::Object(args.clone()))
        }
        "vpn_connect" | "vpn_disconnect" => {
            if op == "vpn_connect" {
                fields(args, &["uuid", "apps_only"])?;
            } else {
                fields(args, &["uuid"])?;
            }
            if !is_uuid(&text(&args["uuid"], "uuid")?) {
                return Err(BridgeError::invalid("invalid VPN UUID"));
            }
            if op == "vpn_connect" && !args["apps_only"].is_boolean() {
                return Err(BridgeError::invalid("apps_only must be a boolean"));
            }
            Ok(Value::Object(args.clone()))
        }
        "setup_engine" => {
            fields(args, &[])?;
            Ok(Value::Object(args.clone()))
        }
        _ => Err(BridgeError::invalid("unknown operation")),
    }
}

fn is_uuid(text: &str) -> bool {
    let groups: Vec<&str> = text.split('-').collect();
    groups.len() == 5
        && [8, 4, 4, 4, 12]
            .iter()
            .zip(&groups)
            .all(|(len, group)| group.len() == *len && group.bytes().all(|b| b.is_ascii_hexdigit()))
}

// ---- engine-bound operations: the rules of intermux/helper/protocol.py, with Windows names ----

#[derive(Clone, Copy)]
enum Param {
    Iface,
    App,
    Policy,
    Dns {
        keep: bool,
    },
    Limit,
    Mbit,
    Bool,
    /// A boolean with no default: left out when not sent.
    OptBool,
    AdoptId,
    /// How `move_app` treats the running app: `close` (default) or `adopt`.
    MovePolicy,
    /// A remembered running-app choice: ask, close, adopt, separate.
    Choice,
    /// A network identity (SSID) or null.
    Network,
}

const REQUIRED: bool = true;

fn spec(op: &str) -> &'static [(&'static str, Param, bool)] {
    match op {
        "bind" => &[
            ("iface", Param::Iface, REQUIRED),
            ("app", Param::App, REQUIRED),
            ("running_policy", Param::Policy, false),
            ("dns", Param::Dns { keep: true }, false),
            ("limit", Param::Limit, false),
            ("restore", Param::OptBool, false),
        ],
        "adopt" => &[
            ("iface", Param::Iface, REQUIRED),
            ("app", Param::App, REQUIRED),
            ("restore", Param::OptBool, false),
        ],
        "stop_app" | "remove_route" | "restore_route" | "forget_route" | "start_app" => &[
            ("iface", Param::Iface, REQUIRED),
            ("app", Param::App, REQUIRED),
        ],
        "set_settings" => &[
            ("auto_restore", Param::OptBool, false),
            ("route_on_start", Param::OptBool, false),
            ("reconnect_on_move", Param::OptBool, false),
        ],
        "set_route_options" => &[
            ("iface", Param::Iface, REQUIRED),
            ("app", Param::App, REQUIRED),
            ("restore", Param::OptBool, false),
            ("running_choice", Param::Choice, false),
            ("network", Param::Network, false),
        ],
        "restore_now" => &[("iface", Param::Iface, REQUIRED)],
        "restart_app" => &[
            ("iface", Param::Iface, REQUIRED),
            ("app", Param::App, REQUIRED),
        ],
        "kill_app" => &[("app", Param::App, REQUIRED), ("force", Param::Bool, false)],
        "teardown_idle" | "reconnect" => &[],
        "reset" => &[("kill_apps", Param::Bool, false)],
        "verify" | "remove_namespace" => &[("iface", Param::Iface, REQUIRED)],
        "release_adoption" => &[("id", Param::AdoptId, REQUIRED)],
        "set_dns" => &[
            ("iface", Param::Iface, REQUIRED),
            ("dns", Param::Dns { keep: false }, REQUIRED),
        ],
        "set_limit" => &[
            ("iface", Param::Iface, REQUIRED),
            ("down", Param::Mbit, false),
            ("up", Param::Mbit, false),
        ],
        "move_app" => &[
            ("iface", Param::Iface, REQUIRED),
            ("app", Param::App, REQUIRED),
            ("to", Param::Iface, REQUIRED),
            ("running_policy", Param::MovePolicy, false),
        ],
        _ => &[],
    }
}

fn helper_args(op: &str, args: &Map<String, Value>) -> Check<Value> {
    if args.contains_key("env") {
        return Err(BridgeError::invalid(
            "the bridge supplies the desktop environment",
        ));
    }
    let mut args = args.clone();
    if matches!(op, "bind" | "set_dns")
        && let Some(Value::String(dns)) = args.get("dns")
        && !matches!(dns.as_str(), "auto" | "keep")
    {
        let servers = parse_servers(dns).map_err(BridgeError::invalid)?;
        args.insert("dns".into(), json!(servers));
    }
    let specs = spec(op);
    for key in args.keys() {
        if !specs.iter().any(|(name, _, _)| name == key) {
            return Err(BridgeError::invalid(format!(
                "unknown parameter for {op}: {key}"
            )));
        }
    }
    let mut clean = Map::new();
    for (name, kind, required) in specs {
        match args.get(*name) {
            Some(value) => {
                clean.insert((*name).into(), check_param(name, *kind, value)?);
            }
            None if *required => {
                return Err(BridgeError::invalid(format!(
                    "missing parameter for {op}: {name}"
                )));
            }
            None => {
                if let Some(default) = default_param(*kind) {
                    clean.insert((*name).into(), default);
                }
            }
        }
    }
    Ok(Value::Object(clean))
}

fn default_param(kind: Param) -> Option<Value> {
    match kind {
        Param::Policy => Some(json!("ask")),
        Param::MovePolicy => Some(json!("close")),
        Param::Dns { .. } => Some(json!("keep")),
        Param::Limit | Param::Mbit => Some(Value::Null),
        Param::Bool => Some(json!(false)),
        _ => None,
    }
}

fn check_param(name: &str, kind: Param, value: &Value) -> Check<Value> {
    match kind {
        Param::Iface => Ok(json!(check_iface(name, value)?)),
        Param::App => Ok(json!(check_app(name, value)?)),
        Param::Policy => match value.as_str() {
            Some(policy @ ("ask" | "close" | "separate" | "adopt")) => Ok(json!(policy)),
            _ => Err(BridgeError::invalid(format!(
                "{name} must be one of ask, close, separate, adopt"
            ))),
        },
        Param::MovePolicy => match value.as_str() {
            Some(policy @ ("close" | "adopt")) => Ok(json!(policy)),
            _ => Err(BridgeError::invalid(format!(
                "{name} must be close or adopt"
            ))),
        },
        Param::Choice => match value.as_str() {
            Some(choice @ ("ask" | "close" | "adopt" | "separate")) => Ok(json!(choice)),
            _ => Err(BridgeError::invalid(format!(
                "{name} must be one of ask, close, adopt, separate"
            ))),
        },
        Param::Network => match value {
            Value::Null => Ok(Value::Null),
            Value::String(text) if text.is_empty() => Ok(Value::Null),
            Value::String(text)
                if text.len() <= MAX_NETWORK_BYTES && !text.chars().any(char::is_control) =>
            {
                Ok(value.clone())
            }
            _ => Err(BridgeError::invalid(format!(
                "{name} must be null or a network name of up to {MAX_NETWORK_BYTES} bytes without control characters"
            ))),
        },
        Param::Bool | Param::OptBool => match value {
            Value::Bool(_) => Ok(value.clone()),
            _ => Err(BridgeError::invalid(format!("{name} must be a boolean"))),
        },
        Param::AdoptId => match value.as_str() {
            Some(id)
                if (8..=32).contains(&id.len())
                    && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')) =>
            {
                Ok(json!(id))
            }
            _ => Err(BridgeError::invalid(format!(
                "invalid {name} (8 to 32 lowercase hexadecimal characters)"
            ))),
        },
        Param::Dns { keep } => match value {
            Value::String(text) if text == "auto" || (keep && text == "keep") => Ok(value.clone()),
            Value::String(_) => {
                let choices = if keep {
                    "\"auto\", \"keep\""
                } else {
                    "\"auto\""
                };
                Err(BridgeError::invalid(format!(
                    "{name} must be {choices} or a list of servers"
                )))
            }
            other => check_servers(other)
                .map(|servers| json!(servers))
                .map_err(|e| BridgeError::invalid(format!("{name}: {e}"))),
        },
        Param::Mbit => check_mbit(value).map_err(|e| BridgeError::invalid(format!("{name}: {e}"))),
        Param::Limit => {
            if value.is_null() {
                return Ok(Value::Null);
            }
            let Some(limit) = value
                .as_object()
                .filter(|m| m.keys().all(|k| k == "down" || k == "up"))
            else {
                return Err(BridgeError::invalid(format!(
                    "{name} must be an object with down and up"
                )));
            };
            let mut clean = Map::new();
            for key in ["down", "up"] {
                let item = limit.get(key).unwrap_or(&Value::Null);
                clean.insert(
                    key.into(),
                    check_mbit(item)
                        .map_err(|e| BridgeError::invalid(format!("{name}.{key}: {e}")))?,
                );
            }
            Ok(Value::Object(clean))
        }
    }
}

/// Windows adapter names are free text ("Wi-Fi", "Ethernet 2", "vEthernet (WSL)"), so only
/// control characters, path separators and `..` are refused, like the engine does.
pub fn check_iface(name: &str, value: &Value) -> Check<String> {
    if let Value::String(iface) = value
        && !iface.trim().is_empty()
        && iface.len() <= 256
        && iface != "."
        && !iface.contains("..")
        && !iface.contains(['/', '\\'])
        && !iface.chars().any(|c| c.is_control())
    {
        return Ok(iface.clone());
    }
    Err(BridgeError::invalid(format!(
        "invalid interface name for {name} (up to 256 characters, no control characters, slashes or \"..\")"
    )))
}

pub fn check_app(name: &str, value: &Value) -> Check<String> {
    let Value::String(path) = value else {
        return Err(BridgeError::invalid(format!(
            "{name} must be an absolute path to a file"
        )));
    };
    if !is_absolute(path) || path.ends_with(['\\', '/']) {
        return Err(BridgeError::invalid(format!(
            "{name} must be an absolute path to a file"
        )));
    }
    if path.chars().any(|c| matches!(c, '\0' | '\r' | '\n')) || path.len() > MAX_TEXT_BYTES {
        return Err(BridgeError::invalid(format!(
            "invalid {name}: too long or contains control characters"
        )));
    }
    Ok(path.clone())
}

fn check_mbit(value: &Value) -> Result<Value, String> {
    if value.is_null() {
        return Ok(Value::Null);
    }
    let Value::Number(number) = value else {
        return Err("a limit must be a number of Mbit/s or null".into());
    };
    let mbit = number.as_f64().unwrap_or(f64::INFINITY);
    if mbit.is_nan() || !(MIN_MBIT..=MAX_MBIT).contains(&mbit) {
        return Err("a limit must be between 0.064 and 100000 Mbit/s".into());
    }
    Ok(json!(mbit))
}

/// A usable upstream IPv4 resolver: not loopback, link-local, multicast, unspecified, reserved
/// or broadcast.
pub fn valid_server(text: &str) -> bool {
    let Ok(addr) = text.parse::<Ipv4Addr>() else {
        return false;
    };
    // Python's `is_reserved` is 240.0.0.0/4, which includes the broadcast address.
    !(addr.is_loopback()
        || addr.is_link_local()
        || addr.is_multicast()
        || addr.is_unspecified()
        || addr.octets()[0] >= 240)
}

pub fn check_servers(value: &Value) -> Result<Vec<String>, String> {
    let list_error = format!("DNS servers must be a list of 1 to {MAX_SERVERS} IPv4 addresses");
    let Value::Array(items) = value else {
        return Err(list_error);
    };
    if !(1..=MAX_SERVERS).contains(&items.len()) {
        return Err(list_error);
    }
    let mut servers: Vec<String> = Vec::new();
    for item in items {
        match item.as_str().filter(|s| valid_server(s)) {
            Some(server) => {
                let canonical = server.parse::<Ipv4Addr>().expect("validated").to_string();
                if !servers.contains(&canonical) {
                    servers.push(canonical);
                }
            }
            None => return Err(format!("not a usable IPv4 DNS server: {item}")),
        }
    }
    Ok(servers)
}

const PRESETS: &[(&str, [&str; 2])] = &[
    ("cloudflare", ["1.1.1.1", "1.0.0.1"]),
    ("google", ["8.8.8.8", "8.8.4.4"]),
    ("quad9", ["9.9.9.9", "149.112.112.112"]),
];

/// Servers from user input: `1.1.1.1, 9.9.9.9`, `1.1.1.1 9.9.9.9` or a preset name.
pub fn parse_servers(input: &str) -> Result<Vec<String>, String> {
    let mut stripped = input.trim();
    for (name, servers) in PRESETS {
        let lower = stripped.to_ascii_lowercase();
        if lower == *name {
            return Ok(servers.iter().map(|s| s.to_string()).collect());
        }
        if let Some(rest) = lower.strip_prefix(&format!("{name}:")) {
            let rest = stripped[stripped.len() - rest.len()..].trim();
            if rest.is_empty() {
                return Ok(servers.iter().map(|s| s.to_string()).collect());
            }
            stripped = rest;
            break;
        }
    }
    let tokens: Vec<&str> = stripped
        .split(|c: char| c == ',' || c == ';' || c.is_whitespace())
        .filter(|t| !t.is_empty())
        .collect();
    if tokens.is_empty() {
        return Err("no DNS servers given".into());
    }
    let mut servers: Vec<String> = Vec::new();
    for token in tokens {
        if !valid_server(token) {
            return Err(format!("not a usable IPv4 DNS server: {token}"));
        }
        let canonical = token.parse::<Ipv4Addr>().expect("validated").to_string();
        if !servers.contains(&canonical) {
            servers.push(canonical);
        }
    }
    if servers.len() > MAX_SERVERS {
        return Err(format!("at most {MAX_SERVERS} DNS servers"));
    }
    Ok(servers)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(op: &str, args: Value) -> Check<Request> {
        parse_request(&json!({"v": 1, "id": 7, "op": op, "args": args}))
    }

    fn message(result: Check<Request>) -> String {
        result.unwrap_err().message
    }

    #[test]
    fn batch_uses_the_engine_rules_and_disallows_injected_environment() {
        let mut body = json!({"ops": [
            {"op": "bind", "iface": "Wi-Fi", "app": r"C:\Program Files\Mozilla Firefox\firefox.exe"},
            {"op": "adopt", "iface": "Ethernet 2", "app": r"C:\Windows\notepad.exe"},
        ]});
        let parsed = request("batch", body.clone()).unwrap();
        assert_eq!((parsed.id, parsed.op.as_str()), (7, "batch"));
        let ops = parsed.args["ops"].as_array().unwrap();
        assert_eq!(ops[0]["op"], "bind");
        assert_eq!(ops[0]["running_policy"], "ask");
        assert_eq!(ops[0]["dns"], "keep");
        assert_eq!(ops[1]["op"], "adopt");
        body["ops"][0]["env"] = json!({"DISPLAY": ":500"});
        assert!(message(request("batch", body)).contains("bridge supplies"));
    }

    #[test]
    fn only_explicit_operations_and_boolean_force_are_accepted() {
        for (op, args) in [
            ("command", json!({"argv": ["anything"]})),
            ("snapshot", json!({"force": "yes"})),
            (
                "stop_app",
                json!({"iface": "Wi-Fi", "app": r"C:\a.exe", "unexpected": true}),
            ),
        ] {
            assert!(request(op, args.clone()).is_err(), "{op} {args}");
        }
        let parsed = request("snapshot", json!({"force": true})).unwrap();
        assert_eq!(
            (parsed.id, parsed.op, parsed.args),
            (7, "snapshot".into(), json!({"force": true}))
        );
        assert!(request("snapshot", json!({})).is_ok());
    }

    #[test]
    fn envelope_errors_match_the_python_bridge() {
        let cases = [
            (json!([1]), "request must be an object"),
            (
                json!({"v": 1, "id": 1, "op": "snapshot"}),
                "missing argument: args",
            ),
            (
                json!({"v": 1, "id": 1, "op": "snapshot", "args": {}, "x": 1}),
                "unknown argument: x",
            ),
            (
                json!({"v": 2, "id": 1, "op": "snapshot", "args": {}}),
                "unsupported protocol version; expected 1",
            ),
            (
                json!({"v": 1.0, "id": 1, "op": "snapshot", "args": {}}),
                "unsupported protocol version; expected 1",
            ),
            (
                json!({"v": true, "id": 1, "op": "snapshot", "args": {}}),
                "unsupported protocol version; expected 1",
            ),
            (
                json!({"v": 1, "id": "1", "op": "snapshot", "args": {}}),
                "id must be an integer",
            ),
            (
                json!({"v": 1, "id": 1, "op": 5, "args": {}}),
                "op must be a string and args must be an object",
            ),
            (
                json!({"v": 1, "id": 1, "op": "snapshot", "args": []}),
                "op must be a string and args must be an object",
            ),
            (
                json!({"v": 1, "id": 1, "op": "nope", "args": {}}),
                "unknown operation",
            ),
        ];
        for (body, expected) in cases {
            assert_eq!(message(parse_request(&body)), expected, "{body}");
        }
    }

    #[test]
    fn lines_report_the_id_even_when_the_request_is_invalid() {
        let (id, result) = parse_line(br#"{"v":1,"id":12,"op":"nope","args":{}}"#);
        assert_eq!(id, Some(12));
        assert_eq!(result.unwrap_err().code, "invalid_request");
        let (id, result) = parse_line(b"{not json");
        assert_eq!(id, None);
        assert_eq!(
            result.unwrap_err().message,
            "request must be valid UTF-8 JSON"
        );
        let (_, result) = parse_line(b"\xff\xfe");
        assert_eq!(
            result.unwrap_err().message,
            "request must be valid UTF-8 JSON"
        );
        let (_, result) = parse_line(br#"{"v":1,"id":NaN,"op":"snapshot","args":{}}"#);
        assert!(result.is_err());
        let big = vec![b' '; MAX_LINE + 1];
        assert_eq!(
            parse_line(&big).1.unwrap_err().message,
            "request exceeds the size limit"
        );
    }

    #[test]
    fn deep_nesting_is_refused_without_crashing() {
        let line = format!("{}1{}", "[".repeat(5000), "]".repeat(5000));
        assert!(parse_line(line.as_bytes()).1.is_err());
    }

    #[test]
    fn requests_are_routed_to_the_three_queues() {
        assert_eq!(queue_for("snapshot"), Queue::Snapshot);
        for op in ["apps", "resolve_app", "running_apps", "vpn_list"] {
            assert_eq!(queue_for(op), Queue::Read, "{op}");
        }
        for op in [
            "batch",
            "stop_app",
            "set_dns",
            "save_report",
            "setup_engine",
            "passwordless",
        ] {
            assert_eq!(queue_for(op), Queue::Action, "{op}");
        }
    }

    #[test]
    fn empty_ops_take_no_arguments() {
        assert!(request("apps", json!({})).is_ok());
        assert_eq!(
            message(request("apps", json!({"x": 1}))),
            "unknown argument: x"
        );
        assert!(request("save_report", json!({})).is_ok());
        assert!(request("setup_engine", json!({})).is_ok());
        assert!(request("setup_engine", json!({"x": 1})).is_err());
    }

    #[test]
    fn app_paths_are_windows_absolute_files() {
        let ok = |app: &str| request("stop_app", json!({"iface": "Wi-Fi", "app": app}));
        assert!(ok(r"C:\Windows\notepad.exe").is_ok());
        assert!(ok(r"c:/Windows/notepad.exe").is_ok());
        assert!(ok(r"\\server\share\tool.exe").is_ok());
        assert!(ok("notepad.exe").is_err());
        assert!(ok("/usr/bin/firefox").is_err());
        assert!(ok(r"C:\Windows\").is_err());
        assert!(ok("C:\\a\n.exe").is_err());
        assert!(
            request(
                "running_apps",
                json!({"paths": [r"C:\a.exe", "relative.exe"]})
            )
            .is_err()
        );
        assert!(request("running_apps", json!({"paths": [r"C:\a.exe"]})).is_ok());
        assert!(request("running_apps", json!({"paths": vec![r"C:\a.exe"; 51]})).is_err());
    }

    #[test]
    fn adapter_names_may_contain_spaces_but_not_separators() {
        let ok = |iface: &str| request("verify", json!({"iface": iface}));
        assert!(ok("Wi-Fi").is_ok());
        assert!(ok("vEthernet (WSL (Hyper-V firewall))").is_ok());
        assert!(ok("").is_err());
        assert!(ok("  ").is_err());
        assert!(ok("a/b").is_err());
        assert!(ok(r"a\b").is_err());
        assert!(ok("a..b").is_err());
        assert!(ok("a\u{7}b").is_err());
        assert!(ok(&"x".repeat(257)).is_err());
    }

    #[test]
    fn dns_accepts_presets_lists_and_text() {
        let bind = |dns: Value| {
            request(
                "batch",
                json!({"ops": [{"op": "bind", "iface": "Wi-Fi", "app": r"C:\a.exe", "dns": dns}]}),
            )
            .map(|r| r.args["ops"][0]["dns"].clone())
        };
        assert_eq!(bind(json!("auto")).unwrap(), json!("auto"));
        assert_eq!(bind(json!("keep")).unwrap(), json!("keep"));
        assert_eq!(
            bind(json!("cloudflare")).unwrap(),
            json!(["1.1.1.1", "1.0.0.1"])
        );
        assert_eq!(bind(json!("Google: 8.8.8.8")).unwrap(), json!(["8.8.8.8"]));
        assert_eq!(
            bind(json!("9.9.9.9, 1.1.1.1")).unwrap(),
            json!(["9.9.9.9", "1.1.1.1"])
        );
        assert_eq!(
            bind(json!(["1.1.1.1", "1.1.1.1"])).unwrap(),
            json!(["1.1.1.1"])
        );
        for bad in [
            json!("127.0.0.53"),
            json!("0.0.0.0"),
            json!("169.254.1.1"),
            json!("255.255.255.255"),
            json!("1.1.1.1 2.2.2.2 3.3.3.3 4.4.4.4 5.5.5.5"),
            json!([]),
            json!([1]),
            json!(""),
        ] {
            assert!(bind(bad.clone()).is_err(), "{bad}");
        }
        assert_eq!(
            message(request("set_dns", json!({"iface": "Wi-Fi", "dns": "keep"}))),
            "dns must be \"auto\" or a list of servers"
        );
        assert!(request("set_dns", json!({"iface": "Wi-Fi", "dns": "quad9"})).is_ok());
    }

    #[test]
    fn limits_are_numbers_in_range() {
        let limit = |value: Value| request("set_limit", json!({"iface": "Wi-Fi", "down": value}));
        assert_eq!(limit(json!(5)).unwrap().args["down"], json!(5.0));
        assert_eq!(limit(Value::Null).unwrap().args["down"], Value::Null);
        for bad in [
            json!(0),
            json!(0.01),
            json!(100_001),
            json!("5"),
            json!(true),
        ] {
            assert!(limit(bad.clone()).is_err(), "{bad}");
        }
        let bind = |limit: Value| {
            request(
                "batch",
                json!({"ops": [{"op": "bind", "iface": "Wi-Fi", "app": r"C:\a.exe", "limit": limit}]}),
            )
        };
        assert_eq!(
            bind(json!({"down": 10, "up": null})).unwrap().args["ops"][0]["limit"],
            json!({"down": 10.0, "up": null})
        );
        assert!(bind(json!({"down": 10, "other": 1})).is_err());
        assert!(bind(json!(5)).is_err());
    }

    #[test]
    fn batch_rules_match_the_python_bridge() {
        assert!(request("batch", json!({"ops": []})).is_err());
        assert!(request("batch", json!({"ops": vec![json!({"op": "adopt", "iface": "Wi-Fi", "app": r"C:\a.exe"}); 51]})).is_err());
        assert_eq!(
            message(request(
                "batch",
                json!({"ops": [{"op": "set_limit", "iface": "x"}]})
            )),
            "each batch operation must be bind or adopt"
        );
        assert_eq!(
            message(request(
                "batch",
                json!({"ops": [{"op": "bind", "iface": "Wi-Fi"}]})
            )),
            "missing parameter for bind: app"
        );
        assert_eq!(
            message(request(
                "batch",
                json!({"ops": [{"op": "bind", "iface": "Wi-Fi", "app": r"C:\a.exe", "x": 1}]})
            )),
            "unknown parameter for bind: x"
        );
        assert_eq!(
            message(request(
                "batch",
                json!({"ops": [{"op": "bind", "iface": "Wi-Fi", "app": r"C:\a.exe", "running_policy": "x"}]})
            )),
            "running_policy must be one of ask, close, separate, adopt"
        );
    }

    #[test]
    fn other_ops_check_their_arguments() {
        assert!(request("release_adoption", json!({"id": "deadbeef"})).is_ok());
        assert!(request("release_adoption", json!({"id": "DEADBEEF"})).is_err());
        assert!(request("release_adoption", json!({"id": "dead"})).is_err());
        assert!(request("passwordless", json!({"on": false})).is_ok());
        assert!(request("passwordless", json!({"on": "no"})).is_err());
        assert!(request("open_report_folder", json!({"path": r"C:\Users\a\reports"})).is_ok());
        assert_eq!(
            message(request("open_report_folder", json!({"path": "reports"}))),
            "path must be absolute"
        );
        assert!(request("resolve_app", json!({"path": "notepad"})).is_ok());
        assert!(request("resolve_app", json!({"path": ""})).is_err());
        let uuid = "123e4567-e89b-12d3-a456-426614174000";
        assert!(request("vpn_connect", json!({"uuid": uuid, "apps_only": true})).is_ok());
        assert!(request("vpn_disconnect", json!({"uuid": "x"})).is_err());
        assert!(request("open_log", json!({"iface": "Wi-Fi", "app": r"C:\a.exe"})).is_ok());
        assert!(request("reset", json!({"kill_apps": true})).is_ok());
        assert_eq!(
            request("kill_app", json!({"app": r"C:\a.exe"}))
                .unwrap()
                .args["force"],
            json!(false)
        );
    }

    #[test]
    fn saved_route_ops_check_their_arguments() {
        let lane = json!({"iface": "Wi-Fi", "app": r"C:\a.exe"});
        for op in [
            "remove_route",
            "restore_route",
            "forget_route",
            "start_app",
            "stop_app",
        ] {
            let parsed = request(op, lane.clone()).unwrap();
            assert_eq!(parsed.args, lane, "{op}");
            assert_eq!(queue_for(op), Queue::Action, "{op}");
            assert!(
                request(op, json!({"iface": "Wi-Fi"})).is_err(),
                "{op} without app"
            );
            assert!(
                request(op, json!({"iface": "Wi-Fi", "app": "a.exe"})).is_err(),
                "{op} relative app"
            );
            assert!(
                request(op, json!({"iface": "Wi-Fi", "app": r"C:\a.exe", "x": 1})).is_err(),
                "{op} extra"
            );
        }
        // set_settings: optional booleans, nothing filled in that was not sent.
        assert_eq!(
            request("set_settings", json!({"auto_restore": false}))
                .unwrap()
                .args,
            json!({"auto_restore": false})
        );
        assert_eq!(
            request("set_settings", json!({"reconnect_on_move": false}))
                .unwrap()
                .args,
            json!({"reconnect_on_move": false})
        );
        assert_eq!(request("set_settings", json!({})).unwrap().args, json!({}));
        assert_eq!(
            request("set_settings", json!({"reconnect_on_move": false}))
                .unwrap()
                .args,
            json!({"reconnect_on_move": false})
        );
        assert!(request("set_settings", json!({"reconnect_on_move": 0})).is_err());
        assert!(request("set_settings", json!({"auto_restore": "no"})).is_err());
        assert!(request("set_settings", json!({"reconnect_on_move": "no"})).is_err());
        assert!(request("set_settings", json!({"other": true})).is_err());
        // set_route_options
        let opts = |extra: Value| {
            let mut args = lane.clone();
            for (k, v) in extra.as_object().unwrap() {
                args[k] = v.clone();
            }
            request("set_route_options", args)
        };
        assert_eq!(opts(json!({})).unwrap().args, lane);
        let parsed =
            opts(json!({"restore": false, "running_choice": "adopt", "network": "mist"})).unwrap();
        assert_eq!(
            (
                parsed.args["restore"].clone(),
                parsed.args["running_choice"].clone(),
                parsed.args["network"].clone()
            ),
            (json!(false), json!("adopt"), json!("mist"))
        );
        assert_eq!(
            opts(json!({"network": null})).unwrap().args["network"],
            Value::Null
        );
        assert_eq!(
            opts(json!({"network": ""})).unwrap().args["network"],
            Value::Null
        );
        for bad in [
            json!({"running_choice": "always"}),
            json!({"network": 5}),
            json!({"network": "a\nb"}),
            json!({"network": "x".repeat(129)}),
            json!({"restore": 1}),
        ] {
            assert!(opts(bad.clone()).is_err(), "{bad}");
        }
        // restore_now
        assert!(request("restore_now", json!({"iface": "Wi-Fi"})).is_ok());
        assert!(request("restore_now", json!({"iface": "a/b"})).is_err());
    }

    #[test]
    fn bind_and_move_accept_the_new_policies() {
        let bind = |extra: Value| {
            let mut op = json!({"op": "bind", "iface": "Wi-Fi", "app": r"C:\a.exe"});
            for (k, v) in extra.as_object().unwrap() {
                op[k] = v.clone();
            }
            request("batch", json!({"ops": [op]})).map(|r| r.args["ops"][0].clone())
        };
        let parsed = bind(json!({"running_policy": "adopt", "restore": false})).unwrap();
        assert_eq!(
            (parsed["running_policy"].clone(), parsed["restore"].clone()),
            (json!("adopt"), json!(false))
        );
        assert!(bind(json!({})).unwrap().get("restore").is_none());
        assert!(bind(json!({"restore": "yes"})).is_err());
        let adopt = request("batch", json!({"ops": [{"op": "adopt", "iface": "Wi-Fi", "app": r"C:\a.exe", "restore": true}]})).unwrap();
        assert_eq!(adopt.args["ops"][0]["restore"], true);

        let mv = |extra: Value| {
            let mut args = json!({"iface": "Wi-Fi", "app": r"C:\a.exe", "to": "Ethernet"});
            for (k, v) in extra.as_object().unwrap() {
                args[k] = v.clone();
            }
            request("move_app", args)
        };
        assert_eq!(mv(json!({})).unwrap().args["running_policy"], "close");
        assert_eq!(
            mv(json!({"running_policy": "adopt"})).unwrap().args["running_policy"],
            "adopt"
        );
        assert!(mv(json!({"running_policy": "separate"})).is_err());
        // Old windows still send remove_namespace.
        assert!(request("remove_namespace", json!({"iface": "Wi-Fi"})).is_ok());
    }

    #[test]
    fn replies_have_the_shape_the_window_reads() {
        assert_eq!(
            result_message(3, json!({"a": 1})),
            json!({"v": 1, "id": 3, "result": {"a": 1}})
        );
        let error = BridgeError::new("cancelled", "Setup was cancelled");
        assert_eq!(
            error_message(None, &error),
            json!({"v": 1, "id": null, "error": {"code": "cancelled", "message": "Setup was cancelled"}})
        );
        let with_data = BridgeError::busy().with_data(json!({"n": 1}));
        assert_eq!(
            error_message(Some(2), &with_data)["error"]["data"],
            json!({"n": 1})
        );
        assert_eq!(
            event_message("refresh", json!({})),
            json!({"v": 1, "event": "refresh", "data": {}})
        );
    }
}

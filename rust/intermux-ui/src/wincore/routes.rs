//! The user's saved routes, kept by the bridge in `%LOCALAPPDATA%\InterMux\routes.json`: the
//! routes themselves, the Saved routes settings, Recently removed, the notices the window shows,
//! the last engine event seen, and what each adapter was last seen as (so a lane whose adapter is
//! gone keeps its kind, Wi-Fi name and place). The same shape as the Linux edition's store.
//!
//! Also the pure decisions around it: turning engine events into notices, and working out which
//! engine calls bring the engine in line with the store (restore flags and pins).

use crate::wincore::engine_api::{EngineBinding, EngineEvent, EngineStatus};
use crate::wincore::launch::{file_stem, normalize};
use crate::wincore::protocol::{BridgeError, PERMISSION_DENIED};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

pub const STORE_VERSION: u32 = 1;
pub const RECENTLY_REMOVED_MAX: usize = 20;
pub const NOTICES_MAX: usize = 10;
pub const RUNNING_CHOICES: &[&str] = &["ask", "close", "adopt", "separate"];

fn yes() -> bool {
    true
}
fn ask() -> String {
    "ask".into()
}
fn keep() -> Value {
    json!("keep")
}

/// Compares two app paths the way Windows does: separators and case do not matter.
pub fn same_app(a: &str, b: &str) -> bool {
    normalize(a).eq_ignore_ascii_case(&normalize(b))
}

/// One saved route: an app sent through an adapter (and, for Wi-Fi, a network).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SavedRoute {
    pub app: String,
    #[serde(default)]
    pub name: String,
    pub iface: String,
    /// The Wi-Fi network (SSID) the route is tied to, `None` for "this adapter".
    #[serde(default)]
    pub network: Option<String>,
    /// `"keep"`, `"auto"` or a list of servers, as the window sent it.
    #[serde(default = "keep")]
    pub dns: Value,
    /// `null` or `{"down", "up"}` in Mbit/s.
    #[serde(default)]
    pub limit: Value,
    #[serde(default = "yes")]
    pub restore: bool,
    #[serde(default = "ask")]
    pub running_choice: String,
    /// The last failure for this route, shown on its row with Retry.
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub saved_at: i64,
}

impl SavedRoute {
    pub fn new(app: &str, name: &str, iface: &str) -> Self {
        Self {
            app: app.into(),
            name: name.into(),
            iface: iface.into(),
            network: None,
            dns: keep(),
            limit: Value::Null,
            restore: true,
            running_choice: ask(),
            error: None,
            saved_at: 0,
        }
    }

    pub fn is(&self, iface: &str, app: &str) -> bool {
        self.iface == iface && same_app(&self.app, app)
    }

    /// The name shown for the app.
    pub fn display_name(&self) -> String {
        if self.name.is_empty() {
            file_stem(&self.app).to_string()
        } else {
            self.name.clone()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "yes")]
    pub auto_restore: bool,
    #[serde(default)]
    pub route_on_start: bool,
    #[serde(default = "yes")]
    pub reconnect_on_move: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            auto_restore: true,
            route_on_start: false,
            reconnect_on_move: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemovedRoute {
    pub route: SavedRoute,
    pub removed_at: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Notice {
    pub id: u64,
    pub text: String,
    #[serde(default)]
    pub undo: Option<Value>,
}

/// The last engine event handled. `boot` changes when the engine restarts and its IDs start over.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct EventCursor {
    #[serde(default)]
    pub boot: String,
    #[serde(default)]
    pub last: u64,
}

/// What an adapter was last seen as.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AdapterMemo {
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub ssid: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Store {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub routes: Vec<SavedRoute>,
    #[serde(default)]
    pub settings: Settings,
    #[serde(default)]
    pub recently_removed: Vec<RemovedRoute>,
    #[serde(default)]
    pub notices: Vec<Notice>,
    /// The id the next notice gets; kept so ids keep increasing across restarts.
    #[serde(default)]
    pub next_notice_id: u64,
    #[serde(default)]
    pub events: EventCursor,
    #[serde(default)]
    pub adapters: BTreeMap<String, AdapterMemo>,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            version: STORE_VERSION,
            routes: Vec::new(),
            settings: Settings::default(),
            recently_removed: Vec::new(),
            notices: Vec::new(),
            next_notice_id: 1,
            events: EventCursor::default(),
            adapters: BTreeMap::new(),
        }
    }
}

/// How a load went.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Loaded {
    /// No file yet: defaults (a migration may fill it).
    Fresh,
    Read,
    /// The file was unreadable; it was kept as `.bad` and defaults are used.
    Corrupt,
}

impl Store {
    /// Parses the file's text; `None` when it is not a store.
    pub fn parse(text: &str) -> Option<Self> {
        let value: Value = serde_json::from_str(text).ok()?;
        if !value.is_object() {
            return None;
        }
        let mut store: Store = serde_json::from_value(value).ok()?;
        store.clean();
        Some(store)
    }

    /// Drops entries the window could not use and repairs counters.
    fn clean(&mut self) {
        use crate::wincore::launch::is_absolute;
        self.version = STORE_VERSION;
        self.routes
            .retain(|r| is_absolute(&r.app) && !r.iface.is_empty());
        for route in &mut self.routes {
            if !RUNNING_CHOICES.contains(&route.running_choice.as_str()) {
                route.running_choice = ask();
            }
        }
        self.recently_removed
            .retain(|r| is_absolute(&r.route.app) && !r.route.iface.is_empty());
        self.recently_removed.truncate(RECENTLY_REMOVED_MAX);
        let excess = self.notices.len().saturating_sub(NOTICES_MAX);
        self.notices.drain(..excess);
        let highest = self.notices.iter().map(|n| n.id).max().unwrap_or(0);
        self.next_notice_id = self.next_notice_id.max(highest + 1).max(1);
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into())
    }

    pub fn find(&self, iface: &str, app: &str) -> Option<&SavedRoute> {
        self.routes.iter().find(|r| r.is(iface, app))
    }

    pub fn find_mut(&mut self, iface: &str, app: &str) -> Option<&mut SavedRoute> {
        self.routes.iter_mut().find(|r| r.is(iface, app))
    }

    /// Saves a route, replacing the one for the same lane and app. A route for the same app on
    /// another lane stays: an app may be saved on several lanes, the newest is used to start it.
    pub fn upsert(&mut self, route: SavedRoute) {
        self.recently_removed
            .retain(|r| !r.route.is(&route.iface, &route.app));
        match self.find_mut(&route.iface, &route.app) {
            Some(old) => *old = route,
            None => self.routes.insert(0, route),
        }
    }

    /// Takes a saved route off and puts it first in Recently removed.
    pub fn remove_to_recent(&mut self, iface: &str, app: &str, now: i64) -> Option<SavedRoute> {
        let index = self.routes.iter().position(|r| r.is(iface, app))?;
        let route = self.routes.remove(index);
        self.push_recent(route.clone(), now);
        Some(route)
    }

    pub fn push_recent(&mut self, route: SavedRoute, now: i64) {
        self.recently_removed
            .retain(|r| !r.route.is(&route.iface, &route.app));
        self.recently_removed.insert(
            0,
            RemovedRoute {
                route,
                removed_at: now,
            },
        );
        self.recently_removed.truncate(RECENTLY_REMOVED_MAX);
    }

    /// A route to bring back: from Recently removed (taken out of it) or the saved one.
    pub fn take_for_restore(&mut self, iface: &str, app: &str) -> Option<SavedRoute> {
        if let Some(index) = self
            .recently_removed
            .iter()
            .position(|r| r.route.is(iface, app))
        {
            return Some(self.recently_removed.remove(index).route);
        }
        self.find(iface, app).cloned()
    }

    /// Deletes a route everywhere. True when anything was there.
    pub fn forget(&mut self, iface: &str, app: &str) -> bool {
        let before = self.routes.len() + self.recently_removed.len();
        self.routes.retain(|r| !r.is(iface, app));
        self.recently_removed.retain(|r| !r.route.is(iface, app));
        before != self.routes.len() + self.recently_removed.len()
    }

    /// Adds a notice and returns its id. At most `NOTICES_MAX` are kept, newest last.
    pub fn push_notice(&mut self, text: String, undo: Option<Value>) -> u64 {
        let id = self.next_notice_id.max(1);
        self.next_notice_id = id + 1;
        self.notices.push(Notice { id, text, undo });
        let excess = self.notices.len().saturating_sub(NOTICES_MAX);
        self.notices.drain(..excess);
        id
    }

    /// The restore flag the engine gets for a route: the route's own and the global setting.
    pub fn effective_restore(&self, route: &SavedRoute) -> bool {
        route.restore && self.settings.auto_restore
    }

    /// Records what an adapter looks like now. True when the memo changed.
    pub fn remember_adapter(&mut self, name: &str, kind: &str, ssid: Option<&str>) -> bool {
        let memo = AdapterMemo {
            kind: kind.to_string(),
            ssid: ssid.map(str::to_string),
        };
        if self.adapters.get(name) == Some(&memo) {
            return false;
        }
        self.adapters.insert(name.to_string(), memo);
        true
    }

    /// The `recently_removed` list of the snapshot.
    pub fn recently_removed_json(&self) -> Value {
        Value::Array(
            self.recently_removed
                .iter()
                .map(|r| {
                    json!({
                        "app": r.route.app, "name": r.route.display_name(), "iface": r.route.iface,
                        "network": r.route.network, "removed_at": r.removed_at,
                    })
                })
                .collect(),
        )
    }

    pub fn notices_json(&self) -> Value {
        Value::Array(
            self.notices
                .iter()
                .map(|n| json!({"id": n.id, "text": n.text, "undo": n.undo}))
                .collect(),
        )
    }

    pub fn settings_json(&self) -> Value {
        json!({
            "auto_restore": self.settings.auto_restore,
            "route_on_start": self.settings.route_on_start,
            "reconnect_on_move": self.settings.reconnect_on_move,
        })
    }
}

/// Reads the store at `path`. A corrupt file is renamed to `<name>.bad` and defaults are used.
pub fn load(path: &Path) -> (Store, Loaded) {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return (Store::default(), Loaded::Fresh);
        }
        Err(_) => String::new(),
    };
    match Store::parse(&text) {
        Some(store) => (store, Loaded::Read),
        None => {
            let _ = std::fs::rename(path, bad_path(path));
            (Store::default(), Loaded::Corrupt)
        }
    }
}

/// The store file as one process sees it. The window's bridge and the tray's bridge both write it,
/// so every change takes a lock file and starts from what is on disk, and every read looks for a
/// newer file first.
pub struct StoreFile {
    path: PathBuf,
    store: Store,
    /// Modification time and size of the file `store` was read from.
    seen: Option<(SystemTime, u64)>,
}

impl std::ops::Deref for StoreFile {
    type Target = Store;
    fn deref(&self) -> &Store {
        &self.store
    }
}

impl StoreFile {
    pub fn open(path: &Path) -> (Self, Loaded) {
        let seen = stamp(path);
        let (store, loaded) = load(path);
        (
            Self {
                path: path.into(),
                store,
                seen,
            },
            loaded,
        )
    }

    /// For a reader that never writes: an unreadable file is left alone.
    pub fn reader(path: &Path) -> Self {
        let mut file = Self {
            path: path.into(),
            store: Store::default(),
            seen: None,
        };
        file.refresh();
        file
    }

    /// Takes over a newer file. One that cannot be read right now changes nothing.
    pub fn refresh(&mut self) {
        let now = stamp(&self.path);
        if now.is_none() || now == self.seen {
            return;
        }
        if let Some(store) = std::fs::read_to_string(&self.path)
            .ok()
            .as_deref()
            .and_then(Store::parse)
        {
            self.store = store;
            self.seen = now;
        }
    }

    /// Changes the store and writes it when anything changed.
    pub fn edit<R>(&mut self, change: impl FnOnce(&mut Store) -> R) -> (R, std::io::Result<()>) {
        // Released when the handle closes, a crash included.
        let _lock = self.lock();
        self.refresh();
        let before = self.store.clone();
        let result = change(&mut self.store);
        if self.store == before {
            return (result, Ok(()));
        }
        let written = write_atomic(&self.path, self.store.to_json().as_bytes());
        if written.is_ok() {
            self.seen = stamp(&self.path);
        }
        (result, written)
    }

    fn lock(&self) -> Option<std::fs::File> {
        std::fs::create_dir_all(self.path.parent()?).ok()?;
        let mut name = self.path.file_name()?.to_os_string();
        name.push(".lock");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(self.path.with_file_name(name))
            .ok()?;
        file.lock().ok()?;
        Some(file)
    }
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

pub fn bad_path(path: &Path) -> PathBuf {
    let mut name = path
        .file_name()
        .map(|n| n.to_os_string())
        .unwrap_or_default();
    name.push(".bad");
    path.with_file_name(name)
}

/// Writes `data` to `path` atomically: a temporary file beside it, flushed, then renamed over it.
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = dir.join(format!(".{name}.{}.tmp", std::process::id()));
    let result = (|| {
        let mut file = std::fs::File::create(&tmp)?;
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// First run of a store: save the routes the user has live in the engine right now, so an
/// upgrade from a version without saved routes keeps them listed. `names` and `dns` come from the
/// old history (lower-cased app path to name / DNS text).
pub fn migrate_live(
    store: &mut Store,
    live: &[&EngineBinding],
    names: &BTreeMap<String, String>,
    dns: &BTreeMap<String, String>,
    now: i64,
) {
    for binding in live {
        if binding.app.is_empty() || store.find(&binding.iface, &binding.app).is_some() {
            continue;
        }
        let key = binding.app.to_lowercase();
        let name = names
            .get(&key)
            .cloned()
            .unwrap_or_else(|| file_stem(&binding.app).to_string());
        let mut route = SavedRoute::new(&binding.app, &name, &binding.iface);
        route.network = binding.network.clone();
        route.restore = binding.restore.unwrap_or(true);
        if let Some(text) = dns.get(&key).filter(|t| !t.is_empty()) {
            route.dns = if text == "auto" {
                json!("auto")
            } else {
                Value::Array(
                    text.split(',')
                        .map(|s| json!(s.trim()))
                        .filter(|v| v != "")
                        .collect(),
                )
            };
        }
        route.saved_at = now;
        store.routes.push(route);
    }
}

// ---- engine events -> notices ------------------------------------------------------------------

/// What the window calls a network: the Wi-Fi name, else the adapter name.
fn network_word(network: Option<&str>, iface: &str) -> String {
    network
        .filter(|n| !n.is_empty())
        .unwrap_or(iface)
        .to_string()
}

/// The notice text for one engine event.
pub fn notice_text(
    kind: &str,
    name: &str,
    network: Option<&str>,
    iface: &str,
    from: &str,
) -> Option<String> {
    let net = network_word(
        network,
        if kind == "moved" && network.is_none() {
            from
        } else {
            iface
        },
    );
    Some(match kind {
        "waiting" => format!("{net} is gone. {name} paused until it returns."),
        "restored" => format!("{net} is back. {name} is routed through it again."),
        "moved" => format!("{net} is back on {iface}. {name} is routed through it again."),
        "removed" => format!("{net} is gone. {name} now uses the default network."),
        _ => return None,
    })
}

/// The engine began with a new folder; the old one is at `old` now.
fn folder_notice(old: &str) -> String {
    format!(
        "InterMux's engine started without its saved routes, because its folder could be changed by others. The old folder is now {old}."
    )
}

/// A follow-up engine call after events: DNS and limits are kept per adapter, so a route that
/// moved to another adapter takes its saved choices along.
#[derive(Debug, Clone, PartialEq)]
pub enum EngineCall {
    SetOptions {
        id: String,
        restore: bool,
        network: Option<String>,
    },
    SetSettings {
        reconnect_on_move: bool,
    },
    Pin {
        app: String,
        iface: String,
        network: Option<String>,
        restore: bool,
    },
    Unpin {
        app: String,
    },
    SetDns {
        iface: String,
        dns: Value,
    },
    SetLimit {
        iface: String,
        down: Value,
        up: Value,
    },
}

impl EngineCall {
    /// The pipe action and params.
    pub fn request(&self) -> (&'static str, Value) {
        match self {
            Self::SetOptions {
                id,
                restore,
                network,
            } => (
                "set_route_options",
                json!({"id": id, "restore": restore, "network": network}),
            ),
            Self::SetSettings { reconnect_on_move } => (
                "set_settings",
                json!({"reconnect_on_move": reconnect_on_move}),
            ),
            Self::Pin {
                app,
                iface,
                network,
                restore,
            } => (
                "pin_exe",
                json!({"app": app, "iface": iface, "network": network, "restore": restore}),
            ),
            Self::Unpin { app } => ("unpin_exe", json!({"app": app})),
            Self::SetDns { iface, dns } => ("set_dns", json!({"iface": iface, "dns": dns})),
            Self::SetLimit { iface, down, up } => {
                ("set_limit", json!({"iface": iface, "down": down, "up": up}))
            }
        }
    }
}

/// The engine refuses a change to a shared setting while another user of the computer has routes.
/// The bridge compares the store with the engine at every snapshot; a refused change waits this
/// long before it is asked again.
const REFUSED_PAUSE: Duration = Duration::from_secs(60);

/// The setting change the engine refused last.
#[derive(Debug, Default)]
pub struct Refused(Option<(EngineCall, Instant)>);

impl Refused {
    /// Whether `call` was refused a moment ago and should not be sent now.
    pub fn holds(&self, call: &EngineCall, now: Instant) -> bool {
        self.0
            .as_ref()
            .is_some_and(|(refused, at)| refused == call && now.duration_since(*at) < REFUSED_PAUSE)
    }

    /// Notes how the engine answered `call`.
    pub fn note(&mut self, call: &EngineCall, error: Option<&BridgeError>, now: Instant) {
        if !matches!(call, EngineCall::SetSettings { .. }) {
            return;
        }
        self.0 = error
            .filter(|e| e.code == PERMISSION_DENIED)
            .map(|_| (call.clone(), now));
    }
}

/// Applies the user's engine events to the store: notices for each (one per app and change, even
/// when a binding and a pin of the same app both report it), a removed route goes to Recently
/// removed, a moved route follows its new adapter. Moves the event cursor. Returns the engine
/// calls that must follow.
pub fn apply_events(
    store: &mut Store,
    boot: &str,
    events: &[EngineEvent],
    now: i64,
) -> Vec<EngineCall> {
    if store.events.boot != boot {
        store.events = EventCursor {
            boot: boot.to_string(),
            last: 0,
        };
    }
    let mut calls = Vec::new();
    let mut seen: Vec<(String, String, String)> = Vec::new();
    for event in events {
        if event.id <= store.events.last {
            continue;
        }
        store.events.last = event.id;
        let key = (
            event.kind.clone(),
            normalize(&event.app).to_lowercase(),
            event.iface.to_lowercase(),
        );
        if seen.contains(&key) {
            continue;
        }
        seen.push(key);
        let lane = if event.kind == "moved" {
            event.from_iface.as_str()
        } else {
            event.iface.as_str()
        };
        let name = store
            .find(lane, &event.app)
            .map(SavedRoute::display_name)
            .unwrap_or_else(|| {
                file_stem(if event.app_name.is_empty() {
                    &event.app
                } else {
                    &event.app_name
                })
                .to_string()
            });
        match event.kind.as_str() {
            "removed" => {
                store.remove_to_recent(&event.iface, &event.app, now);
            }
            "moved" => {
                if store.find(&event.iface, &event.app).is_none()
                    && let Some(route) = store.find_mut(&event.from_iface, &event.app)
                {
                    route.iface = event.iface.clone();
                    let route = route.clone();
                    if route.dns != keep() && !route.dns.is_null() {
                        calls.push(EngineCall::SetDns {
                            iface: route.iface.clone(),
                            dns: route.dns.clone(),
                        });
                    }
                    if let Some(limit) = route.limit.as_object() {
                        calls.push(EngineCall::SetLimit {
                            iface: route.iface.clone(),
                            down: limit.get("down").cloned().unwrap_or(Value::Null),
                            up: limit.get("up").cloned().unwrap_or(Value::Null),
                        });
                    }
                }
            }
            _ => {}
        }
        if event.kind == "folder_replaced" && !event.folder.is_empty() {
            store.push_notice(folder_notice(&event.folder), None);
        }
        if let Some(text) = notice_text(
            &event.kind,
            &name,
            event.network.as_deref(),
            &event.iface,
            &event.from_iface,
        ) {
            store.push_notice(text, None);
        }
    }
    calls
}

// ---- keeping the engine in line with the store ---------------------------------------------------

/// The user's records in an engine status.
pub fn records_of<'a>(status: &'a EngineStatus, sid: &str) -> Vec<&'a EngineBinding> {
    status
        .bindings
        .iter()
        .chain(&status.adoptions)
        .filter(|b| !b.owner_sid.is_empty() && b.owner_sid.eq_ignore_ascii_case(sid))
        .collect()
}

pub fn pins_of<'a>(status: &'a EngineStatus, sid: &str) -> Vec<&'a EngineBinding> {
    status
        .pins
        .iter()
        .filter(|b| !b.owner_sid.is_empty() && b.owner_sid.eq_ignore_ascii_case(sid))
        .collect()
}

/// The engine calls that make the engine match the store:
/// - every live binding or adoption of a saved route carries the route's effective restore flag
///   and network;
/// - with `route_on_start` on, each app with a saved route whose effective restore is on has a
///   pin on its newest saved lane; every other pin of the user goes.
pub fn sync_plan(store: &Store, status: &EngineStatus, sid: &str) -> Vec<EngineCall> {
    let mut calls = Vec::new();
    if status
        .settings
        .is_some_and(|s| s.reconnect_on_move != store.settings.reconnect_on_move)
    {
        calls.push(EngineCall::SetSettings {
            reconnect_on_move: store.settings.reconnect_on_move,
        });
    }
    for record in records_of(status, sid) {
        let Some(route) = store.find(&record.iface, &record.app) else {
            continue;
        };
        let restore = store.effective_restore(route);
        if record.restore != Some(restore) || record.network != route.network {
            calls.push(EngineCall::SetOptions {
                id: record.id.clone(),
                restore,
                network: route.network.clone(),
            });
        }
    }

    let mut wanted: Vec<&SavedRoute> = Vec::new();
    if store.settings.route_on_start {
        for route in &store.routes {
            if store.effective_restore(route)
                && !wanted.iter().any(|w| same_app(&w.app, &route.app))
            {
                wanted.push(route);
            }
        }
    }
    let pins = pins_of(status, sid);
    for route in &wanted {
        let current = pins.iter().find(|p| same_app(&p.app, &route.app));
        let matches = current.is_some_and(|p| {
            p.iface.eq_ignore_ascii_case(&route.iface)
                && p.network == route.network
                && p.restore == Some(true)
        });
        if !matches {
            calls.push(EngineCall::Pin {
                app: route.app.clone(),
                iface: route.iface.clone(),
                network: route.network.clone(),
                restore: true,
            });
        }
    }
    for pin in pins {
        if !wanted.iter().any(|w| same_app(&w.app, &pin.app)) {
            calls.push(EngineCall::Unpin {
                app: pin.app.clone(),
            });
        }
    }
    calls
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wincore::engine_api::EngineSettings;

    fn route(app: &str, iface: &str) -> SavedRoute {
        SavedRoute::new(app, file_stem(app), iface)
    }

    fn record(id: &str, iface: &str, app: &str, sid: &str) -> EngineBinding {
        EngineBinding {
            id: id.into(),
            iface: iface.into(),
            app: app.into(),
            owner_sid: sid.into(),
            restore: Some(true),
            ..EngineBinding::default()
        }
    }

    fn event(id: u64, kind: &str, app: &str, iface: &str, network: Option<&str>) -> EngineEvent {
        EngineEvent {
            id,
            kind: kind.into(),
            app: app.into(),
            app_name: file_stem(app).into(),
            iface: iface.into(),
            network: network.map(str::to_string),
            ..EngineEvent::default()
        }
    }

    #[test]
    fn a_refused_shared_setting_is_not_asked_again_at_every_snapshot() {
        let mut store = Store::default();
        store.settings.reconnect_on_move = false;
        let status = EngineStatus {
            settings: Some(EngineSettings {
                reconnect_on_move: true,
            }),
            ..EngineStatus::default()
        };
        let plan = sync_plan(&store, &status, "S");
        let call = &plan[0];
        let no = BridgeError::new(PERMISSION_DENIED, "Another user has routes.");
        let mut refused = Refused::default();
        let start = Instant::now();
        assert!(!refused.holds(call, start));
        refused.note(call, Some(&no), start);
        // Another call in the same round does not make it forget.
        refused.note(&EngineCall::Unpin { app: "a".into() }, None, start);
        assert!(refused.holds(call, start + Duration::from_secs(59)));
        assert!(!refused.holds(call, start + REFUSED_PAUSE));
        // The other value is another question.
        let other = EngineCall::SetSettings {
            reconnect_on_move: true,
        };
        assert!(!refused.holds(&other, start));
        // An engine that did not answer is asked again at once, and so after a yes.
        let down = BridgeError::new("engine_unavailable", "The engine is not running.");
        refused.note(call, Some(&down), start);
        assert!(!refused.holds(call, start));
        refused.note(call, Some(&no), start);
        refused.note(call, None, start);
        assert!(!refused.holds(call, start));
    }

    #[test]
    fn defaults_round_trip_and_ids_survive() {
        let mut store = Store::default();
        assert!(
            store.settings.auto_restore
                && !store.settings.route_on_start
                && store.settings.reconnect_on_move
        );
        let mut firefox = route(r"C:\Firefox\firefox.exe", "Wi-Fi");
        firefox.network = Some("mist".into());
        firefox.dns = json!(["1.1.1.1"]);
        store.upsert(firefox);
        store.push_notice("hello".into(), None);
        let back = Store::parse(&store.to_json()).unwrap();
        assert_eq!(back, store);
        assert_eq!(back.next_notice_id, 2);
    }

    #[test]
    fn unreadable_text_is_not_a_store() {
        for text in ["", "not json", "[]", "5", r#"{"routes": 5}"#] {
            assert!(Store::parse(text).is_none(), "{text}");
        }
        // Missing fields take defaults; bad entries are dropped; bad choices reset.
        let store = Store::parse(
            r#"{"routes":[{"app":"relative.exe","iface":"Wi-Fi"},{"app":"C:\\a.exe","iface":"Wi-Fi","running_choice":"nuke"}]}"#,
        )
        .unwrap();
        assert_eq!(store.routes.len(), 1);
        assert_eq!(store.routes[0].running_choice, "ask");
        assert!(store.routes[0].restore);
        assert_eq!(store.routes[0].dns, json!("keep"));
        assert_eq!(store.settings, Settings::default());
        // A store written before the setting existed reconnects on move (the default is on).
        let old =
            Store::parse(r#"{"settings":{"auto_restore":false,"route_on_start":true}}"#).unwrap();
        assert_eq!(
            old.settings,
            Settings {
                auto_restore: false,
                route_on_start: true,
                reconnect_on_move: true
            }
        );
        let off = Store::parse(r#"{"settings":{"reconnect_on_move":false}}"#).unwrap();
        assert!(!off.settings.reconnect_on_move);
        assert_eq!(off.settings_json()["reconnect_on_move"], false);
    }

    #[test]
    fn load_keeps_a_corrupt_file_as_bad_and_writes_atomically() {
        let dir = std::env::temp_dir().join(format!("intermux-routes-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("routes.json");
        assert_eq!(load(&path).1, Loaded::Fresh);

        let mut store = Store::default();
        store.upsert(route(r"C:\a.exe", "Wi-Fi"));
        write_atomic(&path, store.to_json().as_bytes()).unwrap();
        let (read, how) = load(&path);
        assert_eq!((read, how), (store, Loaded::Read));
        // no temporary files left behind
        let names: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, ["routes.json"]);

        std::fs::write(&path, "{broken").unwrap();
        let (read, how) = load(&path);
        assert_eq!(how, Loaded::Corrupt);
        assert_eq!(read, Store::default());
        assert_eq!(std::fs::read_to_string(bad_path(&path)).unwrap(), "{broken");
        assert!(!path.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn remove_restore_and_forget() {
        let mut store = Store::default();
        store.upsert(route(r"C:\a.exe", "Wi-Fi"));
        store.upsert(route(r"C:\a.exe", "Ethernet"));
        assert_eq!(store.routes.len(), 2);
        assert!(store.remove_to_recent("Wi-Fi", r"c:\A.exe", 100).is_some());
        assert_eq!(store.routes.len(), 1);
        assert_eq!(store.recently_removed[0].removed_at, 100);
        assert_eq!(store.recently_removed_json()[0]["name"], "a");
        assert!(store.remove_to_recent("Wi-Fi", r"C:\a.exe", 101).is_none());

        let back = store.take_for_restore("Wi-Fi", r"C:\a.exe").unwrap();
        assert!(store.recently_removed.is_empty());
        store.upsert(back);
        assert_eq!(store.routes.len(), 2);

        for index in 0..30 {
            let r = route(&format!(r"C:\app{index}.exe"), "Wi-Fi");
            store.upsert(r);
            store.remove_to_recent("Wi-Fi", &format!(r"C:\app{index}.exe"), index);
        }
        assert_eq!(store.recently_removed.len(), RECENTLY_REMOVED_MAX);
        assert_eq!(store.recently_removed[0].route.app, r"C:\app29.exe");

        assert!(store.forget("Ethernet", r"C:\a.exe"));
        assert!(!store.forget("Ethernet", r"C:\a.exe"));
        assert!(store.forget("Wi-Fi", r"C:\app29.exe"));
        // saving a route again takes it out of Recently removed
        store.upsert(route(r"C:\app28.exe", "Wi-Fi"));
        assert!(
            !store
                .recently_removed
                .iter()
                .any(|r| r.route.app == r"C:\app28.exe")
        );
    }

    #[test]
    fn notice_ids_increase_and_only_ten_are_kept() {
        let mut store = Store::default();
        let ids: Vec<u64> = (0..15)
            .map(|i| store.push_notice(format!("n{i}"), None))
            .collect();
        assert_eq!(ids, (1..=15).collect::<Vec<_>>());
        assert_eq!(store.notices.len(), NOTICES_MAX);
        assert_eq!(store.notices[0].id, 6);
        assert_eq!(store.notices.last().unwrap().text, "n14");
        // A store whose counter fell behind its notices (hand-edited) still never reuses an id.
        let mut text: Value = serde_json::from_str(&store.to_json()).unwrap();
        text["next_notice_id"] = json!(3);
        let mut reread = Store::parse(&text.to_string()).unwrap();
        assert_eq!(reread.push_notice("x".into(), None), 16);
    }

    #[test]
    fn events_become_notices_and_update_the_store() {
        let mut store = Store::default();
        let mut firefox = route(r"C:\Firefox\firefox.exe", "Wi-Fi");
        firefox.name = "Firefox".into();
        firefox.network = Some("mist".into());
        firefox.dns = json!(["9.9.9.9"]);
        firefox.limit = json!({"down": 5.0, "up": null});
        store.upsert(firefox);
        store.upsert(route(r"C:\chat.exe", "Ethernet"));

        let app = r"C:\Firefox\firefox.exe";
        let events = vec![
            event(1, "waiting", app, "Wi-Fi", Some("mist")),
            // the pin of the same app reports the same change: one notice only
            event(2, "waiting", app, "Wi-Fi", Some("mist")),
            event(3, "restored", app, "Wi-Fi", Some("mist")),
        ];
        assert!(apply_events(&mut store, "boot1", &events, 50).is_empty());
        let texts: Vec<&str> = store.notices.iter().map(|n| n.text.as_str()).collect();
        assert_eq!(
            texts,
            [
                "mist is gone. Firefox paused until it returns.",
                "mist is back. Firefox is routed through it again."
            ]
        );
        assert_eq!(
            store.events,
            EventCursor {
                boot: "boot1".into(),
                last: 3
            }
        );

        // Already seen events are skipped.
        apply_events(&mut store, "boot1", &events, 50);
        assert_eq!(store.notices.len(), 2);

        // A move takes the route and its DNS and limit to the new adapter.
        let mut moved = event(4, "moved", app, "Wi-Fi 2", Some("mist"));
        moved.from_iface = "Wi-Fi".into();
        let calls = apply_events(&mut store, "boot1", &[moved], 60);
        assert!(store.find("Wi-Fi 2", app).is_some() && store.find("Wi-Fi", app).is_none());
        assert_eq!(
            calls,
            vec![
                EngineCall::SetDns {
                    iface: "Wi-Fi 2".into(),
                    dns: json!(["9.9.9.9"])
                },
                EngineCall::SetLimit {
                    iface: "Wi-Fi 2".into(),
                    down: json!(5.0),
                    up: Value::Null
                },
            ]
        );
        assert_eq!(
            store.notices.last().unwrap().text,
            "mist is back on Wi-Fi 2. Firefox is routed through it again."
        );

        // The engine's new folder is news once.
        let old = r"C:\ProgramData\InterMux.replaced-7";
        let mut replaced = event(5, "folder_replaced", "", "", None);
        replaced.folder = old.into();
        for _ in 0..2 {
            apply_events(&mut store, "boot1", &[replaced.clone()], 65);
        }
        assert_eq!(store.notices.len(), 4);
        assert!(store.notices[3].text.ends_with(&format!("is now {old}.")));

        // An engine restart starts the IDs over; removal sends the route to Recently removed.
        apply_events(
            &mut store,
            "boot2",
            &[event(1, "removed", r"C:\chat.exe", "Ethernet", None)],
            70,
        );
        assert!(store.find("Ethernet", r"C:\chat.exe").is_none());
        assert_eq!(store.recently_removed[0].route.app, r"C:\chat.exe");
        assert_eq!(
            store.notices.last().unwrap().text,
            "Ethernet is gone. chat now uses the default network."
        );
        assert_eq!(
            store.events,
            EventCursor {
                boot: "boot2".into(),
                last: 1
            }
        );
    }

    #[test]
    fn sync_plan_sets_flags_and_pins() {
        let me = "S-1-5-21-1";
        let mut store = Store::default();
        let mut firefox = route(r"C:\Firefox\firefox.exe", "Wi-Fi");
        firefox.network = Some("mist".into());
        store.upsert(firefox);
        let mut chat = route(r"C:\chat.exe", "Ethernet");
        chat.restore = false;
        store.upsert(chat);

        let mut status = EngineStatus::default();
        status
            .bindings
            .push(record("bind-1", "Wi-Fi", r"C:\Firefox\firefox.exe", me));
        status
            .bindings
            .push(record("bind-2", "Wi-Fi", r"C:\other.exe", "S-other"));
        let mut chat_rec = record("aa11bb22", "Ethernet", r"C:\chat.exe", me);
        chat_rec.restore = Some(false);
        status.adoptions.push(chat_rec);

        // The live Firefox route lacks its network; chat is already right.
        assert_eq!(
            sync_plan(&store, &status, me),
            vec![EngineCall::SetOptions {
                id: "bind-1".into(),
                restore: true,
                network: Some("mist".into())
            }]
        );

        // auto_restore off: every route is sent with restore=false.
        store.settings.auto_restore = false;
        let plan = sync_plan(&store, &status, me);
        assert_eq!(
            plan,
            vec![EngineCall::SetOptions {
                id: "bind-1".into(),
                restore: false,
                network: Some("mist".into())
            }]
        );

        // route_on_start pins only routes with effective restore; stale pins go.
        store.settings.auto_restore = true;
        store.settings.route_on_start = true;
        status.bindings[0].network = Some("mist".into());
        let mut stale = record("pin-1", "Wi-Fi", r"C:\old.exe", me);
        stale.restore = Some(true);
        status.pins.push(stale);
        status
            .pins
            .push(record("pin-2", "Wi-Fi", r"C:\x.exe", "S-other"));
        assert_eq!(
            sync_plan(&store, &status, me),
            vec![
                EngineCall::Pin {
                    app: r"C:\Firefox\firefox.exe".into(),
                    iface: "Wi-Fi".into(),
                    network: Some("mist".into()),
                    restore: true
                },
                EngineCall::Unpin {
                    app: r"C:\old.exe".into()
                },
            ]
        );
        // Once pinned, nothing more to do; turning route_on_start off unpins.
        let mut pin = record("pin-3", "Wi-Fi", r"c:\firefox\FIREFOX.exe", me);
        pin.network = Some("mist".into());
        status.pins = vec![pin];
        assert!(sync_plan(&store, &status, me).is_empty());
        store.settings.route_on_start = false;
        assert_eq!(
            sync_plan(&store, &status, me),
            vec![EngineCall::Unpin {
                app: r"c:\firefox\FIREFOX.exe".into()
            }]
        );

        // reconnect_on_move syncs to the engine when status reports engine settings.
        status.pins.clear();
        status.settings = Some(crate::wincore::engine_api::EngineSettings {
            reconnect_on_move: true,
        });
        assert!(sync_plan(&store, &status, me).is_empty());
        store.settings.reconnect_on_move = false;
        assert_eq!(
            sync_plan(&store, &status, me),
            vec![EngineCall::SetSettings {
                reconnect_on_move: false
            }]
        );
    }

    #[test]
    fn migration_saves_live_routes_once() {
        let me = "S";
        let mut rec = record("bind-1", "Wi-Fi", r"C:\Firefox\firefox.exe", me);
        rec.network = Some("mist".into());
        let names =
            BTreeMap::from([(r"c:\firefox\firefox.exe".to_string(), "Firefox".to_string())]);
        let dns = BTreeMap::from([(
            r"c:\firefox\firefox.exe".to_string(),
            "1.1.1.1, 1.0.0.1".to_string(),
        )]);
        let mut store = Store::default();
        migrate_live(&mut store, &[&rec, &rec], &names, &dns, 9);
        assert_eq!(store.routes.len(), 1);
        let saved = &store.routes[0];
        assert_eq!(
            (saved.name.as_str(), saved.network.as_deref()),
            ("Firefox", Some("mist"))
        );
        assert_eq!(saved.dns, json!(["1.1.1.1", "1.0.0.1"]));
    }

    #[test]
    fn calls_map_to_pipe_actions() {
        let (action, params) = EngineCall::Pin {
            app: "a".into(),
            iface: "Wi-Fi".into(),
            network: None,
            restore: true,
        }
        .request();
        assert_eq!(action, "pin_exe");
        assert_eq!(
            params,
            json!({"app": "a", "iface": "Wi-Fi", "network": null, "restore": true})
        );
        assert_eq!(
            EngineCall::Unpin { app: "a".into() }.request().0,
            "unpin_exe"
        );
        assert_eq!(
            EngineCall::SetOptions {
                id: "x".into(),
                restore: false,
                network: None
            }
            .request()
            .1,
            json!({"id": "x", "restore": false, "network": null})
        );
        assert_eq!(
            EngineCall::SetSettings {
                reconnect_on_move: false
            }
            .request(),
            ("set_settings", json!({"reconnect_on_move": false}))
        );
    }

    #[test]
    fn two_processes_never_overwrite_each_others_changes() {
        let dir = std::env::temp_dir().join(format!("intermux-store-{}", std::process::id()));
        let path = dir.join("routes.json");
        let (mut window, loaded) = StoreFile::open(&path);
        assert_eq!(loaded, Loaded::Fresh);
        window
            .edit(|s| s.upsert(SavedRoute::new(r"C:\a.exe", "a", "Wi-Fi")))
            .1
            .unwrap();
        let (mut tray, loaded) = StoreFile::open(&path);
        assert_eq!(loaded, Loaded::Read);
        tray.edit(|s| s.find_mut("Wi-Fi", r"C:\a.exe").unwrap().iface = "Ethernet".into())
            .1
            .unwrap();
        // The window still holds the old route; its next change starts from the tray's.
        window
            .edit(|s| s.upsert(SavedRoute::new(r"C:\b.exe", "b", "Wi-Fi")))
            .1
            .unwrap();
        assert!(window.find("Ethernet", r"C:\a.exe").is_some());
        assert!(window.find("Wi-Fi", r"C:\a.exe").is_none());
        tray.refresh();
        assert_eq!(tray.routes.len(), 2);
        // A reader keeps what it has when the file is damaged, and leaves the file alone.
        let mut reader = StoreFile::reader(&path);
        std::fs::write(&path, "nonsense").unwrap();
        reader.refresh();
        assert_eq!(reader.routes.len(), 2);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "nonsense");
        std::fs::remove_dir_all(dir).unwrap();
    }
}

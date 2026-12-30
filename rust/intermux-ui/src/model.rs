use crate::bridge::Input;
use crate::newsletter::Newsletter;
use crate::ui::Section;
use crate::ui::memory::{self, UiMemory};
use crate::updates::{Update, Updates};
use intermux_common::tray::request::MoveRequest;
use rune::{Image, ImageCache, TextEdit, Waker};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

/// Adds made within this window go out as one `batch` on Linux, so one password prompt covers them.
pub const BATCH_WINDOW: Duration = Duration::from_secs(1);
/// How long the status bar offers Undo after a change.
pub const UNDO_TIME: Duration = Duration::from_secs(8);
/// How long UI memory waits for more changes before it writes `ui.json`.
pub const MEMORY_DELAY: Duration = Duration::from_millis(600);
/// How long a move from the tray waits for its route to be listed and for an open dialog to close.
const ASK_WAIT: Duration = Duration::from_secs(30);

#[derive(Debug)]
pub struct Request {
    pub id: u64,
    pub op: String,
    pub args: Value,
}

/// One operation the window sends: an op name and its arguments.
pub type Op = (String, Value);

/// A failed request: the bridge's error `code` (empty for errors the window made itself),
/// its `message`, and its `data`.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Failure {
    pub code: String,
    pub message: String,
    pub data: Value,
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self {
            message,
            ..Self::default()
        }
    }
}

impl From<&str> for Failure {
    fn from(message: &str) -> Self {
        message.to_string().into()
    }
}

/// The bridge's answer to a running app that cannot change network while it runs.
pub const NEEDS_RESTART: &str = "needs_restart";

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Rate {
    pub down: Option<f64>,
    pub up: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Interface {
    pub name: String,
    pub kind: String,
    pub state: String,
    pub bindable: bool,
    pub ipv4: Vec<String>,
    pub gateway: Option<String>,
    pub dns: Vec<String>,
    pub limit: Option<Rate>,
    pub rates: Option<Rate>,
    pub namespace_rates: Option<Rate>,
    /// Old peers only: DNS and limits were editable when a namespace existed.
    pub has_namespace: bool,
    pub ssid: Option<String>,
    pub title: Option<String>,
    pub waiting: bool,
    pub can_set_dns: Option<bool>,
    pub can_set_limit: Option<bool>,
    pub can_check_ip: Option<bool>,
}

impl Interface {
    /// What the lane is called: the bridge's title, else the Wi-Fi name, else the adapter name.
    pub fn title(&self) -> &str {
        [self.title.as_deref(), self.ssid.as_deref()]
            .into_iter()
            .flatten()
            .find(|title| !title.trim().is_empty())
            .unwrap_or(&self.name)
    }

    pub fn is_up(&self) -> bool {
        self.state == "up"
    }

    /// Apps can be routed through it now.
    pub fn routable(&self) -> bool {
        self.bindable && self.is_up()
    }

    pub fn dns_editable(&self) -> bool {
        self.can_set_dns.unwrap_or(self.has_namespace)
    }

    pub fn limit_editable(&self) -> bool {
        self.can_set_limit.unwrap_or(self.has_namespace)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RouteStatus {
    Routed,
    NotRunning,
    Waiting,
    Starting,
    Failed,
}

#[derive(Clone, Debug, Deserialize, PartialEq)]
#[serde(default)]
pub struct Binding {
    pub iface: String,
    pub app: String,
    pub name: String,
    pub kind: String,
    pub id: Value,
    pub running: bool,
    pub pids: Vec<u32>,
    pub log_path: Option<String>,
    /// `routed`, `not_running`, `waiting`, `starting` or `failed`; empty from old peers.
    pub status: String,
    pub restore: bool,
    pub network: Option<String>,
    /// `ask`, `close`, `adopt` or `separate`; empty from old peers (ask).
    pub running_choice: String,
    pub error: Option<String>,
    pub saved: bool,
    /// A move without restarting works now. Missing (Windows, old peers) means true.
    pub live_move: bool,
}

impl Default for Binding {
    fn default() -> Self {
        Self {
            iface: String::new(),
            app: String::new(),
            name: String::new(),
            kind: String::new(),
            id: Value::Null,
            running: false,
            pids: Vec::new(),
            log_path: None,
            status: String::new(),
            restore: true,
            network: None,
            running_choice: String::new(),
            error: None,
            saved: false,
            live_move: true,
        }
    }
}

pub fn route_key(iface: &str, app: &str) -> String {
    format!("app:{iface}:{app}")
}

impl Binding {
    /// The row's key: one per app and lane (a session moved without restarting on an old peer
    /// gets its own).
    pub fn key(&self) -> String {
        let key = route_key(&self.iface, &self.app);
        if self.kind == "shifted" {
            format!("{key}:moved")
        } else {
            key
        }
    }

    pub fn route_status(&self) -> RouteStatus {
        match self.status.as_str() {
            "routed" => RouteStatus::Routed,
            "not_running" => RouteStatus::NotRunning,
            "waiting" => RouteStatus::Waiting,
            "starting" => RouteStatus::Starting,
            "failed" => RouteStatus::Failed,
            _ if self.running => RouteStatus::Routed,
            _ => RouteStatus::NotRunning,
        }
    }

    pub fn choice(&self) -> &str {
        match self.running_choice.as_str() {
            "close" | "adopt" | "separate" => &self.running_choice,
            _ => "ask",
        }
    }

    /// The running-app choices this route offers: "Move without restarting" only while the
    /// bridge says a live move works.
    pub fn offers(&self, policy: &str) -> bool {
        policy != "adopt" || self.live_move
    }
}

/// The words a row's Status column shows for a route.
pub fn status_word(binding: &Binding, lane_title: &str) -> String {
    match binding.route_status() {
        RouteStatus::Routed => "Routed".into(),
        RouteStatus::NotRunning => "Not running".into(),
        RouteStatus::Waiting => format!(
            "Waiting for {}",
            binding
                .network
                .as_deref()
                .filter(|name| !name.is_empty())
                .unwrap_or(lane_title)
        ),
        RouteStatus::Starting => "Starting…".into(),
        RouteStatus::Failed => format!(
            "Failed: {}",
            binding
                .error
                .as_deref()
                .filter(|error| !error.is_empty())
                .unwrap_or("the route could not be applied")
        ),
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(default)]
pub struct Settings {
    pub auto_restore: bool,
    pub route_on_start: bool,
    /// End an app's open connections when it moves, so it reconnects on the new network.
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

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Removed {
    pub app: String,
    pub name: String,
    pub iface: String,
    pub network: Option<String>,
    pub removed_at: f64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct UndoOp {
    pub op: String,
    pub args: Value,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Notice {
    pub id: u64,
    pub text: String,
    pub undo: Option<UndoOp>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Snapshot {
    pub interfaces: Vec<Interface>,
    pub bindings: Vec<Binding>,
    pub passwordless: bool,
    pub dependencies: Vec<String>,
    pub daemon_connected: bool,
    pub vpn_available: bool,
    /// `"windows"` on Windows; empty elsewhere.
    pub platform: String,
    pub engine: Engine,
    /// Absent from peers older than saved routes.
    pub settings: Option<Settings>,
    pub recently_removed: Vec<Removed>,
    pub notices: Vec<Notice>,
}

/// The Windows engine service as the bridge reports it (absent on Linux).
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct Engine {
    pub installed: bool,
    pub running: bool,
    pub version: Option<String>,
    pub needs_setup: bool,
}

impl Snapshot {
    pub fn is_windows(&self) -> bool {
        self.platform == "windows"
    }

    /// The peer knows saved routes (remove_route, start_app, set_route_options and the rest).
    pub fn saved_routes(&self) -> bool {
        self.settings.is_some()
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct App {
    pub name: String,
    pub path: String,
    pub description: String,
    pub icon: Option<String>,
    pub bindable: bool,
    pub reason: Option<String>,
    pub recent: bool,
    pub recent_iface: Option<String>,
    pub recent_dns: Option<String>,
    /// Whether the app can open a separate profile; absent: guessed from the name (browsers).
    pub profiles: Option<bool>,
}

impl App {
    pub fn supports_profiles(&self) -> bool {
        self.profiles
            .unwrap_or_else(|| is_browser(&self.path, &self.name))
    }
}

/// Browsers are the apps that can open a separate profile.
pub fn is_browser(path: &str, name: &str) -> bool {
    let text = format!("{path} {name}").to_ascii_lowercase();
    [
        "firefox",
        "chrome",
        "chromium",
        "brave",
        "msedge",
        "microsoft edge",
        "vivaldi",
        "opera",
        "librewolf",
        "waterfox",
        "floorp",
        "zen-browser",
        "thorium",
    ]
    .iter()
    .any(|name| text.contains(name))
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct Vpn {
    pub name: String,
    pub uuid: String,
    #[serde(rename = "type")]
    pub kind: String,
    pub device: Option<String>,
    pub active: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Page {
    #[default]
    Routes,
    Compose,
    Queue,
    Vpn,
    Settings,
}

impl Page {
    pub fn name(self) -> &'static str {
        match self {
            // Route an app and the Launch queue are reached from Routes; they open there again.
            Page::Routes | Page::Compose | Page::Queue => "routes",
            Page::Vpn => "vpn",
            Page::Settings => "settings",
        }
    }

    pub fn from_name(name: &str) -> Self {
        match name {
            "vpn" => Page::Vpn,
            "settings" => Page::Settings,
            _ => Page::Routes,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Selection {
    Interface(String),
    App(String),
}

impl Selection {
    pub fn encode(&self) -> String {
        match self {
            Selection::Interface(name) => format!("lane:{name}"),
            Selection::App(key) => key.clone(),
        }
    }

    pub fn decode(text: &str) -> Option<Self> {
        if let Some(name) = text.strip_prefix("lane:") {
            Some(Selection::Interface(name.into()))
        } else if text.starts_with("app:") || text.starts_with("job:") {
            Some(Selection::App(text.into()))
        } else {
            None
        }
    }
}

/// The Route an app page.
#[derive(Clone, Default)]
pub struct Composer {
    pub search: TextEdit,
    pub path: TextEdit,
    pub app: Option<App>,
    pub iface: String,
    pub interface_chosen: bool,
    pub manual: bool,
    pub advanced: bool,
    pub dns: TextEdit,
    pub down: TextEdit,
    pub up: TextEdit,
    pub policy: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JobPhase {
    /// On the Launch queue, waiting for Start.
    Held,
    Queued,
    Checking,
    Sending,
    Failed,
    /// A Launch queue item that was routed; it stays listed until dismissed.
    Done,
}

/// An app on its way onto a route: queued for the next batch, being checked, or failed.
#[derive(Clone, Debug)]
pub struct Job {
    pub id: u64,
    pub app: App,
    pub iface: String,
    pub policy: String,
    pub dns: Value,
    pub limit: Value,
    pub remember: bool,
    pub phase: JobPhase,
    pub error: Option<String>,
    /// The bridge's error code for a failed add; `needs_restart` makes Retry a "Close and reopen".
    pub code: String,
    /// Added with "Add to queue": listed on the Launch queue page, not on the network cards.
    pub queued: bool,
    /// What happened to a routed Launch queue item.
    pub outcome: Option<String>,
}

impl Job {
    pub fn key(&self) -> String {
        format!("job:{}", self.id)
    }

    fn op(&self, saved_routes: bool) -> Value {
        if self.policy == "adopt" && !saved_routes {
            return json!({"op": "adopt", "iface": self.iface, "app": self.app.path});
        }
        let mut op = json!({
            "op": "bind", "iface": self.iface, "app": self.app.path,
            "running_policy": self.policy, "dns": self.dns
        });
        if !self.limit.is_null() {
            op["limit"] = self.limit.clone();
        }
        op
    }
}

/// DNS and speed limit for a new route.
#[derive(Clone, Debug)]
pub struct RouteOptions {
    pub dns: Value,
    pub limit: Value,
}

impl Default for RouteOptions {
    fn default() -> Self {
        Self {
            dns: json!("keep"),
            limit: Value::Null,
        }
    }
}

#[derive(Clone)]
pub enum ConfirmAction {
    Ops(Vec<Op>),
    Reset,
    UnsubscribeNewsletter,
}

#[derive(Clone)]
pub enum Dialog {
    Confirm {
        title: String,
        detail: String,
        label: &'static str,
        danger: bool,
        action: ConfirmAction,
    },
    Running {
        id: u64,
        count: u64,
    },
    Dns(String),
    Limit(String),
    /// The networks an app row can move to (route key).
    Move(String),
    /// Close and reopen, or move without restarting, for a running app moved to `to`.
    MoveChoice {
        key: String,
        to: String,
    },
    /// A file dropped outside the network cards: the networks it can be routed through.
    RouteThrough(App),
    Import,
    /// How to get a newer InterMux.
    Update(Update),
    /// Open-source licence notices bundled with this build.
    Licences,
}

/// A change the status bar offers to undo.
#[derive(Clone, Debug, PartialEq)]
pub struct Offer {
    pub text: String,
    pub undo: Vec<Op>,
    pub until: Instant,
}

/// What failed on a row, and what Retry sends again.
#[derive(Clone, Debug, PartialEq)]
pub struct RowError {
    pub message: String,
    pub retry: Option<Op>,
    /// The bridge's error code; `needs_restart` makes Retry a "Close and reopen".
    pub code: String,
}

impl RowError {
    /// The app must restart to finish the change: a question, not a failure.
    pub fn needs_restart(&self) -> bool {
        self.code == NEEDS_RESTART
    }

    /// What the row's Status column says.
    pub fn text(&self) -> String {
        if self.needs_restart() {
            self.message.clone()
        } else {
            format!("Failed: {}", self.message)
        }
    }

    /// The row's first button: (label, help).
    pub fn retry_button(&self) -> (&'static str, &'static str) {
        if self.needs_restart() {
            (
                "Close and reopen",
                "Close the app and open it again through the new network",
            )
        } else {
            ("Retry", "Try this again")
        }
    }
}

/// Where an in-app drag can land.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DropTarget {
    Default,
    Lane(String),
}

#[derive(Clone, Debug, PartialEq)]
pub enum DragSource {
    /// An app row: (route key).
    Route(String),
}

#[derive(Clone, Debug, PartialEq)]
pub struct DragState {
    pub source: DragSource,
    pub name: String,
    pub at: [f32; 2],
    pub active: bool,
    pub target: Option<DropTarget>,
}

/// What a drop does.
#[derive(Clone, Debug, PartialEq)]
pub enum DropOutcome {
    Move { key: String, to: String },
    Remove { key: String },
    Reject(String),
    Nothing,
}

/// An OS file drag over a lane: the lane and whether it takes the drag.
#[derive(Clone, Debug, PartialEq)]
pub struct FileHover {
    pub iface: String,
    pub accepted: bool,
}

/// Where a resolved file (`resolve_app`) goes.
#[derive(Clone, Debug)]
pub enum RouteTo {
    /// Through this lane, now or onto the Launch queue (`held`).
    Lane {
        iface: String,
        held: bool,
        options: RouteOptions,
    },
    /// The "Route <app> through…" chooser.
    Choose,
}

struct Pending {
    op: String,
    label: String,
    row: Option<String>,
    then: Vec<Op>,
    /// For resolve_app: where the resolved app goes.
    route_to: Option<RouteTo>,
    /// The window had keyboard focus when this was sent.
    focused: bool,
}

#[derive(Default)]
pub struct State {
    tx: Option<Sender<Input>>,
    next_id: u64,
    pending: BTreeMap<u64, Pending>,
    pub demo: bool,
    pub narrow: bool,
    pub logo: Option<Image>,
    pub icons: BTreeMap<String, Image>,
    image_cache: Option<ImageCache>,
    pub reset_kill_apps: bool,
    pub page: Page,
    pub snapshot: Option<Snapshot>,
    pub snapshot_error: Option<String>,
    force_snapshot: bool,
    pub apps: Vec<App>,
    pub apps_loaded: bool,
    pub vpns: Vec<Vpn>,
    pub vpn_loaded: bool,
    pub apps_only: bool,
    pub selection: Option<Selection>,
    pub details_open: bool,
    pub composer: Composer,
    pub dialog: Option<Dialog>,
    /// A move the tray left for this window to ask about, and when it stops waiting.
    pub asked: Option<(MoveRequest, Instant)>,
    pub remember: bool,
    pub field: TextEdit,
    pub field2: TextEdit,
    pub form_error: Option<String>,
    pub status: Option<(String, bool)>,
    pub offer: Option<Offer>,
    /// What Ctrl+Z undoes: the last change that can be undone, kept after its offer expires.
    pub last_undo: Vec<Op>,
    pub jobs: Vec<Job>,
    batch_due: Option<Instant>,
    pub row_work: BTreeMap<String, String>,
    pub row_errors: BTreeMap<String, RowError>,
    pub histories: BTreeMap<String, VecDeque<f64>>,
    pub public_ips: BTreeMap<String, String>,
    verified_at: BTreeMap<String, Instant>,
    pub report: Option<String>,
    batch_check: Vec<u64>,
    batch_submit: Vec<u64>,
    running: VecDeque<(u64, u64)>,
    pub drag: Option<DragState>,
    pub file_hover: Option<FileHover>,
    /// Lane rects in window points, for in-app drops; `""` is the Default network row.
    pub lane_rects: BTreeMap<String, [f32; 4]>,
    pub memory: UiMemory,
    memory_path: Option<PathBuf>,
    memory_due: Option<Instant>,
    notices_seen: bool,
    /// Whether the OS window has keyboard focus; `None` until the platform says.
    pub window_focused: Option<bool>,
    pub newsletter: Newsletter,
    /// A reply came after the window lost focus to an authorization prompt: take it back.
    refocus: bool,
    pub updates: Updates,
    /// Settings lists every recently removed route, not only the newest few.
    pub all_removed: bool,
    /// The column width and the sections in the right column of Settings, while that page is open.
    pub settings_right: RefCell<Option<(f32, Vec<Section>)>>,
}

impl State {
    /// The window's state with its remembered size, page, Details panel, selection and lane order.
    pub fn restored() -> Self {
        let path = memory::default_path();
        let mut memory = path.as_deref().map(memory::load).unwrap_or_default();
        memory.opens = memory.opens.saturating_add(1);
        let mut state = State {
            page: Page::from_name(&memory.page),
            details_open: memory.details_open.unwrap_or(true),
            selection: memory.selected.as_deref().and_then(Selection::decode),
            memory,
            memory_path: path,
            updates: Updates::restored(),
            ..State::default()
        };
        if state.page == Page::Vpn {
            state.page = Page::Routes;
        }
        state.remember_later();
        state
    }

    pub fn set_up_images(&mut self, waker: Waker) {
        let cache = ImageCache::new(waker);
        let logo = cache.svg(
            &include_bytes!("../../../website/public/brand/mark.svg")[..],
            30.0,
            2.0,
        );
        if self.demo {
            let _ = logo.wait();
            crate::ui::load_demo_icons(self, &cache);
        }
        self.logo = Some(logo);
        self.image_cache = Some(cache);
    }

    pub fn attach(&mut self, tx: Sender<Input>) {
        self.tx = Some(tx);
        self.apps_only = true;
    }

    fn id(&mut self) -> u64 {
        self.next_id += 1;
        self.next_id
    }

    pub fn windows(&self) -> bool {
        self.snapshot.as_ref().is_some_and(Snapshot::is_windows)
    }

    pub fn saved_routes(&self) -> bool {
        self.snapshot.as_ref().is_some_and(Snapshot::saved_routes)
    }

    pub fn interfaces(&self) -> &[Interface] {
        self.snapshot.as_ref().map_or(&[], |s| &s.interfaces)
    }

    pub fn bindings(&self) -> &[Binding] {
        self.snapshot.as_ref().map_or(&[], |s| &s.bindings)
    }

    pub fn interface(&self, name: &str) -> Option<&Interface> {
        self.interfaces().iter().find(|iface| iface.name == name)
    }

    pub fn binding(&self, key: &str) -> Option<&Binding> {
        self.bindings().iter().find(|b| b.key() == key)
    }

    pub fn lane_title(&self, name: &str) -> String {
        self.interface(name)
            .map_or_else(|| name.to_string(), |iface| iface.title().to_string())
    }

    /// Lanes in the remembered order; lanes the UI hasn't seen keep the bridge's order after them.
    pub fn lanes(&self) -> Vec<&Interface> {
        let mut lanes: Vec<_> = self.interfaces().iter().enumerate().collect();
        let order = &self.memory.lane_order;
        lanes.sort_by_key(|(index, iface)| {
            order
                .iter()
                .position(|name| *name == iface.name)
                .map_or((1, *index), |at| (0, at))
        });
        lanes.into_iter().map(|(_, iface)| iface).collect()
    }

    pub fn move_lane(&mut self, name: &str, step: isize) {
        let mut order: Vec<String> = self.lanes().iter().map(|i| i.name.clone()).collect();
        let Some(at) = order.iter().position(|n| n == name) else {
            return;
        };
        let to = at as isize + step;
        if to < 0 || to as usize >= order.len() {
            return;
        }
        order.swap(at, to as usize);
        self.memory.lane_order = order;
        self.remember_later();
    }

    // ---- requests -------------------------------------------------------------------------

    pub fn request(&mut self, op: &str, args: Value) -> Option<u64> {
        self.send(op, args, None, Vec::new(), None)
    }

    /// Sends `op`, marking `row` busy until it answers and sending `then` after it succeeds.
    pub fn request_row(
        &mut self,
        op: &str,
        args: Value,
        row: String,
        then: Vec<Op>,
    ) -> Option<u64> {
        self.send(op, args, Some(row), then, None)
    }

    fn send(
        &mut self,
        op: &str,
        args: Value,
        row: Option<String>,
        then: Vec<Op>,
        route_to: Option<RouteTo>,
    ) -> Option<u64> {
        if is_refresh(op) && self.pending.values().any(|p| p.op == op) {
            if op == "snapshot" && args["force"] == true {
                self.force_snapshot = true;
            }
            return None;
        }
        let label = self.describe(op, &args);
        if let Some(row) = &row {
            self.row_errors.remove(row);
            self.row_work.insert(row.clone(), work_word(op).into());
        }
        if self.demo {
            let result = match op {
                "running_apps" => Ok(json!({})),
                "batch" => Ok(Value::Array(
                    args["ops"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(|_| json!({"ok":true,"data":{}}))
                        .collect(),
                )),
                "snapshot" | "apps" | "vpn_list" => return None,
                _ => {
                    if let Some(row) = &row {
                        self.row_work.remove(row);
                    }
                    self.status = Some((
                        "Sample data. This action requires a live connection.".into(),
                        false,
                    ));
                    return None;
                }
            };
            let id = self.id();
            self.pending.insert(
                id,
                Pending {
                    op: op.into(),
                    label,
                    row,
                    then,
                    route_to,
                    focused: self.window_focused == Some(true),
                },
            );
            self.receive(
                Request {
                    id,
                    op: op.into(),
                    args,
                },
                result,
            );
            return Some(id);
        }
        let id = self.id();
        let request = Request {
            id,
            op: op.into(),
            args,
        };
        self.pending.insert(
            id,
            Pending {
                op: op.into(),
                label,
                row,
                then,
                route_to,
                focused: self.window_focused == Some(true),
            },
        );
        if let Some(Err(error)) = self.tx.as_ref().map(|tx| tx.send(Input::Request(request))) {
            let Input::Request(request) = error.0 else {
                unreachable!()
            };
            self.receive(
                request,
                Err("The desktop bridge has disconnected. Reopen InterMux to reconnect.".into()),
            );
        } else if self.tx.is_none() {
            if let Some(pending) = self.pending.remove(&id)
                && let Some(row) = pending.row
            {
                self.row_work.remove(&row);
            }
            return None;
        }
        Some(id)
    }

    fn app_name(&self, path: &str) -> String {
        self.bindings()
            .iter()
            .find(|b| b.app == path)
            .map(|b| b.name.clone())
            .or_else(|| {
                self.apps
                    .iter()
                    .find(|a| a.path == path)
                    .map(|a| a.name.clone())
            })
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| path.rsplit(['/', '\\']).next().unwrap_or(path).to_string())
    }

    /// What the status bar says while `op` runs.
    fn describe(&self, op: &str, args: &Value) -> String {
        let app = args["app"].as_str().map(|path| self.app_name(path));
        let app = app.as_deref().unwrap_or("the app");
        let lane = args["iface"]
            .as_str()
            .map(|name| self.lane_title(name))
            .unwrap_or_default();
        let to = args["to"]
            .as_str()
            .map(|name| self.lane_title(name))
            .unwrap_or_default();
        match op {
            "batch" if self.windows() || self.snapshot.as_ref().is_some_and(|s| s.passwordless) => {
                "Routing apps…".into()
            }
            "batch" => "Routing apps. Respond to the authorization prompt if one appears.".into(),
            "running_apps" => "Checking for running copies…".into(),
            "resolve_app" => "Checking the application…".into(),
            "save_report" => "Collecting diagnostics…".into(),
            "setup_engine" => {
                "Setting up InterMux. Approve the Windows administrator prompt.".into()
            }
            "vpn_connect" => "Connecting the VPN…".into(),
            "vpn_disconnect" => "Disconnecting the VPN…".into(),
            "remove_route" => format!("Removing the route for {app}…"),
            "restore_route" => format!("Routing {app} through {lane} again…"),
            "forget_route" => format!("Forgetting the route for {app}…"),
            "start_app" => format!("Starting {app} through {lane}…"),
            "stop_app" => format!("Closing {app}…"),
            "restart_app" => format!("Restarting {app}…"),
            "kill_app" => format!("Force quitting {app}…"),
            "move_app" => format!("Moving {app} to {to}…"),
            "release_adoption" => "Returning the app to the default network…".into(),
            "set_dns" => format!("Changing DNS for {lane}…"),
            "set_limit" => format!("Changing the speed limit for {lane}…"),
            "remove_namespace" => format!("Removing all routes on {lane}…"),
            "restore_now" => format!("Restoring routes on {lane}…"),
            "set_settings" => "Saving settings…".into(),
            "set_route_options" => format!("Saving the options for {app}…"),
            "verify" => format!("Checking the public IP of {lane}…"),
            "reconnect" => "Re-applying saved routes…".into(),
            "teardown_idle" => "Removing routes without running apps…".into(),
            "reset" => "Resetting InterMux…".into(),
            "passwordless" => "Changing authorization…".into(),
            "open_log" => format!("Opening the log for {app}…"),
            _ => "Working…".into(),
        }
    }

    /// `op` may show the Linux authorization prompt, which takes keyboard focus from the window.
    fn may_prompt(&self, op: &str) -> bool {
        !self.windows()
            && !self.snapshot.as_ref().is_some_and(|s| s.passwordless)
            && !crate::bridge::is_read(op)
    }

    /// True once after a reply to a change that took keyboard focus away (the authorization
    /// prompt): the window asks for it back, so Ctrl+Z works right after the click.
    pub fn take_refocus(&mut self) -> bool {
        std::mem::take(&mut self.refocus) && self.window_focused == Some(false)
    }

    /// The operation shown in the status bar while it runs (reads and refreshes excluded).
    pub fn busy(&self) -> Option<&str> {
        self.pending
            .values()
            .find(|p| {
                !is_refresh(&p.op) && !matches!(p.op.as_str(), "set_route_options" | "set_settings")
            })
            .map(|p| p.label.as_str())
    }

    /// An operation that changes everything (reset, setup) is running.
    pub fn blocked(&self) -> bool {
        self.pending
            .values()
            .any(|p| matches!(p.op.as_str(), "reset" | "setup_engine" | "passwordless"))
    }

    pub fn change_page(&mut self, page: Page) {
        self.page = page;
        self.drag = None;
        if page == Page::Vpn {
            self.request("vpn_list", json!({}));
        }
        match page {
            Page::Routes => self.newsletter_ask(),
            Page::Settings => self.newsletter_check(Instant::now()),
            _ => {}
        }
        self.remember_later();
    }

    pub fn select(&mut self, selection: Selection) {
        if self.selection.as_ref() != Some(&selection) {
            self.selection = Some(selection);
            self.remember_later();
        }
    }

    pub fn choose_interface(&mut self, name: String) {
        self.select(Selection::Interface(name));
    }

    // ---- UI memory ------------------------------------------------------------------------

    /// Notes a change to UI memory; `ui.json` is written once changes stop for a moment.
    pub fn remember_later(&mut self) {
        if self.memory_path.is_some() && self.memory_due.is_none() {
            self.memory_due = Some(Instant::now() + MEMORY_DELAY);
        }
    }

    pub fn window_resized(&mut self, w: f32, h: f32) {
        let size = [w.round(), h.round()];
        if self.memory.window != Some(size) {
            self.memory.window = Some(size);
            self.remember_later();
        }
    }

    /// Writes `ui.json` when it is due. True when a write was due (none is drawn).
    pub fn save_memory_if_due(&mut self, now: Instant) -> bool {
        let Some(due) = self.memory_due else {
            return false;
        };
        if now < due {
            return false;
        }
        self.memory_due = None;
        self.memory.page = self.page.name().into();
        self.memory.details_open = Some(self.details_open);
        self.memory.selected = self.selection.as_ref().map(Selection::encode);
        if let Some(path) = self.memory_path.clone() {
            // The write syncs to disk, so it runs off the window's thread.
            let memory = self.memory.clone();
            std::thread::spawn(move || {
                if let Err(error) = memory::save(&path, &memory) {
                    eprintln!("InterMux could not save {}: {error}", path.display());
                }
            });
        }
        true
    }

    pub fn memory_due(&self) -> Option<Instant> {
        self.memory_due
    }

    // ---- routing new apps -----------------------------------------------------------------

    /// The remembered "already running" choice for an app, from any of its saved routes.
    pub fn remembered_choice(&self, app: &str) -> Option<String> {
        self.bindings()
            .iter()
            .filter(|b| b.app == app)
            .map(Binding::choice)
            .find(|choice| *choice != "ask")
            .map(str::to_string)
    }

    /// Routes `app` through `iface`. On Linux the add waits up to a second for more adds, so
    /// one batch (and one password prompt) covers them; on Windows it goes out at once.
    /// Returns how long until the batch is due, for a wake-up.
    pub fn route_app(
        &mut self,
        app: App,
        iface: &str,
        options: RouteOptions,
        now: Instant,
    ) -> Result<Duration, String> {
        self.add_job(app, iface, options, false, None, now)
    }

    fn add_job(
        &mut self,
        app: App,
        iface: &str,
        options: RouteOptions,
        held: bool,
        policy: Option<&str>,
        now: Instant,
    ) -> Result<Duration, String> {
        let Some(lane) = self.interface(iface) else {
            return Err("Not connected".into());
        };
        if !lane.routable() {
            return Err("Not connected".into());
        }
        if !app.bindable {
            return Err(app
                .reason
                .clone()
                .filter(|reason| !reason.is_empty())
                .unwrap_or_else(|| "Not an application".into()));
        }
        if self
            .bindings()
            .iter()
            .any(|b| b.iface == iface && b.app == app.path && b.kind != "shifted")
            && self.saved_routes()
        {
            let key = route_key(iface, &app.path);
            let binding = self.binding(&key).cloned();
            if let Some(binding) = binding.filter(|b| b.route_status() == RouteStatus::NotRunning) {
                self.request_row(
                    "start_app",
                    json!({"iface": binding.iface, "app": binding.app}),
                    key.clone(),
                    Vec::new(),
                );
            }
            self.select(Selection::App(key));
            return Ok(Duration::ZERO);
        }
        if self.jobs.iter().any(|j| {
            j.iface == iface
                && j.app.path == app.path
                && !matches!(j.phase, JobPhase::Failed | JobPhase::Done)
        }) {
            return Ok(self.batch_wait(now));
        }
        self.jobs
            .retain(|j| !(j.iface == iface && j.app.path == app.path));
        if self
            .jobs
            .iter()
            .filter(|j| j.phase != JobPhase::Done)
            .count()
            >= 50
        {
            return Err("Start or remove queued apps before adding more. A batch can contain up to 50 apps.".into());
        }
        let policy = policy
            .filter(|policy| *policy != "ask")
            .map(str::to_string)
            .or_else(|| self.remembered_choice(&app.path))
            .unwrap_or_else(|| "ask".into());
        let id = self.id();
        self.jobs.push(Job {
            id,
            app,
            iface: iface.into(),
            policy,
            dns: options.dns,
            limit: options.limit,
            remember: false,
            phase: if held {
                JobPhase::Held
            } else {
                JobPhase::Queued
            },
            error: None,
            code: String::new(),
            queued: held,
            outcome: None,
        });
        if held {
            return Ok(Duration::ZERO);
        }
        self.select(Selection::App(format!("job:{id}")));
        if self.windows() {
            self.batch_due = Some(now);
        } else if self.batch_due.is_none() {
            self.batch_due = Some(now + BATCH_WINDOW);
        }
        Ok(self.batch_wait(now))
    }

    fn batch_wait(&self, now: Instant) -> Duration {
        self.batch_due
            .map_or(Duration::ZERO, |due| due.saturating_duration_since(now))
    }

    pub fn batch_due(&self) -> Option<Instant> {
        self.batch_due
    }

    fn batch_running(&self) -> bool {
        !self.batch_check.is_empty() || !self.batch_submit.is_empty() || !self.running.is_empty()
    }

    /// Sends the queued adds once their second is up. True when anything was sent.
    pub fn flush_routes(&mut self, now: Instant) -> bool {
        let Some(due) = self.batch_due else {
            return false;
        };
        if now < due || self.batch_running() {
            return false;
        }
        self.batch_due = None;
        let ids: Vec<u64> = self
            .jobs
            .iter()
            .filter(|job| job.phase == JobPhase::Queued)
            .map(|job| job.id)
            .collect();
        if ids.is_empty() {
            return false;
        }
        self.start(ids);
        true
    }

    /// Retry a failed add right away.
    pub fn retry_job(&mut self, id: u64, now: Instant) -> Duration {
        if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
            job.phase = JobPhase::Queued;
            job.error = None;
            job.code.clear();
            if self.batch_due.is_none() {
                self.batch_due = Some(now);
            }
        }
        self.batch_wait(now)
    }

    /// Start on the Launch queue: the held items go out together (one batch on Linux).
    pub fn start_queue(&mut self, ids: &[u64], now: Instant) -> Duration {
        for job in self.jobs.iter_mut().filter(|job| ids.contains(&job.id)) {
            if matches!(job.phase, JobPhase::Held | JobPhase::Failed) {
                job.phase = JobPhase::Queued;
                job.error = None;
                job.code.clear();
            }
        }
        if self.batch_due.is_none() {
            self.batch_due = Some(now);
        }
        self.batch_wait(now)
    }

    /// The Launch queue's items that still wait for Start (or failed and can be started again).
    pub fn queue_pending(&self) -> Vec<u64> {
        self.jobs
            .iter()
            .filter(|job| job.queued && matches!(job.phase, JobPhase::Held | JobPhase::Failed))
            .map(|job| job.id)
            .collect()
    }

    pub fn dismiss_job(&mut self, id: u64) {
        self.jobs.retain(|job| job.id != id);
    }

    fn start(&mut self, ids: Vec<u64>) {
        for job in &mut self.jobs {
            if ids.contains(&job.id) {
                job.phase = JobPhase::Checking;
                job.error = None;
                job.code.clear();
            }
        }
        self.batch_check = ids;
        let paths: Vec<_> = self
            .jobs
            .iter()
            .filter(|job| self.batch_check.contains(&job.id) && job.policy == "ask")
            .map(|job| job.app.path.clone())
            .collect();
        if paths.is_empty() {
            self.next_running();
        } else {
            self.request("running_apps", json!({"paths": paths}));
        }
    }

    /// The answer to the "already running" dialog for job `id`; `None` leaves the app unrouted.
    pub fn running_choice(&mut self, id: u64, policy: Option<&str>) {
        if let Some(policy) = policy {
            let remember = self.remember;
            if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id) {
                job.policy = policy.to_string();
                job.remember = remember;
            }
        } else {
            if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id && job.queued) {
                // A Launch queue item stays listed, to start again later.
                job.phase = JobPhase::Failed;
                job.error =
                    Some("Skipped. Start again to choose how to handle the running app.".into());
            } else {
                if let Some(job) = self.jobs.iter().find(|job| job.id == id) {
                    self.status = Some((format!("{} was not routed.", job.app.name), false));
                }
                self.jobs.retain(|job| job.id != id);
            }
            self.batch_check.retain(|candidate| *candidate != id);
        }
        self.next_running();
    }

    fn next_running(&mut self) {
        self.dialog = None;
        if let Some((id, count)) = self.running.pop_front() {
            self.remember = true;
            self.dialog = Some(Dialog::Running { id, count });
            return;
        }
        self.batch_submit = std::mem::take(&mut self.batch_check);
        if self.batch_submit.is_empty() {
            return;
        }
        let saved = self.saved_routes();
        let mut ops = Vec::new();
        for id in &self.batch_submit {
            if let Some(job) = self.jobs.iter_mut().find(|j| j.id == *id) {
                job.phase = JobPhase::Sending;
                ops.push(job.op(saved));
            }
        }
        self.request("batch", json!({"ops": ops}));
    }

    fn fail_jobs(&mut self, ids: &[u64], error: &str) {
        for job in &mut self.jobs {
            if ids.contains(&job.id) {
                job.phase = JobPhase::Failed;
                job.error = Some(error.into());
            }
        }
    }

    /// Queued adds that arrived while a batch ran go out as soon as it finishes.
    fn batch_finished(&mut self) {
        if self.jobs.iter().any(|job| job.phase == JobPhase::Queued) && self.batch_due.is_none() {
            self.batch_due = Some(Instant::now());
        }
    }

    // ---- route actions --------------------------------------------------------------------

    /// How a move treats a running app: its remembered choice, or `None` to ask.
    pub fn move_policy(&self, binding: &Binding) -> Option<&'static str> {
        if !self.saved_routes() || !binding.running {
            return Some("close");
        }
        match binding.choice() {
            "close" => Some("close"),
            // A remembered "move without restarting" closes and reopens while the bridge says
            // a live move can't work.
            "adopt" if binding.live_move => Some("adopt"),
            "adopt" => Some("close"),
            _ => None,
        }
    }

    /// Takes over a move from the tray whose app is running with no remembered choice.
    pub fn ask_move(&mut self, request: MoveRequest, now: Instant) {
        self.asked = Some((request, now + ASK_WAIT));
    }

    /// Shows the tray's move as the usual "Application running" question, once the app's route is
    /// known and no other dialog is open. True when it was shown.
    pub fn show_asked_move(&mut self, now: Instant) -> bool {
        let Some((request, until)) = &self.asked else {
            return false;
        };
        if now >= *until {
            self.asked = None;
            return false;
        }
        let (key, to) = (route_key(&request.iface, &request.app), request.to.clone());
        if self.dialog.is_some() || self.binding(&key).is_none() || self.interface(&to).is_none() {
            return false;
        }
        if self.page != Page::Routes {
            self.change_page(Page::Routes);
        }
        self.asked = None;
        self.select(Selection::App(key.clone()));
        self.remember = true;
        self.dialog = Some(Dialog::MoveChoice { key, to });
        true
    }

    pub fn move_route(&mut self, key: &str, to: &str, policy: &str, remember: bool) {
        let Some(binding) = self.binding(key).cloned() else {
            return;
        };
        let policy = if binding.offers(policy) {
            policy
        } else {
            "close"
        };
        let mut args = json!({"iface": binding.iface, "app": binding.app, "to": to});
        let mut then = Vec::new();
        if self.saved_routes() {
            args["running_policy"] = json!(policy);
            if remember {
                then.push((
                    "set_route_options".to_string(),
                    json!({"iface": to, "app": binding.app, "running_choice": policy}),
                ));
            }
        }
        self.request_row("move_app", args, key.to_string(), then);
    }

    /// Takes the app off its route without closing it.
    pub fn remove_route(&mut self, key: &str) {
        let Some(binding) = self.binding(key).cloned() else {
            return;
        };
        if self.saved_routes() {
            self.request_row(
                "remove_route",
                json!({"iface": binding.iface, "app": binding.app}),
                key.into(),
                Vec::new(),
            );
        } else if binding.kind == "shifted" {
            self.request_row(
                "release_adoption",
                json!({"id": binding.id}),
                key.into(),
                Vec::new(),
            );
        } else {
            self.status = Some((
                "Update InterMux to remove a route without closing the app.".into(),
                true,
            ));
        }
    }

    pub fn can_remove(&self, binding: &Binding) -> bool {
        self.saved_routes() || binding.kind == "shifted"
    }

    /// Start, or Restart for a running app.
    pub fn start_or_restart(&mut self, key: &str) {
        let Some(binding) = self.binding(key).cloned() else {
            return;
        };
        let args = json!({"iface": binding.iface, "app": binding.app});
        let op = match binding.route_status() {
            RouteStatus::Routed => "restart_app",
            _ if self.saved_routes() => "start_app",
            _ => "restart_app",
        };
        self.request_row(op, args, key.into(), Vec::new());
    }

    /// Retry a failed row: what failed on it, else re-apply the saved route.
    pub fn retry_row(&mut self, key: &str) {
        if let Some(RowError {
            retry: Some((op, args)),
            ..
        }) = self.row_errors.get(key).cloned()
        {
            self.request_row(&op, args, key.into(), Vec::new());
        } else if let Some(binding) = self.binding(key).cloned() {
            self.request_row(
                "restore_route",
                json!({"iface": binding.iface, "app": binding.app}),
                key.into(),
                Vec::new(),
            );
        }
    }

    pub fn set_route_option(&mut self, key: &str, option: &str, value: Value) {
        let Some(binding) = self.binding(key).cloned() else {
            return;
        };
        let mut args = json!({"iface": binding.iface, "app": binding.app});
        args[option] = value.clone();
        // Show the new value at once; the next snapshot confirms it.
        if let Some(snapshot) = self.snapshot.as_mut()
            && let Some(b) = snapshot.bindings.iter_mut().find(|b| b.key() == key)
        {
            match option {
                "restore" => b.restore = value.as_bool().unwrap_or(true),
                "running_choice" => b.running_choice = value.as_str().unwrap_or("ask").into(),
                _ => {}
            }
        }
        self.request("set_route_options", args);
    }

    /// The ops that remove every route on a lane.
    pub fn remove_all_ops(&self, iface: &str) -> Vec<Op> {
        if !self.saved_routes() {
            return vec![("remove_namespace".into(), json!({"iface": iface}))];
        }
        self.bindings()
            .iter()
            .filter(|b| b.iface == iface)
            .map(|b| {
                (
                    "remove_route".to_string(),
                    json!({"iface": b.iface, "app": b.app}),
                )
            })
            .collect()
    }

    pub fn run_ops(&mut self, ops: Vec<Op>) {
        for (op, args) in ops {
            let row = match (args["iface"].as_str(), args["app"].as_str()) {
                (Some(iface), Some(app)) => Some(route_key(iface, app)),
                _ => None,
            };
            match row {
                Some(row) => self.request_row(&op, args, row, Vec::new()),
                None => self.request(&op, args),
            };
        }
    }

    /// Ctrl+Z, or the status bar's Undo.
    pub fn undo(&mut self) {
        let ops = std::mem::take(&mut self.last_undo);
        self.offer = None;
        if ops.is_empty() {
            self.status = Some(("Nothing to undo.".into(), false));
            return;
        }
        self.run_ops(ops);
    }

    fn offer(&mut self, text: String, undo: Vec<Op>) {
        self.status = None;
        if !undo.is_empty() {
            self.last_undo = undo.clone();
        }
        self.offer = Some(Offer {
            text,
            undo,
            until: Instant::now() + UNDO_TIME,
        });
    }

    /// Drops an expired Undo offer. True when one was dropped.
    pub fn expire_offer(&mut self, now: Instant) -> bool {
        if self.offer.as_ref().is_some_and(|offer| now >= offer.until) {
            self.offer = None;
            return true;
        }
        false
    }

    // ---- drops ----------------------------------------------------------------------------

    /// What dropping `source` on `target` does.
    pub fn drop_outcome(&self, source: &DragSource, target: &DropTarget) -> DropOutcome {
        match (source, target) {
            (DragSource::Route(key), DropTarget::Default) => match self.binding(key) {
                Some(binding) if self.can_remove(binding) => {
                    DropOutcome::Remove { key: key.clone() }
                }
                Some(_) => DropOutcome::Reject("Update InterMux to remove routes".into()),
                None => DropOutcome::Nothing,
            },
            (DragSource::Route(key), DropTarget::Lane(to)) => {
                let Some(binding) = self.binding(key) else {
                    return DropOutcome::Nothing;
                };
                if binding.iface == *to {
                    return DropOutcome::Nothing;
                }
                match self.interface(to) {
                    Some(lane) if lane.routable() => DropOutcome::Move {
                        key: key.clone(),
                        to: to.clone(),
                    },
                    _ => DropOutcome::Reject("Not connected".into()),
                }
            }
        }
    }

    /// The header text a lane shows while a drag is over it.
    pub fn drop_hint(&self, target: &DropTarget) -> Option<(String, bool)> {
        let drag = self.drag.as_ref().filter(|d| d.active)?;
        if drag.target.as_ref() != Some(target) {
            return None;
        }
        let name = &drag.name;
        Some(match self.drop_outcome(&drag.source, target) {
            DropOutcome::Move { .. } => (format!("Drop to move {name} here"), true),
            DropOutcome::Remove { .. } => (format!("Drop to remove the route for {name}"), true),
            DropOutcome::Reject(reason) => (reason, false),
            DropOutcome::Nothing => return None,
        })
    }

    // ---- replies --------------------------------------------------------------------------

    /// Applies a reply and reports whether anything the view reads changed. A periodic
    /// snapshot that repeats the last one returns false, so Rune skips the rebuild and redraw.
    pub fn receive(&mut self, request: Request, response: Result<Value, Failure>) -> bool {
        if request.op != "snapshot" {
            self.apply(request, response);
            return true;
        }
        let before = (
            self.snapshot.clone(),
            self.snapshot_error.clone(),
            self.histories.clone(),
            self.selection.clone(),
            self.public_ips.clone(),
            self.offer.clone(),
            self.newsletter.card,
        );
        self.apply(request, response);
        before.0 != self.snapshot
            || before.1 != self.snapshot_error
            || before.2 != self.histories
            || before.3 != self.selection
            || before.4 != self.public_ips
            || before.5 != self.offer
            || before.6 != self.newsletter.card
    }

    fn apply(&mut self, request: Request, response: Result<Value, Failure>) {
        let pending = self.pending.remove(&request.id);
        if pending.as_ref().is_some_and(|p| p.focused)
            && self.window_focused == Some(false)
            && self.may_prompt(&request.op)
        {
            self.refocus = true;
        }
        let (row, then, route_to) = pending
            .map(|p| (p.row, p.then, p.route_to))
            .unwrap_or_default();
        if let Some(row) = &row {
            self.row_work.remove(row);
        }
        if request.op == "snapshot" && std::mem::take(&mut self.force_snapshot) {
            self.request("snapshot", json!({"force": true}));
        }
        let result = match response {
            Ok(result) => result,
            Err(error) => {
                self.failed(&request, row, error);
                return;
            }
        };
        if let Some(row) = &row {
            self.row_errors.remove(row);
        }
        for (op, args) in then {
            self.request(&op, args);
        }
        match request.op.as_str() {
            "snapshot" => self.apply_snapshot(result),
            "apps" => match serde_json::from_value(result) {
                Ok(apps) => {
                    let apps: Vec<App> = apps;
                    if let Some(cache) = &self.image_cache {
                        self.icons = apps
                            .iter()
                            .filter_map(|app| {
                                let path = app.icon.as_ref()?;
                                Some((app.path.clone(), cache.file(path, 30.0, 2.0)))
                            })
                            .collect();
                    }
                    self.apps = apps;
                    self.apps_loaded = true;
                }
                Err(error) => {
                    self.status = Some((format!("Could not read installed apps. {error}"), true))
                }
            },
            "resolve_app" => match serde_json::from_value::<App>(result) {
                Ok(app) => {
                    if let Some(to) = route_to {
                        self.route_resolved(app, to);
                    }
                }
                Err(_) => self.status = Some(("Not an application".into(), true)),
            },
            "running_apps" => {
                self.running = self
                    .batch_check
                    .iter()
                    .filter_map(|id| {
                        let job = self
                            .jobs
                            .iter()
                            .find(|j| j.id == *id && j.policy == "ask")?;
                        let count = result[&job.app.path].as_u64().unwrap_or(0);
                        (count > 0).then_some((*id, count))
                    })
                    .collect();
                self.next_running();
            }
            "batch" => self.apply_batch(&result),
            "vpn_list" => match serde_json::from_value(result) {
                Ok(vpns) => {
                    self.vpns = vpns;
                    self.vpn_loaded = true;
                }
                Err(error) => {
                    self.status = Some((format!("Could not read VPN connections. {error}"), true))
                }
            },
            "verify" => {
                let iface = request.args["iface"].as_str().unwrap_or_default();
                let title = self.lane_title(iface);
                if let Some(ip) = result["public_ip"].as_str() {
                    self.public_ips.insert(iface.into(), ip.into());
                    self.verified_at.insert(iface.into(), Instant::now());
                    self.status = Some((format!("{title} public IP · {ip}"), false));
                } else {
                    self.public_ips.remove(iface);
                    self.verified_at.remove(iface);
                    self.status = Some((
                        format!(
                            "Could not check the public IP for {title}. {}",
                            result["error"].as_str().unwrap_or_default()
                        ),
                        true,
                    ));
                }
            }
            "save_report" => {
                self.report = result["path"].as_str().map(str::to_string);
                self.status = self
                    .report
                    .as_ref()
                    .map(|path| (format!("Saved report to {path}"), false));
            }
            "set_settings" => {
                if let Ok(settings) = serde_json::from_value::<Settings>(result["settings"].clone())
                    && result["settings"].is_object()
                    && let Some(snapshot) = self.snapshot.as_mut()
                {
                    snapshot.settings = Some(settings);
                }
                self.request("snapshot", json!({}));
            }
            "set_route_options" => {
                self.request("snapshot", json!({}));
            }
            op => self.apply_action(op, &request.args, &result),
        }
    }

    fn failed(&mut self, request: &Request, row: Option<String>, failure: Failure) {
        let error = failure.message;
        match request.op.as_str() {
            "snapshot" => self.snapshot_error = Some(error),
            "resolve_app" if self.page == Page::Compose => self.form_error = Some(error),
            "resolve_app" => self.status = Some((format!("Not an application. {error}"), true)),
            "running_apps" => {
                let ids = std::mem::take(&mut self.batch_check);
                self.fail_jobs(&ids, &error);
                self.batch_finished();
            }
            "batch" => {
                let ids = std::mem::take(&mut self.batch_submit);
                self.fail_jobs(&ids, &error);
                self.batch_finished();
                self.request("snapshot", json!({}));
            }
            "set_route_options" | "set_settings" => {
                self.status = Some((error, true));
                self.request("snapshot", json!({}));
            }
            // A move without restarting the bridge can't do: offer the same move closing the app
            // (never remembered as the app's choice).
            "move_app" if failure.code == NEEDS_RESTART => {
                let app = request.args["app"]
                    .as_str()
                    .map(|path| self.app_name(path))
                    .unwrap_or_else(|| "The app".into());
                let mut close = request.args.clone();
                close["running_policy"] = json!("close");
                let error = RowError {
                    message: format!("{app} must restart to move"),
                    retry: Some(("move_app".into(), close)),
                    code: failure.code,
                };
                match row {
                    Some(row) if self.row_exists(&row) => {
                        self.row_errors.insert(row, error);
                    }
                    _ => self.status = Some((format!("{}.", error.message), true)),
                }
                self.request("snapshot", json!({}));
            }
            op => match row {
                Some(row) if self.row_exists(&row) => {
                    self.row_errors.insert(
                        row,
                        RowError {
                            message: error,
                            retry: Some((op.into(), request.args.clone())),
                            code: failure.code,
                        },
                    );
                    self.request("snapshot", json!({}));
                }
                _ => self.status = Some((error, true)),
            },
        }
    }

    fn row_exists(&self, key: &str) -> bool {
        self.bindings()
            .iter()
            .any(|b| b.key() == key || route_key(&b.iface, &b.app) == key)
    }

    fn apply_batch(&mut self, result: &Value) {
        let ids = std::mem::take(&mut self.batch_submit);
        let saved = self.saved_routes();
        let mut routed = Vec::new();
        let mut undo = Vec::new();
        let mut follow = Vec::new();
        for (index, id) in ids.iter().enumerate() {
            let Some(job) = self.jobs.iter_mut().find(|job| job.id == *id) else {
                continue;
            };
            let entry = &result[index];
            if entry["ok"].as_bool() == Some(true) {
                let mut note = format!("{} is routed through {{lane:{}}}", job.app.name, job.iface);
                if let Some(warnings) = entry["data"]["warnings"].as_array() {
                    for warning in warnings.iter().filter_map(Value::as_str) {
                        note.push_str(". ");
                        note.push_str(warning);
                    }
                }
                if job.queued {
                    let mut outcome = if job.policy == "adopt" {
                        String::from("Moved without restarting")
                    } else {
                        String::from("Started")
                    };
                    if let Some(warnings) = entry["data"]["warnings"].as_array() {
                        for warning in warnings.iter().filter_map(Value::as_str) {
                            outcome.push_str(". ");
                            outcome.push_str(warning);
                        }
                    }
                    job.outcome = Some(outcome);
                }
                routed.push((job.id, job.iface.clone(), job.app.path.clone(), note));
                if saved {
                    undo.push((
                        "remove_route".to_string(),
                        json!({"iface": job.iface, "app": job.app.path}),
                    ));
                    if job.remember && job.policy != "ask" {
                        follow.push((
                            "set_route_options".to_string(),
                            json!({"iface": job.iface, "app": job.app.path, "running_choice": job.policy}),
                        ));
                    }
                }
            } else {
                job.phase = JobPhase::Failed;
                job.error = Some(entry["error"]["message"].as_str()
                    .unwrap_or("InterMux did not return a result for this app. Check the routes before retrying.").into());
                job.code = entry["error"]["code"].as_str().unwrap_or_default().into();
                match job.code.as_str() {
                    "running" | "already_running" | "app_running" => job.policy = "ask".into(),
                    // It cannot join the route while it runs: Retry closes and reopens it,
                    // and "move without restarting" is never remembered for it.
                    NEEDS_RESTART => {
                        job.error = Some(format!("{} must restart to be routed", job.app.name));
                        job.policy = "close".into();
                        job.remember = false;
                    }
                    _ => {}
                }
            }
        }
        let mut notes = Vec::new();
        for (id, iface, path, note) in routed {
            if let Some(job) = self.jobs.iter_mut().find(|job| job.id == id && job.queued) {
                job.phase = JobPhase::Done;
            } else {
                self.jobs.retain(|job| job.id != id);
            }
            if self.selection == Some(Selection::App(format!("job:{id}"))) {
                self.selection = Some(Selection::App(route_key(&iface, &path)));
            }
            notes.push(note.replace(&format!("{{lane:{iface}}}"), &self.lane_title(&iface)));
        }
        if !notes.is_empty() {
            let text = format!("{}.", notes.join(". "));
            if undo.is_empty() {
                self.status = Some((text, false));
            } else {
                self.offer(text, undo);
            }
        }
        for (op, args) in follow {
            self.request(&op, args);
        }
        self.batch_finished();
        self.request("snapshot", json!({}));
        self.request("apps", json!({}));
    }

    fn apply_action(&mut self, op: &str, args: &Value, result: &Value) {
        let app = args["app"]
            .as_str()
            .map(|path| self.app_name(path))
            .unwrap_or_else(|| "The app".into());
        let lane = args["iface"]
            .as_str()
            .map(|name| self.lane_title(name))
            .unwrap_or_default();
        let reply_undo = result["undo"]["op"]
            .as_str()
            .map(|op| vec![(op.to_string(), result["undo"]["args"].clone())]);
        let mut warning = false;
        let mut label = match op {
            "remove_route" => {
                let undo = reply_undo.unwrap_or_else(|| {
                    vec![(
                        "restore_route".into(),
                        json!({"iface": args["iface"], "app": args["app"]}),
                    )]
                });
                self.offer(
                    format!("Removed the route for {app}. It uses the default network now."),
                    undo,
                );
                self.request("snapshot", json!({}));
                return;
            }
            "move_app" => {
                let to = args["to"].as_str().unwrap_or_default();
                let undo = reply_undo.unwrap_or_else(|| {
                    let mut back = json!({"iface": to, "app": args["app"], "to": args["iface"]});
                    if let Some(policy) = args["running_policy"].as_str() {
                        back["running_policy"] = json!(policy);
                    }
                    vec![("move_app".into(), back)]
                });
                if let Some(Selection::App(key)) = &self.selection
                    && args["app"].as_str().is_some_and(|path| {
                        *key == route_key(args["iface"].as_str().unwrap_or_default(), path)
                    })
                {
                    self.selection = Some(Selection::App(route_key(
                        to,
                        args["app"].as_str().unwrap_or_default(),
                    )));
                }
                self.offer(format!("{app} moved to {}.", self.lane_title(to)), undo);
                self.request("snapshot", json!({}));
                return;
            }
            "stop_app" => {
                if self.saved_routes() {
                    let undo = vec![(
                        "start_app".to_string(),
                        json!({"iface": args["iface"], "app": args["app"]}),
                    )];
                    self.offer(format!("{app} closed. Its route is kept."), undo);
                    self.request("snapshot", json!({}));
                    return;
                }
                format!("{app} closed")
            }
            "restore_route" => format!("{app} is routed through {lane} again"),
            "forget_route" => format!("Forgot the route for {app}"),
            "start_app" => format!("{app} started through {lane}"),
            "restart_app" => format!("{app} restarted"),
            "kill_app" => format!("{app} force quit"),
            "release_adoption" => "The app uses the default network again".into(),
            "remove_namespace" => format!("Removed all routes on {lane}"),
            "restore_now" => {
                let names: Vec<_> = result["restored"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .collect();
                if names.is_empty() {
                    format!("Nothing waiting on {lane} could be restored yet")
                } else {
                    format!("Restored {} through {lane}", names.join(", "))
                }
            }
            "set_dns" => format!("DNS updated for {lane}"),
            "set_limit" => format!("Speed limit updated for {lane}"),
            "passwordless" => "Authorization settings updated".into(),
            "vpn_connect" => "VPN connected".into(),
            "vpn_disconnect" => "VPN disconnected".into(),
            "vpn_import" => "VPN imported".into(),
            "teardown_idle" => "Removed routes without running apps".into(),
            "reconnect" => "Saved routes re-applied".into(),
            "reset" => "Reset finished".into(),
            "open_log" => "Log opened".into(),
            "open_report" => "Report opened".into(),
            "open_report_folder" => "Report folder opened".into(),
            "setup_engine" => "InterMux is set up".into(),
            _ => "Done".into(),
        };
        if let Some(pids) = result["still_running"]
            .as_array()
            .filter(|pids| !pids.is_empty())
        {
            label = format!(
                "Some processes are still running ({})",
                pids.iter()
                    .map(Value::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            warning = true;
        } else if op == "remove_namespace" && result["removed"].as_bool() == Some(false) {
            label = format!("The routes on {lane} were not removed");
            warning = true;
        } else if let Some(warnings) = result["warnings"].as_array() {
            for note in warnings.iter().filter_map(Value::as_str) {
                label.push_str(". ");
                label.push_str(note);
                warning = true;
            }
        }
        if !label.ends_with('.') {
            label.push('.');
        }
        self.status = Some((label, warning));
        self.request("snapshot", json!({}));
        if op.starts_with("vpn_") {
            self.request("vpn_list", json!({}));
        }
    }

    fn apply_snapshot(&mut self, result: Value) {
        let snapshot = match serde_json::from_value::<Snapshot>(result) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.snapshot_error = Some(format!("Could not read the connection state. {error}"));
                return;
            }
        };
        self.snapshot_error = None;
        self.verified_at.retain(|iface, stamp| {
            let fresh = stamp.elapsed() < Duration::from_secs(300)
                && snapshot
                    .interfaces
                    .iter()
                    .any(|item| &item.name == iface && item.is_up());
            if !fresh {
                self.public_ips.remove(iface);
            }
            fresh
        });
        for iface in &snapshot.interfaces {
            if !iface.is_up() {
                self.histories.remove(&iface.name);
                self.public_ips.remove(&iface.name);
            } else if let Some(down) = iface.rates.as_ref().and_then(|rate| rate.down) {
                let points = self.histories.entry(iface.name.clone()).or_default();
                if points.len() >= 42 {
                    points.pop_front();
                }
                points.push_back(down);
            }
        }
        self.histories
            .retain(|name, _| snapshot.interfaces.iter().any(|iface| &iface.name == name));
        let selection_exists = match &self.selection {
            Some(Selection::Interface(name)) => {
                snapshot.interfaces.iter().any(|iface| &iface.name == name)
            }
            Some(Selection::App(key)) => {
                snapshot.bindings.iter().any(|app| &app.key() == key)
                    || key
                        .strip_prefix("job:")
                        .and_then(|id| id.parse::<u64>().ok())
                        .is_some_and(|id| self.jobs.iter().any(|job| job.id == id))
            }
            None => false,
        };
        if !selection_exists {
            self.selection = snapshot
                .interfaces
                .iter()
                .find(|iface| iface.is_up())
                .map(|iface| Selection::Interface(iface.name.clone()));
        }
        // Lanes keep the order they were first seen in.
        let mut order_changed = false;
        for iface in &snapshot.interfaces {
            if !self.memory.lane_order.contains(&iface.name) {
                self.memory.lane_order.push(iface.name.clone());
                order_changed = true;
            }
        }
        if order_changed {
            self.remember_later();
        }
        self.lane_rects.retain(|name, _| {
            name.is_empty() || snapshot.interfaces.iter().any(|i| &i.name == name)
        });
        self.show_notices(&snapshot.notices);
        // Row errors for routes that are gone mean nothing any more.
        self.row_errors.retain(|key, _| {
            snapshot
                .bindings
                .iter()
                .any(|b| b.key() == *key || route_key(&b.iface, &b.app) == *key)
        });
        self.snapshot = Some(snapshot);
        self.newsletter_snapshot(Instant::now());
    }

    fn show_notices(&mut self, notices: &[Notice]) {
        let first = !self.notices_seen;
        self.notices_seen = true;
        let never_seen = self.memory.last_notice.is_none();
        let (fresh, seen) = fresh_notices(self.memory.last_notice, notices);
        if seen != self.memory.last_notice {
            self.memory.last_notice = seen;
            self.remember_later();
        }
        // The first window ever opened treats the notices already there as history.
        if first && never_seen {
            return;
        }
        let Some(newest) = fresh.last() else {
            return;
        };
        let text = if fresh.len() > 1 {
            fresh
                .iter()
                .map(|n| n.text.trim().trim_end_matches('.'))
                .collect::<Vec<_>>()
                .join(". ")
                + "."
        } else {
            newest.text.clone()
        };
        let undo: Vec<Op> = newest
            .undo
            .iter()
            .filter(|undo| !undo.op.is_empty())
            .map(|undo| (undo.op.clone(), undo.args.clone()))
            .collect();
        self.offer(text, undo);
    }

    // ---- dialogs --------------------------------------------------------------------------

    pub fn confirm(
        &mut self,
        title: impl Into<String>,
        detail: String,
        label: &'static str,
        danger: bool,
        action: ConfirmAction,
    ) {
        self.dialog = Some(Dialog::Confirm {
            title: title.into(),
            detail,
            label,
            danger,
            action,
        });
    }

    pub fn edit_interface(&mut self, iface: Interface, dns: bool) {
        self.field = TextEdit::default();
        self.field2 = TextEdit::default();
        self.form_error = None;
        if dns {
            self.field.text = iface.dns.join(", ");
            self.dialog = Some(Dialog::Dns(iface.name));
        } else {
            if let Some(limit) = iface.limit {
                self.field.text = limit.down.map(|v| v.to_string()).unwrap_or_default();
                self.field2.text = limit.up.map(|v| v.to_string()).unwrap_or_default();
            }
            self.dialog = Some(Dialog::Limit(iface.name));
        }
    }

    pub fn apply_interface(&mut self, iface: String, dns: bool) {
        if dns {
            match parse_dns(&self.field.text, "auto") {
                Ok(dns) => {
                    self.dialog = None;
                    if dns.is_array() {
                        self.memory.last_dns = Some(self.field.text.trim().to_string());
                        self.remember_later();
                    }
                    self.request("set_dns", json!({"iface": iface, "dns": dns}));
                }
                Err(error) => self.form_error = Some(error),
            }
        } else {
            match parse_limit(&self.field.text, &self.field2.text) {
                Ok(limit) => {
                    self.dialog = None;
                    self.request(
                        "set_limit",
                        json!({"iface": iface, "down": limit["down"], "up": limit["up"]}),
                    );
                }
                Err(error) => self.form_error = Some(error),
            }
        }
    }

    // ---- the Route an app page ---------------------------------------------------------

    /// Opens Route an app, with `iface` chosen (or the first network that can take a route).
    pub fn compose(&mut self, iface: Option<String>) {
        let interface_chosen = iface.is_some();
        self.composer = Composer {
            iface: iface.unwrap_or_else(|| {
                self.lanes()
                    .into_iter()
                    .find(|iface| iface.routable())
                    .map(|iface| iface.name.clone())
                    .unwrap_or_default()
            }),
            policy: "ask",
            interface_chosen,
            ..Composer::default()
        };
        self.form_error = None;
        self.dialog = None;
        self.page = Page::Compose;
        if !self.apps_loaded {
            self.request("apps", json!({}));
        }
    }

    pub fn choose_app(&mut self, app: App) {
        if let Some(iface) = &app.recent_iface
            && !self.composer.interface_chosen
            && self.interface(iface).is_some_and(Interface::routable)
        {
            self.composer.iface.clone_from(iface);
        }
        if self.composer.dns.text.is_empty()
            && let Some(dns) = &app.recent_dns
        {
            self.composer.dns.text.clone_from(dns);
        }
        // The app's remembered "already running" choice starts selected.
        if let Some(choice) = self.remembered_choice(&app.path) {
            self.composer.policy = match choice.as_str() {
                "close" => "close",
                "adopt" => "adopt",
                "separate" => "separate",
                _ => "ask",
            };
        }
        self.composer.app = Some(app);
        self.composer.manual = false;
        self.form_error = None;
    }

    /// Route now (`now`) or Add to queue on the Route an app page. Route now goes back to
    /// Routes with the new app selected; Add to queue opens the Launch queue.
    pub fn submit(&mut self, now: bool) -> Duration {
        self.form_error = None;
        let iface = self.composer.iface.clone();
        if !self.interface(&iface).is_some_and(Interface::routable) {
            self.form_error = Some("Choose an available interface.".into());
            return Duration::ZERO;
        }
        let dns = match parse_dns(&self.composer.dns.text, "keep") {
            Ok(dns) => dns,
            Err(error) => {
                self.form_error = Some(error);
                return Duration::ZERO;
            }
        };
        let limit = match parse_limit(&self.composer.down.text, &self.composer.up.text) {
            Ok(limit) => limit,
            Err(error) => {
                self.form_error = Some(error);
                return Duration::ZERO;
            }
        };
        let options = RouteOptions { dns, limit };
        if self.composer.manual {
            let path = self.composer.path.text.trim().to_string();
            if path.is_empty() {
                self.form_error = Some("Enter an executable path or command name.".into());
                return Duration::ZERO;
            }
            if self.demo {
                let app = demo_app(path);
                return self.add_from_composer(app, &iface, options, now);
            }
            self.send(
                "resolve_app",
                json!({"path": path}),
                None,
                Vec::new(),
                Some(RouteTo::Lane {
                    iface,
                    held: !now,
                    options,
                }),
            );
            return Duration::ZERO;
        }
        match self.composer.app.clone().filter(|a| a.bindable) {
            Some(app) => self.add_from_composer(app, &iface, options, now),
            None => {
                self.form_error = Some("Choose an app.".into());
                Duration::ZERO
            }
        }
    }

    fn add_from_composer(
        &mut self,
        app: App,
        iface: &str,
        options: RouteOptions,
        now: bool,
    ) -> Duration {
        // The page's "If the app is running" choice applies to this add.
        let policy = self.composer.policy;
        match self.add_job(app, iface, options, !now, Some(policy), Instant::now()) {
            Ok(wait) => {
                self.change_page(if now { Page::Routes } else { Page::Queue });
                wait
            }
            Err(error) => {
                self.form_error = Some(error);
                Duration::ZERO
            }
        }
    }

    /// Where a resolved file goes: through its lane, or to the "Route <app> through…" chooser.
    fn route_resolved(&mut self, app: App, to: RouteTo) {
        let name = app.name.clone();
        match to {
            RouteTo::Choose => {
                if !app.bindable {
                    let reason = app.reason.clone().filter(|r| !r.is_empty());
                    self.status = Some((
                        format!(
                            "{name}: {}.",
                            reason.unwrap_or_else(|| "Not an application".into())
                        ),
                        true,
                    ));
                } else {
                    self.dialog = Some(Dialog::RouteThrough(app));
                }
            }
            RouteTo::Lane {
                iface,
                held,
                options,
            } => {
                let from_composer = self.page == Page::Compose;
                if from_composer {
                    let now = !held;
                    self.add_from_composer(app, &iface, options, now);
                } else if let Err(reason) =
                    self.add_job(app, &iface, options, held, None, Instant::now())
                {
                    self.status = Some((format!("{name}: {reason}"), true));
                }
            }
        }
    }

    /// Resolves a dropped file and routes it through `iface`, or, with no lane, asks which
    /// network to use ("Route <app> through…").
    pub fn route_file(&mut self, path: String, iface: Option<&str>) {
        let to = match iface {
            Some(iface) => RouteTo::Lane {
                iface: iface.into(),
                held: false,
                options: RouteOptions::default(),
            },
            None => RouteTo::Choose,
        };
        if self.demo {
            self.route_resolved(demo_app(path), to);
            return;
        }
        self.send(
            "resolve_app",
            json!({"path": path}),
            None,
            Vec::new(),
            Some(to),
        );
    }
}

/// A sample-data stand-in for `resolve_app`.
fn demo_app(path: String) -> App {
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(&path)
        .trim_end_matches(".desktop")
        .to_string();
    App {
        name,
        path,
        bindable: true,
        ..App::default()
    }
}

/// Reads that are repeated, not queued: a second one while one runs is dropped.
fn is_refresh(op: &str) -> bool {
    matches!(op, "snapshot" | "apps" | "vpn_list")
}

/// What a row shows while an operation on it runs.
fn work_word(op: &str) -> &'static str {
    match op {
        "move_app" => "Moving…",
        "remove_route" | "release_adoption" | "forget_route" => "Removing…",
        "start_app" | "restart_app" | "restore_route" => "Starting…",
        "stop_app" | "kill_app" => "Closing…",
        "open_log" => "Opening the log…",
        _ => "Working…",
    }
}

/// The notices not shown yet, oldest first, and the newest id seen. Ids only grow; a list whose
/// newest id is below the last seen one comes from a peer that started counting again.
pub fn fresh_notices(last_seen: Option<u64>, notices: &[Notice]) -> (Vec<&Notice>, Option<u64>) {
    let newest = notices.iter().map(|n| n.id).max();
    let Some(newest) = newest else {
        return (Vec::new(), last_seen);
    };
    let seen = match last_seen {
        Some(seen) if newest >= seen => seen,
        Some(_) => 0,
        None => 0,
    };
    let mut fresh: Vec<_> = notices.iter().filter(|n| n.id > seen).collect();
    fresh.sort_by_key(|n| n.id);
    if last_seen.is_none() {
        // Nothing was seen before: only the newest one is news.
        fresh = fresh.split_off(fresh.len().saturating_sub(1));
    }
    (fresh, Some(newest))
}

/// The drop target under `point`: the innermost lane rect containing it.
pub fn hit_target(rects: &BTreeMap<String, [f32; 4]>, point: [f32; 2]) -> Option<DropTarget> {
    let [px, py] = point;
    rects
        .iter()
        .filter(|(_, [x, y, w, h])| px >= *x && px < x + w && py >= *y && py < y + h)
        .min_by(|a, b| (a.1[2] * a.1[3]).total_cmp(&(b.1[2] * b.1[3])))
        .map(|(name, _)| {
            if name.is_empty() {
                DropTarget::Default
            } else {
                DropTarget::Lane(name.clone())
            }
        })
}

pub fn parse_dns(s: &str, default: &str) -> Result<Value, String> {
    if s.trim().is_empty() {
        return Ok(json!(default));
    }
    let name = s.trim().to_ascii_lowercase();
    if name == "automatic" {
        return Ok(json!("auto"));
    }
    if matches!(name.as_str(), "auto" | "cloudflare" | "google" | "quad9") {
        return Ok(json!(name));
    }
    let addresses: Vec<_> = s
        .split(|ch: char| ch == ',' || ch.is_whitespace())
        .filter(|part| !part.is_empty())
        .collect();
    if addresses.is_empty()
        || addresses
            .iter()
            .any(|part| part.parse::<Ipv4Addr>().is_err())
    {
        return Err("Enter IPv4 addresses separated by commas, or use auto.".into());
    }
    Ok(json!(addresses))
}

pub fn parse_limit(down: &str, up: &str) -> Result<Value, String> {
    fn rate(s: &str) -> Result<Option<f64>, String> {
        if s.trim().is_empty() {
            return Ok(None);
        }
        let value = s
            .trim()
            .parse::<f64>()
            .ok()
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or_else(|| {
                "Enter a positive number in Mbit/s, or leave the limit blank.".to_string()
            })?;
        Ok((value > 0.0).then_some(value))
    }
    let down = rate(down)?;
    let up = rate(up)?;
    if down.is_none() && up.is_none() {
        Ok(Value::Null)
    } else {
        Ok(json!({"down": down, "up": up}))
    }
}

pub fn rate_text(value: Option<f64>) -> String {
    match value {
        None => "—".into(),
        Some(n) if n >= 1_000_000.0 => format!("{:.1} MB/s", n / 1_000_000.0),
        Some(n) if n >= 1_000.0 => format!("{:.0} kB/s", n / 1_000.0),
        Some(n) => format!("{n:.0} B/s"),
    }
}

/// "3 min ago" for a Unix time, from `now` (also Unix seconds).
pub fn ago(then: f64, now: f64) -> String {
    let secs = (now - then).max(0.0) as u64;
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86_400 => format!("{} h ago", secs / 3600),
        _ => format!("{} days ago", secs / 86_400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    fn lane(name: &str, state: &str) -> Interface {
        Interface {
            name: name.into(),
            kind: "wifi".into(),
            state: state.into(),
            bindable: true,
            ..Interface::default()
        }
    }

    fn route(iface: &str, app: &str, status: &str) -> Binding {
        Binding {
            iface: iface.into(),
            app: app.into(),
            name: app.rsplit('/').next().unwrap().into(),
            kind: "bound".into(),
            running: status == "routed",
            status: status.into(),
            ..Binding::default()
        }
    }

    fn state_with(platform: &str, saved: bool) -> (State, mpsc::Receiver<Input>) {
        let mut state = State::default();
        let (send, requests) = mpsc::channel();
        state.attach(send);
        state.snapshot = Some(Snapshot {
            interfaces: vec![
                lane("wlan0", "up"),
                lane("eth0", "up"),
                lane("usb0", "down"),
            ],
            bindings: vec![route("wlan0", "/usr/bin/firefox", "routed")],
            platform: platform.into(),
            settings: saved.then(Settings::default),
            ..Snapshot::default()
        });
        (state, requests)
    }

    fn next(requests: &mpsc::Receiver<Input>) -> Request {
        match requests.try_recv() {
            Ok(Input::Request(request)) => request,
            _ => panic!("expected a request"),
        }
    }

    /// The next request named `op`, skipping the snapshots and others before it.
    fn next_op(requests: &mpsc::Receiver<Input>, op: &str) -> Request {
        loop {
            let request = next(requests);
            if request.op == op {
                return request;
            }
        }
    }

    fn app(path: &str) -> App {
        App {
            name: path.rsplit('/').next().unwrap().into(),
            path: path.into(),
            bindable: true,
            ..App::default()
        }
    }

    #[test]
    fn old_snapshots_fill_every_new_field_with_todays_behaviour() {
        let old = json!({
            "interfaces": [{"name": "wlan0", "kind": "wifi", "state": "up", "bindable": true, "has_namespace": true}],
            "bindings": [{"iface": "wlan0", "app": "/usr/bin/firefox", "name": "Firefox", "kind": "bound", "running": false}],
        });
        let snapshot: Snapshot = serde_json::from_value(old).unwrap();
        assert!(!snapshot.saved_routes());
        assert!(snapshot.notices.is_empty() && snapshot.recently_removed.is_empty());
        let iface = &snapshot.interfaces[0];
        assert_eq!(iface.title(), "wlan0");
        assert!(iface.dns_editable() && iface.limit_editable());
        assert!(!iface.waiting);
        let binding = &snapshot.bindings[0];
        assert!(binding.restore);
        assert_eq!(binding.choice(), "ask");
        assert_eq!(binding.route_status(), RouteStatus::NotRunning);
        let new = json!({
            "interfaces": [{"name": "Wi-Fi 2", "ssid": "mist", "title": "mist", "can_set_dns": true, "has_namespace": false}],
            "bindings": [{"iface": "Wi-Fi 2", "app": "a", "status": "waiting", "restore": false, "running_choice": "adopt"}],
            "settings": {"auto_restore": false},
            "notices": [{"id": 3, "text": "hi", "undo": {"op": "restore_route", "args": {"iface": "x"}}}],
            "recently_removed": [{"app": "a", "name": "A", "iface": "x", "removed_at": 1765000000}],
        });
        let snapshot: Snapshot = serde_json::from_value(new).unwrap();
        assert_eq!(
            snapshot.settings,
            Some(Settings {
                auto_restore: false,
                route_on_start: false,
                reconnect_on_move: true
            })
        );
        assert_eq!(snapshot.interfaces[0].title(), "mist");
        assert!(snapshot.interfaces[0].dns_editable());
        assert!(!snapshot.interfaces[0].limit_editable());
        assert!(!snapshot.bindings[0].restore);
        assert_eq!(snapshot.bindings[0].choice(), "adopt");
        assert_eq!(
            snapshot.notices[0].undo.as_ref().unwrap().op,
            "restore_route"
        );
        assert_eq!(snapshot.recently_removed[0].removed_at, 1_765_000_000.0);
    }

    #[test]
    fn lane_title_falls_back_from_title_to_ssid_to_adapter() {
        let mut iface = lane("Wi-Fi 2", "up");
        assert_eq!(iface.title(), "Wi-Fi 2");
        iface.ssid = Some("gnx64".into());
        assert_eq!(iface.title(), "gnx64");
        iface.title = Some(" ".into());
        assert_eq!(iface.title(), "gnx64");
        iface.title = Some("Office".into());
        assert_eq!(iface.title(), "Office");
    }

    #[test]
    fn status_words_follow_the_status_field() {
        let mut b = route("Wi-Fi 2", "/a", "routed");
        assert_eq!(status_word(&b, "mist"), "Routed");
        b.status = "not_running".into();
        assert_eq!(status_word(&b, "mist"), "Not running");
        b.status = "waiting".into();
        assert_eq!(status_word(&b, "mist"), "Waiting for mist");
        b.network = Some("gnx32".into());
        assert_eq!(status_word(&b, "mist"), "Waiting for gnx32");
        b.status = "starting".into();
        assert_eq!(status_word(&b, "mist"), "Starting…");
        b.status = "failed".into();
        b.error = Some("adapter has no gateway".into());
        assert_eq!(status_word(&b, "mist"), "Failed: adapter has no gateway");
        b.error = None;
        assert_eq!(
            status_word(&b, "mist"),
            "Failed: the route could not be applied"
        );
        // Old peers say nothing: running decides.
        b.status = String::new();
        b.running = true;
        assert_eq!(status_word(&b, "mist"), "Routed");
        b.running = false;
        assert_eq!(status_word(&b, "mist"), "Not running");
    }

    #[test]
    fn notices_show_once_and_survive_a_restarted_counter() {
        let n = |id: u64| Notice {
            id,
            text: format!("n{id}"),
            undo: None,
        };
        let list = vec![n(4), n(5), n(6)];
        // First sight: only the newest is news.
        let (fresh, seen) = fresh_notices(None, &list);
        assert_eq!(fresh.iter().map(|n| n.id).collect::<Vec<_>>(), vec![6]);
        assert_eq!(seen, Some(6));
        let (fresh, seen) = fresh_notices(Some(6), &list);
        assert!(fresh.is_empty());
        assert_eq!(seen, Some(6));
        let more = vec![n(5), n(6), n(7), n(8)];
        let (fresh, seen) = fresh_notices(Some(6), &more);
        assert_eq!(fresh.iter().map(|n| n.id).collect::<Vec<_>>(), vec![7, 8]);
        assert_eq!(seen, Some(8));
        // A peer that restarted counts from 1 again.
        let restarted = vec![n(1), n(2)];
        let (fresh, seen) = fresh_notices(Some(8), &restarted);
        assert_eq!(fresh.iter().map(|n| n.id).collect::<Vec<_>>(), vec![1, 2]);
        assert_eq!(seen, Some(2));
        let (fresh, seen) = fresh_notices(Some(2), &[]);
        assert!(fresh.is_empty());
        assert_eq!(seen, Some(2));
    }

    #[test]
    fn snapshots_show_a_notice_once_with_its_undo() {
        let (mut state, _requests) = state_with("", true);
        state.memory.last_notice = Some(1);
        let notice = json!({"notices": [{"id": 2, "text": "mist is back.", "undo": {"op": "remove_route", "args": {"iface": "wlan0", "app": "/a"}}}]});
        state.apply_snapshot(notice.clone());
        let offer = state.offer.clone().expect("notice shown");
        assert_eq!(offer.text, "mist is back.");
        assert_eq!(offer.undo[0].0, "remove_route");
        state.offer = None;
        state.apply_snapshot(notice);
        assert!(state.offer.is_none());
        assert_eq!(state.memory.last_notice, Some(2));
    }

    #[test]
    fn the_first_window_ever_shows_no_old_notices() {
        let (mut state, _requests) = state_with("", true);
        state.apply_snapshot(json!({"notices": [{"id": 5, "text": "old news"}]}));
        assert!(state.offer.is_none());
        assert_eq!(state.memory.last_notice, Some(5));
        state.apply_snapshot(
            json!({"notices": [{"id": 5, "text": "old news"}, {"id": 6, "text": "new"}]}),
        );
        assert_eq!(state.offer.as_ref().map(|o| o.text.as_str()), Some("new"));
    }

    #[test]
    fn hit_testing_picks_the_innermost_lane_and_misses_outside() {
        let mut rects = BTreeMap::new();
        rects.insert(String::new(), [0.0, 0.0, 800.0, 40.0]);
        rects.insert("wlan0".into(), [0.0, 40.0, 800.0, 120.0]);
        rects.insert("eth0".into(), [0.0, 160.0, 800.0, 80.0]);
        assert_eq!(hit_target(&rects, [10.0, 10.0]), Some(DropTarget::Default));
        assert_eq!(
            hit_target(&rects, [10.0, 40.0]),
            Some(DropTarget::Lane("wlan0".into()))
        );
        assert_eq!(
            hit_target(&rects, [799.0, 159.9]),
            Some(DropTarget::Lane("wlan0".into()))
        );
        assert_eq!(
            hit_target(&rects, [10.0, 160.0]),
            Some(DropTarget::Lane("eth0".into()))
        );
        assert_eq!(hit_target(&rects, [10.0, 240.0]), None);
        assert_eq!(hit_target(&rects, [-1.0, 50.0]), None);
        rects.insert("inner".into(), [100.0, 50.0, 50.0, 20.0]);
        assert_eq!(
            hit_target(&rects, [120.0, 60.0]),
            Some(DropTarget::Lane("inner".into()))
        );
    }

    #[test]
    fn drops_move_remove_route_or_reject() {
        let (state, _requests) = state_with("", true);
        let key = route_key("wlan0", "/usr/bin/firefox");
        let row = DragSource::Route(key.clone());
        assert_eq!(
            state.drop_outcome(&row, &DropTarget::Lane("eth0".into())),
            DropOutcome::Move {
                key: key.clone(),
                to: "eth0".into()
            }
        );
        assert_eq!(
            state.drop_outcome(&row, &DropTarget::Default),
            DropOutcome::Remove { key: key.clone() }
        );
        assert_eq!(
            state.drop_outcome(&row, &DropTarget::Lane("wlan0".into())),
            DropOutcome::Nothing
        );
        assert_eq!(
            state.drop_outcome(&row, &DropTarget::Lane("usb0".into())),
            DropOutcome::Reject("Not connected".into())
        );
        // Files and apps that are not applications never become routes.
        let mut text = app("/home/me/notes.txt");
        text.bindable = false;
        let (mut state, _requests) = (state, ());
        assert_eq!(
            state.route_app(text, "eth0", RouteOptions::default(), Instant::now()),
            Err("Not an application".into())
        );
        assert_eq!(
            state.route_app(
                app("/usr/bin/vlc"),
                "usb0",
                RouteOptions::default(),
                Instant::now()
            ),
            Err("Not connected".into())
        );
        // An old peer can't remove a bound route.
        let (old, _requests) = state_with("", false);
        assert!(matches!(
            old.drop_outcome(&row, &DropTarget::Default),
            DropOutcome::Reject(_)
        ));
    }

    #[test]
    fn drop_hint_names_the_app_on_the_lane_under_the_pointer() {
        let (mut state, _requests) = state_with("", true);
        state.drag = Some(DragState {
            source: DragSource::Route(route_key("wlan0", "/usr/bin/firefox")),
            name: "Firefox".into(),
            at: [0.0, 0.0],
            active: true,
            target: Some(DropTarget::Lane("eth0".into())),
        });
        assert_eq!(
            state.drop_hint(&DropTarget::Lane("eth0".into())),
            Some(("Drop to move Firefox here".into(), true))
        );
        assert_eq!(state.drop_hint(&DropTarget::Lane("wlan0".into())), None);
        state.drag.as_mut().unwrap().target = Some(DropTarget::Lane("usb0".into()));
        assert_eq!(
            state.drop_hint(&DropTarget::Lane("usb0".into())),
            Some(("Not connected".into(), false))
        );
    }

    #[test]
    fn linux_adds_within_one_second_go_out_as_one_batch() {
        let (mut state, requests) = state_with("", true);
        let t0 = Instant::now();
        let wait = state
            .route_app(app("/usr/bin/vlc"), "eth0", RouteOptions::default(), t0)
            .unwrap();
        assert_eq!(wait, BATCH_WINDOW);
        let wait = state
            .route_app(
                app("/usr/bin/zoom"),
                "wlan0",
                RouteOptions::default(),
                t0 + Duration::from_millis(600),
            )
            .unwrap();
        assert_eq!(wait, Duration::from_millis(400));
        assert!(!state.flush_routes(t0 + Duration::from_millis(900)));
        assert!(requests.try_recv().is_err());
        assert!(state.flush_routes(t0 + BATCH_WINDOW));
        let check = next(&requests);
        assert_eq!(check.op, "running_apps");
        assert_eq!(check.args["paths"].as_array().unwrap().len(), 2);
        state.receive(check, Ok(json!({})));
        let batch = next(&requests);
        assert_eq!(batch.op, "batch");
        assert_eq!(batch.args["ops"].as_array().unwrap().len(), 2);
        // An add while the batch runs waits for it, then goes out on its own.
        state
            .route_app(
                app("/usr/bin/steam"),
                "eth0",
                RouteOptions::default(),
                t0 + Duration::from_millis(1100),
            )
            .unwrap();
        assert!(!state.flush_routes(t0 + Duration::from_secs(3)));
        state.receive(batch, Ok(json!([{"ok": true, "data": {}}, {"ok": false, "error": {"code": "failed", "message": "No gateway"}}])));
        assert!(state.jobs.iter().all(|j| j.app.path != "/usr/bin/vlc"));
        let zoom = state
            .jobs
            .iter()
            .find(|j| j.app.path == "/usr/bin/zoom")
            .unwrap();
        assert_eq!(zoom.phase, JobPhase::Failed);
        assert_eq!(zoom.error.as_deref(), Some("No gateway"));
        assert_eq!(state.offer.as_ref().unwrap().undo[0].0, "remove_route");
        assert!(state.flush_routes(t0 + Duration::from_secs(3)));
        assert_eq!(next(&requests).op, "snapshot");
    }

    #[test]
    fn windows_adds_go_out_at_once() {
        let (mut state, requests) = state_with("windows", true);
        let now = Instant::now();
        let wait = state
            .route_app(app("C:/vlc.exe"), "eth0", RouteOptions::default(), now)
            .unwrap();
        assert_eq!(wait, Duration::ZERO);
        assert!(state.flush_routes(now));
        assert_eq!(next(&requests).op, "running_apps");
    }

    #[test]
    fn adds_to_down_lanes_and_non_apps_are_refused() {
        let (mut state, _requests) = state_with("", true);
        let now = Instant::now();
        assert_eq!(
            state.route_app(app("/usr/bin/vlc"), "usb0", RouteOptions::default(), now),
            Err("Not connected".into())
        );
        let mut text = app("/tmp/a.txt");
        text.bindable = false;
        assert_eq!(
            state.route_app(text, "eth0", RouteOptions::default(), now),
            Err("Not an application".into())
        );
        assert!(state.jobs.is_empty());
    }

    #[test]
    fn a_remembered_choice_skips_the_running_dialog_and_a_new_one_is_saved() {
        let (mut state, requests) = state_with("", true);
        state.snapshot.as_mut().unwrap().bindings[0].running_choice = "adopt".into();
        let now = Instant::now();
        state
            .route_app(
                app("/usr/bin/firefox"),
                "eth0",
                RouteOptions::default(),
                now,
            )
            .unwrap();
        assert!(state.flush_routes(now + BATCH_WINDOW));
        let batch = next(&requests);
        assert_eq!(batch.op, "batch");
        assert_eq!(batch.args["ops"][0]["running_policy"], "adopt");
        state.receive(batch, Ok(json!([{"ok": true, "data": {}}])));

        // No remembered choice: ask, and save the answer when Remember stays checked.
        let (mut state, requests) = state_with("", true);
        state
            .route_app(app("/usr/bin/vlc"), "eth0", RouteOptions::default(), now)
            .unwrap();
        state.flush_routes(now + BATCH_WINDOW);
        let check = next(&requests);
        state.receive(check, Ok(json!({"/usr/bin/vlc": 2})));
        let Some(Dialog::Running { id, count: 2 }) = state.dialog.clone() else {
            panic!("expected the running dialog");
        };
        assert!(state.remember);
        state.running_choice(id, Some("close"));
        let batch = next(&requests);
        assert_eq!(batch.args["ops"][0]["running_policy"], "close");
        state.receive(batch, Ok(json!([{"ok": true, "data": {}}])));
        let save = std::iter::from_fn(|| requests.try_recv().ok())
            .find_map(|input| match input {
                Input::Request(r) if r.op == "set_route_options" => Some(r),
                _ => None,
            })
            .expect("choice saved");
        assert_eq!(
            save.args,
            json!({"iface": "eth0", "app": "/usr/bin/vlc", "running_choice": "close"})
        );
    }

    #[test]
    fn old_peers_get_an_adopt_op_and_no_new_arguments() {
        let (mut state, requests) = state_with("", false);
        let now = Instant::now();
        state
            .route_app(app("/usr/bin/vlc"), "eth0", RouteOptions::default(), now)
            .unwrap();
        state.flush_routes(now + BATCH_WINDOW);
        let check = next(&requests);
        state.receive(check, Ok(json!({"/usr/bin/vlc": 1})));
        let Some(Dialog::Running { id, .. }) = state.dialog.clone() else {
            panic!("expected the running dialog");
        };
        state.running_choice(id, Some("adopt"));
        let batch = next(&requests);
        assert_eq!(
            batch.args["ops"][0],
            json!({"op": "adopt", "iface": "eth0", "app": "/usr/bin/vlc"})
        );
        state.move_route(
            &route_key("wlan0", "/usr/bin/firefox"),
            "eth0",
            "close",
            true,
        );
        let mv = next(&requests);
        assert_eq!(
            mv.args,
            json!({"iface": "wlan0", "app": "/usr/bin/firefox", "to": "eth0"})
        );
    }

    #[test]
    fn remove_route_offers_undo_and_ctrl_z_sends_it_verbatim() {
        let (mut state, requests) = state_with("", true);
        let key = route_key("wlan0", "/usr/bin/firefox");
        state.remove_route(&key);
        assert_eq!(
            state.row_work.get(&key).map(String::as_str),
            Some("Removing…")
        );
        let remove = next(&requests);
        assert_eq!(remove.op, "remove_route");
        state.receive(
            remove,
            Ok(json!({"undo": {"op": "restore_route", "args": {"iface": "wlan0", "app": "/usr/bin/firefox", "token": 7}}})),
        );
        assert!(state.row_work.is_empty());
        let offer = state.offer.clone().unwrap();
        assert!(offer.text.starts_with("Removed the route for firefox"));
        assert!(!state.expire_offer(offer.until - Duration::from_secs(1)));
        assert!(state.expire_offer(offer.until));
        assert!(state.offer.is_none());
        let _ = next(&requests); // snapshot
        state.undo();
        let undo = next(&requests);
        assert_eq!(undo.op, "restore_route");
        assert_eq!(undo.args["token"], 7);
    }

    #[test]
    fn a_move_without_an_undo_in_the_reply_moves_back() {
        let (mut state, requests) = state_with("", true);
        let key = route_key("wlan0", "/usr/bin/firefox");
        state.move_route(&key, "eth0", "adopt", false);
        let mv = next(&requests);
        assert_eq!(mv.args["running_policy"], "adopt");
        state.receive(mv, Ok(json!({})));
        assert_eq!(
            state.offer.as_ref().unwrap().undo[0].1,
            json!({"iface": "eth0", "app": "/usr/bin/firefox", "to": "wlan0", "running_policy": "adopt"})
        );
    }

    #[test]
    fn a_failed_row_operation_lands_on_the_row_with_retry() {
        let (mut state, requests) = state_with("", true);
        let key = route_key("wlan0", "/usr/bin/firefox");
        state.start_or_restart(&key);
        let restart = next(&requests);
        assert_eq!(restart.op, "restart_app");
        state.receive(restart, Err("The app did not start".into()));
        assert_eq!(state.row_errors[&key].message, "The app did not start");
        assert!(state.status.is_none());
        let _ = next(&requests); // snapshot
        state.retry_row(&key);
        assert_eq!(next(&requests).op, "restart_app");
    }

    #[test]
    fn row_errors_keep_the_bridge_code_and_the_old_message() {
        let (mut state, requests) = state_with("", true);
        let key = route_key("wlan0", "/usr/bin/firefox");
        state.request_row(
            "stop_app",
            json!({"iface": "wlan0", "app": "/usr/bin/firefox"}),
            key.clone(),
            Vec::new(),
        );
        let stop = next(&requests);
        let failure: Failure = serde_json::from_value(
            json!({"code": "denied", "message": "Not allowed", "data": {"pids": [4]}}),
        )
        .unwrap();
        assert_eq!(failure.data["pids"][0], 4);
        state.receive(stop, Err(failure));
        let error = &state.row_errors[&key];
        assert_eq!(
            (error.code.as_str(), error.message.as_str()),
            ("denied", "Not allowed")
        );
        assert_eq!(error.text(), "Failed: Not allowed");
        assert_eq!(error.retry_button().0, "Retry");
        // Errors the window makes itself carry no code.
        assert_eq!(Failure::from("Disconnected").code, "");
    }

    #[test]
    fn a_move_from_the_tray_asks_once_its_route_is_known_and_no_dialog_is_open() {
        let (mut state, requests) = state_with("ask", true);
        let snapshot = state.snapshot.take();
        let now = Instant::now();
        state.page = Page::Settings;
        state.ask_move(MoveRequest::new("wlan0", "/usr/bin/firefox", "eth0"), now);
        assert!(!state.show_asked_move(now));
        state.snapshot = snapshot;
        state.dialog = Some(Dialog::Import);
        assert!(!state.show_asked_move(now));
        state.dialog = None;
        assert!(state.show_asked_move(now));
        let key = route_key("wlan0", "/usr/bin/firefox");
        assert!(
            matches!(&state.dialog, Some(Dialog::MoveChoice { key: k, to }) if *k == key && to == "eth0")
        );
        assert!(state.page == Page::Routes && state.remember);
        assert_eq!(state.selection, Some(Selection::App(key)));
        // Nothing was sent, and the question is not asked again.
        assert!(requests.try_recv().is_err());
        state.dialog = None;
        assert!(!state.show_asked_move(now));
        // One that waited too long is dropped.
        state.ask_move(MoveRequest::new("wlan0", "/usr/bin/firefox", "eth0"), now);
        assert!(!state.show_asked_move(now + ASK_WAIT));
        assert!(!state.show_asked_move(now));
    }

    #[test]
    fn a_move_that_needs_a_restart_offers_close_and_reopen_and_remembers_nothing() {
        let (mut state, requests) = state_with("", true);
        let key = route_key("wlan0", "/usr/bin/firefox");
        state.move_route(&key, "eth0", "adopt", true);
        let mv = next(&requests);
        assert_eq!(mv.args["running_policy"], "adopt");
        state.receive(
            mv,
            Err(Failure {
                code: NEEDS_RESTART.into(),
                message: "firefox was started inside InterMux and cannot move without restarting"
                    .into(),
                data: json!({"pids": [12]}),
            }),
        );
        let error = state.row_errors[&key].clone();
        assert!(error.needs_restart());
        assert_eq!(error.text(), "firefox must restart to move");
        assert_eq!(error.retry_button().0, "Close and reopen");
        assert!(state.status.is_none());
        // Only a snapshot follows: "move without restarting" is not saved as the app's choice.
        assert_eq!(next(&requests).op, "snapshot");
        assert!(requests.try_recv().is_err());
        state.retry_row(&key);
        let again = next(&requests);
        assert_eq!(again.op, "move_app");
        assert_eq!(
            again.args,
            json!({"iface": "wlan0", "app": "/usr/bin/firefox", "to": "eth0", "running_policy": "close"})
        );
        state.receive(again, Ok(json!({})));
        assert!(state.row_errors.is_empty());
        assert_eq!(
            state.offer.as_ref().unwrap().undo[0].1["running_policy"],
            "close"
        );
        while let Ok(Input::Request(request)) = requests.try_recv() {
            assert_ne!(request.op, "set_route_options");
        }
    }

    #[test]
    fn an_add_that_needs_a_restart_retries_by_closing_and_forgets_adopt() {
        let (mut state, requests) = state_with("", true);
        let now = Instant::now();
        state
            .route_app(app("/usr/bin/vlc"), "eth0", RouteOptions::default(), now)
            .unwrap();
        state.flush_routes(now + BATCH_WINDOW);
        let check = next(&requests);
        state.receive(check, Ok(json!({"/usr/bin/vlc": 1})));
        let Some(Dialog::Running { id, .. }) = state.dialog.clone() else {
            panic!("expected the running dialog");
        };
        state.remember = true;
        state.running_choice(id, Some("adopt"));
        let batch = next(&requests);
        state.receive(batch, Ok(json!([{"ok": false, "error": {"code": "needs_restart", "message": "close and reopen it"}}])));
        let job = state.jobs[0].clone();
        assert_eq!(
            (
                job.phase,
                job.code.as_str(),
                job.policy.as_str(),
                job.remember
            ),
            (JobPhase::Failed, NEEDS_RESTART, "close", false)
        );
        assert_eq!(job.error.as_deref(), Some("vlc must restart to be routed"));
        let _ = next(&requests); // snapshot
        let _ = next(&requests); // apps
        state.retry_job(job.id, now);
        state.flush_routes(now + BATCH_WINDOW);
        let batch = next(&requests);
        assert_eq!(batch.args["ops"][0]["running_policy"], "close");
        assert!(state.jobs[0].code.is_empty());
    }

    #[test]
    fn live_move_false_hides_adopt_and_turns_a_remembered_adopt_into_close() {
        let missing: Binding =
            serde_json::from_value(json!({"iface": "wlan0", "app": "/usr/bin/vlc"})).unwrap();
        assert!(missing.live_move, "a missing live_move means true");
        let (mut state, requests) = state_with("", true);
        let key = route_key("wlan0", "/usr/bin/firefox");
        {
            let b = &mut state.snapshot.as_mut().unwrap().bindings[0];
            b.running_choice = "adopt".into();
            b.live_move = false;
        }
        let b = state.bindings()[0].clone();
        assert!(!b.offers("adopt"));
        assert!(b.offers("close"));
        assert_eq!(state.move_policy(&b), Some("close"));
        state.snapshot.as_mut().unwrap().bindings[0].running_choice = "ask".into();
        assert_eq!(state.move_policy(&state.bindings()[0].clone()), None);
        // Even an explicit adopt goes out as close, and is not remembered.
        state.move_route(&key, "eth0", "adopt", true);
        let mv = next(&requests);
        assert_eq!(mv.args["running_policy"], "close");
        state.receive(mv, Ok(json!({})));
        let follow = next(&requests);
        assert_eq!(follow.op, "set_route_options");
        assert_eq!(follow.args["running_choice"], "close");
        state.snapshot.as_mut().unwrap().bindings[0].live_move = true;
        state.snapshot.as_mut().unwrap().bindings[0].running_choice = "adopt".into();
        assert_eq!(
            state.move_policy(&state.bindings()[0].clone()),
            Some("adopt")
        );
    }

    #[test]
    fn the_window_takes_focus_back_after_an_authorization_prompt() {
        let (mut state, requests) = state_with("", true);
        let key = route_key("wlan0", "/usr/bin/firefox");
        state.window_focused = Some(true);
        state.remove_route(&key);
        let remove = next_op(&requests, "remove_route");
        // The prompt takes focus while the change runs.
        state.window_focused = Some(false);
        state.receive(remove, Ok(json!({})));
        assert!(state.take_refocus());
        assert!(!state.take_refocus(), "only once");
        // Not when focus has come back, nor for reads, nor when the user had left first.
        state.window_focused = Some(true);
        state.remove_route(&key);
        let remove = next_op(&requests, "remove_route");
        state.receive(remove, Ok(json!({})));
        assert!(!state.take_refocus());
        state.window_focused = Some(false);
        state.remove_route(&key);
        let remove = next_op(&requests, "remove_route");
        state.receive(remove, Ok(json!({})));
        assert!(!state.take_refocus());
        // Windows has no such prompt.
        let (mut state, requests) = state_with("windows", true);
        state.window_focused = Some(true);
        state.remove_route(&key);
        let remove = next_op(&requests, "remove_route");
        state.window_focused = Some(false);
        state.receive(remove, Ok(json!({})));
        assert!(!state.take_refocus());
    }

    #[test]
    fn move_policy_uses_the_remembered_choice_or_asks() {
        let (mut state, _requests) = state_with("", true);
        let mut b = state.bindings()[0].clone();
        assert_eq!(state.move_policy(&b), None);
        b.running_choice = "adopt".into();
        assert_eq!(state.move_policy(&b), Some("adopt"));
        b.running_choice = "separate".into();
        assert_eq!(state.move_policy(&b), None);
        b.running = false;
        assert_eq!(state.move_policy(&b), Some("close"));
        state.snapshot.as_mut().unwrap().settings = None;
        b.running = true;
        assert_eq!(state.move_policy(&b), Some("close"));
    }

    #[test]
    fn browsers_offer_a_separate_profile() {
        assert!(app("/usr/lib/firefox/firefox").supports_profiles());
        assert!(app("C:/Program Files/Google/Chrome/Application/chrome.exe").supports_profiles());
        assert!(!app("/usr/bin/vlc").supports_profiles());
        let mut vlc = app("/usr/bin/vlc");
        vlc.profiles = Some(true);
        assert!(vlc.supports_profiles());
    }

    #[test]
    fn lane_order_is_remembered_and_new_lanes_go_last() {
        let (mut state, _requests) = state_with("", true);
        state.memory.lane_order = vec!["eth0".into(), "wlan0".into()];
        let names: Vec<_> = state.lanes().iter().map(|i| i.name.clone()).collect();
        assert_eq!(names, ["eth0", "wlan0", "usb0"]);
        state.move_lane("usb0", -1);
        let names: Vec<_> = state.lanes().iter().map(|i| i.name.clone()).collect();
        assert_eq!(names, ["eth0", "usb0", "wlan0"]);
    }

    #[test]
    fn ago_reads_naturally() {
        assert_eq!(ago(100.0, 110.0), "just now");
        assert_eq!(ago(0.0, 180.0), "3 min ago");
        assert_eq!(ago(0.0, 7200.0), "2 h ago");
        assert_eq!(ago(0.0, 3.0 * 86_400.0), "3 days ago");
    }
}

//! `InterMux.exe --bridge`: the Windows end of the window's NDJSON protocol (version 1), the
//! counterpart of the Linux bridge. It runs as the signed-in user, starts the apps itself
//! (suspended, registered with the engine service, then resumed) and forwards route changes to
//! the engine over its named pipe. Requests come on stdin, replies go to stdout; the three
//! queues (snapshots, reads, actions) keep a slow action from delaying the window's refresh.

use super::{apps, gate, log::Log, paths, payload, pipe, proc, service, setup, shell, token, tray};
use crate::wincore::clean::{Part, log_part, report_entries};
use crate::wincore::engine_api::{
    self, EngineBinding, EngineNic, EngineStatus, SERVICE_NAME, bind_register_params,
    parse_counters, parse_events, parse_interfaces, parse_status, with_route_flags,
};
use crate::wincore::history::{History, Item};
use crate::wincore::launch::{self, command_line, file_name, normalize, profile_args};
use crate::wincore::protocol::{
    self, BridgeError, MAX_LINE, PERMISSION_DENIED, Queue, Request, error_message, parse_line,
    queue_for, result_message,
};
use crate::wincore::report::{civil_from_unix, report_file_name, write_zip};
use crate::wincore::routes::{self, EngineCall, Loaded, Refused, SavedRoute, Store, StoreFile};
use crate::wincore::snapshot::{self, Inputs, Proc, RateTracker};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap};
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

type Reply = Result<Value, BridgeError>;

const ENGINE_START_WAIT: Duration = Duration::from_secs(12);
const ENGINE_RESTART_PAUSE: Duration = Duration::from_secs(10);
const CLOSE_WAIT: Duration = Duration::from_secs(6);
const KILL_WAIT: Duration = Duration::from_secs(3);
const REPORT_TAIL: u64 = 2 * 1024 * 1024;

fn now_secs() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn setup_required() -> BridgeError {
    BridgeError::new(
        "setup_required",
        "InterMux needs its one-time setup first. Choose Set up InterMux.",
    )
}

fn not_supported(what: &str) -> BridgeError {
    BridgeError::new(
        "unsupported",
        format!("{what} is not available on Windows yet."),
    )
}

fn same_path(a: &str, b: &str) -> bool {
    normalize(a).eq_ignore_ascii_case(&normalize(b))
}

fn str_arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args[key].as_str().unwrap_or_default()
}

fn not_saved() -> BridgeError {
    BridgeError::new("not_saved", "This route is not saved.")
}

fn network_missing(iface: &str) -> BridgeError {
    BridgeError::new(
        "network_missing",
        format!("{iface} is not connected. The route is saved and comes back with the network."),
    )
}

/// Engine refusals that mean "the adapter is not there or not usable".
fn is_network_error(error: &BridgeError) -> bool {
    matches!(error.code.as_str(), "not_bindable" | "not_found") && !error.message.contains("PID")
}

/// Removes an `(iface, app)` from the starting list when the start is over.
struct Starting<'a> {
    list: &'a Mutex<Vec<(String, String)>>,
    key: (String, String),
}

impl Drop for Starting<'_> {
    fn drop(&mut self) {
        let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(index) = list.iter().position(|k| *k == self.key) {
            list.remove(index);
        }
    }
}

struct Ctx {
    sid: String,
    log: Log,
    rates: Mutex<RateTracker>,
    started: Mutex<Option<Instant>>,
    reports: Mutex<Vec<PathBuf>>,
    out: Mutex<()>,
    closed: AtomicBool,
    store: Mutex<StoreFile>,
    /// The store file did not exist: save the routes live in the engine on the first snapshot.
    migrate: AtomicBool,
    starting: Mutex<Vec<(String, String)>>,
    refused: Mutex<Refused>,
}

impl Ctx {
    fn emit(&self, message: &Value) {
        let Ok(mut data) = serde_json::to_vec(message) else {
            return;
        };
        data.push(b'\n');
        let _guard = self.out.lock();
        let mut out = std::io::stdout().lock();
        let _ = out.write_all(&data).and_then(|()| out.flush());
    }

    // ---- the engine ----------------------------------------------------------------------

    /// Starts the stopped service (normal users may) and waits until its pipe answers.
    fn wake_engine(&self) -> Result<(), BridgeError> {
        if !paths::installed_engine().is_file() || !paths::installed_wintun().is_file() {
            return Err(setup_required());
        }
        match service::status(SERVICE_NAME) {
            Ok(service::Status::Missing) | Err(_) => return Err(setup_required()),
            Ok(service::Status::Running) => {}
            Ok(_) => {
                let mut last = self.started.lock().unwrap_or_else(|e| e.into_inner());
                if last.is_none_or(|at| at.elapsed() > ENGINE_RESTART_PAUSE) {
                    *last = Some(Instant::now());
                    if let Err(error) = service::start(SERVICE_NAME) {
                        self.log.line(&error);
                    }
                }
            }
        }
        if !service::wait_running(SERVICE_NAME, ENGINE_START_WAIT) {
            return Err(BridgeError::new(
                "engine_unavailable",
                "The InterMux engine service did not start.",
            ));
        }
        let deadline = Instant::now() + ENGINE_START_WAIT;
        while pipe::call("ping", json!({})).is_err() {
            if Instant::now() >= deadline {
                return Err(BridgeError::new(
                    "engine_unavailable",
                    "The InterMux engine is not answering.",
                ));
            }
            thread::sleep(Duration::from_millis(200));
        }
        Ok(())
    }

    fn engine(&self, action: &str, params: Value) -> Reply {
        match pipe::call(action, params.clone()) {
            Err(error) if error.code == "engine_unavailable" => {
                self.wake_engine()?;
                pipe::call(action, params)
            }
            other => other,
        }
    }

    fn status(&self) -> Result<EngineStatus, BridgeError> {
        self.engine("status", json!({}))
            .map(|data| parse_status(&data))
    }

    fn mine<'a>(&self, status: &'a EngineStatus) -> Vec<&'a EngineBinding> {
        status
            .bindings
            .iter()
            .chain(&status.adoptions)
            .filter(|b| b.owner_sid.eq_ignore_ascii_case(&self.sid))
            .collect()
    }

    // ---- saved routes -----------------------------------------------------------------------

    /// The saved routes as they are on disk now (the tray's bridge may have changed them).
    fn store(&self) -> std::sync::MutexGuard<'_, StoreFile> {
        let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        store.refresh();
        store
    }

    /// Changes the store and writes it when anything changed.
    fn edit<R>(&self, change: impl FnOnce(&mut Store) -> R) -> R {
        let (result, written) = self.store().edit(change);
        if let Err(error) = written {
            self.log
                .line(&format!("could not save the routes: {error}"));
        }
        result
    }

    /// Runs engine calls the store asked for; failures go to the log.
    fn run_calls(&self, calls: &[EngineCall]) {
        for call in calls {
            if self.refused().holds(call, Instant::now()) {
                continue;
            }
            let (action, params) = call.request();
            let error = self.engine(action, params).err();
            self.refused().note(call, error.as_ref(), Instant::now());
            if let Some(error) = error {
                self.log
                    .line(&format!("{action} failed: {}", error.message));
            }
        }
    }

    fn refused(&self) -> std::sync::MutexGuard<'_, Refused> {
        self.refused.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Brings the engine's restore flags and pins in line with the store.
    fn sync_engine(&self, status: &EngineStatus) {
        let plan = routes::sync_plan(&self.store(), status, &self.sid);
        self.run_calls(&plan);
    }

    fn sync_now(&self) {
        if let Ok(status) = self.status() {
            self.sync_engine(&status);
        }
    }

    /// The Wi-Fi name an adapter is on right now, from the engine.
    fn ssid_of(&self, iface: &str) -> Option<String> {
        let data = self
            .engine("interfaces", json!({"include_all": true}))
            .ok()?;
        parse_interfaces(&data)
            .into_iter()
            .find(|n| n.name.eq_ignore_ascii_case(iface))
            .and_then(|n| n.ssid)
    }

    /// Effective engine flags for a route on `iface`: restore (with the global setting) and network.
    fn flags_for(&self, restore: bool, network: Option<&str>) -> (bool, Option<String>) {
        let store = self.store();
        (
            restore && store.settings.auto_restore,
            network.map(str::to_string),
        )
    }

    /// Saves (or refreshes) the route after a successful bind or adopt.
    fn save_route(
        &self,
        iface: &str,
        app: &str,
        restore: bool,
        network: Option<String>,
        dns: &Value,
        limit: &Value,
    ) {
        let name = self.display_name(app);
        let now = now_secs();
        self.edit(|store| {
            let mut route = store
                .find(iface, app)
                .cloned()
                .unwrap_or_else(|| SavedRoute::new(app, &name, iface));
            route.app = app.to_string();
            if route.name.is_empty() {
                route.name = name.clone();
            }
            route.restore = restore;
            if network.is_some() {
                route.network = network.clone();
            }
            if !dns.is_null() && dns != "keep" {
                route.dns = dns.clone();
            }
            if !limit.is_null() {
                route.limit = limit.clone();
            }
            route.error = None;
            route.saved_at = now;
            store.upsert(route);
        });
    }

    fn set_route_error(&self, iface: &str, app: &str, message: &str) {
        self.edit(|store| {
            if let Some(route) = store.find_mut(iface, app) {
                route.error = Some(message.to_string());
            }
        });
    }

    /// Takes every live route of `app` on `iface` off the engine (no process is ended).
    fn drop_live(&self, status: &EngineStatus, iface: &str, app: &str) {
        let pins: Vec<EngineBinding> = routes::pins_of(status, &self.sid)
            .into_iter()
            .filter(|p| p.iface == iface && same_path(&p.app, app))
            .cloned()
            .collect();
        for record in self
            .bindings_of(status, app, Some(iface))
            .iter()
            .chain(&pins)
        {
            self.unregister(record);
        }
    }

    /// Engine events become notices (and store updates); the engine gets the follow-up calls.
    fn poll_events(&self, status: &EngineStatus) {
        let (boot, since) = {
            let store = self.store();
            (store.events.boot.clone(), store.events.last)
        };
        if !status.events_boot.is_empty()
            && status.events_boot == boot
            && status.events_last <= since
        {
            return;
        }
        let Ok(mut data) = pipe::call("events", json!({"since": since})) else {
            return;
        };
        if data["boot"].as_str() != Some(boot.as_str()) && since > 0 {
            // The engine restarted: its ids start again at 1.
            match pipe::call("events", json!({"since": 0})) {
                Ok(fresh) => data = fresh,
                Err(_) => return,
            }
        }
        let (boot, events) = parse_events(&data);
        if boot.is_empty() {
            return;
        }
        let now = now_secs();
        let calls = self.edit(|store| routes::apply_events(store, &boot, &events, now));
        self.run_calls(&calls);
    }

    /// What adapters look like now, so a lane whose adapter disappears keeps its kind and name.
    fn remember_adapters(&self, nics: &[EngineNic]) {
        self.edit(|store| {
            for nic in nics
                .iter()
                .filter(|n| n.up && !n.name.eq_ignore_ascii_case(snapshot::WINTUN_ADAPTER))
            {
                store.remember_adapter(&nic.name, &nic.kind, nic.ssid.as_deref());
            }
            // Forget adapters no route refers to, so the file does not grow without bound.
            let used: Vec<String> = store
                .routes
                .iter()
                .map(|r| r.iface.clone())
                .chain(store.recently_removed.iter().map(|r| r.route.iface.clone()))
                .chain(nics.iter().map(|n| n.name.clone()))
                .collect();
            store
                .adapters
                .retain(|name, _| used.iter().any(|u| u.eq_ignore_ascii_case(name)));
        });
    }

    fn migrate_once(&self, status: &EngineStatus) {
        if !self.migrate.swap(false, Ordering::AcqRel) {
            return;
        }
        let history = self.history();
        let names: BTreeMap<String, String> = history
            .items
            .iter()
            .map(|i| (i.app.to_lowercase(), i.name.clone()))
            .collect();
        let dns: BTreeMap<String, String> = history
            .items
            .iter()
            .map(|i| (i.app.to_lowercase(), i.dns.clone()))
            .collect();
        let live = routes::records_of(status, &self.sid);
        let now = now_secs();
        self.edit(|store| routes::migrate_live(store, &live, &names, &dns, now));
    }

    // ---- reads ----------------------------------------------------------------------------

    fn snapshot(&self) -> Reply {
        let engine_state = gate::engine_state();
        let mut connected = false;
        let mut engine_nics: Option<Vec<EngineNic>> = None;
        let mut status = EngineStatus::default();
        if engine_state.running {
            if let Ok(data) = pipe::call("interfaces", json!({})) {
                engine_nics = Some(parse_interfaces(&data));
                connected = true;
            }
            if let Ok(data) = pipe::call("status", json!({})) {
                status = parse_status(&data);
                self.migrate_once(&status);
                self.poll_events(&status);
                self.sync_engine(&status);
            }
            if let Some(list) = &engine_nics {
                self.remember_adapters(list);
            }
        } else if engine_state.installed && !engine_state.needs_setup {
            // Installed but stopped: bring it up in the background, at most every few seconds.
            let _ = self.wake_engine_quietly();
        }
        let os = super::adapters::list();
        let nics = snapshot::nics(engine_nics, &os);
        let counters = connected
            .then(|| {
                let names: Vec<&str> = nics.iter().map(|n| n.name.as_str()).collect();
                let ids: Vec<&str> = self.mine(&status).iter().map(|b| b.id.as_str()).collect();
                pipe::call(
                    "counters",
                    json!({"ifaces": names, "bindings": ids, "pids": []}),
                )
                .ok()
            })
            .flatten()
            .map(|data| parse_counters(&data));
        let mut rates = self.rates.lock().unwrap_or_else(|e| e.into_inner());
        let uptime = self.started_at().elapsed().as_secs_f64();
        rates.update(&snapshot::rate_samples(&nics, counters.as_ref()), uptime);
        let procs: Vec<Proc> = proc::list();
        let names = self.app_names(&status);
        let store: Store = (**self.store()).clone();
        let starting = self
            .starting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        Ok(snapshot::assemble(&Inputs {
            nics: &nics,
            status: &status,
            store: &store,
            starting: &starting,
            rates: &rates,
            procs: &procs,
            names: &names,
            user_sid: &self.sid,
            daemon_connected: connected,
            engine: &engine_state,
        }))
    }

    fn started_at(&self) -> Instant {
        static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
        *START.get_or_init(Instant::now)
    }

    /// Lets the service come up without making a snapshot wait for it.
    fn wake_engine_quietly(&self) -> Result<(), ()> {
        let mut last = self.started.lock().unwrap_or_else(|e| e.into_inner());
        if last.is_some_and(|at| at.elapsed() <= ENGINE_RESTART_PAUSE) {
            return Err(());
        }
        *last = Some(Instant::now());
        match service::status(SERVICE_NAME) {
            Ok(service::Status::Stopped) => {
                service::start(SERVICE_NAME).map_err(|e| self.log.line(&e))
            }
            _ => Ok(()),
        }
    }

    fn app_names(&self, _status: &EngineStatus) -> HashMap<String, String> {
        self.history()
            .items
            .into_iter()
            .map(|item| (item.app.to_lowercase(), item.name))
            .collect()
    }

    fn history(&self) -> History {
        std::fs::read_to_string(paths::history_file())
            .map(|text| History::parse(&text))
            .unwrap_or_default()
    }

    fn remember(&self, item: Item) {
        let mut history = self.history();
        history.add(item);
        let path = paths::history_file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(error) = std::fs::write(&path, history.to_json()) {
            self.log
                .line(&format!("could not save the history: {error}"));
        }
    }

    fn running_apps(&self, args: &Value) -> Reply {
        let table = proc::list_user_with_images(&self.sid);
        let mut counts = serde_json::Map::new();
        for path in args["paths"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
        {
            let count = table.iter().filter(|p| same_path(&p.exe, path)).count();
            counts.insert(path.to_string(), json!(count));
        }
        Ok(Value::Object(counts))
    }

    // ---- starting and stopping apps -------------------------------------------------------

    fn app_processes(&self, app: &str) -> Vec<u32> {
        let table = proc::list_user_with_images(&self.sid);
        let roots: Vec<u32> = table
            .iter()
            .filter(|p| same_path(&p.exe, app))
            .map(|p| p.pid)
            .collect();
        snapshot::with_descendants(&roots, &proc::list())
    }

    fn close_all(&self, pids: &[u32]) -> Vec<u32> {
        proc::ask_to_close(pids);
        proc::wait_gone(pids, CLOSE_WAIT)
    }

    fn bind(&self, args: &Value) -> Reply {
        let iface = str_arg(args, "iface");
        let app = str_arg(args, "app");
        let reason = apps::unbindable_reason(app);
        if !reason.is_empty() {
            return Err(BridgeError::new("not_found", reason));
        }
        let saved = self.store().find(iface, app).cloned();
        // A remembered running-app choice answers "ask".
        let mut policy = str_arg(args, "running_policy").to_string();
        if (policy.is_empty() || policy == "ask")
            && let Some(choice) = saved
                .as_ref()
                .map(|r| r.running_choice.clone())
                .filter(|c| c != "ask")
        {
            policy = choice;
        }
        let restore = args["restore"]
            .as_bool()
            .or(saved.as_ref().map(|r| r.restore))
            .unwrap_or(true);
        let network = self
            .ssid_of(iface)
            .or_else(|| saved.as_ref().and_then(|r| r.network.clone()));
        let running = self.app_processes(app);
        let mut separate = false;
        if !running.is_empty() {
            match policy.as_str() {
                "close" => {
                    if !self.close_all(&running).is_empty() {
                        return Err(BridgeError::new(
                            "app_running",
                            format!(
                                "{} is still running. Close it, then try again.",
                                file_name(app)
                            ),
                        ));
                    }
                }
                "separate" => separate = true,
                "adopt" => {
                    let mut adopt = json!({"iface": iface, "app": app, "restore": restore});
                    adopt["dns"] = args["dns"].clone();
                    adopt["limit"] = args["limit"].clone();
                    return self.adopt(&adopt);
                }
                _ => {
                    return Err(BridgeError::new(
                        "running",
                        format!("{} is already running.", file_name(app)),
                    ));
                }
            }
        }
        self.starting
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push((iface.to_string(), app.to_string()));
        let _starting = Starting {
            list: &self.starting,
            key: (iface.to_string(), app.to_string()),
        };
        let shortcut = apps::shortcut_for(app);
        let mut extra = Vec::new();
        if separate {
            extra = profile_args(&paths::local_app_data().to_string_lossy(), app, iface);
        }
        let line = command_line(
            app,
            shortcut.as_ref().map_or("", |s| s.arguments.as_str()),
            &extra,
        );
        let cwd = shortcut
            .as_ref()
            .and_then(|s| s.working_dir.clone())
            .unwrap_or_else(|| launch::parent(app).to_string());
        let cwd = Path::new(&cwd).is_dir().then_some(cwd);
        let started = match proc::create_suspended(app, &line, cwd.as_deref()) {
            Ok(started) => started,
            Err(message) => {
                self.set_route_error(iface, app, &message);
                return Err(BridgeError::new("launch_failed", message));
            }
        };
        let (engine_restore, engine_network) = self.flags_for(restore, network.as_deref());
        let params = with_route_flags(
            bind_register_params(iface, app, started.pid, &args["dns"], &args["limit"]),
            engine_restore,
            engine_network.as_deref(),
        );
        let pid = started.pid;
        match self.engine("bind_register", params) {
            Ok(data) => {
                started.resume();
                let dns = match &args["dns"] {
                    Value::Array(servers) => servers
                        .iter()
                        .filter_map(Value::as_str)
                        .collect::<Vec<_>>()
                        .join(", "),
                    Value::String(text) if text != "keep" => text.clone(),
                    _ => String::new(),
                };
                self.remember(Item {
                    app: app.into(),
                    name: self.display_name(app),
                    iface: iface.into(),
                    dns,
                });
                self.save_route(iface, app, restore, network, &args["dns"], &args["limit"]);
                Ok(json!({"id": data["binding"]["id"], "pid": pid, "warnings": []}))
            }
            Err(error) => {
                started.abandon();
                let error = if is_network_error(&error) {
                    network_missing(iface)
                } else {
                    error
                };
                self.set_route_error(iface, app, &error.message);
                Err(error)
            }
        }
    }

    fn display_name(&self, app: &str) -> String {
        apps::shortcut_for(app).map_or_else(|| launch::file_stem(app).to_string(), |s| s.name)
    }

    /// Moves the running app onto `iface` without restarting it, and saves the route.
    fn adopt(&self, args: &Value) -> Reply {
        let iface = str_arg(args, "iface");
        let app = str_arg(args, "app");
        let pids = self.app_processes(app);
        if pids.is_empty() {
            return Err(BridgeError::new(
                "not_running",
                format!("{} is not running.", file_name(app)),
            ));
        }
        let saved = self.store().find(iface, app).cloned();
        let restore = args["restore"]
            .as_bool()
            .or(saved.as_ref().map(|r| r.restore))
            .unwrap_or(true);
        let network = self
            .ssid_of(iface)
            .or_else(|| saved.as_ref().and_then(|r| r.network.clone()));
        let (engine_restore, engine_network) = self.flags_for(restore, network.as_deref());
        let params = with_route_flags(
            json!({"iface": iface, "app": app, "pids": pids}),
            engine_restore,
            engine_network.as_deref(),
        );
        let data = match self.engine("adopt_pids", params) {
            Ok(data) => data,
            Err(error) => {
                let error = if is_network_error(&error) {
                    network_missing(iface)
                } else {
                    error
                };
                self.set_route_error(iface, app, &error.message);
                return Err(error);
            }
        };
        // DNS and limits are per user and adapter; apply the ones the window sent with the route.
        if let Some(dns) = args.get("dns").filter(|d| !d.is_null() && *d != "keep")
            && let Err(error) = self.engine("set_dns", json!({"iface": iface, "dns": dns}))
        {
            self.log
                .line(&format!("set_dns after adopt failed: {}", error.message));
        }
        if let Some(limit) = args.get("limit").and_then(Value::as_object)
            && let Err(error) = self.engine(
                "set_limit",
                json!({"iface": iface, "down": limit.get("down"), "up": limit.get("up")}),
            )
        {
            self.log
                .line(&format!("set_limit after adopt failed: {}", error.message));
        }
        self.remember(Item {
            app: app.into(),
            name: self.display_name(app),
            iface: iface.into(),
            dns: String::new(),
        });
        self.save_route(
            iface,
            app,
            restore,
            network,
            args.get("dns").unwrap_or(&Value::Null),
            args.get("limit").unwrap_or(&Value::Null),
        );
        Ok(json!({"id": data["adoption"]["id"], "pids": pids, "warnings": []}))
    }

    fn batch(&self, args: &Value) -> Reply {
        let results: Vec<Value> = args["ops"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|op| {
                let result = match op["op"].as_str() {
                    Some("adopt") => self.adopt(op),
                    _ => self.bind(op),
                };
                match result {
                    Ok(data) => json!({"ok": true, "data": data}),
                    Err(error) => json!({"ok": false, "error": {"code": error.code, "message": error.message}}),
                }
            })
            .collect();
        Ok(Value::Array(results))
    }

    /// The user's own binding of `app` on `iface` (or on any adapter when `iface` is `None`).
    fn bindings_of(
        &self,
        status: &EngineStatus,
        app: &str,
        iface: Option<&str>,
    ) -> Vec<EngineBinding> {
        self.mine(status)
            .into_iter()
            .filter(|b| same_path(&b.app, app) && iface.is_none_or(|i| b.iface == i))
            .cloned()
            .collect()
    }

    /// Takes one engine record away without ending its processes.
    fn unregister(&self, binding: &EngineBinding) {
        if let Err(error) = self.engine("remove_route", json!({"id": binding.id})) {
            self.log.line(&format!(
                "could not unregister {}: {}",
                binding.id, error.message
            ));
        }
    }

    /// Closes the app; its saved route stays (the row shows Not running).
    fn stop_app(&self, args: &Value) -> Reply {
        let (iface, app) = (str_arg(args, "iface"), str_arg(args, "app"));
        let status = self.status()?;
        let found = self.bindings_of(&status, app, Some(iface));
        let saved = self.store().find(iface, app).is_some();
        if found.is_empty() && !saved {
            return Err(BridgeError::new(
                "not_found",
                "No routed app matches this request.",
            ));
        }
        if !found.is_empty() && !saved {
            // A route made before routes were saved: keep it now, as the user expects.
            let record = &found[0];
            self.save_route(
                iface,
                app,
                record.restore.unwrap_or(true),
                record.network.clone(),
                &Value::Null,
                &Value::Null,
            );
        }
        let mut pids: Vec<u32> = found.iter().flat_map(|b| b.all_pids()).collect();
        if pids.is_empty() {
            pids = self.app_processes(app);
        }
        pids = snapshot::with_descendants(&pids, &proc::list());
        let left = self.close_all(&pids);
        if left.is_empty() {
            found.iter().for_each(|b| self.unregister(b));
            Ok(json!({"stopped": true}))
        } else {
            Ok(json!({"stopped": false, "still_running": left}))
        }
    }

    fn kill_app(&self, args: &Value) -> Reply {
        let app = str_arg(args, "app");
        let status = self.status()?;
        let found = self.bindings_of(&status, app, None);
        let mut pids: Vec<u32> = found.iter().flat_map(|b| b.all_pids()).collect();
        pids.extend(self.app_processes(app));
        pids.sort_unstable();
        pids.dedup();
        let mut left = proc::terminate_tree(&pids);
        if !left.is_empty() {
            left = proc::wait_gone(&left, KILL_WAIT);
        }
        found.iter().for_each(|b| self.unregister(b));
        Ok(json!({"killed": pids.len() - left.len(), "still_running": left}))
    }

    /// Ends an app (politely first) and starts it again on `target`.
    fn relaunch(&self, app: &str, from: &str, target: &str) -> Reply {
        let status = self.status()?;
        let found = self.bindings_of(&status, app, Some(from));
        if found.is_empty() {
            return Err(BridgeError::new(
                "not_found",
                "No routed app matches this request.",
            ));
        }
        let mut pids: Vec<u32> = found.iter().flat_map(|b| b.all_pids()).collect();
        pids = snapshot::with_descendants(&pids, &proc::list());
        let mut left = self.close_all(&pids);
        if !left.is_empty() {
            left = proc::terminate_tree(&left);
        }
        if !left.is_empty() {
            return Ok(json!({"still_running": left}));
        }
        found.iter().for_each(|b| self.unregister(b));
        let restore = self.store().find(target, app).map_or(true, |r| r.restore);
        self.bind(&json!({
            "iface": target, "app": app, "running_policy": "close", "dns": "keep", "limit": null, "restore": restore,
        }))
    }

    /// Moves a saved route to another lane, keeping its name and choices.
    fn move_saved(&self, from: &str, to: &str, app: &str, network: Option<String>) {
        self.edit(|store| {
            let Some(index) = store.routes.iter().position(|r| r.is(from, app)) else {
                return;
            };
            let mut route = store.routes.remove(index);
            route.iface = to.to_string();
            route.network = network;
            route.error = None;
            store.upsert(route);
        });
    }

    /// `move_app`: `close` ends the app and starts it on the new lane; `adopt` moves it without
    /// restarting (in one engine step when a live route exists, so Wintun stays up).
    fn move_app(&self, args: &Value) -> Reply {
        let (iface, app, to) = (
            str_arg(args, "iface"),
            str_arg(args, "app"),
            str_arg(args, "to"),
        );
        let network = self.ssid_of(to);
        if str_arg(args, "running_policy") == "adopt" {
            let pids = self.app_processes(app);
            if pids.is_empty() {
                return Err(BridgeError::new(
                    "not_running",
                    format!("{} is not running.", file_name(app)),
                ));
            }
            let status = self.status()?;
            let restore = self.store().find(iface, app).map_or(true, |r| r.restore);
            let live = self.bindings_of(&status, app, Some(iface));
            let pins: Vec<EngineBinding> = routes::pins_of(&status, &self.sid)
                .into_iter()
                .filter(|p| p.iface == iface && same_path(&p.app, app))
                .cloned()
                .collect();
            if let Some(primary) = live.first() {
                let (engine_restore, engine_network) = self.flags_for(restore, network.as_deref());
                let params = engine_api::move_route_params(
                    &primary.id,
                    to,
                    &pids,
                    engine_restore,
                    engine_network.as_deref(),
                );
                let data = match self.engine("move_route", params) {
                    Ok(data) => data,
                    Err(error) => {
                        let error = if is_network_error(&error) {
                            network_missing(to)
                        } else {
                            error
                        };
                        self.set_route_error(iface, app, &error.message);
                        return Err(error);
                    }
                };
                self.move_saved(iface, to, app, network.clone());
                for extra in live[1..].iter().chain(&pins) {
                    self.unregister(extra);
                }
                self.sync_now();
                self.remember(Item {
                    app: app.into(),
                    name: self.display_name(app),
                    iface: to.into(),
                    dns: String::new(),
                });
                self.save_route(to, app, restore, network, &Value::Null, &Value::Null);
                return Ok(json!({"id": data["id"], "pids": pids, "warnings": []}));
            }
            self.move_saved(iface, to, app, network);
            let reply = self.adopt(&json!({"iface": to, "app": app, "restore": restore}))?;
            for pin in &pins {
                self.unregister(pin);
            }
            self.sync_now();
            return Ok(reply);
        }
        if iface != to {
            self.move_saved(iface, to, app, network);
        }
        self.relaunch(app, iface, to)
    }

    /// Takes the app off its route without closing it; the route goes to Recently removed.
    fn remove_route(&self, args: &Value) -> Reply {
        let (iface, app) = (str_arg(args, "iface"), str_arg(args, "app"));
        let status = self.status()?;
        let live = self.bindings_of(&status, app, Some(iface));
        let saved = self.store().find(iface, app).cloned();
        if live.is_empty() && saved.is_none() {
            return Err(not_saved());
        }
        let now = now_secs();
        let name = self.display_name(app);
        self.edit(|store| {
            if store.remove_to_recent(iface, app, now).is_none() {
                let mut route = SavedRoute::new(app, &name, iface);
                route.network = live.first().and_then(|b| b.network.clone());
                store.push_recent(route, now);
            }
        });
        self.drop_live(&status, iface, app);
        Ok(json!({"undo": {"op": "restore_route", "args": {"iface": iface, "app": app}}}))
    }

    /// Brings a removed or saved route back; a running app is moved onto it without restarting.
    fn restore_route(&self, args: &Value) -> Reply {
        let (iface, app) = (str_arg(args, "iface"), str_arg(args, "app"));
        let route = self.edit(|store| {
            let mut route = store.take_for_restore(iface, app)?;
            route.error = None;
            store.upsert(route.clone());
            Some(route)
        });
        let Some(route) = route else {
            return Err(not_saved());
        };
        let status = self.status()?;
        let already = !self.bindings_of(&status, app, Some(iface)).is_empty();
        if !already && !self.app_processes(app).is_empty() {
            self.adopt(&json!({"iface": iface, "app": app, "restore": route.restore}))?;
        }
        self.sync_now();
        Ok(json!({}))
    }

    /// Deletes a saved route and takes any live route of it away (no process is ended).
    fn forget_route(&self, args: &Value) -> Reply {
        let (iface, app) = (str_arg(args, "iface"), str_arg(args, "app"));
        let status = self.status()?;
        let live = !self.bindings_of(&status, app, Some(iface)).is_empty();
        let known = self.edit(|store| store.forget(iface, app));
        if !known && !live {
            return Err(not_saved());
        }
        self.drop_live(&status, iface, app);
        self.sync_now();
        Ok(json!({}))
    }

    /// Starts a saved route's app through it.
    fn start_app(&self, args: &Value) -> Reply {
        let (iface, app) = (str_arg(args, "iface"), str_arg(args, "app"));
        let Some(route) = self.store().find(iface, app).cloned() else {
            return Err(not_saved());
        };
        let data = self.bind(&json!({
            "iface": iface, "app": app, "running_policy": route.running_choice,
            "dns": route.dns, "limit": route.limit, "restore": route.restore,
        }))?;
        let pid = data["pid"].as_u64().or_else(|| data["pids"][0].as_u64());
        Ok(json!({"pid": pid, "warnings": data["warnings"]}))
    }

    fn set_settings(&self, args: &Value) -> Reply {
        // This one counts for every user of the computer: ask the engine first, and save nothing
        // when it says no. An engine that isn't running gets it later.
        if let Some(on) = args["reconnect_on_move"].as_bool()
            && let Err(error) = self.engine("set_settings", json!({"reconnect_on_move": on}))
            && error.code == PERMISSION_DENIED
        {
            return Err(error);
        }
        let settings = self.edit(|store| {
            if let Some(on) = args["auto_restore"].as_bool() {
                store.settings.auto_restore = on;
            }
            if let Some(on) = args["route_on_start"].as_bool() {
                store.settings.route_on_start = on;
            }
            if let Some(on) = args["reconnect_on_move"].as_bool() {
                store.settings.reconnect_on_move = on;
            }
            store.settings_json()
        });
        self.sync_now();
        Ok(json!({"settings": settings}))
    }

    fn set_route_options(&self, args: &Value) -> Reply {
        let (iface, app) = (str_arg(args, "iface"), str_arg(args, "app"));
        let found = self.edit(|store| {
            let Some(route) = store.find_mut(iface, app) else {
                return false;
            };
            if let Some(on) = args["restore"].as_bool() {
                route.restore = on;
            }
            if let Some(choice) = args["running_choice"].as_str() {
                route.running_choice = choice.to_string();
            }
            if args.get("network").is_some() {
                route.network = args["network"]
                    .as_str()
                    .filter(|n| !n.is_empty())
                    .map(str::to_string);
            }
            true
        });
        if !found {
            return Err(not_saved());
        }
        self.sync_now();
        Ok(json!({}))
    }

    /// Re-checks the lane's waiting routes now instead of at the engine's next poll.
    fn restore_now(&self, args: &Value) -> Reply {
        let iface = str_arg(args, "iface");
        let before = self.status()?;
        let waiting: Vec<EngineBinding> = routes::records_of(&before, &self.sid)
            .into_iter()
            .filter(|b| b.waiting && b.iface.eq_ignore_ascii_case(iface))
            .cloned()
            .collect();
        self.engine("reconnect", json!({}))?;
        let after = self.status()?;
        let names = self.app_names(&after);
        let restored: Vec<String> = waiting
            .iter()
            .filter(|old| {
                routes::records_of(&after, &self.sid)
                    .iter()
                    .any(|b| b.id == old.id && !b.waiting)
            })
            .map(|b| {
                self.store()
                    .find(&b.iface, &b.app)
                    .map(SavedRoute::display_name)
                    .or_else(|| names.get(&b.app.to_lowercase()).cloned())
                    .unwrap_or_else(|| launch::file_stem(&b.app).to_string())
            })
            .collect();
        if restored.is_empty() && !waiting.is_empty() {
            return Err(network_missing(iface));
        }
        Ok(json!({"restored": restored}))
    }

    /// Old windows' "remove namespace": remove every route on this adapter (apps keep running).
    fn remove_namespace(&self, args: &Value) -> Reply {
        let iface = str_arg(args, "iface");
        let status = self.status()?;
        let mut apps: Vec<String> = self
            .store()
            .routes
            .iter()
            .filter(|r| r.iface == iface)
            .map(|r| r.app.clone())
            .collect();
        for record in self.mine(&status).into_iter().filter(|b| b.iface == iface) {
            if !apps.iter().any(|a| same_path(a, &record.app)) {
                apps.push(record.app.clone());
            }
        }
        for app in apps {
            self.remove_route(&json!({"iface": iface, "app": app}))?;
        }
        Ok(json!({"removed": true}))
    }

    fn reset(&self, args: &Value) -> Reply {
        let mut left = Vec::new();
        if args["kill_apps"].as_bool() == Some(true) {
            let status = self.status()?;
            let pids: Vec<u32> = self
                .mine(&status)
                .iter()
                .flat_map(|b| b.all_pids())
                .collect();
            left = proc::terminate_tree(&snapshot::with_descendants(&pids, &proc::list()));
        }
        let mut data = self.engine("reset", json!({"kill_apps": false}))?;
        // Saved routes go to Recently removed, so a reset can still be undone route by route.
        let now = now_secs();
        self.edit(|store| {
            for route in std::mem::take(&mut store.routes) {
                store.push_recent(route, now);
            }
        });
        if !left.is_empty() {
            data["still_running"] = json!(left);
        }
        Ok(data)
    }

    // ---- reports and setup ----------------------------------------------------------------

    fn save_report(&self) -> Reply {
        let mut parts: Vec<(&str, Part)> = Vec::new();
        let log = read_tail(&paths::bridge_log());
        parts.push(("bridge.log", log.map_or_else(Part::Missing, Part::Text)));
        // Administrators only, so the engine reads them and leaves other users out.
        for (name, log) in [("setup.log", "setup"), ("engine.log", "engine")] {
            parts.push((name, log_part(pipe::call("log_tail", json!({"log": log})))));
        }
        let history = read_tail(&paths::history_file()).and_then(|text| {
            serde_json::from_str(&text).map_err(|_| "the file is damaged".to_string())
        });
        parts.push((
            "history.json",
            history.map_or_else(Part::Missing, Part::Json),
        ));
        for (name, action, params) in [
            ("engine-status.json", "status", json!({})),
            (
                "engine-interfaces.json",
                "interfaces",
                json!({"include_all": true}),
            ),
        ] {
            let part = match pipe::call(action, params) {
                Ok(data) => Part::Json(data),
                Err(error) => Part::Missing(format!("{}: {}", error.code, error.message)),
            };
            parts.push((name, part));
        }
        let state = gate::engine_state();
        let system = format!(
            "InterMux {}\nengine in this exe: {}\nengine installed: {} (version {})\nservice running: {}\nneeds setup: {}\narch: {}\n",
            env!("CARGO_PKG_VERSION"),
            payload::ENGINE_VERSION,
            state.installed,
            state.version.as_deref().unwrap_or("unknown"),
            state.running,
            state.needs_setup,
            std::env::consts::ARCH,
        );
        parts.push(("system.txt", Part::Text(system)));
        let networks: Vec<String> = {
            let store = self.store();
            let removed = store.recently_removed.iter().map(|r| &r.route);
            let routes = store.routes.iter().chain(removed);
            routes.filter_map(|r| r.network.clone()).collect()
        };
        let entries = report_entries(&paths::who(), &networks, parts);
        let when = civil_from_unix(now_secs());
        let zip = write_zip(&entries, when)
            .map_err(|_| BridgeError::new("report_failed", "The report is too large."))?;
        let dir = paths::reports_dir();
        std::fs::create_dir_all(&dir).map_err(|e| {
            BridgeError::new(
                "report_failed",
                format!("Could not create the reports folder: {e}"),
            )
        })?;
        let path = dir.join(report_file_name(when));
        std::fs::write(&path, zip).map_err(|e| {
            BridgeError::new("report_failed", format!("Could not save the report: {e}"))
        })?;
        self.reports
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(path.clone());
        Ok(json!({"path": path.to_string_lossy()}))
    }

    fn open(&self, path: &Path) -> Reply {
        shell::open(path).map_err(|message| BridgeError::new("open_failed", message))?;
        Ok(Value::Null)
    }

    fn open_report_folder(&self, args: &Value) -> Reply {
        let wanted = str_arg(args, "path");
        let known = self.reports.lock().unwrap_or_else(|e| e.into_inner());
        let Some(report) = known
            .iter()
            .find(|path| same_path(&path.to_string_lossy(), wanted))
        else {
            return Err(BridgeError::new(
                "not_found",
                "No report saved by this session matches that path.",
            ));
        };
        let folder = report
            .parent()
            .map(Path::to_path_buf)
            .unwrap_or_else(paths::reports_dir);
        drop(known);
        self.open(&folder)
    }

    fn open_log(&self, args: &Value) -> Reply {
        let status = self.status()?;
        let (iface, app) = (str_arg(args, "iface"), str_arg(args, "app"));
        if self.bindings_of(&status, app, Some(iface)).is_empty() {
            return Err(BridgeError::new(
                "not_found",
                "No routed app matches this request.",
            ));
        }
        let log = paths::bridge_log();
        if !log.is_file() {
            return Err(BridgeError::new(
                "not_found",
                "No log file has been written yet.",
            ));
        }
        self.open(&log)
    }

    /// The one-time setup, through the administrator prompt.
    fn setup_engine(&self) -> Reply {
        let exe = std::env::current_exe().map_err(|e| {
            BridgeError::new("setup_failed", format!("Could not find InterMux.exe: {e}"))
        })?;
        // Setup closes a running tray to replace its file.
        let had_tray = tray::is_running();
        let started = SystemTime::now();
        let outcome = shell::run_elevated(&exe, &format!("--setup --for {}", self.sid));
        if had_tray {
            tray::start();
        }
        match outcome {
            Err(shell::Elevated::Cancelled) => {
                Err(BridgeError::new("cancelled", "Setup was cancelled."))
            }
            Err(shell::Elevated::Failed(message)) => Err(BridgeError::new("setup_failed", message)),
            Ok(0) => {
                // The service is up; let the pipe answer before the window asks for adapters.
                let _ = self.wake_engine();
                Ok(json!({"installed": true}))
            }
            Ok(code) => {
                // Setup leaves its error in a file that this user may read; an older one says
                // nothing about this run.
                // Only status 1 leaves one. With any other the folder may be somebody else's.
                let detail = (code == 1
                    && std::fs::metadata(paths::setup_result())
                        .and_then(|m| m.modified())
                        .is_ok_and(|at| at >= started))
                .then(|| std::fs::read_to_string(paths::setup_result()).ok())
                .flatten()
                .map_or(String::new(), |text| format!(" {}", text.trim_end()));
                let message = format!(
                    "Setup stopped with {} (code {code}).{detail}",
                    setup::describe_exit(code)
                );
                // For a later report: without the engine nobody can read setup.log for it.
                self.log.line(&message);
                Err(BridgeError::new("setup_failed", message))
            }
        }
    }

    // ---- dispatch -------------------------------------------------------------------------

    fn run(&self, request: &Request) -> Reply {
        let args = &request.args;
        match request.op.as_str() {
            "snapshot" => self.snapshot(),
            "apps" => Ok(Value::Array(apps::installed(&self.history()))),
            "resolve_app" => Ok(apps::resolve(str_arg(args, "path"), &self.history())),
            "running_apps" => self.running_apps(args),
            "batch" => self.batch(args),
            "stop_app" => self.stop_app(args),
            "kill_app" => self.kill_app(args),
            "restart_app" => self.relaunch(
                str_arg(args, "app"),
                str_arg(args, "iface"),
                str_arg(args, "iface"),
            ),
            "move_app" => self.move_app(args),
            "remove_route" => self.remove_route(args),
            "restore_route" => self.restore_route(args),
            "forget_route" => self.forget_route(args),
            "start_app" => self.start_app(args),
            "set_settings" => self.set_settings(args),
            "set_route_options" => self.set_route_options(args),
            "restore_now" => self.restore_now(args),
            "release_adoption" => self.engine("release_adoption", json!({"id": args["id"]})),
            "verify" => self.engine("verify", json!({"iface": args["iface"]})),
            "set_dns" => self.engine(
                "set_dns",
                json!({"iface": args["iface"], "dns": args["dns"]}),
            ),
            "set_limit" => self.engine(
                "set_limit",
                json!({"iface": args["iface"], "down": args["down"], "up": args["up"]}),
            ),
            "remove_namespace" => self.remove_namespace(args),
            "reconnect" => self.engine("reconnect", json!({})),
            "teardown_idle" => self.engine("teardown_idle", json!({})),
            "reset" => self.reset(args),
            "passwordless" => Ok(json!(false)),
            "vpn_list" => Ok(json!([])),
            "vpn_connect" | "vpn_disconnect" | "vpn_import" => Err(not_supported("VPN control")),
            "save_report" => self.save_report(),
            "open_report" => {
                let dir = paths::reports_dir();
                if dir.is_dir() {
                    self.open(&dir)
                } else {
                    Err(BridgeError::new(
                        "not_found",
                        "No report has been saved yet.",
                    ))
                }
            }
            "open_report_folder" => self.open_report_folder(args),
            "open_log" => self.open_log(args),
            "setup_engine" => self.setup_engine(),
            _ => Err(BridgeError::invalid("unknown operation")),
        }
    }

    fn serve(&self, request: Request) {
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.run(&request)));
        let message = match outcome {
            Ok(Ok(result)) => result_message(request.id, result),
            Ok(Err(error)) => error_message(Some(request.id), &error),
            Err(_) => {
                self.log.line(&format!("operation {} panicked", request.op));
                error_message(Some(request.id), &BridgeError::internal())
            }
        };
        self.emit(&message);
    }
}

/// The last lines of a file for the report, or why it cannot be read.
fn read_tail(path: &Path) -> Result<String, String> {
    use std::io::Seek;
    let read = || -> std::io::Result<Vec<u8>> {
        let mut file = std::fs::File::open(path)?;
        let len = file.metadata()?.len();
        if len > REPORT_TAIL {
            file.seek(std::io::SeekFrom::Start(len - REPORT_TAIL))?;
        }
        let mut data = Vec::new();
        file.take(REPORT_TAIL).read_to_end(&mut data)?;
        if len > REPORT_TAIL {
            // The first line may be cut in half, and half an address is not recognised.
            let line = data.iter().position(|&b| b == b'\n').map_or(0, |at| at + 1);
            data.drain(..line);
        }
        Ok(data)
    };
    match read() {
        Ok(data) => Ok(String::from_utf8_lossy(&data).into_owned()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err("there is no such file yet".into())
        }
        Err(error) => Err(format!("could not read it: {error}")),
    }
}

fn worker(ctx: Arc<Ctx>, tasks: Receiver<Request>, drop_when_closed: bool) {
    while let Ok(request) = tasks.recv() {
        if drop_when_closed && ctx.closed.load(Ordering::Acquire) {
            continue;
        }
        ctx.serve(request);
    }
}

/// Reads one request line of at most `MAX_LINE` bytes; a longer one is skipped to its end and
/// comes back truncated so the parser reports the size error. `None` at the end of the input.
fn read_line(input: &mut impl BufRead, line: &mut Vec<u8>) -> Option<()> {
    line.clear();
    match input
        .by_ref()
        .take(MAX_LINE as u64 + 1)
        .read_until(b'\n', line)
    {
        Ok(0) | Err(_) => return None,
        Ok(_) => {}
    }
    if line.len() > MAX_LINE && !line.ends_with(b"\n") {
        let mut sink = Vec::new();
        loop {
            sink.clear();
            match input
                .by_ref()
                .take(MAX_LINE as u64 + 1)
                .read_until(b'\n', &mut sink)
            {
                Ok(0) | Err(_) => break,
                Ok(_) if sink.ends_with(b"\n") => break,
                Ok(_) => {}
            }
        }
    }
    Some(())
}

pub fn run() -> u8 {
    super::keep_std_handles();
    let log = Log::new(paths::bridge_log());
    let Some(sid) = token::current_user_sid() else {
        log.line("cannot read the user's SID");
        eprintln!("InterMux could not identify the signed-in user.");
        return 1;
    };
    if token::is_elevated() {
        log.line("running elevated; bound apps will inherit administrator rights");
    }
    let (store, loaded) = StoreFile::open(&paths::routes_file());
    match loaded {
        Loaded::Corrupt => {
            log.line("routes.json was unreadable; kept it as routes.json.bad and started empty")
        }
        Loaded::Fresh | Loaded::Read => {}
    }
    let ctx = Arc::new(Ctx {
        store: Mutex::new(store),
        migrate: AtomicBool::new(loaded != Loaded::Read),
        starting: Mutex::new(Vec::new()),
        refused: Mutex::new(Refused::default()),
        sid,
        log,
        rates: Mutex::new(RateTracker::default()),
        started: Mutex::new(None),
        reports: Mutex::new(Vec::new()),
        out: Mutex::new(()),
        closed: AtomicBool::new(false),
    });
    let _ = ctx.started_at();
    let mut senders: HashMap<&str, SyncSender<Request>> = HashMap::new();
    let mut threads = Vec::new();
    for (name, capacity, drop_when_closed) in [
        ("snapshot", 4, true),
        ("read", 32, true),
        ("action", 32, false),
    ] {
        let (sender, receiver) = mpsc::sync_channel(capacity);
        senders.insert(name, sender);
        let ctx = Arc::clone(&ctx);
        threads.push((
            name,
            thread::spawn(move || worker(ctx, receiver, drop_when_closed)),
        ));
    }
    let stdin = std::io::stdin();
    let mut input = stdin.lock();
    let mut line = Vec::new();
    while read_line(&mut input, &mut line).is_some() {
        let (id, parsed) = parse_line(&line);
        let request = match parsed {
            Ok(request) => request,
            Err(error) => {
                ctx.emit(&error_message(id, &error));
                continue;
            }
        };
        let name = match queue_for(&request.op) {
            Queue::Snapshot => "snapshot",
            Queue::Read => "read",
            Queue::Action => "action",
        };
        let id = request.id;
        if let Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) =
            senders[name].try_send(request)
        {
            ctx.emit(&error_message(Some(id), &BridgeError::busy()));
        }
    }
    // The window is gone: reads are moot, but a route change already sent finishes and is recorded.
    ctx.closed.store(true, Ordering::Release);
    drop(senders);
    for (_, handle) in threads {
        let _ = handle.join();
    }
    let _ = (
        protocol::VERSION,
        engine_api::PIPE_NAME,
        launch::is_absolute as fn(&str) -> bool,
    );
    0
}

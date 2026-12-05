//! `InterMux.exe --bridge`: the Windows end of the window's NDJSON protocol (version 1), the
//! counterpart of the Linux bridge. It runs as the signed-in user, starts the apps itself
//! (suspended, registered with the engine service, then resumed) and forwards route changes to
//! the engine over its named pipe. Requests come on stdin, replies go to stdout; the three
//! queues (snapshots, reads, actions) keep a slow action from delaying the window's refresh.

use super::{apps, gate, log::Log, paths, payload, pipe, proc, service, setup, shell, token};
use crate::wincore::engine_api::{
    self, EngineBinding, EngineNic, EngineStatus, SERVICE_NAME, bind_register_params, parse_counters,
    parse_interfaces, parse_status,
};
use crate::wincore::history::{History, Item};
use crate::wincore::launch::{self, command_line, file_name, normalize, profile_args};
use crate::wincore::protocol::{
    self, BridgeError, MAX_LINE, Queue, Request, error_message, parse_line, queue_for, result_message,
};
use crate::wincore::report::{civil_from_unix, report_file_name, write_zip};
use crate::wincore::snapshot::{self, Inputs, Proc, RateTracker};
use crate::wincore::text::tail_lines;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::io::{BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}};
use std::thread;
use std::time::{Duration, Instant, SystemTime};

type Reply = Result<Value, BridgeError>;

const ENGINE_START_WAIT: Duration = Duration::from_secs(12);
const ENGINE_RESTART_PAUSE: Duration = Duration::from_secs(10);
const CLOSE_WAIT: Duration = Duration::from_secs(6);
const KILL_WAIT: Duration = Duration::from_secs(3);
const REPORT_TAIL: u64 = 2 * 1024 * 1024;

fn now_secs() -> i64 {
    SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

fn setup_required() -> BridgeError {
    BridgeError::new("setup_required", "InterMux needs its one-time setup first. Choose Set up InterMux.")
}

fn not_supported(what: &str) -> BridgeError {
    BridgeError::new("unsupported", format!("{what} is not available on Windows yet."))
}

fn same_path(a: &str, b: &str) -> bool {
    normalize(a).eq_ignore_ascii_case(&normalize(b))
}

fn str_arg<'a>(args: &'a Value, key: &str) -> &'a str {
    args[key].as_str().unwrap_or_default()
}

struct Ctx {
    sid: String,
    log: Log,
    rates: Mutex<RateTracker>,
    started: Mutex<Option<Instant>>,
    reports: Mutex<Vec<PathBuf>>,
    out: Mutex<()>,
    closed: AtomicBool,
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
            return Err(BridgeError::new("engine_unavailable", "The InterMux engine service did not start."));
        }
        let deadline = Instant::now() + ENGINE_START_WAIT;
        while pipe::call("ping", json!({})).is_err() {
            if Instant::now() >= deadline {
                return Err(BridgeError::new("engine_unavailable", "The InterMux engine is not answering."));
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
        self.engine("status", json!({})).map(|data| parse_status(&data))
    }

    fn mine<'a>(&self, status: &'a EngineStatus) -> Vec<&'a EngineBinding> {
        status
            .bindings
            .iter()
            .chain(&status.adoptions)
            .filter(|b| b.owner_sid.eq_ignore_ascii_case(&self.sid))
            .collect()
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
                pipe::call("counters", json!({"ifaces": names, "bindings": ids, "pids": []})).ok()
            })
            .flatten()
            .map(|data| parse_counters(&data));
        let mut rates = self.rates.lock().unwrap_or_else(|e| e.into_inner());
        let uptime = self.started_at().elapsed().as_secs_f64();
        rates.update(&snapshot::rate_samples(&nics, counters.as_ref()), uptime);
        let procs: Vec<Proc> = proc::list();
        let names = self.app_names(&status);
        Ok(snapshot::assemble(&Inputs {
            nics: &nics,
            status: &status,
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
            Ok(service::Status::Stopped) => service::start(SERVICE_NAME).map_err(|e| self.log.line(&e)),
            _ => Ok(()),
        }
    }

    fn app_names(&self, _status: &EngineStatus) -> HashMap<String, String> {
        self.history().items.into_iter().map(|item| (item.app.to_lowercase(), item.name)).collect()
    }

    fn history(&self) -> History {
        std::fs::read_to_string(paths::history_file()).map(|text| History::parse(&text)).unwrap_or_default()
    }

    fn remember(&self, item: Item) {
        let mut history = self.history();
        history.add(item);
        let path = paths::history_file();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Err(error) = std::fs::write(&path, history.to_json()) {
            self.log.line(&format!("could not save the history: {error}"));
        }
    }

    fn running_apps(&self, args: &Value) -> Reply {
        let table = proc::list_user_with_images(&self.sid);
        let mut counts = serde_json::Map::new();
        for path in args["paths"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let count = table.iter().filter(|p| same_path(&p.exe, path)).count();
            counts.insert(path.to_string(), json!(count));
        }
        Ok(Value::Object(counts))
    }

    // ---- starting and stopping apps -------------------------------------------------------

    fn app_processes(&self, app: &str) -> Vec<u32> {
        let table = proc::list_user_with_images(&self.sid);
        let roots: Vec<u32> = table.iter().filter(|p| same_path(&p.exe, app)).map(|p| p.pid).collect();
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
        let policy = str_arg(args, "running_policy");
        let running = self.app_processes(app);
        let mut separate = false;
        if !running.is_empty() {
            match policy {
                "close" => {
                    if !self.close_all(&running).is_empty() {
                        return Err(BridgeError::new(
                            "app_running",
                            format!("{} is still running. Close it, then try again.", file_name(app)),
                        ));
                    }
                }
                "separate" => separate = true,
                _ => {
                    return Err(BridgeError::new(
                        "running",
                        format!("{} is already running.", file_name(app)),
                    ));
                }
            }
        }
        let shortcut = apps::shortcut_for(app);
        let mut extra = Vec::new();
        if separate {
            extra = profile_args(&paths::local_app_data().to_string_lossy(), app, iface);
        }
        let line = command_line(app, shortcut.as_ref().map_or("", |s| s.arguments.as_str()), &extra);
        let cwd = shortcut
            .as_ref()
            .and_then(|s| s.working_dir.clone())
            .unwrap_or_else(|| launch::parent(app).to_string());
        let cwd = Path::new(&cwd).is_dir().then_some(cwd);
        let started = proc::create_suspended(app, &line, cwd.as_deref())
            .map_err(|message| BridgeError::new("launch_failed", message))?;
        let params = bind_register_params(iface, app, started.pid, &args["dns"], &args["limit"]);
        let pid = started.pid;
        match self.engine("bind_register", params) {
            Ok(data) => {
                started.resume();
                let dns = match &args["dns"] {
                    Value::Array(servers) => servers.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "),
                    Value::String(text) if text != "keep" => text.clone(),
                    _ => String::new(),
                };
                self.remember(Item { app: app.into(), name: self.display_name(app), iface: iface.into(), dns });
                Ok(json!({"id": data["id"], "pid": pid, "warnings": []}))
            }
            Err(error) => {
                started.abandon();
                Err(error)
            }
        }
    }

    fn display_name(&self, app: &str) -> String {
        apps::shortcut_for(app).map_or_else(|| launch::file_stem(app).to_string(), |s| s.name)
    }

    fn adopt(&self, args: &Value) -> Reply {
        let app = str_arg(args, "app");
        let pids = self.app_processes(app);
        if pids.is_empty() {
            return Err(BridgeError::new("not_running", format!("{} is not running.", file_name(app))));
        }
        let data = self.engine("adopt_pids", json!({"iface": args["iface"], "app": app, "pids": pids}))?;
        self.remember(Item {
            app: app.into(),
            name: self.display_name(app),
            iface: str_arg(args, "iface").into(),
            dns: String::new(),
        });
        Ok(json!({"id": data["id"], "pids": pids, "warnings": []}))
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
    fn bindings_of(&self, status: &EngineStatus, app: &str, iface: Option<&str>) -> Vec<EngineBinding> {
        self.mine(status)
            .into_iter()
            .filter(|b| same_path(&b.app, app) && iface.is_none_or(|i| b.iface == i))
            .cloned()
            .collect()
    }

    fn unregister(&self, binding: &EngineBinding) {
        let call = if status_is_adoption(binding) {
            self.engine("release_adoption", json!({"id": binding.id}))
        } else {
            self.engine("bind_unregister", json!({"id": binding.id}))
        };
        if let Err(error) = call {
            self.log.line(&format!("could not unregister {}: {}", binding.id, error.message));
        }
    }

    fn stop_app(&self, args: &Value) -> Reply {
        let (iface, app) = (str_arg(args, "iface"), str_arg(args, "app"));
        let status = self.status()?;
        let found = self.bindings_of(&status, app, Some(iface));
        if found.is_empty() {
            return Err(BridgeError::new("not_found", "No routed app matches this request."));
        }
        let mut pids: Vec<u32> = found.iter().flat_map(|b| b.pids.clone()).collect();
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
        let mut pids: Vec<u32> = found.iter().flat_map(|b| b.pids.clone()).collect();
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
            return Err(BridgeError::new("not_found", "No routed app matches this request."));
        }
        let mut pids: Vec<u32> = found.iter().flat_map(|b| b.pids.clone()).collect();
        pids = snapshot::with_descendants(&pids, &proc::list());
        let mut left = self.close_all(&pids);
        if !left.is_empty() {
            left = proc::terminate_tree(&left);
        }
        if !left.is_empty() {
            return Ok(json!({"still_running": left}));
        }
        found.iter().for_each(|b| self.unregister(b));
        self.bind(&json!({
            "iface": target, "app": app, "running_policy": "close", "dns": "keep", "limit": null,
        }))
    }

    fn remove_namespace(&self, args: &Value) -> Reply {
        let iface = str_arg(args, "iface");
        let status = self.status()?;
        let mine: Vec<EngineBinding> = self.mine(&status).into_iter().filter(|b| b.iface == iface).cloned().collect();
        let table = proc::list();
        if mine.iter().any(|b| !snapshot::with_descendants(&b.pids, &table).is_empty()) {
            return Ok(json!({"removed": false}));
        }
        mine.iter().for_each(|b| self.unregister(b));
        Ok(json!({"removed": true}))
    }

    fn reset(&self, args: &Value) -> Reply {
        let mut left = Vec::new();
        if args["kill_apps"].as_bool() == Some(true) {
            let status = self.status()?;
            let pids: Vec<u32> = self.mine(&status).iter().flat_map(|b| b.pids.clone()).collect();
            left = proc::terminate_tree(&snapshot::with_descendants(&pids, &proc::list()));
        }
        let mut data = self.engine("reset", json!({"kill_apps": false}))?;
        if !left.is_empty() {
            data["still_running"] = json!(left);
        }
        Ok(data)
    }

    // ---- reports and setup ----------------------------------------------------------------

    fn save_report(&self) -> Reply {
        let mut entries: Vec<(String, Vec<u8>)> = Vec::new();
        for (name, path) in [
            ("bridge.log", paths::bridge_log()),
            ("setup.log", paths::setup_log()),
            ("engine.log", paths::engine_log()),
            ("history.json", paths::history_file()),
        ] {
            if let Some(data) = read_tail(&path, REPORT_TAIL) {
                entries.push((name.into(), data));
            }
        }
        for (name, action, params) in [
            ("engine-status.json", "status", json!({})),
            ("engine-interfaces.json", "interfaces", json!({"include_all": true})),
        ] {
            let text = match pipe::call(action, params) {
                Ok(data) => serde_json::to_string_pretty(&data).unwrap_or_default(),
                Err(error) => format!("{}: {}", error.code, error.message),
            };
            entries.push((name.into(), text.into_bytes()));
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
        entries.push(("system.txt".into(), system.into_bytes()));
        let when = civil_from_unix(now_secs());
        let zip = write_zip(&entries, when).map_err(|_| BridgeError::new("report_failed", "The report is too large."))?;
        let dir = paths::reports_dir();
        std::fs::create_dir_all(&dir)
            .map_err(|e| BridgeError::new("report_failed", format!("Could not create the reports folder: {e}")))?;
        let path = dir.join(report_file_name(when));
        std::fs::write(&path, zip)
            .map_err(|e| BridgeError::new("report_failed", format!("Could not save the report: {e}")))?;
        self.reports.lock().unwrap_or_else(|e| e.into_inner()).push(path.clone());
        Ok(json!({"path": path.to_string_lossy()}))
    }

    fn open(&self, path: &Path) -> Reply {
        shell::open(path).map_err(|message| BridgeError::new("open_failed", message))?;
        Ok(Value::Null)
    }

    fn open_report_folder(&self, args: &Value) -> Reply {
        let wanted = str_arg(args, "path");
        let known = self.reports.lock().unwrap_or_else(|e| e.into_inner());
        let Some(report) = known.iter().find(|path| same_path(&path.to_string_lossy(), wanted)) else {
            return Err(BridgeError::new("not_found", "No report saved by this session matches that path."));
        };
        let folder = report.parent().map(Path::to_path_buf).unwrap_or_else(paths::reports_dir);
        drop(known);
        self.open(&folder)
    }

    fn open_log(&self, args: &Value) -> Reply {
        let status = self.status()?;
        let (iface, app) = (str_arg(args, "iface"), str_arg(args, "app"));
        if self.bindings_of(&status, app, Some(iface)).is_empty() {
            return Err(BridgeError::new("not_found", "No routed app matches this request."));
        }
        let log = paths::bridge_log();
        if !log.is_file() {
            return Err(BridgeError::new("not_found", "No log file has been written yet."));
        }
        self.open(&log)
    }

    /// The one-time setup, through the administrator prompt.
    fn setup_engine(&self) -> Reply {
        let exe = std::env::current_exe()
            .map_err(|e| BridgeError::new("setup_failed", format!("Could not find InterMux.exe: {e}")))?;
        match shell::run_elevated(&exe, "--setup") {
            Err(shell::Elevated::Cancelled) => Err(BridgeError::new("cancelled", "Setup was cancelled.")),
            Err(shell::Elevated::Failed(message)) => Err(BridgeError::new("setup_failed", message)),
            Ok(0) => {
                // The service is up; let the pipe answer before the window asks for adapters.
                let _ = self.wake_engine();
                Ok(json!({"installed": true}))
            }
            Ok(code) => {
                let log = std::fs::read_to_string(paths::setup_log()).unwrap_or_default();
                let detail = tail_lines(&log, 4);
                let detail = if detail.is_empty() { String::new() } else { format!(" {detail}") };
                Err(BridgeError::new(
                    "setup_failed",
                    format!("Setup stopped with {} (code {code}).{detail}", setup::describe_exit(code)),
                ))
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
            "restart_app" => self.relaunch(str_arg(args, "app"), str_arg(args, "iface"), str_arg(args, "iface")),
            "move_app" => self.relaunch(str_arg(args, "app"), str_arg(args, "iface"), str_arg(args, "to")),
            "release_adoption" => self.engine("release_adoption", json!({"id": args["id"]})),
            "verify" => self.engine("verify", json!({"iface": args["iface"]})),
            "set_dns" => self.engine("set_dns", json!({"iface": args["iface"], "dns": args["dns"]})),
            "set_limit" => {
                self.engine("set_limit", json!({"iface": args["iface"], "down": args["down"], "up": args["up"]}))
            }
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
                if dir.is_dir() { self.open(&dir) } else { Err(BridgeError::new("not_found", "No report has been saved yet.")) }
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

fn status_is_adoption(binding: &EngineBinding) -> bool {
    // Adoption ids are 8 to 32 lowercase hex digits; routed apps are `bind-<hex>`.
    !binding.id.starts_with("bind-")
}

fn read_tail(path: &Path, max: u64) -> Option<Vec<u8>> {
    use std::io::Seek;
    let mut file = std::fs::File::open(path).ok()?;
    let len = file.metadata().ok()?.len();
    if len > max {
        file.seek(std::io::SeekFrom::Start(len - max)).ok()?;
    }
    let mut data = Vec::new();
    file.take(max).read_to_end(&mut data).ok()?;
    Some(data)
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
    match input.by_ref().take(MAX_LINE as u64 + 1).read_until(b'\n', line) {
        Ok(0) | Err(_) => return None,
        Ok(_) => {}
    }
    if line.len() > MAX_LINE && !line.ends_with(b"\n") {
        let mut sink = Vec::new();
        loop {
            sink.clear();
            match input.by_ref().take(MAX_LINE as u64 + 1).read_until(b'\n', &mut sink) {
                Ok(0) | Err(_) => break,
                Ok(_) if sink.ends_with(b"\n") => break,
                Ok(_) => {}
            }
        }
    }
    Some(())
}

pub fn run() -> u8 {
    let log = Log::new(paths::bridge_log());
    let Some(sid) = token::current_user_sid() else {
        log.line("cannot read the user's SID");
        eprintln!("InterMux could not identify the signed-in user.");
        return 1;
    };
    if token::is_elevated() {
        log.line("running elevated; bound apps will inherit administrator rights");
    }
    let ctx = Arc::new(Ctx {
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
    for (name, capacity, drop_when_closed) in [("snapshot", 4, true), ("read", 32, true), ("action", 32, false)] {
        let (sender, receiver) = mpsc::sync_channel(capacity);
        senders.insert(name, sender);
        let ctx = Arc::clone(&ctx);
        threads.push((name, thread::spawn(move || worker(ctx, receiver, drop_when_closed))));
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
        if let Err(TrySendError::Full(_) | TrySendError::Disconnected(_)) = senders[name].try_send(request) {
            ctx.emit(&error_message(Some(id), &BridgeError::busy()));
        }
    }
    // The window is gone: reads are moot, but a route change already sent finishes and is recorded.
    ctx.closed.store(true, Ordering::Release);
    drop(senders);
    for (_, handle) in threads {
        let _ = handle.join();
    }
    let _ = (protocol::VERSION, engine_api::PIPE_NAME, launch::is_absolute as fn(&str) -> bool);
    0
}

use crate::model::{Failure, Request, State};
use intermux_common::tray::request;
use rune::AppHandle;
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

const SNAPSHOT_INTERVAL: Duration = Duration::from_secs(1);
const RECONNECT_INTERVAL: Duration = Duration::from_secs(2);
const MAX_REQUEST: usize = 512 * 1024;
const MAX_REPLY: usize = 4 * 1024 * 1024;
/// How long a closing window waits for an idle bridge to exit.
const CLOSE_GRACE: Duration = Duration::from_millis(350);
/// How long it waits while a route change is in flight: the bridge finishes it (a polkit prompt
/// included) and records its result and history before it exits.
const MUTATION_GRACE: Duration = Duration::from_secs(120);

/// Requests that change nothing; the bridge's `READ_OPS` plus snapshots.
pub(crate) fn is_read(op: &str) -> bool {
    matches!(
        op,
        "snapshot" | "apps" | "resolve_app" | "running_apps" | "vpn_list"
    )
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum Message {
    Failure { v: u32, id: u64, error: Failure },
    Reply { v: u32, id: u64, result: Value },
    Event { v: u32, event: String, data: Value },
}

pub(crate) enum Input {
    Request(Request),
    Message(u64, Message),
    Closed(u64),
    Stop,
}

struct Connection {
    generation: u64,
    child: Child,
    stdin: ChildStdin,
    reader: JoinHandle<()>,
    pending: BTreeMap<u64, Request>,
}

/// The bridge is this same exe in `--bridge` mode, with no console window.
#[cfg(windows)]
fn bridge_command() -> Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("InterMux.exe"));
    let mut command = Command::new(exe);
    command.arg("--bridge").creation_flags(CREATE_NO_WINDOW);
    command
}

#[cfg(not(windows))]
fn bridge_command() -> Command {
    if let Some(binary) = std::env::var_os("INTERMUX_GUI_BRIDGE") {
        let mut command = Command::new(binary);
        intermux_common::env::apply_clean_env(&mut command);
        command.arg("gui-bridge");
        return command;
    }
    if let Ok(binary) = std::env::current_exe() {
        let adjacent = binary.with_file_name("intermux");
        if adjacent.is_file() {
            let mut command = Command::new(adjacent);
            intermux_common::env::apply_clean_env(&mut command);
            command.arg("gui-bridge");
            return command;
        }
    }
    let python = std::env::var_os("INTERMUX_GUI_BRIDGE_PYTHON").unwrap_or_else(|| "python3".into());
    let source = std::env::var_os("INTERMUX_GUI_BRIDGE_CWD")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../.."));
    let mut command = Command::new(python);
    intermux_common::env::apply_clean_env(&mut command);
    command
        .current_dir(source)
        .args(["-m", "intermux", "gui-bridge"]);
    command
}

impl Connection {
    fn start(generation: u64, input: Sender<Input>) -> io::Result<Self> {
        let mut child = bridge_command()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(if cfg!(windows) {
                Stdio::null()
            } else {
                Stdio::inherit()
            })
            .spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let reader = thread::spawn(move || {
            read_replies(BufReader::new(stdout), |message| {
                input.send(Input::Message(generation, message)).is_ok()
            });
            let _ = input.send(Input::Closed(generation));
        });
        Ok(Self {
            generation,
            child,
            stdin,
            reader,
            pending: BTreeMap::new(),
        })
    }

    fn send(&mut self, request: Request, handle: &AppHandle<State>) -> bool {
        let mut line = json!({
            "v": 1, "id": request.id, "op": request.op, "args": request.args,
        })
        .to_string()
        .into_bytes();
        line.push(b'\n');
        if line.len() > MAX_REQUEST {
            deliver(
                handle,
                request,
                Err("InterMux could not send a request of this size.".into()),
            );
            return true;
        }
        self.pending.insert(request.id, request);
        self.stdin.write_all(&line).is_ok()
    }

    fn receive(&mut self, message: Message, handle: &AppHandle<State>) {
        match message {
            Message::Reply { v: 1, id, result } => {
                if let Some(request) = self.pending.remove(&id) {
                    deliver(handle, request, Ok(result));
                }
            }
            Message::Failure { v: 1, id, error } => {
                if let Some(request) = self.pending.remove(&id) {
                    deliver(handle, request, Err(error));
                }
            }
            Message::Event { v: 1, event, data } if event == "gui.raise" => {
                if let Some(token) = data["activation_token"].as_str().filter(|s| !s.is_empty()) {
                    handle.activate(token);
                } else {
                    handle.open();
                }
            }
            Message::Event { v: 1, event, .. } if event == "refresh" => refresh(handle),
            _ => {}
        }
    }

    fn close(self, handle: &AppHandle<State>, report_failure: bool) {
        let Connection {
            mut child,
            stdin,
            reader,
            pending,
            ..
        } = self;
        drop(stdin);
        let grace = if pending.values().all(|request| is_read(&request.op)) {
            CLOSE_GRACE
        } else {
            MUTATION_GRACE
        };
        let deadline = Instant::now() + grace;
        loop {
            if matches!(child.try_wait(), Ok(Some(_))) {
                break;
            }
            if Instant::now() >= deadline {
                let _ = child.kill();
                let _ = child.wait();
                break;
            }
            thread::sleep(Duration::from_millis(25));
        }
        let _ = reader.join();
        if report_failure {
            for request in pending.into_values() {
                let message = if is_read(&request.op) {
                    "The desktop service disconnected. Reconnecting…"
                } else {
                    "The desktop service disconnected. Check current routes before retrying."
                };
                deliver(handle, request, Err(message.into()));
            }
        }
    }
}

fn read_replies(mut reader: impl BufRead, mut send: impl FnMut(Message) -> bool) {
    let mut line = Vec::new();
    loop {
        line.clear();
        let result = reader
            .by_ref()
            .take(MAX_REPLY as u64 + 1)
            .read_until(b'\n', &mut line);
        if !matches!(result, Ok(1..)) || line.len() > MAX_REPLY || !line.ends_with(b"\n") {
            break;
        }
        match serde_json::from_slice(&line) {
            Ok(message) => {
                if !send(message) {
                    break;
                }
            }
            Err(error) => {
                eprintln!("InterMux received an invalid desktop-service reply: {error}");
                break;
            }
        }
    }
}

fn deliver(handle: &AppHandle<State>, request: Request, result: Result<Value, Failure>) {
    let window = handle.clone();
    handle.update_if(move |state, tx| {
        let changed = state.receive(request, result);
        if state.take_refocus() {
            window.focus();
        }
        // An Undo offer or a queued add from this reply needs a wake-up to expire or go out.
        crate::ui::schedule(state, tx);
        changed
    });
}

fn refresh(handle: &AppHandle<State>) {
    handle.update_if(|state, _| {
        state.request("snapshot", json!({}));
        false
    });
}

/// Set once the window has closed, while the program still finishes its last work.
static CLOSING: AtomicBool = AtomicBool::new(false);

/// The window is gone: a move the tray leaves from now on is for the next one.
pub fn closing() {
    CLOSING.store(true, Ordering::Release);
}

/// Picks up a move the tray left for the window to ask about.
fn asked_move(handle: &AppHandle<State>, path: Option<&Path>) {
    if CLOSING.load(Ordering::Acquire) {
        return;
    }
    let request = path.and_then(|path| request::take(path, request::now()));
    handle.update_if(move |state, _| {
        let now = Instant::now();
        if let Some(request) = request {
            state.ask_move(request, now);
        }
        state.show_asked_move(now)
    });
}

pub struct Bridge {
    input: Sender<Input>,
    worker: Option<JoinHandle<()>>,
}

impl Bridge {
    pub fn start(handle: AppHandle<State>) -> Self {
        let (input, events) = mpsc::channel();
        let sender = input.clone();
        handle.update(|state, _| {
            state.attach(sender);
            state.request("snapshot", json!({}));
            state.request("apps", json!({}));
        });
        let sender = input.clone();
        let worker = thread::spawn(move || run(handle, sender, events));
        Self {
            input,
            worker: Some(worker),
        }
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        let _ = self.input.send(Input::Stop);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn run(handle: AppHandle<State>, input: Sender<Input>, events: Receiver<Input>) {
    let mut connection: Option<Connection> = None;
    let mut generation = 0;
    let mut retry = Instant::now();
    let mut next_snapshot = retry + SNAPSHOT_INTERVAL;
    let mut was_connected = false;
    let request_file = request::default_path();
    // Known before the first snapshot, so nothing else is offered beside the question.
    asked_move(&handle, request_file.as_deref());
    loop {
        let now = Instant::now();
        if now >= next_snapshot {
            refresh(&handle);
            asked_move(&handle, request_file.as_deref());
            next_snapshot = now + SNAPSHOT_INTERVAL;
        }
        match events.recv_timeout(next_snapshot.saturating_duration_since(now)) {
            Ok(Input::Message(id, message)) => {
                if let Some(active) = connection.as_mut().filter(|c| c.generation == id) {
                    active.receive(message, &handle);
                }
            }
            Ok(Input::Closed(id)) => {
                if connection.as_ref().is_some_and(|c| c.generation == id) {
                    handle.update(|state, _| {
                        state.snapshot_error =
                            Some("The desktop service disconnected. Reconnecting…".into());
                    });
                    connection.take().unwrap().close(&handle, true);
                    retry = Instant::now() + RECONNECT_INTERVAL;
                }
            }
            Ok(Input::Request(request)) => {
                if connection.is_none() && Instant::now() >= retry {
                    generation += 1;
                    match Connection::start(generation, input.clone()) {
                        Ok(active) => {
                            if was_connected {
                                handle.update_if(|state, _| {
                                    state.request("apps", json!({}));
                                    false
                                });
                            }
                            was_connected = true;
                            connection = Some(active);
                        }
                        Err(error) => {
                            retry = Instant::now() + RECONNECT_INTERVAL;
                            deliver(
                                &handle,
                                request,
                                Err(format!("Could not start the desktop service: {error}").into()),
                            );
                            continue;
                        }
                    }
                }
                if let Some(active) = connection.as_mut() {
                    if !active.send(request, &handle) {
                        connection.take().unwrap().close(&handle, true);
                        retry = Instant::now() + RECONNECT_INTERVAL;
                    }
                } else {
                    deliver(
                        &handle,
                        request,
                        Err("The desktop service is reconnecting.".into()),
                    );
                }
            }
            Ok(Input::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            Err(RecvTimeoutError::Timeout) => {}
        }
    }
    if let Some(active) = connection {
        active.close(&handle, false);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_reply_error_events_and_null_results_on_the_same_pipe() {
        let source: &[u8] = b"{\"v\":1,\"id\":2,\"result\":null}\n{\"v\":1,\"id\":3,\"error\":{\"code\":\"denied\",\"message\":\"Denied\"}}\n{\"v\":1,\"event\":\"gui.raise\",\"data\":{\"activation_token\":\"test\"}}\n";
        let (send, replies) = mpsc::channel();
        read_replies(source, |message| send.send(message).is_ok());
        assert!(matches!(
            replies.recv().unwrap(),
            Message::Reply {
                v: 1,
                id: 2,
                result: Value::Null
            }
        ));
        assert!(
            matches!(replies.recv().unwrap(), Message::Failure { v: 1, id: 3, error } if error.code == "denied" && error.message == "Denied")
        );
        assert!(
            matches!(replies.recv().unwrap(), Message::Event { v: 1, event, data } if event == "gui.raise" && data["activation_token"] == "test")
        );
    }

    #[test]
    fn failures_carry_their_code_and_data() {
        let source: &[u8] = b"{\"v\":1,\"id\":4,\"error\":{\"code\":\"needs_restart\",\"message\":\"Close and reopen it\",\"data\":{\"pids\":[7]}}}\n{\"v\":1,\"id\":5,\"error\":{\"message\":\"Old peer\"}}\n";
        let (send, replies) = mpsc::channel();
        read_replies(source, |message| send.send(message).is_ok());
        let Message::Failure { error, .. } = replies.recv().unwrap() else {
            panic!("expected a failure");
        };
        assert_eq!(error.code, "needs_restart");
        assert_eq!(error.message, "Close and reopen it");
        assert_eq!(error.data["pids"][0], 7);
        let Message::Failure { error, .. } = replies.recv().unwrap() else {
            panic!("expected a failure");
        };
        assert_eq!(
            (error.code.as_str(), error.message.as_str()),
            ("", "Old peer")
        );
    }
}

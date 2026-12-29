//! The newsletter sign-up: when the window may ask, and the conversation with the mailing list.
//!
//! Bydel's client holds the rules it shares with every other app (states, "Maybe later" timing,
//! offline retry). It blocks on the network, so it lives on its own thread here and the window
//! only sees [`Update`]s. Nothing is sent before the user asks to subscribe, except one request
//! for the list's public settings when the window is about to ask.
//!
//! Subscribe and Cancel are first saved as an [`Intent`], and the thread works from that record.
//! It goes away when the action is done, so closing the window, a crash or a slow network can
//! neither lose a sign-up nor send one that was cancelled.

use crate::model::{Page, RouteStatus, State};
use crate::private_file::PrivateFile;
use bydel_client::{
    BuildChannel, Bydel, HttpClient, HttpRequest, Method, PromptState, Storage, SubscribeNext,
    SubscribeParams, SubscribeResult,
};
use rune::{AppHandle, TextEdit};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(windows)]
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// The InterMux project on the mailing-list server. Installed copies keep calling this address,
/// so it must stay reachable once a release carries it.
pub const PROJECT_URL: &str = "https://bydel.rishi.website/p/intermux";
/// Points a test run at another server.
const URL_OVERRIDE: &str = "INTERMUX_NEWSLETTER_URL";
/// What happens to an address, linked beside every form.
pub const PRIVACY_URL: &str = "https://intermux.me/privacy";

/// The window asks from this opening on, never on the first ones.
pub const FIRST_OPEN: u32 = 3;
/// How often the window may look up how a sign-up is going.
const CHECK_EVERY: Duration = Duration::from_secs(30);
/// How often an unsent sign-up looks for its next retry while nobody comes back to the window; the
/// client spaces the attempts itself, but not the two other requests it makes each time.
const RETRY_TICK: Duration = Duration::from_secs(15 * 60);
const HTTP_TIMEOUT: Duration = Duration::from_secs(15);
/// What opens a page on Linux: the first that works.
#[cfg(not(windows))]
const OPENERS: &[&[&str]] = &[&["xdg-open"], &["gio", "open"]];
/// An opener that ran this long has handed the page over, whatever it says when it ends.
#[cfg(not(windows))]
const HANDED_OVER: Duration = Duration::from_secs(5);
/// How long a closing window waits for Subscribe or Cancel; what is not done by then stays saved
/// for the next start. A new window waits 10 s for this process, so this must stay well below.
const CLOSE_GRACE: Duration = Duration::from_secs(3);

/// Where this copy's sign-up stands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Stage {
    /// Not subscribed.
    #[default]
    Off,
    /// Saved here; it goes out when the server can be reached.
    Queued,
    /// The server wants a check in the browser first.
    Browser,
    /// Waiting for the link in the confirmation email.
    Confirm,
    Subscribed,
}

/// What the window holds and draws.
#[derive(Default)]
pub struct Newsletter {
    tx: Option<Sender<Command>>,
    pub(crate) intents: Arc<Intents>,
    /// Reaches the window from the thread that waits for the browser to open.
    window: Option<AppHandle<State>>,
    pub stage: Stage,
    /// The rules allow asking: open list, not answered before, long enough ago.
    pub may_ask: bool,
    /// The card is on the Routes page.
    pub card: bool,
    /// Subscribe or Cancel was pressed and has not been answered.
    pub sending: bool,
    pub cancelling: bool,
    /// "Use another address" shows the form again while a confirmation is pending.
    pub again: bool,
    pub email: TextEdit,
    pub name: TextEdit,
    pub error: Option<String>,
    /// The list's sign-up form in the browser, tied to this copy so it learns how that ended.
    pub sign_up_page: String,
    /// The address just sent, for the message; it is not saved anywhere.
    sent_to: String,
    checked: Option<Instant>,
    /// The thread has reported the saved state, its first news.
    loaded: bool,
    /// The networks have been shown.
    page_shown: bool,
    asked_server: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Command {
    /// Refresh from the server; `force` skips the once-a-day limit.
    Refresh {
        force: bool,
    },
    Shown,
    Later,
    Never,
    /// Do what the saved [`Intent`] says.
    Act,
}

/// What the user asked for last and is not done yet.
#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(tag = "want", rename_all = "snake_case")]
pub enum Intent {
    Subscribe {
        email: String,
        name: String,
    },
    /// Drop a sign-up that has not gone out, or one that waits for a check in the browser.
    Cancel,
}

/// The one saved [`Intent`]; a new one takes the place of the last.
#[derive(Default)]
pub struct Intents(PrivateFile);

impl Intents {
    fn save(&self, intent: &Intent) {
        self.0
            .write(&serde_json::to_string(intent).unwrap_or_default());
    }

    pub fn waiting(&self) -> Option<Intent> {
        serde_json::from_str(&self.0.text()?).ok()
    }

    /// Forgets `intent`, unless the user has asked for something else since.
    fn done(&self, intent: &Intent) {
        self.0.remove_if(|text| {
            serde_json::from_str::<Intent>(text).is_ok_and(|saved| saved == *intent)
        });
    }
}

/// What came of an [`Intent`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// Accepted, saved for later, or waiting for a check in the browser: the stage says which.
    Accepted,
    /// What to tell the user.
    Refused(String),
    Cancelled,
    /// Saved here; InterMux will unsubscribe once the server can be reached.
    UnsubscribeQueued,
    /// The sign-up had gone out before Cancel could stop it.
    AlreadySent,
}

impl Answer {
    fn to_cancel(&self) -> bool {
        matches!(
            self,
            Self::Cancelled | Self::UnsubscribeQueued | Self::AlreadySent
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Update {
    pub stage: Stage,
    pub may_ask: bool,
    pub answer: Option<Answer>,
    pub sign_up_page: String,
}

/// "3.0" for 3.0.0-beta.2: the window asks at most once per such release.
pub fn release(version: &str) -> String {
    version
        .split(['.', '-', '+'])
        .take(2)
        .collect::<Vec<_>>()
        .join(".")
}

fn build_channel(version: &str) -> BuildChannel {
    if version.contains("-beta") {
        BuildChannel::Beta
    } else {
        BuildChannel::Stable
    }
}

/// Enough to enable the button; the server decides.
pub fn plausible_email(text: &str) -> bool {
    let text = text.trim();
    text.len() <= 254
        && !text.chars().any(char::is_whitespace)
        && text.split_once('@').is_some_and(|(user, host)| {
            !user.is_empty()
                && !host.contains('@')
                && host.contains('.')
                && host.split('.').all(|part| !part.is_empty())
        })
}

const SUBSCRIBED: &str = "You're subscribed to InterMux news.";
const BROWSER_STEP: &str = "One more step: finish signing up in your browser.";

fn explain(code: &str) -> String {
    match code {
        "invalid_email" => "Check the email address.",
        "disposable_email" => "This address can't be used here. Try another one.",
        "signup_closed" | "unknown_project" | "not_found" => {
            "Sign-up isn't open right now. Try again later."
        }
        _ => "Could not sign you up. Try again later.",
    }
    .into()
}

// ---- the client's side ------------------------------------------------------------------------

/// The client's own file storage would leave its file readable by every user of the computer.
impl Storage for PrivateFile {
    fn get(&self) -> Option<String> {
        self.text()
    }

    fn set(&self, value: &str) {
        self.write(value);
    }
}

/// Bydel's client with the file it keeps, used from one thread.
struct Desk {
    url: String,
    storage: Arc<dyn Storage>,
    http: Arc<dyn HttpClient>,
    client: Bydel,
    intents: Arc<Intents>,
    /// The server's check, to be opened in the browser once the window knows of it.
    check_page: Option<String>,
}

impl Desk {
    fn new(
        url: &str,
        storage: Arc<dyn Storage>,
        http: Arc<dyn HttpClient>,
        intents: Arc<Intents>,
    ) -> Self {
        let mut desk = Self {
            url: url.into(),
            client: Self::client(url, &storage, &http),
            storage,
            http,
            intents,
            check_page: None,
        };
        match desk.intents.waiting() {
            // Left from the last run. When no token needs the server, finish it before anything
            // else is sent; a pending server unsubscribe is sent by `serve`.
            Some(Intent::Cancel) if desk.unsubscribe_token().is_none() => {
                desk.act();
            }
            Some(Intent::Cancel) | Some(Intent::Subscribe { .. }) => {}
            None => {
                // Asked last time and closed without an answer: that was a "Maybe later".
                if desk.client.state() == PromptState::NotAsked
                    && desk.saved()["ask_count"].as_u64() > Some(0)
                {
                    desk.client.prompt().later();
                }
            }
        }
        desk
    }

    fn client(url: &str, storage: &Arc<dyn Storage>, http: &Arc<dyn HttpClient>) -> Bydel {
        Bydel::builder()
            .project_url(url)
            .platform(if cfg!(windows) { "windows" } else { "linux" })
            .version(crate::cli::VERSION)
            .build_channel(build_channel(crate::cli::VERSION))
            // No usage events: the server hears from this copy only about a sign-up.
            .events(false)
            .shared_storage(Arc::clone(storage))
            .shared_http(Arc::clone(http))
            .build()
    }

    /// The client's saved state (Bydel's client specification, "Schema v1 JSON Blob").
    fn saved(&self) -> Value {
        self.storage
            .get()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn stage(&self) -> Stage {
        if let Some(Intent::Subscribe { .. }) = self.intents.waiting() {
            return Stage::Queued;
        }
        let saved = self.saved();
        let queued = saved["queue"]
            .as_array()
            .is_some_and(|queue| queue.iter().any(|item| item["kind"] == "subscribe"));
        match self.client.state() {
            PromptState::Subscribed => Stage::Subscribed,
            PromptState::Pending if queued => Stage::Queued,
            PromptState::Pending => Stage::Confirm,
            _ if saved["challenge_pending"] == true => Stage::Browser,
            _ => Stage::Off,
        }
    }

    /// Whether anything can come of a refresh. Without a sign-up that is an offer: not when the
    /// list is open and the rules still say no, and never after "Don't ask again".
    fn worth_a_refresh(&mut self) -> bool {
        if self.stage() != Stage::Off {
            return true;
        }
        let open = self
            .client
            .config()
            .map(|config| config.project.public_signup);
        self.client.state() != PromptState::Never
            && (open != Some(true) || self.client.prompt().should_ask(true))
    }

    fn update(&mut self, answer: Option<Answer>) -> Update {
        let stage = self.stage();
        // Without the list's settings nobody knows whether sign-up is open, so don't ask.
        let may_ask = stage == Stage::Off
            && self.client.config().is_some()
            && self.client.prompt().should_ask(true);
        Update {
            stage,
            may_ask,
            answer,
            sign_up_page: page(
                &self.url,
                &format!("subscribe?from=app&install_id={}", self.client.install_id()),
            ),
        }
    }

    /// The server token for an active or pending sign-up that can be ended with `/v1/unsubscribe`.
    fn unsubscribe_token(&self) -> Option<String> {
        let saved = self.saved();
        let active = matches!(
            self.client.state(),
            PromptState::Pending | PromptState::Subscribed
        ) || saved["challenge_pending"] == true;
        if !active {
            return None;
        }
        saved["signup_token"]
            .as_str()
            .filter(|token| !token.is_empty())
            .map(str::to_owned)
    }

    /// Does what the user asked for last. It is forgotten once that is done, refused, or in the
    /// client's own queue (except an unsubscribe waiting for the server).
    fn act(&mut self) -> Option<Answer> {
        let intent = self.intents.waiting()?;
        let (answer, keep) = match &intent {
            Intent::Subscribe { email, name } => (self.subscribe(email, name), false),
            Intent::Cancel => self.cancel(),
        };
        if !keep {
            self.intents.done(&intent);
        }
        Some(answer)
    }

    fn subscribe(&mut self, email: &str, name: &str) -> Answer {
        let mut params = SubscribeParams::new(email);
        if !name.is_empty() {
            params = params.with_name(name);
        }
        // A crash may have left it in the queue as well, and it must not go out twice.
        self.edit(drop_queued);
        match self.client.prompt().subscribe(params) {
            SubscribeResult::Success {
                next: SubscribeNext::CheckEmail | SubscribeNext::Done,
            }
            | SubscribeResult::Queued => Answer::Accepted,
            SubscribeResult::ChallengeRequired {
                challenge_url: Some(url),
            } => {
                self.check_page = Some(url);
                Answer::Accepted
            }
            SubscribeResult::ChallengeRequired {
                challenge_url: None,
            } => Answer::Refused(explain("")),
            SubscribeResult::Error { error, .. } => Answer::Refused(explain(&error)),
        }
    }

    /// Changes the client's file where the client has no call for it, and starts it again.
    fn edit(&mut self, change: impl FnOnce(&mut Value)) {
        let mut saved = self.saved();
        change(&mut saved);
        self.storage.set(&saved.to_string());
        self.client = Self::client(&self.url, &self.storage, &self.http);
    }

    /// Sends `POST /v1/unsubscribe` with the sign-up token. Returns `true` when the server
    /// confirmed the end or rejected the token permanently, `false` when it should be retried.
    fn send_unsubscribe(&self, token: &str) -> bool {
        let request = HttpRequest {
            method: Method::Post,
            url: page(&self.url, "v1/unsubscribe"),
            headers: vec![
                ("Content-Type".into(), "application/json".into()),
                ("Accept".into(), "application/json".into()),
            ],
            body: Some(serde_json::json!({ "signup_token": token }).to_string()),
        };
        let Ok(response) = self.http.execute(request) else {
            return false;
        };
        if (200..300).contains(&response.status) {
            return true;
        }
        if response.status == 429 || response.status >= 500 {
            return false;
        }
        let error = response
            .body
            .as_deref()
            .and_then(|body| serde_json::from_str::<Value>(body).ok())
            .and_then(|json| json["error"].as_str().map(str::to_owned));
        matches!(
            error.as_deref(),
            Some("invalid_token" | "invalid_body" | "unknown_project")
        )
    }

    /// Drops a sign-up that waits for a connection or for a check in the browser, and sends
    /// `POST /v1/unsubscribe` when a `signup_token` exists. If the server cannot be reached, the
    /// cancel intent and token stay saved so it is retried later.
    fn cancel(&mut self) -> (Answer, bool) {
        self.edit(drop_queued);
        if let Some(token) = self.unsubscribe_token() {
            if self.send_unsubscribe(&token) {
                self.edit(|saved| {
                    saved["signup_token"] = Value::Null;
                    saved["state"] = "not_asked".into();
                    saved["challenge_pending"] = false.into();
                });
                self.client.prompt().later();
                return (Answer::Cancelled, false);
            }
            return (Answer::UnsubscribeQueued, true);
        }
        self.edit(|saved| {
            saved["challenge_pending"] = false.into();
        });
        // Whoever cancels has answered: don't bring the card back.
        self.client.prompt().later();
        let answer = match self.client.state() {
            PromptState::Pending | PromptState::Subscribed => Answer::AlreadySent,
            _ => Answer::Cancelled,
        };
        (answer, false)
    }

    fn run(&mut self, command: Command) -> Update {
        let mut answer = None;
        match command {
            // What the user asked for goes first: a refresh would send a sign-up just cancelled.
            Command::Act | Command::Refresh { .. } if self.intents.waiting().is_some() => {
                answer = self.act()
            }
            Command::Act => {}
            Command::Refresh { force: true } => {
                self.client.sync_force();
            }
            Command::Refresh { force: false } if self.worth_a_refresh() => {
                self.client.sync();
            }
            Command::Refresh { force: false } => {}
            Command::Shown => self.client.prompt().shown(),
            Command::Later => self.client.prompt().later(),
            Command::Never => self.client.prompt().never(),
        }
        self.update(answer)
    }
}

/// Takes a waiting sign-up out of the client's queue, address included.
fn drop_queued(saved: &mut Value) {
    let Some(queue) = saved["queue"].as_array_mut() else {
        return;
    };
    let before = queue.len();
    queue.retain(|item| item["kind"] != "subscribe");
    if queue.len() < before {
        saved["state"] = match saved["pre_subscribe_state"].take() {
            Value::Null => "not_asked".into(),
            previous => previous,
        };
    }
}

/// The sign-up thread; dropping it lets the thread end.
struct Worker {
    stop: Option<Sender<()>>,
    intents: Arc<Intents>,
}

/// Not a part of the window: that is gone when [`finish`] runs.
static WORKER: Mutex<Option<Worker>> = Mutex::new(None);

pub fn start(handle: AppHandle<State>) {
    *WORKER.lock().unwrap_or_else(PoisonError::into_inner) = Worker::start(handle);
}

/// The last step of a closing window: a sign-up or a cancel just pressed gets a moment to go out.
pub fn finish() {
    WORKER.lock().unwrap_or_else(PoisonError::into_inner).take();
}

impl Worker {
    fn start(handle: AppHandle<State>) -> Option<Self> {
        let path = crate::ui::memory::default_path()?.with_file_name("newsletter.json");
        let url = project_url();
        if !web_url(&url) {
            return None;
        }
        let intents = Arc::new(Intents(PrivateFile::open(
            path.with_file_name("newsletter-intent.json"),
        )));
        let (tx, commands) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        let shared = Arc::clone(&intents);
        let window = handle.clone();
        handle.update(move |state, _| {
            state.newsletter.tx = Some(tx);
            state.newsletter.intents = shared;
            state.newsletter.window = Some(window);
        });
        let shared = Arc::clone(&intents);
        thread::Builder::new()
            .name("newsletter".into())
            .spawn(move || {
                let storage = PrivateFile::open(path);
                let http = bydel_client::UreqClient::with_timeout(HTTP_TIMEOUT);
                let desk = Desk::new(&url, Arc::new(storage), Arc::new(http), shared);
                let report = |update| {
                    handle
                        .update_if(move |state, _| state.newsletter_update(update, Instant::now()));
                };
                serve(desk, &commands, &stopped, report, |url| {
                    open_for(url, Some(handle.clone()))
                });
            })
            .ok()?;
        Some(Self {
            stop: Some(stop),
            intents,
        })
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.take();
        let until = Instant::now() + CLOSE_GRACE;
        while self.intents.waiting().is_some() && Instant::now() < until {
            thread::sleep(Duration::from_millis(25));
        }
    }
}

fn serve(
    mut desk: Desk,
    commands: &Receiver<Command>,
    stopped: &Receiver<()>,
    report: impl Fn(Update),
    open: impl Fn(&str),
) {
    // The saved state first: it needs no request.
    let first = desk.update(None);
    let mut stage = first.stage;
    report(first);
    if desk.intents.waiting() == Some(Intent::Cancel) {
        let update = desk.run(Command::Act);
        stage = update.stage;
        report(update);
    } else if stage != Stage::Off {
        // Sends a sign-up left from the last run, or looks for news about an older one.
        let update = desk.run(Command::Refresh { force: false });
        // Nobody pressed anything just now: Settings shows the next step, and no page opens.
        desk.check_page = None;
        stage = update.stage;
        report(update);
    }
    loop {
        let command = match commands.recv_timeout(RETRY_TICK) {
            Ok(command) => command,
            Err(RecvTimeoutError::Timeout)
                if stage == Stage::Queued || desk.intents.waiting() == Some(Intent::Cancel) =>
            {
                Command::Refresh { force: false }
            }
            Err(RecvTimeoutError::Timeout) => continue,
            Err(RecvTimeoutError::Disconnected) => return,
        };
        let closing = matches!(stopped.try_recv(), Err(mpsc::TryRecvError::Disconnected));
        if closing && matches!(command, Command::Refresh { .. }) {
            continue;
        }
        let update = desk.run(command);
        stage = update.stage;
        report(update);
        // After the report, so that "could not open" is the last word.
        if let Some(url) = desk.check_page.take() {
            open(&url);
        }
    }
}

/// Only web pages reach the system's opener; plain HTTP only on this machine (test servers).
fn web_url(url: &str) -> bool {
    url.starts_with("https://")
        || url.starts_with("http://127.0.0.1:")
        || url.starts_with("http://localhost:")
}

fn project_url() -> String {
    std::env::var(URL_OVERRIDE).unwrap_or_else(|_| PROJECT_URL.into())
}

/// A public page of the list at `project`.
fn page(project: &str, name: &str) -> String {
    format!("{}/{name}", project.trim_end_matches('/'))
}

/// How to change what you get, or leave.
pub fn manage_page() -> String {
    page(&project_url(), "manage")
}

/// Opens a page in the default browser; the window says so when that failed.
fn open_for(url: &str, window: Option<AppHandle<State>>) {
    open_url(url, move |words| {
        if let Some(window) = window {
            window.update(move |state, _| state.status = Some((words, true)));
        }
    });
}

/// The page to type in by hand. The rest of a longer address only fills in the form.
fn could_not_open(url: &str) -> String {
    let page = url.split('?').next().unwrap_or(url);
    format!("Could not open your browser. Open this page yourself: {page}")
}

fn open_url(url: &str, failed: impl FnOnce(String) + Send + 'static) {
    if !web_url(url) {
        return;
    }
    #[cfg(windows)]
    if crate::win::shell::open(Path::new(url)).is_err() {
        failed(could_not_open(url));
    }
    #[cfg(not(windows))]
    open_with(OPENERS, url, failed);
}

/// Tries each opener on a thread of its own: one may run as long as the browser it starts.
#[cfg(not(windows))]
fn open_with(
    openers: &'static [&'static [&'static str]],
    url: &str,
    failed: impl FnOnce(String) + Send + 'static,
) {
    use std::process::{Command, Stdio};
    let url = url.to_string();
    thread::spawn(move || {
        let opened = openers.iter().any(|opener| {
            let started = Instant::now();
            Command::new(opener[0])
                .args(&opener[1..])
                .arg(&url)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status()
                .is_ok_and(|status| status.success() || started.elapsed() > HANDED_OVER)
        });
        if !opened {
            failed(could_not_open(&url));
        }
    });
}

// ---- the window's side ------------------------------------------------------------------------

impl Newsletter {
    /// Subscribe or Cancel is on its way.
    fn waiting(&self) -> bool {
        self.sending || self.cancelling
    }
}

impl State {
    fn newsletter_send(&self, command: Command) {
        if let Some(tx) = &self.newsletter.tx {
            let _ = tx.send(command);
        }
    }

    pub fn newsletter_open(&self, url: &str) {
        open_for(url, self.newsletter.window.clone());
    }

    /// InterMux has shown what it does, and this release has not asked yet.
    fn newsletter_ready(&self) -> bool {
        self.memory.opens >= FIRST_OPEN
            && self.memory.routed
            && self.newsletter.stage == Stage::Off
            && self.memory.newsletter_asked.as_deref() != Some(&release(crate::cli::VERSION))
    }

    /// Nothing else wants the user's attention.
    fn newsletter_quiet(&self) -> bool {
        self.page == Page::Routes
            && self.snapshot.as_ref().is_some_and(|s| {
                !s.engine.needs_setup
                    && s.dependencies.is_empty()
                    && !s.bindings.iter().any(|b| {
                        matches!(b.route_status(), RouteStatus::Failed | RouteStatus::Waiting)
                    })
            })
            && self.snapshot_error.is_none()
            && self.dialog.is_none()
            && self.asked.is_none()
            && self.offer.is_none()
            && self.status.is_none()
            && self.updates.notice().is_none()
            && self.drag.is_none()
            && self.jobs.is_empty()
            && self.busy().is_none()
    }

    /// Puts the card on the Routes page if this is the moment. Called only as the page appears,
    /// so it never pushes the networks down while someone is about to click one.
    pub fn newsletter_ask(&mut self) {
        if !self.newsletter.loaded
            || self.newsletter.card
            || !self.newsletter_ready()
            || !self.newsletter_quiet()
        {
            return;
        }
        if self.newsletter.may_ask {
            self.newsletter.card = true;
            self.memory.newsletter_asked = Some(release(crate::cli::VERSION));
            self.remember_later();
            self.newsletter_send(Command::Shown);
        } else if !self.newsletter.asked_server {
            // Is the list open? The answer counts the next time the page appears.
            self.newsletter.asked_server = true;
            self.newsletter_send(Command::Refresh { force: false });
        }
    }

    /// Called for every snapshot.
    pub fn newsletter_snapshot(&mut self, now: Instant) {
        if !self.memory.routed
            && self
                .bindings()
                .iter()
                .any(|b| b.route_status() == RouteStatus::Routed)
        {
            self.memory.routed = true;
            self.remember_later();
        }
        if !std::mem::replace(&mut self.newsletter.page_shown, true) {
            self.newsletter_ask();
        }
        if self.page == Page::Settings && self.window_focused == Some(true) {
            self.newsletter_check(now);
        }
    }

    /// The window has come back to the front: a saved sign-up may get through now.
    pub fn newsletter_returned(&mut self, now: Instant) {
        if self.newsletter.stage == Stage::Queued {
            self.newsletter_look(Command::Refresh { force: false }, now);
        } else {
            self.newsletter_check(now);
        }
    }

    /// Looks up whether a confirmation arrived: on coming back to the window and in Settings.
    pub fn newsletter_check(&mut self, now: Instant) {
        if matches!(self.newsletter.stage, Stage::Browser | Stage::Confirm) {
            self.newsletter_look(Command::Refresh { force: true }, now);
        }
    }

    fn newsletter_look(&mut self, refresh: Command, now: Instant) {
        let recent = self
            .newsletter
            .checked
            .is_some_and(|at| now.saturating_duration_since(at) < CHECK_EVERY);
        if !recent {
            self.newsletter.checked = Some(now);
            self.newsletter_send(refresh);
        }
    }

    pub fn newsletter_can_subscribe(&self) -> bool {
        !self.newsletter.waiting() && plausible_email(&self.newsletter.email.text)
    }

    /// Saves what the user asked for and has the thread do it.
    fn newsletter_act(&mut self, intent: &Intent) -> bool {
        let Some(tx) = &self.newsletter.tx else {
            if self.demo {
                self.status = Some((
                    "Sample data. This action requires a live connection.".into(),
                    false,
                ));
            }
            return false;
        };
        self.newsletter.intents.save(intent);
        // Should the thread have died, the next start does it.
        let _ = tx.send(Command::Act);
        true
    }

    pub fn newsletter_subscribe(&mut self) {
        if self.newsletter.waiting() {
            return;
        }
        if !plausible_email(&self.newsletter.email.text) {
            self.newsletter.error = Some(explain("invalid_email"));
            return;
        }
        let email = self.newsletter.email.text.trim().to_string();
        let name = self.newsletter.name.text.trim().to_string();
        if self.newsletter_act(&Intent::Subscribe {
            email: email.clone(),
            name,
        }) {
            self.newsletter.sent_to = email;
            self.newsletter.error = None;
            self.newsletter.sending = true;
        }
    }

    fn newsletter_dismiss(&mut self, command: Command) {
        self.newsletter.card = false;
        self.newsletter.error = None;
        self.newsletter.may_ask = false;
        self.newsletter_send(command);
        self.status = Some(("OK. You can sign up any time in Settings.".into(), false));
    }

    pub fn newsletter_later(&mut self) {
        self.newsletter_dismiss(Command::Later);
    }

    pub fn newsletter_never(&mut self) {
        self.newsletter_dismiss(Command::Never);
    }

    /// The stage stays until the thread has answered: only then is it known whether the sign-up
    /// was stopped in time.
    pub fn newsletter_cancel(&mut self) {
        if !self.newsletter.waiting() && self.newsletter_act(&Intent::Cancel) {
            self.newsletter.cancelling = true;
        }
    }

    /// Applies news from the sign-up thread; true when the window must be drawn again.
    pub fn newsletter_update(&mut self, update: Update, now: Instant) -> bool {
        let news = &mut self.newsletter;
        let first = !std::mem::replace(&mut news.loaded, true);
        let answer = match update.answer {
            Some(answer)
                if news.sending && !answer.to_cancel() || news.cancelling && answer.to_cancel() =>
            {
                Some(answer)
            }
            // Only its own answer ends a wait. Other news shows a step the user has just left.
            _ if news.waiting() => return false,
            // Left from the last run: nobody waits for these words.
            _ => None,
        };
        let before = std::mem::replace(&mut news.stage, update.stage);
        news.may_ask = update.may_ask;
        news.sign_up_page = update.sign_up_page;
        let mut changed = before != update.stage || answer.is_some();
        match answer {
            Some(answer) => self.newsletter_answer(answer, now),
            None => self.newsletter_moved(before),
        }
        // The saved state is read as the window opens and can miss the first snapshot by a moment.
        // Later news comes from the server and waits for the next time the page appears.
        if first {
            self.newsletter_ask();
            changed |= self.newsletter.card;
        }
        changed
    }

    /// The answer to Subscribe or Cancel.
    fn newsletter_answer(&mut self, answer: Answer, now: Instant) {
        let news = &mut self.newsletter;
        news.sending = false;
        news.cancelling = false;
        let to = std::mem::take(&mut news.sent_to);
        let words = match (answer, news.stage) {
            (Answer::Refused(message), _) => {
                news.error = Some(message);
                return;
            }
            (Answer::Accepted, Stage::Queued) => {
                "Saved. InterMux will finish signing you up when it can reach the server.".into()
            }
            (Answer::Accepted, Stage::Browser) => BROWSER_STEP.into(),
            (Answer::Accepted, Stage::Subscribed) => SUBSCRIBED.into(),
            (Answer::Accepted, _) => format!("Almost done. Confirm with the link we sent to {to}."),
            (Answer::Cancelled, _) => "Sign-up cancelled.".into(),
            (Answer::UnsubscribeQueued, _) => {
                "Saved. InterMux will unsubscribe you when it can reach the server.".into()
            }
            (Answer::AlreadySent, Stage::Subscribed) => {
                "It was already sent. To unsubscribe, use the link in any of our emails.".into()
            }
            (Answer::AlreadySent, _) => {
                "It was already sent. Ignore the email and you won't be signed up.".into()
            }
        };
        news.card = false;
        news.again = false;
        news.error = None;
        news.checked = Some(now);
        news.email = TextEdit::default();
        news.name = TextEdit::default();
        self.status = Some((words, false));
    }

    /// The sign-up went on while the window did other things.
    fn newsletter_moved(&mut self, before: Stage) {
        let (words, problem) = match (before, self.newsletter.stage) {
            (Stage::Confirm, Stage::Subscribed) => (SUBSCRIBED, false),
            // It was saved, and the server asked for its check or turned it down later.
            (Stage::Queued, Stage::Browser) => (BROWSER_STEP, false),
            (Stage::Queued, Stage::Off) => (
                "The sign-up you saved did not go through. Try again in Settings.",
                true,
            ),
            _ => return,
        };
        if problem || self.status.is_none() {
            self.status = Some((words.into(), problem));
        }
    }

    /// Test and scene access: a window wired to `tx` instead of the real thread.
    #[cfg(test)]
    pub fn newsletter_attach(&mut self, tx: Sender<Command>) {
        self.newsletter.tx = Some(tx);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Binding, Dialog, Interface, Snapshot};
    use bydel_client::{HttpError, HttpRequest, HttpResponse, MemoryStorage};
    use intermux_common::tray::request::MoveRequest;
    use serde_json::json;

    /// Answers each request from a script and keeps what was asked.
    #[derive(Default)]
    struct Server {
        answers: Mutex<Vec<(u16, Value)>>,
        asked: Mutex<Vec<HttpRequest>>,
        /// What the user does while the next request is on its way.
        meanwhile: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    }

    impl HttpClient for Server {
        fn execute(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
            self.asked.lock().unwrap().push(request);
            if let Some(act) = self.meanwhile.lock().unwrap().take() {
                act();
            }
            let mut answers = self.answers.lock().unwrap();
            if answers.is_empty() {
                return Err(HttpError::new("offline"));
            }
            let (status, body) = answers.remove(0);
            Ok(HttpResponse {
                status,
                headers: Vec::new(),
                body: Some(body.to_string()),
            })
        }
    }

    impl Server {
        fn say(&self, status: u16, body: Value) {
            self.answers.lock().unwrap().push((status, body));
        }
        fn paths(&self) -> Vec<String> {
            let asked = self.asked.lock().unwrap();
            asked
                .iter()
                .map(|r| r.url.replace(PROJECT_URL, ""))
                .collect()
        }
    }

    fn desk_on(storage: &MemoryStorage) -> (Desk, Arc<Server>) {
        desk_with(storage, &Arc::default())
    }

    /// A start of the window: the client's file and the saved intent are what the last run left.
    fn desk_with(storage: &MemoryStorage, intents: &Arc<Intents>) -> (Desk, Arc<Server>) {
        let server = Arc::new(Server::default());
        let desk = Desk::new(
            PROJECT_URL,
            Arc::new(storage.clone()),
            server.clone(),
            Arc::clone(intents),
        );
        (desk, server)
    }

    fn you() -> Intent {
        Intent::Subscribe {
            email: "you@example.com".into(),
            name: String::new(),
        }
    }

    fn act(desk: &mut Desk, intent: &Intent) -> Update {
        desk.intents.save(intent);
        desk.run(Command::Act)
    }

    fn subscribe(desk: &mut Desk) -> Update {
        act(desk, &you())
    }

    /// Runs the thread's loop over `commands` and collects its reports.
    fn serve_all(desk: Desk, commands: Vec<Command>) -> Vec<Update> {
        let (tx, waiting) = mpsc::channel();
        let (_stop, stopped) = mpsc::channel();
        for command in commands {
            tx.send(command).unwrap();
        }
        drop(tx);
        let reports = Mutex::new(Vec::new());
        serve(
            desk,
            &waiting,
            &stopped,
            |update| reports.lock().unwrap().push(update),
            |_| {},
        );
        reports.into_inner().unwrap()
    }

    #[test]
    fn a_release_is_its_first_two_numbers() {
        assert_eq!(release("3.0.0-beta.2.1"), "3.0");
        assert_eq!(release("3.1"), "3.1");
        assert_eq!(release("4.0.2+a3"), "4.0");
    }

    #[test]
    fn addresses_are_checked_loosely() {
        for good in ["you@example.com", " a+b@mail.example.co.uk "] {
            assert!(plausible_email(good), "{good}");
        }
        for bad in [
            "",
            "you",
            "you@",
            "@example.com",
            "you@example",
            "a b@example.com",
            "a@b@c.com",
            "a@.com",
            "a@b.",
        ] {
            assert!(!plausible_email(bad), "{bad}");
        }
    }

    #[test]
    fn only_web_pages_are_opened() {
        assert!(
            web_url(PROJECT_URL) && web_url(PRIVACY_URL) && web_url("http://127.0.0.1:8795/p/x")
        );
        for bad in [
            "http://example.com",
            "file:///etc/passwd",
            "http://127.0.0.1.example.com",
            "calc.exe",
            "",
        ] {
            assert!(!web_url(bad), "{bad}");
        }
    }

    #[test]
    fn it_never_asks_before_the_server_says_sign_up_is_open() {
        let (mut desk, server) = desk_on(&MemoryStorage::new());
        assert!(!desk.update(None).may_ask, "nothing known yet");
        server.say(404, json!({"ok": false, "error": "unknown_project"}));
        assert!(
            !desk.run(Command::Refresh { force: false }).may_ask,
            "no such project"
        );
        server.say(
            200,
            json!({"ok": true, "project": {"public_signup": false}}),
        );
        assert!(
            !desk.run(Command::Refresh { force: false }).may_ask,
            "closed"
        );
        server.say(200, json!({"ok": true, "project": {"public_signup": true}}));
        assert!(desk.run(Command::Refresh { force: true }).may_ask);
        assert_eq!(
            server.paths(),
            ["/v1/config"; 3],
            "asking sends nothing about this copy"
        );
    }

    #[test]
    fn subscribing_sends_only_what_it_needs_and_waits_for_the_email() {
        let storage = MemoryStorage::new();
        let (mut desk, server) = desk_on(&storage);
        server.say(200, json!({"ok": true, "next": "check_email"}));
        let update = subscribe(&mut desk);
        assert_eq!(
            (update.stage, update.answer, update.may_ask),
            (Stage::Confirm, Some(Answer::Accepted), false)
        );
        let body: Value =
            serde_json::from_str(server.asked.lock().unwrap()[0].body.as_deref().unwrap()).unwrap();
        let mut keys: Vec<_> = body.as_object().unwrap().keys().cloned().collect();
        keys.sort();
        assert_eq!(
            keys,
            [
                "build_channel",
                "email",
                "install_id",
                "platform",
                "version"
            ]
        );
        assert_eq!(body["email"], "you@example.com");
        assert!(
            !storage.snapshot().unwrap().contains("example.com"),
            "the address is not kept"
        );
        server.say(200, json!({"ok": true}));
        server.say(
            200,
            json!({"ok": true, "state": "subscribed", "channel": "beta"}),
        );
        assert_eq!(
            desk.run(Command::Refresh { force: true }).stage,
            Stage::Subscribed
        );
    }

    #[test]
    fn an_offline_sign_up_is_kept_and_can_be_cancelled() {
        let storage = MemoryStorage::new();
        let (mut desk, _) = desk_on(&storage);
        let update = subscribe(&mut desk);
        assert_eq!(
            (update.stage, update.answer),
            (Stage::Queued, Some(Answer::Accepted))
        );
        // Still there after a restart, and gone, address included, once cancelled.
        let (mut desk, server) = desk_on(&storage);
        assert_eq!(desk.update(None).stage, Stage::Queued);
        let update = act(&mut desk, &Intent::Cancel);
        assert_eq!(
            (update.stage, update.answer),
            (Stage::Off, Some(Answer::Cancelled))
        );
        assert!(!storage.snapshot().unwrap().contains("example.com"));
        server.say(200, json!({"ok": true, "project": {"public_signup": true}}));
        assert!(
            !desk.run(Command::Refresh { force: true }).may_ask,
            "cancelling was an answer"
        );
        assert_eq!(
            server.paths(),
            ["/v1/config"],
            "the cancelled sign-up is not sent"
        );
    }

    #[test]
    fn an_offline_sign_up_goes_out_later() {
        let storage = MemoryStorage::new();
        let (mut desk, server) = desk_on(&storage);
        subscribe(&mut desk);
        server.say(200, json!({"ok": true, "next": "check_email"}));
        assert_eq!(
            desk.run(Command::Refresh { force: true }).stage,
            Stage::Confirm
        );
        assert!(!storage.snapshot().unwrap().contains("example.com"));
    }

    #[test]
    fn a_sign_up_survives_closing_during_its_request() {
        let storage = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let (desk, _) = desk_with(&storage, &intents);
        // Saved and handed to the thread, which the closing window ended before the answer.
        intents.save(&you());
        drop(desk);
        let (desk, server) = desk_with(&storage, &intents);
        server.say(200, json!({"ok": true, "next": "check_email"}));
        let stages: Vec<_> = serve_all(desk, Vec::new())
            .iter()
            .map(|u| u.stage)
            .collect();
        assert_eq!(
            stages,
            [Stage::Queued, Stage::Confirm],
            "shown as waiting, then sent again"
        );
        assert_eq!(server.paths(), ["/v1/subscribe"]);
        assert_eq!(intents.waiting(), None, "the address is not kept");
        // Nothing is sent a second time.
        let (desk, server) = desk_with(&storage, &intents);
        server.say(200, json!({"ok": true}));
        serve_all(desk, Vec::new());
        assert!(!server.paths().contains(&"/v1/subscribe".into()));
    }

    #[test]
    fn a_crash_after_queueing_does_not_send_a_sign_up_twice() {
        let storage = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let (mut desk, _) = desk_with(&storage, &intents);
        subscribe(&mut desk);
        // The client's file was written, the record not yet removed.
        intents.save(&you());
        let (mut desk, server) = desk_with(&storage, &intents);
        server.say(400, json!({"ok": false, "error": "invalid_email"}));
        assert_eq!(desk.run(Command::Act).stage, Stage::Off);
        desk.run(Command::Refresh { force: true });
        assert_eq!(server.paths(), ["/v1/subscribe", "/v1/config"]);
        assert!(!storage.snapshot().unwrap().contains("example.com"));
    }

    #[test]
    fn what_the_user_asked_for_is_on_disk_until_it_is_done() {
        let dir = crate::private_file::tests::folder("intent");
        let path = dir.join("newsletter-intent.json");
        let open = || Intents(PrivateFile::open(path.clone()));
        let intents = open();
        intents.save(&you());
        assert_eq!(open().waiting(), Some(you()));
        intents.save(&Intent::Cancel);
        assert_eq!(
            open().waiting(),
            Some(Intent::Cancel),
            "one record, the last word"
        );
        intents.done(&you());
        assert_eq!(
            open().waiting(),
            Some(Intent::Cancel),
            "the sign-up's end leaves the cancel alone"
        );
        intents.done(&Intent::Cancel);
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "nothing is left, no address either"
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_card_answered_with_subscribe_is_not_a_maybe_later() {
        let storage = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let (mut desk, _) = desk_with(&storage, &intents);
        desk.run(Command::Shown);
        intents.save(&you());
        drop(desk);
        let (desk, _) = desk_with(&storage, &intents);
        assert_eq!(desk.client.state(), PromptState::NotAsked);
    }

    #[test]
    fn every_end_of_a_sign_up_forgets_the_saved_address() {
        for (status, body) in [
            (200, json!({"ok": true, "next": "check_email"})),
            (200, json!({"ok": true, "next": "done"})),
            (400, json!({"ok": false, "error": "invalid_email"})),
            (403, json!({"ok": false, "error": "challenge_required"})),
            (503, json!({"ok": false})),
        ] {
            let (mut desk, server) = desk_on(&MemoryStorage::new());
            server.say(status, body);
            subscribe(&mut desk);
            assert_eq!(desk.intents.waiting(), None, "{status}");
        }
    }

    #[test]
    fn a_cancel_the_window_closed_on_comes_before_anything_is_sent() {
        let storage = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let (mut desk, _) = desk_with(&storage, &intents);
        subscribe(&mut desk);
        intents.save(&Intent::Cancel);
        drop(desk);
        // A crash between the client's file and the record repeats the cancel: no harm done.
        for _ in 0..2 {
            let (desk, server) = desk_with(&storage, &intents);
            assert!(!storage.snapshot().unwrap().contains("example.com"));
            assert_eq!(intents.waiting(), None);
            assert_eq!(desk.client.state(), PromptState::Later);
            assert_eq!(serve_all(desk, Vec::new()).len(), 1);
            assert_eq!(server.paths(), [""; 0]);
            intents.save(&Intent::Cancel);
        }
    }

    #[test]
    fn a_cancel_during_a_retry_is_not_lost_and_tells_the_truth() {
        for (answer, stage, said) in [
            (None, Stage::Off, Answer::Cancelled),
            (Some("check_email"), Stage::Confirm, Answer::AlreadySent),
        ] {
            let storage = MemoryStorage::new();
            let intents = Arc::<Intents>::default();
            let (mut desk, _) = desk_with(&storage, &intents);
            subscribe(&mut desk);
            let (mut desk, server) = desk_with(&storage, &intents);
            if let Some(next) = answer {
                server.say(200, json!({"ok": true, "next": next}));
            }
            let pressed = Arc::clone(&intents);
            *server.meanwhile.lock().unwrap() =
                Some(Box::new(move || pressed.save(&Intent::Cancel)));
            assert_eq!(desk.run(Command::Refresh { force: true }).answer, None);
            assert_eq!(intents.waiting(), Some(Intent::Cancel));
            let sent = server.paths().len();
            // Another refresh was in line before it: the cancel goes first, and nothing is sent.
            let update = desk.run(Command::Refresh { force: true });
            assert_eq!((update.stage, update.answer), (stage, Some(said)));
            assert_eq!((server.paths().len(), intents.waiting()), (sent, None));
            assert!(!storage.snapshot().unwrap().contains("example.com"));
        }
    }

    #[test]
    fn a_cancel_replaces_a_sign_up_that_is_being_sent_again() {
        let storage = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        intents.save(&you());
        let (desk, server) = desk_with(&storage, &intents);
        let pressed = Arc::clone(&intents);
        *server.meanwhile.lock().unwrap() = Some(Box::new(move || pressed.save(&Intent::Cancel)));
        let reports = serve_all(desk, vec![Command::Act]);
        let last = reports.last().unwrap();
        assert_eq!(
            (last.stage, last.answer.as_ref()),
            (Stage::Off, Some(&Answer::Cancelled))
        );
        assert_eq!((server.paths().len(), intents.waiting()), (1, None));
        assert!(!storage.snapshot().unwrap().contains("example.com"));
    }

    #[test]
    fn a_closing_window_still_acts_but_asks_nothing() {
        let intents = Arc::<Intents>::default();
        let (desk, server) = desk_with(&MemoryStorage::new(), &intents);
        let (tx, commands) = mpsc::channel();
        let (stop, stopped) = mpsc::channel();
        tx.send(Command::Refresh { force: true }).unwrap();
        tx.send(Command::Act).unwrap();
        drop((stop, tx));
        let reports = Mutex::new(Vec::new());
        let report = |update| {
            reports.lock().unwrap().push(update);
            intents.save(&you());
        };
        serve(desk, &commands, &stopped, report, |_| {});
        assert_eq!(server.paths(), ["/v1/subscribe"]);
        assert_eq!(
            reports.into_inner().unwrap().last().unwrap().stage,
            Stage::Queued
        );
    }

    #[test]
    fn a_closing_window_waits_for_what_was_just_pressed() {
        let intents = Arc::<Intents>::default();
        let close = || {
            let (stop, stopped) = mpsc::channel();
            *WORKER.lock().unwrap() = Some(Worker {
                stop: Some(stop),
                intents: Arc::clone(&intents),
            });
            let start = Instant::now();
            finish();
            assert_eq!(
                stopped.try_recv(),
                Err(mpsc::TryRecvError::Disconnected),
                "the thread is told"
            );
            start.elapsed()
        };
        assert!(close() < Duration::from_millis(200), "nothing to wait for");
        intents.save(&you());
        thread::scope(|scope| {
            scope.spawn(|| {
                thread::sleep(Duration::from_millis(300));
                intents.done(&you());
            });
            let took = close();
            assert!(
                took >= Duration::from_millis(250) && took < CLOSE_GRACE,
                "{took:?}"
            );
        });
        // An answer that does not come holds nobody up; the record is there for the next start.
        intents.save(&Intent::Cancel);
        assert!(close() < CLOSE_GRACE + Duration::from_secs(1));
        assert_eq!(intents.waiting(), Some(Intent::Cancel));
    }

    #[test]
    fn the_browser_check_opens_only_the_projects_own_page() {
        let (mut desk, server) = desk_on(&MemoryStorage::new());
        let page = format!("{PROJECT_URL}/subscribe?from=app");
        server.say(
            403,
            json!({"ok": false, "error": "challenge_required", "challenge_url": page}),
        );
        let update = subscribe(&mut desk);
        assert_eq!(
            (update.stage, update.answer),
            (Stage::Browser, Some(Answer::Accepted))
        );
        assert_eq!(desk.check_page.take(), Some(page));
        server.say(
            403,
            json!({"ok": false, "error": "challenge_required", "challenge_url": "https://evil.example/x"}),
        );
        assert!(matches!(
            subscribe(&mut desk).answer,
            Some(Answer::Refused(_))
        ));
        assert_eq!(desk.check_page, None);
    }

    #[test]
    fn the_check_opens_only_after_a_press_and_once_the_window_knows() {
        let page = format!("{PROJECT_URL}/subscribe");
        let check = json!({"ok": false, "error": "challenge_required", "challenge_url": page});
        let seen = |left_over: bool| {
            let intents = Arc::<Intents>::default();
            if left_over {
                intents.save(&you());
            }
            let (desk, server) = desk_with(&MemoryStorage::new(), &intents);
            server.say(403, check.clone());
            let (tx, commands) = mpsc::channel();
            let (_stop, stopped) = mpsc::channel();
            tx.send(Command::Act).unwrap();
            drop(tx);
            let seen = Mutex::new(Vec::new());
            let report = |update: Update| {
                seen.lock().unwrap().push(format!("{:?}", update.stage));
                // Pressed while the window shows the first report.
                if !left_over && update.stage == Stage::Off {
                    intents.save(&you());
                }
            };
            serve(desk, &commands, &stopped, report, |url| {
                seen.lock().unwrap().push(url.into())
            });
            seen.into_inner().unwrap()
        };
        assert_eq!(seen(false), ["Off", "Browser", page.as_str()]);
        assert_eq!(
            seen(true),
            ["Queued", "Browser", "Browser"],
            "a start opens no page by itself"
        );
    }

    #[cfg(not(windows))]
    #[test]
    fn a_page_that_cannot_open_is_named() {
        let words = |openers| {
            let (tx, said) = mpsc::channel();
            open_with(
                openers,
                "https://example.com/subscribe?email=you",
                move |words| {
                    let _ = tx.send(words);
                },
            );
            // Nothing was said once the closure is gone.
            said.recv().ok()
        };
        assert_eq!(OPENERS, [&["xdg-open"][..], &["gio", "open"]]);
        let page = "https://example.com/subscribe";
        assert_eq!(
            words(&[&["/nowhere/xdg-open"], &["false"]]).unwrap(),
            format!("Could not open your browser. Open this page yourself: {page}")
        );
        assert_eq!(
            words(&[&["/nowhere/xdg-open"], &["false"], &["true", "open"]]),
            None
        );
        assert_eq!(words(&[&["true"], &["/nowhere/gio"]]), None);
    }

    #[test]
    fn a_check_in_the_browser_can_be_finished_or_cancelled() {
        let (mut desk, server) = desk_on(&MemoryStorage::new());
        let refuse = json!({"ok": false, "error": "challenge_required", "challenge_url": format!("{PROJECT_URL}/subscribe")});
        // Saved offline, then the server wants its check.
        subscribe(&mut desk);
        server.say(403, refuse.clone());
        let update = desk.run(Command::Refresh { force: true });
        assert_eq!(update.stage, Stage::Browser);
        let id = desk.client.install_id().to_string();
        assert_eq!(
            update.sign_up_page,
            format!("{PROJECT_URL}/subscribe?from=app&install_id={id}")
        );
        // Finished there: the server knows this copy by that id.
        server.say(200, json!({"ok": true}));
        server.say(200, json!({"ok": true, "state": "pending"}));
        assert_eq!(
            desk.run(Command::Refresh { force: true }).stage,
            Stage::Confirm
        );

        let (mut desk, server) = desk_on(&MemoryStorage::new());
        subscribe(&mut desk);
        server.say(403, refuse);
        assert_eq!(
            desk.run(Command::Refresh { force: true }).stage,
            Stage::Browser
        );
        let update = act(&mut desk, &Intent::Cancel);
        assert_eq!(
            (update.stage, update.answer),
            (Stage::Off, Some(Answer::Cancelled))
        );
        assert_eq!(desk.client.state(), PromptState::Later);
    }

    #[test]
    fn refusals_are_explained_in_words() {
        let (mut desk, server) = desk_on(&MemoryStorage::new());
        for (status, code, words) in [
            (400, "disposable_email", "can't be used"),
            (404, "unknown_project", "isn't open"),
            (403, "signup_closed", "isn't open"),
            (400, "something_new", "Try again later"),
        ] {
            server.say(status, json!({"ok": false, "error": code}));
            let update = subscribe(&mut desk);
            assert_eq!(update.stage, Stage::Off);
            let Some(Answer::Refused(message)) = update.answer else {
                panic!("{code} accepted")
            };
            assert!(
                message.contains(words) && !message.contains(code),
                "{message}"
            );
        }
    }

    #[test]
    fn a_card_left_unanswered_counts_as_maybe_later() {
        let storage = MemoryStorage::new();
        let (mut desk, server) = desk_on(&storage);
        server.say(200, json!({"ok": true}));
        assert!(desk.run(Command::Refresh { force: false }).may_ask);
        desk.run(Command::Shown);
        drop(desk);
        let (mut desk, _) = desk_on(&storage);
        assert!(!desk.update(None).may_ask);
        assert_eq!(desk.client.state(), PromptState::Later);
    }

    #[test]
    fn dont_ask_again_is_final() {
        let storage = MemoryStorage::new();
        let (mut desk, server) = desk_on(&storage);
        server.say(200, json!({"ok": true}));
        desk.run(Command::Refresh { force: false });
        desk.run(Command::Never);
        let (mut desk, _) = desk_on(&storage);
        assert!(!desk.update(None).may_ask);
        assert_eq!(desk.client.state(), PromptState::Never);
    }

    /// A window that has been useful: third opening, one working route, list open.
    fn useful() -> (State, mpsc::Receiver<Command>) {
        let (tx, sent) = mpsc::channel();
        let mut state = State::default();
        state.newsletter_attach(tx);
        state.memory.opens = FIRST_OPEN;
        state.newsletter.loaded = true;
        state.newsletter.may_ask = true;
        state.snapshot = Some(Snapshot {
            bindings: vec![Binding {
                status: "routed".into(),
                ..Binding::default()
            }],
            ..Snapshot::default()
        });
        (state, sent)
    }

    #[test]
    fn it_asks_once_when_the_page_appears() {
        let (mut state, sent) = useful();
        state.newsletter_snapshot(Instant::now());
        assert!(state.newsletter.card && state.memory.routed);
        assert_eq!(sent.try_iter().collect::<Vec<_>>(), [Command::Shown]);
        state.newsletter_later();
        assert!(!state.newsletter.card);
        assert_eq!(sent.try_iter().collect::<Vec<_>>(), [Command::Later]);
        // Not again in this release, whatever the rules say.
        state.status = None;
        state.newsletter.may_ask = true;
        state.change_page(Page::Settings);
        state.change_page(Page::Routes);
        assert!(!state.newsletter.card);
    }

    #[test]
    fn it_waits_until_intermux_has_been_useful() {
        let (mut state, sent) = useful();
        state.memory.opens = FIRST_OPEN - 1;
        state.newsletter_snapshot(Instant::now());
        let (mut fresh, fresh_sent) = useful();
        fresh.snapshot = Some(Snapshot::default());
        fresh.newsletter_snapshot(Instant::now());
        assert!(!state.newsletter.card && !fresh.newsletter.card);
        assert_eq!(
            sent.try_iter().count() + fresh_sent.try_iter().count(),
            0,
            "nor contacts the server"
        );
    }

    #[test]
    fn it_gives_way_to_anything_else() {
        let busy: [fn(&mut State); 5] = [
            |s| s.status = Some(("Saved".into(), false)),
            |s| s.dialog = Some(Dialog::Import),
            |s| s.page = Page::Vpn,
            |s| s.snapshot_error = Some("Reconnecting".into()),
            |s| s.snapshot.as_mut().unwrap().bindings[0].status = "waiting".into(),
        ];
        for (index, set) in busy.iter().enumerate() {
            let (mut state, _sent) = useful();
            state.memory.routed = true;
            set(&mut state);
            state.newsletter_snapshot(Instant::now());
            assert!(!state.newsletter.card, "case {index}");
        }
    }

    #[test]
    fn it_waits_while_an_update_notice_is_showing() {
        for dismiss in [
            |s: &mut State| s.updates.skip(),
            |s: &mut State| s.updates.set_check_on_open(false),
        ] {
            let (mut state, sent) = useful();
            crate::updates::demo(&mut state.updates, "9.9.0", "Newer version.");
            assert!(state.updates.notice().is_some());
            state.newsletter_snapshot(Instant::now());
            assert!(!state.newsletter.card, "waits while notice is showing");
            assert!(
                state.memory.newsletter_asked.is_none(),
                "waiting does not count as a showing"
            );
            assert_eq!(sent.try_iter().count(), 0);

            dismiss(&mut state);
            assert!(state.updates.notice().is_none());
            state.change_page(Page::Settings);
            state.change_page(Page::Routes);
            assert!(state.newsletter.card, "appears once the notice is gone");
            assert!(state.memory.newsletter_asked.is_some());
            assert_eq!(sent.try_iter().collect::<Vec<_>>(), [Command::Shown]);
        }
    }

    #[test]
    fn a_late_answer_never_moves_the_page() {
        let (mut state, sent) = useful();
        let open = || Update {
            may_ask: true,
            ..Update::default()
        };
        state.newsletter.may_ask = false;
        let start = Instant::now();
        state.newsletter_snapshot(start);
        assert_eq!(
            sent.try_iter().collect::<Vec<_>>(),
            [Command::Refresh { force: false }]
        );
        // However fast the server is, the networks are on screen: the card waits for the next visit.
        assert!(!state.newsletter_update(open(), start));
        assert!(!state.newsletter.card);
        state.change_page(Page::Settings);
        state.change_page(Page::Routes);
        assert!(state.newsletter.card);
    }

    #[test]
    fn the_saved_state_may_miss_the_first_snapshot() {
        let (mut state, sent) = useful();
        state.newsletter.loaded = false;
        state.newsletter.may_ask = false;
        state.newsletter_snapshot(Instant::now());
        assert_eq!(sent.try_iter().count(), 0, "nothing is known yet");
        let saved = Update {
            may_ask: true,
            ..Update::default()
        };
        assert!(state.newsletter_update(saved, Instant::now()));
        assert!(state.newsletter.card);
    }

    fn moved(stage: Stage) -> Update {
        Update {
            stage,
            ..Update::default()
        }
    }

    fn answered(stage: Stage, answer: Answer) -> Update {
        Update {
            answer: Some(answer),
            ..moved(stage)
        }
    }

    #[test]
    fn cancelled_is_said_only_by_the_cancel_itself() {
        let now = Instant::now();
        for (stage, answer, words) in [
            (Stage::Off, Answer::Cancelled, "Sign-up cancelled."),
            (
                Stage::Confirm,
                Answer::AlreadySent,
                "It was already sent. Ignore the email and you won't be signed up.",
            ),
            (
                Stage::Subscribed,
                Answer::AlreadySent,
                "It was already sent. To unsubscribe, use the link in any of our emails.",
            ),
        ] {
            let (mut state, sent) = useful();
            state.newsletter_update(moved(Stage::Queued), now);
            state.newsletter_cancel();
            state.newsletter_cancel();
            assert_eq!(sent.try_iter().collect::<Vec<_>>(), [Command::Act]);
            assert_eq!(state.newsletter.intents.waiting(), Some(Intent::Cancel));
            assert!(state.newsletter.cancelling && state.status.is_none());
            // The retry that was under way ends first, one way or the other.
            for update in [
                moved(Stage::Off),
                moved(Stage::Confirm),
                answered(Stage::Confirm, Answer::Accepted),
            ] {
                assert!(!state.newsletter_update(update, now));
                assert_eq!(state.newsletter.stage, Stage::Queued);
                assert!(state.newsletter.error.is_none() && state.status.is_none());
            }
            assert!(state.newsletter_update(answered(stage, answer), now));
            assert_eq!(state.newsletter.stage, stage);
            assert_eq!(state.status.as_ref().unwrap().0, words);
            assert!(state.newsletter.error.is_none() && !state.newsletter.cancelling);
        }
    }

    #[test]
    fn a_saved_sign_up_reports_how_it_went() {
        let now = Instant::now();
        let (mut state, _sent) = useful();
        state.newsletter_update(moved(Stage::Queued), now);
        // Sent again after a restart: nobody waits for that answer.
        state.newsletter_update(answered(Stage::Confirm, Answer::Accepted), now);
        assert!(state.newsletter.stage == Stage::Confirm && state.status.is_none());
        state.newsletter_update(moved(Stage::Queued), now);
        state.newsletter_update(moved(Stage::Browser), now);
        assert_eq!(state.status.take().unwrap().0, BROWSER_STEP);
        state.status = Some(("Firefox moved to Wi-Fi.".into(), false));
        state.newsletter_update(moved(Stage::Queued), now);
        state.newsletter_update(moved(Stage::Off), now);
        let (words, problem) = state.status.take().unwrap();
        assert!(
            problem && words == "The sign-up you saved did not go through. Try again in Settings."
        );
    }

    #[test]
    fn an_error_keeps_the_form_and_success_clears_it() {
        let (mut state, sent) = useful();
        state.newsletter.card = true;
        state.newsletter.email.text = "you@example".into();
        state.newsletter_subscribe();
        assert!(state.newsletter.error.is_some() && sent.try_iter().count() == 0);
        state.newsletter.email.text = "you@example.com".into();
        state.newsletter_subscribe();
        state.newsletter_subscribe();
        assert_eq!(
            sent.try_iter().collect::<Vec<_>>(),
            [Command::Act],
            "one press, one request"
        );
        assert_eq!(
            state.newsletter.intents.waiting(),
            Some(you()),
            "saved before it is sent"
        );
        state.newsletter_update(
            answered(Stage::Off, Answer::Refused("No".into())),
            Instant::now(),
        );
        assert!(state.newsletter.card && !state.newsletter.sending);
        assert_eq!(state.newsletter.email.text, "you@example.com");
        state.newsletter_subscribe();
        state.newsletter_update(answered(Stage::Confirm, Answer::Accepted), Instant::now());
        assert!(!state.newsletter.card && state.newsletter.email.text.is_empty());
        assert!(state.status.as_ref().unwrap().0.contains("you@example.com"));
    }

    #[test]
    fn nothing_is_asked_when_no_offer_can_come_of_it() {
        let open = || json!({"ok": true, "project": {"public_signup": true}});
        for (answer, closed_since) in [
            (Command::Later, false),
            (Command::Never, false),
            (Command::Never, true),
        ] {
            let storage = MemoryStorage::new();
            let (mut desk, server) = desk_on(&storage);
            server.say(200, open());
            desk.run(Command::Refresh { force: false });
            desk.run(answer.clone());
            // The next release, long after: the client's own once-a-day limit is over.
            let mut saved = desk.saved();
            saved["last_sync_at"] = "2020-01-01T00:00:00.000Z".into();
            saved["config"]["project"]["public_signup"] = (!closed_since).into();
            storage.set(&saved.to_string());
            let (mut desk, server) = desk_on(&storage);
            server.say(200, open());
            assert!(!desk.run(Command::Refresh { force: false }).may_ask);
            assert_eq!(server.paths(), [""; 0], "{answer:?}");
        }
    }

    #[test]
    fn a_pending_confirmation_is_looked_up_now_and_then() {
        let (mut state, sent) = useful();
        let looked = |state: &mut State, now| {
            state.newsletter_snapshot(now);
            sent.try_iter()
                .filter(|c| *c == Command::Refresh { force: true })
                .count()
        };
        let start = Instant::now();
        state.newsletter_check(start);
        state.newsletter.stage = Stage::Confirm;
        state.newsletter_returned(start);
        state.newsletter_check(start + Duration::from_secs(5));
        assert_eq!(looked(&mut state, start + CHECK_EVERY), 1, "not on its own");
        // Settings shows the step, but only a window in use is worth a request.
        state.page = Page::Settings;
        assert_eq!(looked(&mut state, start + CHECK_EVERY), 0);
        state.window_focused = Some(true);
        assert_eq!(looked(&mut state, start + CHECK_EVERY), 1);
        assert_eq!(
            looked(&mut state, start + CHECK_EVERY * 2 - Duration::from_secs(1)),
            0
        );
        assert_eq!(looked(&mut state, start + CHECK_EVERY * 2), 1);
    }

    #[test]
    fn a_move_from_the_tray_is_not_joined_by_the_card() {
        for from in [Page::Settings, Page::Routes] {
            let (mut state, _sent) = useful();
            state.page = from;
            state.snapshot.as_mut().unwrap().interfaces = vec![Interface {
                name: "eth0".into(),
                ..Interface::default()
            }];
            let now = Instant::now();
            state.ask_move(MoveRequest::new("", "", "eth0"), now);
            state.newsletter_snapshot(now);
            assert!(state.show_asked_move(now));
            assert!(state.dialog.is_some() && !state.newsletter.card);
            // It is offered the next time the page appears.
            state.dialog = None;
            state.change_page(Page::Settings);
            state.change_page(Page::Routes);
            assert!(state.newsletter.card);
        }
    }

    #[test]
    fn a_saved_sign_up_does_not_keep_asking() {
        assert!(RETRY_TICK >= Duration::from_secs(15 * 60));
        let (mut state, sent) = useful();
        state.newsletter.stage = Stage::Queued;
        state.window_focused = Some(true);
        state.change_page(Page::Settings);
        let start = Instant::now();
        for second in 0..600 {
            state.newsletter_snapshot(start + Duration::from_secs(second));
        }
        assert_eq!(
            sent.try_iter().count(),
            0,
            "the tick is enough while the window stays open"
        );
        state.newsletter_returned(start);
        state.newsletter_returned(start + Duration::from_secs(5));
        assert_eq!(
            sent.try_iter().collect::<Vec<_>>(),
            [Command::Refresh { force: false }]
        );
    }

    #[test]
    fn signup_token_is_saved_reused_and_sent_on_unsubscribe() {
        let storage = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let (mut desk, server) = desk_with(&storage, &intents);
        server.say(
            200,
            json!({"ok": true, "next": "check_email", "signup_token": "tok-1"}),
        );
        let first = act(&mut desk, &you());
        assert_eq!(
            (first.stage, first.answer),
            (Stage::Confirm, Some(Answer::Accepted))
        );
        let stored: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
        assert_eq!(stored["signup_token"], "tok-1");
        assert!(!storage.snapshot().unwrap().contains("example.com"));

        // Second sign-up sends the stored signup_token and updates it.
        server.say(
            200,
            json!({"ok": true, "next": "check_email", "signup_token": "tok-2"}),
        );
        let second = act(&mut desk, &you());
        assert_eq!(second.stage, Stage::Confirm);
        let second_body: Value =
            serde_json::from_str(server.asked.lock().unwrap()[1].body.as_deref().unwrap()).unwrap();
        assert_eq!(second_body["signup_token"], "tok-1");

        // Cancelling sends POST /v1/unsubscribe with the latest token and clears it.
        server.say(200, json!({"ok": true}));
        let cancelled = act(&mut desk, &Intent::Cancel);
        assert_eq!(
            (cancelled.stage, cancelled.answer),
            (Stage::Off, Some(Answer::Cancelled))
        );
        let last_req = server.asked.lock().unwrap().last().unwrap().clone();
        assert_eq!(last_req.method, Method::Post);
        assert!(last_req.url.ends_with("/v1/unsubscribe"));
        let unsub_body: Value = serde_json::from_str(last_req.body.as_deref().unwrap()).unwrap();
        assert_eq!(unsub_body["signup_token"], "tok-2");
        let after: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
        assert!(after["signup_token"].is_null());
        assert_eq!(intents.waiting(), None);
    }

    #[test]
    fn unsubscribe_without_connection_or_500_is_retried_until_accepted() {
        let storage = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let (mut desk, server) = desk_with(&storage, &intents);
        server.say(
            200,
            json!({"ok": true, "next": "done", "signup_token": "tok-retry"}),
        );
        assert_eq!(act(&mut desk, &you()).stage, Stage::Subscribed);

        // First attempt offline: intent and token stay saved.
        intents.save(&Intent::Cancel);
        let offline = desk.run(Command::Act);
        assert_eq!(
            (offline.stage, offline.answer),
            (Stage::Subscribed, Some(Answer::UnsubscribeQueued))
        );
        assert_eq!(intents.waiting(), Some(Intent::Cancel));
        let kept: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
        assert_eq!(kept["signup_token"], "tok-retry");

        // Retry gets 500: still kept.
        server.say(500, json!({"ok": false, "error": "server_error"}));
        let retry500 = desk.run(Command::Refresh { force: false });
        assert_eq!(
            (retry500.stage, retry500.answer),
            (Stage::Subscribed, Some(Answer::UnsubscribeQueued))
        );
        assert_eq!(intents.waiting(), Some(Intent::Cancel));

        // Retry after restart gets 429: still kept.
        let (mut next, server) = desk_with(&storage, &intents);
        server.say(429, json!({"ok": false, "error": "rate_limited"}));
        let retry429 = next.run(Command::Act);
        assert_eq!(retry429.answer, Some(Answer::UnsubscribeQueued));
        assert_eq!(intents.waiting(), Some(Intent::Cancel));

        // Server back: 200 clears token and intent.
        server.say(200, json!({"ok": true}));
        let done = next.run(Command::Refresh { force: false });
        assert_eq!(
            (done.stage, done.answer),
            (Stage::Off, Some(Answer::Cancelled))
        );
        assert_eq!(intents.waiting(), None);
        let cleared: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
        assert!(cleared["signup_token"].is_null());
    }

    #[test]
    fn unsubscribe_invalid_token_clears_token_and_finishes_cancel() {
        let storage = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let (mut desk, server) = desk_with(&storage, &intents);
        server.say(
            200,
            json!({"ok": true, "next": "check_email", "signup_token": "tok-old"}),
        );
        assert_eq!(act(&mut desk, &you()).stage, Stage::Confirm);
        server.say(400, json!({"ok": false, "error": "invalid_token"}));
        let update = act(&mut desk, &Intent::Cancel);
        assert_eq!(
            (update.stage, update.answer),
            (Stage::Off, Some(Answer::Cancelled))
        );
        assert_eq!(intents.waiting(), None);
        let cleared: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
        assert!(cleared["signup_token"].is_null());
    }

    #[test]
    fn older_saved_state_without_signup_token_keeps_working() {
        let storage = MemoryStorage::new();
        storage.set(
            &json!({
                "schema_version": 1,
                "install_id": "11111111-1111-4111-8111-111111111111",
                "state": "subscribed"
            })
            .to_string(),
        );
        let intents = Arc::<Intents>::default();
        let (mut desk, server) = desk_with(&storage, &intents);
        assert_eq!(desk.stage(), Stage::Subscribed);
        let update = act(&mut desk, &Intent::Cancel);
        assert_eq!(
            (update.stage, update.answer),
            (Stage::Subscribed, Some(Answer::AlreadySent))
        );
        assert!(server.paths().is_empty());
        assert_eq!(intents.waiting(), None);
    }

    /// Against a running server, with the real network client and file:
    /// `INTERMUX_NEWSLETTER_URL=http://127.0.0.1:8795/p/intermux cargo test -- --ignored live_server`
    #[test]
    #[ignore = "needs a server; signs up INTERMUX_NEWSLETTER_EMAIL or you@example.com"]
    fn live_server() {
        let dir = std::env::temp_dir().join(format!("intermux-newsletter-{}", std::process::id()));
        let path = dir.join("newsletter.json");
        let url = std::env::var(URL_OVERRIDE).expect("the server to test against");
        let desk = || {
            Desk::new(
                &url,
                Arc::new(PrivateFile::open(path.clone())),
                Arc::new(bydel_client::UreqClient::with_timeout(HTTP_TIMEOUT)),
                Arc::new(Intents(PrivateFile::open(
                    dir.join("newsletter-intent.json"),
                ))),
            )
        };
        let mut first = desk();
        assert!(first.run(Command::Refresh { force: false }).may_ask);
        let email =
            std::env::var("INTERMUX_NEWSLETTER_EMAIL").unwrap_or_else(|_| "you@example.com".into());
        let intent = Intent::Subscribe {
            email,
            name: String::new(),
        };
        let update = act(&mut first, &intent);
        assert_eq!(
            (update.stage, update.answer),
            (Stage::Confirm, Some(Answer::Accepted))
        );
        assert!(!dir.join("newsletter-intent.json").exists());
        let saved: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let token = saved["signup_token"]
            .as_str()
            .expect("signup_token from server")
            .to_owned();
        assert!(!token.is_empty());

        // Second sign-up reuses the token.
        let second = act(&mut first, &intent);
        assert_eq!(
            (second.stage, second.answer),
            (Stage::Confirm, Some(Answer::Accepted))
        );

        // A restart remembers it and checks status cleanly.
        let mut restarted = desk();
        assert_eq!(restarted.update(None).stage, Stage::Confirm);
        assert_eq!(
            restarted.run(Command::Refresh { force: true }).stage,
            Stage::Confirm
        );

        // Cancel calls POST /v1/unsubscribe and clears the token.
        let ended = act(&mut restarted, &Intent::Cancel);
        assert_eq!(
            (ended.stage, ended.answer),
            (Stage::Off, Some(Answer::Cancelled))
        );
        let _ = std::fs::remove_dir_all(dir);
    }
}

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
    BuildChannel, Bydel, HttpClient, HttpError, HttpRequest, HttpResponse, Method, ProjectConfig,
    PromptState, Storage, SubscribeNext, SubscribeParams, SubscribeResult,
};
use rune::{AppHandle, TextEdit};
use serde::{Deserialize, Serialize};
use serde_json::Value;
#[cfg(windows)]
use std::path::Path;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The InterMux project on the mailing-list server. Installed copies keep calling this address,
/// so it must stay reachable once a release carries it.
pub const PROJECT_URL: &str = "https://bydel.rishi.website/p/intermux";
/// Points a test run at another server.
const URL_OVERRIDE: &str = "INTERMUX_NEWSLETTER_URL";
/// What happens to an address, linked beside every form.
pub const PRIVACY_URL: &str = "https://intermux.me/privacy";

/// The window asks from this opening on, never on the first ones.
pub const FIRST_OPEN: u32 = 3;
/// Wait before showing the second (and final) newsletter card after "Maybe later" (3 days).
pub const REMIND_AFTER: i64 = 3 * 24 * 60 * 60;
/// At most two cards in total: the first ask and one reminder.
const MAX_ASKS: u64 = 2;
/// How often the window may look up how a sign-up is going.
const CHECK_EVERY: Duration = Duration::from_secs(30);
/// How often an unsent sign-up looks for its next retry while nobody comes back to the window; the
/// client spaces the attempts itself, but not the two other requests it makes each time.
const RETRY_TICK: Duration = Duration::from_secs(15 * 60);
/// Unsubscribe retry backoff bounds and maximum age (seconds).
const UNSUB_MIN_DELAY: i64 = 60;
const UNSUB_MAX_DELAY: i64 = 24 * 60 * 60;
const UNSUB_MAX_AGE: i64 = 30 * 24 * 60 * 60;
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
    pub(crate) window: Option<AppHandle<State>>,
    #[cfg(test)]
    pub(crate) opened_urls: Vec<String>,
    #[cfg(test)]
    pub(crate) fail_open_url: bool,
    pub stage: Stage,
    /// The rules allow asking: open list, not answered before, long enough ago.
    pub may_ask: bool,
    /// The card is on the Routes page.
    pub card: bool,
    /// Subscribe or Cancel was pressed and has not been answered.
    pub sending: bool,
    pub cancelling: bool,
    /// A server token exists for the active sign-up (newer builds).
    pub has_token: bool,
    /// A server unsubscribe is saved and waiting to be retried.
    pub unsubscribing: bool,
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
    /// The server rejected the token or the 30-day retry window ended.
    CannotCancel,
    /// The sign-up had gone out before Cancel could stop it.
    AlreadySent,
}

impl Answer {
    fn to_cancel(&self) -> bool {
        matches!(
            self,
            Self::Cancelled | Self::UnsubscribeQueued | Self::CannotCancel | Self::AlreadySent
        )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Update {
    pub stage: Stage,
    pub may_ask: bool,
    pub answer: Option<Answer>,
    pub sign_up_page: String,
    pub has_token: bool,
    pub unsubscribing: bool,
}

/// Single source of truth for whether a newsletter card may be offered now.
///
/// Pass `config = None` only when asking whether a `/v1/config` refresh could lead to an offer
/// (before the first fetch or while cached as closed).
fn may_offer(
    state: PromptState,
    ask_count: u64,
    first_seen_at: Option<i64>,
    deferred_at: Option<i64>,
    signed_up_once: bool,
    config: Option<&ProjectConfig>,
    now: i64,
) -> bool {
    if signed_up_once {
        return false;
    }
    if !matches!(state, PromptState::NotAsked | PromptState::Later) {
        return false;
    }
    if ask_count >= MAX_ASKS {
        return false;
    }
    if let Some(cfg) = config {
        if !cfg.project.public_signup {
            return false;
        }
        let max_asks = cfg.prompt_policy.max_asks.max(0) as u64;
        if max_asks == 0 || ask_count >= max_asks {
            return false;
        }
    }
    match state {
        PromptState::NotAsked => {
            let wait_days = config
                .map(|c| c.prompt_policy.first_ask_after_days)
                .unwrap_or(0);
            if wait_days <= 0 {
                true
            } else {
                first_seen_at.is_some_and(|seen| {
                    now >= seen && now.saturating_sub(seen) / 86_400 >= wait_days
                })
            }
        }
        PromptState::Later => {
            deferred_at.is_some_and(|at| now >= at && now.saturating_sub(at) >= REMIND_AFTER)
        }
        PromptState::Never | PromptState::Pending | PromptState::Subscribed => false,
    }
}

fn build_channel(version: &str) -> BuildChannel {
    if ["-beta", "-rc", "-alpha"]
        .iter()
        .any(|pre| version.contains(pre))
    {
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
/// Followed by "we sent to" and the address.
const CONFIRM_STEP: &str = "Almost done. Confirm with the link";
const SAVED_STEP: &str = "Saved. InterMux will finish signing you up when it can reach the server.";
const DISMISSED_STATUS: &str = "You can subscribe any time in Settings.";
const CANNOT_CANCEL: &str =
    "InterMux couldn't cancel this sign-up. Use the unsubscribe link in any InterMux email.";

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

// ---- helpers: strict HTTP, durable meta, backoff, clock, SHA-256 ------------------------------

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// FIPS 180-4 SHA-256 hex digest (used only to tag addresses without storing them).
fn sha256_hex(input: &[u8]) -> String {
    const K: [u32; 64] = [
        0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
        0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
        0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
        0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
        0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
        0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
        0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
        0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
        0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
        0xc67178f2,
    ];
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let mut data = input.to_vec();
    let bit_len = (data.len() as u64) * 8;
    data.push(0x80);
    while (data.len() % 64) != 56 {
        data.push(0);
    }
    data.extend_from_slice(&bit_len.to_be_bytes());
    for chunk in data.as_chunks::<64>().0 {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let temp1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|word| format!("{word:08x}")).collect()
}

fn address_tag(install_id: &str, email: &str) -> String {
    let normalized = format!("{install_id}:{}", email.trim().to_lowercase());
    sha256_hex(normalized.as_bytes())
}

fn parse_retry_after(header: Option<&str>) -> Option<i64> {
    let secs = header?.trim().parse::<i64>().ok()?;
    Some(secs.clamp(UNSUB_MIN_DELAY, UNSUB_MAX_DELAY))
}

/// Exponential backoff: 60 s doubling up to 24 h, with ±15% spread.
fn backoff_delay(attempts: u32, spread_seed: u64) -> i64 {
    let base = UNSUB_MIN_DELAY
        .saturating_mul(1_i64 << attempts.min(11))
        .min(UNSUB_MAX_DELAY);
    // Deterministic ±15% jitter in [-150, +150] permille.
    let bucket = (spread_seed
        .wrapping_mul(6364136223846793005)
        .wrapping_add(attempts as u64)
        >> 32)
        % 301;
    let factor = 850 + bucket as i64;
    ((base * factor) / 1000).clamp(UNSUB_MIN_DELAY, UNSUB_MAX_DELAY)
}

/// Minimal ISO-8601 UTC timestamp parser (`YYYY-MM-DDTHH:MM:SS[.fff]Z`) for clock-jump checks.
fn parse_iso_unix(s: &str) -> Option<i64> {
    let s = s.trim();
    let date_part = s.get(0..10)?;
    let time_part = s.get(11..19)?;
    if s.as_bytes().get(10) != Some(&b'T') {
        return None;
    }
    let y: i64 = date_part.get(0..4)?.parse().ok()?;
    let m: u32 = date_part.get(5..7)?.parse().ok()?;
    let d: u32 = date_part.get(8..10)?.parse().ok()?;
    let hh: i64 = time_part.get(0..2)?.parse().ok()?;
    let mm: i64 = time_part.get(3..5)?.parse().ok()?;
    let ss: i64 = time_part.get(6..8)?.parse().ok()?;
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || hh > 23 || mm > 59 || ss > 60 {
        return None;
    }
    let days = days_from_civil(y, m, d);
    Some(days * 86_400 + hh * 3600 + mm * 60 + ss)
}

fn days_from_civil(y: i64, m: u32, d: u32) -> i64 {
    let y = y - i64::from(m <= 2);
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let mp = if m > 2 { m - 3 } else { m + 9 } as u64;
    let doy = (153 * mp + 2) / 5 + d as u64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe as i64 - 719_468
}

fn format_iso_unix(secs: i64) -> String {
    let days = secs.div_euclid(86_400);
    let sod = secs.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + i64::from(m <= 2);
    let hh = sod / 3600;
    let mm = (sod % 3600) / 60;
    let ss = sod % 60;
    format!("{y:04}-{m:02}-{d:02}T{hh:02}:{mm:02}:{ss:02}.000Z")
}

/// Validates that a response really came from Bydel before passing it to `bydel_client`, so a
/// captive portal (`200 text/html`, `403 text/html`, `200 {"ok":false}`, `204`, `3xx`, bad JSON)
/// is treated as a transport error and queued cleanly instead of failing or faking success.
struct SafeHttp(Arc<dyn HttpClient>);

impl HttpClient for SafeHttp {
    fn execute(&self, request: HttpRequest) -> Result<HttpResponse, HttpError> {
        let path = request
            .url
            .split('?')
            .next()
            .unwrap_or(&request.url)
            .to_owned();
        let response = self.0.execute(request)?;
        if path.ends_with("/v1/subscribe") {
            let json = response.json();
            let valid = match response.status {
                200 => json.as_ref().is_some_and(|v| {
                    (v["ok"].as_bool() == Some(true)
                        && matches!(v["next"].as_str(), Some("check_email" | "done")))
                        || (v["ok"].as_bool() == Some(false)
                            && v["error"].as_str().is_some_and(|e| !e.is_empty()))
                }),
                429 | 500..=599 => true,
                400..=499 => json.as_ref().is_some_and(|v| {
                    v["ok"].as_bool() == Some(false)
                        && v["error"].as_str().is_some_and(|e| !e.is_empty())
                }),
                _ => false,
            };
            if !valid {
                return Err(HttpError::new("not_bydel"));
            }
        } else if path.ends_with("/v1/status") || path.ends_with("/v1/config") {
            let json = response.json();
            let valid = match response.status {
                200 => json
                    .as_ref()
                    .is_some_and(|v| v["ok"].as_bool() == Some(true)),
                429 | 500..=599 => true,
                400..=499 => json.as_ref().is_some_and(|v| {
                    v["ok"].as_bool() == Some(false)
                        && v["error"].as_str().is_some_and(|e| !e.is_empty())
                }),
                _ => false,
            };
            if !valid {
                return Err(HttpError::new("not_bydel"));
            }
        }
        Ok(response)
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
struct PendingUnsubscribe {
    token: String,
    #[serde(default)]
    email_tag: Option<String>,
    first_at: i64,
    next_at: i64,
    #[serde(default)]
    attempts: u32,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
struct Meta {
    #[serde(default)]
    token_tag: Option<String>,
    #[serde(default)]
    pending_unsubscribe: Option<PendingUnsubscribe>,
    #[serde(default)]
    signed_up_once: bool,
}

enum UnsubOutcome {
    Confirmed,
    TokenRejected,
    Retry(Option<i64>),
}

fn non_empty_token(saved: &Value) -> Option<String> {
    saved["signup_token"]
        .as_str()
        .filter(|token| !token.is_empty())
        .map(str::to_owned)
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
    version: String,
    storage: Arc<dyn Storage>,
    http: Arc<dyn HttpClient>,
    client: Bydel,
    intents: Arc<Intents>,
    meta_store: Arc<dyn Storage>,
    clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    /// The server's check, to be opened in the browser once the window knows of it.
    check_page: Option<String>,
}

impl Desk {
    #[cfg(test)]
    fn new(
        url: &str,
        storage: Arc<dyn Storage>,
        http: Arc<dyn HttpClient>,
        intents: Arc<Intents>,
    ) -> Self {
        Self::with_meta(
            url,
            storage,
            http,
            intents,
            Arc::new(bydel_client::MemoryStorage::new()),
            Arc::new(now_unix),
        )
    }

    fn with_meta(
        url: &str,
        storage: Arc<dyn Storage>,
        http: Arc<dyn HttpClient>,
        intents: Arc<Intents>,
        meta_store: Arc<dyn Storage>,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        Self::with_version(
            url,
            crate::cli::VERSION,
            storage,
            http,
            intents,
            meta_store,
            clock,
        )
    }

    fn with_version(
        url: &str,
        version: &str,
        storage: Arc<dyn Storage>,
        http: Arc<dyn HttpClient>,
        intents: Arc<Intents>,
        meta_store: Arc<dyn Storage>,
        clock: Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Self {
        let mut desk = Self {
            url: url.into(),
            version: version.into(),
            client: Self::client(url, version, &storage, &http, &clock),
            storage,
            http,
            intents,
            meta_store,
            clock,
            check_page: None,
        };
        desk.heal_future_clocks();
        // Preserve rule E across upgrades from builds that did not yet record `signed_up_once`.
        if !desk.meta().signed_up_once
            && (matches!(
                desk.client.state(),
                PromptState::Pending | PromptState::Subscribed
            ) || desk.has_queued_subscribe()
                || desk.saved()["challenge_pending"] == true
                || desk.pending_unsubscribe().is_some())
        {
            let mut m = desk.meta();
            m.signed_up_once = true;
            desk.save_meta(&m);
        }
        match desk.intents.waiting() {
            // Left from the last run. When no token needs the server, finish it before anything
            // else is sent; a pending server unsubscribe is handled by `serve`.
            Some(Intent::Cancel)
                if desk.pending_unsubscribe().is_none() && desk.unsubscribe_token().is_none() =>
            {
                desk.act(true);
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

    fn client(
        url: &str,
        version: &str,
        storage: &Arc<dyn Storage>,
        http: &Arc<dyn HttpClient>,
        clock: &Arc<dyn Fn() -> i64 + Send + Sync>,
    ) -> Bydel {
        // `Desk` and its `HttpClient` stay on the single newsletter thread.
        #[allow(clippy::arc_with_non_send_sync)]
        let safe_http: Arc<dyn HttpClient> = Arc::new(SafeHttp(Arc::clone(http)));
        let clk = Arc::clone(clock);
        Bydel::builder()
            .project_url(url)
            .platform(if cfg!(windows) { "windows" } else { "linux" })
            .version(version)
            .build_channel(build_channel(version))
            // No usage events: the server hears from this copy only about a sign-up.
            .events(false)
            .shared_storage(Arc::clone(storage))
            .shared_http(safe_http)
            .clock(move || clk().saturating_mul(1000))
            .build()
    }

    fn meta(&self) -> Meta {
        self.meta_store
            .get()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn save_meta(&self, meta: &Meta) {
        if let Ok(json) = serde_json::to_string(meta) {
            self.meta_store.set(&json);
        }
    }

    fn pending_unsubscribe(&self) -> Option<PendingUnsubscribe> {
        self.meta().pending_unsubscribe
    }

    /// A clock that jumped backwards must not stall queued sign-ups, sync, or pending unsubscribes.
    fn heal_future_clocks(&mut self) {
        let now = (self.clock)();
        let limit = now.saturating_add(UNSUB_MAX_DELAY);
        let mut meta = self.meta();
        let mut meta_changed = false;
        if let Some(pending) = meta.pending_unsubscribe.as_mut() {
            if pending.first_at > now {
                pending.first_at = now;
                meta_changed = true;
            }
            if pending.next_at > limit {
                pending.next_at = now;
                meta_changed = true;
            }
        }
        if meta_changed {
            self.save_meta(&meta);
        }

        let mut saved = self.saved();
        let mut changed = false;
        if saved["last_sync_at"]
            .as_str()
            .and_then(parse_iso_unix)
            .is_some_and(|t| t > limit)
        {
            saved["last_sync_at"] = format_iso_unix(now).into();
            changed = true;
        }
        if let Some(queue) = saved["queue"].as_array_mut() {
            for item in queue {
                if item["next_retry_at"]
                    .as_str()
                    .and_then(parse_iso_unix)
                    .is_some_and(|t| t > limit)
                {
                    item["next_retry_at"] = format_iso_unix(now).into();
                    changed = true;
                }
            }
        }
        if changed {
            self.storage.set(&saved.to_string());
            self.client = Self::client(
                &self.url,
                &self.version,
                &self.storage,
                &self.http,
                &self.clock,
            );
        }
    }

    /// The client's saved state (Bydel's client specification, "Schema v1 JSON Blob").
    fn saved(&self) -> Value {
        self.storage
            .get()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn has_queued_subscribe(&self) -> bool {
        self.saved()["queue"]
            .as_array()
            .is_some_and(|queue| queue.iter().any(|item| item["kind"] == "subscribe"))
    }

    fn stage(&self) -> Stage {
        if let Some(Intent::Subscribe { .. }) = self.intents.waiting() {
            return Stage::Queued;
        }
        let saved = self.saved();
        let queued = saved["queue"]
            .as_array()
            .is_some_and(|queue| queue.iter().any(|item| item["kind"] == "subscribe"));
        if queued {
            return Stage::Queued;
        }
        if saved["challenge_pending"] == true {
            return Stage::Browser;
        }
        match self.client.state() {
            PromptState::Subscribed => Stage::Subscribed,
            PromptState::Pending => Stage::Confirm,
            _ => Stage::Off,
        }
    }

    fn may_offer_with(&self, config: Option<&ProjectConfig>) -> bool {
        let saved = self.saved();
        let ask_count = saved["ask_count"].as_u64().unwrap_or(0);
        let first_seen_at = saved["first_seen_at"].as_str().and_then(parse_iso_unix);
        let deferred_at = saved["deferred_at"].as_str().and_then(parse_iso_unix);
        may_offer(
            self.client.state(),
            ask_count,
            first_seen_at,
            deferred_at,
            self.meta().signed_up_once,
            config,
            (self.clock)(),
        )
    }

    /// Whether anything can come of a refresh. Without a sign-up that is an offer: no request
    /// while no card can appear (before 3 days, after 2 asks, after "Don't ask again", or after
    /// any sign-up).
    fn worth_a_refresh(&mut self) -> bool {
        if self.stage() != Stage::Off || self.pending_unsubscribe().is_some() {
            return true;
        }
        let config = self.client.config().filter(|cfg| cfg.project.public_signup);
        self.may_offer_with(config)
    }

    /// True only when a waiting `pending_unsubscribe` belongs to the active sign-up (not a newer
    /// sign-up B that has its own token or is queued/waiting for a browser check).
    fn pending_is_for_active(&self) -> bool {
        let Some(pending) = self.pending_unsubscribe() else {
            return false;
        };
        let saved = self.saved();
        if self.has_queued_subscribe() || saved["challenge_pending"] == true {
            return false;
        }
        match non_empty_token(&saved) {
            Some(active) => active == pending.token,
            None => true,
        }
    }

    fn update(&mut self, answer: Option<Answer>) -> Update {
        let stage = self.stage();
        // Without the list's settings nobody knows whether sign-up is open, so don't ask.
        let may_ask = stage == Stage::Off
            && self.client.config().is_some()
            && self.may_offer_with(self.client.config());
        let unsubscribing = self.pending_is_for_active();
        let has_token = !unsubscribing && self.unsubscribe_token().is_some();
        Update {
            stage,
            may_ask,
            answer,
            sign_up_page: page(
                &self.url,
                &format!("subscribe?from=app&install_id={}", self.client.install_id()),
            ),
            has_token,
            unsubscribing,
        }
    }

    /// The server token for an active or pending sign-up that can be ended with `/v1/unsubscribe`.
    /// Never returns an earlier sign-up's token while a newer attempt is queued or in a browser check.
    fn unsubscribe_token(&self) -> Option<String> {
        let saved = self.saved();
        if self.has_queued_subscribe() || saved["challenge_pending"] == true {
            return None;
        }
        if !matches!(
            self.client.state(),
            PromptState::Pending | PromptState::Subscribed
        ) {
            return None;
        }
        non_empty_token(&saved)
    }

    /// Does what the user asked for last. It is forgotten once that is done, refused, or in the
    /// client's own queue (except an unsubscribe waiting for the server).
    fn act(&mut self, from_restart: bool) -> Option<Answer> {
        let intent = self.intents.waiting()?;
        let (answer, keep) = match &intent {
            Intent::Subscribe { email, name } => (self.subscribe(email, name, from_restart), false),
            Intent::Cancel => self.cancel(),
        };
        if !keep {
            self.intents.done(&intent);
        }
        Some(answer)
    }

    fn subscribe(&mut self, email: &str, name: &str, from_restart: bool) -> Answer {
        let tag = address_tag(self.client.install_id(), email);
        let mut meta = self.meta();
        if let Some(pending) = meta.pending_unsubscribe.clone() {
            let current_token = non_empty_token(&self.saved());
            if pending.email_tag.as_deref() == Some(tag.as_str())
                && current_token.as_deref() == Some(pending.token.as_str())
            {
                // Same address and same sign-up: drop the waiting cancel and continue.
                meta.pending_unsubscribe = None;
                self.save_meta(&meta);
                self.intents.done(&Intent::Cancel);
            } else {
                // Different address (or untagged older build): try the old cancel first.
                let _ = self.flush_unsubscribe(true);
                if let Some(still) = self.pending_unsubscribe() {
                    // Old cancel couldn't finish yet: strip its token and reset state so the
                    // new subscribe starts from not_asked and never sends or restores A's state.
                    self.edit(|saved| {
                        if non_empty_token(saved).as_deref() == Some(still.token.as_str()) {
                            saved["signup_token"] = Value::Null;
                            saved["state"] = "not_asked".into();
                            saved["challenge_pending"] = false.into();
                            saved["pre_subscribe_state"] = Value::Null;
                        }
                    });
                    let mut m = self.meta();
                    if m.token_tag.is_some() {
                        m.token_tag = None;
                        self.save_meta(&m);
                    }
                }
            }
        }
        // Durable flag for rule E: saved before sending so offline queueing, crashes, cancels,
        // unsubscribes, or later refusals never bring the card back. Reverted only if refused
        // immediately while the form is open.
        let mut m = self.meta();
        let had_signed_up_once = m.signed_up_once;
        if !had_signed_up_once {
            m.signed_up_once = true;
            self.save_meta(&m);
        }
        let mut params = SubscribeParams::new(email);
        if !name.is_empty() {
            params = params.with_name(name);
        }
        // A crash may have left it in the queue as well, and it must not go out twice.
        self.edit(drop_queued);
        match self.client.prompt().subscribe(params) {
            SubscribeResult::Success {
                next: SubscribeNext::CheckEmail | SubscribeNext::Done,
            } => {
                if non_empty_token(&self.saved()).is_some() {
                    let mut m = self.meta();
                    m.token_tag = Some(tag);
                    self.save_meta(&m);
                }
                Answer::Accepted
            }
            SubscribeResult::Queued => Answer::Accepted,
            SubscribeResult::ChallengeRequired {
                challenge_url: Some(url),
            } => {
                self.check_page = Some(url);
                Answer::Accepted
            }
            SubscribeResult::ChallengeRequired {
                challenge_url: None,
            } => {
                if !from_restart && !had_signed_up_once {
                    let mut m = self.meta();
                    m.signed_up_once = false;
                    self.save_meta(&m);
                }
                Answer::Refused(explain(""))
            }
            SubscribeResult::Error { error, .. } => {
                if !from_restart && !had_signed_up_once {
                    let mut m = self.meta();
                    m.signed_up_once = false;
                    self.save_meta(&m);
                }
                Answer::Refused(explain(&error))
            }
        }
    }

    /// Changes the client's file where the client has no call for it, and starts it again.
    fn edit(&mut self, change: impl FnOnce(&mut Value)) {
        let mut saved = self.saved();
        change(&mut saved);
        self.storage.set(&saved.to_string());
        self.client = Self::client(
            &self.url,
            &self.version,
            &self.storage,
            &self.http,
            &self.clock,
        );
    }

    /// Sends `POST /v1/unsubscribe` with the sign-up token.
    /// Counts as confirmed ONLY for HTTP 200 with valid JSON `"ok": true`.
    fn send_unsubscribe(&self, token: &str) -> UnsubOutcome {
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
            return UnsubOutcome::Retry(None);
        };
        let json = response.json();
        if response.status == 200 {
            return if json
                .as_ref()
                .is_some_and(|v| v["ok"].as_bool() == Some(true))
            {
                UnsubOutcome::Confirmed
            } else {
                UnsubOutcome::Retry(None)
            };
        }
        if response.status == 429 || response.status >= 500 {
            return UnsubOutcome::Retry(parse_retry_after(response.header("retry-after")));
        }
        let error = json
            .as_ref()
            .and_then(|v| v["error"].as_str())
            .map(str::to_owned);
        match error.as_deref() {
            Some("invalid_token" | "invalid_body" | "unknown_project") => {
                UnsubOutcome::TokenRejected
            }
            Some("project_paused" | "rate_limited") => {
                UnsubOutcome::Retry(parse_retry_after(response.header("retry-after")))
            }
            _ => UnsubOutcome::Retry(None),
        }
    }

    /// Tries to send a saved `pending_unsubscribe`, honouring backoff, `Retry-After`, and the
    /// 30-day retry limit (still making one try after 30 days before giving up on `Retry`).
    /// If the user also asked to cancel a newer active sign-up, moves on to it once the old one ends.
    fn flush_unsubscribe(&mut self, force: bool) -> Option<Answer> {
        let answer = self.flush_one_unsubscribe(force)?;
        if self.pending_unsubscribe().is_none()
            && self.intents.waiting() == Some(Intent::Cancel)
            && self.unsubscribe_token().is_some()
        {
            return self.queue_and_flush_active_unsubscribe(force);
        }
        Some(answer)
    }

    fn flush_one_unsubscribe(&mut self, force: bool) -> Option<Answer> {
        let now = (self.clock)();
        let mut pending = self.pending_unsubscribe()?;
        if pending.first_at > now {
            pending.first_at = now;
        }
        if pending.next_at > now.saturating_add(UNSUB_MAX_DELAY) {
            pending.next_at = now;
        }
        let expired = now.saturating_sub(pending.first_at) >= UNSUB_MAX_AGE;
        if !force && !expired && now < pending.next_at {
            return None;
        }
        let keep_intent = self.intents.waiting() == Some(Intent::Cancel)
            && self.unsubscribe_token().is_some_and(|t| t != pending.token);
        match self.send_unsubscribe(&pending.token) {
            UnsubOutcome::Confirmed => {
                self.finish_confirmed_unsubscribe(&pending.token, keep_intent);
                Some(Answer::Cancelled)
            }
            UnsubOutcome::TokenRejected => {
                self.finish_rejected_unsubscribe(&pending.token, keep_intent);
                Some(Answer::CannotCancel)
            }
            UnsubOutcome::Retry(_) if expired => {
                self.finish_rejected_unsubscribe(&pending.token, keep_intent);
                Some(Answer::CannotCancel)
            }
            UnsubOutcome::Retry(retry_after) => {
                let seed = pending.first_at as u64 ^ (pending.token.len() as u64);
                let wait = retry_after.unwrap_or_else(|| backoff_delay(pending.attempts, seed));
                pending.attempts = pending.attempts.saturating_add(1);
                pending.next_at = now.saturating_add(wait);
                let mut meta = self.meta();
                meta.pending_unsubscribe = Some(pending);
                self.save_meta(&meta);
                Some(Answer::UnsubscribeQueued)
            }
        }
    }

    fn queue_and_flush_active_unsubscribe(&mut self, force: bool) -> Option<Answer> {
        let token = self.unsubscribe_token()?;
        let now = (self.clock)();
        let mut meta = self.meta();
        meta.pending_unsubscribe = Some(PendingUnsubscribe {
            token,
            email_tag: meta.token_tag.clone(),
            first_at: now,
            next_at: now,
            attempts: 0,
        });
        self.save_meta(&meta);
        self.flush_one_unsubscribe(force)
    }

    fn finish_confirmed_unsubscribe(&mut self, token: &str, keep_intent: bool) {
        let mut meta = self.meta();
        meta.pending_unsubscribe = None;
        let same_active = non_empty_token(&self.saved()).as_deref() == Some(token);
        if same_active {
            meta.token_tag = None;
        }
        self.save_meta(&meta);
        if same_active {
            self.edit(|saved| {
                saved["signup_token"] = Value::Null;
                saved["state"] = "not_asked".into();
                saved["challenge_pending"] = false.into();
            });
            self.client.prompt().later();
        }
        if !keep_intent {
            self.intents.done(&Intent::Cancel);
        }
    }

    fn finish_rejected_unsubscribe(&mut self, token: &str, keep_intent: bool) {
        let mut meta = self.meta();
        meta.pending_unsubscribe = None;
        let same_active = non_empty_token(&self.saved()).as_deref() == Some(token);
        if same_active {
            meta.token_tag = None;
        }
        self.save_meta(&meta);
        if same_active {
            // Keep the stage (Confirm / Subscribed) so the user isn't misled into thinking it ended.
            self.edit(|saved| {
                saved["signup_token"] = Value::Null;
            });
        }
        if !keep_intent {
            self.intents.done(&Intent::Cancel);
        }
    }

    /// Drops a sign-up that waits for a connection or for a check in the browser, and sends
    /// `POST /v1/unsubscribe` only when the active (non-queued, non-challenge) sign-up has a token.
    /// If the server cannot be reached, the pending unsubscribe and token stay saved for retry.
    fn cancel(&mut self) -> (Answer, bool) {
        if let Some(pending) = self.pending_unsubscribe() {
            let dropped_newer =
                self.has_queued_subscribe() || self.saved()["challenge_pending"] == true;
            if dropped_newer {
                self.edit(|saved| {
                    drop_queued(saved);
                    saved["challenge_pending"] = false.into();
                });
            }
            let active_is_other = self.unsubscribe_token().is_some_and(|t| t != pending.token);
            let answer = self
                .flush_unsubscribe(true)
                .unwrap_or(Answer::UnsubscribeQueued);
            let keep = self.pending_unsubscribe().is_some()
                || (active_is_other && self.unsubscribe_token().is_some());
            return (answer, keep);
        }
        let newer_attempt =
            self.has_queued_subscribe() || self.saved()["challenge_pending"] == true;
        if newer_attempt {
            self.edit(|saved| {
                drop_queued(saved);
                saved["challenge_pending"] = false.into();
            });
            if self.stage() == Stage::Off {
                // Whoever cancels has answered: don't bring the card back.
                self.client.prompt().later();
            }
            return (Answer::Cancelled, false);
        }
        if let Some(token) = self.unsubscribe_token() {
            let now = (self.clock)();
            let mut meta = self.meta();
            meta.pending_unsubscribe = Some(PendingUnsubscribe {
                token,
                email_tag: meta.token_tag.clone(),
                first_at: now,
                next_at: now,
                attempts: 0,
            });
            self.save_meta(&meta);
            let answer = self
                .flush_unsubscribe(true)
                .unwrap_or(Answer::UnsubscribeQueued);
            let keep = self.pending_unsubscribe().is_some();
            return (answer, keep);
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
        self.heal_future_clocks();
        let mut answer = None;
        match command {
            // What the user asked for goes first: a refresh would send a sign-up just cancelled.
            Command::Act | Command::Refresh { .. } if self.intents.waiting().is_some() => {
                if matches!(self.intents.waiting(), Some(Intent::Cancel))
                    && matches!(command, Command::Refresh { force: false })
                    && self.pending_unsubscribe().is_some()
                {
                    answer = self.flush_unsubscribe(false);
                } else {
                    let from_restart = matches!(command, Command::Refresh { .. });
                    answer = self.act(from_restart);
                }
            }
            Command::Act => {
                if self.pending_unsubscribe().is_some() {
                    answer = self.flush_unsubscribe(true);
                }
            }
            Command::Refresh { force: true } => {
                if self.pending_unsubscribe().is_some() {
                    answer = self.flush_unsubscribe(true);
                }
                if self.pending_unsubscribe().is_none() {
                    self.client.sync_force();
                }
            }
            Command::Refresh { force: false } if self.worth_a_refresh() => {
                if self.pending_unsubscribe().is_some() {
                    answer = self.flush_unsubscribe(false);
                }
                if self.pending_unsubscribe().is_none() {
                    self.client.sync();
                }
            }
            Command::Refresh { force: false } => {}
            Command::Shown => self.client.prompt().shown(),
            Command::Later => self.client.prompt().later(),
            Command::Never => self.client.prompt().never(),
        }
        self.update(answer)
    }

    fn next_wake(&self) -> Duration {
        let Some(pending) = self.pending_unsubscribe() else {
            return RETRY_TICK;
        };
        let now = (self.clock)();
        let wait = pending.next_at.saturating_sub(now);
        if wait <= 1 {
            Duration::from_secs(1)
        } else {
            Duration::from_secs(wait as u64).min(RETRY_TICK)
        }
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
        let has_token = non_empty_token(saved).is_some();
        saved["state"] = match saved["pre_subscribe_state"].take() {
            Value::Null if has_token => "pending".into(),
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
    let window = handle.clone();
    handle.update(move |state, _| state.newsletter.window = Some(window));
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
                let meta_path = path.with_file_name("newsletter-meta.json");
                let storage = PrivateFile::open(path);
                let meta = PrivateFile::open(meta_path);
                let http = bydel_client::UreqClient::with_timeout(HTTP_TIMEOUT);
                let desk = Desk::with_meta(
                    &url,
                    Arc::new(storage),
                    Arc::new(http),
                    shared,
                    Arc::new(meta),
                    Arc::new(now_unix),
                );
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
    if desk.intents.waiting() == Some(Intent::Cancel) || desk.pending_unsubscribe().is_some() {
        let update = desk.run(Command::Refresh { force: false });
        // Nobody pressed anything just now: Settings shows the next step, and no page opens.
        desk.check_page = None;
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
        let timeout = desk.next_wake();
        let command = match commands.recv_timeout(timeout) {
            Ok(command) => command,
            Err(RecvTimeoutError::Timeout)
                if stage == Stage::Queued
                    || desk.intents.waiting() == Some(Intent::Cancel)
                    || desk.pending_unsubscribe().is_some() =>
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
            let mut command = Command::new(opener[0]);
            intermux_common::env::apply_clean_env(&mut command);
            command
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

    pub fn open_page(&mut self, url: &str) {
        if !web_url(url) {
            self.status = Some((could_not_open(url), true));
            return;
        }
        #[cfg(test)]
        {
            self.newsletter.opened_urls.push(url.to_string());
            if self.newsletter.fail_open_url {
                self.status = Some((could_not_open(url), true));
            }
        }
        #[cfg(not(test))]
        {
            #[cfg(windows)]
            if crate::win::shell::open(Path::new(url)).is_err() {
                self.status = Some((could_not_open(url), true));
            }
            #[cfg(not(windows))]
            open_for(url, self.newsletter.window.clone());
        }
    }

    /// InterMux has shown what it does, and no sign-up is in progress.
    fn newsletter_ready(&self) -> bool {
        self.memory.opens >= FIRST_OPEN && self.memory.routed && self.newsletter.stage == Stage::Off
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
        self.status = Some((DISMISSED_STATUS.into(), false));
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
        let bg_cannot_cancel = !news.waiting() && update.answer == Some(Answer::CannotCancel);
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
        let flags_changed =
            news.has_token != update.has_token || news.unsubscribing != update.unsubscribing;
        news.may_ask = update.may_ask;
        news.sign_up_page = update.sign_up_page;
        news.has_token = update.has_token;
        news.unsubscribing = update.unsubscribing;
        let mut changed =
            before != update.stage || flags_changed || answer.is_some() || bg_cannot_cancel;
        match answer {
            Some(answer) => self.newsletter_answer(answer, before, now),
            None if bg_cannot_cancel => self.status = Some((CANNOT_CANCEL.into(), true)),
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
    fn newsletter_answer(&mut self, answer: Answer, before: Stage, now: Instant) {
        let news = &mut self.newsletter;
        news.sending = false;
        news.cancelling = false;
        let to = std::mem::take(&mut news.sent_to);
        let problem = matches!(answer, Answer::CannotCancel);
        let words = match (answer, news.stage) {
            (Answer::Refused(message), _) => {
                news.error = Some(message);
                return;
            }
            (Answer::Accepted, Stage::Queued) => SAVED_STEP.into(),
            (Answer::Accepted, Stage::Browser) => BROWSER_STEP.into(),
            (Answer::Accepted, Stage::Subscribed) => SUBSCRIBED.into(),
            (Answer::Accepted, _) => format!("{CONFIRM_STEP} we sent to {to}."),
            (Answer::Cancelled, _) if before == Stage::Subscribed => "You're unsubscribed.".into(),
            (Answer::Cancelled, _) => "Sign-up cancelled.".into(),
            (Answer::UnsubscribeQueued, _) => {
                "Saved. InterMux will unsubscribe you when it can reach the server.".into()
            }
            (Answer::CannotCancel, _) => CANNOT_CANCEL.into(),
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
        self.status = Some((words, problem));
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
        // The line about the step that is now behind the user must not stay beside the new state.
        let old_step = self.status.as_ref().is_some_and(|(line, _)| {
            line.starts_with(CONFIRM_STEP) || line == BROWSER_STEP || line == SAVED_STEP
        });
        if problem || old_step || self.status.is_none() {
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
    struct Reply {
        status: u16,
        headers: Vec<(String, String)>,
        body: String,
    }

    #[derive(Default)]
    struct Server {
        answers: Mutex<Vec<Reply>>,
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
            let reply = answers.remove(0);
            Ok(HttpResponse {
                status: reply.status,
                headers: reply.headers,
                body: Some(reply.body),
            })
        }
    }

    impl Server {
        fn say(&self, status: u16, body: Value) {
            self.say_raw(status, Vec::new(), body.to_string());
        }
        fn say_raw(&self, status: u16, headers: Vec<(String, String)>, body: impl Into<String>) {
            self.answers.lock().unwrap().push(Reply {
                status,
                headers,
                body: body.into(),
            });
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

    fn desk_full_version(
        version: &str,
        storage: &MemoryStorage,
        intents: &Arc<Intents>,
        meta: &MemoryStorage,
        clock: Arc<Mutex<i64>>,
    ) -> (Desk, Arc<Server>) {
        let server = Arc::new(Server::default());
        let clk = Arc::clone(&clock);
        let desk = Desk::with_version(
            PROJECT_URL,
            version,
            Arc::new(storage.clone()),
            server.clone(),
            Arc::clone(intents),
            Arc::new(meta.clone()),
            Arc::new(move || *clk.lock().unwrap()),
        );
        (desk, server)
    }

    fn desk_full(
        storage: &MemoryStorage,
        intents: &Arc<Intents>,
        meta: &MemoryStorage,
        clock: Arc<Mutex<i64>>,
    ) -> (Desk, Arc<Server>) {
        desk_full_version(crate::cli::VERSION, storage, intents, meta, clock)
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
    fn prerelease_versions_use_beta_channel() {
        assert_eq!(build_channel("3.0.0-beta.2.1"), BuildChannel::Beta);
        assert_eq!(build_channel("3.0.0-rc.1"), BuildChannel::Beta);
        assert_eq!(build_channel("3.0.0-alpha.1"), BuildChannel::Beta);
        assert_eq!(build_channel("3.0.0"), BuildChannel::Stable);
        assert_eq!(build_channel("3.0.0+build.1"), BuildChannel::Stable);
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
        // Until the desk says another offer is due, revisiting Routes does not show the card.
        state.status = None;
        state.change_page(Page::Settings);
        state.change_page(Page::Routes);
        assert!(!state.newsletter.card);
        // Once the reminder is due (3 days later), revisiting Routes shows the card again.
        state.newsletter.may_ask = true;
        state.change_page(Page::Settings);
        state.change_page(Page::Routes);
        assert!(state.newsletter.card);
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
            assert_eq!(sent.try_iter().count(), 0);

            dismiss(&mut state);
            assert!(state.updates.notice().is_none());
            state.change_page(Page::Settings);
            state.change_page(Page::Routes);
            assert!(state.newsletter.card, "appears once the notice is gone");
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
    fn a_finished_step_does_not_leave_its_line_behind() {
        let now = Instant::now();
        let (mut state, _sent) = useful();
        state.newsletter.card = true;
        state.newsletter.email.text = "you@example.com".into();
        state.newsletter_subscribe();
        state.newsletter_update(answered(Stage::Confirm, Answer::Accepted), now);
        assert_eq!(
            state.status.as_ref().unwrap().0,
            "Almost done. Confirm with the link we sent to you@example.com."
        );
        state.newsletter_update(moved(Stage::Subscribed), now);
        assert_eq!(state.status, Some((SUBSCRIBED.into(), false)));

        // A line about something else stays.
        state.newsletter_update(moved(Stage::Confirm), now);
        state.status = Some(("Firefox moved to Wi-Fi.".into(), false));
        state.newsletter_update(moved(Stage::Subscribed), now);
        assert_eq!(state.status.as_ref().unwrap().0, "Firefox moved to Wi-Fi.");

        // Saved while offline, then the server asks for its browser check.
        state.status = Some((SAVED_STEP.into(), false));
        state.newsletter_update(moved(Stage::Queued), now);
        state.newsletter_update(moved(Stage::Browser), now);
        assert_eq!(state.status, Some((BROWSER_STEP.into(), false)));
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
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let clock = Arc::new(Mutex::new(1_700_000_000));
        let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(
            200,
            json!({"ok": true, "next": "done", "signup_token": "tok-retry"}),
        );
        assert_eq!(act(&mut desk, &you()).stage, Stage::Subscribed);

        // First attempt offline: intent, pending_unsubscribe, and token stay saved.
        intents.save(&Intent::Cancel);
        let offline = desk.run(Command::Act);
        assert_eq!(
            (offline.stage, offline.answer, offline.unsubscribing),
            (Stage::Subscribed, Some(Answer::UnsubscribeQueued), true)
        );
        assert_eq!(intents.waiting(), Some(Intent::Cancel));
        let kept: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
        assert_eq!(kept["signup_token"], "tok-retry");

        // Before backoff elapses, a background refresh does not hammer the server.
        assert_eq!(
            desk.run(Command::Refresh { force: false }).answer,
            None,
            "respects backoff"
        );
        assert_eq!(server.paths(), ["/v1/subscribe", "/v1/unsubscribe"]);

        // Advance past first backoff (60s ± 15%): retry gets 500 -> still kept.
        *clock.lock().unwrap() += 120;
        server.say(500, json!({"ok": false, "error": "server_error"}));
        let retry500 = desk.run(Command::Refresh { force: false });
        assert_eq!(
            (retry500.stage, retry500.answer, retry500.unsubscribing),
            (Stage::Subscribed, Some(Answer::UnsubscribeQueued), true)
        );

        // After restart, unsubscribing is still visible; Retry-After is respected.
        let (mut next, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        assert!(next.update(None).unsubscribing);
        server.say_raw(
            429,
            vec![("Retry-After".into(), "300".into())],
            json!({"ok": false, "error": "rate_limited"}).to_string(),
        );
        let retry429 = next.run(Command::Act);
        assert_eq!(retry429.answer, Some(Answer::UnsubscribeQueued));
        let after_429 = next.pending_unsubscribe().unwrap();
        assert_eq!(after_429.next_at - *clock.lock().unwrap(), 300);

        // 503 project_paused counts as "later".
        *clock.lock().unwrap() += 300;
        server.say(503, json!({"ok": false, "error": "project_paused"}));
        let retry503 = next.run(Command::Refresh { force: false });
        assert_eq!(retry503.answer, Some(Answer::UnsubscribeQueued));
        assert!(next.pending_unsubscribe().is_some());

        // Server back: 200 {"ok": true} clears token, pending_unsubscribe, and intent.
        *clock.lock().unwrap() += UNSUB_MAX_DELAY;
        server.say(200, json!({"ok": true}));
        let done = next.run(Command::Refresh { force: false });
        assert_eq!(
            (done.stage, done.answer, done.unsubscribing),
            (Stage::Off, Some(Answer::Cancelled), false)
        );
        assert_eq!(intents.waiting(), None);
        let cleared: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
        assert!(cleared["signup_token"].is_null());
    }

    #[test]
    fn unsubscribe_only_succeeds_on_200_json_ok_true() {
        for (status, body) in [
            (200, "<html>captive portal</html>"),
            (200, r#"{"ok":false,"error":"nope"}"#),
            (200, r#"{"next":"done"}"#),
            (204, ""),
            (302, ""),
        ] {
            let storage = MemoryStorage::new();
            let meta = MemoryStorage::new();
            let intents = Arc::<Intents>::default();
            let clock = Arc::new(Mutex::new(1_700_000_000));
            let (mut desk, server) = desk_full(&storage, &intents, &meta, clock);
            server.say(
                200,
                json!({"ok": true, "next": "done", "signup_token": "tok-f1"}),
            );
            assert_eq!(act(&mut desk, &you()).stage, Stage::Subscribed);
            server.say_raw(status, Vec::new(), body);
            let update = act(&mut desk, &Intent::Cancel);
            assert_eq!(
                (update.stage, update.answer, update.unsubscribing),
                (Stage::Subscribed, Some(Answer::UnsubscribeQueued), true),
                "status={status} body={body}"
            );
            let saved: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
            assert_eq!(saved["signup_token"], "tok-f1");
            assert!(desk.pending_unsubscribe().is_some());
        }
    }

    #[test]
    fn unsubscribe_invalid_token_keeps_state_and_reports_cannot_cancel() {
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let clock = Arc::new(Mutex::new(1_700_000_000));
        let (mut desk, server) = desk_full(&storage, &intents, &meta, clock);
        server.say(
            200,
            json!({"ok": true, "next": "check_email", "signup_token": "tok-old"}),
        );
        assert_eq!(act(&mut desk, &you()).stage, Stage::Confirm);
        server.say(400, json!({"ok": false, "error": "invalid_token"}));
        let update = act(&mut desk, &Intent::Cancel);
        assert_eq!(
            (
                update.stage,
                update.answer,
                update.has_token,
                update.unsubscribing
            ),
            (Stage::Confirm, Some(Answer::CannotCancel), false, false)
        );
        assert_eq!(intents.waiting(), None);
        assert!(desk.pending_unsubscribe().is_none());
        let cleared: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
        assert!(cleared["signup_token"].is_null());

        let (mut state, _) = useful();
        state.newsletter_update(moved(Stage::Confirm), Instant::now());
        state.newsletter.cancelling = true;
        state.newsletter_update(
            answered(Stage::Confirm, Answer::CannotCancel),
            Instant::now(),
        );
        assert_eq!(state.status.unwrap().0, CANNOT_CANCEL);
    }

    #[test]
    fn cancelling_a_newer_attempt_never_sends_an_earlier_token() {
        // Case 1: browser check for B while A is in Confirm with token T_A.
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let clock = Arc::new(Mutex::new(1_700_000_000));
        let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(
            200,
            json!({"ok": true, "next": "check_email", "signup_token": "tok-a"}),
        );
        assert_eq!(act(&mut desk, &you()).stage, Stage::Confirm);
        server.say(
            403,
            json!({
                "ok": false,
                "error": "challenge_required",
                "challenge_url": format!("{PROJECT_URL}/subscribe")
            }),
        );
        let b = Intent::Subscribe {
            email: "b@example.com".into(),
            name: String::new(),
        };
        assert_eq!(act(&mut desk, &b).stage, Stage::Browser);
        let cancelled = act(&mut desk, &Intent::Cancel);
        assert_eq!(
            (cancelled.stage, cancelled.answer),
            (Stage::Confirm, Some(Answer::Cancelled))
        );
        assert!(
            !server.paths().iter().any(|p| p == "/v1/unsubscribe"),
            "must not unsubscribe A when cancelling B's browser check"
        );
        let saved: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
        assert_eq!(saved["signup_token"], "tok-a");

        // Case 2: B queued offline while A is Subscribed with token T_A.
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(
            200,
            json!({"ok": true, "next": "done", "signup_token": "tok-a"}),
        );
        assert_eq!(act(&mut desk, &you()).stage, Stage::Subscribed);
        assert_eq!(act(&mut desk, &b).stage, Stage::Queued);
        let cancelled = act(&mut desk, &Intent::Cancel);
        assert_eq!(
            (cancelled.stage, cancelled.answer),
            (Stage::Subscribed, Some(Answer::Cancelled))
        );
        assert!(!server.paths().iter().any(|p| p == "/v1/unsubscribe"));
        let saved: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
        assert_eq!(saved["signup_token"], "tok-a");
    }

    #[test]
    fn resubscribing_while_unsubscribe_waits_handles_same_and_different_addresses() {
        // Same address & same sign-up drops the waiting cancel.
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let clock = Arc::new(Mutex::new(1_700_000_000));
        let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(
            200,
            json!({"ok": true, "next": "done", "signup_token": "tok-same"}),
        );
        assert_eq!(act(&mut desk, &you()).stage, Stage::Subscribed);
        assert_eq!(
            act(&mut desk, &Intent::Cancel).answer,
            Some(Answer::UnsubscribeQueued)
        );
        assert!(desk.pending_unsubscribe().is_some());
        server.say(
            200,
            json!({"ok": true, "next": "done", "signup_token": "tok-same"}),
        );
        let resub = act(&mut desk, &you());
        assert_eq!(
            (resub.stage, resub.unsubscribing),
            (Stage::Subscribed, false)
        );
        assert!(desk.pending_unsubscribe().is_none());
        let sub_body: Value = serde_json::from_str(
            server
                .asked
                .lock()
                .unwrap()
                .last()
                .unwrap()
                .body
                .as_deref()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(sub_body["signup_token"], "tok-same");

        // Different address while server stays down: strips old token from active slot, keeps
        // pending_unsubscribe for A, and never sends A's token with B.
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(
            200,
            json!({"ok": true, "next": "done", "signup_token": "tok-old-a"}),
        );
        assert_eq!(act(&mut desk, &you()).stage, Stage::Subscribed);
        assert_eq!(
            act(&mut desk, &Intent::Cancel).answer,
            Some(Answer::UnsubscribeQueued)
        );
        let b = Intent::Subscribe {
            email: "other@example.com".into(),
            name: String::new(),
        };
        server.say(503, json!({"ok": false, "error": "project_paused"}));
        server.say(
            200,
            json!({"ok": true, "next": "check_email", "signup_token": "tok-new-b"}),
        );
        let b_res = act(&mut desk, &b);
        assert_eq!(
            (b_res.stage, b_res.unsubscribing, b_res.has_token),
            (Stage::Confirm, false, true)
        );
        assert!(desk.pending_unsubscribe().is_some());
        let asked = server.asked.lock().unwrap();
        assert!(
            asked[2].url.ends_with("/v1/unsubscribe"),
            "old cancel runs first"
        );
        assert!(asked[3].url.ends_with("/v1/subscribe"));
        let b_body: Value = serde_json::from_str(asked[3].body.as_deref().unwrap()).unwrap();
        assert!(b_body.get("signup_token").is_none() || b_body["signup_token"].is_null());
        drop(asked);

        // Finishing A's unsubscribe later must NOT wipe B's token or state.
        *clock.lock().unwrap() += UNSUB_MAX_DELAY;
        server.say(200, json!({"ok": true}));
        let done = desk.run(Command::Refresh { force: false });
        assert_eq!((done.stage, done.unsubscribing), (Stage::Confirm, false));
        let saved: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
        assert_eq!(saved["signup_token"], "tok-new-b");
    }

    #[test]
    fn r1_expired_cancel_still_tries_once_before_giving_up() {
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let clock = Arc::new(Mutex::new(1_700_000_000));
        let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(
            200,
            json!({"ok": true, "next": "done", "signup_token": "tok-old-ok"}),
        );
        assert_eq!(act(&mut desk, &you()).stage, Stage::Subscribed);
        assert_eq!(
            act(&mut desk, &Intent::Cancel).answer,
            Some(Answer::UnsubscribeQueued)
        );
        // 31 days later, server answers 200 {"ok": true}: cancel succeeds instead of giving up.
        *clock.lock().unwrap() += UNSUB_MAX_AGE + 86_400;
        server.say(200, json!({"ok": true}));
        let res = desk.run(Command::Refresh { force: false });
        assert_eq!(
            (res.stage, res.answer, res.unsubscribing),
            (Stage::Off, Some(Answer::Cancelled), false)
        );
        assert!(desk.pending_unsubscribe().is_none());
    }

    #[test]
    fn r2_background_cannot_cancel_is_shown_as_problem() {
        let (mut state, _) = useful();
        state.newsletter_update(moved(Stage::Subscribed), Instant::now());
        state.newsletter.unsubscribing = true;
        let changed = state.newsletter_update(
            Update {
                stage: Stage::Subscribed,
                answer: Some(Answer::CannotCancel),
                has_token: false,
                unsubscribing: false,
                ..Update::default()
            },
            Instant::now(),
        );
        assert!(changed);
        assert_eq!(state.status, Some((CANNOT_CANCEL.into(), true)));
        assert!(!state.newsletter.unsubscribing);
    }

    #[test]
    fn r3_cancel_with_pending_a_and_active_b_cancels_both_and_shows_b_actions() {
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let clock = Arc::new(Mutex::new(1_700_000_000));
        let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(
            200,
            json!({"ok": true, "next": "done", "signup_token": "tok-a"}),
        );
        assert_eq!(act(&mut desk, &you()).stage, Stage::Subscribed);
        assert_eq!(
            act(&mut desk, &Intent::Cancel).answer,
            Some(Answer::UnsubscribeQueued)
        );
        let b = Intent::Subscribe {
            email: "b@example.com".into(),
            name: String::new(),
        };
        server.say(503, json!({"ok": false, "error": "project_paused"}));
        server.say(
            200,
            json!({"ok": true, "next": "done", "signup_token": "tok-b"}),
        );
        let b_res = act(&mut desk, &b);
        // Screen must describe B (active), not A: unsubscribing=false, has_token=true.
        assert_eq!(
            (b_res.stage, b_res.unsubscribing, b_res.has_token),
            (Stage::Subscribed, false, true)
        );
        // Pressing Cancel while A is still offline keeps Intent::Cancel so B follows.
        server.say(503, json!({"ok": false, "error": "project_paused"}));
        let c1 = act(&mut desk, &Intent::Cancel);
        assert_eq!(c1.answer, Some(Answer::UnsubscribeQueued));
        assert_eq!(intents.waiting(), Some(Intent::Cancel));
        // Server comes back: A confirms, then B is immediately unsubscribed too.
        *clock.lock().unwrap() += UNSUB_MAX_DELAY;
        server.say(200, json!({"ok": true}));
        server.say(200, json!({"ok": true}));
        let c2 = desk.run(Command::Refresh { force: false });
        assert_eq!(
            (c2.stage, c2.answer, c2.unsubscribing),
            (Stage::Off, Some(Answer::Cancelled), false)
        );
        assert!(desk.pending_unsubscribe().is_none());
        assert_eq!(intents.waiting(), None);
        let asked = server.asked.lock().unwrap();
        let unsubs: Vec<String> = asked
            .iter()
            .filter(|r| r.url.ends_with("/v1/unsubscribe"))
            .map(|r| {
                serde_json::from_str::<Value>(r.body.as_deref().unwrap()).unwrap()["signup_token"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(unsubs, ["tok-a", "tok-a", "tok-a", "tok-a", "tok-b"]);
    }

    #[test]
    fn r4_cancel_a_offline_queue_b_cancel_b_ends_off_when_a_confirms() {
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let clock = Arc::new(Mutex::new(1_700_000_000));
        let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(
            200,
            json!({"ok": true, "next": "done", "signup_token": "tok-a"}),
        );
        assert_eq!(act(&mut desk, &you()).stage, Stage::Subscribed);
        assert_eq!(
            act(&mut desk, &Intent::Cancel).answer,
            Some(Answer::UnsubscribeQueued)
        );
        // Queue B offline (A fails with no reply -> stripped from active slot + state reset).
        let b = Intent::Subscribe {
            email: "b@example.com".into(),
            name: String::new(),
        };
        assert_eq!(act(&mut desk, &b).stage, Stage::Queued);
        // Cancel B while still offline: A stays pending, state is Off (not Subscribed).
        let cb = act(&mut desk, &Intent::Cancel);
        assert_eq!(
            (cb.stage, cb.answer),
            (Stage::Off, Some(Answer::UnsubscribeQueued))
        );
        // Server comes back and confirms A: final stage must stay Off.
        *clock.lock().unwrap() += UNSUB_MAX_DELAY;
        server.say(200, json!({"ok": true}));
        let done = desk.run(Command::Refresh { force: false });
        assert_eq!(
            (done.stage, done.answer, done.unsubscribing),
            (Stage::Off, Some(Answer::Cancelled), false)
        );
    }

    #[test]
    fn r6_serve_first_branch_never_opens_browser_later() {
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let clock = Arc::new(Mutex::new(1_700_000_000));
        let (mut desk, server) = desk_full(&storage, &intents, &meta, clock);
        server.say(
            200,
            json!({"ok": true, "next": "done", "signup_token": "tok-a"}),
        );
        assert_eq!(act(&mut desk, &you()).stage, Stage::Subscribed);
        assert_eq!(
            act(&mut desk, &Intent::Cancel).answer,
            Some(Answer::UnsubscribeQueued)
        );
        // Pending unsubscribe exists AND a saved Subscribe waits; server returns challenge.
        intents.save(&Intent::Subscribe {
            email: "b@example.com".into(),
            name: String::new(),
        });
        server.say(
            403,
            json!({
                "ok": false,
                "error": "challenge_required",
                "challenge_url": format!("{PROJECT_URL}/subscribe")
            }),
        );
        let (tx, commands) = mpsc::channel();
        let (_stop, stopped) = mpsc::channel();
        tx.send(Command::Later).unwrap();
        drop(tx);
        let opened = Mutex::new(Vec::new());
        serve(
            desk,
            &commands,
            &stopped,
            |_| {},
            |u| opened.lock().unwrap().push(u.to_owned()),
        );
        assert!(opened.into_inner().unwrap().is_empty());
    }

    #[test]
    fn unsubscribe_stops_after_30_days_with_cannot_cancel() {
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let clock = Arc::new(Mutex::new(1_700_000_000));
        let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(
            200,
            json!({"ok": true, "next": "done", "signup_token": "tok-30d"}),
        );
        assert_eq!(act(&mut desk, &you()).stage, Stage::Subscribed);
        assert_eq!(
            act(&mut desk, &Intent::Cancel).answer,
            Some(Answer::UnsubscribeQueued)
        );
        *clock.lock().unwrap() += UNSUB_MAX_AGE;
        let expired = desk.run(Command::Refresh { force: false });
        assert_eq!(
            (
                expired.stage,
                expired.answer,
                expired.has_token,
                expired.unsubscribing
            ),
            (Stage::Subscribed, Some(Answer::CannotCancel), false, false)
        );
        assert!(desk.pending_unsubscribe().is_none());
        let saved: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
        assert!(saved["signup_token"].is_null());
    }

    #[test]
    fn first_signup_behind_captive_portal_is_queued() {
        for (status, body) in [
            (200, "<html>Login required</html>"),
            (200, r#"{"ok":true}"#),
            (403, "<html>Blocked</html>"),
            (204, ""),
            (302, ""),
        ] {
            let (mut desk, server) = desk_on(&MemoryStorage::new());
            server.say_raw(status, Vec::new(), body);
            let update = subscribe(&mut desk);
            assert_eq!(
                (update.stage, update.answer),
                (Stage::Queued, Some(Answer::Accepted)),
                "status={status} body={body}"
            );
        }
    }

    #[test]
    fn clock_jump_backwards_does_not_stall_queues() {
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let now = 1_700_000_000i64;
        let clock = Arc::new(Mutex::new(now));
        storage.set(
            &json!({
                "schema_version": 1,
                "install_id": "11111111-1111-4111-8111-111111111111",
                "state": "subscribed",
                "signup_token": "tok-clk",
                "last_sync_at": format_iso_unix(now + 10 * 86_400),
                "queue": [{"id": "1", "kind": "subscribe", "next_retry_at": format_iso_unix(now + 10 * 86_400), "attempts": 1, "payload": {}}]
            })
            .to_string(),
        );
        meta.set(
            &serde_json::to_string(&Meta {
                token_tag: None,
                pending_unsubscribe: Some(PendingUnsubscribe {
                    token: "tok-clk".into(),
                    email_tag: None,
                    first_at: now + 5 * 86_400,
                    next_at: now + 10 * 86_400,
                    attempts: 2,
                }),
                signed_up_once: false,
            })
            .unwrap(),
        );
        let (mut desk, server) = desk_full(&storage, &intents, &meta, clock);
        let healed_meta = desk.pending_unsubscribe().unwrap();
        assert!(healed_meta.first_at <= now && healed_meta.next_at <= now);
        let saved: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
        assert!(parse_iso_unix(saved["last_sync_at"].as_str().unwrap()).unwrap() <= now);
        assert!(
            parse_iso_unix(saved["queue"][0]["next_retry_at"].as_str().unwrap()).unwrap() <= now
        );
        server.say(200, json!({"ok": true}));
        let res = desk.run(Command::Refresh { force: false });
        assert_eq!(res.answer, Some(Answer::Cancelled));
    }

    #[test]
    fn backoff_doubles_to_24h_with_spread_and_sha256_matches_vector() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let d0 = backoff_delay(0, 123);
        let d1 = backoff_delay(1, 123);
        let d20 = backoff_delay(20, 123);
        assert!((UNSUB_MIN_DELAY..=UNSUB_MAX_DELAY).contains(&d0));
        assert!((100..=140).contains(&d1));
        assert!(((UNSUB_MAX_DELAY * 85) / 100..=UNSUB_MAX_DELAY).contains(&d20));
        assert_eq!(parse_retry_after(Some("5")), Some(UNSUB_MIN_DELAY));
        assert_eq!(parse_retry_after(Some("999999")), Some(UNSUB_MAX_DELAY));
        assert_eq!(parse_retry_after(Some("not-a-number")), None);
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
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("newsletter.json");
        let meta_path = dir.join("newsletter-meta.json");
        let url = std::env::var(URL_OVERRIDE).expect("the server to test against");
        let desk_at = |target: &str| {
            Desk::with_meta(
                target,
                Arc::new(PrivateFile::open(path.clone())),
                Arc::new(bydel_client::UreqClient::with_timeout(HTTP_TIMEOUT)),
                Arc::new(Intents(PrivateFile::open(
                    dir.join("newsletter-intent.json"),
                ))),
                Arc::new(PrivateFile::open(meta_path.clone())),
                Arc::new(now_unix),
            )
        };
        let mut first = desk_at(&url);
        assert!(first.run(Command::Refresh { force: false }).may_ask);

        // Wrong address refused by server.
        let bad = act(
            &mut first,
            &Intent::Subscribe {
                email: "not-an-email".into(),
                name: String::new(),
            },
        );
        assert_eq!(bad.stage, Stage::Off);
        assert!(matches!(bad.answer, Some(Answer::Refused(_))));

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
        let mut restarted = desk_at(&url);
        assert_eq!(restarted.update(None).stage, Stage::Confirm);
        assert!(restarted.update(None).has_token);
        assert_eq!(
            restarted.run(Command::Refresh { force: true }).stage,
            Stage::Confirm
        );

        // Server down during cancel -> unsubscribing stays visible after restart -> server back.
        let mut down = desk_at("http://127.0.0.1:1/p/intermux");
        let queued = act(&mut down, &Intent::Cancel);
        assert_eq!(
            (queued.stage, queued.answer, queued.unsubscribing),
            (Stage::Confirm, Some(Answer::UnsubscribeQueued), true)
        );
        let mut reopened = desk_at(&url);
        assert_eq!(reopened.update(None).stage, Stage::Confirm);
        assert!(reopened.update(None).unsubscribing);
        // Retry now (force) against the live server clears token and completes cancel.
        let ended = act(&mut reopened, &Intent::Cancel);
        assert_eq!(
            (ended.stage, ended.answer, ended.unsubscribing),
            (Stage::Off, Some(Answer::Cancelled), false)
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    #[ignore = "uses a temporary localhost captive-portal HTTP server"]
    fn live_captive_portal_queues_subscribe_and_keeps_unsubscribe() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let portal = thread::spawn(move || {
            for _ in 0..2 {
                let (mut stream, _) = listener.accept().unwrap();
                let mut buf = [0u8; 4096];
                let _ = stream.read(&mut buf);
                let body = "<html><body>Sign in to Wi-Fi</body></html>";
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });
        let portal_url = format!("http://{addr}/p/intermux");
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let make = || {
            Desk::with_meta(
                &portal_url,
                Arc::new(storage.clone()),
                Arc::new(bydel_client::UreqClient::with_timeout(Duration::from_secs(
                    5,
                ))),
                Arc::clone(&intents),
                Arc::new(meta.clone()),
                Arc::new(now_unix),
            )
        };
        let mut desk = make();
        let sub = act(&mut desk, &you());
        assert_eq!(
            (sub.stage, sub.answer),
            (Stage::Queued, Some(Answer::Accepted))
        );

        // Captive portal on unsubscribe keeps token and marks unsubscribing.
        storage.set(
            &json!({
                "schema_version": 1,
                "install_id": "11111111-1111-4111-8111-111111111111",
                "state": "subscribed",
                "signup_token": "tok-portal"
            })
            .to_string(),
        );
        let mut desk2 = make();
        let unsub = act(&mut desk2, &Intent::Cancel);
        assert_eq!(
            (unsub.stage, unsub.answer, unsub.unsubscribing),
            (Stage::Subscribed, Some(Answer::UnsubscribeQueued), true)
        );
        let saved: Value = serde_json::from_str(&storage.snapshot().unwrap()).unwrap();
        assert_eq!(saved["signup_token"], "tok-portal");
        portal.join().unwrap();
    }

    #[test]
    fn cancelling_from_subscribed_says_unsubscribed() {
        let mut state = State::default();
        let (tx, _rx) = mpsc::channel();
        state.newsletter_attach(tx);
        state.newsletter.stage = Stage::Subscribed;
        state.newsletter_cancel();
        state.newsletter_update(
            Update {
                stage: Stage::Off,
                answer: Some(Answer::Cancelled),
                ..Update::default()
            },
            Instant::now(),
        );
        assert_eq!(state.status, Some(("You're unsubscribed.".into(), false)));

        state.status = None;
        state.newsletter.stage = Stage::Confirm;
        state.newsletter_cancel();
        state.newsletter_update(
            Update {
                stage: Stage::Off,
                answer: Some(Answer::Cancelled),
                ..Update::default()
            },
            Instant::now(),
        );
        assert_eq!(state.status, Some(("Sign-up cancelled.".into(), false)));
    }

    #[test]
    fn ask_flow_1_later_reminds_once_after_three_days_then_never() {
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let t0 = 1_700_000_000i64;
        let clock = Arc::new(Mutex::new(t0));
        let open = || {
            json!({
                "ok": true,
                "project": {"public_signup": true},
                "prompt_policy": {"first_ask_after_days": 0, "reask_after_days": 30, "max_asks": 2}
            })
        };

        let (mut desk, server) =
            desk_full_version("3.0.0", &storage, &intents, &meta, Arc::clone(&clock));
        server.say(200, open());
        assert!(desk.run(Command::Refresh { force: false }).may_ask);
        desk.run(Command::Shown);
        assert!(!desk.run(Command::Later).may_ask);

        // Clock set backwards must neither crash nor show the card early.
        *clock.lock().unwrap() = t0 - 10 * 86_400;
        let (mut back, server) =
            desk_full_version("3.0.0", &storage, &intents, &meta, Arc::clone(&clock));
        assert!(!back.update(None).may_ask);
        assert!(!back.run(Command::Refresh { force: false }).may_ask);
        assert!(server.paths().is_empty());

        // 2 days 23 hours later: no card and no request.
        *clock.lock().unwrap() = t0 + 2 * 86_400 + 23 * 3600;
        let (mut early, server) =
            desk_full_version("3.0.0", &storage, &intents, &meta, Arc::clone(&clock));
        assert!(!early.update(None).may_ask);
        assert!(!early.run(Command::Refresh { force: false }).may_ask);
        assert!(server.paths().is_empty());

        // 3 days later: reminder card appears (even though server policy says 30 days).
        *clock.lock().unwrap() = t0 + REMIND_AFTER;
        let (mut due, _server) =
            desk_full_version("3.0.0", &storage, &intents, &meta, Arc::clone(&clock));
        assert!(due.update(None).may_ask);
        due.run(Command::Shown);
        assert!(!due.run(Command::Later).may_ask);

        // 1 year later, both on 3.0.0 and on a new version 3.1.0: never again, no request.
        *clock.lock().unwrap() = t0 + 365 * 86_400;
        for version in ["3.0.0", "3.1.0"] {
            let (mut later_desk, server) =
                desk_full_version(version, &storage, &intents, &meta, Arc::clone(&clock));
            assert!(!later_desk.update(None).may_ask, "{version}");
            assert!(
                !later_desk.run(Command::Refresh { force: false }).may_ask,
                "{version}"
            );
            assert!(server.paths().is_empty(), "{version}");
        }
    }

    #[test]
    fn ask_flow_2_card_left_open_on_close_counts_as_later_then_never() {
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let t0 = 1_700_000_000i64;
        let clock = Arc::new(Mutex::new(t0));
        let open = || json!({"ok": true, "project": {"public_signup": true}});

        // First card shown, then closed without answering.
        let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(200, open());
        assert!(desk.run(Command::Refresh { force: false }).may_ask);
        desk.run(Command::Shown);
        drop(desk);

        // Restart records it as Maybe later; 2d 23h later: no card, no request.
        let (mut restarted, _) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        assert_eq!(restarted.client.state(), PromptState::Later);
        assert!(!restarted.update(None).may_ask);
        *clock.lock().unwrap() = t0 + 2 * 86_400 + 23 * 3600;
        let (mut early, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        assert!(!early.run(Command::Refresh { force: false }).may_ask);
        assert!(server.paths().is_empty());

        // 3 days later: second card appears, left open and closed without answering.
        *clock.lock().unwrap() = t0 + REMIND_AFTER;
        let (mut second, _) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        assert!(second.update(None).may_ask);
        second.run(Command::Shown);
        drop(second);

        // Never again after the second card was left open (check at +3d and +1y).
        for advance in [REMIND_AFTER, 365 * 86_400] {
            *clock.lock().unwrap() = t0 + REMIND_AFTER + advance;
            let (mut after, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
            assert!(!after.update(None).may_ask);
            assert!(!after.run(Command::Refresh { force: false }).may_ask);
            assert!(server.paths().is_empty());
        }
    }

    #[test]
    fn ask_flow_3_dont_ask_again_at_first_and_second_card_is_final() {
        let open = || json!({"ok": true, "project": {"public_signup": true}});

        // Case A: "Don't ask again" at the first card.
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let t0 = 1_700_000_000i64;
        let clock = Arc::new(Mutex::new(t0));
        let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(200, open());
        assert!(desk.run(Command::Refresh { force: false }).may_ask);
        desk.run(Command::Shown);
        assert!(!desk.run(Command::Never).may_ask);
        *clock.lock().unwrap() = t0 + 365 * 86_400;
        let (mut after, server) =
            desk_full_version("3.1.0", &storage, &intents, &meta, Arc::clone(&clock));
        assert!(!after.update(None).may_ask);
        assert!(!after.run(Command::Refresh { force: false }).may_ask);
        assert!(server.paths().is_empty());

        // Case B: "Don't ask again" at the second card.
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let clock = Arc::new(Mutex::new(t0));
        let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(200, open());
        assert!(desk.run(Command::Refresh { force: false }).may_ask);
        desk.run(Command::Shown);
        desk.run(Command::Later);
        *clock.lock().unwrap() = t0 + REMIND_AFTER;
        let (mut second, _) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        assert!(second.update(None).may_ask);
        second.run(Command::Shown);
        assert!(!second.run(Command::Never).may_ask);
        *clock.lock().unwrap() = t0 + 365 * 86_400;
        let (mut after, server) =
            desk_full_version("3.1.0", &storage, &intents, &meta, Arc::clone(&clock));
        assert!(!after.update(None).may_ask);
        assert!(!after.run(Command::Refresh { force: false }).may_ask);
        assert!(server.paths().is_empty());
    }

    #[test]
    fn ask_flow_4_subscribe_from_card_or_settings_never_asks_again() {
        let open = || json!({"ok": true, "project": {"public_signup": true}});

        for from_card in [true, false] {
            for ending in [
                "confirmed",
                "cancelled",
                "unsubscribed",
                "expired",
                "later_refused",
            ] {
                let storage = MemoryStorage::new();
                let meta = MemoryStorage::new();
                let intents = Arc::<Intents>::default();
                let t0 = 1_700_000_000i64;
                let clock = Arc::new(Mutex::new(t0));
                let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
                if from_card {
                    server.say(200, open());
                    assert!(desk.run(Command::Refresh { force: false }).may_ask);
                    desk.run(Command::Shown);
                }

                match ending {
                    "confirmed" => {
                        server.say(
                            200,
                            json!({"ok": true, "next": "done", "signup_token": "t1"}),
                        );
                        assert_eq!(subscribe(&mut desk).stage, Stage::Subscribed);
                    }
                    "cancelled" => {
                        server.say(
                            200,
                            json!({"ok": true, "next": "check_email", "signup_token": "t2"}),
                        );
                        assert_eq!(subscribe(&mut desk).stage, Stage::Confirm);
                        server.say(200, json!({"ok": true}));
                        assert_eq!(act(&mut desk, &Intent::Cancel).stage, Stage::Off);
                    }
                    "unsubscribed" => {
                        server.say(
                            200,
                            json!({"ok": true, "next": "done", "signup_token": "t3"}),
                        );
                        assert_eq!(subscribe(&mut desk).stage, Stage::Subscribed);
                        server.say(200, json!({"ok": true}));
                        assert_eq!(act(&mut desk, &Intent::Cancel).stage, Stage::Off);
                    }
                    "expired" => {
                        server.say(
                            200,
                            json!({"ok": true, "next": "check_email", "signup_token": "t4"}),
                        );
                        assert_eq!(subscribe(&mut desk).stage, Stage::Confirm);
                        server.say(200, open());
                        server.say(200, json!({"ok": true, "state": "not_asked"}));
                        assert_eq!(desk.run(Command::Refresh { force: true }).stage, Stage::Off);
                    }
                    "later_refused" => {
                        // Queued offline first, then refused on a later sync.
                        assert_eq!(subscribe(&mut desk).stage, Stage::Queued);
                        server.say(400, json!({"ok": false, "error": "disposable_email"}));
                        server.say(200, open());
                        assert_eq!(desk.run(Command::Refresh { force: true }).stage, Stage::Off);
                    }
                    _ => unreachable!(),
                }

                // Never a card again across restarts and 1 year later.
                *clock.lock().unwrap() = t0 + 365 * 86_400;
                let (mut after, server) =
                    desk_full_version("3.1.0", &storage, &intents, &meta, Arc::clone(&clock));
                assert!(
                    !after.update(None).may_ask,
                    "from_card={from_card} ending={ending}"
                );
                if ending != "confirmed" {
                    assert!(
                        !after.run(Command::Refresh { force: false }).may_ask,
                        "from_card={from_card} ending={ending}"
                    );
                    assert!(
                        server.paths().is_empty(),
                        "from_card={from_card} ending={ending}: {:?}",
                        server.paths()
                    );
                }
            }
        }

        // Immediate refusal in the open form does NOT count as signed_up_once.
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let clock = Arc::new(Mutex::new(1_700_000_000i64));
        let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(200, open());
        assert!(desk.run(Command::Refresh { force: false }).may_ask);
        server.say(400, json!({"ok": false, "error": "invalid_email"}));
        let refused = subscribe(&mut desk);
        assert!(matches!(refused.answer, Some(Answer::Refused(_))));
        assert!(!desk.meta().signed_up_once);
        assert!(refused.may_ask);
    }

    #[test]
    fn ask_flow_5_signup_closed_at_reminder_waits_until_open() {
        let storage = MemoryStorage::new();
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();
        let t0 = 1_700_000_000i64;
        let clock = Arc::new(Mutex::new(t0));
        let open = || json!({"ok": true, "project": {"public_signup": true}});
        let closed = || json!({"ok": true, "project": {"public_signup": false}});

        let (mut desk, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(200, open());
        assert!(desk.run(Command::Refresh { force: false }).may_ask);
        desk.run(Command::Shown);
        desk.run(Command::Later);

        // At 3 days, sign-up is closed on the server: no card.
        *clock.lock().unwrap() = t0 + REMIND_AFTER;
        let (mut at_3d, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(200, closed());
        assert!(!at_3d.run(Command::Refresh { force: false }).may_ask);
        assert_eq!(server.paths(), ["/v1/config"]);

        // Next day, sign-up opens again: reminder card comes.
        *clock.lock().unwrap() = t0 + REMIND_AFTER + 86_400;
        let (mut at_4d, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        server.say(200, open());
        assert!(at_4d.run(Command::Refresh { force: false }).may_ask);
        assert_eq!(server.paths(), ["/v1/config"]);

        // Server max_asks == 0 and first_ask_after_days are still respected.
        let mut cfg = ProjectConfig::default();
        cfg.prompt_policy.max_asks = 0;
        assert!(!may_offer(
            PromptState::NotAsked,
            0,
            Some(t0),
            None,
            false,
            Some(&cfg),
            t0
        ));
        cfg.prompt_policy.max_asks = 2;
        cfg.prompt_policy.first_ask_after_days = 7;
        assert!(!may_offer(
            PromptState::NotAsked,
            0,
            Some(t0),
            None,
            false,
            Some(&cfg),
            t0 + 6 * 86_400
        ));
        assert!(may_offer(
            PromptState::NotAsked,
            0,
            Some(t0),
            None,
            false,
            Some(&cfg),
            t0 + 7 * 86_400
        ));
    }

    #[test]
    fn ask_flow_6_old_300_ui_json_and_later_state_reminds_after_three_days() {
        // Old ui.json holding newsletter_asked: "3.0" loads cleanly and does not block the reminder.
        let dir = crate::private_file::tests::folder("old-ui-json");
        std::fs::create_dir_all(&dir).unwrap();
        let ui_path = dir.join("ui.json");
        std::fs::write(
            &ui_path,
            br#"{"opens": 5, "routed": true, "newsletter_asked": "3.0"}"#,
        )
        .unwrap();
        let memory = crate::ui::memory::load(&ui_path);
        assert_eq!(memory.opens, 5);
        assert!(memory.routed);
        let _ = std::fs::remove_dir_all(&dir);

        // Saved Bydel state from 3.0.0: state=later, ask_count=1, deferred_at=t0.
        let t0 = 1_700_000_000i64;
        let storage = MemoryStorage::new();
        storage.set(
            &json!({
                "schema_version": 1,
                "install_id": "11111111-1111-4111-8111-111111111111",
                "state": "later",
                "ask_count": 1,
                "first_seen_at": format_iso_unix(t0 - 86_400),
                "deferred_at": format_iso_unix(t0),
                "last_sync_at": format_iso_unix(t0),
                "config": {
                    "api_version": 1,
                    "project": {"public_signup": true},
                    "prompt_policy": {"first_ask_after_days": 0, "reask_after_days": 30, "max_asks": 2}
                }
            })
            .to_string(),
        );
        let meta = MemoryStorage::new();
        let intents = Arc::<Intents>::default();

        // 2d 23h after deferred_at: no card and no request.
        let clock = Arc::new(Mutex::new(t0 + 2 * 86_400 + 23 * 3600));
        let (mut early, server) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        assert!(!early.update(None).may_ask);
        assert!(!early.run(Command::Refresh { force: false }).may_ask);
        assert!(server.paths().is_empty());

        // 3d after deferred_at: reminder is ready.
        *clock.lock().unwrap() = t0 + REMIND_AFTER;
        let (mut due, _) = desk_full(&storage, &intents, &meta, Arc::clone(&clock));
        assert!(due.update(None).may_ask);
    }

    #[test]
    fn ask_flow_7_build_channel_in_subscribe_body_from_card_and_settings() {
        for (version, expected) in [
            ("3.0.0-beta.2", "beta"),
            ("3.0.0-rc.1", "beta"),
            ("3.0.0-alpha.1", "beta"),
            ("3.0.0", "stable"),
        ] {
            for from_card in [true, false] {
                let storage = MemoryStorage::new();
                let meta = MemoryStorage::new();
                let intents = Arc::<Intents>::default();
                let clock = Arc::new(Mutex::new(1_700_000_000i64));
                let (mut desk, server) =
                    desk_full_version(version, &storage, &intents, &meta, clock);
                if from_card {
                    server.say(200, json!({"ok": true, "project": {"public_signup": true}}));
                    assert!(desk.run(Command::Refresh { force: false }).may_ask);
                    desk.run(Command::Shown);
                }
                server.say(200, json!({"ok": true, "next": "check_email"}));
                assert_eq!(subscribe(&mut desk).stage, Stage::Confirm);
                let asked = server.asked.lock().unwrap();
                let sub_req = asked
                    .iter()
                    .find(|r| r.url.ends_with("/v1/subscribe"))
                    .expect("subscribe request");
                let body: Value = serde_json::from_str(sub_req.body.as_deref().unwrap()).unwrap();
                assert_eq!(
                    body["build_channel"], expected,
                    "version={version} from_card={from_card}"
                );
            }
        }
    }

    #[test]
    fn ask_flow_8_status_line_text_after_all_three_dismissals() {
        let expected = Some(("You can subscribe any time in Settings.".into(), false));

        // B: first "Maybe later"
        let (mut state, _sent) = useful();
        state.newsletter_snapshot(Instant::now());
        assert!(state.newsletter.card);
        state.newsletter_later();
        assert_eq!(state.status, expected);

        // C: second "Maybe later"
        state.status = None;
        state.newsletter.may_ask = true;
        state.change_page(Page::Settings);
        state.change_page(Page::Routes);
        assert!(state.newsletter.card);
        state.newsletter_later();
        assert_eq!(state.status, expected);

        // D: "Don't ask again"
        let (mut state, _sent) = useful();
        state.newsletter_snapshot(Instant::now());
        assert!(state.newsletter.card);
        state.newsletter_never();
        assert_eq!(state.status, expected);
    }
}

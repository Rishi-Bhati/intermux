//! Update notices: is a newer InterMux published, and how does this copy get it?
//!
//! The window reads one public file on GitHub, compares versions and says so. It never downloads or
//! installs anything. The file comes from the network, so it is treated as hostile: a size and time
//! limit, a strict parse, and links only to this project's releases or website.
//!
//! `intermux/updates.py` and the Android app follow the same rules; `tests/data/update-vectors.json`
//! holds them. On Linux the command line shares this window's state file.

use crate::model::State;
use rune::AppHandle;
use serde_json::{Value, json};
use std::fmt;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Sender};
use std::thread;
use std::time::Duration;

const MANIFEST_URL: &str =
    "https://raw.githubusercontent.com/Rishi-Bhati/intermux/main/update.json";
/// The same words for everyone: no version, system or identifier.
const USER_AGENT: &str = "InterMux";
const TIMEOUT: Duration = Duration::from_secs(5);
const MAX_BYTES: usize = 32 * 1024;
const MAX_STATE_BYTES: u64 = 256 * 1024;
const MAX_SUMMARY: usize = 200;
const DAY: i64 = 24 * 60 * 60;

// ---- versions, links and text ---------------------------------------------------------------

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
enum Stage {
    Alpha,
    Beta,
    Rc,
    Release,
}

/// A version in this project's spellings; compares in release order.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct Version {
    core: [u32; 3],
    stage: Stage,
    /// `[2, 1]` for `beta.2.1`.
    numbers: Vec<u32>,
}

impl Version {
    pub fn beta(&self) -> bool {
        self.stage != Stage::Release
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let [major, minor, patch] = self.core;
        write!(f, "{major}.{minor}.{patch}")?;
        f.write_str(match self.stage {
            Stage::Alpha => "-alpha",
            Stage::Beta => "-beta",
            Stage::Rc => "-rc",
            Stage::Release => "",
        })?;
        self.numbers.iter().try_for_each(|n| write!(f, ".{n}"))
    }
}

/// Takes a number of one to six digits off the front.
fn number(text: &mut &str) -> Option<u32> {
    let end = text.bytes().take_while(u8::is_ascii_digit).count();
    let (digits, rest) = text.split_at(end);
    *text = rest;
    (1..=6).contains(&end).then(|| digits.parse().ok())?
}

/// Reads "3.0.0-beta.2.1", "3.0.0~beta2.1", "linux-v3.0.0-beta.2.1", "3.0.0+a3" and the like, with
/// Android's build number apart.
pub fn parse_version(text: &str) -> Option<(Version, u32)> {
    if text.len() > 64 {
        return None;
    }
    let mut rest = ["linux-", "windows-", "android-"]
        .iter()
        .find_map(|prefix| text.strip_prefix(prefix))
        .unwrap_or(text);
    rest = rest.strip_prefix('v').unwrap_or(rest);
    let mut core = [number(&mut rest)?, 0, 0];
    for part in &mut core[1..] {
        let Some(after) = rest.strip_prefix('.') else {
            break;
        };
        rest = after;
        *part = number(&mut rest)?;
    }
    let mut stage = Stage::Release;
    let mut numbers = Vec::new();
    let word = rest.strip_prefix(['-', '~']).unwrap_or(rest);
    for (name, value) in [
        ("alpha", Stage::Alpha),
        ("beta", Stage::Beta),
        ("rc", Stage::Rc),
    ] {
        if let Some(after) = word.strip_prefix(name) {
            (stage, rest) = (value, after);
            if rest.starts_with(|c: char| c == '.' || c.is_ascii_digit()) {
                rest = rest.strip_prefix('.').unwrap_or(rest);
                numbers.push(number(&mut rest)?);
                while let Some(after) = rest.strip_prefix('.') {
                    rest = after;
                    numbers.push(number(&mut rest)?);
                }
            }
            break;
        }
    }
    let mut build = 0;
    if let Some(after) = rest.strip_prefix('+') {
        rest = after.strip_prefix('a').unwrap_or(after);
        build = number(&mut rest)?;
    }
    rest.is_empty().then_some((
        Version {
            core,
            stage,
            numbers,
        },
        build,
    ))
}

/// True for a release page of this project or a page on intermux.me, and nothing else.
fn allowed_link(url: &str) -> bool {
    let plain = |text: &str, extra: &str| {
        text.chars()
            .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    };
    if url.len() > 300 || url.contains("..") {
        return false;
    }
    if let Some(rest) = url.strip_prefix("https://github.com/Rishi-Bhati/intermux/releases") {
        let tag = rest.strip_prefix("/tag/");
        return rest.is_empty() || tag.is_some_and(|tag| !tag.is_empty() && plain(tag, "._+-"));
    }
    ["https://intermux.me", "https://www.intermux.me"]
        .iter()
        .find_map(|site| url.strip_prefix(site))
        .is_some_and(|path| path.is_empty() || path.starts_with('/') && plain(path, "._+/-"))
}

/// One line of plain text: no control, invisible or direction characters, at most 200 characters.
fn plain_text(text: &str) -> String {
    let line: String = text
        .chars()
        .map(|c| match c {
            '\t'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}' => ' ',
            _ => c,
        })
        .filter(|c| {
            !matches!(c,
                '\0'..='\x1f' | '\x7f'..='\u{9f}' | '\u{ad}' | '\u{61c}' | '\u{200b}'..='\u{200f}'
                | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
                | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
        })
        .collect();
    let line = line
        .split(' ')
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if line.chars().count() <= MAX_SUMMARY {
        return line;
    }
    line.chars().take(MAX_SUMMARY - 1).chain(['…']).collect()
}

// ---- the update file ------------------------------------------------------------------------

/// A newer version for this platform.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: Version,
    pub notes_url: String,
    pub summary: String,
    build: u32,
}

impl Update {
    /// What "Skip this version" remembers.
    fn key(&self) -> String {
        match self.build {
            0 => self.version.to_string(),
            build => format!("{}+a{build}", self.version),
        }
    }
}

struct Channel {
    version: Version,
    notes_url: String,
    summary: String,
    /// Name, build and lowest Android version.
    platforms: Vec<(&'static str, u32, u32)>,
}

#[derive(Default)]
struct Manifest {
    stable: Option<Channel>,
    beta: Option<Channel>,
}

/// An optional whole number of an entry: 0 when missing, `None` when it is anything else.
fn small(entry: &Value, name: &str) -> Option<u32> {
    entry.get(name).map_or(Some(0), |value| {
        value
            .as_u64()
            .filter(|n| *n <= i32::MAX as u64)
            .map(|n| n as u32)
    })
}

fn channel(data: &Value, stable: bool) -> Option<Channel> {
    let (version, _) = parse_version(data.get("version")?.as_str()?)?;
    let notes_url = data.get("notes_url")?.as_str()?;
    if (stable && version.beta()) || !allowed_link(notes_url) {
        return None;
    }
    let summary = data.get("summary").map_or(Some(""), Value::as_str)?;
    let listed = data.get("platforms")?.as_object()?;
    let mut platforms = Vec::new();
    for name in ["linux", "windows", "android"] {
        if let Some(entry) = listed.get(name) {
            entry.as_object()?;
            platforms.push((name, small(entry, "build")?, small(entry, "min_sdk")?));
        }
    }
    Some(Channel {
        version,
        notes_url: notes_url.into(),
        summary: plain_text(summary),
        platforms,
    })
}

/// The channels of an update file; `None` unless every part that is used is valid.
fn parse_manifest(data: &[u8]) -> Option<Manifest> {
    if data.len() > MAX_BYTES {
        return None;
    }
    let doc: Value = serde_json::from_slice(data).ok()?;
    if doc.get("schema")?.as_u64()? != 1 {
        return None;
    }
    let channels = doc.get("channels")?.as_object()?;
    let mut manifest = Manifest::default();
    if let Some(data) = channels.get("stable") {
        manifest.stable = Some(channel(data, true)?);
    }
    if let Some(data) = channels.get("beta") {
        manifest.beta = Some(channel(data, false)?);
    }
    Some(manifest)
}

/// The newest version this copy should hear about. `include_beta` `None` follows the running version.
fn pick(
    manifest: &Manifest,
    platform: &str,
    current: &str,
    include_beta: Option<bool>,
    sdk: u32,
) -> Option<Update> {
    let mut best = parse_version(current)?;
    let beta = include_beta.unwrap_or(best.0.beta());
    let mut update = None;
    for channel in [
        manifest.stable.as_ref(),
        manifest.beta.as_ref().filter(|_| beta),
    ]
    .into_iter()
    .flatten()
    {
        let Some(&(_, build, min_sdk)) = channel.platforms.iter().find(|p| p.0 == platform) else {
            continue;
        };
        let found = (channel.version.clone(), build);
        if min_sdk <= sdk && found > best {
            update = Some(Update {
                version: channel.version.clone(),
                notes_url: channel.notes_url.clone(),
                summary: channel.summary.clone(),
                build,
            });
            best = found;
        }
    }
    update
}

/// True when the check on open should run: switched on, and a day since the last try.
fn due(on: bool, last_try: i64, now: i64) -> bool {
    on && !(0..DAY).contains(&now.saturating_sub(last_try))
}

// ---- how this copy was installed ------------------------------------------------------------

/// How this copy was installed: on Linux the word the installer or package wrote beside the program,
/// on Windows whether it runs from the folder the install script uses.
fn install_method(exe: Option<&Path>, local_app_data: Option<&Path>) -> String {
    if cfg!(windows) {
        let installed = local_app_data.is_some_and(|base| script_install(base).is_file());
        return if installed { "script" } else { "portable" }.into();
    }
    exe.and_then(|exe| std::fs::read_to_string(exe.with_file_name("install_method")).ok())
        .map(|word| word.trim().to_string())
        .filter(|word| ["script", "tarball", "deb", "rpm", "aur"].contains(&word.as_str()))
        .unwrap_or_else(|| "source".into())
}

/// Where the Windows install script puts InterMux.
fn script_install(local_app_data: &Path) -> PathBuf {
    local_app_data
        .join("Programs")
        .join("InterMux")
        .join("InterMux.exe")
}

/// The command that updates this kind of install, or `None` when there is none to show.
pub fn update_command(platform: &str, method: &str, version: &Version) -> Option<String> {
    match (platform, method) {
        // Named, because that installer otherwise takes the newest release, pre-releases included.
        ("windows", "script") => Some(format!(
            "& ([scriptblock]::Create((irm https://intermux.me/install.ps1))) -Version {version}"
        )),
        ("linux", "script" | "tarball") => {
            let mut command = "curl -fsSL https://intermux.me/install.sh | sh".to_string();
            // This one picks a pre-release only when it is named.
            if version.beta() {
                command += &format!(" -s -- --version {version}");
            }
            Some(command)
        }
        ("linux", "deb") => Some("sudo apt install --only-upgrade intermux".into()),
        ("linux", "rpm") => Some("sudo dnf upgrade intermux".into()),
        _ => None,
    }
}

// ---- what is remembered ---------------------------------------------------------------------

/// `updates.json`, beside `ui.json`.
#[derive(Clone, Debug, PartialEq)]
struct Store {
    check_on_open: bool,
    /// `None` follows the running version.
    include_beta: Option<bool>,
    last_try: i64,
    last_check: i64,
    skipped: String,
    /// The last valid update file, as received; read as strictly as an answer from the network.
    manifest: String,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            check_on_open: true,
            include_beta: None,
            last_try: 0,
            last_check: 0,
            skipped: String::new(),
            manifest: String::new(),
        }
    }
}

/// The saved state; anything missing or of the wrong type means the default.
fn load(path: &Path) -> Store {
    let read = || -> Option<Value> {
        let mut data = Vec::new();
        std::fs::File::open(path)
            .ok()?
            .take(MAX_STATE_BYTES)
            .read_to_end(&mut data)
            .ok()?;
        serde_json::from_slice(&data).ok()
    };
    let data = read().unwrap_or_default();
    let time = |name: &str| data[name].as_i64().filter(|n| *n >= 0).unwrap_or(0);
    let text = |name: &str| data[name].as_str().unwrap_or_default().to_string();
    Store {
        check_on_open: data["check_on_open"].as_bool().unwrap_or(true),
        include_beta: data["include_beta"].as_bool(),
        last_try: time("last_try"),
        last_check: time("last_check"),
        skipped: text("skipped"),
        manifest: text("manifest"),
    }
}

fn save(path: &Path, store: &Store) -> io::Result<()> {
    let dir = path.parent().ok_or_else(|| io::Error::other("no folder"))?;
    std::fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".updates.json.{}.tmp", std::process::id()));
    let data = json!({
        "check_on_open": store.check_on_open,
        "include_beta": store.include_beta,
        "last_try": store.last_try,
        "last_check": store.last_check,
        "skipped": store.skipped,
        "manifest": store.manifest,
    });
    let result = std::fs::File::create(&tmp)
        .and_then(|mut file| {
            writeln!(file, "{data:#}")?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&tmp, path));
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

// ---- the window's part ----------------------------------------------------------------------

/// Why the last check got no usable answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckError {
    /// The update file is not published yet (HTTP 404).
    NotPublished,
    /// Could not reach GitHub: no connection, timeout, or the reply ended early.
    Unreachable,
    /// Another HTTP status, a redirect, an oversized body, or an unusable file.
    Unusable,
}

/// What the window knows about updates. The default checks nothing and writes nothing.
pub struct Updates {
    store: Store,
    path: Option<PathBuf>,
    ask: Option<Sender<()>>,
    pub platform: &'static str,
    pub method: String,
    current: String,
    /// The newer version in the last answer, skipped or not.
    pub found: Option<Update>,
    pub checking: bool,
    /// Why the last check of this session got no usable answer.
    pub failed: Option<CheckError>,
    /// The update command was copied since the dialog opened.
    pub copied: bool,
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            store: Store::default(),
            path: None,
            ask: None,
            platform: if cfg!(windows) { "windows" } else { "linux" },
            method: if cfg!(windows) { "portable" } else { "source" }.into(),
            current: crate::cli::VERSION.into(),
            found: None,
            checking: false,
            failed: None,
            copied: false,
        }
    }
}

impl Updates {
    /// With the saved state and the last answer.
    pub fn restored() -> Self {
        let path =
            crate::ui::memory::default_path().map(|path| path.with_file_name("updates.json"));
        let exe = std::env::current_exe().and_then(std::fs::canonicalize).ok();
        let local = std::env::var_os("LOCALAPPDATA").map(PathBuf::from);
        let mut updates = Self {
            store: path.as_deref().map(load).unwrap_or_default(),
            path,
            method: install_method(exe.as_deref(), local.as_deref()),
            ..Self::default()
        };
        updates.look();
        updates
    }

    fn look(&mut self) {
        self.found = parse_manifest(self.store.manifest.as_bytes()).and_then(|manifest| {
            pick(
                &manifest,
                self.platform,
                &self.current,
                self.store.include_beta,
                0,
            )
        });
    }

    /// Changes the state on disk, keeping what the command line wrote meanwhile.
    fn change(&mut self, change: impl FnOnce(&mut Store)) {
        if let Some(path) = &self.path {
            self.store = load(path);
        }
        change(&mut self.store);
        if let Some(path) = &self.path
            && let Err(error) = save(path, &self.store)
        {
            eprintln!("InterMux could not save {}: {error}", path.display());
        }
        self.look();
    }

    /// The newer version to announce: not a skipped one, and only while the check on open is on.
    pub fn notice(&self) -> Option<&Update> {
        let wanted = |update: &&Update| self.store.check_on_open && !self.skipped(update);
        self.found.as_ref().filter(wanted)
    }

    pub fn current(&self) -> &str {
        &self.current
    }

    pub fn skipped(&self, update: &Update) -> bool {
        update.key() == self.store.skipped
    }

    pub fn skip(&mut self) {
        if let Some(key) = self.found.as_ref().map(Update::key) {
            self.change(|store| store.skipped = key);
        }
    }

    pub fn checks_on_open(&self) -> bool {
        self.store.check_on_open
    }

    pub fn set_check_on_open(&mut self, on: bool) {
        self.change(|store| store.check_on_open = on);
    }

    pub fn includes_beta(&self) -> bool {
        self.store.include_beta.unwrap_or_else(|| {
            parse_version(&self.current).is_some_and(|(version, _)| version.beta())
        })
    }

    pub fn set_include_beta(&mut self, on: bool) {
        self.change(|store| store.include_beta = Some(on));
    }

    /// When the last answer came, in Unix seconds.
    pub fn last_check(&self) -> Option<i64> {
        (self.store.last_check > 0).then_some(self.store.last_check)
    }

    /// When the last check was tried, in Unix seconds.
    pub fn last_try(&self) -> Option<i64> {
        (self.store.last_try > 0).then_some(self.store.last_try)
    }

    /// Asks GitHub now, in the background.
    pub fn check(&mut self) {
        if !self.checking && self.ask.as_ref().is_some_and(|ask| ask.send(()).is_ok()) {
            self.checking = true;
        }
    }

    /// The check when the window opens: at most once a day.
    fn opened(&mut self, now: i64) {
        if due(self.store.check_on_open, self.store.last_try, now) {
            self.check();
        }
    }

    /// Remembers an answer. A failure keeps the last answer; both count as today's check.
    pub(crate) fn receive(&mut self, answer: Result<Vec<u8>, CheckError>, now: i64) {
        let checked = answer.and_then(|data| {
            if parse_manifest(&data).is_none() {
                return Err(CheckError::Unusable);
            }
            String::from_utf8(data).map_err(|_| CheckError::Unusable)
        });
        self.checking = false;
        self.failed = checked.as_ref().err().copied();
        self.change(|store| {
            store.last_try = now;
            if let Ok(text) = checked {
                store.last_check = now;
                store.manifest = text;
            }
        });
    }
}

pub fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// Starts the thread that asks GitHub, and the check on open. It ends with the window's state.
pub fn start(handle: AppHandle<State>) {
    let (ask, asked) = mpsc::channel();
    let window = handle.clone();
    thread::spawn(move || {
        for () in asked {
            let answer = fetch(MANIFEST_URL, TIMEOUT);
            window.update_if(move |state, _| {
                state.updates.receive(answer, unix_now());
                true
            });
        }
    });
    handle.update(move |state, _| {
        state.updates.ask = Some(ask);
        state.updates.opened(unix_now());
    });
}

/// GETs the update file; fails with why on anything but a plain, small 200 in time.
pub(crate) fn fetch(url: &str, timeout: Duration) -> Result<Vec<u8>, CheckError> {
    let agent = ureq::AgentBuilder::new()
        .timeout(timeout)
        .redirects(0)
        .user_agent(USER_AGENT)
        .build();
    let reply = match agent
        .get(url)
        // The newsletter's client turns on gzip in ureq, which would announce it here too.
        .set("Accept-Encoding", "identity")
        .call()
    {
        Ok(reply) if reply.status() == 200 => reply,
        Ok(_) => return Err(CheckError::Unusable),
        Err(ureq::Error::Status(404, _)) => return Err(CheckError::NotPublished),
        Err(ureq::Error::Status(_, _)) => return Err(CheckError::Unusable),
        Err(ureq::Error::Transport(_)) => return Err(CheckError::Unreachable),
    };
    let mut data = Vec::new();
    reply
        .into_reader()
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut data)
        .map_err(|_| CheckError::Unreachable)?;
    if data.len() > MAX_BYTES {
        return Err(CheckError::Unusable);
    }
    Ok(data)
}

/// An update file that offers `version` for Linux and Windows, for the scenes and tests.
pub fn demo(updates: &mut Updates, version: &str, summary: &str) {
    updates.current = "3.0.0-beta.2.1".into();
    let text = json!({"schema": 1, "channels": {"beta": {
        "version": version,
        "notes_url": format!("https://github.com/Rishi-Bhati/intermux/releases/tag/v{version}"),
        "summary": summary,
        "platforms": {"linux": {}, "windows": {}},
    }}})
    .to_string();
    updates.receive(Ok(text.into_bytes()), unix_now() - 300);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;
    use std::time::Instant;

    fn vectors() -> Value {
        serde_json::from_str(include_str!("../../../tests/data/update-vectors.json")).unwrap()
    }

    fn list<'a>(value: &'a Value, name: &str) -> &'a [Value] {
        let list = value[name]
            .as_array()
            .unwrap_or_else(|| panic!("no list {name}"));
        assert!(!list.is_empty(), "{name} is empty");
        list
    }

    /// The bytes of an `accepted` or `rejected` document.
    fn bytes(case: &Value) -> Vec<u8> {
        let mut data = if let Some(text) = case["raw"].as_str() {
            text.as_bytes().to_vec()
        } else if let Some(hex) = case["hex"].as_str() {
            (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
                .collect()
        } else if let Some(repeat) = case["repeat"].as_array() {
            repeat[0]
                .as_str()
                .unwrap()
                .repeat(repeat[1].as_u64().unwrap() as usize)
                .into_bytes()
        } else {
            case["json"].to_string().into_bytes()
        };
        if let Some(size) = case["pad_to"].as_u64() {
            data.resize(size as usize, b' ');
        }
        data
    }

    #[test]
    fn versions_follow_the_shared_rules() {
        let all = vectors();
        let read = |text: &Value| {
            let text = text.as_str().unwrap();
            parse_version(text).unwrap_or_else(|| panic!("{text} is a version"))
        };
        for case in list(&all, "versions") {
            let (version, build) = read(&case["text"]);
            assert_eq!(
                version.to_string(),
                case["version"].as_str().unwrap(),
                "{case}"
            );
            assert_eq!(version.beta(), case["beta"].as_bool().unwrap(), "{case}");
            assert_eq!(u64::from(build), case["build"].as_u64().unwrap(), "{case}");
        }
        for text in list(&all, "not_versions") {
            assert_eq!(parse_version(text.as_str().unwrap()), None, "{text}");
        }
        for pair in list(&all, "ascending").windows(2) {
            assert!(read(&pair[0]).0 < read(&pair[1]).0, "{pair:?}");
        }
        for pair in list(&all, "same") {
            assert_eq!(read(&pair[0]).0, read(&pair[1]).0, "{pair}");
        }
    }

    #[test]
    fn links_and_text_follow_the_shared_rules() {
        let all = vectors();
        for (name, good) in [("good", true), ("bad", false)] {
            for url in list(&all["links"], name) {
                assert_eq!(allowed_link(url.as_str().unwrap()), good, "{url}");
            }
        }
        for case in list(&all, "text") {
            assert_eq!(
                plain_text(case["in"].as_str().unwrap()),
                case["out"],
                "{case}"
            );
        }
    }

    #[test]
    fn hostile_update_files_are_refused() {
        let all = vectors();
        for (name, good) in [("accepted", true), ("rejected", false)] {
            for case in list(&all, name) {
                assert_eq!(
                    parse_manifest(&bytes(case)).is_some(),
                    good,
                    "{}",
                    case["name"]
                );
            }
        }
    }

    #[test]
    fn offers_follow_the_shared_rules() {
        let all = vectors();
        for case in list(&all, "picks") {
            let manifest = &all["manifests"][case["manifest"].as_str().unwrap()];
            let manifest =
                parse_manifest(manifest.to_string().as_bytes()).expect("a valid manifest");
            let found = pick(
                &manifest,
                case["platform"].as_str().unwrap(),
                case["current"].as_str().unwrap(),
                case["include_beta"].as_bool(),
                case["sdk"].as_u64().unwrap() as u32,
            );
            let key = found.map(|update| update.key());
            assert_eq!(key.as_deref(), case["offer"].as_str(), "{}", case["name"]);
        }
        for case in list(&all, "due") {
            let time = |name: &str| case[name].as_i64().unwrap();
            let is = due(case["on"].as_bool().unwrap(), time("last_try"), time("now"));
            assert_eq!(is, case["due"].as_bool().unwrap(), "{}", case["name"]);
        }
        for case in list(&all, "commands") {
            let text = |name: &str| case[name].as_str().unwrap();
            let (version, _) = parse_version(text("version")).unwrap();
            let command = update_command(text("platform"), text("method"), &version);
            assert_eq!(command.as_deref(), case["command"].as_str(), "{case}");
        }
    }

    #[test]
    fn the_published_file_is_valid() {
        assert!(parse_manifest(include_bytes!("../../../update.json")).is_some());
    }

    fn folder(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("intermux-updates-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn answer(version: &str) -> Result<Vec<u8>, CheckError> {
        let mut updates = Updates::default();
        demo(&mut updates, version, "");
        Ok(updates.store.manifest.into_bytes())
    }

    #[test]
    fn answers_settings_and_skips_are_remembered() {
        let dir = folder("state");
        let path = dir.join("intermux").join("updates.json");
        let open = || {
            let mut updates = Updates {
                store: load(&path),
                path: Some(path.clone()),
                current: "3.0.0-beta.2.1".into(),
                ..Updates::default()
            };
            updates.look();
            updates
        };
        let mut updates = open();
        assert!(updates.checks_on_open() && updates.includes_beta());
        assert_eq!(updates.last_check(), None);
        updates.receive(answer("3.0.0-beta.3"), 1_800_000_000);
        assert_eq!(
            updates.notice().unwrap().version.to_string(),
            "3.0.0-beta.3"
        );

        // A failure keeps the last answer and counts as today's check.
        let mut updates = open();
        updates.receive(Err(CheckError::Unreachable), 1_800_000_500);
        assert_eq!(updates.failed, Some(CheckError::Unreachable));
        assert!(updates.notice().is_some());
        assert_eq!(updates.last_check(), Some(1_800_000_000));
        assert!(!due(true, open().store.last_try, 1_800_000_600));

        // An unusable manifest also keeps the last good answer.
        updates.receive(Ok(b"not json".to_vec()), 1_800_000_700);
        assert_eq!(updates.failed, Some(CheckError::Unusable));
        assert!(updates.notice().is_some());
        assert_eq!(updates.last_check(), Some(1_800_000_000));

        updates.skip();
        let mut updates = open();
        assert!(updates.notice().is_none() && updates.found.is_some());
        updates.receive(answer("3.0.0-beta.4"), 1_800_100_000);
        assert_eq!(updates.failed, None);
        assert!(
            updates.notice().is_some(),
            "a newer version is announced again"
        );
        updates.set_include_beta(false);
        assert!(updates.found.is_none());
        updates.set_include_beta(true);
        updates.set_check_on_open(false);
        assert!(updates.found.is_some() && updates.notice().is_none());
        assert!(!open().checks_on_open());

        // Files of the wrong shape mean defaults, field by field.
        for text in [
            "",
            "[1]",
            "nonsense",
            r#"{"last_try": "x", "skipped": 5, "manifest": []}"#,
        ] {
            std::fs::write(&path, text).unwrap();
            assert_eq!(load(&path), Store::default(), "{text}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn checks_when_opened_at_most_once_a_day() {
        let (ask, asked) = mpsc::channel();
        let mut updates = Updates {
            ask: Some(ask),
            ..Updates::default()
        };
        updates.opened(1_800_000_000);
        assert!(updates.checking && asked.try_recv().is_ok());
        updates.check();
        assert!(asked.try_recv().is_err(), "one check at a time");
        updates.receive(Err(CheckError::Unreachable), 1_800_000_000);
        updates.opened(1_800_050_000);
        assert!(!updates.checking);
        updates.opened(1_800_086_400);
        assert!(updates.checking && asked.try_recv().is_ok());
        updates.receive(Err(CheckError::NotPublished), 1_800_086_400);
        updates.set_check_on_open(false);
        updates.opened(1_900_000_000);
        assert!(!updates.checking);
        updates.check();
        assert!(updates.checking, "Check now works with the switch off");
        // Scenes and tests have no thread to ask.
        let mut updates = Updates::default();
        updates.opened(1_800_000_000);
        assert!(!updates.checking);
    }

    #[cfg(unix)]
    #[test]
    fn the_installers_mark_how_intermux_was_installed() {
        let dir = folder("method");
        let exe = dir.join("intermux-ui");
        assert_eq!(install_method(Some(&exe), None), "source");
        for (word, method) in [
            ("deb\n", "deb"),
            ("script", "script"),
            ("; rm -rf ~", "source"),
        ] {
            std::fs::write(dir.join("install_method"), word).unwrap();
            assert_eq!(install_method(Some(&exe), None), method);
        }
        assert_eq!(install_method(None, None), "source");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[cfg(windows)]
    #[test]
    fn the_install_script_folder_marks_a_script_install() {
        let dir = folder("method");
        assert_eq!(install_method(None, Some(&dir)), "portable");
        std::fs::create_dir_all(script_install(&dir).parent().unwrap()).unwrap();
        std::fs::write(script_install(&dir), "").unwrap();
        assert_eq!(install_method(None, Some(&dir)), "script");
        assert_eq!(install_method(None, None), "portable");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Answers one request with `reply`, a chunk at a time; returns the address and the request.
    fn serve(chunks: Vec<Vec<u8>>, pause: Duration) -> (String, thread::JoinHandle<String>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/update.json", server.local_addr().unwrap());
        let thread = thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut request = Vec::new();
            let mut byte = [0];
            while !request.ends_with(b"\r\n\r\n") && stream.read(&mut byte).unwrap_or(0) == 1 {
                request.push(byte[0]);
            }
            for chunk in chunks {
                if stream.write_all(&chunk).is_err() {
                    break;
                }
                thread::sleep(pause);
            }
            String::from_utf8(request).unwrap()
        });
        (url, thread)
    }

    fn ask(head: &str, body: Vec<u8>) -> (Result<Vec<u8>, CheckError>, String) {
        let head = format!("HTTP/1.1 {head}\r\nConnection: close\r\n\r\n").into_bytes();
        let (url, server) = serve(vec![head, body], Duration::ZERO);
        let found = fetch(&url, TIMEOUT);
        (found, server.join().unwrap())
    }

    #[test]
    fn the_request_says_nothing_about_the_user() {
        let (found, request) = ask("200 OK", b"{}".to_vec());
        assert_eq!(found, Ok(b"{}".to_vec()));
        let request = request.to_lowercase();
        let mut lines = request.trim_end().lines();
        assert_eq!(lines.next(), Some("get /update.json http/1.1"));
        for line in lines {
            let known = line.starts_with("host: 127.0.0.1:")
                || [
                    "user-agent: intermux",
                    "accept: */*",
                    "accept-encoding: identity",
                    "connection: close",
                ]
                .contains(&line);
            assert!(known, "unexpected header {line}");
        }
    }

    #[test]
    fn only_a_small_plain_answer_counts() {
        assert_eq!(
            ask("200 OK", vec![b' '; MAX_BYTES]).0.map(|d| d.len()),
            Ok(MAX_BYTES)
        );
        assert_eq!(
            ask("200 OK", vec![b' '; MAX_BYTES + 1]).0,
            Err(CheckError::Unusable)
        );
        assert_eq!(
            ask("404 Not Found", b"{}".to_vec()).0,
            Err(CheckError::NotPublished)
        );
        assert_eq!(ask("500 Oops", b"{}".to_vec()).0, Err(CheckError::Unusable));
        assert_eq!(ask("204 No Content", vec![]).0, Err(CheckError::Unusable));
        let (target, _server) = serve(vec![b"HTTP/1.1 200 OK\r\n\r\n{}".to_vec()], Duration::ZERO);
        assert_eq!(
            ask(&format!("302 Found\r\nLocation: {target}"), vec![]).0,
            Err(CheckError::Unusable)
        );
        assert_eq!(
            fetch("http://127.0.0.1:1/", TIMEOUT),
            Err(CheckError::Unreachable)
        );
    }

    #[test]
    fn a_slow_server_is_given_up() {
        let mut chunks = vec![b"HTTP/1.1 200 OK\r\n\r\n".to_vec()];
        chunks.extend(vec![b" ".to_vec(); 20]);
        let (url, _server) = serve(chunks, Duration::from_millis(100));
        let start = Instant::now();
        assert_eq!(
            fetch(&url, Duration::from_millis(300)),
            Err(CheckError::Unreachable)
        );
        assert!(start.elapsed() < Duration::from_millis(1500));
    }
}

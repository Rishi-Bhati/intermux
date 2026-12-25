//! Takes personal details out of a report: the same rules, in the same order, as
//! `intermux/report_clean.py` and Android's `Cleaner.kt`. `tests/data/report_cleaning.json` holds
//! the cases that all three run, so change a rule in all three.
//!
//! One `Cleaner` serves one report, so a value has the same placeholder everywhere in it.

use crate::wincore::protocol::BridgeError;
use serde_json::{Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Account and computer names that say nothing about a person and are ordinary words in a log.
const GENERIC_NAMES: &[&str] = &[
    "localhost",
    "localdomain",
    "ubuntu",
    "debian",
    "fedora",
    "archlinux",
    "arch",
    "linux",
    "android",
    "windows",
    "root",
    "user",
    "intermux",
    "public",
    "default",
];
const KEPT_PROFILES: &[&str] = &["public", "default", "default user", "all users"];
const NO_VALUE: &[&str] = &["true", "false", "null", "none", "nil", "<unknown ssid>"];
const SECRETS: &[&str] = &[
    "authorization",
    "cookie",
    "token",
    "password",
    "passwd",
    "passphrase",
    "secret",
    "api_key",
    "api-key",
    "apikey",
    "psk",
    "pwd",
    "access_key",
    "access-key",
    "accesskey",
    "session_id",
    "session-id",
    "sessionid",
];
/// So many names, and so long ones, are learned from texts. A log could hold any number of them.
const MAX_LEARNED: usize = 200;
const MAX_LEARNED_LENGTH: usize = 128;
/// How a notice goes on after the name of a network.
const NOTICE_ENDS: &[&str] = &[
    " is gone",
    " is back",
    " is no longer the default data SIM",
    " is the default data SIM",
];

// A finished placeholder is kept as private-use characters until the end, so no later rule changes it.
const OPEN: char = '\u{E000}';
const CLOSE: char = '\u{E001}';
const DIGIT0: u32 = 0xE010;

/// The text without the characters that placeholders are kept as. Names are read like this too, so
/// that none matches inside a placeholder.
fn readable(text: &str) -> String {
    text.replace(|c| ('\u{E000}'..='\u{E01F}').contains(&c), "?")
}

/// Whose computer the report comes from.
#[derive(Default)]
pub struct Who {
    pub home: String,
    pub users: Vec<String>,
    pub hosts: Vec<String>,
}

#[derive(Default)]
pub struct Cleaner {
    home: Vec<char>,
    people: Vec<(Vec<char>, &'static str)>,
    /// Names of networks, and guesses that adapter names overrule.
    names: BTreeMap<String, &'static str>,
    guesses: BTreeMap<String, &'static str>,
    /// How many of both come from texts.
    learned: usize,
    adapters: BTreeSet<String>,
    numbers: HashMap<&'static str, HashMap<String, usize>>,
    held: Vec<String>,
}

/// What replaces the text from the asked position to `end`.
type Hit = Option<(usize, Vec<char>)>;

impl Cleaner {
    pub fn new(who: &Who) -> Self {
        let mut people: Vec<(Vec<char>, &'static str)> = Vec::new();
        for (names, word) in [(&who.users, "USER"), (&who.hosts, "HOST")] {
            for name in names {
                let chars: Vec<char> = name.chars().collect();
                if chars.len() >= 2
                    && !is_one_of(name, GENERIC_NAMES)
                    && !people.iter().any(|(known, _)| same(known, &chars))
                {
                    people.push((chars, word));
                }
            }
        }
        people.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        Self {
            home: who.home.trim_end_matches(['\\', '/']).chars().collect(),
            people,
            ..Self::default()
        }
    }

    pub fn add_network(&mut self, name: &str) {
        self.add_name(name, "NETWORK");
    }

    fn add_name(&mut self, name: &str, kind: &'static str) {
        if !name.trim().is_empty() && !is_one_of(name, NO_VALUE) {
            self.names.entry(readable(name)).or_insert(kind);
        }
    }

    fn guess(&mut self, name: &str, kind: &'static str) {
        let name = without_sim(name).trim();
        if !name.is_empty() && !is_ordinary_network(name) {
            self.guesses.entry(readable(name)).or_insert(kind);
        }
    }

    fn name_kind(&self, name: &str) -> Option<&'static str> {
        self.names.get(name).copied().or_else(|| {
            let kind = self.guesses.get(name).copied()?;
            (!self.adapters.contains(name)).then_some(kind)
        })
    }

    /// Notes the network names a text mentions. Call it for every text before the first `clean`.
    pub fn learn(&mut self, text: &str) {
        let chars: Vec<char> = text.chars().collect();
        let mut at = 0;
        while at < chars.len() {
            if let Some((from, colon)) = ssid_key(&chars, at) {
                let (start, end) = value_at(&chars, from, colon.then_some(",;"));
                self.learn_name(
                    &chars[start..end].iter().collect::<String>(),
                    Self::add_name,
                );
                at = end.max(from);
            } else {
                at += 1;
            }
        }
        for line in text.lines() {
            if let Some((_, notice)) = line.split_once("notice: ") {
                self.learn_notice(notice, |me, name| me.learn_name(name, Self::guess));
            }
        }
    }

    fn learn_name(&mut self, name: &str, add: fn(&mut Self, &str, &'static str)) {
        if self.learned < MAX_LEARNED && name.chars().count() <= MAX_LEARNED_LENGTH {
            let known = self.names.len() + self.guesses.len();
            add(self, name, "NETWORK");
            self.learned += self.names.len() + self.guesses.len() - known;
        }
    }

    /// `NAME is gone. Chat paused until it returns.`
    fn learn_notice(&mut self, text: &str, add: fn(&mut Self, &str)) {
        let end = NOTICE_ENDS.iter().filter_map(|end| text.find(end)).min();
        if let Some(name) = end.map(|end| &text[..end])
            && name.chars().count() <= MAX_LEARNED_LENGTH
        {
            add(self, name);
        }
    }

    /// Notes the network names of a JSON document, by its keys and in its texts.
    pub fn learn_json(&mut self, value: &Value) {
        match value {
            Value::String(text) => self.learn(text),
            Value::Array(items) => items.iter().for_each(|item| self.learn_json(item)),
            Value::Object(fields) => {
                let text = |key: &str| fields.get(key).and_then(Value::as_str);
                for (key, kind) in [("ssid", "NETWORK"), ("carrier", "CARRIER")] {
                    self.add_name(text(key).unwrap_or_default(), kind);
                }
                if let Some(name) = text("network").filter(|name| !is_sim(name)) {
                    self.guess(name, "NETWORK");
                }
                for key in ["iface", "from_iface"] {
                    self.adapters
                        .extend(text(key).filter(|n| !n.is_empty()).map(str::to_string));
                }
                if let Some(kind) = text("kind").or(text("transport")) {
                    self.adapters.extend(text("name").map(str::to_string));
                    match (kind, text("title")) {
                        ("wifi", Some(title)) => self.guess(title, "NETWORK"),
                        ("cellular", Some(title)) => self.guess(title, "CARRIER"),
                        _ => {}
                    }
                }
                for notice in fields
                    .get("notices")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let text = notice["text"].as_str().unwrap_or_default();
                    self.learn_notice(text, |me, name| me.guess(name, "NETWORK"));
                }
                fields.values().for_each(|item| self.learn_json(item));
            }
            _ => {}
        }
    }

    /// The document without personal details, keys included.
    pub fn clean_json(&mut self, value: &Value) -> Value {
        match value {
            Value::String(text) => Value::String(self.clean(text)),
            Value::Array(items) => {
                Value::Array(items.iter().map(|item| self.clean_json(item)).collect())
            }
            Value::Object(fields) => {
                let mut out = Map::new();
                let sorted: BTreeMap<&String, &Value> = fields.iter().collect();
                for (key, item) in sorted {
                    let cleaned = match item.as_str() {
                        Some(text) => Value::String(self.clean_field(key, text)),
                        None => self.clean_json(item),
                    };
                    let name = self.clean(key);
                    let mut unique = name.clone();
                    let mut count = 1;
                    while out.contains_key(&unique) {
                        count += 1;
                        unique = format!("{name} ({count})");
                    }
                    out.insert(unique, cleaned);
                }
                Value::Object(out)
            }
            other => other.clone(),
        }
    }

    fn clean_field(&mut self, key: &str, text: &str) -> String {
        if text.trim().is_empty() || is_one_of(text, NO_VALUE) {
            return text.to_string();
        }
        let key = key.to_lowercase();
        if SECRETS.iter().any(|secret| key.ends_with(secret)) {
            return "TOKEN".into();
        }
        let kind = match key.as_str() {
            "ssid" => "NETWORK",
            "carrier" => "CARRIER",
            "network" if !is_sim(text) => "NETWORK",
            _ => return self.clean(text),
        };
        let kind = self.name_kind(text).unwrap_or(kind);
        self.numbered(kind, text.to_string())
    }

    /// The text without personal details.
    pub fn clean(&mut self, text: &str) -> String {
        self.held.clear();
        let mut chars: Vec<char> = readable(text).chars().collect();
        chars = self.sub(&chars, Self::url);
        chars = self.sub(&chars, |me, t, i| {
            token_end(t, i).map(|end| (end, me.hold("TOKEN")))
        });
        // Where no `eyJ….….…` starts, none starts later in the same run of letters.
        let mut read = 0;
        chars = self.sub(&chars, |me, t, i| {
            if i < read {
                return None;
            }
            match web_token_end(t, i)? {
                Ok(end) => Some((end, me.hold("TOKEN"))),
                Err(end) => {
                    read = end;
                    None
                }
            }
        });
        chars = self.sub(&chars, |me, t, i| {
            let (from, end) = bearer(t, i)?;
            Some((end, [&t[i..from], &me.hold("TOKEN")].concat()))
        });
        chars = self.sub(&chars, |me, t, i| {
            let (from, line) = secret_key(t, i)?;
            me.value(t, i, from, line.then_some(""), |me, _| me.hold("TOKEN"))
        });
        chars = self.sub(&chars, |me, t, i| {
            let end = email_end(t, i)?;
            Some((end, me.number("EMAIL", lower(&t[i..end]))))
        });
        chars = self.sub(&chars, |me, t, i| {
            let end = sid_end(t, i)?;
            Some((end, me.number("SID", lower(&t[i..end]))))
        });
        chars = self.sub(&chars, |me, t, i| {
            let end = me.home_end(t, i)?;
            Some((end, me.hold("~")))
        });
        chars = self.sub(&chars, |me, t, i| {
            let from = home_folders(t, i)?;
            let end = run(t, from, |c| !c.is_whitespace() && !"/\"'<>:,;)".contains(c));
            (end > from).then(|| (end, [&t[i..from], &me.hold("USER")].concat()))
        });
        chars = self.sub(&chars, |me, t, i| {
            let (from, end) = encoded_home(t, i)?;
            Some((end, [&t[i..from], &me.hold("USER")].concat()))
        });
        chars = self.sub(&chars, Self::profile);
        chars = self.sub(&chars, |me, t, i| {
            let from = literal(t, i, "/run/user/")?;
            let end = run(t, from, |c| c.is_ascii_digit());
            (end > from).then(|| (end, [&t[i..from], &me.hold("UID")].concat()))
        });
        // Known names first: one with a space or a quote goes on where the value after `ssid=` ends.
        let mut names: Vec<(Vec<char>, &'static str)> = self
            .names
            .keys()
            .chain(self.guesses.keys())
            .filter_map(|name| Some((name.chars().collect(), self.name_kind(name)?)))
            .filter(|(name, _): &(Vec<char>, _)| name.len() >= 2)
            .collect();
        names.sort_by_key(|(name, _)| std::cmp::Reverse(name.len()));
        chars = self.sub(&chars, |me, t, i| {
            let (name, kind) = names
                .iter()
                .find(|(name, _)| t[i..].starts_with(name) && is_word(t, i, i + name.len()))?;
            Some((i + name.len(), me.number(kind, name.iter().collect())))
        });
        chars = self.sub(&chars, |me, t, i| {
            let (from, colon) = ssid_key(t, i)?;
            me.value(t, i, from, colon.then_some(",;"), |me, value| {
                let value: Vec<char> = value.chars().collect();
                if value[0] == OPEN
                    && value.iter().position(|&c| c == CLOSE) == Some(value.len() - 1)
                {
                    return value;
                }
                let name = me.put_back(&value);
                let kind = me.name_kind(&name).unwrap_or("NETWORK");
                me.number(kind, name)
            })
        });
        let people = std::mem::take(&mut self.people);
        chars = self.sub(&chars, |me, t, i| {
            let (name, word) = people.iter().find(|(name, _)| {
                t.len() >= i + name.len()
                    && same(&t[i..i + name.len()], name)
                    && is_word(t, i, i + name.len())
            })?;
            Some((i + name.len(), me.hold(word)))
        });
        self.people = people;
        chars = self.sub(&chars, |me, t, i| {
            let end = mac_end(t, i)?;
            let value = lower(&t[i..end]).replace([':', '-', '.'], "");
            Some((end, me.number("MAC", value)))
        });
        chars = self.sub(&chars, |me, t, i| {
            let (start, end) = ipv6(t, i)?;
            let value = lower(&t[start..end]);
            Some((end, [&t[i..start], &me.number("IPv6", value)].concat()))
        });
        chars = self.sub(&chars, |me, t, i| {
            let end = ipv4_end(t, i)?;
            Some((end, me.number("IPv4", lower(&t[i..end]))))
        });
        self.put_back(&chars)
    }

    /// A file name without personal details that is still a file name.
    pub fn file_name(&mut self, name: &str) -> String {
        self.clean(name)
            .replace(['\\', '/', ':', '*', '?', '"', '<', '>', '|'], "_")
    }

    /// Asks `rule` at every position and puts in what it gives.
    fn sub(
        &mut self,
        text: &[char],
        mut rule: impl FnMut(&mut Self, &[char], usize) -> Hit,
    ) -> Vec<char> {
        let mut out = Vec::with_capacity(text.len());
        let mut at = 0;
        while at < text.len() {
            match rule(self, text, at) {
                Some((end, put)) if end > at => {
                    out.extend(put);
                    at = end;
                }
                _ => {
                    out.push(text[at]);
                    at += 1;
                }
            }
        }
        out
    }

    fn hold(&mut self, placeholder: &str) -> Vec<char> {
        self.held.push(placeholder.to_string());
        let number = (self.held.len() - 1).to_string();
        let digits = number
            .bytes()
            .filter_map(|b| char::from_u32(DIGIT0 + u32::from(b - b'0')));
        std::iter::once(OPEN).chain(digits).chain([CLOSE]).collect()
    }

    fn put_back(&self, text: &[char]) -> String {
        let mut out = String::with_capacity(text.len());
        let mut number = None;
        for &c in text {
            match (c, number) {
                (OPEN, _) => number = Some(0),
                (CLOSE, Some(index)) => {
                    out.push_str(self.held.get(index).map_or("", String::as_str));
                    number = None;
                }
                (digit, Some(index)) => {
                    number = Some(index * 10 + (digit as u32 - DIGIT0) as usize)
                }
                (c, None) => out.push(c),
            }
        }
        out
    }

    /// `IPv4-2`: the number belongs to the value for the whole report.
    fn numbered(&mut self, kind: &'static str, value: String) -> String {
        let known = self.numbers.entry(kind).or_default();
        let next = known.len() + 1;
        format!("{kind}-{}", known.entry(value).or_insert(next))
    }

    fn number(&mut self, kind: &'static str, value: String) -> Vec<char> {
        let placeholder = self.numbered(kind, value);
        self.hold(&placeholder)
    }

    /// Replaces the value of a key that starts at `at` and whose value starts at `from`.
    fn value(
        &mut self,
        text: &[char],
        at: usize,
        from: usize,
        stop: Option<&str>,
        make: impl FnOnce(&mut Self, String) -> Vec<char>,
    ) -> Hit {
        let (start, end) = value_at(text, from, stop);
        let value: String = text[start..end].iter().collect();
        if value.is_empty() || is_one_of(&value, NO_VALUE) {
            return Some((end.max(from), text[at..end.max(from)].to_vec()));
        }
        Some((end, [&text[at..start], &make(self, value)].concat()))
    }

    fn url(&mut self, text: &[char], at: usize) -> Hit {
        let from = literal(text, at, "://")?;
        let end = run(text, from, |c| !c.is_whitespace() && !"\"'<>".contains(c));
        let cut = run(&text[..end], from, |c| c != '?' && c != '#');
        let host_end = run(&text[..cut], from, |c| c != '/');
        let mut out = text[at..from].to_vec();
        let login = text[from..host_end].iter().rposition(|&c| c == '@');
        if login.is_some() {
            out.extend(self.hold("LOGIN@"));
        }
        out.extend(&text[login.map_or(from, |i| from + i + 1)..cut]);
        if cut < end {
            out.extend(self.hold("?QUERY"));
        }
        Some((end, out))
    }

    /// The end of the home folder at `at`, in any case and with any kind of slashes on Windows.
    fn home_end(&self, text: &[char], at: usize) -> Option<usize> {
        if self.home.is_empty() {
            return None;
        }
        let end = if self.home.contains(&'\\') {
            let mut end = at;
            for (index, part) in self
                .home
                .split(|c| matches!(c, '\\' | '/'))
                .filter(|part| !part.is_empty())
                .enumerate()
            {
                if index > 0 {
                    end = slashes(text, end)?;
                }
                if !same(text.get(end..end + part.len())?, part) {
                    return None;
                }
                end += part.len();
            }
            end
        } else {
            text[at..]
                .starts_with(&self.home)
                .then_some(at + self.home.len())?
        };
        let more = |c: &char| c.is_alphanumeric() || matches!(c, '_' | '.' | '-');
        (!text.get(end).is_some_and(more)).then_some(end)
    }

    /// `C:\Users\NAME`. A name may have spaces; without a folder after it, it ends at punctuation.
    fn profile(&mut self, text: &[char], at: usize) -> Hit {
        let from = slashes(text, at)?;
        let word = literal_ci(text, from, "users")
            .or_else(|| literal_ci(text, from, "documents and settings"))?;
        let start = slashes(text, word)?;
        let whole = run(text, start, |c| !"\\/:*?\"<>|\r\n\t".contains(c));
        let mut end = whole;
        if !matches!(text.get(whole), Some('\\' | '/')) {
            end = run(&text[..whole], start + 1, |c| !"',;()[]{}".contains(c));
        }
        if whole == start {
            return None;
        }
        let name: String = text[start..end].iter().collect();
        if is_one_of(name.trim(), KEPT_PROFILES) {
            return None;
        }
        Some((end, [&text[at..start], &self.hold("USER")].concat()))
    }
}

/// One file for the report, or why it is not in it.
pub enum Part {
    Text(String),
    Json(Value),
    Missing(String),
}

/// The engine's reply to `log_tail` as a file for the report.
pub fn log_part(reply: Result<Value, BridgeError>) -> Part {
    match reply {
        Ok(data) => match data["text"].as_str() {
            Some(text) => Part::Text(text.to_string()),
            None => Part::Missing("the engine sent no text".into()),
        },
        // An engine from before this request.
        Err(error) if error.code == "unsupported_action" => {
            Part::Missing("this version of the engine cannot send it".into())
        }
        Err(error) => Part::Missing(error.message),
    }
}

/// The cleaned files of a report. Files that could not be read are listed with the reason in
/// `left-out.txt`.
pub fn report_entries(
    who: &Who,
    networks: &[String],
    parts: Vec<(&str, Part)>,
) -> Vec<(String, Vec<u8>)> {
    let mut cleaner = Cleaner::new(who);
    for name in networks {
        cleaner.add_network(name);
    }
    for (_, part) in &parts {
        match part {
            Part::Text(text) | Part::Missing(text) => cleaner.learn(text),
            Part::Json(value) => cleaner.learn_json(value),
        }
    }
    let mut entries = Vec::new();
    let mut left_out = String::new();
    for (name, part) in parts {
        let text = match part {
            Part::Text(text) => cleaner.clean(&text),
            Part::Json(value) => {
                serde_json::to_string_pretty(&cleaner.clean_json(&value)).unwrap_or_default()
            }
            Part::Missing(reason) => {
                left_out += &format!("{name}: {}\n", cleaner.clean(&reason));
                continue;
            }
        };
        entries.push((cleaner.file_name(name), text.into_bytes()));
    }
    if !left_out.is_empty() {
        let text = format!("These files are not in the report:\n\n{left_out}");
        entries.push(("left-out.txt".into(), text.into_bytes()));
    }
    entries
}

// ---- what the rules look for --------------------------------------------------------------------

fn lower(chars: &[char]) -> String {
    chars.iter().collect::<String>().to_lowercase()
}

fn is_one_of(text: &str, words: &[&str]) -> bool {
    words.contains(&text.to_lowercase().as_str())
}

fn same(a: &[char], b: &[char]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| a == b || fold(*a) == fold(*b))
}

/// The same for a capital and all its small letters, such as ı and i or ς and σ.
fn fold(c: char) -> char {
    let mut up = c.to_uppercase();
    let up = if up.len() == 1 { up.next() } else { None };
    up.unwrap_or(c).to_lowercase().next().unwrap_or(c)
}

/// The end of the run of characters from `at` that `keep` accepts.
fn run(text: &[char], at: usize, keep: impl Fn(char) -> bool) -> usize {
    let at = at.min(text.len());
    at + text[at..].iter().take_while(|c| keep(**c)).count()
}

fn literal(text: &[char], at: usize, word: &str) -> Option<usize> {
    let mut end = at;
    for c in word.chars() {
        if text.get(end) != Some(&c) {
            return None;
        }
        end += 1;
    }
    Some(end)
}

/// `word` is lower-case ASCII.
fn literal_ci(text: &[char], at: usize, word: &str) -> Option<usize> {
    let mut end = at;
    for c in word.chars() {
        if text.get(end).map(char::to_ascii_lowercase) != Some(c) {
            return None;
        }
        end += 1;
    }
    Some(end)
}

/// One slash, or the one to four backslashes of a path in a text that may be escaped.
fn slashes(text: &[char], at: usize) -> Option<usize> {
    if text.get(at) == Some(&'/') {
        return Some(at + 1);
    }
    let count = text
        .iter()
        .skip(at)
        .take(5)
        .take_while(|c| **c == '\\')
        .count();
    (1..=4).contains(&count).then_some(at + count)
}

fn before(text: &[char], at: usize) -> Option<char> {
    at.checked_sub(1).map(|i| text[i])
}

fn after_ascii_word(text: &[char], at: usize) -> bool {
    before(text, at).is_some_and(|c| c.is_ascii_alphanumeric())
}

/// Whether the text from `start` to `end` is not part of a longer word.
fn is_word(text: &[char], start: usize, end: usize) -> bool {
    let joined = |a: Option<char>, b: Option<char>| {
        a.is_some_and(char::is_alphanumeric) && b.is_some_and(char::is_alphanumeric)
    };
    !joined(before(text, start), text.get(start).copied())
        && !joined(before(text, end), text.get(end).copied())
}

fn is_sim(name: &str) -> bool {
    name.strip_prefix("sim:")
        .is_some_and(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit()))
}

/// `Testel` of `SIM 2 · Testel`.
fn without_sim(name: &str) -> &str {
    match name.split_once(" · ") {
        Some((sim, carrier)) if sim.starts_with("SIM ") => carrier,
        _ => name,
    }
}

/// Words that stand for a kind of network or an adapter, not for one person's network.
fn is_ordinary_network(name: &str) -> bool {
    let name = name.to_lowercase();
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
    const WORDS: &[&str] = &[
        "wi-fi",
        "wifi",
        "mobile data",
        "ethernet",
        "usb",
        "local area connection",
        "sim",
        "vpn",
    ];
    const ADAPTERS: &[&str] = &[
        "wlan",
        "swlan",
        "eth",
        "rmnet",
        "rmnet_data",
        "ccmni",
        "usb",
        "sim",
        "tun",
        "wg",
    ];
    WORDS.contains(&stem.trim_end()) || (stem.len() < name.len() && ADAPTERS.contains(&stem))
}

/// Where the value at `at` starts and ends. A quoted one ends at its quote. Any other ends at a
/// character of `stop` or the end of the line, or without `stop` at a space or punctuation.
fn value_at(text: &[char], at: usize, stop: Option<&str>) -> (usize, usize) {
    let quote = run(text, at, |c| c == '\\');
    if let Some(&mark @ ('"' | '\'')) = text.get(quote) {
        let escaped = quote > at;
        let start = quote + 1;
        let mut end = start;
        while end < text.len() && !matches!(text[end], '\r' | '\n') && text[end] != mark {
            if text[end] == '\\' {
                let after = run(text, end, |c| c == '\\');
                if escaped && text.get(after) == Some(&mark) {
                    break;
                }
                end = after + (after - end) % 2;
            } else {
                end += 1;
            }
        }
        return (start, end.min(text.len()));
    }
    let end = run(text, at, |c| match stop {
        Some(stop) => !"\r\n\"'".contains(c) && !stop.contains(c),
        None => !c.is_whitespace() && !"\"'<>,;&".contains(c),
    });
    (at, end)
}

/// The rest of a key: its closing quote and the `:` or `=`. Gives the start of the value and
/// whether it was a colon.
fn key_end(text: &[char], at: usize) -> Option<(usize, bool)> {
    let blank = |c: char| matches!(c, ' ' | '\t');
    let slashes = run(text, at, |c| c == '\\');
    let at = match text.get(slashes) {
        Some('"' | '\'') => slashes + 1,
        _ if slashes == at => at,
        _ => return None,
    };
    let sign = run(text, at, blank);
    let colon = *text.get(sign).filter(|c| matches!(c, ':' | '='))? == ':';
    let end = if text.get(sign + 1) == Some(&'=') {
        sign + 2
    } else {
        sign + 1
    };
    Some((run(text, end, blank), colon))
}

/// The start of the value after `token=` and the like, and whether it is the rest of the line.
fn secret_key(text: &[char], at: usize) -> Option<(usize, bool)> {
    SECRETS.iter().find_map(|word| {
        let (from, _) = key_end(text, literal_ci(text, at, word)?)?;
        Some((from, matches!(*word, "authorization" | "cookie")))
    })
}

/// The start of the value after `ssid=` or `SSID 1 : `, and whether it was a colon.
fn ssid_key(text: &[char], at: usize) -> Option<(usize, bool)> {
    let end = literal_ci(text, at, "ssid").filter(|_| !after_ascii_word(text, at))?;
    if text.get(end) == Some(&' ') {
        let number = run(text, end + 1, |c| c.is_ascii_digit());
        if number > end + 1
            && let Some(found) = key_end(text, number)
        {
            return Some(found);
        }
    }
    key_end(text, end)
}

fn token_end(text: &[char], at: usize) -> Option<usize> {
    if after_ascii_word(text, at) {
        return None;
    }
    let word = |c: char| c.is_ascii_alphanumeric();
    for start in ["rsk_", "rpk_"] {
        if let Some(from) = literal(text, at, start) {
            let end = run(text, from, |c| c.is_ascii_hexdigit());
            return (end > from).then_some(end);
        }
    }
    if let Some(from) = literal(text, at, "github_pat_") {
        let end = run(text, from, |c| word(c) || c == '_');
        return (end > from).then_some(end);
    }
    if literal(text, at, "gh").is_some()
        && text.get(at + 2).is_some_and(|c| "pousr".contains(*c))
        && text.get(at + 3) == Some(&'_')
    {
        let end = run(text, at + 4, word);
        return (end >= at + 14).then_some(end);
    }
    None
}

/// The end of the `eyJ….….…` that starts at `at`, or as the error how far there is none.
fn web_token_end(text: &[char], at: usize) -> Option<Result<usize, usize>> {
    let from = literal(text, at, "eyJ").filter(|_| !after_ascii_word(text, at))?;
    let part = |from: usize| {
        run(text, from, |c| {
            c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
        })
    };
    let next = |end: usize| {
        let from = literal(text, end, ".")?;
        Some(part(from)).filter(|end| *end > from)
    };
    let first = part(from);
    Some(match next(first).filter(|_| first > from) {
        Some(second) => Ok(next(second).unwrap_or(second)),
        None => Err(first),
    })
}

/// The start and the end of the secret after `Bearer ` or `Basic `. A login after `Basic` is
/// base64, which has capitals or digits inside: "basic functions" is no login.
fn bearer(text: &[char], at: usize) -> Option<(usize, usize)> {
    if after_ascii_word(text, at) {
        return None;
    }
    let word = |at: usize, word: &str| {
        let end = literal_ci(text, at, word)?;
        Some(run(text, end, |c| matches!(c, ' ' | '\t'))).filter(|from| *from > end)
    };
    let end = |from: usize| run(text, from, |c| !c.is_whitespace() && !"\"'<>,;".contains(c));
    if let Some(from) = word(at, "bearer") {
        return Some((from, end(from))).filter(|(from, end)| *end >= from + 8);
    }
    if let Some(from) = word(at, "authorization").and_then(|at| word(at, "basic")) {
        return Some((from, end(from))).filter(|(from, end)| end > from);
    }
    let from = word(at, "basic")?;
    let login = &text[from..run(text, from, |c| {
        c.is_ascii_alphanumeric() || matches!(c, '+' | '/')
    })];
    let mixed = |c: &char| c.is_ascii_uppercase() || c.is_ascii_digit();
    (login.len() >= 8 && login[1..].iter().any(mixed)).then(|| (from, end(from)))
}

/// The start of the name after a folder that holds the folders of people.
fn home_folders(text: &[char], at: usize) -> Option<usize> {
    literal(text, at, "/home/")
        .or_else(|| literal(text, at, "/run/media/"))
        .or_else(|| {
            let inside =
                |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | '~' | '-' | CLOSE);
            literal(text, at, "/media/").filter(|_| !before(text, at).is_some_and(inside))
        })
}

/// The start and the end of the name in a part of a URL, such as `%2Fhome%2FNAME`.
fn encoded_home(text: &[char], at: usize) -> Option<(usize, usize)> {
    let slash = |at| literal_ci(text, at, "%2f").or_else(|| literal_ci(text, at, "%5c"));
    let folder = slash(at)?;
    let from = ["home", "run%2fmedia", "users", "documents%20and%20settings"]
        .iter()
        .find_map(|name| slash(literal_ci(text, folder, name)?))?;
    let mut end = from;
    // The name may begin with a second slash: %2Fhome%2F%2FNAME.
    while text
        .get(end)
        .is_some_and(|c| !c.is_whitespace() && !"\"'<>:,;)&/\\".contains(*c))
        && (end == from || slash(end).is_none())
    {
        end += 1;
    }
    (end > from).then_some((from, end))
}

fn email_end(text: &[char], at: usize) -> Option<usize> {
    let local = |c: char| !c.is_whitespace() && !"@<>\"'(),;:\\/[]=".contains(c);
    if before(text, at).is_some_and(local) {
        return None;
    }
    let sign = run(text, at, local);
    if sign == at || text.get(sign) != Some(&'@') {
        return None;
    }
    let mut from = sign + 1;
    let mut found = None;
    loop {
        let end = run(text, from, |c| c.is_alphanumeric() || c == '-');
        if end == from || text.get(end) != Some(&'.') {
            return found;
        }
        from = end + 1;
        let letters = run(text, from, char::is_alphabetic);
        if letters >= from + 2 {
            found = Some(letters);
        }
    }
}

fn sid_end(text: &[char], at: usize) -> Option<usize> {
    let from = literal_ci(text, at, "s-1-")?;
    if before(text, at).is_some_and(|c| c.is_ascii_alphanumeric() || c == '-') {
        return None;
    }
    let start = literal(text, from, "5-21").or_else(|| literal(text, from, "12-1"))?;
    let mut end = start;
    while text.get(end) == Some(&'-') {
        let digits = run(text, end + 1, |c| c.is_ascii_digit());
        if digits == end + 1 {
            break;
        }
        end = digits;
    }
    (end > start).then_some(end)
}

/// `02:00:5e:00:53:01`, the same with `-`, or `0200.5e00.5301`.
fn mac_end(text: &[char], at: usize) -> Option<usize> {
    if text.get(at + 4) == Some(&'.') {
        let inside = |c: char| c.is_ascii_alphanumeric() || c == '.';
        let group = |from: usize| {
            (run(text, from, |c| c.is_ascii_hexdigit()) == from + 4).then_some(from + 4)
        };
        let second = group(literal(text, group(at)?, ".")?)?;
        let end = group(literal(text, second, ".")?)?;
        let next = literal(text, end, ".").unwrap_or(end);
        let goes_on = text.get(next).is_some_and(char::is_ascii_alphanumeric);
        return (!goes_on && !before(text, at).is_some_and(inside)).then_some(end);
    }
    let pair = |i: usize| (0..2).all(|n| text.get(i + n).is_some_and(char::is_ascii_hexdigit));
    let mark = *text.get(at + 2).filter(|c| matches!(c, ':' | '-'))?;
    if !pair(at) || after_ascii_word(text, at) {
        return None;
    }
    let (mut end, mut pairs, mut found) = (at + 2, 1, None);
    while text.get(end) == Some(&mark) && pair(end + 1) {
        end += 3;
        pairs += 1;
        if pairs >= 6 && !text.get(end).is_some_and(char::is_ascii_alphanumeric) {
            found = Some(end);
        }
    }
    found
}

fn ipv6(text: &[char], at: usize) -> Option<(usize, usize)> {
    let part = |c: char| c.is_ascii_hexdigit() || c == ':';
    if before(text, at).is_some_and(part) {
        return None;
    }
    let (mut start, mut end) = (at, run(text, at, part));
    let colon = text[start..end].iter().position(|&c| c == ':')?;
    if before(text, start).is_some_and(char::is_alphanumeric) {
        // "inet6:fe80::1", but not "core::fade"
        start += colon;
        if literal(text, start, "::").is_some() {
            return None;
        }
    }
    if text.get(start) == Some(&':') && literal(text, start, "::").is_none() {
        start += 1;
    }
    let groups_end = end;
    let mut tail = end;
    for _ in 0..3 {
        let from = literal(text, tail, ".").unwrap_or(tail);
        let digits = run(text, from, |c| c.is_ascii_digit());
        if from == tail || !(1..=3).contains(&(digits - from)) {
            tail = end;
            break;
        }
        tail = digits;
    }
    let mut groups = &text[start.min(groups_end)..groups_end];
    if tail > end && groups.last() != Some(&':') {
        end = tail;
    } else if groups.ends_with(&[':']) && !groups.ends_with(&[':', ':']) {
        end -= 1;
        groups = &groups[..groups.len() - 1];
    }
    let fits = !text.get(end).is_some_and(|c| c.is_alphanumeric());
    (fits && is_ipv6(groups)).then_some((start, end))
}

fn is_ipv6(groups: &[char]) -> bool {
    let text: String = groups.iter().collect();
    if text.matches("::").count() > 1 || text.contains(":::") {
        return false;
    }
    if text.split(':').any(|group| group.len() > 4) {
        return false;
    }
    let filled = text.split(':').filter(|group| !group.is_empty()).count();
    if text.contains("::") {
        (1..=7).contains(&filled)
    } else {
        filled >= 4
    }
}

fn ipv4_end(text: &[char], at: usize) -> Option<usize> {
    let digit = |c: char| c.is_ascii_digit();
    if before(text, at).is_some_and(digit)
        || (before(text, at) == Some('.') && at >= 2 && digit(text[at - 2]))
    {
        return None;
    }
    let mut from = at;
    for index in 0..4 {
        let end = run(text, from, digit);
        if !(1..=3).contains(&(end - from))
            || text[from..end]
                .iter()
                .collect::<String>()
                .parse::<u8>()
                .is_err()
        {
            return None;
        }
        if index == 3 {
            return Some(end);
        }
        from = literal(text, end, ".")?;
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn cases(kind: &str) -> Vec<Value> {
        let all: Value =
            serde_json::from_str(include_str!("../../../../tests/data/report_cleaning.json"))
                .unwrap();
        all[kind].as_array().unwrap().clone()
    }

    fn list(case: &Value, key: &str) -> Vec<String> {
        case[key].as_array().map_or(Vec::new(), |items| {
            items.iter().map(|i| i.as_str().unwrap().into()).collect()
        })
    }

    fn cleaner(case: &Value) -> Cleaner {
        let mut cleaner = Cleaner::new(&Who {
            home: case["home"].as_str().unwrap_or_default().into(),
            users: list(case, "users"),
            hosts: list(case, "hosts"),
        });
        for name in list(case, "carriers") {
            cleaner.add_name(&name, "CARRIER");
        }
        for name in list(case, "networks") {
            cleaner.add_network(&name);
        }
        cleaner
    }

    #[test]
    fn the_shared_texts_are_cleaned() {
        for case in cases("texts") {
            let mut cleaner = cleaner(&case);
            let texts = list(&case, "in");
            texts.iter().for_each(|text| cleaner.learn(text));
            let out: Vec<String> = texts.iter().map(|text| cleaner.clean(text)).collect();
            assert_eq!(out, list(&case, "out"), "{}", case["name"]);
        }
    }

    #[test]
    fn the_shared_file_names_are_cleaned() {
        for case in cases("file_names") {
            let mut cleaner = cleaner(&case);
            let out: Vec<String> = list(&case, "in")
                .iter()
                .map(|name| cleaner.file_name(name))
                .collect();
            assert_eq!(out, list(&case, "out"), "{}", case["name"]);
        }
    }

    #[test]
    fn the_shared_documents_are_cleaned() {
        for case in cases("json") {
            let mut cleaner = cleaner(&case);
            let documents = case["in"].as_array().unwrap();
            documents.iter().for_each(|doc| cleaner.learn_json(doc));
            let out: Vec<Value> = documents
                .iter()
                .map(|doc| cleaner.clean_json(doc))
                .collect();
            assert_eq!(Value::Array(out), case["out"], "{}", case["name"]);
        }
    }

    #[test]
    fn a_long_line_does_not_hang_the_report() {
        let who = Who {
            home: r"C:\Users\mira".into(),
            users: vec!["mira".into()],
            hosts: vec!["DESK-7".into()],
        };
        let size = 256 * 1024;
        let mut texts: Vec<String> = [
            "x",
            "a",
            "1",
            ":",
            "\\",
            "@",
            "token=\"\\",
            "/Users/",
            "a@",
            "1.",
            "ssid=",
            "eyJ-",
            "eyJ.",
            "%2Fhome%2F",
            "%2F",
            "/media/",
            "0200.",
        ]
        .iter()
        .map(|piece| piece.repeat(size / piece.len()))
        .collect();
        texts.push(
            (0..size / 20)
                .map(|n| format!("ssid=name{n} name{n}\n"))
                .collect(),
        );
        texts.push(
            (0..size / 32)
                .map(|n| format!("notice: name{n} is gone\n"))
                .collect(),
        );
        let start = std::time::Instant::now();
        for text in texts {
            let began = std::time::Instant::now();
            let mut cleaner = Cleaner::new(&who);
            cleaner.learn(&text);
            cleaner.clean(&text);
            let (took, piece) = (began.elapsed(), text.chars().take(20).collect::<String>());
            assert!(took.as_secs() < 10, "{piece}: {took:?}");
        }
        assert!(start.elapsed().as_secs() < 40);
    }

    #[test]
    fn names_beyond_the_limit_are_still_replaced_after_their_key() {
        let numbered: String = (0..500).map(|n| format!("ssid=name{n};")).collect();
        let text = "ssid=null;".repeat(500) + &numbered;
        let mut cleaner = Cleaner::default();
        cleaner.add_network("Den");
        cleaner.learn(&text);
        assert!(!cleaner.clean(&text).contains("name"));
        assert_eq!(
            cleaner.clean("Den name1 name499"),
            "NETWORK-501 NETWORK-2 name499"
        );
    }

    #[test]
    fn the_report_says_why_a_log_is_missing() {
        let text = |part: Part| match part {
            Part::Text(text) => format!("text: {text}"),
            Part::Missing(reason) => format!("missing: {reason}"),
            Part::Json(_) => "json".into(),
        };
        let sent = log_part(Ok(json!({"text": "ready", "cut": false})));
        assert_eq!(text(sent), "text: ready");
        let off = "The InterMux engine is not running.";
        let old = "this version of the engine cannot send it";
        for (code, message, reason) in [
            ("engine_unavailable", off, off),
            ("unsupported_action", "unknown action: log_tail", old),
        ] {
            let part = log_part(Err(BridgeError::new(code, message)));
            assert_eq!(text(part), format!("missing: {reason}"));
        }
    }

    /// Every file of a report, with the same placeholders in all of them.
    #[test]
    fn nothing_personal_is_left_in_a_report() {
        let who = Who {
            home: r"C:\Users\mira".into(),
            users: vec!["mira".into()],
            hosts: vec!["DESK-7".into()],
        };
        let sid = "S-1-5-21-1000-2000-3000-1001";
        let entries = report_entries(
            &who,
            &["Alte Muehle".into()],
            vec![
                (
                    "bridge.log",
                    Part::Text(format!(
                        "could not start C:\\Users\\mira\\x.exe for {sid} on DESK-7, left Alte Muehle"
                    )),
                ),
                (
                    "engine.log",
                    Part::Text("dial 192.0.2.10:443 from 02-00-5E-00-53-01 failed".into()),
                ),
                (
                    "setup.log",
                    Part::Missing(r"C:\Users\mira\setup.log: access denied".into()),
                ),
                (
                    "engine-interfaces.json",
                    Part::Json(json!({"interfaces": [{"name": "Wi-Fi", "kind": "wifi",
                        "ssid": "Blaue Tuer", "mac": "02:00:5e:00:53:01",
                        "ipv4_cidrs": ["192.0.2.10/24"]}]})),
                ),
                (
                    "engine-status.json",
                    Part::Json(json!({"pins": [{"owner_sid": sid, "network": "Blaue Tuer",
                        "app": r"C:\Users\mira\x.exe"}]})),
                ),
            ],
        );
        let find = |name: &str| {
            let (_, data) = entries.iter().find(|(n, _)| n == name).expect(name);
            String::from_utf8(data.clone()).unwrap()
        };
        assert_eq!(
            find("bridge.log"),
            r"could not start ~\x.exe for SID-1 on HOST, left NETWORK-1"
        );
        assert_eq!(find("engine.log"), "dial IPv4-1:443 from MAC-1 failed");
        assert_eq!(
            find("left-out.txt"),
            "These files are not in the report:\n\nsetup.log: ~\\setup.log: access denied\n"
        );
        let interfaces: Value = serde_json::from_str(&find("engine-interfaces.json")).unwrap();
        let wifi = &interfaces["interfaces"][0];
        assert_eq!(wifi["ipv4_cidrs"][0], "IPv4-1/24");
        assert_eq!(wifi["mac"], "MAC-1");
        assert_eq!(wifi["ssid"], "NETWORK-2");
        let status: Value = serde_json::from_str(&find("engine-status.json")).unwrap();
        assert_eq!(status["pins"][0]["owner_sid"], "SID-1");
        assert_eq!(status["pins"][0]["network"], "NETWORK-2");
        for (name, data) in &entries {
            let text = String::from_utf8_lossy(data).to_lowercase();
            for secret in [
                "mira", "desk-7", "192.0.2", "5e", "s-1-5", "blaue", "muehle",
            ] {
                assert!(!text.contains(secret), "{secret} in {name}: {text}");
            }
        }
    }
}

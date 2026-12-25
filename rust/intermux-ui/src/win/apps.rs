//! The apps window: Start menu shortcuts, resolved to the program they start, plus recent apps.

use super::paths;
use crate::wincore::history::History;
use crate::wincore::launch::{extension_is, file_name, file_stem, is_uninstaller};
use crate::wincore::lnk;
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::Path;

const MAX_LNK_BYTES: u64 = 256 * 1024;
const MAX_DEPTH: usize = 6;
const MAX_SHORTCUTS: usize = 5000;

/// A program a Start menu shortcut starts.
#[derive(Debug, Clone, PartialEq)]
pub struct StartApp {
    pub name: String,
    pub exe: String,
    pub arguments: String,
    pub working_dir: Option<String>,
}

pub fn env_lookup(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|value| !value.is_empty())
}

fn collect(dir: &Path, depth: usize, found: &mut Vec<StartApp>) {
    if depth > MAX_DEPTH || found.len() >= MAX_SHORTCUTS {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect(&path, depth + 1, found);
            continue;
        }
        let text = path.to_string_lossy().into_owned();
        if !extension_is(&text, "lnk") || entry.metadata().map_or(true, |m| m.len() > MAX_LNK_BYTES)
        {
            continue;
        }
        if let Some(app) = read_shortcut(&path) {
            found.push(app);
        }
    }
}

/// The program a `.lnk` file starts, when it starts an executable.
pub fn read_shortcut(path: &Path) -> Option<StartApp> {
    let data = std::fs::read(path).ok()?;
    let shortcut = lnk::parse(&data)?;
    let text = path.to_string_lossy().into_owned();
    let dir = path
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let resolved = shortcut.resolve(&dir, env_lookup)?;
    if !extension_is(&resolved.exe, "exe") {
        return None;
    }
    let name = file_stem(&text).to_string();
    if is_uninstaller(&name, &resolved.exe) {
        return None;
    }
    Some(StartApp {
        name,
        exe: resolved.exe,
        arguments: resolved.arguments,
        working_dir: resolved.working_dir,
    })
}

/// Every launchable Start menu shortcut of this PC and this user, one per program.
pub fn scan() -> Vec<StartApp> {
    let mut found = Vec::new();
    for dir in paths::start_menu_dirs() {
        collect(&dir, 0, &mut found);
    }
    // "InterMux tray" starts the same program as "InterMux".
    found.retain(|app| {
        app.arguments != "--tray" || !file_name(&app.exe).eq_ignore_ascii_case("InterMux.exe")
    });
    let mut seen = HashSet::new();
    found.retain(|app| seen.insert(app.exe.to_lowercase()));
    found.sort_by_key(|app| app.name.to_lowercase());
    found
}

/// Why `path` cannot be routed, or an empty string when it can.
pub fn unbindable_reason(path: &str) -> String {
    if !extension_is(path, "exe") {
        return "Only .exe programs can be routed.".into();
    }
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_file() => String::new(),
        Ok(_) => "This is not a program file.".into(),
        Err(_) => "This program was not found.".into(),
    }
}

fn entry(name: &str, path: &str, recent: bool) -> Value {
    let reason = unbindable_reason(path);
    json!({
        "name": name, "path": path, "description": "", "icon": null,
        "bindable": reason.is_empty(), "reason": reason, "recent": recent,
    })
}

/// The `apps` reply: installed apps (recent ones first), then recent apps that are no longer in
/// the Start menu.
pub fn installed(history: &History) -> Vec<Value> {
    let mut rows: Vec<Value> = scan()
        .iter()
        .map(|app| entry(&app.name, &app.exe, history.find(&app.exe).is_some()))
        .collect();
    let known: HashSet<String> = rows
        .iter()
        .filter_map(|r| r["path"].as_str().map(str::to_lowercase))
        .collect();
    for item in &history.items {
        if !known.contains(&item.app.to_lowercase()) {
            rows.push(entry(&item.name, &item.app, true));
        }
    }
    for row in &mut rows {
        if let Some(previous) = row["path"].as_str().and_then(|path| history.find(path)) {
            row["recent_iface"] = json!(previous.iface);
            row["recent_dns"] = json!(previous.dns);
        }
    }
    let order = |row: &Value| {
        row["path"]
            .as_str()
            .and_then(|path| {
                history
                    .items
                    .iter()
                    .position(|item| item.app.eq_ignore_ascii_case(path))
            })
            .unwrap_or(history.items.len())
    };
    rows.sort_by_key(order);
    rows
}

/// One app for the New binding form: an `.exe` or a shortcut to one.
pub fn resolve(path: &str, history: &History) -> Value {
    let mut target = path.to_string();
    let mut name = String::new();
    if extension_is(path, "lnk") {
        if let Some(app) = read_shortcut(Path::new(path)) {
            target = app.exe;
            name = app.name;
        }
    }
    if let Some(app) = scan()
        .into_iter()
        .find(|app| app.exe.eq_ignore_ascii_case(&target))
    {
        name = app.name;
    }
    let previous = history.find(&target);
    if name.is_empty() {
        name = previous.map_or_else(|| file_name(&target).to_string(), |item| item.name.clone());
    }
    let mut row = entry(&name, &target, previous.is_some());
    if let Some(previous) = previous {
        row["recent_iface"] = json!(previous.iface);
        row["recent_dns"] = json!(previous.dns);
    }
    row
}

/// The arguments and working folder of the Start menu shortcut for `exe`, when there is one.
pub fn shortcut_for(exe: &str) -> Option<StartApp> {
    scan()
        .into_iter()
        .find(|app| app.exe.eq_ignore_ascii_case(exe))
}

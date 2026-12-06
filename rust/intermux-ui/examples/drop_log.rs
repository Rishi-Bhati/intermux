//! A window that logs file drops, for testing drags from the desktop, the app menu or a file
//! manager by hand: `cargo run --example drop_log`.
//!
//! The left zone takes apps as the routes page will (`.desktop`, `.exe`, `.lnk` and files with an
//! execute bit; a KDE `applications:` link arrives ending in `.desktop`), the right zone takes
//! anything, and a drop elsewhere lands on the window. Each line on stdout is one step:
//! `hover <zone> on|off`, then `drop <zone> at <x>,<y>: <paths> -> <app paths>`.

use std::io::Write;
use std::path::{Path, PathBuf};

use rune::tok::{self, radius, space, type_};
use rune::{AppSpec, Color, Cx, El, Tx, col, row, text};

#[allow(dead_code)]
#[path = "../src/dropped.rs"]
mod dropped;

#[derive(Default)]
struct State {
    over: Option<&'static str>,
    last: String,
}

fn log(line: String) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
    let _ = out.flush();
}

fn is_app(path: &Path) -> bool {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(ext.as_str(), "desktop" | "exe" | "lnk") || executable(path)
}

#[cfg(unix)]
fn executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn executable(_: &Path) -> bool {
    false
}

fn list(paths: &[PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.display().to_string())
        .collect::<Vec<_>>()
        .join(", ")
}

fn dropped(s: &mut State, zone: &'static str, files: &[PathBuf], tx: &mut Tx) {
    let at = tx.drop_point().map_or_else(
        || "?".to_owned(),
        |p| format!("{:.0},{:.0}", p.window_x, p.window_y),
    );
    let line = format!(
        "drop {zone} at {at}: {} -> {}",
        list(files),
        list(&dropped::app_paths(files))
    );
    log(line.clone());
    s.last = line;
}

fn zone(s: &State, accent: Color, key: &'static str, title: &str) -> El {
    let t = tok::theme(true);
    let over = s.over == Some(key);
    col()
        .key(key)
        .size(240.0, 140.0)
        .padding(space::S3)
        .radius(radius::LG)
        .center()
        .fill(if over { accent.alpha(0.18) } else { t.card })
        .border(
            if over { 2.0 } else { 1.0 },
            if over { accent } else { t.card_border },
        )
        .child(text(title).font(type_::TITLE).color(t.text))
        .on_drop_files(move |s: &mut State, files, tx| dropped(s, key, files, tx))
        .on_drop_hover(move |s: &mut State, over, _| {
            log(format!("hover {key} {}", if over { "on" } else { "off" }));
            if over {
                s.over = Some(key);
            } else if s.over == Some(key) {
                s.over = None;
            }
        })
}

fn view(s: &State, cx: &mut Cx<State>) -> El {
    let t = tok::theme(true);
    let accent = cx.accent();
    let status = if s.last.is_empty() {
        "Drag an app or a file onto a zone".to_owned()
    } else {
        s.last.clone()
    };
    col()
        .w_full()
        .h_full()
        .center()
        .gap(space::S6)
        .fill(t.bg)
        .child(
            row()
                .gap(space::S3)
                .child(zone(s, accent, "apps", "Apps").accepts_files(is_app))
                .child(zone(s, accent, "anything", "Anything")),
        )
        .child(text(status).font(type_::BODY).color(t.text_secondary))
        .on_drop_files(|s: &mut State, files, tx| dropped(s, "window", files, tx))
}

fn main() {
    rune::run(AppSpec::new(
        "Drop log",
        (600.0, 300.0),
        State::default,
        view,
    ));
}

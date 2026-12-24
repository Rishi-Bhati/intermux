//! Is the engine there? Installed files, the service, and the installed version against the
//! version carried inside this exe. The window shows its setup screen while `needs_setup` holds.

use super::{paths, payload, service};
use crate::wincore::engine_api::SERVICE_NAME;
use crate::wincore::snapshot::EngineState;
use crate::wincore::text::engine_version_of;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, SystemTime};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// What `intermux-net.exe version` printed for an installed file, remembered per (size, mtime) so
/// the one-second snapshot does not start a process every time.
struct Cached {
    size: u64,
    modified: Option<SystemTime>,
    version: Option<String>,
}

static CACHE: Mutex<Option<Cached>> = Mutex::new(None);

fn run_version(exe: &std::path::Path) -> Option<String> {
    let mut child = Command::new(exe)
        .arg("version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .ok()?;
    let deadline = std::time::Instant::now() + VERSION_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(20))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let output = child.wait_with_output().ok()?;
    engine_version_of(&String::from_utf8_lossy(&output.stdout))
}

/// The version of the installed engine file, `None` when it is missing or does not answer.
pub fn installed_version() -> Option<String> {
    let exe = paths::installed_engine();
    let meta = std::fs::metadata(&exe).ok()?;
    let (size, modified) = (meta.len(), meta.modified().ok());
    let mut cache = CACHE.lock().ok()?;
    if let Some(cached) = cache
        .as_ref()
        .filter(|c| c.size == size && c.modified == modified)
    {
        return cached.version.clone();
    }
    let version = run_version(&exe);
    *cache = Some(Cached {
        size,
        modified,
        version: version.clone(),
    });
    version
}

/// The state of the engine on this PC, read with the rights of a normal user.
pub fn engine_state() -> EngineState {
    // Development shortcut: pretend the engine is installed and current.
    if std::env::var_os("INTERMUX_SKIP_SETUP_CHECK").is_some() {
        let version =
            (!payload::ENGINE_VERSION.is_empty()).then(|| payload::ENGINE_VERSION.to_string());
        return EngineState {
            installed: true,
            running: true,
            version,
            needs_setup: false,
        };
    }
    let status = service::status(SERVICE_NAME).unwrap_or(service::Status::Missing);
    // The service alone is not enough: a System Restore can remove the files and keep the
    // service, and the engine cannot capture anything without wintun.dll beside it.
    let installed = status != service::Status::Missing
        && paths::installed_engine().is_file()
        && paths::installed_wintun().is_file();
    let running = status == service::Status::Running;
    let version = if installed { installed_version() } else { None };
    let mut state = EngineState::assess(installed, running, version, payload::ENGINE_VERSION);
    // An installed engine that never answers `version` is damaged: set it up again.
    if installed && state.version.is_none() {
        state.needs_setup = true;
    }
    state
}

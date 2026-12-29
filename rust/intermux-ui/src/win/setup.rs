//! `InterMux.exe --setup` and `--uninstall`: the only code that writes to Program Files, creates
//! the service and edits the registry. Both run elevated; without elevation they ask for it first.

use super::log::Log;
use super::security::{Descriptor, RealDisk};
use super::{autostart, paths, payload, pipe, service, shell, token, tray, wide};
use crate::wincore::engine_api::{SERVICE_NAME, ping_version};
use crate::wincore::text::{result_sddl, setup_failure};
use crate::wincore::trust::{self, FILE_SDDL};
use serde_json::json;
use std::ffi::c_void;
use std::io::Write;
use std::os::windows::io::{FromRawHandle, RawHandle};
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};
use windows::Win32::Foundation::{ERROR_SERVICE_DOES_NOT_EXIST, WIN32_ERROR};
use windows::Win32::Security::DACL_SECURITY_INFORMATION;
use windows::Win32::Storage::FileSystem::{
    CREATE_NEW, CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_GENERIC_WRITE, FILE_SHARE_READ,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize, IPersistFile,
};
use windows::Win32::System::Registry::{
    HKEY, HKEY_LOCAL_MACHINE, KEY_WRITE, REG_DWORD, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey,
    RegCreateKeyExW, RegDeleteKeyW, RegSetValueExW,
};
use windows::Win32::System::Services::{
    ChangeServiceConfig2W, ChangeServiceConfigW, ControlService, CreateServiceW, DeleteService,
    OpenSCManagerW, OpenServiceW, SC_ACTION, SC_ACTION_RESTART, SC_ACTION_RUN_COMMAND,
    SC_MANAGER_ALL_ACCESS, SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CONFIG_DESCRIPTION,
    SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONFIG_FAILURE_ACTIONS_FLAG, SERVICE_CONTROL_STOP,
    SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL, SERVICE_FAILURE_ACTIONS_FLAG,
    SERVICE_FAILURE_ACTIONSW, SERVICE_STATUS, SERVICE_WIN32_OWN_PROCESS, SetServiceObjectSecurity,
};
use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
use windows::core::{BOOL, Interface, PCWSTR, PWSTR};

const UNINSTALL_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\InterMux";
const DISPLAY_NAME: &str = "InterMux Engine";
const DESCRIPTION: &str = "Routes the apps you choose through the network adapter you choose.";
/// Everyone signed in may read the service and start it; only administrators change or stop it.
const SERVICE_SDDL: &str = "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)(A;;CCLCSWRPLORC;;;AU)";
/// Exit status when the process lacks an administrator token.
const NOT_ELEVATED: u8 = 5;
/// Exit status when the engine's folder in ProgramData cannot be made safe. There is no file for
/// the reason then: it would be in that folder.
const FOLDER_NOT_SAFE: u8 = 6;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;
const STOP_WAIT: Duration = Duration::from_secs(20);
const START_WAIT: Duration = Duration::from_secs(25);
const TRAY_WAIT: Duration = Duration::from_secs(5);
/// How long an uninstall waits for programs that still run from the InterMux folder: a tray in
/// another user's session closes by itself when it sees that the engine is gone.
const FOLDER_WAIT: Duration = Duration::from_secs(25);

fn quoted(path: &Path) -> String {
    format!("\"{}\"", path.display())
}

fn win32(error: WIN32_ERROR, what: &str) -> Result<(), String> {
    if error.0 == 0 {
        Ok(())
    } else {
        Err(format!("{what} failed (Windows error {})", error.0))
    }
}

fn api<T>(result: windows::core::Result<T>, what: &str) -> Result<T, String> {
    result.map_err(|e| format!("{what} failed: {e}"))
}

/// `--quiet` suppresses the final message box (used by automated runs).
fn is_quiet() -> bool {
    std::env::args().any(|arg| arg == "--quiet")
}

/// Runs the elevated copy of this exe with `flag` and returns its exit code.
fn relaunch_elevated(flag: &str) -> u8 {
    // A copy that was already relaunched and still has no administrator token must not loop.
    if std::env::args().any(|arg| arg == "--elevated") {
        return NOT_ELEVATED;
    }
    let Ok(exe) = std::env::current_exe() else {
        return 1;
    };
    let quiet = if is_quiet() { " --quiet" } else { "" };
    match shell::run_elevated(&exe, &format!("{flag} --elevated{quiet}")) {
        Ok(code) => code.min(255) as u8,
        Err(_) => 1,
    }
}

/// A short reason for a setup exit code, for the message the window shows.
pub fn describe_exit(code: u32) -> &'static str {
    match code {
        0 => "success",
        1 => "an error (details below)",
        5 => "missing administrator permission",
        6 => {
            "an unsafe InterMux folder in ProgramData that could not be moved away; restart the PC and try again"
        }
        _ => "an unexpected status",
    }
}

/// Makes the engine's folder safe before anything in it is read or written, and opens the log there.
fn open_folder() -> Result<Log, String> {
    let folder = paths::machine_dir();
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let replaced = trust::secure(&RealDisk, &folder, now).or_else(|_| {
        // A folder with open files cannot be moved, and a running engine keeps its log open.
        if let Some(engine) = open_service(&open_manager()?)? {
            stop_service(&engine)?;
        }
        trust::secure(&RealDisk, &folder, now)
    })?;
    let log = Log::in_engine_folder(&paths::setup_log());
    if let Some(reason) = replaced {
        log.line(&format!("the old folder was not InterMux's own: {reason}"));
        if let Some(old) = trust::old_folder(&reason)
            && let Err(error) = write_new_with(&paths::replaced_note(), FILE_SDDL, old.as_bytes())
        {
            log.line(&format!("the window will not say so: {error}"));
        }
    }
    Ok(log)
}

pub fn run_setup() -> u8 {
    super::keep_std_handles();
    if !token::is_elevated() {
        // Setup closes a running tray to replace its file; only this side may start it again, with
        // the user's own rights.
        let had_tray = tray::is_running();
        let code = relaunch_elevated("--setup");
        if had_tray {
            tray::start();
        }
        return code;
    }
    let log = match open_folder() {
        Ok(log) => log,
        Err(error) => {
            eprintln!("{error}");
            return FOLDER_NOT_SAFE;
        }
    };
    let _ = std::fs::remove_file(paths::setup_result());
    let started = SystemTime::now();
    log.line(&format!(
        "setup of InterMux {} with engine {}",
        env!("CARGO_PKG_VERSION"),
        payload::ENGINE_VERSION
    ));
    match install(&log) {
        Ok(()) => {
            log.line("setup finished");
            0
        }
        Err(message) => {
            log.line(&format!("error: {message}"));
            if let Err(error) = tell_starter(&message, started) {
                log.line(&format!("could not pass the error on: {error}"));
            }
            1
        }
    }
}

/// Leaves the error for the window that started this setup (`--for SID`). `setup.log` and
/// `engine.log` are for administrators only, and the window is not one.
fn tell_starter(message: &str, started: SystemTime) -> Result<(), String> {
    let args: Vec<String> = std::env::args().collect();
    let Some(sid) = args.iter().skip_while(|arg| *arg != "--for").nth(1) else {
        return Ok(());
    };
    let sddl = result_sddl(sid).ok_or("not a user's SID")?;
    let engine_log = std::fs::metadata(paths::engine_log())
        .and_then(|m| m.modified())
        .is_ok_and(|at| at >= started)
        .then(|| std::fs::read(paths::engine_log()).unwrap_or_default())
        .unwrap_or_default();
    let text = setup_failure(message, &String::from_utf8_lossy(&engine_log));
    write_new_with(&paths::setup_result(), &sddl, text.as_bytes())
}

/// Creates `path` with the permissions of `sddl`; it must not exist yet.
fn write_new_with(path: &Path, sddl: &str, data: &[u8]) -> Result<(), String> {
    let name = wide(path.as_os_str());
    let descriptor = api(
        Descriptor::from_sddl(sddl),
        "reading the permissions of the file",
    )?;
    let attributes = descriptor.attributes();
    // SAFETY: the name, the attributes and the descriptor live through the call.
    let opened = unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            FILE_GENERIC_WRITE.0,
            FILE_SHARE_READ,
            Some(&attributes),
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            None,
        )
    };
    let handle = api(opened, "creating the file")?;
    // SAFETY: the handle is new, owned here and handed to the File.
    let mut file = unsafe { std::fs::File::from_raw_handle(handle.0 as RawHandle) };
    file.write_all(data)
        .map_err(|e| format!("could not write the file: {e}"))
}

pub fn run_uninstall() -> u8 {
    if !token::is_elevated() {
        return relaunch_elevated("--uninstall");
    }
    // InterMux goes away even when the folder is somebody else's; then there is no log.
    let log = open_folder().unwrap_or_else(|_| Log::none());
    log.line("uninstall");
    match uninstall(&log) {
        Ok(()) => {
            drop(log); // it is open, and in the folder that goes now
            let _ = std::fs::remove_dir_all(paths::machine_dir());
            if !is_quiet() {
                shell::message(
                    "InterMux",
                    "InterMux was removed. Your own data in %LOCALAPPDATA%\\InterMux (history, browser profiles, reports) was left in place; delete that folder if you do not need it.",
                );
            }
            0
        }
        Err(message) => {
            log.line(&format!("error: {message}"));
            1
        }
    }
}

// ---- files ----

/// Writes `data` next to `target` and moves it into place; a file in use is moved aside first.
fn replace_file(target: &Path, data: &[u8]) -> Result<(), String> {
    let new = target.with_extension("new");
    std::fs::write(&new, data).map_err(|e| format!("could not write {}: {e}", new.display()))?;
    if std::fs::rename(&new, target).is_ok() {
        return Ok(());
    }
    // Clear away copies moved aside earlier; one that still runs (a tray in another session) stays,
    // and this one gets the next free name.
    let aside: Vec<_> = (0..10)
        .map(|n| target.with_extension(format!("old{n}")))
        .collect();
    for old in aside.iter().chain([&target.with_extension("old")]) {
        let _ = std::fs::remove_file(old);
    }
    let old = aside.iter().find(|old| !old.exists()).unwrap_or(&aside[0]);
    if target.exists() {
        std::fs::rename(target, old)
            .map_err(|e| format!("could not replace {}: {e}", target.display()))?;
    }
    std::fs::rename(&new, target)
        .map_err(|e| format!("could not place {}: {e}", target.display()))?;
    let _ = std::fs::remove_file(&old);
    Ok(())
}

fn copy_self(target: &Path) -> Result<(), String> {
    let me = std::env::current_exe().map_err(|e| format!("cannot find this exe: {e}"))?;
    if me.canonicalize().ok() == target.canonicalize().ok() && target.exists() {
        return Ok(());
    }
    let data = std::fs::read(&me).map_err(|e| format!("could not read {}: {e}", me.display()))?;
    replace_file(target, &data)
}

// ---- the service ----

fn open_manager() -> Result<service::Scm, String> {
    // SAFETY: null machine and database select the local active database.
    api(
        unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_ALL_ACCESS) },
        "opening the service manager",
    )
    .map(service::Scm)
}

fn open_service(manager: &service::Scm) -> Result<Option<service::Scm>, String> {
    let name = wide(SERVICE_NAME);
    // SAFETY: `name` is NUL terminated and outlives the call.
    match unsafe { OpenServiceW(manager.0, PCWSTR(name.as_ptr()), SERVICE_ALL_ACCESS) } {
        Ok(handle) => Ok(Some(service::Scm(handle))),
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(None),
        Err(e) => Err(format!("opening the service failed: {e}")),
    }
}

fn stop_service(handle: &service::Scm) -> Result<(), String> {
    let mut status = SERVICE_STATUS::default();
    // SAFETY: the handle is valid and `status` is a valid out structure; a stopped service answers with an error we ignore.
    let _ = unsafe { ControlService(handle.0, SERVICE_CONTROL_STOP, &mut status) };
    let deadline = Instant::now() + STOP_WAIT;
    while Instant::now() < deadline {
        if service::status(SERVICE_NAME)
            .is_ok_and(|s| matches!(s, service::Status::Stopped | service::Status::Missing))
        {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Err("the InterMux engine service did not stop".into())
}

fn secure_service(handle: &service::Scm) -> Result<(), String> {
    let descriptor = api(
        Descriptor::from_sddl(SERVICE_SDDL),
        "reading the service permissions",
    )?;
    // SAFETY: the handle has WRITE_DAC rights (SERVICE_ALL_ACCESS) and the descriptor is valid.
    let result = unsafe {
        SetServiceObjectSecurity(handle.0, DACL_SECURITY_INFORMATION, descriptor.pointer())
    };
    api(result, "setting the service permissions")
}

fn describe_service(handle: &service::Scm, engine: &Path) -> Result<(), String> {
    let mut description = wide(DESCRIPTION);
    let info = SERVICE_DESCRIPTIONW {
        lpDescription: PWSTR(description.as_mut_ptr()),
    };
    // SAFETY: `info` points at live buffers for the duration of the call.
    api(
        unsafe {
            ChangeServiceConfig2W(
                handle.0,
                SERVICE_CONFIG_DESCRIPTION,
                Some(&info as *const _ as *const c_void),
            )
        },
        "setting the service description",
    )?;
    // Restart twice, then run `recover` so the routes and the adapter go back to normal.
    let mut command = wide(format!("{} recover", quoted(engine)));
    let mut actions = [
        SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: 5_000,
        },
        SC_ACTION {
            Type: SC_ACTION_RESTART,
            Delay: 15_000,
        },
        SC_ACTION {
            Type: SC_ACTION_RUN_COMMAND,
            Delay: 0,
        },
    ];
    let failure = SERVICE_FAILURE_ACTIONSW {
        dwResetPeriod: 86_400,
        lpRebootMsg: PWSTR::null(),
        lpCommand: PWSTR(command.as_mut_ptr()),
        cActions: actions.len() as u32,
        lpsaActions: actions.as_mut_ptr(),
    };
    // SAFETY: `failure` and the buffers it points to live through the call.
    api(
        unsafe {
            ChangeServiceConfig2W(
                handle.0,
                SERVICE_CONFIG_FAILURE_ACTIONS,
                Some(&failure as *const _ as *const c_void),
            )
        },
        "setting the service recovery actions",
    )?;
    // A non-zero exit of the service restarts it too, not only a crash.
    let flag = SERVICE_FAILURE_ACTIONS_FLAG {
        fFailureActionsOnNonCrashFailures: BOOL(1),
    };
    // SAFETY: `flag` lives through the call.
    api(
        unsafe {
            ChangeServiceConfig2W(
                handle.0,
                SERVICE_CONFIG_FAILURE_ACTIONS_FLAG,
                Some(&flag as *const _ as *const c_void),
            )
        },
        "setting the service restart flag",
    )
}

fn install_service(manager: &service::Scm, engine: &Path) -> Result<service::Scm, String> {
    let binary = wide(format!("{} service run", quoted(engine)));
    let display = wide(DISPLAY_NAME);
    let name = wide(SERVICE_NAME);
    // SAFETY: every string is NUL terminated and outlives the call; null optional strings mean "none"/LocalSystem.
    unsafe {
        match open_service(manager)? {
            Some(existing) => {
                api(
                    ChangeServiceConfigW(
                        existing.0,
                        SERVICE_WIN32_OWN_PROCESS,
                        SERVICE_AUTO_START,
                        SERVICE_ERROR_NORMAL,
                        PCWSTR(binary.as_ptr()),
                        PCWSTR::null(),
                        None,
                        PCWSTR::null(),
                        PCWSTR::null(),
                        PCWSTR::null(),
                        PCWSTR(display.as_ptr()),
                    ),
                    "updating the service",
                )?;
                Ok(existing)
            }
            None => api(
                CreateServiceW(
                    manager.0,
                    PCWSTR(name.as_ptr()),
                    PCWSTR(display.as_ptr()),
                    SERVICE_ALL_ACCESS,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    PCWSTR(binary.as_ptr()),
                    PCWSTR::null(),
                    None,
                    PCWSTR::null(),
                    PCWSTR::null(),
                    PCWSTR::null(),
                ),
                "creating the service",
            )
            .map(service::Scm),
        }
    }
}

// ---- Start menu shortcut and the Apps & features entry ----

fn create_shortcut(
    link_path: &Path,
    target: &Path,
    arguments: &str,
    description: &str,
) -> Result<(), String> {
    if let Some(dir) = link_path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // SAFETY: COM is initialised for this thread and released before returning; every string outlives its call.
    unsafe {
        let started = CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok();
        let result = (|| -> windows::core::Result<()> {
            let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
            let target_w = wide(target.as_os_str());
            link.SetPath(PCWSTR(target_w.as_ptr()))?;
            let dir_w = wide(target.parent().unwrap_or(Path::new("")).as_os_str());
            link.SetWorkingDirectory(PCWSTR(dir_w.as_ptr()))?;
            let arguments = wide(arguments);
            link.SetArguments(PCWSTR(arguments.as_ptr()))?;
            let text = wide(description);
            link.SetDescription(PCWSTR(text.as_ptr()))?;
            link.SetIconLocation(PCWSTR(target_w.as_ptr()), 0)?;
            let file: IPersistFile = link.cast()?;
            let link_w = wide(link_path.as_os_str());
            file.Save(PCWSTR(link_w.as_ptr()), true)
        })();
        if started {
            CoUninitialize();
        }
        api(result, "creating the Start menu shortcut")
    }
}

fn set_text(key: HKEY, name: &str, value: &str) -> Result<(), String> {
    let (name, value) = (wide(name), wide(value));
    // SAFETY: the data slice covers exactly the UTF-16 buffer, terminator included.
    let bytes = unsafe { std::slice::from_raw_parts(value.as_ptr().cast::<u8>(), value.len() * 2) };
    win32(
        unsafe { RegSetValueExW(key, PCWSTR(name.as_ptr()), None, REG_SZ, Some(bytes)) },
        "writing a registry value",
    )
}

fn set_number(key: HKEY, name: &str, value: u32) -> Result<(), String> {
    let name = wide(name);
    win32(
        // SAFETY: the data is the four bytes of the value.
        unsafe {
            RegSetValueExW(
                key,
                PCWSTR(name.as_ptr()),
                None,
                REG_DWORD,
                Some(&value.to_le_bytes()),
            )
        },
        "writing a registry value",
    )
}

fn register_uninstaller(dir: &Path, size_kb: u32) -> Result<(), String> {
    let key_name = wide(UNINSTALL_KEY);
    let mut key = HKEY::default();
    // SAFETY: `key_name` is NUL terminated; the key is closed below.
    win32(
        unsafe {
            RegCreateKeyExW(
                HKEY_LOCAL_MACHINE,
                PCWSTR(key_name.as_ptr()),
                None,
                PCWSTR::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_WRITE,
                None,
                &mut key,
                None,
            )
        },
        "creating the Apps & features entry",
    )?;
    let exe = dir.join("InterMux.exe");
    let result = (|| {
        set_text(key, "DisplayName", "InterMux")?;
        set_text(key, "DisplayVersion", env!("CARGO_PKG_VERSION"))?;
        set_text(key, "Publisher", "InterMux")?;
        set_text(key, "InstallLocation", &dir.to_string_lossy())?;
        set_text(key, "DisplayIcon", &exe.to_string_lossy())?;
        set_text(
            key,
            "UninstallString",
            &format!("{} --uninstall", quoted(&exe)),
        )?;
        set_number(key, "NoModify", 1)?;
        set_number(key, "NoRepair", 1)?;
        set_number(key, "EstimatedSize", size_kb)
    })();
    // SAFETY: the key was opened above.
    unsafe {
        let _ = RegCloseKey(key);
    }
    result
}

fn remove_uninstaller() {
    let key_name = wide(UNINSTALL_KEY);
    // SAFETY: `key_name` is NUL terminated.
    unsafe {
        let _ = RegDeleteKeyW(HKEY_LOCAL_MACHINE, PCWSTR(key_name.as_ptr()));
    }
}

// ---- install and uninstall ----

fn wait_for_engine(log: &Log) -> Result<(), String> {
    if !service::wait_running(SERVICE_NAME, START_WAIT) {
        return Err("the InterMux engine service did not start; see engine.log in the InterMux folder of ProgramData".into());
    }
    let deadline = Instant::now() + START_WAIT;
    loop {
        match pipe::call("ping", json!({})) {
            Ok(data) => {
                let version = ping_version(&data).unwrap_or_default();
                log.line(&format!("engine answers, version {version}"));
                return if version == payload::ENGINE_VERSION {
                    Ok(())
                } else {
                    Err(format!(
                        "the engine reports version {version}, expected {}",
                        payload::ENGINE_VERSION
                    ))
                };
            }
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(300)),
            Err(error) => return Err(format!("the engine does not answer: {}", error.message)),
        }
    }
}

fn install(log: &Log) -> Result<(), String> {
    if !payload::is_complete() {
        return Err("this InterMux.exe was built without the engine".into());
    }
    let dir = paths::install_dir();
    std::fs::create_dir_all(&dir)
        .map_err(|e| format!("could not create {}: {e}", dir.display()))?;
    tray::stop(TRAY_WAIT);
    let manager = open_manager()?;
    if let Some(existing) = open_service(&manager)? {
        log.line("stopping the running engine");
        stop_service(&existing)?;
    }
    let engine = paths::installed_engine();
    replace_file(&engine, payload::ENGINE_EXE)?;
    replace_file(&dir.join("wintun.dll"), payload::WINTUN_DLL)?;
    if crate::notices::is_embedded() {
        replace_file(
            &dir.join("THIRD_PARTY_NOTICES.md"),
            crate::notices::text().as_bytes(),
        )?;
    }
    copy_self(&paths::installed_app())?;
    log.line(&format!("files written to {}", dir.display()));

    let handle = install_service(&manager, &engine)?;
    secure_service(&handle)?;
    describe_service(&handle, &engine)?;
    service::start(SERVICE_NAME)?;
    wait_for_engine(log)?;

    let size_kb = ((payload::ENGINE_EXE.len() + payload::WINTUN_DLL.len()) / 1024) as u32 + 20_000;
    let app = paths::installed_app();
    create_shortcut(
        &paths::start_menu_shortcut(),
        &app,
        "",
        "Route apps through the network adapter you choose",
    )?;
    create_shortcut(
        &paths::tray_shortcut(),
        &app,
        "--tray",
        "Quick access to InterMux from the notification area",
    )?;
    register_uninstaller(&dir, size_kb)?;
    Ok(())
}

fn uninstall(log: &Log) -> Result<(), String> {
    let manager = open_manager()?;
    if let Some(handle) = open_service(&manager)? {
        stop_service(&handle)?;
        // Put routes and the adapter back before the engine file goes away.
        let engine = paths::installed_engine();
        if engine.is_file() {
            let _ = std::process::Command::new(&engine)
                .arg("recover")
                .creation_flags(CREATE_NO_WINDOW)
                .status();
        }
        // SAFETY: the handle is valid and has DELETE access.
        api(unsafe { DeleteService(handle.0) }, "deleting the service")?;
    }
    drop(manager);
    tray::stop(TRAY_WAIT);
    autostart::remove_for_all_users();
    let _ = std::fs::remove_file(paths::start_menu_shortcut());
    let _ = std::fs::remove_file(paths::tray_shortcut());
    remove_uninstaller();
    log.line("service, shortcut and registry entry removed");
    remove_folder(&paths::install_dir())
}

/// Deletes a folder; when this exe runs from inside it, a helper finishes the job after we exit.
fn remove_folder(dir: &Path) -> Result<(), String> {
    let inside = std::env::current_exe()
        .ok()
        .is_some_and(|me| me.starts_with(dir));
    if !inside {
        let deadline = Instant::now() + FOLDER_WAIT;
        loop {
            match std::fs::remove_dir_all(dir) {
                Ok(()) => return Ok(()),
                Err(_) if !dir.exists() => return Ok(()),
                Err(_) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(500))
                }
                Err(e) => return Err(format!("could not remove {}: {e}", dir.display())),
            }
        }
    }
    // About two seconds per try, until the folder is gone.
    let folder = quoted(dir);
    let script = format!(
        "for /L %i in (1,1,15) do @if exist {folder} (ping -n 3 127.0.0.1 >nul & rmdir /S /Q {folder} 2>nul)"
    );
    std::process::Command::new("cmd.exe")
        .arg("/C")
        .raw_arg(script)
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not start the cleanup of {}: {e}", dir.display()))
}

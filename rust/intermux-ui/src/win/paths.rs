//! Well-known folders and InterMux's own file locations.

use super::from_wide;
use crate::wincore::clean::Who;
use std::path::PathBuf;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::SystemInformation::{
    COMPUTER_NAME_FORMAT, ComputerNamePhysicalDnsFullyQualified, ComputerNamePhysicalDnsHostname,
    GetComputerNameExW,
};
use windows::Win32::UI::Shell::{
    FOLDERID_LocalAppData, FOLDERID_Profile, FOLDERID_ProgramData, FOLDERID_ProgramFiles,
    FOLDERID_RoamingAppData, KNOWN_FOLDER_FLAG, SHGetKnownFolderPath,
};
use windows::core::{GUID, PWSTR};

fn known_folder(id: &GUID) -> Option<PathBuf> {
    // SAFETY: the call returns a CoTaskMem string that is copied and freed here.
    unsafe {
        let pointer = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let text = from_wide(pointer.as_wide());
        CoTaskMemFree(Some(pointer.0 as *const _));
        (!text.is_empty()).then(|| PathBuf::from(text))
    }
}

fn or_env(folder: Option<PathBuf>, variable: &str, fallback: &str) -> PathBuf {
    folder
        .or_else(|| std::env::var_os(variable).map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from(fallback))
}

pub fn program_files() -> PathBuf {
    or_env(
        known_folder(&FOLDERID_ProgramFiles),
        "ProgramFiles",
        r"C:\Program Files",
    )
}

pub fn program_data() -> PathBuf {
    or_env(
        known_folder(&FOLDERID_ProgramData),
        "ProgramData",
        r"C:\ProgramData",
    )
}

pub fn local_app_data() -> PathBuf {
    or_env(
        known_folder(&FOLDERID_LocalAppData),
        "LOCALAPPDATA",
        r"C:\Users\Default\AppData\Local",
    )
}

pub fn roaming_app_data() -> PathBuf {
    or_env(
        known_folder(&FOLDERID_RoamingAppData),
        "APPDATA",
        r"C:\Users\Default\AppData\Roaming",
    )
}

/// The names that must not be in a report: the user's folder, account and computer.
pub fn who() -> Who {
    let home = known_folder(&FOLDERID_Profile)
        .map(|path| path.to_string_lossy().into_owned())
        .or_else(|| std::env::var("USERPROFILE").ok())
        .unwrap_or_default();
    // The folder may be called differently than the account, for example after a rename.
    let folder = home.rsplit('\\').next().unwrap_or_default().to_string();
    let users = [std::env::var("USERNAME").ok(), Some(folder)];
    let hosts = [
        computer_name(ComputerNamePhysicalDnsFullyQualified),
        computer_name(ComputerNamePhysicalDnsHostname),
        std::env::var("COMPUTERNAME").ok(),
        std::env::var("USERDOMAIN").ok(),
    ];
    Who {
        home,
        users: users.into_iter().flatten().collect(),
        hosts: hosts.into_iter().flatten().collect(),
    }
}

fn computer_name(kind: COMPUTER_NAME_FORMAT) -> Option<String> {
    let mut buffer = [0u16; 512];
    let mut len = buffer.len() as u32;
    // SAFETY: `len` is the size of `buffer`, which lives through the call.
    unsafe { GetComputerNameExW(kind, Some(PWSTR(buffer.as_mut_ptr())), &mut len).ok()? };
    Some(from_wide(&buffer))
}

/// `%ProgramFiles%\InterMux`
pub fn install_dir() -> PathBuf {
    program_files().join("InterMux")
}

pub fn installed_app() -> PathBuf {
    install_dir().join("InterMux.exe")
}

pub fn installed_engine() -> PathBuf {
    install_dir().join("intermux-net.exe")
}

/// The Wintun driver DLL setup writes beside the engine.
pub fn installed_wintun() -> PathBuf {
    install_dir().join("wintun.dll")
}

/// `%ProgramData%\InterMux`, shared machine state (setup log, engine journal and log).
pub fn machine_dir() -> PathBuf {
    program_data().join("InterMux")
}

pub fn setup_log() -> PathBuf {
    machine_dir().join("setup.log")
}

/// Why the last setup failed, readable for the user who started it.
pub fn setup_result() -> PathBuf {
    machine_dir().join("setup-result.txt")
}

/// Where setup moved an old folder to. The engine tells the window, and removes the file.
pub fn replaced_note() -> PathBuf {
    machine_dir().join("replaced.txt")
}

pub fn engine_log() -> PathBuf {
    machine_dir().join("logs").join("engine.log")
}

/// `%LOCALAPPDATA%\InterMux`, the signed-in user's own data (never removed by uninstall).
pub fn user_dir() -> PathBuf {
    local_app_data().join("InterMux")
}

pub fn bridge_log() -> PathBuf {
    user_dir().join("logs").join("bridge.log")
}

pub fn history_file() -> PathBuf {
    user_dir().join("history.json")
}

/// The user's saved routes, settings, Recently removed and notices.
pub fn routes_file() -> PathBuf {
    user_dir().join("routes.json")
}

pub fn reports_dir() -> PathBuf {
    user_dir().join("reports")
}

fn start_menu_link(name: &str) -> PathBuf {
    program_data()
        .join("Microsoft")
        .join("Windows")
        .join("Start Menu")
        .join("Programs")
        .join(name)
}

pub fn start_menu_shortcut() -> PathBuf {
    start_menu_link("InterMux.lnk")
}

/// The same name as the Linux edition's menu entry.
pub fn tray_shortcut() -> PathBuf {
    start_menu_link("InterMux tray.lnk")
}

/// The folders searched for Start menu shortcuts.
pub fn start_menu_dirs() -> Vec<PathBuf> {
    let programs = |base: PathBuf| {
        base.join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
    };
    vec![programs(program_data()), programs(roaming_app_data())]
}

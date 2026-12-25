//! "Start at sign-in" for the tray: a value under the user's own `Run` key. Off until the user turns
//! it on, as on Linux.

use super::{paths, wide};
use crate::wincore::tray::{RUN_VALUE, approved, run_command};
use std::path::PathBuf;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_USERS, REG_SZ, RRF_RT_REG_BINARY, RRF_RT_REG_SZ,
    RegDeleteKeyValueW, RegEnumKeyW, RegGetValueW, RegSetKeyValueW,
};
use windows::core::PCWSTR;

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
/// Where Task Manager and Settings keep their on/off switch for `Run` entries.
const STARTUP_APPROVED: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";

/// The exe that should run as the tray: the installed one, else this one.
pub fn tray_exe() -> PathBuf {
    let installed = paths::installed_app();
    if installed.is_file() {
        installed
    } else {
        std::env::current_exe().unwrap_or(installed)
    }
}

fn read(key: &str, text: bool) -> Option<Vec<u8>> {
    let (key, name) = (wide(key), wide(RUN_VALUE));
    let kind = if text {
        RRF_RT_REG_SZ
    } else {
        RRF_RT_REG_BINARY
    };
    let mut data = vec![0u8; 4096];
    let mut size = data.len() as u32;
    // SAFETY: the names are NUL terminated and `size` is the size of `data`.
    let result = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            kind,
            None,
            Some(data.as_mut_ptr().cast()),
            Some(&mut size),
        )
    };
    (result.0 == 0).then(|| {
        data.truncate(size as usize);
        data
    })
}

fn delete(root: HKEY, key: &str) -> Result<(), String> {
    let (key, name) = (wide(key), wide(RUN_VALUE));
    // SAFETY: both names are NUL terminated.
    let result = unsafe { RegDeleteKeyValueW(root, PCWSTR(key.as_ptr()), PCWSTR(name.as_ptr())) };
    if result.0 == 0 || result == ERROR_FILE_NOT_FOUND {
        Ok(())
    } else {
        Err(format!("Windows error {}", result.0))
    }
}

pub fn is_enabled() -> bool {
    read(RUN, true).is_some() && approved(read(STARTUP_APPROVED, false).as_deref())
}

pub fn set(on: bool) -> Result<(), String> {
    // Turned off in Task Manager: turning it on here must count, and off leaves nothing behind.
    delete(HKEY_CURRENT_USER, STARTUP_APPROVED)?;
    if !on {
        return delete(HKEY_CURRENT_USER, RUN);
    }
    let (key, name) = (wide(RUN), wide(RUN_VALUE));
    let value = wide(run_command(&tray_exe().to_string_lossy()));
    // SAFETY: the names are NUL terminated and the size covers exactly the text and its NUL.
    let result = unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            PCWSTR(key.as_ptr()),
            PCWSTR(name.as_ptr()),
            REG_SZ.0,
            Some(value.as_ptr().cast()),
            (value.len() * 2) as u32,
        )
    };
    if result.0 == 0 {
        Ok(())
    } else {
        Err(format!("Windows error {}", result.0))
    }
}

/// Points an entry made by a copy elsewhere (before the one-time setup) at the installed exe.
pub fn repair() {
    let wanted = wide(run_command(&tray_exe().to_string_lossy()));
    let wanted: Vec<u8> = wanted.iter().flat_map(|unit| unit.to_le_bytes()).collect();
    if is_enabled() && read(RUN, true).is_some_and(|now| now != wanted) {
        let _ = set(true);
    }
}

/// For the uninstaller, which runs as an administrator: takes the entry away for every user who is
/// signed in now.
pub fn remove_for_all_users() {
    let mut users = Vec::new();
    for index in 0.. {
        let mut name = [0u16; 256];
        // SAFETY: the buffer is valid for its whole length.
        if unsafe { RegEnumKeyW(HKEY_USERS, index, Some(&mut name)) }.0 != 0 {
            break;
        }
        users.push(super::from_wide(&name));
    }
    for user in users {
        let _ = delete(HKEY_USERS, &format!(r"{user}\{RUN}"));
        let _ = delete(HKEY_USERS, &format!(r"{user}\{STARTUP_APPROVED}"));
    }
}

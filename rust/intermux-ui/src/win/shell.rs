//! Shell helpers: open a file or folder, run something elevated, show a message.

use super::wide;
use windows::Win32::Foundation::{CloseHandle, ERROR_CANCELLED, HWND, WAIT_OBJECT_0};
use windows::Win32::System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject};
use windows::Win32::UI::Shell::{
    SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW, ShellExecuteW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    MB_ICONINFORMATION, MB_OK, MessageBoxW, SW_HIDE, SW_SHOWNORMAL,
};
use windows::core::{PCWSTR, w};

/// Opens a file, a folder or a web address with its default handler (`ShellExecuteW "open"`).
pub fn open(path: &std::path::Path) -> Result<(), String> {
    let target = wide(path.as_os_str());
    // SAFETY: both strings are NUL terminated and outlive the call.
    let result = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            PCWSTR(target.as_ptr()),
            None,
            None,
            SW_SHOWNORMAL,
        )
    };
    // ShellExecuteW reports success with a value above 32.
    if result.0 as usize > 32 {
        Ok(())
    } else {
        Err(format!("Windows could not open {}", path.display()))
    }
}

#[derive(Debug)]
pub enum Elevated {
    /// The user declined the administrator prompt.
    Cancelled,
    Failed(String),
}

/// Runs `exe args` through the administrator prompt (verb `runas`) and waits for its exit code.
pub fn run_elevated(exe: &std::path::Path, args: &str) -> Result<u32, Elevated> {
    let file = wide(exe.as_os_str());
    let params = wide(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS,
        hwnd: HWND::default(),
        lpVerb: w!("runas"),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_HIDE.0,
        ..Default::default()
    };
    // SAFETY: `info` and the strings it points to live through the call.
    if let Err(error) = unsafe { ShellExecuteExW(&mut info) } {
        return Err(if error.code() == ERROR_CANCELLED.to_hresult() {
            Elevated::Cancelled
        } else {
            Elevated::Failed(format!("Windows could not start the setup: {error}"))
        });
    }
    let process = info.hProcess;
    if process.is_invalid() {
        return Err(Elevated::Failed(
            "Windows did not return the setup process.".into(),
        ));
    }
    // SAFETY: the process handle is valid until closed below.
    unsafe {
        let waited = WaitForSingleObject(process, INFINITE);
        let mut code = 1u32;
        let got = GetExitCodeProcess(process, &mut code);
        let _ = CloseHandle(process);
        if waited != WAIT_OBJECT_0 || got.is_err() {
            return Err(Elevated::Failed("Could not read the setup result.".into()));
        }
        Ok(code)
    }
}

/// A modal message box with an OK button.
pub fn message(title: &str, text: &str) {
    let (title, text) = (wide(title), wide(text));
    // SAFETY: both strings are NUL terminated and outlive the call.
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(text.as_ptr()),
            PCWSTR(title.as_ptr()),
            MB_OK | MB_ICONINFORMATION,
        );
    }
}

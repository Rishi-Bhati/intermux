//! Everything that talks to Windows: the engine pipe, the bridge, setup and the setup screen.
//! The pure logic they share lives in `crate::wincore`, which also builds (and is tested) on Linux.

pub mod adapters;
pub mod apps;
pub mod autostart;
pub mod bridge;
pub mod gate;
pub mod log;
pub mod paths;
pub mod payload;
pub mod pipe;
pub mod proc;
pub mod security;
pub mod service;
pub mod setup;
pub mod shell;
pub mod token;
pub mod tray;

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use windows::Win32::Foundation::{HANDLE_FLAG_INHERIT, HANDLE_FLAGS, SetHandleInformation};
use windows::Win32::System::Console::{
    ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE,
    STD_OUTPUT_HANDLE,
};

/// A GUI-subsystem exe has no console; attach to the parent's so `--version` can print to it.
pub fn attach_parent_console() {
    // SAFETY: plain Win32 call without pointers; failure (no parent console) is fine.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

/// Keeps this process's own standard streams from the programs it starts. Handles that were
/// inherited stay inheritable, and `Command` lets a child inherit all of those, whatever its own
/// streams are: a long-lived child would hold our output pipe open after we exit, and whoever
/// reads it would wait for that child.
pub fn keep_std_handles() {
    for stream in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY: only changes a flag of this process's own handle; a missing one is skipped.
        unsafe {
            if let Ok(handle) = GetStdHandle(stream)
                && !handle.0.is_null()
            {
                let _ = SetHandleInformation(handle, HANDLE_FLAG_INHERIT.0, HANDLE_FLAGS(0));
            }
        }
    }
}

/// UTF-16 with a terminating NUL, for `PCWSTR` arguments.
pub fn wide(text: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    text.as_ref()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

/// Text from a NUL-terminated UTF-16 buffer.
pub fn from_wide(buffer: &[u16]) -> String {
    let end = buffer.iter().position(|&c| c == 0).unwrap_or(buffer.len());
    OsString::from_wide(&buffer[..end])
        .to_string_lossy()
        .into_owned()
}

/// Closes a Win32 handle when dropped.
pub struct Handle(pub windows::Win32::Foundation::HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: the handle was opened by this program and is closed once here.
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

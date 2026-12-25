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
pub mod service;
pub mod setup;
pub mod shell;
pub mod token;
pub mod tray;

use std::ffi::OsString;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

/// A GUI-subsystem exe has no console; attach to the parent's so `--version` can print to it.
pub fn attach_parent_console() {
    // SAFETY: plain Win32 call without pointers; failure (no parent console) is fine.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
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

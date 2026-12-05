//! Everything that talks to Windows: the engine pipe, the bridge, setup and the setup screen.
//! The pure logic they share lives in `crate::wincore`, which also builds (and is tested) on Linux.

use windows::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};

/// A GUI-subsystem exe has no console; attach to the parent's so `--version` can print to it.
pub fn attach_parent_console() {
    // SAFETY: plain Win32 call without pointers; failure (no parent console) is fine.
    let _ = unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
}

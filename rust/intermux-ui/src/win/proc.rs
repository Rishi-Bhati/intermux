//! Processes: the Toolhelp32 list, image paths, closing and ending them, and starting one suspended.

use super::{Handle, from_wide, token, wide};
use crate::wincore::snapshot::{Proc, with_descendants};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    CREATE_NEW_CONSOLE, CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, OpenProcess,
    PROCESS_INFORMATION, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, PROCESS_TERMINATE,
    QueryFullProcessImageNameW, ResumeThread, STARTUPINFOW, TerminateProcess,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};
use windows::core::{BOOL, PCWSTR, PWSTR};

/// Every process with its parent; image paths are filled in only by [`with_images`].
pub fn list() -> Vec<Proc> {
    let mut procs = Vec::new();
    // SAFETY: the snapshot handle is closed by `Handle`; the entry struct is sized as required.
    unsafe {
        let Ok(snapshot) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else {
            return procs;
        };
        let snapshot = Handle(snapshot);
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut more = Process32FirstW(snapshot.0, &mut entry).is_ok();
        while more {
            procs.push(Proc {
                pid: entry.th32ProcessID,
                ppid: entry.th32ParentProcessID,
                exe: String::new(),
            });
            more = Process32NextW(snapshot.0, &mut entry).is_ok();
        }
    }
    procs
}

fn open_limited(pid: u32) -> Option<Handle> {
    // SAFETY: the handle is closed by `Handle`.
    unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) }
        .ok()
        .map(Handle)
}

/// The full path of a process's image, when this user may read it.
pub fn image_path(pid: u32) -> Option<String> {
    let process = open_limited(pid)?;
    let mut buffer = vec![0u16; 32 * 1024];
    let mut size = buffer.len() as u32;
    // SAFETY: the buffer and its size describe the same memory.
    unsafe {
        QueryFullProcessImageNameW(
            process.0,
            PROCESS_NAME_WIN32,
            PWSTR(buffer.as_mut_ptr()),
            &mut size,
        )
    }
    .ok()?;
    Some(from_wide(&buffer[..size as usize]))
}

/// True when `pid` belongs to the user with SID `sid`.
pub fn owned_by(pid: u32, sid: &str) -> bool {
    open_limited(pid)
        .and_then(|process| token::process_user_sid(process.0))
        .is_some_and(|owner| owner.eq_ignore_ascii_case(sid))
}

/// The processes of user `sid` with their image paths.
pub fn list_user_with_images(sid: &str) -> Vec<Proc> {
    list()
        .into_iter()
        .filter_map(|mut proc| {
            if proc.pid == 0 || proc.pid == 4 || !owned_by(proc.pid, sid) {
                return None;
            }
            proc.exe = image_path(proc.pid)?;
            Some(proc)
        })
        .collect()
}

pub fn is_alive(pid: u32, procs: &[Proc]) -> bool {
    procs.iter().any(|p| p.pid == pid)
}

struct CloseRequest {
    pids: Vec<u32>,
}

unsafe extern "system" fn close_window(window: HWND, lparam: LPARAM) -> BOOL {
    // SAFETY: `lparam` is the address of the CloseRequest owned by `ask_to_close`.
    let request = unsafe { &*(lparam.0 as *const CloseRequest) };
    let mut owner = 0u32;
    // SAFETY: plain window queries on a handle the system gave us.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut owner));
        if request.pids.contains(&owner) {
            let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    BOOL(1)
}

/// Posts WM_CLOSE to every top-level window owned by one of `pids`.
pub fn ask_to_close(pids: &[u32]) {
    let request = CloseRequest {
        pids: pids.to_vec(),
    };
    // SAFETY: the callback only reads `request`, which outlives the synchronous EnumWindows call.
    unsafe {
        let _ = EnumWindows(
            Some(close_window),
            LPARAM(&request as *const CloseRequest as isize),
        );
    }
}

pub fn terminate(pid: u32) -> bool {
    // SAFETY: the handle is closed right after use.
    unsafe {
        let Ok(process) = OpenProcess(PROCESS_TERMINATE, false, pid) else {
            return false;
        };
        let done = TerminateProcess(process, 1).is_ok();
        let _ = CloseHandle(process);
        done
    }
}

/// Ends `pids` and everything below them, children first. Returns the pids that could not be ended.
pub fn terminate_tree(pids: &[u32]) -> Vec<u32> {
    let table = list();
    let mut all = with_descendants(pids, &table);
    all.reverse(); // higher pids (usually newer children) first
    let failed: Vec<u32> = all.into_iter().filter(|pid| !terminate(*pid)).collect();
    let alive = list();
    failed
        .into_iter()
        .filter(|pid| is_alive(*pid, &alive))
        .collect()
}

/// Waits until none of `pids` is left or `timeout` passes; returns the ones still alive.
pub fn wait_gone(pids: &[u32], timeout: Duration) -> Vec<u32> {
    let deadline = Instant::now() + timeout;
    loop {
        let table = list();
        let alive: Vec<u32> = pids
            .iter()
            .copied()
            .filter(|pid| is_alive(*pid, &table))
            .collect();
        if alive.is_empty() || Instant::now() >= deadline {
            return alive;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// A process created suspended; it runs only after [`Suspended::resume`].
pub struct Suspended {
    pub pid: u32,
    process: HANDLE,
    thread: HANDLE,
}

impl Suspended {
    pub fn resume(self) {
        // SAFETY: the thread handle is valid; both handles are closed by Drop afterwards.
        unsafe {
            ResumeThread(self.thread);
        }
    }

    /// Ends a process that was never resumed.
    pub fn abandon(self) {
        // SAFETY: the process handle is valid until Drop.
        unsafe {
            let _ = TerminateProcess(self.process, 1);
        }
    }
}

impl Drop for Suspended {
    fn drop(&mut self) {
        // SAFETY: both handles came from CreateProcessW and are closed once.
        unsafe {
            let _ = CloseHandle(self.thread);
            let _ = CloseHandle(self.process);
        }
    }
}

/// Starts `exe` with `command_line` as the current user, suspended.
pub fn create_suspended(
    exe: &str,
    command_line: &str,
    cwd: Option<&str>,
) -> Result<Suspended, String> {
    let exe_w = wide(exe);
    let mut line = wide(command_line);
    let cwd_w = cwd.map(wide);
    let startup = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        ..Default::default()
    };
    let mut info = PROCESS_INFORMATION::default();
    // SAFETY: every pointer refers to a live, NUL-terminated buffer; `line` is writable as the API requires.
    unsafe {
        CreateProcessW(
            PCWSTR(exe_w.as_ptr()),
            Some(PWSTR(line.as_mut_ptr())),
            None,
            None,
            false,
            CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | CREATE_NEW_CONSOLE,
            None,
            cwd_w
                .as_ref()
                .map_or(PCWSTR::null(), |dir| PCWSTR(dir.as_ptr())),
            &startup,
            &mut info,
        )
    }
    .map_err(|e| format!("Windows could not start {exe}: {e}"))?;
    Ok(Suspended {
        pid: info.dwProcessId,
        process: info.hProcess,
        thread: info.hThread,
    })
}

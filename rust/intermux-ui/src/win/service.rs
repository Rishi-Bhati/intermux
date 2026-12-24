//! Reading and starting a service through the Service Control Manager with the lowest rights.
//! Installing and removing one is in `setup`, which runs elevated.

use super::wide;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST};
use windows::Win32::System::Services::{
    CloseServiceHandle, OpenSCManagerW, OpenServiceW, QueryServiceStatus, SC_HANDLE,
    SC_MANAGER_CONNECT, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
    SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STOP_PENDING, SERVICE_STOPPED, StartServiceW,
};
use windows::core::PCWSTR;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Missing,
    Stopped,
    StartPending,
    Running,
    StopPending,
    Other,
}

pub struct Scm(pub SC_HANDLE);

impl Drop for Scm {
    fn drop(&mut self) {
        // SAFETY: the handle came from OpenSCManagerW or OpenServiceW and is closed once.
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn manager() -> Result<Scm, String> {
    // SAFETY: null machine and database names select the local active database.
    unsafe { OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), SC_MANAGER_CONNECT) }
        .map(Scm)
        .map_err(|e| format!("Could not open the service manager: {e}"))
}

/// `Ok(None)` when the service does not exist.
fn open(name: &str, access: u32) -> Result<Option<Scm>, String> {
    let manager = manager()?;
    let name = wide(name);
    // SAFETY: `name` is NUL terminated and outlives the call.
    match unsafe { OpenServiceW(manager.0, PCWSTR(name.as_ptr()), access) } {
        Ok(handle) => Ok(Some(Scm(handle))),
        Err(e) if e.code() == ERROR_SERVICE_DOES_NOT_EXIST.to_hresult() => Ok(None),
        Err(e) => Err(format!("Could not open the service: {e}")),
    }
}

/// The state of a service, asking for query rights only.
pub fn status(name: &str) -> Result<Status, String> {
    let Some(service) = open(name, SERVICE_QUERY_STATUS)? else {
        return Ok(Status::Missing);
    };
    let mut info = SERVICE_STATUS::default();
    // SAFETY: `info` is a valid out structure.
    unsafe { QueryServiceStatus(service.0, &mut info) }
        .map_err(|e| format!("Could not read the service state: {e}"))?;
    Ok(match info.dwCurrentState {
        s if s == SERVICE_RUNNING => Status::Running,
        s if s == SERVICE_STOPPED => Status::Stopped,
        s if s == SERVICE_START_PENDING => Status::StartPending,
        s if s == SERVICE_STOP_PENDING => Status::StopPending,
        _ => Status::Other,
    })
}

/// Starts the service. Users may do this (the setup grants it); an already running one is fine.
pub fn start(name: &str) -> Result<(), String> {
    let Some(service) = open(name, SERVICE_START | SERVICE_QUERY_STATUS)? else {
        return Err("The InterMux engine service is not installed.".into());
    };
    // SAFETY: the service handle is valid; no arguments are passed.
    match unsafe { StartServiceW(service.0, None) } {
        Ok(()) => Ok(()),
        Err(e) if e.code() == ERROR_SERVICE_ALREADY_RUNNING.to_hresult() => Ok(()),
        Err(e) => Err(format!("Could not start the InterMux engine service: {e}")),
    }
}

/// Polls until the service runs or `timeout` passes.
pub fn wait_running(name: &str, timeout: Duration) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if status(name).is_ok_and(|s| s == Status::Running) {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

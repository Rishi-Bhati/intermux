//! Pure logic for the Windows edition: no system calls and no `cfg(windows)`, so `cargo test`
//! covers all of it on any host. `crate::win` holds the Win32 side that feeds these modules.
// Some helpers are only exercised by tests or by one platform.
#![allow(dead_code)]

pub mod clean;
pub mod engine_api;
pub mod history;
pub mod launch;
pub mod lnk;
pub mod protocol;
pub mod report;
pub mod routes;
pub mod snapshot;
pub mod text;
pub mod tray;
pub mod trust;

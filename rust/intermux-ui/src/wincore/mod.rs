//! Pure logic for the Windows edition: no system calls and no `cfg(windows)`, so `cargo test`
//! covers all of it on any host. `crate::win` holds the Win32 side that feeds these modules.
#![cfg_attr(not(windows), allow(dead_code))]

pub mod engine_api;
pub mod history;
pub mod launch;
pub mod lnk;
pub mod protocol;
pub mod report;
pub mod snapshot;
pub mod text;

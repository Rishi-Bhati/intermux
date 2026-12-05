//! The engine and `wintun.dll` carried inside this exe (see `build.rs`), plus the engine version
//! they belong to. `--setup` is the only code that writes them out.

/// `intermux-net.exe`; empty in a development build made without `INTERMUX_ENGINE_EXE`.
pub static ENGINE_EXE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/intermux-net.exe"));
/// `wintun.dll`; empty in a development build made without `INTERMUX_WINTUN_DLL`.
pub static WINTUN_DLL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/wintun.dll"));
/// The version the embedded engine reports (`INTERMUX_ENGINE_VERSION`).
pub const ENGINE_VERSION: &str = env!("INTERMUX_ENGINE_VERSION");

pub fn is_complete() -> bool {
    !ENGINE_EXE.is_empty() && !WINTUN_DLL.is_empty()
}

//! The caller's identity: its user SID and whether the process token is elevated.

use super::{Handle, from_wide};
use windows::Win32::Foundation::{HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::ConvertSidToStringSidW;
use windows::Win32::Security::{
    GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TOKEN_USER, TokenElevation, TokenUser,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::PWSTR;

fn open_token(process: HANDLE) -> Option<Handle> {
    let mut token = HANDLE::default();
    // SAFETY: `token` is a valid out pointer; the handle is closed by `Handle`.
    unsafe { OpenProcessToken(process, TOKEN_QUERY, &mut token).ok()? };
    Some(Handle(token))
}

fn user_sid_of_token(token: &Handle) -> Option<String> {
    let mut needed = 0u32;
    // SAFETY: the first call only asks for the buffer size.
    unsafe {
        let _ = GetTokenInformation(token.0, TokenUser, None, 0, &mut needed);
    }
    if needed == 0 {
        return None;
    }
    // u64 elements keep the buffer aligned for TOKEN_USER.
    let mut buffer = vec![0u64; (needed as usize).div_ceil(8)];
    // SAFETY: the buffer is at least `needed` bytes; the SID pointer inside it is valid while `buffer` lives.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buffer.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
        .ok()?;
        let user = &*(buffer.as_ptr() as *const TOKEN_USER);
        let mut text = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut text).ok()?;
        let sid = from_wide(text.as_wide());
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        Some(sid)
    }
}

/// The SID string (`S-1-5-21-...`) of the user running this process.
pub fn current_user_sid() -> Option<String> {
    // SAFETY: the pseudo handle of the current process needs no closing.
    let token = open_token(unsafe { GetCurrentProcess() })?;
    user_sid_of_token(&token)
}

/// The SID string of the user who owns `process` (a handle with query rights).
pub fn process_user_sid(process: HANDLE) -> Option<String> {
    user_sid_of_token(&open_token(process)?)
}

/// True when this process runs with an elevated (administrator) token.
pub fn is_elevated() -> bool {
    // SAFETY: the pseudo handle of the current process needs no closing.
    let Some(token) = open_token(unsafe { GetCurrentProcess() }) else {
        return false;
    };
    let mut elevation = TOKEN_ELEVATION::default();
    let mut returned = 0u32;
    // SAFETY: the buffer is a TOKEN_ELEVATION and its exact size is passed.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut returned,
        )
        .is_ok()
            && elevation.TokenIsElevated != 0
    }
}

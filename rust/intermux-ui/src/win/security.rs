//! Security descriptors: who owns something, and what a new thing gets.

use super::{Handle, from_wide, wide};
use crate::wincore::trust::{self, Disk, Entry, FILE_SDDL, FOLDER_SDDL, Facts};
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use windows::Win32::Foundation::{ERROR_ACCESS_DENIED, HANDLE, HLOCAL, LUID, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SDDL_REVISION_1, SE_FILE_OBJECT, SE_OBJECT_TYPE,
};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, AdjustTokenPrivileges, DACL_SECURITY_INFORMATION, GetAce,
    GetTokenInformation, LUID_AND_ATTRIBUTES, LookupPrivilegeValueW, OWNER_SECURITY_INFORMATION,
    PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SE_BACKUP_NAME,
    SE_PRIVILEGE_ENABLED, SE_RESTORE_NAME, SECURITY_ATTRIBUTES, SetKernelObjectSecurity,
    TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, CreateDirectoryW, CreateFileW, FILE_APPEND_DATA,
    FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS,
    FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, GetFileInformationByHandle, MOVE_FILE_FLAGS, MoveFileExW, OPEN_ALWAYS,
    OPEN_EXISTING, READ_CONTROL, SYNCHRONIZE, WRITE_DAC,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{BOOL, PCWSTR, PWSTR};

/// A security descriptor that Windows allocated.
pub struct Descriptor(PSECURITY_DESCRIPTOR);

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: Windows allocated it with LocalAlloc and it is freed once here.
        unsafe {
            let _ = LocalFree(Some(HLOCAL(self.0.0)));
        }
    }
}

impl Descriptor {
    pub fn from_sddl(sddl: &str) -> windows::core::Result<Self> {
        let sddl = wide(sddl);
        let mut descriptor = PSECURITY_DESCRIPTOR::default();
        // SAFETY: `sddl` is NUL terminated; the descriptor is freed when it is dropped.
        unsafe {
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(sddl.as_ptr()),
                SDDL_REVISION_1,
                &mut descriptor,
                None,
            )?;
        }
        Ok(Self(descriptor))
    }

    /// Valid as long as `self` lives.
    pub fn pointer(&self) -> PSECURITY_DESCRIPTOR {
        self.0
    }

    /// For a new file or folder. Valid as long as `self` lives.
    pub fn attributes(&self) -> SECURITY_ATTRIBUTES {
        SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: self.0.0,
            bInheritHandle: BOOL(0),
        }
    }
}

/// Restricts an existing file or folder to the current user, Administrators and SYSTEM.
pub fn lock_to_current_user(path: &Path) -> io::Result<()> {
    let mut raw_token = HANDLE::default();
    // SAFETY: GetCurrentProcess returns a pseudo-handle that must not be closed.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut raw_token) }.map_err(plain)?;
    let token = Handle(raw_token);
    let mut needed = 0u32;
    // SAFETY: querying the required buffer size.
    unsafe {
        let _ = GetTokenInformation(token.0, TokenUser, None, 0, &mut needed);
    }
    if needed == 0 {
        return Err(io::Error::other("could not read current user token"));
    }
    let mut buf = vec![0u8; needed as usize];
    // SAFETY: buf holds `needed` bytes and lives until `sid_text` returns.
    unsafe {
        GetTokenInformation(
            token.0,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            needed,
            &mut needed,
        )
    }
    .map_err(plain)?;
    let user = unsafe { &*(buf.as_ptr().cast::<TOKEN_USER>()) };
    let sid = unsafe { sid_text(user.User.Sid) }
        .ok_or_else(|| io::Error::other("could not format current user SID"))?;
    let sddl = format!("O:{sid}D:P(A;;FA;;;SY)(A;;FA;;;BA)(A;;FA;;;{sid})");
    let descriptor = Descriptor::from_sddl(&sddl).map_err(plain)?;
    let handle = open(path, READ_CONTROL.0 | FILE_READ_ATTRIBUTES.0 | WRITE_DAC.0)?;
    // SAFETY: handle has WRITE_DAC and descriptor outlives the call.
    unsafe {
        SetKernelObjectSecurity(
            handle.0,
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            descriptor.pointer(),
        )
    }
    .map_err(plain)
}

/// The SID of the owner of an open file, folder or pipe. The handle needs READ_CONTROL.
pub fn owner(handle: HANDLE, kind: SE_OBJECT_TYPE) -> Option<String> {
    let mut sid = PSID::default();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the out pointers are valid; `sid` points into the descriptor, which lives until the
    // end of this function.
    unsafe {
        let result = GetSecurityInfo(
            handle,
            kind,
            OWNER_SECURITY_INFORMATION,
            Some(&mut sid),
            None,
            None,
            None,
            Some(&mut descriptor),
        );
        if result.0 != 0 {
            return None;
        }
        let _keep = Descriptor(descriptor);
        sid_text(sid)
    }
}

/// # Safety
/// `sid` must point to a SID that lives through the call.
unsafe fn sid_text(sid: PSID) -> Option<String> {
    let mut text = PWSTR::null();
    // SAFETY: the caller vouches for `sid`; Windows allocates the text, which is freed once here.
    unsafe {
        ConvertSidToStringSidW(sid, &mut text).ok()?;
        let sid = from_wide(text.as_wide());
        let _ = LocalFree(Some(HLOCAL(text.0.cast())));
        Some(sid)
    }
}

/// Who besides administrators may change an open file or folder. The handle needs READ_CONTROL.
fn writer(handle: HANDLE, folder: bool) -> io::Result<Option<String>> {
    let mut list: *mut ACL = std::ptr::null_mut();
    let mut descriptor = PSECURITY_DESCRIPTOR::default();
    // SAFETY: the out pointers are valid; `list` points into the descriptor, which lives until the
    // end of this function.
    let result = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            None,
            None,
            Some(&mut list),
            None,
            Some(&mut descriptor),
        )
    };
    if result.0 != 0 {
        return Err(io::Error::from_raw_os_error(result.0 as i32));
    }
    let _keep = Descriptor(descriptor);
    if list.is_null() {
        return Ok(trust::writer(folder, None));
    }
    // SAFETY: Windows gave a valid list.
    let count = unsafe { (*list).AceCount };
    let mut entries = Vec::new();
    for index in 0..u32::from(count) {
        let mut ace = std::ptr::null_mut();
        // SAFETY: `index` is within the list. Every entry begins with a header and has a mask after
        // it; only the kinds that `allows` knows are sure to go on with the SID.
        unsafe {
            GetAce(list, index, &mut ace).map_err(plain)?;
            let ace: *mut ACCESS_ALLOWED_ACE = ace.cast();
            let mut entry = Entry {
                kind: (*ace).Header.AceType,
                flags: (*ace).Header.AceFlags,
                mask: (*ace).Mask,
                sid: String::new(),
            };
            if entry.allows() {
                let sid = PSID((&raw mut (*ace).SidStart).cast());
                entry.sid = sid_text(sid).unwrap_or_else(|| "nobody known".into());
            }
            entries.push(entry);
        }
    }
    Ok(trust::writer(folder, Some(&entries)))
}

/// What is known about an open file or folder. The handle needs READ_CONTROL and
/// FILE_READ_ATTRIBUTES.
fn facts(handle: HANDLE) -> io::Result<Facts> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    // SAFETY: the handle is open and `info` is a valid out structure.
    unsafe { GetFileInformationByHandle(handle, &mut info) }.map_err(plain)?;
    let folder = info.dwFileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0;
    Ok(Facts {
        folder,
        link: info.dwFileAttributes & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0,
        names: info.nNumberOfLinks,
        owner: owner(handle, SE_FILE_OBJECT).unwrap_or_else(|| "nobody".into()),
        writer: writer(handle, folder)?,
    })
}

/// Opens a file of the engine's folder for writing at its end, and makes it if needed. It is the
/// file itself that is opened and checked, never what a link points to.
pub fn open_append(path: &Path) -> io::Result<std::fs::File> {
    let name = wide(path);
    let descriptor = Descriptor::from_sddl(FILE_SDDL).map_err(plain)?;
    let attributes = descriptor.attributes();
    let access = FILE_APPEND_DATA.0 | SYNCHRONIZE.0 | READ_CONTROL.0 | FILE_READ_ATTRIBUTES.0;
    // SAFETY: the name, the attributes and the descriptor live through the call; the handle is new
    // and owned by the File.
    let file = unsafe {
        let handle = CreateFileW(
            PCWSTR(name.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            Some(&attributes),
            OPEN_ALWAYS,
            FILE_FLAG_OPEN_REPARSE_POINT,
            None,
        )
        .map_err(plain)?;
        std::fs::File::from_raw_handle(handle.0 as RawHandle)
    };
    match facts(HANDLE(file.as_raw_handle()))?.file_problem() {
        Some(problem) => Err(io::Error::other(format!("{} {problem}", path.display()))),
        None => Ok(file),
    }
}

/// The Windows side of `trust::secure`.
pub struct RealDisk;

/// `ErrorKind` must say "already exists" and "not found", so the Windows error comes out of the
/// HRESULT again.
fn plain(error: windows::core::Error) -> io::Error {
    let code = error.code().0 as u32;
    if code >> 16 == 0x8007 {
        io::Error::from_raw_os_error((code & 0xffff) as i32)
    } else {
        io::Error::other(error)
    }
}

/// The rights to back up and to restore files, for as long as this lives. An administrator has
/// them, but they are off until asked for.
struct Privileges {
    token: Handle,
    before: Vec<TOKEN_PRIVILEGES>,
}

impl Privileges {
    fn enable() -> windows::core::Result<Self> {
        let mut token = HANDLE::default();
        // SAFETY: the out pointer is valid; the token is closed by `Handle`.
        unsafe {
            OpenProcessToken(
                GetCurrentProcess(),
                TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY,
                &mut token,
            )?;
        }
        let mut all = Self {
            token: Handle(token),
            before: Vec::new(),
        };
        for name in [SE_BACKUP_NAME, SE_RESTORE_NAME] {
            let mut id = LUID::default();
            let mut before = TOKEN_PRIVILEGES::default(); // none, when it was on already
            let mut size = 0;
            // SAFETY: the name is a constant of Windows; every structure lives through its call and
            // has room for the one entry that is asked for.
            unsafe {
                LookupPrivilegeValueW(None, name, &mut id)?;
                let want = TOKEN_PRIVILEGES {
                    PrivilegeCount: 1,
                    Privileges: [LUID_AND_ATTRIBUTES {
                        Luid: id,
                        Attributes: SE_PRIVILEGE_ENABLED,
                    }],
                };
                AdjustTokenPrivileges(
                    all.token.0,
                    false,
                    Some(&want),
                    std::mem::size_of::<TOKEN_PRIVILEGES>() as u32,
                    Some(&mut before),
                    Some(&mut size),
                )?;
            }
            all.before.push(before);
        }
        Ok(all)
    }
}

impl Drop for Privileges {
    fn drop(&mut self) {
        for before in &self.before {
            // SAFETY: the token is open and `before` is what Windows gave.
            unsafe {
                let _ = AdjustTokenPrivileges(self.token.0, false, Some(before), 0, None, None);
            }
        }
    }
}

/// Runs `action`, and once more with the rights to back up and to restore files when access was
/// denied, so that a file with an empty access list can be opened too. Without administrator rights
/// the second try is denied like the first.
fn as_administrator<T>(action: impl Fn() -> io::Result<T>) -> io::Result<T> {
    /// Privileges belong to the whole process, so only one thread changes them at a time.
    static ONE: Mutex<()> = Mutex::new(());
    match action() {
        Err(error) if error.raw_os_error() == Some(ERROR_ACCESS_DENIED.0 as i32) => {
            let _one = ONE.lock().unwrap_or_else(PoisonError::into_inner);
            let Ok(_privileges) = Privileges::enable() else {
                return Err(error);
            };
            action()
        }
        result => result,
    }
}

/// Opens a file or folder itself, never what a link points to, also when its access list is
/// empty.
fn open(path: &Path, access: u32) -> io::Result<Handle> {
    let name = wide(path);
    // SAFETY: `name` is NUL terminated and outlives the call; the handle is closed by `Handle`.
    as_administrator(|| unsafe {
        CreateFileW(
            PCWSTR(name.as_ptr()),
            access,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
        .map(Handle)
        .map_err(plain)
    })
}

impl Disk for RealDisk {
    fn create(&self, folder: &Path) -> io::Result<()> {
        let name = wide(folder);
        let descriptor = Descriptor::from_sddl(FOLDER_SDDL).map_err(plain)?;
        let attributes = descriptor.attributes();
        // SAFETY: the name, the attributes and the descriptor live through the call.
        unsafe { CreateDirectoryW(PCWSTR(name.as_ptr()), Some(&attributes)) }.map_err(plain)
    }

    fn look(&self, path: &Path) -> io::Result<Facts> {
        facts(open(path, READ_CONTROL.0 | FILE_READ_ATTRIBUTES.0)?.0)
    }

    fn lock(&self, path: &Path, folder: bool) -> io::Result<()> {
        let handle = open(path, READ_CONTROL.0 | FILE_READ_ATTRIBUTES.0 | WRITE_DAC.0)?;
        // Once more, from the file or folder that is changed now.
        if let Some(problem) = facts(handle.0)?.problem() {
            return Err(io::Error::other(format!("{} {problem}", path.display())));
        }
        let sddl = if folder { FOLDER_SDDL } else { FILE_SDDL };
        let descriptor = Descriptor::from_sddl(sddl).map_err(plain)?;
        // This call changes the open object only. SetNamedSecurityInfo would walk through the
        // folder and change what is in it before it was looked at.
        // SAFETY: the handle has WRITE_DAC and the descriptor lives through the call.
        unsafe {
            SetKernelObjectSecurity(
                handle.0,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                descriptor.pointer(),
            )
        }
        .map_err(plain)
    }

    fn list(&self, folder: &Path) -> io::Result<Vec<PathBuf>> {
        std::fs::read_dir(folder)?.map(|e| Ok(e?.path())).collect()
    }

    fn rename(&self, from: &Path, to: &Path) -> io::Result<()> {
        let (from, to) = (wide(from), wide(to));
        // SAFETY: both names are NUL terminated and outlive the call.
        as_administrator(|| unsafe {
            MoveFileExW(
                PCWSTR(from.as_ptr()),
                PCWSTR(to.as_ptr()),
                MOVE_FILE_FLAGS(0),
            )
            .map_err(plain)
        })
    }
}

/// These need an administrator, as GitHub's runner is.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::wincore::trust::secure;
    use std::fs;
    use std::process::Command;

    fn cmd(args: &[&str]) {
        let out = Command::new("cmd.exe")
            .arg("/C")
            .args(args)
            .output()
            .unwrap();
        assert!(out.status.success(), "{args:?}: {out:?}");
    }

    fn base(name: &str) -> PathBuf {
        let base =
            std::env::temp_dir().join(format!("intermux-folder-{}-{name}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        base
    }

    #[test]
    fn a_new_folder_belongs_to_administrators() {
        if !super::super::token::is_elevated() {
            return;
        }
        let base = base("new");
        let folder = base.join("InterMux");
        assert_eq!(secure(&RealDisk, &folder, 1), Ok(None));
        let facts = RealDisk.look(&folder).unwrap();
        assert!(facts.folder && !facts.link);
        assert_eq!(facts.owner, "S-1-5-32-544");
        // An update finds it as its own and keeps what is in it.
        fs::write(folder.join("routes-state.json"), "routes").unwrap();
        cmd(&[
            "icacls",
            folder.join("routes-state.json").to_str().unwrap(),
            "/setowner",
            "*S-1-5-32-544",
        ]);
        assert_eq!(secure(&RealDisk, &folder, 1), Ok(None));
        assert_eq!(
            fs::read_to_string(folder.join("routes-state.json")).unwrap(),
            "routes"
        );
        fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_foreign_folder_and_a_junction_are_moved_aside() {
        if !super::super::token::is_elevated() {
            return;
        }
        let base = base("foreign");
        let folder = base.join("InterMux");
        fs::create_dir(&folder).unwrap();
        // The group of all users: an owner that is no administrator.
        cmd(&[
            "icacls",
            folder.to_str().unwrap(),
            "/setowner",
            "*S-1-5-32-545",
        ]);
        let replaced = secure(&RealDisk, &folder, 1).unwrap().unwrap();
        assert!(replaced.contains("S-1-5-32-545"), "{replaced}");

        fs::remove_dir(&folder).unwrap();
        let elsewhere = base.join("elsewhere");
        fs::create_dir(&elsewhere).unwrap();
        cmd(&[
            "mklink",
            "/J",
            folder.to_str().unwrap(),
            elsewhere.to_str().unwrap(),
        ]);
        let replaced = secure(&RealDisk, &folder, 2).unwrap().unwrap();
        assert!(replaced.contains("is a link"), "{replaced}");
        assert!(!RealDisk.look(&folder).unwrap().link);

        cmd(&[
            "mklink",
            "/J",
            folder.join("logs").to_str().unwrap(),
            elsewhere.to_str().unwrap(),
        ]);
        assert!(secure(&RealDisk, &folder, 3).unwrap().is_some());
        assert!(!folder.join("logs").exists());
        fs::remove_dir_all(base).unwrap();
    }

    /// Puts the access list in `sddl` on `path` itself, without the folder's.
    fn allow(path: &Path, sddl: &str) {
        let handle = open(path, WRITE_DAC.0).unwrap();
        let descriptor = Descriptor::from_sddl(sddl).unwrap();
        // SAFETY: the handle has WRITE_DAC and the descriptor lives through the call.
        unsafe {
            SetKernelObjectSecurity(
                handle.0,
                DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
                descriptor.pointer(),
            )
        }
        .unwrap_or_else(|error| panic!("{sddl}: {error}"));
    }

    /// Files with an empty access list are kept, also when the folder itself has its list already.
    #[test]
    fn a_folder_with_empty_lists_is_kept() {
        if !super::super::token::is_elevated() {
            return;
        }
        let base = base("empty");
        let folder = base.join("InterMux");
        assert_eq!(secure(&RealDisk, &folder, 1), Ok(None));
        let (state, logs) = (folder.join("routes-state.json"), folder.join("logs"));
        let (setup_log, engine_log) = (folder.join("setup.log"), logs.join("engine.log"));
        fs::create_dir(&logs).unwrap();
        for file in [&state, &setup_log, &engine_log] {
            fs::write(file, "text").unwrap();
        }
        for path in [&state, &setup_log, &engine_log, &logs] {
            // Which owner Windows takes by itself depends on a setting. The engine is SYSTEM.
            let path = path.to_str().unwrap();
            cmd(&["icacls", path, "/setowner", "*S-1-5-18"]);
        }
        let locked = FILE_SDDL.trim_start_matches("O:BA");
        for own in [locked, FOLDER_SDDL.trim_start_matches("O:BA")] {
            allow(&state, locked);
            for path in [&engine_log, &logs, &setup_log] {
                allow(path, "D:");
            }
            allow(&folder, own);
            assert_eq!(secure(&RealDisk, &folder, 2), Ok(None), "{own}");
            for file in [&state, &setup_log, &engine_log] {
                assert_eq!(fs::read_to_string(file).unwrap(), "text", "{own}");
            }
            drop(open_append(&setup_log).unwrap());
        }
        fs::remove_dir_all(base).unwrap();
    }

    /// One thing is wrong each time, and the reason must name it.
    #[test]
    fn a_folder_that_others_may_write_is_moved_aside() {
        if !super::super::token::is_elevated() {
            return;
        }
        let base = base("open");
        let folder = base.join("InterMux");
        let own = "D:P(A;OICI;FA;;;SY)(A;OICI;FA;;;BA)";
        let cases = [
            ("", format!("{own}(A;;0x2;;;BU)"), "S-1-5-32-545"),
            ("", "D:NO_ACCESS_CONTROL".into(), "S-1-1-0"),
            ("logs", format!("{own}(A;OICIIO;FA;;;AU)"), "S-1-5-11"),
            ("setup.log", format!("{own}(A;;0x4;;;BU)"), "S-1-5-32-545"),
        ];
        for (number, (name, sddl, who)) in cases.into_iter().enumerate() {
            let now = 10 * number as u64;
            // The first time it is new, later it is what the last case left.
            assert_eq!(secure(&RealDisk, &folder, now), Ok(None), "{sddl}");
            fs::create_dir(folder.join("logs")).unwrap();
            drop(open_append(&folder.join("setup.log")).unwrap());
            cmd(&[
                "icacls",
                folder.join("logs").to_str().unwrap(),
                "/setowner",
                "*S-1-5-32-544",
            ]);
            assert_eq!(secure(&RealDisk, &folder, now), Ok(None), "{sddl}");
            let path = if name.is_empty() {
                folder.clone()
            } else {
                folder.join(name)
            };
            allow(&path, &sddl);
            let replaced = secure(&RealDisk, &folder, now).unwrap().expect(&sddl);
            let reason = format!("{} can be changed by {who}", path.display());
            assert!(replaced.contains(&reason), "{replaced}, not {reason}");
        }
        // The missing target of a link is made by Windows itself.
        fs::remove_dir(&folder).unwrap();
        let gone = base.join("gone");
        fs::create_dir(&gone).unwrap();
        cmd(&[
            "mklink",
            "/J",
            folder.to_str().unwrap(),
            gone.to_str().unwrap(),
        ]);
        fs::remove_dir(&gone).unwrap();
        let replaced = secure(&RealDisk, &folder, 99).unwrap().unwrap();
        assert!(replaced.contains("is a link"), "{replaced}");
        fs::remove_dir_all(base).unwrap();
    }

    /// What Windows makes of every list in the shared cases, read back from a real file or folder.
    #[test]
    fn who_may_write_a_real_file() {
        if !super::super::token::is_elevated() {
            return;
        }
        let base = base("lists");
        let text = include_str!("../../../../tests/data/folder_access.json");
        let all: serde_json::Value = serde_json::from_str(text).unwrap();
        let mut wrong = Vec::new();
        for (number, case) in all["cases"].as_array().unwrap().iter().enumerate() {
            let sddl = case["sddl"].as_str().unwrap();
            if sddl.is_empty() {
                continue;
            }
            let path = base.join(number.to_string());
            if case["folder"] == true {
                fs::create_dir(&path).unwrap();
            } else {
                fs::write(&path, "").unwrap();
            }
            allow(&path, sddl);
            let got = RealDisk.look(&path).unwrap().writer;
            if got.is_none() != (case["writer"] == "") {
                wrong.push(format!("{}: {got:?}", case["name"]));
            }
            allow(&path, FILE_SDDL.trim_start_matches("O:BA")); // so that it can be deleted
        }
        assert!(wrong.is_empty(), "{wrong:#?}");
        fs::remove_dir_all(base).unwrap();
    }
}

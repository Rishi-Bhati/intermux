//! `InterMux.exe --tray`: the notification-area icon, the Windows twin of the Linux tray. It runs
//! as the signed-in user in its own small process: a hidden window owns the icon and the menu, one
//! thread reads the engine's pipe, and each route change goes through a bridge started for it, like
//! the window's. What the menu says and does is decided in `intermux_common::tray` and
//! `crate::wincore::tray`; this file only draws it.

use super::{Handle, autostart, log::Log, paths, pipe, proc, service, token, wide};
use crate::wincore::engine_api::{SERVICE_NAME, parse_interfaces, parse_status};
use crate::wincore::routes::StoreFile;
use crate::wincore::snapshot::{RateTracker, rate_samples};
use crate::wincore::tray::{self as logic, Entry, Inputs, Mark, WATCHED, Watch};
use intermux_common::tray::ops::{self, Outcome};
use intermux_common::tray::{
    self as shared, Action, IconState, RateLimiter, Snapshot, View, bridge, request,
};
use serde_json::json;
use std::cell::RefCell;
use std::collections::BTreeSet;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::thread;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, DIB_RGB_COLORS, DeleteObject, GetDC, GetDIBits,
    ReleaseDC,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetDpiForWindow, GetSystemMetricsForDpi};
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_LARGE_ICON,
    NIIF_RESPECT_QUIET_TIME, NIIF_USER, NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION,
    NIN_SELECT, NINF_KEY, NOTIFY_ICON_DATA_FLAGS, NOTIFYICON_VERSION_4, NOTIFYICONDATAW,
    NOTIFYICONDATAW_0, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

const CLASS: PCWSTR = w!("InterMuxTray");
const WM_ICON: u32 = WM_APP + 1;
/// Something is in the event channel.
const WM_EVENT: u32 = WM_APP + 2;
const ICON_ID: u32 = 1;
const RETRY_TIMER: usize = 1;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// Polls in a row that find the service gone before the tray believes InterMux was removed.
const GONE_AFTER: u32 = 2;

enum Event {
    Snapshot(Snapshot),
    Done {
        key: String,
        action: Action,
        result: Result<Outcome, String>,
    },
    /// The engine service was there and is not any more: InterMux was uninstalled.
    Uninstalled,
}

enum Wake {
    /// Someone points at the icon.
    Watched,
    /// A change was made.
    Now,
}

/// Lets the worker threads reach the window's thread.
#[derive(Clone)]
struct Outbox {
    events: Sender<Event>,
    window: isize,
}

impl Outbox {
    fn send(&self, event: Event) {
        if self.events.send(event).is_ok() {
            // SAFETY: posting to a window that is gone only fails.
            let _ = unsafe {
                PostMessageW(
                    Some(HWND(self.window as *mut _)),
                    WM_EVENT,
                    WPARAM(0),
                    LPARAM(0),
                )
            };
        }
    }
}

struct Tray {
    window: HWND,
    log: Log,
    snapshot: Snapshot,
    busy: BTreeSet<String>,
    watch: Watch,
    limiter: RateLimiter,
    view: View,
    icon: HICON,
    icon_look: (i32, bool),
    added: bool,
    menu_open: bool,
    hovered: Option<Instant>,
    taskbar_created: u32,
    wake: Sender<Wake>,
    events: Receiver<Event>,
    outbox: Outbox,
}

thread_local! {
    /// The window procedure's state. Never keep it borrowed across a call that runs a message loop
    /// (a menu) or sends messages to this window.
    static TRAY: RefCell<Option<Tray>> = const { RefCell::new(None) };
}

fn with_tray<R>(f: impl FnOnce(&mut Tray) -> R) -> Option<R> {
    TRAY.with(|tray| {
        tray.try_borrow_mut()
            .ok()
            .and_then(|mut tray| tray.as_mut().map(f))
    })
}

// ---- starting, finding and stopping it ---------------------------------------------------------------

fn find_window() -> Option<HWND> {
    // SAFETY: plain lookup by class name.
    unsafe { FindWindowW(CLASS, PCWSTR::null()) }.ok()
}

/// A tray icon is there in this sign-in session.
pub fn is_running() -> bool {
    find_window().is_some()
}

/// Starts the tray; a second one exits at once.
pub fn start() {
    let _ = Command::new(autostart::tray_exe())
        .arg("--tray")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
}

/// Closes the tray of this session and waits until its process is gone, so its file can be replaced.
pub fn stop(wait: Duration) {
    let Some(window) = find_window() else { return };
    let mut pid = 0;
    // SAFETY: `pid` is a valid out pointer; posting to a window that is gone only fails.
    unsafe {
        GetWindowThreadProcessId(window, Some(&mut pid));
        let _ = PostMessageW(Some(window), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
    proc::wait_gone(&[pid], wait);
}

pub fn run() -> u8 {
    // One per sign-in session, however it is started. The handle lives as long as the process.
    // SAFETY: a named mutex without special rights.
    let _single = match unsafe { CreateMutexW(None, false, w!("Local\\InterMux.Tray")) } {
        Ok(handle) => {
            // SAFETY: reads the calling thread's last error, set by the call above.
            let exists = unsafe { GetLastError() } == ERROR_ALREADY_EXISTS;
            let handle = Handle(handle);
            if exists {
                return 0;
            }
            handle
        }
        // It belongs to another account's process in this session: that one shows the icon.
        Err(_) => return 0,
    };
    let log = Log::new(paths::user_dir().join("logs").join("tray.log"));
    match open(log) {
        Ok(()) => {
            message_loop();
            0
        }
        Err(message) => {
            Log::new(paths::user_dir().join("logs").join("tray.log")).line(&message);
            1
        }
    }
}

fn open(log: Log) -> Result<(), String> {
    autostart::repair();
    // SAFETY: standard window creation; the class name and the procedure outlive the window. The
    // window is never shown, but it is a real top-level one: message-only windows do not hear that
    // the taskbar was created again.
    let (window, taskbar_created) = unsafe {
        let instance: HINSTANCE = GetModuleHandleW(None)
            .map_err(|e| format!("no module handle: {e}"))?
            .into();
        let class = WNDCLASSW {
            lpfnWndProc: Some(window_proc),
            hInstance: instance,
            lpszClassName: CLASS,
            ..Default::default()
        };
        if RegisterClassW(&class) == 0 {
            return Err(format!(
                "cannot register the tray window: {}",
                windows::core::Error::from_thread()
            ));
        }
        let window = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            CLASS,
            w!("InterMux tray"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(instance),
            None,
        )
        .map_err(|e| format!("cannot create the tray window: {e}"))?;
        let taskbar_created = RegisterWindowMessageW(w!("TaskbarCreated"));
        // Explorer runs with normal rights; an elevated tray would not hear it otherwise.
        let _ = ChangeWindowMessageFilterEx(window, taskbar_created, MSGFLT_ALLOW, None);
        (window, taskbar_created)
    };
    let (events_in, events) = mpsc::channel();
    let (wake, woken) = mpsc::channel();
    let outbox = Outbox {
        events: events_in,
        window: window.0 as isize,
    };
    let snapshot = Snapshot::default();
    let mut tray = Tray {
        view: shared::build(&snapshot, &BTreeSet::new(), autostart::is_enabled()),
        window,
        log,
        snapshot,
        busy: BTreeSet::new(),
        watch: Watch::default(),
        limiter: RateLimiter::new(Duration::from_secs(10)),
        icon: HICON::default(),
        icon_look: (0, false),
        added: false,
        menu_open: false,
        hovered: None,
        taskbar_created,
        wake,
        events,
        outbox: outbox.clone(),
    };
    tray.show();
    TRAY.with(|slot| *slot.borrow_mut() = Some(tray));
    thread::spawn(move || poll_engine(&outbox, &woken));
    Ok(())
}

fn message_loop() {
    let mut message = MSG::default();
    // SAFETY: the usual loop; 0 is WM_QUIT and -1 an error.
    unsafe {
        while GetMessageW(&mut message, None, 0, 0).0 > 0 {
            let _ = TranslateMessage(&message);
            DispatchMessageW(&message);
        }
    }
}

// ---- reading the engine ----------------------------------------------------------------------------

/// Asks the engine now and then, more often while someone looks. Sleeps on the channel in between.
fn poll_engine(outbox: &Outbox, woken: &Receiver<Wake>) {
    let Some(sid) = token::current_user_sid() else {
        return;
    };
    // Bring a stopped engine up once, as the Linux tray starts its daemon.
    if service::status(SERVICE_NAME).is_ok_and(|s| s == service::Status::Stopped) {
        let _ = service::start(SERVICE_NAME);
    }
    let started = Instant::now();
    let mut store = StoreFile::reader(&paths::routes_file());
    let mut rates = RateTracker::default();
    let mut watched_until = None;
    let (mut seen_service, mut gone) = (false, 0);
    loop {
        let snapshot = read_engine(&sid, &mut store, &mut rates, started).unwrap_or_default();
        if snapshot.connected {
            (seen_service, gone) = (true, 0);
        } else {
            match service::status(SERVICE_NAME) {
                Ok(service::Status::Missing) if seen_service => gone += 1,
                Ok(service::Status::Missing) | Err(_) => {}
                Ok(_) => (seen_service, gone) = (true, 0),
            }
            if gone >= GONE_AFTER {
                outbox.send(Event::Uninstalled);
                return;
            }
        }
        let polled = Instant::now();
        let watched = |until: Option<Instant>| until.is_some_and(|until| Instant::now() < until);
        let mut wait = logic::poll_wait(watched(watched_until), &snapshot);
        outbox.send(Event::Snapshot(snapshot));
        loop {
            match woken.recv_timeout(wait.saturating_sub(polled.elapsed())) {
                Ok(Wake::Now) | Err(RecvTimeoutError::Timeout) => break,
                Ok(Wake::Watched) => {
                    watched_until = Some(Instant::now() + WATCHED);
                    wait = Duration::from_secs(1);
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        }
    }
}

fn read_engine(
    sid: &str,
    store: &mut StoreFile,
    rates: &mut RateTracker,
    started: Instant,
) -> Option<Snapshot> {
    let nics = parse_interfaces(&pipe::call("interfaces", json!({})).ok()?);
    let status = parse_status(&pipe::call("status", json!({})).ok()?);
    store.refresh();
    rates.update(&rate_samples(&nics, None), started.elapsed().as_secs_f64());
    Some(logic::snapshot(&Inputs {
        nics: &nics,
        status: &status,
        store,
        rates,
        procs: &proc::list(),
        user_sid: sid,
    }))
}

// ---- changing something ----------------------------------------------------------------------------

/// This same exe in `--bridge` mode, for one request.
fn call_bridge(op: &str, args: serde_json::Value) -> Result<serde_json::Value, bridge::Failure> {
    let exe = std::env::current_exe().map_err(|e| {
        bridge::Failure::new("no_bridge", format!("Could not find InterMux.exe: {e}"))
    })?;
    let mut command = Command::new(exe);
    command
        .arg("--bridge")
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    bridge::call(command, op, args, bridge::TIMEOUT)
}

/// Blocking.
fn run_action(action: &Action) -> Result<Outcome, String> {
    match ops::request(action) {
        Some((op, args)) => call_bridge(op, args)
            .map(|_| Outcome::Done)
            .map_err(|e| e.message),
        None => {
            let routes = std::fs::read_to_string(paths::routes_file()).unwrap_or_default();
            ops::run_move(action, &routes, true, call_bridge)
        }
    }
}

/// Starts InterMux; a window that is already open comes to the front instead.
fn open_window() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let child = Command::new(exe).spawn().map_err(|e| e.to_string())?;
    // SAFETY: passes on the right to come to the front that the click on the menu gave us.
    let _ = unsafe { AllowSetForegroundWindow(child.id()) };
    Ok(())
}

impl Tray {
    fn rebuild(&mut self) {
        self.view = shared::build(&self.snapshot, &self.busy, autostart::is_enabled());
        self.show();
    }

    fn act(&mut self, action: Action) {
        match action {
            Action::Quit => {
                // SAFETY: posts to our own window; the borrow has ended when it is handled.
                let _ = unsafe { PostMessageW(Some(self.window), WM_CLOSE, WPARAM(0), LPARAM(0)) };
            }
            Action::OpenGui => self.open_window(),
            Action::ToggleAutostart => {
                if let Err(message) = autostart::set(!autostart::is_enabled()) {
                    self.notify("InterMux: could not change Start at sign-in", &message);
                }
                self.rebuild();
            }
            action => {
                let Some(key) = ops::busy_key(&action).map(str::to_string) else {
                    return;
                };
                if !self.busy.insert(key.clone()) {
                    return;
                }
                let outbox = self.outbox.clone();
                thread::spawn(move || {
                    let result = run_action(&action);
                    outbox.send(Event::Done {
                        key,
                        action,
                        result,
                    });
                });
                self.rebuild();
            }
        }
    }

    fn open_window(&mut self) {
        if let Err(message) = open_window() {
            self.notify("InterMux: could not open the window", &message);
        }
    }

    fn handle(&mut self, event: Event) {
        match event {
            Event::Snapshot(snapshot) => {
                let changes = self.watch.update(&snapshot, &self.busy);
                self.snapshot = snapshot;
                for change in changes {
                    if let Some((key, text)) = shared::notification(&change, &self.snapshot)
                        && self.limiter.allow(&key, Instant::now())
                    {
                        self.notify(&text, "");
                    }
                }
                self.rebuild();
            }
            Event::Done {
                key,
                action,
                result,
            } => {
                self.busy.remove(&key);
                match result {
                    Ok(Outcome::Done) => {}
                    Ok(Outcome::AskInWindow(ask)) => {
                        if let Some(Err(error)) =
                            request::default_path().map(|path| request::write(&path, &ask))
                        {
                            self.log
                                .line(&format!("cannot leave the move for the window: {error}"));
                        }
                        self.open_window();
                    }
                    Err(message) => {
                        let summary = ops::failure_summary(&action);
                        self.log.line(&format!("{summary}: {message}"));
                        self.notify(&summary, &message);
                    }
                }
                self.rebuild();
                let _ = self.wake.send(Wake::Now);
            }
            Event::Uninstalled => {
                let _ = autostart::set(false);
                self.act(Action::Quit);
            }
        }
    }

    // ---- the icon ----

    fn data(&self, flags: NOTIFY_ICON_DATA_FLAGS) -> NOTIFYICONDATAW {
        let mut data = NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.window,
            uID: ICON_ID,
            uFlags: flags,
            uCallbackMessage: WM_ICON,
            hIcon: self.icon,
            ..Default::default()
        };
        fill(&mut data.szTip, &logic::tooltip(&self.view));
        data
    }

    /// Adds the icon, or brings it up to date.
    fn show(&mut self) {
        self.refresh_icon();
        let data = self.data(NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP);
        // SAFETY: `data` is filled in and lives through the calls.
        unsafe {
            // Trying to change it first also finds an icon whose adding only seemed to fail.
            if Shell_NotifyIconW(NIM_MODIFY, &data).as_bool() {
                if self.added {
                    return;
                }
            } else if !Shell_NotifyIconW(NIM_ADD, &data).as_bool() {
                // No taskbar yet (at sign-in) or it is busy: try again shortly.
                self.added = false;
                SetTimer(Some(self.window), RETRY_TIMER, 2000, None);
                return;
            }
            let version = NOTIFYICONDATAW {
                Anonymous: NOTIFYICONDATAW_0 {
                    uVersion: NOTIFYICON_VERSION_4,
                },
                ..self.data(NOTIFY_ICON_DATA_FLAGS(0))
            };
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &version);
            let _ = KillTimer(Some(self.window), RETRY_TIMER);
        }
        self.added = true;
    }

    fn remove(&mut self) {
        let data = self.data(NOTIFY_ICON_DATA_FLAGS(0));
        // SAFETY: `data` names our icon; the icon handle is ours and not used again.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &data);
            let _ = DestroyIcon(self.icon);
        }
        self.icon = HICON::default();
    }

    fn notify(&mut self, summary: &str, body: &str) {
        let (title, text) = logic::balloon(summary, body);
        let mut data = self.data(NIF_INFO);
        fill(&mut data.szInfoTitle, &title);
        fill(&mut data.szInfo, &text);
        data.dwInfoFlags = NIIF_USER | NIIF_LARGE_ICON | NIIF_RESPECT_QUIET_TIME;
        // SAFETY: the metric call has no pointers.
        let large = unsafe { GetSystemMetricsForDpi(SM_CXICON, taskbar_dpi()) };
        let icon = load_icon(large, false);
        data.hBalloonIcon = icon.unwrap_or(self.icon);
        // SAFETY: `data` is filled in; the shell copies the icon.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &data);
            if let Some(icon) = icon {
                let _ = DestroyIcon(icon);
            }
        }
    }

    /// Loads the picture again when the taskbar's scale or the state changed.
    fn refresh_icon(&mut self) {
        // SAFETY: the metric call has no pointers.
        let size = unsafe { GetSystemMetricsForDpi(SM_CXSMICON, taskbar_dpi()) }.max(16);
        let look = (size, self.view.icon == IconState::Attention);
        if look == self.icon_look && !self.icon.is_invalid() {
            return;
        }
        let Some(icon) = load_icon(size, look.1) else {
            return;
        };
        let old = std::mem::replace(&mut self.icon, icon);
        self.icon_look = look;
        if !old.is_invalid() {
            // SAFETY: the shell has its own copy, and nothing else uses the old handle.
            let _ = unsafe { DestroyIcon(old) };
        }
    }
}

/// Copies text into a fixed, NUL-terminated field. The callers have cut it to fit.
fn fill(field: &mut [u16], text: &str) {
    let last = field.len() - 1;
    for (slot, unit) in field[..last].iter_mut().zip(text.encode_utf16()) {
        *slot = unit;
    }
}

/// The scale of the taskbar the icon sits on.
fn taskbar_dpi() -> u32 {
    // SAFETY: plain queries; a window that is gone gives 0.
    unsafe {
        FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null())
            .map(|taskbar| GetDpiForWindow(taskbar))
            .ok()
            .filter(|dpi| *dpi > 0)
            .unwrap_or_else(|| GetDpiForSystem())
    }
}

/// The exe's icon at `size` pixels, with the amber dot when something needs attention.
fn load_icon(size: i32, attention: bool) -> Option<HICON> {
    // SAFETY: resource 1 is the icon `build.rs` embeds.
    let plain = unsafe {
        let module: HINSTANCE = GetModuleHandleW(None).ok()?.into();
        #[allow(clippy::manual_dangling_ptr)]
        let name = PCWSTR(1 as *const u16);
        HICON(
            LoadImageW(Some(module), name, IMAGE_ICON, size, size, LR_DEFAULTCOLOR)
                .ok()?
                .0,
        )
    };
    if !attention {
        return Some(plain);
    }
    let Some(dotted) = with_dot(plain, size) else {
        return Some(plain);
    };
    // SAFETY: `plain` is ours and was replaced.
    let _ = unsafe { DestroyIcon(plain) };
    Some(dotted)
}

fn with_dot(plain: HICON, size: i32) -> Option<HICON> {
    let side = size as usize;
    let mut pixels = vec![0u8; side * side * 4];
    let mut format = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: size,
            // Top row first.
            biHeight: -size,
            biPlanes: 1,
            biBitCount: 32,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: `pixels` holds size x size 32-bit pixels as `format` says; every GDI object made here
    // is deleted here, and CreateIconIndirect copies the bitmaps.
    unsafe {
        let mut parts = ICONINFO::default();
        GetIconInfo(plain, &mut parts).ok()?;
        let screen = GetDC(None);
        let rows = GetDIBits(
            screen,
            parts.hbmColor,
            0,
            size as u32,
            Some(pixels.as_mut_ptr().cast()),
            &mut format,
            DIB_RGB_COLORS,
        );
        ReleaseDC(None, screen);
        let _ = DeleteObject(parts.hbmColor.into());
        let made = (rows == size).then(|| {
            logic::attention_dot(&mut pixels, side);
            let color = CreateBitmap(size, size, 1, 32, Some(pixels.as_ptr().cast()));
            let icon = CreateIconIndirect(&ICONINFO {
                fIcon: true.into(),
                hbmColor: color,
                ..parts
            });
            let _ = DeleteObject(color.into());
            icon.ok()
        });
        let _ = DeleteObject(parts.hbmMask.into());
        made.flatten()
    }
}

// ---- the menu and the window procedure ---------------------------------------------------------------

fn build_menu(entries: &[Entry]) -> windows::core::Result<HMENU> {
    // SAFETY: labels outlive the calls that copy them; a submenu belongs to its parent once appended.
    unsafe {
        let menu = CreatePopupMenu()?;
        for entry in entries {
            match entry {
                Entry::Separator => AppendMenuW(menu, MF_SEPARATOR, 0, PCWSTR::null())?,
                Entry::Item {
                    label,
                    enabled,
                    mark,
                    command,
                } => {
                    let mut text = wide(label);
                    let mut state = MENU_ITEM_STATE::default();
                    if !enabled {
                        state |= MFS_DISABLED;
                    }
                    if *mark != Mark::None {
                        state |= MFS_CHECKED;
                    }
                    let item = MENUITEMINFOW {
                        cbSize: std::mem::size_of::<MENUITEMINFOW>() as u32,
                        fMask: MIIM_FTYPE | MIIM_STATE | MIIM_ID | MIIM_STRING,
                        fType: if *mark == Mark::Radio {
                            MFT_RADIOCHECK
                        } else {
                            MFT_STRING
                        },
                        fState: state,
                        wID: *command,
                        dwTypeData: windows::core::PWSTR(text.as_mut_ptr()),
                        ..Default::default()
                    };
                    InsertMenuItemW(menu, u32::MAX, true, &item)?;
                }
                Entry::Sub { label, children } => {
                    let text = wide(label);
                    AppendMenuW(
                        menu,
                        MF_POPUP,
                        build_menu(children)?.0 as usize,
                        PCWSTR(text.as_ptr()),
                    )?;
                }
            }
        }
        Ok(menu)
    }
}

/// Shows the menu at `at` and carries out what was picked.
fn show_menu(at: POINT) {
    let opened = with_tray(|tray| {
        if std::mem::replace(&mut tray.menu_open, true) {
            return None;
        }
        // Task Manager may have changed the sign-in switch meanwhile.
        tray.rebuild();
        Some((tray.window, logic::entries(&tray.view.menu)))
    });
    let Some((window, (entries, actions))) = opened.flatten() else {
        return;
    };
    // The state is not borrowed here: the menu runs its own message loop.
    // SAFETY: the menu is ours and destroyed with its submenus after use.
    let picked = unsafe {
        match build_menu(&entries) {
            Ok(menu) => {
                // Without this the menu would stay open when the user clicks elsewhere.
                let _ = SetForegroundWindow(window);
                let side = if GetSystemMetrics(SM_MENUDROPALIGNMENT) != 0 {
                    TPM_RIGHTALIGN
                } else {
                    TPM_LEFTALIGN
                };
                let flags = side | TPM_BOTTOMALIGN | TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_NONOTIFY;
                let picked = TrackPopupMenuEx(menu, flags.0, at.x, at.y, window, None).0;
                let _ = PostMessageW(Some(window), WM_NULL, WPARAM(0), LPARAM(0));
                let _ = DestroyMenu(menu);
                picked
            }
            Err(_) => 0,
        }
    };
    with_tray(|tray| {
        tray.menu_open = false;
        if let Some(action) = usize::try_from(picked - 1)
            .ok()
            .and_then(|index| actions.get(index))
        {
            tray.act(action.clone());
        }
    });
}

extern "system" fn window_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    const KEY_SELECT: u32 = NIN_SELECT | NINF_KEY;
    match message {
        WM_ICON => {
            match (lparam.0 & 0xffff) as u32 {
                // Left click opens the menu too, as on Linux.
                NIN_SELECT | KEY_SELECT | WM_CONTEXTMENU => {
                    // Signed: a monitor may lie left of or above the main one.
                    let (x, y) = (wparam.0 as u16 as i16, (wparam.0 >> 16) as u16 as i16);
                    show_menu(POINT {
                        x: x.into(),
                        y: y.into(),
                    });
                }
                WM_MOUSEMOVE => {
                    with_tray(|tray| {
                        if tray
                            .hovered
                            .is_none_or(|at| at.elapsed() >= Duration::from_secs(1))
                        {
                            tray.hovered = Some(Instant::now());
                            let _ = tray.wake.send(Wake::Watched);
                        }
                    });
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_EVENT => {
            while let Some(event) = with_tray(|tray| tray.events.try_recv().ok()).flatten() {
                with_tray(|tray| tray.handle(event));
            }
            LRESULT(0)
        }
        WM_TIMER | WM_DPICHANGED | WM_DISPLAYCHANGE | WM_SETTINGCHANGE => {
            with_tray(Tray::show);
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: our own window and, when a menu is open, our own menu.
            unsafe {
                let _ = EndMenu();
                let _ = DestroyWindow(window);
            }
            LRESULT(0)
        }
        WM_ENDSESSION if wparam.0 != 0 => {
            with_tray(Tray::remove);
            LRESULT(0)
        }
        WM_DESTROY => {
            with_tray(Tray::remove);
            // SAFETY: ends this thread's message loop.
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => {
            // Explorer started again and knows no icons.
            let restarted = with_tray(|tray| {
                let restarted = message != 0 && message == tray.taskbar_created;
                if restarted {
                    tray.added = false;
                    tray.show();
                }
                restarted
            });
            if restarted == Some(true) {
                return LRESULT(0);
            }
            // SAFETY: default handling of our own window's message.
            unsafe { DefWindowProcW(window, message, wparam, lparam) }
        }
    }
}

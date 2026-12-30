#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod bridge;
mod cli;
mod dropped;
mod model;
mod newsletter;
mod notices;
mod private_file;
mod ui;
mod updates;
#[cfg(windows)]
mod win;
mod wincore;

use model::State;
use rune::{App, AppSpec};
use std::cell::RefCell;
#[cfg(unix)]
use std::fs::File;
use std::io::Write;
#[cfg(unix)]
use std::os::fd::{FromRawFd, RawFd};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

const DEFAULT_SIZE: (f32, f32) = (1240.0, 775.0);
const MIN_SIZE: (f32, f32) = (660.0, 480.0);
const WINDOW_UNAVAILABLE: u8 = 75;
#[cfg(unix)]
const READY_FD: &str = "INTERMUX_UI_READY_FD";

/// The launcher's pipe for "the first frame is on screen": until a byte arrives there, any exit
/// (a panic or a driver crash included) makes the launcher open the Tk interface instead.
#[cfg(unix)]
fn take_ready_pipe() -> Option<File> {
    let fd: RawFd = std::env::var(READY_FD).ok()?.parse().ok()?;
    // SAFETY: called before any other thread starts, so nothing else reads or writes the environment.
    unsafe { std::env::remove_var(READY_FD) };
    // Only an inherited pipe the launcher passed is taken over; never the standard streams.
    if fd <= 2 || unsafe { libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC) } != 0 {
        return None;
    }
    // SAFETY: the launcher passed this descriptor to this process alone, and it is not used elsewhere.
    Some(unsafe { File::from_raw_fd(fd) })
}

/// The exit status the Windows setup and bridge entry points return.
#[cfg(windows)]
fn exit_with(code: u8) -> ExitCode {
    ExitCode::from(code)
}

fn main() -> ExitCode {
    match cli::parse(std::env::args().skip(1)) {
        cli::Command::Version => return print_version(),
        #[cfg(windows)]
        cli::Command::Bridge => return exit_with(win::bridge::run()),
        #[cfg(windows)]
        cli::Command::Setup => return exit_with(win::setup::run_setup()),
        #[cfg(windows)]
        cli::Command::Uninstall => return exit_with(win::setup::run_uninstall()),
        #[cfg(windows)]
        cli::Command::Tray => return exit_with(win::tray::run()),
        _ => {}
    }
    // The native launcher is deliberately outside the privileged polkit executable.
    #[cfg(unix)]
    if unsafe { libc::getuid() == 0 || libc::geteuid() == 0 } {
        eprintln!("InterMux must run as a regular user.");
        return ExitCode::FAILURE;
    }
    #[cfg(unix)]
    let ready_pipe = RefCell::new(take_ready_pipe());
    #[cfg(not(unix))]
    let ready_pipe: RefCell<Option<std::fs::File>> = RefCell::new(None);
    rune::set_app_id("intermux");
    let headless = rune::is_headless();
    let preview = std::env::args().any(|arg| arg == "--scene" || arg.starts_with("--scene="));
    if !headless && !preview && !rune::single_instance("org.intermux.InterMux") {
        return ExitCode::SUCCESS;
    }

    // A preview or headless run starts from defaults and never writes ui.json.
    let remembered = !headless && !preview;
    let size = if remembered {
        ui::memory::default_path()
            .map(|path| ui::memory::load(&path))
            .and_then(|memory| memory.window)
            .map_or(DEFAULT_SIZE, |[w, h]| {
                (w.max(MIN_SIZE.0), h.max(MIN_SIZE.1))
            })
    } else {
        DEFAULT_SIZE
    };
    let init: fn() -> State = if remembered {
        State::restored
    } else {
        State::default
    };
    let spec = AppSpec {
        min_size: Some(MIN_SIZE),
        scenes: ui::SCENES,
        fonts: &[
            include_bytes!("../fonts/SchibstedGrotesk.ttf"),
            include_bytes!("../fonts/JetBrainsMono.ttf"),
        ],
        families: ("Schibsted Grotesk", "JetBrains Mono"),
        setup: Some(State::set_up_images),
        on_key: Some(ui::on_key),
        poll: Some(ui::poll),
        ..AppSpec::new("InterMux", size, init, ui::view)
    };
    let app = App::new(spec);
    if headless || preview {
        return finish(app.try_run(), None, false);
    }

    let bridge = Rc::new(RefCell::new(None));
    let ready = Arc::new(AtomicBool::new(false));
    let handle = app.handle();
    let app = app.on_ready({
        let bridge = Rc::clone(&bridge);
        let ready = Arc::clone(&ready);
        let handle = handle.clone();
        move |_| {
            if let Some(mut pipe) = ready_pipe.borrow_mut().take() {
                let _ = pipe.write_all(b"1");
            }
            if !ready.swap(true, Ordering::AcqRel) {
                let window = handle.clone();
                handle.update(move |state, _| state.newsletter.window = Some(window));
                newsletter::start(handle.clone());
                *bridge.borrow_mut() = Some(bridge::Bridge::start(handle.clone()));
                updates::start(handle.clone());
            }
        }
    });
    // Rune can recover a lost surface, but it keeps running windowless on initial creation failure.
    let done = Arc::new(AtomicBool::new(false));
    let watchdog = thread::spawn({
        let handle = handle.clone();
        let done = Arc::clone(&done);
        let ready = Arc::clone(&ready);
        move || {
            while !done.load(Ordering::Acquire) && !ready.load(Ordering::Acquire) {
                if handle.window_error().is_some() {
                    handle.quit();
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
        }
    });
    // A normal close ends the process inside `try_run`; this is the last thing that still runs.
    rune::fast_exit(|| {
        bridge::closing();
        newsletter::finish();
    });
    let result = app.try_run();
    done.store(true, Ordering::Release);
    let _ = watchdog.join();
    bridge.borrow_mut().take();
    finish(
        result,
        handle.window_error(),
        !ready.load(Ordering::Acquire),
    )
}

fn print_version() -> ExitCode {
    #[cfg(windows)]
    win::attach_parent_console();
    println!("{}", cli::version_line());
    ExitCode::SUCCESS
}

fn finish(result: Result<(), String>, window_error: Option<String>, startup: bool) -> ExitCode {
    if let Some(error) = result.err().or(window_error) {
        eprintln!("InterMux: {error}");
        return if startup {
            ExitCode::from(WINDOW_UNAVAILABLE)
        } else {
            ExitCode::FAILURE
        };
    }
    ExitCode::SUCCESS
}

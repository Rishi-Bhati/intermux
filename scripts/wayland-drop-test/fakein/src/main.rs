//! Drives KWin's pointer through org_kde_kwin_fake_input. Args: a list of steps:
//! `move X Y` (absolute), `rel DX DY`, `down`, `up`, `sleep MS`, `glide X Y N MS` (N steps from
//! the last absolute point, MS between them).
use std::time::Duration;
use wayland_client::{globals::{registry_queue_init, GlobalListContents}, protocol::wl_registry, Connection, Dispatch, QueueHandle};
use wayland_protocols_plasma::fake_input::client::org_kde_kwin_fake_input::OrgKdeKwinFakeInput;

struct S;
impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for S {
    fn event(_: &mut S, _: &wl_registry::WlRegistry, _: wl_registry::Event, _: &GlobalListContents, _: &Connection, _: &QueueHandle<S>) {}
}
impl Dispatch<OrgKdeKwinFakeInput, ()> for S {
    fn event(_: &mut S, _: &OrgKdeKwinFakeInput, _: <OrgKdeKwinFakeInput as wayland_client::Proxy>::Event, _: &(), _: &Connection, _: &QueueHandle<S>) {}
}

fn main() {
    let conn = Connection::connect_to_env().expect("connect");
    let (globals, mut queue) = registry_queue_init::<S>(&conn).expect("registry");
    let qh = queue.handle();
    let fi: OrgKdeKwinFakeInput = globals.bind(&qh, 3..=5, ()).expect("org_kde_kwin_fake_input not offered");
    fi.authenticate("fakein".into(), "dnd test".into());
    queue.roundtrip(&mut S).unwrap();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    let (mut lx, mut ly) = (0.0f64, 0.0f64);
    let f = |s: &str| s.parse::<f64>().unwrap();
    while i < args.len() {
        match args[i].as_str() {
            "move" => { lx = f(&args[i + 1]); ly = f(&args[i + 2]); fi.pointer_motion_absolute(lx, ly); i += 3; }
            "rel" => { fi.pointer_motion(f(&args[i + 1]), f(&args[i + 2])); i += 3; }
            "down" => { fi.button(0x110, 1); i += 1; }
            "up" => { fi.button(0x110, 0); i += 1; }
            "sleep" => { conn.flush().unwrap(); std::thread::sleep(Duration::from_millis(f(&args[i + 1]) as u64)); i += 2; }
            "glide" => {
                let (tx, ty, n, ms) = (f(&args[i + 1]), f(&args[i + 2]), f(&args[i + 3]) as usize, f(&args[i + 4]) as u64);
                for k in 1..=n {
                    let t = k as f64 / n as f64;
                    fi.pointer_motion_absolute(lx + (tx - lx) * t, ly + (ty - ly) * t);
                    conn.flush().unwrap();
                    std::thread::sleep(Duration::from_millis(ms));
                }
                lx = tx; ly = ty; i += 5;
            }
            other => panic!("unknown step {other}"),
        }
        queue.roundtrip(&mut S).unwrap();
    }
    conn.flush().unwrap();
}

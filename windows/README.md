# InterMux for Windows

This folder holds the InterMux engine for Windows, written in Go. The Android app uses the same engine. This file is about the source. To install and use InterMux on Windows, see [Trying the 3.0 beta](../README.md#trying-the-30-beta) in the main README.

The earlier Windows edition, a Python app with one SOCKS5 proxy per network, was removed from this folder. Its source is still in the [2.2.1 tag](https://github.com/Rishi-Bhati/intermux/tree/linux-v2.2.1/windows).

## Parts

`InterMux.exe` is one file. It contains the window, the tray, the setup, the engine and `wintun.dll`.

| Part | Source | Runs as |
|------|--------|---------|
| Window and tray (`InterMux.exe --tray`) | `rust/intermux-ui` | You, without administrator rights |
| Setup and uninstall (`--setup`, `--uninstall`) | `rust/intermux-ui/src/win/setup.rs` | Administrator, after the Windows prompt |
| Engine (`intermux-net.exe`), the InterMux Engine service | `windows/engine` | SYSTEM |

While at least one app is routed, the engine captures traffic with a Wintun adapter. It looks up which program opened each connection and opens it again on the network that program is routed to. Apps without a route use the default network. When the last route is gone, the adapter goes away too.

The window and the tray talk to the engine over a named pipe. [SECURITY.md](../SECURITY.md#windows-30-beta) says who can use it.

### Several users on one computer

One engine serves everyone who is signed in. For every request it asks Windows who the client of the pipe is; nothing in the request can say so. A route belongs to the user who made it. So do DNS servers and speed limits: what a user sets for a network adapter holds for that user's routes on it. Only "Reconnect open connections" is one setting for the whole engine.

"Administrator" below means a program that runs with administrator rights. The normal windows of an administrator's account do not have them.

| Action | What it touches | Who may use it |
|--------|-----------------|----------------|
| `ping` | Nothing. Answers with the engine's version | Every signed-in user |
| `interfaces`, `verify` | Nothing. Adapter list; public address of an adapter | Every signed-in user |
| `status`, `counters` | Nothing. Routes, and traffic of routes and programs | Every user sees their own, an administrator sees all. DNS servers and limits are always one's own. Adapter totals are the same for everyone |
| `events` | Nothing. What happened to routes, and where the engine's folder is now if it was moved aside | Every user sees their own, and that about the folder |
| `log_tail` | Nothing. The last 512 KB of the engine's own log or of the setup log (`"log": "engine"` or `"setup"`, never a path) | Every signed-in user. SIDs, names, folders and apps of other users are taken out first, for an administrator too |
| `bind_register`, `adopt_pids`, `pin_exe` | A new route | Every user, for their own programs |
| `bind_unregister`, `release_adoption`, `unpin_exe`, `remove_route`, `move_route`, `set_route_options` | One route | Only the user it belongs to |
| `teardown_idle` | Routes whose programs have ended | Every user for their own routes, an administrator for all |
| `reset` | Routes, DNS servers and speed limits | Every user for their own, an administrator for all. It only ever ends the caller's own programs |
| `set_dns`, `set_limit` | DNS servers and speed limits of an adapter, for the caller's own routes on it. A limit may also wait for an adapter that is not there, for up to 64 of them per user | Every signed-in user |
| `set_settings` | "Reconnect open connections", for every route | Every user while no other user has a route, otherwise an administrator |
| `reconnect` | Nothing new. Looks at the networks now instead of a little later, and brings waiting routes back | Every signed-in user |
| `shutdown`, `passwordless_enable`, `passwordless_disable` | Nothing. The service refuses them | Nobody |

```
engine/cmd/intermux-net/   the program: service, recover, check, interfaces, version
engine/internal/           engine, pipe, network adapters, DNS, network stack, speed limits
engine/internal/droid/     the Android part
engine/mobile/             the interface for the Android app
engine/e2e/fakenet/        a simulated network for the end-to-end test
```

## Build

On Windows (x64) you need Go (the version in `engine/go.mod` or newer) and Rust 1.100.0 with the MSVC tools. From the root of the repository:

```powershell
.\scripts\build-windows.ps1
```

The script downloads Wintun, checks its hash, runs the engine tests and writes `dist\InterMux.exe`.

On Linux, with Go, Python 3, curl and Docker:

```bash
scripts/build-windows-cross.sh
```

This writes `dist-windows/InterMux.exe`.

## Tests

The engine's tests run on Linux and Windows. Some only run on Windows:

```bash
cd windows/engine
go test ./...
GOOS=windows go vet ./...
```

`scripts/e2e-windows.ps1` installs the engine as a service and routes apps through two simulated networks. Run it as administrator, and only on a machine you can throw away: it changes routes. `scripts/test-update-windows.ps1` installs 3.0.0-beta.2.1, updates it with the new `InterMux.exe`, and checks that saved routes stay and which folder setup uses. `scripts/test-normal-user.ps1` makes a user account for a moment and checks what a user without administrator rights can do with an installed engine. The same warning holds for both.

CI ([`build_windows.yml`](../.github/workflows/build_windows.yml)) runs that test, builds `InterMux.exe`, and checks setup, the pipe, the tray, an update and uninstall on a real Windows machine.

## Files on the computer

| Path | What |
|------|------|
| `C:\Program Files\InterMux` | `InterMux.exe`, `intermux-net.exe`, `wintun.dll` |
| `C:\ProgramData\InterMux` | The engine's state, `setup.log` and `logs\engine.log`. Administrators only. `setup-result.txt`, the error of a failed setup, can also be read by the user who started it. A folder of this name that is not theirs, or that others may change, is moved aside as `InterMux.replaced-` and a number. Setup then leaves the new place in `replaced.txt`; the engine reads and removes it and tells the windows |
| `%LOCALAPPDATA%\InterMux` | Your saved routes, history, reports and `logs\bridge.log` |

Uninstalling removes the first two. Your own data in the third stays.

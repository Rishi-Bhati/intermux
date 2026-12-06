# InterMux v3 UX update: saved routes, drag and drop, fewer clicks

Status: the contract for the v3 UX work (2026-12-06). Linux and Windows get the **same features and
the same behaviour**. Every item below is built for both. The shared Rust UI (`rust/intermux-ui/src/ui`,
`model.rs`) talks to one of two bridges over the same NDJSON protocol:

- Linux: `intermux/gui_bridge.py`, with root work done by the helper (`intermux/helper`) and the watcher (`intermux/watch.py`).
- Windows: `rust/intermux-ui/src/win/bridge.rs` (`wincore/` holds its pure logic), with network work done by the Go engine service (`windows/engine`).

The UX review behind this is in `docs/ux-review.md`. Where this file and the review disagree, this file wins.

## 1. Words the UI uses (both platforms)

| Concept | UI word | Never say |
|---|---|---|
| An app sent through a chosen network | **route** ("Firefox is routed through mist") | binding, namespace, shifted, adoption |
| Taking an app off its route without closing it | **Remove route** (the app goes back to the normal network) | release, unbind |
| Moving a running app without restarting it | **Move without restarting** | shift session |
| The network a lane stands for | the Wi-Fi name (SSID) if there is one, else the adapter name | the kind ("Wi-Fi") as a title |
| The system's own route | **Default network** | Windows default, main table |

## 2. Behaviour

### 2.1 Saved routes ("memory")
- Every route the user makes is **saved** per user: app path, display name, adapter name, network
  identity (`ssid` for Wi-Fi, else null), DNS and speed-limit choices, `restore` flag, the
  remembered running-app choice. Saved routes survive closing the window, restarting the service
  or helper, logging out and rebooting.
- A saved route whose app is not running stays listed under its lane as **Not running** with a
  one-click **Start** (starts the app through that route).
- **Remove route** takes the app off its route at once **without closing it**. New connections use
  the default network within 2 s. The route moves to **Recently removed** (last 20, per user) and
  the status bar offers **Undo** for 8 s. Undo restores the route (moving the running app back
  without restarting it).
- **Forget** (in the row menu and in Recently removed) deletes a saved route entirely.

### 2.2 Auto-restore (Settings toggle, default ON)
Settings → group box **Saved routes**:
- ☑ **Restore routes automatically when their network comes back** (`auto_restore`, default on).
  - ON: when the route's network goes away, its apps' traffic is **paused** (blocked, never leaked
    to another network). The lane stays in place and reads "Waiting for mist". When the same
    network comes back (same adapter and same SSID, or, if the adapter was renamed or replaced, any
    adapter connected to the same SSID), the routes are re-applied **automatically within 5 s**
    and a notice says "mist is back. Firefox is routed through it again."
  - OFF: when the network goes away its routes are **removed** (apps fall back to the default
    network, the routes go to Recently removed) and nothing is restored automatically.
- ☑ **Route saved apps when they start, even if started outside InterMux** (`route_on_start`, default off).
  ON: a saved route with `restore` set also catches the app when the user starts it from the
  Start menu / desktop launcher. Windows: the engine keeps an executable rule for that user.
  Linux: the root watcher moves new matching processes of that user onto the route (the same
  mechanism as Move without restarting).
- Per-route **Restore** checkbox (column in the routes table and in the row menu), default = on.
  A route with Restore off behaves as if `auto_restore` were OFF for that route.
- The setting is per user. It is stored by the bridge and passed to the root side with each route.

### 2.3 Fewer clicks
- Row buttons always visible on every app row: **Start/Restart · Close · Move ▾ · Remove route**.
  On every interface row: **Add app… · DNS… · Limit…**. Details panel is information only.
- Confirmations only for: Force quit, Reset everything, Remove all routes on a lane with running apps.
  Everything else runs at once and shows an Undo notice where undo makes sense.
- The **Launch queue page is removed**. Routing happens immediately; the user stays on Routes;
  errors show on the row with Retry. (On Linux, adds made within 1 s are still sent as one `batch`
  so the password prompt appears once.)
- "Route an app" becomes an **Add app popup** anchored to the lane (search, recent apps first,
  installed apps, Browse…, Options ▸ DNS/limit). Double-click an app in it = route now.
- The "already running" dialog gets **Remember for <app>** (checked by default). The choice is saved
  on the route and can be changed in the row menu ("When already running ▸").
  Options: Close and reopen · Move without restarting · Separate profile (browsers only) · Ask.
- Keyboard: ↑/↓ row focus, Enter details, Delete remove route, Ctrl+R restart, Ctrl+W close app,
  Ctrl+1..9 move to lane N, Ctrl+N add app to focused lane, F5 refresh, Ctrl+Z undo, Esc close popup.
- Double-click an app row = Start if not running (never restarts). Double-click a lane = Add app.
- Right-click context menu where the platform supports it (`popup_menu_supported()`); every menu
  item must also be reachable by a visible button, because Linux has no native popup menu.

### 2.4 Drag and drop (the tester's request)
| Drag | Drop on | Result |
|---|---|---|
| App row | another lane | Move (running app: remembered choice, else ask at the drop point) |
| App row | the **Default network** row (always at the top of the table) | Remove route |
| App in the Add app popup | a lane | Route it |
| `.exe` / `.lnk` (Windows), `.desktop` / executable (Linux) from the file manager | a lane | Route it |
| anything | a lane that is down / not routable | rejected, lane shows "Not connected" |
| other files | a lane | rejected, "Not an application" |

Drop feedback: the lane under the pointer gets a 2 px accent border and its header reads "Drop to
move Firefox here". Esc cancels. File drops use Rune `on_drop_files` (works on Windows and X11; on
Wayland winit has no file drops, so Add app… stays the way there). In-app drags are built in the app
from `on_drag` + lane rects from `on_layout_tx`.

### 2.5 Other memory
- Recent apps (max 5) at the top of the Add app popup; "Add Firefox to mist again" shortcut.
- DNS and limit presets: the last custom DNS is offered as a preset.
- Window size, page, Details open/closed, selected row, lane order: remembered by the UI in its own
  file (`$XDG_CONFIG_HOME/intermux/ui.json` on Linux, `%LOCALAPPDATA%\InterMux\ui.json` on Windows).

## 3. Protocol additions (NDJSON v1 stays; all new fields are optional for old peers)

### 3.1 Snapshot (`snapshot` reply)
```jsonc
{
  "interfaces": [{
    // existing fields...
    "ssid": "mist",            // Wi-Fi network name, null if none/unknown
    "title": "mist",           // what the lane is called: ssid, else adapter name
    "state": "up" | "down" | "missing",
    "waiting": true,           // a saved route waits for this network to come back
    "can_set_dns": true,       // replaces has_namespace for enabling DNS…
    "can_set_limit": true,     // …and Limit… (Linux: true when routes exist; Windows: true)
    "can_check_ip": true       // Check public IP is possible now
  }],
  "bindings": [{
    // existing fields: iface, app, name, kind, id, running, pids, log_path
    "status": "routed" | "not_running" | "waiting" | "starting" | "failed",
    "restore": true,           // per-route auto-restore flag
    "network": "mist",         // the network identity this route is tied to (ssid) or null
    "running_choice": "ask" | "close" | "adopt" | "separate",
    "error": null,             // last failure text for this route, shown on the row with Retry
    "saved": true              // listed from saved routes (may have no live route)
  }],
  "settings": {"auto_restore": true, "route_on_start": false},
  "recently_removed": [{"app": "...", "name": "Firefox", "iface": "Wi-Fi 2", "network": "mist", "removed_at": 1765000000}],
  "notices": [{"id": 17, "text": "mist is back. Firefox is routed through it again.", "undo": null}]
  // notices: newest last, at most 10, ids increase; the UI shows each id once.
  // undo, when present: {"op": "...", "args": {...}} that the UI sends verbatim.
}
```
Lanes for missing adapters keep their saved `kind`, `ssid` and `title` and **keep their position**
(sorted as if they were up). A lane that is down or missing but has saved routes is listed.

### 3.2 New operations (window → bridge). All are action-queue ops unless noted.
| op | args | effect | reply |
|---|---|---|---|
| `remove_route` | `{iface, app}` | take the app off its route without closing it; save to Recently removed | `{"undo": {"op": "restore_route", "args": {...}}}` |
| `restore_route` | `{iface, app}` | re-create a removed/saved route; if the app runs, move it without restarting | `{}` |
| `forget_route` | `{iface, app}` | remove the live route (if any) and delete the saved route | `{}` |
| `start_app` | `{iface, app}` | start a saved route's app through it | `{"pid": n}` |
| `set_settings` | `{auto_restore?: bool, route_on_start?: bool}` | change settings | `{"settings": {...}}` |
| `set_route_options` | `{iface, app, restore?: bool, running_choice?: str, network?: str\|null}` | change one saved route | `{}` |
| `restore_now` | `{iface}` | re-apply waiting routes for that lane now | `{"restored": [names]}` |

Changed operations:
- `bind` and `batch` bind items accept `running_policy: "adopt"` (move without restarting; the
  bridge uses its adopt path) and `restore: bool`. A successful bind saves the route.
- `move_app` accepts `running_policy: "close" | "adopt"` (default `close`, the old behaviour).
- `stop_app` closes the app but **keeps the saved route** (row shows Not running). Only
  `remove_route` / `forget_route` take a route away.

Errors use the existing `{"code","message"}` form. Codes added: `not_saved`, `network_missing`.

## 4. Done means
- Linux: everything above works end to end on this machine, tested with real routes (root) in
  automated tests where possible: route, remove route + undo, move both ways, Wi-Fi/adapter drop and
  return with auto-restore on and off (simulate with a dummy/veth interface going down and up),
  restart of the helper/watcher, route_on_start.
- Windows: builds, unit tests for all pure logic in `wincore/` and the Go engine, manual test by the owner.
- `cargo test`, Python `pytest`, and Go tests all pass.

## Decisions by UX-U (shared Rust UI)

Gaps in the contract, filled the simplest way consistent with it. Bridges can rely on these.

- **Old peers.** A snapshot without `settings` comes from a bridge older than saved routes. The UI
  then sends no new ops or arguments: no `restore`/`running_policy: "adopt"` in `bind` (a "move
  without restarting" add is sent as the old `{"op": "adopt"}` batch item), no `running_policy` in
  `move_app`, Start uses `restart_app`, and Remove route works only for sessions moved without
  restarting (`release_adoption`). DNS…/Limit… fall back to `has_namespace`, Check public IP to
  "a running routed app on the lane". The Restore column and the Saved routes settings are hidden
  or disabled with a note.
- **`bind` never carries `restore`.** New routes take the bridge's default (on); the Restore
  checkbox changes it afterwards with `set_route_options`.
- **Remembered running choice.** Looked up across all saved routes of the same app path (the first
  non-`ask` one). After a successful add with "Remember" checked the UI sends
  `set_route_options {iface, app, running_choice}`; after a move, it sends it for the new lane.
  For moves only `close` and `adopt` apply; a remembered `separate` (or `ask`) shows the chooser.
  In the "already running" dialog, "Ask" is what you get by unchecking Remember; the dialog's
  fourth button is "Don't route it", which drops the add.
- **Separate profile** is offered when `App.profiles` (new, optional) is true, or, when absent,
  for browsers recognised by path/name (Firefox, Chrome/Chromium, Edge, Brave, Vivaldi, Opera,
  LibreWolf, Waterfox, Floorp, Zen, Thorium).
- **Undo.** `remove_route` uses the reply's `undo`, else `restore_route {iface, app}`. `move_app`
  uses the reply's `undo`, else the inverse move with the same `running_policy`. A successful add
  offers `remove_route`; Close (`stop_app`, saved routes only) offers `start_app`. Ctrl+Z repeats
  the last undo even after its 8 s offer has gone.
- **Notices.** The newest id shown is kept in `ui.json` (`last_notice`), so each notice shows once
  across windows. The first window ever opened treats notices already present as history. If the
  newest id in a snapshot is below the last seen one, the peer restarted its counter and the UI
  starts again from 0. Several new notices at once are joined into one status line; only the
  newest one's `undo` is offered.
- **Remove all routes on a lane** sends one `remove_route` per route on that lane (old peers:
  `remove_namespace`). It asks first only when an app on the lane is running.
- **Retry** on a row re-sends the op that failed on it; on a route the bridge reports as `failed`
  it sends `restore_route`. A failed add stays as its own row with Retry and Dismiss.
- **Linux batching.** The first add starts a 1 s window; adds in it join the same `running_apps`
  check and `batch`. Adds made while a batch is running go out right after it. Windows
  (`platform == "windows"`) sends each add at once.
- **Lane order** is the order lanes were first seen, kept in `ui.json` (`lane_order`); "Move lane
  up/down" in the lane's ⋯ menu changes it. Lanes the UI hasn't seen go last.
- **DNS presets.** The last custom DNS (a list of addresses) is kept in `ui.json` (`last_dns`) and
  offered next to Automatic/Cloudflare/Google/Quad9.
- **More menu.** Rows have a ⋯ button. Where `popup_menu_supported()` it opens the native menu
  (the same one right-click opens); elsewhere it opens an in-app menu with the same items, so
  every context-menu item is reachable by a visible button on Linux.
- **File drops.** Windows: `.exe`/`.lnk`. Other platforms: `.desktop` files or files with an
  execute bit. Each accepted file goes through `resolve_app` and is then routed. The file type
  check follows `platform`; only the execute-bit test is per OS.
- **`ui.json` location** is per OS (it has to exist before any snapshot): `%LOCALAPPDATA%\InterMux`
  on Windows, `$XDG_CONFIG_HOME/intermux` (or `~/.config/intermux`) elsewhere. Preview
  (`--scene`) and headless runs neither read nor write it.
- **Confirmations.** Only Force quit, Reset everything and Remove all routes on a lane with running
  apps. The passwordless switch no longer asks first; the administrator prompt it triggers is the
  confirmation.

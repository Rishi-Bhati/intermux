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
move Firefox here". Esc cancels. File drops use Rune `on_drop_files` (Windows, X11 and Wayland; the
Wayland drop target is in the vendored winit, see "Decisions by UX-DND"). In-app drags are built in the
app from `on_drag` + lane rects from `on_layout_tx`.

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

## Decisions by UX-W (Windows backend)

Engine pipe (`\\.\pipe\InterMux\engine`), additions only; every action is checked against the caller's SID:
- `bind_register` and `adopt_pids` take `restore` (bool, **default true** when not sent, which is the
  old behaviour: keep the route and block its traffic while the adapter is down) and `network`
  (SSID or null). Records in `status` carry `restore`, `network` and `waiting`.
- `set_route_options {id, restore?, network?}`, `remove_route {id}` (binding, adoption or pin; no
  process is ended), `pin_exe {app, iface, network, restore}`, `unpin_exe {app}`,
  `events {since}` → `{boot, last_id, events: [...]}` (only the caller's events; `boot` changes when
  the engine restarts and IDs start again at 1). `status` also lists `pins` and `events_boot`/`events_last`.
- `interfaces` carries `ssid` (null when not Wi-Fi, not connected, or the WLAN service is missing).
- `reconnect` also runs the network watcher at once; the bridge's `restore_now` uses it.

Network loss and return (engine, every 2 s and on `reconnect`):
- A route tied to an SSID counts as "on its network" only when its adapter is up, bindable and on
  that SSID. An adapter whose SSID is unknown (no WLAN service) is trusted.
- When the route's adapter is unusable (down **or** gone) and another usable adapter is on the same
  SSID, the route moves there; its saved DNS and limit are re-applied to the new adapter by the bridge.
- `restore=false` routes are removed at the first poll that sees the loss (no grace period).
- A route tied to an SSID is blocked as soon as its adapter is on another SSID (checked per flow),
  even before the watcher marks it waiting.
- Pins rank after bindings and adoptions for the same app and user. While any pin exists the capture
  adapter stays up, so `route_on_start` ON keeps Wintun up. A pin whose network is gone is created
  waiting (its app is blocked, never sent another way).
- The engine keeps its records in `%ProgramData%\InterMux\routes-state.json` (protected DACL, atomic
  write, like the journal). On start, pins always come back; a binding or adoption comes back with the
  processes that still run with the same start time, and is dropped when none do.

Bridge:
- `routes.json` also keeps `next_notice_id`, the engine event cursor, and an adapter memo (kind and
  SSID per adapter) so a missing lane keeps its kind, Wi-Fi name and place.
- First run with no `routes.json`: the user's routes live in the engine are saved (names and DNS from
  `history.json`). `history.json` stays the recent-apps list.
- An app may be saved on several lanes; `route_on_start` pins the newest one.
- Lane `waiting` is true when a live route on it is waiting, or the lane is down or missing and has
  saved routes whose effective restore (route restore AND `auto_restore`) is on.
- Binding `status`: `starting` while the bridge starts it, `waiting` when its live route waits,
  `routed` when it has live processes, `failed` when the saved route has an error, else `not_running`.
- Notice texts: "mist is gone. Firefox paused until it returns." / "mist is back. Firefox is routed
  through it again." / "mist is back on Wi-Fi 2. Firefox is routed through it again." (moved) /
  "mist is gone. Firefox now uses the default network." (restore off). The network word is the SSID,
  else the adapter name.
- `restore_route` while the app runs but the network is missing saves the route and returns
  `network_missing`. `restore_now` returns `network_missing` when the lane's routes still wait.
- `reset` moves the saved routes to Recently removed. `remove_namespace` removes every route on the
  lane (the apps keep running).
- `has_namespace` is now always true on Windows, so older windows enable DNS… and Limit… too.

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

## Decisions by UX-L (the Linux backend)

Gaps in the contract that the Linux side had to settle. The Windows side may do differently where its engine makes
something simpler, but the visible behaviour should match.

- **Where the saved routes live.** `$XDG_CONFIG_HOME/intermux/routes.json` (default `~/.config`), mode 0600,
  written atomically. It also holds the recent apps (migrated once from the old `history.json`, which is left in
  place) and what each lane looked like when it was last up (kind, ssid, title), so a missing lane keeps its name.
- **What root is told.** Root never reads the user's file. Every `bind`/`adopt` carries `restore`, `network` (the
  SSID the bridge read) and `auto_restore`; the helper action `set_route_options` sets `auto_restore`,
  `route_on_start` and replaces the user's list of saved routes. The bridge calls it when a setting or a route's
  restore/network changes, only if root has something to apply it to (a live route, or `route_on_start`), and a
  cancelled password prompt is not an error: the next route change carries the values again.
- **Events instead of daemon topics.** The root watcher writes `events` into `state.json`; the bridge turns the
  ones of its user into notices on the next snapshot and saves the last id it used. Notice texts are exactly the
  three in the task; for `removed` the notice carries the Undo `restore_route`. An event older than the saved
  route it names is ignored, and a new `routes.json` does not announce old events.
- **Grace time.** A network has to be missing in two watcher passes (1.5 s; the watcher now looks every 2 s)
  before the watcher pauses, retargets or removes. The exception is traffic that could leak: an adapter that is
  up on another Wi-Fi name, or the adapter a route moved to leaving its network, is blocked at once.
- **A lane is one namespace.** A route started inside InterMux shares its namespace with the other apps on that
  lane. Remove route on such an app is refused with `shared_route` while another app of that lane is running
  there (the others would leave their network too). A lane with an app that was taken off its route and still
  runs cannot take a new route (`released_running`) until the app exits or the removal is undone.
  `auto_restore` off, or `restore` off, removes the routes of the whole lane when its network goes away; with
  several apps the lane is kept paused if any of them wants restoring.
- **Move without restarting** works for every running app, however it was routed. An app routed while running
  (an adoption) is pointed at the new interface. An app started inside InterMux cannot change namespace, so its
  namespace's way out is re-pointed at the new interface (the same machinery that follows a network to another
  adapter) and the binding is handled as a route on the new lane in every respect: `moved_to` in `state.json`
  (see `docs/state-format.md`), the row under `to` with status `routed`, the saved route in root's list and in
  the bridge store, `remove_route` / `restore_route` / Undo, Move back (which puts the namespace's normal way
  out back), `stop_app` / `start_app` (a later `start_app` starts a fresh normal route on `to`), and the
  watcher's pause, resume and fall-back on the lane it was moved to. Events and notices name that lane.
  Connections the app already had open keep their old way out until they reconnect, as for an adoption.
- **`live_move` per binding** (new snapshot field, Linux bridge only; a missing value means true): `true` when
  `move_app` with `running_policy: "adopt"` would work right now, `false` otherwise. It is false for a saved
  route whose app is not running, and for a namespace route while another app runs in the same namespace. In that
  case `move_app` with `adopt` fails with `needs_restart` ("X shares its network with Y, so it cannot move
  without restarting"), and the UI should hide "Move without restarting". It turns true again when the other
  app exits. An app that is moved is alone in its namespace, so a new route on the lane of that namespace is
  refused with `moved_running` while it runs there (move it back or close it); a new route on the lane it was
  moved to is independent of it. `bind` with `running_policy: "adopt"` still gives `needs_restart` for an app
  inside a lane's namespace: use `move_app` for that.
- **Window-supplied fields.** `network`, `auto_restore` and (for `move_app`) `restore` are supplied by the
  bridge; a window that sends them gets `invalid_request`. The remembered running choice and the route's own
  restore flag are used only when the window leaves `running_policy` / `restore` out.
- **Failed routes** are saved with their `error`, so the row exists and can offer Retry (`start_app`). A
  question (`already_running`, `needs_restart`) is not a failure and leaves no error.
- **`restore_route`** puts the route back in the list even when its lane is away or its app is not running; it then
  waits (`waiting` / `not_running`) and does not raise `network_missing`. `start_app` does raise it.
- **Names of Wi-Fi networks** come from `iw dev`, then `nmcli`; no name is not an error (the route then matches any
  network on its adapter). Root can read test names from `/run/intermux/ssids.json` (root-only directory).

## Decisions by UX-U2 (UI fixes from the Linux host test)

- **Error codes reach the UI.** A failed reply keeps its `code`, `message` and `data`. Errors the window makes
  itself (disconnected, request too large) have an empty code. Messages read as before.
- **`needs_restart` on `move_app`** is a question, not a failure: the row says "<app> must restart to move"
  (amber, no "Failed:") and its first button is **Close and reopen**, which sends the same move with
  `running_policy: "close"`. Nothing is remembered: the move's "Remember" choice is only saved after a
  successful move, and the Close and reopen retry saves none. An add (`bind`/`batch` item) that gets
  `needs_restart` shows "<app> must restart to be routed" and the same button; its retry uses `close` and
  drops its "Remember".
- **`live_move: false`** hides "Move without restarting" in the move chooser (drag and drop, Move ▾, Ctrl+1…9
  all go through it) and in the "When already running" menu, except when it is the route's remembered choice,
  so the menu still shows a check on what is set. A remembered `adopt` moves with `close`; an `adopt` that
  reaches `move_app` anyway is sent as `close`. With no remembered choice the chooser still opens, offering
  only Close and reopen, because the app will be closed.
- **Focus after a row button.** The table keeps keyboard focus: the clicked row (or its lane, when the row goes
  away, as with Remove route or Dismiss) takes focus, instead of the button that its own change disables or
  removes. On Linux without passwordless mode, when the window had focus at the click and lost it while the
  change ran (the authorization prompt), the window asks for focus back when the reply arrives. On Wayland
  the compositor may only mark the window as wanting attention.

## Decisions by UX-U3 (the PR #9 UI restored, features fitted into it)

The PR #9 Rune UI (cards per network, Details panel, Route an app page, Launch queue, VPN, Settings, Windows
setup screen) is the approved look. Where sections 2.3–2.4 describe a different look (one table, row buttons,
Default network row, Add app popup), the behaviour is kept and placed in that design as follows.

- **Cards.** The card title stays the network kind (Wi-Fi, Ethernet…). Its second line is the lane `title` and,
  when that differs from the adapter, the adapter after it ("mist  /  wlan0"). Each app row shows its status where
  PR #9 showed Routed/Stopped: Routed (the lane colour), Not running, Starting…, "Waiting for <network>" (amber),
  "Failed: …" (amber), or the work running on it ("Moving…"). A row that needs a hand gets one button beside its
  status: Retry (Close and reopen for `needs_restart`) or Restore now (waiting). Adds on their way show as rows on
  their card ("Starting…", or "Failed: …" with Retry and Dismiss).
- **Details for an app**: Restart (Start when not running) · Stop · Open log · Move… · Remove route · Force quit…,
  then the remembered choices: a Restore automatically checkbox and When already running as the composer's
  radio buttons ("Move without restarting" only while `live_move`, or when it is the remembered choice).
- **Details for a network**: Check public IP (`can_check_ip`), Edit DNS (`can_set_dns`), Speed limit
  (`can_set_limit`), and "Remove namespace" on Linux / "Remove all routes here" on Windows, plus Restore now
  while it waits. Old peers fall back to `has_namespace` as before.
- **Route an app** stays a page. Route now goes back to Routes with the new add selected on its card (the add
  joins the Linux one-second batch); Add to queue keeps the item on the Launch queue until Start / Start all. The
  page's "If the app is running" choice (now also "Move without restarting") applies to that add and starts on
  the app's remembered choice; it is not saved as the remembered choice. Queue items keep their result
  ("Started", "Moved without restarting", or the error with Retry) until dismissed; a skipped "already running"
  question marks the item "Skipped" so it can start again.
- **Moving** (Move…, Ctrl+1…9, drag): a dialog lists the other connected networks; a running app with no usable
  remembered choice then gets the "Application running" dialog (Close and reopen, Move without restarting) with
  "Remember for <app>". The "already running" dialog for adds also has "Remember for <app>"; "Shift current
  session" is renamed "Move without restarting", and "Open separate profile" shows only for apps with profiles.
- **In-app drag.** Dropping an app row on another card moves it; on its own card does nothing; anywhere that is
  not a card removes its route. While a drag lasts, a "Default network" drop zone appears along the bottom of the
  window (nothing moves at rest), the target card gets a 2 pt accent frame (amber when it refuses) and its rates
  are replaced by the hint ("Drop to move Firefox here"). Esc cancels.
- **Files from the desktop / app menu.** Dropped on a card: `resolve_app`, then routed through that card (refused
  with "not connected" when it is down). Dropped anywhere else: `resolve_app`, then a "Route <app> through…"
  dialog listing the connected networks. The UI only uses Rune's drop API; delivering drops on KDE Wayland is
  UX-DND's part.
- **Status line.** One bar, as in PR #9: a connection problem, else the operation running, else a change that can
  be undone ("Firefox moved to Ethernet.  Undo  Dismiss"), else the last result with Dismiss. Notices from the
  snapshot use the same bar.
- **Context menu.** Only where `popup_menu_supported()` (Windows). On Linux right-click selects the row and the
  Details panel holds every item. The network menu also has Move up / Move down for the remembered lane order;
  on Linux cards keep the order they were first seen in.
- **Confirmations**: Force quit, Reset everything, and removing all routes on a network with running apps.
  Remove route and the passwordless switch act at once.
- **Settings** is the PR #9 page plus two panels in its style: Saved routes (the two switches with one-line hints)
  and Recently removed (Restore / Forget). It is one function, to be replaced by UX-SET's page.
- **DNS presets.** The last custom DNS is offered after Automatic/Cloudflare/Google/Quad9 in the DNS dialog and in
  the composer's advanced settings.
- **Keys.** Enter keeps focus on the row (Details always shows the selection). Ctrl+N opens Route an app with the
  selected network chosen. Ctrl+Z works on every page. Saving settings does not mark the window busy.

## Decisions by UX-SET (Settings page)

- **One module.** The Settings page lives in `rust/intermux-ui/src/ui/settings.rs` (`settings_page(state)`). It only
  uses the palette and generic helpers that `ui/mod.rs` has had since the first Rune UI (`panel`, `copy`, `mono`,
  `rule`, `spacer`, `pressable`, `button`); the switch, the section title, the status pill and the compact row button
  are local to it, so it fits the restored dashboard without changes there.
- **Layout.** Wide windows use the dashboard's two columns: Saved routes, Recently removed and Recovery on the left;
  Authorization, Diagnostics and About in the 304 pt side column. Narrow windows stack the sections in the order
  Saved routes, Recently removed, Authorization (Linux), Recovery, Diagnostics, About.
- **Switch rows.** Each saved-route setting is a whole panel row with role `switch`; pressing anywhere on it flips the
  setting (`set_settings` with the one changed field) and updates the shown value at once.
- **Recently removed.** Newest first, with the app's icon, name, network (`network`, else the lane title) and
  "removed 5 min ago" (from `ago`; "1 day ago" in the singular; a missing time reads "removed earlier").
- **Recovery.** "Remove routes without running apps" (`teardown_idle`) shows only for peers without saved routes,
  as before. Reset keeps the existing confirmation (`ConfirmAction::Reset`).
- **About.** Version (the UI crate version), platform, and on Windows the engine (`Running · <version>`, `Stopped`,
  `Update needed`, `Not set up`), on Linux the service (`Connected` / `Not connected`).
- **Before the first snapshot.** A "Waiting for the InterMux service" note shows on top, every control is disabled,
  the switches show off, and the platform comes from the build target.

## Decisions by UX-DND (dragging apps in from the desktop)

- **Wayland file drops** come from a drop target added to winit, which is now vendored at
  `rust/vendor/winit-rune` (Rune's copy at rev 21e5342 plus the change described in its
  `INTERMUX-PATCH.md`). The UI sees the same `on_drop_files`, `on_drop_hover`, `on_drop_move` and
  `Tx::drop_point` as on X11 and Windows; hovering follows the pointer and the drop lands where it is made.
- **What a drag carries** (checked on Plasma 6.8 under KWin): the app menu (Kickoff) and Dolphin give
  `file:///usr/share/applications/<app>.desktop`; a desktop icon is a `.desktop` file in `~/Desktop`; a
  task manager button gives `file:///…/<app>.desktop` through its own type. A Plasma `applications:<id>`
  link arrives as a path that reads `applications:<id>.desktop`. Windows gives `.lnk`/`.exe` paths from
  Explorer, the desktop and the Start menu (Rune's OLE target, `CF_HDROP`); UWP Start tiles carry no file
  and are not taken.
- **Map before `resolve_app`.** The UI passes the dropped paths through `dropped::app_paths`
  (`rust/intermux-ui/src/dropped.rs`): `applications:` links and desktop icons become the installed
  `.desktop` file that the app list knows (same directories as `desktop_entries.desktop_dirs`), other
  paths pass through, repeats go. `accepts_files` can stay "extension `.desktop` / `.exe` / `.lnk`, or
  the execute bit", since an `applications:` path ends in `.desktop`.
- **Copy only.** The drop target accepts the `Copy` action only, so a source never deletes what it
  dragged. Non-file links (web pages, network shares) are skipped; a drag with nothing else shows the
  no-drop pointer.


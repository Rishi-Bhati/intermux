# InterMux UX review (feat/windows-v3, 2026-12-06)

## What the recording shows (beyond the reported bugs)
- The two Wi-Fi lanes are both titled "Wi-Fi". The network names (gnx64/gnx32) never appear (`dashboard.rs:125`).
- When Wi-Fi 2 dropped (03:04), its lane was renamed "Interface/Missing", jumped to the bottom, then vanished (03:20). After it came back (03:36) Firefox's route was gone, and the tester routed it again by hand (04:16).
- "Route now" always lands on the Launch queue (`model.rs:460,487`). The tester then had to press Dismiss and click Routes every time.
- To un-route, the tester ended up using **Settings → Remove stopped** (06:40). Bound apps have no "remove route" action.

## A. Click audit (current counts from code and recording)

| Task | Today | Proposed | New |
|---|---|---|---|
| Route an app | Route an app, find app, pick lane (default is the *first* bindable lane, often wrong), Route now, [running dialog], Routes nav = **5–6** + typing | Drag the app onto a lane, or lane **Add app…** then double-click the app | **1–2** |
| Move to another interface | Select row, Move…, pick = **3** (+Dismiss) | Drag row to lane, or **Move ▾** then pick | **1–2** |
| Stop / close | Select, Stop = **2** | Row **Stop** button | **1** |
| Restart | Select, Restart = **2** | Row **Restart** button | **1** |
| Remove route (back to Windows default) | Not possible for bound apps. Workaround: select, Stop, Settings, Remove stopped = **4**, or Reset = **3**. Shifted app: select, Release, confirm = **3** | Row **Remove** + undo toast, or drag to "Default route" | **1** |
| Change DNS / speed limit | Windows: **impossible** (buttons always disabled, see F). Linux: select lane, Edit DNS, type, Save = **3** | Lane **DNS ▾**, pick preset | **2** |
| Recover after a network drop | Route every app again: **5–6 each** | Automatic, or **Restore now** on the waiting lane | **0–1** |
| "Already running" choice | **1 per launch, every time** | Remembered per app | **0** |
| Reset | Settings, Reset…, confirm = **3** | Same. Keep the confirmation. | 3 |

## B. Layout and interaction

**One table, no Details-dependence.** Turn Routes into a single tree table inside a group box. Interface rows are parents and app rows are children. Columns: *Name | Status | ↓ ↑ (sparkline) | Restore | Actions*. Use a flat bordered box instead of the rounded `panel()` lanes (`dashboard.rs:103`). Details becomes a read-only inspector that nothing requires.

**Inline row actions: always visible, plain text buttons, 26 px high.** Not hover-only, which hides them from keyboard users.
- App row: `Restart  Stop  Move ▾  Remove`. Put Force quit and Open log in the context menu.
- Interface row: `Add app…  DNS ▾  Limit…`. When it has apps, also `Remove all`.
- Each button gets an `El::help()` tooltip naming the effect.

**Context menu** (right-click, Shift+F10, or the Menu key), using `Tx::popup_menu`:
- App: Restart · Stop · Move to ▸ (each lane) · Remove route · ─ · When already running ▸ (Ask / Close and reopen / Move without restarting / Separate profile) · Auto-restore ✓ · ─ · Open log · Force quit…
- Interface: Add app… · DNS ▸ (Automatic / Cloudflare / Google / Quad9 / Custom…) · Speed limit… · Check public IP · Remove all routes here.
- On Linux, `popup_menu_supported()` is false. Every item must therefore also exist as a row button or a Details button.

**Keyboard** (rows are already focusable through `pressable`; extend `ui/mod.rs:493`):

| Key | Action |
|---|---|
| ↑ ↓ | move the row focus |
| Enter | show in Details |
| Delete | remove route (undo) |
| Ctrl+R | restart |
| Ctrl+W | stop |
| Ctrl+1…9 | move the app to lane N |
| Ctrl+N | Add app to the focused lane |
| F5 | refresh |
| Ctrl+Z | undo the last change |
| Esc | close the menu or popup |

**Double-click:** app row starts the app if it isn't running (never restarts it). Interface row opens Add app…. In the picker it routes the app immediately.

**Confirmations: only for things that can't be undone.** Keep them for Force quit, Reset everything, and Remove all routes on a lane where apps are running. Everything else (remove route, move, release, stop) runs immediately. Then the existing status bar (`mod.rs:339`) shows "Firefox moved to mist. **Undo**" for 8 s. Expire it with `Tx::wake_after`. Undoing a removal re-adopts the PIDs (`adopt`). Undoing a move moves the app back. This drops the Release confirmation (`dashboard.rs:417`). Name the operation instead of "Working…" (`mod.rs:358`).

**Launch queue: remove the page.** Routing runs immediately, and you stay on Routes with the new row selected. Results and errors appear on the row itself ("Failed: … Retry"). Keep batching for Linux password prompts by collecting adds made within about 1 s into one `batch` call. That also removes "Add to queue", Dismiss, and the "Launch queue 0" nav entry.

**The "Route an app" page becomes a popup on the lane:** search, Recent, installed apps, Browse…, and an "Options ▸" line holding DNS, limit and policy.

**Remembered running choice.** Add a checked-by-default box, "Remember for Firefox", to the running dialog (`dialogs.rs:120`). Store the choice in the history file next to `recent_iface`/`recent_dns` (`win/apps.rs:121`). Change it later in the row menu under "When already running ▸". Only show "Separate profile" for apps that support profiles (browsers).

## C. Drag and drop

**What Rune has:**
- **OS file drops: yes.** `El::on_drop_files`, `accepts_files`/`accepts_extensions`, `on_drop_hover`, `on_drop_move`, `on_drop_rejected(_hover)` and `Tx::drop_point` (`crates/rune/src/el/drop.rs:63-134`). They are fed by winit `HoveredFile`/`DroppedFile` (`window/host/events.rs:262`). Supported on Windows, macOS and X11. **Not on Wayland** (a winit 0.30 limit).
- **In-app drag between widgets: no drop-target primitive.** The building blocks exist: `El::on_drag` gives Down/Move/Up, `window_point()`, `cancelled()` and `clicks` (`el/handlers.rs:61,155`), and `El::on_layout_tx` reports rects in window points, scroll included (`el/layout_watch.rs:28`). That is enough to build it in the app. Each lane stores its rect in `State`. The row's `on_drag` hit-tests on Move, sets `drop_target`, and draws a ghost row with `.absolute()` at the pointer. On Up, if the drag wasn't cancelled, the drop is dispatched.
- `drag_out` + `DragItem::within_app()` starts a real OS drag (OLE on Windows) that the app's own `on_drop_files` could receive. It only works on macOS and Windows, though, and it can't carry "move from lane X". Don't build on it.
- **Minimal Rune addition (nice to have, not blocking):** an in-app payload drag that mirrors the file API, i.e. `El::drag_payload(|s| Option<String>)` plus `El::on_drop_item`/`on_drop_item_hover`. Alternatively just `Tx::key_at(window_point) -> Option<String>` for hit-testing.

**Semantics:**

| Drag | Onto | Result |
|---|---|---|
| App row | another lane | Move |
| App row | **"Windows default" lane** (a new top row that is always present) | Remove route |
| App in Add-app popup | lane | Route |
| `.exe`/`.lnk` (Windows), `.desktop`/executable (Linux) from Explorer or a file manager | lane | Route |
| any of the above | lane that is down or unbindable | Rejected: amber "Not connected" |
| another file type | lane | Rejected: "Not an application" |

**Feedback:** the lane under the drag gets a 2 px accent border and its header reads "Drop to move Firefox here". Esc cancels the drag. After the drop the row moves immediately with status "Moving…", then the undo toast appears.

**Running apps:** apply the remembered policy. If none is remembered, open the popup menu at the drop point with Close and reopen / Move without restarting / Separate profile / Remember. Today `move_app` on Windows always closes and relaunches (`win/bridge.rs:398-412`). "Move without restarting" should use `adopt`.

## D. Saved routes and auto-restore

- **Identity.** On Windows a Wi-Fi lane is identified by adapter **and** SSID. Save the route as "Firefox → mist (on Wi-Fi 2)". Default rule: restore only when Wi-Fi 2 reconnects to *mist*. The row menu offers "Any network on Wi-Fi 2". Both bridges must add the SSID to the snapshot.
- **Lane title.** Show the SSID as the title ("mist"). Under it: "Wi-Fi 2 · Wi-Fi · 192.168.1.8". Ethernet keeps the adapter name.
- **While the network is away**, the lane stays where it is: don't re-sort missing adapters (`wincore/snapshot.rs:162-187`). It also keeps its kind and SSID instead of "Interface". The header reads **"mist — Waiting for mist to reconnect"** in amber. App rows stay listed, greyed, with status "Waiting" and the action `Restore now` (disabled), plus `Remove`. The row also states what traffic is doing meanwhile. The owner must decide between "Blocked until mist returns" and "Using default network".
- **When it returns:** "mist reconnected. Restored Firefox, Discord. **Undo**".
- **Settings group box "Saved routes"** (on Windows the Authorization box is hidden, so this takes its place):
  - ☑ **Restore routes automatically when their network reconnects**. Hint: "Apps routed through a network go back to it when it returns."
  - ☑ **Keep routes after InterMux or Windows restarts**
  - If a saved app isn't running: ( ) Wait for me to start it (•) Route it when it starts
- **Per-route pinning:** the *Restore* checkbox column in the table, defaulting to the global setting. Pinned routes stay in the table as "Not running" with a `Start` button. That also fixes complaint #1: the GUI always shows what the service holds.

## E. Memory features (ranked)

1. **Saved routes table.** It persists across window close and reboot. This fixes both "GUI shows nothing" and "reset to get back".
2. **Recently removed routes** (the last 20, in Settings and under Ctrl+Z) with Restore. You can undo forgetting something without a reset.
3. **Running-app choice per app.** It removes the most frequent dialog.
4. **Network identity (SSID ↔ adapter, kind).** Needed for auto-restore and for correct labels while a network is missing.
5. **Last lane per app.** It exists as `recent_iface` (`model.rs:357`). Extend it to an "Add Firefox to mist again" entry in the lane's Add-app popup.
6. **Recent apps at the top of the picker.** The `recent` flag exists. Cap the list at 5.
7. **DNS/limit per app and custom presets.** `recent_dns` exists. Save the user's last custom DNS as a named preset.
8. **Stable lane order** (user-sortable). Lanes never jump around.
9. **Window size, position, page, selection, Details panel open or closed.**

## F. Confusing or wrong on Windows

| Where | Problem | Fix |
|---|---|---|
| `wincore/snapshot.rs:213` and `dashboard.rs:297` | `has_namespace` is always false on Windows, so **Edit DNS, Speed limit and Remove namespace are permanently disabled**, even though the bridge implements `set_dns`/`set_limit` (`win/bridge.rs:558-562`). | Gate on platform capability, not namespace. |
| `dashboard.rs:347`, `dialogs.rs:147`, `pages.rs:827` | "namespace" wording | "Remove all routes on Wi-Fi 2", "apply to apps routed through Wi-Fi 2" |
| `dashboard.rs:125` | Lane title is the kind, so there are two identical "Wi-Fi" titles | Use the SSID or adapter name as the title |
| Snapshot rows for missing adapters | Shown as "Interface/Missing", moved to the bottom, then dropped | Keep kind and position, show "Waiting" (D) |
| `dashboard.rs:429` with `win/bridge.rs:360` | "Stop" also deletes the route without saying so | "Close app". Route removal is a separate action. |
| `dashboard.rs:159`, dialog | "Shifted" / "Shift current session" are jargon | "Moved without restarting" |
| `pages.rs:117` | Placeholder "/usr/bin/firefox"; Browse has no filter | `C:\…\firefox.exe`; filter `.exe`/`.lnk` |
| `dashboard.rs:298` | "Check public IP" needs a *running bound* app, so with the status bug it is always disabled | Enable whenever the lane has routes |
| `mod.rs:308` | "Launch queue 0" stays in the nav | Remove the queue (B) |

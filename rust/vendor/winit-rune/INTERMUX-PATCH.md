# winit for InterMux

This is winit 0.30.13 exactly as Rune vendors it (`vendor/winit` in
`https://github.com/anomalyco/rune.git` at rev `21e5342b9a4cc33eeee88071b4b1f0eafb1247d4`, which is
crates.io winit 0.30.13 plus Rune's `vendor/winit.patch`), with its `Cargo.lock` left out, plus one
InterMux change: **a Wayland drop target**. `rust/intermux-ui/Cargo.toml` patches `winit` to this
directory. The first commit that added it is the plain copy, so `git log -p -- rust/vendor/winit-rune`
shows the change on its own.

Neither Rune at that rev nor winit 0.30 has Wayland file drops (winit only emits `HoveredFile`,
`DroppedFile` and `HoveredFileCancelled` on Windows, macOS and X11), so the change adds them, using
smithay-client-toolkit 0.19's `data_device_manager`, which winit already depends on. Nothing
outside the Wayland backend changes, and no dependency or feature changes.

## The change

Every changed line is marked `InterMux: Wayland drop target`.

- `src/platform_impl/linux/wayland/state.rs`: `WinitState` binds `wl_data_device_manager`
  (`data_device_manager_state`) and keeps the drag in progress (`dnd`).
- `src/platform_impl/linux/wayland/seat/mod.rs`: each seat gets a `wl_data_device` when its pointer
  appears (`WinitSeatState::data_device`); declares the `dnd` module.
- `src/platform_impl/linux/wayland/seat/dnd/mod.rs` (new): the drop target.
  - On `enter` over one of the windows' own surfaces it accepts `text/uri-list`, or, failing that,
    `text/x-orgkdeplasmataskmanager_taskurl` (a KDE Plasma task manager button carries only that:
    one `file:` URL of the app's .desktop file). It accepts only the `Copy` action, so a source never
    deletes what it dragged, and starts reading the data through a pipe set to `O_NONBLOCK`, watched
    by the event loop (calloop `Generic` source). Nothing blocks the loop.
  - When the list is read: `CursorMoved` at the drag's position, then `HoveredFile` for each file.
    A list with no usable file is refused (`accept(None)`, no actions), so the pointer shows "no drop".
  - On `motion`: `CursorMoved`, then `HoveredFile` for the files again, at most once per loop turn.
  - On `drop` (once the list is in): `CursorMoved` and `HoveredFile` at the drop point, then
    `DroppedFile` for each file, then `wl_data_offer.finish` (only when the compositor chose an
    action) and `destroy`.
  - On `leave` without a drop: `HoveredFileCancelled` (if files were hovered) and `CursorLeft`.
- `src/platform_impl/linux/wayland/seat/dnd/uri.rs` (new, std only): reads a `text/uri-list` (RFC
  2483): CRLF or LF lines, `#` comments, `file:` URIs without a host or with `localhost`,
  percent-decoded to paths (bytes, so non-UTF-8 names work). A KDE Plasma `applications:<id>` link
  becomes the path `applications:<id>.desktop`, which InterMux maps to the installed .desktop file
  (`rust/intermux-ui/src/dropped.rs`). Other schemes are skipped. InterMux's tests include this
  file (`dropped.rs`, `wayland_uri`), so `cargo test` in `rust/intermux-ui` runs its tests.

### Why the position goes out as `CursorMoved`, and the files again on each move

Rune (21e5342) aims a winit file drag by sampling the system pointer: on X11 it asks the X server,
and on Wayland it can't (no global pointer position), so it falls back to the last pointer position
the window saw (`rt.pointer()`), read when it handles the `HoveredFile` run. Sending the drag's
position as `CursorMoved` and the files again after each move lets Rune aim the drop hover at the
card under the drag as it moves, and land the drop where it was made, without changing Rune. The
differences from X11 are invisible to Rune: on X11 the files come once and no cursor events come.

## Re-vendoring

When Rune's pinned rev changes: copy the new `vendor/winit` from that rev over this directory
(without `Cargo.lock`), re-apply the files listed above (`git diff <the plain-copy commit> --
rust/vendor/winit-rune` gives the patch), and check that the new Rune still reads drops the same way
(`crates/rune/src/window/host/events.rs`, `flush_files`). If Rune or winit gains Wayland drops of
its own, drop this change and go back to the git patch.

## Tests

- `cargo test --locked` in `rust/intermux-ui`: the URI-list reader and the `applications:` and
  desktop-icon mapping.
- `scripts/wayland-drop-test/run.sh`: real drags in a nested, headless KWin (fake pointer input, a
  Qt drag source, the `drop_log` example): hover across zones, drop point, `applications:` links at
  125 % scale, a drag that leaves, and web links refused.
- By hand: `cargo run --example drop_log` in `rust/intermux-ui`, then drag from the app menu, the
  desktop, the task manager or a file manager onto its zones; each step prints a line.

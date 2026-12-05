# InterMux v3 UX: status and handoff

Living document. Update it at every milestone. Anything not known yet is marked TBD.

- Repo: `/home/rishi/Documents/Stuff/intermux`
- Branch: `feat/windows-v3` (pushed to origin up to 2026-12-05; later commits are local only)
- Last updated: 2026-12-06

## Goal

- Ship InterMux 3.0.0-beta.1 for Windows (one `InterMux.exe`) and Linux, with the same features.
- Owner's rule: Linux and Windows always get the same features and behaviour. Anything added to one goes to the other.
- This round starts from the first real Windows test on 2026-12-06. It has two parts:
  - (a) Bug fixes from the tester.
  - (b) UX work:
    - Saved routes, plus auto-restore when a network comes back (Settings toggle, default on).
    - Drag and drop of apps onto interfaces (the tester's request).
    - Fewer clicks: inline row buttons, undo notices instead of confirmations, no Launch queue page, Add app popup.
    - Memory features: recently removed routes, remembered "already running" choice, UI window state.
- The contract all workers build to: `docs/ux-v3-spec.md`.
- UX review behind it: `docs/ux-review.md`.
- Tester's recording: `docs/testing/` (not committed, 182 MB).
- Contact sheets from the recording: `~/.cache/intermux-v3-specs/test-frames-2026-12-06/`.

## Done

| Item | Commit / location | Notes |
|---|---|---|
| Engine log written | b94b2a8 | Go `log` package and crash output go to `%ProgramData%\InterMux\logs\engine.log`, plus start/stop lines. |
| "Stopped" status for routed apps fixed | b94b2a8 | Engine reports `live_pids` per binding: launched PIDs, processes running the bound exe, and their children. Needed because Firefox's launcher exits at once. Used by idle teardown, the status column, and stop/kill/move. |
| UX spec and UX review | 4003ed7 | `docs/ux-v3-spec.md`, `docs/ux-review.md`. |
| Earlier push | origin, 2026-12-05 | `feat/windows-v3` pushed before b94b2a8. |
| First test exe | Windows partition | 3.0.0-beta.1, sha256 `373a9c25…`, at `/run/media/rishi/1452477D5247629A/Users/Open/tests/InterMux-3.0.0-beta.1/`. |
| CI test fix | 827b444 | Two engine tests (SOCKS, idle teardown) no longer touch the host network, so they pass on the GitHub windows-latest runner. That runner failed on the earlier push. |
| Merge of ux-win | a8d080b | Windows backend for the v3 UX contract: Wi-Fi SSID per adapter via the Windows WLAN API; per-route `restore`/`network`/`waiting`; new engine pipe actions `set_route_options`, `remove_route`, `pin_exe`/`unpin_exe`, `events`; network watcher every 2 s (wait and block / resume / move to another adapter on the same SSID / remove when restore is off); engine route state persisted in `%ProgramData%\InterMux\routes-state.json`; per-user saved routes store at `%LOCALAPPDATA%\InterMux\routes.json` (logic in `rust/intermux-ui/src/wincore/routes.rs`); all new snapshot fields and ops from the spec; the setup check now also requires `wintun.dll`. Checks passed after the merge: Go Windows build+vet, Linux build+tests, Rust `cargo test` (86 tests). Decisions are recorded in `docs/ux-v3-spec.md` under "Decisions by UX-W". |

## Tester findings (2026-12-06)

| Finding | Status |
|---|---|
| Routed Firefox showed "Stopped" and header "0 routed" | Fixed in b94b2a8 |
| `engine.log` empty | Fixed in b94b2a8 |
| After closing the window, the GUI does not clearly show what is still routed | Covered by saved routes (UX workers). TBD until merged and tested |
| No one-click "remove route" back to the Windows default | `remove_route` op and row button (UX workers). TBD until merged and tested |
| Route lost when Wi-Fi dropped and came back | Auto-restore (UX workers). TBD until merged and tested |
| Must use "Reset everything" if something was forgotten | Recently removed list and Undo (UX workers). TBD until merged and tested |
| After a System Restore, setup was not asked again | setup check now requires wintun.dll (merged with ux-win). |
| Wish: drag apps onto interfaces | Drag and drop (UX-U worker). TBD until merged and tested |
| DNS and Speed limit buttons always disabled on Windows (found by the UX review) | `can_set_dns` / `can_set_limit` (UX workers). TBD until merged and tested |

## Workers (started 2026-12-06)

Each worker runs in its own git worktree under `~/.t3/worktrees/intermux/`, branched from 4003ed7. To find a worker's worktree: `git worktree list` and look for the branch name.

Shared rules for all three: `~/.cache/intermux-v3-specs/ux-common.md`.

| Worker | Branch | Model | Owns | Task file | Last known state |
|---|---|---|---|---|---|
| UX-U | `ux-ui` | Claude Opus 5.5 | `rust/intermux-ui/src/ui/**`, `model.rs`, `bridge.rs`, `main.rs` | `~/.cache/intermux-v3-specs/U-ui.md` | Running at 2026-12-06. Result TBD |
| UX-L | `ux-linux` | Claude Sonnet 5.5 | `intermux/**` (Python), `tests/**`, `packaging/linux/**` | `~/.cache/intermux-v3-specs/L-linux.md` | Running at 2026-12-06. Result TBD |
| UX-W | `ux-win` | Claude Opus 5.5 | `rust/intermux-ui/src/win/**`, `src/wincore/**`, `windows/engine/**` | `~/.cache/intermux-v3-specs/W-win.md` | **Done and merged** into `feat/windows-v3` (merge a8d080b) |

## Needs real Windows testing (owner)

- Reading the Wi-Fi name through the WLAN API.
- Wi-Fi off/on, roaming, and an adapter replaced, with traffic blocked and then resuming within 5 s.
- Pins catching apps started from the Start menu.
- Routes surviving a service restart and a reboot.
- `routes.json` writes.
- Moving a running app without restarting it.
- Remove route + Undo.
- Restore now.
- The setup screen appearing after `wintun.dll` is deleted.

## Next steps (in order)

1. When each worker finishes: review its branch, run its checks, and merge into `feat/windows-v3`. No fast-forward merge commits are fine. Status per worker: TBD.
2. Integration:
   - Linux end to end with the real UI against the Python bridge. Run on this Linux machine as root: the Docker e2e `tests/e2e/restore-e2e.sh` plus manual checks.
   - The owner tests Windows. The orchestrator tests Linux.
   - Status: TBD.
3. Build the Windows exe:
   - `scripts/build-windows-cross.sh ~/.cache/intermux-win-build/wintun-0.14.1.zip` produces `dist-windows/InterMux.exe`.
   - Copy it to `/run/media/rishi/1452477D5247629A/Users/Open/tests/InterMux-<version>/` with a `.sha256` file.
   - Status: not done.
4. Update this file and push `feat/windows-v3`. The owner has allowed pushing this branch. Status: not done.

## How to build and test

- Go engine, from `windows/engine`:
  ```
  GOOS=windows GOARCH=amd64 go build ./... && GOOS=windows GOARCH=amd64 go vet ./... && go build ./... && go test ./...
  ```
- Rust UI tests (Linux). The root disk is nearly full, so keep build output on the data drive:
  ```
  cd rust/intermux-ui && CARGO_TARGET_DIR=/run/media/rishi/1452477D5247629A/Users/Open/tests/.cargo-target-linux cargo test -j 8 --locked
  ```
  If the drive is not mounted: `udisksctl mount -b /dev/nvme0n1p2`.
- Windows cargo check: in Docker image `intermux-win-cross:1.100`. The exact command is in the task files (see the Workers table).
- Python: `python -m pytest -q tests`
- Windows exe: see Next steps, item 3.

## Constraints and preferences

- Commits: no Co-Authored-By or AI attribution lines.
- Never name third-party projects that a design was inspired by, in the repo or in chat.
- Agent routing this session: Opus for UI/UX and complex parts, Sonnet for the rest, Haiku for builds, docs and research. No Gemini this session.
- Builds: `nice -n 10`; cargo `-j 4` to `8`; Docker `--cpus 4 --memory 4g`. RAM is 14 GB total.
- UI style is plain: tables, group boxes, plain buttons.

## Open items

- Worker results (UX-U, UX-L, UX-W): TBD.
- Merge status of each worker branch into `feat/windows-v3`: TBD.
- Linux integration result: TBD.
- Windows exe build and copy to the test partition: not done.
- Owner's Windows test of this round: TBD.
- Push of `feat/windows-v3` after this round: not done.

## Log

- 2026-12-06: tester feedback received; bug fixes b94b2a8; UX spec 4003ed7; workers UX-U, UX-L, UX-W started.
- 2026-12-06: CI test fix 827b444 pushed; ux-win merged (all checks pass).

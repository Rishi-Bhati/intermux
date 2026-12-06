# InterMux v3 UX: status and handoff

Living document. Update it at every milestone. Anything not known yet is marked TBD.

- Repo: `/home/rishi/Documents/Stuff/intermux`
- Branch: `feat/windows-v3` (pushed to origin at c91dc25 on 2026-12-06; later commits are local only)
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
| **Merge 684fded (ux-ui)** | 684fded | One routes table with row buttons; Default network row; Launch queue and Compose pages removed; Add app popup on each lane; undo notices; remembered "already running" choice; drag and drop (in-app and OS file drops); context menu (native on Windows, in-app elsewhere); keyboard shortcuts; Settings "Saved routes" box and Recently removed table; ui.json for window state. After the merge: 119 Rust tests pass, and the Windows cargo check in Docker passes. Every op the UI sends is accepted by the Windows bridge. Decisions are in `docs/ux-v3-spec.md` under "Decisions by UX-U". |
| **Commit d0e3c48** | d0e3c48 | CI fix. The uninstall smoke step now ends with exit 0. The previous CI run showed the build, all Go tests on windows-latest and the install smoke test passing; only that step's exit code was wrong. |
| **Commit c91dc25** | c91dc25 | Version bumped to 3.0.0-beta.2 in the Rust crates and the Go engine. Needed because the Windows setup screen only reinstalls the engine when the version differs from the installed one. Still to bump after the ux-linux merge: `intermux/config.py` VERSION and `rust/intermux-common/src/protocol.rs` DAEMON_VERSION. |
| **Windows test build 3.0.0-beta.2** | Windows partition | Built from 684fded + c91dc25. Size 63,116,552 bytes, sha256 `0a93e115e7d1c4ba591667a93672919e504e6a9e2aeb5ab8fc1ce72d15ce5dd5`. Staged at `/run/media/rishi/1452477D5247629A/Users/Open/tests/InterMux-3.0.0-beta.2/` (that is `C:\Users\Open\tests\InterMux-3.0.0-beta.2\` on Windows). The engine and wintun.dll are embedded. The new UI strings are present. |
| **feat/windows-v3 pushed** | origin at c91dc25 | Pushed to origin on 2026-12-06. |
| Merge of ux-win | a8d080b | Windows backend for the v3 UX contract: Wi-Fi SSID per adapter via the Windows WLAN API; per-route `restore`/`network`/`waiting`; new engine pipe actions `set_route_options`, `remove_route`, `pin_exe`/`unpin_exe`, `events`; network watcher every 2 s (wait and block / resume / move to another adapter on the same SSID / remove when restore is off); engine route state persisted in `%ProgramData%\InterMux\routes-state.json`; per-user saved routes store at `%LOCALAPPDATA%\InterMux\routes.json` (logic in `rust/intermux-ui/src/wincore/routes.rs`); all new snapshot fields and ops from the spec; the setup check now also requires `wintun.dll`. Checks passed after the merge: Go Windows build+vet, Linux build+tests, Rust `cargo test` (86 tests). Decisions are recorded in `docs/ux-v3-spec.md` under "Decisions by UX-W". |

## Tester findings (2026-12-06)

| Finding | Status |
|---|---|
| Routed Firefox showed "Stopped" and header "0 routed" | Fixed in b94b2a8 |
| `engine.log` empty | Fixed in b94b2a8 |
| After closing the window, the GUI does not clearly show what is still routed | Covered by saved routes, merged in 684fded. Owner test TBD |
| No one-click "remove route" back to the Windows default | `remove_route` op and row button, merged in 684fded. Owner test TBD |
| Route lost when Wi-Fi dropped and came back | Auto-restore, merged in a8d080b (engine) and 684fded (UI). Owner test TBD |
| Must use "Reset everything" if something was forgotten | Recently removed list and Undo, merged in 684fded. Owner test TBD |
| After a System Restore, setup was not asked again | setup check now requires wintun.dll (merged with ux-win). |
| Wish: drag apps onto interfaces | Drag and drop, merged in 684fded. Owner test TBD |
| DNS and Speed limit buttons always disabled on Windows (found by the UX review) | `can_set_dns` / `can_set_limit` (UX workers). TBD until merged and tested |

## Workers (started 2026-12-06)

Each worker runs in its own git worktree under `~/.t3/worktrees/intermux/`, branched from 4003ed7. To find a worker's worktree: `git worktree list` and look for the branch name.

Shared rules for all three: `~/.cache/intermux-v3-specs/ux-common.md`.

| Worker | Branch | Model | Owns | Task file | Last known state |
|---|---|---|---|---|---|
| UX-U | `ux-ui` | Claude Opus 5.5 | `rust/intermux-ui/src/ui/**`, `model.rs`, `bridge.rs`, `main.rs` | `~/.cache/intermux-v3-specs/U-ui.md` | **Done and merged** into `feat/windows-v3` (merge 684fded) |
| UX-L | `ux-linux` | Claude Sonnet 5.5 | `intermux/**` (Python), `tests/**`, `packaging/linux/**` | `~/.cache/intermux-v3-specs/L-linux.md` | Hit the Claude 5-hour limit at about 04:30, with 2 commits. T3 auto-resumes it after the 9:10 reset. **Still running**, not merged |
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

1. Merge ux-linux when it finishes.
2. Bump the Python and daemon versions to beta.2 (`intermux/config.py` VERSION and `rust/intermux-common/src/protocol.rs` DAEMON_VERSION).
3. Run the full Python suite (`python -m pytest -q tests`) plus the Docker e2e `tests/e2e/restore-e2e.sh`.
4. Test Linux by hand as root, with the new Rust UI against the Python bridge.
5. If the UI changes during Linux testing, rebuild the exe.
6. Push.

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
- Windows exe: `scripts/build-windows-cross.sh ~/.cache/intermux-win-build/wintun-0.14.1.zip` produces `dist-windows/InterMux.exe`. Copy it to `/run/media/rishi/1452477D5247629A/Users/Open/tests/InterMux-<version>/` with a `.sha256` file.

## Constraints and preferences

- Commits: no Co-Authored-By or AI attribution lines.
- Never name third-party projects that a design was inspired by, in the repo or in chat.
- Agent routing this session: Opus for UI/UX and complex parts, Sonnet for the rest, Haiku for builds, docs and research. No Gemini this session.
- Builds: `nice -n 10`; cargo `-j 4` to `8`; Docker `--cpus 4 --memory 4g`. RAM is 14 GB total.
- UI style is plain: tables, group boxes, plain buttons.

## Open items

- Worker results: UX-U done (684fded), UX-W done (a8d080b), UX-L still running (waiting on the rate-limit resume).
- Merge status: ux-win merged (a8d080b), ux-ui merged (684fded), ux-linux not merged.
- Linux integration result: TBD.
- Windows exe: 3.0.0-beta.2 built and staged on the test partition (see Done).
- Owner's Windows test of this round: TBD.
- Push: `feat/windows-v3` pushed at c91dc25. Later commits (ux-linux merge, Python and daemon version bump) are not pushed yet.

## Log

- 2026-12-06: tester feedback received; bug fixes b94b2a8; UX spec 4003ed7; workers UX-U, UX-L, UX-W started.
- 2026-12-06: CI test fix 827b444 pushed; ux-win merged (all checks pass).
- 2026-12-06 09:15: ux-ui merged (119 tests); beta.2 Windows exe built and staged; pushed c91dc25. UX-L waiting on the rate-limit resume.

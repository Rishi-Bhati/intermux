# InterMux v3 UX: status and handoff

Living document. Update it at every milestone. Anything not known yet is marked TBD.

- Repo: `/home/rishi/Documents/Stuff/intermux`
- Branch: `feat/windows-v3` (pushed to origin on 2026-12-06, including the status commit that last updated this file)
- Last updated: 2026-12-06 11:50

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
| **Commit c91dc25** | c91dc25 | Version bumped to 3.0.0-beta.2 in the Rust crates and the Go engine. Needed because the Windows setup screen only reinstalls the engine when the version differs from the installed one. The Linux and daemon versions were bumped later, in fd987ff. |
| **Windows test build 3.0.0-beta.2** | Windows partition | Built from 684fded + c91dc25. Size 63,116,552 bytes, sha256 `0a93e115e7d1c4ba591667a93672919e504e6a9e2aeb5ab8fc1ce72d15ce5dd5`. Staged at `/run/media/rishi/1452477D5247629A/Users/Open/tests/InterMux-3.0.0-beta.2/` (that is `C:\Users\Open\tests\InterMux-3.0.0-beta.2\` on Windows). The engine and wintun.dll are embedded. The new UI strings are present. It predates the UI fixes from the Linux test. Superseded by the final build below. |
| **feat/windows-v3 pushed** | origin at c91dc25 | Pushed to origin on 2026-12-06. |
| Merge of ux-win | a8d080b | Windows backend for the v3 UX contract: Wi-Fi SSID per adapter via the Windows WLAN API; per-route `restore`/`network`/`waiting`; new engine pipe actions `set_route_options`, `remove_route`, `pin_exe`/`unpin_exe`, `events`; network watcher every 2 s (wait and block / resume / move to another adapter on the same SSID / remove when restore is off); engine route state persisted in `%ProgramData%\InterMux\routes-state.json`; per-user saved routes store at `%LOCALAPPDATA%\InterMux\routes.json` (logic in `rust/intermux-ui/src/wincore/routes.rs`); all new snapshot fields and ops from the spec; the setup check now also requires `wintun.dll`. Checks passed after the merge: Go Windows build+vet, Linux build+tests, Rust `cargo test` (86 tests). Decisions are recorded in `docs/ux-v3-spec.md` under "Decisions by UX-W". |
| **Merge 5dd249c (ux-linux)** | 5dd249c | Linux backend for saved routes, auto-restore and the new route ops. Checks: 944 Python tests pass; Docker e2e `tests/e2e/restore-e2e.sh` ALL OK (69 checks, re-run by the orchestrator after the merge). |
| **Commits fd987ff and 240e9d7** | fd987ff, 240e9d7 | Linux package version (`intermux/config.py` VERSION) and daemon protocol version (`rust/intermux-common/src/protocol.rs` DAEMON_VERSION) bumped to 3.0.0-beta.2. The daemon tests now compare against the version constant instead of a hard-coded string. |
| **Commit a98e09b** | a98e09b | Windows CI found a real Windows-only test failure, `TestCorruptStateIsKeptAsBad`. The state folder is locked down at start, so a test file with inherited permissions could not be renamed. The test now writes the file with protected permissions. CI result for a98e09b: passed (run 47606205638). |
| **Linux host test (2026-12-06, about 09:20–09:30)** | No commit (manual test) | Real bridge, a root helper (through a sudo-based pkexec stand-in), the dev watcher run as root, and a test uplink. 28 of 29 scripted checks passed through the bridge. The one "failure" was a bug in the test script; the log shows no leak. Verified: route; remove route without restart; undo. Auto-restore on: pause with no leak, resume in about 3–6 s. Auto-restore off: falls back to the default network. Stop keeps the saved route; start_app. Saved routes survive a bridge restart. route_on_start. Move with adopt for an adopted app. Forget. |
| **Real window test on Linux (Xvfb :99, xdotool)** | No commit (manual test) | Verified: SSID lane title; row buttons; one-click Remove route plus the Undo notice; Settings → Recently removed → Restore; drag a row onto another lane (ghost row, highlight, "Drop to move" text, running-app chooser); drag onto Default network = remove route, and Ctrl+Z undo; "Waiting for …" lane plus notices when the link drops and returns; Add app popup; row ⋯ menu. |
| **Found: Linux live-move gap** | Found in the Linux host test | On Linux, "Move without restarting" fails with `needs_restart` for apps InterMux started. This is a parity gap, since Windows can do it. Fixed: see the rows below. |
| **Merge cf7267c (ux-linux-move)** | cf7267c | Live move on Linux for apps InterMux started, without restarting them: the namespace egress is re-pointed, `moved_to` is in the state, and `live_move` is in the snapshot. Commits 6d440ba and 6982f54. |
| **Merge 7201d3c (ux-ui-fixes)** | 7201d3c | UI fixes: bridge error codes are carried through. `needs_restart` shows "must restart to move" with a Close and reopen button. `live_move` hides "Move without restarting". Ctrl+Z keeps focus. Commits c4114e0 and e8bb754. |
| **Verified after all merges** | 7201d3c | Rust 128 tests pass. Go tests and Windows vet pass. Python 975 tests pass. Docker e2e `tests/e2e/restore-e2e.sh` ALL OK with 101 OK checks. Real window on Xvfb: a live move by drag (same pid, chooser), and a move back with the remembered choice (no chooser, same pid). |
| **Windows CI passed for the first time** | Run 47606205638 on a98e09b | Build, all Go tests on windows-latest, and the install and uninstall smoke tests. |
| **Final Windows test build 3.0.0-beta.2** | Windows partition | Built from 7201d3c. 63,154,367 bytes, sha256 `2371619d75a3f6a2591f84696356935fba63335d8a7189924408feafae7cd5f4`. Staged at `/run/media/rishi/1452477D5247629A/Users/Open/tests/InterMux-3.0.0-beta.2/` (that is `C:\Users\Open\tests\InterMux-3.0.0-beta.2\` on Windows). The earlier build is kept there as `InterMux-previous.exe`. |
| **Released 3.0.0-beta.2** | b27d4f5 (tag `linux-v3.0.0-beta.2`, on feat/windows-v3; not merged to main) | 2026-12-06, about 11:50 IST. One GitHub pre-release covering both platforms, titled "InterMux 3.0.0 beta 2 (Linux and Windows)": https://github.com/Rishi-Bhati/intermux/releases/tag/linux-v3.0.0-beta.2. Assets: `intermux-linux-x86_64.tar.gz` (built by build_linux.yml; sha256 `59601f77…`); `InterMux.exe` (built with MSVC on windows-latest by build_windows.yml and smoke-tested there: setup, engine pipe, uninstall; 36,886,528 bytes; sha256 `89db44c1d2ae5f9171c4beb7792f26b3263b6097fc51ab74fde713ce379d9a76`); and a `.sha256` file for each. The Linux tarball passed `tests/e2e/installtest.sh` in ubuntu:22.04 and debian:12, including a real bind. 2.2.1 stays "Latest". The temporary `windows-v3.0.0-beta.2` release and tag were deleted after its exe was moved into this release. Changelog: CHANGELOG.md `[3.0.0-beta.2]` (b27d4f5). Note: the exe staged on the Windows partition for the owner (`InterMux-3.0.0-beta.2/InterMux.exe`, sha256 `2371619d…`) is the local mingw build of 7201d3c. It has the same code apart from the changelog commit. The released exe is the MSVC build. |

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

UX-U, UX-L and UX-W each ran in its own git worktree under `~/.t3/worktrees/intermux/`, branched from 4003ed7. UX-L2 and UX-U2 are branched from 240e9d7. To find a worker's worktree: `git worktree list` and look for the branch name.

Shared rules for all workers: `~/.cache/intermux-v3-specs/ux-common.md`.

| Worker | Branch | Model | Owns | Task file | Last known state |
|---|---|---|---|---|---|
| UX-U | `ux-ui` | Claude Opus 5.5 | `rust/intermux-ui/src/ui/**`, `model.rs`, `bridge.rs`, `main.rs` | `~/.cache/intermux-v3-specs/U-ui.md` | **Done and merged** into `feat/windows-v3` (merge 684fded) |
| UX-L | `ux-linux` | Claude Sonnet 5.5 | `intermux/**` (Python), `tests/**`, `packaging/linux/**` | `~/.cache/intermux-v3-specs/L-linux.md` | **Done and merged** into `feat/windows-v3` (merge 5dd249c). 944 Python tests pass; Docker e2e ALL OK (69 checks, re-run after the merge) |
| UX-W | `ux-win` | Claude Opus 5.5 | `rust/intermux-ui/src/win/**`, `src/wincore/**`, `windows/engine/**` | `~/.cache/intermux-v3-specs/W-win.md` | **Done and merged** into `feat/windows-v3` (merge a8d080b) |
| UX-L2 | `ux-linux-move` | Claude Sonnet 5.5 | TBD | `~/.cache/intermux-v3-specs/L2-live-move.md` | **Done and merged** into `feat/windows-v3` (merge cf7267c, before 7201d3c). 975 Python tests pass |
| UX-U2 | `ux-ui-fixes` | Claude Opus 5.5 | TBD | `~/.cache/intermux-v3-specs/U2-ui-fixes.md` | **Done and merged** into `feat/windows-v3` (merge 7201d3c). 128 Rust tests pass |

No workers are running now.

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

## Linux test setup (undone)

- Undone at 09:44 on 2026-12-06: the installed `intermux-watch.service` is running again, the test network and namespace are removed, the root state is restored from the backup (empty), and Xvfb is stopped.
- The test's user files (`routes.json`, `ui.json`, the probe log) were moved to `/tmp/claude-1000/-home-rishi-Documents-Stuff-intermux/dc7ac5eb-127e-4a10-a6bd-ac96e7dbbde4/scratchpad/test-leftovers/`.
## Next steps (in order)

1. The owner tests the beta.2 exe on Windows, using the list in "Needs real Windows testing (owner)".
2. Fix what the Windows test finds.
3. W4: e2e tests on GitHub windows-latest, and docs.
4. Packaging recipes (Arch PKGBUILD, Fedora spec) still point at the beta.1 tag; update them if beta.2 should be packaged.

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

- Worker results: UX-U done (684fded), UX-W done (a8d080b), UX-L done (5dd249c), UX-L2 done (cf7267c), UX-U2 done (7201d3c). No workers are running.
- Merge status: all five workers are merged: ux-win (a8d080b), ux-ui (684fded), ux-linux (5dd249c), ux-linux-move (cf7267c), ux-ui-fixes (7201d3c).
- Linux integration result: host test and real-window test done on 2026-12-06 (see Done). The live-move gap is closed by UX-L2 and UX-U2, and the live move was re-tested in the real window on Xvfb.
- CI result for a98e09b: passed (run 47606205638).
- Windows exe: final 3.0.0-beta.2, built from 7201d3c and staged on the test partition (see Done). The earlier build is kept as `InterMux-previous.exe`.
- Owner's Windows test of this round: TBD.
- Push: all commits on `feat/windows-v3`, including the status commit, are on origin (2026-12-06).

## Log

- 2026-12-06: tester feedback received; bug fixes b94b2a8; UX spec 4003ed7; workers UX-U, UX-L, UX-W started.
- 2026-12-06: CI test fix 827b444 pushed; ux-win merged (all checks pass).
- 2026-12-06 09:15: ux-ui merged (119 tests); beta.2 Windows exe built and staged; pushed c91dc25. UX-L waiting on the rate-limit resume.
- 2026-12-06 09:40: ux-linux merged; Linux host + real-window test done (all features work; live-move gap found); UX-L2 and UX-U2 started; CI fix a98e09b pushed.
- 2026-12-06 10:00: UX-L2 + UX-U2 merged; all checks + e2e (101 OK) pass; Windows CI green; final beta.2 exe staged (2371619d…); test setup undone; pushed.
- 2026-12-06 11:50: released 3.0.0-beta.2 (Linux tarball + Windows exe in one pre-release, tag linux-v3.0.0-beta.2).

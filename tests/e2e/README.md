# Docker end-to-end tests

Run on a Linux host with Docker (no sudo needed). They never touch the host's networking.

| Script | What it checks | Run |
|---|---|---|
| `build-bundle.sh` | Builds the PyInstaller bundle and release tarball inside `ubuntu:22.04` (glibc 2.35, the release target). Expects `/src` = clean `git archive` of the commit, `/out` = output dir. | `docker run --rm -v "$SRC:/src:ro" -v "$OUT:/out" -v "$PWD/tests/e2e:/b:ro" ubuntu:22.04 sh /b/build-bundle.sh` |
| `installtest.sh` | Installs the tarball, runs CLI checks as a normal user, binds an app through the helper (DNS probe inside the namespace), uninstalls. Needs `--privileged`. | `docker run --rm --privileged -v "$OUT:/out:ro" -v "$PWD/tests/e2e:/b:ro" ubuntu:22.04 sh /b/installtest.sh` (also `debian:12`) |
| `run-all.sh` / `polkit-e2e.sh` | Passwordless mode end to end with a real polkitd on Ubuntu 22.04 (pkla), Debian 12, Fedora 41 and Arch (JS rules): install with `--passwordless`, rule and group, members only, no grant outside an active session, group change without re-login, refused under pkexec, `off --all` and uninstall clean up. | `bash tests/e2e/run-all.sh tarball "$OUT"` (or `manual` to test the rule files alone) |

Note: `installtest.sh` binds through the real kernel of the host (namespaces, nftables). On a host whose kernel
was upgraded but not rebooted, modules such as `nft_socket` may be missing; reboot rather than loading modules
by hand.
| `daemon-e2e.sh` (+ `Dockerfile.systemd`) | 3.0: inside a container running systemd: user units installed and enabled globally, `intermuxd.socket` active for a lingering user, socket 0600 in a 0700 dir, socket activation, `intermux events` sees `binding.started`, `interface.status`, `binding.stopped` and `app.exited` for a real bind through the helper, the tray runs headless without crashing and is single-instance, uninstall removes and disables everything. | see the header of the script |
| `restore-e2e.sh` (+ `restore_e2e.py`) | 3.0 saved routes with real root: a namespace route and an adopted route are made through the unprivileged bridge, the helper and the root watcher, towards a fake uplink (veth pairs into a "world" namespace whose HTTP server says which address it saw). Checks: Remove route sends new connections out of the default network within 2 s without restarting the app, Undo puts it back; with auto-restore on the traffic stops (nothing leaks) when the uplink goes down and resumes by itself within 5 s of its return, with it off the app falls back to the default network and the route moves to Recently removed; the same Wi-Fi name on a renamed adapter and a different name on the same adapter; move without restarting; `route_on_start` catches a new process of a saved app (and never another user's); `start_app` and route options. Takes about two minutes. | `docker run --rm --privileged --cgroupns=host --cpus 4 --memory 4g -v "$PWD:/src:ro" ubuntu:22.04 bash /src/tests/e2e/restore-e2e.sh` |

`restore-e2e.sh` needs `--cgroupns=host`: the nftables rule that marks the packets of a moved app counts cgroup
levels from the real root. The script creates and removes `user.slice/user-4242.slice/session-1.scope` and
`intermux/` in that cgroup tree and installs `iproute2 iptables nftables python3 curl sudo` in the container; it
changes no host network. It exits non-zero and prints the watcher log when a check fails.

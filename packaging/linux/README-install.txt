InterMux for Linux - release tarball
====================================

Contents
  dist/intermux/                Python CLI and helper, Rune GUI, daemon and tray
  packaging/linux/              polkit policy, desktop entry, icon, metainfo,
                                systemd watcher unit and preset
  install.sh, uninstall.sh      system-wide installer and remover
  dist/intermux.sha256          SHA-256 of the bundle tree (checked by install.sh)
  README.md, license, THIRD_PARTY_NOTICES.md

Install (as root, after unpacking the tarball as root so the files are
root-owned, e.g. "sudo tar -xzf ..."):

  sudo ./install.sh

install.sh refuses a bundle that is writable by a normal user unless you
pass --allow-local-bundle; the bundle runs as root through polkit.
Verify the tarball with the .sha256 file published next to it first.

Requirements
  iproute2, iptables, procps (sysctl), util-linux (runuser), polkit
  (pkexec), xdg-utils. A systemd host is needed for the routing watcher.
  The Rune GUI (the default) needs XKB, Vulkan, and a GPU or software
  Vulkan driver. Without them InterMux opens the Tk interface instead.
  On Ubuntu 22.04: libxkbcommon0, libvulkan1 and mesa-vulkan-drivers.
  Wayland sessions also need libwayland-client0.

  Run "intermux" as your regular user. To open the Tk interface explicitly,
  close InterMux and run "INTERMUX_GUI=tk intermux".

glibc floor
  The bundle is built on Ubuntu 22.04 and needs glibc 2.35 or newer
  (Ubuntu 22.04+, Debian 12+, Fedora 36+, Arch). It does NOT run on Debian 11,
  Ubuntu 20.04, RHEL/Rocky/Alma 8 or 9, or musl systems such as Alpine. On
  those, install from source: install.sh without a dist/ directory builds
  the bundle locally (needs python3, python3-venv and tkinter).

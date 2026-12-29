# Built, installed and removed in a Fedora container with PyInstaller 6.20.0 from pip (see the note below
# about python3-pyinstaller). Dependency names need checking against the target Fedora release.
%global debug_package %{nil}
%global __os_install_post %{nil}
# The bundle carries its own private libpython, libssl, libtk, ...: do not
# publish them as Provides or derive Requires from them.
%global __provides_exclude_from ^%{_prefix}/lib/intermux/.*$
%global __requires_exclude_from ^%{_prefix}/lib/intermux/.*$
# Rune is the default interface; build with --without rune for a Tk-only package.
%bcond_without rune

# NOTE: python3-pyinstaller is NOT in the official Fedora/EPEL repositories;
# this spec is only buildable from a COPR or private repo that provides it
# (PyInstaller 6.20.0 is the verified version). Official Fedora also forbids
# bundled-runtime packages.

Name:           intermux
Version:        3.0.0
Release:        1%{?dist}
Summary:        Bind individual applications to specific network interfaces
License:        MIT
URL:            https://github.com/Rishi-Bhati/intermux
# Linux releases are tagged linux-v<version> (the plain v<version> tags are the Windows edition)
%global tag linux-v3.0.0
Source0:        %{url}/archive/refs/tags/%{tag}.tar.gz#/%{name}-%{version}.tar.gz

BuildRequires:  python3-pyinstaller
BuildRequires:  python3-tkinter
BuildRequires:  systemd-rpm-macros
BuildRequires:  binutils
BuildRequires:  desktop-file-utils
BuildRequires:  appstream
BuildRequires:  cargo
BuildRequires:  rust
%if %{with rune}
BuildRequires:  pkgconfig(wayland-client)
BuildRequires:  pkgconfig(xkbcommon)
Recommends:     vulkan-loader
Recommends:     mesa-vulkan-drivers
Recommends:     libxkbcommon
Recommends:     libwayland-client
%endif
Requires:       iproute
Requires:       iptables-nft
Requires:       nftables
Requires:       polkit
Requires:       util-linux
Requires:       procps-ng
Requires:       xdg-utils
Requires:       hicolor-icon-theme
Recommends:     conntrack-tools
Recommends:     curl
Provides:       bundled(python3)

%description
InterMux runs a chosen application inside its own network namespace and
routes that namespace through a selected network interface.

Changing network configuration requires administrator authentication
through polkit.

%prep
%autosetup -n %{name}-%{tag}

%build
# Keep PyInstaller's cache in the build tree (mock has no usable $HOME)
export PYINSTALLER_CONFIG_DIR="$PWD/pyi-config"
pyinstaller intermux_linux.spec --noconfirm \
    --distpath dist --workpath build

export CARGO_TARGET_DIR="$PWD/cargo-target"
cargo build --release --locked --manifest-path rust/Cargo.toml
for bin in intermuxd intermux-tray; do
    if [ -f "$CARGO_TARGET_DIR/release/$bin" ]; then
        install -m 0755 "$CARGO_TARGET_DIR/release/$bin" "dist/intermux/$bin"
    fi
done
%if %{with rune}
# A source tarball without rust/intermux-ui (such as the 3.0.0-beta.1 tag) keeps the Tk interface.
if [ -f packaging/linux/build-ui.sh ]; then
    sh packaging/linux/build-ui.sh "$PWD/dist/intermux" "$PWD/cargo-ui-target"
fi
%endif

%install
install -d %{buildroot}/usr/lib/intermux
cp -a dist/intermux/. %{buildroot}/usr/lib/intermux/
cp dist/intermux/licenses/THIRD_PARTY_NOTICES.md THIRD_PARTY_NOTICES.md
chmod -R a+rX %{buildroot}/usr/lib/intermux
chmod 755 %{buildroot}/usr/lib/intermux/intermux
install -Dm755 packaging/linux/intermux-passwordless %{buildroot}/usr/lib/intermux/intermux-passwordless

echo rpm > %{buildroot}/usr/lib/intermux/install_method

install -d %{buildroot}%{_bindir}
ln -s /usr/lib/intermux/intermux %{buildroot}%{_bindir}/intermux

install -Dm644 packaging/linux/org.intermux.policy \
    %{buildroot}%{_datadir}/polkit-1/actions/org.intermux.policy
install -Dm644 packaging/linux/intermux.desktop \
    %{buildroot}%{_datadir}/applications/intermux.desktop
install -Dm644 packaging/linux/intermux-tray.desktop \
    %{buildroot}%{_datadir}/applications/intermux-tray.desktop
install -Dm644 packaging/linux/intermux.svg \
    %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/intermux.svg
install -Dm644 packaging/linux/intermux.metainfo.xml \
    %{buildroot}%{_datadir}/metainfo/org.intermux.InterMux.metainfo.xml
install -Dm644 packaging/linux/intermux-watch.service \
    %{buildroot}%{_unitdir}/intermux-watch.service
# Preset so %systemd_post enables the watcher on install
install -Dm644 packaging/linux/intermux-watch.preset \
    %{buildroot}%{_presetdir}/90-intermux.preset
install -Dm644 packaging/linux/intermuxd.socket \
    %{buildroot}%{_userunitdir}/intermuxd.socket
install -Dm644 packaging/linux/intermuxd.service \
    %{buildroot}%{_userunitdir}/intermuxd.service

%check
desktop-file-validate %{buildroot}%{_datadir}/applications/intermux.desktop
desktop-file-validate %{buildroot}%{_datadir}/applications/intermux-tray.desktop
# appstream-util (appstream-glib) rejects the stock icon name even when the icon is installed; appstreamcli
# is the current validator and accepts it.
appstreamcli validate --no-net \
    %{buildroot}%{_datadir}/metainfo/org.intermux.InterMux.metainfo.xml

%post
%systemd_post intermux-watch.service
%systemd_user_post intermuxd.socket
/usr/bin/update-desktop-database -q %{_datadir}/applications >/dev/null 2>&1 || :
/usr/bin/gtk-update-icon-cache -q -t -f %{_datadir}/icons/hicolor >/dev/null 2>&1 || :

%preun
if [ $1 -eq 0 ]; then
    [ -x /usr/lib/intermux/intermux ] && /usr/lib/intermux/intermux passwordless off --all >/dev/null 2>&1 || true
fi
%systemd_user_preun intermuxd.socket
%systemd_preun intermux-watch.service

%postun
%systemd_postun_with_restart intermux-watch.service
/usr/bin/update-desktop-database -q %{_datadir}/applications >/dev/null 2>&1 || :
/usr/bin/gtk-update-icon-cache -q -t -f %{_datadir}/icons/hicolor >/dev/null 2>&1 || :

%files
%license license THIRD_PARTY_NOTICES.md
/usr/lib/intermux/
%{_bindir}/intermux
%{_datadir}/polkit-1/actions/org.intermux.policy
%{_datadir}/applications/intermux.desktop
%{_datadir}/applications/intermux-tray.desktop
%{_datadir}/icons/hicolor/scalable/apps/intermux.svg
%{_datadir}/metainfo/org.intermux.InterMux.metainfo.xml
%{_unitdir}/intermux-watch.service
%{_userunitdir}/intermuxd.socket
%{_userunitdir}/intermuxd.service
%{_presetdir}/90-intermux.preset

%changelog
* Tue Dec 29 2026 Rishi-Bhati <bhatirishi5@gmail.com> - 3.0.0-1
- 3.0.0: stable release for Linux, Windows and Android; update notices, optional release newsletter, open-source licence notices, Windows tray and multi-user improvements, reconnect open connections on move, and fixes since 3.0.0-beta.2 (update date when tagging)

* Sun Dec 06 2026 Rishi-Bhati <bhatirishi5@gmail.com> - 3.0.0-0.3.beta2.1
- 3.0.0 beta 2.1 (pre-release): the 3.0 window is back to its card layout with the beta 2 features inside it; new Settings page; drag an app icon onto InterMux to route it, now also on Wayland

* Sun Dec 06 2026 Rishi-Bhati <bhatirishi5@gmail.com> - 3.0.0-0.2.beta2
- 3.0.0 beta 2 (pre-release): saved routes with auto-restore when a network comes back, Remove route with Undo, drag and drop, moving running apps without a restart, a single routes table with row actions; the Rune interface is built from source
* Wed Nov 18 2026 Rishi-Bhati <bhatirishi5@gmail.com> - 3.0.0-0.1.beta1
- 3.0.0 beta 1 (pre-release): background daemon intermuxd (user socket unit), tray intermux-tray, window refresh on daemon events, intermux events command; Rust parts built from source
* Wed Nov 18 2026 Rishi-Bhati <bhatirishi5@gmail.com> - 2.2.1-1
- 2.2.1: "No password prompts" switch in the window header (changing it always asks for an administrator password); the Queue hint no longer says Start all asks for a password when it does not
* Wed Nov 18 2026 Rishi-Bhati <bhatirishi5@gmail.com> - 2.2.0-1
- 2.2.0: opt-in "Don't ask for my password" (sudo intermux passwordless on|off, polkit rule for the intermux group, local active sessions only); installers ask once; security hardening of the root helper
* Tue Nov 17 2026 Rishi-Bhati <bhatirishi5@gmail.com> - 2.1.1-1
- 2.1.1: resize arrows only over the gaps; WireGuard VPNs connect on NetworkManager older than 1.42; DNS check runs in new namespaces with the pre-built bundle
* Tue Nov 03 2026 Rishi-Bhati <bhatirishi5@gmail.com> - 2.1.0-1
- 2.1.0: new main window with tables and inline speed graphs; DNS per interface with custom servers; speed limits; VPN connections from the app; shifted apps keep DNS, reject IPv6 at once and accept replies under strict rp_filter; firewalld trusts each namespace link
* Tue Oct 13 2026 Rishi-Bhati <bhatirishi5@gmail.com> - 2.0.1-1
- 2.0.1: keep scanning Firefox profile roots past a symlinked one; security reports go to the Reportary portal
- 2.0.0: initial packaging (starting point, untested)

#!/usr/bin/env bash
# Install InterMux system-wide on Linux. Run as root: sudo ./install.sh
#
# Usage: sudo ./install.sh [--allow-local-bundle] [--bundle-sha256 HEX]
#
# The installed bundle is executed as root by polkit, so its origin matters:
#  - If dist/intermux/intermux exists next to this script it is installed only
#    when the whole bundle is root-owned and not group/world-writable (for
#    example a release tarball unpacked with sudo), or when you pass
#    --allow-local-bundle after reviewing the printed checksum. A checksum
#    from a trusted source can be enforced with --bundle-sha256 HEX, or by a
#    dist/intermux.sha256 file (see bundle_checksum below).
#  - Otherwise the PyInstaller build runs as the invoking user ($SUDO_USER)
#    in a temporary virtualenv and temporary build directory, never as root
#    and never inside the repository. The result is copied to a root-owned
#    staging directory before it is installed.
# Re-running this script is safe.
set -euo pipefail

readonly PYINSTALLER_VERSION="6.20.0"
readonly INSTALL_LIB="/usr/lib/intermux"
readonly INSTALL_BIN="/usr/bin/intermux"
readonly LEGACY_BIN="/usr/local/bin/intermux"
readonly POLKIT_DIR="/usr/share/polkit-1/actions"
readonly WATCH_UNIT="/usr/lib/systemd/system/intermux-watch.service"
readonly USER_UNIT_DIR="/usr/lib/systemd/user"
readonly DAEMON_SOCKET_UNIT="/usr/lib/systemd/user/intermuxd.socket"
readonly DAEMON_SERVICE_UNIT="/usr/lib/systemd/user/intermuxd.service"
readonly APPS_DIR="/usr/share/applications"
readonly TRAY_DESKTOP="$APPS_DIR/intermux-tray.desktop"
readonly ICON_DIR="/usr/share/icons/hicolor/scalable/apps"
readonly META_DIR="/usr/share/metainfo"

SCRIPT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
readonly SCRIPT_DIR
BUILD_TMP=""
STAGE_TMP=""
ALLOW_LOCAL_BUNDLE=0
EXPECT_SHA256=""
WATCHER_OK=0
PASSWORDLESS=""
# Set to 0 (or pass --no-rune) to skip the Rune desktop build: it fetches ~150 MB of crates and compiles for minutes.
BUILD_RUNE="${INTERMUX_BUILD_RUNE:-1}"

info() { printf '[+] %s\n' "$*"; }
ok()   { printf '[✓] %s\n' "$*"; }
warn() { printf '[!] %s\n' "$*" >&2; }
die()  { printf '[X] %s\n' "$*" >&2; exit 1; }

cleanup() {
    if [ -n "$BUILD_TMP" ] && [ -d "$BUILD_TMP" ]; then
        rm -rf -- "$BUILD_TMP"
    fi
    if [ -n "$STAGE_TMP" ] && [ -d "$STAGE_TMP" ]; then
        rm -rf -- "$STAGE_TMP"
    fi
}
trap cleanup EXIT

have_systemd() { [ -d /run/systemd/system ]; }

# Family of the running distro: first match over ID, then each ID_LIKE word.
distro_family() {
    local id id_like word
    id="$(sed -n 's/^ID=//p' /etc/os-release /usr/lib/os-release 2>/dev/null | head -n1 | tr -d '"'"'"'' | tr 'A-Z' 'a-z')"
    id_like="$(sed -n 's/^ID_LIKE=//p' /etc/os-release /usr/lib/os-release 2>/dev/null | head -n1 | tr -d '"'"'"'' | tr 'A-Z' 'a-z')"
    for word in $id $id_like; do
        case "$word" in
            arch|manjaro|endeavouros|garuda) echo arch; return ;;
            debian|ubuntu|linuxmint|pop|elementary|kali) echo debian; return ;;
            fedora|rhel|centos|rocky|almalinux|nobara) echo fedora; return ;;
            opensuse*|sles|suse) echo suse; return ;;
            alpine) echo alpine; return ;;
        esac
    done
    echo unknown
}

install_hint() {
    case "$(distro_family)" in
        arch)
            echo "sudo pacman -S --needed iproute2 iptables nftables procps-ng util-linux polkit xdg-utils" ;;
        debian)
            echo "sudo apt install iproute2 iptables nftables procps util-linux policykit-1 xdg-utils" ;;
        fedora)
            echo "sudo dnf install iproute iptables-nft nftables procps-ng util-linux polkit xdg-utils" ;;
        suse)
            echo "sudo zypper install iproute2 iptables nftables procps util-linux polkit xdg-utils" ;;
        alpine)
            echo "sudo apk add iproute2 iptables nftables procps-ng util-linux-login polkit xdg-utils" ;;
        *)
            echo "install iproute2, iptables, nftables, procps (sysctl), util-linux (runuser) and polkit (package names vary by distro)" ;;
    esac
}

tkinter_hint() {
    case "$(distro_family)" in
        arch)   echo "sudo pacman -S --needed tk" ;;
        debian) echo "sudo apt install python3-tk python3-venv" ;;
        fedora) echo "sudo dnf install python3-tkinter" ;;
        suse)   echo "sudo zypper install python3-tk" ;;
        alpine) echo "sudo apk add py3-tkinter" ;;
        *)      echo "install the Tk bindings for Python 3 (python3-tk / python3-tkinter / tk)" ;;
    esac
}

# Looks in the usual sbin directories too: sudo on some distros has no sbin in PATH.
have_tool() {
    local tool="$1" dir
    command -v "$tool" >/dev/null 2>&1 && return 0
    for dir in /usr/local/sbin /usr/sbin /sbin; do
        [ -x "$dir/$tool" ] && return 0
    done
    return 1
}

check_tools() {
    local tool
    local missing=()
    for tool in ip iptables nft sysctl runuser pkexec; do
        have_tool "$tool" || missing+=("$tool")
    done
    if [ "${#missing[@]}" -eq 0 ]; then
        ok "Runtime tools found"
    else
        warn "Missing runtime tools: ${missing[*]}"
        warn "Install hint: $(install_hint)"
    fi
}

require_sources() {
    local f
    for f in \
        packaging/linux/org.intermux.policy \
        packaging/linux/intermux-passwordless \
        packaging/linux/intermux.desktop \
        packaging/linux/intermux-watch.service \
        packaging/linux/intermux.svg \
        packaging/linux/intermux.metainfo.xml; do
        [ -f "$SCRIPT_DIR/$f" ] || die "Missing $f next to install.sh"
    done
    # Only needed when the bundle is built from source (a release tarball has no sources).
    if [ ! -x "$SCRIPT_DIR/dist/intermux/intermux" ]; then
        for f in intermux_linux.spec intermux/__main__.py; do
            [ -f "$SCRIPT_DIR/$f" ] || die "Missing $f next to install.sh (and no prebuilt dist/intermux/)"
        done
    fi
}

# Builds the onedir bundle as $SUDO_USER. Sets BUILD_TMP and BUILD_DIST.
build_onedir() {
    local user="$SUDO_USER"
    local py venv

    py="$(command -v python3 || true)"
    [ -n "$py" ] || die "python3 not found. Install Python 3 and the venv module (python3-venv on Debian/Ubuntu)."

    # The GUI is built from this interpreter's tkinter; PyInstaller only warns when it is missing.
    sudo -u "$user" -- "$py" -c 'import tkinter' >/dev/null 2>&1 \
        || die "python3 cannot import tkinter. Install it first: $(tkinter_hint)"

    info "Building InterMux as user '$user' in a temporary directory"
    BUILD_TMP="$(sudo -u "$user" -- mktemp -d)"
    venv="$BUILD_TMP/venv"

    sudo -u "$user" -- "$py" -m venv "$venv" \
        || die "Could not create a virtualenv (is the venv module installed?)"
    # Supply chain note: the version is pinned (6.20.0 is the version verified to
    # build InterMux) but hashes are not verified. Follow-up: use a hash file with
    # `pip install --require-hashes -r ...`. The result is re-staged under root
    # ownership and printed with its checksum before it is installed.
    sudo -u "$user" -- "$venv/bin/pip" install --quiet --disable-pip-version-check \
        "pyinstaller==$PYINSTALLER_VERSION" \
        || die "Could not install pyinstaller==$PYINSTALLER_VERSION"

    (
        cd -- "$SCRIPT_DIR"
        # Keep PyInstaller's cache inside the build tree so $HOME is not needed.
        sudo -u "$user" -- env PYINSTALLER_CONFIG_DIR="$BUILD_TMP/pyi-config" \
            "$venv/bin/pyinstaller" intermux_linux.spec \
            --noconfirm \
            --distpath "$BUILD_TMP/dist" \
            --workpath "$BUILD_TMP/build"
    ) || die "PyInstaller build failed"

    BUILD_DIST="$BUILD_TMP/dist/intermux"
    [ -x "$BUILD_DIST/intermux" ] || die "PyInstaller did not produce $BUILD_DIST/intermux"
    ok "Built $BUILD_DIST"

    if sudo -u "$user" -- sh -c 'command -v cargo || [ -x "$HOME/.cargo/bin/cargo" ]' >/dev/null 2>&1; then
        info "Building Rust daemon and tray as user '$user'"
        (
            cd -- "$SCRIPT_DIR/rust"
            sudo -u "$user" -- sh -c '
                export PATH="$HOME/.cargo/bin:$PATH"
                export CARGO_TARGET_DIR="'"$BUILD_TMP"'/cargo-target"
                cargo build --release --locked
            '
        ) || warn "cargo build failed: the daemon and tray are not installed (InterMux works without them)"
        for bin in intermuxd intermux-tray; do
            if [ -f "$BUILD_TMP/cargo-target/release/$bin" ]; then
                cp "$BUILD_TMP/cargo-target/release/$bin" "$BUILD_DIST/$bin"
                chmod 0755 "$BUILD_DIST/$bin"
            fi
        done
        if [ "$BUILD_RUNE" = 0 ]; then
            info "Skipping the Rune interface (--no-rune). Tk will be used."
        elif [ -f "$SCRIPT_DIR/rust/intermux-ui/Cargo.toml" ]; then
            info "Building the Rune interface as user '$user'"
            (
                cd -- "$SCRIPT_DIR"
                sudo -u "$user" -- sh -c '
                    export PATH="$HOME/.cargo/bin:$PATH"
                    sh packaging/linux/build-ui.sh "$1" "$2"
                ' sh "$BUILD_DIST" "$BUILD_TMP/cargo-ui-target"
            ) || warn "Rune build failed. Tk will be used. Rune needs Rust 1.100.0, pkg-config, Wayland and XKB development libraries."
        fi
    else
        warn "cargo not found: the daemon and tray are not built (install Rust to get them)"
    fi

    # Freeze a root-owned copy so the user cannot swap files between build and install.
    STAGE_TMP="$(mktemp -d)"
    cp -r --no-preserve=ownership -- "$BUILD_DIST/." "$STAGE_TMP/"
    chown -R root:root -- "$STAGE_TMP"
    chmod -R go-w -- "$STAGE_TMP"
    BUILD_DIST="$STAGE_TMP"
    info "Staged bundle SHA-256 (tree): $(bundle_checksum "$BUILD_DIST")"
}

# Tree checksum: sha256 over the sorted "sha256sum" listing of every regular
# file, paths relative to the bundle root. The same value goes into
# dist/intermux.sha256 (written by the release workflow).
bundle_checksum() {
    ( cd -- "$1" && find . -type f -print0 | LC_ALL=C sort -z | xargs -0 sha256sum | sha256sum | cut -d' ' -f1 )
}

# True when every entry in the bundle is root-owned and not group/world-writable.
bundle_is_root_owned() {
    [ -d "$1" ] || return 1
    local bad
    bad="$(find "$1" \( ! -uid 0 -o -perm /022 \) -print -quit)" || return 1
    [ -z "$bad" ]
}

# Decide whether the prebuilt dist/ bundle may be installed (it will run as root).
vet_prebuilt_bundle() {
    local dir="$1" sum sumfile expected
    sum="$(bundle_checksum "$dir")"
    sumfile="$SCRIPT_DIR/dist/intermux.sha256"
    expected="$EXPECT_SHA256"
    if [ -z "$expected" ] && [ -f "$sumfile" ]; then
        expected="$(tr -d ' \t\r\n' < "$sumfile" | cut -c1-64)"
    fi
    info "Prebuilt bundle SHA-256 (tree): $sum"
    if [ -n "$expected" ] && [ "$expected" != "$sum" ]; then
        die "Prebuilt bundle checksum mismatch (expected $expected). Refusing to install."
    fi
    if bundle_is_root_owned "$dir"; then
        ok "Prebuilt bundle is root-owned and not writable by others"
        return 0
    fi
    if [ "$ALLOW_LOCAL_BUNDLE" -ne 1 ]; then
        warn "The prebuilt bundle in $dir is not root-owned: anyone who can write to it controls code that runs as root."
        warn "Review the checksum above, then re-run with --allow-local-bundle to install it,"
        warn "or remove dist/ to build from source, or unpack a release tarball with sudo (root-owned)."
        die "Refusing to install an unverified user-writable bundle."
    fi
    warn "Installing a user-writable bundle because --allow-local-bundle was given"
}

# Privilege note: the polkit action org.intermux.run authorises running the
# installed binary ($INSTALL_LIB/intermux) through pkexec, not only its
# `helper` subcommand. InterMux calls it as `intermux helper`. As root the
# binary refuses every command except `helper` and `watch`, and refuses
# `watch` when started through pkexec (intermux/__main__.py).
#
# The root-executed binary must be owned by root and not writable by others.
verify_install_lib() {
    local target="$INSTALL_LIB/intermux"
    local info_line owner mode

    info_line="$(stat -c '%u %a' -- "$target")" || die "Could not stat $target"
    owner="${info_line%% *}"
    mode="${info_line##* }"
    [ "$owner" = "0" ] || die "$target must be owned by root (uid 0), found uid $owner"
    if (( (8#$mode) & 022 )); then
        die "$target is group- or world-writable (mode $mode)"
    fi
}

setup_passwordless() {
    if [ "$PASSWORDLESS" = "no" ]; then
        return 0
    fi

    if [ "$PASSWORDLESS" = "yes" ]; then
        if [ -z "${SUDO_USER:-}" ] || [ "$SUDO_USER" = "root" ]; then
            warn "skipping passwordless: run with sudo from your user account"
            return 0
        fi
        "$INSTALL_LIB/intermux" passwordless on --user "$SUDO_USER" || warn "could not enable passwordless mode"
        return 0
    fi

    # Neither flag: ask the user if SUDO_USER is a normal user, interactive terminal is available,
    # and passwordless is not already enabled for them.
    if [ -z "${SUDO_USER:-}" ] || [ "$SUDO_USER" = "root" ]; then
        return 0
    fi

    local status_json=""
    if command -v runuser >/dev/null 2>&1; then
        status_json="$(runuser -u "$SUDO_USER" -- "$INSTALL_LIB/intermux" passwordless status --json 2>/dev/null || true)"
    else
        status_json="$(sudo -u "$SUDO_USER" -- "$INSTALL_LIB/intermux" passwordless status --json 2>/dev/null || true)"
    fi

    if [ -n "$status_json" ] && echo "$status_json" | grep -q '"enabled": *true'; then
        return 0
    fi

    if [ ! -r /dev/tty ]; then
        info "Password prompts stay on. To turn them off: sudo intermux passwordless on"
        return 0
    fi

    cat <<'EOF'
Don't ask for your password for InterMux? [y/N]
  If you answer yes, you are added to the "intermux" group and InterMux can bind
  apps, change DNS and speed limits, and stop apps without asking for your
  password. Any program running as you could then make those InterMux changes
  too, but nothing more: it does not get root.
  Change it later: sudo intermux passwordless on | off
EOF

    local answer=""
    if ! read -r answer </dev/tty 2>/dev/null; then
        info "Password prompts stay on. To turn them off: sudo intermux passwordless on"
        return 0
    fi

    case "$(printf '%s' "$answer" | tr '[:upper:]' '[:lower:]')" in
        y|yes)
            "$INSTALL_LIB/intermux" passwordless on --user "$SUDO_USER" || warn "could not enable passwordless mode"
            ;;
        *)
            info "Password prompts stay on. To turn them off: sudo intermux passwordless on"
            ;;
    esac
}

install_files() {
    local src="$1" method="$2"

    # A running watcher executes from $INSTALL_LIB; stop it before the bundle is replaced.
    if have_systemd; then
        systemctl stop intermux-watch.service >/dev/null 2>&1 || true
    fi

    info "Installing bundle to $INSTALL_LIB"
    rm -rf -- "$INSTALL_LIB"
    install -d -m 0755 "$INSTALL_LIB"
    cp -r --no-preserve=ownership -- "$src/." "$INSTALL_LIB/"
    # The update notice shows the right command for this kind of install (intermux/updates.py).
    printf '%s\n' "$method" > "$INSTALL_LIB/install_method"
    chown -R root:root -- "$INSTALL_LIB"
    chmod -R a+rX,go-w -- "$INSTALL_LIB"
    find "$INSTALL_LIB" -type d -exec chmod 0755 -- {} +
    chmod 0755 "$INSTALL_LIB/intermux"
    [ -f "$INSTALL_LIB/intermuxd" ] && chmod 0755 "$INSTALL_LIB/intermuxd"
    [ -f "$INSTALL_LIB/intermux-tray" ] && chmod 0755 "$INSTALL_LIB/intermux-tray"
    [ -f "$INSTALL_LIB/intermux-ui" ] && chmod 0755 "$INSTALL_LIB/intermux-ui"
    verify_install_lib
    ok "Bundle owned by root and not writable by other users"

    if [ -f "$LEGACY_BIN" ] && [ ! -L "$LEGACY_BIN" ]; then
        info "Removing old copy at $LEGACY_BIN"
        rm -f -- "$LEGACY_BIN"
    fi

    if [ -e "$INSTALL_BIN" ] && [ ! -L "$INSTALL_BIN" ]; then
        die "$INSTALL_BIN exists and is not a symlink; refusing to overwrite it"
    fi
    ln -sfn -- "$INSTALL_LIB/intermux" "$INSTALL_BIN"
    ok "Command: $INSTALL_BIN"

    # The window's "No password prompts" switch runs this through pkexec (always asks for a password).
    install -m 0755 -o root -g root "$SCRIPT_DIR/packaging/linux/intermux-passwordless" \
        "$INSTALL_LIB/intermux-passwordless"
    install -Dm644 "$SCRIPT_DIR/packaging/linux/org.intermux.policy" \
        "$POLKIT_DIR/org.intermux.policy"
    install -Dm644 "$SCRIPT_DIR/packaging/linux/intermux.desktop" \
        "$APPS_DIR/intermux.desktop"
    install -Dm644 "$SCRIPT_DIR/packaging/linux/intermux.svg" \
        "$ICON_DIR/intermux.svg"
    install -Dm644 "$SCRIPT_DIR/packaging/linux/intermux.metainfo.xml" \
        "$META_DIR/org.intermux.InterMux.metainfo.xml"
    if [ -f "$src/licenses/THIRD_PARTY_NOTICES.md" ]; then
        install -Dm644 "$src/licenses/THIRD_PARTY_NOTICES.md" \
            "/usr/share/licenses/intermux/THIRD_PARTY_NOTICES.md"
    fi
    ok "Installed polkit policy, desktop entry, icon and metainfo"

    # Routing is reset automatically when a routed app exits: the watcher runs `intermux watch` as root.
    install -Dm644 "$SCRIPT_DIR/packaging/linux/intermux-watch.service" "$WATCH_UNIT"
    if have_systemd; then
        WATCHER_OK=1
        systemctl daemon-reload || { warn "systemctl daemon-reload failed"; WATCHER_OK=0; }
        systemctl enable intermux-watch.service || { warn "could not enable intermux-watch.service"; WATCHER_OK=0; }
        systemctl restart intermux-watch.service || { warn "could not start intermux-watch.service"; WATCHER_OK=0; }
        if [ "$WATCHER_OK" -eq 1 ]; then
            ok "Installed and started the routing watcher (intermux-watch.service)"
        else
            warn "The routing watcher is NOT running: routing will not reset automatically when an app exits."
            warn "Fix the error above, or run 'systemctl enable --now intermux-watch.service'."
        fi
    else
        warn "systemd is not running (no /run/systemd/system): the routing watcher was NOT started."
        warn "Routing will not reset automatically; run 'intermux watch' as root from your init system instead."
    fi

    if [ -f "$INSTALL_LIB/intermuxd" ]; then
        install -Dm644 "$SCRIPT_DIR/packaging/linux/intermuxd.socket" "$DAEMON_SOCKET_UNIT"
        install -Dm644 "$SCRIPT_DIR/packaging/linux/intermuxd.service" "$DAEMON_SERVICE_UNIT"
        install -Dm644 "$SCRIPT_DIR/packaging/linux/intermux-tray.desktop" "$TRAY_DESKTOP"
        if have_systemd; then
            systemctl --global enable intermuxd.socket || warn "could not enable intermuxd.socket globally"
        fi
        info "The InterMux daemon starts at the next login; the tray is available in the application menu as \"InterMux tray\" (and can be set to start at sign-in from its menu)."
    fi

    if command -v update-desktop-database >/dev/null 2>&1; then
        update-desktop-database -q "$APPS_DIR" || warn "update-desktop-database failed"
    fi
    if command -v gtk-update-icon-cache >/dev/null 2>&1; then
        gtk-update-icon-cache -q -t -f /usr/share/icons/hicolor || warn "gtk-update-icon-cache failed"
    fi

    setup_passwordless
}

usage() {
    echo "Usage: sudo ./install.sh [--allow-local-bundle] [--bundle-sha256 HEX] [--passwordless] [--no-passwordless] [--no-rune]"
    echo "  --no-rune  skip building the Rune desktop interface from source (same as INTERMUX_BUILD_RUNE=0)"
}

main() {
    while [ "$#" -gt 0 ]; do
        case "$1" in
            --allow-local-bundle) ALLOW_LOCAL_BUNDLE=1 ;;
            --bundle-sha256)
                [ "$#" -ge 2 ] || die "--bundle-sha256 needs a value"
                EXPECT_SHA256="$2"; shift ;;
            --passwordless) PASSWORDLESS="yes" ;;
            --no-passwordless) PASSWORDLESS="no" ;;
            --no-rune) BUILD_RUNE=0 ;;
            -h|--help) usage; exit 0 ;;
            *) usage >&2; die "Unknown option: $1" ;;
        esac
        shift
    done
    [ "$(uname -s)" = "Linux" ] || die "This installer only supports Linux."
    [ "$(id -u)" -eq 0 ] || die "Please run as root (sudo ./install.sh)"

    info "Installing InterMux"
    require_sources
    check_tools

    local dist_dir method
    if [ -x "$SCRIPT_DIR/dist/intermux/intermux" ]; then
        dist_dir="$SCRIPT_DIR/dist/intermux"
        method="tarball"
        info "Found prebuilt bundle in $dist_dir"
        vet_prebuilt_bundle "$dist_dir"
    else
        if [ -z "${SUDO_USER:-}" ] || [ "$SUDO_USER" = "root" ]; then
            die "No prebuilt dist/intermux/ found and SUDO_USER is not set. Run 'sudo ./install.sh' from a normal user account."
        fi
        build_onedir
        dist_dir="$BUILD_DIST"
        method="source"
    fi
    # get/install.sh, the one-line installer, says so.
    [ "${INTERMUX_INSTALL_METHOD:-}" = "script" ] && method="script"

    install_files "$dist_dir" "$method"

    ok "InterMux installed. Launch it from the application menu or run 'intermux'."
}

main "$@"

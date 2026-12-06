#!/bin/bash
# Drags files onto InterMux's drop_log example through a real KWin drag-and-drop and checks what
# the window gets. Everything runs in a nested, headless KWin with its own D-Bus and XDG
# directories, so nothing reaches the desktop you are using.
#
# Needs: kwin_wayland, dbus-run-session, qdbus6, python3 with PyQt6, and cargo.
# Usage: CARGO_TARGET_DIR=/some/target scripts/wayland-drop-test/run.sh
# (without CARGO_TARGET_DIR, build output goes to a temporary directory).
set -u

here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
target=${CARGO_TARGET_DIR:-${TMPDIR:-/tmp}/intermux-drop-test-target}
jobs=${JOBS:-4}

nice -n 10 cargo build -q -j "$jobs" --locked --example drop_log \
    --manifest-path "$root/rust/intermux-ui/Cargo.toml" --target-dir "$target" || exit 1
nice -n 10 cargo build -q -j "$jobs" --manifest-path "$here/fakein/Cargo.toml" \
    --target-dir "$target" || exit 1
drop_log=$target/debug/examples/drop_log
fakein=$target/debug/fakein

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work"/xdg/{data/applications,config,cache,state}
# KWin offers fake input only to programs whose desktop file asks for it.
cat > "$work/xdg/data/applications/fakein.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=fakein
Exec=$fakein
NoDisplay=true
X-KDE-Wayland-Interfaces=org_kde_kwin_fake_input
EOF
cat > "$work/session.sh" <<EOF
#!/bin/bash
# Inside the nested KWin: the drop window, the drag source, then the pointer steps.
cd "$work"
"$drop_log" > out/droplog.txt 2> out/droplog.err &
dl=\$!
QT_QPA_PLATFORM=wayland python3 "$here/dragsrc.py" \$URLS > out/source.txt 2>&1 &
src=\$!
sleep 3
qdbus6 org.kde.KWin /Scripting org.kde.kwin.Scripting.loadScript "$here/place.js" place > /dev/null
qdbus6 org.kde.KWin /Scripting org.kde.kwin.Scripting.start > /dev/null
sleep 1.5
"$fakein" \$STEPS
sleep 1.5
kill \$dl \$src
EOF
chmod +x "$work/session.sh"

# The drag source is at 20,20 (400x300), the drop window at 500,20 (600x300): its "Apps" zone is
# under 650,170 and its "Anything" zone under 900,170.
start="move 150 170 sleep 300 down sleep 100 glide 170 180 5 20"
over_zones="glide 650 170 30 16 sleep 600 glide 900 170 20 16 sleep 600 glide 650 175 20 16 sleep 600"

failed=0
scenario() { # name, scale, urls, steps, then expected lines (grep -E) and !unexpected lines
    local name=$1 scale=$2
    export URLS=$3 STEPS=$4
    shift 4
    rm -rf "$work/out"
    mkdir -p "$work/out"
    XDG_DATA_HOME=$work/xdg/data XDG_CONFIG_HOME=$work/xdg/config XDG_CACHE_HOME=$work/xdg/cache \
        XDG_STATE_HOME=$work/xdg/state XDG_DATA_DIRS=$work/xdg/data:/usr/local/share:/usr/share \
        timeout 60 dbus-run-session -- kwin_wayland --virtual --width 1280 --height 800 --scale "$scale" \
        --socket "intermux-drop-test-$$" --no-lockscreen --no-global-shortcuts \
        --exit-with-session "$work/session.sh" > "$work/out/kwin.txt" 2>&1
    local log ok=1
    log=$(cat "$work/out/droplog.txt" "$work/out/source.txt")
    for want in "$@"; do
        if [[ $want == !* ]]; then
            grep -qE -- "${want:1}" <<< "$log" && { echo "  unexpected: ${want:1}"; ok=0; }
        else
            grep -qE -- "$want" <<< "$log" || { echo "  missing: $want"; ok=0; }
        fi
    done
    if ((ok)); then echo "PASS $name"; else
        echo "FAIL $name"; sed 's/^/  | /' <<< "$log"; failed=1
    fi
}

scenario "files hover across zones and drop on the apps zone" 1 \
    "file:///usr/share/applications/org.kde.dolphin.desktop file:///usr/bin/curl" \
    "$start $over_zones up sleep 300" \
    "hover apps on" "hover anything on" "hover anything off" \
    "^drop apps at [0-9]+,[0-9]+: /usr/share/applications/org.kde.dolphin.desktop, /usr/bin/curl" \
    "drag result DropAction.CopyAction"
scenario "a Plasma applications: link, at 125 %" 1.25 \
    "applications:systemsettings https://example.com/" \
    "$start $over_zones up sleep 300" \
    "^drop apps at [0-9]+,[0-9]+: applications:systemsettings.desktop ->" \
    "drag result DropAction.CopyAction"
scenario "a drag that leaves without dropping" 1 \
    "file:///usr/share/applications/org.kde.konsole.desktop" \
    "$start glide 650 170 30 16 sleep 600 glide 150 170 30 16 sleep 300 up sleep 300" \
    "hover apps on" "hover apps off" "!^drop" "drag result DropAction.IgnoreAction"
scenario "web links only are refused" 1 \
    "https://example.com/a smb://nas/x" \
    "$start glide 650 170 30 16 sleep 600 up sleep 300" \
    "!^hover" "!^drop" "drag result DropAction.IgnoreAction"
exit $failed

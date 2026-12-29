#!/usr/bin/env bash
# End-to-end test of a debug APK on the connected emulator:
#   scripts/e2e-android.sh <app-debug.apk> <testcaller-debug.apk>
# 1. InterMux starts twice, survives dark mode and a rotation.
# 2. It routes a real app through mobile data while Wi-Fi is the default network. Which network the
#    app used comes from the kernel's firewall counters, not from InterMux.
# 3. The VPN and the routes stay as they are when an ordinary app (android/testcaller) sends requests,
#    and InterMux's shortcuts work from a launcher.
# Needs jq and python3 here, and an emulator you can throw away with adb root (google_apis image).
# Screenshots and the log go to ./e2e-android-out.
set -euo pipefail   # so no "| grep -q": it would end adb early and count as a failure

usage="usage: $0 <app-debug.apk> <testcaller-debug.apk>"
apk="${1:?$usage}"
caller_apk="${2:?$usage}"
pkg=io.github.rishibhati.intermux
caller=$pkg.testcaller
out=e2e-android-out
size=5000000
port=8099
www=$(mktemp -d)
server=
mkdir -p "$out"

finish() { [ -z "$server" ] || kill "$server" 2> /dev/null || true; rm -rf "$www"; }
trap finish EXIT
pass() { echo "PASS  $*"; }
# wrong: a check failed, and the ones after it do not need it. fail: the rest of this part needs it.
wrongs=0
wrong() {
  echo "FAIL  $*"
  wrongs=$((wrongs + 1))
  adb logcat -d > "$out/logcat.txt" || true
  snapshot > "$out/snapshot-$SECONDS.json" || true
  shot "failed-$SECONDS" || true
}
fail() { wrong "$@"; exit 1; }
# part <function>: runs it by itself, so that its failure does not hide what the other parts find.
part() {
  local code
  set +e
  ( set -e; wrongs=0; "$1"; [ "$wrongs" = 0 ] )
  code=$?
  set -e
  [ "$code" = 0 ] || { echo "FAIL  part $1"; wrongs=$((wrongs + 1)); }
}
shot() { adb exec-out screencap -p > "$out/$1.png"; }

# wait_for <seconds> <command...>: until the command succeeds.
wait_for() {
  local end=$((SECONDS + $1)); shift
  until "$@"; do
    [ "$SECONDS" -lt "$end" ] || return 1
    sleep 0.5
  done
}

# One bridge request; prints the reply. The receiver exists in debug builds only.
op() {
  adb shell "am broadcast -n $pkg/.debug.DebugOpReceiver --es request '$1'" |
    sed -n 's/^Broadcast completed: result=[-0-9]*, data="\(.*\)"$/\1/p'
}
snapshot() { op '{"op":"snapshot"}'; }
snap_is() { snapshot | jq -e ".ok and (.result | $1)" > /dev/null 2>&1; }

running() { adb shell pidof "$pkg" | tr -d '\r'; }

# What Android says about an activity of InterMux, e.g. .ui.MainActivity. "dumpsys activity activities"
# also names activities that have ended (the last paused one), so only its line about the resumed one counts.
resumed() { adb shell dumpsys activity activities | tr -d '\r' | grep -E "([mM]Resumed|topResumed|^ *Resumed)Activity[:=].* $pkg/$1[ }]"; }
# windows_of <activity>: its windows, each with isVisible. An activity that was opened and is behind
# another one has a window too; one that ended, or never showed anything, has none.
windows_of() {
  adb shell dumpsys window windows | tr -d '\r' | awk -v name=" $pkg/$pkg$1}" '
    /^ *Window #/ { mine = index($0, name) > 0; if (mine) print }
    mine && /isVisible=/ { print }'
}
visible() { resumed "$1" > /dev/null || windows_of "$1" | grep "isVisible=true" > /dev/null; }
window_open() { visible .ui.MainActivity; }
# healthy <step>: the engine answers and has seen the networks, and the same process is alive 3 s later.
healthy() {
  local pid
  wait_for 30 snap_is '.engine.running and .engine.networks_known' || fail "$1: the engine does not answer"
  pid=$(running) || fail "$1: InterMux is not running"
  sleep 3   # a crash just after the start counts too
  shot "$1"
  [ "$(running)" = "$pid" ] || fail "$1: InterMux died"
  if adb logcat -d -b crash | grep -E "FATAL EXCEPTION|Fatal signal|panic:"; then fail "$1: InterMux crashed"; fi
  wait_for 10 window_open || fail "$1: the window is not open"
  pass "$1"
}

adb wait-for-device
adb root > /dev/null; sleep 1; adb wait-for-device
[ "$(adb shell id -u | tr -d '\r')" = 0 ] || { echo "this test needs an emulator image with adb root"; exit 1; }
adb logcat -c || true
adb install -r "$apk"
adb install -r "$caller_apk"
adb shell appops set "$pkg" ACTIVATE_VPN allow

echo "== start"
for run in first-start second-start; do
  adb shell am start -W -n "$pkg/.ui.MainActivity" > /dev/null
  healthy "$run"
  [ "$run" = second-start ] || adb shell am force-stop "$pkg"
done

adb shell cmd uimode night yes > /dev/null
adb shell cmd uimode night | grep -i "night mode: yes" > /dev/null || fail "the emulator did not switch to dark mode"
adb shell settings put system accelerometer_rotation 0
adb shell settings put system user_rotation 1
rotated() { adb shell dumpsys window displays | sed -n 's/.*cur=\([0-9]*\)x\([0-9]*\).*/\1 \2/p' | awk 'NR == 1 {wide = $1 > $2} END {exit !wide}'; }
wait_for 15 rotated || fail "the emulator did not rotate"
healthy dark-landscape
adb shell settings put system user_rotation 0

echo "== route an app"
head -c "$size" /dev/zero > "$www/file"
python3 -m http.server "$port" --bind 127.0.0.1 --directory "$www" > "$out/server.txt" 2>&1 &
server=$!
# 10.0.2.2 is this machine as the emulator sees it, from Wi-Fi and from mobile data.
# The request comes from a fifo that stays open: nc on Android 10 drops data it has not read yet when
# both sides have closed the connection.
adb shell "cat > /data/local/tmp/get.sh; chmod 755 /data/local/tmp/get.sh" << 'S'
exec 3<>/data/local/tmp/request
printf 'GET %s HTTP/1.0\r\nHost: %s\r\n\r\n' "$3" "$1" >&3
timeout 20 nc "$1" "$2" <&3 | wc -c
S
adb shell "rm -f /data/local/tmp/request; mkfifo /data/local/tmp/request; chmod 666 /data/local/tmp/request"

app=
for p in com.android.chrome com.google.android.youtube com.google.android.apps.maps; do
  if adb shell pm list packages "$p" | tr -d '\r' | grep -x "package:$p" > /dev/null; then app=$p; break; fi
done
[ -n "$app" ] || fail "no app to route on this image"
uid=$(adb shell pm list packages -U "$app" | tr -d '\r' | sed -n "s/^package:$app uid:\([0-9]*\).*/\1/p" | head -n1)
echo "app $app, uid $uid"

# get <uid> [host port path]: bytes that a program running as this app receives. 3003 is Android's inet group.
get() { adb shell "su $1,$1,3003 sh /data/local/tmp/get.sh ${2:-10.0.2.2} ${3:-$port} ${4:-/file}" | tr -dc 0-9; }
# received <interface>: bytes that arrived there from the test server. The interface's own total also
# has the phone's background traffic, which can be megabytes. count_on adds the counting rule.
count_on() { adb shell iptables -w -I INPUT -i "$1" -p tcp --sport "$port" || fail "cannot count traffic on $1"; }
received() { adb shell iptables -w -L INPUT -v -n -x | tr -d '\r' | awk -v i="$1" -v p="spt:$port" '$0 ~ p {for (n = 1; n <= NF; n++) if ($n == i) print $2}'; }

# uses <what> <uid> <interface> <other interface>: one download, and the counters say where it went.
uses() {
  local a b got
  a=$(received "$3"); b=$(received "$4")
  got=$(get "$2")
  a=$(($(received "$3") - a)); b=$(($(received "$4") - b))
  echo "      $1: got ${got:-0} bytes, $3 +$a, $4 +$b"
  [ "${got:-0}" -ge "$size" ] || fail "$1: the download did not finish"
  { [ "$a" -ge "$size" ] && [ "$b" -lt 10000 ]; } || fail "$1"
  pass "$1"
}
# svc sometimes exits with a random code on Android 10 although it worked; each use waits for the effect.
switch() { adb shell svc "$1" "$2" || true; }
blocked() { [ "$(get "$1")" = 0 ]; }
answers() { [ "$(get "$1")" -ge "$size" ]; }
routed_to() { snap_is "[.bindings[] | select(.app == \"$app\" and .iface == \"$1\" and .status == \"routed\")] | length == 1"; }
waits() { snap_is "[.bindings[] | select(.app == \"$app\" and .status == \"waiting\")] | length == 1"; }
do_op() { local reply; reply=$(op "$1"); jq -e '.ok and ((.result | type) != "array" or all(.result[]; .ok))' <<< "$reply" > /dev/null || fail "$2: $reply"; }

switch wifi enable
switch data enable
wait_for 60 snap_is '[.interfaces[] | select(.state == "up" and (.kind == "wifi" or .kind == "mobile"))] | length == 2' ||
  fail "the emulator does not have both Wi-Fi and mobile data: $(snapshot | jq -c '.result.interfaces')"
wifi=$(snapshot | jq -r '.result.interfaces[] | select(.kind == "wifi") | .name')
mobile=$(snapshot | jq -r '.result.interfaces[] | select(.kind == "mobile") | .name')
echo "Wi-Fi $wifi, mobile data $mobile"
count_on "$wifi"
count_on "$mobile"

uses "before any route the app uses Wi-Fi" "$uid" "$wifi" "$mobile"
do_op "{\"op\":\"batch\",\"args\":{\"ops\":[{\"op\":\"adopt\",\"app\":\"$app\",\"name\":\"Test\",\"iface\":\"$mobile\"}]}}" "route the app"
wait_for 20 routed_to "$mobile" || fail "the route does not become active"
uses "the routed app uses mobile data" "$uid" "$mobile" "$wifi"
uses "an app without a route stays on Wi-Fi" 2000 "$wifi" "$mobile"
named() { [ "$(get "$uid" www.gstatic.com 80 /generate_204)" -gt 0 ]; }
wait_for 30 named || fail "names do not resolve for the routed app"
pass "names resolve for the routed app"
shot routed

do_op "{\"op\":\"move_app\",\"args\":{\"app\":\"$app\",\"iface\":\"$mobile\",\"to\":\"$wifi\",\"running_policy\":\"adopt\"}}" "move to Wi-Fi"
wait_for 20 routed_to "$wifi" || fail "the route did not move"
uses "after a move the app uses Wi-Fi" "$uid" "$wifi" "$mobile"
do_op "{\"op\":\"move_app\",\"args\":{\"app\":\"$app\",\"iface\":\"$wifi\",\"to\":\"$mobile\",\"running_policy\":\"adopt\"}}" "move back"
wait_for 20 routed_to "$mobile" || fail "the route did not move back"

switch data disable
wait_for 30 waits || fail "the route does not wait for mobile data"
blocked "$uid" || fail "LEAK: the app got through while its network was gone"
pass "a waiting app is blocked, nothing leaks"
uses "other apps are not affected" 2000 "$wifi" "$mobile"
switch data enable
wait_for 60 routed_to "$mobile" || fail "the route does not come back with mobile data"
wait_for 20 answers "$uid" || fail "the app has no connection after mobile data came back"
uses "the route comes back with its network" "$uid" "$mobile" "$wifi"

echo "== other apps and the launcher"
# ask <job> [id]: the ordinary app does its job, and its results go to $said.
said=
asked() { said=$(adb shell cat "/data/data/$caller/files/result" 2> /dev/null | tr -d '\r'); [[ "$said" == *done ]]; }
ask() {
  adb shell rm -f "/data/data/$caller/files/result"
  # The id may have a network's name in it, so it is quoted for the shell over there.
  # No -W: it could wait for the test app's own window, which another activity may cover.
  adb shell "am start -f 0x10008000 -n '$caller/.CallerActivity' --es job '$1' --es id '${2:-none}'" > /dev/null
  # To stderr, because has_shortcuts throws the listing away.
  wait_for 20 asked || fail "the test app did not finish '$1': $said" >&2
  echo "$said" | sed 's/^/      /'
}
# outcome <refused|sent> <attempts...>: how Android answered each of them.
outcome() {
  local want=$1 what; shift
  for what in "$@"; do [[ $'\n'"$said"$'\n' == *$'\n'"$what $want"$'\n'* ]] || wrong "'$what' should be $want"; done
}
vpn_on() { snap_is '.engine.vpn_active'; }
vpn_off() { snap_is '.engine.vpn_active | not'; }
in_front() { adb shell dumpsys activity activities | grep -E "(mResumedActivity|topResumedActivity)[:=].* $app/" > /dev/null; }

# The widget setup ends at once when there is no such widget. It is closed when it is not the
# resumed activity and has no window. The answer must also name a window, or it proves nothing.
setup=.widget.AppSwitchSetupActivity
setup_closed() {
  local windows
  windows=$(adb shell dumpsys window windows) || return 1
  [[ "$windows" == *"Window #"* ]] || return 1
  [ -z "$(resumed "$setup")" ] && [ -z "$(windows_of "$setup")" ]
}
# The events log says what became of each start. Android 10 and 14 write the same events, as am_ and wm_:
#   create_activity [user, token, ...]          its record was made; it may never run
#   on_create_called [..., class, ...]          its onCreate ran to the end (written by InterMux's process)
#   finish_activity, destroy_activity [user, token, ...]   it ended
setup_events() {
  local events
  events=$(adb logcat -d -b events) || return 1
  tr -d '\r' <<< "$events" | grep -E "[aw]m_(create_activity|on_create_called|finish_activity|destroy_activity): .*AppSwitchSetupActivity" || true
}
# setup_starts: the tokens of the starts so far.
setup_starts() {
  local events
  events=$(setup_events) || return 1
  sed -n 's/.*m_create_activity: \[[0-9]*,\([0-9]*\),.*/\1/p' <<< "$events" | tr '\n' ' '
}
# setup_ran <setup_starts before it>: a newer start ran and ended.
setup_ran() {
  local events
  events=$(setup_events) || return 1
  awk -v old=" $1 " '
    { token = $0; sub(/^[^[]*\[[0-9]*,/, "", token); sub(/,.*/, "", token) }
    /m_create_activity:/ { if (!index(old, " " token " ")) { made = token; ran = ended = 0 }; next }
    made == "" { next }
    /m_on_create_called:/ { ran = 1; next }
    token == made { ended = 1 }
    END { exit !(ran && ended) }' <<< "$events"
}
# What Android knows about it, for the log: where it still names it, and when it was made, ended and destroyed.
about_setup() {
  echo "      resumed: $(resumed "$setup" || echo no)"
  echo "      windows: $(windows_of "$setup" | tr '\n' ' ' | grep . || echo none)"
  echo "      still named by the list of activities:"
  adb shell dumpsys activity activities | tr -d '\r' | grep -F "$pkg/$setup" | sed 's/^ */        /' | cut -c1-200 || echo "        nowhere"
  echo "      events:"
  adb logcat -d -b events | tr -d '\r' | grep -E "[aw]m_(create|on_create|on_destroy|finish|destroy|pause|resume|set_resumed|add_to_stopping)" | grep AppSwitchSetupActivity |
    sed 's/^/        /' | cut -c1-200 || echo "        none"
}

# setup_ends <job of the test app>: it starts the widget setup once, which runs and closes by itself.
setup_ends() {
  local before starts
  before=$(running) || fail "$1: InterMux is not running"
  starts=$(setup_starts) || fail "$1: no events log"
  ask "$1"
  outcome sent "$1"
  wait_for 20 setup_ran "$starts" || wrong "$1: the widget setup did not run and end"
  wait_for 10 setup_closed || wrong "$1: the widget setup is open for a widget that is not there"
  about_setup
  [ "$(running)" = "$before" ] || wrong "$1: InterMux's process is not the same as before"
}

other_apps() {
  local before
  before=$(running)
  ask requests "$app"
  outcome refused turn-off open-through link move-sheet service-stop service-move reports
  outcome sent widget-app unreadable
  sleep 5
  [ "$(running)" = "$before" ] || wrong "InterMux's process is not the same after the requests"
  setup_ends widget-setup
  setup_ends widget-setup-unreadable
  adb shell cat "/data/data/$pkg/shared_prefs/widgets.xml" 2> /dev/null > "$out/widgets.xml" || true
  if grep 4242 "$out/widgets.xml" > /dev/null; then wrong "a widget that is not there has an app"; fi
  vpn_on || fail "the VPN is off after the requests"
  routed_to "$mobile" || fail "the route is not the same after the requests"
  uses "after the requests the routed app uses mobile data" "$uid" "$mobile" "$wifi"
}

# The same app as the launcher, the only app that may use shortcuts.
shortcut=
has_shortcuts() {
  ask shortcuts > /dev/null
  shortcut=$(sed -n "s/^shortcut \(open:$app:.*\)/\1/p" <<< "$said" | head -n1)
  [ -n "$shortcut" ] && [[ "$said" == *"shortcut turn_off"* ]] && [[ "$said" == *"shortcut route_app"* ]]
}
launcher() {
  adb shell cmd package set-home-activity --user 0 "$caller/.CallerActivity"
  adb shell cmd shortcut reset-all-throttling > /dev/null || true
  wait_for 40 has_shortcuts || fail "the launcher does not get InterMux's shortcuts: $said"
  ask pin "$shortcut"
  outcome sent pin
  # The app is on Wi-Fi and the VPN is off when the pinned shortcut is used.
  do_op "{\"op\":\"move_app\",\"args\":{\"app\":\"$app\",\"iface\":\"$mobile\",\"to\":\"$wifi\",\"running_policy\":\"adopt\"}}" "move to Wi-Fi again"
  wait_for 20 routed_to "$wifi" || fail "the route did not move to Wi-Fi"

  ask start turn_off
  outcome sent start
  wait_for 20 vpn_off || fail "the Turn off shortcut does not work"
  pass "a shortcut that turns the VPN off works from the launcher"

  ask turn-on
  outcome refused turn-on service-on
  outcome sent window
  wait_for 20 window_open || wrong "InterMux does not open for another app"
  sleep 5
  if vpn_off; then pass "the VPN stays off when an ordinary app sends requests"; else wrong "the VPN is on after the requests"; fi

  ask start "$shortcut"
  outcome sent start
  wait_for 30 routed_to "$mobile" || fail "the pinned shortcut does not route its app"
  wait_for 30 vpn_on || fail "the pinned shortcut does not start the VPN"
  wait_for 30 in_front || wrong "the pinned shortcut does not open its app"
  shot shortcut
  uses "a pinned shortcut routes its app and opens it" "$uid" "$mobile" "$wifi"
}

# The route may be on either network when a part before stopped early.
no_routes() {
  local iface
  for iface in $(snapshot | jq -r ".result.bindings[] | select(.app == \"$app\") | .iface"); do
    do_op "{\"op\":\"remove_route\",\"args\":{\"app\":\"$app\",\"iface\":\"$iface\"}}" "remove the route"
  done
  wait_for 20 snap_is '(.bindings | length == 0) and (.engine.vpn_active | not)' || fail "the VPN stays up without routes"
  wait_for 20 answers "$uid" || fail "the app has no connection after its route was removed"
  uses "a removed route puts the app back on Wi-Fi" "$uid" "$wifi" "$mobile"
}

part other_apps
part launcher
adb uninstall "$caller" > /dev/null || true
part no_routes

[ -n "$(running)" ] || wrong "InterMux died during the routing checks"
if adb logcat -d -b crash | grep -E "FATAL EXCEPTION|Fatal signal|panic:"; then wrong "InterMux crashed during the routing checks"; fi
adb logcat -d > "$out/logcat.txt"
[ "$wrongs" = 0 ] || { echo "Not all checks passed, see FAIL above."; exit 1; }
echo "All checks passed."

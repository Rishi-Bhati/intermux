#!/usr/bin/env bash
# Installs a debug APK on the connected emulator, starts InterMux and checks that it stays up.
#   scripts/e2e-android.sh <app-debug.apk>
# Screenshots and the log go to ./e2e-android-out. Use an emulator you can throw away.
set -euo pipefail

apk="${1:?usage: $0 <app-debug.apk>}"
pkg=io.github.rishibhati.intermux
out=e2e-android-out
mkdir -p "$out"
fail() { echo "FAIL  $*"; adb logcat -d > "$out/logcat.txt"; exit 1; }
shot() { adb exec-out screencap -p > "$out/$1.png"; }
crashed() { adb logcat -d -b crash | grep -E "FATAL EXCEPTION|Fatal signal|panic:" ; }

adb wait-for-device
adb logcat -c || true
adb install -r "$apk"
adb shell appops set "$pkg" ACTIVATE_VPN allow

for run in first second; do
  adb shell am start -W -n "$pkg/.ui.MainActivity"
  sleep 8
  shot "$run-start"
  adb shell pidof "$pkg" > /dev/null || fail "$run start: InterMux is not running"
  if crashed; then fail "$run start: InterMux crashed"; fi
  adb shell dumpsys activity activities | grep -q "$pkg/.ui.MainActivity" || fail "$run start: the window is not open"
  echo "PASS  $run start"
  adb shell am force-stop "$pkg"
  sleep 1
done

# Dark mode and a rotation rebuild the window.
adb shell am start -W -n "$pkg/.ui.MainActivity"
adb shell cmd uimode night yes || true
sleep 3
adb shell settings put system accelerometer_rotation 0
adb shell settings put system user_rotation 1
sleep 4
shot dark-landscape
adb shell pidof "$pkg" > /dev/null || fail "dark and rotated: InterMux is not running"
if crashed; then fail "dark and rotated: InterMux crashed"; fi
echo "PASS  dark mode and rotation"
adb logcat -d > "$out/logcat.txt"

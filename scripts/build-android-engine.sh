#!/usr/bin/env bash
# Builds the Go engine for Android with gomobile into android/app/libs/engine.aar.
#   scripts/build-android-engine.sh            debug: arm64 (phones) + x86_64 (emulator)
#   scripts/build-android-engine.sh --release  release: arm64 only
# Needs the Android toolchain environment (JDK, SDK, NDK, gomobile); by default it sources
# $INTERMUX_ANDROID_ENV, else the shared toolchain folder's env.sh.
set -euo pipefail

targets="android/arm64,android/amd64"
case "${1:-}" in
  --release) targets="android/arm64" ;;
  "") ;;
  *) echo "usage: $0 [--release]" >&2; exit 2 ;;
esac

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
default_aw=/mnt/data/Users/Open/tests/intermux-android
[ -d "$default_aw" ] || default_aw=/run/media/rishi/1452477D5247629A/Users/Open/tests/intermux-android
env_sh="${INTERMUX_ANDROID_ENV:-$default_aw/env.sh}"
if [ -f "$env_sh" ]; then
  # shellcheck disable=SC1090
  . "$env_sh"
fi
for tool in go gomobile gobind; do
  command -v "$tool" >/dev/null || { echo "$tool not found (source the Android toolchain env.sh)" >&2; exit 1; }
done
[ -n "${ANDROID_HOME:-}" ] || { echo "ANDROID_HOME is not set" >&2; exit 1; }
[ -d "${ANDROID_NDK_HOME:-}" ] || { echo "ANDROID_NDK_HOME is not set or missing" >&2; exit 1; }

# Keep the machine usable: few parallel jobs, low priority.
export GOFLAGS="${GOFLAGS:--p=4}"
export GOMAXPROCS="${GOMAXPROCS:-4}"

out="$repo/android/app/libs/engine.aar"
mkdir -p "$(dirname "$out")"
cd "$repo/windows/engine"
echo "gomobile bind -target=$targets -> $out"
nice -n 10 gomobile bind \
  -target="$targets" \
  -androidapi 29 \
  -trimpath \
  -ldflags="-s -w" \
  -o "$out" \
  ./mobile

echo
echo "engine.aar: $(du -h "$out" | cut -f1)"
unzip -lv "$out" 'jni/*' | awk '/libgojni.so/ {printf "  %-32s %8.2f MB  (%5.2f MB compressed)\n", $8, $1/1048576, $3/1048576}'

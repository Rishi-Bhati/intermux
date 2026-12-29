#!/usr/bin/env bash
# Builds the InterMux Android app.
#   scripts/build-android.sh             debug APK (arm64-v8a + x86_64, for the emulator)
#   scripts/build-android.sh --release   release APK (arm64-v8a only)
#   scripts/build-android.sh --no-engine skip the Go engine (the app then builds without engine.aar)
# The engine aar is built by scripts/build-android-engine.sh when that script exists.
# APKs and .sha256 files go to $AW/apk/<version>/. Build output stays out of the repo.
set -euo pipefail

verify_apk_engine_version() {
  local archive="$1"
  local expected="$2"
  python3 - "$archive" "$expected" <<'PY'
import re, sys, zipfile

archive, expected = sys.argv[1], sys.argv[2]
pat = re.compile(re.escape(expected.encode()) + rb"(?![0-9]|[.-][0-9A-Za-z])")
with zipfile.ZipFile(archive) as zf:
    libs = [n for n in zf.namelist() if n.endswith("/libgojni.so") or n == "libgojni.so"]
    if not libs:
        sys.exit(f"ERROR: {archive} contains no libgojni.so; expected engine version {expected}")
    for lib in libs:
        data = zf.read(lib)
        if not pat.search(data):
            found = sorted({
                m.group(0).decode("ascii", "replace")
                for m in re.finditer(re.escape(expected.encode()) + rb"(?:[0-9]|[.-][0-9A-Za-z._-]+)", data)
            })
            extra = f" (saw {', '.join(found)})" if found else ""
            sys.exit(f"ERROR: {archive}:{lib} does not match app version {expected}{extra}")
PY
}

main() {
  local root default_aw AW variant engine arg app_version build version out lower src name
  local -a gradle_args

  root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
  default_aw=/mnt/data/Users/Open/tests/intermux-android
  [ -d "$default_aw" ] || default_aw=/run/media/rishi/1452477D5247629A/Users/Open/tests/intermux-android
  AW="${INTERMUX_ANDROID_AW:-$default_aw}"

  variant=Debug
  engine=yes
  for arg in "$@"; do
    case "$arg" in
      --release) variant=Release ;;
      --no-engine) engine=no ;;
      -h|--help) sed -n '2,8p' "$0"; exit 0 ;;
      *) echo "unknown option: $arg" >&2; exit 2 ;;
    esac
  done

  # shellcheck disable=SC1091
  source "$AW/env.sh"

  app_version="$(sed -n 's/^version *= *"\(.*\)".*/\1/p' "$root/rust/intermux-ui/Cargo.toml" | head -n1)"
  [ -n "$app_version" ] || { echo "cannot read the version from rust/intermux-ui/Cargo.toml" >&2; exit 1; }

  if [ "$engine" = yes ] && [ -x "$root/scripts/build-android-engine.sh" ]; then
    nice -n 10 "$root/scripts/build-android-engine.sh"
  fi

  gradle_args=(--max-workers=2 "assemble$variant")
  if [ "$engine" = no ]; then gradle_args+=(-Pintermux.noEngine=true); fi
  (cd "$root/android" && nice -n 10 ./gradlew "${gradle_args[@]}")

  build="$(sed -n 's/^val androidBuild = \([0-9]*\).*/\1/p' "$root/android/app/build.gradle.kts" | head -n1)"
  [ -n "$build" ] || { echo "cannot read androidBuild from android/app/build.gradle.kts" >&2; exit 1; }
  version="$app_version+a$build"
  out="$AW/apk/$version"
  mkdir -p "$out"
  lower="$(echo "$variant" | tr '[:upper:]' '[:lower:]')"
  src="$root/android/app/build/outputs/apk/$lower/app-$lower.apk"
  [ -f "$src" ] || { echo "no APK at $src" >&2; exit 1; }

  if [ "$engine" = yes ]; then
    verify_apk_engine_version "$src" "$app_version"
  fi

  name="intermux-android-$version-$lower.apk"
  cp "$src" "$out/$name"
  (cd "$out" && sha256sum "$name" > "$name.sha256")
  echo "built $out/$name ($(stat -c %s "$out/$name") bytes)"
  cat "$out/$name.sha256"
}

if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  main "$@"
fi

#!/usr/bin/env bash
# Proves that the test helpers are in the debug APK only. Run after assembleDebug and assembleRelease.
#
#     android/screens/check-release.sh [android/app/build/outputs]
#
# Looks for the package `….debug` and its manifest entries. The debug APK must have them, so that a
# renamed helper cannot make this check pass by itself. For the release APK R8's list of the classes
# it kept (mapping.txt, with their real names) is searched too.
set -euo pipefail

out=${1:-android/app/build/outputs}
debug=$out/apk/debug/app-debug.apk
release=$out/apk/release/app-release.apk
mapping=$out/mapping/release/mapping.txt
helpers=(DebugOpReceiver WidgetStageActivity LayoutCheck DebugActivity)
aapt2=$(find "$ANDROID_HOME/build-tools" -name aapt2 | sort -V | tail -1)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
bad=0

for f in "$debug" "$release" "$mapping"; do
  [ -s "$f" ] || { echo "::error::$f is missing"; exit 1; }
done
for kind in debug release; do
  apk=${!kind}
  unzip -p "$apk" 'classes*.dex' > "$work/$kind.dex"
  "$aapt2" dump xmltree --file AndroidManifest.xml "$apk" > "$work/$kind.xml"
  grep -q MainActivity "$work/$kind.xml" || { echo "::error::cannot read the manifest of $apk"; exit 1; }
done

for name in "${helpers[@]}"; do
  if ! grep -aq "intermux/debug/$name;" "$work/debug.dex"; then
    echo "::error::$name is not in the debug APK: update the list in $0"; bad=1
  fi
  if grep -aq "intermux/debug/$name;" "$work/release.dex" || grep -q "$name" "$work/release.xml"; then
    echo "::error::$name is in the release APK"; bad=1
  fi
done
# Every class of the package, also one that is not in the list above. Kept classes start a line.
if grep -E '^io\.github\.rishibhati\.intermux\.debug\.' "$mapping"; then
  echo "::error::R8 kept test helpers in the release APK"; bad=1
fi
grep -q '^io\.github\.rishibhati\.intermux\.' "$mapping" || { echo "::error::$mapping lists no InterMux class"; bad=1; }
# The manifest: any component of the package, by its full name.
grep -q 'intermux\.debug\.' "$work/debug.xml" || { echo "::error::the debug manifest has no test helper"; bad=1; }
if grep 'intermux\.debug\.' "$work/release.xml"; then echo "::error::the release manifest has a test helper"; bad=1; fi
[ "$bad" = 0 ] || exit 1
echo "The release APK has none of the test helpers: ${helpers[*]}"

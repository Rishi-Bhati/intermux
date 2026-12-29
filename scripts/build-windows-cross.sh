#!/usr/bin/env bash
# Builds dist-windows/InterMux.exe on Linux: the Go engine cross-compiles on the host,
# and the Rust executable cross-compiles in Docker with mingw. The result is
# the same single file that scripts/build-windows.ps1 makes on Windows (but
# built with the GNU toolchain instead of MSVC).
#
#   scripts/build-windows-cross.sh [path/to/wintun-0.14.1.zip]
#
# Without an argument the Wintun zip is downloaded. Either way its SHA-256 and
# the DLL's SHA-256 are checked against the values pinned in fetch-wintun.ps1.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
out="$root/dist-windows"
work="$out/work"
mkdir -p "$work"

zip_sha=07c256185d6ee3652e09fa55c0b673e2624b565e02c4b9091c79ca7d2f24ef51
dll_sha=e5da8447dc2c320edc0fc52fa01885c103de8c118481f683643cacc3220dafce
jobs="${JOBS:-8}"

version="$(sed -n 's/^version *= *"\([^"]*\)".*/\1/p' "$root/rust/intermux-ui/Cargo.toml" | head -1)"
[ -n "$version" ] || { echo "no version in rust/intermux-ui/Cargo.toml" >&2; exit 1; }
echo "Building InterMux $version for Windows (x86_64)"

# 1. wintun.dll
zip="${1:-$work/wintun-0.14.1.zip}"
if [ ! -f "$zip" ]; then
    curl -sSfL -o "$zip" https://www.wintun.net/builds/wintun-0.14.1.zip
fi
echo "$zip_sha  $zip" | sha256sum -c --quiet -
tmp="$(mktemp -d)"
trap 'rm -rf "$tmp"' EXIT
python3 -I -c '
import re, sys, zipfile, os
zf = zipfile.ZipFile(sys.argv[1])
zf.extract("wintun/bin/amd64/wintun.dll", sys.argv[2])
lics = [n for n in sorted(zf.namelist()) if not n.endswith("/") and re.match(r"^(LICENSE|LICENCE|COPYING)([._-].*)?$", os.path.basename(n), re.I)]
if not lics:
    raise SystemExit("No licence file found in wintun-0.14.1.zip")
parts = [zf.read(n).decode("utf-8", errors="replace").replace("\r\n", "\n") for n in lics]
with open(os.path.join(sys.argv[2], "wintun-LICENSE.txt"), "w", encoding="utf-8") as fh:
    fh.write("\n\n".join(parts))
' "$zip" "$tmp"
cp "$tmp/wintun/bin/amd64/wintun.dll" "$work/wintun.dll"
cp "$tmp/wintun-LICENSE.txt" "$work/wintun-LICENSE.txt"
echo "$dll_sha  $work/wintun.dll" | sha256sum -c --quiet -

# 2. The engine.
(
    cd "$root/windows/engine"
    nice -n 10 env GOMAXPROCS="$jobs" go test -p "$jobs" ./...
    nice -n 10 env CGO_ENABLED=0 GOOS=windows GOARCH=amd64 GOMAXPROCS="$jobs" \
        go build -p "$jobs" -trimpath \
        -ldflags "-s -w -X github.com/Rishi-Bhati/intermux/windows/engine/internal/engine.Version=$version" \
        -o "$work/intermux-net.exe" ./cmd/intermux-net
)

# 3. The executable, carrying both files.
image=intermux-win-cross:1.100
if ! docker image inspect "$image" >/dev/null 2>&1; then
    docker build -t "$image" - <<'EOF'
FROM rust:1.100-bookworm
RUN apt-get update -qq && apt-get install -y -qq --no-install-recommends gcc-mingw-w64-x86-64 >/dev/null \
    && rm -rf /var/lib/apt/lists/* && rustup target add x86_64-pc-windows-gnu
EOF
fi
# 3. Third-party notices (cargo metadata from Docker volumes + Go engine + Wintun licence).
docker run --rm \
    -v "$root":/src \
    -v intermux-cargo:/usr/local/cargo/registry \
    -v intermux-cargo-git:/usr/local/cargo/git \
    -w /src/rust/intermux-ui "$image" \
    cargo metadata --offline --format-version 1 --filter-platform x86_64-pc-windows-gnu > "$work/meta-win.json"
python3 "$root/scripts/make-notices.py" \
    --platform windows \
    --repo "$root" \
    --cargo-meta "windows:rust-intermux-ui:$work/meta-win.json" \
    --go-dir "$root/windows/engine" \
    --wintun-license "$work/wintun-LICENSE.txt" \
    --out "$work/THIRD_PARTY_NOTICES.md" \
    --gzip-out "$work/THIRD_PARTY_NOTICES.md.gz"

# 4. The executable, carrying engine, wintun.dll, and compressed notices.
docker run --rm --cpus "$jobs" --memory 6g \
    -v "$root":/src \
    -v intermux-cargo:/usr/local/cargo/registry \
    -v intermux-cargo-git:/usr/local/cargo/git \
    -e INTERMUX_ENGINE_EXE=/src/dist-windows/work/intermux-net.exe \
    -e INTERMUX_ENGINE_VERSION="$version" \
    -e INTERMUX_WINTUN_DLL=/src/dist-windows/work/wintun.dll \
    -e INTERMUX_NOTICES_GZ=/src/dist-windows/work/THIRD_PARTY_NOTICES.md.gz \
    -e CARGO_TARGET_DIR=/src/dist-windows/work/target \
    -e HOST_UID="$(id -u)" -e HOST_GID="$(id -g)" \
    -w /src/rust/intermux-ui "$image" \
    bash -c 'nice -n 10 cargo build --release --locked -j '"$jobs"' --target x86_64-pc-windows-gnu; s=$?; chown -R "$HOST_UID:$HOST_GID" /src/dist-windows; exit $s'

cp "$work/target/x86_64-pc-windows-gnu/release/intermux-ui.exe" "$out/InterMux.exe"
sha256sum "$out/InterMux.exe"
echo "Built $out/InterMux.exe"

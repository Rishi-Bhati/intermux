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
# 3. Third-party notices (run inside Docker where the Rust cargo volumes live; mount host Go mod cache read-only).
go_modcache="$(go env GOMODCACHE)"
go_lic="$(go env GOROOT)/LICENSE"
[ -f "$go_lic" ] || go_lic="/usr/share/licenses/go/LICENSE"
(
    cd "$root/windows/engine"
    CGO_ENABLED=0 GOOS=windows GOARCH=amd64 go list -deps -f '{{if not .Standard}}{{if .Module}}{{.Module.Path}}|{{.Module.Version}}|{{.Module.Dir}}{{end}}{{end}}' ./cmd/intermux-net
) | sort -u | python3 -I -c '
import json, os, sys
modcache = sys.argv[1]
go_lic_in = sys.argv[2]
out = []
for line in sys.stdin:
    line = line.strip()
    if not line: continue
    mod, ver, d = line.split("|", 2)
    if not ver: continue
    cands = [f for f in sorted(os.listdir(d)) if f.upper().startswith(("LICENSE", "COPYING", "NOTICE", "PATENTS"))]
    if not cands:
        raise SystemExit(f"No licence file in Go module {mod} {ver} ({d})")
    rel = os.path.relpath(d, modcache)
    # Use first licence file for primary source; make-notices checks PATENTS if run directly
    txt = open(os.path.join(d, cands[0]), errors="replace").read()
    lic = "Apache-2.0 AND MIT AND BSD-3-Clause" if ("Some files carry" in txt and "Apache License" in txt) else (
        "Apache-2.0" if "Apache License" in txt else ("MIT" if "Permission is hereby granted" in txt else "BSD-3-Clause")
    )
    out.append({"name": mod, "version": ver, "licence": lic, "copyright": "", "licence_source": f"/gomodcache/{rel}/{cands[0]}"})
out.append({"name": "go (standard library & runtime)", "version": "bundled", "licence": "BSD-3-Clause", "copyright": "Copyright 2009 The Go Authors.", "licence_source": "/go-license"})
json.dump(out, open(sys.argv[3], "w"), indent=2)
' "$go_modcache" "$go_lic" "$work/go-deps.json"
docker run --rm --network none \
    -v "$root":/src:ro \
    -v "$work":/work \
    -v "$go_modcache":/gomodcache:ro \
    -v "$go_lic":/go-license:ro \
    -v intermux-cargo:/usr/local/cargo/registry:ro \
    -v intermux-cargo-git:/usr/local/cargo/git:ro \
    -w /src/rust/intermux-ui "$image" \
    sh -c 'cargo metadata --offline --format-version 1 --filter-platform x86_64-pc-windows-gnu > /tmp/meta-win.json && \
           python3 /src/scripts/make-notices.py \
             --platform windows \
             --repo /src \
             --cargo-meta windows:rust-intermux-ui:/tmp/meta-win.json \
             --go-deps-json /work/go-deps.json \
             --wintun-license /work/wintun-LICENSE.txt \
             --out /work/THIRD_PARTY_NOTICES.md \
             --gzip-out /work/THIRD_PARTY_NOTICES.md.gz'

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

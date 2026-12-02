#!/bin/sh
# Build the Rune desktop interface into a separate Cargo target and copy it into a Linux onedir bundle.
# Rune is the default interface. INTERMUX_BUILD_RUNE picks what happens when it can't be built:
#   unset or "auto"  build it; on failure warn and leave the bundle with the Tk interface
#   1                build it; a failure fails the build (release CI)
#   0                skip it; the bundle uses the Tk interface
set -eu

bundle=$1
target=$2
mode=${INTERMUX_BUILD_RUNE:-auto}

if [ "$mode" = 0 ]; then
    echo "build-ui: INTERMUX_BUILD_RUNE=0, skipping Rune; the bundle uses the Tk interface" >&2
    exit 0
fi
if [ ! -f rust/intermux-ui/Cargo.toml ]; then
    if [ "$mode" = 1 ]; then
        echo "build-ui: rust/intermux-ui is missing from this source tree" >&2
        exit 1
    fi
    echo "build-ui: this source tree has no rust/intermux-ui; the bundle uses the Tk interface" >&2
    exit 0
fi

if command -v rustup >/dev/null 2>&1 && rustup run 1.100.0 cargo --version >/dev/null 2>&1; then
    set -- rustup run 1.100.0 cargo
else
    set -- cargo
fi
if ! "$@" build --release --locked --manifest-path rust/intermux-ui/Cargo.toml --target-dir "$target"; then
    if [ "$mode" = 1 ]; then
        exit 1
    fi
    echo "build-ui: the Rune build failed (it needs Rust 1.100.0, pkg-config, Wayland and XKB development" \
        "libraries); the bundle uses the Tk interface" >&2
    exit 0
fi
install -m 0755 "$target/release/intermux-ui" "$bundle/intermux-ui"
for license in rust/intermux-ui/fonts/*-OFL.txt; do
    install -Dm644 "$license" "$bundle/licenses/${license##*/}"
done

#!/bin/sh
# Builds the Display app on the kiosk PC without installing anything on it: a Debian trixie
# container (podman) has the -dev packages and Rust, the repository is mounted into it.
# Run as the user that owns podman and the checkout (plutonium), no root:
#   sh display-app/build/build-on-kiosk.sh
# Result: ~/rppg/out/rppg-display (override the folder with RPPG_OUT=...). The first run
# downloads the base image, the packages and the crates, and compiles for 10 to 30 minutes on
# a small PC; later runs reuse the caches in ~/rppg/cache and only compile what changed.
# Install it with kiosk/README.md ("Installing the Display app").
set -eu

here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/../.." && pwd)
out=${RPPG_OUT:-$HOME/rppg/out}
cache=${RPPG_CACHE:-$HOME/rppg/cache}
image=rppg-display-build

command -v podman >/dev/null 2>&1 || {
    echo "podman is not installed (the Display build runs in a container)" >&2
    exit 1
}
[ -f "$repo/Cargo.toml" ] && [ -d "$repo/display-app" ] || {
    echo "$repo is not the project checkout (no Cargo.toml and display-app/)" >&2
    exit 1
}

mkdir -p "$out" "$cache/registry" "$cache/target"

# The signed build card (docs/PROTOCOL.md section 16) is made on the laptop and copied here; the
# build works without it, but the hub can then refuse the app.
[ -f "$repo/build-card/display-x86_64.json" ] || echo "note: no build-card/display-x86_64.json: the build will be unsigned" >&2

podman build -t "$image" -f "$here/Containerfile" "$here"

# --locked: build exactly the versions in Cargo.lock. The target folder and the crate registry
# live in the cache so a second build is incremental. The repository is mounted read-write
# because Tauri's build step writes display-app/gen and display-app/permissions.
podman run --rm \
    -v "$repo:/src" \
    -v "$cache/registry:/opt/cargo/registry" \
    -v "$cache/target:/cache/target" \
    -v "$out:/out" \
    -e CARGO_TARGET_DIR=/cache/target \
    "$image" \
    sh -c 'cargo build --release --locked -p rppg-display && install -m 755 /cache/target/release/rppg-display /out/rppg-display'

bin="$out/rppg-display"
echo
echo "built: $bin ($(du -h "$bin" | cut -f1))"
sha256sum "$bin"

# Every library the binary needs must exist on this machine (no apt here, so a missing one
# cannot be fixed): report any that does not.
if command -v ldd >/dev/null 2>&1; then
    missing=$(ldd "$bin" 2>&1 | grep 'not found' || true)
    if [ -n "$missing" ]; then
        echo "MISSING libraries on this machine:" >&2
        echo "$missing" >&2
        exit 1
    fi
    echo "all shared libraries are present on this machine"
fi

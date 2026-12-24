#!/bin/sh
# Builds the Linux packages (Debian 13, x86_64) in the Display app's build container:
# rppg-hub, rppg-display and rppg-management .deb files, with cargo-deb. Nothing is installed
# on the host. Run as a normal user with podman, from anywhere:  sh packaging/build-debs.sh
# Output: $RPPG_OUT (default ~/rppg/out/deb).
set -eu
here=$(cd "$(dirname "$0")" && pwd)
repo=$(cd "$here/.." && pwd)
out=${RPPG_OUT:-$HOME/rppg/out/deb}
cache=${RPPG_CACHE:-$HOME/rppg/cache}
image=rppg-display-build
mkdir -p "$out" "$cache/registry" "$cache/target" "$cache/hub-target" "$cache/bin"
# Signed build cards (docs/PROTOCOL.md section 16), made on the laptop with tools/stamp.mjs and
# copied into build-card/; the mounted repository carries them with release.json and build-info/.
for role in hub display management; do
    [ -f "$repo/build-card/$role-x86_64.json" ] || echo "note: no build-card/$role-x86_64.json: $role will be unsigned" >&2
done
podman build -t "$image" -f "$repo/display-app/build/Containerfile" "$repo/display-app/build"
# The workspace builds into target/ under the repo (cargo-deb reads target/release there), the
# hub into hub/target; both are kept in the cache between runs. cargo-deb is installed into the
# cache, inside the container only.
podman run --rm \
    -v "$repo:/src" \
    -v "$cache/registry:/opt/cargo/registry" \
    -v "$cache/target:/src/target" \
    -v "$cache/hub-target:/src/hub/target" \
    -v "$cache/bin:/cache/bin" \
    -v "$out:/out" \
    -e CARGO_INSTALL_ROOT=/cache \
    "$image" \
    sh -c 'set -e
      export PATH=/cache/bin:$PATH
      command -v cargo-deb >/dev/null || cargo install cargo-deb --locked
      cargo deb --locked -p rppg-display -o /out/
      cargo deb --locked -p rppg-management -o /out/
      cd hub && cargo deb --locked -o /out/'
ls -la "$out"

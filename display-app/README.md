# rPPG Display app

The **Display** service of the check-in system: the kiosk screen as a Tauri 2 app. It replaces
Chromium on the kiosk PC and reaches the hub only over **TLS pinned to the hub's certificate**, so
the Display no longer depends on sharing the hub's machine. Design and threat model:
`docs/SECURITY.md` (step 9), wire details: `docs/PROTOCOL.md` 15.8.1.

```text
window (full screen, no decorations, no pointer)
  |- app page (ui/): choose the hub, compare the fingerprint        <- may call the app's commands
  '- hub pages: /display-setup?hub=self (the code), then /kiosk     <- remote content, no Tauri access
            |  http/ws
            v
   127.0.0.1:<random port>  (proxy inside the app, client-core/)  ---- TLS, pinned ----> hub 8443
   loopback + secret cookie; keeps the display token itself       ---- TLS, pinned ----> broker 9443 (MQTT over wss)
```

## What the screen does

1. **Choose the hub.** Hubs found by mDNS (`_rppg._tcp.local.`) with name, address and id. The app
   also probes `https://127.0.0.1:8443`: a hub with that certificate is marked **This machine** and
   is reached through `127.0.0.1`, so the hub's loopback-only rule for the camera picture still
   holds. Controller (D-pad, A, B; the app adds the 8BitDo Ultimate 2C's D-pad mapping to
   `~/.config/libmanette/gamecontrollerdb`, see `src/pad.rs`), keyboard (arrows, Enter, Escape) or touch.
2. **Compare the fingerprint.** The first 8 hex characters are shown large (`f7ed 46fc`), all 64
   in groups. The person compares them with Management's Devices page (Hub) and chooses **They match**.
   The pin is stored in `hub.json`.
3. **Pair.** The hub's own setup page (`/display-setup?hub=self`, the list of hubs skipped) shows
   the 6-digit code; Management (Devices, Kiosk screen, Add a screen) approves it. The token arrives
   as the `rppg_display` cookie **at the proxy**, which writes it to `display-token` (mode 600)
   and adds it to every request; the pages never see it.
4. **Show the kiosk** (`/kiosk`), its MQTT through the proxy to the broker's TLS WebSocket.
5. **Back to setup:** held B for 5 s (or Start + Back), Management's "Return to setup".
   They navigate to the plain `/display-setup`; the window takes that over and shows the hub
   choice again. **Remove** in Management keeps the pinned hub and shows a new pairing code at
   once (`/display-setup?hub=self`).
6. **A different certificate** at the pinned address: full-screen warning, no way on; **A** returns
   to the hub choice (a technician re-pairs after a hub reinstall). A hub that does not answer: a
   page that retries every 5 s and can be left the same way.

## Data

Linux (under `~kiosk` on the kiosk PC): `~/.local/share/vn.hust.rppg.display/` holds `hub.json`
(name, address, fingerprint; no secret) and `display-token` (the token). Windows (development):
`%APPDATA%\vn.hust.rppg.display\`. `kiosk-mode reset-display` wipes it on the kiosk
(`kiosk/README.md`).

## Build

Needs Rust. On **Linux** it also needs the WebKitGTK development packages
(`libwebkit2gtk-4.1-dev`, `libjavascriptcoregtk-4.1-dev`, `libsoup-3.0-dev`, `librsvg2-dev`,
`libmanette-0.2-dev`). On the kiosk PC no `-dev` packages may be installed, so it is built in a
container instead:

```sh
sh display-app/build/build-on-kiosk.sh       # podman; result: ~/rppg/out/rppg-display
```

(`build/Containerfile`: Debian trixie with the -dev packages and Rust, the repository mounted at
`/src`.) A plain `cargo build --release -p rppg-display` is enough: no Tauri CLI, no bundling; the
pages in `ui/` are embedded by the default feature `custom-protocol`. Without that feature (the
CLI turns it on in `tauri build`) a plain cargo build would try to load a dev server.

On **Windows** the app compiles and its tests run, which is how it was checked here:

```powershell
cargo check -p rppg-display
cargo test -p rppg-display -p rppg-client-core
```

Run it in a normal window on a desktop (a pointer, 1024x768, no full screen):

```powershell
$env:RPPG_DISPLAY_WINDOWED = "1"; cargo run -p rppg-display
```

## Install on the kiosk

`kiosk/README.md`, "Installing the Display app": `install -m 755 ~/rppg/out/rppg-display
/opt/rppg-display/rppg-display`; `rppg-kiosk-session` starts it under `cage` with
`GDK_BACKEND=wayland` and `WEBKIT_DISABLE_DMABUF_RENDERER=1`, and falls back to Chromium while the
binary is missing.

## Notes

- The hub's pages run with no Tauri capability (`capabilities/ui.json` names only the app's own
  page, and every command checks that its caller is that page). The window may navigate only to its
  own page and to the proxy.
- `ui/nav.js` is a copy of `hub/web/display-nav.js` (controller logic); a test fails if they differ.
- The proxy accepts only loopback peers with `Host: 127.0.0.1:<port>` and a per-run secret cookie,
  set by a one-time start URL.
- The icon is the Management app's placeholder.
- Not verified on real hardware during development: WebKitGTK under `cage` (GPU, gamepad through
  libmanette), see "Check on the kiosk" in `kiosk/README.md`.

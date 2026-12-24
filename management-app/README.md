# rPPG Management app

A Windows desktop app (Tauri 2) for the **Management** service of the check-in system: the hub's
pages (`/live`, `/record`, `/devices`, `/settings`, `/diagnostics`) in a window whose connection to the hub is
**TLS pinned to the hub's certificate**. Nothing Management sends crosses the Wi-Fi in clear.
Design and threat model: `docs/SECURITY.md` (step 8), wire details: `docs/PROTOCOL.md` 15.9.

```text
webview ---- http/ws ----> 127.0.0.1:<random port>  (proxy inside the app)  ---- TLS, pinned ----> hub 8443 (pages, API, /picture)
 (no Tauri access)          loopback + secret cookie                           ---- TLS, pinned ----> broker 9443 (MQTT over wss)
```

## Build

Needs Rust (MSVC toolchain) and Node. WebView2 ships with Windows 11. The Tauri CLI is a local
dev dependency, so nothing is installed globally.

```powershell
cd management-app
npm install
npx tauri build          # NSIS installer
npx tauri dev            # debug run (a window opens; Ctrl+C to stop)
cargo test -p rppg-client-core    # the pinned-TLS code and its tests (shared, see below)
```

This crate is part of the Cargo workspace at the repository root (`Cargo.toml`: `client-core`,
`management-app/src-tauri`, `display-app`), so `target/` and `Cargo.lock` are in the repository root.
The pin, proxy, rewrite, mDNS and stored-choice code lives in `client-core/`, shared with the
Display app (`display-app/`); this app only adds the windows, the menu and its commands.

The installer is `../target/release/bundle/nsis/rPPG Management_0.1.0_x64-setup.exe`
(per-user install, no administrator rights). The bundler downloads NSIS the first time. The
installer is not code-signed, so Windows SmartScreen asks for confirmation.

The icon is drawn by `tools/make_icon.py` (Pillow):
`uv run --project C:\Users\DELL\envs\docs python tools/make_icon.py`.

## First run

1. Start the app. The hub picker lists hubs found by mDNS (`_rppg._tcp.local.`); or type
   `address:port` (default port 8443).
2. Choose the hub. The app connects to its TLS port and shows the certificate's fingerprint as
   `f7ed 46fc`, in groups, and in full.
3. **Compare** it with the fingerprint on the kiosk screen's Display setup page (or the hub's
   console log, "hub id"). Equal: press "They match". Different: Back. If a hub's announced id does
   not match its certificate the app refuses it.
4. The app stores `{name, host, port, fingerprint}` in `%APPDATA%\vn.hust.rppg.management\hub.json`
   and opens the Live page; log in with the Management user name and password.

From then on a different certificate at that address is refused with a full-screen warning and no
"continue anyway". If the hub's identity was reset on purpose (its `tls` folder deleted), use
Hub, Change hub and compare the new fingerprint.

## Menu

| Item | What |
| --- | --- |
| Hub, Change hub | the picker again; the new choice replaces the pin and clears the window's cookies |
| Hub, Reload | reloads the current page (also restores the local session cookie) |
| Hub, Open in browser (unencrypted) | the hub's `http://<host>:8080` in the default browser, after a warning |
| Help, About | app version, hub, pinned fingerprint |

The window title is "rPPG Management - <hub name>".

## Notes

- The broker needs its TLS WebSocket listener (port 9443, `kiosk/mosquitto/`). Until that is
  deployed on the kiosk the pages load and log in, but the live data connection fails.
- The hub's pages run in a window with no Tauri capability (`src-tauri/capabilities/ui.json` names
  only the app's own `ui-*` windows). The window cannot navigate away from the local proxy.
- The proxy accepts only loopback connections with `Host: 127.0.0.1:<port>` and a per-run secret
  cookie; the cookie is set by a one-time start URL.
- The pin is a file in the user's profile; it holds no secret.

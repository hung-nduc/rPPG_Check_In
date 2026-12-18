# Heart Dashboard

> **Replaced (2026-12-13)** by a native Rust + Slint version with the same tabs and MQTT
> topics: `D:\coding-projects\home-server\heart\dashboard` (install with
> `heart\dashboard\install.ps1`). This Tauri version is kept for reference.

Desktop app (Tauri 2, TypeScript) for the camera heart rate (rPPG) on the home server
`plutoniumhost`. It talks to the server over **MQTT**: the server's Mosquitto broker, over
WebSocket, reachable only on the tailnet.

```text
phone camera ─► home-vision (rPPG) ─► home-heart-mqtt ─► Mosquitto ─► wss :9001 ─► this app
                                            ▲                                        │
                                            └──── home/heart/cmd (start / stop) ─────┘
```

## What it shows and does

- Live heart rate, a heart beating at that rate, signal quality (SNR: good ≥ 3 dB, fair ≥ 0 dB), seconds of signal, region weights (forehead, cheeks).
- Pulse wave (last seconds) and a 5-minute trend with the alert range shaded.
- **Start**, **Start + server log** (the server writes `~/heart/*.csv`) and **Stop**. These turn the kiosk's **heart station** screen on and off (`home saver heart`), so private mode still blocks the camera. The station can also be started on the server with `home heart on` or the controller's Select button, and the dashboard sees it either way.
- While open, the app sends a heartbeat (`home/heart/dashboard`, every 5 s), so the heart station shows "Heart Dashboard connected".
- **Record here:** saves readings to `Documents\heart-dashboard\heart-<time>.csv` with the server time, arrival time and delay, for comparing with a pulse oximeter.
- Alert (Windows notification) when the rate stays outside a range (default below 50 or above 120 bpm for 10 s).
- Network figures for the course project: delay (arrival minus the reading's server time), median delay, messages and bytes per second.
- Status chips: broker, bridge (`home/heart/bridge`), camera, private mode, server log.

**Debug / Config tab:**

- Algorithm: method (POS, CHROM, green channel), regions (all, forehead, cheeks), fusion (SNR-weighted or equal), window (6-12 s) and the skin mask. **Apply** saves them on the server (`~/.config/phone-camera/heart.json`); home-vision restarts the measurement with them within a second. It shows what the server has and what the last reading was measured with.
- Camera: stream on or off, resolution, frame rate, facing, flash, phone battery and temperature. **Flash on/off** runs `home flash` (it restarts the stream, so only while the camera runs).
- Regions: each region's share of the fused pulse, face found, signal collected, SNR.
- Last messages: the raw payload of each topic.

## MQTT topics

| Topic | Direction | Payload |
| --- | --- | --- |
| `home/heart/reading` | server → app, 2/s | `{t, face, seconds, bpm, snr, wave, weights}` (`bpm` is `null` while too weak) |
| `home/heart/state` | server → app, retained | `{on, log, private, camera}` |
| `home/heart/bridge` | server → app, retained | `online` / `offline` (last will) |
| `home/heart/camera` | server → app, retained | `{facing, flash, width, height, fps, battery}`, `{}` when off |
| `home/heart/settings` | server → app, retained | `{settings, options}` |
| `home/heart/cmd` | app → server | `{"action": "start", "log": false}`, `{"action": "stop"}`, `{"action": "flash", "on": true}`, `{"action": "settings", "settings": {...}}` |
| `home/heart/result` | server → app | `{command, ok, text}` |

Server side: `heartmqtt.py`, `containers/mosquitto.container` and the docs in the `home-server` repo (`docs/server.md`, "Heart rate on MQTT").

## Settings

⚙ in the top right: broker URL (default `wss://plutoniumhost.example.ts.net:9001`) and the alert range. When the laptop is on another tailnet, tunnel instead and use `ws://127.0.0.1:19001`:

```powershell
ssh -N -p <ssh-port> -L 19001:127.0.0.1:9001 <user>@<kiosk-ip>
```

## Develop

```powershell
npm install
npm test            # vitest: quality, hints, alerts, CSV, traffic
npm run tauri dev   # app with hot reload
npm run tauri build # installer: src-tauri\target\release\bundle\nsis\
```

`npm run dev` alone opens the page in a browser (recordings download instead of saving, no notifications).

# Setup

Addresses, where passwords live, and facts confirmed so far. Passwords themselves never go in
this file: they live in KeePassXC.

## Confirmed facts

| Item | Value | Source, date |
| --- | --- | --- |
| Hub CPU | Intel Core i5-7200U, 2 cores / 4 threads | home-server `docs/hardware.md`, 2026-12-09 |
| Hub network port | 100 Mbit/s (onboard RTL810xE, Fast Ethernet); hEX S ports are gigabit | same |
| Hub address | `192.168.88.253` (static lease on the hEX), user `plutonium` | home-server `docs/network.md` |
| Network path | FPT router `192.168.1.1` (Wi-Fi, internet) → hEX S `ether1` (WAN, NAT) → bridge `192.168.88.0/24` → hub | same |
| Hub time sync | systemd-timesyncd today; chrony would replace it | home-server `docs/server.md` |
| Hub MQTT today | Mosquitto in a Podman container, anonymous, 1883 and 9001 on 127.0.0.1, tailnet only | home-server `mosquitto/mosquitto.conf` |
| Phone | Galaxy S23 SM-S911U, Android 14 (API 34), serial: see `adb devices` | adb, 2026-12-18 |
| Laptop build tools | Android Studio 2026.2.3 with JDK 25.0.4; SDK in `%LOCALAPPDATA%\Android\Sdk` (platform 37, build-tools 36.0.0, adb 37.0.3); Rust 1.100; uv | 2026-12-18 |
| Phone app build | AGP 9.5.3, Gradle 9.9.4 (wrapper), built-in Kotlin, minSdk 29 | `phone/` |

Still open: which Wi-Fi the phone joins for the experiment (the FPT Wi-Fi reaches the hub only
through the hEX's NAT and has internet, so it is not the closed LAN of the scope); the Galaxy
Fit 3 export format; the report and talk dates.

## Addresses (fill in)

| Device | Address | MQTT user |
| --- | --- | --- |
| Hub | 192.168.88.253 | `hub` |
| Laptop | | `laptop` |
| Phone | | `phone` |
| ESP32 | | `esp32` |

## Hub and router steps waiting for approval

Nothing below has been done. Each changes the hub or the router, so Hung decides when and how.

1. **Mosquitto for the project.** The running Mosquitto is a container for the home dashboard
   (anonymous, localhost and tailnet only). The plan needs a broker the phone, ESP32 and laptop
   reach on the LAN, with one password per device. Options: a second listener in the existing
   container with a password file, or the plan's Debian `mosquitto` package on other ports.
2. **chrony** as the LAN time server (`allow 192.168.88.0/24`, `local stratum 8`). Installing it
   removes systemd-timesyncd.
3. **hEX S:** backup (`/export file=before-rppg`), static leases, a FastTrack exception for the
   phone, a disabled test queue (development plan, "One-time setup").
4. **Phone network:** decide between the FPT Wi-Fi with a port forward on the hEX (traffic
   crosses the hEX CPU, so queues work) and an access point on a hEX LAN port (closed network,
   but bridged traffic may skip the queues).
5. **Hub program:** copy the `rppg-hub` binary or build it on the hub, run it as a user service,
   data in `/srv/rppg`.

## Running on the laptop

Everything below runs on the laptop only; nothing touches the kiosk or the router.

```powershell
# 1. a throwaway broker (TCP 1883, WebSocket 9001), standing in for the kiosk's Mosquitto
cd hub; cargo run --release --example dev_broker
# 2. the hub (another terminal); without a broker add --no-mqtt
cd hub; cargo run --release -- --listen 127.0.0.1:8080
# 3a. a fake phone: synthetic face at a set rate, or --source 0 for the webcam
cd analysis; uv run python tools/fake_phone.py --synthetic --bpm 72 --seconds 60
# 3b. or the S23 over USB: forward the ports, open the app, host 127.0.0.1, Connect
adb reverse tcp:8080 tcp:8080; adb reverse tcp:1883 tcp:1883
```

Management pages ask for a login, also on this machine. The first start prints the password
once on the console (user `admin`); to set or reset it stop the hub and run
`cargo run --release -- --set-admin admin` (it reads the new password from standard input,
twice). The kiosk page needs no login but a paired display: the first time you open
<http://127.0.0.1:8080/kiosk> in a browser on this machine you land on `/display-setup`; choose
"This machine" (arrow keys and Enter, or a game controller, or a click), then type the code it
shows into Management, System, Displays, Add a display, and approve (PROTOCOL 15.8). Your
Management session also opens `/kiosk` directly.

Pages: <http://127.0.0.1:8080/kiosk> and <http://127.0.0.1:8080/admin> (sessions, settings,
live charts), <http://127.0.0.1:8080/signal> and <http://127.0.0.1:8080/system>
(diagnostics; `/diagnostics` still works).

### Over the Wi-Fi AP (hub still on the laptop)

The same three programs, but the phone reaches the laptop over Wi-Fi instead of `adb reverse`.
Nothing here changes the kiosk or the hEX.

1. Join the laptop and the phone to the AP. Set that network to **Private** in Windows
   (Settings, Network, the AP's properties), then note the laptop's address on it:
   `ipconfig` (the Wi-Fi adapter's IPv4 address, below called `<laptop>`).
2. Let the phone in through the Windows firewall, private networks only. This changes a laptop
   setting, so run it yourself in an administrator PowerShell:
   `New-NetFirewallRule -DisplayName "rPPG hub (AP)" -Direction Inbound -Protocol TCP -LocalPort 8080,1883,9001 -Profile Private -Action Allow`
   (remove it later with `Remove-NetFirewallRule -DisplayName "rPPG hub (AP)"`).
3. Start the broker for the network and the hub on every address:
   `cd hub; cargo run --release --example dev_broker -- --lan` and
   `cd hub; cargo run --release -- --listen 0.0.0.0:8080`.
4. On the phone: hub address `<laptop>` in the app, then Connect. `adb reverse` is not needed;
   adb over Wi-Fi still works for installs and logs.
5. Check from the phone's browser: `http://<laptop>:8080/health` answers `ok`; the Session page
   on the laptop shows the phone's health within a few seconds.
6. Expected: `/kiosk` opened on the laptop, once the laptop's browser is paired as a display (or
   while you are logged in to Management), shows the camera picture (it counts as the kiosk
   while the hub runs there). The same page opened from any other device shows only the face points,
   unless the preview on the System page is on (PROTOCOL section 11).

The clocks need nothing extra: the time pings measure the phone-to-laptop offset over Wi-Fi as
they did over USB (PROTOCOL section 5).

Use the SDK's adb (`%LOCALAPPDATA%\Android\Sdk\platform-tools\adb.exe`): the scrcpy one first
on PATH is older.

After a session:

```powershell
# replay a master at other settings: one CSV per setting in data\results\replay
cd hub; cargo run --release --bin replay -- data\sessions\<name> --settings base,q70,q50,l2,l3,fps15
# the Python reference with the finger sensor's error per condition
cd analysis; uv run python -m rppg_ref ..\hub\data\sessions\<name>
# both take --track and --agree (optional steps, off by default; docs/SIGNAL.md)
# after recording your own master: golden files for the Rust tests
cd analysis; uv run python scripts/00_golden.py --session ..\hub\data\sessions\<name>
```

With the real broker: set `RPPG_MQTT_PASSWORD` in the environment and pass `--mqtt-host`.

## NPU test (bonus, phone)

Face landmarks on the S23's Hexagon NPU (HTP), as a third detector next to MediaPipe's GPU and
CPU ones. The GPU MediaPipe path stays the default and is untouched.

- **Licence.** `com.qualcomm.qti:qnn-litert-delegate:2.53.0` and `com.qualcomm.qti:qnn-runtime:2.53.0`
  (QAIRT 2.53.0) are under the Qualcomm AI Hub Model License; the project owner accepted it for
  these two libraries only (comment in `phone/app/build.gradle.kts`). LiteRT 1.4.2
  (`com.google.ai.edge.litert:litert`, `litert-gpu`) is Apache-2.0. The models are Qualcomm's
  `MediaPipe-Face-Detection` TFLite release v0.69.0 (Apache-2.0, Hugging Face
  `qualcomm/MediaPipe-Face-Detection`), float and w8a8.
- **Build.** The normal build: `cd phone; ./gradlew assembleDebug` (JAVA_HOME = Android Studio's
  `jbr`). The first build downloads the two model zips into `phone/app/models-cache/` (git-ignored)
  and packs them as assets `qnn/float/` and `qnn/w8a8/`. The APK is about 150 MB because of the
  QNN libraries (arm64 only; they are extracted at install time, which the delegate needs).
- **Models.** Detector: input `[1,256,256,3]` RGB, 0..1 (float32; uint8 for w8a8); outputs boxes
  `[1,512,16]` and `[1,384,16]`, scores `[1,512,1]` and `[1,384,1]` (896 anchors; logits).
  Landmark: input `[1,192,192,3]`, outputs score `[1]` and landmarks `[1,468,3]` (x, y as 0..1 of
  the crop; the w8a8 outputs are uint8 with scale and zero point, which the app dequantises).
- **Use.** The config field `detector` (`rppg/ctrl/config`) takes `"gpu"`, `"cpu"` (MediaPipe),
  `"npu"`, `"npu-w8a8"` (Qualcomm models on the NPU), `"qnn-gpu"`, `"qnn-cpu"` (same models on
  LiteRT GPU or XNNPACK). For a quick look without the hub:
  `adb shell am start -n rppg.checkin/.MainActivity --es detector npu`. If a detector cannot
  start the app logs a warning and runs MediaPipe-GPU.
- **Benchmark.** Camera permission must already be granted. Point the phone at the scene (or pass
  `--es image <path of a face photo readable by the app>` to use one still instead of the camera),
  then, with the SDK adb:

  ```powershell
  $adb = "$env:LOCALAPPDATA\Android\Sdk\platform-tools\adb.exe"
  & $adb shell am force-stop rppg.checkin
  & $adb shell am start -n rppg.checkin/.MainActivity --es bench 1
  & $adb logcat -s rppg.bench          # progress; about 90 s, 8 backends
  & $adb pull /storage/emulated/0/Android/data/rppg.checkin/files/bench.csv
  ```

  It grabs 60 camera frames, then for each backend runs 30 warm-up and 300 timed passes over
  them: ms per frame for the detector and the landmark model separately (whole stage, and the
  interpreter alone), the mean battery current (`BATTERY_PROPERTY_CURRENT_NOW`, every 100 ms),
  and the mean pixel distance of its 30 region points from MediaPipe-GPU's. The Qualcomm
  backends run the landmark model on a fixed centre crop when no face is found, so their times
  are real without a face; MediaPipe then runs its face detector only, so its rows are not
  comparable until a face is in view. The distance is only meaningful with a face in view.
  The battery current over USB is near zero (the charger carries the load): unplug the phone
  (adb over Wi-Fi) for energy figures.

## Phone-only heart rate (test mode, proposed)

The phone computes the three region colour averages on every frame (whatever the level), runs
the signal chain of `docs/SIGNAL.md` in Kotlin and publishes its own heart rate on
`rppg/phone/hr`, while still sending frames to the hub, so both come from the same video.

- **Turn on.** Publish `{"phone_hr": true}` in `rppg/ctrl/config` (together with the other
  fields; `algo` `"pos"` or `"chrom"` applies to the phone too). The status line then shows the
  phone's own bpm and quality; `rppg/phone/health` carries `phone_hr` and `current_ua`.
  `{"cmd":"start"}` on `rppg/ctrl/session` restarts the phone's chain so its windows line up with
  the hub's.
- **Recorded.** While a session is open the hub writes `phone_hr.csv` in the session folder
  (`t_ms,bpm,quality,snr_db,algo,cpu_ms,means_ms,raw`).
- **Compare.** `cd analysis; uv run python scripts/30_phone_vs_hub.py <session folder>` matches
  phone and hub windows within 500 ms (hub results from `rppg.sqlite` in the data root) and prints
  the number of matches, the mean and maximum bpm difference, the share of equal quality labels
  and the phone's mean `cpu_ms`.
- **GPU/NPU button.** The top bar has a GPU/NPU button for the face-point detector (same as the
  config's `detector`); the choice is remembered, and a later `detector` in the config overrides
  it. If the NPU cannot start the app falls back to GPU, shows GPU and logs why.

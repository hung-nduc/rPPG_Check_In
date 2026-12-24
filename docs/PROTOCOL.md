# Protocol, version 1 (DRAFT, not frozen)

The contract between the phone app (Kotlin), the hub (Rust), the fake phone and the
reference chain (Python) and the admin and kiosk pages (JavaScript). Every side follows this
file; nothing else defines the format.

**Status:** draft written 2026-12-18 for Hung to review. It becomes v1 when Hung has read every
field and marked it frozen here. After the freeze, any change bumps `version` and is made on
the phone, hub and Python sides on the same day. Points marked **(proposed)** go beyond the
development plan's table and need an explicit yes or no.

## 1. Links

| Link | Address | Carries |
| --- | --- | --- |
| Frames | `ws://<hub>:8080/ingest` (USB baseline: `adb reverse tcp:8080 tcp:8080`, then `ws://127.0.0.1:8080/ingest`) | Binary frame messages, phone to hub; text time pings both ways |
| MQTT | `<hub>:1883` (MQTT 3.1.1), browsers on `ws://<hub>:9001` | Commands, results, health, finger sensor, status, logs |
| Web | `http://<hub>:8080/` | Kiosk page `/kiosk`; Management pages `/live`, `/record`, `/devices`, `/settings`, `/diagnostics`, session downloads |
| Secure port | `https://<hub>:8443/` and `wss://<hub>:8443/` **(proposed)** | The same routes over TLS with the hub's own certificate, pinned by the phone at pairing and by the Management app (section 15); `/api/pair` only here |
| Discovery | mDNS `_rppg._tcp.local.` **(proposed)** | The hub announces itself; section 15 |
| Camera picture | `ws://<hub>:8080/picture` **(proposed)** | Hub to web pages only: the kiosk's camera zone and the laptop preview, under the rule of section 11 |

One phone connects to `/ingest` at a time. A second connection replaces the first and the hub
logs it.

## 2. Conventions

- Binary numbers are **little-endian**. Integers are unsigned unless the type says `i`.
- Times in frame messages and time pings: **nanoseconds since 1970-01-01 UTC**, `i64`, on the
  clock of the device that wrote them.
- Times in MQTT payloads: **milliseconds since 1970** as a JSON integer (`t`), on the clock of
  the device that publishes. Milliseconds fit exactly in a JavaScript number; nanoseconds do
  not.
- Image coordinates: pixels in the **full upright frame** (the image the way a person looks at
  it, after any rotation, never mirrored), origin top left, x to the right, y down.
- Text is UTF-8 JSON with no comments.

## 3. Frame message

One binary WebSocket message per camera frame. `n` is `n_points`.

| Offset | Field | Type | Meaning |
| --- | --- | --- | --- |
| 0 | magic | 2 bytes `"RP"` (0x52 0x50) | Rejects anything that is not a frame |
| 2 | version | u8 | 1 |
| 3 | level | u8 | 1, 2 or 3 (section 4) |
| 4 | seq | u32 | Frame counter, +1 per camera frame the phone handled, also for frames with no face; starts at 0 when the app connects; a gap means a lost frame |
| 8 | t0_capture_ns | i64 | Capture time on the phone wall clock (section 5) |
| 16 | t1_points_ns | i64 | Face points finished, phone wall clock |
| 24 | t2_send_ns | i64 | Message handed to the WebSocket, phone wall clock |
| 32 | width | u16 | Width of the full upright frame |
| 34 | height | u16 | Height of the full upright frame |
| 36 | jpeg_quality | u8 | 1–100 for L1 and L2; 0 for L3 |
| 37 | flags | u8 | Bit 0: face found. Bit 1: exposure and white balance locked. Other bits 0 |
| 38 | n_points | u16 | Number of points that follow: 30 (section 6) at every level with a face; 0 with no face |
| 40 | points | n × (u16 x, u16 y) | Region outline points, in the order of section 6 |
| 40 + 4n | crop_x | u16 | Left edge of the crop in the full frame (L2); 0 otherwise |
| 42 + 4n | crop_y | u16 | Top edge of the crop in the full frame (L2); 0 otherwise |
| 44 + 4n | payload | rest of the message | Section 4; empty when there is no face |

The header before the points is 40 bytes. A message is rejected and counted as a parse error
if it is shorter than 44 + 4n bytes, if magic or version are wrong, or if level is not 1–3.

With no face (flag bit 0 clear), the message is still sent, with `n_points` 0 and an empty
payload, so the hub sees the frame rate and can tell "no face" from "frame lost".

## 4. Levels and payloads

| Level | Payload | Points |
| --- | --- | --- |
| L1, full frame | One baseline JPEG of the full upright frame, `width` × `height`, at `jpeg_quality` | 30 |
| L2, skin crop | One baseline JPEG of the rectangle around all 30 points, plus a margin of 8 pixels, clipped to the frame; corner at `crop_x`, `crop_y`; its size is read from the JPEG | 30, still in full-frame coordinates |
| L3, colour averages | 48 bytes: for each region in section 6 order, mean R, mean G, mean B as `f32` (0–255 scale) and the number of pixels averaged as `u32` | 30 |

L3 averages are taken over the pixels inside each region polygon that pass the skin mask of
section 7, from the uncompressed camera frame. A region with no pixels gives three zeros and a
count of 0.

## 5. Clocks

**Capture time.** The camera stamps frames on the phone's time-since-boot clock. The phone
converts each frame once:

```text
t0_capture_ns = wall_now_ns − (boot_now_ns − frame_stamp_ns)
```

where `wall_now_ns` and `boot_now_ns` are read together, just before the conversion.

**Time ping.** Every 5 s the phone sends a text message on the frame connection; the hub
answers at once:

```json
{"type":"ping","t_phone_send":1766059200000000000,"offset_ns":-12300000,"rtt_ns":8400000}
{"type":"pong","t_phone_send":1766059200000000000,"t_hub_recv":1766059200004000000,"t_hub_send":1766059200004100000}
```

`offset_ns` and `rtt_ns` in the ping are the phone's current best estimate (below), or absent
until the first pong has come back.

All four times are `i64` nanoseconds (JSON integers; Kotlin, Rust and Python read them
exactly). With `t_phone_recv` the phone's wall time when the pong arrives:

```text
offset_ns     = ((t_hub_recv − t_phone_send) + (t_hub_send − t_phone_recv)) / 2
round_trip_ns = (t_phone_recv − t_phone_send) − (t_hub_send − t_hub_recv)
hub time      = phone time + offset_ns
```

The phone keeps the estimate with the shortest round trip in the last 60 s, sends it in each
ping and publishes it in `rppg/phone/health`. The hub cannot compute the offset alone (it
never sees `t_phone_recv`), so it takes the latest `offset_ns` from the pings and stores, for
every frame, both the phone's `t0` and `t0 + offset_ns`. Until the first estimate arrives it
uses 0 and marks the frames as uncorrected.

The hub is the time server for the ESP32 (SNTP) and the laptop.

## 6. Face regions

The 30 points are three outlines of 10 MediaPipe face mesh points each, always in this order:
forehead, then the person's right cheek, then the person's left cheek. The list below is
copied from [`regions.json`](regions.json), which the phone, hub and Python read so the
regions match on every side. Point numbers are MediaPipe Face Landmarker indices (478-point
mesh).

| Region | Points, in outline order |
| --- | --- |
| forehead | 109, 10, 338, 297, 299, 337, 151, 108, 69, 67 |
| cheek_right (left side of the image) | 117, 118, 119, 100, 142, 203, 206, 207, 187, 123 |
| cheek_left (right side of the image) | 346, 347, 348, 329, 371, 423, 426, 427, 411, 352 |

The forehead outline runs from just below the hairline (points 109, 10, 338) down to a line
about one eyebrow height above the brows (69, 108, 151, 337, 299), so the brows stay out. Each
cheek runs from just below the lower eyelid to above the mouth corner, between the side of the
nose and the side of the face. Checked against MediaPipe's canonical face model on 2026-12-18.

Source and check (2026-12-18). Haugg, Elgendi and Menon 2022 ("Effectiveness of remote PPG
construction methods: a preliminary analysis", Bioengineering 9(10):485,
[doi:10.3390/bioengineering9100485](https://doi.org/10.3390/bioengineering9100485)) build
the same three regions from MediaPipe face mesh points: forehead 107, 66, 69, 109, 10, 338,
299, 296, 336, 9; cheeks 118, 119, 100, 126, 209, 49, 129, 203, 205, 50 and 347, 348, 329,
355, 429, 279, 358, 423, 425, 280. On MediaPipe's canonical face model, 77 % of our forehead
lies inside theirs; theirs reaches about 1 cm lower, to the eyebrows. Our cheeks are about
twice their area and sit about 1.1 cm further out, away from the side of the nose. Both
differences are deliberate: eyebrows are hair and move when talking, the side of the nose is
shaded, and the same paper finds larger regions do better in harder conditions. The regions
are kept as they are.

## 7. Skin mask

Inside each polygon, a pixel counts when its YCrCb values satisfy Cr 133–173 and Cb 77–127
(Chai and Ngan 1999), with:

```text
Y  = 0.299 R + 0.587 G + 0.114 B
Cr = 0.713 (R − Y) + 128
Cb = 0.564 (B − Y) + 128
```

A pixel is inside the polygon when its centre (x + 0.5, y + 0.5) is inside by the even-odd
rule. A region with under 30 % of its pixels passing the mask is marked missing for that
frame. The phone (L3), the hub and Python use exactly this rule.

## 8. MQTT topics

QoS 0 means a message may be lost; QoS 1 is repeated until received. Retained messages are kept
by the broker for later subscribers. Each device logs in with its own user (`hub`, `phone`,
`esp32`, `laptop`).

| Topic | From → to | QoS, retained | Payload |
| --- | --- | --- | --- |
| `rppg/ctrl/config` | laptop → phone, hub | 1, retained | Settings, below |
| `rppg/ctrl/session` | laptop → all | 1 | Session commands, below |
| `rppg/ctrl/phone` **(proposed)** | laptop → phone | 1 | Phone commands: lock, unlock, detector, benchmark, `unlock_s` (settings lock) |
| `rppg/ctrl/phone_pin` **(proposed)** | hub → phone | 1, retained | The technician PIN hash for the settings lock (section 15.7) |
| `rppg/phone/ack` **(proposed)** | phone → laptop | 1 | One answer per phone command |
| `rppg/phone/bench` **(proposed)** | phone → laptop | 1 | Benchmark state, progress and result table |
| `rppg/hub/hr` | hub → kiosk, laptop | 0 | One heart rate estimate per second |
| `rppg/hub/stats` | hub → laptop | 0 | Link and load figures, every second |
| `rppg/phone/health` | phone → laptop, hub | 0 | Phone figures, every second |
| `rppg/phone/hr` **(proposed)** | phone → laptop, hub | 0 | The phone's own heart rate (phone-only mode), one message a second |
| `rppg/ref/ppg` | ESP32 → hub | 1 | Finger pulse wave, 25 samples per message |
| `rppg/ref/hr` | ESP32 → hub, laptop | 0 | The sensor's own heart rate, for a live check |
| `rppg/<device>/status` | each device | 1, retained | `online` on connect; the same topic is the last will, `offline` |
| `rppg/log` | all → laptop | 0 | Warnings and errors |

`<device>` is `hub`, `phone`, `esp32` or `laptop`. Status payloads are the plain strings
`online` and `offline`; every other payload is a JSON object.

### `rppg/ctrl/config`

```json
{"level":1,"jpeg_q":95,"res":"640x480","fps":30,"detector":"gpu","algo":"pos","win_s":15,"master":true}
```

| Field | Values | Read by |
| --- | --- | --- |
| level | 1, 2, 3 | phone |
| jpeg_q | 1–100 | phone |
| res | `"640x480"`, `"1280x720"`, `"320x240"` | phone |
| fps | 30, 15, 10 | phone |
| detector | `"gpu"`, `"cpu"` (MediaPipe Tasks); **(proposed)** `"npu"`, `"npu-w8a8"`, `"qnn-gpu"`, `"qnn-cpu"` (Qualcomm face models on LiteRT: Hexagon NPU, 8-bit NPU, GPU, CPU) | phone |
| algo | `"pos"`, `"chrom"` | hub; phone in phone-only mode |
| win_s | 10, 15, 20 | hub |
| track | true: follow the heart rate from one window to the next (docs/SIGNAL.md, optional steps); false, absent or not a boolean: off. A running session keeps the value it started with | hub |
| agree | true: a window is `weak` when the other method or the regions disagree (docs/SIGNAL.md, optional steps); same rules as `track` | hub |
| master | true: the hub keeps every frame message of the session for replay (default true when absent) | hub |
| phone_hr | **(proposed)** true: phone-only heart rate mode, below (default false when absent) | phone |
| kiosk_source | **(proposed)** which heart rate the kiosk shows: `"hub"` (default when absent), `"phone"`, `"quality"` (weighted by each side's SNR) or `"custom"` (weighted by `hub_share`); rules under `rppg/hub/hr`, `shown` | hub |
| hub_share | **(proposed)** 0 to 1, the hub's share for `"custom"`; the phone gets the rest (default 0.5, the plain average) | hub |
| buzzer | **(proposed)** the kiosk buzzer (section 14): `{"on":true,"ready":true,"start":true,"measure":true,"step":true,"end":true,"sos":true,"quiet":"22:00-07:00","mute_until":null}`; absent fields keep these defaults | hub |
| preview_until | **(proposed)** ms since 1970 until which other devices may see the camera picture (section 11); null or absent: off | hub |

A device that reads an unknown value keeps its current setting and publishes a warning on
`rppg/log`.

### `rppg/ctrl/session`

```json
{"cmd":"start","session":"20261230_V03","condition":"still_lit"}
{"cmd":"condition","condition":"still_dim"}
{"cmd":"stop"}
```

`session` is the date and volunteer code. Conditions: `still_lit`, `still_dim`,
`after_exercise`, `movement_check`, `test`. A condition change inside a session is an event in
that session's `events.csv`, not a new session. A `{"cmd":"mark","text":"tap"}`
command adds a free-text event, for the tap check and notes.

### `rppg/ctrl/phone` **(proposed)**

Commands for the phone alone, sent by the diagnostics page. Not retained: a command is acted on
once, when it arrives. `rppg/ctrl/config` still sets the same things and a later config overrides
a command, as before.

```json
{"cmd":"lock"}
{"cmd":"unlock"}
{"cmd":"detector","value":"npu"}
{"cmd":"bench","frames":60}
{"cmd":"standalone","on":true}
{"cmd":"rotation","value":"portrait"}
{"cmd":"torch","on":true}
{"unlock_s":300}
```

| Command | Effect on the phone |
| --- | --- |
| `lock`, `unlock` | The same as the app's Lock and Unlock button: exposure and white balance locked or released at once (the button label follows). |
| `detector` | The same path as the app's GPU/NPU button and the config `detector`: `value` is any config value; the choice is saved on the phone; if it fails to start the phone falls back to `"gpu"`. Refused while a benchmark runs. |
| `bench` | Starts the in-app benchmark (docs/SETUP.md "NPU test") on live camera frames, as `--es bench 1` does over adb. `frames` (1 to 120, default 60) is how many camera frames it collects first. Face detection and frame sending pause until it ends (about a minute per backend). Refused while one is running. |
| `rotation` | **(proposed)** The app's screen orientation: `"landscape"` (default), `"portrait"`, `"reverse_landscape"`, `"reverse_portrait"` or `"auto"` (follows the phone's sensor). Saved on the phone, the same as the app's Rotation button. Frames stay upright as the screen shows them, so in portrait `width` and `height` swap (480 × 640). |
| `torch` | **(proposed)** The phone's flash LED as a steady light: `on` true or false. Switched from the Devices page or the app's Flash button; the kiosk only shows its state (from health). Only where the active camera has a flash (the back camera on the S23); otherwise the ack is `ok:false`, "no flash on this camera". Not saved: the app starts with it off, and it goes off when the camera is switched. If the exposure is locked, the phone unlocks it and locks it again 1 s after the light changes, so the new brightness is not clipped, and logs `torch on`/`torch off` on `rppg/log`. |
| `unlock_s` | **(proposed)** No `cmd` field. The settings lock of section 15.7: `{"unlock_s":300}` unlocks the app's Setup and Heart rate screens for that many seconds (a whole number, capped at 3600); `{"unlock_s":0}` locks now. Acked as `unlock_s`; on a phone that is not paired it does nothing (`ok` true, "not paired"). Not to be confused with `lock` and `unlock`, which are the camera's exposure lock. |
| `standalone` | **(proposed)** `on` true forces standalone mode (section 12) until a `standalone` with `on` false, or the app's own switch, ends it. |

### `rppg/phone/ack` **(proposed)**

```json
{"t":1767071234000,"cmd":"detector","ok":true,"msg":"requested npu, running qnn-npu"}
```

Sent for every command, also the ones the phone refuses (`ok` false, unknown command or value,
benchmark running). `lock` and `unlock` are answered when the request is made; the camera reports
the result in the next `rppg/phone/health` (`locked`). `detector` is answered after the new detector
has started, with `ok` false if the phone fell back to another one.

### `rppg/phone/bench` **(proposed)**

```json
{"t":1767071234000,"state":"running","progress":0.33}
{"t":1767071300000,"state":"done","progress":1,"rows":[{"backend":"mediapipe-gpu","model":"face_landmarker.task (float16)","init_ms":412.1,"detector_mean_ms":null,"total_mean_ms":11.2,"total_p95_ms":14.0,"current_mean_ma":-820.5,"mean_dist_px_vs_mediapipe_gpu":null,"note":"…"}]}
```

`state` is `collecting` (camera frames, `progress` is the share collected), `running` (one message
at the start and one after each backend), `done` or `failed` (then `msg` says why). `rows` only on
`done`: one object per line of `bench.csv`, with the same column names (`backend`, `model`,
`init_ms`, `detector_mean_ms`, `landmark_mean_ms`, `total_mean_ms`, `total_p95_ms`,
`current_mean_ma`, `face_frames`, `mean_dist_px_vs_mediapipe_gpu`, and the rest of the file's
columns). An empty cell is `null`; a backend that could not start has its reason in `note`
(starting with `FAILED`). The first row is `idle` (battery current with nothing running).
**(proposed)** The last two columns of `bench.csv`, and so the last two keys of every row, are
`device` and `soc` (the same strings as in `rppg/phone/health`).

### `rppg/hub/hr`

```json
{"t":1767071234000,"bpm":72.4,"quality":"good","snr_db":4.1,"win_s":15,"level":1,"algo":"pos"}
```

`t` is the hub-clock time of the newest frame in the window. `quality` is `good` (SNR ≥ 3 dB),
`fair` (≥ 0 dB) or `weak`; a weak reading still carries its `bpm` but screens do not show it as
a number. `bpm` is `null` only when the window has too little signal to compute anything.

**(proposed)** Extra fields, for the screens:

| Field | Meaning |
| --- | --- |
| `progress` | 0 to 1: how much of a window the current run of face frames covers; 1 on estimates with a heart rate, and the face-run share on an estimate whose `bpm` is null (a window with too many missing samples), so a screen can say "measuring" instead of "100 %". When no window is ready yet the hub still sends one message a second with `bpm` null and this field, so the kiosk can draw its ring. |
| `regions` | Weight of each region used, e.g. `{"forehead":0.36,"cheek_left":0.38,"cheek_right":0.26}`. Present only on real estimates. |
| `wave` | The last 10 s of the fused pulse at 15 Hz (150 numbers, unitless), for the kiosk. |
| `proc_ms` | Mean hub time per frame to decode the JPEG and average the regions. |
| `region_stats` | **(proposed)** Per region used: `{"forehead":{"bpm":72.0,"snr_db":5.1,"weight":0.44},...}`. Each region's own heart rate (the same Welch peak and half-frequency check as the fused pulse) and SNR (at the fused peak, the value its weight comes from). Present only on real estimates. |
| `spectrum` | **(proposed)** The Welch spectrum of the fused pulse, for the signal page: `{"f0_hz":0.7,"df_hz":0.033,"power":[...]}`, 100 values from 0.7 to 4 Hz, each the largest bin in its step, scaled so the largest is 1. Present only on real estimates. |
| `track`, `agree_check` | Booleans: which optional steps the hub is applying. On every message, also while waiting; absent from a hub without them. |
| `raw_bpm` | With tracking, on real estimates: the heart rate without it (`bpm` is the tracked one). |
| `agree` | With the agreement check, on real estimates with a heart rate: whether it passed. When false, `quality` is `weak`; `bpm` and `snr_db` are unchanged. |
| `peak_hz`, `halved` | **(proposed)** Frequency of the chosen peak, and whether the half-frequency check moved it down. Present only on real estimates. |
| `phone` | **(proposed)** The newest `rppg/phone/hr` the hub has, if it arrived in the last 3 s and carries a `bpm`: `{"bpm":71.7,"snr_db":4.3,"quality":"good","age_s":0.4}`; otherwise `null`. On every message, also while waiting. |
| `shown` | **(proposed)** The number the kiosk shows, by `kiosk_source`: `{"bpm":71.9,"quality":"good","source":"custom","hub_share":0.5}`. `"hub"` and `"phone"` take that side alone. `"quality"` weighs the two by linear SNR (10^(snr_db/10)) and reports those shares in `hub_share`; `"custom"` uses the configured `hub_share`. A side counts only when its `bpm` is not null and its quality is not `weak`; if only one side counts, it is shown alone (`hub_share` 1 or 0), and if neither counts, `bpm` is `null`. `quality` is the worse of the sides used. On every message, also while waiting. |

`t` lags the newest frame by about 2.1 s: a window is computed only when later frames can no
longer change it, so the live value equals a replay of the session (docs/SIGNAL.md).

### `rppg/hub/stats`

```json
{"t":1767071234000,"fps_in":29.8,"frames":1820,"gaps":0,"late":3,"parse_errors":0,"bytes_per_s":1532000,"delay_ms_p50":61,"delay_ms_p95":118,"cpu_pct":34.5,"rss_mb":41,"clock_offset_ms":-12.3,"rtt_ms":8.4,"phone_connected":true}
```

Counts are since the session started (or since the hub started, outside a session). `late`
counts frames received more than 500 ms after capture. Delay is t3 − t0 on the hub clock over
the last second. **(proposed)** `preview` (bool): the laptop camera preview is on (section 11).
`session` (string or null): the open session, of a study or started by `rppg/ctrl/session`;
`session_since` (integer or null): when the hub first saw it open, within a second of its start.

### `rppg/phone/health`

```json
{"t":1767071234000,"temp_c":36.5,"battery_pct":80,"charging":true,"fps":29.9,"detect_ms":11.2,"encode_ms":4.1,"dropped":0,"clock_offset_ms":12.3,"rtt_ms":8.4,"level":1,"locked":true}
```

`dropped` counts frames the phone dropped from its 1 s send buffer. `clock_offset_ms` is hub
minus phone. **(proposed)** `detector` (string, optional): the detector actually running,
`"gpu"`, `"cpu"`, `"qnn-npu"`, `"qnn-npu-w8a8"`, `"qnn-gpu"` or `"qnn-cpu"`; it differs from the
configured value when the requested one failed to start and the phone fell back to `"gpu"`.
**(proposed)** `phone_hr` (bool, optional): phone-only mode is on. `current_ua` (integer, optional):
battery current from `BATTERY_PROPERTY_CURRENT_NOW`, in µA (sign and scale depend on the phone;
near zero while on USB power). **(proposed)** `lock_requested` (bool, optional): whether the phone
was asked to lock exposure and white balance (the app's button state), as opposed to `locked`, what
the camera reports back; they differ for a moment after a change.
**(proposed)** `device` (string), `soc` (string) and `android` (integer), optional: which phone this
is, `Build.MODEL` (for example `"SM-S911U"`), `Build.SOC_MODEL` (`"SM8550"`; `Build.HARDWARE` below
Android 12) and the API level (`Build.VERSION.SDK_INT`), so results of different phones can be
compared. The hub appends `device` and `soc` to the end of `phone_health.csv`.
**(proposed)** `standalone` (string, optional): `"off"`, `"auto"` (the hub was lost) or `"forced"` (section 12).
**(proposed)** `torch` (bool, optional): the flash LED is on; absent or false on a camera without one.
**(proposed)** `settings_locked` (bool, optional): the app's settings lock (section 15.7) is on. It is not `locked`, which is the camera's exposure lock. `unlocked_until` (integer ms since 1970 or null, optional): when the unlocked time ends; null while locked or not paired. `paired` (bool) tells a phone that is never locked from one that is.
**(proposed)** `rotation` (string, optional): the setting above; `width` and `height` of the frames tell the current shape.
**(proposed)** `idle` (bool, optional): idle mode is on (below).

**(proposed)** Idle mode, to save heat and power when nobody is there: after 2 minutes without a
face, a touch or key, a command on `rppg/ctrl/phone`, or a session `start` or `stop`, the phone
sends only about 2 frames a second (so `fps` is about 2) and dims its screen. Those frames are
handled as usual, and one with a face restores the full rate and brightness at once. The phone is
never idle while a session runs, within 30 minutes of a message on `rppg/ctrl/study` (it
subscribes to it for this; a study's start is not sent as a session command), on a screen other
than Camera, while scanning a QR code or running a benchmark, or with standalone mode forced; that
time does not count towards the 2 minutes. The camera settings and the exposure lock do not change.

### `rppg/phone/hr` **(proposed)**

Phone-only heart rate: with `phone_hr` true the phone averages the three skin regions on every
frame (at any level, from the uncompressed frame, the same skin mask as L3), runs the signal
chain of docs/SIGNAL.md in the app and publishes its own estimate. Frames still go to the hub as
usual, so both results come from the same seconds of video. Time is the capture time plus the
phone's current clock offset (the hub-clock time the hub uses); frames without a face count as
missing, as on the hub. The chain restarts on a `{"cmd":"start"}` on `rppg/ctrl/session` and
when `algo` changes.

```json
{"t":1767071234000,"bpm":72.1,"quality":"good","snr_db":4.3,"win_s":15,"level":1,"algo":"pos","progress":1.0,"regions":{"forehead":0.4,"cheek_right":0.35,"cheek_left":0.25},"cpu_ms":14.2,"means_ms":2.6}
```

The fields of `rppg/hub/hr` apply (`t`, `bpm`, `quality`, `snr_db`, `win_s`, `level`, `algo`,
`progress`, `regions`), with the same meaning; while no window is ready the phone sends one
message a second with `bpm` null and `progress`. Extra fields: `cpu_ms`, the phone CPU time spent
on the means and the chain since the previous message; `means_ms`, the mean time per frame for
the region means. The hub writes the messages to `phone_hr.csv` of the open session (no
`hr_results` rows). The phone may drop frames from this path when it falls behind (the hub still
receives them), so its windows can differ slightly from the hub's.

### `rppg/ctrl/study` and `rppg/hub/study` **(proposed)**

The study runner of section 13. Commands on `rppg/ctrl/study` (not retained), state on
`rppg/hub/study` (retained, once a second while a study runs and once when it ends).

### `rppg/ctrl/hub` and `rppg/hub/replay` **(proposed)**

Commands for the hub itself, from the management pages (not retained); answers on `rppg/hub/ack`
with the shape of `rppg/phone/ack`.

```json
{"cmd":"beep","sound":"chime"}
{"cmd":"replay","session":"20261230_V03","settings":["base","q70","q50","l2","l3","fps15"]}
```

`beep` plays `chime`, `start`, `measure`, `step`, `end`, `stopped` or `sos` once on the buzzer (section 14), also in quiet hours, as a
test. `replay` queues the replays of a stored master, the same as the `replay` binary; one runs
at a time, after any queued before it, and progress goes to `rppg/hub/replay`:
`{"session":"20261230_V03","setting":"q70","state":"running","done":1,"total":6}` (`state`
`queued`, `running`, `done` or `failed` with `msg`). Results go where the binary puts them.
`algo`, `track` and `agree` are optional (else the config's); with `track` or `agree` on, the
folder is `<setting>_track`, `_agree` or `_track_agree`.

### `rppg/ref/ppg`

```json
{"t_first":1767071234000,"fs":100,"red":[...25 integers],"ir":[...25 integers]}
```

`t_first` is the ESP32's time (synced to the hub by SNTP) of the first of the 25 samples;
samples are 1/`fs` s apart. Raw sensor counts.

### `rppg/ref/hr`

```json
{"t":1767071234000,"bpm":71}
```

### `rppg/log`

```json
{"t":1767071234000,"src":"hub","level":"warn","msg":"phone reconnected"}
```

`level` is `info`, `warn` or `error`.

## 9. Test vectors

`analysis/tools/fake_phone.py --write-vectors` writes into `test-vectors/` one message per
level (`l1.bin`, `l2.bin`, `l3.bin`) and, next to each, a JSON file of the fields it packed
(`l1.json` and so on, with the payload as its length and SHA-256). The Rust tests parse each
`.bin` and must get the same fields; the phone app's unit test packs the same fields and must
produce the same bytes.

## 10. Open questions for the review

1. Decided 2026-12-18: keep the exposure and white balance locked flag (bit 1).
2. Decided 2026-12-18: L3 sends the 30 points (+120 bytes) so the kiosk can draw the face guide.
3. Decided 2026-12-18: keep the `mark` session command.
4. Decided 2026-12-18: back camera (the format is the same either way, because frames are never mirrored).
5. Region outlines: look at them on your own face on the phone's preview (day 4) before the
   first master recording; changing them afterwards is a version bump.
6. The extra `rppg/hub/hr` fields (`progress`, `regions`, `wave`, `proc_ms`) and `master` defaulting to true.
7. **(proposed)** NPU test (bonus): `detector` also accepts `"npu"` etc., which run Qualcomm's
   MediaPipe face models on the S23's Hexagon NPU. The frame message does not change. Keep it
   only if the benchmark (docs/SETUP.md, "NPU test") shows a gain worth the extra libraries;
   `"gpu"` stays the default.
8. **(proposed)** Phone-only heart rate (test mode): the phone runs the same signal chain
   itself and publishes `rppg/phone/hr` (config `phone_hr`), so phone and hub results can be
   compared on the same video, and the phone's CPU cost measured. Keep it only if that comparison
   shows the phone can replace the hub for the heart rate; the frame message does not change.
9. **(proposed)** Diagnostics page and phone commands: the laptop page `/diagnostics` sends
   `rppg/ctrl/phone` commands (lock, unlock, detector, bench), reads `rppg/phone/ack` and
   `rppg/phone/bench`, and shows live delays from the existing health, stats and hr topics.
   `lock_requested` joins the health payload. No frame message change; keep it as a test tool
   until the NPU and phone-only questions (7 and 8) are decided.
10. **(proposed)** Phone identity: `device`, `soc` and `android` in `rppg/phone/health`, and
    `device`, `soc` columns in `bench.csv` and `phone_health.csv`, so S23 and S25 results can be
    compared; the hub does not yet copy them into a session's `config.json`.
11. **(proposed)** Camera picture on screens (section 11): the kiosk shows the face, other
    devices see it only while the laptop preview is on.
12. **(proposed)** Modes from the approved mockups (2026-12-19): `kiosk_source` and `hub_share`;
    `region_stats`, `spectrum`, `peak_hz`, `halved`, `phone` and `shown` in `rppg/hub/hr`; the
    `standalone` command and health field (section 12).
13. **(proposed)** Study runner and kiosk buzzer (sections 13 and 14), `rppg/ctrl/hub` commands
    (`beep`, `replay`) and `rppg/hub/replay`, the `exercise` condition.
14. **(proposed)** Discovery, pairing and TLS (section 15) and docs/SECURITY.md.

## 11. Camera picture on screens **(proposed)**

The volunteer agreed to being recorded and analysed, not to being watched from another computer.
So the picture the phone sends goes to one screen by default: the kiosk's own.

**What is sent.** The hub serves `ws://<hub>:8080/picture`. At L1 each message is the frame's
JPEG; at L2 it is the crop's JPEG with `crop_x`, `crop_y`; at L3 there is no picture and each
message carries only the 30 points. The hub forwards at most 10 messages a second, the newest
frame each time, and keeps none of them (the master recording of section 8 is the only stored
copy of the frames).

**Who gets it.**

- A page whose connection comes from the hub machine itself (loopback, `127.0.0.1` or `::1`)
  **and** carries a display token (15.8) or a Management session gets the stream. That is the
  kiosk screen (the Display app reaches the hub at `127.0.0.1:8443` when it runs on the hub's
  machine); an unpaired page on the hub's machine gets only the points. During development, when the hub runs on the laptop,
  the laptop is the kiosk.
- **One Display on another machine**, when Management has switched it on for that screen
  (Devices > Kiosk screen, "Camera video…"; `POST /api/displays/<id>/video {"on":true}`). It is
  meant for the kiosk screen in front of the volunteer when the kiosk is not the hub's machine.
  Off by default and after a new pairing; at most one screen has it (switching it on for one
  switches it off for the other); only with that screen's display token over the TLS port. It
  stops within about 2 s when it is switched off or the screen is removed.
- Any other address gets only the points, at every level, unless the laptop preview is on.
- The preview is switched on from the diagnostics page with `{"preview_until": <ms since 1970>}`
  in `rppg/ctrl/config`, at most 10 minutes ahead. The hub ignores a later time, ends the preview
  at that time on its own; from then on, connections from other addresses get only the points (each frame is checked). `null` or a past
  time switches it off.
- While it is on, `rppg/hub/stats` carries `"preview": true`, and every management page shows a
  red "Camera visible on laptop" badge.
- The Management pages never show the picture except through this preview.

**Messages.** For every frame forwarded, the hub sends a text message, then, if this connection
may see the picture and the frame carries one (L1, L2), a binary message with the JPEG bytes.

```json
{"t":1767071234000,"level":2,"width":640,"height":480,"face":true,"locked":true,"crop_x":212,"crop_y":96,"points":[[x,y],...],"picture":true}
```

`points` are the 30 points in full-frame pixels (section 6), empty without a face; `crop_x`,
`crop_y` only at L2; `picture` says whether a binary message follows. A page draws the points over
the JPEG (L1), over the crop placed at `crop_x`, `crop_y` (L2), or alone as the face guide (L3, and
whenever `picture` is false).

## 12. Standalone mode on the phone **(proposed)**

For debugging without a hub, not for medical use. The phone finds the face and its points, works
out the heart rate with the chain of docs/SIGNAL.md (as in `phone_hr`), and shows the reading,
its quality and the face outline on its own screen.

- **Auto:** the phone switches to standalone 5 s after it last had contact with the hub on the
  frame link, and back as soon as contact returns. Its `standalone` reads `"auto"`. An open
  connection counts as contact while time ping replies keep coming (one is due every 5 s); after
  15 s without a reply it no longer does, so a hub that hangs with the socket open is noticed
  after about 20 s. A closed connection counts from the moment it closed. The app counts as
  having no contact from its start, so it shows standalone 5 s after opening if no hub is found.
- In standalone the phone runs the same chain as `phone_hr` and, if the broker is reachable,
  publishes `rppg/phone/hr` as in that mode.
- **Forced:** the app's Standalone switch, or `{"cmd":"standalone","on":true}` on
  `rppg/ctrl/phone`. Frames keep going to the hub if it is there. Its `standalone` reads
  `"forced"` until switched off.
- While standalone, the phone keeps trying to reconnect, as always. The kiosk shows its "Camera
  not connected" state when no frames have arrived for 5 s.

## 13. Study runner **(proposed)**

The hub runs a volunteer's study by itself, so closing or reloading a page does not disturb it.
The protocol is the one of docs/session-checklist.md, 8:00 of recording:

| # | Step | Condition tag | Length | Scored | Kiosk text |
| --- | --- | --- | --- | --- | --- |
| 1 | Sync tap | `still_lit` | 0:30 | no | Tap the finger sensor once in front of the camera |
| 2 | Still, lamp on | `still_lit` | 2:00 | yes | Keep still and look at the camera view |
| 3 | Lamp off, still | `still_dim` | 2:00 | yes | Lamp off: keep still |
| 4 | Squats | `exercise` | 0:30 | no | Stand up and do squats until the timer ends |
| 5 | Still after squats | `after_exercise` | 2:30 | yes | Sit down and keep still |
| 6 | Talk and turn the head | `movement_check` | 0:30 | no | Read the text aloud; at each ↻ turn your head slowly left, then right |

`exercise` joins the condition list of `rppg/ctrl/session`. Step 6 also has `read`, a neutral
Vietnamese passage of about 30 s read aloud (plain facts, nothing to laugh at) with three `↻`
marks for the head turns. A step in `steps` may carry its own `read`.

There are six such texts (`PASSAGES` in `hub/web/reading.js`). The default, `READ_VI` in
`hub/src/study.rs`, is the first. The Record page gives each volunteer code another one at
every attempt, sends it as `read` and records its name as `volunteer.read_text`. The movement step
is not scored, so different texts do not affect the scores.

The kiosk puts a box on one word at a time. Each space-separated word (one syllable) gets the same
time, a comma adds 0.25 s, a full stop 0.45 s and a `↻` takes 2.5 s; 1 s is left before the first
word and 0.5 s at the end. The word time is what remains of the step's length, about 3.5 syllables
a second in 30 s. The position follows `plan` and `step_left_ms` (without them: `step_left_s`, or
no box when the length is unknown).

```json
{"cmd":"start","session":"20261230_V03","volunteer":{"code":"V03","skin_type":"IV","lux":312,"fit3_note":"watch 09:41:05 = laptop 09:41:07","consent":true},"steps":[{"name":"Sync tap","condition":"still_lit","s":30,"scored":false,"text":"Tap the finger sensor once in front of the camera"}]}
{"cmd":"pause"}
{"cmd":"resume"}
{"cmd":"next"}
{"cmd":"stop"}
```

- `start` is refused without `consent` true or while a study or session runs. `steps` is
  optional; without it the table above is used. The hub starts the session as
  `rppg/ctrl/session` `start` would, with the first step's condition, writes `volunteer` and the
  steps to `study.json` in the session folder, and adds a `tap` mark when step 1 starts.
- At each step's end the hub changes the condition (an event, as before) and starts the next
  step; it adds the marks `talk start` and `talk end` around the movement step. After the last
  step it stops the session. `next` ends the current step early; `pause` holds the timer (the
  recording goes on and a `pause` mark is added); `stop` ends the study and the session at once,
  keeping the data.
- State on `rppg/hub/study`:

```json
{"t":1767071234000,"state":"running","session":"20261230_V03","code":"V03","step":3,"steps":6,"name":"Lamp off, still","condition":"still_dim","text":"Lamp off: keep still","read":null,"step_left_s":54,"step_left_ms":53420,"elapsed_s":216,"total_s":480,"scores":{"still_lit":{"windows":8,"good":8,"mean_abs_err":0.8},"still_dim":{"windows":4,"good":3,"mean_abs_err":2.1}},"next":null}
```

`state` is `running`, `paused`, `done` or `stopped`. `next` names the coming step during the last 5 s of a step (`{"name":"Squats","text":"Stand up and do squats until the timer ends","in_s":4}`), else null; the kiosk shows it as a "get ready" banner. `scores` is a live check, not the report's
figures: every 15 s of a scored step the hub takes its newest estimate (`shown.bpm`); `good`
counts those whose quality is not `weak`, and `mean_abs_err` compares them with the newest
`rppg/ref/hr` if it is under 3 s old. While a study runs the kiosk shows its study screen.

`still_room` (still, room light only) also joins the condition list. The Experiments and Compare
pages add two fields to `volunteer`, kept in `study.json` as given: `light` (`lamp`, `phone flash`
or `room light only`) and `plan` (the plan's name).

The state also carries `plan`, in every state of a study, so that a screen can name all steps after a
reload or when another browser started it. `name` is `volunteer.plan`, or null. The steps have no
kiosk text or read passage.

```json
{"plan":{"name":"Basic, 2:30","steps":[{"name":"Sync tap","s":30,"condition":"still_room","scored":false},{"name":"Still","s":120,"condition":"still_room","scored":true}]}}
```

## 14. Kiosk buzzer **(proposed)**

The kiosk board's PC speaker (Linux `pcspkr`, the input device "PC Speaker"). The hub plays tones
by writing `EV_SND`/`SND_TONE` events to that device; where there is none (the laptop, or no
write permission) it logs once and stays silent.

| Sound | When | Pattern |
| --- | --- | --- |
| `chime` | `ready`: the first estimate of a check-in or study whose quality is not `weak` | 880 Hz 120 ms, 60 ms gap, 1320 Hz 180 ms |
| `start` | `start`: a study or comparison starts | 523, 659 Hz 120 ms each, 784 Hz 220 ms, 40 ms gaps |
| `measure` | `measure`: a scored step starts, except as the first step (in a comparison: the settling time is over) | 1000 Hz 100 ms twice, 100 ms gap |
| `step` | `step`: any other step after the first starts | 1000 Hz 150 ms |
| `end` | `end`: the last step is done | 784, 659 Hz 120 ms each, 523 Hz 320 ms, 40 ms gaps |
| `stopped` | `end`: the study was stopped early, or its session was closed | 440 Hz 600 ms |
| `sos` | `sos`: no phone connected to `/ingest` for 30 s while the hub runs; again every 2 min until a phone connects | Morse SOS at 1000 Hz: dot 120 ms, dash 360 ms, 120 ms between signs, 360 ms between letters |

Nothing sounds while `on` is false, during `quiet` hours (hub local time; an empty string means
none) or before `mute_until` (ms since 1970), except a `beep` test command. The hub reports
`"buzzer":"ok"`, `"none"` (no device) or `"denied"` in `rppg/hub/stats`, and `"sos": true` there
while the SOS alarm is active (sounding or muted).

## 15. Discovery, pairing and TLS **(proposed)**

Why and the threat model: docs/SECURITY.md. In short: mDNS finds the hub, a QR code on the Devices page
(and on the kiosk screen only if the admin asks) carries the hub's certificate fingerprint and a one-time code, and from then on the phone
talks TLS only to the hub whose certificate matches.

### 15.1 Hub identity

On its first start the hub makes an ECDSA P-256 key and a self-signed certificate in
`<data>/tls/` (`hub.key`, mode 600; `hub.crt`), valid 10 years, with the host name, `<host>.local`,
`localhost`, 127.0.0.1 and the machine's IPv4 addresses at that time as names. **Fingerprint** =
SHA-256 of the certificate's DER bytes, 64 lowercase hex characters. **Hub id** = its first 8.
Deleting `<data>/tls/` makes a new identity, after which every phone must pair again.

### 15.2 Ports

| Port | What | Who may use it |
| --- | --- | --- |
| 8080 (HTTP, ws) | kiosk page, management pages, `/picture`, `/api/*` except pairing, `/ingest` | `/ingest` from loopback only (fake phone, tests); `/picture` pictures to loopback with a display token or a session, and to others while the preview is on; the rest as in 15.5 |
| 8443 (HTTPS, wss) | everything on 8080, plus `POST /api/pair` | phones (paired ones for `/ingest`), the Management app and the Display app (pinned), browsers that accept the certificate. The display pairing endpoints and the display token also work here from any address (15.5, 15.8) |
| 1883 / 9001 (MQTT, MQTT over ws) | broker | with a broker login (15.4) |
| 9443 (MQTT over wss) | broker, same certificate as the hub | the Management app and the Display app, pinned (15.9, 15.8) |
| 8883 (MQTT over TLS) | broker, same certificate as the hub | phones |

`--allow-unpaired` (off by default) lets any peer use `/ingest` on either port, for debugging.

### 15.3 mDNS

Service type `_rppg._tcp.local.`, instance name = the hub's name (`--name`, default the host
name), port 8443, TXT records: `v=1`, `id=<hub id>`, `http=8080`, `mqtt=1883`, `mqtts=8883`, `wss=9443`,
`pair=1` while pairing is open else `pair=0`. `--no-mdns` turns it off. mDNS is not trusted: it
only finds candidates; the pinned fingerprint decides.

### 15.4 Pairing

1. **Open.** `POST /api/pair/open` (admin, 15.5) opens pairing for 120 s and returns
   `{"code":"483920","expires_ms":...,"hub_id":"3fa2c1d0","short_fp":"3fa2 c1d0","qr":"rppg://pair?..."}`;
   `POST /api/pair/close` closes it. **A technician PIN must exist first (15.7):** with none stored
   it answers 409 `{"error":"set a technician PIN first"}` and opens nothing. `GET /api/pair` returns `{"open":bool,"kiosk":bool,"expires_ms":...,"short_fp":...}`
   (and `code` only to an admin, or to Display, 15.5, while `kiosk` is true). `rppg/hub/stats` carries `"pairing": true` while open
   and `"pairing_kiosk": true` while the kiosk is asked to show the QR.
2. **Show.** While open, the Devices page shows the QR from `GET /api/pair/qr.svg` (admin, or
   Display while `kiosk` is true; 404 when closed), the 6-digit code and `short_fp`. The kiosk page shows them only
   after `POST /api/pair/kiosk?on=1` (admin; `on=0` hides them again; every new window starts
   off, and closing or expiry ends it). Reason: the phone is mounted under the kiosk screen and
   cannot see it, and a QR on a public screen lets anyone in the room pair.
3. **QR text:** `rppg://pair?v=1&h=<hub IPv4 on the LAN>&p=8443&id=<hub id>&fp=<fingerprint>&c=<code>&n=<name, URL-encoded>`.
4. **Pair.** The phone connects to `https://<h>:<p>/api/pair`, accepting only a certificate whose
   fingerprint is `fp` (any other ends the attempt), and posts
   `{"code":"483920","device":{"name":"S23 kiosk","model":"SM-S911U","android":34}}`.
   The answer:

```json
{"device_id":"d7","token":"<43 base64url chars>","hub_id":"3fa2c1d0","hub_name":"plutoniumhost","fp":"<fingerprint>",
 "pin":{"salt":"<b64>","iter":100000,"hash":"<b64>"},
 "mqtt":{"port":8883,"tls":true,"user":"phone","password":"<secret>"}}
```

   `pin` is the technician PIN record, the same object as in `rppg/ctrl/phone_pin` (15.7), so the
   phone can check the PIN offline from the moment it is paired; it travels only over the pinned
   TLS connection. The phone stores it as it stores the retained record. (`POST /api/pair` also
   answers 409 if the PIN was cleared after pairing was opened.)

   The code is single use: a right code closes pairing; 5 wrong codes close it too (401 each,
   429 after that). The phone stores `fp`, `token`, the MQTT login and the hub address, and uses
   them for every later connection.
5. **Code only** (no camera, or the QR cannot be read): the phone finds the hub by mDNS, the
   user types the 6 digits, and the phone shows the first 8 characters of the certificate's
   fingerprint it sees (`3fa2 c1d0`) for the user to compare with the kiosk screen before it
   sends the code (trust on first use, checked by eye).

### 15.5 Who may do what

Four services (docs/SECURITY.md, "Services"): **Hub**, **Display** (the Display app, or a browser,
showing the kiosk page; on the hub's own machine or over the TLS port), **Management** (an app or
a browser on a laptop) and the **Phone**. Each caller is
one of four kinds, and the hub decides by what the request carries, not by where it comes from,
except where the table says loopback.

- **Management** = a valid session: `POST /api/login {"user":"admin","password":"..."}` sets the
  cookie `rppg_session` (random, HttpOnly, SameSite=Strict, 12 h); `POST /api/logout` ends it; a
  page without it redirects to `/login?next=<path>`, an API answers 401. **There is no loopback
  exemption:** the laptop that runs the hub, and the kiosk PC itself, log in like any other
  address. A wrong user or password is 401 (the answer does not say which); 5 wrong logins from
  one address lock that address for 60 s (429 with `Retry-After`, `{"error":...,"wait_s":n}`).
- **Display** = a valid display token (the cookie `rppg_display`, 15.8), from loopback **or on the
  TLS port (8443) from any address**. It gets the kiosk page and what that page needs, and nothing
  else (rows below). A client on this machine or on the TLS port that is **not paired** gets only
  the setup page and its three APIs (15.8). On the plain port (8080) a Display from another
  address gets nothing, paired or not. "Local" in the table below means *loopback, or the TLS
  port*; `/picture` pictures are the exception, with the stricter rule of section 11.
- **Phone** = `Authorization: Bearer <token>` on `/ingest` (8443), or the pairing code on
  `POST /api/pair`.
- **Anyone** = whoever can reach the port.

| Endpoint | Who may call it |
| --- | --- |
| `/`, `/display-setup`, `/display-nav.js`, `/common.js`, `/shell.js`, `/live.js`, `/record.js`, `/devices.js`, `/versions.js`, `/compare.js`, `/plans.js`, `/reading.js`, `/base.css`, `/management.css`, `/display.css`, `/mqtt-lite.js`, `/login`, `/health` | anyone (static, no data) |
| `/kiosk` | Display, Management; anyone else is redirected (307) to `/display-setup` |
| `GET /api/display/hubs`, `POST /api/display/request`, `POST /api/display/rescan` | local (an unpaired Display sets itself up): loopback, or the TLS port; 403 from other addresses on the plain port |
| `GET /api/display/status` | local, or Management; 401 otherwise |
| `POST /api/display/leave` | Display (paired); also Management, which has nothing to leave |
| `GET /api/displays`, `POST /api/displays/lookup`, `POST /api/displays/approve`, `POST /api/displays/<id>/setup`, `POST /api/displays/<id>/video`, `DELETE /api/displays/<id>`, `DELETE /api/displays` | Management |
| `POST /api/login`, `POST /api/logout` | anyone (login is rate limited per address) |
| `/live`, `/record`, `/devices`, `/settings`, `/diagnostics`, `/display-preview` (the Display screen in a frame); the older `/admin`, `/experiments`, `/compare`, `/signal`, `/system` redirect (307) to them | Management |
| `GET /api/devices`, `DELETE /api/devices/<id>` | Management |
| `GET`, `POST`, `DELETE /api/tech-pin` | Management |
| `GET /api/versions`, `POST /api/versions/min` (section 16) | Management |
| `POST /api/pair/open`, `/api/pair/close`, `/api/pair/kiosk` | Management |
| `GET /api/pair` | anyone: `open`, `kiosk`, `expires_ms`, `short_fp`; plus `code` for Management, and for a paired Display while pairing is open and `kiosk` is true |
| `GET /api/pair/qr.svg` | Management; a paired Display (local, token) only while pairing is open and `kiosk` is true; otherwise 401 |
| `GET /api/broker` | Management: the `admin` MQTT login; a paired Display (local, token): the `display` MQTT login; anyone else 401 |
| `POST /api/pair` | the phone with the right code, TLS port only (15.4) |
| `/ingest` | a paired phone (token); loopback on the plain port; `--allow-unpaired` opens it (debugging) |
| `/picture` | pictures: loopback with a display token or a session, or anyone while the laptop preview is on (section 11); or the one Display on another machine it is switched on for, over the TLS port; without those only the points |

In the code this is `security::allowed(Access, local, session, on_kiosk, display_token)` and
`security::broker_role`, called from one helper in `api.rs` that computes
`local = security::local_channel(is_loopback(peer), via)` (`via` is the listener the request came
in on), and the table is repeated as a comment at the top of that file.

- **Login account.** One account, user name `admin` unless changed. `<data>/admin.json` (mode 600)
  holds `{"user":"admin","salt":b64,"iter":100000,"hash":b64}`: PBKDF2-HMAC-SHA256 of the
  password, 16-byte random salt, same parameters and code as the technician PIN (15.7); the
  password is never stored or logged. First start with no `admin.json`: an old plaintext
  `admin.secret` is hashed into `admin.json` and deleted (the log says so); with neither file a
  random 20-character password is made and **printed once on the console** (not in the log, not on
  MQTT). `rppg-hub --data <dir> --set-admin <user>` reads a new password from standard input
  (twice, at least 8 characters, not hidden as typed), writes `admin.json` and exits; restart the
  hub afterwards. `RPPG_ADMIN_PASSWORD` and `--admin-password` no longer exist.
- **Broker logins:** `hub`, `admin`, `phone` (shared by paired phones), `display` (the kiosk page, paired;
  it only subscribes) and `esp32`, with passwords made on the first start in `<data>/mqtt.secrets`
  (mode 600; an older file gets `display` added). `GET /api/broker` returns
  `{"ws_url":"ws://<host>:9001","wss_port":9443,"user":"admin"|"display","password":...}`
  (`wss_port`: the broker's MQTT-over-WebSocket-over-TLS port, 15.9). Topic rules per login
  are in `kiosk/mosquitto/rppg.acl` (not installed; section 15.7 and docs/SECURITY.md). The dev
  broker (`dev_broker --lan --data <data>`, rumqttd 0.20) checks logins only; that version has no
  per-topic rules, so until Mosquitto's ACL is installed any login can publish anywhere.
- **Devices:** `GET /api/devices` lists paired phones; `DELETE /api/devices/<id>` revokes one and
  closes its `/ingest` link. The shared `phone` MQTT login is not revoked by this (a known limit,
  docs/SECURITY.md).

### 15.7 Settings lock and technician PIN **(proposed)**

A phone that is paired shows only the Camera screen: no navigation bar or rail, so Setup and
Heart rate cannot be reached, and Back does nothing. A small lock icon sits in a corner of the
Camera screen. A phone that is not paired is never locked, because it has to be set up and
paired first. A fresh pairing therefore starts locked; unlock it from the Devices page.

**Unlocking.**

- *From the hub:* `{"unlock_s":300}` on `rppg/ctrl/phone` (section 8) unlocks for that many
  seconds, at most 3600; `{"unlock_s":0}` locks at once. The Devices page sends it with the admin
  MQTT login; the broker's access rules should let only `admin` and `hub` publish on
  `rppg/ctrl/#`, so the paired phones' shared `phone` login cannot unlock itself (written in
  `kiosk/mosquitto/rppg.acl`, not installed yet). The Devices page's "Unlock phone settings for 5 min" and "Lock now" buttons send it.
  While unlocked, the Setup screen shows a "Lock now" button; at the end of the time, or when
  locked, a phone on Setup or Heart rate goes back to the Camera screen (leaving Heart rate ends
  its forced standalone mode as usual). The unlock is not saved: restarting the app locks it.
- *With the technician PIN, on the phone:* press and hold the lock icon for 15 s. A ring fills
  from the 2nd second so the technician sees it is working; letting go early cancels. A PIN pad
  (4 to 8 digits) opens; the right PIN unlocks for 5 minutes. The check is on the phone, so it
  works with the hub down. With no PIN stored the pad says "No technician PIN set. Unlock from
  the Devices page."
- *A PIN always exists (normal path):* pairing cannot be opened without a technician PIN (15.4:
  409), the pairing answer carries the hash, and `DELETE /api/tech-pin` answers 409 while any
  phone is paired (not removed); changing the PIN stays allowed and reaches the phones on the
  retained topic. So a paired phone normally has a PIN and can always be unlocked on the spot.
  The Devices page asks for the PIN (twice) when "Pair a phone" is pressed and none is set.
- *Recovery when the hub is lost (fallback, for a phone without a PIN: paired before this rule,
  or the PIN never arrived):* with no PIN stored and the hub unreachable (neither the frame
  nor the control link connected, counted from the app start if it never connected) for 2 minutes
  or more, the 15 s hold opens "Forget this hub?" (default "Keep") instead of the PIN message;
  "Forget this hub" unpairs the phone (as the Setup Unpair does), which unlocks it, so it can be
  paired again from Management. Under 2 minutes the message adds that holding again will offer
  it. With a PIN stored nothing changes.
- *Wrong PINs:* five wrong PINs block the pad for 5 minutes; every further wrong PIN after the
  block doubles it (10, 20, 40 minutes, at most 24 hours). The counters and the end of the block
  are saved on the phone, so restarting the app does not reset them; a right PIN clears them.
  Unpairing clears them, and the stored PIN hash, too.

**The PIN on the hub.** `<data>/tech_pin.json` (mode 600, inside `data/`, which git ignores) holds
`{"salt":b64,"iter":100000,"hash":b64}`: PBKDF2-HMAC-SHA256 of the PIN's ASCII digits, a random
16-byte salt, 100 000 rounds, a 32-byte key; base64 is the standard alphabet with padding. The
PIN itself is never stored or logged. Management endpoints (a session, section 15.5):

| Request | Effect |
| --- | --- |
| `GET /api/tech-pin` | `{"set":true}` or `{"set":false}` |
| `POST /api/tech-pin` `{"pin":"482915"}` | Sets or changes the PIN; 400 unless it is 4 to 8 ASCII digits |
| `DELETE /api/tech-pin` | Clears it |

**Distribution.** `rppg/ctrl/phone` is not retained (a command acts once), so the hash has its
own topic, `rppg/ctrl/phone_pin`, QoS 1, **retained**, published by the hub:
`{"pin":{"salt":"AAECAwQFBgcICQoLDA0ODw==","iter":100000,"hash":"hp5sg1DF..."}}` or `{"pin":null}`.
The hub publishes it when the PIN changes and after every (re)connect to the broker (so a PIN
that was cleared on a hub whose broker lost its state is cleared on the phones too). A phone
subscribes on every connect, stores a valid record (iterations 1000 to 1 000 000) and verifies
with `PBKDF2WithHmacSHA256` and a constant-time compare. The test vector for both
implementations: PIN `1234`, salt bytes `00 01 ... 0f`, 100 000 rounds give hash
`hp5sg1DFvrCsw5n7qsO2DSIEM4lrJqZHc00NjxWG4fo=`.

The phone reports `settings_locked` and `unlocked_until` in `rppg/phone/health` (section 8).
The Android OS can additionally pin the app (Settings, Security, Pin app), which stops the
Home and Recents buttons; the app cannot switch that on itself, so it is a setup step on the
kiosk phone.

### 15.8 Display pairing **(proposed)**

The Display (the kiosk page, shown by the Display app, 15.8.1, or a browser on the hub's own
machine) has a screen and, for the demo, a game controller, but no keyboard. It therefore **shows** a one-time code and Management **types** it.
Why, and the threat model: docs/SECURITY.md (step 7). Order of setup: Hub, Management logs in,
Management adds the Display, Management adds the Camera.

**Flow.**

1. The screen opens `/kiosk`. Without a valid `rppg_display` cookie (and without a Management
   session) the hub answers 307 to `/display-setup`, so a first boot lands in setup.
2. **Choose the hub.** `/display-setup` (static) calls `GET /api/display/hubs` (loopback only):
   `[{"hub_id":"3fa2c1d0","name":"plutoniumhost","address":"192.168.88.10","port":8443,"http":8080,
   "short_fp":"3fa2 c1d0","pairing":false,"this_machine":true}, ...]`. The first entry is this hub
   (`this_machine`); the others are the hubs this hub's own mDNS browser sees (`_rppg._tcp.local.`,
   section 15.3, `id` and `pair` from the TXT records; cached, a browser cannot do mDNS itself).
   `POST /api/display/rescan` clears the cache and browses again. `--no-mdns` turns the browsing
   off, and the list then holds only this hub.
3. **Ask.** Choosing a hub: `POST /api/display/request {"hub_id":"3fa2c1d0"}` (loopback only). For
   this hub the answer is `{"state":"waiting","code":"483920","expires_ms":...,"hub_id":...,
   "hub_name":...,"short_fp":"3fa2 c1d0"}` and the cookie `rppg_dreq=<random>` (HttpOnly,
   SameSite=Strict, `Path=/api/display`, 5 minutes), which lets this screen poll its own request.
   The code is valid for 5 minutes and single use; at most 4 requests wait (the oldest goes); asking
   again replaces this screen's earlier request. For a hub on another machine: **501** "not built"
   (see below); an unknown id: 404.
4. **Show.** The screen shows the code in large type and the short fingerprint, and says: "Enter
   this code in Management: Devices, Kiosk screen, Add a screen, and check the fingerprint matches."
5. **Management.** The Devices page, Kiosk screen: "Add a screen" opens a field for the code;
   `POST /api/displays/lookup {"code":"483920"}` (Management) answers
   `{"name":"Display on plutoniumhost","address":"127.0.0.1 (this machine)","requested_ms":...,
   "expires_ms":...,"short_fp":"3fa2 c1d0"}` so the person can compare the fingerprint with the
   screen, then `POST /api/displays/approve {"code":"483920"}` answers
   `{"ok":true,"id":"k3","name":...}`. A wrong code is 404 `{"error":...,"left":n}`; the fifth
   wrong code drops all waiting requests and blocks lookups for 60 s (429 with `Retry-After`,
   `wait_s`); the code must be six digits (400).
6. **Token.** On approval the hub makes 32 random bytes (43 base64url characters), stores only
   their SHA-256 in the `displays` table (`id`, `name`, `address`, `token_sha256`, `created_ms`,
   `last_seen_ms`, `revoked`, `setup_pending`; a table of its own, not `devices`) and keeps the
   token in memory for 60 s. The screen polls `GET /api/display/status` (loopback, with
   `rppg_dreq`): `{"state":"waiting","code":...}` until approved, then once
   `{"state":"paired","id":"k3","hub_name":...,"short_fp":...}` with
   `Set-Cookie: rppg_display=<token>; HttpOnly; SameSite=Strict; Path=/; Max-Age=34560000` (400
   days) and `rppg_dreq` cleared. The token is never in a body or on the screen; page scripts
   cannot read it. Anything else is `{"state":"none"}` (expired, taken, unknown). The setup page
   then goes to `/kiosk`.
7. **Use.** `rppg_display` is checked only from loopback and only for the Display role (15.5):
   `/kiosk`, `GET /api/broker` (the `display` MQTT login), `/picture` pictures (rechecked every
   2 s, so a removed display stops at once), `GET /api/pair` code and `/api/pair/qr.svg` while
   shown on the kiosk, and `POST /api/display/leave`. It never counts for Management or for
   `/ingest`. Every `GET /api/display/status` with a valid token also sets `last_seen_ms`.
   The kiosk page asks `status` every 3 s.

**Leaving.** `POST /api/display/leave` (paired Display) revokes the token and clears the cookie.
The kiosk page calls it, and goes to `/display-setup`, when
a) a controller's B button is held 5 s (a bar appears after 1 s; letting go cancels), or Start and
Back are held together for 5 s;
b) `status` says `"return_to_setup":true`, which Management sets with
`POST /api/displays/<id>/setup`; or
c) `status` says `"state":"none"`, which is what a removed display gets
(`DELETE /api/displays/<id>`, which revokes the token and also clears `setup_pending`; the answer
also clears the stale cookie). A removed display still knows its hub, so the page goes to
`/display-setup?hub=self` and shows a new code at once; it can be paired again from Management
without a controller. `DELETE /api/displays` (Management's "Clear all") does this to every display
and also empties the list: `{"ok":true,"cleared":2}`. a) and b) go to the plain `/display-setup` (choose a hub).
`GET /api/displays` (Management) lists `[{"id":"k3","name":...,"address":...,"created_ms":...,
"last_seen_ms":...,"revoked":false,"setup_pending":false,"video":false,"online":true,"screen":null}]` (`online` = heard from in the
last 15 s). Each entry also has `"screen":{"w":1280,"h":720}`, the window size its kiosk page last
reported, or `null`: the page adds `?w=<innerWidth>&h=<innerHeight>` to its
`GET /api/display/status` poll (not when framed in Management); both must be integers from 200 to
8000, else they are ignored. The hub keeps the size in memory only. Management's previews draw the
shape of the screen heard from last: 16:9 (1280 x 720) from width / height 1.55, else and when
unknown 4:3 (1024 x 768), the same choice as the kiosk page's own. A paired display that opens `/display-setup` is offered "Open the kiosk" and "Pair
again" (which leaves).

**Controller bindings** (browser Gamepad API, "standard" mapping, polled with
`requestAnimationFrame`; `hub/web/display-nav.js`, tested with `node --test hub/web/display-nav.test.mjs`):

| Input | Setup page | Kiosk page |
| --- | --- | --- |
| D-pad up or down (the sticks do nothing) | move the focus (first repeat after 0.4 s, then every 0.14 s) | |
| A (button 0) | choose | |
| B (button 1) | back (from the code screen to the list) | held 5 s: return to setup |
| Start + Back (buttons 9 + 8) | | held 5 s: return to setup |
| Arrow keys, Enter or Space, Escape or Backspace | the same as D-pad, A, B | |
| Touch, mouse | tap an item | |

Chromium and WebKitGTK report a controller to a page only after a button was pressed on it, so the
first press wakes it; the footer of the setup page says whether one was found. The controller stands in for
the touchscreen of a real kiosk.

**A hub on another machine** is paired by the Display app itself (below), not by the local hub:
the hub's own list endpoints (`/api/display/hubs`, used by the old browser page) still show other
hubs, and `POST /api/display/request` with another hub's id still answers 501 because *this* hub
cannot act for it. A Display on a third machine connects to the hub it wants over TLS and asks
that hub.

### 15.8.1 The Display app (pinned TLS)

`display-app/` is a Tauri program that is the kiosk screen: full screen, no decorations, pointer
hidden, one window. It uses `client-core/` (certificate pin, local proxy, mDNS, stored choice)
like the Management app (15.9); docs/SECURITY.md step 9 has the reasoning. Flow:

1. **Hub choice (the app's own page).** The hubs seen by mDNS (`_rppg._tcp.local.`, 3 s), with
   name, address, `id` and `pair` (TXT, 15.3), driven by controller, keyboard or touch (the logic
   of `display-nav.js`, copied to `display-app/ui/nav.js`; a test keeps the two equal). The app
   also probes `https://127.0.0.1:8443`: a hub whose id equals the one of that certificate is
   marked **This machine**, listed first (added if mDNS did not announce it), and connected to
   through `127.0.0.1:8443`, so the hub sees a loopback peer and the camera picture works as on
   a browser on the kiosk. A saved hub is offered first ("Use <name>").
2. **Fingerprint.** The app connects to the chosen hub's TLS port, takes the leaf certificate (an
   announced `id` that is not its first 8 hex characters is refused), and shows the first 8 hex
   characters large (`f7ed 46fc`) and all 64 in groups of 4. The person compares with Management's
   Devices page and chooses "They match" (the highlighted choice is the safe one, "go back").
   The app connects once more pinned to that exact certificate, stores
   `{name, host, addr, port, fingerprint, http_port, wss_port}` as `hub.json` in its data folder
   (`~/.local/share/vn.hust.rppg.display/` on Linux) and forgets any token of a previous hub.
3. **Pairing.** The window loads `/display-setup?hub=self` from the proxy. This is the hub's own
   setup page with the list of hubs skipped: it reads `GET /api/display/status`; `paired` goes
   to `/kiosk`, `waiting` shows the code, otherwise `POST /api/display/request {"hub_id":"self"}`
   (the id of the hub itself is also accepted) and shows the 6-digit code and the short
   fingerprint, exactly as 15.8 steps 3 to 6. Management approves; the token comes as the
   `rppg_display` cookie on the status answer **to the proxy**, which writes it to `display-token`
   (mode 600) in the data folder and adds it to every later request; the webview never gets it.
   A code that ran out is replaced by a new one. A hub that does not answer: the page retries
   every 4 s.
4. **Kiosk.** The page goes to `/kiosk`. Its MQTT goes to `ws://127.0.0.1:<port>/mqtt` (the
   proxy rewrites `ws_url` of `GET /api/broker`) and from there over TLS to the broker's 9443
   listener, pinned to the same certificate; `/picture` goes to the hub's 8443 listener with the
   token (a hub on another machine sends the face points only).
5. **Back to setup.** Held B for 5 s, Start+Back and Management's "Return to setup" end with
   the page navigating to the plain `/display-setup` (after `POST /api/display/leave`). The window takes that navigation over: it loads the app's own
   hub choice instead, and the proxy drops the stored token when the hub clears the cookie.
   `/display-setup` with `?hub=self` is the only form that reaches the hub; a display that
   Management removed uses it, so it shows a new code of the same pinned hub instead of the list.
6. **Failure.** Another certificate at the pinned address: a full-screen warning with no way on
   except "press A to return to setup" (a controller's A or B, Enter or Escape). A hub that does
   not answer: a "does not answer" page that retries every 5 s and can be left the same way.

Hub side of a remote Display (`tests/security_e2e.rs`, `a_display_on_another_machine_pairs_and_works_over_tls`):
over the TLS port from a non-loopback address, request, status, token use (`/kiosk`,
`/api/broker`, `/api/display/leave`) work; the same requests on the plain port from that address
are refused (403 or 401, the kiosk page redirects); Management's APIs stay closed to the token; a
`/picture` socket on the TLS port from that address gets `"picture": false` unless Management
switched the video on for that screen. The address recorded
for such a display reads `<ip> (over TLS)` and its name `Display at <ip>`.

### 15.9 Management app (pinned TLS) **(proposed)**

`management-app/` is a Tauri program for the laptop: the Management pages in a window whose
connection to the hub is only TLS pinned to the hub's certificate (docs/SECURITY.md). The hub
serves it nothing special; it is an ordinary Management client on the TLS port.

- **Hub side.** The 8443 listener serves the same routes as 8080 (login, the Management pages,
   the APIs, `/picture`; `tests/security_e2e.rs`, `management_works_over_tls`).
  The cookie `rppg_session` has no `Secure` flag, so it works on both ports. The broker adds
  `listener 9443` (protocol websockets, the hub's certificate and key, `kiosk/mosquitto/`), announced
  as TXT `wss=9443` and as `wss_port` of `GET /api/broker`.
- **First run.** The app lists hubs from mDNS (or takes `address:port`), connects to the TLS port,
  reads the leaf certificate and shows its fingerprint; the person compares it with the one on the
  kiosk's Display setup page (or the hub's console) and confirms. A TXT `id` that is not the start
  of the certificate's fingerprint is refused. The choice `{name, host, port, fingerprint}` is
  stored; later connections accept exactly that certificate (SHA-256 of the DER leaf; no name or
  expiry check, handshake signature checked) and a different one is refused with a warning page.
- **Local proxy.** The window loads `http://127.0.0.1:<random port>/`. The proxy forwards HTTP to
  `https://<host>:8443` (Host, Origin and Referer rewritten, the app's own cookie removed,
  `Set-Cookie` without `Domain` and `Secure`, `Location` to the hub made relative), `/picture`
  to `wss://<host>:8443/picture`, and `/mqtt` to `wss://<host>:9443`. It rewrites `ws_url` in the
  `/api/broker` answer to `ws://127.0.0.1:<port>/mqtt`, so the pages are unchanged. Only
  loopback peers with `Host: 127.0.0.1:<port>` and the cookie `rppg_app=<run secret>` (set by a
  one-time start URL) are served; `GET /__app` answers `{"app":true,...}` with the hub's build
  (16.5). The proxy also sends the app's `X-Rppg-Build` (16.2).
- **Address refresh.** Connections dial the stored address. A background lookup every 60 s (one 3 s browse of `_rppg._tcp`), and one after a failed connection (at most every 5 s, the request retried once), takes `addr`, `port`, `http` and `wss` from the service whose TXT `id` is the pinned id and stores them in the app's file; other ids are ignored, and the pin still decides on every connection. Not done for a hub on this machine (loopback).

## 16. Build cards **(proposed)**

Every part says what it was built from, in a small card signed on the laptop. The hub lists the
parts in Management and can refuse phones and Displays built before a chosen release.

### 16.1 Card

Made by `node tools/stamp.mjs [role-arch ...]` before a build (default: `hub-x86_64`,
`display-x86_64`, `management-x86_64`, `phone-any`). The card is one line of JSON text:

```json
{"v":1,"role":"hub","arch":"x86_64","version":"0.2.0","commit":"<40 hex>","dirty":false,"built_ms":1798110000000,"proto":1,"release":1}
```

- `role`: `hub`, `display`, `management` or `phone`. `arch`: `x86_64`, `aarch64` or `any` (the
  phone: `any`).
- `proto`: number of the wire protocol. `release`: rollback number, raised by hand when older
  builds must no longer be accepted.
- `release`, `proto` and `version` live in one file, `release.json` at the repository root.
- `dirty`: any uncommitted change to tracked files, or untracked files, under the paths that role
  is built from. They are listed once, in `build-info/sources.json`, for `stamp.mjs` and for the
  builds (files that builds write themselves, under `gen/`, do not count).
- Signature: Ed25519 over the bytes `rppg-build-card-v1\n` + the card text (the exact bytes,
  never serialised again).
- File (git-ignored): `build-card/<role>-<arch>.json` = `{"card":"<card text>","sig":"<base64,
  standard, padded>"}`.
- Private key: the file named by `RPPG_BUILD_KEY`, default `<home>/.rppg/build-key.pem` (PKCS#8
  PEM, Ed25519). Never printed, copied, committed or sent to the kiosk. `stamp.mjs` without it, or
  with a key that does not match the public one: an error, nothing written.
- Public key: `build-info/build-key.pub.pem` (committed).
- A build without a card file, or (when git is available at build time) whose card is for another
  commit than `HEAD` or has a `dirty` that differs from the tree now, embeds an **unsigned** card (`sig` empty) with what is known (commit
  `unknown` without git) and prints a build warning. A build never fails for lack of a card.
- `test-vectors/build-card.json`: a card and header signed with a throwaway key, for tests.

### 16.2 Envelope: header `X-Rppg-Build`

base64url without padding of the JSON
`{"card":"<card text>","sig":"<base64 or empty>","os":"Debian 13","arch":"x86_64"}`; at most 2048
characters. `os` and `arch` are read at run time and are **not** signed.

- Phone: on the `/ingest` WebSocket handshake request.
- Display and Management apps: the local proxy (15.9) adds it to every request to the hub,
  `/picture` included (not to the broker), and removes any such header coming from the page.
- Hub: on every response of the TLS listener.

### 16.3 Verdict

`valid` (the signature holds, the role is the expected one, the card's `arch` is `any` or equals
the reported `arch`), `missing` (no envelope, or an empty `sig`), otherwise `wrong`.

### 16.4 Hub

- Keeps in memory the newest envelope per role and device id (`d…`, `k…`), Management by session,
  with the time last seen.
- `GET /api/versions` (Management): `{"min_release":0,"parts":[{"role","id","name","os","arch",
  "version","commit","dirty","built_ms","proto","release","verdict","last_seen_ms","online",
  "below_min"}]}`, the hub first. The card's fields are `null` where no card was sent. A
  Management session without an envelope is named `Browser`.
- `POST /api/versions/min {"release":N}` (Management): only upwards and at most the hub's own
  release, and only if the hub's own card is `valid`; otherwise 409 with `{"error":...}`. Stored
  in the hub's database. Default 0: nothing is refused.
- `rppg-hub --data <dir> --min-release N`: sets it, also downwards, at the hub's console, then
  exits. A running hub follows at once.
- With a minimum above 0, a phone on `/ingest` or a paired Display (its `/kiosk`, `/api/broker`,
  `/picture`, `/api/display/status`) whose card is not `valid` or whose release is below the
  minimum is refused: HTTP 426 `{"error":"outdated","min_release":N}`; `/kiosk` answers 426 with
  a plain page, "This screen's app is too old for the hub. Ask the staff to update it.";
  `/api/display/status` answers 200 `{"state":"outdated","min_release":N}`. `/ingest` from
  loopback on the plain port (simulators, tools) is exempt. Management is never refused (it is the
  way to repair things), only shown.
- An open `/ingest` link or `/picture` socket is checked again every 1.5 s and closed when the
  minimum has passed it.

### 16.5 A hub that went back, seen by the apps

The local proxy checks the hub's header, keeps the highest `valid` release seen for that pinned
hub in the app's `hub.json` (`highest_release`), and reports in `GET /__app`:
`"hub_build":{"verdict","version","commit","release","highest_release","rolled_back"}` (`null`
before the hub has answered). `rolled_back`: a highest release is known and the hub now shows a
lower one, or no valid card. A warning only (the Versions card of the Devices page shows it).

# Camera heart rate check-in station: development plan

Dec 18, 2026 · @Hung

## What you will have on report day

By Friday 8 January 2027 (report date still to confirm) you will have a working check-in station, at least 5 volunteer recordings with a finger sensor reference, result tables and figures, a report and a talk with a live demo. The work runs 21 days, from Saturday 19 December, with three checkpoints (gates) that switch to a simpler fallback if a part is late.

This plan turns the design page [Camera heart rate project plan](https://claude.ai/artifact/TYq5zccjLJf3gR9C8Khyng) into build steps. The design page says what to build and why; this doc says in what order, how to test each part, and what to do when a part is stuck. The design page’s day labels are one day off (19 December 2026 is a Saturday and 8 January 2027 is a Friday); the dates here are correct.

**How to read the day plan (section 6):** each day has four parts. *Build* is a tick list. *Test* says what to run and what you should see. *Done when* is the bar for moving on. *If stuck* is the fallback.

**Time budget:** about 5 to 6 hours a day until 3 January, then 2 to 3 hours a day around exams. Other things in the same weeks: the EEG mini-project (around 20 December), thesis class registration (closes 3 January, 14:00), the IRIS application (closes 8 January, aim to send it before 4 January), and exams from Monday 4 January. The plan front-loads the build for this reason.

### What to cut first if you fall behind

| Priority | Part | If cut, the report says |
| --- | --- | --- |
| Must | Hub receives frames, stores sessions, publishes heart rate over MQTT | (never cut) |
| Must | Finger sensor reference on the hub’s clock | (never cut) |
| Must | Python signal chain, at least 5 volunteer recordings, JPEG quality sweep | (never cut) |
| Should | Kotlin phone app with exposure and white balance locked | Python stand-in used; auto exposure named as a limit |
| Should | Rust signal chain checked against Python | Hub runs the Python chain for that step |
| Should | L2 and L3 levels, live network tests with speed caps and netem | Only L1 quality sweep; L3 computed in replay |
| Could | Galaxy Fit 3 comparison | Finger sensor only |
| Could | 60 min endurance run, battery runs | Short runs only |
| Could | NPU face detection | Future work |

Cut from the bottom up. The smallest project that still answers the question is: phone stand-in, hub, finger sensor, 5 recordings, and the JPEG quality sweep.

## Things still to confirm

Six facts are still open; the first five take about an hour on Saturday 19 December and change how later days run.

| Question | Why it matters | How to check | By |
| --- | --- | --- | --- |
| Hub CPU: i5-7500U or i5-7200U? | Sets how many JPEGs per second the hub can decode at L1 | On the hub: `lscpu \| grep 'Model name'` | 19 Dec |
| Hub network port: 100 Mbit/s or 1 Gbit/s? | At 100 Mbit/s the cable is never the limit for one phone, but note it | `cat /sys/class/net/<port>/speed` (100 or 1000) | 19 Dec |
| Which Wi-Fi access point does the phone join, and does its traffic pass through the hEX S CPU? | Speed caps on the hEX S only work if they do | On the hEX S, add a test simple queue for the phone’s address, run a large download on the phone, and watch the queue’s byte counter rise | 19 Dec |
| Galaxy Fit 3: how often is workout heart rate stored, and in what file? | Decides whether the watch can be compared every 15 s or only per condition | Record a 5 min workout, sync, Samsung Health > Settings > Download personal data, open the heart rate file | 19 Dec |
| Finger sensor kit (MAX30102 + ESP32) still assembled, with its code? | It is the main reference; everything waits on it | Power it, open the serial monitor, see a pulse wave | 19 Dec |
| Report and talk date, length, and whether a live demo is allowed; whether filming classmates needs more than a written consent form | Sets the last week and the consent form | Ask the lecturer | 21 Dec |

Write the answers at the top of `docs/SETUP.md` in the code folder so every later step uses the same facts.

## One-time setup

All setup fits in Saturday 19 December if Android Studio’s download starts first, since it is the slowest step. The whole system stays on your own local network with no internet path, so anything the pages need (such as the MQTT JavaScript library) must be saved on the hub, not loaded from the web.

### Network (MikroTik hEX S)

- [ ] Save a backup before changing anything: in a terminal on the router, `/export file=before-rppg`.
- [ ] Give the hub, laptop, phone and ESP32 fixed addresses: IP > DHCP Server > Leases > Make Static for each. Write the four addresses in `docs/SETUP.md`.
- [ ] For speed caps later: the default firewall has a FastTrack rule, and FastTracked traffic skips simple queues. Add an accept rule for the phone’s address above the FastTrack rule (or turn FastTrack off during tests).
- [ ] Test queue: Queues > Simple Queues, target = phone address, max-limit 8M/8M. Leave it disabled until the network tests.

### Hub (kiosk PC, Debian)

1. Packages: `sudo apt install build-essential pkg-config git mosquitto mosquitto-clients chrony sqlite3 sysstat ethtool iproute2 adb`
2. Rust: install with rustup from rustup.rs, then `rustc --version`. The first build of a web server in Rust takes several minutes on a 2-core CPU; later builds are quick.
3. Mosquitto: create `/etc/mosquitto/conf.d/rppg.conf` with the lines below, then add one user per device with `sudo mosquitto_passwd -c /etc/mosquitto/passwd hub` (and without `-c` for `phone`, `esp32`, `laptop`), then `sudo systemctl restart mosquitto`.

```
listener 1883
protocol mqtt
listener 9001
protocol websockets
allow_anonymous false
password_file /etc/mosquitto/passwd
```

4. Time server: create `/etc/chrony/conf.d/lan.conf` with `allow <your LAN, for example 192.168.88.0/24>` and `local stratum 8` (so the hub serves time with no internet), then `sudo systemctl restart chrony`.
5. Folders: `sudo mkdir -p /srv/rppg/sessions` and give your user ownership.
6. Firewall, if one is on: allow ports 8080 (web and frames), 1883 and 9001 (MQTT), 123/udp (time) from the LAN only.

**Test:** on the laptop, `mosquitto_sub -h <hub> -u laptop -P <password> -t 'rppg/#' -v`; on the hub, `mosquitto_pub -u hub -P <password> -t rppg/log -m hello`. The laptop prints `rppg/log hello`. On the hub, `chronyc tracking` shows a stratum and no error.

### Laptop

- [ ] Python 3.11 or newer in a virtual environment inside `analysis/`: `numpy scipy pandas matplotlib opencv-python mediapipe paho-mqtt websocket-client`. Save them in `analysis/requirements.txt` with versions.
- [ ] Android Studio (stable), with the Android SDK it offers. On Windows, also Samsung’s USB driver.
- [ ] Git, and Claude Code pointed at the code folder.
- [ ] Optional: a copy of rPPG-Toolbox, only to compare your POS output with a published one.

### Phone (Galaxy S23)

- [ ] Settings > About phone > Software information > tap Build number 7 times; then Developer options > USB debugging on.
- [ ] Plug into the laptop, accept the computer’s key, and run Android Studio’s empty template app on the phone. This proves the whole toolchain before any real code.
- [ ] A phone stand at a fixed height and a charger cable long enough to stay plugged in.

### Finger sensor (ESP32 + MAX30102)

- [ ] Arduino IDE or PlatformIO with the SparkFun MAX3010x library and PubSubClient (MQTT).
- [ ] PubSubClient’s default packet limit is 256 bytes, too small for a batch of 25 samples: call `setBufferSize(1024)`.
- [ ] Time: the ESP32’s built-in SNTP (`configTime`) pointed at the hub’s address.

### Galaxy Fit 3

- [ ] Paired to the phone that runs Samsung Health, network time on, a short test workout recorded and downloaded (section 2).

## Code layout and the message format

One code folder holds every part, and one file, `docs/PROTOCOL.md`, is the contract between them. Freeze version 1 of that file on Sunday 20 December. After that, any change bumps the version number and is made on the phone, hub and Python sides on the same day.

### Folder layout

```
rppg-checkin/
  README.md
  docs/
    PROTOCOL.md          frame format, MQTT topics, region point lists (the contract)
    SETUP.md             addresses, passwords location, confirmed facts
    session-checklist.md
    consent-form.md
  phone/                 Android Studio project, Kotlin, one screen
    .../MainActivity.kt      preview, regions drawn, status line
    .../CameraController.kt  CameraX, exposure and white balance lock, timestamps
    .../FaceTracker.kt       "face points for this frame" interface + MediaPipe version
    .../FramePacker.kt       builds L1, L2, L3 messages
    .../Links.kt             WebSocket sender, MQTT, time ping
  hub/                   Rust
    src/main.rs
    src/proto.rs         read and write frame messages
    src/ingest.rs        WebSocket route, sequence checks, time pings
    src/regions.rs       region polygons, skin mask, colour averages
    src/signal.rs        resample, POS, CHROM, filter, spectrum, quality
    src/mqtt.rs
    src/store.rs         SQLite, CSV files, master recorder
    src/replay.rs        re-run a stored master at other settings
    src/web.rs           kiosk page, admin page, downloads
    web/                 kiosk.html, admin.html, mqtt.min.js (saved locally)
    tests/golden/        CSV outputs from Python to compare against
  esp32/                 finger sensor sketch
  analysis/              Python
    rppg_ref/            reference signal chain
    tools/               fake_phone.py, check_session.py, fit3_import.py
    scripts/             01_rust_vs_python.py ... 40_figures.py
    requirements.txt
  test-vectors/          one sample message per level + its expected fields
  data/                  not in git: sessions/, fit3/, results/
  report/                figures/, report draft, slides
```

### Frame message, version 1

One binary WebSocket message per frame, numbers little-endian. Text WebSocket messages on the same connection carry only the time ping (below).

| Offset (bytes) | Field | Type | Meaning |
| --- | --- | --- | --- |
| 0 | magic | 2 bytes "RP" | Rejects anything that is not a frame |
| 2 | version | u8 | 1 |
| 3 | level | u8 | 1, 2 or 3 |
| 4 | seq | u32 | Frame counter; a gap means a lost frame |
| 8 | t0\_capture\_ns | i64 | Capture time, phone wall clock, nanoseconds since 1970 |
| 16 | t1\_points\_ns | i64 | Face points finished |
| 24 | t2\_send\_ns | i64 | Message sent |
| 32 | width, height | u16, u16 | Size of the full frame |
| 36 | jpeg\_quality | u8 | 0 for L3 |
| 37 | flags | u8 | bit 0 = face found; no face means no points and no payload |
| 38 | n\_points | u16 | Number of region outline points |
| 40 | points | n × (u16 x, u16 y) | Pixel positions in the full frame |
| 40 + 4n | crop\_x, crop\_y | u16, u16 | Crop corner in the full frame (L2; zero otherwise) |
| 44 + 4n | payload | rest of message | JPEG (L1, L2) or 3 regions × (R, G, B as f32, pixel count as u32) = 48 bytes (L3) |

The phone camera stamps frames on the phone's "time since boot" clock. Convert once per frame: wall time = phone wall clock now − (time since boot now − frame stamp). The hub stores both the phone's time and the time corrected by the measured clock offset.

**Region points:** write the exact MediaPipe face mesh point numbers for the forehead and each cheek into `PROTOCOL.md`, taken from MediaPipe's published face mesh map. Python, Rust and the phone all read that one list, so the regions match on every side.

### Time ping

Every 5 s the phone sends `{"type":"ping","t_phone_send":...}`; the hub answers `{"type":"pong","t_phone_send":...,"t_hub_recv":...,"t_hub_send":...}`. The phone computes the offset and round trip as on the design page and keeps the estimate from the shortest round trip of the last minute. It publishes that offset in `rppg/phone/health`.

### MQTT messages

Topics are as on the design page. Payloads are small JSON objects, for example:

```
rppg/ctrl/config   {"level":1,"jpeg_q":95,"res":"640x480","fps":30,"detector":"gpu","algo":"pos","win_s":15,"master":true}
rppg/ctrl/session  {"cmd":"start","session":"20261230_V03","condition":"still_lit"}
rppg/hub/hr        {"t":1767071234000,"bpm":72.4,"quality":"good","snr_db":4.1,"level":1,"algo":"pos"}
rppg/ref/ppg       {"t_first":1767071234000,"red":[...25 values],"ir":[...25 values]}
```

### Test vectors: catching format bugs without the phone

`fake_phone.py` writes one sample message per level into `test-vectors/`, with a JSON file of the fields it put in. The Rust tests read each message and must get the same fields; the phone app gets a small test that packs the same values and must produce the same bytes. Byte order and offset mistakes show up here in seconds instead of as strange heart rates a week later.

## Build order and milestones

The parts are built in the order data travels, so every day ends with something you can run: first the message format and a fake phone, then the hub, the finger sensor, the real phone, the Python reference, and only then the Rust signal chain that must match it.

*Chart: Three checkpoints come before exams start on 4 January (build plan · 8 work blocks, 3 gates, exams and report day)*

Each gate is a decision on a fixed date: either the part works, or the plan switches to its fallback (section 10). All recording ends before exams start.

1. **M0, Sat 19 Dec:** setup done, open facts confirmed, empty app on the phone.
2. **M1, Mon 21 Dec:** fake phone to hub, finger sensor on MQTT, one stored session on one clock.
3. **M2, Wed 23 Dec (Gate 1):** the real phone sends frames, face points and capture times to the hub.
4. **M3, Fri 25 Dec:** Python gives sensible heart rate against the finger sensor on your own master.
5. **M4, Mon 28 Dec:** Rust signal chain and kiosk screen show live heart rate.
6. **M5, Wed 30 Dec (Gate 2):** Rust within 0.5 bpm of Python on every window; L2, L3, replay and pilot done.
7. **M6, Fri 1 Jan (Gate 3):** at least 5 volunteer masters with a complete reference.
8. **M7, Sun 3 Jan:** sweeps and live runs done, every result table filled.
9. **M8, Thu 7 Jan:** report, slides and demo rehearsed.

## Day-by-day plan

Week 1 builds every part to the point where data flows end to end; week 2 makes the signal chain trustworthy and records volunteers; week 3 runs the tests and writes. Write the report’s background and design chapters in the evenings of week 2, since they do not depend on results.

### Week 1: data flows end to end

#### Sat 19 Dec: setup and confirmations

Build

- [ ] Start the Android Studio download first.
- [ ] Close the confirmation table (section 2).
- [ ] Set up the router, hub, laptop, phone and finger sensor (section 3).
- [ ] Create the code folder with the layout from section 4; Claude Code drafts `docs/PROTOCOL.md` v1, you read every field.
- [ ] Record the 5 min test workout on the Galaxy Fit 3 and download it.

Test: MQTT message from hub appears on the laptop; Android Studio’s empty app runs on the S23; `lscpu` and port speed noted.

Done when: confirmation table filled, MQTT works across the network, empty app on the phone.

If stuck: Android Studio not installed by evening? Move the empty-app test to Sunday morning; nothing else waits on it.

#### Sun 20 Dec: fake phone and hub skeleton

Build

- [ ] `fake_phone.py`: reads the laptop webcam (or a video file), finds face points with MediaPipe’s Python package, packs L1 messages exactly as `PROTOCOL.md` says, sends them over WebSocket, and writes the three test vectors.
- [ ] Hub `proto.rs` with tests on the test vectors.
- [ ] Hub `ingest.rs`: WebSocket route `/ingest` that checks magic, version and sequence, logs size and delay, and answers time pings.
- [ ] Hub `mqtt.rs`: publishes `rppg/hub/stats` every second and an online status with an “offline” last will.
- [ ] Freeze `PROTOCOL.md` v1.

Test: `cargo test` passes on all three vectors. With `fake_phone.py` running, the hub log shows about 30 frames per second, no sequence gaps, and frame sizes in the tens of kilobytes; `mosquitto_sub -t rppg/hub/stats` shows the frame count rising.

Done when: the fake phone streams to the hub for 10 minutes with no gaps.

If stuck: if the EEG mini-project is due this weekend, do the fake phone today and move the hub MQTT part to Monday.

#### Mon 21 Dec: finger sensor, clocks and storage

Build

- [ ] ESP32: reuse the sensors-course code; add Wi-Fi, MQTT, and time from the hub. Publish `rppg/ref/ppg` every 250 ms (25 red and 25 infrared samples with the time of the first), `rppg/ref/hr`, and an online status with last will.
- [ ] Hub `store.rs`: SQLite tables for sessions, conditions, heart rate results and events; one folder per session with `frames.bin` (every message as received, each with its length in front), `frames_meta.csv`, `ref_ppg.csv`, `events.csv`, `config.json`.
- [ ] Hub subscribes to the finger sensor and session commands; start and stop with `mosquitto_pub` for now.

Test: a 2 min session gives a folder with about 3,600 frames and about 12,000 finger samples. The ESP32’s sample times and the hub’s receive times differ by well under a second. Tap test: tap the finger sensor in front of the webcam; the spike in the finger trace and the movement in the video line up within a frame or two.

Done when: one stored session holds frames and finger data on one clock (milestone M1).

If stuck: ESP32 time sync fails? Stamp batches on arrival at the hub for now and note the extra error; fix before volunteers.

#### Tue 22 Dec: phone app, camera and face points

Build (Claude Code writes the Kotlin; you build, install and check)

- [ ] Camera at 640×480, 30 fps, preview on screen, frame timestamps printed to the log.
- [ ] Exposure and white balance locked after a 2 s warm-up with the lamp on the face.
- [ ] MediaPipe Face Landmarker on the GPU, live-stream mode; the three regions drawn on the preview.

Test: the log shows close to 30 frames per second and the face points time per frame (write down the number; do not assume it). The regions follow your face. Lock check: hold a sheet of white paper in view and move your hand near it; the paper’s brightness in the log stays flat. Without the lock it jumps.

Done when: regions track the face at close to 30 fps with exposure and white balance held.

If stuck: the build fails? Give Claude Code the full Gradle error. Still red at noon on Wednesday: go to the fallback below.

#### Wed 23 Dec: phone app, sending (Gate 1)

Build

- [ ] L1 packer; check one packed message by parsing it with `fake_phone.py`’s reader.
- [ ] WebSocket sender to `ws://<hub>:8080/ingest` with reconnect and a 1 s send buffer; time ping every 5 s.
- [ ] MQTT: listen to `rppg/ctrl/config`, publish `rppg/phone/health` every second.

Test: hub log shows phone frames at 28 fps or more, no parse errors, and a clock offset and round trip per ping.

**Gate 1, end of Wed 23 Dec:** frames with face points and capture times from the phone reach the hub, and finger data shares the clock. If not, run `fake_phone.py` as the phone from now on, reading the phone’s camera through the IP Webcam app, and name automatic exposure as a limit. The rest of the plan does not change, because the message format is the same.

#### Thu 24 – Fri 25 Dec: Python reference chain and your first master

Build

- [ ] `rppg_ref`: read `frames.bin`, decode, regions from points, skin mask, colour averages, resample to an even 30 Hz on capture times, POS and CHROM, band-pass 0.7–4 Hz, spectrum over 15 s windows every 1 s, peak and half-frequency check, SNR and quality label (design page, Technical tab).
- [ ] Finger reference: band-pass the finger wave, find beats (`scipy.signal.find_peaks` with at least 0.33 s between peaks), heart rate per 15 s window from the median beat interval.
- [ ] Record your own 3 min master: still, lamp on.
- [ ] Optional: compare your POS output with rPPG-Toolbox’s POS on the same colour trace.

Test: the pulse trace shows a clear repeating wave; most windows are within 5 bpm of the finger sensor at rest. Empty-scene check: film a wall under the lamp for 30 s; no strong peak should appear (this rules out lamp flicker).

Done when: Python prints a sensible error against the finger sensor on your master (milestone M3).

If stuck: heart rate stuck near 42 bpm (the band’s lower edge)? Check in this order: exposure lock held, resampling uses capture time not arrival time, regions do not include hair or background.

### Week 2: trustworthy numbers and volunteers

#### Sat 26 – Mon 28 Dec: Rust signal chain and screens

Build

- [ ] Before porting, save Python’s output at every step for your master as CSV files in `hub/tests/golden/`: colour averages, resampled trace, POS output, filtered trace, heart rate per window.
- [ ] Port one step at a time to `regions.rs` and `signal.rs`; each step gets a test against its golden file before the next step starts.
- [ ] JPEG decoding: time it per frame on the hub. At 30 fps there are 33 ms per frame; if decoding takes much of that, decode only the face box or at half size.
- [ ] Publish `rppg/hub/hr` every second.
- [ ] Kiosk page: large bpm with quality label or “hold still”, progress ring, last 10 s of pulse wave. Admin page: device status, session controls, settings, live charts, log. Both read MQTT through port 9001 with `mqtt.min.js` saved in `hub/web/`.
- [ ] Evenings: draft report chapters 1 to 3 (section 9).

Test: all golden tests pass; sitting in front of the phone, the kiosk page shows a reading within about 15 s; `pidstat 1` on the hub during a live run shows total CPU, which you write down.

Done when: the hub shows live heart rate on its own screen from the phone (milestone M4).

If stuck: one step will not match its golden file after an evening of work? Leave that step in Python (see Gate 2) and move on.

#### Tue 29 Dec: L2, L3, commands, replay, pilot on yourself

Build

- [ ] Phone L2 (crop around the face plus a margin, points shifted into the crop) and L3 (the phone computes the three colour averages with the same skin mask as Python).
- [ ] Phone obeys `rppg/ctrl/config`: level, JPEG quality, resolution, frame rate, GPU or CPU.
- [ ] Hub `replay.rs`: read a master, then for each setting decode and re-encode at a JPEG quality, crop for L2, compute averages for L3, drop frames for a lower frame rate, and run the chain as fast as the CPU allows. One CSV per setting.
- [ ] Write `docs/session-checklist.md` and `docs/consent-form.md` (section 7).
- [ ] Full pilot on yourself: the whole 5½ min protocol with the checklist.

Test: replaying the pilot master at the base setting gives the same heart rates as the live run, to within 0.1 bpm. A live L3 run and an L3 replay of a master give similar results.

Done when: the pilot session is complete and you have fixed whatever was awkward in the checklist.

#### Wed 30 Dec: Gate 2 and the first volunteers

Build

- [ ] Run `01_rust_vs_python.py` on the pilot master.
- [ ] Record 1 or 2 volunteers in the afternoon.
- [ ] Back up `data/` to the laptop and a second drive every evening from today.

**Gate 2, Wed 30 Dec:** the Rust heart rate is within 0.5 bpm of Python on every 15 s window of the pilot. If not, the hub hands the signal step to the Python chain (run as a separate program on the hub reading the stored averages), and Rust keeps receiving, storage, MQTT and the screens. The report says which ran where.

If ahead: this is the earliest point for the NPU bonus, and only if Gate 2 passed.

#### Thu 31 Dec – Fri 1 Jan: volunteers (Gate 3)

Build

- [ ] 3 to 6 more volunteers (8 were booked, 5 are needed).
- [ ] One extra 2 min still session where the phone also saves raw, uncompressed frames, to check that the quality 95 master barely differs from raw.
- [ ] Download each volunteer’s Fit 3 workout the same day.

Test: `check_session.py` on every folder: frame count about 30 × seconds, finger samples about 100 × seconds, no gap over 0.5 s, all conditions marked in `events.csv`.

**Gate 3, Fri 1 Jan:** at least 5 volunteer masters with a complete finger reference. If only 3 or 4: record more on Saturday morning and drop the 60 min endurance run.

### Week 3: tests, analysis, report

#### Sat 2 Jan: replay sweeps and watch data

- [ ] Start the sweeps on Friday night so they run while you sleep. From the base (L1, quality 95, 640×480, 30 fps, POS, 15 s), change one setting at a time: 6 qualities, 3 resolutions, 3 levels, 3 frame rates, 2 algorithms, 3 window lengths.
- [ ] `fit3_import.py`: read every workout export, shift by the noted clock offset, bin into the same windows.
- [ ] Run `20_accuracy.py` and `21_sweeps.py` once to see the first numbers.

Done when: one CSV per setting per volunteer exists, and the watch data is aligned.

#### Sun 3 Jan: live system runs

One person (you), still and lit, 3 min per run, each run twice. Roughly 4 hours of runs.

- [ ] Link: USB cable to the hub (`adb reverse tcp:8080 tcp:8080` on the hub), then Wi-Fi with no limits.
- [ ] Speed caps on the hEX S: 20, 8, 4, 2 Mbit/s at L1 quality 80; then 2 Mbit/s at L2 and L3. Check the queue counters move.
- [ ] Delay and loss with `tc netem` on the hub: +50 ms ± 10, +200 ms ± 50, 1% loss, 5% loss. Remove with `tc qdisc del` after each.
- [ ] Face points on GPU against CPU.
- [ ] Faults: Wi-Fi off 10 s; restart the hub program; restart Mosquitto; power-cycle the ESP32. Note the recovery time each time.
- [ ] 60 min endurance run at L1 quality 80, and 20 min unplugged per level for battery, if time allows.

Done when: every row of the live-test table on the design page has a result or a note saying why not.

#### Mon 4 – Thu 7 Jan: analysis, report and talk, around exams

About 2 to 3 hours a day.

- [ ] Mon 4: run all analysis scripts; `40_figures.py` makes every figure into `report/figures/` (section 8).
- [ ] Tue 5: write results and discussion around the figures.
- [ ] Wed 6: slides and a demo script; record a backup video of the demo working.
- [ ] Thu 7: two full rehearsals with the real setup, timed.

#### Fri 8 Jan: report and talk (date to confirm)

- [ ] Submit the report; give the talk and demo.
- [ ] Delete face recordings on the date the consent form promised, and say so in the report.

## Data collection

Each volunteer takes about 20 minutes: 10 for consent and setup, 5½ of recording, and a few to check and back up the data. Book 8 people across a range of skin tones; 5 complete sessions are enough.

### Consent form (one page, `docs/consent-form.md`)

- What is recorded: face video, a finger pulse wave, and a wrist heart rate from a fitness band, for a course project on camera heart rate.
- What is not collected: name in the data files (only a code such as V03), health history, anything beyond heart rate.
- Where it is kept: on one offline PC and a backup drive; face video deleted by a stated date (for example the day after the talk); only numbers kept after that.
- That it is not a medical test, gives no medical advice, and that the 30 s of squats can be skipped.
- That they can stop at any time and ask for their data to be deleted.
- Signature and date. Keep signed forms on paper, apart from the data. Ask the lecturer on 21 December whether anything more is required.

### Session checklist (`docs/session-checklist.md`)

Before

- [ ] Lamp and phone stand on their tape marks; phone 0.6 m from the face; phone on charger.
- [ ] Admin page: phone, hub and ESP32 all online; phone clock offset shown; enough free disk on the hub.
- [ ] Settings: L1, quality 95, 640×480, 30 fps, GPU, POS, master on.
- [ ] Finger sensor on the left index finger, forearm resting on the table; Fit 3 on the left wrist, workout started; note the watch’s clock time.

During (about 5½ min)

1. Start the session; tap the finger sensor once in front of the camera (sync mark).
2. Still, lamp on: 2:00.
3. Still, lamp off, room light only: 1:00.
4. 30 s of squats, sit down, still, lamp on: 2:00.
5. Talk and turn the head: 0:30 (not scored; checks that the screen says “hold still” or “try again”).
6. Stop the session. Note anything unusual (a sneeze, someone walking behind).

After

- [ ] End the Fit 3 workout, sync, download personal data.
- [ ] `check_session.py` on the new folder shows no errors.
- [ ] Copy the folder to the laptop and the backup drive.
- [ ] Fill the session log row.

### Session log

| Code | Date and start time | Skin type (I–VI, self-chosen from a chart) | Room light (lux, phone sensor) | Fit 3 clock note | Notes |
| --- | --- | --- | --- | --- | --- |
| V01 |  |  |  |  |  |

### File names

```
data/sessions/20261230_V03/
  frames.bin  frames_meta.csv  ref_ppg.csv  ref_hr.csv
  events.csv  config.json  hub_stats.csv  phone_health.csv  notes.md
data/fit3/V03/                 the Samsung Health download, unchanged
data/results/replay/<setting>/V03.csv
data/results/live/<run name>_<repeat>/
```

Session names are date plus volunteer code; conditions are marked inside `events.csv`, not as separate sessions.

## Analysis scripts, figures and tables

The headline figure is accuracy against network use: one point per setting, error on one axis and megabits per second on the other, so the reader sees in one look what each step of trimming the data costs and saves. Every other figure supports that one.

### Scripts (`analysis/scripts/`, run in order)

| Script | Reads | Writes |
| --- | --- | --- |
| `check_session.py` | one session folder | pass or a list of problems |
| `01_rust_vs_python.py` | one master | per-window difference, Gate 2 pass or fail |
| `10_reference.py` | `ref_ppg.csv` | finger heart rate per 15 s window, flagged windows |
| `11_fit3.py` | Fit 3 downloads | watch heart rate per window or per condition; disagreements over 5 bpm flagged |
| `20_accuracy.py` | base-setting results | MAE, RMSE, share within ±5 bpm or ±10%, coverage, Bland–Altman, Pearson r, by condition |
| `21_sweeps.py` | replay results | the same metrics per setting; paired Wilcoxon test against the base, per person |
| `30_network.py` | live runs | delay split (t0 to t6), bytes per second, delivery ratio, late frames, recovery times, CPU |
| `40_figures.py` | all of the above | every figure in `report/figures/` |

Two rules in every script: average per person first and then across people; print coverage beside every accuracy number.

### Figures

| No. | Shows | From |
| --- | --- | --- |
| 1 | System overview | design page, Figure 2 |
| 2 | What happens to one frame, with t0 to t6 | design page, Figure 3 |
| 3 | One 15 s window: camera pulse trace and its spectrum next to the finger wave | `20_accuracy.py` |
| 4 | Bland–Altman plot at the base setting, coloured by condition | `20_accuracy.py` |
| 5 | Error against megabits per second, one point per setting, labelled (headline) | `21_sweeps.py` + `30_network.py` |
| 6 | Error and coverage against JPEG quality, one line per level | `21_sweeps.py` |
| 7 | Error by condition, one dot per person | `20_accuracy.py` |
| 8 | Delay split by stage, one stacked bar per level | `30_network.py` |
| 9 | Delivery ratio, late frames and error under speed caps and netem | `30_network.py` |
| 10 | Face points on GPU against CPU: time per frame and phone temperature | `30_network.py` |
| 11 | One fault run as a timeline: Wi-Fi off, frames stop, reconnect, readings resume | `30_network.py` |

### Tables

| No. | Content |
| --- | --- |
| 1 | Accuracy at the base setting by condition (MAE, RMSE, within ±5 bpm, coverage) |
| 2 | Sweep results, one row per setting |
| 3 | Performance: delays, frame rate, network use, hub CPU |
| 4 | Reliability: delivery ratio, reconnect times, fault results, endurance |
| 5 | Fit 3 against the finger sensor |

With 5 to 8 people, say plainly in the report that test results are signs, not firm claims, and show results by skin type as single points only.

## Report and talk outline

Write chapters 1 to 4 in the evenings of week 2 while code runs; only chapters 5 to 8 wait for results. Check the required length with the lecturer; the page counts below assume about 20 pages.

### Report

1. **Introduction and use case** (2 pages): the clinic check-in station, why clinics take heart rate at the door, what a camera adds (no contact, no staff time), its weak spot against a finger oximeter, and the question.
2. **Background** (3 pages): how camera heart rate works, POS and CHROM, known limits (motion, light, compression, skin tone), from the literature review.
3. **System design** (4 pages): the four devices, why the phone only finds the face, the three levels L1 to L3, why WebSocket for frames and MQTT for the rest, the closed network and its privacy limit.
4. **Implementation** (3 pages): phone app, hub modules, finger sensor, clock sync, storage, screens; what ran in Rust and what in Python.
5. **Experiment** (2 pages): bench, protocol, volunteers, replay sweeps, live runs, metrics.
6. **Results** (4 pages): accuracy, the accuracy-against-network figure, delays, reliability under faults.
7. **Discussion and limits** (1 page): few people, still adults only, hobby-grade reference, JPEG of a JPEG, unencrypted LAN, heart rate only.
8. **Conclusion and future work** (1 page): NPU, deep models, encryption, several cameras.

Appendix: message format, MQTT topics, consent form, session checklist.

### Talk (about 12 slides, length to confirm)

1. Title
2. The check-in station and the question
3. How a camera sees a pulse (one picture)
4. System overview (Figure 1)
5. One frame’s journey and the three levels
6. Bench photo and protocol
7. Accuracy at rest (Figure 4 or Table 1)
8. Accuracy against network use (Figure 5, the headline)
9. Network trouble and recovery (Figures 9 and 11)
10. Live demo
11. Limits
12. Conclusion

**Demo (about 2 minutes):** sit down and get a reading; switch from L1 to L3 on the admin page and show network use drop while the reading holds; turn Wi-Fi off for 10 s and show it reconnect. Keep the backup video ready in case the room’s network misbehaves.

## Risks and the signs that call for the fallback

Each risk has a sign you can see and a date to look for it, so a slip turns into a planned switch instead of a late surprise.

| Risk | The sign | Check on | Switch to |
| --- | --- | --- | --- |
| Kotlin app takes too long | Build still failing at noon Wed 23 Dec, or no frames at the hub by that evening | 23 Dec | `fake_phone.py` reading the phone camera through IP Webcam (Gate 1) |
| Rust signal chain has subtle bugs | Any window more than 0.5 bpm from Python | 30 Dec | Python runs the signal step on the hub (Gate 2) |
| Heart rates look plausible but are wrong | Peak sits at the band edge, or the empty-wall test shows a peak | 25 Dec | Check exposure lock, capture-time resampling, region placement; compare with rPPG-Toolbox |
| Clocks drift apart | Tap mark misaligned by more than 2 frames | every session | Resync the ESP32; restart the phone’s ping; shift by the tap mark in analysis |
| Speed caps do nothing | hEX S queue counter stays at zero during a run | 19 Dec, again 3 Jan | Cap with `tc` on the hub instead |
| Hub too slow at L1 | Frames pile up, CPU near 100% in `pidstat` | 28 Dec | Decode the face box only or at half size; report it as a finding |
| Phone overheats | Frame rate falls below 28 fps, temperature rising in health messages | each session | Charger on, cooler spot, pause between volunteers |
| Too few volunteers | Fewer than 5 masters by Fri 1 Jan evening | 1 Jan | Record Saturday morning; drop the endurance run |
| Fit 3 export too coarse | Test workout shows samples further apart than 15 s, or no times | 19 Dec | Compare per condition only, or drop the watch |
| Data loss | A session folder missing or damaged | every evening from 30 Dec | Restore from backup; that is why there are two copies |
| Other deadlines squeeze the build | EEG project, IRIS application or exam revision takes a planned build day | daily | Cut from the bottom of the priority table in section 1 |

## What Claude Code writes and what you check

Claude Code can write nearly all the code, but only you can tell whether it measures a real heart: the tests below are yours to run and understand, and you need to explain the signal chain in the talk yourself.

| Part | Claude Code writes | You check yourself |
| --- | --- | --- |
| `PROTOCOL.md` | The first draft | Every field and offset; you own this file |
| Phone app (Kotlin) | All five files, Gradle setup, fixes from error logs | It builds and runs; the white-paper lock test; capture times come from the camera, not from when the message is sent; the app asks only for camera and network permissions |
| `fake_phone.py`, test vectors | All of it | The vectors parse the same in Rust and on the phone |
| Hub (Rust) | All modules and tests | `cargo test` passes on your machine; the golden-file tests compare against Python, not against Rust’s own output |
| Python reference chain | All of it | The POS and CHROM formulas match the design page; the empty-wall test; the tap test; heart rate close to the finger sensor on your own master |
| ESP32 sketch | The MQTT and time additions | The finger wave looks right on the serial monitor; batch times are in the right clock |
| Router and network | Commands to try | You run them, after saving the router backup; a wrong firewall rule can lock you out of the router |
| Analysis scripts | All of it | Averages are per person first; coverage is shown; numbers in figures match the tables |
| Consent, volunteers, report wording | Drafts | Consent is yours; you read and own every claim in the report |

**Working with Claude Code:** give it `PROTOCOL.md` and this doc as context; ask for one part at a time, tests first; paste full error messages rather than describing them; commit to git after each part works, so a bad change can be undone.

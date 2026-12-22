# Finger sensor (ESP32 + MAX30102): plan

Written 2026-12-22. The finger sensor is the reference that the camera heart rate is compared
with. First flash on 2026-12-22: the
sensor answers (`part_id=0x15`, `rev_id=0x03`) on GPIO21 and GPIO22, and one minute without a
finger gave 247 lines, 0 damaged, 0 lost. The hub reads it (`--finger-port`), not yet run against the board. Numbers marked
(U) are estimates or unverified.

## Recommendation

- **Link:** USB serial from the ESP32 to the kiosk PC, read by the **Hub**. Decided: the board
  is plugged in there (CH340, `/dev/ttyUSB0`, seen by a read-only check).
- **Who computes heart rate:** the ESP32 sends raw red and infrared samples only. The hub and
  the Python analysis compute heart rate over the same 15 s windows as the camera.
- **Not the Display service.** It only shows things and records nothing. It runs on the same
  machine today, but that is chance, not design. The Hub records, owns the clock and writes
  `ref_ppg.csv`.
- **Time:** the ESP32 stamps samples with its own clock; the hub converts to hub time from the
  line arrival times. Expected error under 20 ms (U), against 33 ms per camera frame.
- **Fallback:** the same cable into the laptop with a small logger script, aligned by the sync
  tap. If the sensor does not work at all, a fingertip oximeter read aloud every 15 s.

## Hardware: known and to check

The user's answer is "normal ESP32, probably a MAX30102". The firmware targets the plain ESP32
and reads the sensor's ID at start.

| Part | ID register `0xFF` | Firmware |
| --- | --- | --- |
| MAX30100 | `0x11` [2] | refuses, prints one error line |
| MAX30102 | `0x15` [1] | runs |
| MAX30105 | `0x15` [3] | runs; **cannot be told apart from a MAX30102 by ID** |

The revision register `0xFE` is printed too, but the datasheets give no value for it, so it
identifies nothing [1]. A MAX30105 has a third (green) LED and a clear window; red and infrared
use the same registers, so the firmware still works [3]. Clone chips could answer anything.

Still to check on the hardware:

1. Exact dev board (the USB chip is a CH340). Does its auto-reset circuit work?
2. Which pins SDA and SCL are wired to. The firmware assumes GPIO21 and GPIO22.
3. The sensor board's I2C pull-ups. Some cheap boards pull SDA and SCL to 1.8 V [9]. The ESP32
   needs at least 0.75 × 3.3 V = 2.5 V for a high level [6], so such a board gives no or random
   answers. Measure SDA to ground with the bus idle: 3.3 V is right. If it reads 1.8 V, move
   the pull-ups to 3.3 V.
4. Red and infrared swapped (U, I found no reliable source). Cover nothing, look at the module:
   set the infrared current to 0 and a red glow must remain.

## Sensor settings

From the MAX30102 datasheet [1]. The current values in `esp32/src/bin/main.rs` are starting
points to tune on the real board.

| Setting | Value | Why |
| --- | --- | --- |
| Mode | SpO2 (`0x03`) | gives infrared as well as red; "heart rate" mode is red only |
| Sample rate, averaging | 400/s, average 4 | 100 samples/s out, less noise |
| Pulse width | 411 µs (18 bit) | allowed up to 400/s with two LEDs |
| ADC full scale | 4096 nA | raise it if the counts clip at 262143 |
| LED current | `0x24`, about 7 mA each | aim for infrared counts well above the no-finger level without clipping (U) |
| FIFO rollover | off | 32 samples (320 ms) are buffered; when full, new ones are dropped and counted |
| Reading | poll every 20 ms | simpler than the interrupt pin, no extra wire; 320 ms of slack |

- **Sensor clock.** The sensor runs on its own oscillator: its ADC clock is 10.32 to 10.64 MHz,
  about ±1.5 % [1]. The sample rate very likely follows it (U).
  **Measured on our board: 103.3/s**, 3.3 % fast, so 70 bpm would read as about 68. Treating "100 Hz" as exact
  could then put 1 bpm of error into a 70 bpm reading. So the real sample period is fitted from
  the ESP32's time stamps, whose clock is within ±10 ppm [4].
- **Finger contact.** No finger gives low, flat counts. Detect it from the infrared level with a
  threshold measured on the real board (SparkFun's example uses 50000 [8]).
- **Motion and pressure** disturb the wave more than anything else; agreement between
  pulse-based and ECG timing is better at rest than in exercise or recovery [10]. Rest the arm
  on the table, hold the sensor on with a clip or a loose strap, not by pressing.
- **Ambient light** is cancelled on the chip [1]. Still cover the finger from the study lamp.

## Common mistakes in the popular Arduino example

Read in SparkFun's `Example5_HeartRate`, `heartRate.cpp` and `setup()` [8]:

- A beat is stamped with `millis()` when the sample is processed, not when it was taken.
- The DC estimator takes a 16-bit value, so 18-bit counts are cut.
- Fixed amplitude thresholds (20 to 1000) for what counts as a beat.
- The shown value is a mean of the last 4 beat rates, so one false beat moves it a lot.
- FIFO rollover on, so lost samples go unnoticed.

Do not use its number as a reference.

## How heart rate is computed

| Option | For | Against |
| --- | --- | --- |
| On the ESP32 | less data | cannot be recomputed or checked later; other windows than the camera |
| **Raw samples, computed on hub and in analysis** | same windows, repeatable, plots for the report | about 1.5 kB/s, which is nothing for USB |

Offline (the report's figures): `analysis/rppg_ref/finger.py` already does it (band-pass 0.7 to
4 Hz, peak finding, `60 / median interval` over the same 15 s, at least 5 beats). Beat timing is
kept over a spectral estimate because it also shows single bad beats. Cheap extra check: a
spectral estimate of the same window, and flag windows where the two differ by more than 5 bpm.
It drops beat intervals that cross a gap and requires 12 of the 15 s to be present.

Live (study screen): the hub runs a simple version of the same rule once a second.

**How accurate can it be?** I found no study validating MAX30102 beat intervals against ECG.
Pulse-based timing agrees best with ECG at rest [10]. One small pilot (one person, against a
cheap oximeter) found a MAX30102 prototype unreliable [11], with internal inconsistencies, so it
is weak evidence either way. State the sensor's accuracy as a limit and check it once against an
oximeter or a counted pulse.

## Rust options

| Option | State on 2026-12-22 | Verdict |
| --- | --- | --- |
| `esp-hal` (no_std) [12] | 1.3.0, released 2026-12-08 | **used**. 1.2 builds but never reaches `main` with the 1.100 toolchain: its start-up code depends on `global_asm!` order (fixed in `xtensa-lx-rt` 0.24) |
| `esp-idf-hal` (std) [13] | 0.48.0, 2026-11-23 | needs ESP-IDF, CMake, Python: much more setup, nothing gained over serial |
| driver `max3010x` [14] | 0.2.0, 2024-12, not archived, MAX30102 only | usable, but it reads a full FIFO as empty when the pointers are equal |
| driver `max30102` [15] | 0.1.1, 2026-08, hardly used | too new |
| own register code | about 100 lines | **used**: testable on the laptop, counts lost samples |

## Links compared

All are timed against camera frames, which the hub already has on its clock.

| | **Serial to kiosk PC (Hub)** | Serial to laptop | Wi-Fi, MQTT to Mosquitto |
| --- | --- | --- | --- |
| Expected time error | under 20 ms after correction (U); about 270 ms if stamped on arrival | the same, plus the laptop-to-hub clock offset | SNTP 5 to 50 ms (U); Wi-Fi modem sleep can delay traffic by a beacon interval or more [5] |
| Setup before the deadline | udev rule, hub serial reader | logger script, clock handling, copying files | Wi-Fi, SNTP server on the hub, broker login, chrony not installed yet |
| Security | a cable; nothing on the network | a cable | password in the firmware over plain 1883; 8883 needs TLS and the certificate on the ESP32 |
| Failure behaviour | unplug is seen at once; samples during it are lost | same, and the hub does not know | drops and late bursts; needs buffering and reconnect code |
| Demo reliability | high | medium (laptop must stay, volunteer next to it) | lowest (room Wi-Fi) |

MQTT stays useful for results. The `esp32` broker login and ACL lines can stay unused.

## Specification

### Serial line format (as the firmware prints it)

UART0, 115200 baud, 8N1, ASCII, one line per 25 samples (4 a second).

```text
P,<seq>,<first>,<t_us>,<lost>,<red>:<ir>;<red>:<ir>;... (25 pairs)*<XX>
```

| Field | Meaning |
| --- | --- |
| `seq` | line number since start-up |
| `first` | sample number of the first pair; lost samples use up numbers |
| `t_us` | ESP32 time of the **last** pair, µs since start-up |
| `lost` | total samples lost so far |
| `XX` | XOR of all bytes before `*`, two hex digits |

- Lines starting `#` are text for people: version, `part_id`, `rev_id`, errors.
- Anything else (boot messages, a cut line) or a wrong check sum is ignored and counted.
- **Lost samples:** `first` is larger than the previous `first` + 25, and `lost` has grown. A
  gap in `seq` alone means a line was damaged on the way.
- **Reset:** `seq`, `first` and `t_us` start again from 0. The hub starts a new segment.
- **Rate:** about 380 bytes a line, 1.5 kB/s, 13 % of the port.

### Putting it on the hub's clock

For each line, on arrival: `d = arrival_hub − t_us − length_bytes × 86.8 µs` (the last term is
the time to send the line, about 33 ms). `d` is the clock offset plus a delay that is never
negative. So:

1. Fit a straight line through the **smallest** `d` of each 10 s against `t_us`: offset and
   drift of the ESP32 clock.
2. Hub time of a sample = `t_us` + fitted offset, spaced by the fitted sample period (from
   `first` against `t_us`), not by 10 ms.
3. What is left: USB and driver delay, a few ms (U), and the newest sample's age, 0 to 10 ms.
4. Offline, refit over the whole session from the raw log.

The phone's clock-sync (PROTOCOL section 5) is unchanged: frames already arrive on hub time.
No clock command to the ESP32 is needed. If the measured spread is bad, add a ping line later.

**Sync tap** (step 1 of the session checklist): the tap is a spike in the infrared trace and a
visible movement in the video. Offset = video frame of contact − time of the spike. It measures
the whole chain, to about one frame. Record it per session; correct by it only if it is over
two frames and similar across sessions.

### Hub side

Built in `hub/src/finger.rs` and `hub/src/finger/`; tested on the laptop with simulated data,
not yet against the board.

- Option `--finger-port /dev/rppg-esp32` (off by default; in `kiosk/rppg-hub.service`), crate
  `serialport` with default features off (no libudev). A thread opens at 115200 8N1, sets RTS
  and DTR off once, and keeps the port open. On an error or 3 s without a byte it logs once and
  retries every 2 s.
- **Clock.** Offset = smallest `d` of the last 60 s of the segment (`d` as above). Sample
  period = least-squares line of `t_us` against the sample number over the same 60 s (1/103.3 s
  until it spans 5 s). Half a period is taken off, the mean lateness of the firmware's stamp.
  This replaces the line through the smallest `d` of each 10 s: the
  drift of the ESP32's crystal within 60 s is under 1 ms. A constant delay (the shortest USB
  delay and the age of the newest sample) remains: test 5 measures it.
- **New segment** (fit, offset and heart rate window dropped): `first` or `t_us` goes
  backwards, a `# error` line, the port is reopened, or the jumps in `t_us` and `first` differ
  by over 100 ms (the firmware does not count samples missed while it restarts the sensor).
  Lost samples with matching numbers are a gap, not a new segment.
- The device name and access come from `kiosk/99-rppg-esp32.rules`: `/dev/rppg-esp32`, group
  `plugdev`, which the hub's user is in (per the rule's comment, not checked by me). Installing
  it needs `sudo` on the kiosk, so it needs the user's permission:

```bash
# Not run. On the kiosk, from the folder holding the rule.
sudo install -m 644 99-rppg-esp32.rules /etc/udev/rules.d/
sudo udevadm control --reload-rules
sudo udevadm trigger --subsystem-match=tty
ls -l /dev/rppg-esp32
```

- The rule matches **any** CH340 device. Also check that ModemManager or brltty do not grab the
  port (`systemctl status ModemManager brltty`).
- Each line becomes the existing `{"t_first": hub ms, "fs": fitted, "red": [...], "ir": [...]}`
  and goes straight to the store, so `ref_ppg.csv` keeps its format. It is also published on
  `rppg/ref/ppg` for the pages.
- Once a second the hub computes the heart rate of the last 15 s by the rule of
  `finger.py`, records it, uses it for the study score and publishes `rppg/ref/hr`
  (`bpm` null when less than 12 of the 15 s are present, the median infrared count is under
  30000, or there are under 5 beats). The finger level is still to be measured.
- With `--finger-port` set the hub ignores `rppg/ref/ppg` and `rppg/ref/hr` from the broker
  (its own messages come back). Without it they are recorded as before.
- The hub publishes `rppg/esp32/status` (retained): `online` while a valid line came in the
  last 3 s, else `offline`.

### What is recorded, and what the screens show

| Where | What |
| --- | --- |
| `ref_ppg.csv` | hub time, red, infrared (as today) |
| `ref_serial.log` | every line as read, after its hub arrival time in ms, for refitting |
| `ref_hr.csv` | the hub's live finger heart rate (empty `bpm` when there is none) |
| `events.csv` | marks: connected, lost, new segment (with the reason), samples lost |

The **kiosk** shows nothing new: a volunteer watching a second heart rate may react to it, and
the Display login cannot read `rppg/ref/#` anyway. Admin and Experiments pages show the finger
rate and whether the sensor is connected, as they already expect.

**On unplug:** status goes `offline` within 3 s, a warning is logged, recording of the camera
continues, and the pages show the finger sensor missing. After re-plugging, the board restarts,
the hub reopens the port and starts a new segment. Offline (`finger.py`) as live: no beat
inside a gap over 0.1 s, no beat interval across one, and no value for a window with less than
12 of its 15 s.

## Flash and read workflow

Build on the laptop, flash on the kiosk. **None of the `ssh` or flashing commands were run.**
Replace `<user>@<kiosk>`.

Copy the **ELF**: `espflash flash` adds its bootloader and partition table and writes only what
is needed, and the ELF lets the monitor decode crash addresses. A merged `.bin` also works
(`espflash save-image --merge`, then `espflash write-bin 0x0`) but is 4 MB.

One time, with the user's permission: put the `espflash` 4.7.0 Linux x86_64 binary from the
esp-rs/espflash releases in `~/.local/bin` on the kiosk (no root needed).

```powershell
# Laptop, repository root (PowerShell). Not run beyond the build.
.\esp32\build.ps1
scp esp32\target\xtensa-esp32-none-elf\release\finger-sensor <user>@<kiosk>:finger-sensor.elf
# Release the port (the hub holds it once it has the serial reader), flash, start again.
ssh <user>@<kiosk> 'systemctl --user stop rppg-hub && ~/.local/bin/espflash flash --chip esp32 --port /dev/rppg-esp32 --non-interactive ~/finger-sensor.elf; systemctl --user start rppg-hub'
# Read the output without resetting the board (hub stopped).
ssh -t <user>@<kiosk> '~/.local/bin/espflash monitor --port /dev/rppg-esp32 --non-interactive --no-reset'
```

- **Sharing the port:** one program at a time. Stop the hub before `espflash` or a monitor;
  two readers would each get part of the data.
- **Reset on open:** DTR and RTS drive the board's reset and boot pins. Flashing needs them.
  Opening the port from a program can also reset or hold the board [7]. In the hub: open once,
  keep it open, do not toggle the lines. If it still resets, run
  `stty -F /dev/rppg-esp32 -hupcl` [7]. A reset is harmless to the data format.
- If flashing cannot connect, hold the BOOT button while it starts.

## Test plan

| # | Test | Pass |
| --- | --- | --- |
| 1 | Flash, read the start lines | `part_id=0x15`, no error line |
| 2 | 10 min, finger on | 0 lost, 0 bad check sums, about 2480 lines (103.3/s), fitted rate steady within 0.5/s |
| 3 | No finger, then finger | level clearly different; no clipping at 262143 |
| 4 | Timing: log `d` for 10 min, subtract the fitted line | 95th percentile of the rest under 20 ms, worst under 100 ms |
| 5 | Sync tap, 5 taps | each offset within ±2 frames (67 ms), spread under 1 frame plus 10 ms |
| 6 | Seated at rest, 5 windows of 15 s against an oximeter or a 60 s counted pulse | mean difference 3 bpm or less |
| 7 | Unplug for 10 s during a session | offline within 3 s, camera recording unaffected, data back within 10 s of re-plugging |
| 8 | Restart the hub; flash while the hub is stopped | reader recovers, board flashes first time |

Test 4 shows the jitter, not a constant delay. Test 5 shows the constant delay. The CH340's
USB latency and buffering are unverified: the Linux `ch341` driver has no latency setting that I
know of, and I found no figure, so tests 4 and 5 are how to know.

## Tasks, in order

Effort is rough: hands-on time at the board, plus code that Claude can write in one sitting.

| # | Task | Effort |
| --- | --- | --- |
| 1 | Check wiring, pins, pull-up voltage | 15 min hands-on |
| 2 | Install udev rule and `espflash` on the kiosk (permission) | 10 min |
| 3 | Flash, tests 1 to 3, tune LED current | 30 to 60 min hands-on |
| 4 | Hub serial reader, clock fit, store, live HR, unit tests | 20 to 40 min of code, then build on the kiosk |
| 5 | Tests 4, 7, 8 | 30 min |
| 6 | Gap handling in `finger.py` | 10 min of code |
| 7 | Sync tap and oximeter check (tests 5, 6) | 30 min hands-on |
| 8 | Update PROTOCOL, checklist, SECURITY limits, root README | 10 min |

Do 1 to 3 first: they show whether the sensor works, before any hub code.

## Open questions

1. Done: the udev rule and `espflash` are on the kiosk.
2. Which pins did you wire SDA and SCL to, and which dev board is it?
3. Is there a fingertip oximeter for test 6?
4. Is raw-samples-only fine, replacing the "sensor's own heart rate" in PROTOCOL section 8?

## Sources

Datasheet copies were read from distributor mirrors because analog.com did not answer; check
against the maker's copy if a value matters.

1. Maxim, MAX30102 datasheet, rev 0: <https://www.analog.com/media/en/technical-documentation/data-sheets/MAX30102.pdf> (read: <https://datasheet.chipsmall.com/MAX30102EFD/174927.pdf>)
2. Maxim, MAX30100 datasheet: <https://download.mikroe.com/documents/datasheets/MAX30100%20DS%20.pdf>
3. Maxim, MAX30105 datasheet: <https://cdn.sparkfun.com/assets/learn_tutorials/5/7/7/MAX30105_3.pdf>
4. Espressif, ESP-IDF System Time: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-reference/system/system_time.html>
5. Espressif, Wi-Fi power save: <https://docs.espressif.com/projects/esp-idf/en/stable/esp32/api-guides/wifi-driver/wifi-performance-and-power-save.html>
6. Espressif, ESP32 datasheet, table 5-3: <https://documentation.espressif.com/esp32_datasheet_en.html>
7. Espressif, esptool boot mode selection: <https://docs.espressif.com/projects/esptool/en/latest/esp32/advanced-topics/boot-mode-selection.html>
8. SparkFun MAX3010x library: <https://github.com/sparkfun/SparkFun_MAX3010x_Sensor_Library>
9. Arduino forum, 1.8 V pull-ups on sensor boards (anecdotal): <https://forum.arduino.cc/t/max30100-max30102-sensors/863129>
10. Xu S, Liu H, Liu Z, Su P, Gu Z. Accuracy of photoplethysmography-derived pulse rate variability compared with electrocardiography-derived heart rate variability: a systematic review and meta-analysis. Sensors, 2026. <https://doi.org/10.3390/s26165192>
11. Silawarawet K, Kaewchukul P, Saadprai S. Heat stroke warning system prototype for athletes: a pilot study. Sensors, 2025. <https://doi.org/10.3390/s25020294>
12. <https://crates.io/crates/esp-hal>
13. <https://crates.io/crates/esp-idf-hal>
14. <https://github.com/eldruin/max3010x-rs>
15. <https://github.com/leftger/max30102>

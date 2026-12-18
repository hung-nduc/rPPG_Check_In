# Heart rate from a camera: on the phone or on the hub?

IoT in Healthcare (ET4235E), 3-week project. Ends with a report and a presentation.

Due: ____ (fill in)

## The question

A camera can measure heart rate without touching the person. Each heartbeat changes the skin's colour very slightly, and averaging the colour of the face frame by frame shows the pulse. This is called remote photoplethysmography (rPPG).

In a real monitoring system the video has to go somewhere to be processed, and that choice has costs. The project tests two choices with the same code:

1. **On the device:** the phone looks at clean, uncompressed camera frames, computes the heart rate itself and sends only the number.
2. **On the hub:** a network camera sends compressed video to a small computer (the hub), which computes the heart rate there.

Questions to answer:

- How much does video compression (bitrate, resolution, frame rate) worsen the heart-rate reading compared with clean frames?
- What does each choice cost in network traffic, delay, phone battery and phone temperature?
- What happens to each when the network gets bad (lost packets, low bandwidth, cable pulled)?

## Equipment and what each part does

| Part | Role |
| --- | --- |
| Galaxy S23 (spare phone) | Device-side camera and computer. Records clean video (Pro Video mode, settings locked). Runs the same Python code in Termux. Controlled from the hub over a USB cable with ADB (Android's command-line control tool) |
| Hikvision IP camera | Hub-side camera: compressed video stream over the network, with adjustable bitrate, resolution and frame rate |
| Kiosk PC (the hub) | Receives the stream and computes heart rate. Runs the message broker (MQTT), logs everything to the 1 TB disk, shows live results on its built-in screen, sends phone alerts |
| PoE switch | Powers the camera through its network cable |
| MikroTik hEX S router | Puts the camera on its own network with no internet access. Simulates a bad network (drops packets, limits bandwidth) |
| Fingertip pulse oximeter or the MAX30102 sensor | Reference heart rate to compare against |

```text
Phone (camera + Python) ──heart rate only──┐
                                            ├─► Hub: broker, logging, screen, alerts
IP camera ──compressed video──► Hub (Python)┘
             (own network, no internet)
```

## Method

**Algorithm.** One Python implementation, used everywhere:

1. Find the face and take the forehead and cheeks as the region to measure.
2. Average the red, green and blue values of that region in each frame.
3. Combine the three colour signals with the POS method (Wang et al., 2017), which cancels most of the effect of movement and lighting.
4. Filter to the heart-rate band (0.7–3 Hz, i.e. 42–180 beats per minute) and take the strongest frequency over a sliding window of about 10 seconds.

**Recording sessions.**

- Seated, still, 0.5–1 m from the camera. Steady light: desk lamp on, curtains closed.
- Camera settings locked (exposure, white balance, focus) once auto-exposure has settled on the face.
- 60-second clips. Some at rest and some right after climbing stairs, so the readings cover a range of heart rates.
- Reference: oximeter on a finger, its display visible in the frame (simple way to keep times in sync), or the MAX30102 logging with timestamps.
- Only my own face, or classmates who agree. All data stays on the hub. The camera has no internet access.

**Settings to compare.**

| Source | Settings |
| --- | --- |
| Phone, Pro Video (clean baseline) | Highest bitrate, 1080p, 30 fps |
| IP camera bitrate | about 4096, 1024, 512, 256 kbit/s |
| IP camera resolution | 1080p, 720p, lower if available |
| IP camera frame rate | 25, 15, 10 fps |

**What gets measured.**

- **Accuracy:** mean absolute error in beats per minute against the reference, and the share of time within ±5 beats per minute.
- **Network traffic:** bytes per second sent by each path.
- **Delay:** time from the frame being captured to the result appearing on the hub.
- **Phone cost:** battery drain, temperature, and whether the frame rate drops as the phone heats up (read with ADB).
- **Bad network:** readings lost or late with 1 %, 5 % and 10 % packet loss, with a bandwidth cap, and with the cable pulled for 30 seconds.

## Schedule

### Week 1: data and the reference code

- [ ] IP camera: reset the forgotten password, power it from the PoE switch, turn on the RTSP stream, check that the hub receives it.
- [ ] Phone: turn on battery protection (charge limit), set up ADB from the hub, install Termux (GitHub or F-Droid build) and the IP Webcam app.
- [ ] Record the clip set: phone Pro Video plus IP camera at each setting, with the reference running.
- [ ] Python heart-rate code on the laptop, tested on the recorded clips.
- [ ] First accuracy table: does the code work on the clean phone clips?

### Week 2: live system

- [ ] Hub: MQTT broker, live heart-rate from the IP camera stream, logging to disk.
- [ ] Phone: the same code running live in Termux, reading the phone's own camera stream, sending results over MQTT.
- [ ] Hub screen: both readings and the reference side by side. Phone alert when the heart rate goes outside a set range.
- [ ] ADB scripts to start runs and collect battery, temperature and CPU readings.
- [ ] Run the compression comparison and the phone cost measurements.

### Week 3: network, results, write-up

- [ ] hEX S: camera on its own network without internet; show what it tried to contact before and that it can't afterwards.
- [ ] Bad-network tests on both paths.
- [ ] Charts: error against bitrate, resolution and frame rate; traffic, delay and phone cost for each path.
- [ ] Report and slides. Practise the presentation, with a short live demo on the hub screen if it is reliable.

### Stretch goal (only if ahead after week 2)

A minimal Android app (Kotlin) that sets exact camera values (ISO, shutter, white balance), keeps the face in a fixed box and sends only the colour averages. It replaces Termux as the device-side path.

## Risks and fallbacks

| Risk | Fallback |
| --- | --- |
| IP camera password can't be reset, or it isn't a PoE model | The phone streams compressed video at chosen bitrates (IP Webcam app) and plays the "network camera" role |
| Heart-rate code is unreliable on live video | Do the comparison on recorded clips only. The live system shows the pipeline working |
| Termux can't run the code well on the phone | Phone records and sends only the colour averages; the hub does the rest |
| Phone overheats; the worn battery swells | Keep it on the charger with the charge limit on, log the temperature, stop if the back lifts |
| Not enough time | Drop the bad-network tests first, then the camera network isolation. The compression result is the core of the project |

## Deliverables

- Report: question, setup, method, results (tables and charts), limits, conclusion on where processing should happen.
- Slides and a short demo.
- Code and recordings in this folder (recordings of faces kept private, not uploaded).

## Folder layout (planned)

```text
PLAN.md        this plan
code/          Python heart-rate code, hub and phone scripts
data/          recordings and logs (private)
results/       tables and charts
report/        report and slides
```

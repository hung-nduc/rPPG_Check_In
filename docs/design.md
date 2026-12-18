IoT in Healthcare course project · three weeks · plan and design

# Heart rate from a face camera, as a small closed IoT system

A phone films a seated person's face, finds the face, and sends each frame with its face points to a hub PC. The hub turns the tiny colour changes of the skin into a heart rate, shows it on its screen, stores it, and publishes it to a management laptop. A finger pulse sensor and a smartwatch record the true heart rate at the same time, so the system's accuracy can be measured, along with its delay, network use and how well it survives a bad network.

This method is called **remote photoplethysmography (rPPG)**: photoplethysmography is measuring the pulse from light reflected by the skin, and "remote" means the camera does not touch the person.

## Where the plan stands

as of 2026-12-18

**Scope (locked 18 December):** a clinic check-in station. One seated adult holds still for 30 to 45 seconds in a waiting area, on a closed local network with a front lamp and shared Wi-Fi that may be busy. The question is how much accuracy is lost when the phone sends less (full frame, skin crop, colour averages only), and what each step saves in network use and delay.

**Decided:** phone finds the face and face points only; the hub does all signal processing; frames travel over WebSocket, everything else over MQTT; the finger sensor is the main reference, a Galaxy Fit 3 watch the second comparison; heart rate is compared every 15 s; face detection runs on the phone's GPU, with the NPU as a bonus experiment.

**To confirm before week 1 ends:** the hub's CPU (i5-7500U or i5-7200U in earlier notes) and its network port (100 Mbit/s or 1 Gbit/s); which Wi-Fi access point the phone joins and whether its traffic passes through the hEX S; how often the Galaxy Fit 3's exported workout heart rate is sampled, and the format of Samsung Health's data download; the report and talk dates.

**Changed from the 11 December plan:** a small Kotlin phone app replaces the IP Webcam app plus Python in Termux, because only an app can lock exposure and white balance and stamp each frame; the hub moves from Python to Rust; the Hikvision IP camera leaves the core experiment. The finger sensor reference and the phone-versus-hub question stay.

Background

[Overview](#overview)[Literature](#literature)[Use case](#usecase)

Design

[Stack](#stack)[System](#system)[Technical](#technical)

Testing

[Experiment](#experiment)[Evaluation](#evaluation)

Wrap-up

[Timeline and risks](#timeline)[Conclusion](#conclusion)[Sources](#sources)

OverviewLiterature reviewUse case Stack evaluationSystem design and diagramsTechnical design in detail Experiment and setupEvaluation Timeline and risksConclusionSources

←

→

Tabs

Scroll

Light

Dark

## Overview

## The plan in five sentences

1.  **Question:** how accurate, fast and robust is camera heart rate when the camera device only finds the face and a hub on the local network does the rest, and how much does compressing or trimming what the phone sends cost?
2.  **System:** Galaxy S23 (Kotlin app) → Wi-Fi and MikroTik hEX S → kiosk PC hub (Rust, Mosquitto) → laptop for management (browser, Python).
3.  **Reference:** MAX30102 finger sensor on an ESP32, publishing its pulse wave over MQTT on the same clock; a Galaxy Fit 3 watch as a second comparison, recorded as a workout and exported after each session.
4.  **Experiment:** 5 to 8 seated volunteers, about 5½ minutes each: still in good light, still in dim light, and still after light exercise, plus one short movement run that checks the screen asks them to try again; each session is stored once at high quality and replayed through the hub at lower quality, smaller crops and lower frame rates, so every setting is tested on the same heartbeats.
5.  **Results:** heart rate error every 15 s (MAE, RMSE, share within 5 bpm, Bland–Altman), delay from camera to screen, network use, hub and phone load, and recovery from dropped Wi-Fi and lost messages.

## Scope: one scenario, one question

**Scenario.** A clinic check-in station. One adult sits in front of the kiosk screen and holds still for 30 to 45 seconds while waiting to be seen. The station sits in a waiting area on a closed local network, with a front lamp and a shared Wi-Fi network that other people may be using.

**Question.** When the phone only finds the face and a hub does the rest, how much accuracy is lost each time the phone sends less (the full frame, a skin crop, or colour averages only), and what does each step save in network use and delay?

**In scope:** still, good light; still, dim light; still after light exercise, because people often arrive out of breath. **Out of scope:** people talking or moving, several people at once, children, telehealth calls, public booths, and anything beyond heart rate.

## Is the section list sound?

Yes. The seven sections asked for cover what an IoT report needs. Three tabs are added: [Stack](#stack), because the language and protocol choices need their reasons written down before building; [Timeline and risks](#timeline), because three weeks with exams starting in early January needs fallbacks; and [Sources](#sources), so every claim can be checked.

[Literature](#literature)  
How rPPG works, how accurate it is, its limits and what can be improved; summarised from the full review.

[Use case](#usecase)  
The clinic check-in station: why clinics take vital signs at the door, what a camera adds, and its weak spot.

[Stack](#stack)  
Kotlin, Rust and Python each with one job; WebSocket and MQTT each with one job; how the S23 runs face detection.

[System](#system)  
The devices, the data flow per frame, the three levels of what the phone sends.

[Technical](#technical)  
Message formats, topics, the signal chain with its formulas, clocks, storage, screens and settings.

[Experiment](#experiment)  
Bench layout, volunteer protocol, replay sweeps and live network tests.

[Evaluation](#evaluation)  
Accuracy, performance and reliability metrics, targets and how each is computed.

[Timeline and risks](#timeline)  
Three weeks day by day, fallbacks and what could go wrong.

[Conclusion](#conclusion)  
What the project can claim, its limits and future work.

## Words used on this page

rPPG  
Heart rate from the skin's colour in ordinary video. Each heartbeat changes the skin's reflected green and red light by well under 1%.

Face points (landmarks)  
Fixed points on the face, such as eye corners and the nose tip, found in each frame. They mark where the forehead and cheeks are.

ROI  
Region of interest: an area of skin, such as the forehead, whose colour is averaged each frame.

JPEG quality  
A 1 to 100 setting for how much a JPEG image is compressed; lower means smaller files and more lost detail.

WebSocket  
A lasting two-way connection that starts as an ordinary web (HTTP) request, good for a steady stream of binary messages.

MQTT  
A light publish and subscribe protocol: devices publish small messages to named topics on a broker, and anyone subscribed receives them.

Broker  
The MQTT server that passes messages on; here Mosquitto on the hub.

bpm  
Beats per minute.

MAE, RMSE  
Mean absolute error and root mean square error between camera and reference heart rate, in bpm.

[Next: Literature →](#literature)

## Literature review

## Camera heart rate works when the person is still and well lit

This tab sums up the full review written for this project on 15 December, [Camera heart rate (rPPG): literature review for the IoT project](https://claude.ai/artifact/DgQNuH5B9QyyWG3u13k5vV), which has about 45 checked references. Read that for details; the numbers below come from it.

### How it works

Each heartbeat pushes more blood into the skin's small vessels. Blood absorbs light, most strongly green, so the skin reflects slightly less green at each beat (Verkruysse et al. 2008). A camera sees this from a distance, but the change is far below one grey level, so it only appears after averaging thousands of skin pixels per frame. Every rPPG system then runs five steps: find the skin, average its colour per frame, turn the red, green and blue traces into one pulse trace, filter it, and read the heart rate from its strongest frequency.

The step that matters most is the third. Classic methods cancel the light's colour and the shine from the skin's surface with a fixed formula: CHROM (de Haan and Jeanne 2013) and POS (Wang et al. 2017) need no training data and cost almost nothing to compute. Deep networks (DeepPhys, PhysNet, PhysFormer and others) learn the steps from video but lose much of their edge on a new camera, light or skin tone.

## How accurate it is

| Setting | Result | Source |
|----|----|----|
| Still volunteers, ordinary camera | CHROM agreed with the reference in 92% of 117 subjects, about half the error of earlier methods | de Haan and Jeanne 2013 |
| 60 lab videos, method comparison | Average signal quality: POS 5.16 dB, 2SR 4.93, CHROM 3.86, PBV 3.56 | Wang et al. 2017 |
| Exercise bike | CHROM kept correct HR 98% of the time, against 79% for earlier methods | de Haan and Jeanne 2013 |
| Newborn intensive care, 30 infants, 384 h | HR error within 2.3 bpm for over 76% of the time | Villarroel et al. 2019 |
| Video compression | Signal quality falls roughly in line with bit rate, but the pulse survives even at 1000 times less data | McDuff et al. 2017 |
| Frame rate | Going from 120 to 30 fps had little effect on pulse rate | Blackford and Estepp 2015 |
| Skin tone | Accuracy drops markedly for the darkest skin type, across 73 people | Nowara et al. 2020 |

So the realistic claim is a few bpm of error at rest in good light, worse with motion, dim or flickering light, darker skin and strong compression. Heart rate is the reliable output; heart rate variability, breathing rate and blood oxygen from a camera are still research results.

## What limits it, and what can be improved

| Limit | Why | What helps, and what this project does |
|----|----|----|
| Head motion, talking | Brightness and shading change far more than the pulse | POS or CHROM instead of green alone; several skin regions weighted by their quality. *Here: out of scope; face points every frame, three regions, and one short movement run to check the screen asks the person to try again.* |
| Weak or uneven light | The pulse sinks into camera noise | A lamp in front of the face, 0.5 to 0.8 m away. *Here: fixed front lamp, a dim condition.* |
| Flickering light | Mains lamps flicker at 100 Hz on 50 Hz power, which the camera can fold into a false slow rhythm | Flicker-free LED lamp; check the spectrum with nobody in front of the camera. |
| Auto exposure and white balance | The phone changes brightness and colour gain between frames, which looks like a large colour signal | Lock both. *Here: the phone app locks them; this is the main reason for writing an app.* |
| Compression | The encoder removes small, flat colour changes first, which is exactly the pulse | Higher quality, or average the colour before compressing. *Here: the main experiment, JPEG quality and the three levels of what the phone sends.* |
| Uneven frame timing | Phones deliver frames at irregular intervals; a network adds more jitter | Stamp each frame at capture and resample to an even rate (Mironenko et al. 2020). *Here: sensor time stamp on every frame.* |
| Darker skin | More melanin, smaller pulse signal | More light; report results by skin type. *Here: record each volunteer's skin type; too few people for a firm conclusion.* |
| Hidden weak readings | A system that refuses weak windows looks more accurate than it is | Report coverage beside accuracy. *Here: a signal quality label on every reading, and coverage as a metric.* |

The open question this project can answer for its own setup: when the phone sends compressed frames and the hub does the signal work, how much accuracy is lost at each JPEG quality, crop size and frame rate, against sending only colour averages. The literature gives the direction (McDuff et al. 2017 for video codecs) but not numbers for this split.

[← Overview](#overview)[Next: Use case →](#usecase)

## Use case

## A contact-free check-in station at a clinic

A person arriving at a clinic sits down in front of a screen in the waiting area. A camera beside the screen reads their heart rate in about 30 to 45 seconds while they sit still. The screen shows the reading with a quality label, and staff see readings, device health and logs on a separate laptop. Nobody clips anything on, nothing touches the skin, and no video leaves the room.

This fits where rPPG is proven: the one cleared medical product of this kind, Oxehealth, is cleared only for spot checks of a still person under staff oversight (FDA De Novo DEN200019, 2021). It is a wellness check and triage aid, not a diagnosis.

## Why clinics take vital signs at check-in

Staff take vital signs, such as heart rate, blood pressure, temperature and blood oxygen, when a patient arrives. This lets them sort who needs to be seen first, and gives the doctor a starting point. Today a nurse usually does this by hand, with a finger clip, a cuff and a thermometer, one person at a time, while the queue grows.

### What a camera station adds

- **No contact:** nothing touches the skin, so there are no shared probes to clean between patients and less chance of spreading infection.
- **No staff time:** the reading happens while the person sits and waits, so the nurse is free for other work.
- **Early flag:** a very high or very low heart rate can alert staff to move someone up the queue.

### Its honest weak spot

A cheap finger pulse oximeter measures heart rate more accurately and also gives blood oxygen. So the camera's case is hygiene and staff time, not accuracy, and in this project it gives heart rate only. The report should say this plainly.

## What a check-in looks like

![](data:image/svg+xml;base64,PHN2ZyB2aWV3Ym94PSIwIDAgMTEwMCAyMDAiIHJvbGU9ImltZyIgYXJpYS1sYWJlbD0iQSBjaGVjay1pbiBpbiBmaXZlIHN0ZXBzOiBzaXQgZG93biwgZmFjZSBmb3VuZCwgMzAgdG8gNDUgc2Vjb25kcyBzdGlsbCwgcmVhZGluZyB3aXRoIHF1YWxpdHkgc2hvd24sIHJlY29yZCBzYXZlZCBhbmQgc3RhZmYgbm90aWZpZWQuIiBzdHlsZT0ibWluLXdpZHRoOjc2MHB4Ij4KPGRlZnM+PG1hcmtlciBpZD0idTEiIHZpZXdib3g9IjAgMCAxMCAxMCIgcmVmeD0iOSIgcmVmeT0iNSIgbWFya2Vyd2lkdGg9IjciIG1hcmtlcmhlaWdodD0iNyIgb3JpZW50PSJhdXRvIj48cGF0aCBkPSJNMCwxIEwxMCw1IEwwLDkgeiIgY2xhc3M9ImFmIiAvPjwvbWFya2VyPjwvZGVmcz4KPHJlY3QgeD0iMTAiIHk9IjUwIiB3aWR0aD0iMTkwIiBoZWlnaHQ9Ijk2IiByeD0iNiIgY2xhc3M9ImIgbnciIC8+PHRleHQgeD0iMTA1IiB5PSI4NCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9Inh0Ij4xLiBTaXQgZG93bjwvdGV4dD48dGV4dCB4PSIxMDUiIHk9IjEwNCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj4wLjXigJMwLjggbSBmcm9tIGNhbWVyYSw8L3RleHQ+PHRleHQgeD0iMTA1IiB5PSIxMjAiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+ZnJvbnQgbGFtcCBvbjwvdGV4dD4KPHJlY3QgeD0iMjMyIiB5PSI1MCIgd2lkdGg9IjE5MCIgaGVpZ2h0PSI5NiIgcng9IjYiIGNsYXNzPSJiIHBoIiAvPjx0ZXh0IHg9IjMyNyIgeT0iODQiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4dCI+Mi4gRmFjZSBmb3VuZDwvdGV4dD48dGV4dCB4PSIzMjciIHk9IjEwNCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5waG9uZSBmaW5kcyBmYWNlIHBvaW50czs8L3RleHQ+PHRleHQgeD0iMzI3IiB5PSIxMjAiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+c2NyZWVuIHNob3dzIGEgZmFjZSBndWlkZTwvdGV4dD4KPHJlY3QgeD0iNDU0IiB5PSI1MCIgd2lkdGg9IjE5MCIgaGVpZ2h0PSI5NiIgcng9IjYiIGNsYXNzPSJiIGtpIiAvPjx0ZXh0IHg9IjU0OSIgeT0iODQiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4dCI+My4gSG9sZCBzdGlsbCAzMOKAkzQ1IHM8L3RleHQ+PHRleHQgeD0iNTQ5IiB5PSIxMDQiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+aHViIGJ1aWxkcyB0aGUgcHVsc2UgdHJhY2U7PC90ZXh0Pjx0ZXh0IHg9IjU0OSIgeT0iMTIwIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPnByb2dyZXNzIHJpbmcgZmlsbHM8L3RleHQ+CjxyZWN0IHg9IjY3NiIgeT0iNTAiIHdpZHRoPSIxOTAiIGhlaWdodD0iOTYiIHJ4PSI2IiBjbGFzcz0iYiBraSIgLz48dGV4dCB4PSI3NzEiIHk9Ijg0IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHQiPjQuIFJlYWRpbmcgc2hvd248L3RleHQ+PHRleHQgeD0iNzcxIiB5PSIxMDQiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+YnBtICsgZ29vZCAvIGZhaXIgLyB3ZWFrOzwvdGV4dD48dGV4dCB4PSI3NzEiIHk9IjEyMCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj53ZWFrIG1lYW5zICZxdW90O3RyeSBhZ2FpbiZxdW90OzwvdGV4dD4KPHJlY3QgeD0iODk4IiB5PSI1MCIgd2lkdGg9IjE5MCIgaGVpZ2h0PSI5NiIgcng9IjYiIGNsYXNzPSJiIGxhIiAvPjx0ZXh0IHg9Ijk5MyIgeT0iODQiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4dCI+NS4gU2F2ZWQsIHN0YWZmIHNlZSBpdDwvdGV4dD48dGV4dCB4PSI5OTMiIHk9IjEwNCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5udW1iZXJzIHN0b3JlZCwgbm8gdmlkZW87PC90ZXh0Pjx0ZXh0IHg9Ijk5MyIgeT0iMTIwIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPmxhcHRvcCBzaG93cyBpdCBsaXZlPC90ZXh0Pgo8cG9seWxpbmUgcG9pbnRzPSIyMDAsOTggMjMyLDk4IiBjbGFzcz0iYXJyIiBtYXJrZXItZW5kPSJ1cmwoI3UxKSI+PC9wb2x5bGluZT48cG9seWxpbmUgcG9pbnRzPSI0MjIsOTggNDU0LDk4IiBjbGFzcz0iYXJyIiBtYXJrZXItZW5kPSJ1cmwoI3UxKSI+PC9wb2x5bGluZT48cG9seWxpbmUgcG9pbnRzPSI2NDQsOTggNjc2LDk4IiBjbGFzcz0iYXJyIiBtYXJrZXItZW5kPSJ1cmwoI3UxKSI+PC9wb2x5bGluZT48cG9seWxpbmUgcG9pbnRzPSI4NjYsOTggODk4LDk4IiBjbGFzcz0iYXJyIiBtYXJrZXItZW5kPSJ1cmwoI3UxKSI+PC9wb2x5bGluZT4KPHRleHQgeD0iMTAiIHk9IjM0IiBjbGFzcz0ieG4iPkNPTE9VUlM6IGJsdWUgPSBwaG9uZSwgZ3JlZW4gPSBodWIsIHB1cnBsZSA9IG1hbmFnZW1lbnQgbGFwdG9wLCBncmV5ID0gcGVyc29uIGFuZCByb29tPC90ZXh0Pgo8L3N2Zz4=)

**Figure 1.** One check-in. Steps 2 to 4 are what the experiment measures: how often a reading is good enough to show (coverage), how close it is to the finger sensor, and how long it takes.

## Requirements the use case sets

| Requirement | Target | Where it is tested |
|----|----|----|
| Accuracy at rest | Within ±5 bpm or ±10%, whichever is larger, for most readings (the heart rate meter rule ANSI/AAMI EC13, as cited by Mestrom et al. 2021) | [Evaluation](#evaluation), accuracy |
| Honest refusal | Weak readings are labelled, not shown as numbers | Coverage metric |
| Time to first reading | Under 45 s after the face is found | Performance |
| Works without internet | Whole system on one local network | Design: closed LAN |
| Privacy | No face video stored outside experiment sessions; only numbers in normal use | Design: storage rules |
| Staff visibility | Device online status, readings and logs on the laptop within a second | Reliability: status messages |
| Recovers by itself | Reconnects after a Wi-Fi drop or hub restart without anyone touching the phone | Reliability: fault tests |

## Other uses, for the report's background

From the review: hospital rooms and secure settings (FDA DEN200019), newborn intensive care where sensors harm fragile skin (Villarroel et al. 2019), telehealth calls (Poh et al. 2011), driver monitoring with near-infrared cameras (Nowara et al. 2018), stress research (McDuff et al. 2014), and catching fake faces, since a mask or a deepfake has no consistent pulse (Liu et al. 2016; Ciftci et al. 2020).

**What the station is not:** not a medical device, not for people who are talking or moving, children or several people at once, and not a source of breathing rate, blood oxygen or heart rhythm in this project.

[← Literature](#literature)[Next: Stack →](#stack)

## Stack evaluation

## Each language does one job

The stack is sound. Kotlin is needed only on the phone, Rust fits the hub, and Python stays where it is strongest: checking the hub's numbers and doing the analysis. The ESP32 keeps its existing Arduino C++ code from the sensors course project. Four languages is already a lot for three weeks, so nothing else is added.

| Where | Language | What it does | Why this one | Fallback |
|----|----|----|----|----|
| Phone (S23) | **Kotlin** | Camera at fixed exposure and white balance, face points, encode and send each frame, obey commands | Android's camera and the MediaPipe face tool are Kotlin/Java libraries. Rust on Android would still need Kotlin glue for the camera. Python in Termux cannot lock the camera or stamp frames at capture. | Python on the laptop reads the phone's video from the IP Webcam app, finds face points with MediaPipe's Python package, and sends the same messages. Nothing else changes. |
| Hub (kiosk PC) | **Rust** | Receive frames, average skin colour, POS/CHROM, heart rate, storage, MQTT results, web screens | Fast with little memory on a 2-core CPU; one program that runs for hours without stopping; the "new tech" the course can see. | If the Rust signal chain is not verified by 30 December, run the Python reference on the hub for that step and keep Rust for receiving, storage and messaging. |
| Laptop | **Python** (and a browser) | Reference version of the signal chain, analysis, plots, statistics, replay sweeps | NumPy and SciPy make the formulas a few lines; rPPG-Toolbox gives a published POS and CHROM to compare with (Liu et al. 2023). | None needed. |
| Finger sensor | Arduino C++ | MAX30102 samples, time stamps, MQTT publish | Existing code from the sensors course project. | Log to SD card or USB serial, align offline. |

### Kotlin with no Android experience

Keep the phone app small: one screen, about five source files. Claude Code writes it; your part is installing Android Studio, building, reading the code and testing on the phone. Set a deadline: if frames with face points do not reach the hub by 23 December, switch to the Python fallback above. The experiment design is the same either way, because the message format is the contract between the two sides.

## WebSocket for frames, MQTT for everything else

The two protocols are good at different traffic. Frames are large, many and only go one way to one receiver; everything else is small and goes to several readers.

| Traffic | Size and rate | Carried by | Why |
|----|----|----|----|
| Frame + face points + time stamp (phone → hub) | 0.1 to 60 KB, 30 per second | **WebSocket** (binary messages) | One lasting connection, no per-message setup, ordered delivery. One HTTPS request per frame would add a request and reply each time. MQTT can carry binary, but it is built for small messages and every frame would pass through the broker as an extra hop. |
| Commands: start, stop, JPEG quality, level, frame rate, algorithm | Under 1 KB, now and then | **MQTT** | The phone, hub and laptop all listen; the last setting can be kept by the broker (retained message) so a restarted device picks it up. |
| Heart rate results, quality, session events | About 1 per second | **MQTT** | Hub screen, laptop and logger all subscribe. |
| Device online status | On connect and disconnect | **MQTT** last will | The broker publishes "offline" for a device that drops off, with no extra code. |
| Finger sensor pulse wave | 100 samples per second, sent in batches of 25 | **MQTT** | The ESP32 already speaks MQTT; batches keep it to 4 messages a second. |
| Logs and phone health (temperature, detection time) | About 1 per second | **MQTT** | Same readers as results. |
| Hub screen and laptop admin page | Web pages | **HTTP**, with live data over MQTT-over-WebSocket | A browser cannot speak plain MQTT, but Mosquitto can also listen on a WebSocket port. |

**Plain HTTP and ws:// are fine here** because the system is a closed local network (Wi-Fi or a USB cable to the hub). Unencrypted face images on the LAN are named as a limit in the report. If the system ever goes online, the next step is TLS (wss:// and MQTT over TLS) or a private tunnel such as Tailscale; one encrypted test run could measure what it costs in delay and CPU.

## Face detection on the S23: GPU yes, NPU not by default

Every Galaxy S23 model uses the Snapdragon 8 Gen 2 for Galaxy chip, in all markets (Android Central). The chip has a CPU, an Adreno GPU and a Hexagon NPU (the AI accelerator). Which of these runs face detection depends on the library.

| Option | What it gives | Runs on | Fit |
|----|----|----|----|
| **MediaPipe Face Landmarker** | 478 face points per face, live-stream mode for camera frames | CPU by default; GPU when `Delegate.GPU` is set in its base options. No NPU option is listed. | Chosen. Dense points make clean forehead and cheek regions, and CPU against GPU is a small extra result. |
| ML Kit face detection | Face box, contours or a few landmarks; fast mode | Not stated in its guide; no setting for a GPU or NPU | Works, but fewer points and no control over the chip. |
| **MediaPipe face models compiled for the NPU** (Qualcomm AI Hub), run with LiteRT and Qualcomm's QNN delegate | The same MediaPipe face detector and face landmark networks, as bare models | Hexagon NPU; Qualcomm AI Hub lists the Galaxy S23 and Snapdragon 8 Gen 2 as supported, and the QNN delegate lists SM8550 | Bonus experiment. No ready-made face tool: you write the image resizing, the box decoding and the step from box to face points yourself. |
| Android NNAPI | Older route to accelerators | Deprecated since Android 15 | Do not plan on it. |

So the phone's face detection runs on its GPU, set in one line, with the CPU as the comparison. The NPU is a bonus experiment, run only if the main system works by 30 December: the same face model on CPU, GPU and NPU, comparing time per frame, phone temperature and battery use. Qualcomm's model card reports well under 1 ms per image on newer Snapdragon NPUs (for example 0.21 ms for the face landmark model on the Snapdragon 8 Gen 3); it gives no figure for the S23's chip, so that number is to be measured here.

To keep the swap easy, the phone app hides face detection behind one small interface ("give me face points for this frame"). The MediaPipe version and an NPU version can then be switched by a setting, and the hub never knows which one ran.

[← Use case](#usecase)[Next: System →](#system)

## System design and diagrams

## Four devices on one closed network

- phone
- hub (kiosk PC)
- management laptop
- reference sensors
- network, person, room
- WebSocket frames
- MQTT
- HTTP pages

![](data:image/svg+xml;base64,PHN2ZyB2aWV3Ym94PSIwIDAgMTEyMCA2MDAiIHJvbGU9ImltZyIgYXJpYS1sYWJlbD0iU3lzdGVtIG92ZXJ2aWV3OiB0aGUgcGhvbmUgc2VuZHMgZnJhbWVzIG92ZXIgV2ViU29ja2V0IHRocm91Z2ggdGhlIFdpLUZpIGFjY2VzcyBwb2ludCBhbmQgTWlrcm9UaWsgaEVYIFMgdG8gdGhlIGtpb3NrIGh1YjsgdGhlIGZpbmdlciBzZW5zb3IgYW5kIHBob25lIHB1Ymxpc2ggTVFUVCB0byB0aGUgaHViJiMzOTtzIGJyb2tlcjsgdGhlIGxhcHRvcCBvcGVucyB0aGUgaHViJiMzOTtzIGFkbWluIHBhZ2UgYW5kIHN1YnNjcmliZXMgdG8gTVFUVC4iIHN0eWxlPSJtaW4td2lkdGg6OTAwcHgiPgo8ZGVmcz4KPG1hcmtlciBpZD0ibXciIHZpZXdib3g9IjAgMCAxMCAxMCIgcmVmeD0iOSIgcmVmeT0iNSIgbWFya2Vyd2lkdGg9IjciIG1hcmtlcmhlaWdodD0iNyIgb3JpZW50PSJhdXRvLXN0YXJ0LXJldmVyc2UiPjxwYXRoIGQ9Ik0wLDEgTDEwLDUgTDAsOSB6IiBjbGFzcz0iYXdmIiAvPjwvbWFya2VyPgo8bWFya2VyIGlkPSJtbSIgdmlld2JveD0iMCAwIDEwIDEwIiByZWZ4PSI5IiByZWZ5PSI1IiBtYXJrZXJ3aWR0aD0iNyIgbWFya2VyaGVpZ2h0PSI3IiBvcmllbnQ9ImF1dG8tc3RhcnQtcmV2ZXJzZSI+PHBhdGggZD0iTTAsMSBMMTAsNSBMMCw5IHoiIGNsYXNzPSJhbWYiIC8+PC9tYXJrZXI+CjxtYXJrZXIgaWQ9Im1oIiB2aWV3Ym94PSIwIDAgMTAgMTAiIHJlZng9IjkiIHJlZnk9IjUiIG1hcmtlcndpZHRoPSI3IiBtYXJrZXJoZWlnaHQ9IjciIG9yaWVudD0iYXV0by1zdGFydC1yZXZlcnNlIj48cGF0aCBkPSJNMCwxIEwxMCw1IEwwLDkgeiIgY2xhc3M9ImFoZiIgLz48L21hcmtlcj4KPG1hcmtlciBpZD0ibWEiIHZpZXdib3g9IjAgMCAxMCAxMCIgcmVmeD0iOSIgcmVmeT0iNSIgbWFya2Vyd2lkdGg9IjciIG1hcmtlcmhlaWdodD0iNyIgb3JpZW50PSJhdXRvLXN0YXJ0LXJldmVyc2UiPjxwYXRoIGQ9Ik0wLDEgTDEwLDUgTDAsOSB6IiBjbGFzcz0iYWYiIC8+PC9tYXJrZXI+CjwvZGVmcz4KPCEtLSBsZWZ0IGNvbHVtbiAtLT4KPHJlY3QgeD0iMTYiIHk9IjQwIiB3aWR0aD0iMTY4IiBoZWlnaHQ9Ijg0IiByeD0iNiIgY2xhc3M9ImIgbnciIC8+PHRleHQgeD0iMTAwIiB5PSI3MCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9Inh0Ij5QZXJzb24sIHNlYXRlZDwvdGV4dD48dGV4dCB4PSIxMDAiIHk9IjkwIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPjAuNeKAkzAuOCBtIGZyb20gcGhvbmU8L3RleHQ+PHRleHQgeD0iMTAwIiB5PSIxMDYiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+ZnJvbnQgTEVEIGxhbXA8L3RleHQ+CjxyZWN0IHg9IjE2IiB5PSIyMDAiIHdpZHRoPSIxNjgiIGhlaWdodD0iOTYiIHJ4PSI2IiBjbGFzcz0iYiByZiIgLz48dGV4dCB4PSIxMDAiIHk9IjIyOCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9Inh0Ij5GaW5nZXIgc2Vuc29yPC90ZXh0Pjx0ZXh0IHg9IjEwMCIgeT0iMjQ4IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPk1BWDMwMTAyICsgRVNQMzI8L3RleHQ+PHRleHQgeD0iMTAwIiB5PSIyNjQiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+cHVsc2Ugd2F2ZSAxMDAgSHosPC90ZXh0Pjx0ZXh0IHg9IjEwMCIgeT0iMjgwIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPmNsb2NrIHN5bmNlZCB0byBodWI8L3RleHQ+CjxyZWN0IHg9IjE2IiB5PSIzNTAiIHdpZHRoPSIxNjgiIGhlaWdodD0iODAiIHJ4PSI2IiBjbGFzcz0iYiByZiBkYXNoIiAvPjx0ZXh0IHg9IjEwMCIgeT0iMzgwIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHQiPkdhbGF4eSBGaXQgMzwvdGV4dD48dGV4dCB4PSIxMDAiIHk9IjQwMCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj53b3Jrb3V0IEhSLCBubyBsaXZlIGxpbms7PC90ZXh0Pjx0ZXh0IHg9IjEwMCIgeT0iNDE2IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPmV4cG9ydGVkIGFmdGVyIHNlc3Npb248L3RleHQ+CjwhLS0gcGhvbmUgLS0+CjxyZWN0IHg9IjIyNiIgeT0iMjgiIHdpZHRoPSIyMzgiIGhlaWdodD0iMjQwIiByeD0iOCIgY2xhc3M9ImIgcGgiIC8+PHRleHQgeD0iMzQ1IiB5PSI1MiIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9Inh0Ij5HYWxheHkgUzIzIMK3IEtvdGxpbiBhcHA8L3RleHQ+CjxyZWN0IHg9IjI0MCIgeT0iNjQiIHdpZHRoPSIyMTAiIGhlaWdodD0iMzgiIHJ4PSI0IiBjbGFzcz0icG4gYiIgLz48dGV4dCB4PSIzNDUiIHk9Ijg4IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPkNhbWVyYVggMzAgZnBzLCBleHBvc3VyZSArIFdCIGxvY2tlZDwvdGV4dD4KPHJlY3QgeD0iMjQwIiB5PSIxMTAiIHdpZHRoPSIyMTAiIGhlaWdodD0iMzgiIHJ4PSI0IiBjbGFzcz0icG4gYiIgLz48dGV4dCB4PSIzNDUiIHk9IjEzNCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5GYWNlIExhbmRtYXJrZXIgb24gR1BVPC90ZXh0Pgo8cmVjdCB4PSIyNDAiIHk9IjE1NiIgd2lkdGg9IjIxMCIgaGVpZ2h0PSIzOCIgcng9IjQiIGNsYXNzPSJwbiBiIiAvPjx0ZXh0IHg9IjM0NSIgeT0iMTgwIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPmxldmVsIEwxIC8gTDIgLyBMMyBwYWNrZXI8L3RleHQ+CjxyZWN0IHg9IjI0MCIgeT0iMjAyIiB3aWR0aD0iMjEwIiBoZWlnaHQ9IjUyIiByeD0iNCIgY2xhc3M9InBuIGIiIC8+PHRleHQgeD0iMzQ1IiB5PSIyMjQiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+V2ViU29ja2V0IGNsaWVudCAoZnJhbWVzKTwvdGV4dD48dGV4dCB4PSIzNDUiIHk9IjI0MiIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5NUVRUIGNsaWVudCAoY29tbWFuZHMsIGhlYWx0aCk8L3RleHQ+Cjxwb2x5bGluZSBwb2ludHM9IjE4NCw4MiAyMjYsODIiIGNsYXNzPSJhcnIiIG1hcmtlci1lbmQ9InVybCgjbWEpIj48L3BvbHlsaW5lPjx0ZXh0IHg9IjIwNSIgeT0iNzQiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4biI+bGlnaHQ8L3RleHQ+CjwhLS0gbmV0d29yayBiYW5kIC0tPgo8cmVjdCB4PSI1MDYiIHk9IjE2IiB3aWR0aD0iMTMyIiBoZWlnaHQ9IjU2OCIgcng9IjgiIGNsYXNzPSJiIG53IiAvPjx0ZXh0IHg9IjU3MiIgeT0iNDAiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4dCI+TG9jYWwgbmV0d29yazwvdGV4dD4KPHJlY3QgeD0iNTE4IiB5PSIxMjAiIHdpZHRoPSIxMDgiIGhlaWdodD0iNjQiIHJ4PSI0IiBjbGFzcz0icG4gYiIgLz48dGV4dCB4PSI1NzIiIHk9IjE0NiIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5XaS1GaSBhY2Nlc3M8L3RleHQ+PHRleHQgeD0iNTcyIiB5PSIxNjIiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+cG9pbnQgKHRvIGNvbmZpcm0pPC90ZXh0Pgo8cmVjdCB4PSI1MTgiIHk9IjIzNiIgd2lkdGg9IjEwOCIgaGVpZ2h0PSI3OCIgcng9IjQiIGNsYXNzPSJwbiBiIiAvPjx0ZXh0IHg9IjU3MiIgeT0iMjYwIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPk1pa3JvVGlrIGhFWCBTPC90ZXh0Pjx0ZXh0IHg9IjU3MiIgeT0iMjc2IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPnJvdXRpbmcsIHNwZWVkPC90ZXh0Pjx0ZXh0IHg9IjU3MiIgeT0iMjkyIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPmNhcHMgKHF1ZXVlcyk8L3RleHQ+CjxsaW5lIHgxPSI1NzIiIHkxPSIxODQiIHgyPSI1NzIiIHkyPSIyMzYiIGNsYXNzPSJhcnIiPjwvbGluZT4KPHJlY3QgeD0iNTE4IiB5PSIzODAiIHdpZHRoPSIxMDgiIGhlaWdodD0iNjQiIHJ4PSI0IiBjbGFzcz0icG4gYiBkYXNoIiAvPjx0ZXh0IHg9IjU3MiIgeT0iNDA2IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPlVTQiBjYWJsZSw8L3RleHQ+PHRleHQgeD0iNTcyIiB5PSI0MjIiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+YWRiIHJldmVyc2U8L3RleHQ+Cjx0ZXh0IHg9IjU3MiIgeT0iNDc2IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieG4iPmJhc2VsaW5lIGxpbms8L3RleHQ+PHRleHQgeD0iNTcyIiB5PSI0OTIiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4biI+d2l0aCBubyBXaS1GaTwvdGV4dD4KPCEtLSBodWIgLS0+CjxyZWN0IHg9IjY4MCIgeT0iMjgiIHdpZHRoPSI0MjQiIGhlaWdodD0iMzMwIiByeD0iOCIgY2xhc3M9ImIga2kiIC8+PHRleHQgeD0iODkyIiB5PSI1MiIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9Inh0Ij5LaW9zayBQQyBodWIgwrcgUnVzdCBwcm9ncmFtICsgTW9zcXVpdHRvIMK3IERlYmlhbjwvdGV4dD4KPHJlY3QgeD0iNjk2IiB5PSI2NiIgd2lkdGg9IjE5MCIgaGVpZ2h0PSI1MiIgcng9IjQiIGNsYXNzPSJwbiBiIiAvPjx0ZXh0IHg9Ijc5MSIgeT0iODgiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+V2ViU29ja2V0IHJlY2VpdmVyPC90ZXh0Pjx0ZXh0IHg9Ijc5MSIgeT0iMTA2IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPnNlcXVlbmNlICsgdGltZSBjaGVja3M8L3RleHQ+CjxyZWN0IHg9Ijg5OCIgeT0iNjYiIHdpZHRoPSIxOTAiIGhlaWdodD0iNTIiIHJ4PSI0IiBjbGFzcz0icG4gYiIgLz48dGV4dCB4PSI5OTMiIHk9Ijg4IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPlNpZ25hbCBjaGFpbjwvdGV4dD48dGV4dCB4PSI5OTMiIHk9IjEwNiIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5yZWdpb25zIOKGkiBQT1MvQ0hST00g4oaSIEhSPC90ZXh0Pgo8cmVjdCB4PSI2OTYiIHk9IjEzNCIgd2lkdGg9IjE5MCIgaGVpZ2h0PSI1MiIgcng9IjQiIGNsYXNzPSJwbiBiIiAvPjx0ZXh0IHg9Ijc5MSIgeT0iMTU2IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPk1vc3F1aXR0byBicm9rZXI8L3RleHQ+PHRleHQgeD0iNzkxIiB5PSIxNzQiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+TVFUVCAxODgzLCBXZWJTb2NrZXQgOTAwMTwvdGV4dD4KPHJlY3QgeD0iODk4IiB5PSIxMzQiIHdpZHRoPSIxOTAiIGhlaWdodD0iNTIiIHJ4PSI0IiBjbGFzcz0icG4gYiIgLz48dGV4dCB4PSI5OTMiIHk9IjE1NiIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5TdG9yYWdlPC90ZXh0Pjx0ZXh0IHg9Ijk5MyIgeT0iMTc0IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPlNRTGl0ZSArIHNlc3Npb24gZmlsZXM8L3RleHQ+CjxyZWN0IHg9IjY5NiIgeT0iMjAyIiB3aWR0aD0iMzkyIiBoZWlnaHQ9IjUyIiByeD0iNCIgY2xhc3M9InBuIGIiIC8+PHRleHQgeD0iODkyIiB5PSIyMjQiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+V2ViIHNlcnZlcjoga2lvc2sgc2NyZWVuIHBhZ2UgKyBhZG1pbiBwYWdlICsgc2Vzc2lvbiBkb3dubG9hZDwvdGV4dD48dGV4dCB4PSI4OTIiIHk9IjI0MiIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5IVFRQIDgwODA8L3RleHQ+CjxyZWN0IHg9Ijc5NiIgeT0iMjc2IiB3aWR0aD0iMTkyIiBoZWlnaHQ9IjY0IiByeD0iNCIgY2xhc3M9ImIgbnciIC8+PHRleHQgeD0iODkyIiB5PSIzMDIiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4dCI+S2lvc2sgc2NyZWVuPC90ZXh0Pjx0ZXh0IHg9Ijg5MiIgeT0iMzIwIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPmJwbSwgcXVhbGl0eSwgcHVsc2Ugd2F2ZTwvdGV4dD4KPHBvbHlsaW5lIHBvaW50cz0iODg2LDkyIDg5OCw5MiIgY2xhc3M9ImFyciI+PC9wb2x5bGluZT4KPHBvbHlsaW5lIHBvaW50cz0iOTkzLDExOCA5OTMsMTM0IiBjbGFzcz0iYXJyIj48L3BvbHlsaW5lPgo8cG9seWxpbmUgcG9pbnRzPSI4OTIsMjU0IDg5MiwyNzYiIGNsYXNzPSJhcnIgaHQiIG1hcmtlci1lbmQ9InVybCgjbWgpIj48L3BvbHlsaW5lPgo8IS0tIGxhcHRvcCAtLT4KPHJlY3QgeD0iNjgwIiB5PSI0MjAiIHdpZHRoPSI0MjQiIGhlaWdodD0iMTYwIiByeD0iOCIgY2xhc3M9ImIgbGEiIC8+PHRleHQgeD0iODkyIiB5PSI0NDQiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4dCI+TGFwdG9wIMK3IG1hbmFnZW1lbnQgbm9kZTwvdGV4dD4KPHJlY3QgeD0iNjk2IiB5PSI0NTgiIHdpZHRoPSIxOTAiIGhlaWdodD0iMTA0IiByeD0iNCIgY2xhc3M9InBuIGIiIC8+PHRleHQgeD0iNzkxIiB5PSI0ODQiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+QnJvd3NlcjogYWRtaW4gcGFnZTwvdGV4dD48dGV4dCB4PSI3OTEiIHk9IjUwMiIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5zdGFydC9zdG9wLCBzZXR0aW5ncyw8L3RleHQ+PHRleHQgeD0iNzkxIiB5PSI1MjAiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+bGl2ZSBsb2dzLCBkZXZpY2Ugc3RhdHVzPC90ZXh0Pgo8cmVjdCB4PSI4OTgiIHk9IjQ1OCIgd2lkdGg9IjE5MCIgaGVpZ2h0PSIxMDQiIHJ4PSI0IiBjbGFzcz0icG4gYiIgLz48dGV4dCB4PSI5OTMiIHk9IjQ4NCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5QeXRob248L3RleHQ+PHRleHQgeD0iOTkzIiB5PSI1MDIiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+cmVmZXJlbmNlIHNpZ25hbCBjaGFpbiw8L3RleHQ+PHRleHQgeD0iOTkzIiB5PSI1MjAiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+cmVwbGF5IHN3ZWVwcywgYW5hbHlzaXMsPC90ZXh0Pjx0ZXh0IHg9Ijk5MyIgeT0iNTM4IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPnBsb3RzIGZvciB0aGUgcmVwb3J0PC90ZXh0Pgo8IS0tIGFycm93czogZnJhbWVzIC0tPgo8cG9seWxpbmUgcG9pbnRzPSI0NjQsMjI4IDUwNiwyMjggNTA2LDE1MiA1MTgsMTUyIiBjbGFzcz0iYXJyIHdzIj48L3BvbHlsaW5lPgo8cG9seWxpbmUgcG9pbnRzPSI2MjYsMjc1IDY2MiwyNzUgNjYyLDkyIDY5Niw5MiIgY2xhc3M9ImFyciB3cyIgbWFya2VyLWVuZD0idXJsKCNtdykiPjwvcG9seWxpbmU+Cjx0ZXh0IHg9IjQ1OCIgeT0iMjk2IiB0ZXh0LWFuY2hvcj0iZW5kIiBjbGFzcz0ieHMiIHN0eWxlPSJmaWxsOnZhcigtLXBoLXMpO2ZvbnQtd2VpZ2h0OjYwMCI+ZnJhbWUgKyBwb2ludHMgKyB0aW1lPC90ZXh0Pgo8cG9seWxpbmUgcG9pbnRzPSI0NjQsMjUwIDQ5MCwyNTAgNDkwLDQxMiA1MTgsNDEyIiBjbGFzcz0iYXJyIHdzIGRhc2giPjwvcG9seWxpbmU+Cjxwb2x5bGluZSBwb2ludHM9IjYyNiw0MTIgNjUwLDQxMiA2NTAsMTAwIDY5NiwxMDAiIGNsYXNzPSJhcnIgd3MgZGFzaCIgbWFya2VyLWVuZD0idXJsKCNtdykiPjwvcG9seWxpbmU+CjwhLS0gTVFUVCAtLT4KPHBvbHlsaW5lIHBvaW50cz0iMTg0LDI0OCA0OTgsMjQ4IDQ5OCwxNzAgNTE4LDE3MCIgY2xhc3M9ImFyciBtcSI+PC9wb2x5bGluZT4KPHBvbHlsaW5lIHBvaW50cz0iNjI2LDMwMCA2NzYsMzAwIDY3NiwxNzAgNjk2LDE3MCIgY2xhc3M9ImFyciBtcSIgbWFya2VyLWVuZD0idXJsKCNtbSkiPjwvcG9seWxpbmU+Cjx0ZXh0IHg9IjM0MCIgeT0iMzIwIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiIHN0eWxlPSJmaWxsOnZhcigtLW1xKTtmb250LXdlaWdodDo2MDAiPk1RVFQ6IGZpbmdlciBwdWxzZSB3YXZlLCBwaG9uZSBoZWFsdGg8L3RleHQ+Cjxwb2x5bGluZSBwb2ludHM9Ijc2MCw0MjAgNzYwLDE4NiIgY2xhc3M9ImFyciBtcSIgbWFya2VyLXN0YXJ0PSJ1cmwoI21tKSIgbWFya2VyLWVuZD0idXJsKCNtbSkiPjwvcG9seWxpbmU+Cjx0ZXh0IHg9Ijc1MiIgeT0iMzk2IiB0ZXh0LWFuY2hvcj0iZW5kIiBjbGFzcz0ieHMiIHN0eWxlPSJmaWxsOnZhcigtLW1xKSI+TVFUVDwvdGV4dD4KPHBvbHlsaW5lIHBvaW50cz0iODQwLDQyMCA4NDAsMjU0IiBjbGFzcz0iYXJyIGh0IiBtYXJrZXItZW5kPSJ1cmwoI21oKSI+PC9wb2x5bGluZT4KPHRleHQgeD0iODQ4IiB5PSIzOTYiIGNsYXNzPSJ4cyIgc3R5bGU9ImZpbGw6dmFyKC0tbGEtcykiPkhUVFA8L3RleHQ+Cjxwb2x5bGluZSBwb2ludHM9Ijk5Myw0MjAgOTkzLDE4NiIgY2xhc3M9ImFyciIgbWFya2VyLWVuZD0idXJsKCNtYSkiPjwvcG9seWxpbmU+Cjx0ZXh0IHg9IjEwMDEiIHk9IjM5NiIgY2xhc3M9InhzIj5zZXNzaW9uIGZpbGVzPC90ZXh0Pgo8cG9seWxpbmUgcG9pbnRzPSIxODQsMzkwIDI2MCwzOTAgMjYwLDU2MCA2NjAsNTYwIDY2MCw1MjAgNjgwLDUyMCIgY2xhc3M9ImFyciBkYXNoIj48L3BvbHlsaW5lPgo8dGV4dCB4PSI0MjAiIHk9IjU1MiIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhuIj5GaXQgMyB3b3Jrb3V0IGRhdGE6IHN5bmNlZCB0byBTYW1zdW5nIEhlYWx0aCwgZG93bmxvYWRlZCwgYWxpZ25lZCBieSB0aW1lIGluIFB5dGhvbjwvdGV4dD4KPC9zdmc+)

**Figure 2.** The whole system. Thick blue: frames from the phone to the hub, over Wi-Fi through the hEX S, or over a USB cable as a baseline with no wireless link (dashed). Dashed teal: MQTT; the phone also receives commands this way (not drawn). Purple: web pages from the hub to its own screen and the laptop. All devices sit on one closed network with no internet path. The hub's port speed and which access point the phone joins are still to confirm.

## What happens to one frame

The phone stops after face points; the hub does everything from skin averaging on. Each step stamps its time, so the delay of each part can be measured (t0 to t6).

![](data:image/svg+xml;base64,PHN2ZyB2aWV3Ym94PSIwIDAgMTEyMCAzMzAiIHJvbGU9ImltZyIgYXJpYS1sYWJlbD0iUGVyLWZyYW1lIHBpcGVsaW5lOiBvbiB0aGUgcGhvbmUgY2FwdHVyZSwgZmFjZSBwb2ludHMsIHBhY2sgYW5kIHNlbmQ7IG9uIHRoZSBodWIgcmVjZWl2ZSwgZGVjb2RlLCByZWdpb24gYXZlcmFnZXMsIHJlc2FtcGxlLCBQT1Mgb3IgQ0hST00sIGZpbHRlciwgaGVhcnQgcmF0ZSwgcHVibGlzaCBhbmQgc2hvdy4gVGltZSBzdGFtcHMgdDAgdG8gdDYgbWFyayBlYWNoIHN0ZXAuIiBzdHlsZT0ibWluLXdpZHRoOjk0MHB4Ij4KPGRlZnM+PG1hcmtlciBpZD0icGEiIHZpZXdib3g9IjAgMCAxMCAxMCIgcmVmeD0iOSIgcmVmeT0iNSIgbWFya2Vyd2lkdGg9IjciIG1hcmtlcmhlaWdodD0iNyIgb3JpZW50PSJhdXRvIj48cGF0aCBkPSJNMCwxIEwxMCw1IEwwLDkgeiIgY2xhc3M9ImFmIiAvPjwvbWFya2VyPjwvZGVmcz4KPHRleHQgeD0iMTYiIHk9IjI2IiBjbGFzcz0ieG4iPlBIT05FIChldmVyeSBmcmFtZSk8L3RleHQ+CjxyZWN0IHg9IjE2IiB5PSIzOCIgd2lkdGg9IjE4MCIgaGVpZ2h0PSI3OCIgcng9IjUiIGNsYXNzPSJiIHBoIiAvPjx0ZXh0IHg9IjEwNiIgeT0iNjYiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4dCI+Q2FwdHVyZTwvdGV4dD48dGV4dCB4PSIxMDYiIHk9Ijg2IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPllVViBmcmFtZSwgc2Vuc29yPC90ZXh0Pjx0ZXh0IHg9IjEwNiIgeT0iMTAyIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPnRpbWUgc3RhbXAgdDA8L3RleHQ+CjxyZWN0IHg9IjIzMiIgeT0iMzgiIHdpZHRoPSIxODAiIGhlaWdodD0iNzgiIHJ4PSI1IiBjbGFzcz0iYiBwaCIgLz48dGV4dCB4PSIzMjIiIHk9IjY2IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHQiPkZhY2UgcG9pbnRzPC90ZXh0Pjx0ZXh0IHg9IjMyMiIgeT0iODYiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+NDc4IHBvaW50cyBvbiBHUFU7PC90ZXh0Pjx0ZXh0IHg9IjMyMiIgeT0iMTAyIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPmRvbmUgYXQgdDE8L3RleHQ+CjxyZWN0IHg9IjQ0OCIgeT0iMzgiIHdpZHRoPSIxODAiIGhlaWdodD0iNzgiIHJ4PSI1IiBjbGFzcz0iYiBwaCIgLz48dGV4dCB4PSI1MzgiIHk9IjY2IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHQiPlBhY2sgYnkgbGV2ZWw8L3RleHQ+PHRleHQgeD0iNTM4IiB5PSI4NiIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5KUEVHIC8gc2tpbiBjcm9wIC8gUkdCPC90ZXh0Pjx0ZXh0IHg9IjUzOCIgeT0iMTAyIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPm1lYW5zOyBzZW50IGF0IHQyPC90ZXh0Pgo8cG9seWxpbmUgcG9pbnRzPSIxOTYsNzcgMjMyLDc3IiBjbGFzcz0iYXJyIiBtYXJrZXItZW5kPSJ1cmwoI3BhKSI+PC9wb2x5bGluZT48cG9seWxpbmUgcG9pbnRzPSI0MTIsNzcgNDQ4LDc3IiBjbGFzcz0iYXJyIiBtYXJrZXItZW5kPSJ1cmwoI3BhKSI+PC9wb2x5bGluZT4KPHBvbHlsaW5lIHBvaW50cz0iNjI4LDc3IDcwMCw3NyA3MDAsMTY2IDEwNiwxNjYgMTA2LDE5MCIgY2xhc3M9ImFyciB3cyIgbWFya2VyLWVuZD0idXJsKCNtdykiPjwvcG9seWxpbmU+Cjx0ZXh0IHg9IjcwMCIgeT0iNjAiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyIgc3R5bGU9ImZpbGw6dmFyKC0tcGgtcyk7Zm9udC13ZWlnaHQ6NjAwIj5XZWJTb2NrZXQ8L3RleHQ+Cjx0ZXh0IHg9IjE2IiB5PSIxODYiIGNsYXNzPSJ4biI+SFVCPC90ZXh0Pgo8cmVjdCB4PSIxNiIgeT0iMTk2IiB3aWR0aD0iMTgwIiBoZWlnaHQ9Ijc4IiByeD0iNSIgY2xhc3M9ImIga2kiIC8+PHRleHQgeD0iMTA2IiB5PSIyMjQiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4dCI+UmVjZWl2ZTwvdGV4dD48dGV4dCB4PSIxMDYiIHk9IjI0NCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj50MzsgY2hlY2sgc2VxdWVuY2U8L3RleHQ+PHRleHQgeD0iMTA2IiB5PSIyNjAiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+bnVtYmVyIGZvciBnYXBzPC90ZXh0Pgo8cmVjdCB4PSIyMzIiIHk9IjE5NiIgd2lkdGg9IjE4MCIgaGVpZ2h0PSI3OCIgcng9IjUiIGNsYXNzPSJiIGtpIiAvPjx0ZXh0IHg9IjMyMiIgeT0iMjI0IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHQiPlJlZ2lvbiBhdmVyYWdlczwvdGV4dD48dGV4dCB4PSIzMjIiIHk9IjI0NCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5kZWNvZGUsIDMgc2tpbiByZWdpb25zLDwvdGV4dD48dGV4dCB4PSIzMjIiIHk9IjI2MCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5tZWFuIFIsIEcsIEI7IHQ0PC90ZXh0Pgo8cmVjdCB4PSI0NDgiIHk9IjE5NiIgd2lkdGg9IjE4MCIgaGVpZ2h0PSI3OCIgcng9IjUiIGNsYXNzPSJiIGtpIiAvPjx0ZXh0IHg9IjUzOCIgeT0iMjI0IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHQiPlJlc2FtcGxlPC90ZXh0Pjx0ZXh0IHg9IjUzOCIgeT0iMjQ0IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPnRvIGFuIGV2ZW4gMzAgSHo8L3RleHQ+PHRleHQgeD0iNTM4IiB5PSIyNjAiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+dXNpbmcgdDAsIG5vdCB0MzwvdGV4dD4KPHJlY3QgeD0iNjY0IiB5PSIxOTYiIHdpZHRoPSIxODAiIGhlaWdodD0iNzgiIHJ4PSI1IiBjbGFzcz0iYiBraSIgLz48dGV4dCB4PSI3NTQiIHk9IjIyNCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9Inh0Ij5QT1Mgb3IgQ0hST008L3RleHQ+PHRleHQgeD0iNzU0IiB5PSIyNDQiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+cHVsc2UgdHJhY2UsIGJhbmQtcGFzczwvdGV4dD48dGV4dCB4PSI3NTQiIHk9IjI2MCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj4wLjfigJM0IEh6PC90ZXh0Pgo8cmVjdCB4PSI4ODAiIHk9IjE5NiIgd2lkdGg9IjIyNCIgaGVpZ2h0PSI3OCIgcng9IjUiIGNsYXNzPSJiIGtpIiAvPjx0ZXh0IHg9Ijk5MiIgeT0iMjI0IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHQiPkhlYXJ0IHJhdGUgKyBxdWFsaXR5PC90ZXh0Pjx0ZXh0IHg9Ijk5MiIgeT0iMjQ0IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPjE1IHMgd2luZG93LCBldmVyeSAxIHM7IHQ1PC90ZXh0Pjx0ZXh0IHg9Ijk5MiIgeT0iMjYwIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPk1RVFQgcHVibGlzaDsgb24gc2NyZWVuIHQ2PC90ZXh0Pgo8cG9seWxpbmUgcG9pbnRzPSIxOTYsMjM1IDIzMiwyMzUiIGNsYXNzPSJhcnIiIG1hcmtlci1lbmQ9InVybCgjcGEpIj48L3BvbHlsaW5lPjxwb2x5bGluZSBwb2ludHM9IjQxMiwyMzUgNDQ4LDIzNSIgY2xhc3M9ImFyciIgbWFya2VyLWVuZD0idXJsKCNwYSkiPjwvcG9seWxpbmU+PHBvbHlsaW5lIHBvaW50cz0iNjI4LDIzNSA2NjQsMjM1IiBjbGFzcz0iYXJyIiBtYXJrZXItZW5kPSJ1cmwoI3BhKSI+PC9wb2x5bGluZT48cG9seWxpbmUgcG9pbnRzPSI4NDQsMjM1IDg4MCwyMzUiIGNsYXNzPSJhcnIiIG1hcmtlci1lbmQ9InVybCgjcGEpIj48L3BvbHlsaW5lPgo8dGV4dCB4PSIxNiIgeT0iMzA2IiBjbGFzcz0ieG4iPkwzIChSR0IgbWVhbnMgb25seSkgc2tpcHMgJnF1b3Q7ZGVjb2RlJnF1b3Q7IG9uIHRoZSBodWI6IHRoZSBwaG9uZSBkb2VzIHRoZSBhdmVyYWdpbmcsIHNvIHRoZSBodWIgc3RhcnRzIGF0ICZxdW90O1Jlc2FtcGxlJnF1b3Q7LjwvdGV4dD4KPC9zdmc+)

**Figure 3.** The per-frame data flow. The delay a person feels is t6 − t0 for the newest frame; the reading itself always covers the last 15 s, which is a separate, fixed lag and is reported apart.

## Three levels of what the phone sends

The main design variable is how much of the image crosses the network. Each level down sends far less, but moves a little more work onto the phone and gives the hub less to check. The rates are rough calculations at 30 fps; the experiment measures the real ones.

**L1** whole frame JPEG + points, 640×480≈ 6–14 Mbit/s

**L2** skin crop JPEG + points≈ 1–2.5 Mbit/s

**L3** mean R, G, B of 3 regions only≈ 0.03 Mbit/s

Bars on a logarithmic scale. L1 assumes 25 to 60 KB per JPEG at quality 80 to 95; L2 assumes a crop around the face of about 5 to 10 KB; L3 is 3 regions × 3 numbers plus a 32-byte header. Face points add about 0.1 Mbit/s if only the needed subset is sent (see [Technical](#technical)).

| Level | Hub can still… | Privacy | Tests |
|----|----|----|----|
| L1 frame + points | Change regions, skin mask and algorithm; save a replayable master | Face image on the LAN | JPEG quality, resolution, bandwidth caps |
| L2 crop + points | Change skin mask and algorithm inside the crop | Part of the face on the LAN | JPEG quality of a small image |
| L3 RGB means | Change only the algorithm (POS or CHROM) and filters | No image leaves the phone | Uncompressed baseline; lost and late messages |

L3 is also the honest "best case": colours averaged before any compression, which is what the literature recommends. Comparing L1 and L2 against L3 on the same frames shows directly what compression costs.

[← Stack](#stack)[Next: Technical →](#technical)

## Technical design in detail

## Phone app: one screen, five parts

| Part | Library | What it does |
|----|----|----|
| Camera | CameraX (ImageAnalysis), with Camera2 settings through Camera2Interop | 640×480 (also 1280×720, 320×240 for tests), 30 fps target; locks auto exposure and auto white balance once the face is lit; turns off any scene or beauty processing it can; reads the sensor time stamp of each frame |
| Face points | MediaPipe Tasks Vision, Face Landmarker, live-stream mode, `Delegate.GPU` (CPU as a setting) | 478 points; drops a frame if the previous one is still being processed, so the queue never grows |
| Packer | Android's JPEG encoder | Builds the L1, L2 or L3 message (format below); measures its own encode time |
| Sender | OkHttp WebSocket client | Connects to `ws://hub:8080/ingest` (or `ws://localhost:8080` over USB with `adb reverse`); reconnects with back-off; keeps a 1-second send buffer, then drops oldest frames and counts them |
| Control and health | An MQTT client library (Eclipse Paho or HiveMQ) | Subscribes to commands; publishes temperature, frame rate, detection time and drop counts every second; registers a last will of "offline" |

The screen shows the camera preview with the three skin regions drawn on it and a small status line. Keep the phone on its charger during sessions (its battery is worn); battery drain is measured in one separate unplugged run per level.

## Frame message format

One binary WebSocket message per frame. All numbers are little-endian. Sending only the 60 or so face points that outline the three regions, as 16-bit pixel coordinates, keeps points to about 240 bytes instead of 3.8 KB for all 478 as floats.

| Field | Type | Meaning |
|----|----|----|
| magic, version | u16, u8 | Format check, so a wrong sender is rejected |
| level | u8 | 1, 2 or 3 |
| seq | u32 | Frame counter; a gap means a lost frame |
| t0_capture_ns | i64 | Sensor time of the frame, converted to phone wall-clock time |
| t1_points_ns, t2_send_ns | i64, i64 | When face points finished; when the message was sent |
| width, height, jpeg_quality | u16, u16, u8 | Image size and setting (0 for L3) |
| n_points, points | u16, n × (u16, u16) | Region outline points in image pixels (L1, L2) |
| crop_x, crop_y | u16, u16 | Where the crop sits in the full frame (L2) |
| payload | bytes | JPEG (L1, L2), or 3 regions × (R, G, B, pixel count) as f32 (L3) |

## MQTT topics

QoS is MQTT's delivery level: 0 means at most once (may be lost), 1 means at least once (repeated until acknowledged). A retained message is kept by the broker and handed to anyone who subscribes later.

| Topic | From → to | QoS, retained | Content |
|----|----|----|----|
| `rppg/ctrl/config` | laptop → phone, hub | 1, retained | level, JPEG quality, resolution, frame rate, detector CPU/GPU, algorithm POS/CHROM, window length |
| `rppg/ctrl/session` | laptop → all | 1 | start or stop, session id, volunteer code, condition name |
| `rppg/hub/hr` | hub → screen, laptop | 0 | time, bpm, quality label, SNR, window length, level |
| `rppg/hub/stats` | hub → laptop | 0 | frames in, gaps, late frames, CPU, delay percentiles, bytes per second |
| `rppg/phone/health` | phone → laptop | 0 | temperature, battery, fps, detection and encode times, dropped frames |
| `rppg/ref/ppg` | ESP32 → hub | 1 | time of first sample, 25 red and infrared samples |
| `rppg/ref/hr` | ESP32 → hub | 0 | the sensor's own heart rate, for a live check |
| `rppg/+/status` | each device, broker | 1, retained | "online" on connect; the broker sends the last will "offline" when a device drops |
| `rppg/log` | all → laptop | 0 | warnings and errors as short text |

## Signal chain on the hub

The same steps run in Rust on the hub and in Python on the laptop. The Python version is the reference: on one recorded session the two must agree within 0.5 bpm on every 15 s window before any Rust result is trusted.

1.  **Regions.** From the face points, build three polygons: forehead and both cheeks. Inside each, keep pixels whose colour falls in a skin range (YCrCb thresholds) to drop eyebrows, hair and shadows.
2.  **Averages.** Mean R, G, B per region per frame, with the pixel count. A region with too few skin pixels is marked missing for that frame.
3.  **Resample.** Place each average at its capture time t0 and interpolate to an even 30 Hz grid; gaps longer than 0.5 s are marked and not bridged.
4.  **Pulse trace.** POS on 1.6 s windows (48 samples), overlapped and added; CHROM as the second algorithm. Regions are combined weighted by their own signal quality.
5.  **Filter.** Band-pass 0.7 to 4 Hz (42 to 240 bpm), a 4th-order Butterworth run forward and backward offline, forward only live.
6.  **Heart rate.** Over the last 15 s, every 1 s: Welch spectrum, strongest peak in band, check whether half that frequency also has a strong peak (the true rate may be half), and the signal-to-noise ratio (SNR) below.
7.  **Quality label.** Good at SNR ≥ 3 dB, fair at ≥ 0 dB, weak below; weak readings are published but not shown as numbers.

POS, per window of the normalised colour C = \[R, G, B\] / mean over the window:\
S1 = G − B\
S2 = G + B − 2R\
h = S1 + (σ(S1) / σ(S2)) · S2\
CHROM: X = 3R − 2G, Y = 1.5R + G − 1.5B, both band-passed, then h = X − (σ(X) / σ(Y)) · Y\
SNR = 10 · log10( power within ±0.1 Hz of the peak and its first harmonic / all other power in 0.7–4 Hz )

POS from Wang et al. 2017; CHROM from de Haan and Jeanne 2013; the SNR form follows de Haan and Jeanne 2013. A 15 s window gives a raw frequency step of 4 bpm; zero-padding draws a finer curve but adds no information, which is worth one line in the report.

## One clock for every device

Camera, hub and finger sensor must share one time base, or the 15 s windows compare different heartbeats. The hub is the time master.

- **Hub:** runs chrony as a local time server on the LAN.
- **ESP32:** syncs to the hub by SNTP at start and every 10 minutes, and stamps each batch with the time of its first sample.
- **Phone:** an ordinary Android app cannot set the system clock, so it measures its offset to the hub instead: every 5 s it sends a small ping over the WebSocket, the hub replies with its own receive and send times, and the phone computes the offset as NTP does, keeping the estimate from the ping with the shortest round trip.
- **Check per session:** one sharp event seen by both, such as tapping the finger sensor in front of the camera, confirms the alignment within a frame or two.

offset = ((t_hub_receive − t_phone_send) + (t_hub_send − t_phone_receive)) / 2\
round trip = (t_phone_receive − t_phone_send) − (t_hub_send − t_hub_receive)

## Hub program (Rust)

| Module | Planned library | Job |
|----|----|----|
| Runtime | tokio | Runs the receiver, processing, MQTT and web server side by side |
| Ingest | axum WebSocket route | Parses frame messages, checks sequence and times, answers time pings, writes delay stats |
| Decode | a JPEG decoder crate (such as zune-jpeg or turbojpeg) | JPEG to RGB; decode only the region bounding box where the decoder allows |
| Signal | rustfft, own filter code | Steps 1 to 7 above |
| MQTT | rumqttc, connecting to the local Mosquitto | Publishes results, stats and logs; reads config, session commands and the finger sensor |
| Storage | rusqlite | Sessions, conditions, results, events in SQLite; per-frame region averages and raw finger samples in CSV files per session |
| Recorder | files on disk | When a session is marked "master", saves every L1 message as received, for replay |
| Web | axum + static HTML | Kiosk screen page, admin page, session download; pages get live data from Mosquitto's WebSocket port |
| Replay | same program, file input | Feeds a stored master back through the chain at any JPEG quality, crop, resolution or frame rate, as fast as the CPU allows |

**CPU budget.** The hub has 2 cores and 4 threads. At L1, decoding 30 JPEGs a second at 640×480 is the main cost; POS and the spectrum are small next to it. Face detection stays on the phone for this reason. The first build measures CPU per step at 30 fps, and if decoding is too slow, the hub decodes at reduced size or only the face's bounding box.

## Screens and management

### Kiosk screen

- Large bpm with its quality label, or "hold still" when weak
- Face guide and a progress ring for the first 15 s
- Last 10 s of pulse wave
- Small footer: level, fps, delay, "not a medical device"

### Admin page on the laptop

- Device status from last wills: phone, ESP32, hub
- Session controls: volunteer code, condition, start, stop, mark as master
- Settings: level, JPEG quality, resolution, fps, detector, algorithm
- Live charts: camera vs finger HR, delay, bytes per second, drops; scrolling log

## Network test tools

| Tool | Where | Used for | Watch out for |
|----|----|----|----|
| MikroTik simple queue, `max-limit` | hEX S, on the phone's address | Speed caps: 20, 8, 4, 2 Mbit/s | Simple queues do not limit FastTracked connections, so exclude the phone's traffic from FastTrack. The cap only acts if the phone's traffic passes through the hEX S CPU, not only its switch chip; check with the queue's counters. |
| Linux `tc netem` | hub's network port | Added delay with jitter (50 ms ± 10, 200 ms ± 50) and random loss (1%, 5%) | WebSocket runs over TCP, so "loss" shows up as delay and stalls, not missing frames; that is itself a result worth reporting. |
| USB with `adb reverse` | phone to hub | Baseline link with no Wi-Fi in the path | Needs the phone cabled to the hub, not the laptop. |

**Security:** closed LAN, no port forwarding, Mosquitto with a password even on the LAN, admin page on the LAN only. Face images in master recordings stay on the hub and are deleted after analysis.

[← System](#system)[Next: Experiment →](#experiment)

## Experiment and setup

## Record once at high quality, then test every setting on the same heartbeats

If each JPEG quality were tested in a new recording, the heart rate, light and the person's movement would change between runs, and the effect of quality would drown in that noise. So each volunteer is recorded once as an L1 master (640×480, JPEG quality 95, 30 fps, with face points and time stamps), with the finger sensor running. The hub then replays the master at every other setting. Only things that need the live system (delay, network faults, phone heat) are tested live.

![](data:image/svg+xml;base64,PHN2ZyB2aWV3Ym94PSIwIDAgMTEwMCAzMDAiIHJvbGU9ImltZyIgYXJpYS1sYWJlbD0iQmVuY2gsIHNlZW4gZnJvbSBhYm92ZTogdGhlIHZvbHVudGVlciBzaXRzIDAuNiBtIGZyb20gdGhlIHBob25lIG9uIGEgc3RhbmQ7IGEgZnJvbnQgTEVEIGxhbXAgYXQgNDUgZGVncmVlczsgZmluZ2VyIHNlbnNvciBvbiB0aGUgbGVmdCBpbmRleCBmaW5nZXI7IEdhbGF4eSBGaXQgMyB3YXRjaCBvbiB0aGUgbGVmdCB3cmlzdDsgdGhlIGtpb3NrIHNjcmVlbiBiZWhpbmQgdGhlIHBob25lOyB0aGUgbGFwdG9wIHRvIHRoZSBzaWRlIGZvciB0aGUgb3BlcmF0b3IuIiBzdHlsZT0ibWluLXdpZHRoOjc2MHB4Ij4KPHJlY3QgeD0iMjAiIHk9IjIwIiB3aWR0aD0iMTA2MCIgaGVpZ2h0PSIyNjAiIHJ4PSI4IiBjbGFzcz0icG4gYiIgLz4KPHRleHQgeD0iMzYiIHk9IjQ0IiBjbGFzcz0ieG4iPlRPUCBWSUVXIE9GIFRIRSBCRU5DSDwvdGV4dD4KPGNpcmNsZSBjeD0iMjAwIiBjeT0iMTUwIiByPSI0NiIgY2xhc3M9ImIgbnciPjwvY2lyY2xlPjx0ZXh0IHg9IjIwMCIgeT0iMTQ2IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHQiPlZvbHVudGVlcjwvdGV4dD48dGV4dCB4PSIyMDAiIHk9IjE2NCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5zZWF0ZWQsIHN0aWxsPC90ZXh0Pgo8cmVjdCB4PSIxMjAiIHk9IjIxNCIgd2lkdGg9IjE1MCIgaGVpZ2h0PSI0NiIgcng9IjUiIGNsYXNzPSJiIHJmIiAvPjx0ZXh0IHg9IjE5NSIgeT0iMjM2IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPmZpbmdlciBzZW5zb3IgKGxlZnQgaW5kZXgpPC90ZXh0Pjx0ZXh0IHg9IjE5NSIgeT0iMjUyIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPisgR2FsYXh5IEZpdCAzIChsZWZ0IHdyaXN0KTwvdGV4dD4KPHJlY3QgeD0iNDcwIiB5PSIxMjIiIHdpZHRoPSI0MCIgaGVpZ2h0PSI1NiIgcng9IjYiIGNsYXNzPSJiIHBoIiAvPjx0ZXh0IHg9IjQ5MCIgeT0iMjAwIiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHMiPlMyMyBvbiBzdGFuZDwvdGV4dD4KPGxpbmUgeDE9IjI0NiIgeTE9IjE1MCIgeDI9IjQ3MCIgeTI9IjE1MCIgY2xhc3M9ImFyciBkYXNoIj48L2xpbmU+PHRleHQgeD0iMzU4IiB5PSIxNDAiIHRleHQtYW5jaG9yPSJtaWRkbGUiIGNsYXNzPSJ4cyI+MC42IG0gKDAuNeKAkzAuOCk8L3RleHQ+CjxyZWN0IHg9IjQyMCIgeT0iNTAiIHdpZHRoPSI4MCIgaGVpZ2h0PSIzNCIgcng9IjUiIGNsYXNzPSJiIHJmIiBzdHlsZT0iZmlsbDp2YXIoLS1wYW5lbCkiIC8+PHRleHQgeD0iNDYwIiB5PSI3MiIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5MRUQgbGFtcDwvdGV4dD4KPGxpbmUgeDE9IjQzMCIgeTE9Ijg0IiB4Mj0iMjUwIiB5Mj0iMTMwIiBjbGFzcz0iYXJyIj48L2xpbmU+PHRleHQgeD0iMzIwIiB5PSI5NiIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhuIj5mcm9udCBsaWdodCwgYWJvdXQgNDXCsDwvdGV4dD4KPHJlY3QgeD0iNTYwIiB5PSIxMDQiIHdpZHRoPSIxNjAiIGhlaWdodD0iOTIiIHJ4PSI2IiBjbGFzcz0iYiBraSIgLz48dGV4dCB4PSI2NDAiIHk9IjE0NCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9Inh0Ij5LaW9zayBQQzwvdGV4dD48dGV4dCB4PSI2NDAiIHk9IjE2NCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5zY3JlZW4gZmFjZXMgdm9sdW50ZWVyPC90ZXh0Pgo8cmVjdCB4PSI4MjAiIHk9IjEwNCIgd2lkdGg9IjIyMCIgaGVpZ2h0PSI5MiIgcng9IjYiIGNsYXNzPSJiIGxhIiAvPjx0ZXh0IHg9IjkzMCIgeT0iMTQ0IiB0ZXh0LWFuY2hvcj0ibWlkZGxlIiBjbGFzcz0ieHQiPkxhcHRvcDwvdGV4dD48dGV4dCB4PSI5MzAiIHk9IjE2NCIgdGV4dC1hbmNob3I9Im1pZGRsZSIgY2xhc3M9InhzIj5vcGVyYXRvciwgb3V0IG9mIGNhbWVyYSB2aWV3PC90ZXh0Pgo8dGV4dCB4PSI1NjAiIHk9IjI0OCIgY2xhc3M9InhuIj5CYWNrZ3JvdW5kIHBsYWluIGFuZCBzdGlsbDsgbm8gd2luZG93IGJlaGluZCB0aGUgZmFjZTsgZmxpY2tlci1mcmVlIGxhbXA7IHJvb20gbGlnaHRzIHRoZSBzYW1lIGV2ZXJ5IHNlc3Npb24uPC90ZXh0Pgo8L3N2Zz4=)

**Figure 4.** The bench. The face should fill a good part of the frame (an earlier home test lost a 60-pixel face lit from behind), and the lamp stays at the same place for every volunteer.

## Volunteer protocol

Five to eight volunteers, covering a range of skin tones, each about 5½ minutes of recording plus 10 minutes of setup and consent. The three scored conditions give 20 windows of 15 s per person, each with one camera reading and one reference reading, so five people give about 100 pairs and eight people about 160.

| Condition | Length | 15 s windows | Tests |
|----|----|----|----|
| Still, lamp on, 0.6 m | 2 min | 8 | Best case; the base for every replay sweep |
| Still, lamp off, room light only | 1 min | 4 | Camera noise in dim light |
| After 30 s of squats, seated and still | 2 min | 8 | Someone who arrives out of breath; whether the reading follows a falling heart rate |
| Movement check: talks and turns the head | 30 s | not scored | That the screen shows "hold still" or "try again" instead of a wrong number |

Record each volunteer's skin type on the Fitzpatrick scale (I to VI, self-chosen from a chart) and the room light level from the phone's light sensor. Written consent covers what is recorded, where it is kept, deletion after analysis, and the right to stop. Ask the lecturer whether filming classmates needs anything more.

## The Galaxy Fit 3 as the second comparison

The finger sensor stays the main reference, because it streams its pulse wave live on the hub's clock. The Fit 3 adds an independent wrist reading, but it cannot join the system live: it is a fitness band running a small real-time system, not Wear OS, and it cannot install other apps (Digital Trends review), and no route was found for it to broadcast heart rate over Bluetooth to other devices. Samsung's Health Data SDK only reads data after it has synced to the phone. So the watch's data is collected after each session and lined up by time.

1.  **Before:** phone, watch, hub and laptop all on automatic network time; the watch paired to the phone that runs Samsung Health.
2.  **During:** start a workout on the Fit 3 (for example "Other workout") when the recording starts, since a workout records heart rate more densely than all-day tracking. Make one visible sync event at the start, such as a tap on the finger sensor in front of the camera, and note the watch's clock time in the session log.
3.  **After:** end the workout, let it sync, then in Samsung Health open Settings and Download personal data; the files land in the phone's Downloads folder under Samsung Health.
4.  **Align:** a Python script reads the workout's heart rate samples, shifts them by any measured clock offset, and bins them into the same 15 s windows as the camera and finger sensor.

**To confirm with a test workout on 19 December:** how often the exported workout heart rate is sampled, and the file format of the download. Wrist sensors also smooth and lag a few seconds behind a finger sensor, which matters most in the after-exercise condition, so the report treats the watch as a check, not as ground truth.

## Replay sweeps on the masters

Every sweep runs on all masters and the three scored conditions above, changing one setting at a time from the base (L1, quality 95, 640×480, 30 fps, POS).

| Setting | Values | Question |
|----|----|----|
| JPEG quality (L1) | 95, 80, 60, 40, 20, 10 | Where does accuracy start to fall, and how does that compare with video codecs (McDuff et al. 2017)? |
| Resolution (L1) | 640×480, 320×240, 160×120 | How few skin pixels are enough? |
| Level | L1, L2, L3 (L3 computed from the master's pixels, as the phone would) | What does sending the image cost against sending averages? |
| Frame rate | 30, 15, 10 fps (dropping frames) | Can the link carry half as many frames safely? |
| Algorithm | POS, CHROM | Does the choice matter more than the network setting? |
| Window | 10, 15, 20 s | Speed against precision |

### One honest limit

The master is already JPEG at quality 95, so lower qualities are compressed twice. To check that this barely matters, record one 2-minute still session where the phone also saves its frames without compression (raw YUV to its storage) and compare quality 95 against raw.

## Live system runs

These use one volunteer (yourself is fine) in the still, lamp-on condition, so that only the system changes. Each run is 3 minutes, repeated twice.

| Group | Runs | Measures |
|----|----|----|
| Link | USB (adb reverse), Wi-Fi with no limits | Baseline delay and drops |
| Speed caps (hEX S) | 20, 8, 4, 2 Mbit/s at L1 quality 80; repeat 2 Mbit/s at L2 and L3 | When L1 stops fitting; how L2 and L3 survive |
| Delay and loss (netem) | +50 ms ± 10, +200 ms ± 50, 1% loss, 5% loss | Late frames, stalls, accuracy under a bad link |
| Phone detector | GPU, CPU; NPU as a bonus if built | Detection time, phone temperature, fps achieved, battery use |
| Faults | Wi-Fi off 10 s; hub program restart; broker restart; ESP32 power cycle | Time to recover, data lost, whether the laptop saw it |
| Endurance | 60 min continuous at L1 quality 80 | Crashes, memory growth, phone temperature, clock drift |
| Battery | 20 min unplugged per level | Battery % per hour (worn battery: compare levels, not absolute values) |

[← Technical](#technical)[Next: Evaluation →](#evaluation)

## Evaluation

## Accuracy: camera against the finger sensor, every 15 s

The reference heart rate comes from the finger sensor's pulse wave over the same 15 s window, by counting beat-to-beat intervals (peak detection), not from the sensor's own displayed value. The Galaxy Fit 3 is a second, coarser check, read from its exported workout data: where the finger sensor and the watch disagree by more than 5 bpm, that window is flagged and reported, not silently dropped. If the watch samples less often than every 15 s, it is compared on longer bins or only by condition averages.

| Metric | What it says | Target (set by this plan) |
|----|----|----|
| MAE, RMSE (bpm) | Average error; RMSE punishes large misses | MAE ≤ 5 bpm still and lit, at L3 and L1 quality ≥ 80 |
| Share within ±5 bpm or ±10% | Practical accuracy, per the heart rate meter rule (ANSI/AAMI EC13, as cited by Mestrom et al. 2021) | ≥ 80% still and lit |
| Bland–Altman bias and 95% limits | The right way to compare two measuring methods (Bland and Altman 1986) | Report; no target |
| Pearson r | Whether the two move together; not enough alone, since a constant offset still gives a high r | Report beside Bland–Altman |
| Coverage | Share of windows with a reading good enough to show | Report beside every accuracy number |
| SNR (dB) | Signal quality without needing a reference | Plot against JPEG quality |

### How to read the comparisons

- Average per person first, then across people, so one long or noisy session does not count more than the others.
- For a setting against the base (for example quality 40 against 95), use the paired difference in absolute error per window, with a Wilcoxon signed-rank test across people, and say plainly that 5 to 8 people are too few for firm claims.
- Main plots: error against JPEG quality (one line per level), a Bland–Altman plot for the base and the worst useful setting, and error by condition.
- Results by skin type are shown as individual points, not as a conclusion.

## Performance: delay, network, load

| Metric | How it is measured | Target |
|----|----|----|
| Frame delay t3 − t0 | Capture to hub receipt, using the clock offset; median and 95th percentile | Median ≤ 150 ms on unlimited Wi-Fi |
| Processing delay t5 − t3 | Receipt to published heart rate update | Median ≤ 100 ms |
| Delay split | t1 − t0 detection, t2 − t1 packing, t3 − t2 network, t4 − t3 decoding and averaging | Report as a stacked bar per level |
| Time to first reading | Session start to first good or fair reading | ≤ 45 s |
| Frame rate achieved | Frames received per second at the hub | ≥ 28 at a 30 fps setting |
| Network use | Bytes per second at the hub, cross-checked with hEX S interface counters | Report per level and quality |
| Hub CPU and memory | Per process, sampled each second (pidstat) | CPU ≤ 70% of total at L1 30 fps |
| Phone load | Detection time per frame, temperature, battery % per hour | Report GPU against CPU |

## Reliability: does it keep working?

| Metric | How it is measured | Target |
|----|----|----|
| Delivery ratio | Frames received ÷ frames sent, from sequence numbers | ≥ 99% on unlimited Wi-Fi |
| Late frames | Share of frames arriving more than 500 ms after capture | Report per network condition |
| Reconnect time | From Wi-Fi back, or hub back, to frames flowing again | ≤ 5 s |
| Detection of a dead device | From power-off to "offline" on the laptop (MQTT last will and keep-alive) | Report; set by the keep-alive interval |
| Endurance | 60 min run: crashes, memory growth, missing results | No crash, memory flat |
| Data completeness | Every session has frames, results and reference with matching times | All sessions |

[← Experiment](#experiment)[Next: Timeline and risks →](#timeline)

## Timeline and risks

## Data collected by 1 January, before exams start

Three weeks from Friday 19 December to Thursday 8 January, assuming the report and talk come at the end; confirm the real dates. Exams start on 4 January, so the plan puts all recording in the first two weeks and leaves week 3 for analysis, writing and the talk.

Wk 1 · 19–25 DecWk 2 · 26 Dec–1 JanWk 3 · 2–8 Jan

Confirm specs, network path, Fit 3 export

Phone app: camera, points, sending

Hub skeleton: receive, MQTT, storage

Finger sensor on MQTT + clock sync

Python reference chain

Rust signal chain + check vs Python

Screens, admin page, L2 and L3

Pilot on yourself, then volunteers

Replay sweeps + live network runs

Analysis, report, slides, demo

## Day by day

| Days | Work | Done when |
|----|----|----|
| Fri 19 Dec | Confirm hub CPU and port, access point path through the hEX S; record a test workout on the Fit 3 and download it to see its sampling and format; install Android Studio; start the Rust hub skeleton | To-confirm list closed |
| Sat 20 – Tue 23 Dec | Phone app v1 (camera with locks, GPU points, L1 over WebSocket); hub receives and logs; ESP32 publishes the pulse wave; chrony and time pings | **Gate 1 (23 Dec):** frames with points and capture times reach the hub, finger data on the same clock. If not, switch to the Python phone stand-in. |
| Wed 24 – Thu 25 Dec | Python reference chain on a recorded test session; master recording mode | Python gives sensible HR on your own recording |
| Fri 26 – Tue 30 Dec | Rust signal chain; check against Python; kiosk screen and admin page; L2, L3 and commands; pilot on yourself; first volunteers | **Gate 2 (30 Dec):** Rust within 0.5 bpm of Python per window. If not, run Python for that step on the hub. |
| Wed 31 Dec – Thu 1 Jan | Remaining volunteers; one raw YUV recording | **Gate 3 (1 Jan):** at least 5 volunteer masters stored |
| Fri 2 – Sat 3 Jan | Replay sweeps; live network, fault and endurance runs | All result tables filled |
| Sun 4 – Thu 8 Jan | Plots and statistics in Python; report; slides; rehearse the live demo; delete face recordings after analysis | Report and talk ready |

## Risks

| Risk | Likelihood | Effect | What to do |
|----|----|----|----|
| Kotlin app takes too long | Medium | No frames from the phone | Gate 1; Python stand-in on the laptop with the same message format |
| Rust signal chain has subtle bugs | Medium | Wrong heart rates that look plausible | Gate 2 against the Python reference; cross-check Python with rPPG-Toolbox's POS |
| Speed caps do nothing | Medium | No bandwidth results | Check queue counters; exclude from FastTrack; if the access point bypasses the hEX S, cap with `tc` on the hub instead |
| Clocks drift apart | Medium | Camera and reference windows misaligned | Time pings every 5 s, ESP32 resync every 10 min, tap check per session |
| Fit 3 export too sparse or without usable times | Medium | Weak second comparison | Test one workout on 19 Dec; compare on longer bins, or read the watch's live number aloud every 15 s into the session log; the finger sensor is enough on its own |
| Hub CPU too weak at L1 | Low | Frames pile up | Decode only the face box or at reduced size; lower fps; the result is itself a finding |
| Phone overheats, worn battery | Medium | Throttled fps | Keep on charger, cool place, log temperature; battery runs only 20 min |
| Too few volunteers before exams | Medium | Weak statistics | Book 8, need 5; friends or family at home |
| Lamp flicker | Low | False peaks | Flicker-free LED; empty-scene spectrum check |

[← Evaluation](#evaluation)[Next: Conclusion →](#conclusion)

## Conclusion

## What the project can show

A working closed IoT system that reads heart rate from a face without contact, and a measured answer to one design question: when the camera device only finds the face and a hub does the signal work, how much accuracy does each step of compressing or trimming the data cost, and what does each step save in network use and delay?

- Accuracy at rest in good light against a finger sensor, with coverage, by condition.
- Error and signal quality against JPEG quality, resolution, frame rate and level (L1, L2, L3), on the same heartbeats.
- Delay split by stage, network use, hub and phone load, GPU against CPU face detection.
- Behaviour under speed caps, delay, loss and device faults, and recovery times.

## Limits to state in the report

- Few volunteers; not enough for claims about skin tone or about the general population.
- Seated, still, lit adults; not a medical device and not validated for diagnosis.
- Heart rate only; no breathing rate, heart rate variability or blood oxygen.
- Replayed compression is JPEG of a JPEG master (checked once against raw frames).
- Face images cross the LAN unencrypted at L1 and L2; acceptable only on a closed network.
- The reference is a hobby sensor (MAX30102), not a medical pulse oximeter.

## Future work

Other settings named in the literature review, such as telehealth calls and public health booths, are outside this project's scope.

- If the bonus NPU run was not reached: run Qualcomm's NPU build of the MediaPipe face models through LiteRT and the QNN delegate, and compare CPU, GPU and NPU. Later, a small rPPG network on the NPU, so the phone could work alone.
- A deep rPPG network from rPPG-Toolbox on the hub, against POS and CHROM.
- TLS or a Tailscale tunnel, measured for its delay and CPU cost, for use beyond one room.
- Several cameras on one hub, where L3 is the only level that scales.
- Heart rate variability once frame timing and reference quality allow it.

[← Timeline and risks](#timeline)[Next: Sources →](#sources)

## Sources

## Checked for the stack and network choices (18 December 2026)

- Android Central, "Galaxy S23 series uses the Snapdragon 8 Gen 2 globally". [androidcentral.com](https://www.androidcentral.com/phones/galaxy-s23-series-snapdragon-8-gen-2-exclusively-win-samsung-qualcomm)
- Google, MediaPipe setup guide for Android: `delegate` option, default CPU, values CPU and GPU. [developers.google.com](https://developers.google.com/edge/mediapipe/solutions/setup_android)
- Google, Face landmark detection guide for Android: 478 landmarks, IMAGE, VIDEO and LIVE_STREAM modes. [ai.google.dev](https://ai.google.dev/edge/mediapipe/solutions/vision/face_landmarker/android)
- Google, Detect faces with ML Kit on Android: fast mode, 480×360 minimum for recognition, throttle the detector, bundled or unbundled model; no accelerator setting. [developers.google.com](https://developers.google.com/ml-kit/vision/face-detection/android)
- Qualcomm AI Hub, MediaPipe Face Detection: face detector and landmark models for Qualcomm chips, Galaxy S23 and Snapdragon 8 Gen 2 among supported devices. [aihub.qualcomm.com](https://aihub.qualcomm.com/models/mediapipe_face)
- Qualcomm, MediaPipe-Face-Detection model card: NPU timings on newer Snapdragon chips (8 Gen 3 and later); none listed for 8 Gen 2. [huggingface.co](https://huggingface.co/qualcomm/MediaPipe-Face-Detection)
- Google, LiteRT with Qualcomm NPU: Snapdragon 8 Gen 2 (SM8550) listed, QNN delegate. [developers.google.com](https://developers.google.com/edge/litert/android/npu/qualcomm)
- Android Developers, NNAPI migration guide: NNAPI deprecated in Android 15. [developer.android.com](https://developer.android.com/ndk/guides/neuralnetworks/migration-guide)
- MikroTik manual, Simple queue: `max-limit`, simple queues do not limit FastTracked connections. [manual.mikrotik.com](https://manual.mikrotik.com/docs/firewall-and-quality-of-service/queues/simple-queue)
- Digital Trends, Samsung Galaxy Fit 3 review: runs a small real-time operating system with a Samsung skin, not full Wear OS, no apps to install. [digitaltrends.com](https://www.digitaltrends.com/wearables/samsung-galaxy-fit-3-review/)
- Samsung, How to download your Samsung Health data: Settings, Download personal data, files in the Samsung Health folder under Downloads; the page does not state the format. [samsung.com](https://www.samsung.com/us/support/answer/ANS10001379)
- Linux manual, tc-netem(8): delay with jitter, random loss, rate. [man7.org](https://man7.org/linux/man-pages/man8/tc-netem.8.html)

## From the project's literature review

All checked for the review on 15 December 2026; full references with links are in [the review](https://claude.ai/artifact/DgQNuH5B9QyyWG3u13k5vV).

- Verkruysse, Svaasand, Nelson. Remote plethysmographic imaging using ambient light. Optics Express, 2008.
- de Haan, Jeanne. Robust pulse rate from chrominance-based rPPG. IEEE TBME, 2013.
- Wang, den Brinker, Stuijk, de Haan. Algorithmic principles of remote PPG. IEEE TBME, 2017.
- McDuff, Blackford, Estepp. The impact of video compression on remote cardiac pulse measurement. IEEE FG, 2017.
- Blackford, Estepp. Effects of frame rate and image resolution on pulse rate measured using imaging photoplethysmography. Proc. SPIE, 2015.
- Mironenko et al. Remote photoplethysmography: rarely considered factors. CVPR Workshops, 2020.
- Nowara, McDuff, Veeraraghavan. A meta-analysis of the impact of skin tone and gender on non-contact PPG. CVPR Workshops, 2020.
- Villarroel et al. Non-contact physiological monitoring of preterm infants in the NICU. npj Digital Medicine, 2019.
- Poh, McDuff, Picard. Advancements in noncontact, multiparameter physiological measurements using a webcam. IEEE TBME, 2011.
- Nowara et al. SparsePPG: driver monitoring in near-infrared. CVPR Workshops, 2018.
- McDuff, Gontarek, Picard. Remote measurement of cognitive stress via HRV. IEEE EMBC, 2014.
- Liu et al. 3D mask face anti-spoofing with rPPG. ECCV, 2016. Ciftci, Demir, Yin. FakeCatcher. IEEE TPAMI, 2020.
- Liu et al. rPPG-Toolbox: deep remote PPG toolbox. NeurIPS Datasets and Benchmarks, 2023.
- Bland, Altman. Statistical methods for assessing agreement between two methods of clinical measurement. The Lancet, 1986.
- Mestrom et al. 2021, citing ANSI/AAMI EC13 for heart rate meter accuracy (±5 bpm or ±10%).
- US FDA. De Novo DEN200019, Oxehealth Vital Signs, 2021.

## Not checked against a source

That no Bluetooth heart rate broadcast exists for the Fit 3, and that Samsung's Health Data SDK reads only synced data, come from searches during planning, not from a page cited here; the test workout on 19 December settles what matters. The data rates per level, the CPU budget and all targets on the Evaluation tab are this plan's own estimates and goals, to be replaced by measurements. Library names for the phone and hub are a build plan, not claims about those libraries.

[← Conclusion](#conclusion)

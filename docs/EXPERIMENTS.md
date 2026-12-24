# Experiments

Agreed 2026-12-22. This is the current plan for all measurements. Where
[design.md](design.md) or [development-plan.md](development-plan.md) differ (the 5½ minute
protocol, 3 minute network runs), this page is right. How to run a volunteer session is in
[session-checklist.md](session-checklist.md).

| | Question | Who | Recording |
| --- | --- | --- | --- |
| **A. Basic** | Does the camera match the finger sensor at rest? | Hung, then anyone with 3 minutes | 2:30 |
| **B. Extended** | Does it hold in dim light and after exercise? | 5 to 8 volunteers | 8:00 each |
| **C. Processor** | Which of CPU, GPU and NPU is fastest and uses least energy? | the phone, one face | about 30 min |
| **D. Network** | What do L1, L2 and L3 save in delay and data? | one person | about 25 min |

B and D together give the main figure: error against data sent.

## Dates and what to cut

| When | What |
| --- | --- |
| 22 to 24 Dec | Finger test, hub reads the sensor, then A |
| 26 to 28 Dec | D, then C |
| 30 Dec to 1 Jan | B |
| 2 to 3 Jan | Replays and analysis |

Cut in this order if time runs short: C's 15 minute heat runs, D's slow link, the rest of C.
A and B stay.

## Plans

The hub's Record page (`/record`) offers "Full study", 8:00 (experiment B), and under "Own plan"
a **Plan** menu: "No lamp, 6:00" (the same without the lamp-off step) and "Basic, 2:30" (tap, then 2:00 still, in
room light). "Edit plan" makes a copy to change; saved plans stay in that browser.

Choose the plan before the first volunteer and use the same one for all of them: results from
different plans cannot be pooled. Set the light first, note it in "Light used", then lock exposure
once.

The read-aloud step has six texts: "Reading text" gives each volunteer code the next one at every
attempt, and the kiosk paces it word by word. The step is not scored, so the texts do not affect
the scores.

## Optional processing steps

Tracking between windows and the agreement check ([SIGNAL.md](SIGNAL.md), optional steps) are
both off by default. Keep the same setting for all runs of one experiment; a session's
`config.json` shows it (`track`, `agree`; absent means off). Do not mix settings to compare
them: record once and replay the same recording with and without
(`replay <session> --track --agree`, or `python -m rppg_ref <session> --track --agree`); the
results go to separate files.

## A. Basic signal comparison

1. Check the finger sensor first: 60 s against an oximeter or a counted pulse, within 3 bpm.
2. Record 0:30 to settle, with one tap on the finger sensor in view of the camera, then 2:00
   still under one steady light. Settings: L1, JPEG 95, 640×480, 30 fps, POS.
3. Three runs on one person, at least a minute apart.

120 s rather than 60 s: a reading needs a 15 s window, so 120 s gives 8 separate comparisons and
60 s gives 4.

**Pass, before any volunteer comes:** mean absolute error 5 bpm or less and a usable reading in at
least 80 % of windows. If it fails, fix the signal before doing B.

Run A as "Quick comparison" on the hub's Record page (`/record`): it shows both heart rates live.
Any one steady light will do (lamp, phone flash or room light only). Choose it in "Light used", which
is recorded with the run. Runs under different light are compared as separate groups.

Report the error, bias and coverage. Do not report a correlation from A: at rest the heart rate
barely changes, so it says nothing.

## B. Extended signal comparison

The hub's 8:00 study (sync tap, lamp on, lamp off, squats, after squats, read and turn the head).
Its 2:00 lamp-on step is the same measurement as A, so a volunteer who does B does not do A.
People who did only A are reported apart from B.

Each session is recorded once at L1, JPEG 95, and replayed at every other setting, so all settings
are tested on the same heartbeats: levels L1, L2, L3 first, then JPEG quality, then frame rate.

Report error, bias, limits of agreement and coverage per condition, averaged per person first.
Five to eight people support no firm claim.

## C. Processor benchmark

| Setup | Model |
| --- | --- |
| CPU, GPU, NPU | the same one (Qualcomm MediaPipe face, float), so only the processor changes |
| The app's current GPU setup | MediaPipe face landmarker |
| Baseline | camera on, no detection |

- Phone **unplugged**, above 50 % battery, fixed screen brightness, same place. While charging, the
  battery current says nothing.
- 60 s each **at 30 frames a second**, 60 s to cool between, three rounds in a rotated order. Leave
  out the first 10 s of each run.
- Report time per frame (median, 95th percentile), energy per frame above the baseline (current ×
  voltage ÷ frames), temperature change, and how far the face points are from the current setup's.
- 60 s does not show overheating. If time allows: 15 minutes each for the best two, watching frame
  rate and temperature.

**To build:** the app's benchmark runs flat out for 300 frames. It needs a 30 frames a second mode,
the voltage, and the rounds.

## D. Network levels

| Link | Runs |
| --- | --- |
| Normal Wi-Fi | L1, L2, L3, 2 min each, three rounds in rotated order |
| 4 Mbit/s limit | L1, L2, L3, 2 min each, once |

- A face in view the whole time: it sets the size of L2 and L3. JPEG 95, 30 fps, phone on its charger.
- Report per level: delay from capture to hub (median, 95th percentile), split into detection,
  packing, network and hub work; megabits per second; frames lost or over 500 ms late; hub CPU.
  `frames_meta.csv` and `hub_stats.csv` of each session hold most of this already.

**Expected:** little difference on normal Wi-Fi. L1 at JPEG 95 used about 8 Mbit/s in an earlier 60 s
test, so at 4 Mbit/s it should fall behind while L2 and L3 fit. No level makes the heart rate appear
much sooner, because the 15 s window is far longer than any network delay.

**To build:** a script that starts the runs in order and one that makes the table. The 4 Mbit/s limit
changes the router, so it needs Hung's yes each time and is removed after the runs.

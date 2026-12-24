# Session checklist

This is experiment B of [EXPERIMENTS.md](EXPERIMENTS.md).

One volunteer, about 25 minutes: 10 for consent and setup, 8 recording, the rest to check and
back up. Pages: **Experiments** on the hub (`/experiments`, laptop browser), `/kiosk` on the kiosk
screen. The hub runs the protocol's timer (PROTOCOL section 13), so the page can be reloaded or
closed during a study without stopping it.

## Before

- [ ] Signed consent form, kept apart from the data. Volunteer code chosen (V01, V02, …).
- [ ] Lamp and phone stand on their tape marks; phone 0.6 m from the face, **back camera**
      facing the volunteer, on its charger.
- [ ] Admin page, Devices: hub, phone and ESP32 online.
- [ ] Admin page, Now: phone clock offset and RTT shown, phone fps near 30, "locked" shown
      after the lamp is on. Enough free disk on the hub (about 1.1 GB per 8 min study at L1, JPEG 95; a 2:30 test took 330 MB).
- [ ] Settings: L1, JPEG q 95, 640×480, 30 fps, GPU, POS, master yes. Press Apply.
- [ ] Finger sensor on the left index finger, forearm resting on the table. Admin page shows
      the finger heart rate.
- [ ] Galaxy Fit 3 on the left wrist, workout started. Note the watch's clock time against the
      laptop clock in the session log.
- [ ] Room light: read lux from the phone's light sensor and note it.

## During (8:00)

Session name: date and code, e.g. `20261230_V03`. On the Experiments page fill in the volunteer
(code, skin type, room light, Fit 3 clock note, consent), check "Before starting", press
**Apply study settings**, then **Start study**. The hub then steps through the protocol by
itself: it changes the condition tag, shows each step's instruction on the kiosk, and adds the `tap`, `talk start` and `talk end` marks.

Kiosk sounds: three rising tones = started; two short beeps = a measured part starts, keep still;
one beep = another step; three falling tones = finished; one long low tone = stopped early. They
are silent in quiet hours or with **Kiosk sounds on** off (Management, System page).

| # | Step | Condition | Length | Your part |
| --- | --- | --- | --- | --- |
| 1 | Sync tap | still_lit | 0:30 | Ask for one tap on the finger sensor in front of the camera |
| 2 | Still, lamp on | still_lit | 2:00 | Watch the live chart |
| 3 | Lamp off, still | still_dim | 2:00 | Switch the lamp off as the step starts |
| 4 | Squats | exercise | 0:30 | Lamp back on; squats (skip if the volunteer prefers: **Next step now**, and note it) |
| 5 | Still after squats | after_exercise | 2:30 | Watch that the reading follows the falling heart rate |
| 6 | Read aloud and turn the head | movement_check | 0:30 | The kiosk shows a short Vietnamese text (another one at each attempt) with a box on the word to read and ↻ marks for slow head turns; check it says "hold still" or shows a weak signal |

Use the quick marks (sneeze, someone behind, lock lost) or a note for anything unusual. **Pause**
holds the timer while the recording goes on; **Stop and keep data** ends early.

## After

- [ ] End the Fit 3 workout, sync, download the data into `data/fit3/<code>/`.
- [ ] Quick check on the new folder:
      `cd analysis; uv run python -m rppg_ref ..\hub\data\sessions\<name>`.
      It should list windows for every condition and a finger reference for most of them.
- [ ] Copy the session folder to the laptop and the backup drive.
- [ ] Fill the session log row below.

## Session log

| Code | Date and start time | Skin type (I–VI, self-chosen from a chart) | Room light (lux) | Fit 3 clock note | Notes |
| --- | --- | --- | --- | --- | --- |
| V01 |  |  |  |  |  |
| V02 |  |  |  |  |  |
| V03 |  |  |  |  |  |
| V04 |  |  |  |  |  |
| V05 |  |  |  |  |  |
| V06 |  |  |  |  |  |
| V07 |  |  |  |  |  |
| V08 |  |  |  |  |  |

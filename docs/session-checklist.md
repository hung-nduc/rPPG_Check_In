# Session checklist

One volunteer, about 20 minutes: 10 for consent and setup, 5½ recording, the rest to check and
back up. Pages: `/admin` on the hub (laptop browser), `/kiosk` on the kiosk screen.

## Before

- [ ] Signed consent form, kept apart from the data. Volunteer code chosen (V01, V02, …).
- [ ] Lamp and phone stand on their tape marks; phone 0.6 m from the face, **back camera**
      facing the volunteer, on its charger.
- [ ] Admin page, Devices: hub, phone and ESP32 online.
- [ ] Admin page, Now: phone clock offset and RTT shown, phone fps near 30, "locked" shown
      after the lamp is on. Enough free disk on the hub (about 350 MB per 5½ min session at L1; a 60 s test took 62 MB).
- [ ] Settings: L1, JPEG q 95, 640×480, 30 fps, GPU, POS, master yes. Press Apply.
- [ ] Finger sensor on the left index finger, forearm resting on the table. Admin page shows
      the finger heart rate.
- [ ] Galaxy Fit 3 on the left wrist, workout started. Note the watch's clock time against the
      laptop clock in the session log.
- [ ] Room light: read lux from the phone's light sensor and note it.

## During (about 5½ min)

Session name: date and code, e.g. `20261230_V03`. All buttons are on the admin page.

1. Condition **still_lit**, press **Start**. Ask the volunteer to tap the finger sensor once
   in front of the camera, then **Add mark** `tap`.
2. Still, lamp on: **2:00**.
3. Lamp off. **Change condition** to **still_dim**. Still, room light only: **1:00**.
4. Lamp on. 30 s of squats (skip if the volunteer prefers, and note it). Sit down,
   **Change condition** to **after_exercise**. Still: **2:00**.
5. **Change condition** to **movement_check**, **Add mark** `talk start`. Talk and turn the
   head: **0:30**. Check the kiosk says "hold still" or shows a weak signal. **Add mark**
   `talk end`.
6. **Stop**. Note anything unusual: a sneeze, someone walking behind, the lock lost.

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

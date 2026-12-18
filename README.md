# Camera heart rate check-in station

IoT in Healthcare (ET4235E) course project. A phone finds a seated person's face and sends
frames with face points to a hub PC, which turns the skin's colour changes into a heart rate
(rPPG). The experiment measures how much accuracy is lost when the phone sends less (full
frame, skin crop, colour averages), against network use and delay saved.

- Design and plan: [docs/](docs/README.md); the contract between all parts is
  [docs/PROTOCOL.md](docs/PROTOCOL.md).
- `PLAN.md` and `plan.html` are the outdated 11 December plan.

## Layout

| Folder | What |
| --- | --- |
| `docs/` | Design, development plan, protocol, setup notes |
| `phone/` | Android app (Kotlin), one screen |
| `hub/` | Hub program (Rust) |
| `esp32/` | Finger sensor sketch (waiting for the board) |
| `analysis/` | Python: reference signal chain, fake phone, analysis scripts |
| `test-vectors/` | One sample frame message per level, with its expected fields |
| `data/` | Sessions and results, never in git |
| `report/` | Report draft, figures, slides |
| `camera-heart-rate-talk/` | Slide deck (`deck` tool) |
| `code/dashboard/` | Earlier Tauri dashboard, kept for reference |

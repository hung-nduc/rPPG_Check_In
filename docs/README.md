# Project docs

Local copies of the two planning pages, saved 2026-12-18 so the code can be written and
checked offline. The online pages stay the source of truth: when one changes, save it again
here.

| File | What it is | Online source |
| --- | --- | --- |
| [design.md](design.md) | Design page as Markdown: scope, stack, system, message format, experiment, evaluation. Figures are left out. | [Camera heart rate project plan](https://claude.ai/artifact/TYq5zccjLJf3gR9C8Khyng) (version 1797580692-4de1) |
| [design.html](design.html) | The same page as published, with its figures; opens in a browser | same |
| [development-plan.md](development-plan.md) | Build order, day-by-day plan, gates, data collection, analysis, report outline | [Development plan](https://claude.ai/artifact/WpujpW5XHuy9ys8P9nf2xp) (rev 13) |

`../PLAN.md` and `../plan.html` are the 2026-12-11 plan, replaced by these pages
(Hikvision camera, Termux and the H.264 bitrate sweep are no longer in it).

Written here:

| File | What it is |
| --- | --- |
| [PROTOCOL.md](PROTOCOL.md) | The contract between phone, hub and Python: message format, regions, MQTT topics. **Draft until Hung's review.** |
| [SIGNAL.md](SIGNAL.md) | The signal chain step by step, which the Rust hub matches window by window |
| [SETUP.md](SETUP.md) | Confirmed facts, hub and router steps waiting for approval, how to run things on the laptop |
| [regions.json](regions.json) | The three face regions as MediaPipe point numbers |
| [EXPERIMENTS.md](EXPERIMENTS.md) | The four experiments: questions, runs, pass marks, dates. **Current**; replaces the older protocol in the two pages above |
| [session-checklist.md](session-checklist.md) | What to do before, during and after each volunteer, and the session log |
| [SECURITY.md](SECURITY.md) | Discovery, pairing and TLS: threats, design, limits and decisions, for the report's security section |
| [consent-form.md](consent-form.md) | One-page consent form; blanks for names and the deletion date |
| [ESP32-PLAN.md](ESP32-PLAN.md) | Finger sensor: sensor settings, serial link to the hub, clock alignment, flashing, tests |


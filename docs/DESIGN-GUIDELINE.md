# Design guideline

One framework, three device languages. Every screen of the system follows the same foundations
(colour, type scale, spacing, radius, focus) and is adapted to its device. Inside a device every
screen looks the same: the same shell, the same sizes, the same components.

| Device | Service | Built with | Where the rules are applied |
| --- | --- | --- | --- |
| Management (desktop, mouse and keyboard) | Management | Hub pages in `hub/web/`, shown in a browser or the Management app | `base.css` + `management.css`; the app's own pages `management-app/ui/app.css` |
| Display (1024x768 kiosk screen, game controller) | Display | `kiosk.html`, `display-setup.html`, the Display app's picker `display-app/ui/app.css` | `base.css` + `display.css` |
| Phone (Android, touch) | Phone camera | `phone/app/.../ui/Theme.kt` (as built, not changed here) | `Palette` in `Theme.kt` |

The Hub has no screen of its own: its pages are Management's and Display's.

## 1. Foundations (all devices)

### Colour tokens (dark theme, the only theme)

The Phone's palette is the source; the web tokens are the same colours, with a brighter variant
where a colour is drawn on the page (text, charts) and the Phone's darker one where it is a button
(white text on it).

| Token | Value | Use | Phone (`Palette`) |
| --- | --- | --- | --- |
| `--page` | `#0b0b0b` | page background | `BG` |
| `--surface` | `#191919` | cards, panels | `CARD` |
| `--raised` | `#232323` | inputs, chips | `CHIP` |
| `--nav` | `#151515` | header bar | `NAV` |
| `--line` | `#2a2a2a` | dividers, table rules | `DIVIDER` |
| `--grid`, `--axis` | `#303030`, `#474747` | chart grid, control borders | |
| `--ink`, `--ink-2` | `#efefef`, `#9c9c9c` | text, secondary text | `TEXT`, `MUTED` |
| `--s1` / `--s2` / `--s3` | `#338ced` / `#e76624` / `#00a888` | chart series: camera or hub, finger sensor, phone only | `WAVE`, orange, teal |
| `--good` / `--fair` / `--weak` | `#0aac23` / `#fbb315` / `#dc3c3d` | signal quality, state text, dots | `DOT_GREEN`, `AMBER`, `DOT_RED` |
| `--good-bg` / `--fair-bg` / `--weak-bg` / `--info-bg` | `#1f3a2a` / `#3a2e0a` / `#2a1d1d` / `#1f2a36` | tinted rows and notices | `WARN_BG` |
| `--btn-green` | `#0b7d1c` | confirm, start | `GREEN` |
| `--btn-blue` | `#1f6fc2` | primary action, selected | `BLUE` |
| `--btn-orange` | `#c2521a` | secondary warning action | `ORANGE` |
| `--btn-red` | `#b83233` | stop, delete, leave | `RED` |
| `--btn-teal` | `#00806a` | neutral highlight (tags) | `TEAL` |
| `--btn`, `--btn-grey` | `#2a2a2a`, `#3a3a3a` | ordinary button, off switch | `BTN`, `GREY` |
| `--focus` | `#338ced` | focus ring | |

Status is never colour alone: pair it with a word or an icon (quality "good", "fair", "weak").

### Scales

| | Tokens |
| --- | --- |
| Spacing | `--sp-1..6` = 4, 8, 12, 16, 24, 32 px. Nothing else between elements. |
| Radius | `--r-ctl` 6 (controls), `--r-card` 10 (cards), `--r-big` 14, `--r-pill` 999 (chips, tags) |
| Font | `--font` system UI (Roboto on Android, Segoe UI on Windows); `--mono` for codes, commands, fingerprints |
| Numbers | tabular figures wherever a number changes in place |
| Focus | a visible outline on `:focus-visible`: 2 px on Management, 6 px on Display |

Type scales are per device (sections below); a page picks sizes from its device's scale, never a
size of its own.

### Rules for every screen

- Do take colours, sizes and radii from the tokens. Do not write a hex value or a pixel size in a
  page that a token already names.
- Do show state with colour plus text. Do not use red for anything that is not "weak", "stop" or
  "delete".
- Do keep one primary button per card. Do not stack several blue buttons next to each other.
- Do not add a new colour for one screen. Add a token here first, in `base.css` and in the copies
  (a test, `design_tokens_are_shared` in `hub/tests/security_e2e.rs`, fails when the copies in
  the two apps drift).

## 2. Management (desktop)

For staff at a laptop, reading many numbers at once. Dense and calm; the same on every tab.

**Shell** (`management.css`, built by `openPage()` in `shell.js`): a fixed 48 px header with
the hub's name, the navigation (Live, Record, Devices, Settings, Diagnostics; the
active item is marked by colour and an underline, never by weight, so nothing shifts when you
switch tabs) and "Log out". Under it a 48 px status bar, also on every page: Hub, Phone, Finger
sensor and Kiosk screen, each a dot with a word and a link to that device, amber or red when it
needs attention; during a recording also the step, the time left, Pause and Stop. Below it one
content column, `--content-max` 1280 px with 24 px padding, a 12-column grid with 16 px gaps. A page is `header.shell` + `main.page`, with
an `h1.page-title` first. The scrollbar gutter is always present, so the width never changes
between pages.

| Token | Value | Use |
| --- | --- | --- |
| `--fs-small` | 12 px | labels, notes, table captions |
| `--fs-body` | 14 px | everything else, on every page; card headings in semibold |
| `--fs-title` | 20 px | page title, a state word ("Running") |
| `--fs-stat` | 32 px | one big reading (`.big`) |
| `--ctl-h` | 32 px | height of every input, select and button |

Components: **cards** (`section`, `--surface`, 16 px padding, 10 px radius, `h2` in
sentence case), **tables** (6 x 10 px cells, a `--line` rule under each row, numbers right-aligned),
**forms** (`label` above the control, 12 px muted), **buttons** (grey; `primary` blue; `danger`
red; `good` green), **charts** (`.chart`, height set per card, series colours `--s1..3`).

**One place per thing.** Live is for looking, Record for making recordings (all kinds, one Start),
Devices for everything about one device including pairing, Settings for what is set once,
Diagnostics for finding faults. Do not show a control in two places; link to its place instead.
The two exceptions are the master sound switch and the exposure lock, which are also where they
are needed.

**How controls act.** A switch or a button acts at once and shows what the device reports. A list
or a typed setting waits in the Save bar (`SaveBar`), which names the changes and offers Discard.
What cannot be undone asks first (`ask()`), with a button that says what it does. Settings that
would change a recording are locked while one runs, with a notice that says why. A missing
condition is shown next to the button that fixes it, never as a greyed-out button alone.

- Do put new content in cards inside `main.page`; use `.w3` ... `.w12` for widths.
- Do reuse a class from `management.css` before writing a page rule.
- Do not set `font-size`, `padding` or `max-width` on `body`, `main`, `h1`, `section`, `input` or
  `button` in a page. Do not scale or zoom a page. Do not link to `/kiosk` from Management: use
  `/display-preview`, which frames the screen in the paired screen's shape (1024 x 768 or
  1280 x 720) scaled to fit.

## 3. Display (1024 x 768 or 16:9 screen, controller)

For a volunteer standing about a metre away. One task per screen, nothing to navigate.

**Screen**: a fixed 1024 x 768 stage (the kiosk scales it to the window with `transform: scale`,
the setup screens are 960 px wide), no header bar, no menu, no mouse cursor. The kiosk page
never shows a link out; leaving needs B held for 5 s. Only when a Management session opens
`/kiosk` on its own (not a paired Display, not the preview frame) a small "Back to Management"
pill is shown at the top.

**Wide screens**: a window with width / height of 1.55 or more gets a 1280 x 720 kiosk stage
(`.wide`, chosen by `stageFor()` in `common.js`): the camera picture on the left, everything else
beside it, and the reading text on the wide side. The phone is then mounted above the screen like a
webcam, and the texts say so. The setup pages go to two columns at the same ratio. 1024 x 768 is
unchanged.

| Token | Value | Use |
| --- | --- | --- |
| `--d-cap` | 18 px | smallest text on the setup screens: tags, controller legend |
| `--d-small` | 20 px | sub-lines, notes |
| `--d-body` | 24 px | body text, messages |
| `--d-item` | 28 px | menu items |
| `--d-title` | 36 px | screen title |
| `--d-value` | 52 px | a value to read aloud (fingerprint) |
| `--d-hero` | 96 px | the pairing code |
| `--d-focus` | 6 px | focus ring width |

The kiosk's check-in and study screens keep their own tuned sizes (readings 70-84 px, messages
28-32 px, captions 12-17 px) inside the same stage; new text uses the scale above.

Controller first: every action is reachable with Up/Down, A (choose) and B (back); the focus ring
is 6 px `--focus` with a 3 px offset and a tinted fill (`--info-bg`), so the current item is clear
from a metre away. The legend of the controller is always on screen at the bottom. Menu items
are at least 76 px high.

- Do keep a screen to one question and at most five items.
- Do show codes and fingerprints in `--d-hero` / `--d-value` with tabular figures.
- Do not add scrolling, hover states, small links or anything that needs a mouse.
- Do not use text below 12 px; on the setup screens not below `--d-cap`.

## 4. Phone (Android)

Documented as built (`Theme.kt`); no change is planned. Dark, Roboto, one screen per task,
thumb-sized targets.

- Palette: the table in section 1, column "Phone".
- Type: `label()` 14 sp default, `muted()` 13 sp in `MUTED` with 1.15 line spacing, bold for
  emphasis; sizes in sp, spacing and radius in dp (`dp()`), rounded rectangles with a 12 dp
  radius class for cards and chips (`roundRect`), tappable things get a light ripple
  (`rippleRect`).
- Buttons: filled with the button colours above (GREEN confirm, BLUE primary, RED stop, GREY or
  `BTN` neutral), white text, dark text on AMBER.
- Status: green, amber and red dots and pills for signal quality, as on the other devices.
- Do keep new Android screens in the `Palette` and the helpers of `Theme.kt`. Do not introduce a
  light theme or system dynamic colour.

## 5. Adding or changing a screen

1. Pick the device. Management page: copy the markup of an existing page
   (`header.shell#shell`, `main.page`, `h1.page-title`, cards), start with
   `const page = await openPage()` from `shell.js`, add it to `PAGES` there and a route in
   `hub/src/lib.rs` under the admin pages.
2. Use tokens and shared classes. Page rules only lay out the page's own content.
3. Look at it at 1280 x 800 (Management) or 1024 x 768 (Display) next to the other pages: the
   header, the content edge and the text size must not move when switching.

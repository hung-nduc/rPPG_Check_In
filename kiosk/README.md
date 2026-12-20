# Kiosk: heart mode and home mode

Switches the Debian kiosk PC between two jobs without touching the files the home-server
repo installed there (`D:\coding-projects\home-server\kiosk`, read only for this work).

| Mode | Runs | Screen shows |
| --- | --- | --- |
| `heart` (default) | `rppg-hub` (plutonium's user service) | Chromium full screen at `http://127.0.0.1:8080/kiosk`; an unpaired screen is sent to `/display-setup` |
| `home` | MagicMirror (`magicmirror.service`, plutonium's user unit) as today | the bedside screen, via the existing `kiosk-session` |

MagicMirror and the hub both listen on port 8080, so exactly one of them runs at a time.
The old heart-station watcher (started by `kiosk-session`) only runs in home mode.

## Files

| File | Installed as | What it does |
| --- | --- | --- |
| `kiosk-mode` | `/usr/local/bin/kiosk-mode` (root) | `heart`, `home`, `status`. Stops the old program, starts the new one, restarts the screen if it is on |
| `sudoers-kiosk-mode` | `/etc/sudoers.d/kiosk-mode` | plutonium may run only `kiosk-mode` as root, no password (same pattern as `kiosk-display`) |
| `rppg-kiosk-session` | `/usr/local/bin/rppg-kiosk-session` | what cage runs: heart mode starts Chromium at `/kiosk`, home mode `exec`s the existing `kiosk-session`. `wait` argument is the pre-start wait |
| `kiosk.service.d/rppg.conf` | `/etc/systemd/system/kiosk.service.d/rppg.conf` | drop-in: replaces `ExecStart` (cage runs our session script) and the wait-for-port `ExecStartPre`. `kiosk.service` itself is not edited |
| `rppg-hub.service` | `~plutonium/.config/systemd/user/` | the hub; skipped while the home marker exists; enabled at boot |
| `magicmirror-rppg.conf` | `~plutonium/.config/systemd/user/magicmirror.service.d/rppg.conf` | drop-in: MagicMirror starts only in home mode |
| `rppg-hub.env.example` | `~plutonium/.config/rppg-hub/env` (mode 600, only if missing) | broker host, port, user, and `RPPG_MQTT_PASSWORD` (empty here) |
| `install.sh`, `uninstall.sh` | run from this folder | install and undo |

How the mode is stored: `/var/lib/rppg/home-mode` exists = home, missing = heart. The same
file is tested with `ConditionPathExists=` by the hub and MagicMirror units, so a reboot
starts the right one, and by `rppg-kiosk-session`, so the screen shows the right page.

The hub runs `rppg-hub --listen 0.0.0.0:8080 --mqtt-host/--mqtt-port/--mqtt-user` from the
env file and `--data ~plutonium/rppg-hub-data`. The password is passed only through the
environment.

Chromium in heart mode runs **without `--incognito`**, with its own profile folder
(`~kiosk/.local/state/rppg-kiosk/chromium`, mode 700, made by `rppg-kiosk-session`): the screen's
pairing token is a cookie, and an incognito window would forget it at every boot and land in
display setup again. Nothing else is kept there that matters. Deleting that folder un-pairs the
screen on this side.

Chromium in heart mode gets no camera permission flag: the kiosk page never uses the browser's
camera. The phone is the camera, and the hub sends its picture to the page over `/picture`.

## Install

1. Build the hub and put it at `/opt/rppg-hub/rppg-hub` (below).
2. Copy this `kiosk/` folder to the kiosk and run `sudo sh install.sh`
   (add `--mode heart` to switch right away).
3. Edit `~/.config/rppg-hub/env` as plutonium: broker settings and the password.
4. `kiosk-mode heart`, then reboot once to confirm it comes back in heart mode.

Safe to re-run. It never overwrites an existing env file. On a first install with no hub
binary yet it records home mode so a reboot does not land on an empty page.

## Switch (over SSH as plutonium)

```sh
kiosk-mode home     # MagicMirror back, hub stopped
kiosk-mode heart    # hub back, MagicMirror stopped
kiosk-mode status   # mode, screen, hub, magicmirror
kiosk-mode reset-display            # demo: factory reset of the Display (it forgets its pairing)
kiosk-mode reset-display --hub-too  # ... and the hub forgets every display too
```

If the screen was switched off (`kiosk-display off`), a switch does not turn it on; the
next "on" starts it in the current mode. In heart mode `systemctl --user start magicmirror`
does nothing on purpose (it would take the hub's port); use `kiosk-mode home`.

## Build the hub (choose one)

- On the kiosk, if Rust is installed there: `cargo build --release` in `hub/`, then
  `sudo install -m 755 target/release/rppg-hub /opt/rppg-hub/rppg-hub`.
- Cross-compile on the laptop for the kiosk's target (probably `x86_64-unknown-linux-gnu`;
  from Windows, for example with `cross`, `cargo-zigbuild`, or WSL), copy the binary over
  and install it the same way.

## Undo

`sudo sh uninstall.sh`: removes everything above, stops the hub, starts MagicMirror and
restarts the screen, so `kiosk-session` runs as before. The hub binary, its data folder
and the env file stay; delete them by hand if wanted.

## Check or decide before installing

- MagicMirror's unit name: confirmed as `magicmirror.service` (user unit, Quadlet container)
  from `docs/server.md`; check `systemctl --user status magicmirror` on the kiosk.
- The MQTT broker the hub should use (host, port, user, password); the example assumes one
  on the kiosk itself at `127.0.0.1:1883`. The hub's behaviour with an empty password in the
  environment was not checked: fill it in, or use `--no-mqtt` in the unit while testing.
- The kiosk's CPU architecture and glibc, for the build choice.
- `plutonium` lingering (`loginctl show-user plutonium | grep Linger`): the user services
  and `kiosk-mode` rely on it. `docs/server.md` says it is on.
- The Wi-Fi AP: the phone reaches the hub at `ws://<kiosk-ip>:8080/ingest`; the hub listens
  on all interfaces, with no TLS or login.
- The home-server repo's `install.sh` replaces `/usr/local/bin/kiosk-session` and
  `kiosk.service`; re-running it keeps this drop-in working, but its docs do not know
  about modes.
- Chromium's camera: `kiosk` must be in the `video` group (it is, per its install).
- Nothing here was run: no shellcheck on this Windows machine (only `sh -n` and `dash -n`
  syntax checks), nothing tested on the kiosk.

## Buzzer

`99-rppg-pcspkr.rules` gives plutonium (the hub's user) write access to the PC speaker's input
device only, so the hub can play the chime, step beep and SOS of PROTOCOL section 14. Check after
installing: `ls -l /dev/input/by-path/*pcspkr*` shows plutonium as owner. If the `pcspkr` module
is not loaded the hub stays silent and reports `"buzzer":"none"` in `rppg/hub/stats`.

## Management login (first start and reset)

The hub keeps the Management login (user name `admin` by default) as a salted PBKDF2 hash in
`<data>/admin.json` (`~plutonium/rppg-hub-data/admin.json` here). On the first start, with no
`admin.json` and no old `admin.secret`, it makes a random password and **prints it once on the
console**: on the kiosk that is the unit's journal, `journalctl --user -u rppg-hub | grep -A4 "FIRST START"`.
Write it down; it is not stored anywhere readable. To set or reset it, stop the hub and run

    rppg-hub --data ~plutonium/rppg-hub-data --set-admin admin

(it asks for the new password twice, shown as typed), then start the hub again. An old
`admin.secret` from an earlier hub is hashed into `admin.json` and deleted at the next start.
Every Management page needs this login, also on the kiosk PC. The kiosk page does not use it: the
screen is paired once (next section).

## Pairing the display (first boot, and after Remove or Return to setup)

The hub only gives the kiosk page to a screen it has paired (PROTOCOL 15.8, docs/SECURITY.md step
7). On a fresh install, or whenever the screen has no valid cookie, `/kiosk` sends it to
`/display-setup`, so the first boot after installing shows **Choose the hub**.

1. Hub first: it must be running (`kiosk-mode heart`), and you need its Management password (see
   above).
2. On the screen, with the game controller: **press any button once** (Chromium shows a
   controller to a page only after that; the line at the bottom says "Controller: ..." when it
   did). **D-pad or left stick up/down** moves, **A** chooses, **B** goes back. Choose the entry
   marked **This machine**. (Hubs on other machines are listed but cannot be paired yet; the
   screen says so.) The keyboard arrows, Enter and Escape and a touch work the same.
3. The screen shows a 6-digit code and the hub's fingerprint (`3fa2 c1d0`).
4. On the laptop, in Management: **System, Displays, Add a display**, type the code, **Look up**,
   check that the fingerprint shown there is the one on the screen, **Approve**.
5. The screen opens the kiosk within a few seconds. It keeps its pairing across reboots.

To pair it again: in Management, **Return to setup** or **Remove** on the display's row; or on the
screen hold **B** (or **Start + Back**) for 5 seconds (a bar fills after 1 second; let go to
cancel). If the code ran out, choose the hub again for a new one. The code works for 5 minutes,
once; five wrong codes in Management block lookups for a minute.

Check on the kiosk with the controller (not done yet, nothing was run there):

- After install, the first boot lands in **Choose the hub**, not the heart-rate page.
- The focus ring is visible from a metre away at 1024x768, D-pad and stick both move it, A
  chooses, B on the code screen goes back to the list, and holding the stick does not skip items.
- The code and fingerprint are readable, and after Approve the screen goes to the kiosk by itself.
- Reboot the kiosk PC: it comes back on the kiosk page, not on setup (the cookie survived; if not,
  check that `rppg-kiosk-session` runs without `--incognito`).
- Hold B for 5 s on the kiosk page: setup appears. Pair again.
- Remove the display in Management: within 3 seconds the screen shows setup.
- With a keyboard or phone on the same Wi-Fi, `http://<kiosk-ip>:8080/kiosk` redirects to
  `/display-setup` and its data calls are refused.

## Broker ports

| Port | What | Who |
| --- | --- | --- |
| 1883 | MQTT | hub, laptop tools |
| 9001 | MQTT over WebSocket, plain | the kiosk page; Management in a browser (the unencrypted fallback) |
| 8883 | MQTT over TLS, hub certificate | phones |
| **9443** | MQTT over WebSocket over TLS, hub certificate | the Management app (it pins the fingerprint); announced as `wss` in the mDNS TXT records and as `wss_port` by `/api/broker` |

9443 is new: it needs `mosquitto.conf` and `rppg-mosquitto.container` from this folder on the
kiosk (re-run `mosquitto/setup-broker.sh`, which restarts the broker). Until then the Management
app loads its pages but shows the broker as unreachable. Not deployed yet.

## Broker topic rules (not installed)

`mosquitto/rppg.acl` limits what each broker login may do: `phone` may publish only
`rppg/phone/#` (and `rppg/log`) and read `rppg/ctrl/#` and `rppg/hub/hr`, so a phone cannot send
`unlock_s`; `display` (the kiosk page's login) may only read; `hub` and `admin` may do
everything. The dev broker on the laptop (rumqttd 0.20) has logins but no topic rules, so these
rules are untested there. To install them, with the owner's OK, on the broker that serves
1883/8883/9001:

1. Copy the file to the broker's config folder (for example `/etc/mosquitto/rppg.acl`, readable
   by the `mosquitto` user).
2. Add `acl_file /etc/mosquitto/rppg.acl` to the listener's configuration next to its
   `password_file` (the hub's `<data>/mqtt.secrets` lists the users and passwords; the `display`
   user is new, so the password file needs it too).
3. Reload Mosquitto (`SIGHUP` re-reads the ACL) and check: a `phone` login publishing
   `rppg/ctrl/phone` is refused; the kiosk page still shows the heart rate.

Nothing here has been installed or changed on the kiosk.

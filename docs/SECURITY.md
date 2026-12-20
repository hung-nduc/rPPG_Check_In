# Security: discovery, pairing and TLS

Design note for the report's security section. The exact messages, ports and routes are in
PROTOCOL.md section 15; this page says what the design protects, what it does not, and why it
was chosen. Status: built and first tested on 2026-12-20 (results at the end).

## The system and what is worth protecting

Pieces share one Wi-Fi access point behind a MikroTik hEX: the **phone** (camera, sends face
frames), the **hub** (heart rate, storage, MQTT broker), the **kiosk screen** and the
**management laptop** (browser pages that start sessions and change settings). The next section
names them as services.

## Services

Four services, and who may use what:

| Service | What it is | Where it runs |
| --- | --- | --- |
| **Hub** | Processing, saving, managing: receives frames, computes heart rate, stores sessions, pairs phones, serves the pages and the API | The kiosk PC. During development: the laptop |
| **Display** | The kiosk screen: a browser at `/kiosk` with no keyboard, so no login | The kiosk PC (shares the machine with the Hub). During development: a browser on the laptop |
| **Management** | Staff's browser pages (`/admin`, `/experiments`, `/signal`, `/system`): sessions, settings, pairing, devices, the technician PIN | A laptop. Connects to the Hub by IP and port and logs in with a user name and password. During development: the same laptop as the Hub |
| **Phone camera** | Sends frames and its own readings | Pairs by the QR shown by Management (or by Display when Management ticks "Also show on the kiosk screen") |

| | Display | Management | Phone | Anyone on the network |
| --- | --- | --- | --- | --- |
| Credential | none; must be on the Hub's own machine (loopback) | user name and password, then a 12 h session cookie | pairing code once, then a 256-bit token and the `phone` MQTT login | none |
| Kiosk page and its files, `/health` | yes | yes | no | yes (no data in them) |
| Heart rate and status (MQTT) | read only, `display` login | read and write, `admin` login | `phone` login: send its own readings, read commands | no |
| Camera picture `/picture` | yes (loopback) | only while the preview is on | no | only while the preview is on |
| Pairing QR and code | only while pairing is open and Management ticked "Also show on the kiosk screen" | always, on the System page | scans it | no |
| Devices, technician PIN, open and close pairing, settings, studies | no | yes | no | no |
| `/ingest` frames | no | no | yes (token) | no |

There is no exemption for the machine the Hub runs on: Management needs the login on the
laptop and on the kiosk PC alike. The Display role is whatever reaches the Hub from loopback
without a session, and it can only read. Full endpoint list: PROTOCOL 15.5.

| Asset | Why it matters |
| --- | --- |
| Face frames (L1 and L2 send pictures) | Personal data of volunteers; must not be readable by others on the network |
| Heart rate readings and session files | Health data |
| Control (settings, sessions, phone commands) | Someone else could change settings mid-study or feed fake frames into a recording |

## Threats considered

| # | Threat | Example |
| --- | --- | --- |
| T1 | Eavesdropping on the Wi-Fi | Another device on the AP reads frames or passwords |
| T2 | Fake hub | A laptop announces itself as the hub over mDNS and receives the phone's frames |
| T3 | Fake phone | A script connects to `/ingest` and injects frames into a recording |
| T4 | Unauthorised control | Someone opens the management pages, guesses the Management password, uses a process on the kiosk PC or the browser on the kiosk screen to reach admin functions, or publishes MQTT commands |
| T5 | Lost or replaced phone | A phone that was paired should stop being trusted |

Out of scope: attackers with physical access to the kiosk PC, the router's own security, and
anything on the internet (the system has no port forwarding and no cloud service).

## The design

1. **Discovery with mDNS.** The hub announces `_rppg._tcp.local.`; the phone lists the hubs it
   finds. Nobody types IP addresses, and moving the hub from the laptop to the kiosk needs no
   change on the phone. mDNS has no authentication, so it is only a way to *find* candidates
   (T2 is handled by step 3).
2. **Pairing from the System page.** Staff open pairing for two minutes from the System page,
   which then shows a QR code with the hub's address, a one-time 6-digit code and the
   **fingerprint of the hub's certificate**; staff hold the laptop up to the phone. The kiosk
   screen shows the same QR only if staff tick "Also show on the kiosk screen" (off for every new
   window), because a QR on a public screen can be scanned by anyone in the room, and the phone,
   mounted under the screen, cannot see it anyway. Seeing a screen the admin controls is the
   trusted channel, the same idea as WhatsApp Web, Wi-Fi Easy Connect (DPP)
   and Matter setup codes.
3. **TLS with a pinned certificate.** The hub makes its own key pair and self-signed certificate
   on first start. The phone accepts a TLS connection only if the certificate's SHA-256 matches
   the fingerprint from the QR code. The QR code replaces a certificate authority: standard TLS,
   no home-made cryptography. This stops eavesdropping on frames and commands (T1) and a fake
   hub (T2), since a fake hub cannot present a certificate with the right fingerprint.
4. **A token per phone.** Pairing gives the phone a random 256-bit token; `/ingest` refuses any
   connection without a valid one (T3). The hub stores only a hash of each token, lists paired
   phones on the System page and can revoke one (T5).
5. **A user name and password for Management, on every request** (T4), and passwords on every
   MQTT login. The hub keeps only a salted PBKDF2-HMAC-SHA256 hash (`admin.json`, the same
   scheme as the technician PIN); a first-start password is shown once on the console and an
   old plaintext `admin.secret` is hashed and deleted. Five wrong logins from one address lock
   it for 60 s. There is no exemption for the machine that runs the hub, so a process or
   browser window on the kiosk PC cannot use admin functions without the password. The kiosk page
   is a separate **Display** role: it needs no login, can only read, and sees the pairing QR only
   while Management has asked for it. Logging in also gives the pages the `admin` MQTT login;
   the Display gets its own `display` login that is meant to subscribe only (its topic rules,
   and the phone's, are written in `kiosk/mosquitto/rppg.acl` and wait for the owner's OK).
6. **A settings lock on the phone** (T4, also T5). The phone sits under the kiosk screen where a
   visitor can touch it, and Setup could unpair it, change the hub address or switch the
   detector. While paired, the app shows only the Camera screen. It is unlocked from the System
   page (a command over MQTT with the admin login, for a set time, at most an hour) or, on the
   spot, by a technician who holds the lock icon for 15 s and types a 4 to 8 digit PIN (5
   minutes). The hub keeps only a salted PBKDF2-HMAC-SHA256 hash of the PIN and passes it to
   the phones on a retained topic; the phone checks the PIN itself, so it works with the hub
   down. Five wrong PINs block the pad for 5 minutes and every further one doubles the wait,
   kept across restarts. The lock stops casual use; to also stop Home and Recents, pin the app
   in Android (Settings, Security, Pin app), which the app cannot do itself. See PROTOCOL 15.7.

## What it does not protect (limits to state in the report)

| Limit | Why it was accepted | Next step |
| --- | --- | --- |
| The management pages and the browser's MQTT connection are plain HTTP and ws on the LAN, so the admin password and page traffic can be read on the Wi-Fi (T1 for the laptop) | A self-signed certificate makes every browser show a warning; the laptop is on the private AP protected by WPA2, and the pages carry no face pictures to other machines (PROTOCOL section 11) | Serve the pages on 8443 and install the hub's certificate on the laptop once, or use a Tailscale tunnel |
| Paired phones share one MQTT login (`phone`), so revoking a phone closes its frame link but not its MQTT access | Per-device broker logins need the hub to rewrite Mosquitto's password file and reload it | Per-device MQTT logins, or MQTT through the hub |
| Code-only pairing (no QR) trusts the first certificate it sees, checked only by comparing 8 characters by eye | It is the fallback for a phone without a working camera | Use the QR code |
| While pairing is open, anyone who can see the System page's QR (or the kiosk's, if staff turned it on) for two minutes can pair | The QR is on the admin's own screen by default; the kiosk display is opt-in and ends with the window | A PIN entered on the laptop as a second factor |
| The ESP32 finger sensor uses a password over plain MQTT | Its TLS stack is small and it is on hold | MQTT over TLS on the ESP32 |
| The PIN hash is on the phone, so someone who can read the app's storage (a rooted phone, a backup, a USB debugging session) can try PINs offline against it; 4 to 8 digits fall in seconds to hours | A fixed kiosk phone with no one trusted to be near its USB port; PBKDF2 slows each guess but cannot save a short PIN. Reading app storage already needs access that also allows pairing data and the token to be read | Use a longer PIN (8 digits is about 10^8 guesses), keep USB debugging off, and pin the app |
| Until the broker's topic rules are installed, every MQTT login can publish and subscribe anywhere, so the shared `phone` login could publish `rppg/ctrl/#` (for example `unlock_s`) and the `display` login is read-only only by convention. The dev broker (rumqttd 0.20) has logins but no topic rules | Mosquitto's rules are written (`kiosk/mosquitto/rppg.acl`) but installing them changes the kiosk's broker, which needs the owner's OK | Install the ACL file and test that `phone` is refused on `rppg/ctrl/#` |
| The Display role is "any client on the hub's own machine without a session": a local process there can read the heart rate, the `display` MQTT login, the camera picture and, while shown on the kiosk, the pairing QR. It would also be true of every client if the hub were put behind a reverse proxy on the same machine | The kiosk has no keyboard, so its browser cannot log in; physical and local access to the kiosk PC is out of scope | A per-device Display token in the kiosk browser's start URL |
| The Management password is typed on plain HTTP and is not hidden by `--set-admin`, and there is one shared account | A private WPA2 network, a small team, and the first limit above | Per-person accounts; TLS for the pages |
| Session files and face pictures on the hub's disk are not encrypted | Physical access is out of scope | Disk encryption on the kiosk PC |

## Decisions

| Date | Decision | Reason |
| --- | --- | --- |
| 2026-12-20 | mDNS for discovery, not fixed IPs or the router's DNS | The hub moves between the laptop (development) and the kiosk; no router change needed |
| 2026-12-20 | QR code on the kiosk screen with the certificate fingerprint | The kiosk screen is the one trusted, physically present display; the phone already has a camera |
| 2026-12-20 | QR moved to the System page; kiosk display opt-in (supersedes the row above) | The phone is mounted under the kiosk screen and cannot scan it; a QR on a public screen lets anyone in the room pair |
| 2026-12-20 | TLS with a pinned self-signed certificate instead of a certificate authority | No internet, no domain; pinning is standard and simpler than running a CA |
| 2026-12-20 | Do not build custom encryption on top of the WebSocket | Rolling one's own cryptography is where real systems break; TLS does the job |
| 2026-12-20 | Settings lock on the paired phone: remote unlock from the System page, and a technician PIN checked on the phone (hash from the hub on a retained topic) | The phone is within reach of visitors; the technician must still be able to diagnose with the hub down, so the check cannot be on the hub. Hash and salt, not the PIN, so the hub and the topic never hold it |
| 2026-12-20 | Plain HTTP for the management pages, behind a login | Browser warnings for self-signed certificates; accepted as a stated limit |
| 2026-12-20 | Login on every Management request, no loopback exemption; Display gets a read-only role | On the kiosk PC the browser and every local process are on loopback, so the old exemption gave admin rights (devices, PIN, pairing, `admin` MQTT login) to anything running there. The kiosk page still has to work without a keyboard, so it is a separate role that can only read and sees the pairing QR only when Management turns it on. The password is a PBKDF2 hash in `admin.json`, not the plaintext `admin.secret` |

## How it will be checked

- A fresh app install finds the laptop hub by mDNS and pairs by scanning the kiosk page's QR code; frames then flow over `wss://…:8443`.
- A connection to `/ingest` without a token, with a wrong one or with a revoked one is refused (automated tests).
- A hub with a different certificate at the same address is refused by a paired phone (test: delete `<data>/tls/`, restart, the phone must ask to pair again).
- Every management page and admin API asks for the login, from the laptop itself and from other machines; the kiosk page does not, and from loopback it gets the pairing QR only while Management shows it there (automated tests).
- Five wrong logins lock an address for a minute; the stored password is a hash (automated tests).
- One measured run with TLS against the earlier plain run: frame delay and the hub's CPU, for the report.

## Results

| Date | Check | Result |
| --- | --- | --- |
| 2026-12-20 | Hub, app and pages built to PROTOCOL section 15 | Hub: 85 unit + 10 end-to-end tests pass (pairing over pinned TLS, wrong/missing/revoked token refused, 5 wrong codes close pairing, login rules, broker logins and MQTT over TLS); app: 77 unit tests (QR parsing, pin accept/reject) |
| 2026-12-20 | First real pairing: S23 scanned the QR on the laptop's kiosk page over the Wi-Fi AP | Paired as `SM-S911U kiosk`; the phone's first attempt on the plain port was refused as designed, then frames flowed over `wss://…:8443` |
| 2026-12-20 | Delay with TLS, no face in view (low data rate) | Median frame delay 109–119 ms, the same as the plain link earlier (about 110 ms); 28–31 fps, no gaps. To repeat with a face in view (L1, higher data rate) and the hub's CPU measured |


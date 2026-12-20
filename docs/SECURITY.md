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
| **Display** | The kiosk screen: a browser at `/kiosk` with no keyboard, so no login; it is **paired** once with a code (below) and then proves itself with a token in a cookie | The kiosk PC (shares the machine with the Hub). During development: a browser on the laptop |
| **Management** | Staff's browser pages (`/admin`, `/experiments`, `/signal`, `/system`): sessions, settings, pairing, devices, the technician PIN | A laptop, in the **Management app** (`management-app/`, pinned TLS; step 8 below) or, as an unencrypted fallback, a browser on `http://<hub>:8080`. Logs in with a user name and password. During development: the same laptop as the Hub |
| **Phone camera** | Sends frames and its own readings | Pairs by the QR shown by Management (or by Display when Management ticks "Also show on the kiosk screen") |

**The setup procedure** (the design, in this order, each step needs the one before):

1. **Hub first.** Start the Hub. On its first start it makes its certificate and prints the
   Management password once on its console.
2. **Management links to the Hub.** In the Management app, choose the Hub from the list (mDNS) or
   type its address, compare the fingerprint the app shows with the one on the kiosk screen's
   Display setup page (or the Hub's console log), confirm, and log in with the user name and
   password. (Fallback: the Hub's address in the laptop's browser, unencrypted.)
3. **Management adds the Display.** The screen opens its setup page (a first boot lands there:
   `/kiosk` sends an unpaired screen to `/display-setup`), the person chooses the Hub from the list
   the screen found, and the screen shows a one-time 6-digit code and the Hub's fingerprint. In
   Management, System, Displays, Add a display: type the code, check that the fingerprint on
   the screen is the one Management shows, approve.
4. **Management adds the Camera.** System, Paired phones, Pair a phone: the phone scans the QR.

Management manages the Display (list, return to setup, remove) and the Camera (list, unlock,
remove) from the System page; neither of them pairs itself.

| | Display (paired) | Display (not paired) | Management | Phone | Anyone on the network |
| --- | --- | --- | --- | --- | --- |
| Credential | a 256-bit display token in an HttpOnly cookie, and it must be on the Hub's own machine (loopback) | none, loopback only | user name and password, then a 12 h session cookie | pairing code once, then a 256-bit token and the `phone` MQTT login | none |
| Setup page `/display-setup`, login page, static files, `/health` | yes | yes | yes | no | yes (no data in them) |
| Display setup APIs (hub list, ask for a code, status) | yes | yes (loopback only) | no | no | no |
| Kiosk page `/kiosk` | yes | no, sent to `/display-setup` | yes | no | no, sent to `/display-setup` |
| Heart rate and status (MQTT) | read only, `display` login | no | read and write, `admin` login | `phone` login: send its own readings, read commands | no |
| Camera picture `/picture` | yes (loopback) | no | on this machine; elsewhere only while the preview is on | no | only while the preview is on |
| Pairing QR and code | only while pairing is open and Management ticked "Also show on the kiosk screen" | no | always, on the System page | scans it | no |
| Devices, displays, technician PIN, open and close pairing, settings, studies | no (it can only leave its own pairing) | no | yes | no | no |
| `/ingest` frames | no | no | no | yes (token) | no |
| Connection to the Hub | loopback, plain | loopback, plain | **Management app: TLS pinned to the approved certificate, nothing in clear**; browser fallback: plain HTTP and ws | TLS pinned by the QR (8443, 8883) | none |

There is no exemption for the machine the Hub runs on: Management needs the login on the
laptop and on the kiosk PC alike, and the Display needs its token there too. A process on the
kiosk PC that has neither can ask for display pairing (and show a code on a screen nobody
sees) but cannot read data. Full endpoint list: PROTOCOL 15.5 and 15.8.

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
   is a separate **Display** role (step 7): it can only read, and sees the pairing QR only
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

7. **Display pairing: the Display shows the code, Management types it** (T4). Before, the kiosk
   page counted as "any client on the Hub's own machine without a session", so every local
   process and every browser window there could read the heart rate, the `display` MQTT login
   and the camera picture. Now the Display must be paired: its setup page asks the Hub for a
   one-time 6-digit code (valid 5 minutes) and shows it large, with the Hub's short fingerprint;
   a person types the code into Management, which shows the display's name and address, and
   approves. The Hub then makes a 256-bit token, stores only its hash (its own `displays` table,
   so a display token can never open `/ingest`), and sets it on the screen as an HttpOnly,
   SameSite=Strict cookie `rppg_display` the next time the screen asks for its status; the token is
   never shown or put in a page. The kiosk page, the `display` MQTT login, the camera picture
   and the optional pairing QR need that cookie, from loopback, and Management can remove the
   display (the cookie stops working at once and the screen falls back to the setup page) or
   send it back to setup. The direction is on purpose: the Display has no keyboard, so it cannot
   take a password or a code, but it has a screen; Management has a keyboard and a login. The
   code proves that the person at Management is looking at the screen they mean to pair, and
   the fingerprint comparison is numeric comparison as in Bluetooth: both sides show a number
   derived from the Hub's key, and a human checks they are equal, which would expose a Hub that
   is not the one the display asked. Five wrong codes in Management drop the waiting codes and
   block lookups for a minute. The setup page works with a game controller (a stand-in for the
   touchscreen of a real kiosk), the arrow keys, or touch (PROTOCOL 15.8). Pairing with a Hub
   on another machine is designed (the local Hub acts as the screen's agent over pinned TLS,
   the fingerprint pinned only after the human confirmed it) but not built.

8. **Management app: pinned TLS through a local proxy** (T1 and T2 for the laptop). A browser would
   show a certificate warning for the Hub's self-signed certificate, so the Management pages used
   plain HTTP and ws. The app (Tauri, `management-app/`) removes that: it connects to the Hub's TLS
   port (8443) and accepts only the certificate whose SHA-256 fingerprint the person approved on
   first run, the same pinning as the phone. The approval is a **numeric comparison**: the app
   shows the fingerprint it received, the kiosk screen (Display setup page) or the Hub console
   shows the Hub's own, and the person checks that they are equal (a Hub id announced over mDNS
   that disagrees with the certificate is refused outright). Later, any other certificate gets a
   full-screen warning with no "continue anyway". The window does not talk TLS itself: it loads
   `http://127.0.0.1:<random port>` from a proxy inside the app, which forwards HTTP, `/picture`
   and the MQTT WebSocket (to a new TLS WebSocket listener on the broker, port 9443, same
   certificate) over the pinned connection and rewrites cookies and redirects. The only plain
   hop is inside the laptop. The proxy serves loopback peers only, and only those that carry a
   random per-run secret in a cookie, set by a one-time start URL that only the app knows, so
   other programs on the laptop cannot use it; the `Host` and `Origin` checks stop web pages in a
   browser. **IPC isolation:** the hub's pages are remote content, so they run in a window with no
   Tauri capability at all (verified: every app command and window API is refused for them), the
   window may not navigate away from the proxy, and the app's own commands (picking and pinning a
   hub) are allowed only for the app's own pages. A compromised page can therefore use the
   Management session it already has, but it cannot reach the file system, the pin or other
   sites. Switching hubs clears the window's cookies.

## What it does not protect (limits to state in the report)

| Limit | Why it was accepted | Next step |
| --- | --- | --- |
| Only the **browser fallback** to Management is plain HTTP and ws on the LAN, so a password typed there and the page traffic can be read on the Wi-Fi (T1 for the laptop); the Management app does not have this limit. The kiosk page (on the kiosk PC, loopback) still uses plain ws:9001, and the broker's plain listeners 1883 and 9001 stay open on the LAN for the Hub's own tools and the ESP32 | A self-signed certificate makes every browser show a warning; the laptop is on the private AP protected by WPA2, and the pages carry no face pictures to other machines (PROTOCOL section 11). The app warns before it opens the fallback | Use the app; close 9001 to the LAN (bind it to loopback) and move the remaining clients to TLS |
| The Management app is a prototype installer: unsigned (Windows SmartScreen warns), no auto-update, Windows only. The pin lives in a file in the user's profile (`hub.json`), so anyone who can write that file can pin another hub | A course project with one laptop; the file holds no secret, and the first-run comparison is repeated by Change hub | Signed installer from a code-signing certificate, updates through the hospital's software management, the pin in a protected store or enrolled by IT |
| Paired phones share one MQTT login (`phone`), so revoking a phone closes its frame link but not its MQTT access | Per-device broker logins need the hub to rewrite Mosquitto's password file and reload it | Per-device MQTT logins, or MQTT through the hub |
| Code-only pairing (no QR) trusts the first certificate it sees, checked only by comparing 8 characters by eye | It is the fallback for a phone without a working camera | Use the QR code |
| While pairing is open, anyone who can see the System page's QR (or the kiosk's, if staff turned it on) for two minutes can pair | The QR is on the admin's own screen by default; the kiosk display is opt-in and ends with the window | A PIN entered on the laptop as a second factor |
| The ESP32 finger sensor uses a password over plain MQTT | Its TLS stack is small and it is on hold | MQTT over TLS on the ESP32 |
| The PIN hash is on the phone, so someone who can read the app's storage (a rooted phone, a backup, a USB debugging session) can try PINs offline against it; 4 to 8 digits fall in seconds to hours | A fixed kiosk phone with no one trusted to be near its USB port; PBKDF2 slows each guess but cannot save a short PIN. Reading app storage already needs access that also allows pairing data and the token to be read | Use a longer PIN (8 digits is about 10^8 guesses), keep USB debugging off, and pin the app |
| Until the broker's topic rules are installed, every MQTT login can publish and subscribe anywhere, so the shared `phone` login could publish `rppg/ctrl/#` (for example `unlock_s`) and the `display` login is read-only only by convention. The dev broker (rumqttd 0.20) has logins but no topic rules | Mosquitto's rules are written (`kiosk/mosquitto/rppg.acl`) but installing them changes the kiosk's broker, which needs the owner's OK | Install the ACL file and test that `phone` is refused on `rppg/ctrl/#` |
| The display token is a file on the kiosk PC (the cookie in Chromium's profile folder), so anyone who can read that user's files can copy it and use it from loopback: read the heart rate, the `display` MQTT login, the camera picture and, while shown on the kiosk, the pairing QR. A local process that is not that user cannot | The kiosk has no keyboard, so the token must live in the browser; local and physical access to the kiosk PC is out of scope. The token is bound to loopback, not to the browser, and Management can remove it | Keep the profile folder mode 700 (the session script does), full-disk encryption, and remove a display whose screen was taken |
| Anyone with the controller can hold B for 5 seconds and send the kiosk back to the setup page; the pairing is gone and a person with Management must pair it again (the screen shows only its code, nothing else). A visitor cannot pair it to anything else without the Management password. The controller is a stand-in for a touchscreen, which has no hidden gesture | A demo needs a way back to setup without a keyboard | Real kiosk: a touchscreen with a staff-only gesture, or no on-device way back and use Remove in Management |
| An unpaired screen on the Hub's machine can ask for display pairing and gets a code (not data); 4 requests wait at most, each lasts 5 minutes | The code is not a secret to a person at that screen; approving still needs the Management password | A button on the System page that opens display pairing for two minutes, as for phones |
| Display pairing to a hub on another machine is not built: the list shows such hubs (from mDNS, which is not authenticated) and choosing one says so | The kiosk page would have to load from, and send its token to, the other hub, and the local Hub would need a pinned TLS client; none of that is needed while the Hub and the Display share a PC | Pinned-TLS client in the Hub, token stored in its data folder, kiosk page served by the chosen hub |
| Chromium writes its cookie file a few seconds after the cookie is set and on a clean exit, so cutting the power right after pairing may lose it | Rare, and the fix is to pair again | Wait a minute after pairing before cutting power |
| The Management password is not hidden as it is typed by `--set-admin`, and there is one shared account (typed on plain HTTP only in the browser fallback) | A private WPA2 network, a small team, and the first limit above | Per-person accounts |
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
| 2026-12-20 | Display pairing: the screen shows a one-time code and the Hub's fingerprint, Management types the code and approves, the Hub sets a display token as a cookie (supersedes "any client on this machine without a session") | The old Display role was any local process. The screen has no keyboard but has a screen; Management has a keyboard and a login, so the secret goes from the screen to the person to Management and a human compares the fingerprints (numeric comparison, as in Bluetooth). A separate table keeps a display token away from `/ingest`. The setup order is Hub, Management, Display, Camera |
| 2026-12-20 | The Chromium profile of the kiosk is persistent (no `--incognito`); a game controller drives the setup page | The cookie must survive a reboot; a controller stands in for a touchscreen in the demo, and a controller needs the Gamepad API, so no extra software |
| 2026-12-20 | Pairing with a hub on another machine is not built | The kiosk page would have to be served by, and speak to, that hub; the list shows such hubs so the design is visible |
| 2026-12-20 | The hub is set up at its console (SSH or keyboard), not through a web setup page; only the admin password is set there, everything after goes through Management | The console is the root of trust: a web "first setup" page on a fresh hub would let the first person on the network become admin. Cost: installing needs SSH and a terminal, which suits a technician-installed kiosk, not a consumer product |
| 2026-12-20 | Management gets a dedicated Tauri app that reaches the Hub only over pinned TLS, through a local proxy (supersedes "Plain HTTP for the management pages", which stays only as the browser fallback) | A browser cannot pin a self-signed certificate without a warning or an install on the laptop, and Management is where the password and the heart-rate data move. A webview that talks plain HTTP to a loopback proxy keeps the hub's pages unchanged and puts the whole TLS decision in a few hundred lines of Rust, the same pinning as the phone; the cost is one more program to install |
| 2026-12-20 | The proxy rewrites the `ws_url` in `/api/broker` instead of the pages knowing about the app | The hub's pages stay identical for browser, kiosk and app; nothing in them has to detect the app, and the broker login still comes from the hub's session check |
| 2026-12-20 | The hub's pages run in a window with no Tauri capability; the app's own pages (picker, About) are separate windows with the commands | Remote content must not reach the pin, the file system or the shell, so even a script injected into a page can only do what its session allows |
| 2026-12-20 | First run: numeric comparison of the fingerprint (app against kiosk screen or Hub console), no trust on first use without a person | The same reasoning as Display pairing: a human compares two numbers derived from the Hub's key, which exposes a Hub that is not the one the person means |

## From prototype to deployment

What this project builds, and what a system deployed in a hospital would use instead. Status:
**built** (works as described), **simplified** (same idea, smaller tool), **out of scope**.

| Concern | This project | Status | In a hospital deployment |
| --- | --- | --- | --- |
| First setup of the hub | Admin password set at the hub's console (`--set-admin`, SSH or keyboard) | built | Installed from a signed image at the bench by the vendor or IT, configuration pushed by their management tools |
| Staff identity | One `admin` account, username and password, salted hash | simplified | Hospital accounts (Active Directory or single sign-on), roles (nurse, technician, IT admin), two-factor login for admin roles; every action tied to a person |
| Device identity | Hub certificate pinned by QR (phone) or numeric comparison (Display); per-device tokens, revocable | simplified | Certificates from the hospital's own certificate authority; devices enrolled through a management system |
| Phone lock-down | Settings lock with remote unlock and technician PIN; Android App pinning by hand | simplified | Mobile device management (for example Android Enterprise or Samsung Knox): one-app kiosk mode, settings and USB locked, updates pushed, remote wipe |
| Network | Private Wi-Fi AP (WPA2 password); broker logins with per-topic rules | simplified | Separate medical-device network (VLAN with firewall rules); devices admitted by certificate (802.1X) instead of a shared password |
| Management traffic | Management app: pinned TLS (page, API, MQTT WebSocket, camera picture) through a local proxy; the browser fallback is still plain HTTP and ws | built for the app, simplified | TLS everywhere with certificates the browsers already trust (the hospital's own CA), no plain ports, a signed and centrally deployed client |
| Audit | Events on `rppg/log` and the hub's console log | simplified | Central, tamper-evident audit log of who did what and when, kept for a set period and monitored |
| Patient data | Recordings in SQLite on the kiosk, no patient names | simplified | Encrypted at rest, retention rules, results sent to the patient record (HL7 or FHIR); consent and data-protection law (for example GDPR, Vietnam's Decree 13/2023) |
| Updates | Rebuilt and installed over SSH | out of scope | Signed updates with rollback, software bill of materials (SBOM), a process for reported weaknesses |
| Clinical use | "Check-in reading, not a medical measurement" on every screen | out of scope | A number used for clinical decisions makes the system a medical device: medical software life cycle (IEC 62304), risk management (ISO 14971), device security (IEC 81001-5-1) and regulator approval |

The shape of the design carries over: one root of trust, every device enrolled with its own
identity, TLS with checked certificates, each login limited to the topics it needs, and a lost
device removable. A hospital does the same with heavier, centrally managed tools.

## How it will be checked

- A fresh app install finds the laptop hub by mDNS and pairs by scanning the kiosk page's QR code; frames then flow over `wss://…:8443`.
- A connection to `/ingest` without a token, with a wrong one or with a revoked one is refused (automated tests).
- A hub with a different certificate at the same address is refused by a paired phone (test: delete `<data>/tls/`, restart, the phone must ask to pair again).
- Every management page and admin API asks for the login, from the laptop itself and from other machines; the kiosk page needs a paired display (cookie) or a login, and a paired display gets the pairing QR only while Management shows it there (automated tests).
- An unpaired loopback client gets the setup page and its APIs only: no kiosk page, no MQTT login, no picture, no QR (automated tests); a display that Management removed falls back to setup (automated test).
- Display pairing: the request gives a code, Management approves, the token arrives only as a cookie and only once, the hub stores a hash, a wrong code is counted, a peer cannot ask (automated tests). On the kiosk with the controller: see kiosk/README.md, "Pairing the display".
- Five wrong logins lock an address for a minute; the stored password is a hash (automated tests).
- One measured run with TLS against the earlier plain run: frame delay and the hub's CPU, for the report.

## Results

| Date | Check | Result |
| --- | --- | --- |
| 2026-12-20 | Hub, app and pages built to PROTOCOL section 15 | Hub: 85 unit + 10 end-to-end tests pass (pairing over pinned TLS, wrong/missing/revoked token refused, 5 wrong codes close pairing, login rules, broker logins and MQTT over TLS); app: 77 unit tests (QR parsing, pin accept/reject) |
| 2026-12-20 | First real pairing: S23 scanned the QR on the laptop's kiosk page over the Wi-Fi AP | Paired as `SM-S911U kiosk`; the phone's first attempt on the plain port was refused as designed, then frames flowed over `wss://…:8443` |
| 2026-12-20 | Delay with TLS, no face in view (low data rate) | Median frame delay 109–119 ms, the same as the plain link earlier (about 110 ms); 28–31 fps, no gaps. To repeat with a face in view (L1, higher data rate) and the hub's CPU measured |
| 2026-12-20 | Display pairing built (PROTOCOL 15.8) and tested on the laptop | Hub: 107 unit (1 multicast test ignored) + 3 + 17 end-to-end tests pass; 8 node tests for the controller logic. By hand on a scratch hub (ports 18080/18443): first boot lands on the setup page, Enter chooses the hub, the code was typed into Management, the screen opened the kiosk, Remove sent it back to setup within 3 s. Not yet tried with a real controller or on the kiosk |

//! The kiosk buzzer (docs/PROTOCOL.md section 14).
//!
//! Decisions are pure (`Config`, `Ready`, `Sos`, patterns); the output is a `Speaker` backend
//! that writes `EV_SND`/`SND_TONE` events to the Linux input device "PC Speaker" (elsewhere
//! there is none and the buzzer reports `"none"`). Patterns play on their own thread, so the
//! async runtime never waits for a tone.
//!
//! Rules chosen where the contract is silent:
//! - `ready` is armed when the hub starts, when a session (so also a study) opens, while no phone
//!   is connected, and after 5 s in a row without a real estimate (the hr payloads of a run
//!   without face frames are the "waiting" ones, without `regions`). It fires on the first hr
//!   payload whose `shown` has a bpm and a quality that is not `weak`, and disarms.
//! - The study runner sends `start`, `measure` (a scored step begins after the first step), `step`
//!   (any other step after the first), `end` and `stopped`. `end` in the config covers both of
//!   the last two.
//! - A sound that is not allowed (off, quiet hours, muted) is dropped, not delayed; the SOS alarm
//!   is retried every second until it may sound, then repeats every 2 minutes.

use std::io;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use serde_json::Value;

use crate::{App, Level, now_ns};

/// No phone on `/ingest` for this long: SOS.
pub const SOS_AFTER_MS: i64 = 30_000;
/// SOS repeats this often until a phone connects.
pub const SOS_EVERY_MS: i64 = 120_000;
/// Without a real estimate for this long, `ready` is armed again.
pub const REARM_AFTER_MS: i64 = 5_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    Chime,
    Step,
    Sos,
    /// A study or comparison started.
    Start,
    /// A scored step begins: keep still from now on.
    Measure,
    /// All steps are done.
    End,
    /// Ended early.
    Stopped,
}

/// The names `parse` knows, for the answer to an unknown one.
pub const SOUND_NAMES: &str = "chime, start, measure, step, end, stopped or sos";

impl Sound {
    pub fn parse(name: &str) -> Option<Self> {
        match name {
            "chime" => Some(Sound::Chime),
            "step" => Some(Sound::Step),
            "sos" => Some(Sound::Sos),
            "start" => Some(Sound::Start),
            "measure" => Some(Sound::Measure),
            "end" => Some(Sound::End),
            "stopped" => Some(Sound::Stopped),
            _ => None,
        }
    }

    /// (frequency in Hz, milliseconds); frequency 0 is a gap.
    pub fn pattern(self) -> Vec<(u32, u32)> {
        match self {
            Sound::Chime => vec![(880, 120), (0, 60), (1320, 180)],
            Sound::Step => vec![(1000, 150)],
            Sound::Start => vec![(523, 120), (0, 40), (659, 120), (0, 40), (784, 220)],
            Sound::Measure => vec![(1000, 100), (0, 100), (1000, 100)],
            Sound::End => vec![(784, 120), (0, 40), (659, 120), (0, 40), (523, 320)],
            Sound::Stopped => vec![(440, 600)],
            Sound::Sos => {
                const DOT: u32 = 120;
                const DASH: u32 = 360;
                let letter = |sign: u32| -> Vec<(u32, u32)> {
                    let mut v = vec![];
                    for i in 0..3 {
                        if i > 0 {
                            v.push((0, 120));
                        }
                        v.push((1000, sign));
                    }
                    v
                };
                let mut p = letter(DOT);
                p.push((0, 360));
                p.extend(letter(DASH));
                p.push((0, 360));
                p.extend(letter(DOT));
                p
            }
        }
    }
}

/// What the study runner and the `beep` command ask of the buzzer task.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Event {
    /// Something happened in a study (subject to the sound's flag, quiet hours and mute).
    Study(Sound),
    /// A test sound: plays whatever the flags say.
    Beep(Sound),
}

/// The `buzzer` row of `rppg/ctrl/config`.
#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub on: bool,
    pub ready: bool,
    pub step: bool,
    pub sos: bool,
    pub start: bool,
    pub measure: bool,
    pub end: bool,
    /// Quiet window as (start, end) in minutes of the local day; may wrap midnight.
    pub quiet: Option<(u16, u16)>,
    pub mute_until: Option<i64>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            on: true,
            ready: true,
            step: true,
            sos: true,
            start: true,
            measure: true,
            end: true,
            quiet: Some((22 * 60, 7 * 60)),
            mute_until: None,
        }
    }
}

/// `"22:00-07:00"` is a window, `""` means none (outer `Some(None)`); anything else is invalid.
pub fn parse_quiet(s: &str) -> Option<Option<(u16, u16)>> {
    let s = s.trim();
    if s.is_empty() {
        return Some(None);
    }
    let (a, b) = s.split_once('-')?;
    let hm = |t: &str| -> Option<u16> {
        let (h, m) = t.trim().split_once(':')?;
        let (h, m): (u16, u16) = (h.parse().ok()?, m.parse().ok()?);
        (h < 24 && m < 60).then_some(h * 60 + m)
    };
    let (a, b) = (hm(a)?, hm(b)?);
    Some((a != b).then_some((a, b)))
}

impl Config {
    /// Reads `config["buzzer"]`; absent or invalid fields keep their defaults.
    pub fn from_config(config: &Value) -> Self {
        let b = &config["buzzer"];
        let d = Self::default();
        Self {
            on: b["on"].as_bool().unwrap_or(d.on),
            ready: b["ready"].as_bool().unwrap_or(d.ready),
            step: b["step"].as_bool().unwrap_or(d.step),
            sos: b["sos"].as_bool().unwrap_or(d.sos),
            start: b["start"].as_bool().unwrap_or(d.start),
            measure: b["measure"].as_bool().unwrap_or(d.measure),
            end: b["end"].as_bool().unwrap_or(d.end),
            quiet: b["quiet"].as_str().and_then(parse_quiet).unwrap_or(d.quiet),
            mute_until: b["mute_until"].as_i64(),
        }
    }

    pub fn in_quiet(&self, local_min: u16) -> bool {
        match self.quiet {
            None => false,
            Some((a, b)) if a < b => (a..b).contains(&local_min),
            Some((a, b)) => local_min >= a || local_min < b,
        }
    }

    /// Whether `sound` may sound now (not for the `beep` test, which skips this check).
    pub fn allowed(&self, sound: Sound, now_ms: i64, local_min: u16) -> bool {
        let flag = match sound {
            Sound::Chime => self.ready,
            Sound::Step => self.step,
            Sound::Sos => self.sos,
            Sound::Start => self.start,
            Sound::Measure => self.measure,
            Sound::End | Sound::Stopped => self.end,
        };
        self.on
            && flag
            && !self.in_quiet(local_min)
            && self.mute_until.is_none_or(|until| now_ms >= until)
    }
}

/// The `ready` rule, see the module comment.
#[derive(Debug)]
pub struct Ready {
    armed: bool,
    waiting_since: Option<i64>,
}

impl Default for Ready {
    fn default() -> Self {
        Self {
            armed: true,
            waiting_since: None,
        }
    }
}

impl Ready {
    pub fn arm(&mut self) {
        self.armed = true;
    }

    pub fn armed(&self) -> bool {
        self.armed
    }

    /// One hr payload: `waiting` is true for one without an estimate (no window yet), `usable`
    /// when `shown` has a bpm that is not weak. Returns true when `ready` fires.
    pub fn on_hr(&mut self, now_ms: i64, waiting: bool, usable: bool) -> bool {
        if waiting {
            let since = *self.waiting_since.get_or_insert(now_ms);
            if now_ms - since >= REARM_AFTER_MS {
                self.armed = true;
            }
        } else {
            self.waiting_since = None;
        }
        if self.armed && usable {
            self.armed = false;
            return true;
        }
        false
    }
}

/// The SOS alarm: 30 s without a phone, then every 2 minutes.
#[derive(Debug, Default)]
pub struct Sos {
    had_phone: bool,
    no_phone_since: Option<i64>,
    last_played: Option<i64>,
}

impl Sos {
    /// `hub_start_ms` counts as the start of "no phone" before the first one connects.
    /// Returns `(active, play_now)`; `may_sound` says whether the sound is allowed right now.
    pub fn update(
        &mut self,
        now_ms: i64,
        phone: bool,
        hub_start_ms: i64,
        may_sound: bool,
    ) -> (bool, bool) {
        if phone {
            *self = Sos {
                had_phone: true,
                ..Sos::default()
            };
            return (false, false);
        }
        // Before the first phone the 30 s count from the hub start, afterwards from the first
        // check without a phone.
        let since =
            *self
                .no_phone_since
                .get_or_insert(if self.had_phone { now_ms } else { hub_start_ms });
        if now_ms - since < SOS_AFTER_MS {
            return (false, false);
        }
        let due = self
            .last_played
            .is_none_or(|last| now_ms - last >= SOS_EVERY_MS);
        if due && may_sound {
            self.last_played = Some(now_ms);
            return (true, true);
        }
        (true, false)
    }
}

// ------------------------------------------------------------------------------- local time

/// Minutes since local midnight on the hub (the quiet hours are in hub local time).
#[cfg(unix)]
pub fn local_minutes(now_ms: i64) -> u16 {
    let t = (now_ms / 1000) as libc::time_t;
    // SAFETY: tm is plain data; localtime_r fills it from a valid time_t pointer.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let ok = unsafe { !libc::localtime_r(&t, &mut tm).is_null() };
    if ok {
        (tm.tm_hour * 60 + tm.tm_min) as u16
    } else {
        utc_minutes(now_ms)
    }
}

/// Windows is for development only: the local clock now (the argument is not used).
#[cfg(windows)]
pub fn local_minutes(_now_ms: i64) -> u16 {
    #[repr(C)]
    struct SystemTime {
        // year, month, day of week, day, hour, minute, second, milliseconds
        fields: [u16; 8],
    }
    unsafe extern "system" {
        fn GetLocalTime(t: *mut SystemTime);
    }
    let mut st = SystemTime { fields: [0; 8] };
    // SAFETY: GetLocalTime fills the 16-byte SYSTEMTIME it is given.
    unsafe { GetLocalTime(&mut st) };
    st.fields[4] * 60 + st.fields[5]
}

#[cfg(not(any(unix, windows)))]
pub fn local_minutes(now_ms: i64) -> u16 {
    utc_minutes(now_ms)
}

#[cfg(not(windows))]
fn utc_minutes(now_ms: i64) -> u16 {
    ((now_ms / 60_000).rem_euclid(24 * 60)) as u16
}

// ----------------------------------------------------------------------------------- output

/// Something that can sound a tone.
pub trait Speaker: Send {
    /// Starts a tone at `hz` (0 stops it).
    fn tone(&mut self, hz: u32) -> io::Result<()>;
}

/// Plays a pattern: tone, wait, ..., stop. `sleep` is injected so tests do not wait.
pub fn play(
    speaker: &mut dyn Speaker,
    pattern: &[(u32, u32)],
    mut sleep: impl FnMut(Duration),
) -> io::Result<()> {
    for &(hz, ms) in pattern {
        speaker.tone(hz)?;
        sleep(Duration::from_millis(u64::from(ms)));
    }
    speaker.tone(0)
}

/// Finds the event device of "PC Speaker" in the text of /proc/bus/input/devices.
pub fn parse_proc_devices(text: &str) -> Option<String> {
    for block in text.split("\n\n") {
        let named = block
            .lines()
            .any(|l| l.starts_with("N:") && l.contains("Name=\"PC Speaker\""));
        if !named {
            continue;
        }
        for l in block.lines().filter(|l| l.starts_with("H:")) {
            if let Some(h) = l.split_whitespace().find(|w| w.starts_with("event")) {
                return Some(h.to_string());
            }
        }
    }
    None
}

/// The bytes of one `input_event` (EV_SND, SND_TONE, value) for a `timeval` of `tv_size` bytes.
pub fn encode_tone_event(tv_size: usize, hz: u32) -> Vec<u8> {
    const EV_SND: u16 = 0x12;
    const SND_TONE: u16 = 0x02;
    let mut b = vec![0u8; tv_size + 8];
    b[tv_size..tv_size + 2].copy_from_slice(&EV_SND.to_ne_bytes());
    b[tv_size + 2..tv_size + 4].copy_from_slice(&SND_TONE.to_ne_bytes());
    b[tv_size + 4..tv_size + 8].copy_from_slice(&(hz as i32).to_ne_bytes());
    b
}

#[cfg(target_os = "linux")]
mod pcspkr {
    use super::*;
    use std::fs::{File, OpenOptions};
    use std::io::Write;

    pub struct PcSpeaker {
        file: File,
    }

    impl Speaker for PcSpeaker {
        fn tone(&mut self, hz: u32) -> io::Result<()> {
            let ev = encode_tone_event(std::mem::size_of::<libc::timeval>(), hz);
            self.file.write_all(&ev)
        }
    }

    fn find_event() -> Option<String> {
        if let Ok(text) = std::fs::read_to_string("/proc/bus/input/devices")
            && let Some(e) = parse_proc_devices(&text)
        {
            return Some(e);
        }
        for entry in std::fs::read_dir("/sys/class/input").ok()?.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("event")
                && std::fs::read_to_string(entry.path().join("device/name"))
                    .is_ok_and(|n| n.trim() == "PC Speaker")
            {
                return Some(name);
            }
        }
        None
    }

    /// `Err("none")` without the device, `Err("denied")` without write permission.
    pub fn open() -> Result<Box<dyn Speaker>, &'static str> {
        let event = find_event().ok_or("none")?;
        match OpenOptions::new()
            .write(true)
            .open(format!("/dev/input/{event}"))
        {
            Ok(file) => Ok(Box::new(PcSpeaker { file })),
            Err(e) if e.kind() == io::ErrorKind::PermissionDenied => Err("denied"),
            Err(_) => Err("none"),
        }
    }
}

/// Opens the PC speaker where there is one.
#[cfg(target_os = "linux")]
pub fn open_speaker() -> Result<Box<dyn Speaker>, &'static str> {
    pcspkr::open()
}

/// No speaker on other systems.
#[cfg(not(target_os = "linux"))]
pub fn open_speaker() -> Result<Box<dyn Speaker>, &'static str> {
    Err("none")
}

/// Starts the player thread; patterns sent to it play one after the other.
fn spawn_player(app: Arc<App>) -> std_mpsc::Sender<Sound> {
    let (tx, rx) = std_mpsc::channel::<Sound>();
    let spawned = std::thread::Builder::new()
        .name("buzzer".into())
        .spawn(move || {
            let mut speaker = match open_speaker() {
                Ok(s) => {
                    *app.buzzer_status.lock().unwrap() = "ok";
                    Some(s)
                }
                Err(status) => {
                    *app.buzzer_status.lock().unwrap() = status;
                    app.log(
                        Level::Info,
                        format!("buzzer: {status} (no PC Speaker to write to), staying silent"),
                    );
                    None
                }
            };
            for sound in rx {
                if let Some(s) = speaker.as_mut()
                    && let Err(e) = play(s.as_mut(), &sound.pattern(), std::thread::sleep)
                {
                    app.log(Level::Warn, format!("buzzer: {e}"));
                }
            }
        });
    if let Err(e) = spawned {
        tracing::warn!("buzzer thread: {e}");
    }
    tx
}

/// Starts the buzzer task: `ready` and `sos` decisions, plus the `Event`s of `app.buzz`.
pub fn spawn(app: Arc<App>) {
    let Some(mut events) = app.take_buzz() else {
        return;
    };
    let player = spawn_player(app.clone());
    tokio::spawn(async move {
        let started_ms = now_ns() / 1_000_000;
        let mut hr = app.hr.subscribe();
        let mut tick = tokio::time::interval(Duration::from_secs(1));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut ready = Ready::default();
        let mut sos = Sos::default();
        let mut session: Option<String> = None;
        let config = |app: &App| Config::from_config(&app.config.lock().unwrap());
        loop {
            tokio::select! {
                ev = events.recv() => {
                    let Some(ev) = ev else { return };
                    let now = now_ns() / 1_000_000;
                    match ev {
                        Event::Study(s) => {
                            if config(&app).allowed(s, now, local_minutes(now)) {
                                let _ = player.send(s);
                            }
                        }
                        Event::Beep(s) => {
                            let _ = player.send(s);
                        }
                    }
                }
                h = hr.recv() => {
                    let Ok(v) = h else { continue };
                    let now = now_ns() / 1_000_000;
                    let waiting = v.get("regions").is_none();
                    let usable = v["shown"]["bpm"].is_number()
                        && v["shown"]["quality"].as_str().is_some_and(|q| q != "weak");
                    if ready.on_hr(now, waiting, usable)
                        && config(&app).allowed(Sound::Chime, now, local_minutes(now))
                    {
                        let _ = player.send(Sound::Chime);
                    }
                }
                _ = tick.tick() => {
                    let now = now_ns() / 1_000_000;
                    let open = app.session.lock().unwrap().clone();
                    if open.is_some() && open != session {
                        ready.arm();
                    }
                    session = open;
                    let phone = app.link.lock().unwrap().phone_connected;
                    if !phone {
                        ready.arm();
                    }
                    let may = config(&app).allowed(Sound::Sos, now, local_minutes(now));
                    let (active, play_now) = sos.update(now, phone, started_ms, may);
                    app.sos.store(active, Ordering::SeqCst);
                    if play_now {
                        let _ = player.send(Sound::Sos);
                    }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn total(p: &[(u32, u32)]) -> u32 {
        p.iter().map(|x| x.1).sum()
    }

    #[test]
    fn patterns_follow_the_table() {
        assert_eq!(
            Sound::Chime.pattern(),
            vec![(880, 120), (0, 60), (1320, 180)]
        );
        assert_eq!(Sound::Step.pattern(), vec![(1000, 150)]);
        let sos = Sound::Sos.pattern();
        // S = three dots 120 ms with 120 ms gaps, O = three dashes 360 ms, letters 360 ms apart.
        let tones: Vec<u32> = sos.iter().filter(|x| x.0 > 0).map(|x| x.1).collect();
        assert_eq!(tones, [120, 120, 120, 360, 360, 360, 120, 120, 120]);
        assert!(sos.iter().all(|x| x.0 == 1000 || x.0 == 0));
        assert_eq!(
            total(&sos),
            3 * 120 + 2 * 120 + 360 + 3 * 360 + 2 * 120 + 360 + 600
        );
        assert_eq!(sos.first().unwrap().0, 1000);
        assert_eq!(sos.last().unwrap().0, 1000);
        assert_eq!(Sound::parse("chime"), Some(Sound::Chime));
        assert_eq!(Sound::parse("x"), None);
        // Every name in the list is known, and no two sounds are the same.
        let all: Vec<_> = SOUND_NAMES
            .split([',', ' '])
            .filter(|n| !n.is_empty() && *n != "or")
            .map(|n| Sound::parse(n).expect(n).pattern())
            .collect();
        assert_eq!(all.len(), 7);
        for (i, p) in all.iter().enumerate() {
            assert!(!all[..i].contains(p), "sound {i} repeats another");
        }
    }

    #[test]
    fn config_defaults_and_fields() {
        assert_eq!(Config::from_config(&json!({})), Config::default());
        let c = Config::from_config(&json!({"buzzer": {
            "on": true, "ready": false, "quiet": "", "mute_until": 5000}}));
        assert!(!c.ready && c.step && c.sos);
        assert_eq!(c.quiet, None);
        assert_eq!(c.mute_until, Some(5000));
        // An invalid window keeps the default.
        let c = Config::from_config(&json!({"buzzer": {"quiet": "late"}}));
        assert_eq!(c.quiet, Some((22 * 60, 7 * 60)));
        assert_eq!(parse_quiet("08:30-17:00"), Some(Some((510, 1020))));
        assert_eq!(parse_quiet("25:00-01:00"), None);
        assert_eq!(parse_quiet("10:00-10:00"), Some(None));
    }

    #[test]
    fn quiet_hours_wrap_midnight() {
        let c = Config::default(); // 22:00-07:00
        assert!(c.in_quiet(23 * 60));
        assert!(c.in_quiet(0));
        assert!(c.in_quiet(6 * 60 + 59));
        assert!(!c.in_quiet(7 * 60));
        assert!(!c.in_quiet(12 * 60));
        assert!(c.in_quiet(22 * 60));
        assert!(!c.in_quiet(21 * 60 + 59));
        let day = Config {
            quiet: Some((9 * 60, 17 * 60)),
            ..Config::default()
        };
        assert!(day.in_quiet(9 * 60) && !day.in_quiet(17 * 60));
    }

    #[test]
    fn allowed_follows_flags_quiet_and_mute() {
        let noon = 12 * 60;
        let c = Config::default();
        for s in [
            Sound::Chime,
            Sound::Step,
            Sound::Sos,
            Sound::Start,
            Sound::End,
        ] {
            assert!(c.allowed(s, 1000, noon));
            assert!(!c.allowed(s, 1000, 23 * 60), "quiet hours");
        }
        let off = Config {
            on: false,
            ..Config::default()
        };
        assert!(!off.allowed(Sound::Chime, 0, noon));
        let no_step = Config {
            step: false,
            ..Config::default()
        };
        assert!(!no_step.allowed(Sound::Step, 0, noon));
        assert!(no_step.allowed(Sound::Chime, 0, noon));
        assert!(no_step.allowed(Sound::Measure, 0, noon));
        let c = Config::from_config(&json!({"buzzer": {"start": false, "end": false}}));
        for s in [Sound::Start, Sound::End, Sound::Stopped] {
            assert!(!c.allowed(s, 0, noon));
        }
        assert!(c.allowed(Sound::Measure, 0, noon) && c.allowed(Sound::Step, 0, noon));
        let muted = Config {
            mute_until: Some(10_000),
            ..Config::default()
        };
        assert!(!muted.allowed(Sound::Sos, 9_999, noon));
        assert!(muted.allowed(Sound::Sos, 10_000, noon));
    }

    #[test]
    fn ready_fires_once_on_the_first_usable_estimate_and_rearms() {
        let mut r = Ready::default();
        assert!(!r.on_hr(0, true, false), "waiting");
        assert!(!r.on_hr(1000, false, false), "weak estimate");
        assert!(r.on_hr(2000, false, true), "first good one");
        assert!(!r.on_hr(3000, false, true), "only once");
        // A stretch of waiting payloads shorter than 5 s does not re-arm.
        assert!(!r.on_hr(4000, true, false));
        assert!(!r.on_hr(8000, true, false));
        assert!(!r.on_hr(8500, false, true));
        // 5 s of waiting does.
        assert!(!r.on_hr(10_000, true, false));
        assert!(!r.on_hr(15_000, true, false));
        assert!(r.armed());
        assert!(r.on_hr(16_000, false, true));
        // An explicit arm (new session).
        r.arm();
        assert!(r.on_hr(17_000, false, true));
    }

    #[test]
    fn sos_after_30_s_without_a_phone_then_every_two_minutes() {
        let mut s = Sos::default();
        let start = 1_000_000;
        assert_eq!(s.update(start + 29_999, false, start, true), (false, false));
        assert_eq!(s.update(start + 30_000, false, start, true), (true, true));
        assert_eq!(s.update(start + 31_000, false, start, true), (true, false));
        assert_eq!(s.update(start + 149_999, false, start, true), (true, false));
        assert_eq!(s.update(start + 150_000, false, start, true), (true, true));
        // A phone silences it and restarts the 30 s.
        assert_eq!(s.update(start + 160_000, true, start, true), (false, false));
        assert_eq!(
            s.update(start + 161_000, false, start, true),
            (false, false)
        );
        assert_eq!(
            s.update(start + 160_000 + 30_000, false, start, true),
            (false, false),
            "the 30 s count from the first check without a phone, not from the hub start"
        );
    }

    #[test]
    fn sos_held_by_quiet_or_mute_stays_active_and_sounds_when_allowed() {
        let mut s = Sos::default();
        assert_eq!(s.update(40_000, false, 0, false), (true, false));
        assert_eq!(s.update(41_000, false, 0, false), (true, false));
        assert_eq!(s.update(42_000, false, 0, true), (true, true));
        assert_eq!(s.update(43_000, false, 0, true), (true, false));
    }

    struct Recorder(Vec<u32>);
    impl Speaker for Recorder {
        fn tone(&mut self, hz: u32) -> io::Result<()> {
            self.0.push(hz);
            Ok(())
        }
    }

    #[test]
    fn play_sounds_each_tone_waits_and_stops() {
        let mut sp = Recorder(vec![]);
        let mut waited = vec![];
        play(&mut sp, &Sound::Chime.pattern(), |d| waited.push(d)).unwrap();
        assert_eq!(sp.0, [880, 0, 1320, 0]);
        assert_eq!(
            waited,
            [
                Duration::from_millis(120),
                Duration::from_millis(60),
                Duration::from_millis(180)
            ]
        );
    }

    #[test]
    fn finds_the_pc_speaker_in_proc_devices() {
        let text = "I: Bus=0011 Vendor=0001 Product=0001 Version=ab41\n\
N: Name=\"AT Translated Set 2 keyboard\"\nH: Handlers=sysrq kbd event3 leds\n\n\
I: Bus=0010 Vendor=001f Product=0001 Version=0100\n\
N: Name=\"PC Speaker\"\nP: Phys=isa0061/input0\nH: Handlers=kbd event5\nB: PROP=0\n\n\
I: Bus=0019\nN: Name=\"Power Button\"\nH: Handlers=kbd event0\n";
        assert_eq!(parse_proc_devices(text), Some("event5".to_string()));
        assert_eq!(
            parse_proc_devices("N: Name=\"Other\"\nH: Handlers=event1\n"),
            None
        );
    }

    #[test]
    fn tone_event_has_type_code_and_value_after_the_timeval() {
        let b = encode_tone_event(16, 1000);
        assert_eq!(b.len(), 24);
        assert_eq!(u16::from_ne_bytes(b[16..18].try_into().unwrap()), 0x12);
        assert_eq!(u16::from_ne_bytes(b[18..20].try_into().unwrap()), 0x02);
        assert_eq!(i32::from_ne_bytes(b[20..24].try_into().unwrap()), 1000);
        assert_eq!(encode_tone_event(8, 0).len(), 16);
    }

    #[test]
    fn local_minutes_is_a_minute_of_the_day() {
        assert!(local_minutes(1_767_071_234_000) < 24 * 60);
    }
}

//! Storage: one SQLite file for sessions, events and heart rate results, plus one folder per
//! session with the raw data (development plan, "File names"):
//!
//! ```text
//! <data>/rppg.sqlite
//! <data>/sessions/<session>/frames.bin        every frame message as received, u32 LE length first (master only)
//!                           frames_meta.csv   one row per frame: times, sizes, face
//!                           ref_ppg.csv       finger sensor samples with their times
//!                           ref_hr.csv        the finger sensor's heart rate
//!                           ref_serial.log    every serial line of the sensor with its arrival
//!                                             time in ms (only with --finger-port)
//!                           events.csv        start, conditions, marks, stop
//!                           config.json       rppg/ctrl/config at the start
//!                           hub_stats.csv     rppg/hub/stats, one row a second
//!                           phone_health.csv  rppg/phone/health, one row a second
//!                           phone_hr.csv      rppg/phone/hr (phone-only heart rate, proposed)
//!                           study.json        volunteer, steps and scores of a study (proposed)
//! ```
//!
//! All writing happens on one thread, so the receiver never waits for the disk.

use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc as std_mpsc;

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, params};
use serde_json::Value;

use crate::Received;

/// What the store is asked to do.
#[derive(Debug)]
pub enum StoreMsg {
    /// `rppg/ctrl/session` start: a new session folder, with the current config.
    Start {
        session: String,
        condition: Option<String>,
        config: Value,
        t_ms: i64,
    },
    Condition {
        condition: String,
        t_ms: i64,
    },
    Mark {
        text: String,
        t_ms: i64,
    },
    Stop {
        t_ms: i64,
    },
    Frame(Arc<Received>),
    RefPpg(Value),
    RefHr(Value),
    /// A line from the finger sensor's serial port, as it was read.
    RefSerial {
        arrival_ns: i64,
        line: Vec<u8>,
    },
    HubStats(Value),
    PhoneHealth(Value),
    /// `rppg/phone/hr`: the phone's own heart rate (written only while a session is open).
    PhoneHr(Value),
    Hr(Value),
    /// `study.json` for the open session (written whole each time).
    StudyJson(Value),
    /// Flush files to disk (sent every second).
    Flush,
}

/// A session name is used as a folder name, so only letters, digits, `_` and `-` are allowed.
pub fn valid_session_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

struct Open {
    id: String,
    frames_bin: Option<BufWriter<File>>,
    frames_meta: BufWriter<File>,
    ref_ppg: BufWriter<File>,
    ref_hr: BufWriter<File>,
    /// Created with the first line.
    ref_serial: Option<BufWriter<File>>,
    events: BufWriter<File>,
    hub_stats: BufWriter<File>,
    phone_health: BufWriter<File>,
    phone_hr: BufWriter<File>,
    frames: u64,
}

pub struct Store {
    root: PathBuf,
    db: Connection,
    open: Option<Open>,
}

const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS sessions (
    id TEXT PRIMARY KEY,
    started_ms INTEGER NOT NULL,
    stopped_ms INTEGER,
    master INTEGER NOT NULL,
    frames INTEGER NOT NULL DEFAULT 0,
    config TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS events (
    session TEXT NOT NULL REFERENCES sessions(id),
    t_ms INTEGER NOT NULL,
    kind TEXT NOT NULL,
    text TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS hr_results (
    session TEXT,
    t_ms INTEGER NOT NULL,
    bpm REAL,
    quality TEXT NOT NULL,
    snr_db REAL,
    win_s REAL,
    level INTEGER,
    algo TEXT
);
";

impl Store {
    pub fn open(root: &Path) -> Result<Self> {
        fs::create_dir_all(root.join("sessions"))
            .with_context(|| format!("creating {}", root.display()))?;
        let db = Connection::open(root.join("rppg.sqlite"))?;
        db.execute_batch(SCHEMA)?;
        Ok(Self {
            root: root.to_path_buf(),
            db,
            open: None,
        })
    }

    pub fn session_dir(&self, id: &str) -> PathBuf {
        self.root.join("sessions").join(id)
    }

    pub fn current(&self) -> Option<&str> {
        self.open.as_ref().map(|o| o.id.as_str())
    }

    pub fn handle(&mut self, msg: StoreMsg) -> Result<()> {
        match msg {
            StoreMsg::Start {
                session,
                condition,
                config,
                t_ms,
            } => self.start(&session, condition, &config, t_ms),
            StoreMsg::Condition { condition, t_ms } => self.event(t_ms, "condition", &condition),
            StoreMsg::Mark { text, t_ms } => self.event(t_ms, "mark", &text),
            StoreMsg::Stop { t_ms } => self.stop(t_ms),
            StoreMsg::Frame(r) => self.frame(&r),
            StoreMsg::RefPpg(v) => self.ref_ppg(&v),
            StoreMsg::RefHr(v) => self.with_open(|o| {
                writeln!(o.ref_hr, "{},{}", num(&v["t"]), num(&v["bpm"]))?;
                Ok(())
            }),
            StoreMsg::RefSerial { arrival_ns, line } => self.ref_serial(arrival_ns, &line),
            StoreMsg::HubStats(v) => {
                self.with_open(|o| write_stats_row(&mut o.hub_stats, &v, HUB_STATS))
            }
            StoreMsg::PhoneHealth(v) => {
                self.with_open(|o| write_stats_row(&mut o.phone_health, &v, PHONE_HEALTH))
            }
            StoreMsg::PhoneHr(v) => self.with_open(|o| write_phone_hr_row(&mut o.phone_hr, &v)),
            StoreMsg::Hr(v) => self.hr(&v),
            StoreMsg::StudyJson(v) => match self.open.as_ref() {
                Some(o) => {
                    let path = self.session_dir(&o.id).join("study.json");
                    fs::write(path, serde_json::to_string_pretty(&v)? + "\n")?;
                    Ok(())
                }
                None => Ok(()),
            },
            StoreMsg::Flush => self.flush(),
        }
    }

    fn start(
        &mut self,
        id: &str,
        condition: Option<String>,
        config: &Value,
        t_ms: i64,
    ) -> Result<()> {
        if !valid_session_name(id) {
            bail!("session name {id:?}: use letters, digits, _ and - only");
        }
        let dir = self.session_dir(id);
        if dir.exists() {
            // Checked before stopping anything, so a typo cannot end the running session.
            bail!("session {id} already exists; pick a new name");
        }
        if self.open.is_some() {
            self.stop(t_ms)?;
        }
        fs::create_dir_all(&dir)?;
        // No config yet means record: a lost master cannot be redone, disk space can.
        let master = config["master"].as_bool().unwrap_or(true);
        fs::write(
            dir.join("config.json"),
            serde_json::to_string_pretty(config)? + "\n",
        )?;
        let csv = |name: &str, header: &str| -> Result<BufWriter<File>> {
            let mut w = BufWriter::new(File::create(dir.join(name))?);
            writeln!(w, "{header}")?;
            Ok(w)
        };
        self.open = Some(Open {
            id: id.to_string(),
            frames_bin: if master {
                Some(BufWriter::with_capacity(
                    1 << 20,
                    File::create(dir.join("frames.bin"))?,
                ))
            } else {
                None
            },
            frames_meta: csv("frames_meta.csv", FRAMES_META)?,
            ref_ppg: csv("ref_ppg.csv", "t_ms,red,ir,t_first_ms,i")?,
            ref_hr: csv("ref_hr.csv", "t_ms,bpm")?,
            ref_serial: None,
            events: csv("events.csv", "t_ms,kind,text")?,
            hub_stats: csv("hub_stats.csv", &HUB_STATS.join(","))?,
            phone_health: csv("phone_health.csv", &PHONE_HEALTH.join(","))?,
            phone_hr: csv("phone_hr.csv", &PHONE_HR.join(","))?,
            frames: 0,
        });
        self.db.execute(
            "INSERT INTO sessions (id, started_ms, master, config) VALUES (?1, ?2, ?3, ?4)",
            params![id, t_ms, master, config.to_string()],
        )?;
        self.event(t_ms, "start", id)?;
        if let Some(c) = condition {
            self.event(t_ms, "condition", &c)?;
        }
        Ok(())
    }

    fn stop(&mut self, t_ms: i64) -> Result<()> {
        if self.open.is_none() {
            return Ok(());
        }
        self.event(t_ms, "stop", "")?;
        self.flush()?;
        let o = self.open.take().unwrap();
        self.db.execute(
            "UPDATE sessions SET stopped_ms = ?1, frames = ?2 WHERE id = ?3",
            params![t_ms, o.frames as i64, o.id],
        )?;
        Ok(())
    }

    fn event(&mut self, t_ms: i64, kind: &str, text: &str) -> Result<()> {
        let Some(o) = self.open.as_mut() else {
            return Ok(());
        };
        writeln!(o.events, "{t_ms},{kind},{}", csv_text(text))?;
        self.db.execute(
            "INSERT INTO events (session, t_ms, kind, text) VALUES (?1, ?2, ?3, ?4)",
            params![o.id, t_ms, kind, text],
        )?;
        Ok(())
    }

    fn frame(&mut self, r: &Received) -> Result<()> {
        let Some(o) = self.open.as_mut() else {
            return Ok(());
        };
        let f = &r.frame;
        let t0_hub = r.offset_ns.map(|off| f.t0_capture_ns + off);
        writeln!(
            o.frames_meta,
            "{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}",
            f.seq,
            f.level,
            f.t0_capture_ns,
            t0_hub.map_or(String::new(), |t| t.to_string()),
            f.t1_points_ns,
            f.t2_send_ns,
            r.t3_recv_ns,
            r.offset_ns.map_or(String::new(), |t| t.to_string()),
            r.raw.len(),
            u8::from(f.face()),
            u8::from(f.locked()),
            f.points.len(),
            f.jpeg_quality,
            f.width,
            f.height,
            f.payload.len(),
        )?;
        if let Some(bin) = o.frames_bin.as_mut() {
            bin.write_all(&(r.raw.len() as u32).to_le_bytes())?;
            bin.write_all(&r.raw)?;
        }
        o.frames += 1;
        Ok(())
    }

    fn ref_ppg(&mut self, v: &Value) -> Result<()> {
        self.with_open(|o| {
            let t_first = v["t_first"].as_f64().context("ref ppg without t_first")?;
            let fs = v["fs"].as_f64().filter(|f| *f > 0.0).unwrap_or(100.0);
            let red = v["red"].as_array().context("ref ppg without red")?;
            let ir = v["ir"].as_array().context("ref ppg without ir")?;
            for (i, (r, x)) in red.iter().zip(ir).enumerate() {
                let t = t_first + i as f64 * 1000.0 / fs;
                writeln!(
                    o.ref_ppg,
                    "{t:.1},{},{},{},{i}",
                    num(r),
                    num(x),
                    num(&v["t_first"])
                )?;
            }
            Ok(())
        })
    }

    fn ref_serial(&mut self, arrival_ns: i64, line: &[u8]) -> Result<()> {
        let Some(o) = self.open.as_mut() else {
            return Ok(());
        };
        if o.ref_serial.is_none() {
            let path = self
                .root
                .join("sessions")
                .join(&o.id)
                .join("ref_serial.log");
            o.ref_serial = Some(BufWriter::new(File::create(path)?));
        }
        if let Some(w) = o.ref_serial.as_mut() {
            let us = arrival_ns / 1000;
            write!(w, "{}.{:03} ", us / 1000, us % 1000)?;
            w.write_all(line)?;
            w.write_all(b"\n")?;
        }
        Ok(())
    }

    fn hr(&mut self, v: &Value) -> Result<()> {
        self.db.execute(
            "INSERT INTO hr_results (session, t_ms, bpm, quality, snr_db, win_s, level, algo)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                self.current(),
                v["t"].as_i64().unwrap_or(0),
                v["bpm"].as_f64(),
                v["quality"].as_str().unwrap_or("weak"),
                v["snr_db"].as_f64(),
                v["win_s"].as_f64(),
                v["level"].as_i64(),
                v["algo"].as_str(),
            ],
        )?;
        Ok(())
    }

    fn with_open(&mut self, f: impl FnOnce(&mut Open) -> Result<()>) -> Result<()> {
        match self.open.as_mut() {
            Some(o) => f(o),
            None => Ok(()),
        }
    }

    pub fn flush(&mut self) -> Result<()> {
        if let Some(o) = self.open.as_mut() {
            if let Some(b) = o.frames_bin.as_mut() {
                b.flush()?;
            }
            for w in [
                &mut o.frames_meta,
                &mut o.ref_ppg,
                &mut o.ref_hr,
                &mut o.events,
                &mut o.hub_stats,
                &mut o.phone_health,
                &mut o.phone_hr,
            ] {
                w.flush()?;
            }
            if let Some(w) = o.ref_serial.as_mut() {
                w.flush()?;
            }
        }
        Ok(())
    }
}

pub const FRAMES_META: &str = "seq,level,t0_phone_ns,t0_hub_ns,t1_points_ns,t2_send_ns,t3_recv_ns,offset_ns,bytes,face,locked,n_points,jpeg_quality,width,height,payload_bytes";
const HUB_STATS: &[&str] = &[
    "t",
    "fps_in",
    "frames",
    "gaps",
    "late",
    "parse_errors",
    "bytes_per_s",
    "delay_ms_p50",
    "delay_ms_p95",
    "cpu_pct",
    "rss_mb",
    "clock_offset_ms",
    "rtt_ms",
    "phone_connected",
];
const PHONE_HEALTH: &[&str] = &[
    "t",
    "temp_c",
    "battery_pct",
    "charging",
    "fps",
    "detect_ms",
    "encode_ms",
    "dropped",
    "clock_offset_ms",
    "rtt_ms",
    "level",
    "locked",
    "phone_hr",
    "current_ua",
    "device",
    "soc",
];
const PHONE_HR: &[&str] = &[
    "t_ms", "bpm", "quality", "snr_db", "algo", "cpu_ms", "means_ms", "raw",
];

fn write_stats_row(w: &mut BufWriter<File>, v: &Value, cols: &[&str]) -> Result<()> {
    let row: Vec<String> = cols.iter().map(|c| num(&v[*c])).collect();
    writeln!(w, "{}", row.join(","))?;
    Ok(())
}

/// One `rppg/phone/hr` message as a row of phone_hr.csv; the whole JSON goes in the last column.
fn write_phone_hr_row(w: &mut BufWriter<File>, v: &Value) -> Result<()> {
    let mut row: Vec<String> = [
        &v["t"],
        &v["bpm"],
        &v["quality"],
        &v["snr_db"],
        &v["algo"],
        &v["cpu_ms"],
        &v["means_ms"],
    ]
    .iter()
    .map(|c| num(c))
    .collect();
    row.push(csv_text(&v.to_string()));
    writeln!(w, "{}", row.join(","))?;
    Ok(())
}

/// A JSON value as one CSV cell: numbers and booleans as they are, null as empty.
fn num(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => csv_text(s),
        other => other.to_string(),
    }
}

fn csv_text(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// Runs the store on its own thread. Returns the sender; errors are logged, never fatal.
/// Frames and session starts are passed on to `live` in the order they are stored, so the live
/// heart rate and a replay of the session see the same frames.
pub fn spawn(
    root: PathBuf,
    app: Arc<crate::App>,
    live: Option<std_mpsc::Sender<crate::live::LiveMsg>>,
) -> Result<std_mpsc::Sender<StoreMsg>> {
    let mut store = Store::open(&root)?;
    let (tx, rx) = std_mpsc::channel::<StoreMsg>();
    let log_app = app.clone();
    std::thread::Builder::new()
        .name("store".into())
        .spawn(move || {
            for msg in rx {
                let to_live = match &msg {
                    StoreMsg::Frame(r) => Some(crate::live::LiveMsg::Frame(r.clone())),
                    _ => None,
                };
                let started = matches!(msg, StoreMsg::Start { .. });
                let what = match &msg {
                    StoreMsg::Start { session, .. } => Some(format!("session {session} started")),
                    StoreMsg::Stop { .. } => {
                        store.current().map(|s| format!("session {s} stopped"))
                    }
                    _ => None,
                };
                let settings = match &msg {
                    StoreMsg::Start { config, .. } => {
                        Some(crate::signal::Options::from_config(config))
                    }
                    _ => None,
                };
                let was_open = store.current().is_some();
                let result = store.handle(msg);
                let accepted = result.is_ok();
                *log_app.session.lock().unwrap() = store.current().map(str::to_string);
                match result {
                    Ok(()) => {
                        if let Some(w) = what {
                            log_app.log(crate::Level::Info, w);
                        }
                    }
                    Err(e) => log_app.log(crate::Level::Error, format!("store: {e:#}")),
                }
                if let Some(l) = &live {
                    if started && store.current().is_some() {
                        let fixed = settings.filter(|_| accepted);
                        let _ = l.send(crate::live::LiveMsg::Reset(fixed));
                    } else if was_open && store.current().is_none() {
                        let _ = l.send(crate::live::LiveMsg::End);
                    }
                    if let Some(m) = to_live {
                        let _ = l.send(m);
                    }
                }
            }
        })?;

    // Frames from the receiver and stats from the ticker, forwarded to the store thread.
    let frames_tx = tx.clone();
    let mut frames = app.frames.subscribe();
    let lag_app = app.clone();
    tokio::spawn(async move {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match frames.recv().await {
                Ok(r) => {
                    if frames_tx.send(StoreMsg::Frame(r)).is_err() {
                        return;
                    }
                }
                Err(RecvError::Lagged(n)) => lag_app.log(
                    crate::Level::Error,
                    format!("store fell behind: {n} frames not saved"),
                ),
                Err(RecvError::Closed) => return,
            }
        }
    });
    let hr_tx = tx.clone();
    let mut hr = app.hr.subscribe();
    tokio::spawn(async move {
        use tokio::sync::broadcast::error::RecvError;
        loop {
            match hr.recv().await {
                // Only real estimates go into hr_results; waiting seconds have no bpm.
                Ok(v) if v.get("regions").is_some() => {
                    if hr_tx.send(StoreMsg::Hr(v)).is_err() {
                        return;
                    }
                }
                Ok(_) | Err(RecvError::Lagged(_)) => {}
                Err(RecvError::Closed) => return,
            }
        }
    });
    let stats_tx = tx.clone();
    let mut stats = app.stats.subscribe();
    tokio::spawn(async move {
        while let Ok(v) = stats.recv().await {
            if stats_tx.send(StoreMsg::HubStats(v)).is_err()
                || stats_tx.send(StoreMsg::Flush).is_err()
            {
                return;
            }
        }
    });
    Ok(tx)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto;
    use serde_json::json;

    fn temp_root(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("rppg-store-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        p
    }

    fn received(seq: u32) -> Arc<Received> {
        let raw = fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../test-vectors/l1.bin"
        ))
        .unwrap();
        let mut frame = proto::parse(&raw).unwrap();
        frame.seq = seq;
        let raw = proto::pack(&frame);
        Arc::new(Received {
            frame,
            raw,
            t3_recv_ns: 5,
            offset_ns: Some(-3),
        })
    }

    #[test]
    fn session_writes_every_file() {
        let root = temp_root("full");
        let mut s = Store::open(&root).unwrap();
        let cfg = json!({"level": 1, "master": true});
        s.handle(StoreMsg::Frame(received(99))).unwrap(); // before a session: ignored
        s.handle(StoreMsg::Start {
            session: "20261221_T01".into(),
            condition: Some("still_lit".into()),
            config: cfg,
            t_ms: 1000,
        })
        .unwrap();
        for seq in 0..3 {
            s.handle(StoreMsg::Frame(received(seq))).unwrap();
        }
        let red: Vec<i64> = (0..25).collect();
        s.handle(StoreMsg::RefPpg(
            json!({"t_first": 2000, "fs": 100, "red": red, "ir": red}),
        ))
        .unwrap();
        s.handle(StoreMsg::RefHr(json!({"t": 2100, "bpm": 71})))
            .unwrap();
        s.handle(StoreMsg::Condition {
            condition: "still_dim".into(),
            t_ms: 3000,
        })
        .unwrap();
        s.handle(StoreMsg::Mark {
            text: "tap, left hand".into(),
            t_ms: 3500,
        })
        .unwrap();
        s.handle(StoreMsg::HubStats(
            json!({"t": 4000, "fps_in": 30, "delay_ms_p50": null}),
        ))
        .unwrap();
        s.handle(StoreMsg::Hr(
            json!({"t": 4100, "bpm": 72.5, "quality": "good", "snr_db": 4.0}),
        ))
        .unwrap();
        s.handle(StoreMsg::PhoneHr(
            json!({"t": 4100, "bpm": 71.9, "quality": "fair",
            "snr_db": 1.5, "algo": "pos", "cpu_ms": 12.5, "means_ms": 2.1}),
        ))
        .unwrap();
        s.handle(StoreMsg::PhoneHealth(
            json!({"t": 4200, "fps": 30, "current_ua": -500000,
            "device": "SM-S911U", "soc": "SM8550", "android": 34}),
        ))
        .unwrap();
        s.handle(StoreMsg::Stop { t_ms: 5000 }).unwrap();
        // After the stop nothing is written.
        s.handle(StoreMsg::PhoneHr(json!({"t": 6000, "bpm": 60.0})))
            .unwrap();

        let dir = root.join("sessions/20261221_T01");
        let bin = fs::read(dir.join("frames.bin")).unwrap();
        let one = received(0).raw.len();
        assert_eq!(bin.len(), 3 * (4 + one));
        assert_eq!(
            u32::from_le_bytes(bin[..4].try_into().unwrap()) as usize,
            one
        );
        assert_eq!(proto::parse(&bin[4..4 + one]).unwrap().seq, 0);

        let meta = fs::read_to_string(dir.join("frames_meta.csv")).unwrap();
        let lines: Vec<&str> = meta.lines().collect();
        assert_eq!(lines.len(), 4);
        let cells: Vec<&str> = lines[1].split(',').collect();
        let t0: i64 = cells[2].parse().unwrap();
        assert_eq!(
            cells[3].parse::<i64>().unwrap(),
            t0 - 3,
            "t0 on the hub clock"
        );

        let ppg = fs::read_to_string(dir.join("ref_ppg.csv")).unwrap();
        assert_eq!(ppg.lines().count(), 26);
        assert!(ppg.lines().nth(25).unwrap().starts_with("2240.0,24,24"));
        let events = fs::read_to_string(dir.join("events.csv")).unwrap();
        assert_eq!(
            events,
            "t_ms,kind,text\n1000,start,20261221_T01\n1000,condition,still_lit\n3000,condition,still_dim\n3500,mark,\"tap, left hand\"\n5000,stop,\n"
        );
        assert!(
            fs::read_to_string(dir.join("hub_stats.csv"))
                .unwrap()
                .lines()
                .nth(1)
                .unwrap()
                .starts_with("4000,30,,")
        );

        let phr = fs::read_to_string(dir.join("phone_hr.csv")).unwrap();
        let rows: Vec<&str> = phr.lines().collect();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], "t_ms,bpm,quality,snr_db,algo,cpu_ms,means_ms,raw");
        assert!(rows[1].starts_with("4100,71.9,fair,1.5,pos,12.5,2.1,\"{"));

        let health = fs::read_to_string(dir.join("phone_health.csv")).unwrap();
        let hl: Vec<&str> = health.lines().collect();
        assert!(hl[0].ends_with(",current_ua,device,soc"));
        assert!(hl[1].starts_with("4200,,,,30,"));
        assert!(hl[1].ends_with(",-500000,SM-S911U,SM8550"));

        let (frames, stopped): (i64, i64) =
            s.db.query_row(
                "SELECT frames, stopped_ms FROM sessions WHERE id = '20261221_T01'",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .unwrap();
        assert_eq!((frames, stopped), (3, 5000));
        let n: i64 =
            s.db.query_row(
                "SELECT COUNT(*) FROM hr_results WHERE session = '20261221_T01'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
        drop(s);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn non_master_session_keeps_no_frames_and_names_are_checked() {
        let root = temp_root("plain");
        let mut s = Store::open(&root).unwrap();
        assert!(
            s.handle(StoreMsg::Start {
                session: "../evil".into(),
                condition: None,
                config: json!({}),
                t_ms: 0
            })
            .is_err()
        );
        s.handle(StoreMsg::Start {
            session: "A1".into(),
            condition: None,
            config: json!({"master": false}),
            t_ms: 0,
        })
        .unwrap();
        s.handle(StoreMsg::Frame(received(0))).unwrap();
        // A second start closes the first session.
        s.handle(StoreMsg::Start {
            session: "A2".into(),
            condition: None,
            config: json!({}),
            t_ms: 10,
        })
        .unwrap();
        assert!(!root.join("sessions/A1/frames.bin").exists());
        assert_eq!(
            fs::read_to_string(root.join("sessions/A1/frames_meta.csv"))
                .unwrap()
                .lines()
                .count(),
            2
        );
        assert!(
            s.handle(StoreMsg::Start {
                session: "A1".into(),
                condition: None,
                config: json!({}),
                t_ms: 20
            })
            .is_err()
        );
        assert_eq!(s.current(), Some("A2"));
        drop(s);
        fs::remove_dir_all(root).unwrap();
    }

    /// The live chain is told what a session records with, and when it ends; config.json
    /// shows the same settings.
    #[tokio::test]
    async fn live_gets_the_settings_a_session_started_with() {
        use crate::live::LiveMsg;
        let root = temp_root("checks");
        let (live, got) = std_mpsc::channel();
        let store = spawn(root.clone(), crate::App::new(4), Some(live)).unwrap();
        let start = |config: Value| StoreMsg::Start {
            session: "S1".into(),
            condition: None,
            config,
            t_ms: 1,
        };
        let next = || got.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        store.send(start(json!({"track": true}))).unwrap();
        match next() {
            LiveMsg::Reset(Some(o)) => assert_eq!((o.track, o.agree), (true, false)),
            _ => panic!("expected the start"),
        }
        // A refused start (the name exists) does not change them.
        store.send(start(json!({"agree": true}))).unwrap();
        assert!(matches!(next(), LiveMsg::Reset(None)));
        store.send(StoreMsg::Stop { t_ms: 2 }).unwrap();
        assert!(matches!(next(), LiveMsg::End));
        let config = fs::read_to_string(root.join("sessions/S1/config.json")).unwrap();
        assert!(config.contains("\"track\": true") && !config.contains("agree"));
        // The store thread still has the database open, which Windows will not delete.
        let _ = fs::remove_dir_all(root);
    }
}

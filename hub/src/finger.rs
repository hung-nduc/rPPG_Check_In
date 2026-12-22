//! The finger sensor on USB serial (`--finger-port`; docs/ESP32-PLAN.md): the reference the
//! camera heart rate is compared with. Reads the ESP32's lines, puts the samples on the hub
//! clock, sends them to the store (not through the broker) and computes the heart rate once a
//! second. Holes stay holes: nothing is filled in.

pub mod clock;
pub mod hr;
pub mod line;

use std::collections::VecDeque;
use std::io::{self, Read};
use std::sync::Arc;
use std::sync::mpsc as std_mpsc;
use std::time::Duration;

use serde_json::json;

use crate::store::StoreMsg;
use crate::{App, Level, now_ns};
use clock::Clock;
use line::{Batch, Line, LineBuffer};

pub const PPG_TOPIC: &str = "rppg/ref/ppg";
pub const HR_TOPIC: &str = "rppg/ref/hr";
/// Retained: `online` while a valid line came in the last 3 s.
pub const STATUS_TOPIC: &str = "rppg/esp32/status";

const BAUD: u32 = 115_200;
/// The port is given up after this long without a byte, and the sensor counts as offline
/// after this long without a valid line.
const SILENT_NS: i64 = 3_000_000_000;
const RETRY: Duration = Duration::from_secs(2);
const SECOND_NS: i64 = 1_000_000_000;

/// What has been made of the lines so far. It outlives the port being reopened.
pub struct Feed {
    app: Arc<App>,
    store: std_mpsc::Sender<StoreMsg>,
    clock: Clock,
    /// The last [`hr::WIN_S`] of the segment: (sample number, infrared count).
    window: VecDeque<(u64, u32)>,
    valid_at_ns: Option<i64>,
    next_hr_ns: i64,
    /// The ESP32's count of lost samples in the last line of this segment.
    lost: Option<u64>,
    /// Lines dropped since the hub started.
    pub damaged: u64,
    /// The trouble has been logged; not again until the sensor is back.
    port_told: bool,
    error_told: bool,
}

impl Feed {
    pub fn new(app: Arc<App>, store: std_mpsc::Sender<StoreMsg>) -> Self {
        *app.finger_status.lock().unwrap() = Some("offline");
        Self {
            app,
            store,
            clock: Clock::default(),
            window: VecDeque::new(),
            valid_at_ns: None,
            next_hr_ns: 0,
            lost: None,
            damaged: 0,
            port_told: false,
            error_told: false,
        }
    }

    /// One line (None: too long to keep) whose newline was read at `arrival_ns`.
    pub fn line(&mut self, raw: Option<&[u8]>, arrival_ns: i64) {
        let Some(raw) = raw else {
            self.damaged += 1;
            return;
        };
        let _ = self.store.send(StoreMsg::RefSerial {
            arrival_ns,
            line: raw.to_vec(),
        });
        match line::parse(raw) {
            Line::Damaged => self.damaged += 1,
            Line::Text(text) => {
                if text.starts_with("# error") {
                    if !self.error_told {
                        self.app
                            .log(Level::Warn, format!("finger sensor says: {text}"));
                        self.error_told = true;
                    }
                    self.restart("the firmware reported an error", arrival_ns);
                }
            }
            // The newline is not in `raw`.
            Line::Samples(batch) => self.samples(batch, raw.len() + 1, arrival_ns),
        }
    }

    fn samples(&mut self, b: Batch, bytes: usize, arrival_ns: i64) {
        if let Some(why) = self.clock.add(b.first, b.t_us, bytes, arrival_ns) {
            self.new_segment(why, arrival_ns);
        }
        if let Some(before) = self.lost.filter(|&n| b.lost > n) {
            let text = format!("finger sensor lost {} samples", b.lost - before);
            self.mark(text, arrival_ns);
        }
        self.lost = Some(b.lost);
        self.valid_at_ns = Some(arrival_ns);
        self.set_status(arrival_ns);

        let fs = 1e6 / self.clock.period_us();
        for (n, &ir) in (b.first..).zip(&b.ir) {
            self.window.push_back((n, ir));
        }
        let newest = b.first + b.ir.len() as u64 - 1;
        let span = (hr::WIN_S * fs) as u64;
        while self.window.front().is_some_and(|s| s.0 + span <= newest) {
            self.window.pop_front();
        }

        let payload = json!({
            "t_first": self.clock.sample_ns(b.first) as f64 / 1e6,
            "fs": fs,
            "red": b.red,
            "ir": b.ir,
        });
        self.publish(PPG_TOPIC, payload.to_string());
        let _ = self.store.send(StoreMsg::RefPpg(payload));
    }

    /// Drops the segment, if there is one.
    pub fn restart(&mut self, why: &str, now_ns: i64) {
        if !self.clock.is_empty() {
            self.clock.reset();
            self.new_segment(why, now_ns);
        }
    }

    /// The clock has started again: so does everything that depends on it.
    fn new_segment(&mut self, why: &str, now_ns: i64) {
        self.window.clear();
        self.lost = None;
        let text = format!("finger sensor: new segment, {why}");
        self.app.log(
            Level::Warn,
            format!("{text} ({} damaged lines so far)", self.damaged),
        );
        self.mark(text, now_ns);
    }

    /// Call often: notices silence, and once a second works out the heart rate.
    pub fn tick(&mut self, now_ns: i64) {
        self.set_status(now_ns);
        if now_ns < self.next_hr_ns {
            return;
        }
        let first = self.next_hr_ns == 0;
        self.next_hr_ns = if now_ns - self.next_hr_ns < SECOND_NS {
            self.next_hr_ns + SECOND_NS
        } else {
            now_ns + SECOND_NS
        };
        if first {
            return;
        }
        let bpm = self.heart_rate().map(|b| (b * 10.0).round() / 10.0);
        let t_ms = now_ns / 1_000_000;
        if let Some(b) = bpm {
            *self.app.ref_hr.lock().unwrap() = Some((b, t_ms));
        }
        let payload = json!({"t": t_ms, "bpm": bpm});
        self.publish(HR_TOPIC, payload.to_string());
        let _ = self.store.send(StoreMsg::RefHr(payload));
    }

    fn heart_rate(&self) -> Option<f64> {
        if !self.online() {
            return None;
        }
        let first = self.window.front()?.0;
        let period_s = self.clock.period_us() / 1e6;
        let (t, ir): (Vec<f64>, Vec<f64>) = self
            .window
            .iter()
            .map(|&(n, ir)| ((n - first) as f64 * period_s, f64::from(ir)))
            .unzip();
        hr::bpm(&t, &ir)
    }

    fn online(&self) -> bool {
        *self.app.finger_status.lock().unwrap() == Some("online")
    }

    fn set_status(&mut self, now_ns: i64) {
        let online = self.valid_at_ns.is_some_and(|t| now_ns - t < SILENT_NS);
        if online == self.online() {
            return;
        }
        let status = if online { "online" } else { "offline" };
        *self.app.finger_status.lock().unwrap() = Some(status);
        self.publish(STATUS_TOPIC, status.into());
        if online {
            (self.port_told, self.error_told) = (false, false);
            self.app.log(Level::Info, "finger sensor connected");
            self.mark("finger sensor connected".into(), now_ns);
        } else {
            self.app.log(
                Level::Warn,
                format!("finger sensor lost ({} damaged lines so far)", self.damaged),
            );
            self.mark("finger sensor lost".into(), now_ns);
        }
    }

    /// An event of the open session (the store drops it when there is none).
    fn mark(&self, text: String, now_ns: i64) {
        let _ = self.store.send(StoreMsg::Mark {
            text,
            t_ms: now_ns / 1_000_000,
        });
    }

    fn publish(&self, topic: &'static str, payload: String) {
        let _ = self.app.finger_out.send((topic, payload));
    }
}

/// Reads lines from an open port until it fails or falls silent; returns why.
pub fn read_port(
    port: &mut impl Read,
    now: &mut impl FnMut() -> i64,
    feed: &mut Feed,
) -> io::Error {
    let mut lines = LineBuffer::default();
    let mut chunk = [0; 1024];
    let mut byte_at = now();
    loop {
        match port.read(&mut chunk) {
            Ok(0) => return io::Error::new(io::ErrorKind::UnexpectedEof, "the port closed"),
            Ok(n) => {
                byte_at = now();
                lines.push(&chunk[..n], |l| feed.line(l, byte_at));
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return e,
        }
        let t = now();
        feed.tick(t);
        if t - byte_at >= SILENT_NS {
            return io::Error::new(io::ErrorKind::TimedOut, "no data for 3 s");
        }
    }
}

/// 115200 baud 8N1, with DTR and RTS off: on an ESP32 board they drive reset and boot.
fn open(path: &str) -> serialport::Result<Box<dyn serialport::SerialPort>> {
    let mut port = serialport::new(path, BAUD)
        .timeout(Duration::from_millis(100))
        .open()?;
    // RTS first: with RTS on and DTR off the board is held in reset.
    port.write_request_to_send(false)?;
    port.write_data_terminal_ready(false)?;
    // What queued up before now would be stamped with the wrong arrival time.
    port.clear(serialport::ClearBuffer::Input)?;
    Ok(port)
}

/// Reads the sensor on its own thread, for as long as the hub runs; a missing device only
/// means trying again.
pub fn spawn(app: Arc<App>, store: std_mpsc::Sender<StoreMsg>, path: String) -> io::Result<()> {
    // Before the MQTT task starts: from now on the broker's rppg/ref topics are ignored.
    let mut feed = Feed::new(app, store);
    std::thread::Builder::new()
        .name("finger".into())
        .spawn(move || {
            loop {
                let error = match open(&path) {
                    Ok(mut port) => {
                        feed.restart("the port was reopened", now_ns());
                        read_port(&mut port, &mut now_ns, &mut feed)
                    }
                    Err(e) => e.into(),
                };
                if !feed.port_told {
                    feed.port_told = true;
                    feed.app.log(
                        Level::Warn,
                        format!("finger sensor on {path}: {error}; retrying every 2 s"),
                    );
                }
                let again = std::time::Instant::now() + RETRY;
                while std::time::Instant::now() < again {
                    feed.tick(now_ns());
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use line::tests::sample_line;
    use std::cell::Cell;

    const START_NS: i64 = 1_800_000_000_000_000_000;
    const RATE: f64 = 103.3;

    /// A port that hands out bytes at set times; an empty chunk is a read that timed out.
    struct FakePort<'a> {
        chunks: VecDeque<(i64, Vec<u8>)>,
        clock: &'a Cell<i64>,
    }

    impl Read for FakePort<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let Some((at, bytes)) = self.chunks.pop_front() else {
                return Ok(0);
            };
            self.clock.set(at);
            if bytes.is_empty() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            buf[..bytes.len()].copy_from_slice(&bytes);
            Ok(bytes.len())
        }
    }

    /// Line `i` of a board that started at `START_NS` with a 72 bpm finger on the sensor, and
    /// the time it is read.
    fn board_line(i: u64) -> (i64, String) {
        let ir: Vec<u32> = (25 * i..25 * i + 25)
            .map(|n| {
                let phase = (n as f64 / RATE * 72.0 / 60.0).fract();
                (50_000.0 - 300.0 * (-((phase - 0.2) / 0.08).powi(2)).exp()) as u32
            })
            .collect();
        let t_us = ((25 * i + 24) as f64 / RATE * 1e6) as u64;
        let text = sample_line(25 * i, t_us, 0, &ir) + "\n";
        let arrival = START_NS + t_us as i64 * 1000 + (text.len() as f64 * clock::BYTE_NS) as i64;
        (arrival + 5_000_000, text)
    }

    fn run(chunks: Vec<(i64, Vec<u8>)>, feed: &mut Feed) -> io::Error {
        let clock = Cell::new(chunks[0].0);
        let mut port = FakePort {
            chunks: chunks.into(),
            clock: &clock,
        };
        read_port(&mut port, &mut || clock.get(), feed)
    }

    fn start(name: &str) -> (std::path::PathBuf, Store) {
        let root = std::env::temp_dir().join(format!("rppg-finger-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let mut store = Store::open(&root).unwrap();
        store
            .handle(StoreMsg::Start {
                session: "F1".into(),
                condition: None,
                config: json!({}),
                t_ms: START_NS / 1_000_000,
            })
            .unwrap();
        (root, store)
    }

    #[test]
    fn a_byte_stream_ends_up_in_the_session_once() {
        let (root, mut store) = start("stream");
        let app = App::new(8);
        let (tx, rx) = std_mpsc::channel();
        let mut out = app.finger_out.subscribe();
        let mut feed = Feed::new(app.clone(), tx.clone());

        // Boot messages, garbage that is too long, a start line, then 25 s of samples with one
        // damaged line, each line cut into two reads.
        let mut chunks = vec![(
            START_NS,
            b"rst:0x1 (POWERON_RESET)\r\n# finger-sensor 0.1.0\n".to_vec(),
        )];
        chunks.push((START_NS, vec![0xAA; 1000]));
        chunks.push((START_NS, b"\n# part_id=0x15 rev_id=0x03\n".to_vec()));
        let lines = 103u64;
        for i in 0..lines {
            let (at, mut text) = board_line(i);
            if i == 50 {
                text = text.replacen(':', ";", 1);
            }
            let (a, b) = text.as_bytes().split_at(100);
            chunks.push((at - 20_000_000, a.to_vec()));
            chunks.push((at, b.to_vec()));
        }
        let end = chunks.last().unwrap().0;
        assert_eq!(run(chunks, &mut feed).kind(), io::ErrorKind::UnexpectedEof);
        assert_eq!(feed.damaged, 3, "boot text, garbage, the damaged line");

        for msg in rx.try_iter() {
            store.handle(msg).unwrap();
        }
        // What the hub published comes back from the broker and is not used a second time.
        let ref_before = *app.ref_hr.lock().unwrap();
        let mut published = vec![];
        while let Ok((topic, payload)) = out.try_recv() {
            crate::mqtt::on_message(&app, Some(&tx), topic, payload.as_bytes());
            published.push((topic, payload));
        }
        assert!(rx.try_recv().is_err(), "stored twice");
        assert_eq!(*app.ref_hr.lock().unwrap(), ref_before);
        store.flush().unwrap();

        let dir = root.join("sessions/F1");
        let read = |name: &str| std::fs::read_to_string(dir.join(name));
        let ppg = read("ref_ppg.csv").unwrap();
        assert_eq!(ppg.lines().count(), 1 + 25 * (lines as usize - 1));
        // The first sample of the last line, against the truth: 5 ms of delay, less half a
        // period (these stamps are exact).
        let cells: Vec<&str> = ppg.lines().rev().nth(24).unwrap().split(',').collect();
        let truth = START_NS as f64 / 1e6 + (25 * (lines - 1)) as f64 / RATE * 1000.0;
        let t: f64 = cells[0].parse().unwrap();
        assert!((t - truth - 0.16).abs() < 1.0, "{}", t - truth);

        let log = std::fs::read(dir.join("ref_serial.log")).unwrap();
        let log = String::from_utf8_lossy(&log);
        assert_eq!(log.lines().count(), 3 + lines as usize);
        assert_eq!(
            log.lines().next().unwrap(),
            "1800000000000.000 rst:0x1 (POWERON_RESET)"
        );
        assert!(log.lines().last().unwrap().contains(" P,102,2550,"));

        let hr = read("ref_hr.csv").unwrap();
        let values: Vec<f64> = hr
            .lines()
            .skip(1)
            .filter_map(|l| l.split_once(',')?.1.parse().ok())
            .collect();
        assert!(values.len() >= 10, "{hr}");
        assert!(values.iter().all(|b| (b - 72.0).abs() < 1.0), "{values:?}");
        assert!(
            hr.lines().nth(5).unwrap().ends_with(','),
            "null until 12 s are there"
        );
        let (bpm, at) = app.ref_hr.lock().unwrap().unwrap();
        assert!((bpm - 72.0).abs() < 1.0 && at > end / 1_000_000 - 1100);

        let events = read("events.csv").unwrap();
        assert!(events.contains("finger sensor connected"), "{events}");
        assert!(!events.contains("new segment"), "{events}");
        assert!(published.contains(&(STATUS_TOPIC, "online".into())));
        assert_eq!(published.iter().filter(|p| p.0 == PPG_TOPIC).count(), 102);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn silence_goes_offline_and_a_restarted_board_is_a_new_segment() {
        let (root, mut store) = start("silence");
        let app = App::new(8);
        let (tx, rx) = std_mpsc::channel();
        let mut feed = Feed::new(app.clone(), tx);
        let mut chunks: Vec<(i64, Vec<u8>)> = (0..80)
            .map(|i| {
                let (at, text) = board_line(i);
                (at, text.into_bytes())
            })
            .collect();
        // Then nothing: reads time out every 100 ms.
        let last = chunks.last().unwrap().0;
        chunks.extend((1..=40).map(|k| (last + k * 100_000_000, vec![])));
        assert_eq!(run(chunks, &mut feed).kind(), io::ErrorKind::TimedOut);
        assert_eq!(*app.finger_status.lock().unwrap(), Some("offline"));
        let ref_at = app.ref_hr.lock().unwrap().unwrap().1;
        // A null does not renew the reference.
        feed.tick(last + 10 * SECOND_NS);
        assert_eq!(app.ref_hr.lock().unwrap().unwrap().1, ref_at);

        // The board comes back having restarted: its numbers begin again.
        let (_, text) = board_line(0);
        run(vec![(last + 12 * SECOND_NS, text.into_bytes())], &mut feed);
        assert_eq!(feed.window.len(), 25);

        for msg in rx.try_iter() {
            store.handle(msg).unwrap();
        }
        store.flush().unwrap();
        let events = std::fs::read_to_string(root.join("sessions/F1/events.csv")).unwrap();
        let at = |what: &str| events.find(what).unwrap_or_else(|| panic!("{events}"));
        assert!(at("finger sensor lost") < at("new segment, sample number went backwards"));
        assert_eq!(events.matches("finger sensor connected").count(), 2);
        drop(store);
        std::fs::remove_dir_all(root).unwrap();
    }
}

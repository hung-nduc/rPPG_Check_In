//! Live heart rate: the signal chain run on frames as they arrive, one `rppg/hub/hr` a second.
//!
//! Matches a replay of the same session exactly: frames come from the store thread in the order
//! they are written to frames.bin, the buffer restarts at a session start, and a window is only
//! computed once DELAY more grid samples exist, so later frames can no longer change it (a gap
//! closes within MAX_GAP_S, POS and CHROM change at most the last POS_LEN samples, and the
//! band-pass is causal).

use std::sync::Arc;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::regions::{self, region_sizes};
use crate::signal::{self, Algo, FS, POS_LEN, RegionMeans, STEP, Spectra, WIN};
use crate::{App, Level, Received};

/// Grid samples a window must wait for before it is final: POS_LEN + MAX_GAP_S * FS + 1.
pub const DELAY: usize = POS_LEN + 15 + 1;
/// Without a session, the kiosk buffer restarts after this long, so the work per second stays small.
pub const KIOSK_MAX_S: f64 = 300.0;

pub enum LiveMsg {
    Frame(Arc<Received>),
    /// A session started: estimates restart from its first frame, as a replay would.
    Reset,
}

/// Capture time on the hub clock, as frames_meta.csv and the Python reference use it.
pub fn hub_time(r: &Received) -> i64 {
    r.frame.t0_capture_ns + r.offset_ns.unwrap_or(0)
}

pub struct Live {
    names: Vec<String>,
    sizes: Vec<usize>,
    t: Vec<i64>,
    means: Vec<Vec<[f64; 3]>>,
    next_end: usize,
    spectra: Spectra,
    pub algo: Algo,
    /// Start of the current run of face frames (no gap over MAX_GAP_S), for the progress ring.
    face_since: Option<i64>,
    last_face: Option<i64>,
    pub level: u8,
}

impl Default for Live {
    fn default() -> Self {
        Self::new(Algo::Pos)
    }
}

impl Live {
    pub fn new(algo: Algo) -> Self {
        let (names, sizes): (Vec<String>, Vec<usize>) = region_sizes().into_iter().unzip();
        let n = names.len();
        Self {
            names,
            sizes,
            t: vec![],
            means: vec![vec![]; n],
            next_end: WIN,
            spectra: Spectra::new(),
            algo,
            face_since: None,
            last_face: None,
            level: 1,
        }
    }

    pub fn reset(&mut self, algo: Algo) {
        *self = Self {
            spectra: std::mem::take(&mut self.spectra),
            ..Self::new(algo)
        };
    }

    pub fn frames(&self) -> usize {
        self.t.len()
    }

    pub fn span_s(&self) -> f64 {
        match (self.t.first(), self.t.last()) {
            (Some(a), Some(b)) => (b - a) as f64 / 1e9,
            _ => 0.0,
        }
    }

    /// Adds one frame's region means (None without a face), kept in capture order.
    pub fn push(&mut self, t_ns: i64, means: Option<&[Option<[f64; 3]>]>) {
        let at = self.t.partition_point(|&x| x <= t_ns);
        self.t.insert(at, t_ns);
        for (k, col) in self.means.iter_mut().enumerate() {
            let v = means
                .and_then(|m| m.get(k).copied().flatten())
                .unwrap_or([f64::NAN; 3]);
            col.insert(at, v);
        }
        let any = means.is_some_and(|m| m.iter().any(Option::is_some));
        if any {
            let gap = self
                .last_face
                .is_none_or(|l| (t_ns - l) as f64 / 1e9 > signal::MAX_GAP_S);
            if gap {
                self.face_since = Some(t_ns);
            }
            self.last_face = Some(self.last_face.map_or(t_ns, |l| l.max(t_ns)));
        }
    }

    /// Share of a window (plus the wait) covered by the current run of face frames, 0 to 1.
    pub fn progress(&self) -> f64 {
        let (Some(since), Some(last)) = (self.face_since, self.last_face) else {
            return 0.0;
        };
        let now = *self.t.last().unwrap();
        if (now - last) as f64 / 1e9 > signal::MAX_GAP_S {
            return 0.0;
        }
        ((last - since) as f64 / 1e9 / ((WIN + DELAY) as f64 / FS)).min(1.0)
    }

    fn n_grid(&self) -> usize {
        if self.t.len() < 2 {
            return 0;
        }
        ((self.t[self.t.len() - 1] - self.t[0]) as f64 / 1e9 * FS).floor() as usize + 1
    }

    /// Windows that have become final since the last call, as `signal::run` would give them.
    pub fn due(&mut self) -> Vec<signal::Estimate> {
        let n_grid = self.n_grid();
        if self.next_end + DELAY > n_grid {
            return vec![];
        }
        let t_s: Vec<f64> = self
            .t
            .iter()
            .map(|t| (t - self.t[0]) as f64 / 1e9)
            .collect();
        let grid: Vec<f64> = (0..n_grid).map(|k| k as f64 / FS).collect();
        let pulses: Vec<Vec<f64>> = self
            .means
            .iter()
            .map(|rgb| signal::pulse_trace(&signal::resample(&t_s, rgb, &grid), self.algo))
            .collect();
        let mut out = vec![];
        while self.next_end + DELAY <= n_grid {
            let end = self.next_end;
            let window: Vec<(String, &[f64])> = self
                .names
                .iter()
                .zip(&pulses)
                .map(|(n, p)| (n.clone(), &p[end - WIN..end]))
                .collect();
            let t_end_ns = self.t[0] + (grid[end - 1] * 1e9).round() as i64;
            out.push(signal::Estimate {
                t_end_ms: t_end_ns.div_euclid(1_000_000),
                result: self.spectra.estimate(&window),
            });
            self.next_end += STEP;
        }
        out
    }

    /// The region means of one received frame (JPEG decoded for L1 and L2).
    pub fn frame_means(&self, r: &Received) -> anyhow::Result<Option<Vec<Option<[f64; 3]>>>> {
        regions::frame_means(&r.frame, &self.sizes)
    }

    pub fn region_names(&self) -> &[String] {
        &self.names
    }

    /// For a replay: the buffer as the batch chain takes it.
    pub fn buffer(&self) -> (Vec<i64>, Vec<RegionMeans>) {
        (
            self.t.clone(),
            self.names
                .iter()
                .cloned()
                .zip(self.means.iter().cloned())
                .collect(),
        )
    }
}

/// The `rppg/hub/hr` payload of one estimate. `wave` is the last 10 s of the fused pulse at
/// 15 Hz, for the kiosk; `proc_ms` the mean time per frame to decode and average.
pub fn hr_payload(e: &signal::Estimate, live: &Live, win_s: f64, proc_ms: f64) -> Value {
    let r = &e.result;
    let wave: Vec<f64> = r
        .fused
        .iter()
        .skip(r.fused.len().saturating_sub(300))
        .step_by(2)
        .map(|v| (v * 1000.0).round() / 1000.0)
        .collect();
    let weights: serde_json::Map<String, Value> = r
        .regions
        .iter()
        .zip(&r.weights)
        .map(|(n, w)| (n.clone(), json!((w * 100.0).round() / 100.0)))
        .collect();
    let region_stats: serde_json::Map<String, Value> = r
        .regions
        .iter()
        .zip(&r.region_stats)
        .zip(&r.weights)
        .map(|((n, st), w)| {
            (
                n.clone(),
                json!({
                    "bpm": (st.bpm * 10.0).round() / 10.0,
                    "snr_db": (st.snr_db * 100.0).round() / 100.0,
                    "weight": (w * 100.0).round() / 100.0,
                }),
            )
        })
        .collect();
    let spectrum_df = (signal::HIGH - signal::LOW) / (signal::SPECTRUM_LEN - 1) as f64;
    json!({
        "t": e.t_end_ms,
        "bpm": r.bpm.map(|b| (b * 10.0).round() / 10.0),
        "quality": signal::quality(r.snr_db),
        "snr_db": r.snr_db.map(|s| (s * 100.0).round() / 100.0),
        "win_s": win_s,
        "level": live.level,
        "algo": live.algo.name(),
        // 1 with a number; without one, how far the current face run is (PROTOCOL 8).
        "progress": if r.bpm.is_some() { 1.0 } else { (live.progress() * 100.0).round() / 100.0 },
        "regions": weights,
        "wave": wave,
        "proc_ms": (proc_ms * 100.0).round() / 100.0,
        "region_stats": region_stats,
        "spectrum": {
            "f0_hz": signal::LOW,
            "df_hz": (spectrum_df * 1e5).round() / 1e5,
            "power": r.spectrum.iter().map(|v| (v * 1e4).round() / 1e4).collect::<Vec<_>>(),
        },
        "peak_hz": r.peak_hz.map(|f| (f * 1e4).round() / 1e4),
        "halved": r.halved,
    })
}

/// A payload for a second with no final window yet: warming up, or no frames at all.
pub fn waiting_payload(t_ms: i64, live: &Live) -> Value {
    json!({
        "t": t_ms,
        "bpm": null,
        "quality": "weak",
        "snr_db": null,
        "win_s": WIN as f64 / FS,
        "level": live.level,
        "algo": live.algo.name(),
        "progress": (live.progress() * 100.0).round() / 100.0,
    })
}

fn config_algo(app: &App) -> Algo {
    app.config.lock().unwrap()["algo"]
        .as_str()
        .and_then(Algo::parse)
        .unwrap_or(Algo::Pos)
}

/// Runs the live chain on its own thread; payloads go out on `app.hr`.
pub fn spawn(app: Arc<App>) -> anyhow::Result<Sender<LiveMsg>> {
    let (tx, rx) = std::sync::mpsc::channel::<LiveMsg>();
    std::thread::Builder::new()
        .name("live".into())
        .spawn(move || run(app, rx))?;
    Ok(tx)
}

fn run(app: Arc<App>, rx: Receiver<LiveMsg>) {
    let mut live = Live::new(config_algo(&app));
    let mut in_session = false;
    let mut last_emit = Instant::now();
    let (mut proc_total, mut proc_n) = (0.0f64, 0u32);
    let mut decode_errors = 0u64;
    let mut emitted = 0u64;
    loop {
        let msg = rx.recv_timeout(Duration::from_secs(1));
        let idle = matches!(msg, Err(RecvTimeoutError::Timeout));
        match msg {
            Ok(LiveMsg::Reset) => {
                live.reset(config_algo(&app));
                in_session = true;
            }
            Ok(LiveMsg::Frame(r)) => {
                let algo = config_algo(&app);
                if algo != live.algo {
                    live.reset(algo);
                }
                if !in_session && live.span_s() > KIOSK_MAX_S {
                    live.reset(algo);
                }
                let started = Instant::now();
                let means = match live.frame_means(&r) {
                    Ok(m) => m,
                    Err(e) => {
                        decode_errors += 1;
                        if decode_errors.is_power_of_two() {
                            app.log(
                                Level::Warn,
                                format!("frame {}: {e:#} ({decode_errors} so far)", r.frame.seq),
                            );
                        }
                        None
                    }
                };
                proc_total += started.elapsed().as_secs_f64() * 1000.0;
                proc_n += 1;
                live.level = r.frame.level;
                live.push(hub_time(&r), means.as_deref());
                let due = live.due();
                let proc_ms = proc_total / proc_n.max(1) as f64;
                if !due.is_empty() {
                    (proc_total, proc_n) = (0.0, 0);
                    last_emit = Instant::now();
                }
                for e in &due {
                    emitted += 1;
                    if emitted % 10 == 1 {
                        tracing::info!(
                            "heart rate {} ({}, SNR {} dB), {proc_ms:.1} ms a frame to decode and average",
                            e.result.bpm.map_or("-".into(), |b| format!("{b:.1}")),
                            signal::quality(e.result.snr_db),
                            e.result.snr_db.map_or("-".into(), |s| format!("{s:.1}")),
                        );
                    }
                    let mut payload = hr_payload(e, &live, WIN as f64 / FS, proc_ms);
                    app.decorate_hr(&mut payload, crate::now_ns() / 1_000_000);
                    let _ = app.hr.send(payload);
                }
            }
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return,
        }
        if last_emit.elapsed() >= Duration::from_secs(1) {
            last_emit = Instant::now();
            let now_ms = crate::now_ns() / 1_000_000;
            let mut payload = waiting_payload(now_ms, &live);
            app.decorate_hr(&mut payload, now_ms);
            let _ = app.hr.send(payload);
        }
        // Frames stopped for a second: outside a session the kiosk starts again from nothing.
        if idle && !in_session && live.frames() > 0 {
            live.reset(config_algo(&app));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Frames fed one by one give exactly the windows of the batch chain.
    #[test]
    fn live_equals_batch() {
        let path = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/golden/synthetic/means.csv"
        );
        let text = std::fs::read_to_string(path).unwrap();
        let mut rows = text.lines();
        let header: Vec<&str> = rows.next().unwrap().split(',').collect();
        let col = |name: &str| header.iter().position(|h| *h == name).unwrap();
        let mut live = Live::new(Algo::Pos);
        let names: Vec<String> = live.region_names().to_vec();
        let mut got = vec![];
        for line in rows {
            let cells: Vec<&str> = line.split(',').collect();
            let num = |name: &str| cells[col(name)].parse::<f64>().unwrap_or(f64::NAN);
            let t: i64 = cells[col("t0_ns")].parse().unwrap();
            let means: Vec<Option<[f64; 3]>> = names
                .iter()
                .map(|n| {
                    let v = [
                        num(&format!("{n}_r")),
                        num(&format!("{n}_g")),
                        num(&format!("{n}_b")),
                    ];
                    (!v[0].is_nan()).then_some(v)
                })
                .collect();
            let face = means.iter().any(Option::is_some);
            live.push(t, face.then_some(means.as_slice()));
            got.extend(live.due());
        }
        let (t, means) = live.buffer();
        let (_, batch) = signal::run(&t, &means, Algo::Pos);
        // Live stops DELAY samples short of the end; every window it gave is identical.
        assert!(
            got.len() >= batch.len() - 3 && !got.is_empty(),
            "{} vs {}",
            got.len(),
            batch.len()
        );
        for (a, b) in got.iter().zip(&batch) {
            assert_eq!(a.t_end_ms, b.t_end_ms);
            assert_eq!(a.result.bpm, b.result.bpm);
            assert_eq!(a.result.snr_db, b.result.snr_db);
        }
    }

    #[test]
    fn payload_has_region_stats_spectrum_and_peak() {
        let mut live = Live::new(Algo::Pos);
        let names: Vec<String> = live.region_names().to_vec();
        for i in 0..900 {
            let t = i as i64 * 33_333_333;
            let ph = (i as f64 / 30.0 * 1.2 * std::f64::consts::TAU).sin();
            let m: Vec<Option<[f64; 3]>> = (0..names.len())
                .map(|_| Some([190.0 - ph, 135.0 + 2.0 * ph, 115.0 - ph]))
                .collect();
            live.push(t, Some(m.as_slice()));
        }
        let est = live.due();
        let e = est.last().expect("an estimate");
        let v = hr_payload(e, &live, 15.0, 1.0);
        assert_eq!(v["spectrum"]["power"].as_array().unwrap().len(), 100);
        let top = v["spectrum"]["power"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_f64().unwrap())
            .fold(0.0, f64::max);
        assert_eq!(top, 1.0);
        assert_eq!(v["spectrum"]["f0_hz"], 0.7);
        assert_eq!(v["region_stats"].as_object().unwrap().len(), 3);
        assert!(v["region_stats"]["forehead"]["bpm"].is_number());
        assert!((v["peak_hz"].as_f64().unwrap() - 1.2).abs() < 0.1);
        assert_eq!(v["halved"], false);
    }

    #[test]
    fn progress_counts_the_current_face_run() {
        let mut live = Live::new(Algo::Pos);
        let face = [Some([190.0, 135.0, 115.0]); 3];
        for i in 0..300 {
            let t = i as i64 * 33_333_333;
            live.push(t, (i >= 60).then_some(face.as_slice()));
        }
        let p = live.progress();
        let expected = (239.0 / 30.0) / ((WIN + DELAY) as f64 / FS);
        assert!((p - expected).abs() < 0.01, "{p} vs {expected}");
    }
}

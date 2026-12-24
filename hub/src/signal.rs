//! Signal chain: colour averages to heart rate, a step-by-step port of
//! analysis/rppg_ref/chain.py following docs/SIGNAL.md. Each step is tested against Python's
//! output in tests/golden/.

use std::sync::{Arc, LazyLock};

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use serde_json::Value;

pub const FS: f64 = 30.0;
pub const LOW: f64 = 0.7;
pub const HIGH: f64 = 4.0;
pub const MAX_GAP_S: f64 = 0.5;
pub const POS_LEN: usize = 48;
pub const CHROM_LEN: usize = 48;
pub const CHROM_STEP: usize = 24;
pub const WIN: usize = 450;
pub const STEP: usize = 30;
pub const SEG: usize = 300;
pub const NFFT: usize = 4096;
pub const HALF_SHARE: f64 = 0.3;
pub const SNR_HALF_WIDTH: f64 = 0.1;
/// Tracking: how far the heart rate is expected to move in a second, and the smallest chance of
/// any jump.
pub const TRACK_SIGMA_BPM: f64 = 2.0;
pub const TRACK_FLOOR: f64 = 1e-6;
/// Agreement check: how close the other method and the regions must be.
pub const AGREE_BPM: f64 = 8.0;

/// scipy.signal.butter(2, [0.7, 4.0], btype="bandpass", fs=30, output="sos")
pub const SOS: [[f64; 6]; 2] = [
    [
        0.07909371811698926,
        0.15818743623397852,
        0.07909371811698926,
        1.0,
        -1.0578730338698499,
        0.45331893326639167,
    ],
    [1.0, -2.0, 1.0, 1.0, -1.8104676460327398, 0.8352161615670907],
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algo {
    Pos,
    Chrom,
}

impl Algo {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "pos" => Some(Self::Pos),
            "chrom" => Some(Self::Chrom),
            _ => None,
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::Pos => "pos",
            Self::Chrom => "chrom",
        }
    }
    /// The method the agreement check compares with.
    pub fn other(self) -> Self {
        match self {
            Self::Pos => Self::Chrom,
            Self::Chrom => Self::Pos,
        }
    }
}

/// What to compute: the method and the two optional steps (docs/SIGNAL.md), off by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub algo: Algo,
    /// Follow the heart rate from one window to the next.
    pub track: bool,
    /// Mark a window weak when the other method or the regions disagree.
    pub agree: bool,
}

impl From<Algo> for Options {
    fn from(algo: Algo) -> Self {
        Self {
            algo,
            track: false,
            agree: false,
        }
    }
}

impl Options {
    /// From `rppg/ctrl/config`: an unknown `algo` is POS, `track` and `agree` count only as `true`.
    pub fn from_config(config: &Value) -> Self {
        Self {
            algo: config["algo"]
                .as_str()
                .and_then(Algo::parse)
                .unwrap_or(Algo::Pos),
            track: config["track"].as_bool().unwrap_or(false),
            agree: config["agree"].as_bool().unwrap_or(false),
        }
    }
}

pub fn quality(snr_db: Option<f64>) -> &'static str {
    match snr_db {
        Some(s) if s >= 3.0 => "good",
        Some(s) if s >= 0.0 => "fair",
        _ => "weak",
    }
}

// ------------------------------------------------------------------ step 2: resampling

/// Linear interpolation of (N, 3) values at times `t_s` (seconds, sorted) onto `grid`; rows with
/// any NaN are dropped first; NaN where the neighbours are more than MAX_GAP_S apart.
pub fn resample(t_s: &[f64], values: &[[f64; 3]], grid: &[f64]) -> Vec<[f64; 3]> {
    let (t, v): (Vec<f64>, Vec<[f64; 3]>) = t_s
        .iter()
        .zip(values)
        .filter(|(_, v)| v.iter().all(|x| !x.is_nan()))
        .map(|(t, v)| (*t, *v))
        .unzip();
    let mut out = vec![[f64::NAN; 3]; grid.len()];
    if t.len() < 2 {
        return out;
    }
    let last = *t.last().unwrap();
    for (k, &g) in grid.iter().enumerate() {
        if g == last {
            out[k] = *v.last().unwrap();
            continue;
        }
        let idx = t.partition_point(|&x| x <= g); // t[idx-1] <= g < t[idx]
        if idx == 0 || idx >= t.len() {
            continue;
        }
        let (i0, i1) = (idx - 1, idx);
        let span = t[i1] - t[i0];
        if span > MAX_GAP_S || span <= 0.0 {
            continue;
        }
        let frac = (g - t[i0]) / span;
        for c in 0..3 {
            out[k][c] = v[i0][c] + frac * (v[i1][c] - v[i0][c]);
        }
    }
    out
}

/// (start, stop) of each run of present samples.
pub fn runs(missing: &[bool]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut start = None;
    for (i, &m) in missing.iter().enumerate() {
        match (m, start) {
            (false, None) => start = Some(i),
            (true, Some(s)) => {
                out.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        out.push((s, missing.len()));
    }
    out
}

// ------------------------------------------------------------------ step 3: pulse

fn mean(x: &[f64]) -> f64 {
    x.iter().sum::<f64>() / x.len() as f64
}

/// Population standard deviation; 0 counts as 1e-12.
fn std(x: &[f64]) -> f64 {
    let m = mean(x);
    let s = (x.iter().map(|v| (v - m) * (v - m)).sum::<f64>() / x.len() as f64).sqrt();
    if s > 0.0 { s } else { 1e-12 }
}

fn normalised(rgb: &[[f64; 3]]) -> [Vec<f64>; 3] {
    std::array::from_fn(|c| {
        let col: Vec<f64> = rgb.iter().map(|p| p[c]).collect();
        let m = mean(&col);
        col.iter().map(|v| v / m).collect()
    })
}

pub fn pos(rgb: &[[f64; 3]]) -> Vec<f64> {
    let n = rgb.len();
    let mut pulse = vec![0.0; n];
    if n < POS_LEN {
        return pulse;
    }
    for s in 0..=n - POS_LEN {
        let [r, g, b] = normalised(&rgb[s..s + POS_LEN]);
        let s1: Vec<f64> = (0..POS_LEN).map(|i| g[i] - b[i]).collect();
        let s2: Vec<f64> = (0..POS_LEN).map(|i| g[i] + b[i] - 2.0 * r[i]).collect();
        let alpha = std(&s1) / std(&s2);
        let h: Vec<f64> = (0..POS_LEN).map(|i| s1[i] + alpha * s2[i]).collect();
        let hm = mean(&h);
        for i in 0..POS_LEN {
            pulse[s + i] += h[i] - hm;
        }
    }
    pulse
}

pub fn hann(n: usize) -> Vec<f64> {
    if n == 1 {
        return vec![1.0];
    }
    (0..n)
        .map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (n - 1) as f64).cos())
        .collect()
}

pub fn chrom(rgb: &[[f64; 3]]) -> Vec<f64> {
    let n = rgb.len();
    let mut pulse = vec![0.0; n];
    if n < CHROM_LEN {
        return pulse;
    }
    let win = hann(CHROM_LEN);
    for s in (0..=n - CHROM_LEN).step_by(CHROM_STEP) {
        let [r, g, b] = normalised(&rgb[s..s + CHROM_LEN]);
        let x: Vec<f64> = (0..CHROM_LEN).map(|i| 3.0 * r[i] - 2.0 * g[i]).collect();
        let y: Vec<f64> = (0..CHROM_LEN)
            .map(|i| 1.5 * r[i] + g[i] - 1.5 * b[i])
            .collect();
        let alpha = std(&x) / std(&y);
        let sig: Vec<f64> = (0..CHROM_LEN).map(|i| x[i] - alpha * y[i]).collect();
        let m = mean(&sig);
        for i in 0..CHROM_LEN {
            pulse[s + i] += win[i] * (sig[i] - m);
        }
    }
    pulse
}

// ------------------------------------------------------------------ step 4: band-pass

/// Second-order sections, direct form II transposed, zero initial state (as scipy's sosfilt).
pub fn sosfilt(x: &[f64]) -> Vec<f64> {
    let mut y = x.to_vec();
    for section in &SOS {
        biquad(&mut y, section, 0.0, 0.0);
    }
    y
}

/// One second-order section in place, starting from the state (z1, z2).
fn biquad(y: &mut [f64], &[b0, b1, b2, _a0, a1, a2]: &[f64; 6], mut z1: f64, mut z2: f64) {
    for v in y.iter_mut() {
        let xi = *v;
        let yi = b0 * xi + z1;
        z1 = b1 * xi - a1 * yi + z2;
        z2 = b2 * xi - a2 * yi;
        *v = yi;
    }
}

/// Forward and backward with second-order sections, as scipy's sosfiltfilt with its default
/// padding (for band-pass sections, where no b2 or a2 is zero): no phase shift. `x` must be
/// longer than the padding, 3 * (2 * sections + 1).
pub fn sosfiltfilt(x: &[f64], sos: &[[f64; 6]]) -> Vec<f64> {
    let n = x.len();
    let pad = 3 * (2 * sos.len() + 1);
    assert!(n > pad, "{n} samples are too few to filter");
    // Odd extension at both ends.
    let mut y: Vec<f64> = (1..=pad)
        .rev()
        .map(|i| 2.0 * x[0] - x[i])
        .chain(x.iter().copied())
        .chain((1..=pad).map(|i| 2.0 * x[n - 1] - x[n - 1 - i]))
        .collect();
    for _ in 0..2 {
        // Each section starts settled on its first input (scipy's sosfilt_zi).
        let first = y[0];
        let mut level = first;
        for s in sos {
            let [b0, b1, b2, a0, a1, a2] = *s;
            let out = level * (b0 + b1 + b2) / (a0 + a1 + a2);
            biquad(&mut y, s, out - b0 * level, b2 * level - a2 * out);
            level = out;
        }
        y.reverse();
    }
    y[pad..pad + n].to_vec()
}

/// Steps 3 and 4 on a resampled trace: band-passed pulse, NaN where missing.
pub fn pulse_trace(rgb: &[[f64; 3]], algo: Algo) -> Vec<f64> {
    let missing: Vec<bool> = rgb.iter().map(|p| p.iter().any(|v| v.is_nan())).collect();
    let mut out = vec![f64::NAN; rgb.len()];
    for (a, b) in runs(&missing) {
        if b - a < POS_LEN {
            continue;
        }
        let raw = match algo {
            Algo::Pos => pos(&rgb[a..b]),
            Algo::Chrom => chrom(&rgb[a..b]),
        };
        out[a..b].copy_from_slice(&sosfilt(&raw));
    }
    out
}

// ------------------------------------------------------------------ steps 6-9

/// FFT helpers with the plan and window shapes cached.
pub struct Spectra {
    fft: Arc<dyn Fft<f64>>,
    hann_seg: Vec<f64>,
    hann_win: Vec<f64>,
    pub freqs: Vec<f64>,
    in_band: Vec<bool>,
}

impl Default for Spectra {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct WindowResult {
    pub bpm: Option<f64>,
    pub snr_db: Option<f64>,
    pub regions: Vec<String>,
    pub weights: Vec<f64>,
    pub halved: bool,
    /// The fused pulse of this window (divided by its std), for screens.
    pub fused: Vec<f64>,
    /// Frequency of the chosen peak of the fused pulse (after the half-frequency check).
    pub peak_hz: Option<f64>,
    /// Welch spectrum of the fused pulse, [`SPECTRUM_LEN`] values from LOW to HIGH, largest = 1.
    pub spectrum: Vec<f64>,
    /// Per region used (same order as `regions`): own heart rate and SNR at the fused peak.
    pub region_stats: Vec<RegionStat>,
    /// With tracking: the heart rate without it.
    pub raw_bpm: Option<f64>,
    /// With the agreement check: whether it passed.
    pub agree: Option<bool>,
}

impl WindowResult {
    /// The label screens go by: from the SNR, but weak when the agreement check failed.
    pub fn quality(&self) -> &'static str {
        if self.agree == Some(false) {
            "weak"
        } else {
            quality(self.snr_db)
        }
    }
}

/// The in-band bins, lowest first.
static BAND: LazyLock<Vec<usize>> = LazyLock::new(|| {
    (0..=NFFT / 2)
        .filter(|&k| (LOW..=HIGH).contains(&freq(k)))
        .collect()
});

fn freq(k: usize) -> f64 {
    k as f64 * FS / NFFT as f64
}

/// T[i][j] (row-major): how likely the rate moves from band bin j to band bin i in one second.
static TRANSITION: LazyLock<Vec<f64>> = LazyLock::new(|| {
    let b: Vec<f64> = BAND.iter().map(|&k| 60.0 * freq(k)).collect();
    let n = b.len();
    let mut t = vec![0.0; n * n];
    for j in 0..n {
        let mut sum = 0.0;
        for i in 0..n {
            let d = (b[i] - b[j]) / TRACK_SIGMA_BPM;
            t[i * n + j] = (-0.5 * d * d).exp() + TRACK_FLOOR;
            sum += t[i * n + j];
        }
        for i in 0..n {
            t[i * n + j] /= sum;
        }
    }
    t
});

/// Posterior over the in-band bins, carried from one window to the next (none at the start).
#[derive(Debug, Clone, Default)]
pub struct Tracker {
    state: Option<Vec<f64>>,
}

impl Tracker {
    pub fn reset(&mut self) {
        self.state = None;
    }

    /// The tracked bin for the Welch spectrum of one fused window; `best` is its strongest bin
    /// and `halved` whether the chain judged that one a harmonic. None (state dropped) if the
    /// posterior cannot be normalised.
    pub fn step(&mut self, welch: &[f64], best: usize, halved: bool) -> Option<usize> {
        let n = BAND.len();
        let mut post: Vec<f64> = BAND
            .iter()
            .map(|&k| {
                if halved && (freq(k) - freq(best)).abs() <= SNR_HALF_WIDTH {
                    0.0
                } else {
                    welch[k]
                }
            })
            .collect();
        let total: f64 = post.iter().sum();
        let scale = if total > 0.0 { 1.0 / total } else { 0.0 };
        post.iter_mut().for_each(|p| *p *= scale);
        if let Some(state) = &self.state {
            for (p, row) in post.iter_mut().zip(TRANSITION.chunks_exact(n)) {
                *p *= row.iter().zip(state).map(|(t, s)| t * s).sum::<f64>();
            }
        }
        let total: f64 = post.iter().sum();
        if !(total.is_finite() && total > 0.0) {
            self.state = None;
            return None;
        }
        post.iter_mut().for_each(|p| *p /= total);
        let mut top = 0;
        for (i, &p) in post.iter().enumerate() {
            if p > post[top] {
                top = i;
            }
        }
        self.state = Some(post);
        Some(BAND[top])
    }
}

/// Step 7 on one window.
struct Fused {
    names: Vec<String>,
    /// Each usable region's pulse divided by its std.
    pulses: Vec<Vec<f64>>,
    /// Each region's SNR at the peak of the summed spectrum, and its weight from that.
    snrs: Vec<f64>,
    weights: Vec<f64>,
    fused: Vec<f64>,
}

/// Number of values in [`WindowResult::spectrum`].
pub const SPECTRUM_LEN: usize = 100;

/// One region's own figures in a window.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RegionStat {
    /// The region's heart rate (same Welch peak and half-frequency check as the fused pulse).
    pub bpm: f64,
    /// SNR at the peak of the summed spectrum, the value its weight comes from.
    pub snr_db: f64,
}

/// Detail of one heart rate computation.
#[derive(Debug, Clone, PartialEq)]
pub struct HrDetail {
    pub bpm: f64,
    pub snr_db: f64,
    pub halved: bool,
    pub peak_hz: f64,
    /// The Welch spectrum the peak was taken from (all bins).
    pub welch: Vec<f64>,
}

impl Spectra {
    pub fn new() -> Self {
        let freqs: Vec<f64> = (0..=NFFT / 2)
            .map(|k| k as f64 * FS / NFFT as f64)
            .collect();
        let in_band = freqs.iter().map(|&f| (LOW..=HIGH).contains(&f)).collect();
        Self {
            fft: FftPlanner::new().plan_fft_forward(NFFT),
            hann_seg: hann(SEG),
            hann_win: hann(WIN),
            freqs,
            in_band,
        }
    }

    fn power(&self, x: &[f64], win: &[f64]) -> Vec<f64> {
        let m = mean(x);
        let mut buf = vec![Complex::new(0.0, 0.0); NFFT];
        for (i, v) in x.iter().enumerate() {
            buf[i].re = (v - m) * win[i];
        }
        self.fft.process(&mut buf);
        buf[..=NFFT / 2].iter().map(|c| c.norm_sqr()).collect()
    }

    pub fn welch(&self, p: &[f64]) -> Vec<f64> {
        let starts: Vec<usize> = (0..=p.len() - SEG).step_by(STEP).collect();
        let mut acc = vec![0.0; NFFT / 2 + 1];
        for &s in &starts {
            for (a, v) in acc
                .iter_mut()
                .zip(self.power(&p[s..s + SEG], &self.hann_seg))
            {
                *a += v;
            }
        }
        acc.iter_mut().for_each(|a| *a /= starts.len() as f64);
        acc
    }

    pub fn periodogram(&self, p: &[f64]) -> Vec<f64> {
        self.power(p, &self.hann_win)
    }

    pub fn snr_db(&self, power: &[f64], f0: f64) -> f64 {
        let (mut signal, mut noise) = (0.0, 0.0);
        for (k, &f) in self.freqs.iter().enumerate() {
            if !self.in_band[k] {
                continue;
            }
            if (f - f0).abs() <= SNR_HALF_WIDTH || (f - 2.0 * f0).abs() <= SNR_HALF_WIDTH {
                signal += power[k];
            } else {
                noise += power[k];
            }
        }
        10.0 * (signal.max(1e-30) / noise.max(1e-30)).log10()
    }

    /// Index of the strongest bin in the band (first one on ties, as numpy's argmax).
    pub fn peak(&self, power: &[f64]) -> usize {
        let mut best = None::<usize>;
        for (k, &inside) in self.in_band.iter().enumerate() {
            if inside && best.is_none_or(|b| power[k] > power[b]) {
                best = Some(k);
            }
        }
        best.expect("band has bins")
    }

    pub fn heart_rate(&self, p: &[f64]) -> (f64, f64, bool) {
        let d = self.heart_rate_detail(p);
        (d.bpm, d.snr_db, d.halved)
    }

    /// The Welch spectrum cut to the band as [`SPECTRUM_LEN`] steps, each the largest bin that
    /// falls in its step, scaled so the largest is 1 (all zeros if the spectrum is all zero).
    pub fn spectrum(&self, welch: &[f64]) -> Vec<f64> {
        let df = (HIGH - LOW) / (SPECTRUM_LEN - 1) as f64;
        let mut out = vec![0.0f64; SPECTRUM_LEN];
        for (k, &f) in self.freqs.iter().enumerate() {
            if !self.in_band[k] {
                continue;
            }
            let i = (((f - LOW) / df).round() as usize).min(SPECTRUM_LEN - 1);
            out[i] = out[i].max(welch[k]);
        }
        let top = out.iter().cloned().fold(0.0, f64::max);
        if top > 0.0 {
            out.iter_mut().for_each(|v| *v /= top);
        }
        out
    }

    pub fn heart_rate_detail(&self, p: &[f64]) -> HrDetail {
        let power = self.welch(p);
        let best = self.peak(&power);
        let target = self.freqs[best] / 2.0;
        let half = (0..self.freqs.len())
            .min_by(|&a, &b| {
                (self.freqs[a] - target)
                    .abs()
                    .total_cmp(&(self.freqs[b] - target).abs())
            })
            .unwrap();
        let halved = self.in_band[half]
            && half > 0
            && half < power.len() - 1
            && power[half] >= HALF_SHARE * power[best]
            && power[half] >= power[half - 1]
            && power[half] >= power[half + 1];
        let f0 = self.freqs[if halved { half } else { best }];
        HrDetail {
            bpm: 60.0 * f0,
            snr_db: self.snr_db(&self.periodogram(p), f0),
            halved,
            peak_hz: f0,
            welch: power,
        }
    }

    /// Regions with no missing sample in the window, fused; None if there is none.
    fn fuse(&self, pulses: &[(String, &[f64])]) -> Option<Fused> {
        let usable: Vec<(String, Vec<f64>)> = pulses
            .iter()
            .filter(|(_, p)| p.iter().all(|v| !v.is_nan()))
            .map(|(n, p)| {
                let s = std(p);
                (n.clone(), p.iter().map(|v| v / s).collect())
            })
            .collect();
        if usable.is_empty() {
            return None;
        }
        let mut total = vec![0.0; NFFT / 2 + 1];
        for (_, p) in &usable {
            for (t, v) in total.iter_mut().zip(self.welch(p)) {
                *t += v;
            }
        }
        let fc = self.freqs[self.peak(&total)];
        let snrs: Vec<f64> = usable
            .iter()
            .map(|(_, p)| self.snr_db(&self.periodogram(p), fc))
            .collect();
        let mut w: Vec<f64> = snrs.iter().map(|s| 10f64.powf(s / 10.0)).collect();
        let sum: f64 = w.iter().sum();
        w.iter_mut().for_each(|x| *x /= sum);
        let mut fused = vec![0.0; WIN];
        for (wi, (_, p)) in w.iter().zip(&usable) {
            for (f, v) in fused.iter_mut().zip(p) {
                *f += wi * v;
            }
        }
        let (names, pulses) = usable.into_iter().unzip();
        Some(Fused {
            names,
            pulses,
            snrs,
            weights: w,
            fused,
        })
    }

    /// Steps 6-9 on one window: (region name, 450 band-passed samples with NaN for missing).
    pub fn estimate(&self, pulses: &[(String, &[f64])]) -> WindowResult {
        self.estimate_with(pulses, None, None)
    }

    /// [`Self::estimate`] with the optional steps: `tracker` follows the heart rate from the
    /// window before; `other`, the same window from the other method, turns on the agreement
    /// check.
    pub fn estimate_with(
        &self,
        pulses: &[(String, &[f64])],
        other: Option<&[(String, &[f64])]>,
        tracker: Option<&mut Tracker>,
    ) -> WindowResult {
        let Some(f) = self.fuse(pulses) else {
            if let Some(t) = tracker {
                t.reset();
            }
            return WindowResult {
                bpm: None,
                snr_db: None,
                regions: vec![],
                weights: vec![],
                halved: false,
                fused: vec![],
                peak_hz: None,
                spectrum: vec![],
                region_stats: vec![],
                raw_bpm: None,
                agree: None,
            };
        };
        let d = self.heart_rate_detail(&f.fused);
        let (mut bpm, mut snr, mut peak_hz) = (d.bpm, d.snr_db, d.peak_hz);
        let mut raw_bpm = None;
        if let Some(t) = tracker {
            raw_bpm = Some(d.bpm);
            if let Some(k) = t.step(&d.welch, self.peak(&d.welch), d.halved) {
                peak_hz = self.freqs[k];
                bpm = 60.0 * peak_hz;
                snr = self.snr_db(&self.periodogram(&f.fused), peak_hz);
            }
        }
        let region_stats: Vec<RegionStat> = f
            .pulses
            .iter()
            .zip(&f.snrs)
            .map(|(p, &snr_db)| RegionStat {
                bpm: self.heart_rate(p).0,
                snr_db,
            })
            .collect();
        let agree = other.map(|other| {
            let second = self
                .fuse(other)
                .is_some_and(|o| (self.heart_rate(&o.fused).0 - bpm).abs() <= AGREE_BPM);
            let close = region_stats
                .iter()
                .filter(|r| (r.bpm - bpm).abs() <= AGREE_BPM)
                .count();
            second && close >= region_stats.len().min(2)
        });
        WindowResult {
            bpm: Some(bpm),
            snr_db: Some(snr),
            peak_hz: Some(peak_hz),
            spectrum: self.spectrum(&d.welch),
            region_stats,
            regions: f.names,
            weights: f.weights,
            halved: d.halved,
            fused: f.fused,
            raw_bpm,
            agree,
        }
    }
}

/// Per region, the band-passed pulse on the grid.
pub type Pulses = Vec<Vec<f64>>;

/// Resamples every region and takes its pulse: by the chosen method, and by the other one too
/// when the agreement check needs it.
pub fn pulse_sets<'a>(
    t_s: &[f64],
    means: impl Iterator<Item = &'a [[f64; 3]]>,
    grid: &[f64],
    opt: Options,
) -> (Pulses, Option<Pulses>) {
    let resampled: Vec<Vec<[f64; 3]>> = means.map(|m| resample(t_s, m, grid)).collect();
    let of = |algo| resampled.iter().map(|r| pulse_trace(r, algo)).collect();
    (of(opt.algo), opt.agree.then(|| of(opt.algo.other())))
}

/// The 450 samples of every region that end before grid point `end`.
pub fn window_at<'a>(
    names: impl Iterator<Item = &'a String>,
    pulses: &'a Pulses,
    end: usize,
) -> Vec<(String, &'a [f64])> {
    names
        .zip(pulses)
        .map(|(n, p)| (n.clone(), &p[end - WIN..end]))
        .collect()
}

/// Region name and its (N, 3) colour means, NaN where missing.
pub type RegionMeans = (String, Vec<[f64; 3]>);

#[derive(Debug, Clone)]
pub struct Estimate {
    pub t_end_ms: i64,
    pub result: WindowResult,
}

/// The whole chain over one recording: capture times (ns, hub clock, sorted) and per region the
/// (N, 3) colour means with NaN for missing. Returns the band-passed pulse per region and one
/// estimate per second.
pub fn run(
    t_ns: &[i64],
    means: &[(String, Vec<[f64; 3]>)],
    opt: impl Into<Options>,
) -> (Pulses, Vec<Estimate>) {
    let opt = opt.into();
    if t_ns.len() < 2 {
        return (vec![], vec![]);
    }
    let t_s: Vec<f64> = t_ns.iter().map(|t| (t - t_ns[0]) as f64 / 1e9).collect();
    let n_grid = (t_s.last().unwrap() * FS).floor() as usize + 1;
    let grid: Vec<f64> = (0..n_grid).map(|k| k as f64 / FS).collect();
    let (pulses, other) = pulse_sets(&t_s, means.iter().map(|(_, m)| m.as_slice()), &grid, opt);
    let spectra = Spectra::new();
    let mut tracker = opt.track.then(Tracker::default);
    let mut out = Vec::new();
    let mut end = WIN;
    while end <= n_grid {
        let names = || means.iter().map(|(n, _)| n);
        let window = window_at(names(), &pulses, end);
        let second = other.as_ref().map(|o| window_at(names(), o, end));
        let t_end_ns = t_ns[0] + (grid[end - 1] * 1e9).round() as i64;
        out.push(Estimate {
            t_end_ms: t_end_ns.div_euclid(1_000_000),
            result: spectra.estimate_with(&window, second.as_deref(), tracker.as_mut()),
        });
        end += STEP;
    }
    (pulses, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    /// A CSV file as columns of numbers (empty or non-numeric cells are NaN) plus raw text.
    struct Csv {
        cols: HashMap<String, Vec<f64>>,
        text: HashMap<String, Vec<String>>,
        rows: usize,
    }

    fn read_csv(name: &str) -> Csv {
        read_golden(&format!("synthetic/{name}"))
    }

    fn read_golden(name: &str) -> Csv {
        let path = format!("{}/tests/golden/{name}", env!("CARGO_MANIFEST_DIR"));
        let s = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
        let mut lines = s.lines();
        let header: Vec<String> = lines
            .next()
            .unwrap()
            .split(',')
            .map(str::to_string)
            .collect();
        let mut cols: HashMap<String, Vec<f64>> =
            header.iter().map(|h| (h.clone(), vec![])).collect();
        let mut text: HashMap<String, Vec<String>> =
            header.iter().map(|h| (h.clone(), vec![])).collect();
        let mut rows = 0;
        for line in lines {
            for (h, cell) in header.iter().zip(line.split(',')) {
                cols.get_mut(h)
                    .unwrap()
                    .push(cell.parse().unwrap_or(f64::NAN));
                text.get_mut(h).unwrap().push(cell.to_string());
            }
            rows += 1;
        }
        Csv { cols, text, rows }
    }

    fn golden_input() -> (Vec<i64>, Vec<RegionMeans>) {
        input(read_csv("means.csv"))
    }

    fn input(m: Csv) -> (Vec<i64>, Vec<RegionMeans>) {
        // t0_ns does not fit f64 exactly: parse it as an integer.
        let t: Vec<i64> = m.text["t0_ns"].iter().map(|s| s.parse().unwrap()).collect();
        let means = ["forehead", "cheek_right", "cheek_left"]
            .iter()
            .map(|n| {
                let c = |ch: &str| &m.cols[&format!("{n}_{ch}")];
                (
                    n.to_string(),
                    (0..m.rows)
                        .map(|i| [c("r")[i], c("g")[i], c("b")[i]])
                        .collect(),
                )
            })
            .collect();
        (t, means)
    }

    fn assert_close(name: &str, mine: &[f64], want: &[f64], tol: f64) {
        assert_eq!(mine.len(), want.len(), "{name}: length");
        for (i, (a, b)) in mine.iter().zip(want).enumerate() {
            if b.is_nan() {
                assert!(a.is_nan(), "{name}[{i}]: {a} where Python has NaN");
            } else {
                let scale = b.abs().max(1.0);
                assert!((a - b).abs() <= tol * scale, "{name}[{i}]: {a} vs {b}");
            }
        }
    }

    #[test]
    fn sosfilt_impulse_response_is_stable() {
        let mut x = vec![0.0; 300];
        x[0] = 1.0;
        let y = sosfilt(&x);
        assert!((y[0] - SOS[0][0]).abs() < 1e-15 && y[299].abs() < 1e-6);
    }

    #[test]
    fn golden_step_resample_pos_filter() {
        let (t_ns, means) = golden_input();
        let g = read_csv("grid.csv");
        let t_s: Vec<f64> = t_ns.iter().map(|t| (t - t_ns[0]) as f64 / 1e9).collect();
        let grid: Vec<f64> = (0..g.rows).map(|k| k as f64 / FS).collect();
        for (name, rgb) in &means {
            let rs = resample(&t_s, rgb, &grid);
            for (c, ch) in ["r", "g", "b"].iter().enumerate() {
                let mine: Vec<f64> = rs.iter().map(|p| p[c]).collect();
                assert_close(
                    &format!("{name}_{ch}"),
                    &mine,
                    &g.cols[&format!("{name}_{ch}")],
                    1e-9,
                );
            }
            let missing: Vec<bool> = rs.iter().map(|p| p[0].is_nan()).collect();
            let mut raw = vec![f64::NAN; rs.len()];
            for (a, b) in runs(&missing) {
                if b - a >= POS_LEN {
                    raw[a..b].copy_from_slice(&pos(&rs[a..b]));
                }
            }
            assert_close(
                &format!("{name}_pos"),
                &raw,
                &g.cols[&format!("{name}_pos")],
                1e-7,
            );
            assert_close(
                &format!("{name}_pulse"),
                &pulse_trace(&rs, Algo::Pos),
                &g.cols[&format!("{name}_pulse")],
                1e-7,
            );
        }
    }

    fn golden_estimates(algo: Algo) {
        let (t_ns, means) = golden_input();
        let want = read_csv(&format!("estimates_{}.csv", algo.name()));
        let (_, est) = run(&t_ns, &means, algo);
        assert_eq!(est.len(), want.rows);
        for (i, e) in est.iter().enumerate() {
            assert_eq!(
                e.t_end_ms as f64, want.cols["t_end_ms"][i],
                "window {i} time"
            );
            assert_eq!(
                quality(e.result.snr_db),
                want.text["quality"][i],
                "window {i} quality"
            );
            let wb = want.cols["bpm"][i];
            match e.result.bpm {
                None => assert!(wb.is_nan(), "window {i}: no bpm, Python has {wb}"),
                Some(b) => {
                    // Gate 2: within 0.5 bpm; same bins, so in practice identical.
                    assert!((b - wb).abs() <= 0.5, "window {i}: {b} vs {wb}");
                    assert!((e.result.snr_db.unwrap() - want.cols["snr_db"][i]).abs() < 1e-4);
                    assert_eq!(e.result.regions.join("+"), want.text["regions"][i]);
                }
            }
        }
    }

    #[test]
    fn golden_estimates_pos() {
        golden_estimates(Algo::Pos);
    }

    #[test]
    fn golden_estimates_chrom() {
        golden_estimates(Algo::Chrom);
    }

    /// golden/options: the optional steps in all four combinations, both methods.
    #[test]
    fn golden_optional_steps() {
        let (t_ns, means) = input(read_golden("options/means.csv"));
        let (mut moved, mut failed, mut halved) = (0, 0, 0);
        for algo in [Algo::Pos, Algo::Chrom] {
            for (name, track, agree) in [
                ("off", false, false),
                ("track", true, false),
                ("agree", false, true),
                ("track_agree", true, true),
            ] {
                let file = format!("estimates_{}_{name}.csv", algo.name());
                let want = read_golden(&format!("options/{file}"));
                let (_, est) = run(&t_ns, &means, Options { algo, track, agree });
                assert_eq!(est.len(), want.rows, "{file}");
                for (i, e) in est.iter().enumerate() {
                    let (r, at) = (&e.result, format!("{file} window {i}"));
                    assert_eq!(e.t_end_ms as f64, want.cols["t_end_ms"][i], "{at}");
                    assert_eq!(r.quality(), want.text["quality"][i], "{at}");
                    assert_eq!(r.halved, want.text["halved"][i] == "True", "{at}");
                    let passed = match want.text["agree"][i].as_str() {
                        "True" => Some(true),
                        "False" => Some(false),
                        _ => None,
                    };
                    assert_eq!(r.agree, passed, "{at}");
                    for (field, mine, tol) in [
                        ("bpm", r.bpm, 0.5),
                        ("snr_db", r.snr_db, 1e-4),
                        ("raw_bpm", r.raw_bpm, 0.5),
                    ] {
                        let w = want.cols[field][i];
                        match mine {
                            None => assert!(w.is_nan(), "{at}: no {field}, Python has {w}"),
                            Some(v) => assert!((v - w).abs() <= tol, "{at} {field}: {v} vs {w}"),
                        }
                    }
                    moved +=
                        usize::from(r.raw_bpm.is_some_and(|x| (x - r.bpm.unwrap()).abs() > 1.0));
                    failed += usize::from(r.agree == Some(false));
                    halved += usize::from(r.halved && track);
                }
            }
        }
        // The input really exercises the steps.
        assert!(
            moved > 0 && failed > 0 && halved > 0,
            "{moved} {failed} {halved}"
        );
    }
}

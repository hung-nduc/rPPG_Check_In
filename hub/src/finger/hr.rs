//! Heart rate of one window of finger samples: the rule of analysis/rppg_ref/finger.py
//! (docs/SIGNAL.md, "Finger reference").

use crate::signal::sosfiltfilt;

pub const WIN_S: f64 = 15.0;
/// A window with less data than this has no heart rate.
pub const MIN_PRESENT_S: f64 = 12.0;
/// A longer step between two samples is a gap: no beat in it, no beat interval across it.
pub const GAP_S: f64 = 0.1;
/// Median infrared count under this: no finger. Without one the sensor read about 12600; the
/// level with a finger is still to be measured on the board.
pub const NO_FINGER: f64 = 30_000.0;
const FS: f64 = 100.0;
const MIN_BEAT_S: f64 = 0.33;
const MIN_BEATS: usize = 5;

/// scipy.signal.butter(2, [0.7, 4.0], btype="bandpass", fs=100, output="sos")
const SOS: [[f64; 6]; 2] = [
    [
        0.009348688702492794,
        0.018697377404985588,
        0.009348688702492794,
        1.0,
        -1.7421716993535905,
        0.7866674584661656,
    ],
    [1.0, -2.0, 1.0, 1.0, -1.9457427213281278, 0.9481269023646509],
];

fn median(mut x: Vec<f64>) -> f64 {
    x.sort_by(f64::total_cmp);
    let n = x.len();
    (x[(n - 1) / 2] + x[n / 2]) / 2.0
}

/// Indices of the local maxima; the middle of a flat top.
fn maxima(x: &[f64]) -> Vec<usize> {
    let mut out = vec![];
    let mut i = 1;
    while i + 1 < x.len() {
        if x[i - 1] < x[i] {
            let mut j = i + 1;
            while j + 1 < x.len() && x[j] == x[i] {
                j += 1;
            }
            if x[j] < x[i] {
                out.push((i + j - 1) / 2);
                i = j;
                continue;
            }
        }
        i += 1;
    }
    out
}

/// scipy.signal.find_peaks(x, distance=distance, prominence=prominence).
fn find_peaks(x: &[f64], distance: usize, prominence: f64) -> Vec<usize> {
    let peaks = maxima(x);
    // Higher peaks first remove their neighbours.
    let mut order: Vec<usize> = (0..peaks.len()).collect();
    order.sort_by(|&a, &b| x[peaks[a]].total_cmp(&x[peaks[b]]));
    let mut keep = vec![true; peaks.len()];
    for &i in order.iter().rev() {
        if !keep[i] {
            continue;
        }
        for j in (0..i).rev().take_while(|&j| peaks[i] - peaks[j] < distance) {
            keep[j] = false;
        }
        for j in (i + 1..peaks.len()).take_while(|&j| peaks[j] - peaks[i] < distance) {
            keep[j] = false;
        }
    }
    // Height above the higher of the two lowest points before a higher sample on each side.
    let lowest = |top: f64, side: &mut dyn Iterator<Item = &f64>| {
        side.take_while(|&&v| v <= top)
            .fold(top, |low, &v| low.min(v))
    };
    peaks
        .iter()
        .zip(keep)
        .filter(|&(&p, kept)| {
            let top = x[p];
            let left = lowest(top, &mut x[..=p].iter().rev());
            let right = lowest(top, &mut x[p..].iter());
            kept && top - left.max(right) >= prominence
        })
        .map(|(&p, _)| p)
        .collect()
}

/// Beat times (s) of samples at increasing times `t_s`; none inside a gap.
fn beats(t_s: &[f64], ir: &[f64]) -> Vec<f64> {
    let (Some(&t0), Some(&t1)) = (t_s.first(), t_s.last()) else {
        return vec![];
    };
    if t_s.len() < (3.0 * FS) as usize {
        return vec![];
    }
    // numpy.arange(t0, t1, 1 / FS), with numpy.interp onto it.
    let n = ((t1 - t0) * FS).ceil() as usize;
    let mut k = 0;
    let mut even: Vec<f64> = (0..n)
        .map(|i| {
            let t = t0 + i as f64 / FS;
            while k + 2 < t_s.len() && t_s[k + 1] <= t {
                k += 1;
            }
            let span = t_s[k + 1] - t_s[k];
            let frac = if span > 0.0 {
                ((t - t_s[k]) / span).clamp(0.0, 1.0)
            } else {
                0.0
            };
            ir[k] + frac * (ir[k + 1] - ir[k])
        })
        .collect();
    let mean = even.iter().sum::<f64>() / n as f64;
    even.iter_mut().for_each(|v| *v -= mean);
    // More blood absorbs more light: invert.
    let wave: Vec<f64> = sosfiltfilt(&even, &SOS).iter().map(|v| -v).collect();
    let mean = wave.iter().sum::<f64>() / n as f64;
    let std = (wave.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / n as f64).sqrt();
    find_peaks(&wave, (MIN_BEAT_S * FS) as usize, 0.3 * std)
        .into_iter()
        .map(|p| t0 + p as f64 / FS)
        .filter(|&b| {
            let i = t_s.partition_point(|&t| t <= b);
            i == 0 || i == t_s.len() || t_s[i] - t_s[i - 1] <= GAP_S
        })
        .collect()
}

/// Heart rate of the samples of one [`WIN_S`] window (times in seconds, increasing, infrared
/// counts): 60 / median beat interval. None without enough data, a finger or beats.
pub fn bpm(t_s: &[f64], ir: &[f64]) -> Option<f64> {
    let present: f64 = t_s
        .windows(2)
        .map(|w| w[1] - w[0])
        .filter(|&d| d <= GAP_S)
        .sum();
    if present < MIN_PRESENT_S || median(ir.to_vec()) < NO_FINGER {
        return None;
    }
    let beats = beats(t_s, ir);
    if beats.len() < MIN_BEATS {
        return None;
    }
    let gaps: Vec<(f64, f64)> = t_s
        .windows(2)
        .filter(|w| w[1] - w[0] > GAP_S)
        .map(|w| (w[0], w[1]))
        .collect();
    let intervals: Vec<f64> = beats
        .windows(2)
        .filter(|b| !gaps.iter().any(|g| b[0] < g.1 && b[1] > g.0))
        .map(|b| b[1] - b[0])
        .collect();
    (!intervals.is_empty()).then(|| 60.0 / median(intervals))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A finger wave at 103.3 samples/s: (times, infrared).
    fn pulse(seconds: f64, rate_bpm: f64, level: f64) -> (Vec<f64>, Vec<f64>) {
        (0..(seconds * 103.3) as usize)
            .map(|i| {
                let t = i as f64 / 103.3;
                let phase = (t * rate_bpm / 60.0).fract();
                (t, level - 300.0 * (-((phase - 0.2) / 0.08).powi(2)).exp())
            })
            .unzip()
    }

    #[test]
    fn a_steady_pulse_gives_its_rate() {
        let (t, ir) = pulse(15.0, 72.0, 50_000.0);
        let got = bpm(&t, &ir).unwrap();
        assert!((got - 72.0).abs() < 1.0, "{got}");
    }

    #[test]
    fn no_finger_short_and_gap() {
        let (t, ir) = pulse(15.0, 72.0, 12_600.0);
        assert_eq!(bpm(&t, &ir), None, "no finger");
        let (t, ir) = pulse(11.5, 72.0, 50_000.0);
        assert_eq!(bpm(&t, &ir), None, "too short");
        assert_eq!(bpm(&[], &[]), None);
        // Cut `len` seconds out of a window, from 6 s.
        let cut = |len: f64| {
            let (t, ir) = pulse(15.0, 72.0, 50_000.0);
            let (t, ir): (Vec<f64>, Vec<f64>) = t
                .into_iter()
                .zip(ir)
                .filter(|(t, _)| !(6.0..6.0 + len).contains(t))
                .unzip();
            bpm(&t, &ir)
        };
        assert_eq!(cut(4.0), None, "under 12 s present");
        // Without the gap rule the interval across the hole would be far too long; here it is
        // left out.
        let got = cut(2.0).unwrap();
        assert!((got - 72.0).abs() < 1.0, "{got}");
    }

    #[test]
    fn beats_stay_out_of_a_gap() {
        let (t, ir) = pulse(15.0, 72.0, 50_000.0);
        let (t, ir): (Vec<f64>, Vec<f64>) = t
            .into_iter()
            .zip(ir)
            .filter(|(t, _)| !(6.0..8.0).contains(t))
            .unzip();
        let b = beats(&t, &ir);
        assert!(b.len() > 10 && !b.iter().any(|&b| b > 6.01 && b < 7.99));
    }

    /// The same samples through analysis/rppg_ref/finger.py (tests/golden/finger, written by
    /// analysis/tools/finger_golden.py).
    #[test]
    fn matches_the_python_rule() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/golden/finger");
        let read = |name: &str| std::fs::read_to_string(format!("{dir}/{name}")).unwrap();
        for line in read("expected.csv").lines().skip(1) {
            let mut cells = line.split(',');
            let name = cells.next().unwrap();
            let want: f64 = cells.next().unwrap().parse().unwrap();
            let (t, ir): (Vec<f64>, Vec<f64>) = read(&format!("{name}.csv"))
                .lines()
                .skip(1)
                .map(|l| {
                    let (t, ir) = l.split_once(',').unwrap();
                    (
                        t.parse::<f64>().unwrap() / 1000.0,
                        ir.parse::<f64>().unwrap(),
                    )
                })
                .unzip();
            let end = *t.last().unwrap();
            let from = t.partition_point(|&x| x <= end - WIN_S);
            let got = bpm(&t[from..], &ir[from..]).unwrap();
            println!("{name}: Rust {got:.2}, Python {want:.2}");
            assert!((got - want).abs() <= 1.0, "{name}: {got} vs {want}");
        }
    }
}

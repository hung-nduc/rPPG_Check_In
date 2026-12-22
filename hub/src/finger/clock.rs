//! Putting the ESP32's time stamps on the hub clock (docs/ESP32-PLAN.md, "Putting it on the
//! hub's clock"). Pure: arrival times are passed in.
//!
//! Each line gives `d = arrival - t_us - time to send the line`: the clock offset plus a delay
//! that is never negative, so the smallest `d` is the offset. The sensor runs on its own
//! oscillator, so the sample period is fitted from `t_us` against the sample number.
//!
//! The firmware calls the newest sample in the FIFO "now" when it polls, so its stamps are late
//! by the age of that sample: between 0 and one period, half a period on average, which is taken
//! off. The shortest delay of the line cannot be told from the clock offset and stays.

use std::collections::VecDeque;

/// 10 bits a byte at 115200 baud.
pub const BYTE_NS: f64 = 1e10 / 115_200.0;
/// Measured on our board: 103.3 samples/s. Used until the fit has enough data.
pub const NOMINAL_PERIOD_US: f64 = 1e6 / 103.3;
/// The fit and the offset use this much of the segment.
const KEEP_NS: i64 = 60_000_000_000;
/// The fitted period is used once the data spans this long.
const MIN_FIT_US: u64 = 5_000_000;
/// The jumps in `t_us` and in the sample number between two lines may differ by this much.
const MAX_MISMATCH_US: f64 = 100_000.0;

struct Point {
    arrival_ns: i64,
    first: u64,
    t_us: u64,
    d_ns: i64,
}

impl Point {
    /// Sample number of the sample `t_us` belongs to.
    fn last(&self) -> u64 {
        self.first + super::line::BATCH as u64 - 1
    }
}

/// The clock of one segment: a stretch in which the ESP32's numbering and time hang together.
#[derive(Default)]
pub struct Clock {
    points: VecDeque<Point>,
    /// Least squares line `t_us = t0 + period * (n - n0)`.
    fit: Option<(f64, f64, f64)>,
    offset_ns: i64,
}

impl Clock {
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }

    /// Forgets the segment.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Takes one line. Some(why) when it could not belong to the segment so far, which was
    /// then dropped: this line starts a new one.
    pub fn add(
        &mut self,
        first: u64,
        t_us: u64,
        bytes: usize,
        arrival_ns: i64,
    ) -> Option<&'static str> {
        let why = self.points.back().and_then(|p| {
            if first < p.first {
                return Some("sample number went backwards");
            }
            if t_us < p.t_us {
                return Some("ESP32 time went backwards");
            }
            let by_number = (first - p.first) as f64 * self.period_us();
            ((t_us - p.t_us) as f64 - by_number)
                .abs()
                .gt(&MAX_MISMATCH_US)
                .then_some("samples missing that were not counted")
        });
        if why.is_some() {
            self.reset();
        }
        let d_ns = arrival_ns - t_us as i64 * 1000 - (bytes as f64 * BYTE_NS).round() as i64;
        self.points.push_back(Point {
            arrival_ns,
            first,
            t_us,
            d_ns,
        });
        while self
            .points
            .front()
            .is_some_and(|p| arrival_ns - p.arrival_ns > KEEP_NS)
        {
            self.points.pop_front();
        }
        self.offset_ns = self.points.iter().map(|p| p.d_ns).min().unwrap_or(d_ns);
        self.fit = self.least_squares();
        why
    }

    fn least_squares(&self) -> Option<(f64, f64, f64)> {
        let (a, b) = (self.points.front()?, self.points.back()?);
        if b.t_us - a.t_us < MIN_FIT_US {
            return None;
        }
        let n = self.points.len() as f64;
        // Relative to the oldest point, to keep the sums small.
        let rel = |p: &Point| ((p.last() - a.last()) as f64, (p.t_us - a.t_us) as f64);
        let (sx, sy) = self
            .points
            .iter()
            .map(rel)
            .fold((0.0, 0.0), |s, p| (s.0 + p.0, s.1 + p.1));
        let (mx, my) = (sx / n, sy / n);
        let (sxy, sxx) = self.points.iter().map(rel).fold((0.0, 0.0), |s, p| {
            (s.0 + (p.0 - mx) * (p.1 - my), s.1 + (p.0 - mx) * (p.0 - mx))
        });
        (sxx > 0.0 && sxy > 0.0).then(|| (a.last() as f64 + mx, a.t_us as f64 + my, sxy / sxx))
    }

    /// Sample period in microseconds.
    pub fn period_us(&self) -> f64 {
        self.fit.map_or(NOMINAL_PERIOD_US, |f| f.2)
    }

    /// Hub time of sample number `n` (0 before the first line).
    pub fn sample_ns(&self, n: u64) -> i64 {
        let Some(newest) = self.points.back() else {
            return 0;
        };
        let (n0, t0, period) =
            self.fit
                .unwrap_or((newest.last() as f64, newest.t_us as f64, NOMINAL_PERIOD_US));
        // Half a period: the mean lateness of the firmware's stamps.
        let t_us = t0 + period * (n as f64 - n0 - 0.5);
        (t_us * 1000.0).round() as i64 + self.offset_ns
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Uniform numbers in [0, 1) (no dependency, the same on every run).
    struct Random(u64);

    impl Random {
        fn next(&mut self) -> f64 {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1);
            (self.0 >> 11) as f64 / (1u64 << 53) as f64
        }
    }

    const RATE: f64 = 103.3;
    const HUB_OFFSET_NS: i64 = 1_800_000_000_000_000_000;
    const BYTES: usize = 380;

    /// How the sender stamps a line: (time of its last sample as stamped, time it is sent), in
    /// device microseconds. Returns the largest and mean error (ms) of the sample times after
    /// 10 s of two minutes, with the line taking 5 to 40 ms longer than its bytes to arrive.
    fn simulate(
        seed: u64,
        mut stamps: impl FnMut(u64, f64, &mut Random) -> (f64, f64),
    ) -> (f64, f64) {
        let mut rng = Random(seed);
        let period_us = 1e6 / RATE;
        let mut clock = Clock::default();
        let (mut worst, mut sum, mut count) = (0.0f64, 0.0, 0u64);
        for n in (24..(120.0 * RATE) as u64).step_by(25) {
            let (t_us, send_us) = stamps(n, period_us, &mut rng);
            let delay_us = 5_000.0 + 35_000.0 * rng.next();
            let arrival_us = send_us + BYTES as f64 * BYTE_NS / 1000.0 + delay_us;
            let arrival_ns = HUB_OFFSET_NS + (arrival_us * 1000.0) as i64;
            assert_eq!(clock.add(n - 24, t_us as u64, BYTES, arrival_ns), None);
            if n as f64 / RATE >= 10.0 {
                for k in n - 24..=n {
                    let truth = HUB_OFFSET_NS + (k as f64 * period_us * 1000.0) as i64;
                    let err = (clock.sample_ns(k) - truth) as f64 / 1e6;
                    worst = worst.max(err.abs());
                    sum += err;
                    count += 1;
                }
            }
        }
        let fs = 1e6 / clock.period_us();
        assert!((fs - RATE).abs() < 0.05, "fitted {fs}");
        (worst, sum / count as f64)
    }

    /// The firmware as esp32/src/bin/main.rs runs: it polls the FIFO every 20 ms (and a little
    /// over), calls the newest sample "now", counts 10 ms back for older ones, and sends a full
    /// line at once.
    #[test]
    fn sample_times_are_within_15_ms_after_10_s() {
        for seed in 1..=20 {
            let mut poll_us = 3_000.0;
            let (worst, mean) = simulate(seed, |n, period_us, rng| {
                while poll_us < n as f64 * period_us {
                    poll_us += 20_000.0 + 1_500.0 * rng.next();
                }
                let newer = (poll_us / period_us) as u64 - n;
                (poll_us - newer as f64 * 10_000.0, poll_us)
            });
            println!("firmware, seed {seed}: worst {worst:.1} ms, mean {mean:+.1} ms");
            assert!(worst < 15.0, "seed {seed}: {worst} ms");
        }
    }

    /// A pessimistic sender that stamps and sends each line up to 20 ms after its last sample.
    /// The hub cannot know that lateness: its mean (10 ms) and the shortest delay (5 ms)
    /// remain, less the half period taken off.
    #[test]
    fn late_time_stamps_stay_in_the_error() {
        for seed in 1..=20 {
            let (worst, mean) = simulate(seed, |n, period_us, rng| {
                let t = n as f64 * period_us + 20_000.0 * rng.next();
                (t, t)
            });
            println!("late, seed {seed}: worst {worst:.1} ms, mean {mean:+.1} ms");
            assert!(worst < 15.0, "seed {seed}: {worst} ms");
        }
    }

    #[test]
    fn nominal_period_until_five_seconds() {
        let mut c = Clock::default();
        c.add(0, 1_000_000, 100, 5_000_000_000);
        let offset = 5_000_000_000 - 1_000_000_000 - (100.0 * BYTE_NS).round() as i64;
        // Half a nominal period earlier than the stamp.
        assert_eq!(c.sample_ns(24), 1_000_000_000 - 4_840_271 + offset);
        let step = c.sample_ns(24) - c.sample_ns(23);
        assert!((step - 9_680_542).abs() <= 1, "{step}");
    }

    /// Line `i` of a board at 100 samples/s, arriving without delay.
    fn add(c: &mut Clock, i: u64, extra_first: u64, extra_us: u64) -> Option<&'static str> {
        let (first, t_us) = (25 * i + extra_first, 250_000 * (i + 1) + extra_us);
        c.add(first, t_us, 0, t_us as i64 * 1000)
    }

    #[test]
    fn segment_rules() {
        let mut c = Clock::default();
        for i in 0..40 {
            assert_eq!(add(&mut c, i, 0, 0), None);
        }
        // Lost samples that were counted: a gap, the same segment.
        assert_eq!(add(&mut c, 40, 300, 3_000_000), None);
        // Time passed that the numbering does not show: the sensor was restarted.
        assert!(add(&mut c, 41, 300, 3_500_000).is_some());
        assert_eq!(add(&mut c, 42, 300, 3_500_000), None);
        // Numbering that runs ahead of the time.
        assert!(add(&mut c, 43, 400, 3_500_000).is_some());
        // The first number goes backwards, then the time does.
        assert!(c.add(0, 90_000_000, 0, 1).is_some());
        assert!(c.add(25, 80_000_000, 0, 2).is_some());
        // Under 100 ms of difference is jitter.
        assert_eq!(c.add(50, 80_330_000, 0, 3), None);
    }
}

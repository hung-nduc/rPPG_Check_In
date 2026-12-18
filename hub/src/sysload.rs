//! The hub process's own CPU and memory use, for `rppg/hub/stats`. Linux only (/proc); other
//! systems report nothing.

#[derive(Default)]
pub struct SysLoad {
    #[cfg(target_os = "linux")]
    last: Option<(std::time::Instant, u64)>,
}

impl SysLoad {
    /// (CPU as % of the whole machine since the last call, resident memory in MB).
    pub fn sample(&mut self) -> (Option<f64>, Option<f64>) {
        #[cfg(target_os = "linux")]
        {
            self.sample_linux()
        }
        #[cfg(not(target_os = "linux"))]
        {
            (None, None)
        }
    }

    #[cfg(target_os = "linux")]
    fn sample_linux(&mut self) -> (Option<f64>, Option<f64>) {
        const TICKS_PER_S: f64 = 100.0; // USER_HZ on Linux
        const PAGE: f64 = 4096.0;
        let stat = std::fs::read_to_string("/proc/self/stat").ok();
        let ticks = stat.and_then(|s| {
            let after = s.rsplit_once(')')?.1;
            let f: Vec<&str> = after.split_whitespace().collect();
            Some(f.get(11)?.parse::<u64>().ok()? + f.get(12)?.parse::<u64>().ok()?)
        });
        let rss = std::fs::read_to_string("/proc/self/statm")
            .ok()
            .and_then(|s| s.split_whitespace().nth(1)?.parse::<f64>().ok())
            .map(|pages| pages * PAGE / 1e6);
        let now = std::time::Instant::now();
        let cpus = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1) as f64;
        let cpu = match (ticks, self.last) {
            (Some(t), Some((then, t_then))) => {
                let secs = now.duration_since(then).as_secs_f64();
                (secs > 0.0).then(|| (t - t_then) as f64 / TICKS_PER_S / secs / cpus * 100.0)
            }
            _ => None,
        };
        if let Some(t) = ticks {
            self.last = Some((now, t));
        }
        (cpu, rss)
    }
}

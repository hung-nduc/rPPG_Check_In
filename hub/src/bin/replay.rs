//! Re-run stored master sessions at other settings (development plan, replay sweeps).
//!
//!   replay <session folder>... --settings base,q70,q50,l2,l3,fps15 [--algo pos] [--out data/results/replay]

use std::path::PathBuf;
use std::time::Instant;

use clap::Parser;
use rppg_hub::replay::{Setting, replay};
use rppg_hub::signal::Algo;

#[derive(Parser)]
#[command(version, about = "Re-run stored masters at other settings")]
struct Args {
    /// Session folders holding frames.bin and frames_meta.csv
    #[arg(required = true)]
    sessions: Vec<PathBuf>,
    /// Comma-separated settings: base, or parts joined by +: qNN, l2, l3, fpsNN
    #[arg(long, default_value = "base")]
    settings: String,
    #[arg(long, default_value = "pos")]
    algo: String,
    #[arg(long, default_value = "data/results/replay")]
    out: PathBuf,
}

fn main() -> anyhow::Result<()> {
    let args = Args::parse();
    let algo = Algo::parse(&args.algo).ok_or_else(|| anyhow::anyhow!("--algo: pos or chrom"))?;
    let settings: Vec<Setting> = args
        .settings
        .split(',')
        .map(|s| Setting::parse(s.trim()))
        .collect::<anyhow::Result<_>>()?;
    for session in &args.sessions {
        let started = Instant::now();
        let results = replay(session, &settings, algo, &args.out)?;
        println!(
            "{} ({:.1} s)",
            session.display(),
            started.elapsed().as_secs_f64()
        );
        println!(
            "  {:<16} {:>7} {:>10} {:>8} {:>8} {:>7}",
            "setting", "frames", "bytes/fr", "windows", "good", "errors"
        );
        for (o, path) in &results {
            let good = o
                .estimates
                .iter()
                .filter(|e| rppg_hub::signal::quality(e.result.snr_db) == "good")
                .count();
            println!(
                "  {:<16} {:>7} {:>10.0} {:>8} {:>8} {:>7}  {}",
                o.setting.name,
                o.frames,
                o.mean_bytes,
                o.estimates.len(),
                good,
                o.errors,
                path.display()
            );
        }
    }
    Ok(())
}

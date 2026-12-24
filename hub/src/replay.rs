//! Replay: re-run a stored master at other settings, as fast as the CPU allows.
//!
//! A setting is `base` or parts joined by `+`:
//!   qNN    decode and re-encode every frame at JPEG quality NN (4:2:0, as Android does)
//!   l2     crop to the points' box plus the L2 margin, re-encoded (at qNN if given, else the
//!          master's own quality): what the phone would have sent at L2
//!   l3     only the region averages, rounded to float32 as in the L3 payload
//!   fpsNN  keep every (30 / NN)th frame
//! `base` decodes the master exactly as received, so it must equal the live run.

use std::fs;
use std::io::{BufReader, Read};
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use jpeg_encoder::{ColorType, Encoder, SamplingFactor};

use crate::proto::{self, Frame};
use crate::regions::{self, Rgb};
use crate::signal::{self, Options, RegionMeans};

pub const L2_MARGIN: usize = 8;

/// A frame's region means (None without a face) and the bytes it would have carried.
type FrameResult = (Option<Vec<Option<[f64; 3]>>>, usize);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    pub name: String,
    pub quality: Option<u8>,
    pub l2: bool,
    pub l3: bool,
    pub keep_every: usize,
}

impl Setting {
    pub fn parse(name: &str) -> Result<Self> {
        let mut s = Setting {
            name: name.to_string(),
            quality: None,
            l2: false,
            l3: false,
            keep_every: 1,
        };
        if name == "base" {
            return Ok(s);
        }
        for part in name.split('+') {
            if let Some(q) = part.strip_prefix('q') {
                let q: u8 = q
                    .parse()
                    .with_context(|| format!("{name}: bad quality {part}"))?;
                if !(1..=100).contains(&q) {
                    bail!("{name}: quality {q} out of 1-100");
                }
                s.quality = Some(q);
            } else if let Some(f) = part.strip_prefix("fps") {
                let f: usize = f
                    .parse()
                    .with_context(|| format!("{name}: bad frame rate {part}"))?;
                if f == 0 || 30 % f != 0 {
                    bail!("{name}: frame rate must divide 30");
                }
                s.keep_every = 30 / f;
            } else if part == "l2" {
                s.l2 = true;
            } else if part == "l3" {
                s.l3 = true;
            } else {
                bail!("{name}: unknown part {part:?} (use qNN, l2, l3, fpsNN or base)");
            }
        }
        if s.l2 && s.l3 {
            bail!("{name}: l2 and l3 together make no sense");
        }
        Ok(s)
    }
}

/// One stored frame: the parsed message and its hub-clock capture time.
pub struct Stored {
    pub frame: Frame,
    pub t_hub_ns: i64,
}

/// Reads frames.bin with the hub-clock times from frames_meta.csv (row i is message i).
pub fn read_master(session: &Path) -> Result<Vec<Stored>> {
    let meta = fs::read_to_string(session.join("frames_meta.csv")).context("frames_meta.csv")?;
    let mut lines = meta.lines();
    let header: Vec<&str> = lines
        .next()
        .context("empty frames_meta.csv")?
        .split(',')
        .collect();
    let col = header
        .iter()
        .position(|h| *h == "t0_hub_ns")
        .context("no t0_hub_ns column")?;
    let times: Vec<Option<i64>> = lines
        .map(|l| l.split(',').nth(col).and_then(|c| c.parse().ok()))
        .collect();

    let mut r = BufReader::new(fs::File::open(session.join("frames.bin")).context("frames.bin")?);
    let mut out = Vec::new();
    let mut len = [0u8; 4];
    loop {
        match r.read_exact(&mut len) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(e) => return Err(e.into()),
        }
        let mut msg = vec![0u8; u32::from_le_bytes(len) as usize];
        r.read_exact(&mut msg).context("truncated frames.bin")?;
        let frame = proto::parse(&msg)?;
        let i = out.len();
        let t_hub_ns = times
            .get(i)
            .copied()
            .flatten()
            .unwrap_or(frame.t0_capture_ns);
        out.push(Stored { frame, t_hub_ns });
    }
    if out.len() != times.len() {
        bail!(
            "frames.bin has {} messages but frames_meta.csv {} rows",
            out.len(),
            times.len()
        );
    }
    Ok(out)
}

pub fn encode_jpeg(img: &Rgb, quality: u8) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut enc = Encoder::new(&mut out, quality);
    enc.set_sampling_factor(SamplingFactor::F_2_2);
    enc.encode(
        &img.data,
        img.width as u16,
        img.height as u16,
        ColorType::Rgb,
    )?;
    Ok(out)
}

/// The L2 crop box (x0, y0, x1, y1): all points plus the margin, clipped to the image.
pub fn crop_box(
    points: &[(u16, u16)],
    width: usize,
    height: usize,
) -> (usize, usize, usize, usize) {
    let xs = points.iter().map(|p| p.0 as usize);
    let ys = points.iter().map(|p| p.1 as usize);
    let (x0, x1) = (xs.clone().min().unwrap_or(0), xs.max().unwrap_or(0));
    let (y0, y1) = (ys.clone().min().unwrap_or(0), ys.max().unwrap_or(0));
    (
        x0.saturating_sub(L2_MARGIN),
        y0.saturating_sub(L2_MARGIN),
        (x1 + L2_MARGIN + 1).min(width),
        (y1 + L2_MARGIN + 1).min(height),
    )
}

/// What one frame would have given at this setting: region means and the bytes it would carry.
fn frame_at(setting: &Setting, f: &Frame, sizes: &[usize]) -> Result<FrameResult> {
    let untouched = setting.quality.is_none() && !setting.l2 && !setting.l3;
    if untouched || !f.face() || f.level == 3 {
        if !untouched && f.level == 3 {
            bail!("an L3 master cannot be replayed at other settings");
        }
        return Ok((regions::frame_means(f, sizes)?, f.payload.len()));
    }
    let img = Rgb::decode_jpeg(&f.payload)?;
    let outlines = regions::outlines(&f.points, sizes);
    let offset = if f.level == 2 {
        (f.crop_x, f.crop_y)
    } else {
        (0, 0)
    };
    if setting.l3 {
        let means = regions::region_means(&img, &outlines, offset);
        // Through f32, as the L3 payload carries them.
        let means = means
            .into_iter()
            .map(|m| m.map(|v| [v[0] as f32 as f64, v[1] as f32 as f64, v[2] as f32 as f64]));
        return Ok((Some(means.collect()), 16 * sizes.len()));
    }
    let q = setting.quality.unwrap_or(f.jpeg_quality.max(1));
    let (img, offset) = if setting.l2 && f.level == 1 {
        let (x0, y0, x1, y1) = crop_box(&f.points, img.width, img.height);
        (img.crop(x0, y0, x1, y1), (x0 as u16, y0 as u16))
    } else {
        (img, offset)
    };
    let jpeg = encode_jpeg(&img, q)?;
    let again = Rgb::decode_jpeg(&jpeg)?;
    let means = regions::region_means(&again, &outlines, offset);
    Ok((
        Some(
            means
                .into_iter()
                .map(|m| m.map(|v| [v[0], v[1], v[2]]))
                .collect(),
        ),
        jpeg.len(),
    ))
}

pub struct Outcome {
    pub setting: Setting,
    pub options: Options,
    pub estimates: Vec<signal::Estimate>,
    pub frames: usize,
    pub mean_bytes: f64,
    pub errors: usize,
}

/// Runs one setting over a master.
pub fn run_setting(master: &[Stored], setting: &Setting, opt: impl Into<Options>) -> Outcome {
    let opt = opt.into();
    let (names, sizes): (Vec<String>, Vec<usize>) = regions::region_sizes().into_iter().unzip();
    let mut t = Vec::new();
    let mut cols: Vec<Vec<[f64; 3]>> = vec![vec![]; names.len()];
    let (mut bytes, mut errors) = (0usize, 0usize);
    for s in master.iter().step_by(setting.keep_every) {
        let means = match frame_at(setting, &s.frame, &sizes) {
            Ok((m, b)) => {
                bytes += b;
                m
            }
            Err(_) => {
                errors += 1;
                None
            }
        };
        t.push(s.t_hub_ns);
        for (k, col) in cols.iter_mut().enumerate() {
            col.push(means.as_ref().and_then(|m| m[k]).unwrap_or([f64::NAN; 3]));
        }
    }
    // Capture order, as the live chain and the Python reference keep it.
    let mut order: Vec<usize> = (0..t.len()).collect();
    order.sort_by_key(|&i| t[i]);
    let t_sorted: Vec<i64> = order.iter().map(|&i| t[i]).collect();
    let means: Vec<RegionMeans> = names
        .into_iter()
        .zip(cols)
        .map(|(n, c)| (n, order.iter().map(|&i| c[i]).collect()))
        .collect();
    let (_, estimates) = signal::run(&t_sorted, &means, opt);
    let frames = t.len();
    Outcome {
        setting: setting.clone(),
        options: opt,
        estimates,
        frames,
        mean_bytes: bytes as f64 / frames.max(1) as f64,
        errors,
    }
}

fn opt_cell(v: Option<f64>) -> String {
    v.map_or(String::new(), |x| format!("{x}"))
}

/// The columns `raw_bpm` and `agree` are there only when `opt` has that step on.
pub fn estimates_csv(estimates: &[signal::Estimate], opt: impl Into<Options>) -> String {
    let opt = opt.into();
    let mut s = String::from("t_end_ms,bpm,snr_db,quality,regions,weights");
    if opt.track {
        s += ",raw_bpm";
    }
    if opt.agree {
        s += ",agree";
    }
    s += "\n";
    for e in estimates {
        let r = &e.result;
        s += &format!(
            "{},{},{},{},{},{}",
            e.t_end_ms,
            opt_cell(r.bpm),
            opt_cell(r.snr_db),
            r.quality(),
            r.regions.join("+"),
            r.weights
                .iter()
                .map(|w| format!("{w:.6}"))
                .collect::<Vec<_>>()
                .join("+"),
        );
        if opt.track {
            s += &format!(",{}", opt_cell(r.raw_bpm));
        }
        if opt.agree {
            s += &format!(",{}", r.agree.map_or(String::new(), |a| a.to_string()));
        }
        s += "\n";
    }
    s
}

/// Replays a session at every setting, in parallel; writes [`write_outcome`]'s files.
pub fn replay(
    session: &Path,
    settings: &[Setting],
    opt: impl Into<Options>,
    out: &Path,
) -> Result<Vec<(Outcome, PathBuf)>> {
    let opt = opt.into();
    let master = read_master(session)?;
    let name = session
        .file_name()
        .and_then(|n| n.to_str())
        .context("session folder name")?
        .to_string();
    let outcomes: Vec<Outcome> = std::thread::scope(|scope| {
        let handles: Vec<_> = settings
            .iter()
            .map(|s| scope.spawn(|| run_setting(&master, s, opt)))
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("replay thread"))
            .collect()
    });
    let mut written = Vec::new();
    for o in outcomes {
        let path = write_outcome(&o, &name, out)?;
        written.push((o, path));
    }
    Ok(written)
}

/// Writes one setting's estimates to `<out>/<setting>/<session>.csv` and returns the path. With
/// optional steps on, the folder is `<setting>_track`, `_agree` or `_track_agree`, so the result
/// without them is not overwritten.
pub fn write_outcome(o: &Outcome, session_name: &str, out: &Path) -> Result<PathBuf> {
    let mut folder = o.setting.name.clone();
    if o.options.track {
        folder += "_track";
    }
    if o.options.agree {
        folder += "_agree";
    }
    let dir = out.join(folder);
    fs::create_dir_all(&dir)?;
    let path = dir.join(format!("{session_name}.csv"));
    fs::write(&path, estimates_csv(&o.estimates, o.options))?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signal::Algo;

    #[test]
    fn settings_parse() {
        let s = Setting::parse("q70+fps15").unwrap();
        assert_eq!(
            (s.quality, s.keep_every, s.l2, s.l3),
            (Some(70), 2, false, false)
        );
        assert!(Setting::parse("l3").unwrap().l3);
        assert!(Setting::parse("fps7").is_err());
        assert!(Setting::parse("l2+l3").is_err());
        assert!(Setting::parse("x").is_err());
    }

    #[test]
    fn crop_box_matches_the_phone() {
        assert_eq!(
            crop_box(&[(100, 50), (200, 150)], 640, 480),
            (92, 42, 209, 159)
        );
        assert_eq!(crop_box(&[(3, 3), (635, 475)], 640, 480), (0, 0, 640, 480));
    }

    #[test]
    fn optional_steps_get_their_own_columns_and_folder() {
        let out = std::env::temp_dir().join(format!("rppg-replay-opt-{}", std::process::id()));
        let _ = fs::remove_dir_all(&out);
        let opt = Options {
            algo: Algo::Pos,
            track: true,
            agree: true,
        };
        let o = run_setting(&[], &Setting::parse("base").unwrap(), opt);
        let path = write_outcome(&o, "S1", &out).unwrap();
        assert_eq!(path, out.join("base_track_agree").join("S1.csv"));
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            "t_end_ms,bpm,snr_db,quality,regions,weights,raw_bpm,agree\n"
        );
        assert_eq!(
            estimates_csv(&[], Algo::Pos),
            "t_end_ms,bpm,snr_db,quality,regions,weights\n"
        );
        fs::remove_dir_all(out).unwrap();
    }

    /// A pulsing master built from the L1 test vector: every setting finds the rate.
    #[test]
    fn synthetic_master_at_every_setting() {
        let raw = fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../test-vectors/l1.bin"
        ))
        .unwrap();
        let base = proto::parse(&raw).unwrap();
        let img = Rgb::decode_jpeg(&base.payload).unwrap();
        let mut master = Vec::new();
        let bpm = 84.0;
        for i in 0..(18 * 30) {
            let t = i as f64 / 30.0;
            let pulse = (2.0 * std::f64::consts::PI * bpm / 60.0 * t).sin();
            let gain = [
                1.0 + 0.004 * pulse,
                1.0 + 0.012 * pulse,
                1.0 + 0.005 * pulse,
            ];
            let data = img
                .data
                .as_chunks::<3>()
                .0
                .iter()
                .flat_map(|p| {
                    (0..3).map(move |c| (p[c] as f64 * gain[c]).round().clamp(0.0, 255.0) as u8)
                })
                .collect();
            let frame_img = Rgb {
                width: img.width,
                height: img.height,
                data,
            };
            let mut f = base.clone();
            f.seq = i;
            f.payload = encode_jpeg(&frame_img, 95).unwrap();
            f.jpeg_quality = 95;
            master.push(Stored {
                frame: f,
                t_hub_ns: 1_000_000_000_000 + (t * 1e9) as i64,
            });
        }
        for name in ["base", "q50", "l2", "l3", "fps15"] {
            let o = run_setting(&master, &Setting::parse(name).unwrap(), Algo::Pos);
            assert_eq!(o.errors, 0);
            let last = o.estimates.last().unwrap().result.bpm.unwrap();
            assert!((last - bpm).abs() < 1.5, "{name}: {last}");
            if name == "l3" {
                assert_eq!(o.mean_bytes, 48.0);
            }
        }
    }
}

//! Region polygons, skin mask and colour averages (docs/PROTOCOL.md sections 6 and 7), the same
//! rules as analysis/rppg_ref/regions.py and the phone's Protocol.kt.

use anyhow::{Context, Result, bail};
use zune_core::bytestream::ZCursor;
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

use crate::proto::Frame;

pub const MIN_SKIN_SHARE: f64 = 0.30;

/// The region outlines of docs/regions.json, compiled into the hub so it always matches.
pub const REGIONS_JSON: &str = include_str!("../../docs/regions.json");

pub fn region_sizes() -> Vec<(String, usize)> {
    let v: serde_json::Value = serde_json::from_str(REGIONS_JSON).expect("regions.json");
    v["regions"]
        .as_array()
        .expect("regions")
        .iter()
        .map(|r| {
            (
                r["name"].as_str().unwrap().to_string(),
                r["points"].as_array().unwrap().len(),
            )
        })
        .collect()
}

/// An RGB image, 3 bytes per pixel, rows top to bottom.
pub struct Rgb {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl Rgb {
    pub fn decode_jpeg(jpeg: &[u8]) -> Result<Self> {
        let opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
        let mut d = JpegDecoder::new_with_options(ZCursor::new(jpeg), opts);
        let data = d.decode().map_err(|e| anyhow::anyhow!("JPEG: {e:?}"))?;
        let (width, height) = d.dimensions().context("JPEG without size")?;
        if data.len() != width * height * 3 {
            bail!("JPEG decoded to {} bytes for {width}x{height}", data.len());
        }
        Ok(Self {
            width,
            height,
            data,
        })
    }

    pub fn crop(&self, x0: usize, y0: usize, x1: usize, y1: usize) -> Self {
        let (w, h) = (x1 - x0, y1 - y0);
        let mut data = Vec::with_capacity(w * h * 3);
        for y in y0..y1 {
            let row = (y * self.width + x0) * 3;
            data.extend_from_slice(&self.data[row..row + w * 3]);
        }
        Self {
            width: w,
            height: h,
            data,
        }
    }
}

/// Pixels whose centre (x + 0.5, y + 0.5) lies inside the polygon, even-odd rule.
pub fn polygon_mask(points: &[(f64, f64)], width: usize, height: usize) -> Vec<bool> {
    let mut mask = vec![false; width * height];
    let n = points.len();
    if n < 3 || width == 0 || height == 0 {
        return mask;
    }
    let y_min = points.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let y_max = points.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    let y_lo = (y_min.floor() as i64).max(0);
    let y_hi = (y_max.ceil() as i64).min(height as i64 - 1);
    let mut xs: Vec<f64> = Vec::with_capacity(8);
    for y in y_lo..=y_hi {
        let yc = y as f64 + 0.5;
        xs.clear();
        for i in 0..n {
            let (x1, y1) = points[i];
            let (x2, y2) = points[(i + 1) % n];
            if (y1 <= yc) != (y2 <= yc) {
                xs.push(x1 + (yc - y1) * (x2 - x1) / (y2 - y1));
            }
        }
        xs.sort_by(f64::total_cmp);
        for pair in xs.as_chunks::<2>().0 {
            let start = ((pair[0] - 0.5).ceil() as i64).max(0);
            let stop = ((pair[1] - 0.5).ceil() as i64).min(width as i64);
            for x in start..stop {
                mask[y as usize * width + x as usize] = true;
            }
        }
    }
    mask
}

/// YCrCb skin rule (Chai and Ngan 1999), in f32 as the other three implementations.
pub fn is_skin(r: u8, g: u8, b: u8) -> bool {
    let (r, g, b) = (r as f32, g as f32, b as f32);
    let y = 0.299 * r + 0.587 * g + 0.114 * b;
    let cr = 0.713 * (r - y) + 128.0;
    let cb = 0.564 * (b - y) + 128.0;
    (133.0..=173.0).contains(&cr) && (77.0..=127.0).contains(&cb)
}

/// Mean R, G, B and skin pixel count per outline; `offset` places the image in the full frame.
/// A region with under 30 % skin pixels gives `None`.
pub fn region_means(
    img: &Rgb,
    outlines: &[Vec<(f64, f64)>],
    offset: (u16, u16),
) -> Vec<Option<[f64; 4]>> {
    outlines
        .iter()
        .map(|outline| {
            let local: Vec<(f64, f64)> = outline
                .iter()
                .map(|(x, y)| (x - offset.0 as f64, y - offset.1 as f64))
                .collect();
            let inside = polygon_mask(&local, img.width, img.height);
            let (mut total, mut count) = (0usize, 0usize);
            let mut sum = [0f64; 3];
            for (i, _) in inside.iter().enumerate().filter(|(_, m)| **m) {
                total += 1;
                let p = &img.data[i * 3..i * 3 + 3];
                if is_skin(p[0], p[1], p[2]) {
                    count += 1;
                    for c in 0..3 {
                        sum[c] += p[c] as f64;
                    }
                }
            }
            if count == 0 || (count as f64) < MIN_SKIN_SHARE * total as f64 {
                None
            } else {
                let n = count as f64;
                Some([sum[0] / n, sum[1] / n, sum[2] / n, n])
            }
        })
        .collect()
}

/// Splits a frame's flat point list into one outline per region.
pub fn outlines(points: &[(u16, u16)], sizes: &[usize]) -> Vec<Vec<(f64, f64)>> {
    let mut out = Vec::with_capacity(sizes.len());
    let mut i = 0;
    for &n in sizes {
        out.push(
            points[i..(i + n).min(points.len())]
                .iter()
                .map(|&(x, y)| (x as f64, y as f64))
                .collect(),
        );
        i += n;
    }
    out
}

/// The region averages of one received frame: decoded JPEG for L1 and L2, the payload for L3.
/// `None` without a face; a region with too little skin is `None` inside.
pub fn frame_means(f: &Frame, sizes: &[usize]) -> Result<Option<Vec<Option<[f64; 3]>>>> {
    if !f.face() {
        return Ok(None);
    }
    if f.level == 3 {
        let m = f.l3_means()?;
        return Ok(Some(
            m.iter()
                .map(|r| (r.count > 0).then_some([r.r as f64, r.g as f64, r.b as f64]))
                .collect(),
        ));
    }
    if f.points.len() != sizes.iter().sum::<usize>() {
        bail!(
            "frame {} has {} points, expected {}",
            f.seq,
            f.points.len(),
            sizes.iter().sum::<usize>()
        );
    }
    let img = Rgb::decode_jpeg(&f.payload)?;
    let offset = if f.level == 2 {
        (f.crop_x, f.crop_y)
    } else {
        (0, 0)
    };
    let means = region_means(&img, &outlines(&f.points, sizes), offset);
    Ok(Some(
        means
            .into_iter()
            .map(|m| m.map(|v| [v[0], v[1], v[2]]))
            .collect(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto;

    #[test]
    fn mask_uses_pixel_centres() {
        let m = polygon_mask(&[(1.0, 1.0), (3.0, 1.0), (3.0, 3.0), (1.0, 3.0)], 5, 5);
        assert_eq!(m.iter().filter(|x| **x).count(), 4);
        assert!(m[6] && m[7] && m[11] && m[12]);
        let m = polygon_mask(&[(-5.0, -5.0), (10.0, 2.0), (2.0, 10.0)], 4, 4);
        assert_eq!(m.len(), 16);
    }

    #[test]
    fn skin_rule_matches_python() {
        assert!(is_skin(196, 140, 118));
        assert!(!is_skin(40, 60, 200));
    }

    #[test]
    fn decoded_vectors_match_python_means() {
        let golden: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(concat!(
                env!("CARGO_MANIFEST_DIR"),
                "/tests/golden/synthetic/vector_means.json"
            ))
            .unwrap(),
        )
        .unwrap();
        let sizes: Vec<usize> = region_sizes().iter().map(|r| r.1).collect();
        for level in [1, 2] {
            let raw = std::fs::read(format!(
                "{}/../test-vectors/l{level}.bin",
                env!("CARGO_MANIFEST_DIR")
            ))
            .unwrap();
            let f = proto::parse(&raw).unwrap();
            let img = Rgb::decode_jpeg(&f.payload).unwrap();
            let offset = if level == 2 {
                (f.crop_x, f.crop_y)
            } else {
                (0, 0)
            };
            let mine = region_means(&img, &outlines(&f.points, &sizes), offset);
            for (m, want) in mine
                .iter()
                .zip(golden[format!("l{level}")].as_array().unwrap())
            {
                let m = m.unwrap();
                // Different JPEG decoders round a little differently; averages over thousands
                // of pixels must still agree closely, and the pixel count almost exactly.
                for c in 0..3 {
                    let w = want[c].as_f64().unwrap();
                    assert!(
                        (m[c] - w).abs() < 0.3,
                        "L{level} channel {c}: {} vs {w}",
                        m[c]
                    );
                }
                let wc = want[3].as_f64().unwrap();
                assert!(
                    (m[3] - wc).abs() <= wc * 0.01,
                    "L{level} count {} vs {wc}",
                    m[3]
                );
            }
        }
    }

    #[test]
    fn l3_payload_is_read_not_decoded() {
        let raw = std::fs::read(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../test-vectors/l3.bin"
        ))
        .unwrap();
        let f = proto::parse(&raw).unwrap();
        let means = frame_means(&f, &[10, 10, 10]).unwrap().unwrap();
        assert!((means[0].unwrap()[0] - 195.88).abs() < 0.01);
    }
}

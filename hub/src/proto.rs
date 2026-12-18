//! Frame messages, version 1: read and write exactly as docs/PROTOCOL.md section 3 says.

use std::fmt;

pub const MAGIC: [u8; 2] = *b"RP";
pub const VERSION: u8 = 1;
pub const HEADER_LEN: usize = 40;
pub const FLAG_FACE: u8 = 0x01;
pub const FLAG_LOCKED: u8 = 0x02;
pub const L3_PAYLOAD_LEN: usize = 48;

#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub version: u8,
    pub level: u8,
    pub seq: u32,
    pub t0_capture_ns: i64,
    pub t1_points_ns: i64,
    pub t2_send_ns: i64,
    pub width: u16,
    pub height: u16,
    pub jpeg_quality: u8,
    pub flags: u8,
    pub points: Vec<(u16, u16)>,
    pub crop_x: u16,
    pub crop_y: u16,
    pub payload: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProtoError {
    TooShort(usize),
    BadMagic,
    BadVersion(u8),
    BadLevel(u8),
    NotL3,
}

impl fmt::Display for ProtoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooShort(n) => write!(f, "message too short ({n} bytes)"),
            Self::BadMagic => write!(f, "bad magic"),
            Self::BadVersion(v) => write!(f, "unsupported version {v}"),
            Self::BadLevel(l) => write!(f, "bad level {l}"),
            Self::NotL3 => write!(f, "not an L3 payload"),
        }
    }
}

impl std::error::Error for ProtoError {}

/// Mean colour of one region, from an L3 payload.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RegionMean {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub count: u32,
}

impl Frame {
    pub fn face(&self) -> bool {
        self.flags & FLAG_FACE != 0
    }

    pub fn locked(&self) -> bool {
        self.flags & FLAG_LOCKED != 0
    }

    /// The three region averages of an L3 payload, in docs/regions.json order.
    pub fn l3_means(&self) -> Result<[RegionMean; 3], ProtoError> {
        if self.level != 3 || self.payload.len() != L3_PAYLOAD_LEN {
            return Err(ProtoError::NotL3);
        }
        let p = &self.payload;
        let f = |i: usize| f32::from_le_bytes(p[i..i + 4].try_into().unwrap());
        let u = |i: usize| u32::from_le_bytes(p[i..i + 4].try_into().unwrap());
        Ok(std::array::from_fn(|k| {
            let o = k * 16;
            RegionMean {
                r: f(o),
                g: f(o + 4),
                b: f(o + 8),
                count: u(o + 12),
            }
        }))
    }
}

struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let out = self.buf[self.pos..self.pos + N].try_into().unwrap();
        self.pos += N;
        out
    }
    fn u8(&mut self) -> u8 {
        self.take::<1>()[0]
    }
    fn u16(&mut self) -> u16 {
        u16::from_le_bytes(self.take())
    }
    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take())
    }
    fn i64(&mut self) -> i64 {
        i64::from_le_bytes(self.take())
    }
}

/// Read one binary message.
pub fn parse(msg: &[u8]) -> Result<Frame, ProtoError> {
    if msg.len() < HEADER_LEN + 4 {
        return Err(ProtoError::TooShort(msg.len()));
    }
    let mut r = Reader { buf: msg, pos: 0 };
    if r.take::<2>() != MAGIC {
        return Err(ProtoError::BadMagic);
    }
    let version = r.u8();
    if version != VERSION {
        return Err(ProtoError::BadVersion(version));
    }
    let level = r.u8();
    if !(1..=3).contains(&level) {
        return Err(ProtoError::BadLevel(level));
    }
    let seq = r.u32();
    let t0_capture_ns = r.i64();
    let t1_points_ns = r.i64();
    let t2_send_ns = r.i64();
    let width = r.u16();
    let height = r.u16();
    let jpeg_quality = r.u8();
    let flags = r.u8();
    let n = r.u16() as usize;
    if msg.len() < HEADER_LEN + 4 * n + 4 {
        return Err(ProtoError::TooShort(msg.len()));
    }
    let points = (0..n).map(|_| (r.u16(), r.u16())).collect();
    let crop_x = r.u16();
    let crop_y = r.u16();
    Ok(Frame {
        version,
        level,
        seq,
        t0_capture_ns,
        t1_points_ns,
        t2_send_ns,
        width,
        height,
        jpeg_quality,
        flags,
        points,
        crop_x,
        crop_y,
        payload: msg[r.pos..].to_vec(),
    })
}

/// Build the binary message for one frame (used by replay and tests).
pub fn pack(f: &Frame) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN + 4 * f.points.len() + 4 + f.payload.len());
    out.extend_from_slice(&MAGIC);
    out.push(f.version);
    out.push(f.level);
    out.extend_from_slice(&f.seq.to_le_bytes());
    out.extend_from_slice(&f.t0_capture_ns.to_le_bytes());
    out.extend_from_slice(&f.t1_points_ns.to_le_bytes());
    out.extend_from_slice(&f.t2_send_ns.to_le_bytes());
    out.extend_from_slice(&f.width.to_le_bytes());
    out.extend_from_slice(&f.height.to_le_bytes());
    out.push(f.jpeg_quality);
    out.push(f.flags);
    out.extend_from_slice(&(f.points.len() as u16).to_le_bytes());
    for (x, y) in &f.points {
        out.extend_from_slice(&x.to_le_bytes());
        out.extend_from_slice(&y.to_le_bytes());
    }
    out.extend_from_slice(&f.crop_x.to_le_bytes());
    out.extend_from_slice(&f.crop_y.to_le_bytes());
    out.extend_from_slice(&f.payload);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::path::PathBuf;

    fn vectors() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../test-vectors")
    }

    fn sha256_hex(data: &[u8]) -> String {
        // Small SHA-256, so the tests need no extra crate.
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4,
            0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe,
            0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f,
            0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7,
            0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc,
            0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
            0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116,
            0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7,
            0xc67178f2,
        ];
        let mut h: [u32; 8] = [
            0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
            0x5be0cd19,
        ];
        let mut m = data.to_vec();
        m.push(0x80);
        while m.len() % 64 != 56 {
            m.push(0);
        }
        m.extend_from_slice(&((data.len() as u64) * 8).to_be_bytes());
        for chunk in m.chunks(64) {
            let mut w = [0u32; 64];
            for i in 0..16 {
                w[i] = u32::from_be_bytes(chunk[4 * i..4 * i + 4].try_into().unwrap());
            }
            for i in 16..64 {
                let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
                let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
                w[i] = w[i - 16]
                    .wrapping_add(s0)
                    .wrapping_add(w[i - 7])
                    .wrapping_add(s1);
            }
            let mut v = h;
            for i in 0..64 {
                let s1 = v[4].rotate_right(6) ^ v[4].rotate_right(11) ^ v[4].rotate_right(25);
                let ch = (v[4] & v[5]) ^ (!v[4] & v[6]);
                let t1 = v[7]
                    .wrapping_add(s1)
                    .wrapping_add(ch)
                    .wrapping_add(K[i])
                    .wrapping_add(w[i]);
                let s0 = v[0].rotate_right(2) ^ v[0].rotate_right(13) ^ v[0].rotate_right(22);
                let maj = (v[0] & v[1]) ^ (v[0] & v[2]) ^ (v[1] & v[2]);
                let t2 = s0.wrapping_add(maj);
                v = [
                    t1.wrapping_add(t2),
                    v[0],
                    v[1],
                    v[2],
                    v[3].wrapping_add(t1),
                    v[4],
                    v[5],
                    v[6],
                ];
            }
            for i in 0..8 {
                h[i] = h[i].wrapping_add(v[i]);
            }
        }
        h.iter().map(|x| format!("{x:08x}")).collect()
    }

    #[test]
    fn sha256_known_answer() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    fn check_vector(level: u8) {
        let msg = std::fs::read(vectors().join(format!("l{level}.bin"))).unwrap();
        let want: Value = serde_json::from_str(
            &std::fs::read_to_string(vectors().join(format!("l{level}.json"))).unwrap(),
        )
        .unwrap();
        let f = parse(&msg).unwrap();
        let num = |k: &str| want[k].as_i64().unwrap();
        assert_eq!(msg.len() as i64, num("message_len"));
        assert_eq!(f.version as i64, num("version"));
        assert_eq!(f.level as i64, num("level"));
        assert_eq!(f.seq as i64, num("seq"));
        assert_eq!(f.t0_capture_ns, num("t0_capture_ns"));
        assert_eq!(f.t1_points_ns, num("t1_points_ns"));
        assert_eq!(f.t2_send_ns, num("t2_send_ns"));
        assert_eq!(f.width as i64, num("width"));
        assert_eq!(f.height as i64, num("height"));
        assert_eq!(f.jpeg_quality as i64, num("jpeg_quality"));
        assert_eq!(f.flags as i64, num("flags"));
        assert_eq!(f.crop_x as i64, num("crop_x"));
        assert_eq!(f.crop_y as i64, num("crop_y"));
        let points: Vec<(u16, u16)> = want["points"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| (p[0].as_u64().unwrap() as u16, p[1].as_u64().unwrap() as u16))
            .collect();
        assert_eq!(f.points, points);
        assert_eq!(f.payload.len() as i64, num("payload_len"));
        assert_eq!(
            sha256_hex(&f.payload),
            want["payload_sha256"].as_str().unwrap()
        );
        assert_eq!(pack(&f), msg, "pack must give back the same bytes");
        if level == 3 {
            let means = f.l3_means().unwrap();
            for (m, w) in means.iter().zip(want["l3_means"].as_array().unwrap()) {
                assert!((m.r as f64 - w[0].as_f64().unwrap()).abs() < 1e-3);
                assert!((m.g as f64 - w[1].as_f64().unwrap()).abs() < 1e-3);
                assert!((m.b as f64 - w[2].as_f64().unwrap()).abs() < 1e-3);
                assert_eq!(m.count as u64, w[3].as_u64().unwrap());
            }
        } else {
            assert_eq!(&f.payload[..2], &[0xFF, 0xD8], "JPEG start marker");
        }
    }

    #[test]
    fn vector_l1() {
        check_vector(1);
    }

    #[test]
    fn vector_l2() {
        check_vector(2);
    }

    #[test]
    fn vector_l3() {
        check_vector(3);
    }

    #[test]
    fn rejects_malformed() {
        let ok = std::fs::read(vectors().join("l3.bin")).unwrap();
        assert_eq!(parse(&ok[..20]), Err(ProtoError::TooShort(20)));
        let mut bad = ok.clone();
        bad[0] = b'X';
        assert_eq!(parse(&bad), Err(ProtoError::BadMagic));
        let mut bad = ok.clone();
        bad[2] = 2;
        assert_eq!(parse(&bad), Err(ProtoError::BadVersion(2)));
        let mut bad = ok.clone();
        bad[3] = 4;
        assert_eq!(parse(&bad), Err(ProtoError::BadLevel(4)));
        let mut bad = ok[..44].to_vec();
        bad[38] = 5; // claims 5 points that are not there
        assert!(matches!(parse(&bad), Err(ProtoError::TooShort(_))));
    }

    #[test]
    fn no_face_round_trip() {
        let f = Frame {
            version: 1,
            level: 1,
            seq: 9,
            t0_capture_ns: -1,
            t1_points_ns: 0,
            t2_send_ns: 1,
            width: 640,
            height: 480,
            jpeg_quality: 95,
            flags: 0,
            points: vec![],
            crop_x: 0,
            crop_y: 0,
            payload: vec![],
        };
        let msg = pack(&f);
        assert_eq!(msg.len(), 44);
        assert_eq!(parse(&msg).unwrap(), f);
        assert!(!f.face());
    }
}

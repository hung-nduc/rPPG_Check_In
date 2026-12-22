//! The firmware's serial lines (docs/ESP32-PLAN.md, "Serial line format"; sent by
//! esp32/src/lib.rs): splitting the byte stream and checking each line.

/// Samples in one `P` line.
pub const BATCH: usize = 25;
/// The longest line the firmware can print is about 400 bytes.
pub const MAX_LINE: usize = 512;

#[derive(Debug, Clone, PartialEq)]
pub struct Batch {
    /// Sample number of the first pair; lost samples use up numbers.
    pub first: u64,
    /// ESP32 time of the last pair, microseconds since it started.
    pub t_us: u64,
    /// Samples lost since the ESP32 started.
    pub lost: u64,
    pub red: Vec<u32>,
    pub ir: Vec<u32>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Samples(Batch),
    /// A `#` line, for people.
    Text(String),
    /// Anything else: boot messages, a cut line, a wrong check sum or pair count.
    Damaged,
}

/// One line without its newline.
pub fn parse(line: &[u8]) -> Line {
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    if line.starts_with(b"#") {
        return Line::Text(String::from_utf8_lossy(line).into_owned());
    }
    batch(line).map_or(Line::Damaged, Line::Samples)
}

fn batch(line: &[u8]) -> Option<Batch> {
    let (body, sum) = std::str::from_utf8(line).ok()?.rsplit_once('*')?;
    if sum.len() != 2 || u8::from_str_radix(sum, 16).ok()? != body.bytes().fold(0, |a, b| a ^ b) {
        return None;
    }
    let mut fields = body.strip_prefix("P,")?.splitn(5, ',');
    let mut number = || fields.next()?.parse::<u64>().ok();
    let (_seq, first, t_us, lost) = (number()?, number()?, number()?, number()?);
    // Far beyond any real run; keeps the clock arithmetic in range.
    if first >= 1 << 40 || t_us >= 1 << 50 {
        return None;
    }
    let (mut red, mut ir) = (Vec::with_capacity(BATCH), Vec::with_capacity(BATCH));
    for pair in fields.next()?.split(';') {
        let (r, i) = pair.split_once(':')?;
        red.push(r.parse().ok()?);
        ir.push(i.parse().ok()?);
    }
    (red.len() == BATCH).then_some(Batch {
        first,
        t_us,
        lost,
        red,
        ir,
    })
}

/// Collects bytes into lines, holding at most [`MAX_LINE`] of them.
#[derive(Default)]
pub struct LineBuffer {
    buf: Vec<u8>,
    /// Inside a line that was too long: skip up to its newline.
    skipping: bool,
}

impl LineBuffer {
    /// Calls `line` for every completed line (without the newline); None for one that was too
    /// long to keep.
    pub fn push(&mut self, bytes: &[u8], mut line: impl FnMut(Option<&[u8]>)) {
        for &b in bytes {
            if b == b'\n' {
                line((!self.skipping).then_some(&self.buf[..]));
                self.buf.clear();
                self.skipping = false;
            } else if !self.skipping {
                if self.buf.len() < MAX_LINE {
                    self.buf.push(b);
                } else {
                    self.buf.clear();
                    self.skipping = true;
                }
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A line as the firmware writes it, without the newline.
    pub(crate) fn sample_line(first: u64, t_us: u64, lost: u64, ir: &[u32]) -> String {
        let pairs: Vec<String> = ir.iter().map(|x| format!("{}:{x}", x / 2)).collect();
        let body = format!("P,{},{first},{t_us},{lost},{}", first / 25, pairs.join(";"));
        let sum = body.bytes().fold(0u8, |a, b| a ^ b);
        format!("{body}*{sum:02X}")
    }

    #[test]
    fn a_good_line_is_read() {
        let ir: Vec<u32> = (100..125).collect();
        let text = sample_line(50, 726_000, 3, &ir) + "\r";
        let Line::Samples(b) = parse(text.as_bytes()) else {
            panic!("not samples");
        };
        assert_eq!((b.first, b.t_us, b.lost), (50, 726_000, 3));
        assert_eq!(b.ir, ir);
        assert_eq!(b.red[0], 50);
    }

    #[test]
    fn damaged_lines_and_text() {
        let good = sample_line(0, 240_000, 0, &[7; 25]);
        let cut = &good[good.len() / 2..];
        let wrong_sum = good.replacen("P,0", "P,1", 1);
        let short = sample_line(0, 240_000, 0, &[7; 24]);
        let long = sample_line(0, 240_000, 0, &[7; 26]);
        for bad in [
            cut,
            &wrong_sum,
            &short,
            &long,
            "",
            "ets Jul 29 2019 12:21:46",
            "rst:0x1 (POWERON_RESET),boot:0x13 (SPI_FAST_FLASH_BOOT)",
        ] {
            assert_eq!(parse(bad.as_bytes()), Line::Damaged, "{bad}");
        }
        assert_eq!(parse(&[0xFF, 0x00, 0xFE]), Line::Damaged);
        assert_eq!(
            parse(b"# part_id=0x15 rev_id=0x03\r"),
            Line::Text("# part_id=0x15 rev_id=0x03".into())
        );
    }

    #[test]
    fn the_buffer_splits_and_bounds_lines() {
        let mut b = LineBuffer::default();
        let mut got = vec![];
        let mut feed = |b: &mut LineBuffer, bytes: &[u8]| {
            b.push(bytes, |l| got.push(l.map(<[u8]>::to_vec)));
        };
        feed(&mut b, b"ab");
        feed(&mut b, b"c\nde");
        feed(&mut b, b"\n");
        for _ in 0..100 {
            feed(&mut b, &[b'x'; 100]);
        }
        assert!(b.buf.capacity() <= 2 * MAX_LINE);
        feed(&mut b, b"tail\nok\ncut");
        assert_eq!(
            got,
            [
                Some(b"abc".to_vec()),
                Some(b"de".to_vec()),
                None,
                Some(b"ok".to_vec())
            ]
        );
    }
}

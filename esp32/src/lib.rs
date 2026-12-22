//! Pure logic of the finger sensor firmware: part ID check, FIFO parsing and the serial line
//! format (docs/ESP32-PLAN.md). No hardware here, so `cargo test` runs it on the laptop.
#![cfg_attr(not(test), no_std)]

use core::fmt::{self, Write};

/// Samples in one output line: 250 ms at 100 Hz.
pub const BATCH: usize = 25;
/// Sample period after on-chip averaging (400 samples/s, 4 averaged), by the sensor's clock.
pub const SAMPLE_US: u64 = 10_000;
/// The FIFO holds 32 samples of 6 bytes (red then infrared, 3 bytes each).
pub const FIFO_DEPTH: u8 = 32;
pub const BYTES_PER_SAMPLE: usize = 6;

/// PART_ID (register 0xFF) of the MAX30102. The MAX30105 reads the same, so it cannot be told
/// apart; the MAX30100 reads 0x11.
pub const PART_ID_MAX30102: u8 = 0x15;
pub const PART_ID_MAX30100: u8 = 0x11;

/// What to say about a part ID the firmware will not drive; None for a usable one.
pub fn refusal(part_id: u8) -> Option<&'static str> {
    match part_id {
        PART_ID_MAX30102 => None,
        PART_ID_MAX30100 => Some("this is a MAX30100, which this firmware does not drive"),
        _ => Some("not a MAX30102"),
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sample {
    pub red: u32,
    pub ir: u32,
}

/// Unread samples, from the FIFO write pointer, overflow counter and read pointer. Equal
/// pointers mean empty, or full once something has been lost.
pub fn available(write: u8, overflow: u8, read: u8) -> u8 {
    let n = write.wrapping_sub(read) % FIFO_DEPTH;
    if n == 0 && overflow != 0 {
        FIFO_DEPTH
    } else {
        n
    }
}

/// One FIFO entry in SpO2 mode: two 18-bit counts, high bits first.
pub fn parse_sample(b: &[u8; BYTES_PER_SAMPLE]) -> Sample {
    let count =
        |h: u8, m: u8, l: u8| (u32::from(h) << 16 | u32::from(m) << 8 | u32::from(l)) & 0x3_FFFF;
    Sample {
        red: count(b[0], b[1], b[2]),
        ir: count(b[3], b[4], b[5]),
    }
}

/// Collects samples into lines and keeps the running sample number, lost samples included.
#[derive(Default)]
pub struct Batcher {
    samples: [Sample; BATCH],
    len: usize,
    seq: u32,
    first: u64,
    next: u64,
    lost: u32,
}

/// One full batch, ready to print.
pub struct Line {
    pub seq: u32,
    /// Sample number of the first sample since start-up; lost samples use up numbers too.
    pub first: u64,
    /// Device time of the last sample, in microseconds since start-up.
    pub t_us: u64,
    /// Samples lost so far.
    pub lost: u32,
    pub samples: [Sample; BATCH],
}

impl Batcher {
    /// Marks `n` samples as lost. A batch is contiguous, so the unfinished one is dropped and
    /// counted as lost too.
    pub fn lose(&mut self, n: u32) {
        let dropped = n + self.len as u32;
        self.len = 0;
        self.lost = self.lost.wrapping_add(dropped);
        self.next += u64::from(n);
    }

    /// Adds a sample taken at device time `t_us`; returns the batch it completes.
    pub fn push(&mut self, sample: Sample, t_us: u64) -> Option<Line> {
        if self.len == 0 {
            self.first = self.next;
        }
        self.samples[self.len] = sample;
        self.len += 1;
        self.next += 1;
        if self.len < BATCH {
            return None;
        }
        self.len = 0;
        let line = Line {
            seq: self.seq,
            first: self.first,
            t_us,
            lost: self.lost,
            samples: self.samples,
        };
        self.seq = self.seq.wrapping_add(1);
        Some(line)
    }
}

/// XOR of the bytes written, passed on to the output: the line's check sum, as in NMEA.
struct Summed<'a, W: Write> {
    out: &'a mut W,
    sum: u8,
}

impl<W: Write> Write for Summed<'_, W> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.sum = s.bytes().fold(self.sum, |a, b| a ^ b);
        self.out.write_str(s)
    }
}

/// `P,seq,first,t_us,lost,red:ir;...*XX` and a newline; XX is the XOR of everything before `*`.
pub fn write_line<W: Write>(out: &mut W, line: &Line) -> fmt::Result {
    let mut s = Summed { out, sum: 0 };
    write!(
        s,
        "P,{},{},{},{},",
        line.seq, line.first, line.t_us, line.lost
    )?;
    for (i, x) in line.samples.iter().enumerate() {
        let sep = if i == 0 { "" } else { ";" };
        write!(s, "{sep}{}:{}", x.red, x.ir)?;
    }
    let sum = s.sum;
    writeln!(s.out, "*{sum:02X}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_max30102_id_is_accepted() {
        assert_eq!(refusal(0x15), None);
        assert!(refusal(0x11).unwrap().contains("MAX30100"));
        assert!(refusal(0x00).is_some());
        assert!(refusal(0xFF).is_some());
    }

    #[test]
    fn fifo_count_handles_wrap_empty_and_full() {
        assert_eq!(available(5, 0, 5), 0);
        assert_eq!(available(9, 0, 5), 4);
        assert_eq!(available(2, 0, 30), 4);
        assert_eq!(available(7, 3, 7), 32);
    }

    #[test]
    fn a_sample_is_two_18_bit_counts() {
        let s = parse_sample(&[0xFF, 0x00, 0x01, 0x02, 0x03, 0x04]);
        assert_eq!(s.red, 0x3_0001);
        assert_eq!(s.ir, 0x2_0304);
    }

    fn fill(b: &mut Batcher, n: usize) -> Vec<Line> {
        (0..n)
            .filter_map(|i| b.push(Sample { red: 1, ir: 2 }, i as u64 * SAMPLE_US))
            .collect()
    }

    #[test]
    fn batches_number_their_samples() {
        let lines = fill(&mut Batcher::default(), 2 * BATCH);
        assert_eq!(lines.len(), 2);
        assert_eq!((lines[0].seq, lines[0].first), (0, 0));
        assert_eq!((lines[1].seq, lines[1].first), (1, 25));
        assert_eq!(lines[1].t_us, 49 * SAMPLE_US);
        assert_eq!(lines[1].lost, 0);
    }

    #[test]
    fn lost_samples_leave_a_hole_in_the_numbering() {
        let mut b = Batcher::default();
        fill(&mut b, 10);
        b.lose(3);
        let line = fill(&mut b, BATCH).pop().unwrap();
        assert_eq!((line.seq, line.first, line.lost), (0, 13, 13));
    }

    #[test]
    fn line_format_and_check_sum() {
        let line = fill(&mut Batcher::default(), BATCH).pop().unwrap();
        let mut text = String::new();
        write_line(&mut text, &line).unwrap();
        assert!(text.starts_with("P,0,0,240000,0,1:2;1:2;"));
        let (body, sum) = text.trim_end().split_once('*').unwrap();
        assert_eq!(body.split(';').count(), BATCH);
        let want = body.bytes().fold(0u8, |a, b| a ^ b);
        assert_eq!(u8::from_str_radix(sum, 16).unwrap(), want);
    }

    #[test]
    fn the_longest_line_fits_115200_baud() {
        let line = Line {
            seq: u32::MAX,
            first: u32::MAX.into(),
            t_us: u64::from(u32::MAX) * 1000,
            lost: u32::MAX,
            samples: [Sample {
                red: 0x3_FFFF,
                ir: 0x3_FFFF,
            }; BATCH],
        };
        let mut text = String::new();
        write_line(&mut text, &line).unwrap();
        // 4 lines a second, 10 bits a byte: under half of the port's capacity.
        assert!(text.len() * 4 * 10 < 115_200 / 2, "{}", text.len());
    }
}

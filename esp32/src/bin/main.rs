//! Reads the MAX30102 over I2C and prints one line per batch of 25 samples on UART0 (the USB
//! serial port of a dev board), 115200 baud. Lines starting with `#` are for people.
#![no_std]
#![no_main]

use esp_backtrace as _;
use esp_hal::delay::Delay;
use esp_hal::i2c::master::{Config, Error, I2c};
use esp_hal::main;
use esp_hal::time::{Instant, Rate};
use esp_println::{Printer, println};
use finger_sensor::{
    BYTES_PER_SAMPLE, Batcher, SAMPLE_US, available, parse_sample, refusal, write_line,
};

esp_bootloader_esp_idf::esp_app_desc!();

const ADDR: u8 = 0x57;
const FIFO_WR_PTR: u8 = 0x04;
const FIFO_DATA: u8 = 0x07;
const MODE_CONFIG: u8 = 0x09;
const REV_ID: u8 = 0xFE;
const PART_ID: u8 = 0xFF;

/// Register, value; written in this order after a reset. Starting values, to be tuned on the
/// real board (docs/ESP32-PLAN.md).
const SETUP: [(u8, u8); 9] = [
    (0x02, 0x00),        // no interrupts: the FIFO is polled
    (0x08, 0x40),        // average 4, no rollover (lost samples are counted)
    (0x0A, 0x2F),        // full scale 4096 nA, 400 samples/s, 411 us pulses (18 bit)
    (0x0C, 0x24),        // red LED, about 7 mA
    (0x0D, 0x24),        // infrared LED, about 7 mA
    (0x04, 0x00),        // FIFO write pointer
    (0x05, 0x00),        // overflow counter
    (0x06, 0x00),        // FIFO read pointer
    (MODE_CONFIG, 0x03), // red and infrared, start
];

type Bus<'a> = I2c<'a, esp_hal::Blocking>;

fn read<const N: usize>(i2c: &mut Bus, register: u8) -> Result<[u8; N], Error> {
    let mut data = [0; N];
    i2c.write_read(ADDR, &[register], &mut data)?;
    Ok(data)
}

fn start(i2c: &mut Bus, delay: &Delay) -> Result<(), Error> {
    i2c.write(ADDR, &[MODE_CONFIG, 0x40])?; // reset
    delay.delay_millis(10);
    for (register, value) in SETUP {
        i2c.write(ADDR, &[register, value])?;
    }
    Ok(())
}

/// Moves what the FIFO holds into the batcher and prints finished lines.
fn drain(i2c: &mut Bus, batcher: &mut Batcher) -> Result<(), Error> {
    let [write, overflow, read_ptr] = read::<3>(i2c, FIFO_WR_PTR)?;
    let now = Instant::now().duration_since_epoch().as_micros();
    let count = available(write & 0x1F, overflow & 0x1F, read_ptr & 0x1F);
    for i in 0..count {
        // One sample per transfer: short enough for any I2C FIFO.
        let bytes = read::<BYTES_PER_SAMPLE>(i2c, FIFO_DATA)?;
        // The newest sample in the FIFO is taken to be "now" (within one sample period).
        let t_us = now.saturating_sub(u64::from(count - 1 - i) * SAMPLE_US);
        if let Some(line) = batcher.push(parse_sample(&bytes), t_us) {
            write_line(&mut Printer, &line).ok();
        }
    }
    // Without rollover the lost samples are newer than everything just read.
    if overflow & 0x1F != 0 {
        batcher.lose(u32::from(overflow & 0x1F));
    }
    Ok(())
}

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default());
    let delay = Delay::new();
    // GPIO21 and GPIO22 are the usual I2C pins of an ESP32 dev board: check the wiring.
    let mut i2c = I2c::new(
        peripherals.I2C0,
        Config::default().with_frequency(Rate::from_khz(400)),
    )
    .expect("I2C config")
    .with_sda(peripherals.GPIO21)
    .with_scl(peripherals.GPIO22);

    println!("# finger-sensor {}", env!("CARGO_PKG_VERSION"));
    let mut told = false;
    let (part, revision) = loop {
        match (read::<1>(&mut i2c, PART_ID), read::<1>(&mut i2c, REV_ID)) {
            (Ok([part]), Ok([revision])) => break (part, revision),
            _ => {
                if !told {
                    println!("# error: no answer at I2C 0x57, check wiring; retrying");
                    told = true;
                }
                delay.delay_millis(1000);
            }
        }
    };
    println!("# part_id=0x{part:02X} rev_id=0x{revision:02X}");
    if let Some(why) = refusal(part) {
        println!("# error: {why} (part_id=0x{part:02X}); no samples");
        loop {
            delay.delay_millis(1000);
        }
    }

    let mut batcher = Batcher::default();
    loop {
        // (Re)start the sensor; come back here after any bus error.
        if start(&mut i2c, &delay).is_ok() {
            while drain(&mut i2c, &mut batcher).is_ok() {
                delay.delay_millis(20);
            }
        }
        println!("# error: I2C transfer failed; restarting the sensor");
        batcher.lose(0);
        delay.delay_millis(500);
    }
}

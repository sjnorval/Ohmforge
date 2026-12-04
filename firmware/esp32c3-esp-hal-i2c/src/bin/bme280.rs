//! Ohmforge test firmware: an esp-hal BME280 reading on I2C0.
//!
//! I2C0 runs at esp-hal's default 100 kHz with SDA on GPIO4 and SCL on
//! GPIO5 (open drain; the board has the pull-ups), the BME280 at 0x76 (SDO
//! at GND). After the banner and a 500 us pause the app follows the
//! datasheet
//! (BST-BME280-DS001-24):
//! 1. soft reset (0xB6 to 0xE0), then waits the 2 ms start-up time;
//! 2. reads the chip id (0xD0) and the calibration (0x88 to 0xA1, 0xE1 to
//!    0xE7, Table 16);
//! 3. forced mode: osrs_h ×1, then osrs_t ×2, osrs_p ×16; polls
//!    `status.measuring` until the conversion is done, timing it, and
//!    burst-reads 0xF7 to 0xFE;
//! 4. normal mode: t_sb 0.5 ms, IIR filter 16, ×1 everywhere; waits 100 ms
//!    for the filter to settle and burst-reads the data again.
//!
//! Each reading is compensated with the datasheet's integer formulas
//! (§4.2.3) and printed as T in 0.01 °C, P in Pa/256 and H in %RH/1024.

#![no_std]
#![no_main]

use esp_hal::clock::CpuClock;
use esp_hal::delay::Delay;
use esp_hal::i2c::master::{Config, I2c};
use esp_hal::main;
use esp_hal::time::{Instant, Rate};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

const BME280: u8 = 0x76;
const MAX_POLLS: u32 = 1000;

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    println!("panic: {}", info);
    loop {}
}

/// Table 16.
struct Trim {
    t1: i32,
    t2: i32,
    t3: i32,
    p: [i64; 9],
    h1: i32,
    h2: i32,
    h3: i32,
    h4: i32,
    h5: i32,
    h6: i32,
}

impl Trim {
    fn parse(a: &[u8; 26], b: &[u8; 7]) -> Self {
        let u = |k: usize| u16::from_le_bytes([a[k], a[k + 1]]);
        let s = |k: usize| u(k) as i16;
        let mut p = [0i64; 9];
        p[0] = i64::from(u(6));
        for (n, v) in p.iter_mut().enumerate().skip(1) {
            *v = i64::from(s(6 + 2 * n));
        }
        Self {
            t1: i32::from(u(0)),
            t2: i32::from(s(2)),
            t3: i32::from(s(4)),
            p,
            h1: i32::from(a[25]),
            h2: i32::from(i16::from_le_bytes([b[0], b[1]])),
            h3: i32::from(b[2]),
            h4: (i32::from(b[3] as i8) << 4) | i32::from(b[4] & 0x0f),
            h5: (i32::from(b[5] as i8) << 4) | i32::from(b[4] >> 4),
            h6: i32::from(b[6] as i8),
        }
    }

    /// BME280_compensate_T_int32: (0.01 °C, t_fine).
    fn t(&self, adc: i32) -> (i32, i32) {
        let var1 = (((adc >> 3) - (self.t1 << 1)) * self.t2) >> 11;
        let d = (adc >> 4) - self.t1;
        let var2 = (((d * d) >> 12) * self.t3) >> 14;
        let t_fine = var1 + var2;
        ((t_fine * 5 + 128) >> 8, t_fine)
    }

    /// BME280_compensate_P_int64: Pa in Q24.8.
    fn p(&self, adc: i32, t_fine: i32) -> u32 {
        let p = &self.p;
        let mut var1 = i64::from(t_fine) - 128000;
        let mut var2 = var1 * var1 * p[5];
        var2 += (var1 * p[4]) << 17;
        var2 += p[3] << 35;
        var1 = ((var1 * var1 * p[2]) >> 8) + ((var1 * p[1]) << 12);
        var1 = (((1i64 << 47) + var1) * p[0]) >> 33;
        if var1 == 0 {
            return 0;
        }
        let mut v: i64 = 1048576 - i64::from(adc);
        v = (((v << 31) - var2) * 3125) / var1;
        let var1 = (p[8] * (v >> 13) * (v >> 13)) >> 25;
        let var2 = (p[7] * v) >> 19;
        (((v + var1 + var2) >> 8) + (p[6] << 4)) as u32
    }

    /// bme280_compensate_H_int32: %RH in Q22.10.
    fn h(&self, adc: i32, t_fine: i32) -> u32 {
        let mut v = t_fine - 76800;
        v = ((((adc << 14) - (self.h4 << 20) - (self.h5 * v)) + 16384) >> 15)
            * (((((((v * self.h6) >> 10) * (((v * self.h3) >> 11) + 32768)) >> 10) + 2097152) * self.h2 + 8192)
                >> 14);
        v -= ((((v >> 15) * (v >> 15)) >> 7) * self.h1) >> 4;
        (v.clamp(0, 419430400) >> 12) as u32
    }

    fn print(&self, label: &str, d: &[u8; 8]) {
        let b20 = |k: usize| (i32::from(d[k]) << 12) | (i32::from(d[k + 1]) << 4) | (i32::from(d[k + 2]) >> 4);
        let (t, t_fine) = self.t(b20(3));
        let p = self.p(b20(0), t_fine);
        let h = self.h((i32::from(d[6]) << 8) | i32::from(d[7]), t_fine);
        println!("{}: raw {:02x?} T {} P {} H {}", label, d, t, p, h);
    }
}

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    println!("ohmforge esp-hal i2c bme280");
    let delay = Delay::new();
    delay.delay_micros(500);

    let mut i2c = I2c::new(peripherals.I2C0, Config::default().with_frequency(Rate::from_khz(100)))
        .unwrap()
        .with_sda(peripherals.GPIO4)
        .with_scl(peripherals.GPIO5);

    match i2c.write(BME280, &[0xE0, 0xB6]) {
        Ok(()) => println!("reset: ok"),
        Err(e) => println!("reset: {:?}", e),
    }
    delay.delay_millis(2);

    let mut id = [0u8; 1];
    match i2c.write_read(BME280, &[0xD0], &mut id) {
        Ok(()) => println!("id: {:02x}", id[0]),
        Err(e) => println!("id: {:?}", e),
    }
    let mut a = [0u8; 26];
    let mut b = [0u8; 7];
    if let Err(e) = i2c.write_read(BME280, &[0x88], &mut a) {
        println!("calib: {:?}", e);
    }
    if let Err(e) = i2c.write_read(BME280, &[0xE1], &mut b) {
        println!("calib: {:?}", e);
    }
    let trim = Trim::parse(&a, &b);
    println!("calib: T1 {} T2 {} P1 {} H2 {} H4 {} H5 {}", trim.t1, trim.t2, trim.p[0], trim.h2, trim.h4, trim.h5);

    // Forced: osrs_h ×1 (effective with the ctrl_meas write), osrs_t ×2,
    // osrs_p ×16.
    let ctrl_meas = (0b010 << 5) | (0b101 << 2) | 0b01;
    match i2c.write(BME280, &[0xF2, 0b001, 0xF4, ctrl_meas]) {
        Ok(()) => println!("forced: started"),
        Err(e) => println!("forced: {:?}", e),
    }
    let start = Instant::now();
    let mut polls = 0u32;
    loop {
        let mut s = [0u8; 1];
        match i2c.write_read(BME280, &[0xF3], &mut s) {
            Ok(()) if s[0] & 0x08 == 0 => break,
            Ok(()) if polls < MAX_POLLS => polls += 1,
            r => {
                println!("status: gave up: {:?} {:02x}", r, s[0]);
                break;
            }
        }
    }
    println!("measuring: {} polls, done after {} us", polls, start.elapsed().as_micros());
    let mut d = [0u8; 8];
    match i2c.write_read(BME280, &[0xF7], &mut d) {
        Ok(()) => trim.print("forced", &d),
        Err(e) => println!("forced: {:?}", e),
    }

    // Normal: t_sb 0.5 ms, filter 16 (config in sleep mode), ×1 ×1 ×1.
    let _ = i2c.write(BME280, &[0xF5, 0b100 << 2]);
    let _ = i2c.write(BME280, &[0xF2, 0b001, 0xF4, (0b001 << 5) | (0b001 << 2) | 0b11]);
    delay.delay_millis(100);
    match i2c.write_read(BME280, &[0xF7], &mut d) {
        Ok(()) => trim.print("normal", &d),
        Err(e) => println!("normal: {:?}", e),
    }
    println!("done");
    loop {
        delay.delay_millis(100);
    }
}

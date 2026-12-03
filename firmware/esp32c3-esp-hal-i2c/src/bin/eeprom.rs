//! Ohmforge test firmware: an esp-hal 24LC02B EEPROM exchange on I2C0.
//!
//! I2C0 runs at esp-hal's default 100 kHz with SDA on GPIO4 and SCL on
//! GPIO5 (open drain; the board has the pull-ups). After the banner and a
//! 500 us pause the app:
//! 1. page-writes "Ohmforge" to word address 0x10 (one 8-byte page);
//! 2. ACK-polls the EEPROM (an address-only write, repeated until it is
//!    acknowledged) through the internal write cycle, timing it with the
//!    system timer;
//! 3. reads the page back with a random read (write the word address,
//!    repeated START, read 8 bytes);
//! 4. addresses 0x23, where nothing answers.
//!
//! Each step prints one line on UART0.

#![no_std]
#![no_main]

use esp_hal::clock::CpuClock;
use esp_hal::delay::Delay;
use esp_hal::i2c::master::{Config, I2c};
use esp_hal::main;
use esp_hal::time::{Instant, Rate};
use esp_println::println;

esp_bootloader_esp_idf::esp_app_desc!();

/// The 24LC02B's address with A2..A0 (not connected) read as 0.
const EEPROM: u8 = 0x50;
/// Word address of the page written (a page boundary).
const WORD: u8 = 0x10;
/// One 8-byte page.
const DATA: &[u8; 8] = b"Ohmforge";
/// Give up ACK polling after this many tries (the write cycle is 5 ms max).
const MAX_POLLS: u32 = 200;

#[panic_handler]
fn panic(info: &core::panic::PanicInfo) -> ! {
    println!("panic: {}", info);
    loop {}
}

#[main]
fn main() -> ! {
    let peripherals = esp_hal::init(esp_hal::Config::default().with_cpu_clock(CpuClock::max()));
    println!("ohmforge esp-hal i2c eeprom");
    let delay = Delay::new();
    delay.delay_micros(500);

    let mut i2c = I2c::new(peripherals.I2C0, Config::default().with_frequency(Rate::from_khz(100)))
        .unwrap()
        .with_sda(peripherals.GPIO4)
        .with_scl(peripherals.GPIO5);

    let mut frame = [0u8; 9];
    frame[0] = WORD;
    frame[1..].copy_from_slice(DATA);
    match i2c.write(EEPROM, &frame) {
        Ok(()) => println!("write: ok"),
        Err(e) => println!("write: {:?}", e),
    }

    let start = Instant::now();
    let mut nacks = 0u32;
    loop {
        match i2c.write(EEPROM, &[]) {
            Ok(()) => break,
            Err(_) if nacks < MAX_POLLS => nacks += 1,
            Err(e) => {
                println!("poll: gave up: {:?}", e);
                break;
            }
        }
    }
    println!("poll: {} nacks, ready after {} us", nacks, start.elapsed().as_micros());

    let mut buf = [0u8; 8];
    match i2c.write_read(EEPROM, &[WORD], &mut buf) {
        Ok(()) => println!("read: {:02x?}", buf),
        Err(e) => println!("read: {:?}", e),
    }

    match i2c.write(0x23u8, &[0]) {
        Ok(()) => println!("absent: ok"),
        Err(e) => println!("absent: {:?}", e),
    }
    println!("done");
    loop {
        delay.delay_millis(100);
    }
}

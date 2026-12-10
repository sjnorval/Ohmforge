//! Bosch Sensortec BME280 combined humidity, pressure and temperature
//! sensor on I²C, from the datasheet (BST-BME280-DS001-24, revision 1.24,
//! February 2024).
//!
//! [`Bme280Core`] is the sensor and register model; [`Bme280`] puts it on
//! pins. The ambient temperature, pressure and humidity are inputs: each
//! conversion turns them into the raw ADC values the part's own
//! compensation formulas (§4.2.3) map back to them, using the trimming
//! parameters in the calibration registers, so firmware that applies the
//! datasheet's formulas reads the ambient values back within the output
//! resolution.
//!
//! What the model follows (section numbers are the datasheet's):
//! - Registers (§5, Table 18): `id` 0xD0 reads 0x60; `reset` 0xE0 (0xB6
//!   is a power-on reset, reads 0x00); `ctrl_hum` 0xF2 (osrs_h, effective
//!   only after a write to `ctrl_meas`, §5.4.3); `status` 0xF3 (measuring,
//!   im_update); `ctrl_meas` 0xF4 (osrs_t, osrs_p, mode); `config` 0xF5
//!   (t_sb, filter, spi3w_en); `press`, `temp` and `hum` 0xF7 to 0xFE with
//!   the reset values 0x80000 / 0x8000, also the value of a skipped
//!   measurement; the calibration data 0x88 to 0xA1 and 0xE1 to 0xE7
//!   (Table 16, with dig_H4 and dig_H5 packed in nibbles).
//! - I²C (§6.2): address 111011x, x the SDO level (0x76 or 0x77). A write
//!   is register address and data pairs (§6.2.1, no auto-increment); a
//!   read auto-increments from the register address last written
//!   (§6.2.2). No clock stretching.
//! - Modes (§3.3): sleep after power-on; forced does one measurement and
//!   returns to sleep; normal cycles a measurement and t_standby
//!   (Table 27). A mode change during a measurement takes effect when it
//!   ends.
//! - Measurement time (§9.1): the typical 1 + 2·T + (2·P + 0.5) +
//!   (2·H + 0.5) ms with T, P and H the oversampling ratios (a skipped
//!   measurement adds nothing).
//! - Resolution (§3.4.2 to §3.4.4, §5.4.5, §5.4.6): pressure and
//!   temperature are 16 + (osrs − 1) bits without the IIR filter and 20
//!   bits with it; humidity is 16 bits.
//! - IIR filter (§3.4.4, Table 6): data = (data_prev · (c − 1) + adc) / c
//!   on pressure and temperature; writing `config` resets it, and the
//!   next ADC value passes unchanged.
//! - Data shadowing (§4): results that arrive during a burst read go to
//!   shadow registers and reach the data registers at STOP.
//! - Start-up (Table 1, tstartup): the first communication is 2 ms after
//!   VDD and VDDIO are up.
//! - Trimming parameters (§4.2.2, Table 16): a setting of the part
//!   ([`Bme280Settings`]), dig_T1 to dig_H6 one by one or as pasted
//!   register dumps of 0x88 to 0xA1 and 0xE1 to 0xE7, each checked against
//!   its register's type. The default is [`Trim::TYPICAL`], a set
//!   typical of parts in the field: Bosch publishes no default, every
//!   part carries its own.
//! - Supply current (Table 1, §9.5): the VDD pin draws IDDSL in sleep, IDDSB in
//!   standby, then the start, IDDT, IDDP and IDDH in turn through each
//!   measurement for the §9.1 phase lengths, as a current source in the
//!   analog solver (so a regulator in front of it sees the load).
//!
//! Not modelled: sensor noise (Table 11 to Table 14), the SPI interface,
//! the im_update flag's timing (not in the datasheet; it reads 0), the
//! maximum measurement time (the typical one is used), the supply
//! current's spread over parts and temperature (typical values), the
//! current during I²C traffic (not specified apart from the phases), and
//! the reserved calibration byte 0xA0 (reads 0).

use std::sync::{Arc, Mutex};

use slabvolt_analog::AnalogEngine;
use slabvolt_analog::devices::{Capacitor, CurrentSource, PinDriver, Resistor, SourceValue};
use slabvolt_analog::engine::{Edge, SetParam};
use slabvolt_component_api::bus::BusPort;
use slabvolt_component_api::bus::i2c::{CI_MAX, I2cLine, I2cTarget};
use slabvolt_component_api::{
    AttachCtx, Component, ComponentInfo, ElabCtx, ElabError, Health, PinKind, PinSpec, SolutionView,
};
use slabvolt_core::{Engine, EngineError, Event, SimTime, SyncCtx};

use super::phy::TargetPhy;
use super::{Nets, OpenDrainPad, attach_pads_at, decode_level, pad_code};

/// `id` register value (§5.4.1).
pub const CHIP_ID: u8 = 0x60;
/// I²C address with SDO at GND (§6.2); SDO at VDDIO adds 1.
pub const ADDRESS: u8 = 0x76;
/// The soft reset command for register 0xE0 (§5.4.2).
pub const RESET_WORD: u8 = 0xB6;
/// Time to first communication after power-on (Table 1, tstartup).
pub const T_STARTUP: SimTime = SimTime::from_ms(2);

/// Register addresses (§5.3, Table 18).
pub mod reg {
    /// First calibration byte, dig_T1 LSB.
    pub const CALIB00: u8 = 0x88;
    /// Last calibration byte of the first block, dig_H1.
    pub const CALIB25: u8 = 0xA1;
    /// Chip id.
    pub const ID: u8 = 0xD0;
    /// Soft reset.
    pub const RESET: u8 = 0xE0;
    /// First humidity calibration byte, dig_H2 LSB.
    pub const CALIB26: u8 = 0xE1;
    /// Last humidity calibration byte, dig_H6.
    pub const CALIB32: u8 = 0xE7;
    /// Humidity oversampling.
    pub const CTRL_HUM: u8 = 0xF2;
    /// Status.
    pub const STATUS: u8 = 0xF3;
    /// Temperature and pressure oversampling and mode.
    pub const CTRL_MEAS: u8 = 0xF4;
    /// Standby time, filter and 3-wire SPI.
    pub const CONFIG: u8 = 0xF5;
    /// Pressure MSB; pressure, temperature and humidity follow to 0xFE.
    pub const PRESS_MSB: u8 = 0xF7;
    /// Humidity LSB, the last data register.
    pub const HUM_LSB: u8 = 0xFE;
}

/// The trimming parameters (§4.2.2, Table 16).
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(missing_docs)]
pub struct Trim {
    pub t1: u16,
    pub t2: i16,
    pub t3: i16,
    pub p1: u16,
    pub p2: i16,
    pub p3: i16,
    pub p4: i16,
    pub p5: i16,
    pub p6: i16,
    pub p7: i16,
    pub p8: i16,
    pub p9: i16,
    pub h1: u8,
    pub h2: i16,
    pub h3: u8,
    /// 12 bits, signed.
    pub h4: i16,
    /// 12 bits, signed.
    pub h5: i16,
    pub h6: i8,
}

impl Trim {
    /// Every part has its own trim, programmed at the factory, and Bosch
    /// publishes none for the BME280. These are **typical values, not
    /// Bosch-published BME280 values**: dig_T1 to dig_P9 are the
    /// calculation example of the BMP280 datasheet (BST-BMP280-DS001,
    /// §3.12; the BME280 uses the same registers and formulas), and dig_H1
    /// to dig_H6 are values in the range real BME280 parts read back. Set
    /// a real part's values with the `dig_` parameters or its register
    /// dump ([`Bme280Settings::from_params`]).
    pub const TYPICAL: Self = Self {
        t1: 27504,
        t2: 26435,
        t3: -1000,
        p1: 36477,
        p2: -10685,
        p3: 3024,
        p4: 2855,
        p5: 140,
        p6: -7,
        p7: 15500,
        p8: -14600,
        p9: 6000,
        h1: 75,
        h2: 362,
        h3: 0,
        h4: 313,
        h5: 50,
        h6: 30,
    };

    /// The calibration registers 0x88 to 0xA1 and 0xE1 to 0xE7.
    pub fn registers(&self) -> ([u8; 26], [u8; 7]) {
        let mut a = [0u8; 26];
        let words: [u16; 12] = [
            self.t1,
            self.t2 as u16,
            self.t3 as u16,
            self.p1,
            self.p2 as u16,
            self.p3 as u16,
            self.p4 as u16,
            self.p5 as u16,
            self.p6 as u16,
            self.p7 as u16,
            self.p8 as u16,
            self.p9 as u16,
        ];
        for (k, w) in words.iter().enumerate() {
            a[2 * k..2 * k + 2].copy_from_slice(&w.to_le_bytes());
        }
        // 0xA0 is reserved.
        a[25] = self.h1;
        let h4 = self.h4 as u16;
        let h5 = self.h5 as u16;
        let [h2l, h2m] = (self.h2 as u16).to_le_bytes();
        let b = [
            h2l,
            h2m,
            self.h3,
            (h4 >> 4) as u8,
            ((h4 & 0x0f) as u8) | (((h5 & 0x0f) as u8) << 4),
            (h5 >> 4) as u8,
            self.h6 as u8,
        ];
        (a, b)
    }

    /// The trimming parameters as part parameters (lower case, as the
    /// circuit file's keys arrive), in register order.
    pub const PARAMS: [&'static str; 18] = [
        "dig_t1", "dig_t2", "dig_t3", "dig_p1", "dig_p2", "dig_p3", "dig_p4", "dig_p5", "dig_p6", "dig_p7", "dig_p8",
        "dig_p9", "dig_h1", "dig_h2", "dig_h3", "dig_h4", "dig_h5", "dig_h6",
    ];

    /// The trim a real part's calibration registers hold: `a` is 0x88 to
    /// 0xA1 (26 bytes; 0xA0 is reserved and ignored) and `b` 0xE1 to 0xE7
    /// (7 bytes), unpacked as Table 16 and Bosch's BME280_SensorAPI do
    /// (dig_H4 = E4[7:0]·16 + E5[3:0], dig_H5 = E6[7:0]·16 + E5[7:4], both
    /// signed 12-bit).
    pub fn from_registers(a: &[u8; 26], b: &[u8; 7]) -> Self {
        let u = |k: usize| u16::from_le_bytes([a[2 * k], a[2 * k + 1]]);
        let s = |k: usize| u(k) as i16;
        Self {
            t1: u(0),
            t2: s(1),
            t3: s(2),
            p1: u(3),
            p2: s(4),
            p3: s(5),
            p4: s(6),
            p5: s(7),
            p6: s(8),
            p7: s(9),
            p8: s(10),
            p9: s(11),
            h1: a[25],
            h2: i16::from_le_bytes([b[0], b[1]]),
            h3: b[2],
            h4: (i16::from(b[3] as i8) << 4) | i16::from(b[4] & 0x0f),
            h5: (i16::from(b[5] as i8) << 4) | i16::from(b[4] >> 4),
            h6: b[6] as i8,
        }
    }

    /// Parameter `k` of [`Self::PARAMS`].
    pub fn get(&self, k: usize) -> i64 {
        match k {
            0 => i64::from(self.t1),
            1 => i64::from(self.t2),
            2 => i64::from(self.t3),
            3 => i64::from(self.p1),
            4 => i64::from(self.p2),
            5 => i64::from(self.p3),
            6 => i64::from(self.p4),
            7 => i64::from(self.p5),
            8 => i64::from(self.p6),
            9 => i64::from(self.p7),
            10 => i64::from(self.p8),
            11 => i64::from(self.p9),
            12 => i64::from(self.h1),
            13 => i64::from(self.h2),
            14 => i64::from(self.h3),
            15 => i64::from(self.h4),
            16 => i64::from(self.h5),
            _ => i64::from(self.h6),
        }
    }

    /// The register type of parameter `k`: its range and a description.
    pub fn range(k: usize) -> (i64, i64, &'static str) {
        match k {
            0 | 3 => (0, 65535, "unsigned 16-bit"),
            12 | 14 => (0, 255, "unsigned 8-bit"),
            15 | 16 => (-2048, 2047, "signed 12-bit"),
            17 => (-128, 127, "signed 8-bit"),
            _ => (-32768, 32767, "signed 16-bit"),
        }
    }

    /// Set parameter `k`; `v` must be in [`Self::range`].
    fn set(&mut self, k: usize, v: i64) {
        let (lo, hi, _) = Self::range(k);
        debug_assert!((lo..=hi).contains(&v));
        match k {
            0 => self.t1 = v as u16,
            1 => self.t2 = v as i16,
            2 => self.t3 = v as i16,
            3 => self.p1 = v as u16,
            4 => self.p2 = v as i16,
            5 => self.p3 = v as i16,
            6 => self.p4 = v as i16,
            7 => self.p5 = v as i16,
            8 => self.p6 = v as i16,
            9 => self.p7 = v as i16,
            10 => self.p8 = v as i16,
            11 => self.p9 = v as i16,
            12 => self.h1 = v as u8,
            13 => self.h2 = v as i16,
            14 => self.h3 = v as u8,
            15 => self.h4 = v as i16,
            16 => self.h5 = v as i16,
            _ => self.h6 = v as i8,
        }
    }

    /// Whether the compensation maps some raw ADC value to each of
    /// `ambient`'s readings (a real part's trim does over the whole
    /// operating range): the problem, if not.
    pub fn reaches(&self, ambient: Ambient) -> Result<(), String> {
        if self.p1 == 0 {
            return Err("dig_P1 is 0, so the pressure compensation divides by zero (it reads 0 Pa)".into());
        }
        let (adc_t, adc_p, adc_h) = self.raw(ambient);
        let t_fine = ambient.temperature * 5120.0;
        for (what, got, want, tol, unit) in [
            ("temperature", self.temperature(adc_t), ambient.temperature, 0.01, "°C"),
            ("pressure", self.pressure(adc_p, t_fine), ambient.pressure, 1.0, "Pa"),
            ("humidity", self.humidity(adc_h, t_fine), ambient.humidity, 0.05, "%RH"),
        ] {
            if !(got.is_finite() && (got - want).abs() <= tol) {
                return Err(format!(
                    "with this calibration no raw {what} value reads {want} {unit} (the nearest the ADC reaches is \
                     {got:.2} {unit})"
                ));
            }
        }
        Ok(())
    }
}

/// What a placed BME280 is set to: the air and the part's trim.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bme280Settings {
    /// The air around the sensor.
    pub ambient: Ambient,
    /// The calibration registers' contents.
    pub trim: Trim,
}

impl Default for Bme280Settings {
    fn default() -> Self {
        Self {
            ambient: Ambient::ROOM,
            trim: Trim::TYPICAL,
        }
    }
}

/// The parameter that holds a dump of the calibration registers 0x88 to
/// 0xA1 (26 bytes).
pub const CALIB_88: &str = "calib_88";
/// The parameter that holds a dump of the calibration registers 0xE1 to
/// 0xE7 (7 bytes).
pub const CALIB_E1: &str = "calib_e1";

impl Bme280Settings {
    /// From part parameters (keys matched without regard to case):
    /// - `temperature` (°C), `pressure` (Pa), `humidity` (%RH), each in the
    ///   operating range;
    /// - `dig_t1` to `dig_h6`, integers in their register's range
    ///   ([`Trim::range`]), each replacing one [`Trim::TYPICAL`] value;
    /// - `calib_88` and `calib_e1`, a real part's calibration registers as
    ///   hex bytes (`"70 6B 43 67 18 FC …"`, separated by spaces, commas or
    ///   colons, an optional `0x` on each, or a list of such strings): 26
    ///   bytes from 0x88 and 7 bytes from 0xE1. A dump replaces the whole
    ///   block, so a `dig_` value in the same block is refused.
    ///
    /// Every error names `refdes`.
    pub fn from_params(
        refdes: &str,
        params: &std::collections::BTreeMap<String, slabvolt_component_api::ParamValue>,
    ) -> Result<Self, ElabError> {
        let get = |name: &str| {
            params
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(name))
                .map(|(_, v)| v)
        };
        let number = |name: &str| -> Result<Option<f64>, ElabError> {
            match get(name) {
                None => Ok(None),
                Some(v) => v
                    .as_f64()
                    .map(Some)
                    .ok_or_else(|| ElabError::msg(format!("{refdes}: {name} must be a number, not {v:?}"))),
            }
        };
        let mut s = Self::default();
        for (key, unit, (lo, hi), slot) in [
            ("temperature", "°C", Ambient::TEMPERATURE, &mut s.ambient.temperature),
            ("pressure", "Pa", Ambient::PRESSURE, &mut s.ambient.pressure),
            ("humidity", "%RH", Ambient::HUMIDITY, &mut s.ambient.humidity),
        ] {
            if let Some(v) = number(key)? {
                if !(v.is_finite() && (lo..=hi).contains(&v)) {
                    return Err(ElabError::msg(format!(
                        "{refdes}: {key} = {v} {unit} is outside the BME280's {lo} to {hi} {unit} operating range"
                    )));
                }
                *slot = v;
            }
        }
        let a = match get(CALIB_88) {
            Some(v) => Some(dump::<26>(refdes, CALIB_88, 0x88, v)?),
            None => None,
        };
        let b = match get(CALIB_E1) {
            Some(v) => Some(dump::<7>(refdes, CALIB_E1, 0xE1, v)?),
            None => None,
        };
        if a.is_some() || b.is_some() {
            let (ta, tb) = s.trim.registers();
            s.trim = Trim::from_registers(&a.unwrap_or(ta), &b.unwrap_or(tb));
        }
        for (k, name) in Trim::PARAMS.iter().enumerate() {
            let Some(v) = number(name)? else { continue };
            // dig_T1..dig_P9 and dig_H1 live in 0x88..0xA1, the rest in 0xE1..0xE7.
            let block = if k <= 12 {
                (CALIB_88, a.is_some())
            } else {
                (CALIB_E1, b.is_some())
            };
            if block.1 {
                return Err(ElabError::msg(format!(
                    "{refdes}: {name} and {} both set {name}; give the dump or the value, not both",
                    block.0
                )));
            }
            let (lo, hi, what) = Trim::range(k);
            if !(v.is_finite() && v.fract() == 0.0) {
                return Err(ElabError::msg(format!(
                    "{refdes}: {name} = {v} is not a whole number; its calibration register is {what}"
                )));
            }
            if !(lo as f64..=hi as f64).contains(&v) {
                return Err(ElabError::msg(format!(
                    "{refdes}: {name} = {v} is outside {lo} to {hi}, the range of its {what} calibration register"
                )));
            }
            s.trim.set(k, v as i64);
        }
        s.trim
            .reaches(s.ambient)
            .map_err(|e| ElabError::msg(format!("{refdes}: BME280 calibration: {e}")))?;
        Ok(s)
    }
}

/// `N` calibration bytes from a dump parameter (text or a list of text).
fn dump<const N: usize>(
    refdes: &str,
    name: &str,
    first: u8,
    value: &slabvolt_component_api::ParamValue,
) -> Result<[u8; N], ElabError> {
    let last = usize::from(first) + N - 1;
    let items = value.as_str_list().ok_or_else(|| {
        ElabError::msg(format!(
            "{refdes}: {name} must be the hex bytes of registers 0x{first:02X} to 0x{last:02X} as text, e.g. \"70 6B 43 \
             67 …\""
        ))
    })?;
    let mut bytes = Vec::with_capacity(N);
    for token in items
        .iter()
        .flat_map(|s| s.split(|c: char| c.is_whitespace() || c == ',' || c == ':' || c == ';'))
        .filter(|t| !t.is_empty())
    {
        let hex = token
            .strip_prefix("0x")
            .or_else(|| token.strip_prefix("0X"))
            .unwrap_or(token);
        let b = (1..=2)
            .contains(&hex.len())
            .then(|| u8::from_str_radix(hex, 16).ok())
            .flatten()
            .ok_or_else(|| {
                ElabError::msg(format!(
                    "{refdes}: {name}: '{token}' is not a hex byte (00 to FF), at register 0x{:02X}",
                    usize::from(first) + bytes.len()
                ))
            })?;
        bytes.push(b);
    }
    bytes.try_into().map_err(|b: Vec<u8>| {
        ElabError::msg(format!(
            "{refdes}: {name} has {} bytes; registers 0x{first:02X} to 0x{last:02X} are {N}",
            b.len()
        ))
    })
}

impl Trim {
    /// `BME280_compensate_T_int32` (§4.2.3): (0.01 °C, t_fine).
    pub fn compensate_t(&self, adc_t: i32) -> (i32, i32) {
        let t1 = i32::from(self.t1);
        let var1 = (((adc_t >> 3) - (t1 << 1)) * i32::from(self.t2)) >> 11;
        let d = (adc_t >> 4) - t1;
        let var2 = (((d * d) >> 12) * i32::from(self.t3)) >> 14;
        let t_fine = var1 + var2;
        ((t_fine * 5 + 128) >> 8, t_fine)
    }

    /// `BME280_compensate_P_int64` (§4.2.3): Pa in Q24.8.
    pub fn compensate_p(&self, adc_p: i32, t_fine: i32) -> u32 {
        let mut var1 = i64::from(t_fine) - 128000;
        let mut var2 = var1 * var1 * i64::from(self.p6);
        var2 += (var1 * i64::from(self.p5)) << 17;
        var2 += i64::from(self.p4) << 35;
        var1 = ((var1 * var1 * i64::from(self.p3)) >> 8) + ((var1 * i64::from(self.p2)) << 12);
        var1 = (((1i64 << 47) + var1) * i64::from(self.p1)) >> 33;
        if var1 == 0 {
            return 0;
        }
        let mut p: i64 = 1048576 - i64::from(adc_p);
        p = (((p << 31) - var2) * 3125) / var1;
        let var1 = (i64::from(self.p9) * (p >> 13) * (p >> 13)) >> 25;
        let var2 = (i64::from(self.p8) * p) >> 19;
        p = ((p + var1 + var2) >> 8) + (i64::from(self.p7) << 4);
        p as u32
    }

    /// `bme280_compensate_H_int32` (§4.2.3): %RH in Q22.10.
    pub fn compensate_h(&self, adc_h: i32, t_fine: i32) -> u32 {
        let (h1, h2, h3, h4, h5, h6) = (
            i32::from(self.h1),
            i32::from(self.h2),
            i32::from(self.h3),
            i32::from(self.h4),
            i32::from(self.h5),
            i32::from(self.h6),
        );
        let mut v = t_fine - 76800;
        v = ((((adc_h << 14) - (h4 << 20) - (h5 * v)) + 16384) >> 15)
            * (((((((v * h6) >> 10) * (((v * h3) >> 11) + 32768)) >> 10) + 2097152) * h2 + 8192) >> 14);
        v -= ((((v >> 15) * (v >> 15)) >> 7) * h1) >> 4;
        v = v.clamp(0, 419430400);
        (v >> 12) as u32
    }

    /// `BME280_compensate_T_double` (§8.1) of a continuous ADC value: °C.
    fn temperature(&self, adc: f64) -> f64 {
        let t1 = f64::from(self.t1);
        let var1 = (adc / 16384.0 - t1 / 1024.0) * f64::from(self.t2);
        let d = adc / 131072.0 - t1 / 8192.0;
        (var1 + d * d * f64::from(self.t3)) / 5120.0
    }

    /// `BME280_compensate_P_double` (§8.1) with a continuous t_fine: Pa.
    fn pressure(&self, adc: f64, t_fine: f64) -> f64 {
        let mut var1 = t_fine / 2.0 - 64000.0;
        let mut var2 = var1 * var1 * f64::from(self.p6) / 32768.0;
        var2 += var1 * f64::from(self.p5) * 2.0;
        var2 = var2 / 4.0 + f64::from(self.p4) * 65536.0;
        var1 = (f64::from(self.p3) * var1 * var1 / 524288.0 + f64::from(self.p2) * var1) / 524288.0;
        var1 = (1.0 + var1 / 32768.0) * f64::from(self.p1);
        let mut p = 1048576.0 - adc;
        p = (p - var2 / 4096.0) * 6250.0 / var1;
        let var1 = f64::from(self.p9) * p * p / 2147483648.0;
        let var2 = p * f64::from(self.p8) / 32768.0;
        p + (var1 + var2 + f64::from(self.p7)) / 16.0
    }

    /// `bme280_compensate_H_double` (§8.1) with a continuous t_fine, not
    /// clamped: %RH.
    fn humidity(&self, adc: f64, t_fine: f64) -> f64 {
        let v = t_fine - 76800.0;
        let h = (adc - (f64::from(self.h4) * 64.0 + f64::from(self.h5) / 16384.0 * v))
            * (f64::from(self.h2) / 65536.0
                * (1.0 + f64::from(self.h6) / 67108864.0 * v * (1.0 + f64::from(self.h3) / 67108864.0 * v)));
        h * (1.0 - f64::from(self.h1) * h / 524288.0)
    }

    /// The raw ADC values (continuous, 20, 20 and 16 bits full scale) that
    /// the part's compensation maps to `ambient`.
    pub fn raw(&self, ambient: Ambient) -> (f64, f64, f64) {
        let adc_t = solve(|x| self.temperature(x), ambient.temperature, 0.0, 1048575.0);
        let t_fine = ambient.temperature * 5120.0;
        let adc_p = solve(|x| self.pressure(x, t_fine), ambient.pressure, 0.0, 1048575.0);
        let adc_h = solve(|x| self.humidity(x, t_fine), ambient.humidity, 0.0, 65535.0);
        (adc_t, adc_p, adc_h)
    }
}

/// Where in `[lo, hi]` the monotonic `f` reaches `target` (an end if it
/// does not).
fn solve(f: impl Fn(f64) -> f64, target: f64, mut lo: f64, mut hi: f64) -> f64 {
    let rising = f(hi) > f(lo);
    for _ in 0..80 {
        let mid = 0.5 * (lo + hi);
        if (f(mid) < target) == rising {
            lo = mid;
        } else {
            hi = mid;
        }
    }
    0.5 * (lo + hi)
}

/// The air around the sensor.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ambient {
    /// °C.
    pub temperature: f64,
    /// Pa.
    pub pressure: f64,
    /// %RH.
    pub humidity: f64,
}

impl Ambient {
    /// 25 °C, 1013.25 hPa, 50 %RH.
    pub const ROOM: Self = Self {
        temperature: 25.0,
        pressure: 101325.0,
        humidity: 50.0,
    };
    /// The operating range (Table 1, Table 2, Table 3): −40 to 85 °C, 300
    /// to 1100 hPa, 0 to 100 %RH.
    pub const TEMPERATURE: (f64, f64) = (-40.0, 85.0);
    #[allow(missing_docs)]
    pub const PRESSURE: (f64, f64) = (30000.0, 110000.0);
    #[allow(missing_docs)]
    pub const HUMIDITY: (f64, f64) = (0.0, 100.0);
}

/// Oversampling ratio of an osrs field (Table 20, Table 23, Table 24): 0
/// for skipped.
fn oversampling(code: u8) -> u32 {
    match code & 7 {
        0 => 0,
        c @ 1..=4 => 1 << (c - 1),
        _ => 16,
    }
}

/// IIR filter coefficient (Table 28): 1 for off.
fn filter_coefficient(code: u8) -> u32 {
    match code & 7 {
        0 => 1,
        c @ 1..=3 => 1 << c,
        _ => 16,
    }
}

/// t_standby (Table 27).
fn t_standby(code: u8) -> SimTime {
    SimTime::from_us(match code & 7 {
        0 => 500,
        1 => 62_500,
        2 => 125_000,
        3 => 250_000,
        4 => 500_000,
        5 => 1_000_000,
        6 => 10_000,
        _ => 20_000,
    })
}

/// Typical measurement time (§9.1) of oversampling ratios T, P and H.
pub fn measurement_time(t: u32, p: u32, h: u32) -> SimTime {
    let extra = |os: u32| if os == 0 { 0 } else { 2000 * u64::from(os) + 500 };
    SimTime::from_us(1000 + 2000 * u64::from(t) + extra(p) + extra(h))
}

const SKIPPED_20: u32 = 0x80000;
const SKIPPED_16: u32 = 0x8000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    /// The next byte is a register address.
    Register,
    /// The next byte is data for the register address.
    Data,
    Read,
}

/// A running conversion and the settings it started with.
#[derive(Debug, Clone, Copy)]
struct Conversion {
    start: SimTime,
    end: SimTime,
    osrs_t: u8,
    osrs_p: u8,
    osrs_h: u8,
}

/// What the part is doing, for its supply current (§9.5, Table 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SupplyPhase {
    /// VDD below the power-on reset level.
    Off,
    /// Sleep mode (IDDSL).
    Sleep,
    /// The inactive period of normal mode (IDDSB).
    Standby,
    /// The first millisecond of a measurement.
    Start,
    /// Temperature measurement (IDDT).
    Temperature,
    /// Pressure measurement (IDDP).
    Pressure,
    /// Humidity measurement (IDDH).
    Humidity,
}

impl SupplyPhase {
    /// Every phase, in code order.
    pub const ALL: [Self; 7] = [
        Self::Off,
        Self::Sleep,
        Self::Standby,
        Self::Start,
        Self::Temperature,
        Self::Pressure,
        Self::Humidity,
    ];

    /// Typical VDD current (A). Table 1 gives IDDSL 0.1 µA, IDDSB 0.2 µA,
    /// IDDT 350 µA, IDDP 714 µA and IDDH 340 µA; §9.5's current formula
    /// charges the measurement's first millisecond 205 µA·ms, so 205 µA.
    pub fn current(self) -> f64 {
        match self {
            Self::Off => 0.0,
            Self::Sleep => 0.1e-6,
            Self::Standby => 0.2e-6,
            Self::Start => 205e-6,
            Self::Temperature => 350e-6,
            Self::Pressure => 714e-6,
            Self::Humidity => 340e-6,
        }
    }
}

/// The BME280 sensor, registers and I²C protocol.
#[derive(Debug, Clone)]
pub struct Bme280Core {
    trim: Trim,
    ambient: Ambient,
    sdo: bool,
    powered: bool,
    ready_at: SimTime,
    now: SimTime,
    ctrl_hum: u8,
    osrs_h: u8,
    ctrl_meas: u8,
    config: u8,
    data: [u8; 8],
    shadow: Option<[u8; 8]>,
    burst: bool,
    iir: [Option<f64>; 2],
    conversion: Option<Conversion>,
    mode_pending: bool,
    next_start: Option<SimTime>,
    phase: Phase,
    ptr: u8,
    measurements: u32,
}

impl Bme280Core {
    /// A part with `trim`, powered (ready after [`T_STARTUP`]) in `ambient`
    /// air, SDO at GND.
    pub fn new(trim: Trim, ambient: Ambient) -> Self {
        let mut c = Self {
            trim,
            ambient,
            sdo: false,
            powered: true,
            ready_at: T_STARTUP,
            now: SimTime::ZERO,
            ctrl_hum: 0,
            osrs_h: 0,
            ctrl_meas: 0,
            config: 0,
            data: [0; 8],
            shadow: None,
            burst: false,
            iir: [None; 2],
            conversion: None,
            mode_pending: false,
            next_start: None,
            phase: Phase::Idle,
            ptr: 0,
            measurements: 0,
        };
        c.reset_registers();
        c
    }

    fn reset_registers(&mut self) {
        self.ctrl_hum = 0;
        self.osrs_h = 0;
        self.ctrl_meas = 0;
        self.config = 0;
        self.data = pack(SKIPPED_20, SKIPPED_20, SKIPPED_16);
        self.shadow = None;
        self.burst = false;
        self.iir = [None; 2];
        self.conversion = None;
        self.mode_pending = false;
        self.next_start = None;
        self.phase = Phase::Idle;
        self.ptr = 0;
    }

    /// The air the sensor measures from the next conversion on.
    pub fn set_ambient(&mut self, ambient: Ambient) {
        self.ambient = ambient;
    }

    /// The air the sensor measures.
    pub fn ambient(&self) -> Ambient {
        self.ambient
    }

    /// The trimming parameters.
    pub fn trim(&self) -> &Trim {
        &self.trim
    }

    /// The SDO level, the address LSB.
    pub fn set_sdo(&mut self, high: bool) {
        self.sdo = high;
    }

    /// The 7-bit I²C address.
    pub fn address(&self) -> u8 {
        ADDRESS | u8::from(self.sdo)
    }

    /// VDD above or below the power-on reset level: a rising supply resets
    /// the part, which answers again [`T_STARTUP`] later.
    pub fn set_powered(&mut self, on: bool) {
        self.advance();
        if on && !self.powered {
            self.reset_registers();
            self.ready_at = self.now.saturating_add(T_STARTUP);
        }
        self.powered = on;
    }

    /// Whether the part answers on the bus now.
    pub fn ready(&self) -> bool {
        self.powered && self.now >= self.ready_at
    }

    /// Conversions completed.
    pub fn measurements(&self) -> u32 {
        self.measurements
    }

    /// The `mode` field the part is in (0 sleep, 1 or 2 forced, 3 normal).
    pub fn mode(&self) -> u8 {
        self.ctrl_meas & 3
    }

    /// Whether a conversion is running.
    pub fn measuring(&self) -> bool {
        self.conversion.is_some()
    }

    /// What the part draws from VDD now (§9.5) and when that next changes.
    pub fn supply(&self) -> (SupplyPhase, Option<SimTime>) {
        if !self.powered {
            return (SupplyPhase::Off, None);
        }
        if let Some(c) = self.conversion {
            let mut t = c.start.saturating_add(SimTime::from_us(1000));
            if self.now < t {
                return (SupplyPhase::Start, Some(t));
            }
            let part = |os: u8, extra: u64| {
                let n = u64::from(oversampling(os));
                if n == 0 { 0 } else { 2000 * n + extra }
            };
            for (phase, us) in [
                (SupplyPhase::Temperature, part(c.osrs_t, 0)),
                (SupplyPhase::Pressure, part(c.osrs_p, 500)),
                (SupplyPhase::Humidity, part(c.osrs_h, 500)),
            ] {
                t = t.saturating_add(SimTime::from_us(us));
                if us > 0 && self.now < t {
                    return (phase, Some(t));
                }
            }
            return (SupplyPhase::Humidity, Some(c.end));
        }
        let idle = if self.mode() == 3 {
            SupplyPhase::Standby
        } else {
            SupplyPhase::Sleep
        };
        (idle, self.next_start.filter(|&s| s > self.now))
    }

    /// Bring the model up to `now` (conversions that have ended, or are
    /// due to start, take effect).
    pub fn advance_to(&mut self, now: SimTime) {
        self.now = self.now.max(now);
        self.advance();
    }

    /// Register `addr` as a read returns it (no side effects).
    pub fn register(&self, addr: u8) -> u8 {
        let (a, b) = self.trim.registers();
        match addr {
            reg::CALIB00..=reg::CALIB25 => a[usize::from(addr - reg::CALIB00)],
            reg::ID => CHIP_ID,
            reg::CALIB26..=reg::CALIB32 => b[usize::from(addr - reg::CALIB26)],
            reg::CTRL_HUM => self.ctrl_hum,
            reg::STATUS => u8::from(self.conversion.is_some()) << 3,
            reg::CTRL_MEAS => self.ctrl_meas,
            reg::CONFIG => self.config,
            reg::PRESS_MSB..=reg::HUM_LSB => self.data[usize::from(addr - reg::PRESS_MSB)],
            _ => 0,
        }
    }

    fn write_register(&mut self, addr: u8, v: u8) {
        match addr {
            reg::RESET if v == RESET_WORD => {
                self.reset_registers();
                self.ready_at = self.now.saturating_add(T_STARTUP);
            }
            reg::CTRL_HUM => self.ctrl_hum = v & 0x07,
            reg::CTRL_MEAS => {
                self.ctrl_meas = v;
                self.osrs_h = self.ctrl_hum & 7;
                if self.conversion.is_some() {
                    self.mode_pending = true;
                } else {
                    self.enter_mode(self.now);
                }
            }
            // §5.4.6: writes to config in normal mode may be ignored; this
            // part ignores them.
            reg::CONFIG if self.mode() != 3 => {
                self.config = v & 0xfd;
                self.iir = [None; 2];
            }
            _ => {}
        }
    }

    fn enter_mode(&mut self, at: SimTime) {
        self.next_start = match self.mode() {
            0 => None,
            _ => Some(at),
        };
    }

    /// Run conversions up to `now`.
    fn advance(&mut self) {
        loop {
            if let Some(c) = self.conversion
                && c.end <= self.now
            {
                self.finish(c);
                continue;
            }
            if let Some(s) = self.next_start
                && s <= self.now
                && self.conversion.is_none()
            {
                self.next_start = None;
                let (osrs_t, osrs_p, osrs_h) = (self.ctrl_meas >> 5, (self.ctrl_meas >> 2) & 7, self.osrs_h);
                self.conversion = Some(Conversion {
                    start: s,
                    end: s.saturating_add(measurement_time(
                        oversampling(osrs_t),
                        oversampling(osrs_p),
                        oversampling(osrs_h),
                    )),
                    osrs_t,
                    osrs_p,
                    osrs_h,
                });
                continue;
            }
            break;
        }
    }

    fn finish(&mut self, c: Conversion) {
        self.conversion = None;
        self.measurements += 1;
        let (adc_t, adc_p, adc_h) = self.trim.raw(self.ambient);
        let coef = filter_coefficient(self.config >> 2);
        let t = self.filtered(0, adc_t, c.osrs_t, coef);
        let p = self.filtered(1, adc_p, c.osrs_p, coef);
        let h = if c.osrs_h == 0 {
            SKIPPED_16
        } else {
            (adc_h.round() as u32).min(0xffff)
        };
        let data = pack(p, t, h);
        if self.burst {
            self.shadow = Some(data);
        } else {
            self.data = data;
        }
        if self.mode_pending {
            self.mode_pending = false;
            self.enter_mode(c.end);
        } else if self.mode() == 3 {
            self.next_start = Some(c.end.saturating_add(t_standby(self.config >> 5)));
        } else {
            // Forced: back to sleep.
            self.ctrl_meas &= !3;
        }
    }

    /// A 20-bit pressure or temperature result (`k` 0 temperature, 1
    /// pressure).
    fn filtered(&mut self, k: usize, adc: f64, osrs: u8, coef: u32) -> u32 {
        if osrs == 0 {
            return SKIPPED_20;
        }
        if coef > 1 {
            let c = f64::from(coef);
            let v = self.iir[k].map_or(adc, |old| (old * (c - 1.0) + adc) / c);
            self.iir[k] = Some(v);
            return (v.round() as u32).min(0xfffff);
        }
        let drop = 4 - oversampling(osrs).trailing_zeros();
        ((adc / f64::from(1u32 << drop)).round() as u32).min(0xfffff >> drop) << drop
    }
}

/// press, temp, hum as registers 0xF7 to 0xFE.
fn pack(p: u32, t: u32, h: u32) -> [u8; 8] {
    let b20 = |v: u32| [(v >> 12) as u8, (v >> 4) as u8, ((v & 0xf) << 4) as u8];
    let [p0, p1, p2] = b20(p);
    let [t0, t1, t2] = b20(t);
    [p0, p1, p2, t0, t1, t2, (h >> 8) as u8, h as u8]
}

impl I2cTarget for Bme280Core {
    fn responds_to(&self, addr: u8) -> bool {
        self.ready() && addr == self.address()
    }

    fn addressed(&mut self, read: bool) -> bool {
        self.phase = if read {
            self.burst = true;
            Phase::Read
        } else {
            Phase::Register
        };
        true
    }

    fn write(&mut self, byte: u8) -> bool {
        match self.phase {
            Phase::Register => {
                self.ptr = byte;
                self.phase = Phase::Data;
            }
            Phase::Data => {
                self.write_register(self.ptr, byte);
                if self.phase == Phase::Data {
                    self.phase = Phase::Register;
                }
            }
            Phase::Idle | Phase::Read => return false,
        }
        true
    }

    fn read(&mut self) -> u8 {
        let b = self.register(self.ptr);
        self.ptr = self.ptr.wrapping_add(1);
        b
    }

    fn stop(&mut self) {
        if self.burst {
            self.burst = false;
            if let Some(d) = self.shadow.take() {
                self.data = d;
            }
        }
        self.phase = Phase::Idle;
    }

    fn at(&mut self, now: SimTime) {
        self.now = self.now.max(now);
        self.advance();
    }
}

// ---------------------------------------------------------------------------
// Pin level
// ---------------------------------------------------------------------------

/// Input low level, a fraction of VDDIO (Table 32, Vil_si).
pub const VIL_FRACTION: f64 = 0.2;
/// Input high level, a fraction of VDDIO (Table 32, Vih_si).
pub const VIH_FRACTION: f64 = 0.8;
/// SDI output low level, a fraction of VDDIO, at 3 mA and VDDIO = 1.62 V
/// (Table 32, Vol_SDI).
pub const VOL_FRACTION: f64 = 0.2;
/// The IOL of the VOL specification (A).
pub const IOL: f64 = 3.0e-3;
/// The internal CSB pull-up to VDDIO, typical (Table 32, Rpull).
pub const R_CSB_PULL_UP: f64 = 120e3;
/// SDI is delayed against SCK by typically 100 ns (§6.4.2).
pub const T_SDI_DELAY: SimTime = SimTime::from_ns(100);
/// SCK falling to SDI output, typically 140 ns (§6.4.2).
pub const T_OUTPUT_DELAY: SimTime = SimTime::from_ns(140);
/// VDD level of the start-up condition (Table 1, tstartup: VDD > 1.58 V).
pub const V_POR: f64 = 1.58;

/// SDA level changes after the SDI input delay: bit 21, the level in bit 0.
const SDI_DELAYED: u32 = 1 << 21;
const VDD_LOW: u32 = 8;
const VDD_OK: u32 = 9;
const CSB_LOW: u32 = 10;
const SDO_LOW: u32 = 11;
const SDO_HIGH: u32 = 12;
/// A supply-current phase boundary.
const SUPPLY_TICK: u32 = 13;

/// The analog engine's code that sets the VDD current to `phase`'s.
fn supply_code(engine: u32, phase: SupplyPhase) -> u32 {
    let k = SupplyPhase::ALL.iter().position(|&p| p == phase).unwrap_or(0) as u32;
    (1 << 30) | ((engine & 0xff) << 16) | (2 << 12) | k
}

struct Bme280Engine {
    name: String,
    time: SimTime,
    id: u32,
    analog: u32,
    phy: TargetPhy,
    /// The levels the front end has seen, per line (SDA after its delay).
    levels: [bool; 2],
    /// CSB has been low: the part chose SPI (§6: I²C stays off until the
    /// next power-on reset).
    spi: Arc<Mutex<bool>>,
    device: Arc<Mutex<Bme280Core>>,
    /// The VDD current phase the analog side has.
    supply: SupplyPhase,
    /// The supply-phase boundary a tick is scheduled for.
    tick: Option<SimTime>,
}

impl Engine for Bme280Engine {
    fn name(&self) -> &str {
        &self.name
    }
    fn local_time(&self) -> SimTime {
        self.time
    }
    fn advance_to(&mut self, limit: SimTime, _cx: &mut SyncCtx<'_>) -> Result<SimTime, EngineError> {
        self.time = self.time.max(limit);
        Ok(limit)
    }
    fn is_quiescent(&self) -> bool {
        true
    }
    fn on_event(&mut self, ev: &Event, cx: &mut SyncCtx<'_>) -> Result<(), EngineError> {
        let mut dev = self.device.lock().expect("BME280 model");
        dev.at(ev.at);
        let line = match ev.code {
            VDD_LOW | VDD_OK => {
                dev.set_powered(ev.code == VDD_OK);
                if ev.code == VDD_OK {
                    *self.spi.lock().expect("BME280 CSB") = false;
                }
                None
            }
            CSB_LOW => {
                *self.spi.lock().expect("BME280 CSB") = true;
                None
            }
            SDO_LOW | SDO_HIGH => {
                dev.set_sdo(ev.code == SDO_HIGH);
                None
            }
            SUPPLY_TICK => None,
            code if code & SDI_DELAYED != 0 => Some((I2cLine::Sda, code & 1 == 1)),
            code => match decode_level(code) {
                Some((I2cLine::Sda, high)) => {
                    cx.schedule(
                        ev.at.saturating_add(T_SDI_DELAY),
                        self.id,
                        SDI_DELAYED | u32::from(high),
                    );
                    None
                }
                other => other,
            },
        };
        // Unpowered, or in SPI mode, the part keeps SDI high-Z (§3.2).
        let off = !dev.powered || *self.spi.lock().expect("BME280 CSB");
        if off && self.phy.sinking() {
            self.phy = TargetPhy::new(self.levels[I2cLine::Scl as usize], self.levels[I2cLine::Sda as usize]);
            cx.schedule(ev.at, self.analog, pad_code(self.id, I2cLine::Sda, false));
        }
        if let Some((line, high)) = line {
            self.levels[line as usize] = high;
            let sink = if off {
                self.phy.line(line, high, &mut Silent)
            } else {
                self.phy.line(line, high, &mut *dev)
            };
            if let Some(sink) = sink {
                cx.schedule(
                    ev.at.saturating_add(T_OUTPUT_DELAY),
                    self.analog,
                    pad_code(self.id, I2cLine::Sda, sink),
                );
            }
        }
        // The supply current follows what the part is doing (§9.5).
        dev.advance_to(ev.at);
        let (phase, next) = dev.supply();
        if phase != self.supply {
            self.supply = phase;
            cx.schedule(ev.at, self.analog, supply_code(self.id, phase));
        }
        if let Some(t) = next
            && self.tick != Some(t)
        {
            self.tick = Some(t);
            cx.schedule(t, self.id, SUPPLY_TICK);
        }
        Ok(())
    }
}

/// A target that answers nothing (the bus as an unpowered part sees it).
struct Silent;

impl I2cTarget for Silent {
    fn responds_to(&self, _addr: u8) -> bool {
        false
    }
    fn addressed(&mut self, _read: bool) -> bool {
        false
    }
    fn write(&mut self, _byte: u8) -> bool {
        false
    }
    fn read(&mut self) -> u8 {
        0xff
    }
}

/// A BME280 on the LGA's pins (Table 35): GND_1, CSB, SDI, SCK, SDO,
/// VDDIO, GND_7 and VDD (the two grounds carry their pin number and are
/// tied inside), with CSB at VDDIO for I²C and SDO choosing the address.
pub struct Bme280 {
    info: ComponentInfo,
    pad: OpenDrainPad,
    nets: Nets,
    vdd_net: String,
    csb_net: String,
    sdo_net: String,
    spi: Arc<Mutex<bool>>,
    reported_spi: bool,
    device: Arc<Mutex<Bme280Core>>,
    engine: Option<Bme280Engine>,
}

impl Bme280 {
    /// Part id of the pack entry.
    pub const PART_ID: &'static str = "bosch.bme280-lga";

    /// A BME280 `refdes` with [`Trim::TYPICAL`] in [`Ambient::ROOM`] air.
    pub fn new(refdes: &str) -> Self {
        let pins = [
            ("VDD", PinKind::Power),
            ("VDDIO", PinKind::Power),
            ("GND_1", PinKind::Ground),
            ("GND_7", PinKind::Ground),
            ("CSB", PinKind::Input),
            ("SDI", PinKind::Bidir),
            ("SCK", PinKind::Input),
            ("SDO", PinKind::Input),
        ]
        .into_iter()
        .map(|(name, kind)| PinSpec {
            name: name.into(),
            kind,
        })
        .collect();
        Self {
            info: ComponentInfo {
                part_id: Self::PART_ID.into(),
                refdes: refdes.to_owned(),
                pins,
            },
            // VOL ≤ 0.2·VDDIO at 3 mA with VDDIO = 1.62 V: at most 108 Ω.
            // The datasheet gives no pin capacitance; UM10204's 10 pF
            // limit is used.
            pad: OpenDrainPad {
                r_on: VOL_FRACTION * 1.62 / IOL,
                c_pin: CI_MAX,
            },
            nets: Nets::default(),
            vdd_net: String::new(),
            csb_net: String::new(),
            sdo_net: String::new(),
            spi: Arc::new(Mutex::new(false)),
            reported_spi: false,
            device: Arc::new(Mutex::new(Bme280Core::new(Trim::TYPICAL, Ambient::ROOM))),
            engine: None,
        }
    }

    /// Build from numeric parameters (see [`Bme280Settings::from_params`];
    /// the calibration dumps are text, so they need [`Self::from_settings`]).
    pub fn from_params(refdes: &str, params: &std::collections::BTreeMap<String, f64>) -> Result<Self, ElabError> {
        let typed = params
            .iter()
            .map(|(k, v)| (k.clone(), slabvolt_component_api::ParamValue::Number(*v)))
            .collect();
        Ok(Self::from_settings(
            refdes,
            Bme280Settings::from_params(refdes, &typed)?,
        ))
    }

    /// A BME280 `refdes` with `settings`.
    pub fn from_settings(refdes: &str, settings: Bme280Settings) -> Self {
        let e = Self::new(refdes);
        *e.device.lock().expect("BME280 model") = Bme280Core::new(settings.trim, settings.ambient);
        e
    }

    /// The sensor model (shared with the running engine).
    pub fn device(&self) -> Arc<Mutex<Bme280Core>> {
        Arc::clone(&self.device)
    }
}

impl Component for Bme280 {
    fn info(&self) -> &ComponentInfo {
        &self.info
    }
    fn bus_ports(&self) -> Vec<BusPort> {
        vec![BusPort::i2c("i2c", "SDI", "SCK")]
    }
    fn elaborate(&mut self, cx: &mut dyn ElabCtx) -> Result<(), ElabError> {
        self.nets = Nets::read_pins(cx, "SDI", "SCK", "VDDIO")?;
        let name = self.info.refdes.to_ascii_lowercase();
        let gnd = cx.pin_node("GND_1")?;
        let gnd7 = cx.pin_node("GND_7")?;
        cx.add_device(Box::new(Resistor::new(&format!("{name}.gnd_tie"), gnd, gnd7, 1e-3)))?;
        let sdi = cx.pin_node("SDI")?;
        let vddio = cx.pin_node("VDDIO")?;
        for (pin, slot) in [("VDD", 0), ("CSB", 1), ("SDO", 2)] {
            let v = cx.pin_node(pin)?;
            let net = crate::net_name(cx.circuit_mut(), v);
            match slot {
                0 => self.vdd_net = net,
                1 => self.csb_net = net,
                _ => self.sdo_net = net,
            }
        }
        cx.add_device(Box::new(PinDriver::new(
            &format!("{name}.sda_od"),
            sdi,
            gnd,
            0.0,
            PinDriver::HI_Z,
        )))?;
        for pin in ["SDI", "SCK", "SDO", "CSB"] {
            let node = cx.pin_node(pin)?;
            cx.add_device(Box::new(Capacitor::new(
                &format!("{name}.{}_ci", pin.to_ascii_lowercase()),
                node,
                gnd,
                self.pad.c_pin,
                None,
            )))?;
        }
        let csb = cx.pin_node("CSB")?;
        cx.add_device(Box::new(Resistor::new(
            &format!("{name}.csb_pu"),
            vddio,
            csb,
            R_CSB_PULL_UP,
        )))?;
        // The supply current (§9.5), set by the engine as the part works.
        let vdd = cx.pin_node("VDD")?;
        cx.add_device(Box::new(CurrentSource::new(
            &format!("{name}.idd"),
            vdd,
            gnd,
            SourceValue::dc(0.0),
        )))?;
        Ok(())
    }
    fn attach(&mut self, cx: &mut dyn AttachCtx) -> Result<(), ElabError> {
        let refdes = self.info.refdes.clone();
        let name = refdes.to_ascii_lowercase();
        let (id, analog, scl, sda) = attach_pads_at(
            cx,
            &refdes,
            &name,
            &self.nets,
            self.pad,
            true,
            (VIL_FRACTION, VIH_FRACTION),
        )?;
        let vddio = format!("v({})", self.nets.vdd);
        let v_io = cx.op_value(&vddio).unwrap_or(0.0);
        let vdd = format!("v({})", self.vdd_net);
        let csb = format!("v({})", self.csb_net);
        let sdo = format!("v({})", self.sdo_net);
        let powered = cx.op_value(&vdd).unwrap_or(0.0) > V_POR;
        let csb_low = cx.op_value(&csb).unwrap_or(0.0) < VIL_FRACTION * v_io;
        let sdo_high = cx.op_value(&sdo).unwrap_or(0.0) > 0.5 * v_io;
        {
            let mut dev = self.device.lock().expect("BME280 model");
            dev.set_sdo(sdo_high);
            dev.set_powered(powered);
        }
        *self.spi.lock().expect("BME280 CSB") = csb_low;
        let supply = if powered { SupplyPhase::Sleep } else { SupplyPhase::Off };
        let idd = format!("{name}.idd");
        let analog_engine: &mut AnalogEngine = cx.analog();
        for phase in SupplyPhase::ALL {
            analog_engine.on_code(
                supply_code(id, phase),
                vec![SetParam {
                    device: idd.clone(),
                    param: "dc".into(),
                    value: phase.current(),
                }],
            );
        }
        analog_engine
            .set(&idd, "dc", supply.current())
            .map_err(|e| ElabError::msg(format!("{refdes}: VDD current: {e}")))?;
        for (edge, code) in [(Edge::Rising, VDD_OK), (Edge::Falling, VDD_LOW)] {
            analog_engine
                .watch(&vdd, V_POR, edge, id, code)
                .map_err(|e| ElabError::msg(format!("{refdes}: VDD: {e}")))?;
        }
        analog_engine
            .watch_relative(&csb, &vddio, VIL_FRACTION, Edge::Falling, id, CSB_LOW)
            .map_err(|e| ElabError::msg(format!("{refdes}: CSB: {e}")))?;
        for (edge, fraction, code) in [
            (Edge::Rising, VIH_FRACTION, SDO_HIGH),
            (Edge::Falling, VIL_FRACTION, SDO_LOW),
        ] {
            analog_engine
                .watch_relative(&sdo, &vddio, fraction, edge, id, code)
                .map_err(|e| ElabError::msg(format!("{refdes}: SDO: {e}")))?;
        }
        self.engine = Some(Bme280Engine {
            name: format!("{refdes} BME280"),
            time: SimTime::ZERO,
            id,
            analog,
            phy: TargetPhy::new(scl, sda),
            levels: {
                let mut l = [sda; 2];
                l[I2cLine::Scl as usize] = scl;
                l
            },
            spi: Arc::clone(&self.spi),
            device: Arc::clone(&self.device),
            supply,
            tick: None,
        });
        Ok(())
    }
    fn has_engine(&self) -> bool {
        true
    }
    fn take_engine(&mut self) -> Option<Box<dyn Engine>> {
        self.engine.take().map(|e| Box::new(e) as Box<dyn Engine>)
    }
    fn commit(&mut self, _view: &dyn SolutionView, _t: SimTime) -> Health {
        let spi = *self.spi.lock().expect("BME280 CSB");
        if spi && !self.reported_spi {
            self.reported_spi = true;
            return Health::Warning(format!(
                "{}: CSB was pulled low, which selects SPI; the BME280 ignores I²C until VDD is cycled \
                 (tie CSB to VDDIO for I²C)",
                self.info.refdes
            ));
        }
        self.reported_spi = spi;
        Health::Ok
    }
    fn terminal_currents(&self, _view: &dyn SolutionView, out: &mut [f64]) {
        out.fill(0.0);
    }
    fn reports_terminal_currents(&self) -> bool {
        false
    }
    fn readings(&self, _view: &dyn SolutionView, out: &mut Vec<(String, f64)>) {
        let dev = self.device.lock().expect("BME280 model");
        let a = dev.ambient();
        out.push(("temperature".into(), a.temperature));
        out.push(("pressure".into(), a.pressure));
        out.push(("humidity".into(), a.humidity));
        out.push(("mode".into(), f64::from(dev.mode())));
        out.push(("measurements".into(), f64::from(dev.measurements())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i2c::I2cBus;
    use slabvolt_component_api::bus::i2c::{I2cEvent, I2cOp};

    /// The bus owns its targets; this one shares the model with the test.
    struct Shared(Arc<Mutex<Bme280Core>>);

    impl I2cTarget for Shared {
        fn responds_to(&self, addr: u8) -> bool {
            self.0.lock().unwrap().responds_to(addr)
        }
        fn addressed(&mut self, read: bool) -> bool {
            self.0.lock().unwrap().addressed(read)
        }
        fn write(&mut self, byte: u8) -> bool {
            self.0.lock().unwrap().write(byte)
        }
        fn read(&mut self) -> u8 {
            self.0.lock().unwrap().read()
        }
        fn stop(&mut self) {
            self.0.lock().unwrap().stop()
        }
        fn at(&mut self, now: SimTime) {
            self.0.lock().unwrap().at(now)
        }
    }

    fn rig(ambient: Ambient) -> (I2cBus, Arc<Mutex<Bme280Core>>) {
        let dev = Arc::new(Mutex::new(Bme280Core::new(Trim::TYPICAL, ambient)));
        let mut bus = I2cBus::new();
        bus.add(Box::new(Shared(Arc::clone(&dev))));
        (bus, dev)
    }

    fn data(events: &[I2cEvent]) -> Vec<u8> {
        events
            .iter()
            .filter_map(|e| match e {
                I2cEvent::Data { byte, .. } => Some(*byte),
                _ => None,
            })
            .collect()
    }

    fn read(bus: &mut I2cBus, reg: u8, len: usize) -> Vec<u8> {
        let ev = bus.run(&[I2cOp::WriteRead {
            addr: ADDRESS,
            data: vec![reg],
            len,
        }]);
        data(&ev)[1..].to_vec()
    }

    fn write(bus: &mut I2cBus, pairs: &[u8]) {
        bus.run(&[I2cOp::Write {
            addr: ADDRESS,
            data: pairs.to_vec(),
        }]);
    }

    /// What firmware does with the calibration registers (Table 16).
    fn trim_from(a: &[u8], b: &[u8]) -> Trim {
        let u = |k: usize| u16::from_le_bytes([a[k], a[k + 1]]);
        let s = |k: usize| u(k) as i16;
        Trim {
            t1: u(0),
            t2: s(2),
            t3: s(4),
            p1: u(6),
            p2: s(8),
            p3: s(10),
            p4: s(12),
            p5: s(14),
            p6: s(16),
            p7: s(18),
            p8: s(20),
            p9: s(22),
            h1: a[25],
            h2: i16::from_le_bytes([b[0], b[1]]),
            h3: b[2],
            h4: (i16::from(b[3] as i8) << 4) | i16::from(b[4] & 0x0f),
            h5: (i16::from(b[5] as i8) << 4) | i16::from(b[4] >> 4),
            h6: b[6] as i8,
        }
    }

    /// Compensated readings from data registers 0xF7 to 0xFE: °C, Pa, %RH.
    fn readings(trim: &Trim, d: &[u8]) -> (f64, f64, f64) {
        let b20 = |k: usize| (i32::from(d[k]) << 12) | (i32::from(d[k + 1]) << 4) | (i32::from(d[k + 2]) >> 4);
        let (t, t_fine) = trim.compensate_t(b20(3));
        let p = trim.compensate_p(b20(0), t_fine);
        let h = trim.compensate_h((i32::from(d[6]) << 8) | i32::from(d[7]), t_fine);
        (f64::from(t) / 100.0, f64::from(p) / 256.0, f64::from(h) / 1024.0)
    }

    #[test]
    fn nacks_until_the_start_up_time_then_reads_the_chip_id() {
        let (mut bus, _dev) = rig(Ambient::ROOM);
        bus.at(SimTime::from_us(1999));
        let ev = bus.run(&[I2cOp::WriteRead {
            addr: ADDRESS,
            data: vec![reg::ID],
            len: 1,
        }]);
        assert!(matches!(ev[1], I2cEvent::Address { ack: false, .. }), "{ev:?}");
        bus.at(T_STARTUP);
        assert_eq!(read(&mut bus, reg::ID, 1), [CHIP_ID]);
        assert_eq!(read(&mut bus, reg::RESET, 1), [0]);
        // Reset values (Table 18).
        assert_eq!(read(&mut bus, reg::CTRL_HUM, 4), [0, 0, 0, 0]);
        assert_eq!(read(&mut bus, reg::PRESS_MSB, 8), [0x80, 0, 0, 0x80, 0, 0, 0x80, 0]);
    }

    #[test]
    fn sdo_selects_the_address() {
        let mut c = Bme280Core::new(Trim::TYPICAL, Ambient::ROOM);
        c.at(T_STARTUP);
        let answered = |c: &Bme280Core| (0..0x80).filter(|&a| c.responds_to(a)).collect::<Vec<u8>>();
        assert_eq!(answered(&c), [0x76]);
        c.set_sdo(true);
        assert_eq!(answered(&c), [0x77]);
    }

    #[test]
    fn calibration_registers_read_back_as_the_trim() {
        let (mut bus, dev) = rig(Ambient::ROOM);
        bus.at(T_STARTUP);
        let a = read(&mut bus, reg::CALIB00, 26);
        let b = read(&mut bus, reg::CALIB26, 7);
        assert_eq!(trim_from(&a, &b), *dev.lock().unwrap().trim());
        // Negative 12-bit H4 and H5 survive the nibble packing.
        let t = Trim {
            h4: -300,
            h5: -7,
            ..Trim::TYPICAL
        };
        let (a, b) = t.registers();
        assert_eq!(trim_from(&a, &b), t);
    }

    #[test]
    fn compensation_reads_the_ambient_back_within_the_output_resolution() {
        // Table 1 to Table 3: output resolution 0.01 °C, 0.18 Pa and
        // 0.008 %RH, at 20-bit (the IIR filter's resolution) and 16-bit
        // ADC values. Through the datasheet's integer formulas pressure
        // is off by up to 0.43 Pa more: BME280_compensate_T_int32 drops
        // the three low bits of adc_T (adc_T >> 3), so its t_fine is up
        // to 13 counts (2.5 mK) off, and the pressure formula's
        // temperature terms carry that. The double formulas with the
        // true t_fine are within half a pressure step.
        let trim = Trim::TYPICAL;
        let (mut worst_t, mut worst_p, mut worst_h, mut worst_exact) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for temperature in [-40.0, -10.0, 0.0, 23.456, 25.0, 61.237, 85.0] {
            for pressure in [30000.0, 70000.0, 101325.0, 110000.0] {
                for humidity in [0.5, 20.0, 50.0, 80.0, 99.5] {
                    let a = Ambient {
                        temperature,
                        pressure,
                        humidity,
                    };
                    let (t, p, h) = trim.raw(a);
                    let d = pack(p.round() as u32, t.round() as u32, h.round() as u32);
                    let (rt, rp, rh) = readings(&trim, &d);
                    worst_t = worst_t.max((rt - temperature).abs());
                    worst_p = worst_p.max((rp - pressure).abs());
                    worst_h = worst_h.max((rh - humidity).abs());
                    let exact = trim.pressure(p.round(), temperature * 5120.0);
                    worst_exact = worst_exact.max((exact - pressure).abs());
                }
            }
        }
        eprintln!(
            "worst error: {worst_t:.4} °C, {worst_p:.3} Pa ({worst_exact:.3} Pa from the double formula), {worst_h:.4} %RH"
        );
        assert!(worst_exact <= 0.09, "{worst_exact} Pa");
        assert!(worst_t <= 0.01, "{worst_t} °C");
        assert!(worst_p <= 0.5, "{worst_p} Pa");
        assert!(worst_h <= 0.02, "{worst_h} %RH");
    }

    #[test]
    fn forced_mode_measures_once_after_the_measurement_time_and_sleeps() {
        let (mut bus, dev) = rig(Ambient::ROOM);
        let t0 = T_STARTUP;
        bus.at(t0);
        // osrs_h ×1, then osrs_t ×2, osrs_p ×16, forced: 1 + 4 + 32.5 +
        // 2.5 = 40 ms.
        write(
            &mut bus,
            &[reg::CTRL_HUM, 0b001, reg::CTRL_MEAS, (0b010 << 5) | (0b101 << 2) | 0b01],
        );
        let tm = measurement_time(2, 16, 1);
        assert_eq!(tm, SimTime::from_ms(40));
        bus.at(t0.saturating_add(SimTime(tm.0 - 1)));
        assert_eq!(read(&mut bus, reg::STATUS, 1), [0x08]);
        assert_eq!(read(&mut bus, reg::PRESS_MSB, 1), [0x80]);
        bus.at(t0.saturating_add(tm));
        assert_eq!(read(&mut bus, reg::STATUS, 1), [0x00]);
        assert_eq!(read(&mut bus, reg::CTRL_MEAS, 1)[0] & 3, 0, "back to sleep");
        let d = read(&mut bus, reg::PRESS_MSB, 8);
        let (t, p, h) = readings(&Trim::TYPICAL, &d);
        assert!((t - 25.0).abs() <= 0.01 && (p - 101325.0).abs() < 1.0 && (h - 50.0).abs() < 0.02);
        // osrs_t ×2 without the filter is 17 bits: xlsb bits 6:4 clear.
        assert_eq!(d[5] & 0x70, 0);
        bus.at(SimTime::from_secs_f64(1.0));
        assert_eq!(dev.lock().unwrap().measurements(), 1);
    }

    #[test]
    fn humidity_oversampling_waits_for_a_ctrl_meas_write() {
        let (mut bus, _dev) = rig(Ambient::ROOM);
        bus.at(T_STARTUP);
        write(&mut bus, &[reg::CTRL_MEAS, (1 << 5) | (1 << 2)]);
        write(&mut bus, &[reg::CTRL_HUM, 1, reg::CTRL_MEAS, (1 << 5) | (1 << 2) | 1]);
        bus.at(SimTime::from_ms(20));
        // Humidity was measured: not the skipped value.
        assert_ne!(read(&mut bus, 0xFD, 2), [0x80, 0x00]);
        let (mut bus, _dev) = rig(Ambient::ROOM);
        bus.at(T_STARTUP);
        write(&mut bus, &[reg::CTRL_MEAS, (1 << 5) | (1 << 2)]);
        write(&mut bus, &[reg::CTRL_HUM, 1]);
        write(&mut bus, &[reg::CONFIG, 0]);
        // A forced measurement started by a config write? No: only
        // ctrl_meas starts one, so the data stay at their reset values.
        bus.at(SimTime::from_ms(20));
        assert_eq!(read(&mut bus, 0xFD, 2), [0x80, 0x00]);
    }

    #[test]
    fn normal_mode_cycles_with_t_standby_and_the_filter_settles() {
        let (mut bus, dev) = rig(Ambient::ROOM);
        bus.at(T_STARTUP);
        // t_sb 62.5 ms, filter 4, then normal with ×1 ×1: 1 + 2 + 2.5 =
        // 5.5 ms per measurement, 68 ms per cycle.
        write(
            &mut bus,
            &[
                reg::CONFIG,
                (0b001 << 5) | (0b010 << 2),
                reg::CTRL_MEAS,
                (1 << 5) | (1 << 2) | 3,
            ],
        );
        let period = measurement_time(1, 1, 0).saturating_add(SimTime::from_us(62_500));
        assert_eq!(period, SimTime::from_us(68_000));
        bus.at(T_STARTUP.saturating_add(SimTime(10 * period.0)));
        assert_eq!(dev.lock().unwrap().measurements(), 10);
        // A config write in normal mode is ignored.
        write(&mut bus, &[reg::CONFIG, 0]);
        assert_eq!(read(&mut bus, reg::CONFIG, 1), [(0b001 << 5) | (0b010 << 2)]);
        // A step in pressure: the filtered output moves by 1/4 of the
        // remaining step per sample (Table 6).
        let before = readings(&Trim::TYPICAL, &read(&mut bus, reg::PRESS_MSB, 8)).1;
        dev.lock().unwrap().set_ambient(Ambient {
            pressure: 100325.0,
            ..Ambient::ROOM
        });
        bus.at(T_STARTUP.saturating_add(SimTime(11 * period.0)));
        let after = readings(&Trim::TYPICAL, &read(&mut bus, reg::PRESS_MSB, 8)).1;
        assert!((before - 101325.0).abs() < 1.0, "{before}");
        assert!((after - 101075.0).abs() < 1.0, "{after}: 1/4 of the 1000 Pa step");
        bus.at(T_STARTUP.saturating_add(SimTime(80 * period.0)));
        let settled = readings(&Trim::TYPICAL, &read(&mut bus, reg::PRESS_MSB, 8)).1;
        assert!((settled - 100325.0).abs() < 1.0, "{settled}");
    }

    #[test]
    fn a_burst_read_sees_one_measurement_and_new_data_wait_for_stop() {
        let mut c = Bme280Core::new(Trim::TYPICAL, Ambient::ROOM);
        c.at(T_STARTUP);
        assert!(c.addressed(false) && c.write(reg::CTRL_MEAS) && c.write((1 << 5) | (1 << 2) | 1));
        c.stop();
        let tm = measurement_time(1, 1, 0);
        c.at(T_STARTUP.saturating_add(tm));
        let first = c.register(reg::PRESS_MSB + 1);
        // Start a burst read, then a second measurement ends during it.
        assert!(c.addressed(false) && c.write(reg::CTRL_MEAS) && c.write((1 << 5) | (1 << 2) | 1));
        c.set_ambient(Ambient {
            pressure: 90000.0,
            ..Ambient::ROOM
        });
        assert!(c.addressed(false) && c.write(reg::PRESS_MSB));
        assert!(c.addressed(true));
        c.read();
        c.at(T_STARTUP.saturating_add(SimTime(3 * tm.0)));
        assert_eq!(c.read(), first, "shadowed: the same measurement");
        c.stop();
        assert_ne!(c.register(reg::PRESS_MSB + 1), first, "transferred at STOP");
    }

    #[test]
    fn soft_reset_restores_the_power_on_state() {
        let (mut bus, _dev) = rig(Ambient::ROOM);
        bus.at(T_STARTUP);
        write(&mut bus, &[reg::CTRL_HUM, 5, reg::CONFIG, 0xa0]);
        write(&mut bus, &[reg::RESET, RESET_WORD]);
        let t = T_STARTUP.saturating_add(T_STARTUP);
        bus.at(t);
        assert_eq!(read(&mut bus, reg::CTRL_HUM, 4), [0, 0, 0, 0]);
        // Any other value does nothing.
        write(&mut bus, &[reg::CTRL_HUM, 5, reg::RESET, 0x00]);
        assert_eq!(read(&mut bus, reg::CTRL_HUM, 1), [5]);
    }

    #[test]
    fn params_outside_the_operating_range_are_errors_naming_the_part() {
        let mut p = std::collections::BTreeMap::new();
        p.insert("humidity".to_string(), 101.0);
        let e = Bme280::from_params("U7", &p).err().unwrap().to_string();
        assert!(e.contains("U7") && e.contains("humidity"), "{e}");
        p.insert("humidity".to_string(), 40.0);
        p.insert("temperature".to_string(), 30.0);
        let b = Bme280::from_params("U7", &p).unwrap();
        assert_eq!(b.device().lock().unwrap().ambient().temperature, 30.0);
    }

    fn typed(
        pairs: &[(&str, slabvolt_component_api::ParamValue)],
    ) -> std::collections::BTreeMap<String, slabvolt_component_api::ParamValue> {
        pairs.iter().map(|(k, v)| ((*k).to_owned(), v.clone())).collect()
    }

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join(" ")
    }

    /// What the datasheet's integer compensation reads from the raw values
    /// the trim produces for `a`: (°C, Pa, %RH).
    fn reads(t: &Trim, a: Ambient) -> (f64, f64, f64) {
        let (rt, rp, rh) = t.raw(a);
        let (temp, t_fine) = t.compensate_t(rt.round() as i32);
        let p = t.compensate_p(rp.round() as i32, t_fine);
        let h = t.compensate_h(rh.round() as i32, t_fine);
        (f64::from(temp) / 100.0, f64::from(p) / 256.0, f64::from(h) / 1024.0)
    }

    #[test]
    fn a_register_dump_unpacks_as_the_trim_it_came_from() {
        let odd = Trim {
            h4: -5,
            h5: -2048,
            h6: -30,
            t2: -1,
            ..Trim::TYPICAL
        };
        for t in [Trim::TYPICAL, odd] {
            let (a, b) = t.registers();
            assert_eq!(Trim::from_registers(&a, &b), t);
        }
        // dig_H4 = 0x14 << 4 | 0x9 and dig_H5 = 0x03 << 4 | 0x2 from 0xE4..0xE6 = 14 29 03.
        let t = Trim::from_registers(
            &Trim::TYPICAL.registers().0,
            &[0x6A, 0x01, 0x00, 0x14, 0x29, 0x03, 0x1E],
        );
        assert_eq!((t.h2, t.h3, t.h4, t.h5, t.h6), (362, 0, 0x149, 0x32, 30));
    }

    #[test]
    fn trim_params_replace_the_typical_values_and_the_part_still_reads_the_air() {
        use slabvolt_component_api::ParamValue::Number;
        let air = Ambient {
            temperature: 18.5,
            pressure: 95000.0,
            humidity: 70.0,
        };
        let p = typed(&[
            ("temperature", Number(air.temperature)),
            ("pressure", Number(air.pressure)),
            ("humidity", Number(air.humidity)),
            ("dig_T1", Number(28000.0)),
            ("dig_t2", Number(26800.0)),
            ("dig_p1", Number(37000.0)),
            ("dig_p8", Number(-14000.0)),
            ("dig_h2", Number(380.0)),
            ("dig_h4", Number(-20.0)),
            ("dig_h6", Number(-128.0)),
        ]);
        let s = Bme280Settings::from_params("U3", &p).unwrap();
        assert_eq!(
            (s.trim.t1, s.trim.t2, s.trim.p1, s.trim.p8),
            (28000, 26800, 37000, -14000)
        );
        assert_eq!((s.trim.h2, s.trim.h4, s.trim.h6), (380, -20, -128));
        assert_eq!(s.trim.t3, Trim::TYPICAL.t3, "unset values stay typical");
        let (t, pr, h) = reads(&s.trim, air);
        assert!((t - 18.5).abs() <= 0.011, "{t}");
        assert!((pr - 95000.0).abs() <= 0.6, "{pr}");
        assert!((h - 70.0).abs() <= 0.02, "{h}");
        // The registers read back what was set.
        let c = Bme280Core::new(s.trim, air);
        assert_eq!(c.register(0x88), 28000u16.to_le_bytes()[0]);
        assert_eq!(c.register(0x89), 28000u16.to_le_bytes()[1]);
        assert_ne!(Trim::TYPICAL.raw(air), s.trim.raw(air), "a different part's raw values");
    }

    #[test]
    fn a_pasted_calibration_dump_sets_the_trim() {
        use slabvolt_component_api::ParamValue::{List, Number, Text};
        let part = Trim {
            t1: 28485,
            t2: 26584,
            t3: 50,
            p1: 37865,
            p2: -10546,
            p3: 3024,
            p4: 7491,
            p5: -65,
            p6: -7,
            p7: 9900,
            p8: -10230,
            p9: 4285,
            h1: 75,
            h2: 359,
            h3: 0,
            h4: 330,
            h5: 50,
            h6: 30,
        };
        let (a, b) = part.registers();
        // Text with spaces, an optional 0x and commas or colons; or a list.
        let with_prefix: String = a.iter().map(|x| format!("0x{x:02x}, ")).collect();
        for (v88, ve1) in [
            (Text(hex(&a)), Text(hex(&b))),
            (Text(with_prefix), Text(hex(&b).replace(' ', ":"))),
            (
                List(a.iter().map(|x| format!("{x:02X}")).collect()),
                List(vec![hex(&b[..3]), hex(&b[3..])]),
            ),
        ] {
            let p = typed(&[("calib_88", v88), ("CALIB_E1", ve1)]);
            assert_eq!(Bme280Settings::from_params("U3", &p).unwrap().trim, part);
        }
        // One block alone keeps the other typical; a dig_ value in the other block is fine.
        let p = typed(&[("calib_e1", Text(hex(&b))), ("dig_t1", Number(28000.0))]);
        let s = Bme280Settings::from_params("U3", &p).unwrap();
        assert_eq!(
            (s.trim.h4, s.trim.h2, s.trim.t1, s.trim.p1),
            (330, 359, 28000, Trim::TYPICAL.p1)
        );
    }

    #[test]
    fn bad_trim_values_are_errors_naming_the_part() {
        use slabvolt_component_api::ParamValue::{Bool, List, Number, Text};
        let (a, b) = Trim::TYPICAL.registers();
        let cases: Vec<(Vec<(&str, slabvolt_component_api::ParamValue)>, &str)> = vec![
            (vec![("dig_t1", Number(65536.0))], "0 to 65535"),
            (vec![("dig_t1", Number(-1.0))], "unsigned 16-bit"),
            (vec![("dig_t2", Number(32768.0))], "-32768 to 32767"),
            (vec![("dig_p3", Number(1.5))], "not a whole number"),
            (vec![("dig_p4", Number(f64::NAN))], "not a whole number"),
            (vec![("dig_h1", Number(256.0))], "unsigned 8-bit"),
            (vec![("dig_h4", Number(2048.0))], "signed 12-bit"),
            (vec![("dig_h5", Number(-2049.0))], "signed 12-bit"),
            (vec![("dig_h6", Number(-129.0))], "signed 8-bit"),
            (vec![("dig_t3", Text("12".into()))], "must be a number"),
            (vec![("dig_p1", Number(0.0))], "divides by zero"),
            (vec![("dig_h2", Number(0.0))], "no raw humidity value reads 50"),
            (vec![("dig_t2", Number(5.0))], "no raw temperature value"),
            (
                vec![("calib_88", Text(hex(&a[..25])))],
                "has 25 bytes; registers 0x88 to 0xA1 are 26",
            ),
            (vec![("calib_e1", Text(format!("{} 00", hex(&b))))], "has 8 bytes"),
            (
                vec![("calib_e1", Text("6A 01 00 1G 39 03 1E".into()))],
                "'1G' is not a hex byte",
            ),
            (
                vec![("calib_e1", Text("6A 01 00 139 39 03 1E".into()))],
                "at register 0xE4",
            ),
            (vec![("calib_88", Number(1.0))], "as text"),
            (vec![("calib_88", Bool(true))], "as text"),
            (
                vec![("calib_88", List(vec![hex(&a)])), ("dig_h1", Number(70.0))],
                "dig_h1 and calib_88 both set",
            ),
            (
                vec![("calib_e1", Text(hex(&b))), ("dig_h6", Number(20.0))],
                "dig_h6 and calib_e1 both set",
            ),
        ];
        for (pairs, want) in cases {
            let e = Bme280Settings::from_params("U9", &typed(&pairs))
                .expect_err(want)
                .to_string();
            assert!(e.starts_with("U9: ") && e.contains(want), "{pairs:?}: {e}");
        }
    }

    #[test]
    fn the_supply_current_follows_the_measurement_phases() {
        let mut c = Bme280Core::new(Trim::TYPICAL, Ambient::ROOM);
        c.advance_to(T_STARTUP);
        assert_eq!(c.supply(), (SupplyPhase::Sleep, None));
        // ctrl_hum osrs_h ×1, then ctrl_meas T ×2, P ×16, forced.
        assert!(c.addressed(false) && c.write(reg::CTRL_HUM) && c.write(1));
        c.stop();
        assert!(c.addressed(false) && c.write(reg::CTRL_MEAS) && c.write((2 << 5) | (5 << 2) | 1));
        c.stop();
        let t0 = T_STARTUP;
        let at = |us: u64| t0.saturating_add(SimTime::from_us(us));
        let mut seen = Vec::new();
        let mut now = t0;
        loop {
            c.advance_to(now);
            let (phase, next) = c.supply();
            seen.push((phase, now));
            match next {
                Some(t) => now = t,
                None => break,
            }
        }
        // 1 ms start, T 4 ms, P 32.5 ms, H 2.5 ms (§9.1, §9.5), then sleep.
        assert_eq!(
            seen,
            vec![
                (SupplyPhase::Start, at(0)),
                (SupplyPhase::Temperature, at(1000)),
                (SupplyPhase::Pressure, at(5000)),
                (SupplyPhase::Humidity, at(37_500)),
                (SupplyPhase::Sleep, at(40_000)),
            ]
        );
        // The charge of one measurement is §9.5's 205 + 350·4 + 714·32.5 + 340·2.5 µA·ms.
        let q: f64 = seen
            .windows(2)
            .map(|w| w[0].0.current() * (w[1].1.as_secs_f64() - w[0].1.as_secs_f64()))
            .sum();
        assert!(
            (q - (205.0 + 1400.0 + 714.0 * 32.5 + 850.0) * 1e-9).abs() < 1e-12,
            "{q}"
        );
        c.set_powered(false);
        assert_eq!(c.supply().0, SupplyPhase::Off);
    }
}

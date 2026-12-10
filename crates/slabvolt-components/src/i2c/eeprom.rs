//! Microchip 24LC02B 2 Kbit (256 × 8) I²C serial EEPROM, from the datasheet
//! (DS21709J, 24AA02/24LC02B, © 2009).
//!
//! [`Eeprom24xx02`] is the protocol model, shared by both simulation
//! levels; [`Eeprom24lc02b`] puts it on pins.
//!
//! What the model follows (section numbers are the datasheet's):
//! - Control byte `1010 xxx R/W` (§5.0). A0 to A2 are not used by the
//!   24XX02 (§2.4), so the part answers 0x50 to 0x57.
//! - Byte and page write (§6.1, §6.2): the word address, then data into
//!   the 8-byte page buffer. The pointer's three low bits count and wrap
//!   within the page, so more than 8 bytes overwrite the first ones. The
//!   page is written at STOP, starting the internally timed write cycle
//!   tWC (Table 1-2 parameter 15: 5 ms maximum; "Page Write Time 3 ms,
//!   typical" on page 1, the default here).
//! - Acknowledge polling (§7.0): during the write cycle the part does not
//!   acknowledge its control byte.
//! - Write protect (§2.3, §6.3): WP at VCC inhibits writes, reads are not
//!   affected; the level is taken when the write would start (STOP).
//! - Current address, random and sequential read (§8.1 to §8.3): the
//!   pointer holds the last word accessed plus one, and a sequential read
//!   wraps from 0xFF to 0x00 (the whole array can be read in one
//!   operation). A repeated START after the word address ends the write
//!   "but not before the internal Address Pointer is set" (§8.2): staged
//!   data is dropped.
//! - Pins (Table 1-1, Table 1-2): Schmitt inputs at 0.7 / 0.3 VCC with
//!   the TSP spike filter ([`SpikeFilter`], 50 ns), CIN 10 pF on every pin,
//!   and a slope-controlled open-drain SDA ([`OutputStage`]): VOL 0.40 V
//!   at 3.0 mA, TOF between 20 + 0.1·Cb ns and 250 ns. TAA (output valid
//!   from SCL low) is 900 ns maximum with an internal minimum delay of
//!   300 ns (note 2), the pin component's default.
//! - Write inhibit (§8.4): below 1.5 V on VCC no write cycle starts.
//!
//! Not modelled: endurance, the array's power-up contents (erased, 0xFF,
//! here) and operation below the 2.5 V minimum supply other than the write
//! inhibit.

use std::sync::{Arc, Mutex};

use slabvolt_analog::AnalogEngine;
use slabvolt_analog::devices::{Capacitor, MosModel, Mosfet, PinDriver};
use slabvolt_analog::engine::{Edge, SetParam};
use slabvolt_component_api::bus::BusPort;
use slabvolt_component_api::bus::i2c::{CI_MAX, I2cLine, I2cTarget, VIH_FRACTION, VIL_FRACTION};
use slabvolt_component_api::{AttachCtx, Component, ComponentInfo, ElabCtx, ElabError, PinKind, PinSpec, SolutionView};
use slabvolt_core::{Engine, EngineError, Event, SimTime, SyncCtx};

use super::phy::TargetPhy;
use super::{Nets, OpenDrainPad, attach_pads, decode_level, pad_code};

/// The control code in the address's upper four bits (§5.0).
pub const CONTROL_CODE: u8 = 0b1010;
/// Array size in bytes.
pub const SIZE: usize = 256;
/// Page write buffer size (§6.2).
pub const PAGE: usize = 8;
/// Typical page write time (page 1).
pub const T_WC_TYP: SimTime = SimTime::from_ms(3);
/// Maximum write cycle time (Table 1-2, parameter 15).
pub const T_WC_MAX: SimTime = SimTime::from_ms(5);
/// The internal minimum output delay after SCL falls (Table 1-2, note 2).
pub const T_AA_MIN: SimTime = SimTime::from_ns(300);
/// Output valid from clock, maximum at 2.5 V to 5.5 V (parameter 11).
pub const T_AA_MAX: SimTime = SimTime::from_ns(900);
/// VOL maximum (V) at IOL = 3.0 mA (Table 1-1, D5).
pub const VOL_MAX: f64 = 0.40;
/// The IOL of the VOL specification (A).
pub const IOL: f64 = 3.0e-3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    /// Addressed for a write: the next byte is the word address.
    Word,
    /// Word address set: bytes go into the page buffer.
    Data,
    Read,
}

/// The 24XX02 protocol model.
#[derive(Debug, Clone)]
pub struct Eeprom24xx02 {
    mem: [u8; SIZE],
    ptr: u8,
    phase: Phase,
    staged: [Option<u8>; PAGE],
    now: SimTime,
    busy_until: SimTime,
    t_wc: SimTime,
    wp: bool,
    supply_ok: bool,
    cycles: u32,
    polls_nacked: u32,
}

impl Eeprom24xx02 {
    /// An erased array (every byte 0xFF) with write cycle time `t_wc`.
    pub fn new(t_wc: SimTime) -> Self {
        Self {
            mem: [0xff; SIZE],
            ptr: 0,
            phase: Phase::Idle,
            staged: [None; PAGE],
            now: SimTime::ZERO,
            busy_until: SimTime::ZERO,
            t_wc,
            wp: false,
            supply_ok: true,
            cycles: 0,
            polls_nacked: 0,
        }
    }

    /// The array.
    pub fn memory(&self) -> &[u8; SIZE] {
        &self.mem
    }

    /// Load the array (as a programmer would have left it).
    pub fn set_memory(&mut self, mem: [u8; SIZE]) {
        self.mem = mem;
    }

    /// The address pointer.
    pub fn pointer(&self) -> u8 {
        self.ptr
    }

    /// Whether the internal write cycle is running at the current time.
    pub fn busy(&self) -> bool {
        self.now < self.busy_until
    }

    /// When the last write cycle ends.
    pub fn busy_until(&self) -> SimTime {
        self.busy_until
    }

    /// Write cycles started.
    pub fn write_cycles(&self) -> u32 {
        self.cycles
    }

    /// Control bytes not acknowledged because a write cycle was running.
    pub fn polls_nacked(&self) -> u32 {
        self.polls_nacked
    }

    /// The WP input level (true: at VCC, writes inhibited).
    pub fn set_wp(&mut self, high: bool) {
        self.wp = high;
    }

    /// The WP input level.
    pub fn wp(&self) -> bool {
        self.wp
    }

    /// Whether VCC is above the write-inhibit threshold (§8.4: the erase
    /// and write logic is disabled below 1.5 V).
    pub fn set_write_supply_ok(&mut self, ok: bool) {
        self.supply_ok = ok;
    }

    fn drop_staged(&mut self) {
        self.staged = [None; PAGE];
    }
}

impl I2cTarget for Eeprom24xx02 {
    fn responds_to(&self, addr: u8) -> bool {
        addr >> 3 == CONTROL_CODE
    }

    fn addressed(&mut self, read: bool) -> bool {
        // A (repeated) START ends any write in progress on the bus.
        self.drop_staged();
        self.phase = Phase::Idle;
        if self.busy() {
            self.polls_nacked += 1;
            return false;
        }
        self.phase = if read { Phase::Read } else { Phase::Word };
        true
    }

    fn write(&mut self, byte: u8) -> bool {
        match self.phase {
            Phase::Word => {
                self.ptr = byte;
                self.phase = Phase::Data;
                true
            }
            Phase::Data => {
                let base = self.ptr & !(PAGE as u8 - 1);
                self.staged[usize::from(self.ptr) % PAGE] = Some(byte);
                self.ptr = base | (self.ptr.wrapping_add(1) & (PAGE as u8 - 1));
                true
            }
            Phase::Idle | Phase::Read => false,
        }
    }

    fn read(&mut self) -> u8 {
        let b = self.mem[usize::from(self.ptr)];
        self.ptr = self.ptr.wrapping_add(1);
        b
    }

    fn stop(&mut self) {
        if self.phase == Phase::Data && self.staged.iter().any(Option::is_some) && !self.wp && self.supply_ok {
            let base = usize::from(self.ptr) & !(PAGE - 1);
            for (k, b) in self.staged.iter().enumerate() {
                if let Some(b) = b {
                    self.mem[base + k] = *b;
                }
            }
            self.busy_until = self.now.saturating_add(self.t_wc);
            self.cycles += 1;
        }
        self.drop_staged();
        self.phase = Phase::Idle;
    }

    fn at(&mut self, now: SimTime) {
        self.now = self.now.max(now);
    }
}

// ---------------------------------------------------------------------------
// Pin level
// ---------------------------------------------------------------------------

/// The SDA output stage: an n-channel pull-down with a slope-controlled
/// gate (a Miller capacitor from drain to gate, charged through a gate
/// resistor), as I²C Fast-mode outputs limit their fall rate. Fitted so
/// that (Table 1-1, Table 1-2):
/// - VOL ≤ 0.40 V at IOL = 3.0 mA with VCC = 2.5 V (0.37 V here);
/// - TOF (VIH to VIL) ≥ 20 + 0.1·Cb ns and ≤ 250 ns for Cb up to 400 pF
///   (27 ns at 20 pF to 71 ns at 400 pF at 3.3 V; see the tests).
///
/// The transistor's threshold and gain and the gate network are not in the
/// datasheet: they are the simplest values that meet both limits.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OutputStage {
    /// Threshold voltage (V).
    pub vto: f64,
    /// Transconductance parameter k = KP·W/L (A/V²).
    pub k: f64,
    /// Gate drive resistance (Ω).
    pub r_gate: f64,
    /// Drain-to-gate (Miller) capacitance (F).
    pub c_miller: f64,
    /// Gate-to-source capacitance (F).
    pub c_gs: f64,
}

impl OutputStage {
    /// The fitted 24LC02B stage.
    pub const FIT: Self = Self {
        vto: 0.7,
        k: 5.0e-3,
        r_gate: 40e3,
        c_miller: 1e-12,
        c_gs: 0.5e-12,
    };

    /// Add the stage between `drain` and `source`; returns the gate driver's
    /// device name (a [`PinDriver`] whose `v` switches the output: the
    /// supply for sink, 0 for released).
    pub fn add(
        &self,
        name: &str,
        drain: slabvolt_analog::circuit::Var,
        source: slabvolt_analog::circuit::Var,
        gate: slabvolt_analog::circuit::Var,
        add: &mut dyn FnMut(Box<dyn slabvolt_analog::circuit::Device>) -> Result<(), ElabError>,
    ) -> Result<String, ElabError> {
        let mut m = MosModel::new(1.0);
        m.vto = self.vto;
        m.kp = self.k;
        add(Box::new(Mosfet::new(
            &format!("{name}.sda_m"),
            drain,
            gate,
            source,
            source,
            m,
            1.0,
            1.0,
            1.0,
            false,
        )))?;
        add(Box::new(Capacitor::new(
            &format!("{name}.sda_cm"),
            drain,
            gate,
            self.c_miller,
            None,
        )))?;
        add(Box::new(Capacitor::new(
            &format!("{name}.sda_cgs"),
            gate,
            source,
            self.c_gs,
            None,
        )))?;
        let driver = format!("{name}.sda_gate");
        add(Box::new(PinDriver::new(&driver, gate, source, 0.0, self.r_gate)))?;
        Ok(driver)
    }
}

/// The input spike filter on SDA and SCL (TSP, Table 1-2 parameter 14,
/// 50 ns maximum): a level change counts only once it has held for `t_sp`,
/// so a shorter pulse is suppressed, and every change reaches the logic
/// `t_sp` late (both lines alike, so their order is kept).
#[derive(Debug, Clone)]
pub struct SpikeFilter {
    t_sp: SimTime,
    raw: [bool; 2],
    seen: [bool; 2],
    epoch: [u16; 2],
}

impl SpikeFilter {
    /// A filter of width `t_sp` with both lines at the given levels.
    pub fn new(t_sp: SimTime, scl: bool, sda: bool) -> Self {
        let mut l = [true; 2];
        l[I2cLine::Scl as usize] = scl;
        l[I2cLine::Sda as usize] = sda;
        Self {
            t_sp,
            raw: l,
            seen: l,
            epoch: [0; 2],
        }
    }

    /// A raw level from the input buffer at `at`: returns when to check it
    /// and the epoch to pass back to [`Self::expire`].
    pub fn input(&mut self, line: I2cLine, high: bool, at: SimTime) -> (SimTime, u16) {
        let k = line as usize;
        self.raw[k] = high;
        self.epoch[k] = self.epoch[k].wrapping_add(1);
        (at.saturating_add(self.t_sp), self.epoch[k])
    }

    /// The check for `epoch` is due: the level the logic now sees, if it
    /// changed (a newer raw change, or a pulse back to the old level, means
    /// nothing changes).
    pub fn expire(&mut self, line: I2cLine, epoch: u16) -> Option<bool> {
        let k = line as usize;
        if epoch != self.epoch[k] || self.raw[k] == self.seen[k] {
            return None;
        }
        self.seen[k] = self.raw[k];
        Some(self.seen[k])
    }
}

/// WP watch codes: clear of the SDA/SCL level codes (0 to 3).
const WP_LOW: u32 = 4;
const WP_HIGH: u32 = 5;
/// VCC crossing the 1.5 V write-inhibit threshold.
const VCC_LOW: u32 = 6;
const VCC_OK: u32 = 7;
/// Spike-filter checks: bit 20, the line in bit 16, the epoch below.
const FILTER: u32 = 1 << 20;
/// The write-inhibit threshold (§8.4: "below 1.5V at nominal conditions").
pub const V_WRITE_INHIBIT: f64 = 1.5;
/// TSP maximum (Table 1-2, parameter 14).
pub const T_SP: SimTime = SimTime::from_ns(50);

fn filter_code(line: I2cLine, epoch: u16) -> u32 {
    FILTER | ((line as u32) << 16) | u32::from(epoch)
}

struct EepromEngine {
    name: String,
    time: SimTime,
    id: u32,
    analog: u32,
    t_aa: SimTime,
    phy: TargetPhy,
    filter: SpikeFilter,
    device: Arc<Mutex<Eeprom24xx02>>,
}

impl Engine for EepromEngine {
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
        let mut dev = self.device.lock().expect("24LC02B model");
        dev.at(ev.at);
        match ev.code {
            WP_LOW | WP_HIGH => dev.set_wp(ev.code == WP_HIGH),
            VCC_LOW | VCC_OK => dev.set_write_supply_ok(ev.code == VCC_OK),
            code if code & FILTER != 0 => {
                let line = if (code >> 16) & 1 == I2cLine::Scl as u32 {
                    I2cLine::Scl
                } else {
                    I2cLine::Sda
                };
                if let Some(high) = self.filter.expire(line, code as u16)
                    && let Some(sink) = self.phy.line(line, high, &mut *dev)
                {
                    cx.schedule(
                        ev.at.saturating_add(self.t_aa),
                        self.analog,
                        pad_code(self.id, I2cLine::Sda, sink),
                    );
                }
            }
            code => {
                if let Some((line, high)) = decode_level(code) {
                    let (at, epoch) = self.filter.input(line, high, ev.at);
                    cx.schedule(at, self.id, filter_code(line, epoch));
                }
            }
        }
        Ok(())
    }
}

/// A 24LC02B on pins SDA, SCL, WP, VCC and VSS (A0 to A2 are not used by
/// the part and are left out).
pub struct Eeprom24lc02b {
    info: ComponentInfo,
    stage: OutputStage,
    c_pin: f64,
    t_aa: SimTime,
    nets: Nets,
    wp_net: String,
    gate_driver: String,
    device: Arc<Mutex<Eeprom24xx02>>,
    engine: Option<EepromEngine>,
}

impl Eeprom24lc02b {
    /// Part id of the pack entry.
    pub const PART_ID: &'static str = "microchip.24lc02b";

    /// A 24LC02B `refdes` with the typical write cycle time and the minimum
    /// internal output delay.
    pub fn new(refdes: &str) -> Self {
        let pins = [
            ("SDA", PinKind::Bidir),
            ("SCL", PinKind::Input),
            ("WP", PinKind::Input),
            ("VCC", PinKind::Power),
            ("VSS", PinKind::Ground),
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
            stage: OutputStage::FIT,
            c_pin: CI_MAX,
            t_aa: T_AA_MIN,
            nets: Nets::default(),
            wp_net: String::new(),
            gate_driver: String::new(),
            device: Arc::new(Mutex::new(Eeprom24xx02::new(T_WC_TYP))),
            engine: None,
        }
    }

    /// Build from numeric parameters: `t_wc` (s, at most the datasheet's
    /// 5 ms) and `t_aa` (s, the internal delay from the filtered SCL fall
    /// to the output switching, 300 ns to 900 ns).
    pub fn from_params(refdes: &str, params: &std::collections::BTreeMap<String, f64>) -> Result<Self, ElabError> {
        let mut e = Self::new(refdes);
        if let Some(&t) = params.get("t_wc") {
            if !(t.is_finite() && t > 0.0 && t <= T_WC_MAX.as_secs_f64()) {
                return Err(ElabError::msg(format!(
                    "{refdes}: t_wc = {t} s is outside the 24LC02B's 0 to 5 ms write cycle"
                )));
            }
            *e.device.lock().expect("24LC02B model") = Eeprom24xx02::new(SimTime::from_secs_f64(t));
        }
        if let Some(&t) = params.get("t_aa") {
            let (lo, hi) = (T_AA_MIN.as_secs_f64(), T_AA_MAX.as_secs_f64());
            if !(t.is_finite() && (lo..=hi).contains(&t)) {
                return Err(ElabError::msg(format!(
                    "{refdes}: t_aa = {t} s is outside the 24LC02B's 300 ns to 900 ns output delay"
                )));
            }
            e.t_aa = SimTime::from_secs_f64(t);
        }
        Ok(e)
    }

    /// The protocol model (shared with the running engine).
    pub fn device(&self) -> Arc<Mutex<Eeprom24xx02>> {
        Arc::clone(&self.device)
    }
}

impl Component for Eeprom24lc02b {
    fn info(&self) -> &ComponentInfo {
        &self.info
    }
    fn bus_ports(&self) -> Vec<BusPort> {
        vec![BusPort::i2c("i2c", "SDA", "SCL")]
    }
    fn elaborate(&mut self, cx: &mut dyn ElabCtx) -> Result<(), ElabError> {
        self.nets = Nets::read_with(cx, "VCC")?;
        let wp = cx.pin_node("WP")?;
        self.wp_net = crate::net_name(cx.circuit_mut(), wp);
        let name = self.info.refdes.to_ascii_lowercase();
        let vss = cx.pin_node("VSS")?;
        let sda = cx.pin_node("SDA")?;
        let gate = cx.internal_node(&format!("{name}.sda_g"));
        self.gate_driver = self
            .stage
            .add(&name, sda, vss, gate, &mut |d| cx.add_device(d).map(|_| ()))?;
        for pin in ["SDA", "SCL", "WP"] {
            let node = cx.pin_node(pin)?;
            cx.add_device(Box::new(Capacitor::new(
                &format!("{name}.{}_ci", pin.to_ascii_lowercase()),
                node,
                vss,
                self.c_pin,
                None,
            )))?;
        }
        Ok(())
    }
    fn attach(&mut self, cx: &mut dyn AttachCtx) -> Result<(), ElabError> {
        let refdes = self.info.refdes.clone();
        // No pad devices to switch (`drives = false`): the gate driver is
        // mapped below.
        let pad = OpenDrainPad {
            r_on: 0.0,
            c_pin: self.c_pin,
        };
        let (id, analog, scl, sda) = attach_pads(cx, &refdes, "", &self.nets, pad, false)?;
        let vcc = format!("v({})", self.nets.vdd);
        let v_supply = cx.op_value(&vcc).unwrap_or(0.0);
        let wp_signal = format!("v({})", self.wp_net);
        let wp_high = cx.op_value(&wp_signal).unwrap_or(0.0) > 0.5 * v_supply;
        {
            let mut dev = self.device.lock().expect("24LC02B model");
            dev.set_wp(wp_high);
            dev.set_write_supply_ok(v_supply >= V_WRITE_INHIBIT);
        }
        let analog_engine: &mut AnalogEngine = cx.analog();
        for sink in [false, true] {
            analog_engine.on_code(
                pad_code(id, I2cLine::Sda, sink),
                vec![SetParam {
                    device: self.gate_driver.clone(),
                    param: "v".into(),
                    value: if sink { v_supply } else { 0.0 },
                }],
            );
        }
        for (edge, fraction, code) in [
            (Edge::Rising, VIH_FRACTION, WP_HIGH),
            (Edge::Falling, VIL_FRACTION, WP_LOW),
        ] {
            analog_engine
                .watch_relative(&wp_signal, &vcc, fraction, edge, id, code)
                .map_err(|e| ElabError::msg(format!("{refdes}: WP: {e}")))?;
        }
        for (edge, code) in [(Edge::Rising, VCC_OK), (Edge::Falling, VCC_LOW)] {
            analog_engine
                .watch(&vcc, V_WRITE_INHIBIT, edge, id, code)
                .map_err(|e| ElabError::msg(format!("{refdes}: VCC: {e}")))?;
        }
        self.engine = Some(EepromEngine {
            name: format!("{refdes} 24LC02B"),
            time: SimTime::ZERO,
            id,
            analog,
            t_aa: self.t_aa,
            phy: TargetPhy::new(scl, sda),
            filter: SpikeFilter::new(T_SP, scl, sda),
            device: Arc::clone(&self.device),
        });
        Ok(())
    }
    fn has_engine(&self) -> bool {
        true
    }
    fn take_engine(&mut self) -> Option<Box<dyn Engine>> {
        self.engine.take().map(|e| Box::new(e) as Box<dyn Engine>)
    }
    fn terminal_currents(&self, _view: &dyn SolutionView, out: &mut [f64]) {
        out.fill(0.0);
    }
    fn reports_terminal_currents(&self) -> bool {
        false
    }
    fn readings(&self, _view: &dyn SolutionView, out: &mut Vec<(String, f64)>) {
        let dev = self.device.lock().expect("24LC02B model");
        out.push(("write_cycles".into(), f64::from(dev.write_cycles())));
        out.push(("busy".into(), f64::from(u8::from(dev.busy()))));
        out.push(("pointer".into(), f64::from(dev.pointer())));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i2c::I2cBus;
    use slabvolt_component_api::bus::i2c::{I2cEvent, I2cOp};

    fn bus() -> I2cBus {
        let mut bus = I2cBus::new();
        bus.add(Box::new(Eeprom24xx02::new(T_WC_TYP)));
        bus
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

    fn addr_acked(events: &[I2cEvent]) -> Vec<bool> {
        events
            .iter()
            .filter_map(|e| match e {
                I2cEvent::Address { ack, .. } => Some(*ack),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn answers_every_block_address_and_nothing_else() {
        let e = Eeprom24xx02::new(T_WC_TYP);
        let answered: Vec<u8> = (0..0x80).filter(|&a| e.responds_to(a)).collect();
        assert_eq!(answered, (0x50..=0x57).collect::<Vec<_>>());
    }

    #[test]
    fn page_write_acks_poll_nacks_until_the_cycle_ends() {
        let mut bus = bus();
        bus.at(SimTime::from_us(100));
        bus.run(&[I2cOp::Write {
            addr: 0x50,
            data: vec![0x10, 1, 2, 3, 4, 5, 6, 7, 8],
        }]);
        // ACK polling: no ACK until tWC after the STOP.
        bus.at(SimTime(SimTime::from_us(100).0 + T_WC_TYP.0 - 1));
        let ev = bus.run(&[I2cOp::Write {
            addr: 0x50,
            data: vec![],
        }]);
        assert_eq!(addr_acked(&ev), [false]);
        bus.at(SimTime::from_us(100).saturating_add(T_WC_TYP));
        let ev = bus.run(&[I2cOp::WriteRead {
            addr: 0x50,
            data: vec![0x10],
            len: 8,
        }]);
        assert_eq!(addr_acked(&ev), [true, true]);
        assert_eq!(data(&ev)[1..], [1, 2, 3, 4, 5, 6, 7, 8]);
    }

    #[test]
    fn page_write_wraps_within_the_page() {
        let mut e = Eeprom24xx02::new(T_WC_TYP);
        assert!(e.addressed(false));
        assert!(e.write(0x0e));
        for b in [0xa0, 0xa1, 0xa2, 0xa3] {
            assert!(e.write(b));
        }
        e.stop();
        // 0x0e, 0x0f, then wrap to 0x08 and 0x09 (not 0x10).
        assert_eq!(e.memory()[0x08..0x10], [0xa2, 0xa3, 0xff, 0xff, 0xff, 0xff, 0xa0, 0xa1]);
        assert_eq!(e.memory()[0x10], 0xff);
        assert_eq!(e.write_cycles(), 1);
    }

    #[test]
    fn more_than_a_page_overwrites_the_first_bytes() {
        let mut e = Eeprom24xx02::new(T_WC_TYP);
        e.addressed(false);
        e.write(0x20);
        for b in 0..10u8 {
            e.write(b);
        }
        e.stop();
        assert_eq!(e.memory()[0x20..0x28], [8, 9, 2, 3, 4, 5, 6, 7]);
    }

    #[test]
    fn repeated_start_sets_the_pointer_but_writes_nothing() {
        let mut e = Eeprom24xx02::new(T_WC_TYP);
        e.set_memory(core::array::from_fn(|k| k as u8));
        // Random read (§8.2): word address, Sr, read.
        e.addressed(false);
        e.write(0x40);
        assert!(e.addressed(true));
        assert_eq!(e.read(), 0x40);
        e.read_acked(false);
        e.stop();
        // Current address read (§8.1): the last word accessed plus one.
        e.addressed(true);
        assert_eq!(e.read(), 0x41);
        e.stop();
        // A data byte before the Sr is dropped, not written.
        e.addressed(false);
        e.write(0x60);
        e.write(0x99);
        e.addressed(true);
        e.stop();
        assert_eq!(e.memory()[0x60], 0x60);
        assert_eq!(e.write_cycles(), 0);
        assert!(!e.busy());
    }

    #[test]
    fn sequential_read_wraps_the_whole_array() {
        let mut e = Eeprom24xx02::new(T_WC_TYP);
        e.set_memory(core::array::from_fn(|k| k as u8));
        e.addressed(false);
        e.write(0xfe);
        e.addressed(true);
        assert_eq!([e.read(), e.read(), e.read()], [0xfe, 0xff, 0x00]);
    }

    #[test]
    fn address_only_write_starts_no_cycle() {
        let mut e = Eeprom24xx02::new(T_WC_TYP);
        e.addressed(false);
        e.stop();
        e.addressed(false);
        e.write(0x05);
        e.stop();
        assert_eq!(e.write_cycles(), 0);
        assert!(
            e.addressed(false),
            "no write cycle, so the next control byte is acknowledged"
        );
    }

    #[test]
    fn write_protect_inhibits_writes_not_reads() {
        let mut e = Eeprom24xx02::new(T_WC_TYP);
        e.set_wp(true);
        e.addressed(false);
        e.write(0x00);
        assert!(e.write(0x12));
        e.stop();
        assert_eq!(e.memory()[0], 0xff);
        assert_eq!(e.write_cycles(), 0);
        e.addressed(false);
        e.write(0x00);
        e.addressed(true);
        assert_eq!(e.read(), 0xff);
    }

    /// The stage's DC low level: `vcc` through a pull-up that draws `iol`
    /// at VOL(max), gate on.
    fn vol(vcc: f64, iol: f64) -> f64 {
        use slabvolt_analog::circuit::{Circuit, GROUND};
        use slabvolt_analog::devices::{Resistor, SourceValue, VoltageSource};
        use slabvolt_analog::{EngineConfig, Options};
        let mut ckt = Circuit::new();
        let vdd = ckt.node("vdd");
        let d = ckt.node("d");
        let g = ckt.node("g");
        ckt.add(VoltageSource::new("v1", vdd, GROUND, SourceValue::dc(vcc)))
            .unwrap();
        ckt.add(Resistor::new("rp", vdd, d, (vcc - VOL_MAX) / iol)).unwrap();
        let mut devs = Vec::new();
        OutputStage::FIT
            .add("u1", d, GROUND, g, &mut |dev| {
                devs.push(dev);
                Ok(())
            })
            .unwrap();
        for dev in devs {
            ckt.add_boxed(dev).unwrap();
        }
        // The gate held at the supply (the driver's settled state when on).
        ckt.add(VoltageSource::new("vg", g, GROUND, SourceValue::dc(vcc)))
            .unwrap();
        let eng = slabvolt_analog::AnalogEngine::new("a", ckt, Options::default(), EngineConfig::default()).unwrap();
        eng.value("v(d)").unwrap()
    }

    #[test]
    fn output_stage_meets_vol_at_iol() {
        // Table 1-1 D5: VOL ≤ 0.40 V at IOL = 3.0 mA, VCC = 2.5 V.
        let v = vol(2.5, IOL);
        assert!(v <= VOL_MAX && v > 0.3, "VOL {v:.3} V at 2.5 V");
        let v33 = vol(3.3, IOL);
        eprintln!("VOL at 3 mA: {v:.3} V (VCC 2.5 V), {v33:.3} V (VCC 3.3 V)");
        assert!(v33 < v, "VOL {v33:.3} V at 3.3 V");
    }

    #[test]
    fn spike_filter_passes_long_levels_and_drops_short_pulses() {
        let t = |ns| SimTime::from_ns(ns);
        let mut f = SpikeFilter::new(T_SP, true, true);
        // A 30 ns low pulse on SCL: the low is superseded, the high is no
        // change.
        let (due_lo, g_lo) = f.input(I2cLine::Scl, false, t(1000));
        let (due_hi, g_hi) = f.input(I2cLine::Scl, true, t(1030));
        assert_eq!(due_lo, t(1050));
        assert_eq!(f.expire(I2cLine::Scl, g_lo), None);
        assert_eq!(due_hi, t(1080));
        assert_eq!(f.expire(I2cLine::Scl, g_hi), None);
        // A 60 ns low counts, 50 ns late.
        let (due, g) = f.input(I2cLine::Scl, false, t(2000));
        assert_eq!(due, t(2050));
        assert_eq!(f.expire(I2cLine::Scl, g), Some(false));
        let (_, g) = f.input(I2cLine::Scl, true, t(2060));
        assert_eq!(f.expire(I2cLine::Scl, g), Some(true));
        // The lines are independent.
        let (_, g_sda) = f.input(I2cLine::Sda, false, t(3000));
        let (_, g_scl) = f.input(I2cLine::Scl, false, t(3010));
        assert_eq!(f.expire(I2cLine::Sda, g_sda), Some(false));
        assert_eq!(f.expire(I2cLine::Scl, g_scl), Some(false));
    }

    #[test]
    fn no_write_cycle_below_the_inhibit_threshold() {
        let mut e = Eeprom24xx02::new(T_WC_TYP);
        e.set_write_supply_ok(false);
        e.addressed(false);
        e.write(0x00);
        assert!(e.write(0x5a));
        e.stop();
        assert_eq!(e.memory()[0], 0xff);
        assert_eq!(e.write_cycles(), 0);
        e.set_write_supply_ok(true);
        e.addressed(false);
        e.write(0x00);
        e.write(0x5a);
        e.stop();
        assert_eq!(e.memory()[0], 0x5a);
    }

    #[test]
    fn params_outside_the_datasheet_are_errors_naming_the_part() {
        let p = |k: &str, v: f64| std::iter::once((k.to_owned(), v)).collect();
        let err = Eeprom24lc02b::from_params("U7", &p("t_wc", 6e-3))
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("U7") && err.contains("t_wc"), "{err}");
        let err = Eeprom24lc02b::from_params("U7", &p("t_aa", 100e-9))
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("U7") && err.contains("t_aa"), "{err}");
        assert!(Eeprom24lc02b::from_params("U7", &p("t_wc", 5e-3)).is_ok());
    }
}

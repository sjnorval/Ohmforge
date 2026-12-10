//! The Toshiba TB6612FNG dual DC-motor driver on the mixed-signal boundary
//! of `docs/design/component-packs.md`.
//!
//! The analog side is the `tb6612` placement (`analog::add_placement`): four
//! half-bridge legs of N-channel DMOS with gate capacitance, gate drivers
//! and body diodes, input pull-downs and the logic supply current. The
//! control logic lives here, in a small kernel engine:
//!
//! - every input (AIN1, AIN2, PWMA, BIN1, BIN2, PWMB, STBY) is a pair of
//!   [`AnalogEngine::watch_relative`] crossings at VCC/2;
//! - each edge re-evaluates the function table (H-SW control function:
//!   short brake, CW, CCW, stop and standby) into a target per leg (high,
//!   low or off);
//! - a leg going from one switch to the other turns the conducting switch
//!   off at once and the other on after the datasheet's dead time (50 ns
//!   H→L, 230 ns L→H, "design target values"), by an event the engine
//!   sends itself; a newer edge cancels a pending turn-on;
//! - the gates then charge through `rg_on` against their capacitance, so
//!   tr and tf come out of the solver.
//!
//! The supply current ICC is drawn while STBY is high, none in standby; the
//! UVLO (2.2 V rising, typical) holds the outputs off when VCC at attach is
//! below it.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use slabvolt_analog::AnalogEngine;
use slabvolt_analog::engine::{Edge, SetParam};
use slabvolt_component_api::{
    AttachCtx, Component, ComponentEvent, ComponentInfo, ElabCtx, ElabError, EventCtx, Health, SolutionView,
};
use slabvolt_core::{Engine, EngineError, Event, SimTime, SyncCtx};

use crate::LibraryComponent;
use crate::analog::{TB6612_INPUTS, TB6612_LEGS};

const STBY: usize = 6;
/// UVLO release on VCC (datasheet: 2.2 V typical rising).
const UVLO_ON: f64 = 2.2;

/// What a leg's output is asked to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Drive {
    /// Both switches off (high impedance).
    #[default]
    Off,
    /// Upper switch on.
    High,
    /// Lower switch on.
    Low,
}

/// A channel's mode by the function table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Mode {
    /// Outputs off: IN1 = IN2 = L.
    Stop,
    /// OUT1 H, OUT2 L.
    Cw,
    /// OUT1 L, OUT2 H.
    Ccw,
    /// Both outputs low.
    ShortBrake,
    /// STBY low.
    #[default]
    Standby,
}

/// The function table: `(in1, in2, pwm, stby)` to the mode and the two
/// outputs.
pub fn function(in1: bool, in2: bool, pwm: bool, stby: bool) -> (Mode, Drive, Drive) {
    use Drive::{High, Low, Off};
    if !stby {
        return (Mode::Standby, Off, Off);
    }
    match (in1, in2, pwm) {
        (true, true, _) | (true, false, false) | (false, true, false) => (Mode::ShortBrake, Low, Low),
        (false, true, true) => (Mode::Ccw, Low, High),
        (true, false, true) => (Mode::Cw, High, Low),
        (false, false, _) => (Mode::Stop, Off, Off),
    }
}

/// Analog event codes: bit 30 set (clear of the ESP32-C3 pad codes), the
/// engine id in bits 23:16, the switch (leg × 2 + 0 upper / 1 lower, 8 the
/// supply current) in bits 7:1 and on/off in bit 0.
fn action_code(engine: u32, switch: usize, on: bool) -> u32 {
    (1 << 30) | ((engine & 0xff) << 16) | ((switch as u32) << 1) | u32::from(on)
}
const ICC_SWITCH: usize = 8;

/// Self-timer codes (sent to this engine): bit 29, the leg in bits 17:16
/// and the leg's generation in bits 15:0.
fn timer_code(leg: usize, generation: u32) -> u32 {
    (1 << 29) | ((leg as u32) << 16) | (generation & 0xffff)
}

/// Driver state (shared by the component and its engine).
#[derive(Debug, Clone, Default)]
pub struct Tb6612State {
    /// Input levels in [`TB6612_INPUTS`] order.
    pub inputs: [bool; 7],
    /// Mode of channel A and B.
    pub mode: [Mode; 2],
    /// Target per leg in [`TB6612_LEGS`] order.
    pub target: [Drive; 4],
    /// (upper on, lower on) per leg, as sent to the gate drivers.
    pub switches: [(bool, bool); 4],
    /// Held off by the UVLO.
    pub uvlo: bool,
}

struct Tb6612Engine {
    name: String,
    time: SimTime,
    analog: u32,
    id: u32,
    dead_hl: SimTime,
    dead_lh: SimTime,
    generation: [u32; 4],
    state: Arc<Mutex<Tb6612State>>,
}

impl Tb6612Engine {
    fn switch(&self, st: &mut Tb6612State, at: SimTime, leg: usize, lower: bool, on: bool, cx: &mut SyncCtx<'_>) {
        let s = &mut st.switches[leg];
        let cur = if lower { &mut s.1 } else { &mut s.0 };
        if *cur != on {
            *cur = on;
            cx.schedule(at, self.analog, action_code(self.id, leg * 2 + usize::from(lower), on));
        }
    }

    /// Re-evaluate the function table after an input change.
    fn evaluate(&mut self, at: SimTime, pin: usize, cx: &mut SyncCtx<'_>) {
        let state = Arc::clone(&self.state);
        let mut st = state.lock().expect("tb6612 state");
        let i = st.inputs;
        let stby = i[STBY] && !st.uvlo;
        let (ma, a1, a2) = function(i[0], i[1], i[2], stby);
        let (mb, b1, b2) = function(i[3], i[4], i[5], stby);
        st.mode = [ma, mb];
        for (leg, want) in [a1, a2, b1, b2].into_iter().enumerate() {
            if st.target[leg] == want {
                continue;
            }
            st.target[leg] = want;
            self.generation[leg] = self.generation[leg].wrapping_add(1);
            let (up, low) = st.switches[leg];
            match want {
                Drive::Off => {
                    self.switch(&mut st, at, leg, false, false, cx);
                    self.switch(&mut st, at, leg, true, false, cx);
                }
                Drive::High if low => {
                    self.switch(&mut st, at, leg, true, false, cx);
                    let t = SimTime(at.0 + self.dead_lh.0);
                    cx.schedule(t, self.id, timer_code(leg, self.generation[leg]));
                }
                Drive::High => {
                    self.switch(&mut st, at, leg, true, false, cx);
                    self.switch(&mut st, at, leg, false, true, cx);
                }
                Drive::Low if up => {
                    self.switch(&mut st, at, leg, false, false, cx);
                    let t = SimTime(at.0 + self.dead_hl.0);
                    cx.schedule(t, self.id, timer_code(leg, self.generation[leg]));
                }
                Drive::Low => {
                    self.switch(&mut st, at, leg, false, false, cx);
                    self.switch(&mut st, at, leg, true, true, cx);
                }
            }
        }
        drop(st);
        if pin == STBY {
            cx.schedule(at, self.analog, action_code(self.id, ICC_SWITCH, stby));
        }
    }

    /// A dead time ended: turn the leg's target switch on if still wanted.
    fn timer(&mut self, at: SimTime, leg: usize, generation: u32, cx: &mut SyncCtx<'_>) {
        if leg >= 4 || self.generation[leg] & 0xffff != generation {
            return;
        }
        let state = Arc::clone(&self.state);
        let mut st = state.lock().expect("tb6612 state");
        match st.target[leg] {
            Drive::High => self.switch(&mut st, at, leg, false, true, cx),
            Drive::Low => self.switch(&mut st, at, leg, true, true, cx),
            Drive::Off => {}
        }
    }
}

impl Engine for Tb6612Engine {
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
        if ev.code & (1 << 29) != 0 {
            self.timer(ev.at, ((ev.code >> 16) & 3) as usize, ev.code & 0xffff, cx);
            return Ok(());
        }
        let pin = (ev.code >> 1) as usize;
        if pin < TB6612_INPUTS.len() {
            let high = ev.code & 1 != 0;
            let changed = {
                let mut st = self.state.lock().expect("tb6612 state");
                let c = st.inputs[pin] != high;
                st.inputs[pin] = high;
                c
            };
            if changed {
                self.evaluate(ev.at, pin, cx);
            }
        }
        Ok(())
    }
}

/// A placed TB6612FNG: the library part's analog side plus the control
/// engine.
pub struct Tb6612 {
    inner: LibraryComponent,
    nets: BTreeMap<String, String>,
    state: Arc<Mutex<Tb6612State>>,
    engine: Option<Tb6612Engine>,
    warned: bool,
}

impl Tb6612 {
    /// Wrap a library part whose `[analog] kind` is `tb6612`.
    pub fn new(inner: LibraryComponent) -> Self {
        Self {
            inner,
            nets: BTreeMap::new(),
            state: Arc::new(Mutex::new(Tb6612State::default())),
            engine: None,
            warned: false,
        }
    }

    /// The driver state (shared with the running engine).
    pub fn state(&self) -> Arc<Mutex<Tb6612State>> {
        Arc::clone(&self.state)
    }

    fn net(&self, pin: usize) -> Option<&str> {
        let name = self.inner.info().pins.get(pin - 1)?.name.clone();
        self.nets.get(&name).map(String::as_str)
    }
}

fn is_ground(net: &str) -> bool {
    net == "gnd" || net == "0"
}

fn seconds(s: f64) -> SimTime {
    SimTime((s.max(0.0) * 1e12).round() as u64)
}

impl Component for Tb6612 {
    fn info(&self) -> &ComponentInfo {
        self.inner.info()
    }

    fn elaborate(&mut self, cx: &mut dyn ElabCtx) -> Result<(), ElabError> {
        self.inner.elaborate(cx)?;
        self.nets = self.inner.pin_nets().clone();
        Ok(())
    }

    fn attach(&mut self, cx: &mut dyn AttachCtx) -> Result<(), ElabError> {
        let refdes = self.inner.info().refdes.clone();
        let id = cx
            .own_engine_id()
            .ok_or_else(|| ElabError::msg(format!("{refdes}: no engine id for the TB6612FNG logic")))?;
        let analog_id = cx.analog_id();
        let name = self
            .inner
            .instance()
            .ok_or_else(|| ElabError::msg(format!("{refdes}: not elaborated")))?
            .to_owned();
        let p = self.inner.resolved_params().clone();
        let get = |k: &str, d: f64| p.get(k).copied().unwrap_or(d);
        let (vg, rg_on, rg_off) = (get("vg", 5.0), get("rg_on", 100.0), get("rg_off", 100.0));
        let vcc_net = self.net(20).unwrap_or("0").to_owned();
        let gnd_net = self.net(18).unwrap_or("0").to_owned();
        let v = |cx: &mut dyn AttachCtx, net: &str| {
            if is_ground(net) {
                0.0
            } else {
                cx.op_value(&format!("v({net})")).unwrap_or(0.0)
            }
        };
        let vcc = v(cx, &vcc_net) - v(cx, &gnd_net);
        let icc = get("icc_a", 0.0) + get("icc_b", 0.0) * vcc;
        let mut st = Tb6612State {
            uvlo: vcc < UVLO_ON,
            ..Tb6612State::default()
        };
        for (k, (_, pin)) in TB6612_INPUTS.iter().enumerate() {
            let net = self.net(*pin).unwrap_or("0").to_owned();
            if is_ground(&net) || is_ground(&vcc_net) {
                continue;
            }
            // Tied straight to VCC (STBY usually is): high whenever the part
            // is powered, and it never crosses VCC/2 for a watch to see,
            // even from 0 V under `uic`.
            if net == vcc_net {
                st.inputs[k] = true;
                continue;
            }
            let signal = format!("v({net})");
            st.inputs[k] = v(cx, &net) > 0.5 * vcc;
            let reference = format!("v({vcc_net})");
            let analog = cx.analog();
            for (edge, high) in [(Edge::Rising, true), (Edge::Falling, false)] {
                analog
                    .watch_relative(&signal, &reference, 0.5, edge, id, ((k as u32) << 1) | u32::from(high))
                    .map_err(|e| ElabError::msg(format!("{refdes}: {e}")))?;
            }
        }
        let analog: &mut AnalogEngine = cx.analog();
        let set = |device: String, param: &str, value: f64| SetParam {
            device,
            param: param.to_owned(),
            value,
        };
        for (leg, (tag, ..)) in TB6612_LEGS.iter().enumerate() {
            for (sw, g) in ["gu", "gl"].into_iter().enumerate() {
                let dev = format!("{name}.{tag}{g}");
                analog.on_code(
                    action_code(id, leg * 2 + sw, true),
                    vec![set(dev.clone(), "v", vg), set(dev.clone(), "r", rg_on)],
                );
                analog.on_code(
                    action_code(id, leg * 2 + sw, false),
                    vec![set(dev.clone(), "v", 0.0), set(dev, "r", rg_off)],
                );
            }
        }
        analog.on_code(
            action_code(id, ICC_SWITCH, true),
            vec![set(format!("{name}.icc"), "dc", icc)],
        );
        analog.on_code(
            action_code(id, ICC_SWITCH, false),
            vec![set(format!("{name}.icc"), "dc", 0.0)],
        );
        // Power-up: settle straight into the wired inputs' mode (no dead
        // time at t = 0).
        let stby = st.inputs[STBY] && !st.uvlo;
        let (ma, a1, a2) = function(st.inputs[0], st.inputs[1], st.inputs[2], stby);
        let (mb, b1, b2) = function(st.inputs[3], st.inputs[4], st.inputs[5], stby);
        st.mode = [ma, mb];
        st.target = [a1, a2, b1, b2];
        for (leg, (tag, ..)) in TB6612_LEGS.iter().enumerate() {
            let (up, low) = (st.target[leg] == Drive::High, st.target[leg] == Drive::Low);
            st.switches[leg] = (up, low);
            for (g, on) in [("gu", up), ("gl", low)] {
                let dev = format!("{name}.{tag}{g}");
                analog
                    .set(&dev, "v", if on { vg } else { 0.0 })
                    .map_err(|e| ElabError::msg(format!("{refdes}: {e}")))?;
                analog
                    .set(&dev, "r", if on { rg_on } else { rg_off })
                    .map_err(|e| ElabError::msg(format!("{refdes}: {e}")))?;
            }
        }
        analog
            .set(&format!("{name}.icc"), "dc", if stby { icc } else { 0.0 })
            .map_err(|e| ElabError::msg(format!("{refdes}: {e}")))?;
        *self.state.lock().expect("tb6612 state") = st;
        self.engine = Some(Tb6612Engine {
            name: format!("{refdes} TB6612FNG"),
            time: SimTime::ZERO,
            analog: analog_id,
            id,
            dead_hl: seconds(get("on_delay_hl", 50e-9)),
            dead_lh: seconds(get("on_delay_lh", 230e-9)),
            generation: [0; 4],
            state: Arc::clone(&self.state),
        });
        Ok(())
    }

    fn has_engine(&self) -> bool {
        true
    }

    fn take_engine(&mut self) -> Option<Box<dyn Engine>> {
        self.engine.take().map(|e| Box::new(e) as Box<dyn Engine>)
    }

    fn on_event(&mut self, ev: &ComponentEvent, cx: &mut dyn EventCtx) {
        self.inner.on_event(ev, cx);
    }

    fn commit(&mut self, _view: &dyn SolutionView, _t: SimTime) -> Health {
        let st = self.state.lock().expect("tb6612 state");
        if st.uvlo && !self.warned {
            self.warned = true;
            return Health::Warning(format!(
                "{}: VCC below the {UVLO_ON} V UVLO release, outputs held off",
                self.inner.info().refdes
            ));
        }
        Health::Ok
    }

    fn terminal_currents(&self, view: &dyn SolutionView, out: &mut [f64]) {
        self.inner.terminal_currents(view, out);
    }

    fn reports_terminal_currents(&self) -> bool {
        self.inner.reports_terminal_currents()
    }

    fn current_probe_root(&self) -> Option<String> {
        self.inner.current_probe_root()
    }

    fn readings(&self, _view: &dyn SolutionView, out: &mut Vec<(String, f64)>) {
        let st = self.state.lock().expect("tb6612 state");
        let code = |m: Mode| match m {
            Mode::Stop => 0.0,
            Mode::Cw => 1.0,
            Mode::Ccw => 2.0,
            Mode::ShortBrake => 3.0,
            Mode::Standby => 4.0,
        };
        out.push(("mode_a".into(), code(st.mode[0])));
        out.push(("mode_b".into(), code(st.mode[1])));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn function_table_follows_the_datasheet() {
        use Drive::{High, Low, Off};
        // (IN1, IN2, PWM, STBY) -> (mode, OUT1, OUT2)
        let rows = [
            ((true, true, true, true), (Mode::ShortBrake, Low, Low)),
            ((true, true, false, true), (Mode::ShortBrake, Low, Low)),
            ((false, true, true, true), (Mode::Ccw, Low, High)),
            ((false, true, false, true), (Mode::ShortBrake, Low, Low)),
            ((true, false, true, true), (Mode::Cw, High, Low)),
            ((true, false, false, true), (Mode::ShortBrake, Low, Low)),
            ((false, false, true, true), (Mode::Stop, Off, Off)),
            ((false, false, false, true), (Mode::Stop, Off, Off)),
            ((true, false, true, false), (Mode::Standby, Off, Off)),
            ((false, true, true, false), (Mode::Standby, Off, Off)),
        ];
        for ((a, b, p, s), want) in rows {
            assert_eq!(function(a, b, p, s), want, "IN1 {a} IN2 {b} PWM {p} STBY {s}");
        }
    }

    #[test]
    fn codes_are_distinct() {
        let mut seen = std::collections::BTreeSet::new();
        for sw in 0..=ICC_SWITCH {
            for on in [false, true] {
                assert!(seen.insert(action_code(3, sw, on)));
            }
        }
        assert_eq!(action_code(3, 0, true) & (1 << 29), 0);
        assert_ne!(timer_code(3, 7) & (1 << 29), 0);
    }
}

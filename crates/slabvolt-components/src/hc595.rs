//! The 74HC595 8-bit shift register with output latches (TI SN74HC595,
//! SCLS041J) on the mixed-signal boundary of `docs/design/component-packs.md`.
//!
//! The analog side is the `hc595` placement (`analog::add_placement`): nine
//! slabvolt-analog [`CmosOutput`](slabvolt_analog::devices::CmosOutput) stages (the
//! tri-state QA to QH and the always-on QH′), a clock-tree stage carrying the
//! internal switching charge, input capacitance and clamp diodes. The
//! registers live here, in a small kernel engine:
//!
//! - every input (SER, SRCLK, RCLK, /SRCLR, /OE) is a pair of
//!   [`AnalogEngine::watch_relative`] crossings at VCC/2 that the solver
//!   locates in time and sends to the engine;
//! - on SRCLK↑ the shift register takes SER, on RCLK↑ the storage register
//!   takes the shift register, /SRCLR low clears the shift register and /OE
//!   high turns QA to QH off (Table 8-1);
//! - the engine sets the output stages' `level` and `enable` at the same
//!   instant through analog event codes; the stages' own delay and edge
//!   time constants carry the datasheet's tpd, ten, tdis and tt;
//! - setup times (6.6) are checked against the last change of the input
//!   they protect, and violations are reported with the part's refdes.
//!
//! The registers power up cleared (a real part's are undefined).

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use slabvolt_analog::AnalogEngine;
use slabvolt_analog::engine::{Edge, SetParam};
use slabvolt_component_api::{
    AttachCtx, Component, ComponentEvent, ComponentInfo, ElabCtx, ElabError, EventCtx, Health, SolutionView,
};
use slabvolt_core::{Engine, EngineError, Event, SimTime, SyncCtx};

use crate::LibraryComponent;
use crate::analog::{HC595_INPUTS, HC595_OUTPUTS};

/// Input index in [`HC595_INPUTS`] order.
const SER: usize = 0;
const SRCLK: usize = 1;
const RCLK: usize = 2;
const SRCLR: usize = 3;
const OE: usize = 4;

/// Analog event codes: bit 30 set (clear of the ESP32-C3 pad codes, which
/// use bits 0 to 17 and 31), the 595's engine id in bits 23:16, then the
/// stage (0 to 8 the outputs, 9 the clock tree) in bits 7:2, the parameter
/// (0 `level`, 1 `enable`) in bit 1 and the value in bit 0.
fn action_code(engine: u32, stage: usize, param: u32, value: bool) -> u32 {
    (1 << 30) | ((engine & 0xff) << 16) | ((stage as u32) << 2) | (param << 1) | u32::from(value)
}

/// Stage index of the clock tree.
const CLK_STAGE: usize = 9;

/// One row of the 6.6 timing requirements: the minimum at 2, 4.5 and 6 V
/// (TA = 25 °C column), in seconds.
#[derive(Debug, Clone, Copy)]
struct Req([f64; 3]);

impl Req {
    /// Linear in VCC between the table's points (clamped outside).
    fn at(self, vcc: f64) -> f64 {
        let [a, b, c] = self.0;
        if vcc <= 2.0 {
            a
        } else if vcc <= 4.5 {
            a + (b - a) * (vcc - 2.0) / 2.5
        } else if vcc <= 6.0 {
            b + (c - b) * (vcc - 4.5) / 1.5
        } else {
            c
        }
    }
}

/// tsu, SER before SRCLK↑: 100 / 20 / 17 ns.
const TSU_SER: Req = Req([100e-9, 20e-9, 17e-9]);
/// tsu, SRCLK↑ before RCLK↑: 75 / 15 / 13 ns (note 1: tied clocks are
/// allowed, and the storage register is then one pulse behind).
const TSU_SRCLK_RCLK: Req = Req([75e-9, 15e-9, 13e-9]);
/// tsu, /SRCLR high (inactive) before SRCLK↑: 50 / 10 / 9 ns.
const TSU_SRCLR: Req = Req([50e-9, 10e-9, 9e-9]);
/// tw, SRCLK or RCLK high or low, /SRCLR low: 80 / 16 / 14 ns.
const TW: Req = Req([80e-9, 16e-9, 14e-9]);

/// Register state and timing bookkeeping (shared by the component and its
/// engine).
#[derive(Debug, Clone, Default)]
pub struct Hc595State {
    /// Input levels (true = high) in [`HC595_INPUTS`] order.
    pub inputs: [bool; 5],
    /// Shift register, QA' in bit 0 to QH' in bit 7.
    pub shift: u8,
    /// Storage register, QA in bit 0 to QH in bit 7.
    pub storage: u8,
    /// Time of each input's last edge.
    last_edge: [Option<SimTime>; 5],
    /// The shift register before the last SRCLK↑, and when that was.
    before_shift: u8,
    last_shift: Option<SimTime>,
    /// Timing violations, oldest first ("U1: SER changed 8 ns before SRCLK↑ ...").
    pub violations: Vec<String>,
}

/// The 595's kernel engine: registers clocked by the input watches.
struct Hc595Engine {
    name: String,
    refdes: String,
    time: SimTime,
    analog: u32,
    id: u32,
    vcc: f64,
    state: Arc<Mutex<Hc595State>>,
    /// Levels last sent to the stages: (level, enable) per output.
    sent: [(bool, bool); 9],
}

impl Hc595Engine {
    fn violation(&self, st: &mut Hc595State, at: SimTime, what: &str, got: f64, need: f64) {
        st.violations.push(format!(
            "{}: {what} {:.1} ns, below the datasheet's {:.0} ns at {:.1} V (t = {:.1} ns)",
            self.refdes,
            got * 1e9,
            need * 1e9,
            self.vcc,
            at.as_secs_f64() * 1e9
        ));
    }

    fn since(at: SimTime, then: Option<SimTime>) -> Option<f64> {
        then.map(|t| (at.0.saturating_sub(t.0)) as f64 * 1e-12)
    }

    /// Apply one input edge, then send the outputs that changed.
    fn edge(&mut self, at: SimTime, pin: usize, high: bool, cx: &mut SyncCtx<'_>) {
        let state = Arc::clone(&self.state);
        let mut st = state.lock().expect("hc595 state");
        if st.inputs[pin] == high {
            return;
        }
        let previous = st.last_edge[pin];
        st.inputs[pin] = high;
        st.last_edge[pin] = Some(at);
        let tw = TW.at(self.vcc);
        // Pulse width of the level that just ended, on the clocks and /SRCLR low.
        if (matches!(pin, SRCLK | RCLK) || (pin == SRCLR && high))
            && let Some(w) = Self::since(at, previous).filter(|&w| w > 0.0 && w < tw)
        {
            let name = HC595_INPUTS[pin].0.to_ascii_uppercase();
            self.violation(&mut st, at, &format!("{name} pulse"), w, tw);
        }
        match (pin, high) {
            (SRCLK, true) => {
                if !st.inputs[SRCLR] {
                    // Held clear: the shift register stays 0.
                } else {
                    let need = TSU_SER.at(self.vcc);
                    if let Some(dt) = Self::since(at, st.last_edge[SER]).filter(|&dt| dt < need) {
                        self.violation(&mut st, at, "SER set-up before SRCLK↑", dt, need);
                    }
                    let need = TSU_SRCLR.at(self.vcc);
                    if let Some(dt) = Self::since(at, st.last_edge[SRCLR]).filter(|&dt| dt < need) {
                        self.violation(&mut st, at, "SRCLR inactive before SRCLK↑", dt, need);
                    }
                    st.before_shift = st.shift;
                    st.last_shift = Some(at);
                    st.shift = (st.shift << 1) | u8::from(st.inputs[SER]);
                }
            }
            (RCLK, true) => {
                // Within the SRCLK↑-to-RCLK↑ set-up the storage register
                // takes the shift register as it was before that clock: tied
                // clocks (the same instant) are allowed and leave storage one
                // pulse behind (6.6 note 1); anything else is a violation.
                let need = TSU_SRCLK_RCLK.at(self.vcc);
                let value = match Self::since(at, st.last_shift) {
                    Some(dt) if dt < need => {
                        if dt > 0.0 {
                            self.violation(&mut st, at, "SRCLK↑ before RCLK↑", dt, need);
                        }
                        st.before_shift
                    }
                    _ => st.shift,
                };
                st.storage = value;
            }
            (SRCLR, false) => {
                st.shift = 0;
                st.before_shift = 0;
            }
            _ => {}
        }
        let (shift, storage, enabled) = (st.shift, st.storage, !st.inputs[OE]);
        let clk = st.inputs[SRCLK];
        drop(st);
        if pin == SRCLK {
            cx.schedule(at, self.analog, action_code(self.id, CLK_STAGE, 0, clk));
        }
        for k in 0..9 {
            let want = if k < 8 {
                (storage >> k & 1 != 0, enabled)
            } else {
                (shift >> 7 & 1 != 0, true)
            };
            let had = self.sent[k];
            if want.0 != had.0 {
                cx.schedule(at, self.analog, action_code(self.id, k, 0, want.0));
            }
            if want.1 != had.1 {
                cx.schedule(at, self.analog, action_code(self.id, k, 1, want.1));
            }
            self.sent[k] = want;
        }
    }
}

impl Engine for Hc595Engine {
    fn name(&self) -> &str {
        &self.name
    }

    fn local_time(&self) -> SimTime {
        self.time
    }

    fn advance_to(&mut self, limit: SimTime, _cx: &mut SyncCtx<'_>) -> Result<SimTime, EngineError> {
        // Purely event driven: nothing happens between input edges.
        self.time = self.time.max(limit);
        Ok(limit)
    }

    fn is_quiescent(&self) -> bool {
        true
    }

    fn on_event(&mut self, ev: &Event, cx: &mut SyncCtx<'_>) -> Result<(), EngineError> {
        let pin = (ev.code >> 1) as usize;
        if pin < HC595_INPUTS.len() {
            self.edge(ev.at, pin, ev.code & 1 != 0, cx);
        }
        Ok(())
    }
}

/// A placed 74HC595: the library part's analog side plus the register
/// engine.
pub struct Hc595 {
    inner: LibraryComponent,
    nets: BTreeMap<String, String>,
    state: Arc<Mutex<Hc595State>>,
    engine: Option<Hc595Engine>,
    reported: usize,
}

impl Hc595 {
    /// Wrap a library part whose `[analog] kind` is `hc595`.
    pub fn new(inner: LibraryComponent) -> Self {
        Self {
            inner,
            nets: BTreeMap::new(),
            state: Arc::new(Mutex::new(Hc595State::default())),
            engine: None,
            reported: 0,
        }
    }

    /// The register state (shared with the running engine).
    pub fn state(&self) -> Arc<Mutex<Hc595State>> {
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

impl Component for Hc595 {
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
            .ok_or_else(|| ElabError::msg(format!("{refdes}: no engine id for the 74HC595 registers")))?;
        let analog_id = cx.analog_id();
        let name = self
            .inner
            .instance()
            .ok_or_else(|| ElabError::msg(format!("{refdes}: not elaborated")))?
            .to_owned();
        let vcc_net = self.net(16).unwrap_or("0").to_owned();
        let vcc = if is_ground(&vcc_net) {
            0.0
        } else {
            cx.op_value(&format!("v({vcc_net})")).unwrap_or(0.0)
        };
        let mut st = Hc595State::default();
        for (k, (_, pin)) in HC595_INPUTS.iter().enumerate() {
            let net = self.net(*pin).unwrap_or("0").to_owned();
            if is_ground(&net) {
                continue;
            }
            // Tied straight to VCC: high whenever the part is powered. It
            // never crosses VCC/2, so a watch would never see it rise, and
            // under `uic` (VCC 0 V at t = 0) it would stay low for good.
            if net == vcc_net {
                st.inputs[k] = true;
                continue;
            }
            let signal = format!("v({net})");
            st.inputs[k] = cx.op_value(&signal).unwrap_or(0.0) > 0.5 * vcc;
            if is_ground(&vcc_net) {
                continue;
            }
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
        for (k, (tag, _)) in HC595_OUTPUTS.iter().enumerate() {
            for (p, param) in ["level", "enable"].into_iter().enumerate() {
                for v in [false, true] {
                    analog.on_code(
                        action_code(id, k, p as u32, v),
                        vec![set(format!("{name}.{tag}"), param, f64::from(u8::from(v)))],
                    );
                }
            }
        }
        for v in [false, true] {
            analog.on_code(
                action_code(id, CLK_STAGE, 0, v),
                vec![set(format!("{name}.clk"), "level", f64::from(u8::from(v)))],
            );
        }
        // Power-up: registers cleared, outputs low; /OE as wired.
        let enabled = !st.inputs[OE];
        for (tag, _) in HC595_OUTPUTS.iter().take(8) {
            analog
                .set(&format!("{name}.{tag}"), "enable", f64::from(u8::from(enabled)))
                .map_err(|e| ElabError::msg(format!("{refdes}: {e}")))?;
        }
        analog
            .set(&format!("{name}.clk"), "level", f64::from(u8::from(st.inputs[SRCLK])))
            .map_err(|e| ElabError::msg(format!("{refdes}: {e}")))?;
        let mut sent = [(false, true); 9];
        for s in sent.iter_mut().take(8) {
            s.1 = enabled;
        }
        *self.state.lock().expect("hc595 state") = st;
        self.engine = Some(Hc595Engine {
            name: format!("{refdes} 74HC595"),
            refdes,
            time: SimTime::ZERO,
            analog: analog_id,
            id,
            vcc,
            state: Arc::clone(&self.state),
            sent,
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
        let st = self.state.lock().expect("hc595 state");
        if st.violations.len() > self.reported {
            self.reported = st.violations.len();
            return Health::Warning(st.violations.last().cloned().unwrap_or_default());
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
        let st = self.state.lock().expect("hc595 state");
        out.push(("shift".into(), f64::from(st.shift)));
        out.push(("storage".into(), f64::from(st.storage)));
        out.push(("violations".into(), st.violations.len() as f64));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn action_codes_are_distinct_and_clear_of_the_pad_codes() {
        let mut seen = std::collections::BTreeSet::new();
        for engine in [0, 1, 7] {
            for stage in 0..=CLK_STAGE {
                for p in 0..2 {
                    for v in [false, true] {
                        let c = action_code(engine, stage, p, v);
                        assert!(seen.insert(c));
                        assert_eq!(c >> 30, 1);
                    }
                }
            }
        }
    }

    #[test]
    fn requirements_follow_the_table() {
        assert!((TSU_SER.at(4.5) - 20e-9).abs() < 1e-15);
        assert!((TSU_SER.at(5.0) - (20e-9 - 3e-9 / 3.0)).abs() < 1e-15);
        assert!((TW.at(2.0) - 80e-9).abs() < 1e-15);
    }
}

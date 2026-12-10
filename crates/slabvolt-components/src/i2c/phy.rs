//! Bit-level I²C front ends, free of the solver: they see line levels (as
//! the pads' input buffers decide them) and say when to sink or release a
//! line. The components in [`super`] wire them to the analog engine.

use std::collections::VecDeque;

use slabvolt_component_api::bus::i2c::{I2cEvent, I2cLine, I2cMode, I2cTarget, I2cTiming};

/// Where a [`TargetPhy`] is in a transfer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TState {
    /// Bus free, or a transfer we are not part of.
    Idle,
    /// Shifting in the address byte.
    Addr,
    /// Driving the ACK of our address.
    AddrAck { read: bool },
    /// Shifting in a data byte.
    Rx,
    /// Driving the ACK of a received byte.
    RxAck,
    /// Shifting out a data byte.
    Tx,
    /// The controller's ninth bit after a byte we sent.
    TxAck,
    /// Not addressed (or NACKed): wait for START or STOP.
    Ignore,
}

/// The target side of I²C at the bit level (UM10204 §3.1): START and STOP
/// from SDA changing while SCL is high, data sampled on SCL rising, our SDA
/// changed only while SCL is low (after its falling edge), ACK in the
/// ninth clock.
#[derive(Debug, Clone)]
pub struct TargetPhy {
    state: TState,
    scl: bool,
    sda: bool,
    sink: bool,
    shift: u8,
    n: u8,
    selected: bool,
    master_ack: bool,
}

impl TargetPhy {
    /// A front end on an idle bus with the given line levels.
    pub fn new(scl: bool, sda: bool) -> Self {
        Self {
            state: TState::Idle,
            scl,
            sda,
            sink: false,
            shift: 0,
            n: 0,
            selected: false,
            master_ack: false,
        }
    }

    /// Whether we are sinking SDA.
    pub fn sinking(&self) -> bool {
        self.sink
    }

    fn drive(&mut self, sink: bool) -> Option<bool> {
        (sink != self.sink).then(|| {
            self.sink = sink;
            sink
        })
    }

    fn send_bit(&mut self) -> Option<bool> {
        let bit = self.shift >> (7 - self.n) & 1;
        self.n += 1;
        self.drive(bit == 0)
    }

    /// Take the next byte to send and put its first bit on SDA.
    fn load(&mut self, target: &mut dyn I2cTarget) -> Option<bool> {
        self.shift = target.read();
        self.n = 0;
        self.state = TState::Tx;
        self.send_bit()
    }

    /// A line changed level. Returns `Some(sink)` when our SDA output must
    /// change (sink low, or release).
    pub fn line(&mut self, line: I2cLine, high: bool, target: &mut dyn I2cTarget) -> Option<bool> {
        match line {
            I2cLine::Sda => {
                if self.sda == high {
                    return None;
                }
                self.sda = high;
                if !self.scl {
                    return None;
                }
                if high {
                    // STOP.
                    if self.selected {
                        target.stop();
                    }
                    self.selected = false;
                    self.state = TState::Idle;
                } else {
                    // START or repeated START.
                    self.state = TState::Addr;
                    self.shift = 0;
                    self.n = 0;
                }
                self.drive(false)
            }
            I2cLine::Scl => {
                if self.scl == high {
                    return None;
                }
                self.scl = high;
                if high {
                    match self.state {
                        TState::Addr | TState::Rx if self.n < 8 => {
                            self.shift = self.shift << 1 | u8::from(self.sda);
                            self.n += 1;
                        }
                        TState::TxAck => self.master_ack = !self.sda,
                        _ => {}
                    }
                    return None;
                }
                self.falling(target)
            }
        }
    }

    fn falling(&mut self, target: &mut dyn I2cTarget) -> Option<bool> {
        match self.state {
            TState::Addr if self.n == 8 => {
                let addr = self.shift >> 1;
                let read = self.shift & 1 != 0;
                if target.responds_to(addr) {
                    self.selected = true;
                    if target.addressed(read) {
                        self.state = TState::AddrAck { read };
                        return self.drive(true);
                    }
                }
                self.state = TState::Ignore;
                None
            }
            TState::AddrAck { read: true } => self.load(target),
            TState::TxAck => {
                target.read_acked(self.master_ack);
                if self.master_ack {
                    self.load(target)
                } else {
                    self.state = TState::Ignore;
                    self.drive(false)
                }
            }
            TState::AddrAck { read: false } | TState::RxAck => {
                self.state = TState::Rx;
                self.shift = 0;
                self.n = 0;
                self.drive(false)
            }
            TState::Rx if self.n == 8 => {
                if target.write(self.shift) {
                    self.state = TState::RxAck;
                    self.drive(true)
                } else {
                    self.state = TState::Ignore;
                    self.drive(false)
                }
            }
            TState::Tx if self.n < 8 => self.send_bit(),
            TState::Tx => {
                self.state = TState::TxAck;
                self.drive(false)
            }
            _ => None,
        }
    }
}

/// Bus timing a [`ControllerCore`] uses (seconds), from a speed mode and a
/// clock rate, never below the UM10204 Table 11 minimums.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ControllerTiming {
    /// SCL low period, counted from SCL seen low.
    pub low: f64,
    /// SCL high period, counted from SCL seen high (clock synchronisation,
    /// UM10204 §3.1.7: a slow rise or a stretching target lengthens the bit).
    pub high: f64,
    /// SDA change after SCL seen low (tHD;DAT).
    pub hd_dat: f64,
    /// tHD;STA.
    pub hd_sta: f64,
    /// tSU;STA.
    pub su_sta: f64,
    /// tSU;STO.
    pub su_sto: f64,
    /// tBUF.
    pub buf: f64,
}

impl ControllerTiming {
    /// Half a period of `clock_hz` low and high, but at least the mode's
    /// tLOW and tHIGH; data changes `hd_dat` after SCL low (at most a
    /// quarter of the low period).
    pub fn new(mode: I2cMode, clock_hz: f64, hd_dat: f64) -> Self {
        let t: I2cTiming = mode.timing();
        let half = 0.5 / clock_hz.min(t.f_scl_max);
        let low = half.max(t.t_low);
        Self {
            low,
            high: half.max(t.t_high),
            hd_dat: hd_dat.min(low / 4.0),
            hd_sta: t.t_hd_sta,
            su_sta: t.t_su_sta,
            su_sto: t.t_su_sto,
            buf: t.t_buf,
        }
    }
}

/// What a sampled bit means.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Sample {
    /// A bit we drove: a 1 read back as 0 is lost arbitration (UM10204
    /// §3.1.8), a 0 read back as 1 is a pad that cannot pull the line low.
    Check(bool),
    /// A data bit from the target.
    Shift,
    /// The target's ninth bit.
    Ack,
}

/// One controller micro-operation.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Micro {
    /// Sink (`true`) or release a line.
    Drive(I2cLine, bool),
    /// Wait this long (s).
    Wait(f64),
    /// Wait until a line is seen at this level.
    Until(I2cLine, bool),
    /// Sample SDA.
    Sample(Sample),
    /// Both lines must be high (bus free) before a START.
    ExpectIdle,
    /// Log an event that needs no sampled data.
    Log(I2cEvent),
    /// The address byte is done (its ACK sampled).
    AddressDone { addr: u8, read: bool },
    /// A byte we sent is done.
    SentDone(u8),
    /// A byte we received is done, and the ninth bit we sent.
    ReceivedDone(bool),
    /// Start of the STOP sequence (where a NACK skips to).
    StopBegin,
}

/// What the controller waits for after [`ControllerCore::run`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Wake {
    /// A timer at this time (s).
    At(f64),
    /// A line seen at a level; give up at the deadline (s).
    Line {
        /// Which line.
        line: I2cLine,
        /// Wanted level.
        high: bool,
        /// Stuck-bus deadline.
        deadline: f64,
    },
    /// Script finished (or aborted).
    Done,
}

/// The output of one [`ControllerCore::run`]: line changes to apply now and
/// what to wait for next.
#[derive(Debug, Clone, PartialEq)]
pub struct Step {
    /// `(line, sink)` changes, in order.
    pub drives: Vec<(I2cLine, bool)>,
    /// What to wait for.
    pub wake: Wake,
}

/// A scripted I²C controller at the bit level: the [`I2cOp`]s become a list
/// of micro-operations (drive, wait, wait for SCL high, sample) run against
/// the line levels the pads see.
///
/// [`I2cOp`]: slabvolt_component_api::bus::i2c::I2cOp
#[derive(Debug, Clone)]
pub struct ControllerCore {
    refdes: String,
    timing: ControllerTiming,
    stuck_timeout: f64,
    ops: VecDeque<Micro>,
    scl: bool,
    sda: bool,
    sink: [bool; 2],
    rx: u8,
    ack: bool,
    waiting: Option<(I2cLine, bool)>,
    /// Traffic as the controller saw it.
    pub events: Vec<I2cEvent>,
    /// Faults, each naming the part.
    pub errors: Vec<String>,
}

impl ControllerCore {
    /// A controller `refdes` with `timing`; SCL held low (or never rising)
    /// for `stuck_timeout` seconds aborts the script.
    pub fn new(refdes: &str, timing: ControllerTiming, stuck_timeout: f64) -> Self {
        Self {
            refdes: refdes.to_owned(),
            timing,
            stuck_timeout,
            ops: VecDeque::new(),
            scl: true,
            sda: true,
            sink: [false; 2],
            rx: 0,
            ack: false,
            waiting: None,
            events: Vec::new(),
            errors: Vec::new(),
        }
    }

    /// Line levels as the input buffers see them.
    pub fn set_levels(&mut self, scl: bool, sda: bool) {
        self.scl = scl;
        self.sda = sda;
    }

    /// A line changed. Returns true when the controller was waiting for it
    /// and should [`Self::run`] now.
    pub fn line(&mut self, line: I2cLine, high: bool) -> bool {
        match line {
            I2cLine::Scl => self.scl = high,
            I2cLine::Sda => self.sda = high,
        }
        self.waiting == Some((line, high))
    }

    /// Whether the script is still running.
    pub fn busy(&self) -> bool {
        !self.ops.is_empty()
    }

    /// Queue one transaction.
    pub fn push(&mut self, op: &slabvolt_component_api::bus::i2c::I2cOp) {
        use slabvolt_component_api::bus::i2c::I2cOp;
        let (addr, data, len): (u8, &[u8], Option<usize>) = match op {
            I2cOp::Write { addr, data } => (*addr, data, None),
            I2cOp::Read { addr, len } => (*addr, &[], Some(*len)),
            I2cOp::WriteRead { addr, data, len } => (*addr, data, Some(*len)),
        };
        self.start();
        let read_only = matches!(op, I2cOp::Read { .. });
        if !read_only {
            self.byte(addr << 1);
            self.ops.push_back(Micro::AddressDone { addr, read: false });
            for &b in data {
                self.byte(b);
                self.ops.push_back(Micro::SentDone(b));
            }
        }
        if let Some(len) = len {
            if !read_only {
                self.repeated_start();
            }
            self.byte(addr << 1 | 1);
            self.ops.push_back(Micro::AddressDone { addr, read: true });
            for i in 0..len {
                let ack = i + 1 < len;
                for _ in 0..8 {
                    self.bit(None);
                }
                // Our ninth bit: low (0) is ACK.
                self.bit(Some(!ack));
                self.ops.push_back(Micro::ReceivedDone(ack));
            }
        }
        self.stop();
    }

    fn start(&mut self) {
        let t = self.timing;
        self.ops.extend([
            Micro::ExpectIdle,
            Micro::Log(I2cEvent::Start { repeated: false }),
            Micro::Drive(I2cLine::Sda, true),
            Micro::Wait(t.hd_sta),
            Micro::Drive(I2cLine::Scl, true),
            Micro::Until(I2cLine::Scl, false),
        ]);
    }

    fn repeated_start(&mut self) {
        let t = self.timing;
        self.ops.extend([
            Micro::Wait(t.hd_dat),
            Micro::Drive(I2cLine::Sda, false),
            Micro::Wait(t.low - t.hd_dat),
            Micro::Drive(I2cLine::Scl, false),
            Micro::Until(I2cLine::Scl, true),
            Micro::Wait(t.su_sta),
            Micro::Sample(Sample::Check(true)),
            Micro::Log(I2cEvent::Start { repeated: true }),
            Micro::Drive(I2cLine::Sda, true),
            Micro::Wait(t.hd_sta),
            Micro::Drive(I2cLine::Scl, true),
            Micro::Until(I2cLine::Scl, false),
        ]);
    }

    fn stop(&mut self) {
        let t = self.timing;
        self.ops.extend([
            Micro::StopBegin,
            Micro::Wait(t.hd_dat),
            Micro::Drive(I2cLine::Sda, true),
            Micro::Wait(t.low - t.hd_dat),
            Micro::Drive(I2cLine::Scl, false),
            Micro::Until(I2cLine::Scl, true),
            Micro::Wait(t.su_sto),
            Micro::Drive(I2cLine::Sda, false),
            // STOP is when SDA is seen high; tBUF counts from there.
            Micro::Until(I2cLine::Sda, true),
            Micro::Log(I2cEvent::Stop),
            Micro::Wait(t.buf),
        ]);
    }

    /// One clock: drive `out` (Some(bit), checked) or release SDA and
    /// sample (None: a data bit; the ACK after sent bytes is pushed by
    /// [`Self::byte`]).
    fn bit(&mut self, out: Option<bool>) {
        self.clock(
            out,
            if let Some(b) = out {
                Sample::Check(b)
            } else {
                Sample::Shift
            },
        );
    }

    fn clock(&mut self, out: Option<bool>, sample: Sample) {
        let t = self.timing;
        let sink = out.is_some_and(|b| !b);
        self.ops.extend([
            Micro::Wait(t.hd_dat),
            Micro::Drive(I2cLine::Sda, sink),
            Micro::Wait(t.low - t.hd_dat),
            Micro::Drive(I2cLine::Scl, false),
            Micro::Until(I2cLine::Scl, true),
            Micro::Wait(t.high),
            Micro::Sample(sample),
            Micro::Drive(I2cLine::Scl, true),
            Micro::Until(I2cLine::Scl, false),
        ]);
    }

    /// Eight bits out, MSB first, then release SDA for the target's ACK.
    fn byte(&mut self, b: u8) {
        for i in (0..8).rev() {
            self.bit(Some(b >> i & 1 != 0));
        }
        self.clock(None, Sample::Ack);
    }

    fn abort(&mut self, why: String, out: &mut Vec<(I2cLine, bool)>) {
        self.errors.push(format!("{}: {why}", self.refdes));
        self.ops.clear();
        for line in [I2cLine::Scl, I2cLine::Sda] {
            self.set(line, false, out);
        }
    }

    fn set(&mut self, line: I2cLine, sink: bool, out: &mut Vec<(I2cLine, bool)>) {
        let k = line as usize;
        if self.sink[k] != sink {
            self.sink[k] = sink;
            out.push((line, sink));
        }
    }

    /// The line wait timed out at `now` (s): abort if still waiting.
    pub fn timeout(&mut self, now: f64) -> Step {
        let mut drives = Vec::new();
        if let Some((line, high)) = self.waiting.take() {
            let what = match (line, high) {
                (I2cLine::Scl, true) => "SCL did not rise (held low by another device, or no pull-up)".to_owned(),
                (I2cLine::Sda, true) => {
                    "SDA did not rise after STOP (held low by another device, or no pull-up)".to_owned()
                }
                (_, false) => format!(
                    "{} did not fall below VIL (pull-up too strong for the pad)",
                    line.as_str()
                ),
            };
            self.abort(
                format!(
                    "{what} for {:.0} µs at t = {:.1} µs; transfer aborted",
                    self.stuck_timeout * 1e6,
                    now * 1e6
                ),
                &mut drives,
            );
        }
        Step {
            drives,
            wake: Wake::Done,
        }
    }

    /// Run micro-operations at `now` (s) until one has to wait.
    pub fn run(&mut self, now: f64) -> Step {
        let mut drives = Vec::new();
        self.waiting = None;
        while let Some(op) = self.ops.pop_front() {
            match op {
                Micro::Drive(line, sink) => self.set(line, sink, &mut drives),
                Micro::Wait(dt) => {
                    return Step {
                        drives,
                        wake: Wake::At(now + dt.max(0.0)),
                    };
                }
                Micro::Until(line, high) => {
                    let level = match line {
                        I2cLine::Scl => self.scl,
                        I2cLine::Sda => self.sda,
                    };
                    if level != high {
                        self.ops.push_front(op);
                        self.waiting = Some((line, high));
                        return Step {
                            drives,
                            wake: Wake::Line {
                                line,
                                high,
                                deadline: now + self.stuck_timeout,
                            },
                        };
                    }
                }
                Micro::ExpectIdle => {
                    if !(self.scl && self.sda) {
                        let line = if self.scl { "SDA" } else { "SCL" };
                        self.abort(
                            format!("bus busy before START ({line} low at t = {:.1} µs)", now * 1e6),
                            &mut drives,
                        );
                    }
                }
                Micro::Sample(Sample::Check(bit)) => {
                    if bit && !self.sda {
                        self.abort(
                            format!(
                                "SDA low while releasing it (arbitration lost or SDA held low) at t = {:.1} µs",
                                now * 1e6
                            ),
                            &mut drives,
                        );
                    } else if !bit && self.sda {
                        self.abort(
                            format!(
                                "SDA stayed above VIL while sinking it (pull-up too strong for the pad) at t = {:.1} µs",
                                now * 1e6
                            ),
                            &mut drives,
                        );
                    }
                }
                Micro::Sample(Sample::Shift) => self.rx = self.rx << 1 | u8::from(self.sda),
                Micro::Sample(Sample::Ack) => self.ack = !self.sda,
                Micro::Log(ev) => self.events.push(ev),
                Micro::AddressDone { addr, read } => {
                    self.events.push(I2cEvent::Address {
                        addr,
                        read,
                        ack: self.ack,
                    });
                    self.after_ack();
                }
                Micro::SentDone(byte) => {
                    self.events.push(I2cEvent::Data { byte, ack: self.ack });
                    self.after_ack();
                }
                Micro::ReceivedDone(ack) => {
                    self.events.push(I2cEvent::Data { byte: self.rx, ack });
                    self.rx = 0;
                }
                Micro::StopBegin => {}
            }
        }
        Step {
            drives,
            wake: Wake::Done,
        }
    }

    /// A NACK skips the rest of the transaction to its STOP.
    fn after_ack(&mut self) {
        if !self.ack {
            while let Some(op) = self.ops.front() {
                if *op == Micro::StopBegin {
                    break;
                }
                self.ops.pop_front();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i2c::{I2cBus, I2cRegisterFile};
    use slabvolt_component_api::bus::i2c::I2cOp;

    /// Ideal wires (no RC, no delay): a logic-level loopback of a
    /// controller and one target, to test the state machines alone.
    struct Wire {
        ctl: ControllerCore,
        tgt: TargetPhy,
        dev: I2cRegisterFile,
        ctl_sink: [bool; 2],
        tgt_sink: bool,
        scl: bool,
        sda: bool,
    }

    impl Wire {
        fn new(dev: I2cRegisterFile) -> Self {
            let t = ControllerTiming::new(I2cMode::Standard, 100e3, 300e-9);
            Self {
                ctl: ControllerCore::new("U1", t, 1e-3),
                tgt: TargetPhy::new(true, true),
                dev,
                ctl_sink: [false; 2],
                tgt_sink: false,
                scl: true,
                sda: true,
            }
        }

        /// Settle the wired-AND levels; true when the controller should run.
        fn settle(&mut self) -> bool {
            let mut wake = false;
            loop {
                let scl = !self.ctl_sink[I2cLine::Scl as usize];
                let sda = !(self.ctl_sink[I2cLine::Sda as usize] || self.tgt_sink);
                let (line, high) = if scl != self.scl {
                    self.scl = scl;
                    (I2cLine::Scl, scl)
                } else if sda != self.sda {
                    self.sda = sda;
                    (I2cLine::Sda, sda)
                } else {
                    return wake;
                };
                wake |= self.ctl.line(line, high);
                if let Some(s) = self.tgt.line(line, high, &mut self.dev) {
                    self.tgt_sink = s;
                }
            }
        }

        fn run(&mut self, ops: &[I2cOp]) {
            for op in ops {
                self.ctl.push(op);
            }
            let mut now = 0.0;
            for _ in 0..100_000 {
                let step = self.ctl.run(now);
                for (line, sink) in step.drives {
                    self.ctl_sink[line as usize] = sink;
                }
                let wake = self.settle();
                match step.wake {
                    Wake::At(t) => now = t,
                    Wake::Line { .. } => assert!(wake, "controller waits for a line forever"),
                    Wake::Done => return,
                }
            }
            panic!("script did not finish");
        }
    }

    fn device() -> I2cRegisterFile {
        I2cRegisterFile::new(0x50, 16)
    }

    #[test]
    fn controller_and_target_agree_with_the_router() {
        let ops = vec![
            I2cOp::Write {
                addr: 0x50,
                data: vec![0x02, 0xA5, 0x3C],
            },
            I2cOp::WriteRead {
                addr: 0x50,
                data: vec![0x02],
                len: 2,
            },
            I2cOp::Read { addr: 0x50, len: 1 },
            I2cOp::Write {
                addr: 0x23,
                data: vec![0x00],
            },
        ];
        let mut w = Wire::new(device());
        w.run(&ops);
        assert!(w.ctl.errors.is_empty(), "{:?}", w.ctl.errors);
        let mut bus = I2cBus::new();
        bus.add(Box::new(device()));
        let want = bus.run(&ops);
        assert_eq!(w.ctl.events, want);
        assert_eq!(&w.dev.regs()[2..4], &[0xA5, 0x3C]);
        // The read-back and the absent address.
        assert!(want.contains(&I2cEvent::Data { byte: 0xA5, ack: true }));
        assert!(want.contains(&I2cEvent::Data { byte: 0x3C, ack: false }));
        assert!(want.contains(&I2cEvent::Address {
            addr: 0x23,
            read: false,
            ack: false
        }));
    }

    #[test]
    fn a_nack_skips_to_stop() {
        let ops = vec![I2cOp::WriteRead {
            addr: 0x10,
            data: vec![1, 2],
            len: 3,
        }];
        let mut w = Wire::new(device());
        w.run(&ops);
        assert_eq!(
            w.ctl.events,
            vec![
                I2cEvent::Start { repeated: false },
                I2cEvent::Address {
                    addr: 0x10,
                    read: false,
                    ack: false
                },
                I2cEvent::Stop
            ]
        );
        assert!(w.scl && w.sda, "bus released");
    }

    #[test]
    fn a_stuck_scl_times_out_naming_the_part() {
        let t = ControllerTiming::new(I2cMode::Fast, 400e3, 100e-9);
        let mut c = ControllerCore::new("U7", t, 1e-3);
        c.push(&I2cOp::Read { addr: 0x50, len: 1 });
        let s = c.run(0.0);
        assert_eq!(s.drives, vec![(I2cLine::Sda, true)]);
        // SDA falls; SCL falls, and later never rises (held low elsewhere).
        c.line(I2cLine::Sda, false);
        let Wake::At(t1) = s.wake else { panic!() };
        let s = c.run(t1);
        assert!(matches!(
            s.wake,
            Wake::Line {
                line: I2cLine::Scl,
                high: false,
                ..
            }
        ));
        assert!(c.line(I2cLine::Scl, false));
        let mut now = t1;
        loop {
            let s = c.run(now);
            match s.wake {
                Wake::At(t) => now = t,
                Wake::Line {
                    line: I2cLine::Scl,
                    high: true,
                    deadline,
                } => {
                    // SCL is already released; nothing is left sinking.
                    let s = c.timeout(deadline);
                    assert!(!s.drives.iter().any(|&(_, sink)| sink), "{:?}", s.drives);
                    assert_eq!(s.wake, Wake::Done);
                    break;
                }
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(c.errors.len(), 1);
        assert!(c.errors[0].starts_with("U7: SCL did not rise"), "{}", c.errors[0]);
        assert!(!c.busy());
    }

    #[test]
    fn timing_respects_the_mode_minimums() {
        let t = ControllerTiming::new(I2cMode::Fast, 1e6, 300e-9);
        // Asking for 1 MHz in Fast-mode gives 400 kHz, with tLOW >= 1.3 µs.
        assert!((t.low - 1.3e-6).abs() < 1e-12);
        assert!((t.high - 1.25e-6).abs() < 1e-12);
        let t = ControllerTiming::new(I2cMode::Standard, 100e3, 300e-9);
        assert!((t.low - 5e-6).abs() < 1e-12 && (t.high - 5e-6).abs() < 1e-12);
        assert!((t.hd_dat - 300e-9).abs() < 1e-15);
    }
}

//! Demo picker, live playback and instruments for the bundled ESP32-C3 firmware.

use std::sync::Arc;
use std::time::Duration;

use egui::{
    Align2, Color32, ComboBox, Event, FontId, Pos2, Rect, RichText, Sense, Shape, Slider, Stroke, Ui, pos2, vec2,
};
use of_core::SimTime;
use of_instruments::{Candidate, Delivery, Multimeter, PartPins, SerialMonitor, candidates};

use crate::SerialMonitorPanel;
use crate::adc_pwm;
use crate::blink;
use crate::boards;
use crate::button;
use crate::kind::DemoKind;
use crate::live::{self, Command, LiveSession, Snapshot};
use crate::meters::{MeterKind, PlacedMeter, ProbeRef};
use of_instruments::profile;

use crate::bench::BenchProfiles;
use crate::meters_ui::{MeterView, SchematicHit, reading_text};
use of_components::BounceSettings;

use crate::console::Console;
use crate::console::log::{EntryId, Level, Source};
use crate::console::snapshots::{self, Pin, SnapshotRing};
use crate::console::traces::TraceArchive;
use crate::status::{Message, StatusLog};
use crate::supply::{self, SupplySettings};
use crate::theme::{LED_RED, TEAL, panel};
use crate::time_travel::ViewFrame;
use crate::trace::{self, DEFAULT_TIME_DIV, TIME_DIVS};
use of_circuit::library::RailPart;

/// Current that counts as a fully-on LED for the on-screen glow (display only).
const LED_FULL_MA: f64 = 4.0;

/// The snapshot memory budget in bytes.
fn budget_bytes(mb: u32) -> usize {
    usize::try_from(mb).unwrap_or(usize::MAX).saturating_mul(1 << 20)
}

/// How long a change in the real-time lag must hold before the log reports it
/// (s); busy demos hover at the threshold and would log every few frames.
const LAG_LOG_HOLD_S: f64 = 2.0;

/// Playback controls and live instruments for the bundled firmware demos.
pub struct OhmforgeDemo {
    kind: DemoKind,
    session: LiveSession,
    monitor: SerialMonitor,
    serial_panel: SerialMonitorPanel,
    uart_cursor: usize,
    pot: f64,
    button: bool,
    bounce: BounceSettings,
    speed: f64,
    supply: SupplySettings,
    generation: u64,
    arm: Option<MeterKind>,
    pending_a: Option<ProbeRef>,
    meters: Vec<PlacedMeter>,
    /// An ammeter whose two points several parts join: the user picks one.
    choosing: Option<(ProbeRef, ProbeRef, Vec<Candidate>)>,
    next_meter: u64,
    meter_message: Option<String>,
    time_div: f64,
    scope_hold: bool,
    held_scope: Option<HeldScope>,
    show_startup_animation: bool,
    /// Moving-current wires on the schematic (COD-13; off by default).
    show_current_flow: bool,
    /// Real-world profiles of the meters, scope and PSU readout (ideal by default).
    bench: BenchProfiles,
    /// The parts on the bench supply's + rail that state a supply range.
    rail: Vec<RailPart>,
    /// Latched warnings and errors for the status strip.
    status: StatusLog,
    /// The `~` log console.
    console: Console,
    /// UART bytes since the last newline (the log takes whole lines).
    uart_line: Vec<u8>,
    /// App time of this frame (s), for log entries.
    now: f64,
    was_booting: bool,
    /// The real-time lag state the log last reported, and since when the
    /// snapshots have said otherwise (it must hold [`LAG_LOG_HOLD_S`]).
    was_lagging: bool,
    /// Time travel: state snapshots, entries logged this frame (linked to a
    /// snapshot at the end of it), and the entry the view is pinned to.
    snapshots: SnapshotRing<Arc<ViewFrame>>,
    /// Shared scope traces; snapshots keep views into this store.
    traces: TraceArchive,
    pending_links: Vec<(EntryId, Level)>,
    pin: Option<(Pin, f64, Arc<ViewFrame>)>,
    last_selected: Option<EntryId>,
    /// Last committed control values, so a slider drag or typed edit logs once.
    logged_pot: Option<f64>,
    logged_speed: Option<f64>,
    logged_volts: Option<f64>,
    logged_rs: Option<f64>,
    logged_ilimit: Option<f64>,
    /// Test-only: applied after widgets sync, as a slider change is, so a
    /// warning logged in that frame can be checked against the next snapshot.
    #[cfg(test)]
    test_supply: Option<SupplySettings>,
    lag_changed_at: Option<f64>,
    /// The cached schematic fit is from another demo (reset next frame).
    fits_stale: bool,
}

struct HeldScope {
    time: f64,
    trace: Vec<(f64, f64)>,
}

impl Default for OhmforgeDemo {
    fn default() -> Self {
        Self::new()
    }
}

impl OhmforgeDemo {
    /// Start on the LED blink demo, which needs no fetched ROM. Every demo's
    /// schematic and simulation are built from its embedded circuit file
    /// (`circuits/demos`).
    pub fn new() -> Self {
        let mut monitor = SerialMonitor::new();
        monitor.set_delivery(Delivery::Attached);
        let prefs = crate::prefs::load();
        let mut demo = Self {
            kind: DemoKind::Blink,
            session: LiveSession::start(DemoKind::Blink),
            monitor,
            serial_panel: SerialMonitorPanel::default(),
            uart_cursor: 0,
            pot: 0.5,
            button: false,
            bounce: BounceSettings::default(),
            speed: 1.0,
            supply: SupplySettings::default(),
            generation: 0,
            arm: None,
            pending_a: None,
            meters: Vec::new(),
            choosing: None,
            next_meter: 0,
            meter_message: None,
            time_div: DEFAULT_TIME_DIV,
            scope_hold: false,
            held_scope: None,
            bench: BenchProfiles::default(),
            rail: crate::session_sim::rail_parts(DemoKind::Blink),
            status: StatusLog::default(),
            console: Console::new(prefs.console.settings(), prefs.console.width()),
            uart_line: Vec::new(),
            now: 0.0,
            was_booting: false,
            was_lagging: false,
            snapshots: SnapshotRing::new(budget_bytes(prefs.console.settings().snapshot_budget_mb)),
            traces: TraceArchive::default(),
            pending_links: Vec::new(),
            pin: None,
            last_selected: None,
            logged_pot: None,
            logged_speed: None,
            logged_volts: None,
            logged_rs: None,
            logged_ilimit: None,
            #[cfg(test)]
            test_supply: None,
            lag_changed_at: None,
            fits_stale: true,
            show_startup_animation: prefs.show_startup_animation,
            show_current_flow: prefs.show_current_flow,
        };
        demo.log_loaded();
        demo
    }

    /// Log a message at this frame's time (and the simulated time when given).
    fn log(&mut self, level: Level, source: Source, text: impl Into<String>, sim: Option<f64>) {
        if let Some(id) = self.console.push(level, source, text, self.now, sim) {
            self.pending_links.push((id, level));
        }
    }

    fn part_ref(&self, needle: &str) -> Option<&'static str> {
        crate::session_sim::parsed(self.kind).ok().and_then(|f| {
            f.components
                .iter()
                .find(|c| c.part_id().contains(needle))
                .map(|c| c.reference())
        })
    }

    fn pot_ref(&self) -> &'static str {
        self.part_ref("ptv09a")
            .or_else(|| self.part_ref("pot"))
            .unwrap_or("pot")
    }

    fn switch_ref(&self) -> &'static str {
        self.part_ref("pushbutton")
            .or_else(|| self.part_ref("switch"))
            .unwrap_or("SW1")
    }

    /// Send a pot change now; log one Info line naming the part only when
    /// the gesture finishes (`commit`).
    fn apply_pot(&mut self, pot: f64, commit: bool, sim: Option<f64>) {
        self.pot = pot.clamp(0.0, 1.0);
        self.session.send(Command::SetPot(self.pot));
        if !commit {
            return;
        }
        let pct = (self.pot * 100.0).round();
        if self.logged_pot.is_some_and(|v| (v * 100.0).round() == pct) {
            return;
        }
        self.log(
            Level::Info,
            Source::Ui,
            format!("{} pot set to {pct:.0} %", self.pot_ref()),
            sim,
        );
        self.logged_pot = Some(self.pot);
    }

    fn apply_speed(&mut self, speed: f64, commit: bool, sim: Option<f64>) {
        self.speed = speed.clamp(live::MIN_SPEED, live::MAX_SPEED);
        self.session.send(Command::SetSpeed(self.speed));
        if !commit {
            return;
        }
        if self.logged_speed.is_some_and(|v| (v - self.speed).abs() < 1e-12) {
            return;
        }
        self.log(
            Level::Info,
            Source::Ui,
            format!("Speed set to {}", trace::format_multiplier(self.speed)),
            sim,
        );
        self.logged_speed = Some(self.speed);
    }

    fn apply_supply_volts(&mut self, volts: f64, commit: bool, sim: Option<f64>) {
        self.supply.volts = volts;
        self.session.send(Command::SetSupply(self.supply));
        if !commit {
            return;
        }
        if self.logged_volts.is_some_and(|v| (v - self.supply.volts).abs() < 5e-3) {
            return;
        }
        self.log(
            Level::Info,
            Source::Psu,
            format!("PSU set to {:.2} V", self.supply.volts),
            sim,
        );
        self.logged_volts = Some(self.supply.volts);
    }

    fn apply_supply_rs(&mut self, series_r: f64, commit: bool, sim: Option<f64>) {
        self.supply.series_r = series_r;
        self.session.send(Command::SetSupply(self.supply));
        if !commit {
            return;
        }
        if self.logged_rs.is_some_and(|v| (v - self.supply.series_r).abs() < 5e-3) {
            return;
        }
        self.log(
            Level::Info,
            Source::Psu,
            format!("PSU Rs set to {:.2} Ω", self.supply.series_r),
            sim,
        );
        self.logged_rs = Some(self.supply.series_r);
    }

    fn apply_supply_ilimit(&mut self, amps: f64, commit: bool, sim: Option<f64>) {
        self.supply.current_limit = amps;
        self.session.send(Command::SetSupply(self.supply));
        if !commit {
            return;
        }
        if self
            .logged_ilimit
            .is_some_and(|v| ((v - self.supply.current_limit) * 1e3).abs() < 0.05)
        {
            return;
        }
        self.log(
            Level::Info,
            Source::Psu,
            format!("PSU Ilim set to {:.1} mA", self.supply.current_limit * 1e3),
            sim,
        );
        self.logged_ilimit = Some(self.supply.current_limit);
    }

    fn apply_supply_on(&mut self, on: bool, sim: Option<f64>) {
        if self.supply.on == on {
            return;
        }
        self.supply.on = on;
        self.session.send(Command::SetSupply(self.supply));
        let text = if on { "Supply on" } else { "Supply off" };
        self.log(Level::Info, Source::Psu, text, sim);
    }

    fn apply_button(&mut self, pressed: bool, sim: Option<f64>) {
        if self.button == pressed {
            return;
        }
        self.button = pressed;
        self.session.send(Command::SetButton(pressed));
        let text = if pressed {
            format!("{} pressed", self.switch_ref())
        } else {
            format!("{} released", self.switch_ref())
        };
        self.log(Level::Info, Source::Ui, text, sim);
    }

    fn apply_meter_profile(&mut self, profile: Option<&'static of_instruments::profile::DmmProfile>, sim: Option<f64>) {
        if self.bench.meter == profile {
            return;
        }
        let old = self.bench.meter.map_or("Ideal", |p| p.name.as_str());
        let new = profile.map_or("Ideal", |p| p.name.as_str());
        self.bench.meter = profile;
        self.log(
            Level::Info,
            Source::Meters,
            format!("Meters profile set from {old} to {new}"),
            sim,
        );
    }

    fn apply_scope_profile(
        &mut self,
        profile: Option<&'static of_instruments::profile::ScopeProfile>,
        sim: Option<f64>,
    ) {
        if self.bench.scope == profile {
            return;
        }
        let old = self.bench.scope.map_or("Ideal", |p| p.name.as_str());
        let new = profile.map_or("Ideal", |p| p.name.as_str());
        self.bench.scope = profile;
        self.log(
            Level::Info,
            Source::Meters,
            format!("Scope profile set from {old} to {new}"),
            sim,
        );
    }

    fn apply_psu_profile(&mut self, profile: Option<&'static of_instruments::profile::PsuProfile>, sim: Option<f64>) {
        if self.bench.psu == profile {
            return;
        }
        let old = self.bench.psu.map_or("Ideal", |p| p.name.as_str());
        let new = profile.map_or("Ideal", |p| p.name.as_str());
        self.bench.psu = profile;
        self.log(
            Level::Info,
            Source::Psu,
            format!("PSU profile set from {old} to {new}"),
            sim,
        );
    }

    fn apply_show_startup(&mut self, show: bool, sim: Option<f64>) {
        if self.show_startup_animation == show {
            return;
        }
        self.show_startup_animation = show;
        let text = if show {
            "Startup animation on"
        } else {
            "Startup animation off"
        };
        self.log(Level::Info, Source::Ui, text, sim);
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn apply_scope_time_div(&mut self, new: f64, sim: Option<f64>) {
        let new = trace::snap_time_div(new);
        if (new - self.time_div).abs() < 1e-15 {
            return;
        }
        let old = trace::format_time_div(self.time_div);
        apply_time_div(&self.session, &mut self.time_div, new);
        self.log(
            Level::Info,
            Source::Meters,
            format!(
                "Scope time/div set from {old} to {}",
                trace::format_time_div(self.time_div)
            ),
            sim,
        );
    }

    #[cfg_attr(not(test), allow(dead_code))]
    fn apply_scope_hold(&mut self, hold: bool, sim: Option<f64>) {
        if self.scope_hold == hold {
            return;
        }
        self.scope_hold = hold;
        let text = if hold { "Scope hold on" } else { "Scope hold off" };
        self.log(Level::Info, Source::Meters, text, sim);
    }

    fn apply_meter_arm(&mut self, arm: Option<MeterKind>, sim: Option<f64>) {
        if self.arm == arm {
            return;
        }
        let old = self.arm;
        self.arm = arm;
        self.pending_a = None;
        self.meter_message = None;
        self.choosing = None;
        if let Some(kind) = arm {
            self.log(Level::Info, Source::Meters, format!("{} armed", kind.label()), sim);
        } else if let Some(kind) = old {
            self.log(Level::Info, Source::Meters, format!("{} disarmed", kind.label()), sim);
        }
    }

    /// End of a frame: take a snapshot when one is due or a warning or error
    /// was logged, link this frame's entries to it, and pin the view to the
    /// console's selected entry (or go back to live).
    fn time_travel(&mut self, snap: &Snapshot, psu_band: Option<of_instruments::profile::Readback>) {
        let s = self.console.log.settings();
        let budget = budget_bytes(s.snapshot_budget_mb);
        if self.snapshots.budget() != budget {
            self.snapshots.set_budget(budget);
        }
        // A warning or error is snapshotted when first logged (a repeat folds
        // into the same entry, which keeps its first snapshot), but only once
        // the live snapshot has the settings that were sent — otherwise a
        // Vset warning would pin to the previous voltage.
        let applied = self.snap_matches_settings(snap);
        let urgent = applied
            && self
                .pending_links
                .iter()
                .any(|(id, l)| *l >= Level::Warn && self.console.log.get(*id).is_some_and(|e| e.snapshot.is_none()));
        let interval = f64::from(s.snapshot_interval_ms) / 1e3;
        if snap.kind == self.kind && !snap.booting && (urgent || self.snapshots.due(self.now, interval)) {
            let frame = Arc::new(ViewFrame::capture(snap, psu_band, &mut self.traces));
            self.snapshots.push(self.now, snap.time, frame);
        }
        if let Some(latest) = self.snapshots.latest().map(|l| l.id) {
            self.pending_links.retain(|(id, _)| {
                if !applied && self.console.log.get(*id).is_some_and(|e| e.snapshot.is_none()) {
                    return true;
                }
                self.console.log.link(*id, latest);
                false
            });
        }
        let selected = self.console.selected();
        match snapshots::resolve(&self.console.log, &self.snapshots, selected) {
            Ok(Some(pin)) => {
                if self.pin.as_ref().is_none_or(|(p, _, _)| *p != pin)
                    && let Some(s) = self.snapshots.get(pin.snap)
                {
                    self.pin = Some((pin, s.sim, s.value.clone()));
                }
            }
            Ok(None) => self.pin = None,
            Err(e) => {
                // Keep a pin the user is already looking at even if the ring
                // has since dropped that snapshot; only a fresh selection
                // (or Live / Esc) should leave it.
                let holding = self.pin.as_ref().is_some_and(|(p, _, _)| Some(p.entry) == selected);
                if !holding {
                    self.pin = None;
                    if selected != self.last_selected {
                        self.console.notice(e);
                    }
                }
            }
        }
        self.last_selected = selected;
    }

    /// True when this frame's snapshot already has the settings the UI sent
    /// (so a warning about a new set point can be linked to those readings).
    fn snap_matches_settings(&self, snap: &Snapshot) -> bool {
        snap.kind == self.kind
            && !snap.booting
            && snap.supply == self.supply.sanitized()
            && (snap.pot - self.pot).abs() < 1e-12
            && (snap.speed - self.speed).abs() < 1e-12
    }

    /// The demo that was just loaded, and its circuit file if it fails to parse.
    fn log_loaded(&mut self) {
        let path = crate::session_sim::demo_file(self.kind).path;
        self.log(
            Level::Info,
            Source::Ui,
            format!("Loaded {} ({path})", self.kind.title()),
            None,
        );
        if let Err(e) = crate::session_sim::parsed(self.kind) {
            self.log(Level::Error, Source::Parts, format!("{path}: {e}"), None);
        }
    }

    /// Play or pause the simulation: the main Play/Pause and the console's
    /// Pause sim / Resume sim both come here, and both read the state from
    /// the same snapshot, so they stay in sync.
    fn toggle_play(&mut self, snap: &Snapshot) {
        self.session.send(Command::SetPlaying(!snap.playing));
        let text = if snap.playing { "Paused" } else { "Playing" };
        self.log(Level::Info, Source::Ui, text, Some(snap.time));
    }

    /// Save the console's settings without touching the other preferences.
    fn save_console_prefs(&mut self) {
        let mut prefs = crate::prefs::load();
        prefs.console = crate::prefs::ConsolePrefs::from_settings(self.console.log.settings(), self.console.width());
        if let Err(err) = crate::prefs::save(&prefs) {
            self.log(
                Level::Error,
                Source::Ui,
                format!("Could not save preferences: {err}"),
                None,
            );
        }
    }

    /// The header's "Current flow" box: saved, and logged on a change.
    fn current_flow_toggle(&mut self, ui: &mut Ui, sim: f64) {
        let mut on = self.show_current_flow;
        let r = ui.checkbox(&mut on, "Current flow").on_hover_text(
            "Tint each wire by its voltage and move dots along it with the conventional current; hover a wire for V and I",
        );
        if !r.changed() {
            return;
        }
        self.show_current_flow = on;
        let text = if on {
            "Current flow view on"
        } else {
            "Current flow view off"
        };
        self.log(Level::Info, Source::Ui, text, Some(sim));
        let mut prefs = crate::prefs::load();
        prefs.show_current_flow = on;
        if let Err(err) = crate::prefs::save(&prefs) {
            self.log(
                Level::Error,
                Source::Ui,
                format!("Could not save preferences: {err}"),
                None,
            );
        }
    }

    fn reset_monitor(&mut self) {
        self.monitor.clear();
        self.monitor.set_delivery(Delivery::Attached);
        self.uart_cursor = 0;
        self.uart_line.clear();
        self.serial_panel = SerialMonitorPanel::default();
    }

    fn restart(&mut self) {
        self.reset_monitor();
        self.session.send(Command::Reset);
    }

    fn select(&mut self, kind: DemoKind) {
        if kind == self.kind {
            return;
        }
        self.kind = kind;
        self.rail = crate::session_sim::rail_parts(kind);
        self.status.clear();
        // Snapshots belong to one circuit.
        self.snapshots.clear();
        self.traces.clear();
        self.pin = None;
        self.console.reset_for_circuit();
        self.log_loaded();
        self.fits_stale = true;
        if !kind.has_pot() {
            self.pot = 0.5;
        }
        self.button = false;
        self.arm = None;
        self.pending_a = None;
        self.meters.clear();
        self.choosing = None;
        self.meter_message = None;
        self.sync_meters();
        self.reset_monitor();
        self.session.send(Command::SetKind(kind));
    }

    fn sync_serial(&mut self, snap: &Snapshot) {
        let pending = self.monitor.drain_tx_queue();
        if !pending.is_empty() {
            self.session.send(Command::PushUart(pending));
        }
        self.monitor.set_baud(snap.uart_baud);
        while self.uart_cursor < snap.uart.len() {
            let b = snap.uart[self.uart_cursor];
            self.monitor.push_rx(b.at, &[b.byte]);
            self.uart_cursor += 1;
            // Whole lines go to the log (a runaway line is cut at 256 bytes).
            if b.byte == b'\n' || self.uart_line.len() >= 256 {
                let line = String::from_utf8_lossy(&self.uart_line).trim_end().to_owned();
                self.uart_line.clear();
                if !line.is_empty() {
                    self.log(Level::Info, Source::Firmware, line, Some(b.at.as_secs_f64()));
                }
            }
            if b.byte != b'\n' && b.byte != b'\r' {
                self.uart_line.push(b.byte);
            }
        }
    }

    /// Tell the worker which meters to sample.
    fn sync_meters(&self) {
        let meters = self.meters.iter().map(|m| (m.id, m.meter.clone())).collect();
        self.session.send(Command::SetMeters(meters));
    }

    fn place(&mut self, kind: MeterKind, a: ProbeRef, b: ProbeRef, meter: Multimeter) {
        self.next_meter = self.next_meter.saturating_add(1);
        self.meters.push(PlacedMeter {
            id: self.next_meter,
            kind,
            a,
            b,
            meter,
        });
        self.arm = None;
        self.choosing = None;
        self.meter_message = None;
        self.sync_meters();
        if let Some(m) = self.meters.last() {
            let through = m.meter.part.as_deref().map(|p| format!(" via {p}")).unwrap_or_default();
            let text = format!("Placed {} {} to {}{through}", m.kind.label(), m.a.label, m.b.label);
            self.log(Level::Info, Source::Meters, text, None);
        }
    }

    fn on_probe(&mut self, probe: ProbeRef, layout: &[PartPins]) {
        let Some(kind) = self.arm else {
            return;
        };
        match self.pending_a.take() {
            None => {
                self.pending_a = Some(probe);
                self.choosing = None;
                self.meter_message = None;
            }
            Some(a) => match kind {
                MeterKind::Volt => {
                    let meter = Multimeter::voltmeter(&a.node, &probe.node);
                    self.place(kind, a, probe, meter);
                }
                MeterKind::Amp => match candidates(layout, &a.node, &probe.node) {
                    Err(e) => {
                        self.log(Level::Warn, Source::Meters, e.message().to_owned(), None);
                        self.meter_message = Some(e.message().to_owned());
                    }
                    Ok(mut c) if c.len() == 1 => {
                        let meter = Multimeter::ammeter(&c.remove(0));
                        self.place(kind, a, probe, meter);
                    }
                    Ok(c) => {
                        self.choosing = Some((a, probe, c));
                        self.meter_message = None;
                    }
                },
            },
        }
    }
    /// Ideal or a real-world profile for the meters, the scope and the PSU readout.
    fn profile_bar(&mut self, ui: &mut Ui, sim: Option<f64>) {
        let mut meter = self.bench.meter;
        let mut scope = self.bench.scope;
        let mut psu = self.bench.psu;
        ui.horizontal(|ui| {
            ui.label(RichText::new("Profiles").strong());
            profile_combo(ui, "profile_meter", "meters", &mut meter, profile::multimeters(), |p| {
                &p.name
            });
            profile_combo(ui, "profile_scope", "scope", &mut scope, profile::scopes(), |p| &p.name);
            profile_combo(ui, "profile_psu", "PSU", &mut psu, profile::supplies(), |p| &p.name);
        });
        if meter != self.bench.meter {
            self.apply_meter_profile(meter, sim);
        }
        if scope != self.bench.scope {
            self.apply_scope_profile(scope, sim);
        }
        if psu != self.bench.psu {
            self.apply_psu_profile(psu, sim);
        }
        if let Some(note) = self.bench.scope_note(scope_scale(self.kind).2, "mA") {
            ui.weak(note);
        }
    }

    fn meter_bar(&mut self, ui: &mut Ui, snap: &Snapshot, sim: Option<f64>) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Meters").strong());
            let volt = self.arm == Some(MeterKind::Volt);
            if ui.selectable_label(volt, "Voltmeter").clicked() {
                self.apply_meter_arm(if volt { None } else { Some(MeterKind::Volt) }, sim);
            }
            let amp = self.arm == Some(MeterKind::Amp);
            if ui.selectable_label(amp, "Ammeter").clicked() {
                self.apply_meter_arm(if amp { None } else { Some(MeterKind::Amp) }, sim);
            }
            if self.arm.is_some() && self.choosing.is_none() {
                let step = if self.pending_a.is_none() {
                    "click point A, then point B"
                } else {
                    "click point B"
                };
                ui.weak(step);
            }
        });
        // Several parts join the two points: pick the one the ammeter goes through.
        let mut picked = None;
        let mut cancel = false;
        if let Some((a, b, cands)) = &self.choosing {
            ui.horizontal(|ui| {
                ui.weak(format!("{} to {}: through", a.label, b.label));
                for (i, c) in cands.iter().enumerate() {
                    if ui.selectable_label(false, c.refdes.as_str()).clicked() {
                        picked = Some(i);
                    }
                }
                if ui.small_button("Cancel").clicked() {
                    cancel = true;
                }
            });
        }
        if let Some(i) = picked
            && let Some((a, b, cands)) = self.choosing.take()
        {
            let meter = Multimeter::ammeter(&cands[i]);
            self.place(MeterKind::Amp, a, b, meter);
        } else if cancel {
            self.apply_meter_arm(None, sim);
        }
        if let Some(msg) = &self.meter_message {
            ui.colored_label(LED_RED, msg);
        }
        let mut remove = None;
        for meter in &self.meters {
            ui.horizontal(|ui| {
                let reading = reading_text(&snap.meter_readings, meter.id, &self.bench);
                let through = meter
                    .meter
                    .part
                    .as_deref()
                    .map(|p| format!(" via {p}"))
                    .unwrap_or_default();
                ui.monospace(format!(
                    "{}  {} to {}{through}  {reading}",
                    meter.kind.label(),
                    meter.a.label,
                    meter.b.label
                ));
                if ui.small_button("Remove").clicked() {
                    remove = Some(meter.id);
                }
            });
        }
        if let Some(id) = remove {
            if let Some(m) = self.meters.iter().find(|m| m.id == id) {
                let text = format!("Removed {} {} to {}", m.kind.label(), m.a.label, m.b.label);
                self.log(Level::Info, Source::Meters, text, None);
            }
            self.meters.retain(|m| m.id != id);
            self.sync_meters();
        }
    }

    /// Draw the demo. The kernel runs on the worker thread.
    pub fn ui(&mut self, ui: &mut Ui) {
        self.now = ui.input(|i| i.time);
        let mut snap = self.session.snapshot();
        // Real-world profiles: the scope's 8-bit trace and the PSU's readback.
        self.bench.scope_trace(&mut snap.led_trace, scope_scale(self.kind).2);
        let psu_band = self.bench.supply(&mut snap.supply_status);
        // Time travel: the circuit view (schematic, meters, PSU, scope, clock,
        // serial, logic, pot and supply readouts, status) draws the pinned
        // snapshot when a log entry is selected. Play, Reset and Speed stay
        // live: they control the simulation running underneath.
        let pinned = self.pin.as_ref().map(|(p, t, f)| (*p, *t, Arc::clone(f)));
        let pinned_view = pinned.as_ref().map(|(_, _, f)| f.display_snap());
        let (view_snap, view_band) = match (&pinned, &pinned_view) {
            (Some((_, _, f)), Some(s)) => (s, f.psu_band),
            _ => (&snap, psu_band),
        };
        if snap.generation != self.generation {
            self.generation = snap.generation;
            self.reset_monitor();
        }
        if snap.kind == self.kind && !snap.booting {
            // Keep local widgets in sync after a Reset/rebuild.
            self.supply = snap.supply;
            self.bounce = snap.bounce;
        }
        self.sync_serial(&snap);
        if snap.kind == self.kind {
            // Engine state changes, once each.
            if snap.booting != self.was_booting {
                self.was_booting = snap.booting;
                let text = if snap.booting {
                    "Booting the ESP32-C3 from the fetched ROM and bootloader"
                } else {
                    "Boot finished"
                };
                self.log(Level::Info, Source::Engine, text, Some(snap.time));
            }
            if snap.lagging == self.was_lagging {
                self.lag_changed_at = None;
            } else if self.now - *self.lag_changed_at.get_or_insert(self.now) >= LAG_LOG_HOLD_S {
                self.lag_changed_at = None;
                self.was_lagging = snap.lagging;
                let text = if snap.lagging {
                    format!(
                        "Running behind real time ({}); catching up",
                        trace::format_multiplier(snap.rt_factor)
                    )
                } else {
                    "Back at the requested speed".to_owned()
                };
                self.log(Level::Debug, Source::Engine, text, Some(snap.time));
            }
        }

        // One page scroll per demo, so a switch starts at the top.
        egui::ScrollArea::vertical()
            .id_salt(("demo-page", self.kind.label()))
            .show(ui, |ui| {
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.heading(RichText::new(self.kind.title()).size(30.0).strong());
                    ui.add_space(12.0);
                    let mut kind = self.kind;
                    ComboBox::from_id_salt("demo_kind")
                        .selected_text(kind.label())
                        .show_ui(ui, |ui| {
                            for k in crate::kind::PICKER {
                                ui.selectable_value(&mut kind, k, k.label());
                            }
                        });
                    if kind != self.kind {
                        self.select(kind);
                    }
                    // A new demo measures its schematic afresh (nothing cached
                    // from the one before), this frame.
                    if std::mem::take(&mut self.fits_stale) {
                        crate::schematic::reset_fits(ui.ctx());
                    }
                    ui.add_space(12.0);
                    let mut show = self.show_startup_animation;
                    if ui.checkbox(&mut show, "Show startup animation").changed() {
                        self.apply_show_startup(show, Some(snap.time));
                        let mut prefs = crate::prefs::load();
                        prefs.show_startup_animation = self.show_startup_animation;
                        if let Err(err) = crate::prefs::save(&prefs) {
                            eprintln!("Ohmforge preferences: {err}");
                            self.log(
                                Level::Error,
                                Source::Ui,
                                format!("Could not save preferences: {err}"),
                                None,
                            );
                        }
                    }
                    ui.add_space(12.0);
                    self.current_flow_toggle(ui, snap.time);
                });
                ui.add_space(4.0);
                ui.weak(self.kind.hint());
                ui.add_space(12.0);

                ui.horizontal(|ui| {
                    let action = if snap.booting {
                        "Booting"
                    } else if snap.playing {
                        "Pause"
                    } else {
                        "Play"
                    };
                    let play = egui::Button::new(RichText::new(action).strong().color(Color32::from_rgb(12, 35, 31)))
                        .fill(TEAL)
                        .min_size(vec2(86.0, 32.0));
                    let can_play = snap.error.is_none() && !snap.booting;
                    if ui.add_enabled(can_play, play).clicked() {
                        self.toggle_play(&snap);
                    }
                    if ui.add(egui::Button::new("Reset").min_size(vec2(64.0, 32.0))).clicked() {
                        self.restart();
                        self.log(Level::Info, Source::Ui, "Reset", Some(snap.time));
                    }
                    ui.monospace(format!("{:.3} ms", view_snap.time * 1e3));
                    ui.weak(format!("{} requested", trace::format_multiplier(snap.speed)));
                    let rt = format!("{} realtime", trace::format_multiplier(snap.rt_factor));
                    if snap.lagging {
                        ui.colored_label(LED_RED, format!("{rt} (catching up)"));
                    } else {
                        ui.weak(rt);
                    }
                });

                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let mut speed = self.speed;
                    let slider = Slider::new(&mut speed, live::MIN_SPEED..=live::MAX_SPEED)
                        .logarithmic(true)
                        .text("Speed")
                        .custom_formatter(|n, _| trace::format_multiplier(n));
                    let resp = ui.add(slider);
                    if resp.changed() {
                        self.apply_speed(speed, false, Some(snap.time));
                    }
                    if control_committed(&resp) {
                        self.apply_speed(self.speed, true, Some(snap.time));
                    }
                });

                if self.kind.has_pot() {
                    ui.add_space(8.0);
                    let viewing = pinned.is_some();
                    let mut pot = if viewing { view_snap.pot } else { self.pot };
                    let slider = Slider::new(&mut pot, 0.0..=1.0)
                        .text("Potentiometer")
                        .custom_formatter(|n, _| format!("{:.0}%", n * 100.0))
                        .custom_parser(|s| s.trim().trim_end_matches('%').parse::<f64>().ok().map(|v| v / 100.0));
                    let resp = ui.add_enabled(!viewing, slider);
                    if !viewing {
                        if resp.changed() {
                            self.apply_pot(pot, false, Some(snap.time));
                        }
                        if control_committed(&resp) {
                            self.apply_pot(self.pot, true, Some(snap.time));
                        }
                    }
                }

                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let viewing = pinned.is_some();
                    let shown_supply = if viewing { view_snap.supply } else { self.supply };
                    let mut on = shown_supply.on;
                    if ui
                        .add_enabled(!viewing, egui::Checkbox::new(&mut on, "Supply on"))
                        .changed()
                    {
                        self.apply_supply_on(on, Some(snap.time));
                    }
                    let mut v = shown_supply.volts;
                    let resp = ui.add_enabled(
                        !viewing,
                        Slider::new(&mut v, 0.0..=5.0).text("Vset").suffix(" V").min_decimals(2),
                    );
                    if !viewing {
                        if resp.changed() {
                            self.apply_supply_volts(v, false, Some(snap.time));
                        }
                        if control_committed(&resp) {
                            self.apply_supply_volts(self.supply.volts, true, Some(snap.time));
                        }
                    }
                    #[cfg(test)]
                    if let Some(s) = self.test_supply.take() {
                        self.supply = s;
                        self.session.send(Command::SetSupply(s));
                        self.apply_supply_volts(s.volts, true, Some(snap.time));
                    }
                    let mut rs = shown_supply.series_r;
                    let resp = ui.add_enabled(
                        !viewing,
                        Slider::new(&mut rs, 0.01..=10.0)
                            .logarithmic(true)
                            .text("Rs")
                            .suffix(" Ω"),
                    );
                    if !viewing {
                        if resp.changed() {
                            self.apply_supply_rs(rs, false, Some(snap.time));
                        }
                        if control_committed(&resp) {
                            self.apply_supply_rs(self.supply.series_r, true, Some(snap.time));
                        }
                    }
                    let mut lim = shown_supply.current_limit * 1e3;
                    let resp = ui.add_enabled(
                        !viewing,
                        Slider::new(&mut lim, 0.1..=1000.0)
                            .logarithmic(true)
                            .text("Ilim")
                            .suffix(" mA"),
                    );
                    if !viewing {
                        if resp.changed() {
                            self.apply_supply_ilimit(lim / 1e3, false, Some(snap.time));
                        }
                        if control_committed(&resp) {
                            self.apply_supply_ilimit(self.supply.current_limit, true, Some(snap.time));
                        }
                    }
                });

                let shown_psu = view_snap.supply_status;
                ui.horizontal(|ui| {
                    let band = view_band
                        .map(|b| format!("  (\u{b1} {:.3} V, \u{b1} {:.1} mA)", b.volts_band, b.amps_band * 1e3))
                        .unwrap_or_default();
                    ui.monospace(format!(
                        "PSU  {:.2} V  {:.2} mA  {}{band}",
                        shown_psu.volts,
                        shown_psu.display_amps() * 1e3,
                        supply::mode_label(shown_psu.mode)
                    ));
                });
                // Warnings and errors from the loaded circuit, in a strip of fixed
                // height (latched, so nothing pops in and out per frame).
                let mut current = Vec::new();
                if let Some(warn) = supply::rating_warning(&snap.supply_status, &self.supply, &self.rail) {
                    current.push(Message::warning(Source::Psu, warn));
                }
                // `booting` is the worker's placeholder while it builds the first sim, not an error.
                if let Some(error) = snap.error.as_ref().filter(|e| !snap.booting && e.as_str() != "booting") {
                    current.push(Message::error(
                        Source::Engine,
                        format!("Simulation paused: {error}. Change a setting or press Reset to rebuild."),
                    ));
                }
                // Only the selected demo's own snapshots speak: the first ones
                // after a switch still carry the previous demo's supply.
                if snap.kind == self.kind && !snap.booting {
                    let changes = self.status.update(self.now, &current);
                    for m in changes.appeared {
                        let level = match m.level {
                            crate::status::Level::Error => Level::Error,
                            crate::status::Level::Warning => Level::Warn,
                        };
                        self.log(level, m.source, m.text, Some(snap.time));
                    }
                    for m in changes.cleared {
                        self.log(Level::Debug, m.source, format!("Cleared: {}", m.text), Some(snap.time));
                    }
                }
                ui.add_space(4.0);
                // The strip follows the pinned snapshot, so a later live warning
                // does not contradict the frozen PSU and schematic.
                if pinned.is_some() {
                    let mut shown = Vec::new();
                    if let Some(warn) = supply::rating_warning(&view_snap.supply_status, &view_snap.supply, &self.rail)
                    {
                        shown.push(Message::warning(Source::Psu, warn));
                    }
                    if let Some(error) = view_snap
                        .error
                        .as_ref()
                        .filter(|e| !view_snap.booting && e.as_str() != "booting")
                    {
                        shown.push(Message::error(
                            Source::Engine,
                            format!("Simulation paused: {error}. Change a setting or press Reset to rebuild."),
                        ));
                    }
                    let mut strip = StatusLog::default();
                    strip.update(0.0, &shown);
                    if crate::status::strip(ui, &strip) {
                        self.console.open();
                    }
                } else if crate::status::strip(ui, &self.status) {
                    self.console.open();
                }

                if self.kind.has_button() {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        let viewing = pinned.is_some();
                        let shown = if viewing { view_snap.bounce } else { self.bounce };
                        let mut on = shown.enabled;
                        let sw = self.switch_ref();
                        if ui
                            .add_enabled(!viewing, egui::Checkbox::new(&mut on, format!("{sw} bounce")))
                            .changed()
                        {
                            self.bounce.enabled = on;
                            self.session.send(Command::SetBounce(self.bounce));
                            let text = if on {
                                format!("{sw} bounce on")
                            } else {
                                format!("{sw} bounce off")
                            };
                            self.log(Level::Info, Source::Ui, text, Some(snap.time));
                        }
                        let mut seed = shown.seed;
                        let resp = ui.add_enabled(!viewing, egui::DragValue::new(&mut seed).prefix("seed ").speed(1.0));
                        if !viewing {
                            if resp.changed() {
                                self.bounce.seed = seed;
                                self.session.send(Command::SetBounce(self.bounce));
                            }
                            if control_committed(&resp) {
                                self.log(
                                    Level::Info,
                                    Source::Ui,
                                    format!("{sw} bounce seed set to {}", self.bounce.seed),
                                    Some(snap.time),
                                );
                            }
                        }
                        if self.kind.has_mcu() {
                            ui.weak("seed 0 is the firmware bounce test train");
                        }
                    });
                }

                ui.add_space(8.0);
                self.profile_bar(ui, Some(snap.time));
                self.meter_bar(ui, view_snap, Some(snap.time));

                ui.add_space(8.0);
                readouts(ui, view_snap);

                ui.add_space(14.0);
                if view_snap.booting {
                    ui.label("Booting the ESP32-C3 from the fetched ROM and bootloader…");
                }
                // The panels draw whether or not the simulation runs: an error
                // pauses it and shows in the status strip; the instruments keep
                // the last good readings.
                {
                    let prev_div = self.time_div;
                    let prev_hold = self.scope_hold;
                    let hit = {
                        // The wires draw the same snapshot as the rest of the view.
                        let wires = self
                            .show_current_flow
                            .then(|| crate::wire_flow::Overlay::new(self.kind, view_snap, pinned.is_some()))
                            .flatten();
                        let view = MeterView {
                            arm: self.arm,
                            pending_a: self.pending_a.as_ref().map(|p| p.id.as_str()),
                            meters: &self.meters,
                            readings: &view_snap.meter_readings,
                            bench: self.bench,
                            wires: wires.as_ref(),
                        };
                        // While pinned, don't feed or update the live Hold
                        // buffer: the plot must stay on the snapshot.
                        let mut frozen_hold = None;
                        let held = if pinned.is_some() {
                            &mut frozen_hold
                        } else {
                            &mut self.held_scope
                        };
                        instruments(
                            ui,
                            view_snap,
                            self.kind,
                            &view,
                            &mut self.time_div,
                            &mut self.scope_hold,
                            held,
                            &self.session,
                        )
                    };
                    if (self.time_div - prev_div).abs() > 1e-15 {
                        self.log(
                            Level::Info,
                            Source::Meters,
                            format!(
                                "Scope time/div set from {} to {}",
                                trace::format_time_div(prev_div),
                                trace::format_time_div(self.time_div)
                            ),
                            Some(snap.time),
                        );
                    }
                    if self.scope_hold != prev_hold {
                        let text = if self.scope_hold {
                            "Scope hold on"
                        } else {
                            "Scope hold off"
                        };
                        self.log(Level::Info, Source::Meters, text, Some(snap.time));
                    }
                    if pinned.is_none() && self.kind.has_button() && hit.button != self.button {
                        self.apply_button(hit.button, Some(snap.time));
                    }
                    if let Some(probe) = hit.probe {
                        self.on_probe(probe, &view_snap.layout);
                    }
                    ui.add_space(12.0);
                    if pinned.is_some() {
                        let mut frozen = SerialMonitor::new();
                        frozen.set_delivery(Delivery::Attached);
                        frozen.set_baud(view_snap.uart_baud);
                        for b in &view_snap.uart {
                            frozen.push_rx(b.at, &[b.byte]);
                        }
                        self.serial_panel
                            .show(ui, &mut frozen, "UART0", SimTime::from_secs_f64(view_snap.time));
                        crate::digital_ui::show(ui, &view_snap.consoles, &view_snap.logic, view_snap.time);
                    } else {
                        let now = SimTime::from_secs_f64(snap.time);
                        self.serial_panel.show(ui, &mut self.monitor, "UART0", now);
                        crate::digital_ui::show(ui, &snap.consoles, &snap.logic, snap.time);
                    }
                }
            });

        // The console draws over the page (nothing underneath moves).
        let sim = crate::console::SimState {
            playing: snap.playing,
            can_play: snap.error.is_none() && !snap.booting,
        };
        let shown = self.console.show(ui.ctx(), sim);
        if shown.toggle_sim && sim.can_play {
            self.toggle_play(&snap);
        }
        if shown.save_prefs {
            self.save_console_prefs();
        }
        if let Some((pin, at, _)) = &pinned {
            let text = self
                .console
                .log
                .get(pin.entry)
                .map(|e| e.text.as_str())
                .unwrap_or_default();
            if crate::time_travel::banner(ui.ctx(), *at, pin.entry.0, text) {
                self.console.clear_selection();
            }
        }
        let was = self.pin.as_ref().map(|(p, _, _)| *p);
        self.time_travel(&snap, psu_band);
        if self.pin.as_ref().map(|(p, _, _)| *p) != was {
            ui.ctx().request_repaint();
        }

        if snap.playing || snap.booting {
            ui.ctx().request_repaint_after(Duration::from_millis(16));
        }
    }
}

/// A slider or drag-value gesture has finished: the pointer was released,
/// the field lost focus (typed values), or a click changed it in one frame.
fn control_committed(resp: &egui::Response) -> bool {
    resp.drag_stopped() || resp.lost_focus() || (resp.changed() && !resp.dragged() && !resp.has_focus())
}

fn brightness(ma: f64) -> f32 {
    (ma / LED_FULL_MA).clamp(0.0, 1.0) as f32
}

fn readouts(ui: &mut Ui, snap: &Snapshot) {
    ui.horizontal_wrapped(|ui| {
        ui.monospace(format!("LED {:.2} mA", snap.led_ma));
        if let Some(v) = snap.wiper_v {
            ui.separator();
            ui.monospace(format!("wiper {v:.2} V"));
        }
        if let Some((mv, duty)) = snap.adc {
            ui.separator();
            ui.monospace(format!("ADC {mv} mV  duty {duty}"));
        }
        if let (Some(d), Some(f)) = (snap.pwm_duty, snap.pwm_freq) {
            ui.separator();
            ui.monospace(format!("PWM {d:.1}%  {f:.0} Hz"));
        }
        if let Some(v) = snap.button_v {
            ui.separator();
            ui.monospace(format!("GPIO9 {v:.2} V"));
        }
    });
}

pub(crate) fn schematic(
    ui: &mut Ui,
    kind: DemoKind,
    current: f64,
    glow: f32,
    pos: Option<f64>,
    snap: &Snapshot,
    meters: &MeterView<'_>,
) -> SchematicHit {
    let board = boards::board(kind, pos);
    match kind {
        DemoKind::Blink => blink::show_schematic(ui, &board, current, glow, snap.supply_status, meters),
        DemoKind::Dimmer | DemoKind::Fade => {
            adc_pwm::show_schematic(ui, &board, current, glow, pos, snap.supply_status, meters)
        }
        DemoKind::ButtonPoll | DemoKind::ButtonIrq => {
            button::show_schematic(ui, &board, current, glow, snap.button, snap.supply_status, meters)
        }
        // The 555 painter draws whatever the file lays out (no fixed ids).
        DemoKind::Ne555Astable | DemoKind::Ne555Monostable | DemoKind::Ne555Pwm | DemoKind::Clock555 => {
            match crate::session_sim::parsed(kind) {
                Ok(file) => {
                    let led = crate::ne555::LedState {
                        duty: snap.pwm_duty,
                        instant_ma: snap.led_instant,
                    };
                    crate::ne555::show(
                        ui,
                        file,
                        &board,
                        current,
                        glow,
                        led,
                        snap.button,
                        snap.supply_status,
                        meters,
                    )
                }
                Err(e) => {
                    ui.label(format!("{}: {e}", kind.label()));
                    SchematicHit::default()
                }
            }
        }
    }
}

/// Widget rectangles from [`scope_header`], used to test that labels do not overlap.
#[derive(Clone, Copy, Debug)]
#[cfg_attr(not(test), allow(dead_code))]
struct ScopeHeaderRects {
    title: Rect,
    wiper: Option<Rect>,
    time_div: Rect,
    hold: Rect,
}

/// Scope caption, optional secondary readout, and time/div controls.
///
/// Controls are allocated from the right first so the title can only use the
/// leftover width (truncated if needed). Extra readouts such as the pot wiper
/// sit on a second row so they cannot collide with `time/div` when the panel
/// is one column of a 980x720 window.
fn scope_header(
    ui: &mut Ui,
    title: &str,
    wiper_v: Option<f64>,
    time_div: &mut f64,
    hold: &mut bool,
) -> ScopeHeaderRects {
    let mut title_rect = Rect::NOTHING;
    let mut time_div_rect = Rect::NOTHING;
    let mut hold_rect = Rect::NOTHING;
    ui.horizontal(|ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let hold_resp = ui
                .selectable_label(*hold, "Hold")
                .on_hover_text("Freeze the scope view for inspection");
            if hold_resp.clicked() {
                *hold = !*hold;
            }
            hold_rect = hold_resp.rect;
            let mut div = *time_div;
            ComboBox::from_id_salt("scope_time_div")
                .selected_text(trace::format_time_div(div))
                .show_ui(ui, |ui| {
                    for &d in TIME_DIVS {
                        ui.selectable_value(&mut div, d, trace::format_time_div(d));
                    }
                });
            *time_div = div;
            time_div_rect = ui.weak("time/div").rect;
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_clip_rect(ui.max_rect());
                title_rect = ui.add(egui::Label::new(RichText::new(title).strong()).truncate()).rect;
            });
        });
    });
    let wiper = wiper_v.map(|v| {
        let mut rect = Rect::NOTHING;
        ui.horizontal(|ui| {
            rect = ui.monospace(format!("wiper {v:.2} V")).rect;
        });
        rect
    });
    ScopeHeaderRects {
        title: title_rect,
        wiper,
        time_div: time_div_rect,
        hold: hold_rect,
    }
}

/// The LED scope's vertical span and mA per division.
fn scope_scale(kind: DemoKind) -> (f64, f64, f64) {
    if matches!(kind, DemoKind::Blink) {
        (-4.0, 8.0, 2.0)
    } else {
        (0.0, 6.0, 1.0)
    }
}

/// A profile chooser: "Ideal" or one of `options`.
fn profile_combo<T: PartialEq + 'static>(
    ui: &mut Ui,
    salt: &str,
    label: &str,
    value: &mut Option<&'static T>,
    options: impl Iterator<Item = &'static T>,
    name: impl Fn(&'static T) -> &'static str,
) {
    ui.weak(label);
    let current = value.map_or("Ideal", &name);
    ComboBox::from_id_salt(salt).selected_text(current).show_ui(ui, |ui| {
        ui.selectable_value(value, None, "Ideal");
        for p in options {
            ui.selectable_value(value, Some(p), name(p));
        }
    });
}

fn apply_time_div(session: &LiveSession, time_div: &mut f64, new: f64) {
    let new = trace::snap_time_div(new);
    if (new - *time_div).abs() < 1e-15 {
        return;
    }
    *time_div = new;
    session.send(Command::SetScopeWindow(trace::visible_window(new)));
}

/// Visible plot range ending at `time` (or starting at 0 if the span would go negative).
fn scope_window(time: f64, time_div: f64) -> (f64, f64) {
    let window = trace::visible_window(time_div);
    let start = (time - window).max(0.0);
    (start, start + window)
}

/// X-axis tick labels the scope paints for that window (5 divisions).
#[cfg(test)]
fn scope_axis_labels(time: f64, time_div: f64) -> Vec<String> {
    let (start, end) = scope_window(time, time_div);
    let span = (end - start).max(1e-12);
    (0..=5)
        .map(|i| {
            let t = start + span * f64::from(i) / 5.0;
            trace::format_axis_time(t, span).0
        })
        .collect()
}

fn instruments(
    ui: &mut Ui,
    snap: &Snapshot,
    kind: DemoKind,
    meters: &MeterView<'_>,
    time_div: &mut f64,
    scope_hold: &mut bool,
    held_scope: &mut Option<HeldScope>,
    session: &LiveSession,
) -> SchematicHit {
    let current = snap.led_ma;
    let glow = brightness(current);
    let pos = kind.has_pot().then_some(snap.pot);
    let mut hit = SchematicHit {
        button: snap.button,
        probe: None,
    };
    if ui.available_width() >= 820.0 {
        ui.columns(2, |columns| {
            hit = schematic(&mut columns[0], kind, current, glow, pos, snap, meters);
            scope_panel(&mut columns[1], snap, kind, time_div, scope_hold, held_scope, session);
        });
    } else {
        hit = schematic(ui, kind, current, glow, pos, snap, meters);
        ui.add_space(12.0);
        scope_panel(ui, snap, kind, time_div, scope_hold, held_scope, session);
    }
    hit
}

fn scope_panel(
    ui: &mut Ui,
    snap: &Snapshot,
    kind: DemoKind,
    time_div: &mut f64,
    scope_hold: &mut bool,
    held_scope: &mut Option<HeldScope>,
    session: &LiveSession,
) {
    if kind.file_bench() {
        file_instruments_panel(ui, snap, time_div, session);
        return;
    }
    panel().show(ui, |ui| {
        let title = if matches!(kind, DemoKind::Dimmer | DemoKind::Fade) {
            "LED current (averaged)"
        } else {
            "LED current"
        };
        let mut hold = *scope_hold;
        let mut div = *time_div;
        scope_header(ui, title, snap.wiper_v, &mut div, &mut hold);
        if hold != *scope_hold {
            *scope_hold = hold;
            if hold {
                *held_scope = Some(HeldScope {
                    time: snap.time,
                    trace: snap.led_trace.clone(),
                });
            } else {
                *held_scope = None;
            }
        }
        if (div - *time_div).abs() > 1e-15 {
            apply_time_div(session, time_div, div);
        }

        let held = held_scope.as_ref();
        let time = held.map(|h| h.time).unwrap_or(snap.time);
        let trace_src: &[(f64, f64)] = held.map(|h| h.trace.as_slice()).unwrap_or(snap.led_trace.as_slice());
        let (start, end) = scope_window(time, *time_div);
        let (min_y, max_y, y_step) = scope_scale(kind);
        let zoom = scope(
            ui,
            ScopePlot {
                time,
                start,
                end,
                min_y,
                max_y,
                y_step,
                y_unit: "mA",
                x_caption: "Simulation time",
            },
            trace_src.iter().copied(),
        );
        if zoom != 0 {
            apply_time_div(session, time_div, trace::step_time_div(*time_div, zoom));
        }
    });
}

/// The circuit file's own scopes and multimeters (`[[instrument]]`), for
/// the demos without an ESP32-C3: one plot per scope probe, scaled to its
/// samples, and each meter's reading.
fn file_instruments_panel(ui: &mut Ui, snap: &Snapshot, time_div: &mut f64, session: &LiveSession) {
    panel().show(ui, |ui| {
        let (start, end) = scope_window(snap.time, *time_div);
        for (reference, chans) in &snap.file_scopes {
            for (name, pts) in chans {
                ui.label(RichText::new(format!("{reference} \u{00b7} {name}")).strong());
                let (lo, hi) = pts
                    .iter()
                    .filter(|(t, _)| *t >= start)
                    .fold((0.0f64, 1.0f64), |(a, b), &(_, v)| (a.min(v), b.max(v)));
                let max_y = hi.ceil().max(1.0);
                let zoom = scope(
                    ui,
                    ScopePlot {
                        time: snap.time,
                        start,
                        end,
                        min_y: lo.floor().min(0.0),
                        max_y,
                        y_step: if max_y > 4.0 { 1.0 } else { 0.5 },
                        y_unit: "V",
                        x_caption: "Simulation time",
                    },
                    pts.iter().copied(),
                );
                if zoom != 0 {
                    apply_time_div(session, time_div, trace::step_time_div(*time_div, zoom));
                }
            }
        }
        for (reference, probe, text) in &snap.file_meters {
            ui.monospace(format!("{reference} \u{00b7} {probe}: {text}"));
        }
    });
}

struct ScopePlot {
    time: f64,
    start: f64,
    end: f64,
    min_y: f64,
    max_y: f64,
    y_step: f64,
    y_unit: &'static str,
    x_caption: &'static str,
}

fn scope(ui: &mut Ui, cfg: ScopePlot, trace: impl Iterator<Item = (f64, f64)>) -> i32 {
    let ScopePlot {
        time,
        start,
        end,
        min_y,
        max_y,
        y_step,
        y_unit,
        x_caption,
    } = cfg;
    let (response, painter) = ui.allocate_painter(vec2(ui.available_width(), 242.0), Sense::hover());
    let plot = Rect::from_min_max(
        response.rect.min + vec2(45.0, 12.0),
        response.rect.max - vec2(12.0, 42.0),
    );
    let span = (end - start).max(1e-12);
    let x = |seconds: f64| plot.left() + plot.width() * ((seconds - start) / span) as f32;
    let y = |val: f64| plot.bottom() - plot.height() * ((val - min_y) / (max_y - min_y)) as f32;
    let grid = Stroke::new(1.0, ui.visuals().widgets.noninteractive.bg_stroke.color);
    let muted = ui.visuals().weak_text_color();
    let font = FontId::monospace(12.0);

    let mut tick = min_y;
    while tick <= max_y + 1e-9 {
        let y = y(tick);
        painter.hline(plot.x_range(), y, grid);
        painter.text(
            pos2(plot.left() - 8.0, y),
            Align2::RIGHT_CENTER,
            format!("{tick:.0} {y_unit}"),
            font.clone(),
            muted,
        );
        tick += y_step;
    }
    let x_ticks = 5;
    let mut axis_unit = "ms";
    for i in 0..=x_ticks {
        let t = start + span * f64::from(i) / f64::from(x_ticks);
        let x = x(t);
        let (label, unit) = trace::format_axis_time(t, span);
        axis_unit = unit;
        painter.vline(x, plot.y_range(), grid);
        painter.text(
            pos2(x, plot.bottom() + 10.0),
            Align2::CENTER_TOP,
            label,
            font.clone(),
            muted,
        );
    }
    painter.text(
        pos2(plot.center().x, response.rect.bottom()),
        Align2::CENTER_BOTTOM,
        format!("{x_caption} ({axis_unit})"),
        font,
        muted,
    );

    let points: Vec<Pos2> = trace
        .filter(|(t, _)| *t >= start - 1e-12 && *t <= end + 1e-12)
        .map(|(t, val)| pos2(x(t), y(val)))
        .collect();
    if let Some(&last) = points.last() {
        let scope = painter.with_clip_rect(plot.expand(2.0));
        if time >= start && time <= end {
            scope.vline(x(time), plot.y_range(), Stroke::new(1.0, muted));
        }
        if points.len() > 1 {
            scope.add(Shape::line(points, Stroke::new(2.0, TEAL)));
        }
        scope.circle_filled(last, 3.0, TEAL);
    }

    let mut zoom = 0;
    if response.hovered() {
        ui.input(|i| {
            for ev in &i.events {
                if let Event::MouseWheel { delta, .. } = ev {
                    if delta.y > 0.0 {
                        zoom = -1;
                    } else if delta.y < 0.0 {
                        zoom = 1;
                    }
                }
            }
        });
        // Stop the page ScrollArea from moving while zooming the plot.
        ui.input_mut(|i| {
            i.smooth_scroll_delta.y = 0.0;
        });
    }
    zoom
}

#[cfg(test)]
mod render_tests {
    use super::*;
    use egui::Context;

    /// The console's Pause sim and the main Play/Pause share one path: it
    /// flips the worker's play state (seen in the next snapshots, which both
    /// buttons read) and logs Paused / Playing.
    #[test]
    fn toggling_play_pauses_and_resumes_the_simulation_and_logs_it() {
        let mut app = OhmforgeDemo::new();
        let wait = |app: &OhmforgeDemo, want: &dyn Fn(&Snapshot) -> bool| {
            let t0 = std::time::Instant::now();
            loop {
                let s = app.session.snapshot();
                if want(&s) {
                    return s;
                }
                assert!(
                    t0.elapsed().as_secs() < 20,
                    "timed out: kind {:?} booting {} playing {} error {:?}",
                    s.kind,
                    s.booting,
                    s.playing,
                    s.error
                );
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        let s = wait(&app, &|s| s.kind == DemoKind::Blink && !s.booting && s.playing);
        app.toggle_play(&s);
        let s = wait(&app, &|s| !s.playing);
        assert_eq!(
            app.console.log.entries().last().map(|e| e.text.as_str()),
            Some("Paused")
        );
        app.toggle_play(&s);
        wait(&app, &|s| s.playing);
        assert_eq!(
            app.console.log.entries().last().map(|e| e.text.as_str()),
            Some("Playing")
        );
    }
    /// Every piece of text painted in a frame.
    fn painted_text(shapes: &[egui::epaint::ClippedShape]) -> Vec<String> {
        fn walk(s: &egui::Shape, out: &mut Vec<String>) {
            match s {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let mut out = Vec::new();
        shapes.iter().for_each(|c| walk(&c.shape, &mut out));
        out
    }

    /// Time travel: frames take snapshots every interval and on warnings;
    /// selecting an entry pins the readouts to the snapshot linked to it
    /// while the simulation runs on underneath, and Esc goes back to live.
    #[test]
    fn selecting_an_entry_pins_the_view_to_its_snapshot_and_esc_returns_to_live() {
        let mut app = OhmforgeDemo::new();
        let ctx = Context::default();
        let mut t = 0.0;
        let mut frame = |app: &mut OhmforgeDemo, events: Vec<egui::Event>| {
            t += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(2184.0, 1261.0))),
                time: Some(t),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.ui(ui));
            });
            out.textures_delta.clear();
            painted_text(&out.shapes)
        };
        let started = std::time::Instant::now();
        while app.snapshots.len() < 3 {
            frame(&mut app, Vec::new());
            assert!(started.elapsed().as_secs() < 30, "no snapshots taken");
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(app.snapshots.used() > 0);

        // A warning is snapshotted (and linked) in the frame it is logged.
        let before = app.snapshots.latest().map(|s| s.id);
        app.log(Level::Warn, Source::Ui, "Marker for U1", None);
        let id = app.console.log.entries().last().map(|e| e.id).unwrap();
        frame(&mut app, Vec::new());
        let snap_id = app.console.log.get(id).and_then(|e| e.snapshot).expect("linked");
        assert!(Some(snap_id) > before, "the warning took a fresh snapshot");
        let stored = Arc::clone(&app.snapshots.get(snap_id).expect("kept").value);
        let at = app.snapshots.get(snap_id).unwrap().sim;
        assert!(!stored.snap.circuit.nodes.is_empty(), "node voltages kept for COD-13");
        let shown = stored.display_snap();
        assert!(
            !shown.led_trace.is_empty() || !shown.file_scopes.is_empty(),
            "scope traces are kept and can be materialised"
        );

        app.console.select(id);
        frame(&mut app, Vec::new());
        let (pin, _, frame_pinned) = app.pin.as_ref().expect("pinned");
        assert_eq!((pin.entry, pin.snap), (id, snap_id));
        assert!(Arc::ptr_eq(frame_pinned, &stored));

        // The simulation runs on; the view stays on the snapshot.
        while app.session.snapshot().time <= at + 0.01 {
            frame(&mut app, Vec::new());
            assert!(started.elapsed().as_secs() < 60, "simulation did not run on");
            std::thread::sleep(Duration::from_millis(5));
        }
        let banner = format!("Viewing t = {at:.6} s (entry #{})", id.0);
        // Pump frames until the overlay tessellates: at 1x the sim runs ahead
        // in one slice, so the old wait loop no longer supplies extra frames.
        let mut text = Vec::new();
        let mut seen = false;
        for _ in 0..20 {
            text = frame(&mut app, Vec::new());
            if text.iter().any(|s| s == &banner || s.contains(&banner)) {
                seen = true;
                break;
            }
        }
        assert!(seen, "no banner {banner:?} in {text:?}");
        let led = format!("LED {:.2} mA", stored.snap.led_ma);
        assert!(text.iter().any(|s| s == &led), "readout is not the snapshot's {led:?}");
        let psu = format!(
            "PSU  {:.2} V  {:.2} mA",
            stored.snap.supply_status.volts,
            stored.snap.supply_status.display_amps() * 1e3
        );
        assert!(
            text.iter().any(|s| s.starts_with(&psu)),
            "PSU is not the snapshot's {psu:?}"
        );

        // Dropping the snapshot from the ring must not yank a view the user
        // is already looking at (the pin holds its own copy).
        if app.snapshots.latest().map(|s| s.id) == Some(snap_id) {
            app.snapshots.push(app.now + 1.0, at + 1.0, Arc::clone(&stored));
        }
        app.snapshots.set_budget(1);
        assert!(
            app.snapshots.get(snap_id).is_none(),
            "the ring should have evicted the pinned snapshot"
        );
        let mut text = Vec::new();
        let mut seen = false;
        for _ in 0..20 {
            text = frame(&mut app, Vec::new());
            if text.iter().any(|s| s == &banner || s.contains(&banner)) {
                seen = true;
                break;
            }
        }
        assert!(app.pin.is_some(), "eviction must not clear a held pin");
        assert!(seen, "banner vanished after eviction; text={text:?}");
        assert!(text.iter().any(|s| s == &led), "readings changed after eviction");

        // Esc goes back to live.
        let esc = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::NONE,
        };
        frame(&mut app, vec![esc]);
        let text = frame(&mut app, Vec::new());
        assert!(app.pin.is_none() && app.console.selected().is_none());
        assert!(!text.iter().any(|s| s.starts_with("Viewing t =")));
    }
    // A warning logged in the same frame as a setting change is linked
    // to the first snapshot taken after the sim applies that change, not
    // the still-old readings from the start of the frame.
    #[test]
    fn a_supply_warning_is_linked_to_the_snapshot_after_the_change_applies() {
        let mut app = OhmforgeDemo::new();
        let ctx = Context::default();
        let mut t = 0.0;
        let mut frame = |app: &mut OhmforgeDemo, events: Vec<egui::Event>| {
            t += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(2184.0, 1261.0))),
                time: Some(t),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.ui(ui));
            });
            out.textures_delta.clear();
        };
        let started = std::time::Instant::now();
        app.select(DemoKind::Ne555Astable);
        loop {
            frame(&mut app, Vec::new());
            let s = app.session.snapshot();
            if s.kind == DemoKind::Ne555Astable && !s.booting && s.supply_status.volts > 4.5 {
                break;
            }
            assert!(started.elapsed().as_secs() < 30, "555 astable did not start");
            std::thread::sleep(Duration::from_millis(5));
        }
        let before = app.session.snapshot();
        assert!(
            (before.supply.volts - 5.0).abs() < 0.15,
            "expected a 5 V start, got {:.3} V",
            before.supply.volts
        );

        let mut set = before.supply;
        set.volts = 2.90;
        app.test_supply = Some(set);
        frame(&mut app, Vec::new());

        let warn = app
            .console
            .log
            .entries()
            .rev()
            .find(|e| e.level >= Level::Warn && e.text.contains("2.90"))
            .expect("the 2.90 V warning should have been logged");
        let id = warn.id;
        // The first frame still has the old worker snapshot; do not pin to 5 V.
        if let Some(snap_id) = app.console.log.get(id).and_then(|e| e.snapshot) {
            let stored = &app.snapshots.get(snap_id).expect("kept").value.snap;
            assert!(
                (stored.supply_status.volts - 5.0).abs() > 0.5,
                "warning was linked to the pre-change {:.3} V snapshot",
                stored.supply_status.volts
            );
        }

        while app.console.log.get(id).and_then(|e| e.snapshot).is_none() {
            frame(&mut app, Vec::new());
            assert!(
                started.elapsed().as_secs() < 40,
                "warning was never linked to a snapshot"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let snap_id = app.console.log.get(id).and_then(|e| e.snapshot).unwrap();
        let stored = &app.snapshots.get(snap_id).expect("kept").value.snap;
        assert!(
            (stored.supply_status.volts - 2.90).abs() < 0.25,
            "pinned PSU should be the applied 2.90 V, got {:.3} V (set {:.3} V)",
            stored.supply_status.volts,
            stored.supply.volts
        );
        assert!(
            (stored.supply.volts - 2.90).abs() < 0.05,
            "snapshot settings should be the applied set point, got {:.3} V",
            stored.supply.volts
        );
    }

    /// Shared trace storage should stretch the 64 MB budget from about
    /// a minute (full copies) to several minutes on the 555 astable.
    #[test]
    fn snapshot_budget_holds_several_minutes_on_the_555_astable() {
        let mut app = OhmforgeDemo::new();
        let ctx = Context::default();
        let mut t = 0.0;
        let mut frame = |app: &mut OhmforgeDemo| {
            t += 0.1;
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(2184.0, 1261.0))),
                time: Some(t),
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.ui(ui));
            });
            out.textures_delta.clear();
        };
        let started = std::time::Instant::now();
        app.select(DemoKind::Ne555Astable);
        loop {
            frame(&mut app);
            let s = app.session.snapshot();
            if s.kind == DemoKind::Ne555Astable && !s.booting && s.time > 0.05 {
                break;
            }
            assert!(started.elapsed().as_secs() < 30, "555 astable did not start");
            std::thread::sleep(Duration::from_millis(5));
        }
        // 8 MB is the smallest setting; scale the measured span to 64 MB.
        let mut settings = app.console.log.settings();
        settings.snapshot_budget_mb = 8;
        app.console.log.set_settings(settings);

        let target = 40usize;
        while app.snapshots.len() < target {
            frame(&mut app);
            assert!(started.elapsed().as_secs() < 60, "not enough snapshots taken");
            std::thread::sleep(Duration::from_millis(5));
        }
        let first = app.snapshots.iter().next().expect("some");
        let last = app.snapshots.latest().expect("some");
        let span = last.at - first.at;
        let compact = app.snapshots.used().max(1);
        let naive = app
            .snapshots
            .iter()
            .map(|s| {
                let d = s.value.display_snap();
                let pts = |n: usize| n * size_of::<(f64, f64)>();
                crate::console::snapshots::Footprint::footprint(&s.value)
                    + pts(d.led_trace.len())
                    + d.file_scopes
                        .iter()
                        .map(|(_, ch)| ch.iter().map(|(_, t)| pts(t.len())).sum::<usize>())
                        .sum::<usize>()
            })
            .sum::<usize>()
            .max(1);
        let minutes_at = |bytes: usize| (64.0 * 1024.0 * 1024.0 / bytes as f64) * span / 60.0;
        let before = minutes_at(naive);
        let after = minutes_at(compact);
        eprintln!(
            "555 astable snapshot history: {span:.2} s in {} snaps, compact {} KB vs naive {} KB; 64 MB holds ~{before:.2} min (full copies) vs ~{after:.2} min (shared traces)",
            app.snapshots.len(),
            compact / 1024,
            naive / 1024
        );
        assert!(
            after >= 3.0,
            "expected several minutes at 64 MB after sharing, got {after:.2} (was {before:.2})"
        );
        assert!(
            compact < naive,
            "compact {compact} should be less than naive full copies {naive}"
        );
    }

    /// The drawing's whole painted extent, top-left corner included, lies
    /// inside its frame and inside the clip its shapes carry, and that clip
    /// starts no lower and no further right than the frame.
    fn assert_fits(what: &str, fit: &crate::schematic::FitRecord) {
        assert!(
            fit.drawn.min.x >= fit.frame.min.x - 0.5 && fit.drawn.min.y >= fit.frame.min.y - 0.5,
            "{what}: drawn {:?} starts outside its frame {:?}",
            fit.drawn,
            fit.frame
        );
        assert!(
            fit.clip.expand(0.5).contains_rect(fit.drawn),
            "{what}: drawn {:?} outside its clip {:?}",
            fit.drawn,
            fit.clip
        );
        assert!(
            fit.clip.min.y <= fit.frame.min.y + 0.5 && fit.clip.min.x <= fit.frame.min.x + 0.5,
            "{what}: clip {:?} cuts into frame {:?}",
            fit.clip,
            fit.frame
        );
    }

    /// Opening a demo after another (the app starts on blink; the clock's
    /// drawing is the widest and the PWM dimmer's reaches above its own
    /// origin) never reuses the previous drawing's fit: every demo's painted
    /// extent lies inside its frame, top included, on the full app page at a
    /// maximised window size.
    #[test]
    fn every_demo_fits_after_switching_from_another() {
        let (w, h) = (2184.0f32, 1261.0f32);
        for first in [DemoKind::Blink, DemoKind::Clock555] {
            let mut app = OhmforgeDemo::new();
            let ctx = Context::default();
            let run = |app: &mut OhmforgeDemo, n: usize| {
                let mut shapes = Vec::new();
                for _ in 0..n {
                    let raw = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(w, h))),
                        ..Default::default()
                    };
                    let mut out = ctx.run_ui(raw, |ui| {
                        egui::CentralPanel::default().show(ui, |ui| app.ui(ui));
                    });
                    out.textures_delta.clear();
                    shapes = out.shapes;
                }
                shapes
            };
            app.select(first);
            run(&mut app, 4);
            for &kind in crate::kind::PICKER.iter().filter(|k| **k != first) {
                app.select(kind);
                let shapes = run(&mut app, 4);
                let what = format!("{first:?} then {kind:?}");
                let fit = crate::schematic::last_fit(&ctx).expect("a fitted schematic");
                assert_fits(&what, &fit);
                assert!(
                    shapes.iter().any(|c| c.clip_rect == fit.clip),
                    "{what}: no shape carries the schematic's clip"
                );
                assert!(
                    fit.content.is_positive() && fit.drawn.width() > 100.0,
                    "{what}: {fit:?}"
                );
            }
        }
    }

    /// The schematic draws from any snapshot, a failed run's included (the
    /// panels never depend on the simulation succeeding), and on every demo
    /// its whole painted extent fits inside its frame, at a typical panel
    /// width, a two-column one and a small one.
    #[test]
    fn schematics_draw_unclipped_when_the_simulation_failed() {
        for &kind in crate::kind::PICKER.iter() {
            let mut snap = Snapshot::empty(kind, crate::session_sim::file_supply(kind));
            snap.error = Some("invariant: kernel: analog: time step too small (Newton did not converge)".into());
            let view = MeterView {
                arm: None,
                pending_a: None,
                meters: &[],
                readings: &[],
                bench: BenchProfiles::default(),
                wires: None,
            };
            for width in [980.0, 470.0, 320.0] {
                let ctx = Context::default();
                let mut height = 0.0;
                // The first frame measures the drawing; the next ones fit it.
                for _ in 0..3 {
                    let raw = egui::RawInput {
                        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 1200.0))),
                        ..Default::default()
                    };
                    let mut output = ctx.run_ui(raw, |ui| {
                        egui::CentralPanel::default().show(ui, |ui| {
                            let top = ui.cursor().top();
                            let _ = schematic(ui, kind, 0.0, 1.0, kind.has_pot().then_some(0.5), &snap, &view);
                            height = ui.cursor().top() - top;
                        });
                    });
                    output.textures_delta.clear();
                    assert!(!output.shapes.is_empty(), "{kind:?}: nothing painted");
                }
                assert!(
                    height > 100.0,
                    "{kind:?} at {width}: the schematic took {height} points"
                );
                let fit = crate::schematic::last_fit(&ctx).expect("a fitted schematic");
                assert_fits(&format!("{kind:?} at {width}"), &fit);
                assert!(
                    fit.frame.expand(0.5).contains_rect(fit.drawn),
                    "{kind:?} at {width}: drawn {:?} outside its frame {:?}",
                    fit.drawn,
                    fit.frame
                );
                assert!(fit.drawn.right() <= width + 0.5, "{kind:?} at {width}: {:?}", fit.drawn);
            }
        }
    }
    /// While a log entry is selected, every sim-derived readout on the page
    /// stays on that snapshot: the clock, PSU set point, status strip and
    /// LED figures. Later live changes must not appear in the view.
    #[test]
    fn pinned_view_freezes_the_whole_circuit_display() {
        let mut app = OhmforgeDemo::new();
        let ctx = Context::default();
        let mut t = 0.0;
        let mut frame = |app: &mut OhmforgeDemo, events: Vec<egui::Event>| {
            t += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(2184.0, 1261.0))),
                time: Some(t),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.ui(ui));
            });
            out.textures_delta.clear();
            painted_text(&out.shapes)
        };
        let started = std::time::Instant::now();
        app.select(DemoKind::Ne555Astable);
        loop {
            frame(&mut app, Vec::new());
            let s = app.session.snapshot();
            if s.kind == DemoKind::Ne555Astable && !s.booting && s.supply_status.volts > 4.5 {
                break;
            }
            assert!(started.elapsed().as_secs() < 30, "555 astable did not start");
            std::thread::sleep(Duration::from_millis(5));
        }
        while app.snapshots.len() < 2 {
            frame(&mut app, Vec::new());
            assert!(started.elapsed().as_secs() < 40, "no snapshots taken");
            std::thread::sleep(Duration::from_millis(5));
        }

        app.log(Level::Info, Source::Ui, "Pin marker", None);
        let id = app.console.log.entries().last().map(|e| e.id).unwrap();
        frame(&mut app, Vec::new());
        let snap_id = app.console.log.get(id).and_then(|e| e.snapshot).expect("linked");
        let stored = Arc::clone(&app.snapshots.get(snap_id).expect("kept").value);
        let pinned_t = stored.snap.time;
        let pinned_ms = format!("{:.3} ms", pinned_t * 1e3);
        let pinned_vset = format!("{:.2}", stored.snap.supply.volts);

        app.console.select(id);
        frame(&mut app, Vec::new());
        assert!(app.pin.is_some());

        let mut set = app.session.snapshot().supply;
        set.volts = 2.90;
        app.test_supply = Some(set);
        loop {
            frame(&mut app, Vec::new());
            let live = app.session.snapshot();
            if live.time > pinned_t + 0.05 && (live.supply.volts - 2.90).abs() < 0.05 {
                break;
            }
            assert!(started.elapsed().as_secs() < 50, "live supply did not reach 2.90 V");
            std::thread::sleep(Duration::from_millis(5));
        }
        let text = frame(&mut app, Vec::new());
        let live = app.session.snapshot();
        let live_ms = format!("{:.3} ms", live.time * 1e3);
        assert_ne!(pinned_ms, live_ms, "need the live clock to have moved");
        assert!(
            text.iter().any(|s| s == &pinned_ms),
            "clock is not the snapshot's {pinned_ms:?} in {text:?}"
        );
        assert!(
            !text.iter().any(|s| s == &live_ms),
            "live clock {live_ms} leaked into the pinned view"
        );
        assert!(
            text.iter().any(|s| s.contains(&pinned_vset) && !s.contains("2.90")),
            "Vset should still show the pinned {pinned_vset} V"
        );
        assert!(
            !text
                .iter()
                .any(|s| s.contains("2.90 V") && s.contains("outside the rated")),
            "live PSU warning leaked into the status strip: {text:?}"
        );
        let led = format!("LED {:.2} mA", stored.snap.led_ma);
        assert!(
            text.iter().any(|s| s == &led),
            "LED readout is not the snapshot's {led:?}"
        );
    }

    /// The scope axis, now-cursor and trace window stay on the snapshot
    /// while pinned, even if Hold is latched with a later live buffer.
    #[test]
    fn pinned_view_freezes_scope_axis_to_the_snapshot() {
        let mut app = OhmforgeDemo::new();
        let ctx = Context::default();
        let mut t = 0.0;
        let mut frame = |app: &mut OhmforgeDemo, events: Vec<egui::Event>| {
            t += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(2184.0, 1261.0))),
                time: Some(t),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.ui(ui));
            });
            out.textures_delta.clear();
            painted_text(&out.shapes)
        };
        let started = std::time::Instant::now();
        while app.snapshots.len() < 2 {
            frame(&mut app, Vec::new());
            assert!(started.elapsed().as_secs() < 30, "no snapshots taken");
            std::thread::sleep(Duration::from_millis(5));
        }
        // The finest time/div keeps the window to 50 µs, so live time clears
        // it after a sliver of sim time, however slowly the runner simulates.
        apply_time_div(&app.session, &mut app.time_div, TIME_DIVS[0]);
        app.log(Level::Info, Source::Ui, "Scope pin", None);
        let id = app.console.log.entries().last().map(|e| e.id).unwrap();
        frame(&mut app, Vec::new());
        let snap_id = app.console.log.get(id).and_then(|e| e.snapshot).expect("linked");
        let stored = Arc::clone(&app.snapshots.get(snap_id).expect("kept").value);
        let pinned_t = stored.display_snap().time;
        let time_div = app.time_div;
        let window = trace::visible_window(time_div);

        app.console.select(id);
        frame(&mut app, Vec::new());
        assert!(app.pin.is_some());

        // Each wait has its own budget, so a slow earlier phase on a busy CI
        // runner cannot starve this one.
        let waited = std::time::Instant::now();
        loop {
            frame(&mut app, Vec::new());
            if app.session.snapshot().time > pinned_t + 2.0 * window {
                break;
            }
            assert!(
                waited.elapsed().as_secs() < 60,
                "live time did not move past the snapshot window"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        let live = app.session.snapshot();
        // A live Hold buffer must not win over the pinned snapshot.
        app.scope_hold = true;
        app.held_scope = Some(HeldScope {
            time: live.time,
            trace: live.led_trace.clone(),
        });
        let text = frame(&mut app, Vec::new());
        let pinned_labels = scope_axis_labels(pinned_t, time_div);
        let live_labels = scope_axis_labels(live.time, time_div);
        for label in &pinned_labels {
            assert!(
                text.iter().any(|s| s == label),
                "scope axis missing snapshot tick {label:?} (pinned t={pinned_t}); got {text:?}"
            );
        }
        let leaked: Vec<_> = live_labels
            .iter()
            .filter(|l| !pinned_labels.contains(l))
            .filter(|l| text.iter().any(|s| s == *l))
            .cloned()
            .collect();
        assert!(
            leaked.is_empty(),
            "live scope axis leaked into the pinned view: {leaked:?} (live t={}, labels {live_labels:?}) in {text:?}",
            live.time
        );
        let pinned_ms = format!("{:.3} ms", pinned_t * 1e3);
        let live_ms = format!("{:.3} ms", live.time * 1e3);
        assert_ne!(pinned_ms, live_ms, "need the live clock to have moved");
        assert!(
            text.iter().any(|s| s == &pinned_ms),
            "clock is not the snapshot's {pinned_ms:?}"
        );
        assert!(
            !text.iter().any(|s| s == &live_ms),
            "live clock {live_ms} leaked into the pinned view"
        );
    }

    /// UART and logic panels are part of the circuit view: they must show
    /// the pinned moment, not keep scrolling with the live simulation.
    #[test]
    fn pinned_view_freezes_serial_output() {
        let mut app = OhmforgeDemo::new();
        let ctx = Context::default();
        let mut t = 0.0;
        let mut frame = |app: &mut OhmforgeDemo, events: Vec<egui::Event>| {
            t += 0.05;
            let raw = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(2184.0, 1261.0))),
                time: Some(t),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(raw, |ui| {
                egui::CentralPanel::default().show(ui, |ui| app.ui(ui));
            });
            out.textures_delta.clear();
            painted_text(&out.shapes)
        };
        let started = std::time::Instant::now();
        app.select(DemoKind::Clock555);
        loop {
            frame(&mut app, Vec::new());
            if app.session.snapshot().uart.len() >= 8 && app.snapshots.len() >= 2 {
                break;
            }
            assert!(started.elapsed().as_secs() < 40, "clock demo produced no UART");
            std::thread::sleep(Duration::from_millis(5));
        }
        app.log(Level::Info, Source::Ui, "Serial pin", None);
        let id = app.console.log.entries().last().map(|e| e.id).unwrap();
        frame(&mut app, Vec::new());
        let snap_id = app.console.log.get(id).and_then(|e| e.snapshot).expect("linked");
        let stored = Arc::clone(&app.snapshots.get(snap_id).expect("kept").value);
        let pinned_uart: String = stored.snap.uart.iter().map(|b| b.byte as char).collect();
        let before = stored.snap.uart.len();
        // The firmware prints once per 100 ms gate of sim time, so judge the
        // wait in sim time: a loaded runner can simulate at 0.002x real time.
        // The wall-clock limit only catches a stalled simulation.
        let waited = std::time::Instant::now();
        loop {
            frame(&mut app, Vec::new());
            let live = app.session.snapshot();
            if live.uart.len() > before {
                break;
            }
            assert!(
                live.time - stored.snap.time < 0.5,
                "UART did not grow within 0.5 s of sim time past the snapshot"
            );
            assert!(waited.elapsed().as_secs() < 300, "simulation stalled before UART grew");
            std::thread::sleep(Duration::from_millis(5));
        }
        app.console.select(id);
        frame(&mut app, Vec::new());
        let live_uart: String = app.session.snapshot().uart.iter().map(|b| b.byte as char).collect();
        let new_suffix = live_uart
            .strip_prefix(&pinned_uart)
            .unwrap_or(&live_uart)
            .trim()
            .to_owned();
        assert!(
            !new_suffix.is_empty(),
            "need later UART text to look for, live={live_uart:?}"
        );
        let text = frame(&mut app, Vec::new());
        let joined = text.join("\n");
        assert!(
            !joined.contains(&new_suffix),
            "later UART leaked into the pinned serial view: {new_suffix:?} in {joined:?}"
        );
    }

    /// Switching demo drops the previous circuit's log (entries, selection,
    /// leftover footer, and entry-id counter) and starts with a Loaded line
    /// for the new demo.
    #[test]
    fn switching_demo_clears_the_console_for_the_new_circuit() {
        let mut app = OhmforgeDemo::new();
        app.log(Level::Info, Source::Ui, "old-demo-marker", None);
        let old_id = app.console.log.entries().last().map(|e| e.id).unwrap();
        assert!(old_id.0 >= 1, "the blink load line plus this marker");
        app.console.select(old_id);
        app.console.notice("stale footer from the previous demo");
        app.select(DemoKind::Ne555Astable);
        let entries: Vec<&str> = app.console.log.entries().map(|e| e.text.as_str()).collect();
        assert!(
            !entries.iter().any(|t| t.contains("old-demo-marker")),
            "previous demo entries remained: {entries:?}"
        );
        assert!(
            !entries.iter().any(|t| t.contains("ESP32-C3 LED blink")),
            "previous Loaded line remained: {entries:?}"
        );
        assert!(
            entries.iter().any(|t| t.contains("NE555 astable LED flasher")),
            "missing Loaded line for the new demo: {entries:?}"
        );
        assert!(app.console.selected().is_none(), "selection survived the switch");
        let first = app.console.log.entries().next().expect("new log");
        assert_eq!(
            first.id,
            crate::console::log::EntryId(0),
            "entry ids should start again"
        );
    }

    /// A pot drag (or typed values mid-edit) is sent to the sim as it
    /// changes, but the log records one Info line for the final value,
    /// naming the schematic part.
    #[test]
    fn committing_a_pot_drag_logs_one_info_entry_naming_the_part() {
        let mut app = OhmforgeDemo::new();
        app.select(DemoKind::Dimmer);
        app.apply_pot(0.21, false, Some(0.0));
        app.apply_pot(0.40, false, Some(0.0));
        assert!(
            app.console.log.entries().all(|e| !e.text.contains("pot set")),
            "mid-drag pot values were logged"
        );
        app.apply_pot(0.47, true, Some(0.1));
        let logged: Vec<_> = app
            .console
            .log
            .entries()
            .filter(|e| e.text.contains("pot set"))
            .collect();
        assert_eq!(logged.len(), 1, "expected one commit, got {logged:?}");
        assert_eq!(logged[0].level, Level::Info);
        assert_eq!(logged[0].source, Source::Ui);
        assert_eq!(logged[0].text, "RV1 pot set to 47 %");
    }

    /// Typed or dragged PSU set-point changes log once, at Info, when the
    /// gesture finishes — not once per intermediate value.
    #[test]
    fn committing_vset_logs_the_final_value_once() {
        let mut app = OhmforgeDemo::new();
        app.apply_supply_volts(2.0, false, Some(0.0));
        app.apply_supply_volts(2.9, false, Some(0.0));
        assert!(
            app.console.log.entries().all(|e| !e.text.contains("PSU set to")),
            "intermediate Vset values were logged"
        );
        app.apply_supply_volts(2.90, true, Some(0.1));
        let logged: Vec<_> = app
            .console
            .log
            .entries()
            .filter(|e| e.text.contains("PSU set to"))
            .collect();
        assert_eq!(logged.len(), 1, "expected one commit, got {logged:?}");
        assert_eq!(logged[0].level, Level::Info);
        assert_eq!(logged[0].source, Source::Psu);
        assert_eq!(logged[0].text, "PSU set to 2.90 V");
    }

    /// Speed, Rs, current limit, the supply switch, bounce and the
    /// schematic button each produce an Info log naming what changed.
    #[test]
    fn other_controls_log_an_info_entry_on_commit() {
        let mut app = OhmforgeDemo::new();
        app.select(DemoKind::Ne555Monostable);
        app.apply_speed(2.0, true, Some(0.0));
        app.apply_supply_rs(1.0, true, Some(0.0));
        app.apply_supply_ilimit(0.05, true, Some(0.0));
        app.apply_supply_on(false, Some(0.0));
        app.apply_button(true, Some(0.0));
        app.apply_button(false, Some(0.1));
        let texts: Vec<String> = app.console.log.entries().map(|e| e.text.clone()).collect();
        let info = |needle: &str| {
            let e = app
                .console
                .log
                .entries()
                .find(|e| e.text.contains(needle))
                .unwrap_or_else(|| panic!("missing {needle:?} in {texts:?}"));
            assert_eq!(e.level, Level::Info, "{needle}");
            e.text.as_str()
        };
        assert_eq!(info("Speed set to"), "Speed set to 2.00×");
        assert_eq!(info("PSU Rs set to"), "PSU Rs set to 1.00 Ω");
        assert_eq!(info("PSU Ilim set to"), "PSU Ilim set to 50.0 mA");
        assert_eq!(info("Supply off"), "Supply off");
        assert_eq!(info("SW1 pressed"), "SW1 pressed");
        assert_eq!(info("SW1 released"), "SW1 released");
    }

    /// The Profiles row (meters, scope, PSU) and the other still-silent
    /// selectors each write one Info line naming the control and the
    /// previous and new values.
    #[test]
    fn profile_and_selector_changes_log_info_entries() {
        let mut app = OhmforgeDemo::new();
        let fluke = of_instruments::profile::multimeters()
            .find(|p| p.id == "fluke.87v")
            .expect("Fluke 87V");
        let scope = of_instruments::profile::scopes()
            .find(|p| p.id == "rigol.ds1054z")
            .expect("Rigol DS1054Z");
        let psu = of_instruments::profile::supplies()
            .find(|p| p.id == "rigol.dp832")
            .expect("Rigol DP832");

        app.apply_meter_profile(Some(fluke), Some(0.0));
        app.apply_meter_profile(Some(fluke), Some(0.0));
        app.apply_scope_profile(Some(scope), Some(0.0));
        app.apply_psu_profile(Some(psu), Some(0.0));
        app.apply_meter_profile(None, Some(0.1));
        app.apply_show_startup(false, Some(0.1));
        app.apply_show_startup(false, Some(0.1));
        app.apply_show_startup(true, Some(0.1));
        app.apply_scope_time_div(50e-3, Some(0.1));
        app.apply_scope_time_div(50e-3, Some(0.1));
        app.apply_scope_hold(true, Some(0.1));
        app.apply_scope_hold(true, Some(0.1));
        app.apply_scope_hold(false, Some(0.1));
        app.apply_meter_arm(Some(MeterKind::Volt), Some(0.1));
        app.apply_meter_arm(Some(MeterKind::Volt), Some(0.1));
        app.apply_meter_arm(None, Some(0.1));
        app.apply_meter_arm(Some(MeterKind::Amp), Some(0.1));

        let texts: Vec<String> = app.console.log.entries().map(|e| e.text.clone()).collect();
        let info = |needle: &str| {
            let matches: Vec<_> = app.console.log.entries().filter(|e| e.text.contains(needle)).collect();
            assert_eq!(
                matches.len(),
                1,
                "expected one Info line containing {needle:?}, got {matches:?} in {texts:?}"
            );
            assert_eq!(matches[0].level, Level::Info, "{needle}");
            matches[0]
        };
        let meter_lines: Vec<_> = app
            .console
            .log
            .entries()
            .filter(|e| e.text.contains("Meters profile"))
            .collect();
        assert_eq!(
            meter_lines.iter().map(|e| e.text.as_str()).collect::<Vec<_>>(),
            [
                "Meters profile set from Ideal to Fluke 87V",
                "Meters profile set from Fluke 87V to Ideal"
            ]
        );
        assert!(
            meter_lines
                .iter()
                .all(|e| e.level == Level::Info && e.source == Source::Meters)
        );
        let sc = info("Scope profile set from");
        assert_eq!(sc.source, Source::Meters);
        assert_eq!(sc.text, "Scope profile set from Ideal to Rigol DS1054Z");
        let psu_e = info("PSU profile set from");
        assert_eq!(psu_e.source, Source::Psu);
        assert_eq!(psu_e.text, "PSU profile set from Ideal to Rigol DP832");
        assert_eq!(info("Startup animation off").text, "Startup animation off");
        assert_eq!(info("Startup animation on").text, "Startup animation on");
        let td = info("Scope time/div set from");
        assert_eq!(td.source, Source::Meters);
        assert_eq!(
            td.text,
            format!(
                "Scope time/div set from {} to {}",
                trace::format_time_div(DEFAULT_TIME_DIV),
                trace::format_time_div(50e-3)
            )
        );
        assert_eq!(info("Scope hold on").text, "Scope hold on");
        assert_eq!(info("Scope hold off").text, "Scope hold off");
        assert_eq!(info("Voltmeter armed").text, "Voltmeter armed");
        assert_eq!(info("Voltmeter disarmed").text, "Voltmeter disarmed");
        let amp = info("Ammeter armed");
        assert_eq!(amp.source, Source::Meters);
        assert_eq!(amp.text, "Ammeter armed");
    }
}

#[cfg(test)]
mod header_layout_tests {
    use super::*;
    use egui::Context;

    fn layout(width: f32, title: &str, wiper: Option<f64>) -> ScopeHeaderRects {
        let ctx = Context::default();
        let mut rects = ScopeHeaderRects {
            title: Rect::NOTHING,
            wiper: None,
            time_div: Rect::NOTHING,
            hold: Rect::NOTHING,
        };
        let mut time_div = DEFAULT_TIME_DIV;
        let mut hold = false;
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(width, 280.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                crate::theme::panel().show(ui, |ui| {
                    rects = scope_header(ui, title, wiper, &mut time_div, &mut hold);
                });
            });
        });
        output.textures_delta.clear();
        rects
    }

    fn assert_no_overlap(a: Rect, b: Rect, label: &str) {
        let hit = a.intersect(b);
        assert!(
            hit.width() <= 0.5 || hit.height() <= 0.5,
            "{label}: {a:?} overlaps {b:?} (intersection {hit:?})"
        );
    }

    #[test]
    fn dimmer_header_does_not_overlap_at_two_column_980() {
        // 980-wide window, 20 px margins, two instrument columns, plus panel padding.
        for width in [470.0, 420.0, 360.0, 300.0] {
            let r = layout(width, "LED current (averaged)", Some(1.65));
            assert!(r.time_div.is_positive(), "time/div missing at width {width}");
            let wiper = r.wiper.expect("wiper missing at width {width}");
            assert!(wiper.is_positive(), "wiper empty at width {width}");
            assert_no_overlap(wiper, r.time_div, &format!("wiper vs time/div at {width}"));
            assert_no_overlap(r.title, r.time_div, &format!("title vs time/div at {width}"));
            assert_no_overlap(r.title, r.hold, &format!("title vs Hold at {width}"));
            assert_no_overlap(wiper, r.hold, &format!("wiper vs Hold at {width}"));
        }
    }

    #[test]
    fn blink_and_button_headers_do_not_overlap() {
        for title in ["LED current", "LED current (averaged)"] {
            let r = layout(470.0, title, None);
            assert!(r.time_div.is_positive(), "{title}: time/div missing");
            assert!(r.wiper.is_none());
            assert_no_overlap(r.title, r.time_div, title);
            assert_no_overlap(r.title, r.hold, title);
        }
    }
}

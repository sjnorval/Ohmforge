# RFC 0002: Bus ports and the bus device framework (roadmap B1)

- **Status:** Draft
- **Author:** Stefan Norval \<sjnorval@gmail.com\>
- **Date:** 2026-12-03
- **Tracking issue:** #

## Summary

Parts that speak a serial bus (I²C first, then SPI, UART and CAN) declare
**bus ports** through the component API: which pins carry which bus role. A
device has **one protocol model** that serves both simulation levels of
[`docs/design/buses.md`](../docs/design/buses.md) §3:

- **transaction level**, where a router hands whole bytes to the model at
  nominal timing, without driving the pads; and
- **pin level**, where a bit-level front end drives real open-drain or
  push-pull pads through the analog solver and calls the same model.

This RFC adds `slabvolt_component_api::bus` and a defaulted `Component::bus_ports`.
RFC 0001 is not amended: the new method has a default, so every existing
component compiles unchanged.

## Motivation

Buses are the gate to most P3 parts (BME280, MPU-6050, SD cards, ST7735).
Without a shared vocabulary each part would invent its own way to find its
pins, its own decoder and its own timing checks, and the transaction and pin
levels would drift apart. The B1 acceptance test is that a scripted master
exchanges bytes with a test device at both levels and the decoded traffic
matches; that needs one event type both levels produce.

## Guide-level explanation

A part with an I²C interface implements `I2cTarget` (its protocol model) and
reports a port:

```rust
fn bus_ports(&self) -> Vec<BusPort> {
    vec![BusPort::i2c("i2c", "SDA", "SCL")]
}
```

At the transaction level an `I2cBus` runs `I2cOp`s (write, read, write then
repeated-START read) against the models and returns `I2cEvent`s. At the pin
level `I2cPinTarget` puts the same model behind a bit-level front end with an
open-drain SDA pad (a switch to ground plus the pin capacitance); the pull-ups
and bus wiring capacitance are ordinary parts on the nets, so wired-AND, the
RC rise time and slow edges come from the solver. An `I2cMonitor` records the
lines at the UM10204 Table 10 thresholds, and `slabvolt_instruments::i2c::decode`
turns the edges into the same `I2cEvent`s.

## Reference-level design

`slabvolt_component_api::bus` (pure data, wasm32-clean):

- `BusKind { I2c, Spi, Uart, Can }`, `BusLevel { Transaction (default), Pin }`
  with `parse("transaction" | "pin")`, `BusPort { name, kind, pins: Vec<(role, pin)> }`.
- `Component::bus_ports(&self) -> Vec<BusPort>`, default empty.
- `bus::i2c`: `I2cLine { Sda, Scl }`; `I2cEvent { Start { repeated }, Address
  { addr, read, ack }, Data { byte, ack }, Stop }`; `I2cOp { Write, Read,
  WriteRead }`; the `I2cTarget` trait (`responds_to`, `addressed(read) -> ack`,
  `write(byte) -> ack`, `read() -> byte`, `read_acked(ack)`, `stop()`); and
  `I2cMode { Standard, Fast, FastPlus }` with the NXP UM10204 Rev. 7.0
  Table 11 timing (`I2cTiming`), Table 10 IOL, VIL/VIH fractions, VOL(max),
  Ci(max), and the §7.1 helpers `rp_min(vdd)`, `rp_max(cb)` and
  `rise_time(rp, cb) = 0.8473 · Rp · Cb` (0.8473 = ln(0.7/0.3)).

Bus semantics shared by both levels:

- every target whose address matches is selected; on a read the open-drain
  bus ANDs the bytes of all selected targets (a 0 wins);
- a NACK on the address or on a written byte ends the transaction with STOP;
- the controller ACKs every read byte but the last.

Pin level (`slabvolt_components::i2c`):

- pads: `OpenDrainPad { r_on, c_pin }`; `um10204_limit(mode)` just meets
  Table 10 (VOL 0.4 V at IOL: 133 Ω at 3 mA, 20 Ω at 20 mA for Fm+;
  Ci 10 pF). The switch is a slabvolt-analog `PinDriver` to ground whose `r` the
  engine sets through analog event codes (bit 30, engine id in bits 23:16,
  bit 12, line in bit 1, sink in bit 0: clear of the ESP32-C3 pad codes);
- inputs: `watch_relative` crossings of 0.7 VDD rising and 0.3 VDD falling
  against the part's own VDD pin (hysteresis: the level holds in between);
- the controller times the SCL high period from SCL *seen* high (clock
  synchronisation, UM10204 §3.1.7), so slow rises and stretching lengthen the
  bit; it checks every 1 it sends (lost arbitration or SDA held low) and every
  0 (a pad that cannot pull the line below VIL), and gives up on SCL after a
  stuck-bus timeout. Faults and limit violations are `Health::Warning`s that
  name the part and never stop the session.

## Determinism and wasm32 impact

All new state is ordered (`Vec`, `VecDeque`); no clocks, threads or hash
maps. `slabvolt-component-api` stays wasm32-clean. The pin level only uses existing
solver features (watches, event codes), so runs replay bit-identically.

## Licensing impact

None. No new external dependencies; `slabvolt-instruments` gains `slabvolt-component-api`
(and `slabvolt-analog`, `slabvolt-netlist` as dev-dependencies). Limits are quoted from
NXP UM10204 with section and table numbers; no text or code is copied.

## Alternatives

- **Amending RFC 0001** instead of a new RFC: rejected in buses.md §7.
- **Routing in `slabvolt-engine`:** buses.md §8 puts the transaction-level router in
  `slabvolt-engine`. This first slice keeps `I2cBus` in `slabvolt-components` (next to the
  front ends, with no engine dependency) until a circuit-file bus exists to
  route; moving it is mechanical.
- **Logic-level pads** (no RC): rejected; rise time, wired-AND and pull-up
  sizing are the point of the pin level.

## Unresolved questions

1. The per-bus `level` setting in circuit files (`[[bus]] level = "pin"`?) and
   how a circuit names a bus: deferred to the first circuit file with a bus.
2. Target clock stretching and multi-controller buses: the controller waits
   for SCL high (so it honours stretching), detects lost arbitration on the
   bits it sends and refuses to START on a busy bus, but no target front end
   stretches yet and no test runs two controllers.
3. SPI, UART and CAN port roles are named but have no event types yet.

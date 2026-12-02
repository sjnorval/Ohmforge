# Component packs

Status: phase A (pack format 1) and part of phase B (MOSFET and photodiode kinds) implemented on `feat/component-packs`. SVG artwork, the pack test runner, out-of-tree packs and WASM behaviour are still to do.
Date: 2026-12-02.
Related: [`engine-components.md`](engine-components.md) (RFC 0001, the Component API); [`part-creator.md`](part-creator.md); [`parts/README.md`](../../parts/README.md); [`parts/LICENSE.md`](../../parts/LICENSE.md).

A **pack** is one `part.toml`, plus any model files beside it, that describes a part completely: pins, parameters, a tiered model, the schematic symbol, BOM data and benches. The core loads every pack through the same path (`of_parts::parse_part`, `of_components::LibraryComponent` on the engine API), so a new part should not need a special case in Rust. All 17 parts in `parts/` are format-1 packs. `ohmforge validate-parts` and `of_parts::PartFile::check_official` hold them to that.

## Pack format 1

On top of the existing `[part]`, `[[pin]]`, `[electrical]`, `[analog]`, `[[variant]]` and `[license]` tables, a pack has:

| Field | Meaning |
|---|---|
| `format = 1` (top level) | The schema generation, at the top level as in circuit files. `parse_part` refuses a newer format with `PartError::Format`, which names the format. A missing format means the file predates packs. Official parts must set it. |
| `[part] api = 1` | The Component API generation the pack targets (`of_parts::API`). |
| `[part] capabilities` | The engine features the pack needs, from `of_parts::CAPABILITIES`. `check_pack` rejects unknown names and requires every capability the pack actually uses (`needed_capabilities`). `analog.subckt` is for subcircuits, `analog.mosfet` for `nmos`/`pmos`, `analog.primitive` for the other analog kinds, `rust.model` for a `rust:` model with no `[analog]`, `symbol.schematic` for `[symbol]` and `tests.datasheet` for `[[test]]`. |
| `[part] bom = false` | The part is bench equipment and never goes on the BOM (the PSU). The BOM uses `PartFile::in_bom()`, not the category. |
| `[analog.curves.<name>]` | A table read off a datasheet figure: `x`, `y` (equal lengths, at least two points, `x` strictly rising, all finite; `check_pack` reports a bad table), optional `x_unit` and `source`. `of_parts::Curve::at` interpolates linearly and holds the end values. The `photodiode` kind reads `spectral` and `angular`. |
| `[symbol]` | The schematic symbol, as shape data (below). |
| `[[test]]` | Pack-local benches (`name`, `circuit`, `[[test.expect]]` with a signal, value, tolerance and citation). The schema is checked, but there is no runner yet. Datasheet checks stay in `crates/*/tests/*_datasheet.rs`. |

When a circuit places a part whose capabilities this build cannot run (`SUPPORTED_CAPABILITIES`), `of_circuit::library::check_parts` reports it as a named error at the component's `part` span: `U1 (vendor.part): needs digital.logic, which this build cannot simulate`. The UI is not blocked.

## Symbols

A symbol is TOML shape data drawn by one shared painter (`of-ui` `pack_symbol`), not SVG. This keeps the Classic look pixel-identical with no new dependency. Before and after this change, a shape dump of every demo painter in both themes, at several brightness, supply and switch states, was identical (160 frames).

- `class` is one of `of_parts::SYMBOL_CLASSES`. The class controls only behaviour that is not artwork: a box's pin labels and title, the switch press target, the pot wiper and the live readout on the PSU face.
- `frame` sets where symbol coordinates go on the placement:
  - `body`: along the longer side of the body;
  - `body-y`: always top to bottom;
  - `pins`: from the first `axis` pin to the second.
- A point is `[u, v]` about the centre, or `[u, v, -1 | 1]` about the start or far end of the axis, so leads reach stretched pins. `u` runs along the axis and `v = (dir.y, -dir.x)`.
- Shape kinds: `line`, `segment`, `polygon`, `circle`, `zigzag`.
- Paint roles: `wire`, `lit`, `led`, `muted`, `text`. Each takes an optional `width` and an `alpha = [a, b]`, which means a + b × brightness. A `lit` paint applies when the brightness is above `LED_ON`.
- `when` conditions: `lit`, `unlit`, `closed`, `open`, `vertical`, `horizontal`. A shape with `lead = true` is drawn only when the frame has pin ends.
- `[[symbol.anchor]]` gives each pin's position and direction on the body.

## Model kinds added in phase B

- **`nmos` / `pmos`** (`analog.mosfet`): of-analog's level 1 or 3 MOSFET, with pins `[D, G, S]` and the bulk tied to the source. W and L default to 100 µm, so `kp` is the whole-device transconductance. A vertical power MOSFET adds a body diode `<ref>.bd` (`bd_*` diode parameters) and a gate-drain depletion capacitor `<ref>.cgd` (`cgd_cj0`, `cgd_vj`, `cgd_m`), since level 3 has only constant overlap capacitances. First part: `onsemi.2n7002`.
- **`photodiode`**: a diode, plus a current source `<ref>.ph` from cathode to anode carrying `sensitivity × irradiance`. Irradiance is in W/m² and is a placement and host parameter, so `set_param("D1", "irradiance", 10.0)` changes the light while the circuit runs. The pack's `[analog.curves.spectral]` (relative sensitivity against nm) and `[analog.curves.angular]` (against degrees) scale it at the `wavelength` and `angle` parameters (defaults `sensitivity_nm`, 950 nm, and 0°), and `tk_iph` gives its temperature coefficient. First part: `vishay.bpw34`.

Both report terminal currents that sum to zero (`of-engine/tests/pack_parts.rs`).

## Fit record: 2N7002 and BPW34

How the two packs were fitted, so a later pass can redo it. Curves were read off 300 dpi renders of the datasheet figures (column and row run detection on the plot lines, log axes calibrated from the gridlines, the polar plot traced by angle), about ±2 % reading error. The fitting scripts were throw-away (a scipy `least_squares` loop around a scratch operating-point evaluator built on `of-analog`) and are not kept; the fitted parameters live in the two `part.toml` files and the figures below are checked by `crates/of-components/tests/n7002_datasheet.rs` and `bpw34_datasheet.rs`.

**onsemi 2N7002 (NDS7002A/D, level 3).** Fitted jointly: `vto`, `kp`, `theta`, `vmax`, `nfs`, `rd` = `rs` to RDS(on) at 10 V / 500 mA, 5 V / 50 mA and 4.5 V / 75 mA, the VGS(th) of 2.1 V at 250 µA, Figure 1 (output) and gFS. A low `nfs` fits badly: about 9.7e11 (a subthreshold slope factor near 5.5) is what gives 250 µA at 2.1 V and 76 mA at 3 V together. `cgso` (13.45 pF at W = 100 µm) plus the Meyer oxide capacitance (3.45 pF) make Cgs 16.9 pF. The gate-drain `JunctionCapacitor` (`cgd_cj0` 39.5 pF, `cgd_vj` 0.433 V, `cgd_m` 0.563) and the body diode (`bd_cjo` 21.6 pF, `bd_vj` 2.3 V, `bd_m` 0.442, `bd_is` 3.2e-16 A, `bd_rs` 0.166 Ω, `bd_xti` 9) fit Ciss, Coss and Crss against VDS (Figure 9) and VSD against current and temperature (Figure 8).

| Figure | Datasheet | Model | Test tolerance |
|---|---|---|---|
| VGS(th), 250 µA | 1.0 / 2.1 / 2.5 V | 2.104 V | ±0.02 V |
| Vth(125 °C) / Vth(25 °C), Figure 6 | 0.875 | 0.896 | ±0.03 |
| RDS(on) 10 V, 500 mA | 1.2 Ω | 1.205 Ω | ±5 % |
| RDS(on) 5 V, 50 mA | 1.7 Ω | 1.664 Ω | ±5 % |
| RDS(on) 4.5 V, 75 mA, Figure 2 | 1.86 Ω | 1.872 Ω | ±7 % |
| RDS(on) 10 V at 100 °C | 1.7 Ω | 1.636 Ω | ±10 % |
| Figure 1 output curves | read points | worst 7.3 % | ±12 % |
| Figure 5 transfer curves | 0.1 / 0.33 / 1.0 / 1.5 A at 3.22 / 4.02 / 5.78 / 7.06 V | 0.129 / 0.387 / 1.13 / 1.74 A | ±30 % |
| gFS, 200 mA | 320 mS | 305 mS | ±10 % |
| VSD, 115 mA | 0.88 V | 0.880 V | ±0.02 V |
| VSD 1 → 10 mA / 0.1 → 1 A, Figure 8 | 56 / 209 mV | 61 / 209 mV | ±10 / ±25 mV |
| VSD shift at 125 °C / −55 °C | −193 / +148 mV | −194 / +137 mV | ±20 mV |
| Ciss / Coss / Crss at 25 V | 20 / 11 / 4 pF | 20.9 / 11.2 / 3.99 pF | ±6 % |

Figure 9 readings used (Ciss / Coss / Crss in pF): 1.1 V 36.3 / 37.6 / 19.4; 3 V 29.2 / 27.2 / 12.3; 5 V 26.4 / 22.5 / 9.5; 10 V 23.5 / 16.9 / 6.6; 20 V 21.4 / 12.4 / 4.5; 48 V 19.7 / 8.3 / 2.8 (tested within ±8 %). Known disagreements inside the datasheet: Figures 1 and 5 differ by about 30 % near threshold (the model follows Figure 1), the VSD table (0.88 V at 115 mA) and Figure 8 (about 0.77 V) differ (the model follows the table, with Figure 8's slopes and tempco), and Figure 10 (gate charge) belongs to a larger die and is not tested. `vto` is extrapolated (the model's VGS(th) at 250 µA sits 0.28 V below it) and the breakdown figure `bd_bv` of 65 V typ is an assumption.

**Vishay BPW34 (document 81521, Rev. 2.1).** `sensitivity` = Ik / Ee = 4.7 µA per W/m² at 950 nm; `is` = 2 nA (the dark current at 10 V) and `n` = 1.3535 give Voc = 350 mV at 47 µA; `cjo` 70.62 pF, `vj` 0.306 V, `m` 0.430 least-squares fit Figure 6; `eg` 1.05 eV with `xti` 0 least-squares fit Figure 1 (a straight line on its log axis, 1.94 nA at 25.2 °C to 772 nA at 93.6 °C, which the Arrhenius form follows within 27 %); `tk_iph` 0.001 per K is TKIk (Figure 2 reads 0.975 at 0 °C and 1.07 at 100 °C). The spectral table is Figure 7 and the angular table Figure 8 (normalised to 1.0 on axis; 65° reads 0.509, matching ±65°).

| Figure | Datasheet | Model | Test tolerance |
|---|---|---|---|
| Dark current, 10 V, 25 °C | 2 nA typ, 30 max | 2.01 nA | ±5 % |
| Dark current vs T, Figure 1 | line | +20 % at 40 °C, +17 % at 60 °C, −6 % at 80 °C, −27 % at 94 °C | ±30 % |
| Ik, 1 mW/cm², 950 nm | 47 µA | 47.0 µA | ±1 % |
| Ik at 0 °C / 100 °C, Figure 2 | 0.975 / 1.07 | 0.975 / 1.075 | ±0.01 / ±0.015 |
| Voc | 350 mV | 350.0 mV | ±5 mV |
| TKVo | −2.6 mV/K | −2.31 mV/K | ±0.3 mV/K |
| Ira, 5 V | 40 min, 50 typ µA; Figure 5 reads 48.7 | 48.9 µA | ±3 % of typ, ±1 % of Figure 5 |
| Ira vs VR, Figure 5 (0.1 to 50 V, relative to 0 V) | +1.6 % at 1 V, +4.0 % at 5 V, +5.9 % at 10 V, +8.7 % at 20 V, +13.1 % at 43 V | 96 traced points within 0.7 %; +4.1 % at 5 V, +13.6 % at 50 V | ±0.007 |
| CD at 0 V / 3 V | 70 / 25 pF | 70.6 / 25.4 pF | ±3 % |
| CD vs VR, Figure 6 (0.2 to 50 V) | read points | within 7 % | ±10 % |
| Spectral response, Figure 7 | read points | within 0.01 | ±0.03 |
| Angle of half sensitivity | ±65° | 0.509 at ±65° | ±0.02 |

**Bias rise (Figure 5).** Reverse bias widens the depletion region, which collects more of the light. Its width grows as (1 + VR/vj)^m, the law the capacitance fit already gives (Cj ∝ 1/width), so the photocurrent is Iph · (1 + `bias_a` · ((1 + VR/vj)^m − 1)), with vj 0.306 and m 0.430 from Figure 6 and a single new parameter. The 1 mW/cm² curve, traced from the PDF at 600 dpi (96 points, 0.1 to 52 V), gives `bias_a` = 0.01703 by least squares, within 0.7 % everywhere (a free `k ln(1 + VR/v0)` fits no better: 0.6 %). The curve extrapolates to 46.85 µA at 0 V, the table's Ik of 47 µA. It reads +4 % at 5 V, so the table's typical Ira of 50 µA sits 2 % above Figure 5; the model follows the figure. The device is `of_analog::devices::BiasedCurrentSource`, flat in forward bias with a 10 mV smooth knee. Exported SPICE keeps the zero-bias current, because Ohmforge's SPICE reader has no B source, and gives the ngspice B-source form in a comment.

Gaps: the spectral ends at 350 and 1150 nm and the angular end at 90° are assumed zeros, and there is no noise or speed beyond the junction capacitance.

## Terminal currents and the integration method

Under the default trapezoidal rule, a capacitor's current flips sign every step once its charge stops moving (i(n) = −i(n−1) + 2·dq/h): it never decays when the step is much longer than the circuit's time constant. Node voltages are right, but the current of a part with capacitance (a MOSFET gate, a photodiode's junction) rings, by about ±3 µA on the 2N7002 gate in the light-sensor test. Terminal and device currents (wire flow, probes, `Session::terminal_currents`) are therefore reported as a combination of the last three accepted steps with weights `(1+k)/2, 1/2, −k/2` (`k = h(n) / (h(n) + h(n−1))`; 0.75, 0.5, −0.25 for equal steps). The mean of two steps, (i(n) + i(n−1)) / 2, is exact for the rule (the flip cancels) but is the current half a step ago; the third point extrapolates it back to the end of the step, so a flipping residue `r, −r, r` gets weight zero and a steady or linearly changing current is reproduced with no lag. This changes only what is read out, not the solution, history or step control, and applies to every device: `AnalogEngine::device_currents` re-evaluates each device at the two earlier points and combines, and the values a part's `terminal_currents` reads through `SolutionView::value` (node voltages, branch currents, `i(name)` probes) get the same weights (`AnalogEngine::value_averaged`), so KCL still holds between parts. Other readers of the view (`readings`) still see the plain solution. The trailing history needs four held points and a second-order trapezoidal last step; otherwise (the first steps after a breakpoint or a parameter change, any Gear-2 run) the plain current is reported. The cost is three device evaluations per read. `[sim] method = "gear2"` damps the ringing in the solution itself and reports the plain current (`of_analog::analysis::tran::Stepper::device_currents`).

## Still to do

- Move the per-demo hand-drawn pieces onto packs: the blink, button and adc_pwm schematics, `draw_switch`, the R1 zigzag, the PSU face and the ground symbol. The NE555 file painter and `draw_led` already draw from packs.
- Optional SVG artwork, for packs whose symbols the shape language cannot express.
- A runner for `[[test]]` benches (`ohmforge validate-parts --run`).
- Out-of-tree pack directories, and `wasm.behaviour` packs through `of-plugin-wasm` (P6).

# Planned-work diagram, snapshot of 2 December 2026

The planned-work diagram is a snapshot as of 2 December 2026. It is sourced from `docs/ROADMAP.md`, `docs/DESIGN_AND_PLAN.md` and the stub crates on `main` at `0634788`. It is not a live checklist; prefer [`docs/ROADMAP.md`](../../ROADMAP.md) for current boxes.

Grey outlined nodes are already on `main`. Amber is in progress. Green nodes are planned, tagged *next*, *P2 next*, *P3*, *P4*, *P4 later* or *later*. Each later slice sits in the column of the existing component it hooks into (UI work under `of-ui`, engine and sidecars under Session, wire and analog views under `of-analog`, SoC and bus work under the C3). Time travel (#107), moving-current wires (#112, coverage #114) and the first theme and Dashboard layout slice (#113) are on `main`, so they are shown grey. Official example packs stay a P3 item; component-plugin packs are a separate P6 item (`of-plugin-wasm` is still a stub).

- **In flight and next:** theme follow-ups (nav rail and the remaining style-guide views; the first theme/layout slice is already on `main`). Next: the live operating envelope (a two-axis map of the schematic's knobs, not the later P4 sweep-file shmoo reports). Remaining P2 Arduino / ESP-IDF demos also sit here.
- **P3 Breadth (exit 0.2):** classic ESP32 through a QEMU sidecar (`of-cpu-qemu-ipc`, `of-soc-esp32` are empty stubs; QEMU is never linked), I2C/SPI buses, the editor control API and `of-gdb`, a breadboard view, the part creator and E6, KiCad / HTML BOM, sweep files (S1), and official example packs and checks.
- **P4 (exit 0.3):** `of-web` in the browser, an in-tree Xtensa core that replaces the sidecar where possible, sweep reports including shmoo plots (S2), a Wi-Fi virtual radio and MicroPython. Later in P4: a Verilog-A sidecar and slow-motion edge travel along wires (G4–G7).
- **P5 Realism (0.4) and P6 1.0:** Monte Carlo, thermal and hardware-in-the-loop work, then a stable plugin WASM SDK and component-plugin packs, ESP32-S3 and ESP32-C6, and a standalone part creator.

<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="ohmforge-planned.svg">
  <source media="(prefers-color-scheme: light)" srcset="ohmforge-planned-light.svg">
  <img src="ohmforge-planned-light.svg" alt="Ohmforge planned work, snapshot of 2 December 2026: time travel, moving-current wires and the first theme and Dashboard layout slice already on main (grey); theme follow-ups, the operating envelope and remaining Arduino and ESP-IDF demos in flight; later phases grouped under the components they attach to, including planned P6 component-plugin packs." width="992">
</picture>
</p>

[Dark SVG](ohmforge-planned.svg) · [Light SVG](ohmforge-planned-light.svg) · [Dark PNG](ohmforge-planned.png) · [Light PNG](ohmforge-planned-light.png) · [Interactive HTML](ohmforge-planned.html) (open the file locally; GitHub will not run it)


Archived on 9 December 2026: the plan has moved on (for example the E6 BOM half and the egui 0.38 bump are on `main`), so this snapshot is kept for history only. Use [`docs/ROADMAP.md`](../../ROADMAP.md) for current status.

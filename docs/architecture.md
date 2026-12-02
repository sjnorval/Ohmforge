# Architecture

This page shows how the crates and runtime on `main` fit together, and which pieces are still planned. The interactive HTML diagrams (generated with [Archify](https://github.com/tt-a1i/archify)) live beside this file in [`docs/architecture/`](architecture/); open them in a browser for pannable, clickable views. GitHub renders the SVG and PNG below, switching with `prefers-color-scheme`.

## How Ohmforge works

The following diagram reflects the code on `main` at [`0634788`](https://github.com/sjnorval/Ohmforge/commit/06347881c54d84354d8c41e1a7036e0e7b514bb0) (the wire-flow coverage merge, PR #114). It includes time travel in the log console (PR #107), moving-current wires (PR #112, with capacitor, NE555 and AMS1117 terminal currents in #114), and the first Cyber-brutalist theme plus Dashboard layout slice (PR #113; Classic remains the default).

A circuit file (`*.circuit.toml`), the parts library, firmware (by path and SHA-256) and the fetched ESP32-C3 ROM (never committed) are loaded by `of-circuit`, `of-parts` and `of-firmware`. Those become a `Session` on the picosecond `Kernel` in `of-engine` / `of-core`. The analog MNA solver (`of-analog`) and the ESP32-C3 plus RISC-V core (`of-soc-esp32c3`, `of-cpu-riscv`) run as engines under that kernel; GPIO, ADC and LEDC pads couple them. Instruments and the BOM (`of-instruments`, `of-bom`) record probes from the session. The bench PSU is a component, not an instrument.

On the desktop, a worker thread owns the session and ticks the kernel. The UI thread never does. Commands and snapshots cross a channel into `of-app` / `of-ui` (schematic, meters, PSU face, scope, serial panels, the `~` log console with time travel, and an optional Current flow overlay). Theme and Layout pickers sit in the UI (Classic is the default; Cyber-brutalist and the Dashboard layout, with a parts accordion and fixed PSU, waveform and BOM slots, are optional). The user plays, pauses, sets the pot and supply, and places meters. `ohmforge` (`of-cli`) is the headless path (`run`, `circuit check` / `fmt`, `validate-parts`, `bom`). `of-web` is still a three-line stub for the later WASM app; CI already checks that the simulation crates build for `wasm32`.

<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="architecture/ohmforge-how-it-works.svg">
  <source media="(prefers-color-scheme: light)" srcset="architecture/ohmforge-how-it-works-light.svg">
  <img src="architecture/ohmforge-how-it-works-light.svg" alt="How Ohmforge works: circuit files, parts, firmware and the fetched ROM feed Session and the Kernel; of-analog and the ESP32-C3 run under the kernel; a sim worker publishes snapshots to of-ui, with time travel, current flow, and theme and layout pickers in the UI, and of-cli as the headless path." width="1058">
</picture>
</p>

[Dark SVG](architecture/ohmforge-how-it-works.svg) · [Light SVG](architecture/ohmforge-how-it-works-light.svg) · [Dark PNG](architecture/ohmforge-how-it-works.png) · [Light PNG](architecture/ohmforge-how-it-works-light.png) · [Interactive HTML](architecture/ohmforge-how-it-works.html) (open the file locally; GitHub will not run it)

## What's coming

The planned-work diagram is a snapshot as of 2 December 2026. It is sourced from `docs/ROADMAP.md`, `docs/DESIGN_AND_PLAN.md` and the stub crates on `main` at `0634788`. It is not a live checklist; prefer [`docs/ROADMAP.md`](ROADMAP.md) for current boxes.

Grey outlined nodes are already on `main`. Amber is in progress. Green nodes are planned, tagged *next*, *P2 next*, *P3*, *P4*, *P4 later* or *later*. Each later slice sits in the column of the existing component it hooks into (UI work under `of-ui`, engine and sidecars under Session, wire and analog views under `of-analog`, SoC and bus work under the C3). Time travel (#107), moving-current wires (#112, coverage #114) and the first theme and Dashboard layout slice (#113) are on `main`, so they are shown grey. Official example packs stay a P3 item; component-plugin packs are a separate P6 item (`of-plugin-wasm` is still a stub).

- **In flight and next:** theme follow-ups (nav rail and the remaining style-guide views; the first theme/layout slice is already on `main`). Next: the live operating envelope (a two-axis map of the schematic's knobs, not the later P4 sweep-file shmoo reports). Remaining P2 Arduino / ESP-IDF demos also sit here.
- **P3 Breadth (exit 0.2):** classic ESP32 through a QEMU sidecar (`of-cpu-qemu-ipc`, `of-soc-esp32` are empty stubs; QEMU is never linked), I2C/SPI buses, the editor control API and `of-gdb`, a breadboard view, the part creator and E6, KiCad / HTML BOM, sweep files (S1), and official example packs and checks.
- **P4 (exit 0.3):** `of-web` in the browser, an in-tree Xtensa core that replaces the sidecar where possible, sweep reports including shmoo plots (S2), a Wi-Fi virtual radio and MicroPython. Later in P4: a Verilog-A sidecar and slow-motion edge travel along wires (G4–G7).
- **P5 Realism (0.4) and P6 1.0:** Monte Carlo, thermal and hardware-in-the-loop work, then a stable plugin WASM SDK and component-plugin packs, ESP32-S3 and ESP32-C6, and a standalone part creator.

<p>
<picture>
  <source media="(prefers-color-scheme: dark)" srcset="architecture/ohmforge-planned.svg">
  <source media="(prefers-color-scheme: light)" srcset="architecture/ohmforge-planned-light.svg">
  <img src="architecture/ohmforge-planned-light.svg" alt="Ohmforge planned work, snapshot of 2 December 2026: time travel, moving-current wires and the first theme and Dashboard layout slice already on main (grey); theme follow-ups, the operating envelope and remaining Arduino and ESP-IDF demos in flight; later phases grouped under the components they attach to, including planned P6 component-plugin packs." width="992">
</picture>
</p>

[Dark SVG](architecture/ohmforge-planned.svg) · [Light SVG](architecture/ohmforge-planned-light.svg) · [Dark PNG](architecture/ohmforge-planned.png) · [Light PNG](architecture/ohmforge-planned-light.png) · [Interactive HTML](architecture/ohmforge-planned.html) (open the file locally; GitHub will not run it)

## Acknowledgements

Thank you to **[tt-a1i](https://github.com/tt-a1i)** for [Archify](https://github.com/tt-a1i/archify), the agent skill used to produce these diagrams (interactive HTML, dark and light SVG, and PNG). Archify is licensed under the [Apache License 2.0](https://github.com/tt-a1i/archify/blob/main/LICENSE). Its copyright notice records Copyright (c) 2026 tt-a1i (Archify) and Copyright (c) 2025 Cocoon AI. Archify originated from [Cocoon-AI/architecture-diagram-generator](https://github.com/Cocoon-AI/architecture-diagram-generator). The project site is [archify.si](https://archify.si/).

The bundled diagrams include JetBrains Mono, licensed under the SIL Open Font License 1.1 (the license text is embedded in each SVG and in the interactive HTML).

These GitHub and site URLs were checked and returned HTTP 200 on 2 December 2026.

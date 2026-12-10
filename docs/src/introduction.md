# Slabvolt

Slabvolt is an open-source, true-to-life ESP32 circuit simulator. It runs
unmodified ESP32 firmware against a SPICE-grade analog circuit in one
deterministic simulation.

This mdBook is a skeleton: chapters link into the living docs in the
repository. Guide previews cover your first schematic, official examples and
sharing, compatibility checks, wireless fidelity, and authoring a part. Full
user and part-authoring guides land in phase P6.

- How it is put together today, with diagrams: [`docs/architecture.md`](https://github.com/slabvolt/slabvolt/blob/main/docs/architecture.md)
- Source of truth for the original design: [`docs/DESIGN_AND_PLAN.md`](https://github.com/slabvolt/slabvolt/blob/main/docs/DESIGN_AND_PLAN.md)
- Agent and contributor build rules: [`AGENTS.md`](https://github.com/slabvolt/slabvolt/blob/main/AGENTS.md)
- Desktop app: `cargo run -p slabvolt-app --features gui`

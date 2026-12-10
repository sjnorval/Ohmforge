//! A circuit file's bill of materials (feature `bom`, engine E6, #50).
//!
//! The adaptor between the circuit format and the permissive `slabvolt-bom`
//! crate, which knows nothing about circuit files: [`placements`] turns
//! the components into [`BomPlacement`]s with their numeric parameters
//! (bench gear with `bom = false`, such as the PSU, is left off; inline
//! `[[instrument]]`s are not components), [`supplies`] reads the bench
//! supplies and the rated parts on their rails, and [`bom`] builds the
//! [`Bom`]. The CLI's `slabvolt bom` and the desktop dashboard both use it.

use slabvolt_bom::{Bom, BomError, BomPlacement, RailLimit, Supply};

use crate::CircuitFile;
use crate::library::{PartsIndex, rail_parts};

/// The model of a bench supply part (`bench.psu`).
const BENCH_PSU_MODEL: &str = "rust:bench-psu";

/// The components that go on the BOM, in file order, with their numeric
/// parameters. A component whose part is not in `lib` is an error naming
/// its reference; parts with `bom = false` are left off.
pub fn placements(file: &CircuitFile, lib: &PartsIndex) -> Result<Vec<BomPlacement>, BomError> {
    let (out, mut errors) = placements_lenient(file, lib);
    match errors.is_empty() {
        true => Ok(out),
        false => Err(errors.swap_remove(0)),
    }
}

fn placements_lenient(file: &CircuitFile, lib: &PartsIndex) -> (Vec<BomPlacement>, Vec<BomError>) {
    let mut out = Vec::new();
    let mut errors = Vec::new();
    for c in &file.components {
        let Some(part) = lib.get(c.part_id()) else {
            errors.push(BomError::UnknownPart {
                refdes: c.reference().to_owned(),
                part: c.part_id().to_owned(),
            });
            continue;
        };
        if !part.in_bom() {
            continue;
        }
        let p = c
            .params
            .iter()
            .filter_map(|(k, v)| Some((k, v.as_number()?)))
            .fold(BomPlacement::new(c.reference(), c.part_id()), |p, (k, v)| {
                p.with_param(k, v)
            });
        out.push(p);
    }
    (out, errors)
}

/// Every bench supply (`bench.psu` model) in file order: its set point
/// (`volts`, else the part's `[electrical] volts` typical), the rail its
/// `+` terminal drives and the parts there that state a supply range.
pub fn supplies(file: &CircuitFile, lib: &PartsIndex) -> Vec<Supply> {
    let ground_name = file.circuit.ground.get_ref();
    let label = |name: &str| {
        file.nets
            .iter()
            .find(|n| n.name().eq_ignore_ascii_case(name))
            .and_then(|n| n.label.clone())
            .unwrap_or_else(|| name.to_owned())
    };
    let mut out = Vec::new();
    for c in &file.components {
        let Some(part) = lib.get(c.part_id()).filter(|p| p.part.model == BENCH_PSU_MODEL) else {
            continue;
        };
        let volts = c.params.get("volts").and_then(|v| v.as_number()).or_else(|| {
            part.electrical
                .get("volts")
                .and_then(|v| v.as_table())
                .and_then(|t| t.get("typ"))
                .and_then(|v| v.as_float().or_else(|| v.as_integer().map(|i| i as f64)))
        });
        let Some(volts) = volts else { continue };
        let plus = format!("{}.+", c.reference());
        let Some(rail) = file
            .nets
            .iter()
            .find(|n| n.pins.iter().any(|p| p.get_ref().eq_ignore_ascii_case(&plus)))
        else {
            continue;
        };
        out.push(Supply {
            reference: c.reference().to_owned(),
            volts,
            rail: label(rail.name()),
            ground: label(ground_name),
            limits: rail_parts(file, rail.name(), c.reference(), lib)
                .into_iter()
                .map(|r| RailLimit {
                    reference: r.reference,
                    part: r.part,
                    min: r.min,
                    max: r.max,
                })
                .collect(),
        });
    }
    out
}

/// The circuit's BOM, titled with the circuit name, with its supplies for
/// the checklist; the first problem (naming its reference) is the error.
pub fn bom(file: &CircuitFile, lib: &PartsIndex) -> Result<Bom, BomError> {
    let (bom, mut errors) = bom_lenient(file, lib);
    match errors.is_empty() {
        true => Ok(bom),
        false => Err(errors.swap_remove(0)),
    }
}

/// As [`bom`], with every problem returned (each naming its reference)
/// beside the BOM of the other components.
pub fn bom_lenient(file: &CircuitFile, lib: &PartsIndex) -> (Bom, Vec<BomError>) {
    let (placements, mut errors) = placements_lenient(file, lib);
    let (bom, more) = Bom::from_placements_lenient(lib.as_map(), &placements);
    errors.extend(more);
    let bom = bom
        .with_title(file.circuit.name.clone())
        .with_supplies(supplies(file, lib));
    (bom, errors)
}

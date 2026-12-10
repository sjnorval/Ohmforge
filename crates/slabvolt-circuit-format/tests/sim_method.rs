//! `[sim] method` picks the analog integration method: `"trbdf2"`
//! (the default, left out when saved), `"gear2"` or `"trapezoidal"`.

use slabvolt_circuit_format::{SimMethod, parse, same_content, save};

const BASE: &str = "format = 1\n[circuit]\nname = \"x\"\n";
const GND: &str = "[[net]]\nname = \"gnd\"\nkind = \"ground\"\npins = []\n";

fn with_sim(sim: &str) -> String {
    format!("{BASE}{sim}{GND}")
}

#[test]
fn the_default_is_trbdf2_and_is_not_written() {
    let f = parse(&with_sim("")).unwrap();
    assert_eq!(f.sim.method, SimMethod::TrBdf2);
    let f = parse(&with_sim("[sim]\nmethod = \"trbdf2\"\nseed = 2\n")).unwrap();
    assert_eq!(f.sim.method, SimMethod::TrBdf2);
    let text = save(&f);
    assert!(text.contains("[sim]\nseed = 2\n") && !text.contains("method"), "{text}");
}

#[test]
fn gear2_survives_save_and_reload() {
    let a = parse(&with_sim("[sim]\nmethod = \"gear2\"\n")).unwrap();
    assert_eq!(a.sim.method, SimMethod::Gear2);
    let text = save(&a);
    assert!(text.contains("method = \"gear2\"\n"), "{text}");
    assert_eq!(parse(&text).unwrap().sim.method, SimMethod::Gear2);
}

#[test]
fn trapezoidal_survives_save_and_reload() {
    let a = parse(&with_sim("[sim]\nmax_step = 1e-5\nmethod = \"trapezoidal\"\n")).unwrap();
    assert_eq!(a.sim.method, SimMethod::Trapezoidal);
    let text = save(&a);
    assert!(text.contains("max_step = 1e-5\nmethod = \"trapezoidal\"\n"), "{text}");
    let b = parse(&text).unwrap();
    assert_eq!(b.sim.method, SimMethod::Trapezoidal);
    assert!(same_content(&a, &b));
    assert_eq!(save(&b), text, "stable");
    // `same_content` tells the methods apart.
    let c = parse(&with_sim("[sim]\nmax_step = 1e-5\n")).unwrap();
    assert!(!same_content(&a, &c));
}

#[test]
fn an_unknown_method_is_rejected_where_it_is_written() {
    let e = parse(&with_sim("[sim]\nmethod = \"euler\"\n")).expect_err("euler is not a method");
    assert_eq!(e.line, 5, "{e}");
    assert!(e.message.contains("euler") && e.message.contains("gear2"), "{e}");
}

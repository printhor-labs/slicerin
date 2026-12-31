//! From the points of a scan to G-code, natively and in wasm.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use std::f64::consts::TAU;

use serde_json::{Value, json};
use slicerin_engine::{Bytes, ImportModel, PlanObjects, Session, WriteGcode};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

/// Points on a ring whose tube has a radius of 6 mm, with some noise, as a binary PLY file. A table
/// is below it.
fn scan() -> Vec<u8> {
    const COUNT: u32 = 6000;
    let mut state = 1_u32;
    // A number from 0 to 1. The quality of the randomness does not matter.
    let mut random = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(state >> 8) / f64::from(1_u32 << 24)
    };
    let mut points = Vec::new();
    while points.len() < COUNT as usize {
        let (a, b, keep) = (TAU * random(), TAU * random(), random());
        // The outer side is longer, so it gets more points.
        if keep * 24.0 < 18.0 + 6.0 * libm::cos(b) {
            let tube = 6.0 + 0.1 * (random() - 0.5);
            let radius = 18.0 + tube * libm::cos(b);
            let point = [
                radius * libm::cos(a),
                radius * libm::sin(a),
                tube * libm::sin(b),
            ];
            points.push(point);
        }
    }
    for _ in 0..COUNT / 2 {
        points.push([
            60.0 * random() - 30.0,
            60.0 * random() - 30.0,
            -9.0 + 0.1 * random(),
        ]);
    }
    let mut file = format!(
        "ply\nformat binary_little_endian 1.0\nelement vertex {}\nproperty float x\n\
         property float y\nproperty float z\nend_header\n",
        points.len()
    )
    .into_bytes();
    for number in points.as_flattened() {
        file.extend((*number as f32).to_le_bytes());
    }
    file
}

fn call(session: &mut Session, name: &str, request: Value) -> Value {
    let answer = session.call(name, request, &());
    answer.unwrap_or_else(|error| panic!("{name}: {error}"))
}

/// The FNV-1a hash.
///
/// # References
///
/// - [Fowler–Noll–Vo hash function](https://en.wikipedia.org/wiki/Fowler%E2%80%93Noll%E2%80%93Vo_hash_function)
fn hash(text: &str) -> u64 {
    let step = |hash: u64, byte: u8| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    text.bytes().fold(0xcbf2_9ce4_8422_2325, step)
}

#[test]
fn a_scan_on_a_table_is_printed() {
    let mut session = Session::default();
    let request = ImportModel {
        name: "ring.ply".to_owned(),
        content: Bytes(scan()),
        ..ImportModel::default()
    };
    session.run(&request, &()).unwrap();
    // The table goes, and the size is corrected.
    let mut recipe = call(&mut session, "get_recipe", json!({ "object": 1 }));
    let mut step = recipe["recipe"]["steps"][0].take();
    let scan = &mut step["do"]["add"]["shape"]["scan"];
    scan["within"] = json!({ "from_mm": [-50, -50, -14], "to_mm": [50, 50, 50] });
    scan["scale"] = json!({ "distance": { "from": [-24, 0, 0], "to": [24, 0, 0], "is_mm": 96 } });
    let steps = json!([{ "put": { "step": step } }]);
    let made = call(
        &mut session,
        "edit_object",
        json!({ "object": 1, "steps": steps }),
    );
    let found = &made["measurements"];
    let volume = found["volume_mm3"].as_f64().unwrap();
    let expected = TAU * TAU / 2.0 * 36.0 * 12.0 * 12.0;
    assert!(
        (volume / expected - 1.0).abs() < 0.02,
        "{volume} {expected}"
    );
    assert_eq!(
        (&found["shells"], &found["is_closed"]),
        (&json!(1), &json!(true))
    );

    let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
    let gcode = session.run(&WriteGcode { plan }, &()).unwrap();
    assert!(gcode.report.filament_mm > 1000.0);
    // The same in the browser. Change it only when an algorithm changes on purpose.
    assert_eq!(hash(&gcode.text), 14_881_080_729_837_357_138);
}

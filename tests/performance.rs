//! How long it takes from the bytes of a model to G-code, natively and in wasm.
//!
//! ```sh
//! cargo test --release -p slicerin-tests --test performance large -- --ignored --nocapture
//! ```
//!
//! For wasm, add `--target wasm32-unknown-unknown` and use `--include-ignored`. The results must
//! stay within the budgets of docs/decisions/0008-performance.md.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use std::f64::consts::TAU;

use slicerin_engine::{
    Bytes, ChangeSettings, ImportModel, LayerShape, NamedFile, PlanObjects, Session,
};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

/// A model to slice and what that may cost in wasm with one worker.
struct Case {
    name: &'static str,
    file: &'static str,
    model: Vec<u8>,
    /// More files of the same object.
    others: Vec<NamedFile>,
    /// About three times what was measured on the laptop of the decision, because the machines
    /// of CI are slower and share their processors.
    seconds: f64,
    /// Memory hardly depends on the machine. A browser gives at most 4096 MiB.
    mebibytes: usize,
    /// Whether the layers follow the top.
    shape: LayerShape,
}

/// A binary STL file with a ring of 84 mm. The waves change its section in every layer, as in
/// an organic shape.
fn ring(around: u32, across: u32, waves: f64) -> Vec<u8> {
    let point = |i: u32, j: u32| {
        let angle = |i: u32, count: u32| TAU * f64::from(i % count) / f64::from(count);
        let (a, b) = (angle(i, around), angle(j, across));
        let tube = 12.0 * (1.0 + 0.08 * libm::sin(waves * a) * libm::sin(3.0 * b));
        let radius = 30.0 + tube * libm::cos(b);
        [
            radius * libm::cos(a),
            radius * libm::sin(a),
            tube * libm::sin(b),
        ]
    };
    let mut bytes = vec![0; 80];
    bytes.extend((2 * around * across).to_le_bytes());
    for (i, j) in (0..around).flat_map(|i| (0..across).map(move |j| (i, j))) {
        let [a, b, c, d] =
            [(i, j), (i + 1, j), (i + 1, j + 1), (i, j + 1)].map(|(i, j)| point(i, j));
        for corners in [[a, b, c], [a, c, d]] {
            bytes.extend([0; 12]);
            let numbers = corners.as_flattened().iter();
            bytes.extend(numbers.flat_map(|number| (*number as f32).to_le_bytes()));
            bytes.extend([0; 2]);
        }
    }
    bytes
}

/// Milliseconds since some moment.
fn now() -> f64 {
    #[cfg(target_arch = "wasm32")]
    return js_sys::Date::now();
    #[cfg(not(target_arch = "wasm32"))]
    {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs_f64()
            * 1e3
    }
}

/// The memory of wasm in MiB, which never shrinks, so this is the most that was needed so far.
/// Natively it is not known, and zero.
fn memory() -> usize {
    #[cfg(target_arch = "wasm32")]
    return core::arch::wasm32::memory_size::<0>() / 16;
    #[cfg(not(target_arch = "wasm32"))]
    0
}

/// The FNV-1a hash, to see whether two versions write the same G-code.
///
/// # References
///
/// - [Fowler–Noll–Vo hash function](https://en.wikipedia.org/wiki/Fowler%E2%80%93Noll%E2%80%93Vo_hash_function)
fn hash(text: &str) -> u64 {
    let step = |hash: u64, byte: u8| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3);
    text.bytes().fold(0xcbf2_9ce4_8422_2325, step)
}

fn report(line: &str) {
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("{line}");
    #[cfg(not(target_arch = "wasm32"))]
    std::io::Write::write_all(&mut std::io::stdout(), format!("{line}\n").as_bytes()).unwrap();
}

/// Slices a model and reports what each step takes.
fn measure(case: Case) {
    let Case {
        name,
        file,
        model,
        others,
        seconds: most_seconds,
        mebibytes: most_mebibytes,
        shape,
    } = case;
    let begin = now();
    let mut session = Session::default();
    let mut start = now();
    let mut steps = Vec::new();
    // The time since the last step, and the memory needed so far.
    let mut step = |name: &str| {
        let end = now();
        steps.push(format!("{name} {:.0} ms {} MiB", end - start, memory()));
        start = end;
    };
    let request = ImportModel {
        name: file.to_owned(),
        content: Bytes(model),
        others,
        ..ImportModel::default()
    };
    session.run(&request, &()).unwrap();
    if shape != LayerShape::Flat {
        let mut settings = session.settings().clone();
        settings.process.layer_shape = shape;
        settings.machine.nozzle_length_mm = 15.0;
        session.run(&ChangeSettings { settings }, &()).unwrap();
    }
    step("import");
    let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
    step("plan");
    let (gcode, _) = session.write_with_preview(plan).unwrap();
    step("write");
    report(&format!(
        "{name}: {}, G-code {:016x}",
        steps.join(", "),
        hash(&gcode.text),
    ));
    let (seconds, mebibytes) = ((now() - begin) / 1e3, memory());
    assert!(seconds <= most_seconds, "{name} took {seconds:.1} s");
    assert!(mebibytes <= most_mebibytes, "{name} needed {mebibytes} MiB");
}

// One test for each model, so that each can run in its own process.

#[test]
#[ignore = "measures the speed, which needs --release"]
fn small() {
    measure(Case {
        name: "small, plate",
        file: "model.stl",
        model: include_bytes!("../fixtures/plate.stl").to_vec(),
        others: Vec::new(),
        seconds: 1.0,
        mebibytes: 32,
        shape: LayerShape::Flat,
    });
}

#[test]
#[ignore = "measures the speed, which needs --release"]
fn medium() {
    measure(Case {
        name: "medium, 36,000 triangles",
        file: "model.stl",
        model: ring(300, 60, 0.0),
        others: Vec::new(),
        seconds: 15.0,
        mebibytes: 256,
        shape: LayerShape::Flat,
    });
}

#[test]
#[ignore = "measures the speed, which needs --release"]
fn large() {
    measure(Case {
        name: "large, 200,000 triangles",
        file: "model.stl",
        model: ring(1000, 100, 24.0),
        others: Vec::new(),
        seconds: 90.0,
        mebibytes: 1536,
        shape: LayerShape::Flat,
    });
}

/// A shell of a lens of 160 mm with 80,000 triangles, whose layers all are curved.
#[test]
#[ignore = "measures the speed, which needs --release"]
fn curved() {
    measure(Case {
        name: "curved, 80,000 triangles",
        file: "model.stl",
        model: lens(200, 100),
        others: Vec::new(),
        seconds: 15.0,
        mebibytes: 512,
        shape: LayerShape::Conformal,
    });
}

/// The same lens with level layers, whose beads follow it.
#[test]
#[ignore = "measures the speed, which needs --release"]
fn antialiased() {
    measure(Case {
        name: "antialiased, 80,000 triangles",
        file: "model.stl",
        model: lens(200, 100),
        others: Vec::new(),
        seconds: 15.0,
        mebibytes: 512,
        shape: LayerShape::Antialiased,
    });
}

/// A round part with a curved top, 16 mm high in the middle. Its sides are vertical.
fn lens(around: u32, across: u32) -> Vec<u8> {
    let top = |radius: f64| 16.0 - radius * radius / 700.0;
    let at = |ring: u32, turn: u32, is_top: bool| {
        let radius = 80.0 * f64::from(ring) / f64::from(across);
        let angle = f64::from(turn % around) / f64::from(around) * std::f64::consts::TAU;
        let (sin, cos) = libm::sincos(angle);
        let height = if is_top { top(radius) } else { 0.0 };
        [radius * cos, radius * sin, height].map(|number| number as f32)
    };
    let mut triangles: Vec<[[f32; 3]; 3]> = Vec::new();
    for turn in 0..around {
        for ring in 0..across {
            for is_top in [true, false] {
                let [a, b] = [ring, ring + 1].map(|ring| at(ring, turn, is_top));
                let [d, c] = [ring, ring + 1].map(|ring| at(ring, turn + 1, is_top));
                let mut faces = [[a, b, c], [a, c, d]];
                if !is_top {
                    faces.iter_mut().for_each(|face| face.reverse());
                }
                triangles.extend(faces.iter().take(if ring == 0 { 1 } else { 2 }));
            }
        }
        let [a, b] = [turn, turn + 1].map(|turn| at(across, turn, false));
        let [d, c] = [turn, turn + 1].map(|turn| at(across, turn, true));
        triangles.extend([[a, b, c], [a, c, d]]);
    }
    let mut file = vec![0; 80];
    file.extend((triangles.len() as u32).to_le_bytes());
    for triangle in triangles {
        file.extend([0; 12]);
        for number in triangle.as_flattened() {
            file.extend(number.to_le_bytes());
        }
        file.extend([0; 2]);
    }
    file
}

/// Points on the ring of [`ring`], with some noise, as text.
fn points(count: u32) -> Vec<u8> {
    use std::fmt::Write as _;
    let mut text = String::new();
    let mut state = 1_u32;
    let mut random = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        f64::from(state >> 8) / f64::from(1_u32 << 24)
    };
    for _ in 0..count {
        let (a, b) = (TAU * random(), TAU * random());
        let tube = 12.0 * (1.0 + 0.08 * libm::sin(24.0 * a) * libm::sin(3.0 * b)) + 0.1 * random();
        let radius = 30.0 + tube * libm::cos(b);
        let [x, y] = [radius * libm::cos(a), radius * libm::sin(a)];
        writeln!(text, "{x:.4} {y:.4} {:.4}", tube * libm::sin(b)).unwrap();
    }
    text.into_bytes()
}

#[test]
#[ignore = "measures the speed, which needs --release"]
fn scan() {
    measure(Case {
        name: "scan, 400,000 points",
        file: "ring.xyz",
        model: points(400_000),
        others: Vec::new(),
        seconds: 90.0,
        mebibytes: 768,
        shape: LayerShape::Flat,
    });
}

/// The photos of `photos.rs`.
const PHOTOS: [(&str, &[u8]); 20] = [
    ("00.jpg", include_bytes!("../fixtures/photos/00.jpg")),
    ("01.jpg", include_bytes!("../fixtures/photos/01.jpg")),
    ("02.jpg", include_bytes!("../fixtures/photos/02.jpg")),
    ("03.jpg", include_bytes!("../fixtures/photos/03.jpg")),
    ("04.jpg", include_bytes!("../fixtures/photos/04.jpg")),
    ("05.jpg", include_bytes!("../fixtures/photos/05.jpg")),
    ("06.jpg", include_bytes!("../fixtures/photos/06.jpg")),
    ("07.jpg", include_bytes!("../fixtures/photos/07.jpg")),
    ("08.jpg", include_bytes!("../fixtures/photos/08.jpg")),
    ("09.jpg", include_bytes!("../fixtures/photos/09.jpg")),
    ("10.jpg", include_bytes!("../fixtures/photos/10.jpg")),
    ("11.jpg", include_bytes!("../fixtures/photos/11.jpg")),
    ("12.jpg", include_bytes!("../fixtures/photos/12.jpg")),
    ("13.jpg", include_bytes!("../fixtures/photos/13.jpg")),
    ("14.jpg", include_bytes!("../fixtures/photos/14.jpg")),
    ("15.jpg", include_bytes!("../fixtures/photos/15.jpg")),
    ("16.jpg", include_bytes!("../fixtures/photos/16.jpg")),
    ("17.jpg", include_bytes!("../fixtures/photos/17.jpg")),
    ("18.jpg", include_bytes!("../fixtures/photos/18.jpg")),
    ("19.jpg", include_bytes!("../fixtures/photos/19.jpg")),
];

#[test]
#[ignore = "measures the speed, which needs --release"]
fn photos() {
    let others = PHOTOS[1..].iter().map(|(name, content)| NamedFile {
        name: (*name).to_owned(),
        content: Bytes(content.to_vec()),
    });
    measure(Case {
        name: "20 photos",
        file: PHOTOS[0].0,
        model: PHOTOS[0].1.to_vec(),
        others: others.collect(),
        seconds: 120.0,
        mebibytes: 1024,
        shape: LayerShape::Flat,
    });
}

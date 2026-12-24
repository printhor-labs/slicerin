//! From photos of an object to G-code, natively and in wasm.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use serde_json::{Value, json};
use slicerin_engine::{Bytes, ImportModel, NamedFile, PlanObjects, Session, WriteGcode};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

/// Calculated photos of a block of 44 x 30 x 20 mm with a ball on it, up to 40 mm high, from around
/// it. The test `write_photos` of `reconstruct` made them, larger.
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
fn an_object_in_photos_is_printed() {
    let mut files = PHOTOS.iter().map(|(name, content)| NamedFile {
        name: (*name).to_owned(),
        content: Bytes(content.to_vec()),
    });
    let NamedFile { name, content } = files.next().unwrap();
    let request = ImportModel {
        name,
        content,
        others: files.collect(),
        ..ImportModel::default()
    };
    let mut session = Session::default();
    let added = session.run(&request, &()).unwrap();
    assert_eq!(added.objects[0].name, "Photographed object");
    let found = session.call("inspect_object", json!({ "object": 1 }), &());
    let found: Value = found.unwrap();
    let sides = found["size_mm"].as_array().unwrap().iter();
    for (side, real) in sides.zip([44.0, 30.0, 40.0]) {
        assert!((side.as_f64().unwrap() - real).abs() < 1.0, "{found}");
    }
    let photos = &found["scans"][0]["photos"];
    assert_eq!(
        (&photos["used"], &photos["left_out"]),
        (&json!(20), &json!([]))
    );
    assert_eq!(
        (&found["shells"], &found["is_closed"]),
        (&json!(1), &json!(true))
    );

    let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
    let gcode = session.run(&WriteGcode { plan }, &()).unwrap();
    // The same in the browser. Change it only when an algorithm changes on purpose.
    assert_eq!(hash(&gcode.text), 18_327_054_008_641_703_344);
}

//! No file may make the import or a section of its solid panic.
//!
//! # References
//!
//! - [Fuzzing](https://en.wikipedia.org/wiki/Fuzzing)

#![no_main]

use libfuzzer_sys::fuzz_target;
use slicerin_formats::{Limits, import_stl};
use slicerin_kernel::{Frame, Model, Tolerance, Vec3};

fuzz_target!(|bytes: &[u8]| {
    let limits = Limits { max_triangles: 200, max_points: 200 };
    let tolerance = Tolerance::default();
    let Ok(imported) = import_stl(bytes, &limits, &tolerance) else {
        return;
    };
    let Model::Solid(solid) = imported.model else {
        return;
    };
    let _ = solid.defects();
    // Through a vertex, where degenerate cases are.
    let Some(&vertex) = solid.mesh().vertices().first() else {
        return;
    };
    for (origin, normal) in [
        (vertex, Vec3::Z),
        (solid.bounds().center(), Vec3::new(1.0, 2.0, 3.0)),
    ] {
        let plane = Frame::from_normal(origin, normal);
        let _ = plane.map(|plane| solid.section(&plane, &tolerance));
    }
});

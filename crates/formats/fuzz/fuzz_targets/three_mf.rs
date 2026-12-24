//! No archive may make the import panic.
//!
//! # References
//!
//! - [Fuzzing](https://en.wikipedia.org/wiki/Fuzzing)

#![no_main]

use libfuzzer_sys::fuzz_target;
use slicerin_formats::{Limits, import_3mf};
use slicerin_kernel::Tolerance;

fuzz_target!(|bytes: &[u8]| {
    let limits = Limits { max_triangles: 200, max_points: 200 };
    let _ = import_3mf(bytes, &limits, &Tolerance::default());
});

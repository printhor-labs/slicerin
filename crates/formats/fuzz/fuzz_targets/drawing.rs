//! No file may make the import of a drawing, or the area inside its lines, panic.
//!
//! # References
//!
//! - [Fuzzing](https://en.wikipedia.org/wiki/Fuzzing)

#![no_main]

use libfuzzer_sys::fuzz_target;
use slicerin_formats::drawing::is_closed;
use slicerin_formats::import_drawing;
use slicerin_kernel::{Region2, Tolerance};

fuzz_target!(|bytes: &[u8]| {
    let Ok(drawing) = import_drawing(bytes) else {
        return;
    };
    for figure in drawing.figures.iter().take(5) {
        let closed = figure.paths.iter().filter(|path| is_closed(path));
        let closed: Vec<_> = closed.take(20).cloned().collect();
        let _ = Region2::from_loops(&closed, figure.rule, &Tolerance::default());
    }
});

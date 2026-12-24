//! G-code: what the controllers of machines understand.
//!
//! [`write()`] turns a verified program into text, and [`parse`] reads the same commands
//! back, to check the result.
//!
//! # References
//!
//! - [G-code](https://en.wikipedia.org/wiki/G-code)
//! - [Marlin's commands](https://marlinfw.org/meta/gcode/)

mod lower;
mod parse;
mod write;

pub use parse::{Command, Move, ParseError, ParseErrorKind, parse};
pub use write::{Dialect, Retraction, Settings, WriteError, write};

/// Area of the section of a round filament, in mm².
fn filament_area(diameter: f64) -> f64 {
    std::f64::consts::FRAC_PI_4 * diameter * diameter
}

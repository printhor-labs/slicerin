//! G-code: what the controllers of machines understand.
//!
//! [`write()`] turns a verified program into text, and [`parse`] reads the same commands
//! back, to check the result. [`Stream`] sends it to a machine, and [`rehearse`] leaves out
//! filament and heat.
//!
//! # References
//!
//! - [G-code](https://en.wikipedia.org/wiki/G-code)
//! - [Marlin's commands](https://marlinfw.org/meta/gcode/)

mod firmware;
mod lower;
mod parse;
mod rehearse;
mod stream;
mod write;

pub use firmware::FirmwareReport;
pub use parse::{Command, Move, ParseError, ParseErrorKind, parse};
pub use rehearse::{RehearsalError, rehearse};
pub use stream::{Outcome, Protocol, Stream, StreamState};
pub use write::{Dialect, Retraction, Settings, WriteError, write, write_with_lines};

/// Area of the section of a round filament, in mm².
fn filament_area(diameter: f64) -> f64 {
    std::f64::consts::FRAC_PI_4 * diameter * diameter
}

/// The examples of the README are tests too.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

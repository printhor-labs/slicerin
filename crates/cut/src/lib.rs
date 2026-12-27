//! Cutting and engraving sheets with a laser: from outlines to a program.
//!
//! [`plan`] first engraves areas, then draws lines, and at last cuts the outlines. Holes come before
//! the outline around them, because the part may move as soon as it is free.
//!
//! # References
//!
//! - [Laser cutting](https://en.wikipedia.org/wiki/Laser_cutting)
//! - [Laser engraving](https://en.wikipedia.org/wiki/Laser_engraving)

mod plan;
mod settings;

pub use plan::{CutError, Sheet, SheetPart, plan};
pub use settings::{CutProcess, CutSettings, Filled, LaserMachine, SheetSettings};

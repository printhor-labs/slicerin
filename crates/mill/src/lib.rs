//! Milling on three axes: from solids to a program.
//!
//! [`plan`] removes the material around the parts in levels, from the top to the bottom:
//!
//! 1. At each level, [`Shadow`](shadow) says where the parts are, seen from above. The cutter may
//!    not go nearer to them than its radius.
//! 2. What is left to clear gets rings, each one a step inside of the one before, and at last the
//!    contour of the part. The cutter goes down along its way, on a ramp.
//! 3. A drill makes the holes that have its diameter.
//! 4. Another cutter finishes the surface, along lines of equal height or in parallel lines.
//!
//! # References
//!
//! - [Milling (machining)](https://en.wikipedia.org/wiki/Milling_(machining))
//! - M. Held (1991), *On the Computational Geometry of Pocket Machining*,
//!   [doi:10.1007/3-540-54103-9](https://doi.org/10.1007/3-540-54103-9)

mod adaptive;
mod finish;
mod holes;
mod plan;
mod settings;
mod shadow;
mod way;

pub use plan::{MillError, MillInput, MillPart, MillPlan, plan};
pub use settings::{
    ClearingPattern, CutterSettings, DrillSettings, FinishPattern, FinisherSettings, MillMachine,
    MillProcess, MillSettings, RotaryAxes, RotaryPlace, RotarySettings, StockSettings, WorkOrigin,
};

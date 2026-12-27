//! Morphology and manufacturing engine: what a tool covers, adds or removes.

mod curve_offset;
mod cutter;
mod detail;
mod edge_finish;
mod faces;
mod height_field;
mod lattice;
mod material_field;
mod nesting;
mod obstacles;
mod offset_bound;
mod path_sweep;
mod region_offset;
mod reshape;
mod side;
mod smoothing;
mod solid_offset;
mod swept_solid;
mod thread;
mod tool_body;

pub use curve_offset::CurveOffset;
pub use cutter::{Cutter, CutterSurface};
pub use edge_finish::{EdgeKind, Finish, SharpLine};
pub use faces::SolidFace;
pub use height_field::{Bite, Ceiling, HeightField, SeenFrom};
pub use lattice::{Approximated, Lattice, LatticeKind};
pub use material_field::MaterialField;
pub use nesting::{Footprint, Sheet};
pub use obstacles::{Contact, Obstacles};
pub use path_sweep::Sweep;
pub use region_offset::Join;
pub use reshape::Deformation;
pub use side::FaceSpot;
pub use thread::Thread;
pub use tool_body::{ToolBody, ToolMotion, ToolPose};

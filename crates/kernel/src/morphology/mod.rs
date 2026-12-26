//! Morphology and manufacturing engine: what a tool covers, adds or removes.

mod curve_offset;
mod detail;
mod edge_finish;
mod faces;
mod lattice;
mod offset_bound;
mod path_sweep;
mod region_offset;
mod reshape;
mod side;
mod smoothing;
mod solid_offset;
mod swept_solid;
mod thread;

pub use curve_offset::CurveOffset;
pub use edge_finish::{EdgeKind, Finish, SharpLine};
pub use faces::SolidFace;
pub use lattice::{Approximated, Lattice, LatticeKind};
pub use path_sweep::Sweep;
pub use region_offset::Join;
pub use reshape::Deformation;
pub use side::FaceSpot;
pub use thread::Thread;

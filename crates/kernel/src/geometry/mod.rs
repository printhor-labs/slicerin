//! Geometry engine: curves, paths, regions and solids, with their evaluation and measures.

mod cloud;
mod curve;
mod fit;
mod fit_bezier;
mod fold;
mod path;
pub(crate) mod region;
mod sliver;
mod solid;
mod surface;
mod svg;
mod trace;

pub use cloud::PointCloud;
pub use curve::{
    Arc2, Arc3, Bezier, Curve, Curve2, Curve3, InvalidNurbs, Line, Nurbs, PlanarCurve, Sample,
};
pub(crate) use curve::{algorithms, enclosure};
pub use fit::FittedPath;
pub(crate) use fold::divide;
pub use path::{InvalidPath, Path2};
pub use region::{Part, Region2};
pub use solid::{Assembled, Defect, Mesh, Model, PackedSolid, Repairs, Solid, SolidError};
pub(crate) use surface::{NO_SURFACE, Surfaces};
pub use surface::{NurbsSurface, Surface};
pub use svg::{path_data, to_svg};
pub(crate) use trace::Trace;

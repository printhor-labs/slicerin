//! Geometry engine: curves, paths, regions and solids, with their evaluation and measures.

mod cloud;
mod curve;
mod fit;
mod path;
pub(crate) mod region;
mod solid;
mod svg;

pub use cloud::PointCloud;
pub use curve::{
    Arc2, Arc3, Bezier, Curve, Curve2, Curve3, InvalidNurbs, Line, Nurbs, PlanarCurve, Sample,
};
pub(crate) use curve::{algorithms, enclosure};
pub use fit::FittedPath;
pub use path::{InvalidPath, Path2};
pub use region::{Part, Region2};
pub use solid::{Assembled, Defect, Mesh, Model, Repairs, Solid, SolidError};
pub use svg::{path_data, to_svg};

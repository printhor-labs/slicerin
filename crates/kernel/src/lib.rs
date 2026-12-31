//! The geometry kernel shared by every Slicerin process.
//!
//! This crate knows nothing about machines, file formats or user interfaces.
//!
//! # Modules
//!
//! Each module is one engine with one responsibility. An engine adds its operations
//! to the common types, so `region.offset(..)` belongs to morphology and
//! `region.union(..)` to booleans. All public items are exported here.
//!
//! ```text
//! kinematics             speed along a path, within the limits of a machine
//! morphology             offsets
//! boolean    distance    operations on regions, sections; inside and outside
//! geometry               curves, paths, regions, solids
//! spatial                finds the shapes that may touch
//! primitives             points, vectors, transforms, tolerances
//! numeric    topology    exact numbers and predicates; connectivity
//! ```
//!
//! A module only uses modules below it. The test `layers` checks this.
//!
//! # Conventions
//!
//! - Lengths are in millimetres and angles in radians.
//! - Coordinates are `f64` in a right-handed system with Z pointing up.
//! - Rotations are unit complex numbers in the plane and unit quaternions in space.
//! - Region boundaries keep material on their left: outer loops run
//!   counter-clockwise and holes run clockwise.
//! - Operations that have no answer for some inputs, such as normalising a zero
//!   vector, return an `Option` or a `Result`. Coordinates are expected to be
//!   finite; NaN and infinity propagate as in ordinary `f64` arithmetic.
//! - Decisions about what is inside, connected or crossing are exact. Results are
//!   rounded to `f64` when they are returned.
//! - Methods that approximate take the largest error allowed, in millimetres.
//! - Functions whose result could differ between native and wasm builds, such as
//!   `sin`, come from `libm`.

mod boolean;
mod distance;
mod geometry;
mod kinematics;
mod morphology;
mod numeric;
mod primitives;
mod spatial;
mod topology;

#[cfg(test)]
mod arrangement_tests;
#[cfg(test)]
mod region_tests;
#[cfg(test)]
mod section_tests;
#[cfg(test)]
mod solid_boolean_tests;
#[cfg(test)]
mod solid_creation_tests;
#[cfg(test)]
mod solid_exactness_tests;
#[cfg(test)]
mod solid_face_tests;
#[cfg(test)]
mod solid_selection_tests;
#[cfg(test)]
mod solid_shaping_tests;
#[cfg(test)]
mod solid_tests;
#[cfg(test)]
mod testing;

pub use boolean::{HatchLine, Measured, Note, NoteKind, RegionError, Resolved};
pub use distance::{Locator, MiddleLine, NearSurface, Outline, Stretch, SurfacePoint, Tops};
pub use geometry::{
    Arc2, Arc3, Assembled, Bezier, Curve, Curve2, Curve3, Defect, FittedPath, InvalidNurbs,
    InvalidPath, Line, Mesh, Model, Nurbs, NurbsSurface, PackedSolid, Part, Path2, PlanarCurve,
    PointCloud, Region2, Repairs, Sample, Solid, SolidError, Surface, path_data, to_svg,
};
pub use kinematics::{
    Certificate, HeadAxes, JointLeg, JointLimits, JointPhase, JointPlan, KinematicsError, Leg,
    MotionLimits, Phase, RotaryAxis, RotaryTable, SpeedPlan, TableMotion, TablePosition,
    TiltingHead, plan_joints, plan_speed,
};
pub use morphology::{
    Approximated, Bite, Ceiling, Contact, CurveOffset, Cutter, CutterSurface, Deformation,
    DistanceGrid, EdgeKind, FaceSpot, Finish, Flattened, Footprint, HeightField, Hole, HoleKind,
    Join, Lattice, LatticeKind, LayerField, LayerLimits, Lifted, MaterialField, Mended,
    NozzleShape, Obstacles, Overhang, Printed, SeenFrom, SharpLine, Sheet, SolidFace, SurfacePatch,
    Sweep, Thread, ToolBody, ToolMotion, ToolPose, Touch,
};
pub use numeric::{Exact, Interval, Orientation};
pub use primitives::{
    Affine2, Affine3, Bounds2, Bounds3, ExactPlane, ExactPoint2, ExactPoint3, ExactRotation2,
    ExactRotation3, Frame, InfiniteLine, Intersection, InvalidTolerance, Plane, Point, Point2,
    Point3, Rotation2, Rotation3, Tolerance, Vec2, Vec3, Vector, orientation,
};
pub use spatial::{Near, PointTree};
pub use topology::{DefectKind, FillRule, Location};

/// The examples of the README are tests too.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

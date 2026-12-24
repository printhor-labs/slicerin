//! The vocabulary of the kernel: points, vectors, transforms and tolerances.

mod bounds;
pub(crate) mod exact;
mod frame;
mod infinite_line;
mod orientation;
mod point;
mod rotation;
mod space;
mod tolerance;
mod transform;
mod vector;

pub use bounds::{Bounds2, Bounds3};
pub use exact::{ExactPlane, ExactPoint2, ExactPoint3, ExactRotation2, ExactRotation3};
pub use frame::{Frame, Plane};
pub use infinite_line::{InfiniteLine, Intersection};
pub use orientation::orientation;
pub use point::{Point2, Point3};
pub use rotation::{Rotation2, Rotation3};
pub(crate) use space::Axes;
pub use space::{Point, Vector};
pub use tolerance::{InvalidTolerance, Tolerance};
pub use transform::{Affine2, Affine3};
pub use vector::{Vec2, Vec3};

//! Points on the surface of an object, as a scanner measures them.

use crate::primitives::{Affine3, Bounds3, Point3, Vec3};

/// Points that were measured on a surface. They say nothing about what lies between them, so a
/// cloud is not a [`Model`](super::Model) until its surface is reconstructed.
///
/// # References
///
/// - [Point cloud](https://en.wikipedia.org/wiki/Point_cloud)
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PointCloud {
    /// The points, in mm.
    pub points: Vec<Point3>,
    /// For each point, the direction that the surface looks to there, with any length. Empty if
    /// it is not known.
    pub normals: Vec<Vec3>,
}

impl PointCloud {
    /// The smallest box with all points, or `None` if there are none.
    pub fn bounds(&self) -> Option<Bounds3> {
        Bounds3::from_points(self.points.iter().copied())
    }

    /// The cloud after a movement, a rotation or a scale that is the same in all directions. Other
    /// transforms would give wrong normals.
    #[must_use]
    pub fn transformed(&self, transform: Affine3) -> Self {
        Self {
            points: self.points.iter().map(|&p| transform * p).collect(),
            normals: self.normals.iter().map(|&n| transform * n).collect(),
        }
    }
}

//! Positions.

use serde::{Deserialize, Serialize};
use std::ops::{Add, AddAssign, Sub, SubAssign};

use crate::primitives::{Vec2, Vec3};

/// A position in the plane, in millimetres.
///
/// Points and vectors are different types, so only operations with a geometric
/// meaning compile: the difference of two points is a vector, and a point plus a
/// vector is a point.
///
/// ```
/// use slicerin_kernel::{Point2, Vec2};
///
/// let start = Point2::new(1.0, 2.0);
/// let end = start + Vec2::new(3.0, 0.0);
/// assert_eq!(end - start, Vec2::new(3.0, 0.0));
/// ```
///
/// The sum of two points depends on where the origin is, so it does not exist:
///
/// ```compile_fail,E0369
/// use slicerin_kernel::Point2;
///
/// let sum = Point2::new(1.0, 2.0) + Point2::new(3.0, 0.0);
/// ```
///
/// # References
///
/// - [Affine space](https://en.wikipedia.org/wiki/Affine_space)
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Point2 {
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
}

/// A position in space, in millimetres.
///
/// As with [`Point2`], two points cannot be added:
///
/// ```compile_fail,E0369
/// use slicerin_kernel::Point3;
///
/// let sum = Point3::new(1.0, 2.0, 3.0) + Point3::new(3.0, 0.0, 0.0);
/// ```
///
/// # References
///
/// - [Affine space](https://en.wikipedia.org/wiki/Affine_space)
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Point3 {
    /// X coordinate.
    pub x: f64,
    /// Y coordinate.
    pub y: f64,
    /// Z coordinate.
    pub z: f64,
}

/// Implements the operations of an affine space, coordinate by coordinate.
macro_rules! impl_affine_space {
    ($Point:ident, $Vector:ident, $($axis:ident),+) => {
        impl Sub for $Point {
            type Output = $Vector;
            fn sub(self, other: Self) -> $Vector {
                $Vector { $($axis: self.$axis - other.$axis),+ }
            }
        }

        impl Add<$Vector> for $Point {
            type Output = Self;
            fn add(self, vector: $Vector) -> Self {
                Self { $($axis: self.$axis + vector.$axis),+ }
            }
        }

        impl Sub<$Vector> for $Point {
            type Output = Self;
            fn sub(self, vector: $Vector) -> Self {
                Self { $($axis: self.$axis - vector.$axis),+ }
            }
        }

        impl AddAssign<$Vector> for $Point {
            fn add_assign(&mut self, vector: $Vector) {
                *self = *self + vector;
            }
        }

        impl SubAssign<$Vector> for $Point {
            fn sub_assign(&mut self, vector: $Vector) {
                *self = *self - vector;
            }
        }

        impl $Point {
            /// Distance to another point, `‖q - p‖`, in mm.
            ///
            /// # References
            ///
            /// - [Euclidean distance](https://en.wikipedia.org/wiki/Euclidean_distance)
            pub fn distance(self, other: Self) -> f64 {
                (other - self).norm()
            }

            /// Point at parameter `t` of the segment from here to `end`:
            /// `(1 - t) p + t q`.
            ///
            /// This form returns both ends exactly at `t = 0` and `t = 1`, unlike
            /// `p + t (q - p)`. Values of `t` outside `[0, 1]` extrapolate.
            ///
            /// # References
            ///
            /// - [Linear interpolation](https://en.wikipedia.org/wiki/Linear_interpolation)
            pub fn lerp(self, end: Self, t: f64) -> Self {
                Self { $($axis: (1.0 - t) * self.$axis + t * end.$axis),+ }
            }

            /// The point halfway to another point, `(p + q) / 2`.
            ///
            /// # References
            ///
            /// - [Midpoint](https://en.wikipedia.org/wiki/Midpoint)
            pub fn midpoint(self, other: Self) -> Self {
                Self { $($axis: f64::midpoint(self.$axis, other.$axis)),+ }
            }

            /// The point opposite to this one, with `center` in the middle:
            /// `c + (c - p)`.
            ///
            /// # References
            ///
            /// - [Point reflection](https://en.wikipedia.org/wiki/Point_reflection)
            pub fn mirrored_through(self, center: Self) -> Self {
                center + (center - self)
            }

            /// Whether both points are at most `tolerance` mm apart. False for NaN.
            pub fn is_close(self, other: Self, tolerance: f64) -> bool {
                self.distance(other) <= tolerance
            }

            /// The mean position of some points, or `None` if there are none.
            ///
            /// This is not the centroid of the polygon or solid that they enclose.
            ///
            /// # References
            ///
            /// - [Centroid](https://en.wikipedia.org/wiki/Centroid#Of_a_finite_set_of_points)
            pub fn mean(points: impl IntoIterator<Item = Self>) -> Option<Self> {
                let mut points = points.into_iter();
                // Adding differences from the first point keeps the numbers small.
                let first = points.next()?;
                let (sum, count) = points.fold(($Vector::ZERO, 1.0), |(sum, count), point| {
                    (sum + (point - first), count + 1.0)
                });
                Some(first + sum / count)
            }
        }
    };
}

impl_affine_space!(Point2, Vec2, x, y);
impl_affine_space!(Point3, Vec3, x, y, z);

impl Point2 {
    /// The point with all coordinates zero.
    pub const ORIGIN: Self = Self::new(0.0, 0.0);

    /// Creates a point from its coordinates.
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }
}

impl Point3 {
    /// The point with all coordinates zero.
    pub const ORIGIN: Self = Self::new(0.0, 0.0, 0.0);

    /// Creates a point from its coordinates.
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;

    #[test]
    fn distance_matches_pythagorean_triples() {
        assert_eq!(Point2::new(1.0, 1.0).distance(Point2::new(4.0, 5.0)), 5.0);
        let p = Point3::new(1.0, 1.0, 1.0);
        assert_eq!(p.distance(Point3::new(3.0, 4.0, 7.0)), 7.0);
    }

    #[test]
    fn the_mean_of_no_points_does_not_exist() {
        assert_eq!(Point2::mean([]), None);
        let corners = [(0.0, 0.0), (4.0, 0.0), (4.0, 2.0), (0.0, 2.0)];
        let mean = Point2::mean(corners.map(|(x, y)| Point2::new(x, y)));
        assert_eq!(mean, Some(Point2::new(2.0, 1.0)));
    }

    #[test]
    fn mirroring_puts_the_center_in_the_middle() {
        let (p, center) = (Point3::new(1.0, 2.0, 3.0), Point3::new(0.0, 5.0, 3.0));
        let mirrored = p.mirrored_through(center);
        assert_eq!(mirrored, Point3::new(-1.0, 8.0, 3.0));
        assert_eq!(p.midpoint(mirrored), center);
        assert!(p.is_close(p, 0.0));
        assert!(!p.is_close(center, 3.0));
    }

    proptest! {
        #[test]
        fn difference_leads_from_one_point_to_the_other(
            p in point2(), q in point2(), r in point3(), s in point3(),
        ) {
            assert_close!(p + (q - p), q, 1e-12);
            assert_close!(r + (s - r), s, 1e-12);
            assert_close!(q - (q - p), p, 1e-12);
        }

        #[test]
        fn lerp_is_exact_at_both_ends(p in point3(), q in point3()) {
            prop_assert_eq!(p.lerp(q, 0.0), p);
            prop_assert_eq!(p.lerp(q, 1.0), q);
        }

        #[test]
        fn lerp_divides_the_distance(p in point2(), q in point2(), t in 0.0..1.0) {
            assert_close!(p.distance(p.lerp(q, t)), t * p.distance(q), 1e-11);
        }
    }
}

//! What plane and space have in common, so that curves can be written once for
//! both.

use std::fmt::Debug;
use std::ops::{Add, Div, Mul, Neg, Sub};

use crate::primitives::{Point2, Point3, Vec2, Vec3};

/// A displacement in the plane or in space.
///
/// # References
///
/// - [Vector space](https://en.wikipedia.org/wiki/Vector_space)
pub trait Vector:
    Copy
    + Debug
    + PartialEq
    + Add<Output = Self>
    + Sub<Output = Self>
    + Neg<Output = Self>
    + Mul<f64, Output = Self>
    + Div<f64, Output = Self>
{
    /// The zero vector.
    const ZERO: Self;

    /// Dot product, in mm².
    fn dot(self, other: Self) -> f64;

    /// Length, in mm.
    fn norm(self) -> f64;

    /// Unit vector with the same direction, or `None` if there is none.
    fn normalized(self) -> Option<Self>;
}

/// A position in the plane or in space.
///
/// # References
///
/// - [Affine space](https://en.wikipedia.org/wiki/Affine_space)
pub trait Point:
    Copy
    + Debug
    + PartialEq
    + Sub<Output = Self::Vector>
    + Add<Self::Vector, Output = Self>
    + Sub<Self::Vector, Output = Self>
{
    /// The displacement between two points.
    type Vector: Vector;

    /// The point with all coordinates zero.
    const ORIGIN: Self;

    /// Distance to another point, in mm.
    fn distance(self, other: Self) -> f64;

    /// Point at parameter `t` of the segment from here to `end`, exact at both
    /// ends.
    fn lerp(self, end: Self, t: f64) -> Self;

    /// Whether no coordinate is infinite or NaN.
    fn is_finite(self) -> bool;
}

/// Something with `N` coordinates.
pub(crate) trait Axes<const N: usize>: Point {
    /// The coordinates, in order.
    fn axes(self) -> [f64; N];
}

/// Implements the traits with the methods that the types already have.
macro_rules! impl_space {
    ($Point:ident, $Vector:ident, $size:literal, $($axis:ident),+) => {
        impl Axes<$size> for $Point {
            fn axes(self) -> [f64; $size] {
                [$(self.$axis),+]
            }
        }

        impl Vector for $Vector {
            const ZERO: Self = $Vector::ZERO;
            fn dot(self, other: Self) -> f64 {
                $Vector::dot(self, other)
            }
            fn norm(self) -> f64 {
                $Vector::norm(self)
            }
            fn normalized(self) -> Option<Self> {
                $Vector::normalized(self)
            }
        }

        impl Point for $Point {
            type Vector = $Vector;
            const ORIGIN: Self = $Point::ORIGIN;
            fn distance(self, other: Self) -> f64 {
                $Point::distance(self, other)
            }
            fn lerp(self, end: Self, t: f64) -> Self {
                $Point::lerp(self, end, t)
            }
            fn is_finite(self) -> bool {
                $(self.$axis.is_finite())&&+
            }
        }
    };
}

impl_space!(Point2, Vec2, 2, x, y);
impl_space!(Point3, Vec3, 3, x, y, z);

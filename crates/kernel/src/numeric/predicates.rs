//! Adaptive predicates.

use std::cmp::Ordering;

use robust::{Coord, Coord3D, orient2d, orient3d};

/// The direction in which a path of three points turns.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Orientation {
    /// The path turns left.
    CounterClockwise,
    /// The path turns right.
    Clockwise,
    /// The points lie on one line, or some of them coincide.
    Collinear,
}

impl Orientation {
    /// The orientation with the sign of a cross product.
    fn from_sign(value: f64) -> Self {
        value.partial_cmp(&0.0).map_or(Self::Collinear, Self::from)
    }

    /// The orientation after exchanging two points.
    pub fn reversed(self) -> Self {
        match self {
            Self::CounterClockwise => Self::Clockwise,
            Self::Clockwise => Self::CounterClockwise,
            Self::Collinear => Self::Collinear,
        }
    }
}

impl From<Ordering> for Orientation {
    /// The orientation whose cross product compares with zero like this.
    fn from(sign: Ordering) -> Self {
        match sign {
            Ordering::Greater => Self::CounterClockwise,
            Ordering::Less => Self::Clockwise,
            Ordering::Equal => Self::Collinear,
        }
    }
}

/// The sign of `(b - a) × (c - a)`, exact for the given coordinates `[x, y]`.
///
/// # References
///
/// - J. R. Shewchuk (1997), *Adaptive Precision Floating-Point Arithmetic and Fast
///   Robust Geometric Predicates*,
///   [doi:10.1007/PL00009321](https://doi.org/10.1007/PL00009321)
pub(crate) fn orientation_2d(a: [f64; 2], b: [f64; 2], c: [f64; 2]) -> Orientation {
    let coord = |[x, y]: [f64; 2]| Coord { x, y };
    Orientation::from_sign(orient2d(coord(a), coord(b), coord(c)))
}

/// Whether `d` is above (`Greater`), on or below the plane through `a`, `b` and `c`,
/// which run counter-clockwise when seen from above. It is the sign of
/// `((b - a) × (c - a)) · (d - a)`, exact for the given coordinates.
///
/// # References
///
/// - J. R. Shewchuk (1997), *Adaptive Precision Floating-Point Arithmetic and Fast
///   Robust Geometric Predicates*,
///   [doi:10.1007/PL00009321](https://doi.org/10.1007/PL00009321)
pub(crate) fn orientation_3d(a: [f64; 3], b: [f64; 3], c: [f64; 3], d: [f64; 3]) -> Ordering {
    let coord = |[x, y, z]: [f64; 3]| Coord3D { x, y, z };
    // The library gives a positive number below the plane.
    let volume = orient3d(coord(a), coord(b), coord(c), coord(d));
    0.0_f64.partial_cmp(&volume).unwrap_or(Ordering::Equal)
}

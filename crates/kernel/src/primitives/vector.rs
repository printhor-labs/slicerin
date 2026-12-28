//! Displacements and directions.

use serde::{Deserialize, Serialize};
use std::ops::{Add, AddAssign, Div, Mul, Neg, Sub, SubAssign};

/// A displacement or direction in the plane, in millimetres.
///
/// # References
///
/// - [Euclidean vector](https://en.wikipedia.org/wiki/Euclidean_vector)
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Vec2 {
    /// Component along X.
    pub x: f64,
    /// Component along Y.
    pub y: f64,
}

/// A displacement or direction in space, in millimetres.
///
/// # References
///
/// - [Euclidean vector](https://en.wikipedia.org/wiki/Euclidean_vector)
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Vec3 {
    /// Component along X.
    pub x: f64,
    /// Component along Y.
    pub y: f64,
    /// Component along Z.
    pub z: f64,
}

/// Implements the operators of a vector space and other operations that work
/// component by component.
macro_rules! impl_vector_space {
    ($Vector:ident, $($axis:ident),+) => {
        impl Add for $Vector {
            type Output = Self;
            fn add(self, other: Self) -> Self {
                Self { $($axis: self.$axis + other.$axis),+ }
            }
        }

        impl Sub for $Vector {
            type Output = Self;
            fn sub(self, other: Self) -> Self {
                Self { $($axis: self.$axis - other.$axis),+ }
            }
        }

        impl Neg for $Vector {
            type Output = Self;
            fn neg(self) -> Self {
                Self { $($axis: -self.$axis),+ }
            }
        }

        impl Mul<f64> for $Vector {
            type Output = Self;
            fn mul(self, factor: f64) -> Self {
                Self { $($axis: self.$axis * factor),+ }
            }
        }

        impl Mul<$Vector> for f64 {
            type Output = $Vector;
            fn mul(self, vector: $Vector) -> $Vector {
                vector * self
            }
        }

        impl Div<f64> for $Vector {
            type Output = Self;
            fn div(self, divisor: f64) -> Self {
                Self { $($axis: self.$axis / divisor),+ }
            }
        }

        impl AddAssign for $Vector {
            fn add_assign(&mut self, other: Self) {
                *self = *self + other;
            }
        }

        impl SubAssign for $Vector {
            fn sub_assign(&mut self, other: Self) {
                *self = *self - other;
            }
        }

        impl $Vector {
            /// Sum of the sizes of the components, in mm: the distance covered when
            /// moving along one axis at a time.
            ///
            /// # References
            ///
            /// - [Taxicab geometry](https://en.wikipedia.org/wiki/Taxicab_geometry)
            pub fn taxicab_norm(self) -> f64 {
                [$(self.$axis.abs()),+].into_iter().sum()
            }

            /// Size of the largest component, in mm.
            ///
            /// # References
            ///
            /// - [Uniform norm](https://en.wikipedia.org/wiki/Uniform_norm)
            pub fn max_norm(self) -> f64 {
                [$(self.$axis.abs()),+].into_iter().fold(0.0, f64::max)
            }

            /// The size of each component.
            pub fn abs(self) -> Self {
                Self { $($axis: self.$axis.abs()),+ }
            }

            /// The smaller of both vectors in each component.
            pub fn min(self, other: Self) -> Self {
                Self { $($axis: self.$axis.min(other.$axis)),+ }
            }

            /// The larger of both vectors in each component.
            pub fn max(self, other: Self) -> Self {
                Self { $($axis: self.$axis.max(other.$axis)),+ }
            }

            /// Multiplies each component by its own factor.
            ///
            /// # References
            ///
            /// - [Hadamard product](https://en.wikipedia.org/wiki/Hadamard_product_(matrices))
            pub fn scaled(self, factors: Self) -> Self {
                Self { $($axis: self.$axis * factors.$axis),+ }
            }

            /// Whether both vectors differ by at most `tolerance` mm in length and
            /// direction together, `‖a - b‖ ≤ tolerance`. False for NaN.
            pub fn is_close(self, other: Self, tolerance: f64) -> bool {
                (self - other).norm() <= tolerance
            }

            /// Part of this vector perpendicular to `direction`: what
            /// [`projected_onto`](Self::projected_onto) leaves out.
            ///
            /// Returns `None` if `direction` cannot be normalised.
            ///
            /// # References
            ///
            /// - [Vector projection](https://en.wikipedia.org/wiki/Vector_projection)
            pub fn rejected_from(self, direction: Self) -> Option<Self> {
                Some(self - self.projected_onto(direction)?)
            }
        }
    };
}

impl_vector_space!(Vec2, x, y);
impl_vector_space!(Vec3, x, y, z);

impl Vec2 {
    /// The zero vector.
    pub const ZERO: Self = Self::new(0.0, 0.0);
    /// The unit vector along X.
    pub const X: Self = Self::new(1.0, 0.0);
    /// The unit vector along Y.
    pub const Y: Self = Self::new(0.0, 1.0);

    /// Creates a vector from its components.
    pub const fn new(x: f64, y: f64) -> Self {
        Self { x, y }
    }

    /// Dot product: `a · b = aₓbₓ + a_y b_y = ‖a‖ ‖b‖ cos θ`, in mm².
    ///
    /// # References
    ///
    /// - [Dot product](https://en.wikipedia.org/wiki/Dot_product)
    pub fn dot(self, other: Self) -> f64 {
        self.x * other.x + self.y * other.y
    }

    /// Z component of the cross product: `aₓb_y - a_y bₓ = ‖a‖ ‖b‖ sin θ`, in mm².
    ///
    /// It is the signed area of the parallelogram spanned by both vectors,
    /// positive when `other` is counter-clockwise from `self`. To decide on which
    /// side of a line a point lies, use [`orientation`](crate::orientation()),
    /// whose sign is exact.
    ///
    /// # References
    ///
    /// - [Cross product](https://en.wikipedia.org/wiki/Cross_product)
    pub fn cross(self, other: Self) -> f64 {
        self.x * other.y - self.y * other.x
    }

    /// Squared length, `v · v`, in mm².
    ///
    /// # References
    ///
    /// - [Norm](https://en.wikipedia.org/wiki/Norm_(mathematics)#Euclidean_norm)
    pub fn norm_squared(self) -> f64 {
        self.dot(self)
    }

    /// Length, `‖v‖ = √(x² + y²)`, in mm.
    ///
    /// Uses `hypot`, so the squares neither overflow nor underflow.
    ///
    /// # References
    ///
    /// - [Pythagorean addition](https://en.wikipedia.org/wiki/Pythagorean_addition)
    pub fn norm(self) -> f64 {
        hypot(self.x, self.y)
    }

    /// Unit vector with the same direction, `v / ‖v‖`.
    ///
    /// Returns `None` if the length is zero, too small to divide by accurately
    /// (below about 1e-308 mm), or not finite.
    ///
    /// # References
    ///
    /// - [Unit vector](https://en.wikipedia.org/wiki/Unit_vector)
    pub fn normalized(self) -> Option<Self> {
        let norm = self.norm();
        norm.is_normal().then(|| self / norm)
    }

    /// Component of this vector along `direction`: `(v · d̂) d̂`, where
    /// `d̂ = d / ‖d‖`.
    ///
    /// Returns `None` if `direction` cannot be normalised.
    ///
    /// # References
    ///
    /// - [Vector projection](https://en.wikipedia.org/wiki/Vector_projection)
    pub fn projected_onto(self, direction: Self) -> Option<Self> {
        let unit = direction.normalized()?;
        Some(unit * self.dot(unit))
    }

    /// This vector turned a quarter turn counter-clockwise: `(-y, x)`, the product
    /// with the imaginary unit. Exact.
    ///
    /// Applied to a tangent, it gives the normal on the material side.
    ///
    /// # References
    ///
    /// - [Complex number](https://en.wikipedia.org/wiki/Complex_number)
    pub fn perpendicular(self) -> Self {
        Self::new(-self.y, self.x)
    }

    /// Angle from X to this vector in radians, in `(-π, π]`, positive
    /// counter-clockwise. Zero for the zero vector.
    ///
    /// # References
    ///
    /// - [Atan2](https://en.wikipedia.org/wiki/Atan2)
    pub fn angle(self) -> f64 {
        libm::atan2(self.y, self.x)
    }

    /// Angle from this vector to `other` in radians, in `[-π, π]`, positive
    /// counter-clockwise: `atan2(a × b, a · b)`. Zero if a vector is zero.
    ///
    /// Unlike the arccosine of the dot product, it keeps its precision for nearly
    /// parallel vectors, and it knows the direction of the turn.
    ///
    /// # References
    ///
    /// - [Atan2](https://en.wikipedia.org/wiki/Atan2)
    pub fn angle_to(self, other: Self) -> f64 {
        libm::atan2(self.cross(other), self.dot(other))
    }
}

impl Vec3 {
    /// The zero vector.
    pub const ZERO: Self = Self::new(0.0, 0.0, 0.0);
    /// The unit vector along X.
    pub const X: Self = Self::new(1.0, 0.0, 0.0);
    /// The unit vector along Y.
    pub const Y: Self = Self::new(0.0, 1.0, 0.0);
    /// The unit vector along Z.
    pub const Z: Self = Self::new(0.0, 0.0, 1.0);

    /// Creates a vector from its components.
    pub const fn new(x: f64, y: f64, z: f64) -> Self {
        Self { x, y, z }
    }

    /// Dot product: `a · b = aₓbₓ + a_y b_y + a_z b_z = ‖a‖ ‖b‖ cos θ`, in mm².
    ///
    /// # References
    ///
    /// - [Dot product](https://en.wikipedia.org/wiki/Dot_product)
    pub fn dot(self, other: Self) -> f64 {
        self.x * other.x + self.y * other.y + self.z * other.z
    }

    /// Cross product, perpendicular to both vectors by the right-hand rule. Its
    /// length, `‖a‖ ‖b‖ sin θ`, is the area of the parallelogram they span, in
    /// mm².
    ///
    /// # References
    ///
    /// - [Cross product](https://en.wikipedia.org/wiki/Cross_product)
    pub fn cross(self, other: Self) -> Self {
        Self::new(
            self.y * other.z - self.z * other.y,
            self.z * other.x - self.x * other.z,
            self.x * other.y - self.y * other.x,
        )
    }

    /// Squared length, `v · v`, in mm².
    ///
    /// # References
    ///
    /// - [Norm](https://en.wikipedia.org/wiki/Norm_(mathematics)#Euclidean_norm)
    pub fn norm_squared(self) -> f64 {
        self.dot(self)
    }

    /// Length, `‖v‖ = √(x² + y² + z²)`, in mm.
    ///
    /// Uses `hypot` twice, so the squares neither overflow nor underflow.
    ///
    /// # References
    ///
    /// - [Pythagorean addition](https://en.wikipedia.org/wiki/Pythagorean_addition)
    pub fn norm(self) -> f64 {
        hypot(hypot(self.x, self.y), self.z)
    }

    /// Unit vector with the same direction, `v / ‖v‖`.
    ///
    /// Returns `None` if the length is zero, too small to divide by accurately
    /// (below about 1e-308 mm), or not finite.
    ///
    /// # References
    ///
    /// - [Unit vector](https://en.wikipedia.org/wiki/Unit_vector)
    pub fn normalized(self) -> Option<Self> {
        let norm = self.norm();
        norm.is_normal().then(|| self / norm)
    }

    /// Component of this vector along `direction`: `(v · d̂) d̂`, where
    /// `d̂ = d / ‖d‖`.
    ///
    /// Returns `None` if `direction` cannot be normalised.
    ///
    /// # References
    ///
    /// - [Vector projection](https://en.wikipedia.org/wiki/Vector_projection)
    pub fn projected_onto(self, direction: Self) -> Option<Self> {
        let unit = direction.normalized()?;
        Some(unit * self.dot(unit))
    }

    /// Angle between two vectors in radians, in `[0, π]`: `atan2(‖a × b‖, a · b)`.
    /// Zero if a vector is zero.
    ///
    /// Unlike the arccosine of the dot product, it keeps its precision for nearly
    /// parallel vectors.
    ///
    /// # References
    ///
    /// - [Atan2](https://en.wikipedia.org/wiki/Atan2)
    pub fn angle_to(self, other: Self) -> f64 {
        libm::atan2(self.cross(other).norm(), self.dot(other))
    }

    /// The vector whose projections on three directions are given: `v · nᵢ = dᵢ`.
    ///
    /// It is `Σ dᵢ (nⱼ × nₖ) / (n₁ · (n₂ × n₃))`. Returns `None` if the directions are almost
    /// in one plane.
    ///
    /// # References
    ///
    /// - [Cramer's rule](https://en.wikipedia.org/wiki/Cramer%27s_rule)
    pub fn from_projections(directions: [Self; 3], lengths: [f64; 3]) -> Option<Self> {
        let [a, b, c] = directions;
        let volume = a.dot(b.cross(c));
        let sum = b.cross(c) * lengths[0] + c.cross(a) * lengths[1] + a.cross(b) * lengths[2];
        (volume.abs() > 1e-9 * a.norm() * b.norm() * c.norm()).then(|| sum / volume)
    }

    /// A unit vector perpendicular to this one. Which one is deterministic, but
    /// otherwise arbitrary.
    ///
    /// It is the cross product with the axis of the smallest component, which is
    /// never close to parallel. Returns `None` if this vector cannot be normalised.
    ///
    /// # References
    ///
    /// - [Cross product](https://en.wikipedia.org/wiki/Cross_product)
    pub fn any_perpendicular(self) -> Option<Self> {
        let unit = self.normalized()?;
        let size = unit.abs();
        let axis = if size.x <= size.y && size.x <= size.z {
            Self::X
        } else if size.y <= size.z {
            Self::Y
        } else {
            Self::Z
        };
        unit.cross(axis).normalized()
    }
}

/// `√(x² + y²)` with every bit as in `libm::hypot`, which needs most of its time to find out that a number is not
/// extreme. Lengths of parts never are.
///
/// Both squares are kept with their rounding errors, by splitting each number into two halves.
///
/// # References
///
/// - T. J. Dekker (1971), *A floating-point technique for extending the available precision*,
///   [doi:10.1007/BF01397083](https://doi.org/10.1007/BF01397083)
#[inline]
fn hypot(x: f64, y: f64) -> f64 {
    /// `2²⁷ + 1`.
    const SPLIT: f64 = 134_217_729.0;
    /// Between them, no square overflows or underflows, and both numbers count.
    const RANGE: std::ops::Range<f64> = 1e-9..1e9;
    let (x, y) = (x.abs(), y.abs());
    if !(RANGE.contains(&x) && RANGE.contains(&y)) {
        return libm::hypot(x, y);
    }
    let (large, small) = if x < y { (y, x) } else { (x, y) };
    let square = |value: f64| {
        let split = value * SPLIT;
        let high = value - split + split;
        let low = value - high;
        let square = value * value;
        (square, high * high - square + 2.0 * high * low + low * low)
    };
    let ((large, large_error), (small, small_error)) = (square(large), square(small));
    (small_error + large_error + small + large).sqrt()
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, PI};

    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;

    #[test]
    fn unit_axes_follow_the_right_hand_rule() {
        assert_eq!(Vec2::X.cross(Vec2::Y), 1.0);
        assert_eq!(Vec2::X.perpendicular(), Vec2::Y);
        assert_eq!(Vec3::X.cross(Vec3::Y), Vec3::Z);
        assert_eq!(Vec3::Y.cross(Vec3::Z), Vec3::X);
        assert_eq!(Vec3::Z.cross(Vec3::X), Vec3::Y);
    }

    #[test]
    fn norm_matches_pythagorean_triples() {
        assert_eq!(Vec2::new(3.0, -4.0).norm(), 5.0);
        assert_eq!(Vec3::new(2.0, 3.0, 6.0).norm(), 7.0);
    }

    #[test]
    fn extreme_vectors_can_be_normalized() {
        for scale in [1e-200, 1e200] {
            let v2 = Vec2::new(3.0, 4.0) * scale;
            assert_close!(v2.normalized().unwrap(), Vec2::new(0.6, 0.8), 1e-15);
            let v3 = Vec3::new(2.0, 3.0, 6.0) * scale;
            assert_close!(v3.normalized().unwrap().norm(), 1.0, 1e-15);
        }
    }

    #[test]
    fn vectors_without_direction_cannot_be_normalized() {
        for x in [0.0, -0.0, 1e-320, f64::INFINITY, f64::NAN] {
            assert_eq!(Vec2::new(x, 0.0).normalized(), None);
            assert_eq!(Vec3::new(0.0, x, 0.0).normalized(), None);
        }
        assert_eq!(Vec2::X.projected_onto(Vec2::ZERO), None);
        assert_eq!(Vec3::X.projected_onto(Vec3::ZERO), None);
        assert_eq!(Vec3::ZERO.any_perpendicular(), None);
    }

    #[test]
    fn angles_have_a_direction_in_the_plane() {
        assert_eq!(Vec2::Y.angle(), FRAC_PI_2);
        assert_eq!(Vec2::X.angle_to(Vec2::Y), FRAC_PI_2);
        assert_eq!(Vec2::Y.angle_to(Vec2::X), -FRAC_PI_2);
        assert_eq!(Vec2::X.angle_to(-Vec2::X), PI);
        assert_eq!(Vec3::Y.angle_to(Vec3::X), FRAC_PI_2);
        assert_eq!(Vec3::X.angle_to(-Vec3::X), PI);
        assert_eq!(Vec3::X.angle_to(Vec3::ZERO), 0.0);
    }

    #[test]
    fn small_angles_are_accurate() {
        // The arccosine of the dot product gives zero here.
        assert_close!(Vec2::X.angle_to(Vec2::new(1.0, 1e-9)), 1e-9, 1e-24);
        assert_close!(Vec3::X.angle_to(Vec3::new(1.0, 0.0, 1e-9)), 1e-9, 1e-24);
    }

    #[test]
    fn operations_by_component() {
        let (a, b) = (Vec3::new(1.0, -5.0, 3.0), Vec3::new(-2.0, 4.0, 3.5));
        assert_eq!(a.taxicab_norm(), 9.0);
        assert_eq!(a.max_norm(), 5.0);
        assert_eq!(a.abs(), Vec3::new(1.0, 5.0, 3.0));
        assert_eq!(a.min(b), Vec3::new(-2.0, -5.0, 3.0));
        assert_eq!(a.max(b), Vec3::new(1.0, 4.0, 3.5));
        assert_eq!(a.scaled(b), Vec3::new(-2.0, -20.0, 10.5));
    }

    #[test]
    fn closeness_is_measured_with_the_given_tolerance() {
        let moved = Vec2::X + Vec2::new(0.03, 0.04);
        assert!(Vec2::X.is_close(moved, 0.051));
        assert!(!Vec2::X.is_close(moved, 0.049));
        assert!(!Vec2::X.is_close(Vec2::new(f64::NAN, 0.0), 1.0));
    }

    // Components reach 1e3 mm, so products reach about 1e6 and, with three
    // factors, 1e9. The tolerances leave room for a few rounding errors at that
    // scale (f64 has a relative precision of about 1e-16).
    proptest! {
        #[test]
        fn dot_is_bilinear_and_symmetric(a in vec3(), b in vec3(), c in vec3(), s in scalar()) {
            prop_assert_eq!(a.dot(b), b.dot(a));
            assert_close!((a * s + b).dot(c), s * a.dot(c) + b.dot(c), 1e-5);
        }

        #[test]
        fn cross_is_bilinear_and_antisymmetric(a in vec3(), b in vec3(), c in vec3(), s in scalar()) {
            prop_assert_eq!(a.cross(b), -b.cross(a));
            assert_close!((a * s + b).cross(c), s * a.cross(c) + b.cross(c), 1e-5);
        }

        #[test]
        fn plane_products_are_bilinear(a in vec2(), b in vec2(), c in vec2(), s in scalar()) {
            assert_close!((a * s + b).dot(c), s * a.dot(c) + b.dot(c), 1e-5);
            assert_close!((a * s + b).cross(c), s * a.cross(c) + b.cross(c), 1e-5);
            prop_assert_eq!(a.cross(b), -b.cross(a));
        }

        #[test]
        fn cross_with_itself_is_exactly_zero(a in vec2(), b in vec3()) {
            prop_assert_eq!(a.cross(a), 0.0);
            prop_assert_eq!(b.cross(b), Vec3::ZERO);
        }

        #[test]
        fn cross_is_perpendicular_to_both(a in vec3(), b in vec3()) {
            assert_close!(a.cross(b).dot(a), 0.0, 1e-5);
            assert_close!(a.cross(b).dot(b), 0.0, 1e-5);
        }

        /// Lagrange's identity: `‖a × b‖² + (a · b)² = ‖a‖² ‖b‖²`.
        #[test]
        fn products_satisfy_lagrange_identity(a in vec3(), b in vec3()) {
            let left = a.cross(b).norm_squared() + a.dot(b) * a.dot(b);
            let right = a.norm_squared() * b.norm_squared();
            assert_close!(left, right, 1e-12 * right);
        }

        #[test]
        fn plane_cross_is_the_z_of_the_space_cross(a in vec2(), b in vec2()) {
            let lifted = Vec3::new(a.x, a.y, 0.0).cross(Vec3::new(b.x, b.y, 0.0));
            prop_assert_eq!(lifted, Vec3::new(0.0, 0.0, a.cross(b)));
        }

        #[test]
        fn projection_leaves_a_perpendicular_rest(v in vec3(), d in direction3()) {
            let along = v.projected_onto(d * 7.0).unwrap();
            assert_close!((v - along).dot(d), 0.0, 1e-11);
            assert_close!(along.cross(d), Vec3::ZERO, 1e-11);
        }

        #[test]
        fn projection_and_rejection_add_up(v in vec2(), d in vec2()) {
            prop_assume!(d.norm() > 1e-3);
            let (along, across) = (v.projected_onto(d).unwrap(), v.rejected_from(d).unwrap());
            assert_close!(along + across, v, 1e-12);
            assert_close!(across.dot(d.normalized().unwrap()), 0.0, 1e-11);
        }

        #[test]
        fn the_fast_length_has_the_same_bits(
            x in prop_oneof![-1e3..1e3, -1e-8..1e-8, -1e10..1e10], y in -1e3..1e3,
        ) {
            prop_assert_eq!(hypot(x, y).to_bits(), libm::hypot(x, y).to_bits());
            prop_assert_eq!(hypot(y, x).to_bits(), libm::hypot(y, x).to_bits());
        }

        #[test]
        fn norms_are_ordered(v in vec3()) {
            prop_assert!(v.max_norm() <= v.norm() * (1.0 + 1e-15));
            prop_assert!(v.norm() <= v.taxicab_norm() * (1.0 + 1e-15));
        }

        #[test]
        fn a_perpendicular_always_exists(v in direction3()) {
            let perpendicular = v.any_perpendicular().unwrap();
            assert_close!(perpendicular.dot(v), 0.0, 1e-15);
            assert_close!(perpendicular.norm(), 1.0, 1e-15);
        }
    }
}

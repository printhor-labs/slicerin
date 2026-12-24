//! Rotations, as unit complex numbers in the plane and unit quaternions in space.
//!
//! Both are used in the same way: `rotation * vector` turns a vector, `a * b`
//! applies `b` first and then `a`, and `inverse` turns back.
//!
//! They were chosen over angles and matrices because they compose without
//! trigonometric functions, a small rounding error is corrected by dividing by the
//! length, and they have no special orientations such as the gimbal lock of Euler
//! angles.
//!
//! # References
//!
//! - [Quaternions and spatial rotation](https://en.wikipedia.org/wiki/Quaternions_and_spatial_rotation)

use serde::Serialize;
use std::ops::Mul;

use crate::primitives::{Vec2, Vec3};

/// A rotation of the plane: the complex number `cos θ + i sin θ`.
///
/// ```
/// use slicerin_kernel::{Rotation2, Vec2};
///
/// let half_turn = Rotation2::QUARTER_TURN * Rotation2::QUARTER_TURN;
/// assert_eq!(half_turn * Vec2::X, -Vec2::X);
/// ```
///
/// # References
///
/// - [Circle group](https://en.wikipedia.org/wiki/Circle_group)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rotation2 {
    /// Real part, `cos θ`.
    re: f64,
    /// Imaginary part, `sin θ`.
    im: f64,
}

/// A rotation of space: the quaternion `cos(θ/2) + sin(θ/2) (kₓ i + k_y j + k_z k)`
/// for a turn of `θ` about the unit axis `k`.
///
/// A quaternion and its negative are the same rotation. To compare two rotations,
/// use [`angle`](Self::angle) on `a.inverse() * b`, not `==`.
///
/// # References
///
/// - [Versor](https://en.wikipedia.org/wiki/Versor)
/// - [Quaternions and spatial rotation](https://en.wikipedia.org/wiki/Quaternions_and_spatial_rotation)
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Rotation3 {
    /// Real part, `cos(θ/2)`.
    scalar: f64,
    /// Imaginary part, `sin(θ/2) k`.
    vector: Vec3,
}

impl Rotation3 {
    /// The unit quaternion: its real part, then the parts of i, j and k.
    pub fn quaternion(self) -> [f64; 4] {
        [self.scalar, self.vector.x, self.vector.y, self.vector.z]
    }
}

impl Rotation2 {
    /// The rotation that changes nothing.
    pub const IDENTITY: Self = Self { re: 1.0, im: 0.0 };

    /// A quarter turn counter-clockwise, the imaginary unit. Exact.
    pub const QUARTER_TURN: Self = Self { re: 0.0, im: 1.0 };

    /// A turn of `angle` radians, counter-clockwise if positive: `cos θ + i sin θ`.
    ///
    /// # References
    ///
    /// - [Euler's formula](https://en.wikipedia.org/wiki/Euler%27s_formula)
    pub fn from_angle(angle: f64) -> Self {
        let (im, re) = libm::sincos(angle);
        Self { re, im }
    }

    /// The rotation that turns the direction of `from` into that of `to`: the
    /// product of `to` and the conjugate of `from`, divided by its length. Needs
    /// no trigonometric functions.
    ///
    /// Returns `None` if a vector cannot be normalised.
    ///
    /// # References
    ///
    /// - [Complex number](https://en.wikipedia.org/wiki/Complex_number)
    pub fn between(from: Vec2, to: Vec2) -> Option<Self> {
        let (from, to) = (from.normalized()?, to.normalized()?);
        Some(Self::normalized(from.dot(to), from.cross(to)))
    }

    /// The angle in radians, in `(-π, π]`.
    ///
    /// # References
    ///
    /// - [Atan2](https://en.wikipedia.org/wiki/Atan2)
    pub fn angle(self) -> f64 {
        libm::atan2(self.im, self.re)
    }

    /// The unit vector that X is turned into, `(cos θ, sin θ)`.
    pub fn direction(self) -> Vec2 {
        Vec2::new(self.re, self.im)
    }

    /// The opposite turn, the complex conjugate `cos θ - i sin θ`. Exact.
    ///
    /// # References
    ///
    /// - [Complex conjugate](https://en.wikipedia.org/wiki/Complex_conjugate)
    pub fn inverse(self) -> Self {
        Self {
            re: self.re,
            im: -self.im,
        }
    }

    /// Divides by the length, which must be close to one.
    fn normalized(re: f64, im: f64) -> Self {
        let norm = libm::hypot(re, im);
        Self {
            re: re / norm,
            im: im / norm,
        }
    }
}

impl Rotation3 {
    /// The rotation that changes nothing.
    pub const IDENTITY: Self = Self {
        scalar: 1.0,
        vector: Vec3::ZERO,
    };

    /// Half a turn about X, the imaginary unit `i`. Exact.
    pub const HALF_TURN_X: Self = Self {
        scalar: 0.0,
        vector: Vec3::X,
    };

    /// A turn of `angle` radians about `axis`, which may have any length. It is
    /// counter-clockwise when the axis points at the viewer.
    ///
    /// Returns `None` if `axis` cannot be normalised.
    ///
    /// # References
    ///
    /// - [Quaternions and spatial rotation](https://en.wikipedia.org/wiki/Quaternions_and_spatial_rotation)
    pub fn from_axis_angle(axis: Vec3, angle: f64) -> Option<Self> {
        let (sin, cos) = libm::sincos(angle / 2.0);
        Some(Self::normalized(cos, axis.normalized()? * sin))
    }

    /// The rotation of a quaternion of any length: its real part, then the parts of i, j
    /// and k. It is the inverse of [`quaternion`](Self::quaternion), except for rounding.
    ///
    /// Returns `None` if it cannot be normalised.
    ///
    /// # References
    ///
    /// - [Versor](https://en.wikipedia.org/wiki/Versor)
    pub fn from_quaternion([scalar, x, y, z]: [f64; 4]) -> Option<Self> {
        let vector = Vec3::new(x, y, z);
        let norm = libm::hypot(scalar, vector.norm());
        let is_usable = norm.is_normal() && (1.0 / norm).is_normal();
        is_usable.then(|| Self::normalized(scalar, vector))
    }

    /// The rotation that turns the X, Y and Z axes into three directions, which must have length
    /// one, be perpendicular to each other and right-handed. If they are only almost so, it is
    /// close to them.
    ///
    /// The largest part of the quaternion comes from a square root and the others from quotients by
    /// it, so nothing is lost for any angle. Returns `None` if they are not numbers.
    ///
    /// # References
    ///
    /// - S. W. Shepperd (1978), *Quaternion from rotation matrix*,
    ///   [doi:10.2514/3.55767b](https://doi.org/10.2514/3.55767b)
    /// - [Rotation matrix](https://en.wikipedia.org/wiki/Rotation_matrix#Quaternion)
    pub fn from_axes([x, y, z]: [Vec3; 3]) -> Option<Self> {
        // Four times the products of the parts. Each row is the quaternion times one part.
        let (xy, xz, yz) = (x.y + y.x, x.z + z.x, y.z + z.y);
        let (i, j, k) = (y.z - z.y, z.x - x.z, x.y - y.x);
        let rows = [
            [1.0 + x.x + y.y + z.z, i, j, k],
            [i, 1.0 + x.x - y.y - z.z, xy, xz],
            [j, xy, 1.0 - x.x + y.y - z.z, yz],
            [k, xz, yz, 1.0 - x.x - y.y + z.z],
        ];
        let largest = (0..4).max_by(|&a, &b| rows[a][a].total_cmp(&rows[b][b]))?;
        Self::from_quaternion(rows[largest])
    }

    /// The smallest rotation that turns the direction of `from` into that of `to`.
    ///
    /// With unit vectors `a` and `b` at an angle `θ`, `‖a + b‖ = 2 cos(θ/2)` and
    /// `‖a - b‖ = 2 sin(θ/2)`. The axis is `a × b`, computed as `a × (b - a)` or
    /// `a × (a + b)`, whichever has the shorter second factor, because `a × b`
    /// itself loses its direction to rounding when the vectors are nearly parallel.
    ///
    /// For opposite vectors every perpendicular axis is valid, and one of them is
    /// chosen deterministically. Returns `None` if a vector cannot be normalised.
    ///
    /// # References
    ///
    /// - [Quaternions and spatial rotation](https://en.wikipedia.org/wiki/Quaternions_and_spatial_rotation)
    /// - [Cross product](https://en.wikipedia.org/wiki/Cross_product)
    pub fn between(from: Vec3, to: Vec3) -> Option<Self> {
        let (a, b) = (from.normalized()?, to.normalized()?);
        let (sum, difference) = (a + b, b - a);
        let is_acute = a.dot(b) >= 0.0;
        let axis = a.cross(if is_acute { difference } else { sum });
        let rotation = match axis.normalized() {
            Some(axis) => Self::normalized(sum.norm(), axis * difference.norm()),
            None if is_acute => Self::IDENTITY,
            None => Self {
                scalar: 0.0,
                vector: a.any_perpendicular()?,
            },
        };
        Some(rotation)
    }

    /// The angle in radians, in `[0, π]`.
    ///
    /// Uses both parts, `2 atan2(‖v‖, |s|)`, because the arccosine of the real part
    /// alone is imprecise for small angles.
    ///
    /// # References
    ///
    /// - [Atan2](https://en.wikipedia.org/wiki/Atan2)
    pub fn angle(self) -> f64 {
        2.0 * libm::atan2(self.vector.norm(), self.scalar.abs())
    }

    /// The unit axis about which [`angle`](Self::angle) is counter-clockwise, or
    /// `None` if there is no rotation.
    pub fn axis(self) -> Option<Vec3> {
        let axis = self.vector.normalized()?;
        Some(if self.scalar < 0.0 { -axis } else { axis })
    }

    /// The opposite turn, the conjugate quaternion. Exact.
    ///
    /// # References
    ///
    /// - [Quaternion](https://en.wikipedia.org/wiki/Quaternion#Conjugation,_the_norm,_and_reciprocal)
    pub fn inverse(self) -> Self {
        Self {
            scalar: self.scalar,
            vector: -self.vector,
        }
    }

    /// Divides by the length, which must not be close to zero.
    fn normalized(scalar: f64, vector: Vec3) -> Self {
        let norm = libm::hypot(scalar, vector.norm());
        Self {
            scalar: scalar / norm,
            vector: vector / norm,
        }
    }
}

impl Mul<Vec2> for Rotation2 {
    type Output = Vec2;

    /// The complex product `(cos θ + i sin θ)(x + i y)`.
    fn mul(self, vector: Vec2) -> Vec2 {
        Vec2::new(
            self.re * vector.x - self.im * vector.y,
            self.re * vector.y + self.im * vector.x,
        )
    }
}

impl Mul for Rotation2 {
    type Output = Self;

    /// The complex product, divided by its length so that errors do not grow.
    fn mul(self, first: Self) -> Self {
        let product = self * first.direction();
        Self::normalized(product.x, product.y)
    }
}

impl Mul<Vec3> for Rotation3 {
    type Output = Vec3;

    /// The product `q v q*`, simplified: with `q = s + u` and `t = 2 u × v`, it is
    /// `v + s t + u × t`.
    fn mul(self, vector: Vec3) -> Vec3 {
        let twice = self.vector.cross(vector) * 2.0;
        vector + twice * self.scalar + self.vector.cross(twice)
    }
}

impl Mul for Rotation3 {
    type Output = Self;

    /// The Hamilton product, `(s₁s₂ - u₁ · u₂) + (s₁u₂ + s₂u₁ + u₁ × u₂)`, divided by
    /// its length so that errors do not grow.
    fn mul(self, first: Self) -> Self {
        Self::normalized(
            self.scalar * first.scalar - self.vector.dot(first.vector),
            first.vector * self.scalar
                + self.vector * first.scalar
                + self.vector.cross(first.vector),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, PI, TAU};

    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;

    #[test]
    fn quarter_turns_are_exact() {
        let turns = [Rotation2::QUARTER_TURN; 4];
        let full = turns.into_iter().fold(Rotation2::IDENTITY, Mul::mul);
        assert_eq!(full, Rotation2::IDENTITY);
        assert_eq!(Rotation2::QUARTER_TURN * Vec2::X, Vec2::Y);
        assert_close!(Rotation2::from_angle(PI).angle(), PI, 1e-15);
    }

    #[test]
    fn rotation_in_space_follows_the_right_hand_rule() {
        let turn = |axis| Rotation3::from_axis_angle(axis, FRAC_PI_2).unwrap();
        assert_close!(turn(Vec3::Z * 5.0) * Vec3::X, Vec3::Y, 1e-15);
        assert_close!(turn(Vec3::X) * Vec3::Y, Vec3::Z, 1e-15);
        assert_close!(turn(Vec3::Y) * Vec3::Z, Vec3::X, 1e-15);
    }

    #[test]
    fn vectors_without_direction_define_no_rotation() {
        assert_eq!(Rotation2::between(Vec2::ZERO, Vec2::X), None);
        assert_eq!(Rotation3::between(Vec3::X, Vec3::ZERO), None);
        assert_eq!(Rotation3::from_axis_angle(Vec3::ZERO, 1.0), None);
        assert_eq!(Rotation3::IDENTITY.axis(), None);
    }

    #[test]
    fn nearly_parallel_and_opposite_vectors_are_accurate() {
        for from in [Vec3::X, Vec3::Y, Vec3::Z, Vec3::new(1.0, -2.0, 3.0)] {
            let from = from.normalized().unwrap();
            for size in [0.0, 1e-3, 1e-8, 1e-12, 1e-15, 1e-17] {
                for sign in [1.0, -1.0] {
                    let to = (from * sign + Vec3::new(size, size, -size))
                        .normalized()
                        .unwrap();
                    let rotation = Rotation3::between(from, to).unwrap();
                    assert_close!(rotation * from, to, 1e-15);
                    assert_close!(rotation.angle(), from.angle_to(to), 1e-14);
                }
            }
        }
    }

    #[test]
    fn a_million_small_turns_stay_a_rotation() {
        let count = 1_000_000;
        let angle = TAU / f64::from(count);
        let plane = Rotation2::from_angle(angle);
        let space = Rotation3::from_axis_angle(Vec3::new(1.0, 2.0, 3.0), angle).unwrap();
        let (mut a, mut b) = (Rotation2::IDENTITY, Rotation3::IDENTITY);
        for _ in 0..count {
            a = plane * a;
            b = space * b;
        }
        assert_close!((a * Vec2::X).norm(), 1.0, 1e-15);
        assert_close!((b * Vec3::X).norm(), 1.0, 1e-15);
        assert_close!(a.angle(), 0.0, 1e-9);
        assert_close!(b.angle(), 0.0, 1e-9);
    }

    proptest! {
        #[test]
        fn turning_keeps_lengths_and_products(
            a in vec2(), b in vec2(), angle in -TAU..TAU,
            c in vec3(), d in vec3(), turn in rotation3(),
        ) {
            let plane = Rotation2::from_angle(angle);
            assert_close!((plane * a).dot(plane * b), a.dot(b), 1e-8);
            assert_close!((plane * a).cross(plane * b), a.cross(b), 1e-8);
            assert_close!((turn * c).dot(turn * d), c.dot(d), 1e-8);
            assert_close!((turn * c).cross(turn * d), turn * c.cross(d), 1e-8);
        }

        #[test]
        fn inverse_turns_back(v in vec2(), angle in -TAU..TAU, w in vec3(), turn in rotation3()) {
            let plane = Rotation2::from_angle(angle);
            assert_close!(plane.inverse() * (plane * v), v, 1e-11);
            assert_close!(turn.inverse() * (turn * w), w, 1e-11);
            assert_close!((turn.inverse() * turn).angle(), 0.0, 1e-14);
        }

        #[test]
        fn composition_applies_the_right_side_first(
            v in vec3(), a in rotation3(), b in rotation3(), angle in -3.0..3.0, other in -3.0..3.0,
        ) {
            assert_close!((a * b) * v, a * (b * v), 1e-11);
            let sum = Rotation2::from_angle(angle) * Rotation2::from_angle(other);
            assert_close!(sum.direction(), Rotation2::from_angle(angle + other).direction(), 1e-14);
        }

        #[test]
        fn a_quaternion_may_have_any_length(turn in rotation3(), length in 1e-3..1e3) {
            let parts = turn.quaternion().map(|part| part * length);
            let rebuilt = Rotation3::from_quaternion(parts).unwrap();
            assert_close!((turn.inverse() * rebuilt).angle(), 0.0, 1e-14);
            for useless in [[0.0; 4], [f64::NAN, 0.0, 0.0, 1.0], [f64::INFINITY; 4]] {
                prop_assert_eq!(Rotation3::from_quaternion(useless), None);
            }
        }

        #[test]
        fn axis_and_angle_describe_the_rotation(turn in rotation3(), v in vec3()) {
            let axis = turn.axis().unwrap();
            assert_close!(turn * axis, axis, 1e-14);
            prop_assert!((0.0..=PI).contains(&turn.angle()));
            let rebuilt = Rotation3::from_axis_angle(axis, turn.angle()).unwrap();
            assert_close!(rebuilt * v, turn * v, 1e-11);
        }

        /// Rodrigues' formula: `v cos θ + (k × v) sin θ + k (k · v)(1 - cos θ)`.
        #[test]
        fn quaternions_match_rodrigues_formula(k in direction3(), v in vec3(), angle in -TAU..TAU) {
            let (sin, cos) = libm::sincos(angle);
            let expected = v * cos + k.cross(v) * sin + k * (k.dot(v) * (1.0 - cos));
            let turn = Rotation3::from_axis_angle(k, angle).unwrap();
            assert_close!(turn * v, expected, 1e-11);
        }

        #[test]
        fn between_is_the_smallest_rotation(a in direction3(), b in direction3(), c in vec2(), d in vec2()) {
            let turn = Rotation3::between(a * 3.0, b * 0.1).unwrap();
            assert_close!(turn * a, b, 1e-14);
            assert_close!(turn.angle(), a.angle_to(b), 1e-14);
            let plane = Rotation2::between(c, d).unwrap();
            assert_close!((plane * c).normalized().unwrap(), d.normalized().unwrap(), 1e-14);
            assert_close!(plane.angle(), c.angle_to(d), 1e-14);
        }
    }

    proptest! {
        #[test]
        fn axes_give_the_rotation_back(q in [-1.0..1.0, -1.0..1.0, -1.0..1.0, -1.0..1.0_f64]) {
            let Some(turn) = Rotation3::from_quaternion(q) else {
                return Ok(());
            };
            let found = Rotation3::from_axes([Vec3::X, Vec3::Y, Vec3::Z].map(|axis| turn * axis));
            prop_assert!((found.unwrap() * turn.inverse()).angle() < 1e-12);
        }
    }
}

//! Affine transforms.

use std::ops::Mul;

use crate::primitives::{Point2, Point3, Rotation2, Rotation3, Vec2, Vec3};

/// An affine transform of the plane: `T(p) = x·p.x + y·p.y + translation`.
///
/// `x_axis` and `y_axis` are the images of the unit vectors, that is, the columns
/// of the matrix. Points are moved by the translation; vectors are not.
///
/// `(a * b) * p` applies `b` first, then `a`, as with matrices:
///
/// ```
/// use slicerin_kernel::{Affine2, Point2, Vec2};
///
/// let double_then_move = Affine2::translation(Vec2::X) * Affine2::scale(Vec2::new(2.0, 2.0));
/// assert_eq!(double_then_move * Point2::new(1.0, 1.0), Point2::new(3.0, 2.0));
/// assert_eq!(double_then_move * Vec2::new(1.0, 1.0), Vec2::new(2.0, 2.0));
/// ```
///
/// # References
///
/// - [Affine transformation](https://en.wikipedia.org/wiki/Affine_transformation)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine2 {
    /// Image of the unit vector along X.
    pub x_axis: Vec2,
    /// Image of the unit vector along Y.
    pub y_axis: Vec2,
    /// Image of the origin, as a displacement from it.
    pub translation: Vec2,
}

/// An affine transform of space: `T(p) = x·p.x + y·p.y + z·p.z + translation`.
///
/// See [`Affine2`] for the conventions.
///
/// # References
///
/// - [Affine transformation](https://en.wikipedia.org/wiki/Affine_transformation)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Affine3 {
    /// Image of the unit vector along X.
    pub x_axis: Vec3,
    /// Image of the unit vector along Y.
    pub y_axis: Vec3,
    /// Image of the unit vector along Z.
    pub z_axis: Vec3,
    /// Image of the origin, as a displacement from it.
    pub translation: Vec3,
}

impl Affine2 {
    /// The transform that changes nothing.
    pub const IDENTITY: Self = Self {
        x_axis: Vec2::X,
        y_axis: Vec2::Y,
        translation: Vec2::ZERO,
    };

    /// Moves by `offset`.
    pub fn translation(offset: Vec2) -> Self {
        Self {
            translation: offset,
            ..Self::IDENTITY
        }
    }

    /// Multiplies each coordinate by its own factor, about the origin.
    pub fn scale(factors: Vec2) -> Self {
        Self {
            x_axis: Vec2::X * factors.x,
            y_axis: Vec2::Y * factors.y,
            translation: Vec2::ZERO,
        }
    }

    /// Turns about the origin.
    ///
    /// # References
    ///
    /// - [Rotation matrix](https://en.wikipedia.org/wiki/Rotation_matrix)
    pub fn rotation(rotation: Rotation2) -> Self {
        Self {
            x_axis: rotation * Vec2::X,
            y_axis: rotation * Vec2::Y,
            translation: Vec2::ZERO,
        }
    }

    /// Turns about `center`, which does not move.
    ///
    /// # References
    ///
    /// - [Rigid transformation](https://en.wikipedia.org/wiki/Rigid_transformation)
    pub fn rotation_about(center: Point2, rotation: Rotation2) -> Self {
        let offset = center - Point2::ORIGIN;
        Self {
            translation: offset - rotation * offset,
            ..Self::rotation(rotation)
        }
    }

    /// Factor by which areas grow, `x × y`. Negative if the transform mirrors.
    ///
    /// # References
    ///
    /// - [Determinant](https://en.wikipedia.org/wiki/Determinant)
    pub fn determinant(self) -> f64 {
        self.x_axis.cross(self.y_axis)
    }

    /// The transform that undoes this one, computed by Cramer's rule.
    ///
    /// Returns `None` if the determinant is zero, too small to divide by
    /// accurately, or not finite.
    ///
    /// # References
    ///
    /// - [Invertible matrix](https://en.wikipedia.org/wiki/Invertible_matrix#Inversion_of_2_%C3%97_2_matrices)
    pub fn inverse(self) -> Option<Self> {
        let determinant = self.determinant();
        if !determinant.is_normal() {
            return None;
        }
        let (x, y) = (self.x_axis, self.y_axis);
        let linear = Self {
            x_axis: Vec2::new(y.y, -x.y) / determinant,
            y_axis: Vec2::new(-y.x, x.x) / determinant,
            translation: Vec2::ZERO,
        };
        Some(Self {
            translation: -(linear * self.translation),
            ..linear
        })
    }
}

impl Affine3 {
    /// The transform that changes nothing.
    pub const IDENTITY: Self = Self {
        x_axis: Vec3::X,
        y_axis: Vec3::Y,
        z_axis: Vec3::Z,
        translation: Vec3::ZERO,
    };

    /// Moves by `offset`.
    pub fn translation(offset: Vec3) -> Self {
        Self {
            translation: offset,
            ..Self::IDENTITY
        }
    }

    /// Multiplies each coordinate by its own factor, about the origin.
    pub fn scale(factors: Vec3) -> Self {
        Self {
            x_axis: Vec3::X * factors.x,
            y_axis: Vec3::Y * factors.y,
            z_axis: Vec3::Z * factors.z,
            translation: Vec3::ZERO,
        }
    }

    /// Turns about the origin.
    ///
    /// # References
    ///
    /// - [Quaternions and spatial rotation](https://en.wikipedia.org/wiki/Quaternions_and_spatial_rotation#Quaternion-derived_rotation_matrix)
    pub fn rotation(rotation: Rotation3) -> Self {
        Self {
            x_axis: rotation * Vec3::X,
            y_axis: rotation * Vec3::Y,
            z_axis: rotation * Vec3::Z,
            translation: Vec3::ZERO,
        }
    }

    /// Turns about an axis through `center`, which does not move.
    ///
    /// # References
    ///
    /// - [Rigid transformation](https://en.wikipedia.org/wiki/Rigid_transformation)
    pub fn rotation_about(center: Point3, rotation: Rotation3) -> Self {
        let offset = center - Point3::ORIGIN;
        Self {
            translation: offset - rotation * offset,
            ..Self::rotation(rotation)
        }
    }

    /// Factor by which volumes grow, `x · (y × z)`. Negative if the transform
    /// mirrors.
    ///
    /// # References
    ///
    /// - [Triple product](https://en.wikipedia.org/wiki/Triple_product)
    pub fn determinant(self) -> f64 {
        self.x_axis.dot(self.y_axis.cross(self.z_axis))
    }

    /// The transform that undoes this one. The rows of the inverse matrix are
    /// `y × z`, `z × x` and `x × y`, divided by the determinant.
    ///
    /// Returns `None` if the determinant is zero, too small to divide by
    /// accurately, or not finite.
    ///
    /// # References
    ///
    /// - [Invertible matrix](https://en.wikipedia.org/wiki/Invertible_matrix#Inversion_of_3_%C3%97_3_matrices)
    pub fn inverse(self) -> Option<Self> {
        let determinant = self.determinant();
        if !determinant.is_normal() {
            return None;
        }
        let row_x = self.y_axis.cross(self.z_axis) / determinant;
        let row_y = self.z_axis.cross(self.x_axis) / determinant;
        let row_z = self.x_axis.cross(self.y_axis) / determinant;
        let linear = Self {
            x_axis: Vec3::new(row_x.x, row_y.x, row_z.x),
            y_axis: Vec3::new(row_x.y, row_y.y, row_z.y),
            z_axis: Vec3::new(row_x.z, row_y.z, row_z.z),
            translation: Vec3::ZERO,
        };
        Some(Self {
            translation: -(linear * self.translation),
            ..linear
        })
    }
}

impl Mul<Vec2> for Affine2 {
    type Output = Vec2;
    fn mul(self, vector: Vec2) -> Vec2 {
        self.x_axis * vector.x + self.y_axis * vector.y
    }
}

impl Mul<Vec3> for Affine3 {
    type Output = Vec3;
    fn mul(self, vector: Vec3) -> Vec3 {
        self.x_axis * vector.x + self.y_axis * vector.y + self.z_axis * vector.z
    }
}

impl Mul<Point2> for Affine2 {
    type Output = Point2;
    fn mul(self, point: Point2) -> Point2 {
        Point2::ORIGIN + self * (point - Point2::ORIGIN) + self.translation
    }
}

impl Mul<Point3> for Affine3 {
    type Output = Point3;
    fn mul(self, point: Point3) -> Point3 {
        Point3::ORIGIN + self * (point - Point3::ORIGIN) + self.translation
    }
}

impl Mul for Affine2 {
    type Output = Self;
    fn mul(self, first: Self) -> Self {
        Self {
            x_axis: self * first.x_axis,
            y_axis: self * first.y_axis,
            translation: self * first.translation + self.translation,
        }
    }
}

impl Mul for Affine3 {
    type Output = Self;
    fn mul(self, first: Self) -> Self {
        Self {
            x_axis: self * first.x_axis,
            y_axis: self * first.y_axis,
            z_axis: self * first.z_axis,
            translation: self * first.translation + self.translation,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;

    /// A scale factor that keeps transforms well conditioned; it may mirror.
    fn factor() -> impl Strategy<Value = f64> {
        prop_oneof![0.2..5.0, -5.0..-0.2]
    }

    prop_compose! {
        fn affine2()(
            angle in -TAU..TAU, sx in factor(), sy in factor(),
            shear in -1.0..1.0, offset in vec2(),
        ) -> Affine2 {
            let shear = Affine2 { y_axis: Vec2::new(shear, 1.0), ..Affine2::IDENTITY };
            Affine2::translation(offset)
                * Affine2::rotation(Rotation2::from_angle(angle))
                * shear
                * Affine2::scale(Vec2::new(sx, sy))
        }
    }

    prop_compose! {
        fn affine3()(
            turn in rotation3(),
            sx in factor(), sy in factor(), sz in factor(),
            shear in -1.0..1.0, offset in vec3(),
        ) -> Affine3 {
            let shear = Affine3 { z_axis: Vec3::new(shear, 0.0, 1.0), ..Affine3::IDENTITY };
            Affine3::translation(offset)
                * Affine3::rotation(turn)
                * shear
                * Affine3::scale(Vec3::new(sx, sy, sz))
        }
    }

    #[test]
    fn composition_applies_the_right_side_first() {
        let turn = Affine2::rotation(Rotation2::QUARTER_TURN);
        let shift = Affine2::translation(Vec2::X);
        let p = Point2::new(1.0, 0.0);
        assert_close!(turn * shift * p, Point2::new(0.0, 2.0), 1e-15);
        assert_close!(shift * turn * p, Point2::new(1.0, 1.0), 1e-15);
    }

    #[test]
    fn flat_transforms_have_no_inverse() {
        assert_eq!(Affine2::scale(Vec2::new(1.0, 0.0)).inverse(), None);
        assert_eq!(Affine3::scale(Vec3::new(1.0, 0.0, 1.0)).inverse(), None);
    }

    proptest! {
        #[test]
        fn inverse_undoes_the_transform(t in affine2(), u in affine3(), p in point2(), q in point3()) {
            assert_close!(t.inverse().unwrap() * t, Affine2::IDENTITY, 1e-9);
            assert_close!(t * t.inverse().unwrap(), Affine2::IDENTITY, 1e-9);
            assert_close!(t.inverse().unwrap() * (t * p), p, 1e-9);
            assert_close!(u.inverse().unwrap() * u, Affine3::IDENTITY, 1e-9);
            assert_close!(u * u.inverse().unwrap(), Affine3::IDENTITY, 1e-9);
            assert_close!(u.inverse().unwrap() * (u * q), q, 1e-9);
        }

        #[test]
        fn composition_matches_applying_in_turn(
            s in affine2(), t in affine2(), u in affine3(), v in affine3(),
            p in point2(), q in point3(),
        ) {
            assert_close!((s * t) * p, s * (t * p), 1e-9);
            assert_close!((u * v) * q, u * (v * q), 1e-9);
        }

        #[test]
        fn transforms_agree_on_points_and_vectors(u in affine3(), p in point3(), q in point3()) {
            assert_close!(u * q - u * p, u * (q - p), 1e-9);
        }

        #[test]
        fn determinant_is_the_change_of_area_and_volume(
            t in affine2(), a in vec2(), b in vec2(),
            u in affine3(), c in vec3(), d in vec3(), e in vec3(),
        ) {
            assert_close!((t * a).cross(t * b), t.determinant() * a.cross(b), 1e-5);
            let volume = c.dot(d.cross(e));
            let transformed = (u * c).dot((u * d).cross(u * e));
            assert_close!(transformed, u.determinant() * volume, 1e-2);
        }

        #[test]
        fn rotations_match_turning_vectors(v in vec3(), turn in rotation3()) {
            let rotation = Affine3::rotation(turn);
            assert_close!(rotation * v, turn * v, 1e-11);
            assert_close!(rotation.determinant(), 1.0, 1e-14);
        }

        #[test]
        fn turning_about_a_center_keeps_it_and_all_distances(
            c in point2(), p in point2(), angle in -TAU..TAU,
            d in point3(), q in point3(), turn in rotation3(),
        ) {
            let plane = Affine2::rotation_about(c, Rotation2::from_angle(angle));
            assert_close!(plane * c, c, 1e-11);
            assert_close!((plane * p).distance(c), p.distance(c), 1e-11);
            let space = Affine3::rotation_about(d, turn);
            assert_close!(space * d, d, 1e-11);
            assert_close!((space * q).distance(d), q.distance(d), 1e-11);
        }
    }
}

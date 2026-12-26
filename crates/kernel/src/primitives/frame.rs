//! Planes and local coordinate systems.

use crate::primitives::{Affine3, InfiniteLine, Intersection, Point2, Point3, Rotation3, Vec3};
use serde::{Deserialize, Serialize};

/// An oriented plane in Hesse normal form: the points where `n · p = offset`,
/// with `‖n‖ = 1`.
///
/// A flat layer is such a plane, and its offset is the layer height.
///
/// # References
///
/// - [Hesse normal form](https://en.wikipedia.org/wiki/Hesse_normal_form)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Plane {
    normal: Vec3,
    offset: f64,
}

impl Plane {
    /// The plane through `point` perpendicular to `normal`, which may have any
    /// length.
    ///
    /// Returns `None` if `normal` cannot be normalised.
    pub fn from_normal(point: Point3, normal: Vec3) -> Option<Self> {
        let normal = normal.normalized()?;
        Some(Self {
            normal,
            offset: normal.dot(point - Point3::ORIGIN),
        })
    }

    /// The plane through three points. Seen from the side that the normal points
    /// to, they run counter-clockwise.
    ///
    /// Returns `None` if the cross product of two sides is zero, that is, if the
    /// points are collinear. Nearly collinear points give an ill-defined normal.
    ///
    /// # References
    ///
    /// - [Cross product](https://en.wikipedia.org/wiki/Cross_product)
    pub fn from_points(a: Point3, b: Point3, c: Point3) -> Option<Self> {
        Self::from_normal(a, (b - a).cross(c - a))
    }

    /// The unit normal.
    pub fn normal(self) -> Vec3 {
        self.normal
    }

    /// Signed distance from the origin to the plane along the normal, in mm.
    pub fn offset(self) -> f64 {
        self.offset
    }

    /// Signed distance from the plane to a point, `n · p - offset`, in mm.
    /// Positive on the side that the normal points to.
    ///
    /// # References
    ///
    /// - [Hesse normal form](https://en.wikipedia.org/wiki/Hesse_normal_form)
    pub fn signed_distance(self, point: Point3) -> f64 {
        self.normal.dot(point - Point3::ORIGIN) - self.offset
    }

    /// The point of the plane that is closest to `point`.
    ///
    /// # References
    ///
    /// - [Vector projection](https://en.wikipedia.org/wiki/Vector_projection)
    pub fn project(self, point: Point3) -> Point3 {
        point - self.normal * self.signed_distance(point)
    }

    /// The mirror image of a point on the other side of the plane.
    ///
    /// # References
    ///
    /// - [Reflection](https://en.wikipedia.org/wiki/Reflection_(mathematics))
    pub fn mirror(self, point: Point3) -> Point3 {
        point.mirrored_through(self.project(point))
    }

    /// Where a line crosses the plane. A parallel line at most `tolerance` mm away
    /// is coincident.
    ///
    /// The position on the line is `-s / (n · d)`, where `s` is the signed distance
    /// from the plane to the origin of the line. For a nearly parallel line the
    /// result is far away and imprecise.
    ///
    /// # References
    ///
    /// - [Line–plane intersection](https://en.wikipedia.org/wiki/Line%E2%80%93plane_intersection)
    pub fn intersection(self, line: InfiniteLine<Point3>, tolerance: f64) -> Intersection<Point3> {
        let distance = self.signed_distance(line.origin());
        line.intersection_at(distance, self.normal.dot(line.direction()), tolerance)
    }
}

/// A right-handed coordinate system: an origin and a rotation of the global axes.
///
/// It places a plane drawing in space. A layer is drawn in the X and Y of its
/// frame, and Z is the layer's normal.
///
/// # References
///
/// - [Rigid transformation](https://en.wikipedia.org/wiki/Rigid_transformation)
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Frame {
    /// The origin, in global coordinates.
    pub origin: Point3,
    /// Turns the global axes into those of the frame.
    pub rotation: Rotation3,
}

impl Frame {
    /// The frame of the global coordinates.
    pub const WORLD: Self = Self {
        origin: Point3::ORIGIN,
        rotation: Rotation3::IDENTITY,
    };

    /// A frame at `origin` whose Z axis points along `normal`, which may have any
    /// length.
    ///
    /// The directions of X and Y are deterministic. When `normal` points along
    /// +Z, they are the global X and Y, so horizontal layers are not turned.
    ///
    /// The rotation is the smallest one from Z to `normal`. For normals that point
    /// down, half a turn about X comes first, so that the smallest rotation is
    /// never close to half a turn, where its axis would be ill-defined. The same
    /// change of sign makes the matrix formula of Duff et al. accurate.
    ///
    /// Returns `None` if `normal` cannot be normalised.
    ///
    /// # References
    ///
    /// - [Quaternions and spatial rotation](https://en.wikipedia.org/wiki/Quaternions_and_spatial_rotation)
    /// - T. Duff et al. (2017), *Building an Orthonormal Basis, Revisited*, Journal
    ///   of Computer Graphics Techniques 6(1),
    ///   [jcgt.org/published/0006/01/01](https://jcgt.org/published/0006/01/01/)
    pub fn from_normal(origin: Point3, normal: Vec3) -> Option<Self> {
        let rotation = if normal.z >= 0.0 {
            Rotation3::between(Vec3::Z, normal)?
        } else {
            Rotation3::between(-Vec3::Z, normal)? * Rotation3::HALF_TURN_X
        };
        Some(Self { origin, rotation })
    }

    /// The unit vector along the frame's X.
    pub fn x_axis(self) -> Vec3 {
        self.rotation * Vec3::X
    }

    /// The unit vector along the frame's Y.
    pub fn y_axis(self) -> Vec3 {
        self.rotation * Vec3::Y
    }

    /// The unit vector along the frame's Z.
    pub fn z_axis(self) -> Vec3 {
        self.rotation * Vec3::Z
    }

    /// Converts local coordinates to global ones: turns, then moves to the origin.
    ///
    /// # References
    ///
    /// - [Rigid transformation](https://en.wikipedia.org/wiki/Rigid_transformation)
    pub fn to_world(self, local: Point3) -> Point3 {
        self.origin + self.rotation * (local - Point3::ORIGIN)
    }

    /// Converts global coordinates to local ones: the opposite of
    /// [`to_world`](Self::to_world).
    ///
    /// # References
    ///
    /// - [Rigid transformation](https://en.wikipedia.org/wiki/Rigid_transformation)
    pub fn to_local(self, world: Point3) -> Point3 {
        Point3::ORIGIN + self.rotation.inverse() * (world - self.origin)
    }

    /// Places a point of the frame's XY plane in space.
    pub fn lift(self, point: Point2) -> Point3 {
        self.to_world(Point3::new(point.x, point.y, 0.0))
    }

    /// The transform from local to global coordinates.
    pub fn to_affine(self) -> Affine3 {
        Affine3 {
            translation: self.origin - Point3::ORIGIN,
            ..Affine3::rotation(self.rotation)
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;

    /// Checks that the axes are unit vectors, perpendicular and right-handed.
    fn assert_orthonormal(frame: Frame) {
        assert_close!(frame.x_axis().norm(), 1.0, 1e-14);
        assert_close!(frame.y_axis().norm(), 1.0, 1e-14);
        assert_close!(frame.x_axis().cross(frame.y_axis()), frame.z_axis(), 1e-14);
    }

    #[test]
    fn horizontal_layers_keep_the_global_axes() {
        let origin = Point3::new(0.0, 0.0, 0.2);
        let frame = Frame::from_normal(origin, Vec3::Z * 3.0).unwrap();
        let expected = Frame {
            origin,
            ..Frame::WORLD
        };
        assert_eq!(frame, expected);
        assert_eq!(
            frame.lift(Point2::new(5.0, 6.0)),
            Point3::new(5.0, 6.0, 0.2)
        );
    }

    #[test]
    fn frames_near_the_negative_z_axis_are_accurate() {
        for x in [0.0, 1e-3, 1e-8, 1e-12, 1e-16] {
            let frame = Frame::from_normal(Point3::ORIGIN, Vec3::new(x, -x, -1.0)).unwrap();
            assert_orthonormal(frame);
            assert_close!(frame.x_axis(), Vec3::X, 1.1 * x + 1e-15);
        }
    }

    #[test]
    fn degenerate_input_is_rejected() {
        let p = |x| Point3::new(x, x, x);
        assert_eq!(Plane::from_points(p(0.0), p(1.0), p(2.0)), None);
        assert_eq!(Plane::from_normal(p(1.0), Vec3::ZERO), None);
        assert_eq!(Frame::from_normal(p(1.0), Vec3::ZERO), None);
    }

    #[test]
    fn plane_through_points_faces_the_counter_clockwise_side() {
        let p = |x, y| Point3::new(x, y, 2.0);
        let plane = Plane::from_points(p(0.0, 0.0), p(1.0, 0.0), p(0.0, 1.0)).unwrap();
        assert_eq!((plane.normal(), plane.offset()), (Vec3::Z, 2.0));
        assert_eq!(plane.signed_distance(Point3::new(9.0, 9.0, 5.0)), 3.0);
    }

    #[test]
    fn a_line_crosses_misses_or_lies_on_a_plane() {
        let layer = Plane::from_normal(Point3::new(0.0, 0.0, 2.0), Vec3::Z).unwrap();
        let line = |z, direction| InfiniteLine::new(Point3::new(1.0, 1.0, z), direction).unwrap();
        let slanted = line(0.0, Vec3::new(1.0, 0.0, 1.0));
        let Intersection::Point(point) = layer.intersection(slanted, 1e-9) else {
            panic!("the line is not parallel");
        };
        assert_close!(point, Point3::new(3.0, 1.0, 2.0), 1e-14);
        assert_eq!(
            layer.intersection(line(0.0, Vec3::X), 1e-9),
            Intersection::Parallel
        );
        assert_eq!(
            layer.intersection(line(2.0, Vec3::X), 1e-9),
            Intersection::Coincident
        );
        assert_eq!(layer.mirror(Point3::ORIGIN), Point3::new(0.0, 0.0, 4.0));
    }

    proptest! {
        #[test]
        fn frames_are_orthonormal(origin in point3(), normal in direction3()) {
            let frame = Frame::from_normal(origin, normal).unwrap();
            assert_orthonormal(frame);
            assert_close!(frame.z_axis(), normal, 1e-14);
        }

        #[test]
        fn local_and_global_coordinates_convert_both_ways(
            origin in point3(), normal in direction3(), p in point3(),
        ) {
            let frame = Frame::from_normal(origin, normal).unwrap();
            assert_close!(frame.to_local(frame.to_world(p)), p, 1e-11);
            assert_close!(frame.to_world(frame.to_local(p)), p, 1e-11);
            assert_close!(frame.to_affine() * p, frame.to_world(p), 1e-11);
        }

        #[test]
        fn lifted_points_lie_on_the_plane(origin in point3(), normal in direction3(), p in point2()) {
            let frame = Frame::from_normal(origin, normal).unwrap();
            let plane = Plane::from_normal(origin, normal).unwrap();
            assert_close!(plane.signed_distance(frame.lift(p)), 0.0, 1e-11);
        }

        #[test]
        fn projection_is_the_closest_point(
            origin in point3(), normal in direction3(), p in point3(),
        ) {
            let plane = Plane::from_normal(origin, normal).unwrap();
            let closest = plane.project(p);
            assert_close!(plane.signed_distance(closest), 0.0, 1e-11);
            assert_close!(p.distance(closest), plane.signed_distance(p).abs(), 1e-11);
        }
    }
}

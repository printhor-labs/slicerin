//! Helpers shared by the tests of this crate.

use proptest::{collection::vec, prelude::*};

use crate::{
    Affine2, Affine3, Arc2, Arc3, Bezier, Curve2, Curve3, Frame, Line, Nurbs, Point2, Point3,
    Rotation3, Vec2, Vec3,
};

/// Largest coordinate in random tests, in mm: about the size of a big machine.
const RANGE: f64 = 1e3;

/// Something with a distance, so that approximate results can be compared.
pub trait Distance {
    /// How far apart two values are; zero if they are equal.
    fn distance_to(self, other: Self) -> f64;
}

impl Distance for f64 {
    fn distance_to(self, other: Self) -> f64 {
        (self - other).abs()
    }
}

impl Distance for Vec2 {
    fn distance_to(self, other: Self) -> f64 {
        (self - other).norm()
    }
}

impl Distance for Vec3 {
    fn distance_to(self, other: Self) -> f64 {
        (self - other).norm()
    }
}

impl Distance for Point2 {
    fn distance_to(self, other: Self) -> f64 {
        self.distance(other)
    }
}

impl Distance for Point3 {
    fn distance_to(self, other: Self) -> f64 {
        self.distance(other)
    }
}

impl Distance for Affine2 {
    fn distance_to(self, other: Self) -> f64 {
        (self.x_axis - other.x_axis).norm()
            + (self.y_axis - other.y_axis).norm()
            + (self.translation - other.translation).norm()
    }
}

impl Distance for Affine3 {
    fn distance_to(self, other: Self) -> f64 {
        (self.x_axis - other.x_axis).norm()
            + (self.y_axis - other.y_axis).norm()
            + (self.z_axis - other.z_axis).norm()
            + (self.translation - other.translation).norm()
    }
}

/// Asserts that two values are at most `tolerance` apart. NaN always fails.
macro_rules! assert_close {
    ($left:expr, $right:expr, $tolerance:expr $(,)?) => {{
        let (left, right, tolerance): (_, _, f64) = ($left, $right, $tolerance);
        let distance = $crate::testing::Distance::distance_to(left, right);
        assert!(
            distance <= tolerance,
            "{left:?} and {right:?} are {distance:e} apart, more than {tolerance:e}"
        );
    }};
}
pub(crate) use assert_close;

/// A fingerprint of some numbers, to compare results between platforms: the FNV-1a
/// hash, over 64-bit words.
pub fn hash(values: &[f64]) -> u64 {
    values
        .iter()
        .fold(0xcbf2_9ce4_8422_2325, |hash: u64, value| {
            (hash ^ value.to_bits()).wrapping_mul(0x0100_0000_01b3)
        })
}

/// A random number between -1000 and 1000.
pub fn scalar() -> impl Strategy<Value = f64> {
    -RANGE..RANGE
}

prop_compose! {
    /// A random vector in the plane.
    pub fn vec2()(x in scalar(), y in scalar()) -> Vec2 {
        Vec2::new(x, y)
    }
}

prop_compose! {
    /// A random vector in space.
    pub fn vec3()(x in scalar(), y in scalar(), z in scalar()) -> Vec3 {
        Vec3::new(x, y, z)
    }
}

prop_compose! {
    /// A random point in the plane.
    pub fn point2()(v in vec2()) -> Point2 {
        Point2::ORIGIN + v
    }
}

prop_compose! {
    /// A random point in space.
    pub fn point3()(v in vec3()) -> Point3 {
        Point3::ORIGIN + v
    }
}

prop_compose! {
    /// A random unit vector in space.
    pub fn direction3()(v in vec3().prop_filter_map("no direction", Vec3::normalized)) -> Vec3 {
        v
    }
}

prop_compose! {
    /// A random rotation in space.
    pub fn rotation3()(axis in direction3(), angle in 0.01..6.2) -> Rotation3 {
        Rotation3::from_axis_angle(axis, angle).unwrap()
    }
}

prop_compose! {
    /// A random arc, up to a full turn in either direction.
    pub fn arc2()(
        center in point2(), radius in 0.1..RANGE, start in -10.0..10.0,
        size in 0.01..=std::f64::consts::TAU, clockwise: bool,
    ) -> Arc2 {
        let sweep = if clockwise { -size } else { size };
        Arc2::new(center, radius, start, sweep).unwrap()
    }
}

prop_compose! {
    /// A random cubic Bézier curve.
    pub fn bezier2()(a in point2(), b in point2(), c in point2(), d in point2()) -> Bezier<Point2> {
        Bezier::new([a, b, c, d])
    }
}

prop_compose! {
    /// A random NURBS of degree 1 to 4 with up to three inner knots.
    pub fn nurbs2()(degree in 1_usize..=4, inner in 0_usize..=3)(
        points in vec(point2(), degree + 1 + inner),
        weights in vec(0.5..2.0, degree + 1 + inner),
        gaps in vec(0.5..2.0, inner + 1),
        degree in Just(degree),
    ) -> Nurbs<Point2> {
        let mut knots = vec![0.0; degree];
        let mut knot = 0.0;
        for gap in gaps {
            knots.push(knot);
            knot += gap;
        }
        knots.extend(vec![knot; degree + 1]);
        Nurbs::new(degree, knots, points, weights).unwrap()
    }
}

/// A random plane curve of any kind.
pub fn curve2() -> impl Strategy<Value = Curve2> {
    prop_oneof![
        (point2(), point2()).prop_map(|(start, end)| Line::new(start, end).into()),
        arc2().prop_map(Curve2::from),
        bezier2().prop_map(Curve2::from),
        nurbs2().prop_map(Curve2::from),
    ]
}

prop_compose! {
    /// A random coordinate system.
    pub fn frame()(origin in point3(), rotation in rotation3()) -> Frame {
        Frame { origin, rotation }
    }
}

prop_compose! {
    /// A random part of a helix.
    pub fn arc3()(arc in arc2(), frame in frame(), rise in scalar()) -> Arc3 {
        Arc3::new(arc, frame, rise).unwrap()
    }
}

/// A random curve in space of any kind.
pub fn curve3() -> impl Strategy<Value = Curve3> {
    prop_oneof![
        (curve2(), frame()).prop_map(|(curve, frame)| curve.lifted(&frame)),
        arc3().prop_map(Curve3::from),
        vec(point3(), 4).prop_map(|p| Bezier::new([p[0], p[1], p[2], p[3]]).into()),
    ]
}

/// Separate triangles, as in STL files.
pub type Soup = Vec<[Point3; 3]>;

/// A box between two corners.
pub fn cuboid(min: Point3, max: Point3) -> Soup {
    let corner = |i: usize| {
        let pick = |bit: usize, low: f64, high: f64| if i >> bit & 1 == 0 { low } else { high };
        Point3::new(
            pick(0, min.x, max.x),
            pick(1, min.y, max.y),
            pick(2, min.z, max.z),
        )
    };
    let faces = [
        [0, 2, 3, 1],
        [4, 5, 7, 6],
        [0, 1, 5, 4],
        [2, 6, 7, 3],
        [0, 4, 6, 2],
        [1, 3, 7, 5],
    ];
    let halves = faces.map(|[a, b, c, d]| [[a, b, c], [a, c, d]]);
    let triangles = halves.into_iter().flatten();
    triangles.map(|triangle| triangle.map(corner)).collect()
}

/// A closed surface over a grid that wraps around in both directions. The material must
/// be on the side from which `u` and then `v` run clockwise.
fn wrapped(columns: usize, rows: usize, point: impl Fn(usize, usize) -> Point3) -> Soup {
    let mut soup = Vec::new();
    for u in 0..columns {
        for v in 0..rows {
            let (next_u, next_v) = ((u + 1) % columns, (v + 1) % rows);
            let [a, b] = [point(u, v), point(next_u, v)];
            let [c, d] = [point(next_u, next_v), point(u, next_v)];
            soup.extend([[a, b, c], [a, c, d]]);
        }
    }
    soup
}

/// A torus around the Z axis.
pub fn torus(radius: f64, thickness: f64, columns: usize, rows: usize) -> Soup {
    let angle = |i: usize, count: usize| std::f64::consts::TAU * i as f64 / count as f64;
    wrapped(columns, rows, |u, v| {
        let (sin_u, cos_u) = libm::sincos(angle(u, columns));
        let (sin_v, cos_v) = libm::sincos(angle(v, rows));
        let distance = radius + thickness * cos_v;
        Point3::new(distance * cos_u, distance * sin_u, thickness * sin_v)
    })
}

/// A sphere around the origin: an octahedron whose faces are divided and moved outwards.
pub fn sphere(radius: f64, divisions: u32) -> Soup {
    let [x, y, z] = [Vec3::X, Vec3::Y, Vec3::Z];
    let mut faces = vec![
        [x, y, z],
        [y, -x, z],
        [-x, -y, z],
        [-y, x, z],
        [y, x, -z],
        [-x, y, -z],
        [-y, -x, -z],
        [x, -y, -z],
    ];
    for _ in 0..divisions {
        let middle = |a: Vec3, b: Vec3| (a + b).normalized().unwrap();
        let divided = faces.iter().flat_map(|&[a, b, c]| {
            let [ab, bc, ca] = [middle(a, b), middle(b, c), middle(c, a)];
            [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]
        });
        faces = divided.collect();
    }
    let place = |direction: Vec3| Point3::ORIGIN + direction * radius;
    faces.into_iter().map(|face| face.map(place)).collect()
}

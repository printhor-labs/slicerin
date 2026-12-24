//! Exact points, planes and rotations.
//!
//! A line is given by two of its points, so that a point on it needs no rounding.

use std::cmp::Ordering;
use std::ops::Mul;

use super::{Point2, Point3, Rotation2, Rotation3, Vec3};
use crate::numeric::{
    Exact, Field, Formula, Interval, Orientation, orientation_2d, orientation_3d,
};

/// A point of the plane with exact coordinates, in mm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExactPoint2 {
    /// X coordinate.
    pub x: Exact,
    /// Y coordinate.
    pub y: Exact,
}

/// A point of space with exact coordinates, in mm.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExactPoint3 {
    /// X coordinate.
    pub x: Exact,
    /// Y coordinate.
    pub y: Exact,
    /// Z coordinate.
    pub z: Exact,
}

/// The plane `n · p = offset`. Its normal `n` may have any length except zero.
///
/// # References
///
/// - [Plane](https://en.wikipedia.org/wiki/Euclidean_planes_in_three-dimensional_space)
#[derive(Debug, Clone)]
pub struct ExactPlane {
    normal: [Exact; 3],
    offset: Exact,
}

/// An exact rotation of the plane: the complex number `q² / |q|²`, where `q` points to
/// half the angle and may have any length except zero.
///
/// The length of `q²` is `|q|²`, so the result has a length of exactly one without
/// computing a root. With `q / |q|` it would be needed.
///
/// # References
///
/// - [Circle group](https://en.wikipedia.org/wiki/Circle_group)
/// - [Rational points on the circle](https://en.wikipedia.org/wiki/Group_of_rational_points_on_the_unit_circle)
#[derive(Debug, Clone)]
pub struct ExactRotation2 {
    /// Cosine and sine, whose squares add up to exactly one.
    cos: Exact,
    sin: Exact,
}

/// An exact rotation of space: a quaternion `q` of any length except zero, which turns
/// `v` into `q v q* / (q q*)`. Dividing by the squared length needs no root.
///
/// # References
///
/// - [Quaternions and spatial rotation](https://en.wikipedia.org/wiki/Quaternions_and_spatial_rotation)
#[derive(Debug, Clone)]
pub struct ExactRotation3 {
    /// Real part, then the parts of i, j and k.
    parts: [Exact; 4],
}

impl From<Point2> for ExactPoint2 {
    /// Panics if a coordinate is NaN or infinite.
    fn from(point: Point2) -> Self {
        Self {
            x: Exact::new(point.x),
            y: Exact::new(point.y),
        }
    }
}

impl From<Point3> for ExactPoint3 {
    /// Panics if a coordinate is NaN or infinite.
    fn from(point: Point3) -> Self {
        Self {
            x: Exact::new(point.x),
            y: Exact::new(point.y),
            z: Exact::new(point.z),
        }
    }
}

impl ExactPoint2 {
    /// The point where the lines through `a`, `b` and through `c`, `d` cross, or `None`
    /// if they are parallel or a line has no direction.
    ///
    /// # References
    ///
    /// - [Line–line intersection](https://en.wikipedia.org/wiki/Line%E2%80%93line_intersection)
    pub fn crossing([a, b]: [&Self; 2], [c, d]: [&Self; 2]) -> Option<Self> {
        let inputs = [&a.x, &a.y, &b.x, &b.y, &c.x, &c.y, &d.x, &d.y];
        if Exact::sign_of::<CrossProduct, 8>(inputs) == Ordering::Equal {
            return None;
        }
        let [x, y] = Exact::calculate::<Crossing, 8, 2>(inputs.map(Exact::clone));
        Some(Self { x, y })
    }

    /// Direction in which the path `a → b → c` turns.
    ///
    /// # References
    ///
    /// - [Curve orientation](https://en.wikipedia.org/wiki/Curve_orientation)
    pub fn orientation(a: &Self, b: &Self, c: &Self) -> Orientation {
        let inputs = [&a.x, &a.y, &b.x, &b.y, &c.x, &c.y];
        if let Some([ax, ay, bx, by, cx, cy]) = as_floats(inputs) {
            return orientation_2d([ax, ay], [bx, by], [cx, cy]);
        }
        Exact::sign_of::<Turn, 6>(inputs).into()
    }

    /// The nearest point with `f64` coordinates.
    pub fn to_point(&self) -> Point2 {
        Point2::new(self.x.to_f64(), self.y.to_f64())
    }
}

impl ExactPoint3 {
    /// Whether `d` is above (`Greater`), on or below the plane through `a`, `b` and
    /// `c`, which run counter-clockwise when seen from above.
    ///
    /// # References
    ///
    /// - [Triple product](https://en.wikipedia.org/wiki/Triple_product)
    pub fn orientation(a: &Self, b: &Self, c: &Self, d: &Self) -> Ordering {
        let inputs = [
            &a.x, &a.y, &a.z, &b.x, &b.y, &b.z, &c.x, &c.y, &c.z, &d.x, &d.y, &d.z,
        ];
        if let Some([ax, ay, az, bx, by, bz, cx, cy, cz, dx, dy, dz]) = as_floats(inputs) {
            return orientation_3d([ax, ay, az], [bx, by, bz], [cx, cy, cz], [dx, dy, dz]);
        }
        Exact::sign_of::<Volume, 12>(inputs)
    }

    /// The nearest point with `f64` coordinates.
    pub fn to_point(&self) -> Point3 {
        Point3::new(self.x.to_f64(), self.y.to_f64(), self.z.to_f64())
    }
}

impl ExactPlane {
    /// The plane `normal · p = offset`, or `None` if the normal is zero. The normal
    /// is used as it is, so its length scales the offset.
    pub fn new(normal: Vec3, offset: f64) -> Option<Self> {
        (normal != Vec3::ZERO).then(|| Self {
            normal: [normal.x, normal.y, normal.z].map(Exact::new),
            offset: Exact::new(offset),
        })
    }

    /// Whether a point is on the side of the normal (`Greater`), on the plane, or on
    /// the other side.
    pub fn side(&self, point: &ExactPoint3) -> Ordering {
        let [nx, ny, nz] = &self.normal;
        let inputs = [nx, ny, nz, &self.offset, &point.x, &point.y, &point.z];
        Exact::sign_of::<PlaneSide, 7>(inputs)
    }

    /// The point of the plane on the line through `a` and `b`, or `None` if they are
    /// parallel.
    ///
    /// # References
    ///
    /// - [Line–plane intersection](https://en.wikipedia.org/wiki/Line%E2%80%93plane_intersection)
    pub fn crossing(&self, a: &ExactPoint3, b: &ExactPoint3) -> Option<ExactPoint3> {
        let [nx, ny, nz] = &self.normal;
        let direction = [nx, ny, nz, &a.x, &a.y, &a.z, &b.x, &b.y, &b.z];
        if Exact::sign_of::<Advance, 9>(direction) == Ordering::Equal {
            return None;
        }
        let inputs = [nx, ny, nz, &self.offset, &a.x, &a.y, &a.z, &b.x, &b.y, &b.z];
        let [x, y, z] = Exact::calculate::<PlaneCrossing, 10, 3>(inputs.map(Exact::clone));
        Some(ExactPoint3 { x, y, z })
    }
}

impl From<Rotation2> for ExactRotation2 {
    /// The rotation is rounded once: the exact one differs from it by less than
    /// 1e-15 radians.
    fn from(rotation: Rotation2) -> Self {
        // `(1 + cos θ) + i sin θ` points to half the angle. Near half a turn it
        // vanishes, so the opposite rotation is used, turned by another half.
        let direction = rotation.direction();
        let flipped = direction.x < 0.0;
        let sign = if flipped { -1.0 } else { 1.0 };
        let half = [1.0 + sign * direction.x, sign * direction.y].map(Exact::new);
        let [cos, sin] = Exact::calculate::<CosineAndSine, 2, 2>(half);
        if flipped {
            Self {
                cos: -&cos,
                sin: -&sin,
            }
        } else {
            Self { cos, sin }
        }
    }
}

impl ExactRotation2 {
    /// The rotation in the opposite direction.
    pub fn inverse(&self) -> Self {
        Self {
            cos: self.cos.clone(),
            sin: -&self.sin,
        }
    }
}

impl Mul for &ExactRotation2 {
    type Output = ExactRotation2;

    /// The rotation that applies `other` first and then `self`.
    fn mul(self, other: Self) -> ExactRotation2 {
        let [cos, sin] = Exact::calculate::<ComplexProduct, 4, 2>(
            [&self.cos, &self.sin, &other.cos, &other.sin].map(Exact::clone),
        );
        ExactRotation2 { cos, sin }
    }
}

impl Mul<&ExactPoint2> for &ExactRotation2 {
    type Output = ExactPoint2;

    /// Turns a point about the origin.
    fn mul(self, point: &ExactPoint2) -> ExactPoint2 {
        let [x, y] = Exact::calculate::<ComplexProduct, 4, 2>(
            [&self.cos, &self.sin, &point.x, &point.y].map(Exact::clone),
        );
        ExactPoint2 { x, y }
    }
}

impl From<Rotation3> for ExactRotation3 {
    /// The quaternion is used as it is, even if its length is not exactly one.
    fn from(rotation: Rotation3) -> Self {
        Self {
            parts: rotation.quaternion().map(Exact::new),
        }
    }
}

impl ExactRotation3 {
    /// The rotation in the opposite direction: the conjugate quaternion.
    pub fn inverse(&self) -> Self {
        let [w, x, y, z] = &self.parts;
        Self {
            parts: [w.clone(), -x, -y, -z],
        }
    }
}

impl Mul for &ExactRotation3 {
    type Output = ExactRotation3;

    /// The rotation that applies `other` first and then `self`.
    fn mul(self, other: Self) -> ExactRotation3 {
        let ([a, b, c, d], [e, f, g, h]) = (&self.parts, &other.parts);
        let inputs = [a, b, c, d, e, f, g, h].map(Exact::clone);
        ExactRotation3 {
            parts: Exact::calculate::<HamiltonProduct, 8, 4>(inputs),
        }
    }
}

impl Mul<&ExactPoint3> for &ExactRotation3 {
    type Output = ExactPoint3;

    /// Turns a point about the origin.
    fn mul(self, point: &ExactPoint3) -> ExactPoint3 {
        let [w, x, y, z] = &self.parts;
        let inputs = [w, x, y, z, &point.x, &point.y, &point.z].map(Exact::clone);
        let [x, y, z] = Exact::calculate::<Turned, 7, 3>(inputs);
        ExactPoint3 { x, y, z }
    }
}

/// The values of numbers that need no calculation.
fn as_floats<const N: usize>(numbers: [&Exact; N]) -> Option<[f64; N]> {
    let values = numbers.map(|number| number.interval().single());
    values
        .iter()
        .all(Option::is_some)
        .then(|| values.map(Option::unwrap_or_default))
}

fn cross<F: Field>(ax: &F, ay: &F, bx: &F, by: &F) -> F {
    ax.times(by).minus(&ay.times(bx))
}

fn dot<F: Field>(a: [&F; 3], b: [&F; 3]) -> F {
    let products = [0, 1, 2].map(|i| a[i].times(b[i]));
    products[0].plus(&products[1]).plus(&products[2])
}

/// `(b - a) × (d - c)`.
pub(crate) struct CrossProduct;

impl Formula<8, 1> for CrossProduct {
    fn evaluate<F: Field>([ax, ay, bx, by, cx, cy, dx, dy]: &[F; 8]) -> [F; 1] {
        [cross(
            &bx.minus(ax),
            &by.minus(ay),
            &dx.minus(cx),
            &dy.minus(cy),
        )]
    }
}

/// The point `a + t (b - a)` with `t = (c - a) × (d - c) / ((b - a) × (d - c))`.
pub(crate) struct Crossing;

impl Formula<8, 2> for Crossing {
    fn evaluate<F: Field>([ax, ay, bx, by, cx, cy, dx, dy]: &[F; 8]) -> [F; 2] {
        let (ux, uy) = (bx.minus(ax), by.minus(ay));
        let (vx, vy) = (dx.minus(cx), dy.minus(cy));
        let share = cross(&cx.minus(ax), &cy.minus(ay), &vx, &vy).over(&cross(&ux, &uy, &vx, &vy));
        [ax.plus(&share.times(&ux)), ay.plus(&share.times(&uy))]
    }
}

/// `(b - a) × (c - a)`.
pub(crate) struct Turn;

impl Formula<6, 1> for Turn {
    fn evaluate<F: Field>([ax, ay, bx, by, cx, cy]: &[F; 6]) -> [F; 1] {
        [cross(
            &bx.minus(ax),
            &by.minus(ay),
            &cx.minus(ax),
            &cy.minus(ay),
        )]
    }
}

/// `((b - a) × (c - a)) · (d - a)`.
struct Volume;

impl Formula<12, 1> for Volume {
    fn evaluate<F: Field>(inputs: &[F; 12]) -> [F; 1] {
        let edge = |i: usize| [0, 1, 2].map(|axis| inputs[3 * i + axis].minus(&inputs[axis]));
        let (b, c, d) = (edge(1), edge(2), edge(3));
        let normal = [(1, 2), (2, 0), (0, 1)].map(|(i, j)| cross(&b[i], &b[j], &c[i], &c[j]));
        [dot(normal.each_ref(), d.each_ref())]
    }
}

/// `n · p - offset`.
struct PlaneSide;

impl Formula<7, 1> for PlaneSide {
    fn evaluate<F: Field>([nx, ny, nz, offset, x, y, z]: &[F; 7]) -> [F; 1] {
        [dot([nx, ny, nz], [x, y, z]).minus(offset)]
    }
}

/// `n · (b - a)`.
struct Advance;

impl Formula<9, 1> for Advance {
    fn evaluate<F: Field>([nx, ny, nz, ax, ay, az, bx, by, bz]: &[F; 9]) -> [F; 1] {
        let direction = [bx.minus(ax), by.minus(ay), bz.minus(az)];
        [dot([nx, ny, nz], direction.each_ref())]
    }
}

/// `a + t (b - a)` with `t = (offset - n · a) / (n · (b - a))`.
struct PlaneCrossing;

impl Formula<10, 3> for PlaneCrossing {
    fn evaluate<F: Field>([nx, ny, nz, offset, ax, ay, az, bx, by, bz]: &[F; 10]) -> [F; 3] {
        let direction = [bx.minus(ax), by.minus(ay), bz.minus(az)];
        let normal = [nx, ny, nz];
        let missing = offset.minus(&dot(normal, [ax, ay, az]));
        let share = missing.over(&dot(normal, direction.each_ref()));
        [(ax, 0), (ay, 1), (az, 2)].map(|(a, i)| a.plus(&share.times(&direction[i])))
    }
}

/// The point of the plane through `c`, `d` and `e` on the line through `a` and `b`.
pub(crate) struct EdgeCrossing;

impl Formula<15, 3> for EdgeCrossing {
    fn evaluate<F: Field>(inputs: &[F; 15]) -> [F; 3] {
        let from = |i: usize, j: usize| {
            [0, 1, 2].map(|axis| inputs[3 * i + axis].minus(&inputs[3 * j + axis]))
        };
        let (d, e) = (from(3, 2), from(4, 2));
        let normal = [(1, 2), (2, 0), (0, 1)].map(|(i, j)| cross(&d[i], &d[j], &e[i], &e[j]));
        let (missing, direction) = (from(2, 0), from(1, 0));
        let share = dot(normal.each_ref(), missing.each_ref())
            .over(&dot(normal.each_ref(), direction.each_ref()));
        [0, 1, 2].map(|axis| inputs[axis].plus(&share.times(&direction[axis])))
    }
}

/// The point where the segments `a b` and `c d` of one plane cross, given by their
/// crossing in the first two coordinates.
pub(crate) struct CrossingInSpace;

impl Formula<12, 3> for CrossingInSpace {
    fn evaluate<F: Field>([ax, ay, az, bx, by, bz, cx, cy, _, dx, dy, _]: &[F; 12]) -> [F; 3] {
        let (ux, uy) = (bx.minus(ax), by.minus(ay));
        let (vx, vy) = (dx.minus(cx), dy.minus(cy));
        let share = cross(&cx.minus(ax), &cy.minus(ay), &vx, &vy).over(&cross(&ux, &uy, &vx, &vy));
        [
            ax.plus(&share.times(&ux)),
            ay.plus(&share.times(&uy)),
            az.plus(&share.times(&bz.minus(az))),
        ]
    }
}

/// `(r a + s b + t c) / (r + s + t)`.
pub(crate) struct WeightedMean;

impl Formula<12, 3> for WeightedMean {
    fn evaluate<F: Field>(inputs: &[F; 12]) -> [F; 3] {
        let [r, s, t] = [&inputs[9], &inputs[10], &inputs[11]];
        let total = r.plus(s).plus(t);
        [0, 1, 2].map(|axis| {
            let corners = [&inputs[axis], &inputs[3 + axis], &inputs[6 + axis]];
            dot([r, s, t], corners).over(&total)
        })
    }
}

/// Real and imaginary part of `q² / |q|²`.
struct CosineAndSine;

impl Formula<2, 2> for CosineAndSine {
    fn evaluate<F: Field>([re, im]: &[F; 2]) -> [F; 2] {
        let (re2, im2, product) = (re.times(re), im.times(im), re.times(im));
        let length2 = re2.plus(&im2);
        [
            re2.minus(&im2).over(&length2),
            product.plus(&product).over(&length2),
        ]
    }
}

/// `(a + i b) (c + i d)`.
struct ComplexProduct;

impl Formula<4, 2> for ComplexProduct {
    fn evaluate<F: Field>([a, b, c, d]: &[F; 4]) -> [F; 2] {
        [a.times(c).minus(&b.times(d)), a.times(d).plus(&b.times(c))]
    }
}

/// The product of two quaternions.
///
/// # References
///
/// - [Hamilton product](https://en.wikipedia.org/wiki/Quaternion#Hamilton_product)
struct HamiltonProduct;

impl Formula<8, 4> for HamiltonProduct {
    fn evaluate<F: Field>([a, b, c, d, e, f, g, h]: &[F; 8]) -> [F; 4] {
        let sum = |p: F, q: F, r: F, s: F| p.plus(&q).plus(&r).minus(&s);
        [
            a.times(e)
                .minus(&b.times(f))
                .minus(&c.times(g))
                .minus(&d.times(h)),
            sum(a.times(f), b.times(e), c.times(h), d.times(g)),
            sum(a.times(g), c.times(e), d.times(f), b.times(h)),
            sum(a.times(h), d.times(e), b.times(g), c.times(f)),
        ]
    }
}

/// `q v q* / (q q*)`, computed as `v + 2 (w (u × v) + u × (u × v)) / |q|²` for
/// `q = w + u`.
pub(crate) struct Turned;

impl Formula<7, 3> for Turned {
    fn evaluate<F: Field>([w, ux, uy, uz, x, y, z]: &[F; 7]) -> [F; 3] {
        let (u, v) = ([ux, uy, uz], [x, y, z]);
        let vector_product = |a: [&F; 3], b: [&F; 3]| {
            [(1, 2), (2, 0), (0, 1)].map(|(i, j)| cross(a[i], a[j], b[i], b[j]))
        };
        let once = vector_product(u, v);
        let twice = vector_product(u, once.each_ref());
        let length2 = w.times(w).plus(&dot(u, u));
        [0, 1, 2].map(|i| {
            let half = w.times(&once[i]).plus(&twice[i]).over(&length2);
            v[i].plus(&half).plus(&half)
        })
    }
}

/// The sign of `(b - a) × (p - a)`, where only an interval of `p` is known, or `None` if
/// it depends on where in the interval `p` is.
pub(crate) fn turn_of_interval(a: Point2, b: Point2, p: [Interval; 2]) -> Option<Orientation> {
    let [ax, ay, bx, by] = [a.x, a.y, b.x, b.y].map(Interval::point);
    let [turn] = Turn::evaluate(&[ax, ay, bx, by, p[0], p[1]]);
    turn.sign().map(Orientation::from)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::primitives::Vec2;
    use crate::testing::*;

    fn squared_distance(a: &ExactPoint3, b: &ExactPoint3) -> Exact {
        let square = |a: &Exact, b: &Exact| &(a - b) * &(a - b);
        &(&square(&a.x, &b.x) + &square(&a.y, &b.y)) + &square(&a.z, &b.z)
    }

    #[test]
    fn parallel_lines_do_not_cross() {
        let points = [(0.1, 0.1), (0.2, 0.2), (0.3, 0.1), (0.4, 0.2)];
        let [a, b, c, d] = points.map(|(x, y)| ExactPoint2::from(Point2::new(x, y)));
        // In binary, 0.4 - 0.3 is not exactly 0.2 - 0.1.
        assert!(ExactPoint2::crossing([&a, &b], [&c, &d]).is_some());
        assert!(ExactPoint2::crossing([&a, &b], [&a, &b]).is_none());
        assert!(ExactPoint2::crossing([&a, &a], [&c, &d]).is_none());
    }

    #[test]
    fn turning_back_and_forth_is_exact() {
        let turn = ExactRotation2::from(Rotation2::from_angle(0.3));
        let point = ExactPoint2::from(Point2::new(1.1, -2.7));
        let mut turned = point.clone();
        for _ in 0..10 {
            turned = &turn * &turned;
        }
        assert!(turned != point);
        for _ in 0..10 {
            turned = &turn.inverse() * &turned;
        }
        assert!(turned == point);
    }

    proptest! {
        #[test]
        fn crossings_are_on_both_lines(a in point2(), b in point2(), c in point2(), d in point2()) {
            let [a, b, c, d] = [a, b, c, d].map(ExactPoint2::from);
            if let Some(p) = ExactPoint2::crossing([&a, &b], [&c, &d]) {
                prop_assert_eq!(ExactPoint2::orientation(&a, &b, &p), Orientation::Collinear);
                prop_assert_eq!(ExactPoint2::orientation(&c, &d, &p), Orientation::Collinear);
                // A point next to it is not.
                let near = ExactPoint2 { x: &p.x + &Exact::new(1e-200), y: p.y.clone() };
                prop_assert_ne!(ExactPoint2::orientation(&a, &b, &near), Orientation::Collinear);
            }
        }

        #[test]
        fn plane_crossings_are_on_the_plane(
            a in point3(), b in point3(), n in vec3(), offset in scalar(),
        ) {
            let (a, b) = (ExactPoint3::from(a), ExactPoint3::from(b));
            let plane = ExactPlane::new(n, offset);
            if let Some((plane, p)) = plane.and_then(|q| q.crossing(&a, &b).map(|p| (q, p))) {
                prop_assert_eq!(plane.side(&p), Ordering::Equal);
                let close = plane.side(&a) == plane.side(&b);
                let between = (&p.x - &a.x).sign() == (&b.x - &p.x).sign();
                prop_assert_eq!(close, !between);
            }
        }

        #[test]
        fn orientations_in_space_agree(a in point3(), b in point3(), c in point3(), d in point3()) {
            let direct = (b - a).cross(c - a).dot(d - a);
            let [a, b, c, d] = [a, b, c, d].map(ExactPoint3::from);
            let sign = ExactPoint3::orientation(&a, &b, &c, &d);
            prop_assert_eq!(ExactPoint3::orientation(&b, &a, &c, &d), sign.reverse());
            if direct.abs() > 1e-3 {
                prop_assert_eq!(Some(sign), direct.partial_cmp(&0.0));
            }
            // The slow path gives the same answer as the adaptive predicate.
            let all = [&a, &b, &c, &d].map(|p| [&p.x, &p.y, &p.z]);
            let inputs: [&Exact; 12] = std::array::from_fn(|i| all[i / 3][i % 3]);
            prop_assert_eq!(Exact::sign_of::<Volume, 12>(inputs), sign);
        }

        #[test]
        fn plane_rotations_agree_and_keep_lengths(angle in -4.0..4.0, v in vec2()) {
            let rotation = Rotation2::from_angle(angle);
            let exact = ExactRotation2::from(rotation);
            let point = ExactPoint2::from(Point2::ORIGIN + v);
            let turned = &exact * &point;
            assert_close!(turned.to_point() - Point2::ORIGIN, rotation * v, 1e-11);
            let length = |p: &ExactPoint2| &(&p.x * &p.x) + &(&p.y * &p.y);
            prop_assert!(length(&turned) == length(&point));
            prop_assert!(&(&exact * &exact) * &point == &exact * &turned);
        }

        #[test]
        fn space_rotations_agree_and_keep_distances(
            r in rotation3(), s in rotation3(), a in point3(), b in point3(),
        ) {
            let (exact, other) = (ExactRotation3::from(r), ExactRotation3::from(s));
            let (p, q) = (ExactPoint3::from(a), ExactPoint3::from(b));
            let turned = &exact * &p;
            assert_close!(turned.to_point(), Point3::ORIGIN + r * (a - Point3::ORIGIN), 1e-11);
            prop_assert!(squared_distance(&turned, &(&exact * &q)) == squared_distance(&p, &q));
            prop_assert!(&(&other * &exact) * &p == &other * &turned);
            prop_assert!(&exact.inverse() * &turned == p);
        }
    }

    #[test]
    fn half_turns_are_exact() {
        for (rotation, expected) in [
            (Rotation2::IDENTITY, Vec2::new(3.0, 1.0)),
            (Rotation2::QUARTER_TURN, Vec2::new(-1.0, 3.0)),
            (
                Rotation2::QUARTER_TURN * Rotation2::QUARTER_TURN,
                Vec2::new(-3.0, -1.0),
            ),
        ] {
            let point = &ExactRotation2::from(rotation) * &ExactPoint2::from(Point2::new(3.0, 1.0));
            assert!(point == ExactPoint2::from(Point2::ORIGIN + expected));
        }
    }
}

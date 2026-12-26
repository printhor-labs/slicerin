//! Straight lines without ends.

use serde::{Deserialize, Serialize};

use crate::primitives::{Point, Point2, Point3, Vector};

/// Largest sine of the angle between two directions that is attributed to
/// rounding, so that they count as parallel.
const PARALLEL_ROUNDING: f64 = 1e-14;

/// A straight line without ends, given by a point and a unit direction. For a
/// segment, see [`Line`](crate::Line).
///
/// # References
///
/// - [Line](https://en.wikipedia.org/wiki/Line_(geometry))
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(bound(
    serialize = "P: Serialize, P::Vector: Serialize",
    deserialize = "P: Deserialize<'de>, P::Vector: Deserialize<'de>"
))]
pub struct InfiniteLine<P: Point> {
    origin: P,
    direction: P::Vector,
}

/// What a line has in common with another line or with a plane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Intersection<P> {
    /// They cross at one point.
    Point(P),
    /// They are parallel and apart.
    Parallel,
    /// The line lies on the other object.
    Coincident,
}

impl<P: Point> InfiniteLine<P> {
    /// The line through `origin` along `direction`, which may have any length.
    ///
    /// Returns `None` if `direction` cannot be normalised.
    pub fn new(origin: P, direction: P::Vector) -> Option<Self> {
        Some(Self {
            origin,
            direction: direction.normalized()?,
        })
    }

    /// The line from `a` towards `b`.
    ///
    /// Returns `None` if the points coincide.
    pub fn through(a: P, b: P) -> Option<Self> {
        Self::new(a, b - a)
    }

    /// The point that defines the line, at position 0.
    pub fn origin(self) -> P {
        self.origin
    }

    /// The unit direction.
    pub fn direction(self) -> P::Vector {
        self.direction
    }

    /// The point at a signed distance from the origin along the direction, in mm.
    pub fn point_at(self, position: f64) -> P {
        self.origin + self.direction * position
    }

    /// The position of the point of the line that is closest to `point`:
    /// `(p - o) · d`, in mm.
    ///
    /// # References
    ///
    /// - [Vector projection](https://en.wikipedia.org/wiki/Vector_projection)
    pub fn position_of(self, point: P) -> f64 {
        (point - self.origin).dot(self.direction)
    }

    /// The orthogonal projection of a point on the line, which is its closest point.
    ///
    /// # References
    ///
    /// - [Vector projection](https://en.wikipedia.org/wiki/Vector_projection)
    pub fn project(self, point: P) -> P {
        self.point_at(self.position_of(point))
    }

    /// Distance from a point to the line, in mm.
    ///
    /// # References
    ///
    /// - [Distance from a point to a line](https://en.wikipedia.org/wiki/Distance_from_a_point_to_a_line)
    pub fn distance(self, point: P) -> f64 {
        point.distance(self.project(point))
    }

    /// The mirror image of a point on the other side of the line. In space, this is
    /// half a turn about the line.
    ///
    /// # References
    ///
    /// - [Reflection](https://en.wikipedia.org/wiki/Reflection_(mathematics))
    pub fn mirror(self, point: P) -> P {
        let foot = self.project(point);
        foot + (foot - point)
    }

    /// Where the line meets an object for which `rate` is the change of the signed
    /// distance per millimetre of line, and `distance` is that of the origin.
    pub(crate) fn intersection_at(
        self,
        distance: f64,
        rate: f64,
        tolerance: f64,
    ) -> Intersection<P> {
        if rate.abs() > PARALLEL_ROUNDING {
            Intersection::Point(self.point_at(-distance / rate))
        } else if distance.abs() <= tolerance {
            Intersection::Coincident
        } else {
            Intersection::Parallel
        }
    }
}

impl InfiniteLine<Point3> {
    /// Where the line passes through a triangle, as a position for
    /// [`point_at`](Self::point_at), or `None` if it misses it or lies in its plane.
    ///
    /// The plane and the barycentric coordinates are solved together. The answer is
    /// rounded, so it is meant to find what the user points at, never to decide topology.
    ///
    /// # References
    ///
    /// - T. Möller and B. Trumbore (1997), *Fast, minimum storage ray-triangle
    ///   intersection*,
    ///   [doi:10.1080/10867651.1997.10487468](https://doi.org/10.1080/10867651.1997.10487468)
    /// - [Möller–Trumbore intersection algorithm](https://en.wikipedia.org/wiki/M%C3%B6ller%E2%80%93Trumbore_intersection_algorithm)
    pub fn triangle_crossing(self, [a, b, c]: [Point3; 3]) -> Option<f64> {
        let (ab, ac) = (b - a, c - a);
        let across = self.direction.cross(ac);
        let determinant = ab.dot(across);
        if determinant == 0.0 {
            return None;
        }
        let from_a = self.origin - a;
        let u = from_a.dot(across) / determinant;
        let along = from_a.cross(ab);
        let v = self.direction.dot(along) / determinant;
        let is_inside = u >= 0.0 && v >= 0.0 && u + v <= 1.0;
        is_inside.then(|| ac.dot(along) / determinant)
    }
}

impl InfiniteLine<Point2> {
    /// Signed distance from the line to a point, `d × (p - o)`, in mm. Positive on
    /// the left of the direction.
    ///
    /// # References
    ///
    /// - [Distance from a point to a line](https://en.wikipedia.org/wiki/Distance_from_a_point_to_a_line)
    pub fn signed_distance(self, point: Point2) -> f64 {
        self.direction.cross(point - self.origin)
    }

    /// Where two lines cross. Parallel lines at most `tolerance` mm apart are
    /// coincident.
    ///
    /// The position on this line is `-s / (d₂ × d₁)`, where `s` is the signed
    /// distance from the other line to this origin. For nearly parallel lines the
    /// result is far away and imprecise.
    ///
    /// # References
    ///
    /// - [Line–line intersection](https://en.wikipedia.org/wiki/Line%E2%80%93line_intersection)
    pub fn intersection(self, other: Self, tolerance: f64) -> Intersection<Point2> {
        let distance = other.signed_distance(self.origin);
        let rate = other.direction.cross(self.direction);
        self.intersection_at(distance, rate, tolerance)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;
    use crate::{Point3, Vec2};

    fn line(a: (f64, f64), b: (f64, f64)) -> InfiniteLine<Point2> {
        InfiniteLine::through(Point2::new(a.0, a.1), Point2::new(b.0, b.1)).unwrap()
    }

    #[test]
    fn a_line_passes_through_a_triangle_or_misses_it() {
        let point = Point3::new;
        let triangle = [
            point(0.0, 0.0, 2.0),
            point(4.0, 0.0, 2.0),
            point(0.0, 4.0, 2.0),
        ];
        let crossing = |origin: Point3, end: Point3| {
            let line = InfiniteLine::through(origin, end).unwrap();
            line.triangle_crossing(triangle)
        };
        let below = point(1.0, 1.0, 0.0);
        assert_eq!(crossing(below, point(1.0, 1.0, 1.0)), Some(2.0));
        // Behind the origin, and from the other side.
        assert_eq!(crossing(below, point(1.0, 1.0, -1.0)), Some(-2.0));
        assert_eq!(crossing(point(3.0, 3.0, 0.0), point(3.0, 3.0, 1.0)), None);
        // In its plane and parallel to it.
        assert_eq!(crossing(point(-1.0, 1.0, 2.0), point(1.0, 1.0, 2.0)), None);
        assert_eq!(crossing(point(-1.0, 1.0, 3.0), point(1.0, 1.0, 3.0)), None);
    }

    #[test]
    fn lines_cross_are_parallel_or_coincide() {
        let diagonal = line((0.0, 0.0), (1.0, 1.0));
        let crossing = diagonal.intersection(line((0.0, 4.0), (4.0, 0.0)), 1e-9);
        let Intersection::Point(point) = crossing else {
            panic!("{crossing:?}");
        };
        assert_close!(point, Point2::new(2.0, 2.0), 1e-14);
        let apart = line((0.0, 1.0), (1.0, 2.0));
        assert_eq!(diagonal.intersection(apart, 1e-9), Intersection::Parallel);
        assert_eq!(diagonal.intersection(apart, 1.0), Intersection::Coincident);
        let reversed = line((5.0, 5.0), (3.0, 3.0));
        assert_eq!(
            diagonal.intersection(reversed, 1e-9),
            Intersection::Coincident
        );
    }

    #[test]
    fn a_point_does_not_define_a_line() {
        assert_eq!(InfiniteLine::through(Point2::ORIGIN, Point2::ORIGIN), None);
    }

    #[test]
    fn projection_reaches_beyond_the_defining_points() {
        let x_axis = line((0.0, 0.0), (2.0, 0.0));
        let point = Point2::new(10.0, 3.0);
        assert_eq!(x_axis.project(point), Point2::new(10.0, 0.0));
        assert_eq!(x_axis.signed_distance(point), 3.0);
        assert_eq!(x_axis.mirror(point), Point2::new(10.0, -3.0));
    }

    proptest! {
        #[test]
        fn the_crossing_is_on_both_lines(
            a in point2(), b in point2(), c in point2(), d in point2(),
        ) {
            let first = InfiniteLine::through(a, b).unwrap();
            let second = InfiniteLine::through(c, d).unwrap();
            let sine = first.direction().cross(second.direction());
            prop_assume!(sine.abs() > 1e-3);
            let Intersection::Point(point) = first.intersection(second, 1e-9) else {
                panic!("the lines are not parallel");
            };
            assert_close!(first.distance(point), 0.0, 1e-8);
            assert_close!(second.distance(point), 0.0, 1e-8);
        }

        #[test]
        fn projection_is_perpendicular_and_closest(
            a in point3(), direction in direction3(), p in point3(), other in scalar(),
        ) {
            let line = InfiniteLine::<Point3>::new(a, direction).unwrap();
            let foot = line.project(p);
            assert_close!((p - foot).dot(direction), 0.0, 1e-11);
            prop_assert!(line.distance(p) <= p.distance(line.point_at(other)) + 1e-11);
        }

        #[test]
        fn mirroring_twice_changes_nothing(a in point2(), b in point2(), p in point2()) {
            let line = InfiniteLine::through(a, b).unwrap();
            assert_close!(line.mirror(line.mirror(p)), p, 1e-11);
            assert_close!(line.signed_distance(line.mirror(p)), -line.signed_distance(p), 1e-11);
            assert_close!(line.signed_distance(p).abs(), line.distance(p), 1e-11);
        }

        #[test]
        fn the_left_side_is_positive(a in point2(), b in point2(), distance in 0.1..100.0) {
            let line = InfiniteLine::through(a, b).unwrap();
            let left: Vec2 = line.direction().perpendicular();
            assert_close!(line.signed_distance(a + left * distance), distance, 1e-11);
        }
    }
}

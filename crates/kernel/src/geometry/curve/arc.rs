//! Circular arcs.

use serde::{Deserialize, Serialize};
use std::f64::consts::{FRAC_PI_2, TAU};

use super::algorithms::{self, assert_positive};
use super::{Curve, Nurbs, PlanarCurve, Sample};
use crate::primitives::{Affine2, Bounds2, Point2, Rotation2, Vec2};

/// Largest relative difference between the scales of two directions, or cosine of
/// the angle between them, that is attributed to rounding in a transform.
const SIMILARITY_ROUNDING: f64 = 1e-14;

/// An arc of a circle, up to a full turn.
///
/// Point at `t`: `centre + r (cos θ, sin θ)`, with `θ = start angle + t · sweep`.
///
/// # References
///
/// - [Circular arc](https://en.wikipedia.org/wiki/Circular_arc)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Arc2 {
    center: Point2,
    radius: f64,
    start_angle: f64,
    sweep: f64,
}

impl Arc2 {
    /// Creates an arc from angles in radians. A positive `sweep` runs
    /// counter-clockwise and a negative one clockwise.
    ///
    /// Returns `None` unless all values are finite, the radius is positive, and
    /// the sweep is neither zero nor more than a full turn.
    pub fn new(center: Point2, radius: f64, start_angle: f64, sweep: f64) -> Option<Self> {
        let finite = [center.x, center.y, radius, start_angle, sweep]
            .iter()
            .all(|value| value.is_finite());
        let valid = finite && radius > 0.0 && sweep != 0.0 && sweep.abs() <= TAU;
        valid.then_some(Self {
            center,
            radius,
            start_angle,
            sweep,
        })
    }

    /// Creates a full counter-clockwise circle that starts at angle zero.
    ///
    /// Returns `None` unless the values are finite and the radius is positive.
    pub fn circle(center: Point2, radius: f64) -> Option<Self> {
        Self::new(center, radius, 0.0, TAU)
    }

    /// The arc that starts at `a`, passes through `b` and ends at `c`.
    ///
    /// Returns `None` if they are on a line or two of them are equal. The centre is where the
    /// lines meet that divide `a b` and `a c` in the middle at a right angle.
    ///
    /// # References
    ///
    /// - [Circumcircle](https://en.wikipedia.org/wiki/Circumcircle#Circumcenter_coordinates)
    pub fn through(a: Point2, b: Point2, c: Point2) -> Option<Self> {
        let (u, v) = (b - a, c - a);
        let double = 2.0 * u.cross(v);
        if double == 0.0 {
            return None;
        }
        let (u2, v2) = (u.dot(u), v.dot(v));
        let to_center = Vec2::new(v.y * u2 - u.y * v2, u.x * v2 - v.x * u2) / double;
        let center = a + to_center;
        let angle = |point: Point2| {
            let ray = point - center;
            libm::atan2(ray.y, ray.x)
        };
        let start = angle(a);
        let turn = (angle(c) - start).rem_euclid(TAU);
        // Counter-clockwise if the three points are.
        let sweep = if double > 0.0 { turn } else { turn - TAU };
        Self::new(center, to_center.norm(), start, sweep)
    }

    /// The centre of the circle.
    pub fn center(&self) -> Point2 {
        self.center
    }

    /// The radius, in mm.
    pub fn radius(&self) -> f64 {
        self.radius
    }

    /// The angle of the first point, in radians.
    pub fn start_angle(&self) -> f64 {
        self.start_angle
    }

    /// The signed angle covered by the arc, in radians.
    pub fn sweep(&self) -> f64 {
        self.sweep
    }

    /// The same points as a rational quadratic NURBS. Exact, but the parameter
    /// advances at a slightly uneven speed.
    ///
    /// Each piece covers at most a quarter turn `2φ`. Its middle control point is
    /// where the end tangents meet, at `r / cos φ`, with weight `cos φ`.
    ///
    /// # References
    ///
    /// - L. Piegl and W. Tiller (1997), *The NURBS Book*, chapter 7,
    ///   [doi:10.1007/978-3-642-59223-2](https://doi.org/10.1007/978-3-642-59223-2)
    pub fn to_nurbs(&self) -> Nurbs<Point2> {
        let pieces = (self.sweep.abs() / FRAC_PI_2).ceil();
        let half_step = 0.5 / pieces;
        let middle_weight = libm::cos(self.sweep * half_step);

        let mut knots = vec![0.0; 3];
        let mut points = vec![self.start()];
        let mut weights = vec![1.0];
        for i in 1..=pieces as u32 {
            let end = f64::from(i) / pieces;
            let tangents_meet = self.direction(end - half_step) * (self.radius / middle_weight);
            points.extend([self.center + tangents_meet, self.point(end)]);
            weights.extend([middle_weight, 1.0]);
            knots.extend([end, end]);
        }
        knots.push(1.0);
        Nurbs::new(2, knots, points, weights).expect("an arc is a valid NURBS")
    }

    /// This arc after a transform, or `None` if the result is not an arc.
    ///
    /// # References
    ///
    /// - [Similarity](https://en.wikipedia.org/wiki/Similarity_(geometry))
    pub(super) fn transformed(&self, transform: &Affine2) -> Option<Self> {
        let (x, y) = (transform.x_axis, transform.y_axis);
        let scale = x.norm();
        let is_similarity = (y.norm() - scale).abs() <= SIMILARITY_ROUNDING * scale
            && x.dot(y).abs() <= SIMILARITY_ROUNDING * scale * scale;
        if !is_similarity {
            return None;
        }
        let start = *transform * self.direction(0.0);
        Self::new(
            *transform * self.center,
            self.radius * scale,
            start.angle(),
            self.sweep * transform.determinant().signum(),
        )
    }

    /// Unit vector from the centre to the point at `t`.
    fn direction(&self, t: f64) -> Vec2 {
        Rotation2::from_angle(self.start_angle + self.sweep * t).direction()
    }

    /// Parameter of the point at `angle`, or `None` if the arc does not reach it.
    fn parameter_of_angle(&self, angle: f64) -> Option<f64> {
        let turned = ((angle - self.start_angle) * self.sweep.signum()).rem_euclid(TAU);
        let parameter = turned / self.sweep.abs();
        (parameter <= 1.0).then_some(parameter)
    }
}

impl Curve for Arc2 {
    type Point = Point2;

    fn point(&self, t: f64) -> Point2 {
        self.center + self.direction(t) * self.radius
    }

    /// `r · sweep · (-sin θ, cos θ)`.
    fn derivative(&self, t: f64) -> Vec2 {
        self.direction(t).perpendicular() * (self.radius * self.sweep)
    }

    /// `-r · sweep² · (cos θ, sin θ)`.
    fn second_derivative(&self, t: f64) -> Vec2 {
        -self.direction(t) * (self.radius * self.sweep * self.sweep)
    }

    fn split(&self, t: f64) -> Option<(Self, Self)> {
        if !(0.0 < t && t < 1.0) {
            return None;
        }
        let first = self.sweep * t;
        let before = Self::new(self.center, self.radius, self.start_angle, first)?;
        let after = Self::new(
            self.center,
            self.radius,
            self.start_angle + first,
            self.sweep - first,
        )?;
        Some((before, after))
    }

    fn reversed(&self) -> Self {
        Self {
            start_angle: self.start_angle + self.sweep,
            sweep: -self.sweep,
            ..*self
        }
    }

    /// `r · |sweep|`.
    ///
    /// # References
    ///
    /// - [Circular arc](https://en.wikipedia.org/wiki/Circular_arc#Length)
    fn length(&self, _tolerance: f64) -> f64 {
        self.radius * self.sweep.abs()
    }

    fn parameter_at_length(&self, length: f64, tolerance: f64) -> f64 {
        (length / self.length(tolerance)).clamp(0.0, 1.0)
    }

    /// The point in the direction of `target` from the centre if the arc reaches
    /// it, otherwise the nearer end.
    ///
    /// # References
    ///
    /// - [Circle](https://en.wikipedia.org/wiki/Circle#Properties)
    fn closest(&self, target: Point2, _tolerance: f64) -> Sample<Point2> {
        let from_center = target - self.center;
        let parameter = self
            .parameter_of_angle(from_center.angle())
            .unwrap_or_else(|| {
                if target.distance(self.start()) <= target.distance(self.end()) {
                    0.0
                } else {
                    1.0
                }
            });
        Sample {
            parameter,
            point: self.point(parameter),
        }
    }

    /// Equal steps. A chord that spans an angle `θ` is `r (1 - cos(θ/2))` from its
    /// arc, so the largest step is `4 asin √(tolerance / 2r)`. Steps never exceed
    /// a quarter turn, so that a small circle does not collapse.
    ///
    /// # References
    ///
    /// - [Circular segment](https://en.wikipedia.org/wiki/Circular_segment)
    fn flatten(&self, tolerance: f64) -> Vec<Sample<Point2>> {
        assert_positive(tolerance);
        let ratio = (tolerance / (2.0 * self.radius)).min(1.0);
        let step = (4.0 * libm::asin(ratio.sqrt())).min(FRAC_PI_2);
        let count = (self.sweep.abs() / step).ceil() as usize;
        (0..=count)
            .map(|i| {
                let parameter = i as f64 / count as f64;
                Sample {
                    parameter,
                    point: self.point(parameter),
                }
            })
            .collect()
    }
}

impl PlanarCurve for Arc2 {
    /// The box around both ends and those points at a multiple of a quarter turn
    /// that the arc reaches, where a coordinate is extreme.
    ///
    /// # References
    ///
    /// - [Minimum bounding box](https://en.wikipedia.org/wiki/Minimum_bounding_box)
    fn bounds(&self, _tolerance: f64) -> Bounds2 {
        let ends = Bounds2::from_point(self.start()).union(Bounds2::from_point(self.end()));
        [Vec2::X, Vec2::Y, -Vec2::X, -Vec2::Y]
            .into_iter()
            .filter(|axis| self.parameter_of_angle(axis.angle()).is_some())
            .map(|axis| Bounds2::from_point(self.center + axis * self.radius))
            .fold(ends, Bounds2::union)
    }

    /// `½ (r² · sweep + c × (end - start))`, where `c` is the centre.
    ///
    /// # References
    ///
    /// - [Green's theorem](https://en.wikipedia.org/wiki/Green%27s_theorem#Area_calculation)
    fn area_integral(&self, _tolerance: f64) -> f64 {
        let center = self.center - Point2::ORIGIN;
        let sector = self.radius * self.radius * self.sweep;
        (sector + center.cross(self.end() - self.start())) / 2.0
    }

    fn moment_integral(&self, tolerance: f64) -> Vec2 {
        algorithms::moment_of_smooth(self, tolerance)
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;

    #[test]
    fn invalid_arcs_are_rejected() {
        let arc = |radius, start, sweep| Arc2::new(Point2::ORIGIN, radius, start, sweep);
        assert!(arc(1.0, 0.0, -TAU).is_some());
        for (radius, start, sweep) in [
            (0.0, 0.0, 1.0),
            (-1.0, 0.0, 1.0),
            (1.0, 0.0, 0.0),
            (1.0, 0.0, 6.3),
            (1.0, f64::NAN, 1.0),
            (f64::INFINITY, 0.0, 1.0),
        ] {
            assert_eq!(arc(radius, start, sweep), None);
        }
    }

    #[test]
    fn a_circle_has_its_length_area_and_bounds() {
        let circle = Arc2::circle(Point2::new(5.0, -3.0), 2.0).unwrap();
        assert_close!(circle.length(1e-9), 4.0 * PI, 1e-14);
        assert_close!(circle.area_integral(1e-9), 4.0 * PI, 1e-13);
        let bounds = circle.bounds(1e-9);
        assert_close!(bounds.min(), Point2::new(3.0, -5.0), 1e-14);
        assert_close!(bounds.max(), Point2::new(7.0, -1.0), 1e-14);
    }

    #[test]
    fn bounds_only_include_the_extremes_that_are_reached() {
        let arc = Arc2::new(Point2::ORIGIN, 1.0, PI / 4.0, FRAC_PI_2).unwrap();
        let half = 0.5_f64.sqrt();
        assert_close!(arc.bounds(1e-9).min(), Point2::new(-half, half), 1e-15);
        assert_close!(arc.bounds(1e-9).max(), Point2::new(half, 1.0), 1e-15);
    }

    #[test]
    fn a_small_circle_does_not_collapse_when_flattened() {
        let circle = Arc2::circle(Point2::ORIGIN, 1e-3).unwrap();
        assert_eq!(circle.flatten(1.0).len(), 5);
    }

    #[test]
    fn a_circle_and_its_nurbs_are_the_same() {
        let circle = Arc2::circle(Point2::new(5.0, -3.0), 2.0).unwrap();
        let nurbs = circle.to_nurbs();
        assert_eq!(nurbs.points().len(), 9);
        assert_close!(nurbs.length(1e-10), circle.length(1e-10), 1e-10);
        assert_close!(
            nurbs.area_integral(1e-10),
            circle.area_integral(1e-10),
            1e-10
        );
        for i in 0..=100 {
            let point = nurbs.point(f64::from(i) / 100.0);
            assert_close!(point.distance(circle.center()), 2.0, 1e-14);
        }
    }

    proptest! {
        #[test]
        fn arcs_and_their_nurbs_are_the_same(arc in arc2(), t in 0.0..1.0) {
            let nurbs = arc.to_nurbs();
            let on_nurbs = nurbs.point(t);
            assert_close!(arc.closest(on_nurbs, 1e-9).point, on_nurbs, 1e-10);
            let on_arc = arc.point(t);
            assert_close!(nurbs.closest(on_arc, 1e-7).point, on_arc, 2e-7);
            assert_close!(nurbs.length(1e-9), arc.length(1e-9), 1e-8);
            assert_close!(nurbs.area_integral(1e-7), arc.area_integral(1e-7), 1e-6);
        }
    }
}

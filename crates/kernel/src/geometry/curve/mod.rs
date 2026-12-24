//! Curves, the exact form of every shape in Slicerin.
//!
//! [`Curve`] has the operations that every curve supports, in the plane or in
//! space, and [`PlanarCurve`] those that only make sense in the plane. [`Curve2`]
//! is any of the four kinds of plane curve, and [`Curve3`] the same in space.
//!
//! All curves run over the parameter `t ∈ [0, 1]`. The parameter is not
//! proportional to length, except for lines and arcs.
//!
//! Methods that approximate take an absolute tolerance and panic if it is not
//! positive. It should stay well above the rounding error of the coordinates,
//! about 1e-13 mm for a part of one metre; below that, they become very slow.

pub(crate) mod algorithms;
mod arc;
mod arc3;
mod bezier;
pub(crate) mod enclosure;
mod line;
mod nurbs;

pub use arc::Arc2;
pub use arc3::Arc3;
pub use bezier::Bezier;
pub use line::Line;
pub use nurbs::{InvalidNurbs, Nurbs};

use crate::primitives::{Affine2, Bounds2, Frame, Point, Point2, Point3, Vec2};
use serde::{Deserialize, Serialize};

/// The vector type of a curve's points.
type VectorOf<C> = <<C as Curve>::Point as Point>::Vector;

/// A point of a curve together with its parameter.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample<P> {
    /// Where the point is along the curve, from 0 to 1.
    pub parameter: f64,
    /// The position.
    pub point: P,
}

/// The operations that every curve supports.
///
/// Parameters outside `[0, 1]` are not allowed unless a method says otherwise.
///
/// # References
///
/// - L. Piegl and W. Tiller (1997), *The NURBS Book*,
///   [doi:10.1007/978-3-642-59223-2](https://doi.org/10.1007/978-3-642-59223-2)
pub trait Curve: Clone {
    /// The type of the curve's points, [`Point2`] or [`Point3`](crate::Point3).
    type Point: Point;

    /// The point at parameter `t`.
    fn point(&self, t: f64) -> Self::Point;

    /// First derivative with respect to `t`, in mm. It has the direction of the
    /// tangent and can be zero, for example at a cusp.
    fn derivative(&self, t: f64) -> VectorOf<Self>;

    /// Second derivative with respect to `t`, in mm.
    fn second_derivative(&self, t: f64) -> VectorOf<Self>;

    /// The first point.
    fn start(&self) -> Self::Point {
        self.point(0.0)
    }

    /// The last point.
    fn end(&self) -> Self::Point {
        self.point(1.0)
    }

    /// The parts before and after `t`, each with its own parameter from 0 to 1.
    ///
    /// Returns `None` unless `t` is strictly between 0 and 1.
    fn split(&self, t: f64) -> Option<(Self, Self)>;

    /// The part between two parameters.
    ///
    /// Returns `None` unless `0 ≤ from < to ≤ 1`.
    fn trim(&self, from: f64, to: f64) -> Option<Self> {
        if !(0.0 <= from && from < to && to <= 1.0) {
            return None;
        }
        let before_end = if to < 1.0 {
            self.split(to)?.0
        } else {
            self.clone()
        };
        if from > 0.0 {
            Some(before_end.split(from / to)?.1)
        } else {
            Some(before_end)
        }
    }

    /// The same points in the opposite direction.
    fn reversed(&self) -> Self;

    /// Arc length `∫ ‖c'(t)‖ dt`, in mm, with an estimated error below
    /// `tolerance`. Exact for lines and arcs.
    ///
    /// # References
    ///
    /// - [Arc length](https://en.wikipedia.org/wiki/Arc_length)
    fn length(&self, tolerance: f64) -> f64;

    /// The parameter where the arc length from the start is `length`, to within
    /// `tolerance` mm of length. Lengths beyond an end give that end.
    ///
    /// # References
    ///
    /// - [Arc length](https://en.wikipedia.org/wiki/Arc_length)
    fn parameter_at_length(&self, length: f64, tolerance: f64) -> f64;

    /// A point of the curve whose distance to `target` exceeds the smallest one
    /// by at most `tolerance`. If several are equally close, any of them.
    fn closest(&self, target: Self::Point, tolerance: f64) -> Sample<Self::Point>;

    /// Points of the curve, including both ends, such that the polyline through
    /// them is never further than `tolerance` from the curve, nor the curve from
    /// the polyline (their Hausdorff distance).
    ///
    /// # References
    ///
    /// - [Hausdorff distance](https://en.wikipedia.org/wiki/Hausdorff_distance)
    fn flatten(&self, tolerance: f64) -> Vec<Sample<Self::Point>>;
}

/// The operations that only plane curves support.
pub trait PlanarCurve: Curve<Point = Point2> {
    /// A box that contains the curve and extends at most `tolerance` beyond it on
    /// each side. Tight for all curves except NURBS.
    ///
    /// # References
    ///
    /// - [Minimum bounding box](https://en.wikipedia.org/wiki/Minimum_bounding_box)
    fn bounds(&self, tolerance: f64) -> Bounds2;

    /// Green integral `½ ∫ (x dy - y dx)`, in mm², with an estimated error below
    /// `tolerance` mm². Exact for all curves except NURBS.
    ///
    /// Added up over a closed loop, it is the enclosed area: positive if the loop
    /// runs counter-clockwise. For an open curve, it is the signed area swept by
    /// the segment from the origin.
    ///
    /// # References
    ///
    /// - [Green's theorem](https://en.wikipedia.org/wiki/Green%27s_theorem#Area_calculation)
    fn area_integral(&self, tolerance: f64) -> f64;

    /// Integral `⅓ ∫ p (p × dp)`, in mm³, with an estimated error below
    /// `tolerance` mm³ in each component. Exact for lines and Bézier curves.
    ///
    /// Added up over a closed loop, it is the enclosed area times its centroid.
    ///
    /// # References
    ///
    /// - [Centroid](https://en.wikipedia.org/wiki/Centroid#Of_a_polygon)
    /// - [Green's theorem](https://en.wikipedia.org/wiki/Green%27s_theorem)
    fn moment_integral(&self, tolerance: f64) -> Vec2;
}

/// Any plane curve.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve2 {
    /// A straight segment.
    Line(Line<Point2>),
    /// A circular arc.
    Arc(Arc2),
    /// A cubic Bézier curve.
    Bezier(Bezier<Point2>),
    /// A non-uniform rational B-spline.
    Nurbs(Nurbs<Point2>),
}

/// Any curve in space. Its arcs may also rise, which makes them helices.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Curve3 {
    /// A straight segment.
    Line(Line<Point3>),
    /// A circular arc or part of a helix.
    Arc(Arc3),
    /// A cubic Bézier curve.
    Bezier(Bezier<Point3>),
    /// A non-uniform rational B-spline.
    Nurbs(Nurbs<Point3>),
}

/// Evaluates an expression for whichever curve the enum contains.
macro_rules! for_each_kind {
    ($Curve:ident, $curve:expr, $inner:ident => $result:expr) => {
        match $curve {
            $Curve::Line($inner) => $result,
            $Curve::Arc($inner) => $result,
            $Curve::Bezier($inner) => $result,
            $Curve::Nurbs($inner) => $result,
        }
    };
}

/// Implements [`Curve`] for an enum with the four kinds, and its conversions from them.
macro_rules! impl_curve {
    ($Curve:ident, $Point:ident, $Arc:ident) => {
        impl Curve for $Curve {
            type Point = $Point;

            fn point(&self, t: f64) -> $Point {
                for_each_kind!($Curve, self, curve => curve.point(t))
            }

            fn derivative(&self, t: f64) -> VectorOf<Self> {
                for_each_kind!($Curve, self, curve => curve.derivative(t))
            }

            fn second_derivative(&self, t: f64) -> VectorOf<Self> {
                for_each_kind!($Curve, self, curve => curve.second_derivative(t))
            }

            fn start(&self) -> $Point {
                for_each_kind!($Curve, self, curve => curve.start())
            }

            fn end(&self) -> $Point {
                for_each_kind!($Curve, self, curve => curve.end())
            }

            fn split(&self, t: f64) -> Option<(Self, Self)> {
                for_each_kind!($Curve, self, curve => {
                    let (before, after) = curve.split(t)?;
                    Some((before.into(), after.into()))
                })
            }

            fn reversed(&self) -> Self {
                for_each_kind!($Curve, self, curve => curve.reversed().into())
            }

            fn length(&self, tolerance: f64) -> f64 {
                for_each_kind!($Curve, self, curve => curve.length(tolerance))
            }

            fn parameter_at_length(&self, length: f64, tolerance: f64) -> f64 {
                for_each_kind!($Curve, self, curve => curve.parameter_at_length(length, tolerance))
            }

            fn closest(&self, target: $Point, tolerance: f64) -> Sample<$Point> {
                for_each_kind!($Curve, self, curve => curve.closest(target, tolerance))
            }

            fn flatten(&self, tolerance: f64) -> Vec<Sample<$Point>> {
                for_each_kind!($Curve, self, curve => curve.flatten(tolerance))
            }
        }

        impl From<Line<$Point>> for $Curve {
            fn from(line: Line<$Point>) -> Self {
                Self::Line(line)
            }
        }

        impl From<$Arc> for $Curve {
            fn from(arc: $Arc) -> Self {
                Self::Arc(arc)
            }
        }

        impl From<Bezier<$Point>> for $Curve {
            fn from(bezier: Bezier<$Point>) -> Self {
                Self::Bezier(bezier)
            }
        }

        impl From<Nurbs<$Point>> for $Curve {
            fn from(nurbs: Nurbs<$Point>) -> Self {
                Self::Nurbs(nurbs)
            }
        }
    };
}

impl_curve!(Curve2, Point2, Arc2);
impl_curve!(Curve3, Point3, Arc3);

impl Curve2 {
    /// This curve after an affine transform.
    ///
    /// The kind of curve is preserved, except that an arc becomes a NURBS if the
    /// transform does not scale equally in all directions, because the result is
    /// then an elliptical arc. The conversion is exact.
    ///
    /// # References
    ///
    /// - [Affine transformation](https://en.wikipedia.org/wiki/Affine_transformation)
    pub fn transformed(&self, transform: &Affine2) -> Self {
        let apply = |point| *transform * point;
        match self {
            Self::Line(line) => Line::new(apply(line.start), apply(line.end)).into(),
            Self::Bezier(bezier) => bezier.map_points(apply).into(),
            Self::Nurbs(nurbs) => nurbs.map_points(apply).into(),
            Self::Arc(arc) => match arc.transformed(transform) {
                Some(arc) => arc.into(),
                None => arc.to_nurbs().map_points(apply).into(),
            },
        }
    }
}

impl Curve2 {
    /// This curve placed in space: drawn in the X and Y of a frame, such as that of a
    /// layer. The kind of curve is preserved.
    ///
    /// # References
    ///
    /// - [Rigid transformation](https://en.wikipedia.org/wiki/Rigid_transformation)
    pub fn lifted(&self, frame: &Frame) -> Curve3 {
        let lift = |point| frame.lift(point);
        match self {
            Self::Line(line) => Line::new(lift(line.start), lift(line.end)).into(),
            Self::Arc(arc) => Arc3::flat(*arc, *frame).into(),
            Self::Bezier(bezier) => bezier.map_points(lift).into(),
            Self::Nurbs(nurbs) => nurbs.map_points(lift).into(),
        }
    }
}

impl Curve3 {
    /// Whether no value of the curve is infinite or NaN.
    pub fn is_finite(&self) -> bool {
        match self {
            Self::Line(line) => line.start.is_finite() && line.end.is_finite(),
            Self::Bezier(bezier) => bezier.points.iter().all(|point| point.is_finite()),
            Self::Arc(_) | Self::Nurbs(_) => true, // Checked when they are created.
        }
    }
}

impl PlanarCurve for Curve2 {
    fn bounds(&self, tolerance: f64) -> Bounds2 {
        for_each_kind!(Curve2, self, curve => curve.bounds(tolerance))
    }

    fn area_integral(&self, tolerance: f64) -> f64 {
        for_each_kind!(Curve2, self, curve => curve.area_integral(tolerance))
    }

    fn moment_integral(&self, tolerance: f64) -> Vec2 {
        for_each_kind!(Curve2, self, curve => curve.moment_integral(tolerance))
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;
    use crate::{Orientation, Rotation2, orientation};

    /// Checks that the polyline through `samples` is within `tolerance` of the
    /// curve, by comparing many points of each piece with its chord.
    fn assert_flat(curve: &Curve2, samples: &[Sample<Point2>], tolerance: f64) {
        assert_eq!(samples[0].parameter, 0.0);
        assert_eq!(samples[samples.len() - 1].parameter, 1.0);
        for pair in samples.windows(2) {
            assert!(pair[0].parameter < pair[1].parameter);
            assert_close!(curve.point(pair[1].parameter), pair[1].point, 1e-9);
            let chord = Line::new(pair[0].point, pair[1].point);
            for i in 0..=16 {
                let t = pair[0].parameter
                    + (pair[1].parameter - pair[0].parameter) * f64::from(i) / 16.0;
                let point = curve.point(t);
                let distance = point.distance(chord.closest(point, 1e-9).point);
                assert!(
                    distance <= tolerance + 1e-9,
                    "{distance} from the chord at t = {t}"
                );
            }
        }
    }

    #[test]
    fn invalid_ranges_are_rejected() {
        let line = Line::new(Point2::ORIGIN, Point2::new(1.0, 0.0));
        for t in [-0.1, 0.0, 1.0, 1.1, f64::NAN] {
            assert_eq!(line.split(t), None);
        }
        assert_eq!(line.trim(0.5, 0.5), None);
        assert_eq!(line.trim(0.6, 0.5), None);
        assert_eq!(line.trim(-0.1, 0.5), None);
        assert_eq!(line.trim(0.0, 1.0), Some(line));
    }

    #[test]
    fn transforms_keep_arcs_when_possible() {
        let arc: Curve2 = Arc2::circle(Point2::new(1.0, 2.0), 3.0).unwrap().into();
        let similar =
            Affine2::rotation(Rotation2::from_angle(0.7)) * Affine2::scale(Vec2::new(-2.0, 2.0));
        assert!(matches!(arc.transformed(&similar), Curve2::Arc(_)));
        let stretched = Affine2::scale(Vec2::new(2.0, 1.0));
        assert!(matches!(arc.transformed(&stretched), Curve2::Nurbs(_)));
        let flat = Affine2::scale(Vec2::ZERO);
        assert_eq!(arc.transformed(&flat).point(0.3), Point2::ORIGIN);
    }

    proptest! {
        #[test]
        fn ends_are_the_extreme_parameters(curve in curve2()) {
            assert_close!(curve.start(), curve.point(0.0), 1e-11);
            assert_close!(curve.end(), curve.point(1.0), 1e-11);
        }

        #[test]
        fn splitting_keeps_the_points(curve in curve2(), t in 0.01..0.99, u in 0.0..1.0) {
            let (before, after) = curve.split(t).unwrap();
            assert_close!(before.point(u), curve.point(t * u), 1e-8);
            assert_close!(after.point(u), curve.point(t + (1.0 - t) * u), 1e-8);
            assert_close!(before.end(), after.start(), 1e-10);
        }

        #[test]
        fn trimming_keeps_the_points(
            curve in curve2(), from in 0.0..0.5, size in 0.01..0.5, u in 0.0..1.0,
        ) {
            let part = curve.trim(from, from + size).unwrap();
            assert_close!(part.point(u), curve.point(from + size * u), 1e-8);
        }

        #[test]
        fn reversing_keeps_the_points(curve in curve2(), t in 0.0..1.0) {
            let reversed = curve.reversed();
            assert_close!(reversed.point(t), curve.point(1.0 - t), 1e-8);
            assert_close!(reversed.area_integral(1e-6), -curve.area_integral(1e-6), 1e-5);
        }

        #[test]
        fn transforming_moves_every_point(
            curve in curve2(), angle in -6.0..6.0, sx in 0.2..5.0_f64, sy in 0.2..5.0_f64,
            mirror: bool, uniform: bool, offset in vec2(), t in 0.0..1.0,
        ) {
            let sy = if uniform { sx } else { sy };
            let transform = Affine2::translation(offset)
                * Affine2::rotation(Rotation2::from_angle(angle))
                * Affine2::scale(Vec2::new(if mirror { -sx } else { sx }, sy));
            let result = curve.transformed(&transform);
            // An arc that becomes a NURBS changes its parameter, not its points.
            let expected = transform * curve.point(t);
            assert_close!(result.closest(expected, 1e-6).point, expected, 1e-5);
            assert_close!(result.start(), transform * curve.start(), 1e-9);
            assert_close!(result.end(), transform * curve.end(), 1e-9);
        }

        #[test]
        fn flattening_stays_within_tolerance(curve in curve2(), exponent in -4.0..1.0) {
            let tolerance = libm::pow(10.0, exponent);
            assert_flat(&curve, &curve.flatten(tolerance), tolerance);
        }

        #[test]
        fn length_lies_between_two_polylines(curve in curve2()) {
            let samples = curve.flatten(1e-3);
            let chords: f64 = samples.windows(2).map(|s| s[0].point.distance(s[1].point)).sum();
            let length = curve.length(1e-7);
            prop_assert!(chords <= length + 1e-6);
            prop_assert!(length <= chords * 1.001 + 0.1, "{length} is far above {chords}");
        }

        #[test]
        fn length_can_be_inverted(curve in curve2(), fraction in 0.0..1.0) {
            let target = curve.length(1e-8) * fraction;
            let t = curve.parameter_at_length(target, 1e-7);
            let reached = curve.trim(0.0, t).map_or(0.0, |part| part.length(1e-8));
            // The errors of the lengths are estimates, and long curves may exceed them a little.
            assert_close!(reached, target, 1e-6 + 1e-8 * target);
        }

        #[test]
        fn closest_point_beats_every_sample(curve in curve2(), target in point2()) {
            let closest = curve.closest(target, 1e-6);
            assert_close!(curve.point(closest.parameter), closest.point, 1e-9);
            let distance = target.distance(closest.point);
            for i in 0..=1000 {
                let other = target.distance(curve.point(f64::from(i) / 1000.0));
                prop_assert!(distance <= other + 2e-6, "{distance} exceeds {other}");
            }
        }

        #[test]
        fn points_of_the_curve_are_their_own_closest(curve in curve2(), t in 0.0..1.0) {
            let point = curve.point(t);
            assert_close!(curve.closest(point, 1e-6).point, point, 2e-6);
        }

        #[test]
        fn bounds_contain_the_curve_and_are_tight(curve in curve2()) {
            let bounds = curve.bounds(1e-3);
            let points: Vec<_> = curve.flatten(1e-3).iter().map(|s| s.point).collect();
            let inner = Bounds2::from_points(points).unwrap();
            assert_close!(bounds.min(), inner.min(), 3e-3);
            assert_close!(bounds.max(), inner.max(), 3e-3);
            for i in 0..=100 {
                let point = curve.point(f64::from(i) / 100.0);
                let slack = point.distance(Point2::new(
                    point.x.clamp(bounds.min().x, bounds.max().x),
                    point.y.clamp(bounds.min().y, bounds.max().y),
                ));
                prop_assert!(slack <= 1e-9, "{point:?} is outside {bounds:?}");
            }
        }

        #[test]
        fn area_integral_matches_a_polygon(curve in curve2()) {
            let samples = curve.flatten(1e-5);
            let polygon: f64 = samples
                .windows(2)
                .map(|s| Line::new(s[0].point, s[1].point).area_integral(1e-6))
                .sum();
            let length = curve.length(1e-3);
            assert_close!(curve.area_integral(1e-6), polygon, 1e-5 * length + 1e-4);
        }

        #[test]
        fn moment_integral_matches_a_polygon(curve in curve2()) {
            let samples = curve.flatten(1e-5);
            let polygon = samples
                .windows(2)
                .map(|s| Line::new(s[0].point, s[1].point).moment_integral(1e-3))
                .fold(Vec2::ZERO, |sum, moment| sum + moment);
            let length = curve.length(1e-3);
            assert_close!(curve.moment_integral(1e-3), polygon, 0.03 * length + 0.1);
        }

        #[test]
        fn derivatives_match_finite_differences(curve in curve2(), t in 0.01..0.99_f64) {
            // Knots are places where higher derivatives may jump.
            if let Curve2::Nurbs(nurbs) = &curve {
                prop_assume!(nurbs.knots().iter().all(|k| (k - t).abs() > 1e-3));
            }
            let h = 1e-5;
            // Size of the derivatives over the whole curve, to scale the error.
            let size = |f: &dyn Fn(f64) -> Vec2| {
                (0..=20).map(|i| f(f64::from(i) / 20.0).norm()).fold(1.0, f64::max)
            };
            let first = (curve.point(t + h) - curve.point(t - h)) / (2.0 * h);
            assert_close!(curve.derivative(t), first, 1e-5 * size(&|t| curve.derivative(t)));
            let second = (curve.derivative(t + h) - curve.derivative(t - h)) / (2.0 * h);
            let scale = size(&|t| curve.second_derivative(t));
            assert_close!(curve.second_derivative(t), second, 1e-5 * scale);
        }

        #[test]
        fn arcs_turn_towards_their_sweep(arc in arc2()) {
            // Less than half a turn, so that the three points show the direction.
            let arc = arc.trim(0.0, 0.4).unwrap();
            let turn = orientation(arc.start(), arc.point(0.5), arc.end());
            let expected = if arc.sweep() > 0.0 {
                Orientation::CounterClockwise
            } else {
                Orientation::Clockwise
            };
            prop_assert_eq!(turn, expected);
        }
    }

    /// Native and wasm builds must give the same bytes. This test runs in both, so
    /// a difference makes one of them fail. If an algorithm changes on purpose,
    /// update the number.
    #[test]
    fn results_are_identical_on_every_platform() {
        let arc = Arc2::new(Point2::new(1.1, -2.3), 7.7, 0.4, 5.1).unwrap();
        let points = [(0.3, 0.1), (9.7, 11.3), (-4.9, 8.1), (12.7, -3.3)];
        let bezier = Bezier::new(points.map(|(x, y)| Point2::new(x, y)));
        let curves = [arc.into(), arc.to_nurbs().into(), bezier.into()];
        let mut values = Vec::new();
        for curve in curves as [Curve2; 3] {
            let target = Point2::new(3.3, 4.4);
            let closest = curve.closest(target, 1e-6);
            let half = curve.parameter_at_length(10.0, 1e-9);
            values.extend([
                closest.parameter,
                half,
                curve.length(1e-9),
                curve.area_integral(1e-9),
            ]);
            values.extend(
                curve
                    .flatten(1e-2)
                    .iter()
                    .flat_map(|s| [s.point.x, s.point.y]),
            );
        }
        assert_eq!(hash(&values), 7_247_084_839_748_084_601);
    }

    /// Shapes on which naive flattening fails: cusp, inflection, self-crossing
    /// loop, a curve that doubles back on itself, and one that shrinks to a point.
    #[test]
    fn difficult_beziers_are_flattened_within_tolerance() {
        let shapes = [
            [(0.0, 0.0), (10.0, 10.0), (0.0, 10.0), (10.0, 0.0)],
            [(0.0, 0.0), (10.0, 10.0), (20.0, -10.0), (30.0, 0.0)],
            [(0.0, 0.0), (30.0, 20.0), (-20.0, 20.0), (10.0, 0.0)],
            [(0.0, 0.0), (30.0, 0.0), (-20.0, 0.0), (10.0, 0.0)],
            [(0.0, 0.0), (10.0, 10.0), (-10.0, 10.0), (0.0, 0.0)],
            [(5.0, 5.0), (5.0, 5.0), (5.0, 5.0), (5.0, 5.0)],
        ];
        for shape in shapes {
            let curve: Curve2 = Bezier::new(shape.map(|(x, y)| Point2::new(x, y))).into();
            for tolerance in [1.0, 1e-2, 1e-5] {
                assert_flat(&curve, &curve.flatten(tolerance), tolerance);
            }
        }
    }
}

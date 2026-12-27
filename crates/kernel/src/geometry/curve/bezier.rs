//! Cubic Bézier curves.

use super::algorithms::{self, ControlPolygon, Piece, Subdivide};
use super::{Curve, Nurbs, PlanarCurve, Sample, VectorOf};
use crate::primitives::{Bounds2, Point, Point2, Vec2, Vector};
use serde::{Deserialize, Serialize};

/// A cubic Bézier curve: it starts at the first control point, ends at the last,
/// and is attracted by the two in between.
///
/// `c(t) = (1-t)³ p₀ + 3(1-t)² t p₁ + 3(1-t) t² p₂ + t³ p₃`
///
/// # References
///
/// - [Bézier curve](https://en.wikipedia.org/wiki/B%C3%A9zier_curve#Cubic_B%C3%A9zier_curves)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bezier<P> {
    /// The control points.
    pub points: [P; 4],
}

impl<P: Point> Bezier<P> {
    /// Creates a curve from its control points.
    pub const fn new(points: [P; 4]) -> Self {
        Self { points }
    }

    /// Raises a quadratic Bézier curve to a cubic one with the same points.
    ///
    /// The inner control points are two thirds of the way from each end to the
    /// quadratic's middle control point.
    ///
    /// # References
    ///
    /// - [Degree elevation](https://en.wikipedia.org/wiki/B%C3%A9zier_curve#Degree_elevation)
    pub fn from_quadratic(points: [P; 3]) -> Self {
        let [start, middle, end] = points;
        Self::new([
            start,
            start.lerp(middle, 2.0 / 3.0),
            end.lerp(middle, 2.0 / 3.0),
            end,
        ])
    }

    /// The curve whose control points are the images of these. For an affine `map`
    /// that is the image of the curve.
    pub(super) fn map_points<Q: Point>(&self, map: impl Fn(P) -> Q) -> Bezier<Q> {
        Bezier::new(self.points.map(map))
    }

    /// The same curve as a NURBS with one piece.
    ///
    /// # References
    ///
    /// - [Non-uniform rational B-spline](https://en.wikipedia.org/wiki/Non-uniform_rational_B-spline)
    pub fn to_nurbs(&self) -> Nurbs<P> {
        let knots = vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
        Nurbs::unchecked(3, knots, self.points.to_vec(), vec![1.0; 4])
    }

    /// A bound of how many times faster the fastest place is than the slowest one, when the parameter
    /// advances evenly. It is infinite if the curve may stop or turn back.
    ///
    /// With the sides `d₀`, `d₁` and `d₂` of the control polygon, the derivative is
    /// `3 [(1-t)² d₀ + 2(1-t) t d₁ + t² d₂]`. The square of its length is a polynomial of degree 4, with
    /// the Bernstein coefficients `d₀²`, `d₀·d₁`, `(d₀·d₂ + 2 d₁²) / 3`, `d₁·d₂` and `d₂²`, times 9. A
    /// polynomial stays between the smallest and the largest of its coefficients.
    ///
    /// # References
    ///
    /// - [Bézier curve: derivative](https://en.wikipedia.org/wiki/B%C3%A9zier_curve#Cubic_B%C3%A9zier_curves)
    /// - [Bernstein polynomial](https://en.wikipedia.org/wiki/Bernstein_polynomial)
    pub fn speed_ratio(&self) -> f64 {
        let [a, b, c, d] = self.points;
        let [first, middle, last] = [b - a, c - b, d - c];
        let squares = [
            first.dot(first),
            first.dot(middle),
            (first.dot(last) + 2.0 * middle.dot(middle)) / 3.0,
            middle.dot(last),
            last.dot(last),
        ];
        let largest = squares.into_iter().fold(0.0, f64::max);
        let smallest = squares.into_iter().fold(f64::INFINITY, f64::min);
        if smallest > 0.0 {
            (largest / smallest).sqrt()
        } else {
            f64::INFINITY
        }
    }

    /// The curves before and after `t`, which are found while evaluating the point
    /// by repeated linear interpolation.
    ///
    /// # References
    ///
    /// - [De Casteljau's algorithm](https://en.wikipedia.org/wiki/De_Casteljau%27s_algorithm)
    fn de_casteljau(&self, t: f64) -> (Self, Self) {
        let [p0, p1, p2, p3] = self.points;
        let (a, b, c) = (p0.lerp(p1, t), p1.lerp(p2, t), p2.lerp(p3, t));
        let (d, e) = (a.lerp(b, t), b.lerp(c, t));
        let point = d.lerp(e, t);
        (Self::new([p0, a, d, point]), Self::new([point, e, c, p3]))
    }
}

impl<P: Point> Curve for Bezier<P> {
    type Point = P;

    fn point(&self, t: f64) -> P {
        self.de_casteljau(t).0.end()
    }

    /// `3 [(1-t)² (p₁-p₀) + 2(1-t) t (p₂-p₁) + t² (p₃-p₂)]`.
    ///
    /// # References
    ///
    /// - [Bézier curve](https://en.wikipedia.org/wiki/B%C3%A9zier_curve#Cubic_B%C3%A9zier_curves)
    fn derivative(&self, t: f64) -> VectorOf<Self> {
        let [p0, p1, p2, p3] = self.points;
        let s = 1.0 - t;
        ((p1 - p0) * (s * s) + (p2 - p1) * (2.0 * s * t) + (p3 - p2) * (t * t)) * 3.0
    }

    /// `6 [(1-t) (p₂ - 2p₁ + p₀) + t (p₃ - 2p₂ + p₁)]`.
    ///
    /// # References
    ///
    /// - [Bézier curve](https://en.wikipedia.org/wiki/B%C3%A9zier_curve#Cubic_B%C3%A9zier_curves)
    fn second_derivative(&self, t: f64) -> VectorOf<Self> {
        let [p0, p1, p2, p3] = self.points;
        (((p2 - p1) - (p1 - p0)) * (1.0 - t) + ((p3 - p2) - (p2 - p1)) * t) * 6.0
    }

    fn start(&self) -> P {
        self.points[0]
    }

    fn end(&self) -> P {
        self.points[3]
    }

    fn split(&self, t: f64) -> Option<(Self, Self)> {
        (0.0 < t && t < 1.0).then(|| self.de_casteljau(t))
    }

    fn reversed(&self) -> Self {
        let [p0, p1, p2, p3] = self.points;
        Self::new([p3, p2, p1, p0])
    }

    fn length(&self, tolerance: f64) -> f64 {
        algorithms::length(self, tolerance)
    }

    fn parameter_at_length(&self, length: f64, tolerance: f64) -> f64 {
        algorithms::parameter_at_length(self, length, tolerance)
    }

    fn closest(&self, target: P, tolerance: f64) -> Sample<P> {
        algorithms::closest(self, target, tolerance)
    }

    fn flatten(&self, tolerance: f64) -> Vec<Sample<P>> {
        algorithms::flatten(self, tolerance)
    }
}

impl<P: Point> Subdivide for Bezier<P> {
    fn pieces(&self) -> Vec<Piece<Self>> {
        vec![Piece {
            curve: *self,
            from: 0.0,
            to: 1.0,
        }]
    }

    fn deviation(&self) -> f64 {
        algorithms::hull_deviation(&self.points)
    }
}

impl<P: Point> ControlPolygon for Bezier<P> {
    fn control_points(&self) -> &[P] {
        &self.points
    }
}

impl PlanarCurve for Bezier<Point2> {
    /// The box around both ends and the points where the derivative of a
    /// coordinate is zero.
    ///
    /// # References
    ///
    /// - [Minimum bounding box](https://en.wikipedia.org/wiki/Minimum_bounding_box)
    fn bounds(&self, _tolerance: f64) -> Bounds2 {
        let ends = Bounds2::from_point(self.start()).union(Bounds2::from_point(self.end()));
        extremes(self.points.map(|p| p.x))
            .into_iter()
            .chain(extremes(self.points.map(|p| p.y)))
            .filter(|t| (0.0..=1.0).contains(t))
            .map(|t| Bounds2::from_point(self.point(t)))
            .fold(ends, Bounds2::union)
    }

    /// The integrand is a polynomial of degree 5, which one application of the
    /// quadrature rule integrates exactly.
    ///
    /// # References
    ///
    /// - [Green's theorem](https://en.wikipedia.org/wiki/Green%27s_theorem#Area_calculation)
    /// - [Gaussian quadrature](https://en.wikipedia.org/wiki/Gaussian_quadrature)
    fn area_integral(&self, _tolerance: f64) -> f64 {
        algorithms::gauss_legendre(&|t| algorithms::area_integrand(self, t), 0.0, 1.0).value
    }

    /// The integrand is a polynomial of degree 8, which one application of the
    /// quadrature rule integrates exactly.
    ///
    /// # References
    ///
    /// - [Gaussian quadrature](https://en.wikipedia.org/wiki/Gaussian_quadrature)
    fn moment_integral(&self, _tolerance: f64) -> Vec2 {
        let integrate = |axis: Vec2| {
            let along = |t| algorithms::moment_integrand(self, t).dot(axis);
            algorithms::gauss_legendre(&along, 0.0, 1.0).value
        };
        Vec2::new(integrate(Vec2::X), integrate(Vec2::Y))
    }
}

/// Parameters where the derivative of one coordinate is zero, given that
/// coordinate of the control points. The results may be outside `[0, 1]`, or not
/// finite if there are fewer than two.
///
/// Solves `a t² + b t + c = 0` in the form that avoids subtracting similar
/// numbers: `q = -(b ± √(b² - 4ac)) / 2`, `t₁ = q / a`, `t₂ = c / q`.
///
/// # References
///
/// - [Quadratic formula](https://en.wikipedia.org/wiki/Quadratic_formula#Square_root_in_the_denominator)
fn extremes([p0, p1, p2, p3]: [f64; 4]) -> [f64; 2] {
    let (d0, d1, d2) = (p1 - p0, p2 - p1, p3 - p2);
    let (a, b, c) = (d0 - 2.0 * d1 + d2, 2.0 * (d1 - d0), d0);
    let root = (b * b - 4.0 * a * c).sqrt();
    let q = -0.5 * (b + root.copysign(b));
    [q / a, c / q]
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::Point3;
    use crate::testing::*;

    #[test]
    fn a_parabola_has_its_length_area_and_bounds() {
        // y = x² from x = -1 to x = 1.
        let parabola = Bezier::from_quadratic([
            Point2::new(-1.0, 1.0),
            Point2::new(0.0, -1.0),
            Point2::new(1.0, 1.0),
        ]);
        assert_close!(parabola.point(0.75), Point2::new(0.5, 0.25), 1e-15);
        let length = 5.0_f64.sqrt() + libm::asinh(2.0) / 2.0;
        assert_close!(parabola.length(1e-12), length, 1e-12);
        // ½ ∫ (x · 2x - x²) dx = 1/3.
        assert_close!(parabola.area_integral(1e-9), 1.0 / 3.0, 1e-15);
        assert_close!(parabola.bounds(1e-9).min(), Point2::new(-1.0, 0.0), 1e-15);
        assert_close!(parabola.bounds(1e-9).max(), Point2::new(1.0, 1.0), 1e-15);
    }

    #[test]
    fn the_speed_of_a_quarter_turn_is_almost_even() {
        let handle = 4.0 / 3.0 * (2.0_f64.sqrt() - 1.0);
        let quarter = [(1.0, 0.0), (1.0, handle), (handle, 1.0), (0.0, 1.0)];
        let quarter = Bezier::new(quarter.map(|(x, y)| Point2::new(x, y)));
        assert!((1.0..1.12).contains(&quarter.speed_ratio()));
        let line = [0.0, 1.0, 2.0, 3.0].map(|x| Point2::new(x, x));
        assert_close!(Bezier::new(line).speed_ratio(), 1.0, 1e-12);
        let cusp = [(0.0, 0.0), (1.0, 1.0), (0.0, 1.0), (1.0, 0.0)];
        let cusp = Bezier::new(cusp.map(|(x, y)| Point2::new(x, y)));
        assert_eq!(cusp.speed_ratio(), f64::INFINITY);
    }

    #[test]
    fn length_is_accurate_through_a_cusp() {
        let points = [(0.0, 0.0), (1.0, 1.0), (0.0, 1.0), (1.0, 0.0)];
        let curve = Bezier::new(points.map(|(x, y)| Point2::new(x, y)));
        assert_eq!(curve.derivative(0.5), Vec2::ZERO);
        // With u = 2t - 1, the derivative is (3u², -3u), and the length is
        // ½ ∫ 3|u| √(u² + 1) du over [-1, 1] = 2√2 - 1.
        let expected = 2.0 * 2.0_f64.sqrt() - 1.0;
        assert_close!(curve.length(1e-10), expected, 1e-9);
        let half = curve.parameter_at_length(expected / 2.0, 1e-9);
        assert_close!(curve.point(half), curve.point(0.5), 1e-8);
    }

    proptest! {
        /// No place is faster or slower than the bound says.
        #[test]
        fn the_speed_ratio_is_bounded(points in proptest::array::uniform4(point2())) {
            let curve = Bezier::new(points);
            let speeds = (0..=50).map(|i| curve.derivative(f64::from(i) / 50.0).norm());
            let speeds: Vec<_> = speeds.collect();
            let largest = speeds.iter().copied().fold(0.0, f64::max);
            let smallest = speeds.iter().copied().fold(f64::INFINITY, f64::min);
            prop_assert!(largest <= smallest * curve.speed_ratio() * (1.0 + 1e-9));
        }

        #[test]
        fn raising_the_degree_keeps_the_points(
            p in point2(), q in point2(), r in point2(), t in 0.0..1.0,
        ) {
            let quadratic = p.lerp(q, t).lerp(q.lerp(r, t), t);
            let cubic = Bezier::from_quadratic([p, q, r]);
            assert_close!(cubic.point(t), quadratic, 1e-11);
        }

        #[test]
        fn a_flat_curve_in_space_matches_the_plane(curve in bezier2(), t in 0.0..1.0) {
            let lift = |p: Point2| Point3::new(p.x, 7.0, p.y);
            let lifted = Bezier::new(curve.points.map(lift));
            assert_close!(lifted.point(t), lift(curve.point(t)), 1e-12);
            assert_close!(lifted.length(1e-9), curve.length(1e-9), 1e-8);
            prop_assert_eq!(lifted.flatten(0.1).len(), curve.flatten(0.1).len());
        }
    }
}

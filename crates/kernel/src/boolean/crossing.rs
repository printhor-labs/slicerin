//! Crossings of two curves, with a proof that they exist.

use crate::geometry::{Curve, Curve2};
use crate::numeric::{Field, Interval};
use crate::primitives::Vec2;

/// Steps of Newton's method.
const NEWTON_STEPS: usize = 16;

/// Where two curves cross.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Crossing {
    /// The parameters on both curves.
    pub parameters: (f64, f64),
    /// Sine of the angle between the curves, from 0 to 1.
    pub sine: f64,
}

impl Crossing {
    /// Newton's method for the intersection `a(s) = b(t)`:
    /// `Δs = (b - a) × b' / (a' × b')` and `Δt = (b - a) × a' / (a' × b')`.
    ///
    /// Returns `None` where the curves are parallel. The result still has to be
    /// checked, because the method may stop where the curves do not cross.
    ///
    /// # References
    ///
    /// - [Newton's method](https://en.wikipedia.org/wiki/Newton%27s_method#Systems_of_equations)
    pub fn near(a: &Curve2, b: &Curve2, (mut s, mut t): (f64, f64)) -> Option<Self> {
        for _ in 0..NEWTON_STEPS {
            let offset = b.point(t) - a.point(s);
            let (along_a, along_b) = (a.derivative(s), b.derivative(t));
            let determinant = along_a.cross(along_b);
            if !determinant.is_normal() {
                return None;
            }
            let next_s = (s + offset.cross(along_b) / determinant).clamp(0.0, 1.0);
            let next_t = (t + offset.cross(along_a) / determinant).clamp(0.0, 1.0);
            let moved = (next_s - s).abs() + (next_t - t).abs();
            (s, t) = (next_s, next_t);
            if moved <= 4.0 * f64::EPSILON {
                break;
            }
        }
        let (along_a, along_b) = (a.derivative(s), b.derivative(t));
        let sine = along_a.cross(along_b).abs() / (along_a.norm() * along_b.norm());
        Some(Self {
            parameters: (s, t),
            sine,
        })
    }

    /// Proves that the curves cross exactly once within `reach` mm along each of
    /// them, measured with their speed at the crossing, and returns a bound of the distance to that crossing in mm. Returns
    /// `None` if that is false or cannot be proven.
    ///
    /// With `F(s, t) = a(s) - b(t)`, `C` close to the inverse of its derivative and
    /// `X` the box of all parameters within reach, both lengths measured in units of
    /// the box, the map `x - C F(x)` changes by at most `q = ‖I - C F'(X)‖` times the
    /// change of `x`. If `‖C F(x₀)‖ + q < 1`, it takes the box into itself and has one
    /// fixed point, the crossing, at most `‖C F(x₀)‖ / (1 - q)` from `x₀`. All of it is
    /// calculated with intervals.
    ///
    /// Beyond its ends, a curve continues in a straight line. A curve that starts on
    /// the other one therefore crosses it, even if rounding leaves a gap, which is
    /// within the bound.
    ///
    /// # References
    ///
    /// - R. Krawczyk (1969), *Newton-Algorithmen zur Bestimmung von Nullstellen mit
    ///   Fehlerschranken*, [doi:10.1007/BF02234767](https://doi.org/10.1007/BF02234767)
    /// - R. E. Moore (1977), *A Test for Existence of Solutions to Nonlinear Systems*,
    ///   [doi:10.1137/0714040](https://doi.org/10.1137/0714040)
    /// - [Validated numerics](https://en.wikipedia.org/wiki/Validated_numerics)
    pub fn certify(&self, a: &Curve2, b: &Curve2, reach: f64) -> Option<f64> {
        let (s, t) = self.parameters;
        // The derivative over the box, per unit of the box, and an approximate value.
        let column = |curve: &Curve2, t: f64| -> Option<([Interval; 2], Vec2)> {
            let derivative = curve.derivative(t);
            let radius = reach / derivative.norm();
            if !radius.is_normal() {
                return None;
            }
            let (from, to) = ((t - radius).max(0.0), (t + radius).min(1.0));
            let bounds = curve.enclose_derivative(from, to);
            let radius_bounds = Interval::point(radius);
            let bounds = bounds.map(|x| x.times(&radius_bounds));
            Some((bounds, derivative * radius))
        };
        let (a_bounds, a_column) = column(a, s)?;
        let (b_bounds, b_column) = column(b, t)?;
        let determinant = a_column.cross(b_column);
        if !determinant.is_normal() {
            return None;
        }
        // C, the inverse of the matrix with the columns a' and -b'.
        let inverse = [
            Vec2::new(b_column.y, -b_column.x) / determinant,
            Vec2::new(a_column.y, -a_column.x) / determinant,
        ]
        .map(|row| [Interval::point(row.x), Interval::point(row.y)]);
        let product = |row: &[Interval; 2], column: &[Interval; 2]| {
            row[0].times(&column[0]).plus(&row[1].times(&column[1]))
        };
        let (point_a, point_b) = (a.enclose_point(s), b.enclose_point(t));
        let difference = [0, 1].map(|i| point_a[i].minus(&point_b[i]));
        let negated = |x: Interval| Interval::exactly(0.0).minus(&x);
        let columns = [a_bounds, b_bounds.map(negated)];

        let mut residual: f64 = 0.0;
        let mut contraction: f64 = 0.0;
        for (i, row) in inverse.iter().enumerate() {
            residual = residual.max(product(row, &difference).magnitude());
            let entries = [0, 1].map(|j| {
                let identity = if i == j { 1.0 } else { 0.0 };
                let entry = Interval::exactly(identity).minus(&product(row, &columns[j]));
                Interval::point(entry.magnitude())
            });
            contraction = contraction.max(entries[0].plus(&entries[1]).high());
        }
        let [residual, contraction] = [residual, contraction].map(Interval::point);
        let is_proven = residual.plus(&contraction).high() < 1.0;
        if !is_proven {
            return None;
        }
        // The distance is at most the change of the parameter times the speed.
        let change = residual.over(&Interval::exactly(1.0).minus(&contraction));
        let speed = |[x, y]: [Interval; 2]| {
            let (x, y) = (x.magnitude(), y.magnitude());
            (x + y).next_up() // At least the length of the vector.
        };
        let speed = Interval::point(speed(a_bounds).max(speed(b_bounds)));
        Some(change.times(&speed).high())
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::geometry::{Arc2, Line};
    use crate::primitives::Point2;
    use crate::testing::*;

    fn circle(x: f64, y: f64, radius: f64) -> Curve2 {
        Arc2::circle(Point2::new(x, y), radius).unwrap().into()
    }

    fn line(a: (f64, f64), b: (f64, f64)) -> Curve2 {
        Line::new(Point2::new(a.0, a.1), Point2::new(b.0, b.1)).into()
    }

    #[test]
    fn the_only_crossing_within_reach_is_proven() {
        let (a, b) = (circle(0.0, 0.0, 5.0), line((0.0, 3.0), (10.0, 3.0)));
        let crossing = Crossing::near(&a, &b, (0.1, 0.4)).unwrap();
        assert_close!(b.point(crossing.parameters.1), Point2::new(4.0, 3.0), 1e-12);
        for reach in [1e-6, 1e-3, 0.5] {
            assert!(crossing.certify(&a, &b, reach).unwrap() < 1e-13);
        }
    }

    #[test]
    fn a_touch_or_two_crossings_cannot_be_proven() {
        // Both crossings are at x = ±√(2 · 5 · 1e-6), 3 µm to each side of the top.
        let (a, b) = (
            circle(0.0, 0.0, 5.0),
            line((-1.0, 5.0 - 1e-6), (1.0, 5.0 - 1e-6)),
        );
        let crossing = Crossing::near(&a, &b, (0.2495, 0.51)).unwrap();
        assert_eq!(crossing.certify(&a, &b, 0.02), None);
        assert!(crossing.certify(&a, &b, 1e-3).is_some());

        let touch = Crossing {
            parameters: (0.25, 0.5),
            sine: 0.0,
        };
        assert_eq!(
            touch.certify(&a, &line((-1.0, 5.0), (1.0, 5.0)), 1e-3),
            None
        );
    }

    #[test]
    fn curves_that_do_not_meet_are_rejected() {
        let (a, b) = (line((0.0, 0.0), (1.0, 0.0)), line((2.0, -1.0), (2.0, 1.0)));
        let crossing = Crossing::near(&a, &b, (0.9, 0.5)).unwrap();
        assert_eq!(crossing.certify(&a, &b, 0.5), None);
    }

    #[test]
    fn a_line_that_ends_on_a_curve_crosses_it() {
        let end = 5.0 / 2.0_f64.sqrt();
        let (a, b) = (circle(0.0, 0.0, 5.0), line((0.0, 0.0), (end, end)));
        let crossing = Crossing::near(&a, &b, (0.12, 0.99)).unwrap();
        assert!(crossing.certify(&a, &b, 1e-3).unwrap() < 1e-13);
    }

    proptest! {
        /// A curve moved so that both pass through one point.
        #[test]
        fn known_crossings_are_within_the_bound(
            a in curve2(), b in curve2(), s in 0.05..0.95, t in 0.05..0.95, reach in 1e-4..1e-2,
        ) {
            let shift = a.point(s) - b.point(t);
            let b = b.transformed(&crate::Affine2::translation(shift));
            let Some(found) = Crossing::near(&a, &b, (s + 1e-7, t - 1e-7)) else {
                return Ok(());
            };
            let known = a.point(s);
            let near = a.point(found.parameters.0);
            if known.distance(near) < reach / 4.0
                && let Some(error) = found.certify(&a, &b, reach)
            {
                prop_assert!(known.distance(near) <= error + 1e-9 / found.sine, "{error}");
            }
        }
    }
}

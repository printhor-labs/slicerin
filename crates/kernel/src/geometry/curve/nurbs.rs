//! Non-uniform rational B-splines.

use serde::{Deserialize, Serialize};
use std::ops::{Add, Mul};

use thiserror::Error;

use super::algorithms::{self, ControlPolygon, Piece, Subdivide};
use super::{Curve, PlanarCurve, Sample, VectorOf};
use crate::primitives::{Bounds2, Point, Point2, Vec2, Vector};

/// A non-uniform rational B-spline: a chain of rational polynomial pieces that
/// join smoothly at the knots.
///
/// Its control points attract the curve with the force of their weights. Weights
/// make it possible to represent circles and ellipses exactly.
///
/// The curve starts at the first control point and ends at the last ("clamped").
/// Knots are scaled to run from 0 to 1, which does not change the points.
///
/// # References
///
/// - [Non-uniform rational B-spline](https://en.wikipedia.org/wiki/Non-uniform_rational_B-spline)
/// - L. Piegl and W. Tiller (1997), *The NURBS Book*,
///   [doi:10.1007/978-3-642-59223-2](https://doi.org/10.1007/978-3-642-59223-2)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Nurbs<P> {
    degree: usize,
    knots: Vec<f64>,
    points: Vec<P>,
    weights: Vec<f64>,
}

/// Why some values do not form a [`Nurbs`].
#[derive(Debug, Clone, Copy, PartialEq, Error)]
pub enum InvalidNurbs {
    /// The degree is zero.
    #[error("the degree must be at least 1")]
    ZeroDegree,
    /// There are not enough control points for the degree.
    #[error("degree {degree} needs at least {} control points, but there are {points}", degree + 1)]
    TooFewPoints {
        /// The degree.
        degree: usize,
        /// The number of control points.
        points: usize,
    },
    /// There is not one weight for each control point.
    #[error("there are {weights} weights for {points} control points")]
    WeightCount {
        /// The number of weights.
        weights: usize,
        /// The number of control points.
        points: usize,
    },
    /// The number of knots is not the number of control points plus the degree
    /// plus one.
    #[error("there are {knots} knots, but there should be {expected}")]
    KnotCount {
        /// The number of knots.
        knots: usize,
        /// The required number.
        expected: usize,
    },
    /// A control point is infinite or NaN.
    #[error("control point {index} is not finite")]
    PointNotFinite {
        /// Its position in the list.
        index: usize,
    },
    /// A weight is zero, negative or not finite.
    #[error("weight {index} must be positive and finite, but it is {value}")]
    WeightNotPositive {
        /// Its position in the list.
        index: usize,
        /// Its value.
        value: f64,
    },
    /// A knot is not finite or is smaller than the previous one.
    #[error("knot {index} is not finite or is smaller than the previous one")]
    KnotOrder {
        /// Its position in the list.
        index: usize,
    },
    /// The first or last knot is not repeated degree + 1 times.
    #[error("the first and last knots must be repeated {expected} times")]
    NotClamped {
        /// The required number of repetitions.
        expected: usize,
    },
    /// An inner knot is repeated more times than the degree, which would break
    /// the curve in two.
    #[error("the inner knot {index} is repeated more than {degree} times")]
    Discontinuous {
        /// Position of its first repetition in the list.
        index: usize,
        /// The degree.
        degree: usize,
    },
}

impl<P: Point> Nurbs<P> {
    /// Creates a curve after checking its values.
    ///
    /// Knots may span any interval; they are scaled to `[0, 1]`.
    pub fn new(
        degree: usize,
        mut knots: Vec<f64>,
        points: Vec<P>,
        weights: Vec<f64>,
    ) -> Result<Self, InvalidNurbs> {
        if degree == 0 {
            return Err(InvalidNurbs::ZeroDegree);
        }
        if points.len() <= degree {
            return Err(InvalidNurbs::TooFewPoints {
                degree,
                points: points.len(),
            });
        }
        if weights.len() != points.len() {
            return Err(InvalidNurbs::WeightCount {
                weights: weights.len(),
                points: points.len(),
            });
        }
        if let Some(index) = points.iter().position(|p| !p.is_finite()) {
            return Err(InvalidNurbs::PointNotFinite { index });
        }
        let positive = |weight: &f64| weight.is_finite() && *weight > 0.0;
        if let Some(index) = weights.iter().position(|w| !positive(w)) {
            return Err(InvalidNurbs::WeightNotPositive {
                index,
                value: weights[index],
            });
        }
        let expected = points.len() + degree + 1;
        if knots.len() != expected {
            return Err(InvalidNurbs::KnotCount {
                knots: knots.len(),
                expected,
            });
        }
        normalize_knots(&mut knots)?;
        check_multiplicity(degree, &knots)?;
        Ok(Self {
            degree,
            knots,
            points,
            weights,
        })
    }

    /// The degree of the polynomials.
    pub fn degree(&self) -> usize {
        self.degree
    }

    /// The knots, from 0 to 1.
    pub fn knots(&self) -> &[f64] {
        &self.knots
    }

    /// The control points.
    pub fn points(&self) -> &[P] {
        &self.points
    }

    /// The weight of each control point.
    pub fn weights(&self) -> &[f64] {
        &self.weights
    }

    /// The same curve with one more knot at `t`, and therefore one more control
    /// point.
    ///
    /// Returns `None` unless `t` is strictly between 0 and 1, or if the knot is
    /// already repeated as many times as the degree.
    ///
    /// # References
    ///
    /// - W. Boehm (1980), *Inserting new knots into B-spline curves*,
    ///   [doi:10.1016/0010-4485(80)90154-2](https://doi.org/10.1016/0010-4485(80)90154-2)
    pub fn with_knot(&self, t: f64) -> Option<Self> {
        if !(0.0 < t && t < 1.0) {
            return None;
        }
        let after = self.knots.partition_point(|&knot| knot <= t);
        let repeated = after - self.knots.partition_point(|&knot| knot < t);
        if repeated >= self.degree {
            return None;
        }
        let span = after - 1;

        let mut points = Vec::with_capacity(self.points.len() + 1);
        let mut weights = Vec::with_capacity(self.points.len() + 1);
        for i in 0..=self.points.len() {
            let control = if i <= span - self.degree {
                self.control(i)
            } else if i > span - repeated {
                self.control(i - 1)
            } else {
                let (from, to) = (self.knots[i], self.knots[i + self.degree]);
                let share = (t - from) / (to - from);
                self.control(i - 1).mix(self.control(i), share)
            };
            points.push(control.project());
            weights.push(control.weight);
        }
        let mut knots = self.knots.clone();
        knots.insert(after, t);
        Some(Self {
            degree: self.degree,
            knots,
            points,
            weights,
        })
    }

    /// The rational Bézier curves that make up this one, in order. Each is a NURBS
    /// without inner knots.
    ///
    /// Found by repeating every inner knot as many times as the degree.
    ///
    /// # References
    ///
    /// - L. Piegl and W. Tiller (1997), *The NURBS Book*, chapter 5,
    ///   [doi:10.1007/978-3-642-59223-2](https://doi.org/10.1007/978-3-642-59223-2)
    pub fn to_bezier_pieces(&self) -> Vec<Self> {
        let p = self.degree;
        let mut refined = self.clone();
        for t in self.breakpoints() {
            while let Some(next) = refined.with_knot(t) {
                refined = next;
            }
        }
        let knots = [vec![0.0; p + 1], vec![1.0; p + 1]].concat();
        (0..refined.points.len() - 1)
            .step_by(p)
            .map(|first| Self {
                degree: p,
                knots: knots.clone(),
                points: refined.points[first..=first + p].to_vec(),
                weights: refined.weights[first..=first + p].to_vec(),
            })
            .collect()
    }

    /// The curve whose control points are the images of these. For an affine `map`
    /// that is the image of the curve.
    pub(crate) fn map_points<Q: Point>(&self, map: impl Fn(P) -> Q) -> Nurbs<Q> {
        Nurbs {
            degree: self.degree,
            knots: self.knots.clone(),
            points: self.points.iter().copied().map(map).collect(),
            weights: self.weights.clone(),
        }
    }

    /// A curve from values that are known to be valid.
    pub(super) fn unchecked(
        degree: usize,
        knots: Vec<f64>,
        points: Vec<P>,
        weights: Vec<f64>,
    ) -> Self {
        Self {
            degree,
            knots,
            points,
            weights,
        }
    }

    /// The curve with all weights multiplied by a positive factor. Its points are the same.
    pub(crate) fn weighted(mut self, factor: f64) -> Self {
        for weight in &mut self.weights {
            *weight *= factor;
        }
        self
    }

    /// The weight at `t`: the denominator of the curve.
    pub(crate) fn weight(&self, t: f64) -> f64 {
        self.homogeneous_derivatives(t)[0].weight
    }

    /// The different knots, from 0 to 1.
    fn breakpoints(&self) -> Vec<f64> {
        let mut knots = self.knots.clone();
        knots.dedup();
        knots
    }

    fn control(&self, index: usize) -> Homogeneous<P> {
        Homogeneous::new(self.points[index], self.weights[index])
    }

    /// The curve and its first two derivatives at `t`, in homogeneous coordinates.
    ///
    /// Only `degree + 1` control points affect the curve at `t`. Their scaled
    /// differences are the control points of the derivative, which is another
    /// B-spline, one degree lower and with the same knots:
    /// `qᵢ = p (pᵢ₊₁ - pᵢ) / (uᵢ₊ₚ₊₁ - uᵢ₊₁)`.
    ///
    /// # References
    ///
    /// - [B-spline](https://en.wikipedia.org/wiki/B-spline#Derivative_expressions)
    fn homogeneous_derivatives(&self, t: f64) -> [Homogeneous<P>; 3] {
        // The last knot not above t, but never the end of the curve.
        let after = self.knots.partition_point(|&knot| knot <= t);
        let span = (after.max(1) - 1).clamp(self.degree, self.points.len() - 1);

        let mut controls: Vec<_> = (span - self.degree..=span)
            .map(|i| self.control(i))
            .collect();
        std::array::from_fn(|_| {
            let value = de_boor(controls.clone(), &self.knots, span, t);
            let degree = controls.len() - 1;
            controls = if degree == 0 {
                vec![Homogeneous::ZERO]
            } else {
                (0..degree)
                    .map(|j| {
                        let width = self.knots[span + 1 + j] - self.knots[span + 1 + j - degree];
                        (controls[j + 1] + controls[j] * -1.0) * (degree as f64 / width)
                    })
                    .collect()
            };
            value
        })
    }
}

/// Scales the knots to `[0, 1]` after checking that they never decrease.
fn normalize_knots(knots: &mut [f64]) -> Result<(), InvalidNurbs> {
    for index in 0..knots.len() {
        let ordered = index == 0 || knots[index - 1] <= knots[index];
        if !(knots[index].is_finite() && ordered) {
            return Err(InvalidNurbs::KnotOrder { index });
        }
    }
    let (first, last) = (knots[0], knots[knots.len() - 1]);
    if last > first {
        for knot in knots {
            *knot = (*knot - first) / (last - first);
        }
    }
    Ok(())
}

/// Checks how many times each knot is repeated.
fn check_multiplicity(degree: usize, knots: &[f64]) -> Result<(), InvalidNurbs> {
    let runs: Vec<_> = knots.chunk_by(|a, b| a == b).map(<[f64]>::len).collect();
    let expected = degree + 1;
    if runs.len() < 2 || runs[0] != expected || runs[runs.len() - 1] != expected {
        return Err(InvalidNurbs::NotClamped { expected });
    }
    let mut index = expected;
    for &repeated in &runs[1..runs.len() - 1] {
        if repeated > degree {
            return Err(InvalidNurbs::Discontinuous { index, degree });
        }
        index += repeated;
    }
    Ok(())
}

/// Evaluates a B-spline at `t`, given the control points that affect the knot
/// span that starts at index `span`. Generalises de Casteljau's algorithm.
///
/// # References
///
/// - [De Boor's algorithm](https://en.wikipedia.org/wiki/De_Boor%27s_algorithm)
/// - C. de Boor (1972), *On calculating with B-splines*,
///   [doi:10.1016/0021-9045(72)90080-9](https://doi.org/10.1016/0021-9045(72)90080-9)
fn de_boor<P: Point>(
    mut controls: Vec<Homogeneous<P>>,
    knots: &[f64],
    span: usize,
    t: f64,
) -> Homogeneous<P> {
    let degree = controls.len() - 1;
    for round in 1..=degree {
        for j in (round..=degree).rev() {
            let from = knots[span - degree + j];
            let to = knots[span + 1 + j - round];
            let share = (t - from) / (to - from);
            controls[j] = controls[j - 1].mix(controls[j], share);
        }
    }
    controls[degree]
}

/// A point multiplied by its weight, together with the weight. In these
/// coordinates a rational curve is an ordinary polynomial one.
///
/// # References
///
/// - [Homogeneous coordinates](https://en.wikipedia.org/wiki/Homogeneous_coordinates)
#[derive(Debug, Clone, Copy)]
struct Homogeneous<P: Point> {
    scaled: P::Vector,
    weight: f64,
}

impl<P: Point> Homogeneous<P> {
    const ZERO: Self = Self {
        scaled: P::Vector::ZERO,
        weight: 0.0,
    };

    fn new(point: P, weight: f64) -> Self {
        Self {
            scaled: (point - P::ORIGIN) * weight,
            weight,
        }
    }

    fn mix(self, end: Self, share: f64) -> Self {
        self * (1.0 - share) + end * share
    }

    fn project(self) -> P {
        P::ORIGIN + self.scaled / self.weight
    }
}

impl<P: Point> Add for Homogeneous<P> {
    type Output = Self;
    fn add(self, other: Self) -> Self {
        Self {
            scaled: self.scaled + other.scaled,
            weight: self.weight + other.weight,
        }
    }
}

impl<P: Point> Mul<f64> for Homogeneous<P> {
    type Output = Self;
    fn mul(self, factor: f64) -> Self {
        Self {
            scaled: self.scaled * factor,
            weight: self.weight * factor,
        }
    }
}

impl<P: Point> Curve for Nurbs<P> {
    type Point = P;

    fn point(&self, t: f64) -> P {
        self.homogeneous_derivatives(t)[0].project()
    }

    /// With `A = w c` the curve in homogeneous coordinates, `c' = (A' - w' c) / w`.
    ///
    /// # References
    ///
    /// - L. Piegl and W. Tiller (1997), *The NURBS Book*, chapter 4,
    ///   [doi:10.1007/978-3-642-59223-2](https://doi.org/10.1007/978-3-642-59223-2)
    fn derivative(&self, t: f64) -> VectorOf<Self> {
        let [a, a1, _] = self.homogeneous_derivatives(t);
        (a1.scaled - a.scaled / a.weight * a1.weight) / a.weight
    }

    /// With `A = w c` the curve in homogeneous coordinates,
    /// `c'' = (A'' - 2w' c' - w'' c) / w`.
    ///
    /// # References
    ///
    /// - L. Piegl and W. Tiller (1997), *The NURBS Book*, chapter 4,
    ///   [doi:10.1007/978-3-642-59223-2](https://doi.org/10.1007/978-3-642-59223-2)
    fn second_derivative(&self, t: f64) -> VectorOf<Self> {
        let [a, a1, a2] = self.homogeneous_derivatives(t);
        let point = a.scaled / a.weight;
        let first = (a1.scaled - point * a1.weight) / a.weight;
        (a2.scaled - first * (2.0 * a1.weight) - point * a2.weight) / a.weight
    }

    fn start(&self) -> P {
        self.points[0]
    }

    fn end(&self) -> P {
        self.points[self.points.len() - 1]
    }

    /// Repeats the knot `t` until the curve passes through a control point there.
    ///
    /// # References
    ///
    /// - L. Piegl and W. Tiller (1997), *The NURBS Book*, chapter 5,
    ///   [doi:10.1007/978-3-642-59223-2](https://doi.org/10.1007/978-3-642-59223-2)
    fn split(&self, t: f64) -> Option<(Self, Self)> {
        if !(0.0 < t && t < 1.0) {
            return None;
        }
        let mut refined = self.clone();
        while let Some(next) = refined.with_knot(t) {
            refined = next;
        }
        let Self {
            degree,
            knots,
            points,
            weights,
        } = refined;
        let first = knots.partition_point(|&knot| knot < t);
        let joint = first - 1;

        let mut knots_before: Vec<_> = knots[..first + degree].iter().map(|k| k / t).collect();
        knots_before.push(1.0);
        let mut knots_after = vec![0.0];
        knots_after.extend(knots[first..].iter().map(|k| (k - t) / (1.0 - t)));
        let before = Self {
            degree,
            knots: knots_before,
            points: points[..=joint].to_vec(),
            weights: weights[..=joint].to_vec(),
        };
        let after = Self {
            degree,
            knots: knots_after,
            points: points[joint..].to_vec(),
            weights: weights[joint..].to_vec(),
        };
        Some((before, after))
    }

    fn reversed(&self) -> Self {
        Self {
            degree: self.degree,
            knots: self.knots.iter().rev().map(|knot| 1.0 - knot).collect(),
            points: self.points.iter().rev().copied().collect(),
            weights: self.weights.iter().rev().copied().collect(),
        }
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

impl<P: Point> Subdivide for Nurbs<P> {
    fn pieces(&self) -> Vec<Piece<Self>> {
        self.to_bezier_pieces()
            .into_iter()
            .zip(self.breakpoints().windows(2))
            .map(|(curve, ends)| Piece {
                curve,
                from: ends[0],
                to: ends[1],
            })
            .collect()
    }

    fn deviation(&self) -> f64 {
        algorithms::hull_deviation(&self.points)
    }
}

impl<P: Point> ControlPolygon for Nurbs<P> {
    fn control_points(&self) -> &[P] {
        &self.points
    }
}

impl PlanarCurve for Nurbs<Point2> {
    fn bounds(&self, tolerance: f64) -> Bounds2 {
        algorithms::bounds(self, tolerance)
    }

    fn area_integral(&self, tolerance: f64) -> f64 {
        algorithms::area_integral(self, tolerance)
    }

    fn moment_integral(&self, tolerance: f64) -> Vec2 {
        algorithms::moment_integral(self, tolerance)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;

    fn points(count: usize) -> Vec<Point2> {
        (0..count).map(|i| Point2::new(i as f64, 0.0)).collect()
    }

    #[test]
    fn invalid_values_are_rejected() {
        let build = |degree, knots: &[f64], count, weights: &[f64]| {
            Nurbs::new(degree, knots.to_vec(), points(count), weights.to_vec()).unwrap_err()
        };
        let line = [0.0, 0.0, 1.0, 1.0];
        assert_eq!(build(0, &[], 2, &[]), InvalidNurbs::ZeroDegree);
        assert_eq!(
            build(2, &line, 2, &[1.0; 2]),
            InvalidNurbs::TooFewPoints {
                degree: 2,
                points: 2
            }
        );
        assert_eq!(
            build(1, &line, 2, &[1.0]),
            InvalidNurbs::WeightCount {
                weights: 1,
                points: 2
            }
        );
        assert_eq!(
            build(1, &line, 3, &[1.0; 3]),
            InvalidNurbs::KnotCount {
                knots: 4,
                expected: 5
            }
        );
        assert_eq!(
            build(1, &line, 2, &[1.0, 0.0]),
            InvalidNurbs::WeightNotPositive {
                index: 1,
                value: 0.0
            }
        );
        assert_eq!(
            build(1, &[0.0, 0.0, 1.0, 0.5], 2, &[1.0; 2]),
            InvalidNurbs::KnotOrder { index: 3 }
        );
        assert_eq!(
            build(1, &[0.0, 0.5, 1.0, 1.0], 2, &[1.0; 2]),
            InvalidNurbs::NotClamped { expected: 2 }
        );
        assert_eq!(
            build(1, &[1.0; 4], 2, &[1.0; 2]),
            InvalidNurbs::NotClamped { expected: 2 }
        );
        assert_eq!(
            build(1, &[0.0, 0.0, 0.5, 0.5, 1.0, 1.0], 4, &[1.0; 4]),
            InvalidNurbs::Discontinuous {
                index: 2,
                degree: 1
            }
        );
        let infinite = vec![Point2::ORIGIN, Point2::new(f64::INFINITY, 0.0)];
        assert_eq!(
            Nurbs::new(1, line.to_vec(), infinite, vec![1.0; 2]),
            Err(InvalidNurbs::PointNotFinite { index: 1 })
        );
    }

    #[test]
    fn knots_are_scaled_to_the_unit_interval() {
        let knots = vec![-2.0, -2.0, 0.0, 6.0, 6.0];
        let nurbs = Nurbs::new(1, knots, points(3), vec![1.0; 3]).unwrap();
        assert_eq!(nurbs.knots(), [0.0, 0.0, 0.25, 1.0, 1.0]);
        assert_eq!(nurbs.point(0.25), Point2::new(1.0, 0.0));
    }

    #[test]
    fn a_knot_cannot_be_repeated_more_than_the_degree() {
        let knots = vec![0.0, 0.0, 0.5, 1.0, 1.0];
        let nurbs = Nurbs::new(1, knots, points(3), vec![1.0; 3]).unwrap();
        assert_eq!(nurbs.with_knot(0.5), None);
        assert_eq!(nurbs.with_knot(0.0), None);
        assert_eq!(nurbs.with_knot(1.0), None);
        assert!(nurbs.with_knot(0.4).is_some());
    }

    proptest! {
        #[test]
        fn a_bezier_is_a_nurbs_without_inner_knots(bezier in bezier2(), t in 0.0..1.0) {
            let knots = vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
            let nurbs = Nurbs::new(3, knots, bezier.points.to_vec(), vec![2.0; 4]).unwrap();
            assert_close!(nurbs.point(t), bezier.point(t), 1e-10);
            assert_close!(nurbs.derivative(t), bezier.derivative(t), 1e-9);
            assert_close!(nurbs.second_derivative(t), bezier.second_derivative(t), 1e-8);
        }

        #[test]
        fn inserting_a_knot_keeps_the_points(nurbs in nurbs2(), knot in 0.01..0.99, t in 0.0..1.0) {
            let refined = nurbs.with_knot(knot).unwrap();
            prop_assert_eq!(refined.points().len(), nurbs.points().len() + 1);
            assert_close!(refined.point(t), nurbs.point(t), 1e-9);
        }

        #[test]
        fn operations_give_valid_curves(nurbs in nurbs2(), t in 0.01..0.99) {
            let (before, after) = nurbs.split(t).unwrap();
            let mut results = vec![before, after, nurbs.reversed(), nurbs.with_knot(t).unwrap()];
            results.extend(nurbs.to_bezier_pieces());
            for curve in results {
                let Nurbs { degree, knots, points, weights } = curve.clone();
                prop_assert_eq!(Nurbs::new(degree, knots, points, weights), Ok(curve));
            }
        }

        #[test]
        fn pieces_keep_the_points(nurbs in nurbs2(), u in 0.0..1.0) {
            let pieces = nurbs.pieces();
            prop_assert_eq!(pieces[0].from, 0.0);
            prop_assert_eq!(pieces[pieces.len() - 1].to, 1.0);
            for piece in pieces {
                prop_assert_eq!(piece.curve.points().len(), nurbs.degree() + 1);
                let t = piece.from + (piece.to - piece.from) * u;
                assert_close!(piece.curve.point(u), nurbs.point(t), 1e-9);
            }
        }

        #[test]
        fn equal_weights_do_not_matter(bezier in bezier2(), t in 0.0..1.0, weight in 0.1..10.0) {
            let knots = vec![0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0];
            let build = |w| Nurbs::new(2, knots.clone(), bezier.points.to_vec(), vec![w; 4]);
            assert_close!(build(1.0).unwrap().point(t), build(weight).unwrap().point(t), 1e-10);
        }
    }

    #[test]
    fn errors_explain_the_problem() {
        let error = InvalidNurbs::TooFewPoints {
            degree: 3,
            points: 2,
        };
        assert_eq!(
            error.to_string(),
            "degree 3 needs at least 4 control points, but there are 2"
        );
    }
}

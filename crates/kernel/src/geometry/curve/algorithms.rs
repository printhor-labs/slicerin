//! Numerical methods shared by Bézier curves and NURBS, for the quantities that
//! have no closed form.

use super::{Curve, Line, Sample};
use crate::primitives::{Bounds2, Point, Point2, Vec2, Vector};

/// How often an interval may be halved when integrating. Reached only next to a
/// cusp or when the tolerance is below the rounding error.
const MAX_INTEGRATION_DEPTH: u32 = 20;

/// Relative rounding error to expect from adding up a quadrature rule.
const INTEGRATION_ROUNDING: f64 = 16.0 * f64::EPSILON;

/// Steps of Newton's method when looking for the closest point. It doubles the
/// number of correct digits in each step, so more would not help.
const NEWTON_STEPS: usize = 8;

/// A curve that can be cut into smooth pieces, each at a known distance from its chord.
pub(crate) trait Subdivide: Curve {
    /// The smooth pieces, in order.
    fn pieces(&self) -> Vec<Piece<Self>>;

    /// Upper bound of the distance between a piece and its chord, in both directions.
    /// It decreases to zero as pieces are halved.
    fn deviation(&self) -> f64;
}

/// A curve whose pieces lie inside the convex hull of their control points.
///
/// # References
///
/// - [Convex hull](https://en.wikipedia.org/wiki/Convex_hull)
pub(crate) trait ControlPolygon: Subdivide {
    /// The control points.
    fn control_points(&self) -> &[Self::Point];
}

/// Upper bound of the distance between a curve and its chord, given its control points.
///
/// The distance to a segment is a convex function, so over the convex hull it is
/// largest at a control point. The bound also holds from the chord to the curve: the
/// curve is continuous and joins both ends of the chord, so some point of it projects
/// on each point of the chord.
///
/// # References
///
/// - [Convex function](https://en.wikipedia.org/wiki/Convex_function)
pub(crate) fn hull_deviation<P: Point>(points: &[P]) -> f64 {
    let chord = Line::new(points[0], points[points.len() - 1]);
    let distance = |&p: &P| p.distance(chord.closest(p, f64::NAN).point);
    points.iter().map(distance).fold(0.0, f64::max)
}

/// Part of a longer curve.
pub(crate) struct Piece<C> {
    /// The part, with its own parameter from 0 to 1.
    pub curve: C,
    /// Where it starts on the longer curve.
    pub from: f64,
    /// Where it ends on the longer curve.
    pub to: f64,
}

impl<C: Subdivide> Piece<C> {
    fn halves(&self) -> [Self; 2] {
        let middle = self.parameter(0.5);
        let (before, after) = self.curve.split(0.5).expect("0.5 is inside the curve");
        [
            Self {
                curve: before,
                from: self.from,
                to: middle,
            },
            Self {
                curve: after,
                from: middle,
                to: self.to,
            },
        ]
    }

    /// Converts a parameter of the part to one of the longer curve.
    fn parameter(&self, t: f64) -> f64 {
        (1.0 - t) * self.from + t * self.to
    }

    fn chord(&self) -> Line<C::Point> {
        Line::new(self.curve.start(), self.curve.end())
    }
}

/// Panics if a tolerance is not positive, because the algorithms would not end.
#[track_caller]
pub(crate) fn assert_positive(tolerance: f64) {
    assert!(
        tolerance > 0.0,
        "the tolerance must be positive, but it is {tolerance}"
    );
}

/// Halves the curve until each part is within `tolerance` of its chord, using the
/// bound of [`Subdivide::deviation`].
///
/// This was chosen because the bound is guaranteed for any degree and any
/// weights, without special cases for cusps or inflections. Methods made for cubic
/// curves, such as that of Hain et al., aim for fewer chords, but do not cover
/// NURBS.
///
/// # References
///
/// - [De Casteljau's algorithm](https://en.wikipedia.org/wiki/De_Casteljau%27s_algorithm)
/// - T. F. Hain et al. (2005), *Fast, precise flattening of cubic Bézier path and
///   offset curves*,
///   [doi:10.1016/j.cag.2005.08.002](https://doi.org/10.1016/j.cag.2005.08.002)
pub(crate) fn flatten<C: Subdivide>(curve: &C, tolerance: f64) -> Vec<Sample<C::Point>> {
    assert_positive(tolerance);
    let mut samples = vec![Sample {
        parameter: 0.0,
        point: curve.start(),
    }];
    let mut pending = curve.pieces();
    pending.reverse();
    while let Some(piece) = pending.pop() {
        if piece.curve.deviation() <= tolerance {
            samples.push(Sample {
                parameter: piece.to,
                point: piece.curve.end(),
            });
        } else {
            let [before, after] = piece.halves();
            pending.extend([after, before]);
        }
    }
    samples
}

/// Global search by branch and bound.
///
/// No point of a part can be closer than the distance to its chord minus its
/// [deviation](Subdivide::deviation). Parts that cannot improve the best point found so
/// far are discarded and the others are halved. Newton's method on
/// `(c(t) - p) · c'(t) = 0` finds good candidates early. Unlike Newton's method
/// alone, this cannot stop at a point that is only locally closest.
///
/// # References
///
/// - [Branch and bound](https://en.wikipedia.org/wiki/Branch_and_bound)
/// - [Newton's method](https://en.wikipedia.org/wiki/Newton%27s_method)
pub(crate) fn closest<C: Subdivide>(
    curve: &C,
    target: C::Point,
    tolerance: f64,
) -> Sample<C::Point> {
    assert_positive(tolerance);
    let mut best = Sample {
        parameter: 0.0,
        point: curve.start(),
    };
    let mut best_distance = target.distance(best.point);
    let mut consider = |parameter: f64, point: C::Point| {
        let distance = target.distance(point);
        if distance < best_distance {
            best_distance = distance;
            best = Sample { parameter, point };
        }
        best_distance
    };

    let mut pending = curve.pieces();
    while let Some(piece) = pending.pop() {
        let on_chord = piece.chord().closest(target, tolerance);
        let lower_bound = target.distance(on_chord.point) - piece.curve.deviation();
        if lower_bound >= consider(piece.to, piece.curve.end()) - tolerance {
            continue;
        }
        let t = approach(&piece.curve, target, on_chord.parameter);
        if lower_bound >= consider(piece.parameter(t), piece.curve.point(t)) - tolerance {
            continue;
        }
        pending.extend(piece.halves());
    }
    best
}

/// Newton's method for a point where the curve is perpendicular to the direction
/// of `target`, starting at `t`.
pub(crate) fn approach<C: Curve>(curve: &C, target: C::Point, mut t: f64) -> f64 {
    for _ in 0..NEWTON_STEPS {
        let offset = curve.point(t) - target;
        let first = curve.derivative(t);
        let slope = first.dot(first) + offset.dot(curve.second_derivative(t));
        if slope <= 0.0 {
            break; // Near a maximum of the distance, or at a cusp.
        }
        let next = (t - offset.dot(first) / slope).clamp(0.0, 1.0);
        if next == t {
            break;
        }
        t = next;
    }
    t
}

/// Integrates the speed `‖c'(t)‖` over each smooth piece.
///
/// # References
///
/// - [Arc length](https://en.wikipedia.org/wiki/Arc_length)
pub(crate) fn length<C: Subdivide>(curve: &C, tolerance: f64) -> f64 {
    let pieces = curve.pieces();
    let share = tolerance / pieces.len() as f64;
    pieces
        .iter()
        .map(|piece| length_until(&piece.curve, 1.0, share))
        .sum()
}

/// Arc length of a smooth piece from its start to `t`.
fn length_until<C: Curve>(piece: &C, t: f64, tolerance: f64) -> f64 {
    integrate(&|t| piece.derivative(t).norm(), 0.0, t, tolerance)
}

/// Finds the piece that contains the length, and then the parameter by Newton's
/// method, `t ← t - (s(t) - s) / ‖c'(t)‖`. Bisection takes over when a step would
/// leave the interval known to contain the answer, as happens near a cusp.
///
/// # References
///
/// - [Newton's method](https://en.wikipedia.org/wiki/Newton%27s_method)
/// - [Bisection method](https://en.wikipedia.org/wiki/Bisection_method)
pub(crate) fn parameter_at_length<C: Subdivide>(curve: &C, length: f64, tolerance: f64) -> f64 {
    let pieces = curve.pieces();
    let share = tolerance / (2.0 * pieces.len() as f64);
    let mut remaining = length;
    for piece in &pieces {
        if remaining <= 0.0 {
            return piece.from;
        }
        let piece_length = length_until(&piece.curve, 1.0, share);
        if remaining < piece_length {
            let t = invert_length(&piece.curve, remaining, piece_length, share);
            return piece.parameter(t);
        }
        remaining -= piece_length;
    }
    1.0
}

/// Parameter of a smooth piece at a length strictly inside it.
fn invert_length<C: Curve>(piece: &C, target: f64, total: f64, tolerance: f64) -> f64 {
    let (mut low, mut high) = (0.0, 1.0);
    let mut t = target / total;
    loop {
        let error = length_until(piece, t, tolerance / 2.0) - target;
        if error.abs() <= tolerance / 2.0 {
            return t;
        }
        if error > 0.0 {
            high = t;
        } else {
            low = t;
        }
        t -= error / piece.derivative(t).norm();
        if !(low < t && t < high) {
            t = f64::midpoint(low, high);
            if t <= low || t >= high {
                return t; // No numbers are left between the limits.
            }
        }
    }
}

/// Halves the curve wherever its control points leave the box around the points
/// found so far by more than `tolerance`.
///
/// # References
///
/// - [Convex hull](https://en.wikipedia.org/wiki/Convex_hull)
/// - [Branch and bound](https://en.wikipedia.org/wiki/Branch_and_bound)
pub(crate) fn bounds<C: ControlPolygon<Point = Point2>>(curve: &C, tolerance: f64) -> Bounds2 {
    assert_positive(tolerance);
    let mut reached = Bounds2::from_point(curve.start());
    let mut pending = curve.pieces();
    for piece in &pending {
        reached = reached.union(Bounds2::from_point(piece.curve.end()));
    }
    let mut result = reached;
    while let Some(piece) = pending.pop() {
        let points = piece.curve.control_points().iter().copied();
        let hull = points
            .map(Bounds2::from_point)
            .fold(reached, Bounds2::union);
        let excess = [
            reached.min().x - hull.min().x,
            reached.min().y - hull.min().y,
            hull.max().x - reached.max().x,
            hull.max().y - reached.max().y,
        ];
        if excess.iter().all(|&e| e <= tolerance) {
            result = result.union(hull);
        } else {
            let halves = piece.halves();
            reached = reached.union(Bounds2::from_point(halves[0].curve.end()));
            pending.extend(halves);
        }
    }
    result
}

/// Integrates [`area_integrand`] over each smooth piece.
///
/// # References
///
/// - [Green's theorem](https://en.wikipedia.org/wiki/Green%27s_theorem#Area_calculation)
pub(crate) fn area_integral<C: Subdivide<Point = Point2>>(curve: &C, tolerance: f64) -> f64 {
    let pieces = curve.pieces();
    let share = tolerance / pieces.len() as f64;
    pieces
        .iter()
        .map(|piece| integrate(&|t| area_integrand(&piece.curve, t), 0.0, 1.0, share))
        .sum()
}

/// `½ (x y' - y x')`.
///
/// # References
///
/// - [Green's theorem](https://en.wikipedia.org/wiki/Green%27s_theorem#Area_calculation)
pub(crate) fn area_integrand<C: Curve<Point = Point2>>(curve: &C, t: f64) -> f64 {
    (curve.point(t) - Point2::ORIGIN).cross(curve.derivative(t)) / 2.0
}

/// Integrates [`moment_integrand`] over each smooth piece.
///
/// # References
///
/// - [Green's theorem](https://en.wikipedia.org/wiki/Green%27s_theorem)
pub(crate) fn moment_integral<C: Subdivide<Point = Point2>>(curve: &C, tolerance: f64) -> Vec2 {
    let pieces = curve.pieces();
    let share = tolerance / pieces.len() as f64;
    pieces
        .iter()
        .map(|piece| moment_of_smooth(&piece.curve, share))
        .fold(Vec2::ZERO, |sum, moment| sum + moment)
}

/// Integrates [`moment_integrand`] over a smooth curve.
pub(crate) fn moment_of_smooth<C: Curve<Point = Point2>>(curve: &C, tolerance: f64) -> Vec2 {
    let along = |axis: Vec2| {
        integrate(
            &|t| moment_integrand(curve, t).dot(axis),
            0.0,
            1.0,
            tolerance,
        )
    };
    Vec2::new(along(Vec2::X), along(Vec2::Y))
}

/// `⅓ p (p × p')`: the area swept from the origin times the centroid of the
/// triangle, which is two thirds of the way to `p`.
pub(crate) fn moment_integrand<C: Curve<Point = Point2>>(curve: &C, t: f64) -> Vec2 {
    let position = curve.point(t) - Point2::ORIGIN;
    position * (position.cross(curve.derivative(t)) / 3.0)
}

/// An integral, together with that of the absolute value, which tells how large
/// the rounding error may be.
#[derive(Clone, Copy)]
pub(crate) struct Integral {
    pub value: f64,
    magnitude: f64,
}

/// Integrates a function by applying a quadrature rule to an interval and to its
/// halves, and halving further wherever both results differ too much. The
/// difference overestimates the error of the finer result.
///
/// # References
///
/// - [Adaptive quadrature](https://en.wikipedia.org/wiki/Adaptive_quadrature)
/// - W. Gander and W. Gautschi (2000), *Adaptive Quadrature—Revisited*,
///   [doi:10.1023/A:1022318402393](https://doi.org/10.1023/A:1022318402393)
fn integrate(f: &impl Fn(f64) -> f64, from: f64, to: f64, tolerance: f64) -> f64 {
    assert_positive(tolerance);
    let whole = gauss_legendre(f, from, to);
    refine(f, from, to, whole, tolerance, MAX_INTEGRATION_DEPTH)
}

fn refine(
    f: &impl Fn(f64) -> f64,
    from: f64,
    to: f64,
    whole: Integral,
    tolerance: f64,
    depth: u32,
) -> f64 {
    let middle = f64::midpoint(from, to);
    let before = gauss_legendre(f, from, middle);
    let after = gauss_legendre(f, middle, to);
    let sum = before.value + after.value;
    let rounding = INTEGRATION_ROUNDING * (before.magnitude + after.magnitude);
    if depth == 0 || (sum - whole.value).abs() <= tolerance.max(rounding) {
        return sum;
    }
    refine(f, from, middle, before, tolerance / 2.0, depth - 1)
        + refine(f, middle, to, after, tolerance / 2.0, depth - 1)
}

/// The Gauss–Legendre rule with five points, exact for polynomials up to degree 9.
///
/// # References
///
/// - [Gaussian quadrature](https://en.wikipedia.org/wiki/Gaussian_quadrature#Gauss%E2%80%93Legendre_quadrature)
pub(crate) fn gauss_legendre(f: &impl Fn(f64) -> f64, from: f64, to: f64) -> Integral {
    const NODES: [(f64, f64); 5] = [
        (-0.906_179_845_938_664, 0.236_926_885_056_189_08),
        (-0.538_469_310_105_683_1, 0.478_628_670_499_366_47),
        (0.0, 0.568_888_888_888_888_9),
        (0.538_469_310_105_683_1, 0.478_628_670_499_366_47),
        (0.906_179_845_938_664, 0.236_926_885_056_189_08),
    ];
    let (center, half) = (f64::midpoint(from, to), (to - from) / 2.0);
    let mut integral = Integral {
        value: 0.0,
        magnitude: 0.0,
    };
    for (node, weight) in NODES {
        let term = f(center + half * node) * weight * half;
        integral.value += term;
        integral.magnitude += term.abs();
    }
    integral
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;

    #[test]
    fn the_rule_is_exact_up_to_degree_nine() {
        let power = |n: u32| move |t: f64| (0..n).fold(1.0, |product, _| product * t);
        for n in 0..=9 {
            let exact = 1.0 / f64::from(n + 1);
            assert_close!(gauss_legendre(&power(n), 0.0, 1.0).value, exact, 1e-15);
        }
        let error = gauss_legendre(&power(10), 0.0, 1.0).value - 1.0 / 11.0;
        assert!(error.abs() > 1e-7);
    }

    #[test]
    fn integration_reaches_the_tolerance() {
        for tolerance in [1e-3, 1e-6, 1e-12] {
            let result = integrate(&libm::sqrt, 0.0, 1.0, tolerance);
            assert_close!(result, 2.0 / 3.0, tolerance);
        }
    }

    #[test]
    fn integration_ends_when_the_tolerance_is_below_rounding() {
        let result = integrate(&|t| 1e6 * libm::sin(t), 0.0, 3.0, 1e-300);
        assert_close!(result, 1e6 * (1.0 - libm::cos(3.0)), 1e-8);
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))] // wasm cannot catch a panic.
    #[should_panic(expected = "the tolerance must be positive")]
    fn a_tolerance_of_zero_is_rejected() {
        integrate(&|t| t, 0.0, 1.0, 0.0);
    }
}

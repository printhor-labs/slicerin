//! Bounds of curves that are proven, not estimated.
//!
//! They contain the exact points and derivatives of a whole part of a curve, for
//! the given control points. For arcs, that relies on the error of `libm`.

use super::algorithms::Subdivide;
use super::{Arc2, Arc3, Bezier, Curve, Curve2, Curve3, Nurbs};
use crate::numeric::{Bernstein, Field, Interval};
use crate::primitives::{Axes, Rotation2, Vec3};

/// Largest error of the sine and cosine of `libm`, which its authors give as less
/// than one unit in the last place. This is four times as much.
const TRIGONOMETRY_ERROR: f64 = 4.0 * f64::EPSILON;

const BEZIER_KNOTS: [f64; 8] = [0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];

/// One value per coordinate, in the plane unless it says otherwise.
pub(crate) type Coordinates<T, const N: usize = 2> = [T; N];

/// A part of a Bézier curve or NURBS without knots inside, over `u ∈ [0, 1]`.
#[derive(Debug, Clone)]
pub(crate) struct SmoothPart<const N: usize = 2> {
    /// The coordinates times the weight.
    pub scaled: Coordinates<Bernstein, N>,
    /// `None` if all points have the same weight, so that it does not matter.
    pub weight: Option<Bernstein>,
}

impl<const N: usize> SmoothPart<N> {
    /// The part of a Bézier curve between two parameters.
    pub fn of_bezier<P: Axes<N>>(curve: &Bezier<P>, from: f64, to: f64) -> Self {
        Self::of_span(&curve.points, None, &BEZIER_KNOTS, 3, [from, to])
    }

    /// The part of a NURBS between two parameters. No knot may be between them.
    pub fn of_nurbs<P: Axes<N>>(curve: &Nurbs<P>, from: f64, to: f64) -> Self {
        let degree = curve.degree();
        let after = curve.knots().partition_point(|&knot| knot <= from);
        let span = (after - 1).clamp(degree, curve.points().len() - 1);
        let used = span - degree..=span;
        let weights = &curve.weights()[used.clone()];
        let is_rational = weights.iter().any(|&w| w != weights[0]);
        Self::of_span(
            &curve.points()[used],
            is_rational.then_some(weights),
            curve.knots(),
            span,
            [from, to],
        )
    }

    /// A certified bound of the length, in mm: the parameter goes from 0 to 1, so the curve is not longer
    /// than its largest derivative.
    ///
    /// # References
    ///
    /// - [Arc length](https://en.wikipedia.org/wiki/Arc_length)
    pub fn longest(&self) -> f64 {
        let lightest = self
            .weight
            .as_ref()
            .map_or(1.0, |weight| weight.range().low());
        if lightest <= 0.0 {
            return f64::INFINITY;
        }
        let lightest = Interval::point(lightest);
        let square = |x: Interval| x.times(&x);
        let sides = self.scaled_derivative();
        let sides = sides.map(|side| square(Interval::point(side.range().magnitude())));
        let sum = sides
            .iter()
            .fold(Interval::point(0.0), |sum, side| sum.plus(side));
        // The derivative of `x / w` is `(x' w - x w') / w²`.
        let speed = Interval::point(sum.high().sqrt().next_up());
        speed.over(&square(lightest)).high()
    }

    /// The control points of a part of a B-spline, from its polar form: the point
    /// `i` of a part of degree `n` is `f(a, …, a, b, …, b)`, with `n - i` times the
    /// start `a` and `i` times the end `b`.
    ///
    /// # References
    ///
    /// - [Blossom](https://en.wikipedia.org/wiki/Blossom_(functional))
    /// - L. Ramshaw (1989), *Blossoms are polar forms*,
    ///   [doi:10.1016/0167-8396(89)90032-0](https://doi.org/10.1016/0167-8396(89)90032-0)
    fn of_span<P: Axes<N>>(
        points: &[P],
        weights: Option<&[f64]>,
        knots: &[f64],
        span: usize,
        [from, to]: [f64; 2],
    ) -> Self {
        let part = |values: Vec<Interval>| {
            let degree = values.len() - 1;
            let arguments = |i: usize| (0..degree).map(move |j| if j < i { to } else { from });
            let points =
                (0..=degree).map(|i| polar_form(values.clone(), knots, span, arguments(i)));
            Bernstein::new(points.collect())
        };
        let coordinate = |axis: usize| {
            let values = points
                .iter()
                .map(|point| Interval::point(point.axes()[axis]));
            part(match weights {
                Some(weights) => {
                    let weights = weights.iter().map(|&w| Interval::point(w));
                    values.zip(weights).map(|(x, w)| x.times(&w)).collect()
                }
                None => values.collect(),
            })
        };
        Self {
            scaled: std::array::from_fn(coordinate),
            weight: weights.map(|w| part(w.iter().map(|&w| Interval::point(w)).collect())),
        }
    }

    /// The derivative with respect to `u` times the square of the weight,
    /// `x' w - x w'`. It has the direction of the tangent.
    pub fn scaled_derivative(&self) -> Coordinates<Bernstein, N> {
        self.scaled.each_ref().map(|x| match &self.weight {
            Some(w) => x.derivative().times(w).minus(&x.times(&w.derivative())),
            None => x.derivative(),
        })
    }
}

/// Evaluates a B-spline with a different parameter in each round of de Boor's
/// algorithm.
///
/// # References
///
/// - [De Boor's algorithm](https://en.wikipedia.org/wiki/De_Boor%27s_algorithm)
fn polar_form(
    mut values: Vec<Interval>,
    knots: &[f64],
    span: usize,
    arguments: impl Iterator<Item = f64>,
) -> Interval {
    let degree = values.len() - 1;
    for (round, t) in (1..=degree).zip(arguments) {
        for j in (round..=degree).rev() {
            let from = knots[span - degree + j];
            let to = knots[span + 1 + j - round];
            values[j] = mix(values[j - 1], values[j], t, [from, to]);
        }
    }
    values[degree]
}

/// The value at `t` if it changes linearly from `a` to `b` between two knots. It is
/// not rounded at the knots, which keeps coincident control points coincident.
fn mix(a: Interval, b: Interval, t: f64, [from, to]: [f64; 2]) -> Interval {
    if t == from {
        return a;
    }
    if t == to {
        return b;
    }
    let [t, from, to] = [t, from, to].map(Interval::point);
    let share = t.minus(&from).over(&to.minus(&from));
    a.plus(&b.minus(&a).times(&share))
}

impl Curve2 {
    /// Contains the point at a parameter.
    pub(crate) fn enclose_point(&self, t: f64) -> Coordinates<Interval> {
        let smooth = |part: SmoothPart| {
            let start = |p: &Bernstein| p.coefficients()[0];
            let weight = part.weight.as_ref().map(start);
            part.scaled.each_ref().map(|x| match weight {
                Some(weight) => start(x).over(&weight),
                None => start(x),
            })
        };
        match self {
            Self::Line(line) => {
                let (a, b) = (line.start, line.end);
                [[a.x, b.x], [a.y, b.y]]
                    .map(|[a, b]| mix(Interval::point(a), Interval::point(b), t, [0.0, 1.0]))
            }
            Self::Arc(arc) => {
                let [x, y] = arc_direction(arc, t, 0.0);
                let radius = Interval::point(arc.radius());
                let center = arc.center();
                [(center.x, x), (center.y, y)]
                    .map(|(center, x)| Interval::point(center).plus(&x.times(&radius)))
            }
            Self::Bezier(curve) => smooth(SmoothPart::of_bezier(curve, t, t)),
            Self::Nurbs(curve) => smooth(SmoothPart::of_nurbs(curve, t, t)),
        }
    }

    /// Contains the derivative at all parameters between two different ones, on both
    /// sides of a corner.
    pub(crate) fn enclose_derivative(&self, from: f64, to: f64) -> Coordinates<Interval> {
        let smooth = |part: SmoothPart, from: f64, to: f64| {
            let width = Interval::point(to).minus(&Interval::point(from));
            let divisor = part.weight.as_ref().map_or(width, |w| {
                let weight = w.range();
                weight.times(&weight).times(&width)
            });
            part.scaled_derivative().map(|d| d.range().over(&divisor))
        };
        match self {
            Self::Line(line) => {
                let difference = |a, b| Interval::point(b).minus(&Interval::point(a));
                let (a, b) = (line.start, line.end);
                [difference(a.x, b.x), difference(a.y, b.y)]
            }
            Self::Arc(arc) => {
                let half = ((to - from) / 2.0).next_up();
                let [x, y] = arc_direction(arc, f64::midpoint(from, to), half);
                let speed = Interval::point(arc.radius()).times(&Interval::point(arc.sweep()));
                [Interval::exactly(0.0).minus(&y), x].map(|x| x.times(&speed))
            }
            Self::Bezier(curve) => smooth(SmoothPart::of_bezier(curve, from, to), from, to),
            Self::Nurbs(curve) => {
                let inside = |knot: &f64| from < *knot && *knot < to;
                let mut ends = vec![from];
                ends.extend(curve.knots().iter().copied().filter(inside));
                ends.push(to);
                ends.dedup();
                let parts = ends.windows(2).map(|ends| {
                    smooth(
                        SmoothPart::of_nurbs(curve, ends[0], ends[1]),
                        ends[0],
                        ends[1],
                    )
                });
                parts
                    .reduce(|a, b| [a[0].hull(b[0]), a[1].hull(b[1])])
                    .unwrap_or([Interval::ALL; 2])
            }
        }
    }
}

/// Contains the course of a part of a curve in space.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Course {
    /// The unit tangent.
    pub direction: Coordinates<Interval, 3>,
    /// The derivative of the unit tangent with respect to the length, in 1/mm. It
    /// points to the centre of the curvature.
    pub curvature: Coordinates<Interval, 3>,
    /// The unit tangents at the start and at the end.
    pub ends: [Coordinates<Interval, 3>; 2],
}

impl Curve3 {
    /// Contains the course between two parameters, without knots between them. They may
    /// be equal.
    ///
    /// `None` if the derivative may be zero there: the interval may be too large, or
    /// contain a cusp.
    ///
    /// # References
    ///
    /// - [Curvature](https://en.wikipedia.org/wiki/Curvature#General_expressions)
    /// - [Frenet–Serret formulas](https://en.wikipedia.org/wiki/Frenet%E2%80%93Serret_formulas)
    pub(crate) fn enclose_course(&self, from: f64, to: f64) -> Option<Course> {
        match self {
            Self::Line(line) => {
                let (start, end) = (line.start.axes(), line.end.axes());
                let along: Coordinates<Interval, 3> = std::array::from_fn(|i| {
                    Interval::point(end[i]).minus(&Interval::point(start[i]))
                });
                let norm = sum_of_squares(&along).positive_sqrt()?;
                let direction = along.map(|x| x.over(&norm));
                Some(Course {
                    direction,
                    curvature: [Interval::exactly(0.0); 3],
                    ends: [direction; 2],
                })
            }
            Self::Arc(arc) => arc_course(arc, from, to),
            Self::Bezier(curve) => {
                let part = SmoothPart::of_bezier(curve, from, to);
                course(&part.scaled_derivative(), None)
            }
            Self::Nurbs(curve) => {
                let part = SmoothPart::of_nurbs(curve, from, to);
                course(&part.scaled_derivative(), part.weight.as_ref())
            }
        }
    }
}

fn sum_of_squares([x, y, z]: &Coordinates<Interval, 3>) -> Interval {
    x.times(x).plus(&y.times(y)).plus(&z.times(z))
}

/// The course of a curve `c(u)` with weight `w`, given `g = w² c'`.
///
/// The unit tangent is `g / |g|`. The component `i` of its derivative with respect to
/// the length is `w² Σⱼ gⱼ (g'ᵢ gⱼ - gᵢ g'ⱼ) / |g|⁴`. The sums are calculated with
/// polynomials, where terms that cancel do so before the range is taken.
///
/// # References
///
/// - [Hodograph](https://en.wikipedia.org/wiki/Hodograph)
/// - [Curvature](https://en.wikipedia.org/wiki/Curvature#General_expressions)
fn course(g: &Coordinates<Bernstein, 3>, weight: Option<&Bernstein>) -> Option<Course> {
    let sum = |terms: [Bernstein; 3]| terms[0].plus(&terms[1]).plus(&terms[2]);
    let squared = sum(g.each_ref().map(|x| x.times(x))).range();
    let norm = squared.positive_sqrt()?;
    let direction = g.each_ref().map(|x| x.range().over(&norm));

    let slope = g.each_ref().map(Bernstein::derivative);
    let end = |last: bool| {
        let values = g.each_ref().map(|x| {
            let coefficients = x.coefficients();
            coefficients[if last { coefficients.len() - 1 } else { 0 }]
        });
        let norm = sum_of_squares(&values).positive_sqrt()?;
        Some(values.map(|x| x.over(&norm)))
    };
    let ends = [end(false)?, end(true)?];
    let fourth = squared.times(&squared);
    let scale = weight.map_or(Interval::exactly(1.0), |w| {
        let weight = w.range();
        weight.times(&weight)
    });
    let curvature = std::array::from_fn(|i| {
        let bend = sum(std::array::from_fn(|j| {
            if i == j {
                return Bernstein::new(vec![Interval::exactly(0.0)]);
            }
            let turn = slope[i].times(&g[j]).minus(&g[i].times(&slope[j]));
            turn.times(&g[j])
        }));
        bend.range().times(&scale).over(&fourth)
    });
    Some(Course {
        direction,
        curvature,
        ends,
    })
}

/// Rounding error of turning a unit vector, with a wide margin.
const TURNING_ERROR: f64 = 64.0 * f64::EPSILON;

/// The course of an arc or helix. Between two parameters, neither the direction nor the
/// normal turn more than the angle around the axis, so they are widened by its half.
///
/// The curvature of a helix of radius `r` that rises `h` over an angle `θ` is
/// `r θ² / (r² θ² + h²)`.
///
/// # References
///
/// - [Helix](https://en.wikipedia.org/wiki/Helix#Arc_length,_curvature_and_torsion)
fn arc_course(arc: &Arc3, from: f64, to: f64) -> Option<Course> {
    let plane = arc.arc();
    let speed = libm::hypot(plane.radius() * plane.sweep(), arc.rise());
    let curvature = plane.radius() * plane.sweep() * plane.sweep() / (speed * speed);
    if !curvature.is_finite() {
        return None;
    }
    let rounding = (plane.start_angle().abs() + plane.sweep().abs()) * (2.0 * f64::EPSILON);
    let enclose = |vector: Vec3, change: f64| {
        let vector = arc.frame().rotation * vector;
        let error = change + rounding + TURNING_ERROR;
        [vector.x, vector.y, vector.z].map(|x| Interval::point(x).widened(error))
    };
    let outwards = |t: f64| {
        let angle = plane.start_angle() + plane.sweep() * t;
        Rotation2::from_angle(angle).direction()
    };
    let tangent = |t: f64| {
        let along = outwards(t).perpendicular() * (plane.radius() * plane.sweep());
        Vec3::new(along.x, along.y, arc.rise()) / speed
    };

    let (middle, half) = (f64::midpoint(from, to), ((to - from) / 2.0).next_up());
    let change = plane.sweep().abs() * half;
    let inwards = -outwards(middle);
    let size = Interval::point(curvature * (1.0 + TURNING_ERROR));
    Some(Course {
        direction: enclose(tangent(middle), change),
        curvature: enclose(Vec3::new(inwards.x, inwards.y, 0.0), change).map(|x| x.times(&size)),
        ends: [from, to].map(|t| enclose(tangent(t), 0.0)),
    })
}

impl Curve3 {
    /// Upper bound of the distance between the part of the curve between two parameters
    /// and its chord. No knot may be between them.
    pub(crate) fn chord_deviation(&self, from: f64, to: f64) -> f64 {
        match self.trim(from, to) {
            None | Some(Self::Line(_)) => 0.0,
            Some(Self::Arc(arc)) => arc.deviation(),
            Some(Self::Bezier(bezier)) => bezier.deviation(),
            Some(Self::Nurbs(nurbs)) => nurbs.deviation(),
        }
    }
}

/// Contains the directions from the centre of an arc to its points at most `half`
/// away from the parameter `t`. A direction never changes more than its angle.
fn arc_direction(arc: &Arc2, t: f64, half: f64) -> Coordinates<Interval> {
    let angle = arc.start_angle() + arc.sweep() * t;
    let rounding = (arc.start_angle().abs() + arc.sweep().abs()) * (2.0 * f64::EPSILON);
    let change = (arc.sweep().abs() * half + rounding + TRIGONOMETRY_ERROR).next_up();
    let direction = Rotation2::from_angle(angle).direction();
    [direction.x, direction.y].map(|x| Interval::point(x).widened(change))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::super::Line;
    use super::*;
    use crate::primitives::{Point2, Point3};
    use crate::testing::*;

    /// Whether the intervals contain these numbers, except for their rounding.
    fn contains(bounds: Coordinates<Interval>, x: f64, y: f64, rounding: f64) -> bool {
        let [a, b] = bounds.map(|bounds| bounds.widened(rounding));
        a.contains(x) && b.contains(y)
    }

    #[test]
    fn coincident_control_points_stay_coincident() {
        let p = Point2::new;
        let end = Bezier::new([p(0.1, 0.3), p(1.7, 5.1), p(5.3, 0.7), p(5.3, 0.7)]);
        let derivative = SmoothPart::of_bezier(&end, 0.3, 1.0).scaled_derivative();
        for coordinate in derivative {
            assert_eq!(coordinate.coefficients()[2], Interval::point(0.0));
        }
    }

    #[test]
    fn a_cusp_has_no_course() {
        let p = |x: f64, y: f64| Point3::new(x, y, 1.0);
        let cusp = Bezier::new([p(0.0, 0.0), p(1.0, 1.0), p(0.0, 1.0), p(1.0, 0.0)]);
        let cusp = Curve3::from(cusp);
        assert!(cusp.enclose_course(0.45, 0.55).is_none());
        assert!(cusp.enclose_course(0.0, 0.1).is_some());
        let nothing = Line::new(p(1.0, 1.0), p(1.0, 1.0));
        assert!(Curve3::from(nothing).enclose_course(0.0, 1.0).is_none());
    }

    proptest! {
        #[test]
        fn the_course_contains_tangents_and_curvatures(
            curve in curve3(), from in 0.0_f64..0.9, width in 1e-4..0.01, u in 0.0..=1.0,
        ) {
            let to = from + width;
            let knots = match &curve {
                Curve3::Nurbs(nurbs) => nurbs.knots().to_vec(),
                _ => vec![],
            };
            prop_assume!(!knots.iter().any(|knot| from < *knot && *knot <= to));
            let t = f64::min(from + u * width, to);
            if let Some(course) = curve.enclose_course(from, to) {
                let (first, second) = (curve.derivative(t), curve.second_derivative(t));
                let tangent = first.normalized().unwrap();
                let bend = second.rejected_from(first).unwrap() / first.norm_squared();
                let rounding = 1e-7 * (1.0 + second.norm() / first.norm_squared());
                let pairs = [
                    (course.direction, tangent, 1e-7),
                    (course.curvature, bend, rounding),
                ];
                for (bounds, value, rounding) in pairs {
                    let values = [value.x, value.y, value.z];
                    let inside = bounds.iter().zip(values);
                    let mut inside = inside.map(|(b, x)| b.widened(rounding).contains(x));
                    prop_assert!(inside.all(|inside| inside), "{bounds:?} {value:?}");
                }
            }
        }

        #[test]
        fn bounds_contain_points_and_derivatives(
            curve in curve2(), from in 0.0_f64..0.9, width in 1e-4..0.1, u in 0.0..=1.0,
        ) {
            let to = from + width;
            let t = f64::min(from + u * width, to);
            let point = curve.point(t);
            let bounds = curve.enclose_point(t);
            prop_assert!(contains(bounds, point.x, point.y, 1e-10), "{bounds:?} {point:?}");
            prop_assert!(bounds.iter().all(|b| b.width() < 1e-9), "{bounds:?}");

            let derivative = curve.derivative(t);
            let bounds = curve.enclose_derivative(from, to);
            let rounding = 1e-9 * (1.0 + derivative.norm());
            prop_assert!(
                contains(bounds, derivative.x, derivative.y, rounding),
                "{bounds:?} {derivative:?}"
            );
        }

        #[test]
        fn small_parts_have_tight_derivatives(curve in curve2(), t in 0.01..0.99) {
            let at = |half: f64| {
                let [x, y] = curve.enclose_derivative(t - half, t + half);
                x.width().max(y.width())
            };
            // Unless there is a corner, the width is proportional to the size.
            let (large, small) = (at(1e-3), at(1e-5));
            let is_corner = matches!(curve, Curve2::Nurbs(_)) && small > 0.5 * large;
            prop_assert!(small <= 0.1 * large + 1e-6 || is_corner, "{large} {small}");
        }
    }
}

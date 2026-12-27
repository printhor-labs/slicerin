//! Parallel curves.

use super::offset_bound::offset_error;
use crate::geometry::algorithms::{ControlPolygon, Subdivide, assert_positive};
use crate::geometry::enclosure::SmoothPart;
use crate::geometry::{Arc2, Bezier, Curve, Curve2, Line, Nurbs, PlanarCurve};
use crate::primitives::{Point2, Vec2};

/// Shortest part of a curve, as a fraction of its parameter, that is still halved
/// when approximating its offset. Reached only next to a cusp.
const MIN_PART: f64 = 1e-9;

/// Longest part of a curve that counts as a corner, as a fraction of the tolerance. Next to an almost
/// cusp the curve turns within much less than that, where rounding hides its direction, so no error
/// could be proven. A corner instead of the part moves the offset by at most the length of the part.
const CORNER: f64 = 1e-3;

/// Speed, relative to the size of the curve, below which its direction is taken
/// from the second derivative.
const SINGULAR_SPEED: f64 = 1e-9;

/// Where the approximation is compared with the exact offset, as fractions of each
/// part. It quickly rejects most bad approximations; the proof comes later.
const CHECKED: [f64; 5] = [1.0 / 6.0, 1.0 / 3.0, 0.5, 2.0 / 3.0, 5.0 / 6.0];

/// The parallel of a curve, which may have gaps.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct CurveOffset {
    /// The curves, in order.
    pub curves: Vec<Curve2>,
    /// Certified bound, in mm, of the distance between each point and the exact
    /// offset of the corresponding point of the original curve. It is zero for lines
    /// and arcs, whose offsets are only rounded.
    pub error: f64,
}

/// The offset of one part of a curve.
///
/// Its points correspond one to one: the point of `curve` at `u` is the offset of
/// the original point at `from + u (to - from)`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct OffsetPart {
    /// Where the part starts on the original curve.
    pub from: f64,
    /// Where the part ends on the original curve.
    pub to: f64,
    /// The offset. `None` if it is a single point, the centre of an arc.
    pub curve: Option<Curve2>,
    /// Certified bound of the distance between corresponding points, in mm.
    pub error: f64,
}

impl OffsetPart {
    fn whole(curve: Option<Curve2>) -> Self {
        Self {
            from: 0.0,
            to: 1.0,
            curve,
            error: 0.0,
        }
    }
}

impl Curve2 {
    /// The parallel curve at a signed distance in mm, positive to the left of the
    /// direction of travel: `c(t) + d N(t)`.
    ///
    /// Lines and arcs are exact. The offset of a Bézier curve or NURBS is generally
    /// not rational, so it is approximated by cubic Bézier curves. Their error is
    /// proven to be at most `tolerance`.
    ///
    /// The result is a list because there is a gap where the direction jumps, at a
    /// cusp or a corner of a NURBS. A curve that turns within a thousandth of the
    /// tolerance has a corner there too. Where the curve turns more tightly than the
    /// distance, `κ d > 1`, the offset runs backwards and is closer to other parts
    /// of the curve. [`Region2::offset`](crate::Region2::offset) solves both.
    ///
    /// # References
    ///
    /// - [Parallel curve](https://en.wikipedia.org/wiki/Parallel_curve)
    pub fn offset(&self, distance: f64, tolerance: f64) -> CurveOffset {
        let parts = self.offset_parts(distance, tolerance);
        CurveOffset {
            error: parts.iter().map(|part| part.error).fold(0.0, f64::max),
            curves: parts.into_iter().filter_map(|part| part.curve).collect(),
        }
    }

    pub(crate) fn offset_parts(&self, distance: f64, tolerance: f64) -> Vec<OffsetPart> {
        assert_positive(tolerance);
        match self {
            Self::Line(line) => match offset_line(*line, distance) {
                Some(offset) => vec![OffsetPart::whole(Some(offset.into()))],
                None => vec![],
            },
            Self::Arc(arc) => vec![OffsetPart::whole(offset_arc(arc, distance))],
            Self::Bezier(bezier) => {
                let part = |from, to| SmoothPart::of_bezier(bezier, from, to);
                offset_smooth(bezier, part, distance, tolerance)
            }
            Self::Nurbs(nurbs) => offset_nurbs(nurbs, distance, tolerance),
        }
    }
}

/// Moves a line along its normal. A line without length has no normal.
fn offset_line(line: Line<Point2>, distance: f64) -> Option<Line<Point2>> {
    let normal = line.derivative(0.0).normalized()?.perpendicular();
    let shift = normal * distance;
    Some(Line::new(line.start + shift, line.end + shift))
}

/// Changes the radius of an arc to `r - d` if it runs counter-clockwise, or
/// `r + d` if clockwise. A negative radius means that the offset has passed the
/// centre, and is the arc of the opposite angles. Returns `None` for radius zero.
fn offset_arc(arc: &Arc2, distance: f64) -> Option<Curve2> {
    let radius = arc.radius() - distance * arc.sweep().signum();
    let start = if radius < 0.0 {
        arc.start_angle() + std::f64::consts::PI
    } else {
        arc.start_angle()
    };
    Arc2::new(arc.center(), radius.abs(), start, arc.sweep()).map(Curve2::from)
}

fn offset_nurbs(nurbs: &Nurbs<Point2>, distance: f64, tolerance: f64) -> Vec<OffsetPart> {
    let mut parts = Vec::new();
    for piece in nurbs.pieces() {
        let position = |u: f64| (1.0 - u) * piece.from + u * piece.to;
        // The pieces are rounded, so the error is measured from the original.
        let original = |from, to| SmoothPart::of_nurbs(nurbs, position(from), position(to));
        for part in offset_smooth(&piece.curve, original, distance, tolerance) {
            parts.push(OffsetPart {
                from: position(part.from),
                to: position(part.to),
                ..part
            });
        }
    }
    parts
}

/// Approximates the offset of a smooth curve by cubic Hermite interpolation of its
/// points and derivatives, halving the parts whose error is not proven to be small
/// enough. `part` gives the exact curve between two parameters.
///
/// Interpolating the derivatives keeps the result smooth and makes the error
/// decrease with the fourth power of the size. Elber et al. compare this family of
/// methods with others; those that use fewer curves need least-squares fitting.
///
/// # References
///
/// - [Cubic Hermite spline](https://en.wikipedia.org/wiki/Cubic_Hermite_spline)
/// - W. Tiller and E. Hanson (1984), *Offsets of Two-Dimensional Profiles*,
///   [doi:10.1109/MCG.1984.275995](https://doi.org/10.1109/MCG.1984.275995)
/// - G. Elber et al. (1997), *Comparing offset curve approximation methods*,
///   [doi:10.1109/38.586019](https://doi.org/10.1109/38.586019)
fn offset_smooth<C>(
    curve: &C,
    part: impl Fn(f64, f64) -> SmoothPart,
    distance: f64,
    tolerance: f64,
) -> Vec<OffsetPart>
where
    C: PlanarCurve + ControlPolygon,
{
    let size = curve
        .control_points()
        .iter()
        .map(|&p| p.distance(curve.start()))
        .fold(0.0, f64::max);
    if size <= 0.0 {
        return vec![]; // A single point has no normal.
    }
    let exact = ExactOffset {
        curve,
        distance,
        singular_speed: SINGULAR_SPEED * size,
    };
    let mut parts = Vec::new();
    let mut pending = vec![(0.0, 1.0)];
    while let Some((from, to)) = pending.pop() {
        let width = to - from;
        let (start, end) = (exact.at(from, width), exact.at(to, -width));
        let candidate = Bezier::new([
            start.point,
            start.point + start.derivative * (width / 3.0),
            end.point - end.derivative * (width / 3.0),
            end.point,
        ]);
        let seems_accurate = CHECKED.iter().all(|&u| {
            let expected = exact.at(from + u * width, width * 1e-3).point;
            candidate.point(u).is_close(expected, tolerance)
        });
        let exact_part = part(from, to);
        let error = if seems_accurate {
            offset_error(&exact_part, distance, &candidate)
        } else {
            f64::INFINITY
        };
        if error <= tolerance {
            parts.push(OffsetPart {
                from,
                to,
                curve: Some(candidate.into()),
                error,
            });
        } else if width > MIN_PART && exact_part.longest() > CORNER * tolerance {
            let middle = f64::midpoint(from, to);
            pending.extend([(middle, to), (from, middle)]);
        }
        // Otherwise the direction jumps here, or almost, which leaves a gap.
    }
    parts
}

/// The offset of a curve and its derivative, computed exactly at one parameter.
struct ExactOffset<'a, C> {
    curve: &'a C,
    distance: f64,
    singular_speed: f64,
}

struct OffsetPoint {
    point: Point2,
    derivative: Vec2,
}

impl<C: PlanarCurve> ExactOffset<'_, C> {
    /// Point `c + d N` and derivative `c' (1 - κ d)`, with the curvature
    /// `κ = (c' × c'') / ‖c'‖³`.
    ///
    /// Where the curve stops, the direction is the limit from the side of `inside`,
    /// a parameter step towards the part of interest.
    ///
    /// # References
    ///
    /// - [Parallel curve](https://en.wikipedia.org/wiki/Parallel_curve)
    /// - [Curvature](https://en.wikipedia.org/wiki/Curvature#In_terms_of_a_general_parametrization)
    fn at(&self, t: f64, inside: f64) -> OffsetPoint {
        let point = self.curve.point(t);
        let first = self.curve.derivative(t);
        if first.norm() > self.singular_speed {
            return OffsetPoint {
                point: point + self.normal(first) * self.distance,
                derivative: self.derivative(t),
            };
        }
        let nearby = t + inside * 1e-3;
        let direction = (self.curve.second_derivative(t) * inside.signum())
            .normalized()
            .unwrap_or_else(|| self.curve.derivative(nearby));
        OffsetPoint {
            point: point + self.normal(direction) * self.distance,
            derivative: self.derivative(nearby),
        }
    }

    fn normal(&self, direction: Vec2) -> Vec2 {
        let unit = direction.normalized().unwrap_or(Vec2::ZERO);
        unit.perpendicular()
    }

    fn derivative(&self, t: f64) -> Vec2 {
        let first = self.curve.derivative(t);
        let speed = first.norm();
        if speed <= 0.0 {
            return Vec2::ZERO;
        }
        let curvature = first.cross(self.curve.second_derivative(t)) / (speed * speed * speed);
        first * (1.0 - curvature * self.distance)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;

    #[test]
    fn an_arc_changes_its_radius_and_may_pass_the_center() {
        let circle = Curve2::from(Arc2::circle(Point2::ORIGIN, 2.0).unwrap());
        let radius = |distance| match circle.offset(distance, 1e-3).curves[..] {
            [Curve2::Arc(arc)] => arc.radius(),
            ref other => panic!("{other:?}"),
        };
        assert_eq!([radius(0.5), radius(-0.5), radius(3.0)], [1.5, 2.5, 1.0]);
        assert_eq!(circle.offset(2.0, 1e-3), CurveOffset::default());
        let passed = &circle.offset(3.0, 1e-3).curves[0];
        assert_close!(passed.start(), Point2::new(-1.0, 0.0), 1e-15);
    }

    #[test]
    fn a_cusp_leaves_a_gap() {
        let points = [(0.0, 0.0), (10.0, 10.0), (0.0, 10.0), (10.0, 0.0)];
        let cusp = Bezier::new(points.map(|(x, y)| Point2::new(x, y)));
        let offsets = Curve2::from(cusp).offset(1.0, 1e-3).curves;
        let gaps: Vec<_> = offsets
            .windows(2)
            .map(|pair| pair[0].end().distance(pair[1].start()))
            .filter(|&gap| gap > 1e-6)
            .collect();
        assert_eq!(gaps.len(), 1);
        assert_close!(gaps[0], 2.0, 1e-6);
    }

    #[test]
    fn an_almost_cusp_takes_few_parts() {
        let points = [
            (362.488_373_994_013_35, 46.116_007_043_194_01),
            (260.852_445_027_530_9, 95.178_149_022_451_58),
            (670.523_961_310_235_1, 992.865_256_185_005_6),
            (490.761_943_681_802, 585.079_831_876_35),
        ];
        let bezier = Bezier::new(points.map(|(x, y)| Point2::new(x, y)));
        let curve = Curve2::from(bezier);
        let distance = -27.933_763_772_922_344;
        let parts = curve.offset_parts(distance, 1e-3);
        assert!(parts.len() < 200, "{} parts", parts.len());
        // Almost everything is covered, and what is missing is too short to matter.
        let gaps = parts.windows(2).map(|pair| [pair[0].to, pair[1].from]);
        for [from, to] in gaps.filter(|[from, to]| from < to) {
            let missing = SmoothPart::of_bezier(&bezier, from, to).longest();
            assert!(missing < 1e-4, "{missing}");
        }
    }

    #[test]
    fn coincident_control_points_still_have_a_direction() {
        let p = Point2::new;
        let start = Bezier::new([p(0.0, 0.0), p(0.0, 0.0), p(5.0, 5.0), p(10.0, 0.0)]);
        let offset = Curve2::from(start).offset(1.0, 1e-3).curves;
        let diagonal = Vec2::new(-1.0, 1.0).normalized().unwrap();
        assert_close!(offset[0].start(), Point2::ORIGIN + diagonal, 1e-9);
    }

    proptest! {
        #[test]
        fn each_point_is_moved_along_its_normal(
            curve in curve2(), distance in -50.0..50.0, u in 0.0..1.0,
        ) {
            for part in curve.offset_parts(distance, 1e-3) {
                let Some(offset) = part.curve else { continue };
                let t = part.from + (part.to - part.from) * u;
                let Some(tangent) = curve.derivative(t).normalized() else { continue };
                let expected = curve.point(t) + tangent.perpendicular() * distance;
                prop_assert!(part.error <= 1e-3);
                assert_close!(offset.point(u), expected, part.error + 1e-9);
            }
        }

        #[test]
        fn parts_cover_the_curve(curve in curve2(), distance in -50.0..50.0) {
            let parts = curve.offset_parts(distance, 1e-2);
            let ends = parts.iter().flat_map(|part| [part.from, part.to]);
            let ends: Vec<f64> = [0.0].into_iter().chain(ends).chain([1.0]).collect();
            // What is missing between them is too short to matter.
            let gaps = ends.as_chunks::<2>().0.iter();
            let gaps = gaps.filter_map(|[from, to]| curve.trim(*from, *to));
            let missing: f64 = gaps.map(|gap| gap.length(1e-6)).sum();
            assert_close!(missing, 0.0, 1e-4);
        }
    }
}

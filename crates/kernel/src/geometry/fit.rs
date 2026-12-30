//! Arcs in place of the straight sides of a mesh.

use std::f64::consts::PI;
use std::ops::ControlFlow;

use crate::geometry::{Arc2, Curve, Curve2, Line, Path2};
use crate::primitives::{Point2, Vec2};

/// Fewer sides say nothing about a curve: any two of them have a circle.
const MIN_SIDES: usize = 3;

/// Largest turn between two sides of the same arc, as its cosine: 60°. A sharper one is a
/// corner, however small it is.
pub(super) const CORNER: f64 = 0.5;

/// Largest angle of an arc.
const MAX_SWEEP: f64 = 1.25 * PI;

/// Smallest height of an arc over the line between its ends, as a share of the tolerance. Below
/// it, the sides are straight, and what bends them is rounding. The centre would be so far away
/// that the ends of the arc could not be exact.
pub(super) const FLATTEST: f64 = 1e-3;

/// A path after replacing some of its lines, and how far it is from the original one.
#[derive(Debug, Clone, PartialEq)]
pub struct FittedPath {
    /// The path.
    pub path: Path2,
    /// Bound of the Hausdorff distance between both paths, in mm.
    pub error: f64,
}

impl Path2 {
    /// Replaces chains of straight sides by arcs, where both are at most `tolerance` mm apart.
    ///
    /// The models of a mesh have flat faces, so their sections are polygons although the part
    /// was round. Each arc starts and ends at joints of the path, so it stays connected. It
    /// takes the place of at least three sides that turn in the same direction, without
    /// corners. Starting from each joint, the longest possible arc is taken. That may give one
    /// arc more than the optimum of Maier, which needs much more time.
    ///
    /// The distance is not sampled. All points of an arc are at the same distance from its
    /// centre, and the sides go around that centre in the same direction, so each ray from the
    /// centre meets both. The Hausdorff distance is then at most the largest difference between
    /// the radius and the distance from the centre to a point of a side, which is at one of its
    /// ends or at the foot of the perpendicular.
    ///
    /// # References
    ///
    /// - G. Maier (2014), *Optimal arc spline approximation*,
    ///   [doi:10.1016/j.cagd.2014.02.011](https://doi.org/10.1016/j.cagd.2014.02.011)
    /// - [Hausdorff distance](https://en.wikipedia.org/wiki/Hausdorff_distance)
    pub fn with_arcs(&self, tolerance: f64) -> FittedPath {
        let mut curves = self.curves().to_vec();
        let mut error = 0.0_f64;
        if self.start() == self.end() {
            // An arc must be able to go through the start, unless there is a corner.
            let first = sharpest_joint(&curves);
            curves.rotate_left(first);
        }
        let mut result = Vec::with_capacity(curves.len());
        let mut rest = &curves[..];
        // Otherwise the last sides of a circle would be too few for an arc.
        if self.start() == self.end()
            && let Some(halves) = two_arcs(&curves, tolerance)
        {
            for (arc, distance) in halves {
                result.push(arc.into());
                error = error.max(distance);
            }
            rest = &[];
        }
        // Where the straight sides after the first one end, counted from the end of all curves. Looking for it at each
        // side would take quadratic time.
        let mut after = rest.len();
        while let Some(first) = rest.first() {
            if after >= rest.len() {
                let is_line = |curve: &&Curve2| matches!(curve, Curve2::Line(_));
                after = rest.len() - rest.iter().take_while(is_line).count();
            }
            let sides = rest.len() - after;
            if let Some((arc, count, distance)) = longest_arc(&rest[..sides], tolerance) {
                if is_flat(&arc, &rest[..count], tolerance) {
                    result.extend_from_slice(&rest[..count]);
                    rest = &rest[count..];
                    continue;
                }
                result.push(arc.into());
                error = error.max(distance);
                rest = &rest[count..];
            } else {
                result.push(first.clone());
                rest = &rest[1..];
            }
        }
        if result.len() == curves.len() {
            return FittedPath {
                path: self.clone(),
                error: 0.0,
            };
        }
        let path = Path2::new(result, f64::INFINITY).expect("a path is not empty");
        FittedPath { path, error }
    }
}

/// Whether the arc for some sides is as good as straight.
///
/// With the radius `r` and the distance `l` between the ends, the height is
/// `q / (r + √(r² - q))` with `q = l² / 4`, which does not suffer from cancellation.
///
/// # References
///
/// - [Sagitta](https://en.wikipedia.org/wiki/Sagitta_(geometry))
fn is_flat(arc: &Arc2, sides: &[Curve2], tolerance: f64) -> bool {
    let ends = sides.first().zip(sides.last());
    let quarter = ends.map_or(0.0, |(first, last)| {
        (last.end() - first.start()).norm_squared() / 4.0
    });
    let radius = arc.radius();
    let height = quarter / (radius + (radius * radius - quarter).max(0.0).sqrt());
    height < FLATTEST * tolerance
}

/// The index of the curve that starts at the joint with the largest turn.
pub(super) fn sharpest_joint(curves: &[Curve2]) -> usize {
    let count = curves.len();
    let cosine = |index: usize| {
        let into = curves[(index + count - 1) % count].derivative(1.0);
        let out = curves[index].derivative(0.0);
        let directions = into.normalized().zip(out.normalized());
        directions.map_or(-1.0, |(into, out)| into.dot(out))
    };
    let all = (0..count).map(|index| (index, cosine(index)));
    let sharpest = all.min_by(|a, b| a.1.total_cmp(&b.1));
    sharpest.map_or(0, |(index, _)| index)
}

/// Two arcs for a whole loop, if it is almost a circle.
fn two_arcs(curves: &[Curve2], tolerance: f64) -> Option<[(Arc2, f64); 2]> {
    let is_polygon = curves.iter().all(|curve| matches!(curve, Curve2::Line(_)));
    let (first, second) = curves.split_at(curves.len() / 2);
    if !is_polygon || first.len() < MIN_SIDES {
        return None;
    }
    Some([arc_for(first, tolerance)?, arc_for(second, tolerance)?])
}

/// The arc for as many sides as possible from the first one, how many they are, and its
/// distance to them.
///
/// The number is doubled until it does not work, and then searched by bisection. So the time
/// is proportional to `n log n`.
///
/// # References
///
/// - [Exponential search](https://en.wikipedia.org/wiki/Exponential_search)
fn longest_arc(sides: &[Curve2], tolerance: f64) -> Option<(Arc2, usize, f64)> {
    if sides.len() < MIN_SIDES {
        return None;
    }
    let fit = |count: usize| {
        let (arc, error) = arc_for(&sides[..count], tolerance)?;
        Some((arc, count, error))
    };
    let mut best = fit(MIN_SIDES)?;
    let mut too_many = loop {
        let count = (2 * best.1).min(sides.len());
        match fit(count) {
            Some(found) if count == sides.len() => return Some(found),
            Some(found) => best = found,
            None => break count,
        }
    };
    while too_many - best.1 > 1 {
        let count = usize::midpoint(best.1, too_many);
        match fit(count) {
            Some(found) => best = found,
            None => too_many = count,
        }
    }
    Some(best)
}

/// The arc between the ends of a chain of sides that is nearest to its joints, with a bound
/// of its distance to the sides, if that is at most the tolerance.
///
/// The centre is on the perpendicular bisector of the ends, at a distance `u` from their
/// middle `m`. A joint `p` is on the circle if `|p - m|² - l² / 4 = 2 u n · (p - m)`, with the
/// distance `l` between the ends and the unit vector `n` of the bisector. That is linear in
/// `u`, which follows by least squares.
///
/// # References
///
/// - [Linear least squares](https://en.wikipedia.org/wiki/Linear_least_squares)
fn arc_for(sides: &[Curve2], tolerance: f64) -> Option<(Arc2, f64)> {
    let start = sides.first()?.start();
    let end = sides.last()?.end();
    let middle = start.midpoint(end);
    let normal = (end - start).normalized()?.perpendicular();
    let quarter = (end - start).norm_squared() / 4.0;
    let (mut products, mut squares) = (0.0, 0.0);
    for side in &sides[1..] {
        let to_joint = side.start() - middle;
        let slope = 2.0 * normal.dot(to_joint);
        products += slope * (to_joint.norm_squared() - quarter);
        squares += slope * slope;
    }
    let center = middle + normal * (products / squares);
    let radius = center.distance(start);
    if !(radius.is_finite() && radius > 0.0) {
        return None;
    }

    let from_center = |point: Point2| point - center;
    let direction = from_center(start)
        .cross(from_center(sides[0].end()))
        .signum();
    let mut error = 0.0_f64;
    let mut before: Option<Vec2> = None;
    let checked = sides.iter().try_for_each(|side| {
        let line = Line::new(side.start(), side.end());
        let along = line.end - line.start;
        let nearest = line.closest(center, tolerance).point;
        let farthest = from_center(line.start)
            .norm()
            .max(from_center(line.end).norm());
        error = error.max(farthest - radius);
        error = error.max(radius - center.distance(nearest));
        let turns = from_center(line.start).cross(from_center(line.end)) * direction > 0.0;
        let is_smooth = before.is_none_or(|before| {
            let is_same_turn = before.cross(along) * direction >= 0.0;
            is_same_turn && before.dot(along) >= CORNER * before.norm() * along.norm()
        });
        before = Some(along);
        if turns && is_smooth && error <= tolerance {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    });
    if checked.is_break() {
        return None;
    }
    let angle = from_center(start).angle();
    let turns = sides.iter().map(|side| {
        let (start, end) = (from_center(side.start()), from_center(side.end()));
        start.angle_to(end)
    });
    let sweep: f64 = turns.sum();
    // Much more than half a turn brings the ends together, and the bisector is not defined.
    if sweep.abs() > MAX_SWEEP {
        return None;
    }
    Some((Arc2::new(center, radius, angle, sweep)?, error))
}

#[cfg(test)]
pub(super) mod testing {
    use super::*;

    /// A closed path with straight sides.
    pub fn polygon(points: &[Point2]) -> Path2 {
        let next = points.iter().cycle().skip(1);
        let sides = points.iter().zip(next).map(|(a, b)| Line::new(*a, *b));
        Path2::new(sides.map(Curve2::from).collect(), 0.0).unwrap()
    }

    /// The largest distance from points of one path to the other one.
    pub fn one_way(from: &Path2, to: &Path2) -> f64 {
        let samples = from.curves().iter().flat_map(|curve| {
            (0..=20)
                .map(|i| curve.point(f64::from(i) / 20.0))
                .collect::<Vec<_>>()
        });
        let distance = |point: Point2| {
            let all = to
                .curves()
                .iter()
                .map(|curve| curve.closest(point, 1e-9).point);
            all.map(|found| found.distance(point))
                .fold(f64::INFINITY, f64::min)
        };
        samples.map(distance).fold(0.0, f64::max)
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, TAU};

    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::testing::{one_way, polygon};
    use super::*;
    use crate::testing::*;

    /// Points on a circle around the origin, from an angle to another one.
    fn round(radius: f64, from: f64, to: f64, sides: u32) -> Vec<Point2> {
        let angle = |i| from + (to - from) * f64::from(i) / f64::from(sides);
        let point = |i| Point2::new(radius * libm::cos(angle(i)), radius * libm::sin(angle(i)));
        (0..sides).map(point).collect()
    }

    fn arcs(path: &Path2) -> Vec<Arc2> {
        let arcs = path.curves().iter().filter_map(|curve| match curve {
            Curve2::Arc(arc) => Some(*arc),
            _ => None,
        });
        arcs.collect()
    }

    #[test]
    fn a_circle_is_found_again() {
        let sides = polygon(&round(20.0, 0.0, TAU, 64));
        let fitted = sides.with_arcs(0.03);
        assert!(fitted.path.curves().len() <= 3, "{:?}", fitted.path);
        for arc in arcs(&fitted.path) {
            assert_close!(arc.radius(), 20.0, 1e-9);
            assert_close!(arc.center(), Point2::ORIGIN, 1e-9);
        }
        // The sagitta of a side: r (1 - cos(π / n)).
        assert_close!(fitted.error, 20.0 * (1.0 - libm::cos(PI / 64.0)), 1e-9);
        assert_close!(fitted.path.area_integral(1e-9), 400.0 * PI, 1e-6);
        assert_eq!(sides.with_arcs(0.02).path.curves().len(), 64);
    }

    #[test]
    fn corners_and_straight_sides_stay() {
        // A slot with straight sides of 30 mm, and a square with small round corners.
        let mut slot = round(5.0, -FRAC_PI_2, FRAC_PI_2, 30);
        let other = round(5.0, FRAC_PI_2, 3.0 * FRAC_PI_2, 30);
        slot.push(Point2::new(0.0, 5.0));
        slot.extend(other.iter().map(|p| Point2::new(p.x - 30.0, p.y)));
        slot.push(Point2::new(-30.0, -5.0));
        let fitted = polygon(&slot).with_arcs(0.01).path;
        let straight = fitted
            .curves()
            .iter()
            .filter(|curve| matches!(curve, Curve2::Line(_)) && curve.length(1e-9) > 29.0);
        assert_eq!(straight.count(), 2);
        assert!((2..=4).contains(&arcs(&fitted).len()), "{fitted:?}");
        assert!(fitted.curves().len() <= 6, "{fitted:?}");

        for sides in [3, 4, 5] {
            // Tiny, so that even a circle would be near enough.
            let shape = polygon(&round(0.01, 0.0, TAU, sides));
            assert_eq!(shape.with_arcs(0.02).error, 0.0, "{sides}");
        }
    }

    #[test]
    fn a_wave_changes_its_direction() {
        let points: Vec<_> = (0..=400)
            .map(|i| {
                let x = f64::from(i) * 0.1;
                Point2::new(x, 3.0 * libm::sin(x / 3.0))
            })
            .collect();
        let sides = points
            .windows(2)
            .map(|pair| Line::new(pair[0], pair[1]).into());
        let wave = Path2::new(sides.collect(), 0.0).unwrap();
        let fitted = wave.with_arcs(0.01);
        assert!(
            fitted.path.curves().len() < 60,
            "{}",
            fitted.path.curves().len()
        );
        assert_close!(fitted.path.start(), wave.start(), 1e-9);
        assert_close!(fitted.path.end(), wave.end(), 1e-9);
        for pair in fitted.path.curves().windows(2) {
            assert_close!(pair[0].end(), pair[1].start(), 1e-9);
        }
    }

    proptest! {
        /// Rounding must not make an arc of a straight side that has joints: its centre would be
        /// so far away that its ends could not be exact.
        #[test]
        fn a_straight_side_with_joints_stays_straight(
            direction in 0.0..TAU,
            steps in proptest::collection::vec(0.5..20.0_f64, 3..12),
        ) {
            let along = Vec2::new(libm::cos(direction), libm::sin(direction));
            let mut points = vec![Point2::new(103.7, 96.2)];
            for step in steps {
                points.push(points[points.len() - 1] + along * step);
            }
            let sides = points.windows(2).map(|pair| Line::new(pair[0], pair[1]).into());
            let side = Path2::new(sides.collect(), 0.0).unwrap();
            prop_assert_eq!(side.with_arcs(0.025).path, side);
        }

        /// The bound holds in both directions, for sides that are not on a circle.
        #[test]
        fn the_distance_is_bounded(
            radii in proptest::collection::vec(9.98..10.02_f64, 40..90),
            squeeze in 0.7..1.0_f64,
        ) {
            let count = radii.len() as f64;
            let points = radii.iter().enumerate().map(|(i, radius)| {
                let angle = TAU * i as f64 / count;
                Point2::new(radius * libm::cos(angle), squeeze * radius * libm::sin(angle))
            });
            let sides = polygon(&points.collect::<Vec<_>>());
            for tolerance in [0.01, 0.05, 0.2] {
                let fitted = sides.with_arcs(tolerance);
                prop_assert!(fitted.error <= tolerance);
                let found = one_way(&sides, &fitted.path).max(one_way(&fitted.path, &sides));
                prop_assert!(found <= fitted.error + 1e-9, "{} {}", found, fitted.error);
                prop_assert!(fitted.path.is_closed(1e-9));
            }
        }
    }
}

//! Bézier curves in place of chains of short sides and arcs.

use std::f64::consts::FRAC_PI_4;

use super::fit::{CORNER, FLATTEST, sharpest_joint};
use crate::geometry::{Bezier, Curve, Curve2, FittedPath, Line, Path2};
use crate::primitives::{Point2, Vec2};

/// Arcs with a larger angle stay, because they are exact.
const MAX_SWEEP: f64 = FRAC_PI_4;

/// Fewer sides say nothing about a curve.
const MIN_SIDES: usize = 3;

/// A side that is this many times longer than its neighbour is a straight part of the outline,
/// and not a chord of a curve.
const LONG: f64 = 4.0;

/// Accuracy of the chords with which curves are compared, as a share of the tolerance.
const CHORD: f64 = 0.1;

/// How much the speed along the parameter may vary. Some machines give each step of the parameter the
/// same time and material. This also excludes cusps.
const MAX_SPEED_RATIO: f64 = 1.09;

/// How often the parameters of the points are improved.
const MAX_STEPS: u32 = 4;

/// A first curve that is this many times the tolerance away will not become good enough.
const HOPELESS: f64 = 8.0;

/// The directions of a path at the joint of two curves.
#[derive(Debug, Clone, Copy)]
struct Joint {
    /// At the end of the curve before it.
    into: Vec2,
    /// At the start of the curve after it.
    out: Vec2,
    /// Whether a curve may go through it.
    is_smooth: bool,
}

/// Curves that one Bézier curve can replace.
struct Fitted {
    curve: Bezier<Point2>,
    count: usize,
    error: f64,
    /// Whether they are as good as straight.
    is_flat: bool,
}

impl Path2 {
    /// Replaces chains of lines and short arcs by cubic Bézier curves, where both are at most
    /// `tolerance` mm apart.
    ///
    /// It is meant for the output, after [`with_arcs`](Self::with_arcs): arcs of more than 45°
    /// stay, because they are exact, and so do corners, straight sides and all other curves. Each
    /// Bézier curve starts and ends at joints of the path, and takes the place of at least three
    /// lines, or of two curves if one is an arc. Starting from each joint, the longest possible one
    /// is taken.
    ///
    /// The speed along the parameter of each curve is almost even, see
    /// [`Bezier::speed_ratio`](crate::Bezier::speed_ratio).
    ///
    /// Neighbouring curves have the same direction at a joint without a corner, so a machine need
    /// not slow down there. The two remaining unknowns, the lengths of the handles, follow by least
    /// squares, as in the method of Schneider.
    ///
    /// The distance is not sampled. Both paths become chords with a known error, and
    /// [`FittedPath::error`] adds a bound of the Fréchet distance between the chords, which is
    /// never smaller than the Hausdorff distance.
    ///
    /// # References
    ///
    /// - P. J. Schneider (1990), *An algorithm for automatically fitting digitized curves*,
    ///   [doi:10.1016/B978-0-08-050753-8.50132-7](https://doi.org/10.1016/B978-0-08-050753-8.50132-7)
    /// - [Composite Bézier curve: smoothness](https://en.wikipedia.org/wiki/Composite_B%C3%A9zier_curve#Smooth_joining)
    pub fn with_beziers(&self, tolerance: f64) -> FittedPath {
        let unchanged = || FittedPath {
            path: self.clone(),
            error: 0.0,
        };
        let mut curves = self.curves().to_vec();
        // Written so that NaN is rejected too.
        let is_possible = tolerance > 0.0 && curves.len() > 1;
        if !is_possible {
            return unchanged();
        }
        let is_loop = self.is_closed(tolerance);
        if is_loop {
            // A curve must be able to go through the start, unless there is a corner.
            let first = sharpest_joint(&curves);
            curves.rotate_left(first);
        }
        let joints = joints(&curves, is_loop);
        let mut result = Vec::with_capacity(curves.len());
        let mut error = 0.0_f64;
        let mut first = 0;
        while first < curves.len() {
            match longest(&curves[first..], &joints[first..], tolerance) {
                Some(fitted) => {
                    let end = first + fitted.count;
                    if fitted.is_flat {
                        result.extend_from_slice(&curves[first..end]);
                    } else {
                        result.push(fitted.curve.into());
                        error = error.max(fitted.error);
                    }
                    first = end;
                }
                None => {
                    result.push(curves[first].clone());
                    first += 1;
                }
            }
        }
        if result.len() == curves.len() {
            return unchanged();
        }
        let path = Path2::new(result, f64::INFINITY).expect("a path is not empty");
        FittedPath { path, error }
    }
}

/// Whether a curve may be replaced.
fn is_short(curve: &Curve2) -> bool {
    match curve {
        Curve2::Line(_) => true,
        Curve2::Arc(arc) => arc.sweep().abs() <= MAX_SWEEP,
        Curve2::Bezier(_) | Curve2::Nurbs(_) => false,
    }
}

/// The directions at the start of each curve, and at the end of the last one.
fn joints(curves: &[Curve2], is_loop: bool) -> Vec<Joint> {
    let count = curves.len();
    let mut joints: Vec<_> = (0..=count)
        .map(|index| {
            let is_end = index == 0 || index == count;
            let before = (index > 0 || is_loop).then(|| &curves[(index + count - 1) % count]);
            let after = (!is_end || is_loop).then(|| &curves[index % count]);
            let smooth = before.zip(after).and_then(|(a, b)| direction(a, b));
            let out = |curve: &Curve2| curve.derivative(0.0).normalized();
            let into = |curve: &Curve2| curve.derivative(1.0).normalized();
            Joint {
                into: smooth.or(before.and_then(into)).unwrap_or(Vec2::ZERO),
                out: smooth.or(after.and_then(out)).unwrap_or(Vec2::ZERO),
                is_smooth: smooth.is_some(),
            }
        })
        .collect();
    // At a corner, a chord of a curve has a direction that is mirrored between its ends.
    for (index, curve) in curves.iter().enumerate() {
        let Curve2::Line(line) = curve else {
            continue;
        };
        let Some(along) = (line.end - line.start).normalized() else {
            continue;
        };
        let mirrored = |other: Vec2| along * (2.0 * along.dot(other)) - other;
        let (start, end) = (joints[index], joints[index + 1]);
        if !start.is_smooth && end.is_smooth {
            joints[index].out = mirrored(end.into);
        }
        if start.is_smooth && !end.is_smooth {
            joints[index + 1].into = mirrored(start.out);
        }
    }
    joints
}

/// The direction of a smooth path where two curves meet, or `None` at a corner.
///
/// Two chords of a circle, with the lengths `a` and `b` and the directions `u` and `v`, have a
/// tangent along `b u + a v` where they meet. What stays as it is, such as a long side or a long arc,
/// decides alone.
///
/// # References
///
/// - [Tangent–chord angle](https://en.wikipedia.org/wiki/Tangent_lines_to_circles)
fn direction(before: &Curve2, after: &Curve2) -> Option<Vec2> {
    let into = before.derivative(1.0).normalized()?;
    let out = after.derivative(0.0).normalized()?;
    if into.dot(out) < CORNER {
        return None;
    }
    let length = |curve: &Curve2| curve.start().distance(curve.end());
    let (a, b) = (length(before), length(after));
    let is_kept = |curve: &Curve2, own: f64, other: f64| {
        !is_short(curve) || (matches!(curve, Curve2::Line(_)) && own > LONG * other)
    };
    match (is_kept(before, a, b), is_kept(after, b, a)) {
        (true, false) => Some(into),
        (false, true) => Some(out),
        _ if matches!((before, after), (Curve2::Line(_), Curve2::Line(_))) => {
            (into * b + out * a).normalized()
        }
        _ => (into + out).normalized(),
    }
}

/// The curve for as many of the first curves as possible.
///
/// The number is doubled until it does not work, and then searched by bisection.
///
/// # References
///
/// - [Exponential search](https://en.wikipedia.org/wiki/Exponential_search)
fn longest(curves: &[Curve2], joints: &[Joint], tolerance: f64) -> Option<Fitted> {
    if !is_short(&curves[0]) {
        return None;
    }
    let more = curves[1..].iter().zip(&joints[1..]);
    let more = more.take_while(|(curve, joint)| joint.is_smooth && is_short(curve));
    let available = 1 + more.count();
    let is_arc = |curve: &Curve2| matches!(curve, Curve2::Arc(_));
    let least = if curves[..available.min(2)].iter().any(is_arc) {
        2
    } else {
        MIN_SIDES
    };
    if available < least {
        return None;
    }
    let fit = |count: usize| {
        let (start, end) = (joints[0].out, joints[count].into);
        fit(&curves[..count], [start, end], tolerance)
    };
    let mut best = fit(least)?;
    let mut too_many = loop {
        if best.count == available {
            return Some(best);
        }
        let count = (2 * best.count).min(available);
        match fit(count) {
            Some(found) => best = found,
            None => break count,
        }
    };
    while too_many - best.count > 1 {
        let count = usize::midpoint(best.count, too_many);
        match fit(count) {
            Some(found) => best = found,
            None => too_many = count,
        }
    }
    Some(best)
}

/// The Bézier curve with some directions at its ends that is nearest to a chain of curves, if it is
/// near enough.
///
/// The points of the chain first get parameters in proportion to its length. Then the curve and the
/// parameters are improved in turns, the latter with a step of Newton's method for the nearest point.
///
/// # References
///
/// - P. J. Schneider (1990), *An algorithm for automatically fitting digitized curves*,
///   [doi:10.1016/B978-0-08-050753-8.50132-7](https://doi.org/10.1016/B978-0-08-050753-8.50132-7)
/// - [Newton's method](https://en.wikipedia.org/wiki/Newton%27s_method)
fn fit(curves: &[Curve2], directions: [Vec2; 2], tolerance: f64) -> Option<Fitted> {
    let accuracy = CHORD * tolerance;
    let mut points: Vec<Point2> = Vec::new();
    let mut chord_error = 0.0;
    for curve in curves {
        if let Curve2::Line(line) = curve {
            points.extend([line.start, line.end]);
        } else {
            chord_error = accuracy;
            points.extend(curve.flatten(accuracy).iter().map(|sample| sample.point));
        }
    }
    points.dedup();
    let (start, end) = (*points.first()?, *points.last()?);
    let along = (end - start).normalized()?;
    let height = points.iter().map(|point| (*point - start).cross(along));
    let is_flat = height.map(f64::abs).fold(0.0, f64::max) <= FLATTEST * tolerance;

    let mut parameters = Vec::with_capacity(points.len());
    let mut length = 0.0;
    parameters.push(0.0);
    for pair in points.windows(2) {
        length += pair[0].distance(pair[1]);
        parameters.push(length);
    }
    for parameter in &mut parameters {
        *parameter /= length;
    }
    let done = |curve, error| Fitted {
        curve,
        count: curves.len(),
        error,
        is_flat,
    };
    if is_flat {
        return Some(done(Bezier::new([start, start, end, end]), 0.0));
    }
    for _ in 0..MAX_STEPS {
        let curve = nearest(&points, &parameters, directions, length);
        let chords = curve.flatten(accuracy);
        let chords: Vec<_> = chords.iter().map(|sample| sample.point).collect();
        let error = distance_bound(&points, &chords) + accuracy + chord_error;
        if error <= tolerance && curve.speed_ratio() <= MAX_SPEED_RATIO {
            return Some(done(curve, error));
        }
        if error > HOPELESS * tolerance {
            return None;
        }
        for (parameter, point) in parameters.iter_mut().zip(&points) {
            let t = *parameter;
            let (away, speed) = (curve.point(t) - *point, curve.derivative(t));
            let slope = speed.norm_squared() + away.dot(curve.second_derivative(t));
            if slope > 0.0 {
                *parameter = (t - away.dot(speed) / slope).clamp(0.0, 1.0);
            }
        }
    }
    None
}

/// The lengths of the handles `α` and `β` for which the curve with the control points `p`, `p + α u`,
/// `q - β v` and `q` is nearest to some points at given parameters. If the points do not decide them,
/// both are a third of the length.
///
/// # References
///
/// - [Linear least squares](https://en.wikipedia.org/wiki/Linear_least_squares)
/// - [Cramer's rule](https://en.wikipedia.org/wiki/Cramer%27s_rule)
fn nearest(
    points: &[Point2],
    parameters: &[f64],
    [u, v]: [Vec2; 2],
    length: f64,
) -> Bezier<Point2> {
    let (start, end) = (points[0], points[points.len() - 1]);
    let (mut uu, mut uv, mut vv, mut ur, mut vr) = (0.0, 0.0, 0.0, 0.0, 0.0);
    for (point, &t) in points.iter().zip(parameters) {
        let s = 1.0 - t;
        let (first, second) = (u * (3.0 * s * s * t), v * (-3.0 * s * t * t));
        let rest = *point - start.lerp(end, t * t * (3.0 - 2.0 * t));
        uu += first.norm_squared();
        uv += first.dot(second);
        vv += second.norm_squared();
        ur += first.dot(rest);
        vr += second.dot(rest);
    }
    let determinant = uu * vv - uv * uv;
    let handles = [
        (ur * vv - vr * uv) / determinant,
        (uu * vr - uv * ur) / determinant,
    ];
    let is_useful = |handle: &f64| *handle > 0.0 && *handle < length;
    let [first, second] = if handles.iter().all(is_useful) {
        handles
    } else {
        [length / 3.0; 2]
    };
    Bezier::new([start, start + u * first, end - v * second, end])
}

/// A bound of the Fréchet distance between two polylines, and so also of their Hausdorff distance.
///
/// Two points go along both at the same time, without going back. While each one is on one side, their
/// distance is a convex function, so it is largest at a corner of one of the polylines. Any such way
/// gives a bound; here, each corner meets a point of the other polyline that is near.
///
/// # References
///
/// - H. Alt, M. Godau (1995), *Computing the Fréchet distance between two polygonal curves*,
///   [doi:10.1142/S0218195995000064](https://doi.org/10.1142/S0218195995000064)
/// - [Fréchet distance](https://en.wikipedia.org/wiki/Fr%C3%A9chet_distance)
fn distance_bound(a: &[Point2], b: &[Point2]) -> f64 {
    // The parameter of the nearest point of a side, but not before another one.
    let nearest = |side: Line<Point2>, point: Point2, from: f64| {
        let along = side.end - side.start;
        let squared = along.norm_squared();
        let share = if squared > 0.0 {
            (point - side.start).dot(along) / squared
        } else {
            1.0
        };
        let share = share.clamp(from, 1.0);
        (share, side.start.lerp(side.end, share).distance(point))
    };
    let side = |index: usize| Line::new(b[index], b[index + 1]);
    let last = b.len() - 2;
    let mut error = a[0].distance(b[0]);
    let (mut index, mut share) = (0, 0.0);
    for (corner, pair) in a.windows(2).enumerate() {
        let (mut next, mut found) = (index, nearest(side(index), pair[1], share));
        if corner + 2 == a.len() {
            (next, found) = (last, (1.0, pair[1].distance(b[last + 1])));
        } else {
            while next < last {
                let other = nearest(side(next + 1), pair[1], 0.0);
                if other.1 > found.1 {
                    break;
                }
                (next, found) = (next + 1, other);
            }
        }
        error = error.max(found.1);
        // The corners of the other polyline that were passed.
        let own = Line::new(pair[0], pair[1]);
        let mut from = 0.0;
        for passed in &b[index + 1..=next] {
            let (at, distance) = nearest(own, *passed, from);
            from = at;
            error = error.max(distance);
        }
        (index, share) = (next, found.0);
    }
    error
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{PI, TAU};

    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::super::fit::testing::{one_way, polygon};
    use super::*;
    use crate::testing::*;

    fn open(points: &[Point2]) -> Path2 {
        let sides = points.windows(2).map(|pair| Line::new(pair[0], pair[1]));
        Path2::new(sides.map(Curve2::from).collect(), 0.0).unwrap()
    }

    fn wave() -> Path2 {
        let points = (0..=400).map(|i| {
            let x = f64::from(i) * 0.1;
            Point2::new(x, 3.0 * libm::sin(x / 3.0))
        });
        open(&points.collect::<Vec<_>>())
    }

    fn ellipse(width: f64, height: f64, sides: u32) -> Path2 {
        let points = (0..sides).map(|i| {
            let angle = TAU * f64::from(i) / f64::from(sides);
            Point2::new(width * libm::cos(angle), height * libm::sin(angle))
        });
        polygon(&points.collect::<Vec<_>>())
    }

    fn count(path: &Path2) -> usize {
        let curves = path.curves().iter();
        curves
            .filter(|curve| matches!(curve, Curve2::Bezier(_)))
            .count()
    }

    /// Largest angle between the directions at a joint of a Bézier curve, in radians.
    fn largest_turn(path: &Path2) -> f64 {
        let is_bezier = |curve: &Curve2| matches!(curve, Curve2::Bezier(_));
        let pairs = path.curves().windows(2);
        let turns = pairs.filter(|pair| pair.iter().any(is_bezier)).map(|pair| {
            let (into, out) = (pair[0].derivative(1.0), pair[1].derivative(0.0));
            into.angle_to(out).abs()
        });
        turns.fold(0.0, f64::max)
    }

    #[test]
    fn a_wave_becomes_a_few_smooth_curves() {
        let wave = wave();
        let fitted = wave.with_beziers(0.02);
        let curves = fitted.path.curves();
        assert_eq!(count(&fitted.path), curves.len());
        assert!(curves.len() <= 30, "{}", curves.len());
        assert!(largest_turn(&fitted.path) < 1e-6);
        assert!(fitted.error > 0.0 && fitted.error <= 0.02);
        assert_close!(fitted.path.start(), wave.start(), 1e-12);
        assert_close!(fitted.path.end(), wave.end(), 1e-12);
    }

    /// Arcs that no even curve can join stay.
    #[test]
    fn arcs_are_joined_where_possible() {
        let arcs = wave().with_arcs(0.01).path;
        let fitted = arcs.with_beziers(0.02);
        assert!(count(&fitted.path) >= 1);
        assert!(fitted.path.curves().len() < arcs.curves().len());
        assert!(fitted.error <= 0.02);
    }

    #[test]
    fn a_loop_stays_closed_and_smooth() {
        let fitted = ellipse(20.0, 10.0, 120).with_beziers(0.02);
        assert!(count(&fitted.path) <= 16, "{}", count(&fitted.path));
        assert!(fitted.path.is_closed(1e-12));
        assert!(largest_turn(&fitted.path) < 1e-6);
        assert_close!(fitted.path.area_integral(1e-9), 200.0 * PI, 2.0);
    }

    #[test]
    fn circles_corners_and_straight_sides_stay() {
        let circle = ellipse(20.0, 20.0, 64).with_arcs(0.03).path;
        let corners = [(0.0, 0.0), (9.0, 0.0), (9.0, 1.0), (5.0, 1.0), (0.0, 7.0)];
        let corners = polygon(&corners.map(|(x, y)| Point2::new(x, y)));
        let straight = open(&[0.0, 1.0, 3.0, 4.0, 9.0].map(|x| Point2::new(x, 2.0 * x)));
        for path in [circle, corners, straight] {
            let fitted = path.with_beziers(0.02);
            assert_eq!(fitted.path, path);
            assert_eq!(fitted.error, 0.0);
        }
        let wave = wave();
        assert_eq!(wave.with_beziers(0.0).path, wave);
        assert_eq!(wave.with_beziers(f64::NAN).path, wave);
    }

    #[test]
    fn the_distance_of_polylines_is_found() {
        let points = |points: &[(f64, f64)]| -> Vec<Point2> {
            points.iter().map(|&(x, y)| Point2::new(x, y)).collect()
        };
        let straight = points(&[(0.0, 0.0), (10.0, 0.0)]);
        let bent = points(&[(0.0, 0.0), (4.0, 1.0), (6.0, -2.0), (10.0, 0.0)]);
        assert_close!(distance_bound(&straight, &bent), 2.0, 1e-12);
        assert_close!(distance_bound(&bent, &straight), 2.0, 1e-12);
        // It goes back, which the Hausdorff distance from the line does not notice.
        let back = points(&[(0.0, 0.0), (8.0, 0.0), (2.0, 0.0), (10.0, 0.0)]);
        assert!(distance_bound(&back, &straight) >= 3.0);
        assert!(distance_bound(&straight, &back) >= 3.0);
    }

    proptest! {
        /// The bound holds in both directions, also for shapes that are not smooth.
        #[test]
        fn the_distance_is_bounded(
            radii in proptest::collection::vec(9.98..10.02_f64, 40..90),
            squeeze in 0.3..1.0_f64,
            with_arcs in any::<bool>(),
        ) {
            let count = radii.len() as f64;
            let points = radii.iter().enumerate().map(|(i, radius)| {
                let angle = TAU * i as f64 / count;
                Point2::new(radius * libm::cos(angle), squeeze * radius * libm::sin(angle))
            });
            let mut path = polygon(&points.collect::<Vec<_>>());
            if with_arcs {
                path = path.with_arcs(0.03).path;
            }
            for tolerance in [0.01, 0.05, 0.2] {
                let fitted = path.with_beziers(tolerance);
                prop_assert!(fitted.error <= tolerance);
                let found = one_way(&path, &fitted.path).max(one_way(&fitted.path, &path));
                prop_assert!(found <= fitted.error + 1e-9, "{} {}", found, fitted.error);
                prop_assert!(fitted.path.is_closed(1e-9));
            }
        }
    }
}

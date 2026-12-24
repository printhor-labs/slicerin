//! From curves to the few shapes that a machine accepts.

use std::f64::consts::PI;

use slicerin_kernel::{Arc3, Bezier, Curve, Curve3, Point2, Point3};

/// Arcs of a larger radius become lines, in mm. They are almost straight, and controllers
/// that calculate with 32 bits lose precision so far from the centre.
const MAX_RADIUS: f64 = 1000.0;

/// How far an arc may be from a horizontal plane, in mm, apart from its rise.
const MAX_TILT: f64 = 1e-6;

/// How much the speed along the parameter of a spline may vary. A controller gives each step of
/// the parameter the same filament, so this is also how much the flow varies.
const MAX_SPEED_RATIO: f64 = 1.1;

/// How often a spline may be halved until its speed is even. What is still uneven then, such as
/// a cusp, becomes lines.
const MAX_HALVINGS: u32 = 6;

/// The movements that a controller understands besides lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Shapes {
    /// Horizontal arcs, which may rise.
    pub arcs: bool,
    /// Horizontal cubic Bézier curves.
    pub splines: bool,
}

/// The way to the end of a movement.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Shape {
    /// Straight.
    Line,
    /// At most half a turn.
    Arc {
        /// What it turns around.
        center: Point2,
        /// Seen from above.
        is_clockwise: bool,
    },
    /// A cubic Bézier curve with these inner control points.
    Spline([Point2; 2]),
}

/// A movement from the current position.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lowered {
    /// Where it ends.
    pub to: Point3,
    /// The fraction of the curve's length that is complete at the end.
    pub share: f64,
    /// How it gets there.
    pub shape: Shape,
}

/// Lines, and other shapes if they are allowed, that are at most `tolerance` mm from a curve.
///
/// Horizontal arcs, which may also rise, are exact. They are divided into at most half
/// turns. If a complete turn was rounded to a position just before its start, a machine
/// would hardly move; just after the start, a tiny arc would become a complete turn.
/// Arcs that are as good as a line become one for the same reason.
///
/// Horizontal splines are exact too. They are divided until the parameter advances almost
/// evenly along each of them.
///
/// # References
///
/// - [G-code](https://en.wikipedia.org/wiki/G-code)
/// - [Marlin: G2, G3](https://marlinfw.org/docs/gcode/G002-G003.html)
/// - [Marlin: G5](https://marlinfw.org/docs/gcode/G005.html)
pub fn lower(curve: &Curve3, shapes: Shapes, tolerance: f64) -> Vec<Lowered> {
    let samples = curve.flatten(tolerance);
    if let Curve3::Arc(arc) = curve
        && shapes.arcs
        && samples.len() > 2
        && is_horizontal(arc)
        && arc.arc().radius() <= MAX_RADIUS
    {
        return half_turns(arc);
    }
    if let Curve3::Bezier(spline) = curve
        && shapes.splines
        && samples.len() > 2
        && is_flat(spline)
    {
        return even_splines(spline, tolerance);
    }
    lines(
        &samples
            .iter()
            .map(|sample| sample.point)
            .collect::<Vec<_>>(),
    )
}

/// Lines between points.
fn lines(points: &[Point3]) -> Vec<Lowered> {
    // The length of the chords, scaled to that of the curve.
    let chords = points.windows(2);
    let chords: Vec<_> = chords.map(|p| p[0].distance(p[1])).collect();
    let total: f64 = chords.iter().sum();
    let mut complete = 0.0;
    let ends = points[1..].iter().zip(chords);
    let mut lines: Vec<_> = ends
        .map(|(point, chord)| {
            complete += chord;
            Lowered {
                to: *point,
                share: if total > 0.0 { complete / total } else { 1.0 },
                shape: Shape::Line,
            }
        })
        .collect();
    if let Some(last) = lines.last_mut() {
        last.share = 1.0;
    }
    lines
}

fn is_horizontal(arc: &Arc3) -> bool {
    let axis = arc.frame().z_axis();
    let size = arc.arc().radius() + arc.rise().abs();
    axis.x.abs().max(axis.y.abs()) * size <= MAX_TILT
}

fn is_flat(spline: &Bezier<Point3>) -> bool {
    let [first, rest @ ..] = spline.points;
    rest.iter()
        .all(|point| (point.z - first.z).abs() <= MAX_TILT)
}

/// Splines whose parameter advances almost evenly, and lines where that is not possible.
fn even_splines(spline: &Bezier<Point3>, tolerance: f64) -> Vec<Lowered> {
    let mut parts = Vec::new();
    halve(spline, MAX_HALVINGS, tolerance, &mut parts);
    let lengths: Vec<_> = parts
        .iter()
        .map(|(part, _)| part.length(tolerance))
        .collect();
    let total: f64 = lengths.iter().sum();
    let mut complete = 0.0;
    let mut moves = Vec::new();
    for ((part, is_even), length) in parts.iter().zip(lengths) {
        let share = |inside: f64| {
            let done = complete + length * inside;
            if total > 0.0 { done / total } else { 1.0 }
        };
        if *is_even {
            let [_, b, c, end] = part.points;
            moves.push(Lowered {
                to: end,
                share: share(1.0),
                shape: Shape::Spline([b, c].map(|point| Point2::new(point.x, point.y))),
            });
        } else {
            let points = part.flatten(tolerance);
            let points: Vec<_> = points.iter().map(|sample| sample.point).collect();
            moves.extend(lines(&points).into_iter().map(|line| Lowered {
                share: share(line.share),
                ..line
            }));
        }
        complete += length;
    }
    if let Some(last) = moves.last_mut() {
        last.share = 1.0;
    }
    moves
}

/// Divides a spline into even parts, and says which ones are. Parts that are as good as a
/// line do not count as even, so that they become one.
fn halve(
    spline: &Bezier<Point3>,
    times: u32,
    tolerance: f64,
    parts: &mut Vec<(Bezier<Point3>, bool)>,
) {
    let is_straight = spline.flatten(tolerance).len() <= 2;
    let is_even = !is_straight && is_even(spline);
    match (
        is_even || is_straight || times == 0,
        spline.trim(0.0, 0.5),
        spline.trim(0.5, 1.0),
    ) {
        (false, Some(first), Some(second)) => {
            halve(&first, times - 1, tolerance, parts);
            halve(&second, times - 1, tolerance, parts);
        }
        _ => parts.push((*spline, is_even)),
    }
}

/// Whether the speed along the parameter is almost constant.
///
/// The derivative is a Bézier curve too, so it stays in the convex hull of its control points.
/// None is longer than the longest of them, and none is shorter along a direction than the
/// shortest of them is along it.
///
/// # References
///
/// - [Bézier curve: derivative](https://en.wikipedia.org/wiki/B%C3%A9zier_curve#Cubic_B%C3%A9zier_curves)
fn is_even(spline: &Bezier<Point3>) -> bool {
    let [a, b, c, d] = spline.points;
    let sides = [b - a, c - b, d - c];
    let Some(direction) = (d - a).normalized() else {
        return false;
    };
    let longest = sides.iter().map(|side| side.norm()).fold(0.0, f64::max);
    let along = sides.iter().map(|side| side.dot(direction));
    let shortest = along.fold(f64::INFINITY, f64::min);
    longest <= MAX_SPEED_RATIO * shortest
}

fn half_turns(arc: &Arc3) -> Vec<Lowered> {
    let plane = arc.arc();
    let center = arc.frame().lift(plane.center());
    let is_clockwise = (plane.sweep() < 0.0) != (arc.frame().z_axis().z < 0.0);
    // Two halves of a turn, even if the sweep was rounded up.
    let count = (plane.sweep().abs() / PI - 1e-9).ceil().max(1.0) as u32;
    let end = |i: u32| {
        let share = f64::from(i) / f64::from(count);
        Lowered {
            to: arc.point(share),
            share,
            shape: Shape::Arc {
                center: Point2::new(center.x, center.y),
                is_clockwise,
            },
        }
    };
    (1..=count).map(end).collect()
}

#[cfg(test)]
mod tests {
    use slicerin_kernel::{Arc2, Frame, Rotation3};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const ALL: Shapes = Shapes {
        arcs: true,
        splines: true,
    };
    const ONLY_LINES: Shapes = Shapes {
        arcs: false,
        splines: false,
    };

    fn around_origin(is_clockwise: bool) -> Shape {
        Shape::Arc {
            center: Point2::ORIGIN,
            is_clockwise,
        }
    }

    fn helix(radius: f64, rotation: Rotation3) -> Curve3 {
        let circle = Arc2::circle(Point2::ORIGIN, radius).unwrap();
        let frame = Frame {
            origin: Point3::ORIGIN,
            rotation,
        };
        Arc3::new(circle, frame, 0.2).unwrap().into()
    }

    #[test]
    fn a_turn_becomes_two_arcs() {
        let moves = lower(&helix(5.0, Rotation3::IDENTITY), ALL, 0.01);
        assert_eq!(moves.len(), 2);
        assert_eq!(moves[0].shape, around_origin(false));
        assert!((moves[0].to.z - 0.1).abs() < 1e-12);
        // Seen from the other side, it turns the other way.
        let moves = lower(&helix(5.0, Rotation3::HALF_TURN_X), ALL, 0.01);
        assert_eq!(moves[0].shape, around_origin(true));
    }

    #[test]
    fn other_arcs_become_lines() {
        let tilted = Rotation3::from_axis_angle(slicerin_kernel::Vec3::X, 0.1).unwrap();
        for (curve, shapes) in [
            (helix(5.0, tilted), ALL),
            (helix(5000.0, Rotation3::IDENTITY), ALL),
            (helix(5.0, Rotation3::IDENTITY), ONLY_LINES),
        ] {
            let moves = lower(&curve, shapes, 0.01);
            assert!(moves.len() > 10);
            assert!(moves.iter().all(|m| m.shape == Shape::Line));
        }
    }

    #[test]
    fn the_filament_is_even_along_a_spline() {
        let point = |x, y| Point3::new(x, y, 0.2);
        // It gets faster.
        let points = [(0.0, 0.0), (9.0, 14.0), (24.0, 18.0), (45.0, 0.0)];
        let spline = Bezier::new(points.map(|(x, y)| point(x, y)));
        let moves = lower(&spline.into(), ALL, 0.01);
        let mut splines = 0;
        let mut from = (point(0.0, 0.0), 0.0);
        for lowered in &moves {
            let Shape::Spline([b, c]) = lowered.shape else {
                // Straight, within the tolerance.
                from = (lowered.to, lowered.share);
                continue;
            };
            splines += 1;
            let inner = [b, c].map(|control| point(control.x, control.y));
            let part = Bezier::new([from.0, inner[0], inner[1], lowered.to]);
            let length = part.length(1e-6);
            let expected = spline.length(1e-6) * (lowered.share - from.1);
            assert!((length - expected).abs() < 0.03, "{length} {expected}");
            let half = part.trim(0.0, 0.5).unwrap().length(1e-6);
            assert!((half / length - 0.5).abs() < 0.02);
            from = (lowered.to, lowered.share);
        }
        assert!(splines > 2 && moves.len() < 20, "{moves:?}");
    }

    #[test]
    fn splines_with_a_cusp_or_a_slope_get_lines() {
        let spline = |points: [(f64, f64, f64); 4]| -> Curve3 {
            Bezier::new(points.map(|(x, y, z)| Point3::new(x, y, z))).into()
        };
        let cusp = [
            (0.0, 0.0, 0.2),
            (10.0, 10.0, 0.2),
            (0.0, 10.0, 0.2),
            (10.0, 0.0, 0.2),
        ];
        let moves = lower(&spline(cusp), ALL, 0.01);
        let is_line = |lowered: &&Lowered| lowered.shape == Shape::Line;
        let lines = moves.iter().filter(is_line).count();
        assert!(lines > 0);
        let rising = [
            (0.0, 0.0, 0.2),
            (0.0, 9.0, 0.2),
            (9.0, 9.0, 1.0),
            (9.0, 0.0, 1.0),
        ];
        let moves = lower(&spline(rising), ALL, 0.01);
        assert!(moves.iter().all(|m| m.shape == Shape::Line));
    }
}

//! Divides curves into parts whose course hardly changes.

use crate::geometry::{Curve, Curve3, Line, enclosure::Course};
use crate::numeric::Interval;

/// Largest difference between the components of two tangents in the same stretch.
/// Smaller values follow the curve more closely, but need more stretches.
const MAX_TURN: f64 = 0.25;

/// Lengths below this are left out, in mm. They are smaller than what an `f64` can
/// represent in the coordinates of a large machine.
const NEGLIGIBLE: f64 = 1e-12;

/// Relative error of lengths without a closed form.
const LENGTH_ERROR: f64 = 1e-9;

/// Part of a curve with bounds that hold for all of it.
#[derive(Debug, Clone, Copy)]
pub(super) struct Stretch {
    /// Position of the curve in the path.
    pub leg: usize,
    /// Length, in mm.
    pub length: f64,
    /// A lower bound of the length, as a fraction of it.
    pub shortest: f64,
    /// Largest component of the unit tangent on each axis.
    pub direction: [f64; 3],
    /// Largest component of the curvature on each axis, in 1/mm.
    pub curvature: [f64; 3],
    /// The unit tangents at the start and at the end.
    pub ends: [[Interval; 3]; 2],
    /// Whether it continues the previous one without a corner.
    pub is_smooth: bool,
}

/// The stretches of a curve, and how far they are from it.
///
/// A part where the bounds are not useful, such as a cusp, is halved until its chord is
/// at most `flat` mm away, and then replaced by it.
pub(super) fn divide(leg: usize, curve: &Curve3, flat: f64, stretches: &mut Vec<Stretch>) -> f64 {
    let mut knots = match curve {
        Curve3::Nurbs(nurbs) => nurbs.knots().to_vec(),
        _ => vec![0.0, 1.0],
    };
    knots.dedup();
    let mut pending: Vec<_> = knots.windows(2).map(|k| (k[0], k[1], false)).collect();
    pending.reverse();

    let mut deviation = 0.0_f64;
    while let Some((from, to, is_smooth)) = pending.pop() {
        let course = curve.enclose_course(from, to);
        if let Some(course) = course.filter(is_narrow) {
            let length = length_between(curve, from, to);
            stretches.extend(Stretch::new(
                leg,
                curve,
                [from, to],
                length,
                &course,
                is_smooth,
            ));
            continue;
        }
        let middle = f64::midpoint(from, to);
        let distance = curve.chord_deviation(from, to);
        if distance > flat && from < middle && middle < to {
            pending.extend([(middle, to, true), (from, middle, is_smooth)]);
            continue;
        }
        let chord = Line::new(curve.point(from), curve.point(to));
        let length = chord.length(NEGLIGIBLE);
        let chord = Curve3::from(chord);
        if let Some(course) = chord.enclose_course(0.0, 1.0) {
            deviation = deviation.max(distance);
            stretches.extend(Stretch::new(
                leg,
                &chord,
                [0.0, 1.0],
                length,
                &course,
                false,
            ));
            // The chord does not have the direction of the curve.
            if let Some(next) = pending.last_mut() {
                next.2 = false;
            }
        }
    }
    deviation
}

fn is_narrow(course: &Course) -> bool {
    course.direction.iter().all(|x| x.width() <= MAX_TURN)
        && course.curvature.iter().all(|x| x.magnitude().is_finite())
}

/// Lines and arcs have a constant speed, so no integral is needed.
fn length_between(curve: &Curve3, from: f64, to: f64) -> f64 {
    match curve {
        Curve3::Line(_) | Curve3::Arc(_) => curve.length(NEGLIGIBLE) * (to - from),
        Curve3::Bezier(_) | Curve3::Nurbs(_) => {
            let chord = curve.point(from).distance(curve.point(to));
            let tolerance = (chord * LENGTH_ERROR).max(NEGLIGIBLE);
            let part = curve.trim(from, to);
            part.map_or(0.0, |part| part.length(tolerance))
        }
    }
}

impl Stretch {
    /// `None` if it has no length.
    fn new(
        leg: usize,
        curve: &Curve3,
        [from, to]: [f64; 2],
        length: f64,
        course: &Course,
        is_smooth: bool,
    ) -> Option<Self> {
        if length <= NEGLIGIBLE {
            return None;
        }
        let chord = curve.point(from).distance(curve.point(to));
        Some(Self {
            leg,
            length,
            shortest: (chord / length).min(1.0),
            direction: course.direction.map(|x| x.magnitude().min(1.0)),
            curvature: course.curvature.map(Interval::magnitude),
            ends: course.ends,
            is_smooth,
        })
    }
}

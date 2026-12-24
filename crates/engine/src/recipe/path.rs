//! Paths in space.

use std::f64::consts::TAU;

use slicerin_kernel::{
    Arc2, Arc3, Bezier, Curve2, Curve3, Frame, Line, Point2, Point3, Vec2, Vec3,
};

use super::build::{FAR, MOST_POINTS, Made, Numbers};
use super::{Path, PathPiece};
use crate::error::RecipeError;

/// The curves of a path.
pub(super) fn curves(path: &Path, numbers: &Numbers) -> Made<Vec<Curve3>> {
    if path.pieces.len() > MOST_POINTS {
        return Err(RecipeError::TooLarge);
    }
    let point = |name, value| Ok::<_, RecipeError>(Point3::ORIGIN + numbers.vector(name, value)?);
    let mut place = point("start_mm", &path.start_mm)?;
    let mut curves = Vec::new();
    for piece in &path.pieces {
        let end = match piece {
            PathPiece::Line { to_mm } => {
                let end = point("to_mm", to_mm)?;
                curves.push(Line::new(place, end).into());
                end
            }
            PathPiece::Arc { through_mm, to_mm } => {
                let (through, end) = (point("through_mm", through_mm)?, point("to_mm", to_mm)?);
                curves.push(arc(place, through, end));
                end
            }
            PathPiece::Curve {
                from_control_mm,
                to_control_mm,
                to_mm,
            } => {
                let first = point("from_control_mm", from_control_mm)?;
                let second = point("to_control_mm", to_control_mm)?;
                let end = point("to_mm", to_mm)?;
                curves.push(Bezier::new([place, first, second, end]).into());
                end
            }
            PathPiece::Helix {
                center_mm,
                turns,
                pitch_mm,
            } => {
                let center = numbers.point("center_mm", center_mm)?;
                let turns = numbers.number("turns", turns, -1000.0, 1000.0)?;
                let pitch = numbers.number("pitch_mm", pitch_mm, -FAR, FAR)?;
                let start = Point2::new(place.x, place.y) - center;
                let mut end = place;
                // Each curve has at most one turn.
                for turn in 0..turns.abs().ceil() as usize {
                    let done = turn as f64;
                    let part = (turns.abs() - done).min(1.0);
                    let angle = start.angle() + (TAU * done).copysign(turns);
                    let sweep = (TAU * part).copysign(turns);
                    let height = place.z + pitch * done;
                    let frame = Frame {
                        origin: Point3::new(center.x, center.y, height),
                        ..Frame::WORLD
                    };
                    let arc = Arc2::new(Point2::ORIGIN, start.norm(), angle, sweep);
                    let arc = arc.and_then(|arc| Arc3::new(arc, frame, pitch * part));
                    let arc = arc.ok_or(RecipeError::NoDirection("center_mm"))?;
                    let (sin, cos) = libm::sincos(angle + sweep);
                    let around = Vec2::new(cos, sin) * start.norm();
                    let top = height + pitch * part;
                    end = Point3::new(center.x + around.x, center.y + around.y, top);
                    curves.push(arc.into());
                }
                end
            }
        };
        place = end;
    }
    Ok(curves)
}

/// The arc through three points, or a straight line if they are on one.
fn arc(start: Point3, through: Point3, end: Point3) -> Curve3 {
    let straight = || Line::new(start, end).into();
    let normal: Vec3 = (through - start).cross(end - through);
    let Some(frame) = Frame::from_normal(start, normal) else {
        return straight();
    };
    let flat = |point: Point3| {
        let local = frame.to_local(point);
        Point2::new(local.x, local.y)
    };
    let arc = Arc2::through(flat(start), flat(through), flat(end));
    let arc = arc.filter(|arc| arc.radius() < 100.0 * FAR);
    arc.map_or_else(straight, |arc| Curve2::from(arc).lifted(&frame))
}

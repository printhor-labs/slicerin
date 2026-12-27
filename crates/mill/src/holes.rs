//! Vertical holes for the drill.

use slicerin_kernel::{Cutter, CutterSurface, Point2, Point3, Solid, Surface, Tolerance, Vec3};
use slicerin_motion::Role;

use crate::settings::DrillSettings;
use crate::way::Way;

/// How much the diameter of a hole may differ from that of the drill, in mm.
const DIFFERENCE: f64 = 0.05;

/// The tip of a drill with the usual angle of 118° is this long, in diameters.
const TIP: f64 = 0.3;

/// A hole that the drill can make from above.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hole {
    pub center: Point2,
    /// Z of its lower end, or of the lower side of the part if it goes through.
    pub bottom: f64,
    pub is_through: bool,
}

/// The vertical round holes with the diameter of the drill that are open above.
///
/// They come from the exact surfaces of the part, so the holes of a mesh without them are milled. A hole only
/// goes through the lower side of the parts, `lowest`, if the drill has room to leave it there.
pub fn find(
    parts: &[(&Solid, Vec3)],
    surface: &CutterSurface,
    drill: &DrillSettings,
    lowest: f64,
    through: f64,
    tolerance: &Tolerance,
) -> Vec<Hole> {
    let end = lowest - self::lowest(drill, through);
    let radius = drill.diameter_mm / 2.0;
    // A little narrower, so that it does not touch the wall.
    let Some(probe) = Cutter::new(radius - DIFFERENCE, 0.0).filter(|_| drill.is_used) else {
        return Vec::new();
    };
    let mut holes: Vec<Hole> = Vec::new();
    for (solid, offset) in parts {
        for face in solid.faces(tolerance) {
            let Some(Surface::Cylinder { axis, radius: own }) = face.surface else {
                continue;
            };
            let direction = axis.direction();
            let is_vertical = direction.x.abs().max(direction.y.abs()) <= tolerance.chord;
            let size = face.bounds.size();
            // A part of a cylinder is a corner and not a hole.
            let is_whole =
                (size.x - 2.0 * own).abs() < DIFFERENCE && (size.y - 2.0 * own).abs() < DIFFERENCE;
            if face.is_convex
                || !is_vertical
                || !is_whole
                || (own - radius).abs() > DIFFERENCE / 2.0
            {
                continue;
            }
            let center = face.bounds.center() + *offset;
            let center = Point2::new(center.x, center.y);
            let below = surface.rest(probe, center);
            let foot = face.bounds.min().z + offset.z;
            let bottom = below.map_or(lowest, |below| below.max(lowest));
            // Something above it is in the way.
            if bottom > foot + tolerance.fit {
                continue;
            }
            let is_known = holes
                .iter()
                .any(|hole| hole.center.distance(center) < radius);
            if !is_known {
                holes.push(Hole {
                    center,
                    bottom,
                    is_through: below.is_none_or(|below| below <= end),
                });
            }
        }
    }
    holes
}

/// Drills holes, the nearest one first. The drill comes up again and again to clear the chips.
///
/// # References
///
/// - [Drilling: peck drilling](https://en.wikipedia.org/wiki/Drilling)
///
/// `top` is where the material begins.
pub fn drill(way: &mut Way, holes: &[Hole], settings: &DrillSettings, through: f64, top: f64) {
    let mut left = holes.to_vec();
    while !left.is_empty() {
        let from = way.place();
        let distances = left.iter().map(|hole| hole.center.distance(from));
        let nearest = distances.enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
        let hole = left.swap_remove(nearest.map_or(0, |(index, _)| index));
        let at = |z: f64| Point3::new(hole.center.x, hole.center.y, z);
        let bottom = if hole.is_through {
            hole.bottom - through - TIP * settings.diameter_mm
        } else {
            hole.bottom
        };
        let mut depth = top;
        while depth > bottom {
            way.arrive(hole.center, depth);
            depth = (depth - settings.peck_mm).max(bottom);
            way.cut_to(at(depth), way.feeds.plunge, Role::Drill);
        }
        way.up();
    }
}

/// How far below the parts the drill may go, in mm.
pub fn lowest(settings: &DrillSettings, through: f64) -> f64 {
    if settings.is_used {
        through + TIP * settings.diameter_mm
    } else {
        through
    }
}

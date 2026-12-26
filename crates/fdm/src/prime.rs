//! The lines that clean and fill the nozzle before the print.

use slicerin_kernel::{Line, Path2, Point2, Vec2};
use slicerin_motion::Role;

use crate::bead::Bead;
use crate::route::Task;
use crate::settings::{FdmSettings, PrimeLine};

/// Parallel lines without gaps along a side of the bed, as one path that goes to and fro. `None`
/// if the settings do not want them, or if the bed is too small.
///
/// # References
///
/// - [Boustrophedon](https://en.wikipedia.org/wiki/Boustrophedon)
pub fn task(settings: &FdmSettings, height: f64) -> Option<Task> {
    let (machine, process) = (&settings.machine, &settings.process);
    let (width, depth) = (machine.bed_width_mm, machine.bed_depth_mm);
    // A corner, the way along the side, its length, and the way to the middle.
    let (corner, along, side, inwards) = match process.prime_line {
        PrimeLine::Off => return None,
        PrimeLine::Front => (Point2::ORIGIN, Vec2::X, width, Vec2::Y),
        PrimeLine::Back => (Point2::new(0.0, depth), Vec2::X, width, -Vec2::Y),
        PrimeLine::Left => (Point2::ORIGIN, Vec2::Y, depth, Vec2::X),
        PrimeLine::Right => (Point2::new(width, 0.0), Vec2::Y, depth, -Vec2::X),
    };
    // A bead is never narrower than high.
    let bead = Bead {
        width: process.prime_line_width_mm.max(height),
        height,
    };
    let edge = process.prime_line_margin_mm + bead.width / 2.0;
    let length = process.prime_line_length_mm.min(side - 2.0 * edge);
    if length <= 0.0 {
        return None;
    }
    let mut corners = Vec::new();
    for pass in 0..process.prime_line_passes {
        let start = corner + along * edge + inwards * (edge + f64::from(pass) * bead.spacing());
        let ends = [start, start + along * length];
        let is_back = pass % 2 == 1;
        corners.extend(if is_back { [ends[1], ends[0]] } else { ends });
    }
    let lines = corners.windows(2).map(|pair| Line::new(pair[0], pair[1]));
    Some(Task {
        // The lines share their corners.
        path: Path2::new(lines.map(Into::into).collect(), 0.0).ok()?,
        bead,
        widths: Vec::new(),
        role: Role::PrimeLine,
        is_loop: false,
    })
}

//! The part of a head that does not tilt.

use serde::Serialize;
use slicerin_kernel::{Affine3, Cutter, HeightField, Point3, Vec3};

use crate::verify::{CONTACT, Problem};
use crate::{Event, Program, Step, Tool, Turn};

/// The part of a head above the pivot, which carries what tilts and always stands upright: a cylinder around the
/// vertical line through the pivot, open above.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Ram {
    /// Its radius, in mm.
    pub radius: f64,
    /// How far its lower end is above the pivot, in mm. Negative if it is below.
    pub height: f64,
}

/// Everything that a [`Ram`] may hit: the material before anything is cut, and what holds it.
///
/// A table below such a head only turns about Z. So the ram is also vertical seen from the work, and one height for each
/// line is enough to compare them. The lines are not closer than the size of the ram needs, but each one has the greatest
/// height around it, and the ram counts as wider by as much. So a contact is never missed.
#[derive(Debug, Clone)]
pub struct RamRoom {
    field: HeightField,
    shape: Cutter,
    height: f64,
}

impl RamRoom {
    /// `stock` is the material and what holds it, with all rotary axes at zero. `None` if the ram has no size.
    pub fn new(ram: Ram, stock: &HeightField) -> Option<Self> {
        let every = (ram.radius / 8.0 / stock.step()).floor().max(1.0) as usize;
        let field = stock.raised(every);
        let around = field.step() * std::f64::consts::FRAC_1_SQRT_2 + CONTACT;
        Some(Self {
            shape: Cutter::new(ram.radius + around, 0.0)?,
            field,
            height: ram.height,
        })
    }

    /// Where the ram goes deepest while the pivot moves from one place of the work to another one, and how deep. The
    /// pivot may leave the straight line by up to [`CONTACT`].
    pub fn deepest(&self, from: Point3, to: Point3) -> Option<(Point3, f64)> {
        let up = Vec3::Z * self.height;
        let bite = self
            .field
            .deepest(self.shape, from + up, to + up, CONTACT)?;
        Some((bite.place, bite.depth))
    }
}

/// Follows the pivot through a program, and reports where the ram goes deepest, if it hits something.
pub(crate) fn check(program: &Program, stock: &HeightField, problems: &mut Vec<Problem>) {
    let turns = program.steps.iter().filter_map(|step| match step {
        Step::Event(Event::Turn(turn)) => turn.tilt.and_then(|tilt| tilt.ram),
        _ => None,
    });
    let Some(room) = turns
        .into_iter()
        .next()
        .and_then(|ram| RamRoom::new(ram, stock))
    else {
        return;
    };
    let (mut stands, mut tool): (Turn, Option<Tool>) = (Turn::NONE, None);
    // From the coordinates of the curves to the work, and to the pivot above it.
    let mut back = Affine3::IDENTITY;
    let mut arm = Vec3::ZERO;
    let mut last: Option<Point3> = None;
    let mut worst: Option<(usize, Point3, f64)> = None;
    let mut first = None;
    for (step, action) in program.steps.iter().enumerate() {
        let mut way: Vec<Point3> = Vec::new();
        match action {
            Step::Travel(_) | Step::Work(_) => {
                let samples = action
                    .motion()
                    .map(|(curve, _)| slicerin_kernel::Curve::flatten(curve, 0.5 * CONTACT));
                let points = samples.iter().flatten().map(|sample| sample.point);
                for point in points {
                    way.push(back * point + arm);
                    last = Some(point);
                }
            }
            Step::Lean(lean) => {
                way = lean.pivots(0.5 * CONTACT);
                last = Some(lean.motion.position(1.0).tip);
            }
            Step::Event(Event::Tool(next)) => {
                tool = Some(*next);
                arm = stands.arm(tool.as_ref());
            }
            Step::Event(Event::Turn(turn)) => {
                if let Some(tip) = last {
                    let ways =
                        turn.movements_from(Some(&stands), tip, tool.as_ref(), 0.5 * CONTACT);
                    way = ways
                        .iter()
                        .flat_map(|way| way.pivots(0.5 * CONTACT))
                        .collect();
                }
                stands = **turn;
                back = turn.place().inverse().unwrap_or(Affine3::IDENTITY);
                arm = stands.arm(tool.as_ref());
            }
            Step::Event(_) => {}
        }
        for pair in way.windows(2) {
            if let Some((place, depth)) = room.deepest(pair[0], pair[1]) {
                first.get_or_insert(step);
                if worst.is_none_or(|(_, _, known)| depth > known) {
                    worst = Some((step, place, depth));
                }
            }
        }
    }
    if let Some((step, position, depth)) = worst {
        problems.push(Problem::Ram {
            step,
            first: first.unwrap_or(step),
            position,
            depth,
        });
    }
}

#[cfg(test)]
mod tests {
    use slicerin_kernel::{Bounds2, Point2};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn a_ram_only_hits_what_is_below_it() {
        let area = Bounds2::from_points([Point2::ORIGIN, Point2::new(40.0, 40.0)]).unwrap();
        let stock = HeightField::new(area, 0.3, 20.0).unwrap();
        let ram = Ram {
            radius: 30.0,
            height: 5.0,
        };
        let room = RamRoom::new(ram, &stock).unwrap();
        let at = |x: f64, z: f64| Point3::new(x, 20.0, z);
        // It is 30 mm wide on each side, and its lower end is 5 mm above the pivot.
        assert_eq!(room.deepest(at(-40.0, 0.0), at(-35.0, 0.0)), None);
        assert_eq!(room.deepest(at(20.0, 15.1), at(-35.0, 15.1)), None);
        let (_, depth) = room.deepest(at(-35.0, 0.0), at(-29.0, 0.0)).unwrap();
        assert!((depth - 15.0).abs() < 1e-5, "{depth}");
        // On its way over the block, and not only at the ends.
        let (_, depth) = room.deepest(at(-90.0, 10.0), at(130.0, 10.0)).unwrap();
        assert!((depth - 5.0).abs() < 1e-5, "{depth}");
    }
}

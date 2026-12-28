//! How the material that a machine turns differs from the parts at each place, to draw it.

use slicerin_kernel::{Bounds3, DistanceGrid, MaterialField, Point2, Point3, SeenFrom, Vec3};
use slicerin_motion::{CONTACT, Verified};

use crate::milled::blanks;
use crate::removal::step_of;
use crate::session::Plan;

/// The largest difference that has a colour of its own, in mm, unless the material has only few samples.
const FAR: f64 = 1.0;

/// How many numbers describe it, before the values.
const NUMBERS: usize = 9;

/// A value in a list is a distance, with this times the number of its [`Region`] added.
const REGION: f32 = 256.0;

/// Distances are rounded to this part of a millimetre, so that such a sum is exact.
const PARTS: f32 = 1024.0;

/// From here on, a number in a list tells how often the value before it is repeated.
const REPEATED: f32 = 1e6;

/// What there should be when a machine that turns the part is ready. All is in the coordinates of the preview, in
/// which the part stands still.
///
/// It has the samples of the material that is drawn. The [`Difference`](crate::Difference) of the report has more of
/// them, and this decides nothing.
#[derive(Debug, Clone, PartialEq)]
pub struct Wanted {
    /// How far each sample is from the parts.
    parts: DistanceGrid,
    /// Where each sample is.
    regions: Vec<Region>,
}

/// Where material is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Region {
    /// Somewhere where a cutter can come.
    #[default]
    Free,
    /// Around the parts, and no cutter touches it until the end. It also holds them.
    Outer,
    /// No cutter gets there from any side, and it is still there at the end.
    Hidden,
}

impl Region {
    const ALL: [Self; 3] = [Self::Free, Self::Outer, Self::Hidden];
}

impl Wanted {
    /// `None` if the parts are not known.
    pub(crate) fn new(verified: &Verified, plan: &Plan, stock: Bounds3) -> Option<Self> {
        let surface = plan.parts.as_ref()?;
        let corners = surface.triangles().iter().flatten().copied();
        let around = Bounds3::from_points(corners)?;
        let step = step_of(stock);
        // The surface of the material may be a little outside of it.
        let room = Vec3::new(step, step, step);
        let bounds =
            Bounds3::from_point(stock.min() - room).union(Bounds3::from_point(stock.max() + room));
        let limit = FAR.max(2.0 * allowed(step)) + 2.0 * step;
        let parts = DistanceGrid::new(surface, bounds, step, limit)?;

        let sides = blanks(plan);
        let seen = sides.iter().zip(verified.remains());
        let seen = seen.map(|(blank, field)| SeenFrom {
            field,
            place: blank.turn.place(),
        });
        let seen: Vec<SeenFrom> = seen.collect();
        let below;
        let end = match verified.material() {
            Some(material) => material,
            None => {
                below = MaterialField::below(stock, step, &seen)?;
                &below
            }
        };
        let is_beside = |place: Point3| {
            let (low, high) = (around.min() - place, place - around.max());
            let out = [low.x, low.y, low.z, high.x, high.y, high.z];
            // The sample that is nearest to a face of the parts may be outside of them.
            out.into_iter().any(|way| way > step)
        };
        // Whether something of the parts is above it from each side.
        let is_hidden = |place: Point3| {
            sides.iter().all(|blank| {
                let place = blank.turn.place() * place;
                let height = blank.undersides.height_near(Point2::new(place.x, place.y));
                height.is_some_and(|height| height > place.z + CONTACT)
            })
        };
        let region = |(index, distance): (usize, &f32)| {
            // Deep inside of the parts it does not matter.
            if *distance <= -(limit as f32) {
                return Region::Free;
            }
            let place = parts.place(index);
            let region = if is_beside(place) {
                Region::Outer
            } else if is_hidden(place) {
                Region::Hidden
            } else {
                return Region::Free;
            };
            // A sample next to the surface may be on either side of it.
            if end.distance(place) < step {
                region
            } else {
                Region::Free
            }
        };
        let regions = parts.values().iter().enumerate().map(region).collect();
        let up = Vec3::Z * plan.lift;
        let (origin, size) = (parts.origin() + up, parts.size());
        let values = parts.values().iter();
        let values = values.map(|distance| (distance * PARTS).round() / PARTS);
        let parts = DistanceGrid::from_values(origin, step, size, limit, values.collect())?;
        Some(Self { parts, regions })
    }

    /// Counts material around the parts like any other. Before the end of a program most of it is still there.
    pub(crate) fn without_outer(&mut self) {
        for region in &mut self.regions {
            if *region == Region::Outer {
                *region = Region::Free;
            }
        }
    }

    /// How far the surface of the material may be from that of the parts and still counts as right, in mm: half of the
    /// distance between two samples, at least 0.1 mm.
    pub fn allowed(&self) -> f64 {
        allowed(self.parts.step())
    }

    /// From this difference on, all have the same colour, in mm.
    pub fn much(&self) -> f64 {
        FAR.max(2.0 * self.allowed())
    }

    /// How far a place is from the surface of the parts, in mm, and negative inside of them. Farther away than
    /// [`much`](Self::much) it only says so.
    pub fn distance(&self, place: Point3) -> f64 {
        self.parts.distance(place)
    }

    /// Where a place is.
    pub fn region(&self, place: Point3) -> Region {
        let index = self.parts.nearest(place);
        self.regions.get(index).copied().unwrap_or_default()
    }

    /// Adds everything to two lists of numbers. Values that are the same one after the other, as far away from the
    /// parts, are only written once.
    ///
    /// # References
    ///
    /// - [Run-length encoding](https://en.wikipedia.org/wiki/Run-length_encoding)
    pub(crate) fn write(&self, numbers: &mut Vec<f64>, values: &mut Vec<f32>) {
        let origin = self.parts.origin();
        numbers.extend([origin.x, origin.y, origin.z, self.parts.step()]);
        numbers.extend(self.parts.size().map(|count| count as f64));
        numbers.extend([self.parts.limit(), values.len() as f64]);
        let all = self.parts.values().iter().zip(&self.regions);
        let mut last = None;
        let mut again = 0_u32;
        let repeat = |again: &mut u32, values: &mut Vec<f32>| {
            if *again > 0 {
                values.push(REPEATED + std::mem::take(again) as f32);
            }
        };
        for (distance, region) in all {
            let value = distance + REGION * f32::from(*region as u8);
            // A number of this size is still exact.
            if last == Some(value) && again < REPEATED as u32 {
                again += 1;
                continue;
            }
            repeat(&mut again, values);
            values.push(value);
            last = Some(value);
        }
        repeat(&mut again, values);
    }

    /// What [`write`](Self::write) added, without the values that were there before. `None` for anything else.
    pub(crate) fn read<'a>(
        numbers: &[f64],
        values: &'a [f32],
    ) -> Option<(&'a [f32], Option<Self>)> {
        if numbers.is_empty() {
            return Some((values, None));
        }
        let [x, y, z, step, columns, rows, levels, limit, before] =
            *<&[f64; NUMBERS]>::try_from(numbers).ok()?;
        let (before, written) = values.split_at_checked(before as usize)?;
        let size = [columns, rows, levels].map(|count| count as usize);
        let count = size[0].checked_mul(size[1])?.checked_mul(size[2])?;
        let (mut distances, mut regions) = (Vec::new(), Vec::new());
        for value in written {
            if *value >= REPEATED {
                let again = (value - REPEATED) as usize;
                let (distance, region) = (*distances.last()?, *regions.last()?);
                let length = distances.len() + again;
                if length > count {
                    return None;
                }
                distances.resize(length, distance);
                regions.resize(length, region);
            } else {
                let region = (value / REGION).round();
                distances.push(value - REGION * region);
                regions.push(*Region::ALL.get(region.max(0.0) as usize)?);
            }
        }
        let origin = Point3::new(x, y, z);
        let parts = DistanceGrid::from_values(origin, step, size, limit, distances)?;
        Some((before, Some(Self { parts, regions })))
    }
}

fn allowed(step: f64) -> f64 {
    (0.5 * step).max(0.1)
}

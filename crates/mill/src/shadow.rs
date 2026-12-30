//! What a cutter from above cannot pass.

use std::f64::consts::FRAC_PI_2;

use slicerin_kernel::{
    Affine2, Cutter, Frame, Join, Region2, RegionError, Solid, Tolerance, Vec2, Vec3,
};

/// Largest distance between two sections, in mm. A part that leans is wider in between.
const FINEST: f64 = 0.5;

/// Sections beside level faces are at least this far apart, in mm.
const CLOSEST: f64 = 0.02;

/// How many steps the round edge of a cutter is divided into.
const EDGE_STEPS: u32 = 16;

/// The area that is covered by the parts at some height or above it, from the highest one down.
///
/// # References
///
/// - [Orthographic projection](https://en.wikipedia.org/wiki/Orthographic_projection)
pub struct Shadows {
    /// The height of each area, from the highest one.
    levels: Vec<(f64, Region2)>,
}

/// How the round edge of a cutter becomes steps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edge {
    /// The steps contain the edge, so the cutter never touches a part.
    Outside,
    /// The steps are on the edge, which is closer on a slope. Between two of them, the cutter may be
    /// too deep at the border of a part, so its height must be checked.
    Close,
}

/// How far from the axis a cutter reaches at some heights above its tip.
pub fn bands(cutter: Cutter, edge: Edge) -> Vec<(f64, f64)> {
    let (radius, corner) = (cutter.radius(), cutter.corner());
    if corner == 0.0 {
        return vec![(0.0, radius)];
    }
    let step = FRAC_PI_2 / f64::from(EDGE_STEPS);
    let at = |index: u32| {
        let angle = step * f64::from(index);
        (libm::sin(angle), 1.0 - libm::cos(angle))
    };
    let flat = radius - corner;
    match edge {
        Edge::Outside => (0..EDGE_STEPS)
            .map(|index| (corner * at(index).1, flat + corner * at(index + 1).0))
            .collect(),
        // The corners of the polygon around the circle, so that a slope is not touched.
        Edge::Close => (0..=EDGE_STEPS)
            .map(|index| {
                let around = corner / libm::cos(step / 2.0);
                (corner * at(index).1, flat + around * at(index).0)
            })
            .collect(),
    }
}

impl Shadows {
    /// The areas at some heights. The sections are taken a little above, so that a flat face at the
    /// height itself is free.
    ///
    /// The part changes at once at a level face, and may be widest right there if its wall leans. So
    /// there are also sections beside all level faces, on the side where the part is.
    pub fn new(
        parts: &[(&Solid, Vec3)],
        heights: impl IntoIterator<Item = f64>,
        arcs: f64,
        tolerance: &Tolerance,
    ) -> Result<Self, RegionError> {
        let mut wanted: Vec<f64> = heights.into_iter().collect();
        wanted.sort_by(|a, b| b.total_cmp(a));
        wanted.dedup();
        let tops = parts
            .iter()
            .map(|(solid, offset)| solid.bounds().max().z + offset.z);
        let top = tops.fold(f64::NEG_INFINITY, f64::max);
        // The planes, and the height for which each one is wanted.
        let mut sampled: Vec<(f64, Option<f64>)> = Vec::new();
        let mut last = top;
        for &height in &wanted {
            let count = ((last - height) / FINEST).ceil().max(1.0) as u32;
            for index in 1..count {
                let share = f64::from(index) / f64::from(count);
                sampled.push((last + (height - last) * share + tolerance.chord, None));
            }
            sampled.push((height + tolerance.chord, Some(height)));
            last = last.min(height);
        }
        let lowest = last + tolerance.chord;
        let beside = beside_level_faces(parts, tolerance.chord);
        sampled.extend(
            beside
                .into_iter()
                .filter(|plane| *plane > lowest)
                .map(|plane| (plane, None)),
        );
        sampled.sort_by(|a, b| b.0.total_cmp(&a.0));
        let mut areas = vec![Region2::default(); sampled.len()];
        for (solid, offset) in parts {
            let planes = sampled.iter().map(|(plane, _)| plane - offset.z);
            // From below to above.
            let planes: Vec<f64> = planes.rev().collect();
            let move_to = Affine2::translation(Vec2::new(offset.x, offset.y));
            let sections = solid.sections(&Frame::WORLD, planes, tolerance);
            for (section, area) in sections.zip(areas.iter_mut().rev()) {
                let section = section?.region.transformed(&move_to).unwrap_or_default();
                *area = if area.is_empty() {
                    section
                } else {
                    area.union(&section, tolerance)?.region
                };
            }
        }
        let mut levels = Vec::new();
        let mut covered = Region2::default();
        let mut previous = Region2::default();
        // The covered area with arcs, until it grows again. Often the widest section is far above.
        let mut smooth: Option<Region2> = None;
        for ((_, wanted), area) in sampled.into_iter().zip(areas) {
            // Vertical walls have the same section again and again.
            if area != previous && !area.is_empty() {
                let grown = if covered.is_empty() {
                    area.clone()
                } else {
                    covered.union(&area, tolerance)?.region
                };
                if grown != covered {
                    covered = grown;
                    smooth = None;
                }
            }
            previous = area;
            if let Some(height) = wanted {
                let smooth = match &mut smooth {
                    Some(smooth) => smooth,
                    none => none.insert(covered.with_arcs(arcs, tolerance)?.region),
                };
                levels.push((height, smooth.clone()));
            }
        }
        Ok(Self { levels })
    }

    /// The area at one of the heights.
    pub fn at(&self, height: f64) -> &Region2 {
        let index = self.levels.partition_point(|level| level.0 > height);
        &self.levels[index.min(self.levels.len() - 1)].1
    }

    /// Where the axis of a cutter with these [`bands`] must not be when its tip is at a height, with
    /// some more distance.
    ///
    /// # References
    ///
    /// - [Minkowski addition](https://en.wikipedia.org/wiki/Minkowski_addition)
    pub fn blocked(
        &self,
        bands: &[(f64, f64)],
        height: f64,
        margin: f64,
        tolerance: &Tolerance,
    ) -> Result<Region2, RegionError> {
        let mut blocked = Region2::default();
        let mut widest: Option<(&Region2, f64)> = None;
        // The higher ones are wider for the cutter, but the part is narrower there.
        for &(up, reach) in bands.iter().rev() {
            let area = self.at(height + up);
            if area.is_empty() || widest.is_some_and(|(other, _)| other == area) {
                continue;
            }
            widest = Some((area, reach));
            let grown = area.offset(reach + margin, Join::Round, tolerance)?.region;
            blocked = if blocked.is_empty() {
                grown
            } else {
                blocked.union(&grown, tolerance)?.region
            };
        }
        Ok(blocked)
    }
}

/// The planes just below the level faces that look up, and just above those that look down.
fn beside_level_faces(parts: &[(&Solid, Vec3)], distance: f64) -> Vec<f64> {
    let mut planes = Vec::new();
    for (solid, offset) in parts {
        for [a, b, c] in solid.mesh().corners() {
            let low = a.z.min(b.z).min(c.z);
            let high = a.z.max(b.z).max(c.z);
            if high - low > distance {
                continue;
            }
            let up = (b - a).cross(c - a).z;
            if up > 0.0 {
                planes.push(low + offset.z - distance);
            } else if up < 0.0 {
                planes.push(high + offset.z + distance);
            }
        }
    }
    planes.sort_by(f64::total_cmp);
    planes.dedup_by(|next, kept| *next - *kept < CLOSEST);
    planes
}

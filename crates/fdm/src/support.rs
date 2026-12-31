//! Material that holds up the parts of a layer that would hang in the air.

use std::ops::Range;

use slicerin_cam::planar::Layer;
use slicerin_kernel::{
    Curve2, FillRule, Join, LayerField, Line, Path2, Point2, Point3, Region2, RegionError,
    Tolerance,
};

use crate::organic;
use crate::parallel;
use crate::plan::FdmInput;
use crate::settings::{ProcessSettings, SupportStyle};

#[cfg(test)]
pub const ROUND: Join = Join::Round;

/// Heights that differ by less than this are equal, in mm.
const EQUAL: f64 = 1e-6;

/// What holds up the next layers in one layer.
#[derive(Debug, Clone, PartialEq)]
pub struct Support {
    /// All of its area.
    pub area: Region2,
    /// The part of it right below what it holds up. It is filled more densely.
    pub roof: Region2,
    /// The part of it below the next layer of the parts. Its beads are thinner, so that the gap is between them.
    pub low: Region2,
}

impl Support {
    pub const NONE: Self = Self {
        area: Region2::EMPTY,
        roof: Region2::EMPTY,
        low: Region2::EMPTY,
    };
}

/// A support that was left out, because nothing is below it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Loose {
    /// The lowest layer where it is missing.
    pub layer: usize,
    pub at: Point2,
}

/// All supports.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Supports {
    /// Those of each layer, from the lowest one.
    pub layers: Vec<Support>,
    pub loose: Vec<Loose>,
}

/// What the supports depend on.
#[derive(Debug, Clone, Copy)]
pub struct Supporting<'a> {
    pub sections: &'a [Region2],
    pub layers: &'a [Layer],
    pub process: &'a ProcessSettings,
    /// The surfaces that get supports, as triangles in the coordinates of the machine. `None` for all.
    pub chosen: Option<&'a [[Point3; 3]]>,
    pub tolerance: &'a Tolerance,
}

/// The surfaces of all parts that get supports, in the coordinates of the machine, or where the layers are flat. `None`
/// if the settings decide alone.
pub fn chosen(
    input: &FdmInput,
    process: &ProcessSettings,
    field: Option<&LayerField>,
) -> Option<Vec<[Point3; 3]>> {
    /// Longest side of a triangle that follows curved layers, in mm.
    const FINE: f64 = 2.0;
    if input.parts.iter().all(|part| part.supported.is_none()) {
        return None;
    }
    let mut chosen = Vec::new();
    for part in input.parts {
        let shift = Point3::ORIGIN - part.origin;
        let place = |corners: [Point3; 3]| corners.map(|corner| corner + shift);
        match part.supported {
            Some(triangles) => chosen.extend(triangles.iter().copied().map(place)),
            // Everything that looks down. The angle is left to the layers, as always.
            None if process.supports => {
                let hangs = part.solid.mesh().corners().filter(|[a, b, c]| {
                    let normal = (*b - *a).cross(*c - *a);
                    normal.z < 0.0
                });
                chosen.extend(hangs.map(place));
            }
            None => {}
        }
    }
    let Some(field) = field else {
        return Some(chosen);
    };
    let mut flat = Vec::with_capacity(chosen.len());
    while let Some(corners) = chosen.pop() {
        let [a, b, c] = corners;
        let sides = [(a, b, c), (b, c, a), (c, a, b)];
        let longest = sides
            .into_iter()
            .max_by(|one, other| one.0.distance(one.1).total_cmp(&other.0.distance(other.1)));
        match longest {
            Some((start, end, opposite)) if start.distance(end) > FINE => {
                let middle = start.midpoint(end);
                chosen.extend([[start, middle, opposite], [middle, end, opposite]]);
            }
            _ => flat.push(corners.map(|corner| Point3 {
                z: field.flat_height(corner),
                ..corner
            })),
        }
    }
    Some(flat)
}

impl Supporting<'_> {
    /// The supports of each layer, from the lowest one.
    pub fn plan(&self, go_on: impl FnMut() -> bool) -> Result<Supports, RegionError> {
        let is_wanted = self
            .chosen
            .map_or(self.process.supports, |all| !all.is_empty());
        if !is_wanted {
            return Ok(Supports {
                layers: vec![Support::NONE; self.sections.len()],
                loose: Vec::new(),
            });
        }
        let mut supports = match self.process.support_style {
            SupportStyle::Lines => self.sheets(go_on)?,
            SupportStyle::Organic => organic::branches(self, go_on)?,
        };
        self.fill_up(&mut supports.layers)?;
        let low = parallel::map(supports.layers.len(), |index| {
            self.low(index, &supports.layers[index].area)
        })?;
        for (support, low) in supports.layers.iter_mut().zip(low) {
            support.low = low;
        }
        Ok(supports)
    }

    /// Lets the supports go on upwards where the part is only a few layers above them, until they touch it.
    ///
    /// Below a slope, a support is beside the wall of its layer, so it only touches the edge of the bead for which it
    /// was made. Without this, there would be air of one layer between the rest of it and the next step of the slope.
    fn fill_up(&self, supports: &mut [Support]) -> Result<(), RegionError> {
        /// How many layers higher the part may be.
        const MOST: usize = 3;
        let count = supports.len();
        let bead = self.process.bead_width_mm;
        // What of each layer is free, and has the part not far above it.
        let near: Vec<bool> = (0..count)
            .map(|index| {
                let below = index.saturating_sub(MOST)..index;
                supports[below]
                    .iter()
                    .any(|support| !support.area.is_empty())
            })
            .collect();
        let free = parallel::map(count, |index| {
            if !near[index] {
                return Ok(Region2::EMPTY);
            }
            let first = self.beside(index).end;
            let mut above = Region2::EMPTY;
            for section in &self.sections[first..count.min(first + MOST)] {
                above = above.union(section, self.tolerance)?.region;
            }
            let around = self.around(index, self.least())?;
            let above = above.difference(&around, self.tolerance)?.region;
            // The next bead needs room beside the edge of what it holds up.
            let above = self.round(&above, bead)?;
            Ok::<_, RegionError>(above.difference(&around, self.tolerance)?.region)
        })?;
        for index in 1..count {
            if free[index].is_empty() || supports[index - 1].area.is_empty() {
                continue;
            }
            let more = supports[index - 1]
                .area
                .intersection(&free[index], self.tolerance)?;
            let thin = 0.45 * bead;
            let more = self.round(&self.round(&more.region, -thin)?, thin)?;
            if !more.is_empty() {
                let all = supports[index].area.union(&more, self.tolerance)?;
                supports[index].area = all.region;
            }
        }
        Ok(())
    }

    /// Whether a layer of the supports can be thinner than one of the parts, so that the gap fits above it.
    fn is_thinner(&self, layer: usize) -> bool {
        let gap = self.process.support_air_mm;
        let left = self.layers[layer].height() - gap;
        gap > EQUAL && left > self.process.min_layer_height_mm - EQUAL
    }

    /// Whether there is enough air between a layer of the supports and a higher one of the parts.
    fn has_gap(&self, below: usize, above: usize) -> bool {
        let air = self.layers[above].bottom - self.layers[below].top;
        air > self.process.support_air_mm - EQUAL || above == below + 1 && self.is_thinner(below)
    }

    /// The highest layer of the supports below a layer of the parts. `None` if there is no room.
    pub fn contact(&self, held: usize) -> Option<usize> {
        (0..held).rev().find(|&below| self.has_gap(below, held))
    }

    /// The layers of the parts that a layer of the supports touches from below.
    pub fn held(&self, contact: usize) -> impl Iterator<Item = usize> {
        let higher = contact + 1..self.sections.len();
        let near = higher.take_while(move |&held| self.contact(held) <= Some(contact));
        near.filter(move |&held| self.contact(held) == Some(contact))
    }

    /// The layers of the parts that a layer of the supports has to go around.
    pub fn beside(&self, layer: usize) -> Range<usize> {
        let mut higher = layer + 1..self.sections.len();
        let end = higher.find(|&above| self.has_gap(layer, above));
        layer..end.unwrap_or(self.sections.len())
    }

    /// The smallest distance to the sides of the part, right below what hangs, in mm. The wall of a support is just
    /// beside a wall of the part.
    pub fn least(&self) -> f64 {
        let process = self.process;
        process.support_distance_mm.min(process.bead_width_mm / 2.0)
    }

    /// The part of an area whose beads must be thinner.
    pub fn low(&self, layer: usize, area: &Region2) -> Result<Region2, RegionError> {
        let next = self.sections.get(layer + 1);
        let Some(next) = next.filter(|_| !area.is_empty() && self.is_thinner(layer)) else {
            return Ok(Region2::EMPTY);
        };
        let below = self.round(next, self.least())?;
        Ok(area.intersection(&below, self.tolerance)?.region)
    }

    pub fn round(&self, region: &Region2, distance: f64) -> Result<Region2, RegionError> {
        let moved = region.offset(distance, Join::Round, self.tolerance);
        moved.map(|resolved| resolved.region)
    }

    /// What a layer has beyond the one below, moved outwards by the height of the layer times the tangent of the
    /// largest angle.
    pub fn hanging(&self, layer: usize) -> Result<Region2, RegionError> {
        let slope = libm::tan(self.process.support_angle_deg.to_radians());
        let reach = self.layers[layer].height() * slope;
        let safe = self.round(&self.sections[layer - 1], reach)?;
        let hanging = self.sections[layer].difference(&safe, self.tolerance)?;
        // Without slivers that only come from rounding.
        let hanging = self.round(&hanging.region, -self.tolerance.fit)?;
        if hanging.is_empty() {
            return Ok(hanging);
        }
        match self.shadow(layer)? {
            Some(shadow) => Ok(hanging.intersection(&shadow, self.tolerance)?.region),
            None => Ok(hanging),
        }
    }

    /// Where the chosen surfaces are between the middles of a layer and the one below, seen from above. `None` if all are
    /// chosen.
    ///
    /// # References
    ///
    /// - [Sutherland–Hodgman algorithm](https://en.wikipedia.org/wiki/Sutherland%E2%80%93Hodgman_algorithm)
    fn shadow(&self, layer: usize) -> Result<Option<Region2>, RegionError> {
        /// How much more than the surface counts, in mm, because sections are rounded and may have arcs instead of sides.
        const MARGIN: f64 = 0.1;
        let Some(chosen) = self.chosen else {
            return Ok(None);
        };
        // A little more, for surfaces exactly at a middle and for curved layers.
        let more = 0.1 * self.layers[layer].height();
        let low = self.layers[layer - 1].middle() - more;
        let high = self.layers[layer].middle() + more;
        let mut loops = Vec::new();
        for corners in chosen {
            let heights = corners.map(|corner| corner.z);
            if heights.iter().all(|z| *z < low) || heights.iter().all(|z| *z > high) {
                continue;
            }
            let above = clipped(corners, |point| point.z - low);
            let between = clipped(&above, |point| high - point.z);
            // It looks down, so from above it runs clockwise.
            let corners = between.iter().rev();
            let corners: Vec<_> = corners.map(|point| Point2::new(point.x, point.y)).collect();
            let next = corners.iter().cycle().skip(1);
            let sides = corners.iter().zip(next).filter(|(a, b)| a != b);
            let sides: Vec<Curve2> = sides.map(|(a, b)| Line::new(*a, *b).into()).collect();
            if sides.len() > 2
                && let Ok(path) = Path2::new(sides, 0.0)
            {
                loops.push(path);
            }
        }
        let shadow = Region2::from_loops(&loops, FillRule::NonZero, self.tolerance)?;
        self.round(&shadow.region, MARGIN).map(Some)
    }

    /// Sheets of lines.
    ///
    /// What hangs is projected down to the bed, or to the part where that is in the way. There is a gap below what they hold
    /// up, and a distance at the sides, so that they can be removed. Right below what hangs they come closer to the sides,
    /// or they would miss the strip that each layer of a slope adds, and have dense lines across the sheets. [Branches](organic::branches) need less material, but this holds up any shape and stands firmly.
    ///
    /// # References
    ///
    /// - J. Vanek, J. A. G. Galicia and B. Benes (2014), *Clever Support: Efficient Support
    ///   Structure Generation for Digital Fabrication*,
    ///   [doi:10.1111/cgf.12437](https://doi.org/10.1111/cgf.12437)
    /// - [Prusa: support material](https://help.prusa3d.com/article/support-material_1698)
    fn sheets(&self, mut go_on: impl FnMut() -> bool) -> Result<Supports, RegionError> {
        let count = self.sections.len();
        let mut supports = Supports {
            layers: vec![Support::NONE; count],
            loose: Vec::new(),
        };
        let distance = self.process.support_distance_mm;
        // Nothing is thinner than two beads, because it would fall over.
        let thin = self.process.bead_width_mm;
        // Beside thinner beads there is room for others as high as the layer, on which the next layer of the supports lies.
        let around = distance.max(self.least() + 2.0 * thin) + self.tolerance.fit;
        let all_hanging = self.all_hanging()?;
        if !go_on() {
            return Ok(supports);
        }
        let Some(highest) = all_hanging.iter().rposition(|region| !region.is_empty()) else {
            return Ok(supports);
        };
        // What the part takes with the smallest distance, and with the usual one.
        let grown = parallel::map(highest + 1, |index| {
            Ok::<_, RegionError>([
                self.around(index, self.least())?,
                self.around(index, distance)?,
            ])
        })?;
        let mut above = Region2::EMPTY;
        for index in (0..highest).rev() {
            if !go_on() {
                break;
            }
            let mut contact = Region2::EMPTY;
            for held in self
                .held(index)
                .filter(|&held| !all_hanging[held].is_empty())
            {
                // On a slope, each layer adds a thin strip, and only all of them together are wide enough to be printed.
                let hanging = self.round(&all_hanging[held], around)?;
                contact = contact.union(&hanging, self.tolerance)?.region;
            }
            if above.is_empty() && contact.is_empty() {
                continue;
            }
            let [near, usual] = &grown[index];
            // What comes from above goes on until it meets the part, so that it stands on it. Only what starts here keeps
            // the whole distance to the sides.
            above = above.difference(near, self.tolerance)?.region;
            contact = contact.difference(near, self.tolerance)?.region;
            if !contact.is_empty() {
                let mut start = contact.difference(usual, self.tolerance)?.region;
                // Below a narrow strip, a column needs more room than the strip.
                let wide = self.round(&start, -thin)?;
                let mut narrow = Region2::EMPTY;
                for part in contact.parts().iter().cloned().map(Region2::from) {
                    if part.intersection(&wide, self.tolerance)?.region.is_empty() {
                        narrow = narrow.union(&part, self.tolerance)?.region;
                    }
                }
                if !narrow.is_empty() {
                    let wider = self.round(&narrow, 2.0 * thin)?;
                    let wider = wider.difference(usual, self.tolerance)?.region;
                    start = start.union(&wider, self.tolerance)?.region;
                }
                above = above.union(&start, self.tolerance)?.region;
            }
            let area = above.union(&contact, self.tolerance)?.region;
            let mut area = self.round(&self.round(&area, -thin)?, thin)?;
            if !contact.is_empty() {
                // Right below what hangs, one bead is enough, because the next layer of the supports is under it.
                let strip = self.round(&self.round(&contact, -thin / 2.0)?, thin / 2.0)?;
                area = area.union(&strip, self.tolerance)?.region;
            }
            supports.layers[index] = Support {
                roof: area.intersection(&contact, self.tolerance)?.region,
                low: Region2::EMPTY,
                area,
            };
        }
        self.standing(&mut supports)?;
        Ok(supports)
    }

    /// What hangs in each layer, if a support fits below it.
    pub fn all_hanging(&self) -> Result<Vec<Region2>, RegionError> {
        parallel::map(self.sections.len(), |layer| match self.contact(layer) {
            Some(_) => self.hanging(layer),
            None => Ok(Region2::EMPTY),
        })
    }

    /// The parts that a layer of the supports has to go around, with a distance to them.
    fn around(&self, layer: usize, distance: f64) -> Result<Region2, RegionError> {
        let mut all = Region2::EMPTY;
        for section in &self.sections[self.beside(layer)] {
            let one = self.round(section, distance)?;
            all = if all.is_empty() {
                one
            } else {
                all.union(&one, self.tolerance)?.region
            };
        }
        Ok(all)
    }

    /// Cuts off what has nothing below it, and with it everything above that only it would hold, from the lowest layer up.
    /// That happens where a support becomes too thin on its way down.
    fn standing(&self, supports: &mut Supports) -> Result<(), RegionError> {
        let mut missing = Region2::EMPTY;
        for index in 1..supports.layers.len() {
            if supports.layers[index].area.is_empty() {
                missing = Region2::EMPTY;
                continue;
            }
            let (lower, upper) = supports.layers.split_at_mut(index);
            let (below, support) = (&lower[index - 1], &mut upper[0]);
            let section = &self.sections[index - 1];
            let ground = below.area.union(section, self.tolerance)?.region;
            // Rounded corners do not lie exactly on each other, and there is a small distance beside the part.
            let ground = self.round(&ground, 1.1 * self.least())?;
            let left = support.area.difference(&ground, self.tolerance)?.region;
            if self.round(&left, -self.tolerance.fit)?.is_empty() {
                missing = Region2::EMPTY;
                continue;
            }
            let area = support.area.intersection(&ground, self.tolerance)?.region;
            // A roof may reach a little farther, but not from the side of the part.
            let far = self.round(&below.area, 2.0 * self.process.bead_width_mm)?;
            let far = far.union(section, self.tolerance)?.region;
            let roof = support.roof.intersection(&far, self.tolerance)?.region;
            let area = area.union(&roof, self.tolerance)?.region;
            let thin = 0.45 * self.process.bead_width_mm;
            let area = self.round(&self.round(&area, -thin)?, thin)?;
            let left = support.area.difference(&area, self.tolerance)?.region;
            missing = report(&mut supports.loose, index, &left, &missing, self)?;
            *support = Support {
                roof: area.intersection(&roof, self.tolerance)?.region,
                low: Region2::EMPTY,
                area,
            };
        }
        Ok(())
    }
}

/// Remembers where supports are cut off, once for each of them. Returns what is missing in this layer.
pub fn report(
    loose: &mut Vec<Loose>,
    layer: usize,
    left: &Region2,
    missing: &Region2,
    supporting: &Supporting,
) -> Result<Region2, RegionError> {
    // Edges that only lose a little are not worth a warning.
    let left = supporting.round(left, -supporting.process.bead_width_mm / 2.0)?;
    let mut all = left.clone();
    for part in left.parts().iter().cloned().map(Region2::from) {
        let same = part.intersection(missing, supporting.tolerance)?.region;
        let start = part.loops().next().map(Path2::start);
        if let Some(at) = start.filter(|_| same.is_empty()) {
            loose.push(Loose { layer, at });
        }
    }
    if !missing.is_empty() {
        // What was missing below is still missing if nothing new started.
        let grown = supporting.round(&left, supporting.process.bead_width_mm)?;
        all = grown;
    }
    Ok(all)
}

/// The part of a convex polygon where a linear function is not negative.
fn clipped(corners: &[Point3], side: impl Fn(Point3) -> f64) -> Vec<Point3> {
    let next = corners.iter().cycle().skip(1);
    let mut kept = Vec::with_capacity(corners.len() + 1);
    for (&a, &b) in corners.iter().zip(next) {
        let (from, to) = (side(a), side(b));
        if from >= 0.0 {
            kept.push(a);
        }
        if (from < 0.0) != (to < 0.0) {
            kept.push(a.lerp(b, from / (from - to)));
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::plan::testing::rectangle;

    fn layers(count: usize) -> Vec<Layer> {
        let layer = |index: usize| Layer {
            bottom: index as f64 * 0.2,
            top: (index + 1) as f64 * 0.2,
        };
        (0..count).map(layer).collect()
    }

    fn areas(supporting: &Supporting) -> Vec<Region2> {
        let found = supporting.plan(|| true).unwrap().layers.into_iter();
        found.map(|support| support.area).collect()
    }

    /// Whether a support is at least half a bead away from a part.
    fn is_apart(support: &Region2, part: &Region2) -> bool {
        let tolerance = &Tolerance::default();
        let near = part.offset(0.22, ROUND, tolerance).unwrap().region;
        let touching = support.intersection(&near, tolerance).unwrap().region;
        touching.area(1e-3) < 1e-3
    }

    #[test]
    fn only_the_chosen_surfaces_are_held_up() {
        // A leg with a top on both sides, 2 mm above the bed.
        let leg = rectangle((-2.0, -5.0), (2.0, 5.0));
        let top = rectangle((-10.0, -5.0), (10.0, 5.0));
        let mut sections = vec![leg; 10];
        sections.extend(vec![top; 3]);
        let at = |x: f64, y: f64| Point3::new(x, y, 2.0);
        let right = [
            [at(2.0, -5.0), at(10.0, 5.0), at(10.0, -5.0)],
            [at(2.0, -5.0), at(2.0, 5.0), at(10.0, 5.0)],
        ];
        for support_style in [SupportStyle::Lines, SupportStyle::Organic] {
            let process = ProcessSettings {
                support_style,
                ..ProcessSettings::default()
            };
            let found = |chosen: &[[Point3; 3]]| {
                areas(&Supporting {
                    sections: &sections,
                    layers: &layers(13),
                    process: &process,
                    chosen: Some(chosen),
                    tolerance: &Tolerance::default(),
                })
            };
            let supports = found(&right);
            assert!(supports[..9].iter().all(|support| !support.is_empty()));
            for support in &supports[..9] {
                let bounds = support.bounds(1e-6).unwrap();
                assert!(bounds.max().x < 13.0, "{bounds:?}");
                assert!(is_apart(support, &sections[0]));
            }
            assert!(found(&[]).iter().all(Region2::is_empty));
        }
    }

    #[test]
    fn a_table_is_held_up_from_the_bed() {
        let leg = rectangle((0.0, 0.0), (5.0, 20.0));
        let top = rectangle((0.0, 0.0), (20.0, 20.0));
        let mut sections = vec![leg; 10];
        sections.extend(vec![top; 3]);
        let process = ProcessSettings {
            supports: true,
            ..ProcessSettings::default()
        };
        let tolerance = Tolerance::default();
        let made = |process: &ProcessSettings| {
            let layers = layers(13);
            let supporting = Supporting {
                sections: &sections,
                layers: &layers,
                process,
                chosen: None,
                tolerance: &tolerance,
            };
            areas(&supporting)
        };
        let found = made(&process);
        assert!(found[10..].iter().all(Region2::is_empty));
        let distance = process.support_distance_mm;
        for support in &found[..9] {
            let bounds = support.bounds(1e-6).unwrap();
            assert!(bounds.min().x < 5.05 + distance, "{bounds:?}");
            assert!(is_apart(support, &sections[0]));
            assert!((bounds.max().x - 21.125).abs() < 0.01, "{bounds:?}");
        }
        assert!(
            made(&ProcessSettings::default())
                .iter()
                .all(Region2::is_empty)
        );
    }

    #[test]
    fn what_has_nothing_below_it_is_cut_off() {
        // A roof over a slot that starts too narrow for any bead and becomes wider by 45°.
        let slab = rectangle((0.0, 0.0), (30.0, 20.0));
        let mut sections = vec![slab.clone(); 3];
        sections.extend((0..12).map(|index| {
            let half = 0.1 + 0.4 * f64::from(index).min(8.0) / 2.0;
            let slot = rectangle((15.0 - half, -1.0), (15.0 + half, 21.0));
            slab.difference(&slot, &Tolerance::default())
                .unwrap()
                .region
        }));
        sections.extend(vec![slab; 3]);
        let layers = layers(sections.len());
        // The lines of a roof reach from branch to branch.
        for (support_style, reach) in [(SupportStyle::Lines, 1.0), (SupportStyle::Organic, 2.1)] {
            let process = ProcessSettings {
                supports: true,
                support_style,
                ..ProcessSettings::default()
            };
            let supporting = Supporting {
                sections: &sections,
                layers: &layers,
                process: &process,
                chosen: None,
                tolerance: &Tolerance::default(),
            };
            let found = supporting.plan(|| true).unwrap();
            assert!(!found.loose.is_empty(), "{support_style:?}");
            for index in 1..sections.len() {
                let ground = found.layers[index - 1]
                    .area
                    .union(&sections[index - 1], supporting.tolerance);
                let ground = supporting.round(&ground.unwrap().region, reach).unwrap();
                let left = found.layers[index]
                    .area
                    .difference(&ground, supporting.tolerance);
                assert!(
                    left.unwrap().region.area(1e-3) < 1e-3,
                    "{support_style:?} {index}"
                );
            }
        }
    }

    #[test]
    fn a_slope_only_needs_it_beyond_the_angle() {
        // Each layer is 0.3 mm longer: 56° from the vertical.
        let sections = (0..20).map(|i| rectangle((0.0, 0.0), (10.0 + 0.3 * f64::from(i), 10.0)));
        let sections: Vec<_> = sections.collect();
        for (angle, expected) in [(45.0, true), (60.0, false)] {
            let process = ProcessSettings {
                supports: true,
                support_angle_deg: angle,
                ..ProcessSettings::default()
            };
            let supporting = Supporting {
                sections: &sections,
                layers: &layers(20),
                process: &process,
                chosen: None,
                tolerance: &Tolerance::default(),
            };
            let is_any = areas(&supporting).iter().any(|support| !support.is_empty());
            assert_eq!(is_any, expected, "{angle}");
        }
    }

    #[test]
    fn the_gap_does_not_depend_on_the_height_of_the_layers() {
        for (height, expected, is_low) in [(0.1, 7, false), (0.2, 8, true), (0.4, 8, true)] {
            let leg = rectangle((0.0, 0.0), (5.0, 20.0));
            let top = rectangle((0.0, 0.0), (20.0, 20.0));
            let mut sections = vec![leg; 9];
            sections.extend(vec![top; 3]);
            let layer = |index: usize| Layer {
                bottom: index as f64 * height,
                top: (index + 1) as f64 * height,
            };
            let layers: Vec<_> = (0..12).map(layer).collect();
            for support_style in [SupportStyle::Lines, SupportStyle::Organic] {
                let process = ProcessSettings {
                    supports: true,
                    support_style,
                    support_air_mm: 0.1,
                    ..ProcessSettings::default()
                };
                let supporting = Supporting {
                    sections: &sections,
                    layers: &layers,
                    process: &process,
                    chosen: None,
                    tolerance: &Tolerance::default(),
                };
                let found = supporting.plan(|| true).unwrap().layers;
                let highest = found.iter().rposition(|support| !support.area.is_empty());
                assert_eq!(highest, Some(expected), "{height}");
                assert_eq!(!found[expected].low.is_empty(), is_low);
                assert!(!found[expected].roof.is_empty());
                assert!(found[expected - 1].low.is_empty());
            }
        }
    }

    #[test]
    fn every_strip_of_a_slope_is_held_up() {
        for (height, support_style) in [(0.2, SupportStyle::Lines), (0.4, SupportStyle::Lines)] {
            // 63° from the vertical.
            let sections =
                (0..30).map(|i| rectangle((0.0, 0.0), (10.0 + 2.0 * height * f64::from(i), 10.0)));
            let sections: Vec<_> = sections.collect();
            let layer = |index: usize| Layer {
                bottom: index as f64 * height,
                top: (index + 1) as f64 * height,
            };
            let layers: Vec<_> = (0..30).map(layer).collect();
            let process = ProcessSettings {
                supports: true,
                support_style,
                ..ProcessSettings::default()
            };
            let supporting = Supporting {
                sections: &sections,
                layers: &layers,
                process: &process,
                chosen: None,
                tolerance: &Tolerance::default(),
            };
            let found = supporting.plan(|| true).unwrap().layers;
            for held in 3..30 {
                let contact = supporting.contact(held).unwrap();
                let hanging = supporting.hanging(held).unwrap();
                let over = hanging.intersection(&found[contact].roof, &Tolerance::default());
                let share = over.unwrap().region.area(1e-3) / hanging.area(1e-3);
                assert!(share > 0.9, "{height}, layer {held}: {share}");
            }
        }
    }
}

//! Supports that grow like trees.

use std::collections::HashMap;

use slicerin_kernel::{
    Arc2, Curve2, FillRule, Location, Locator, Outline, Path2, Point2, Region2, RegionError, Vec2,
};

use crate::parallel;
use crate::support::{Loose, Support, Supporting, Supports, report};

/// How much a branch grows on each side for each mm that it goes down: the tangent of 5°.
const GROWTH: f64 = 0.0875;
/// Branches only join as long as the trunk is at most this far from all its tips, in mm, or it would lean over.
const MOST_SPREAD: f64 = 15.0;
/// The lowest part of a trunk becomes wider by this much, at 45°, to stick to the bed, in mm.
const FOOT: f64 = 2.0;
/// Radius of what a branch needs to stand on the part, in mm. It may lean by up to 45° there.
const STAND: f64 = 1.2;
/// Part of the largest movement that is used. The rest is for rounding.
const USED: f64 = 0.9;
/// Accuracy of the outlines, in mm.
const ACCURACY: f64 = 0.005;

/// Where a branch goes, the best one first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Goal {
    /// To the bed, with room for a strong branch all the way.
    Roomy,
    /// To the bed, maybe through places where only a thin branch fits.
    Bed,
    /// To a wide place of the part.
    Part,
}

/// Where a branch crosses a layer.
#[derive(Debug, Clone, Copy)]
struct Branch {
    at: Point2,
    radius: f64,
    /// How far it is from its highest tip, in mm.
    length: f64,
    /// Distance to its farthest tip, seen from above, in mm.
    spread: f64,
    /// Where it goes.
    goal: Goal,
    /// Whether it stands on the part here. It goes on for some layers, without what is inside of the part, because the
    /// part may lean.
    stands: Option<usize>,
    /// Its position in the layer below, unless it ends here.
    below: Option<usize>,
}

/// What is in the way in a layer.
struct Obstacles {
    /// The part near this layer.
    near: Vec<Locator>,
    /// The part near this layer with the least distance to it. Nothing of a branch is inside.
    kept_out: Region2,
    /// From where the middle of a strong branch cannot reach the bed.
    narrow: Locator,
    /// From where the middle of a tip cannot reach the bed.
    trapped: Locator,
    /// From where it cannot reach the part either, at a place that is wide enough to stand on.
    lost: Locator,
    /// Where the part is right below, so that a branch has to stand on it.
    floor: Locator,
}

/// Branches from the bed, or from a wide place of the part if there is no way to the bed, to what hangs in the air.
///
/// From the highest layer down, tips start right below what hangs, in each layer about as far from each other as the lines of other
/// supports. Each one goes down, away from the part and to its nearest neighbour, never leaning more than the largest
/// angle, and becomes one with it where they meet. Before that, the layers are visited from the lowest one, to find the
/// places from which the bed can be reached: those that are free and at most one movement away from such a place in the
/// layer below. A branch that starts there never leaves them. If possible, it also stays where a strong branch has room. The same is done for the places of the part that are wide
/// enough to stand on. Where neither can be reached, there is no tip. Wide level areas get a roof of lines over the tips. In the
/// end, everything that has nothing below it is removed.
///
/// # References
///
/// - R. Schmidt and N. Umetani (2014), *Branching support structures for 3D printing*,
///   [doi:10.1145/2619195.2656293](https://doi.org/10.1145/2619195.2656293)
/// - J. Vanek, J. A. G. Galicia and B. Benes (2014), *Clever Support: Efficient Support
///   Structure Generation for Digital Fabrication*,
///   [doi:10.1111/cgf.12437](https://doi.org/10.1111/cgf.12437)
/// - [Motion planning](https://en.wikipedia.org/wiki/Motion_planning#Configuration_space)
/// - [Poisson disk sampling](https://en.wikipedia.org/wiki/Supersampling#Poisson_disk)
pub fn branches(
    supporting: &Supporting,
    mut go_on: impl FnMut() -> bool,
) -> Result<Supports, RegionError> {
    let Supporting {
        sections,
        layers,
        process,
        tolerance,
        ..
    } = *supporting;
    let count = sections.len();
    let mut supports = Supports {
        layers: vec![Support::NONE; count],
        loose: Vec::new(),
    };
    let bead = process.bead_width_mm;
    // A tip is as wide as two beads.
    let (tip, thickest) = (bead, (process.support_branch_diameter_mm / 2.0).max(bead));
    let distance = process.support_distance_mm;
    let slope = libm::tan(process.support_branch_angle_deg.to_radians());
    // Between two tips that are just too close for a third one, there is almost twice this distance.
    let apart = (bead / process.support_density / 1.5).max(2.0 * tip);

    let hanging = supporting.all_hanging()?;
    let Some(highest) = hanging.iter().rposition(|region| !region.is_empty()) else {
        return Ok(supports);
    };
    let Some(highest) = supporting.contact(highest) else {
        return Ok(supports);
    };
    let obstacles = obstacles(supporting, highest, tip, slope, &mut go_on)?;

    let mut levels: Vec<Vec<Branch>> = vec![Vec::new(); obstacles.len()];
    let mut roofs = vec![Region2::EMPTY; obstacles.len()];
    // Places without a way to anything that a branch could stand on.
    let mut lost: Vec<(usize, Point2)> = Vec::new();
    for index in (0..obstacles.len()).rev() {
        if !go_on() {
            return Ok(supports);
        }
        let around = &obstacles[index];
        let height = layers[index].height();
        let way = Way {
            step: USED * slope * height,
            height,
            left: layers[index].bottom * slope,
            clearance: tip + distance,
        };
        let above = levels.get_mut(index + 1).map(Vec::as_mut_slice);
        let mut branches = lowered(above.unwrap_or_default(), around, &way);
        for branch in &mut branches {
            if branch.stands.is_none() {
                let wanted = (tip + GROWTH * branch.length).min(thickest);
                let room = around.room(branch.at, wanted + distance) - distance;
                branch.radius = wanted.min(room).min(branch.radius + way.step).max(tip);
            }
        }

        let held = supporting.held(index);
        for held in held.filter(|&held| !hanging[held].is_empty()) {
            let mut tips = Tips::new(apart);
            // A narrow strip needs no roof.
            let wide = supporting.round(&hanging[held], -apart / 2.0)?;
            if !wide.is_empty() {
                let roof = supporting.round(&wide, apart / 2.0)?;
                let roof = roof.difference(&around.kept_out, tolerance)?.region;
                roofs[index] = roofs[index].union(&roof, tolerance)?.region;
            }
            for place in places(&hanging[held], apart / 2.0) {
                if !tips.is_free(place) {
                    continue;
                }
                // Farther away, it would not be below what hangs.
                let Some((at, goal)) = around.start(place, 1.5 * tip) else {
                    lost.push((index, place));
                    continue;
                };
                tips.add(place);
                branches.push(Branch {
                    at,
                    radius: tip,
                    length: 0.0,
                    spread: 0.0,
                    goal,
                    stands: around.stands(at, goal),
                    below: None,
                });
            }
        }
        levels[index] = branches;
    }

    // Where a branch had to become thin, it becomes so little by little, or the rest would hang in the air. Where it stands
    // on something, it becomes wide.
    for (index, layer) in layers.iter().enumerate().take(levels.len()) {
        let height = layer.height();
        let (lower, upper) = levels.split_at_mut(index);
        for branch in &mut upper[0] {
            let below = lower.last().zip(branch.below);
            let below = below.map(|(lower, below)| lower[below]);
            if branch.stands.is_some() {
                branch.radius = branch.radius.max(STAND);
            } else if let Some(below) = below {
                // The foot on the part gets thinner upwards at 45°.
                let foot = below.radius - height;
                let most = below.radius + USED * slope * height;
                branch.radius = branch.radius.min(most).max(foot.min(STAND));
            }
        }
    }
    // One warning for each region is enough.
    for &(layer, at) in lost.iter().rev() {
        let is_near = |known: &Loose| known.at.distance(at) < 10.0;
        if !supports.loose.iter().any(is_near) {
            supports.loose.push(Loose { layer, at });
        }
    }
    let mut below = Region2::EMPTY;
    let mut missing = Region2::EMPTY;
    for (index, (branches, roof)) in levels.iter().zip(roofs).enumerate() {
        let around = &obstacles[index];
        let foot = (FOOT - layers[index].bottom).max(0.0);
        let discs = branches.iter().filter_map(|branch| {
            let wanted = branch.radius + foot;
            let radius = if foot > 0.0 {
                let room = around.room(branch.at, wanted + distance) - distance;
                wanted.min(room).max(branch.radius)
            } else {
                wanted
            };
            Arc2::circle(branch.at, radius)
        });
        let discs: Vec<Path2> = discs.map(|disc| Curve2::from(disc).into()).collect();
        let area = Region2::from_loops(&discs, FillRule::NonZero, tolerance)?.region;
        let area = area.difference(&around.kept_out, tolerance)?.region;
        // Nothing without something below it, and nothing thinner than a bead.
        let held = |area: Region2, below: &Region2, reach: f64| {
            if index == 0 || area.is_empty() {
                return Ok(area);
            }
            let mut ground = below.clone();
            if let Some(part) = index.checked_sub(1) {
                ground = ground.union(&sections[part], tolerance)?.region;
            }
            let ground = supporting.round(&ground, reach)?;
            Ok::<_, RegionError>(area.intersection(&ground, tolerance)?.region)
        };
        let reach = slope * layers[index].height() + ACCURACY;
        let wanted = area.clone();
        let area = held(area, &below, reach)?;
        let thin = 0.45 * bead;
        let area = supporting.round(&supporting.round(&area, -thin)?, thin)?;
        // The new round corners may be a little too close to the part.
        let area = area.difference(&around.kept_out, tolerance)?.region;
        let left = wanted.difference(&area, tolerance)?.region;
        missing = report(&mut supports.loose, index, &left, &missing, supporting)?;
        // The lines of a roof reach from tip to tip, but not from the side of the part, where no tip is.
        let roof = if index == 0 || roof.is_empty() {
            roof
        } else {
            let ground = supporting.round(&below, apart)?;
            let ground = ground.union(&sections[index - 1], tolerance)?.region;
            roof.intersection(&ground, tolerance)?.region
        };
        let area = area.union(&roof, tolerance)?.region;
        below.clone_from(&area);
        supports.layers[index] = Support {
            area,
            roof,
            low: Region2::EMPTY,
        };
    }
    Ok(supports)
}

/// What is in the way of the branches, up to some layer.
fn obstacles(
    supporting: &Supporting,
    highest: usize,
    tip: f64,
    slope: f64,
    go_on: &mut impl FnMut() -> bool,
) -> Result<Vec<Obstacles>, RegionError> {
    let Supporting {
        sections,
        layers,
        process,
        tolerance,
        ..
    } = *supporting;
    // Below what hangs, a tip is closer to the part. Then it goes away from it.
    let least = supporting.least();
    let locator = |region: &Region2| Locator::new(Outline::new(region, ACCURACY));
    let last = supporting.beside(highest).end;
    if !go_on() {
        return Ok(Vec::new());
    }
    let grown = parallel::map(last, |index| {
        let section = &sections[index];
        // A whole tip has room everywhere, or what is left of it could not hold up the rest.
        let least = supporting.round(section, least)?;
        let blocked = supporting.round(&least, tip)?;
        let strong = supporting.round(section, process.support_distance_mm + STAND)?;
        Ok::<_, RegionError>([least, blocked, strong])
    })?;
    let united = |near: &[[Region2; 3]], which: usize| {
        let mut all = Region2::EMPTY;
        for regions in near {
            all = all.union(&regions[which], tolerance)?.region;
        }
        Ok::<_, RegionError>(all)
    };
    let (mut trapped, mut lost) = (Region2::EMPTY, Region2::EMPTY);
    let mut narrow = Region2::EMPTY;
    let mut found = Vec::with_capacity(highest + 1);
    for index in 0..=highest {
        if !go_on() {
            return Ok(Vec::new());
        }
        let near = supporting.beside(index);
        let blocked = united(&grown[near.clone()], 1)?;
        let strong = united(&grown[near.clone()], 2)?;
        let mut floor = Region2::EMPTY;
        if index == 0 {
            (trapped, lost) = (blocked.clone(), blocked);
            narrow = strong;
        } else {
            let step = USED * slope * layers[index - 1].height();
            let higher = |area: &Region2, blocked: &Region2| {
                let still = supporting.round(area, -step)?;
                Ok::<_, RegionError>(still.union(blocked, tolerance)?.region)
            };
            narrow = higher(&narrow, &strong)?;
            let is_same = trapped == lost;
            trapped = higher(&trapped, &blocked)?;
            lost = if is_same {
                trapped.clone()
            } else {
                higher(&lost, &blocked)?
            };
            if let Some(top) = index.checked_sub(1) {
                floor = sections[top].difference(&blocked, tolerance)?.region;
            }
            if !floor.is_empty() {
                let base = index.saturating_sub(1 + drop_of(layers[index].height()));
                let wide = supporting.round(&sections[base], -STAND)?;
                floor = floor.intersection(&wide, tolerance)?.region;
                lost = lost.difference(&floor, tolerance)?.region;
            }
        }
        found.push(Obstacles {
            near: sections[near.clone()].iter().map(locator).collect(),
            kept_out: united(&grown[near], 0)?,
            narrow: locator(&narrow),
            trapped: locator(&trapped),
            lost: locator(&lost),
            floor: locator(&floor),
        });
    }
    Ok(found)
}

/// Number of layers that a place for a branch may go down from its middle to its side.
fn drop_of(height: f64) -> usize {
    (STAND / height).ceil() as usize
}

impl Obstacles {
    /// Distance from a point to the part, at most `reach`.
    fn room(&self, at: Point2, reach: f64) -> f64 {
        let distances = self.near.iter().filter_map(|near| near.distance(at, reach));
        distances.fold(reach, f64::min)
    }

    /// From where a goal cannot be reached.
    fn closed(&self, goal: Goal) -> &Locator {
        match goal {
            Goal::Roomy => &self.narrow,
            Goal::Bed => &self.trapped,
            Goal::Part => &self.lost,
        }
    }

    /// The place where the tip for a point starts, and the best goal that it reaches.
    fn start(&self, at: Point2, reach: f64) -> Option<(Point2, Goal)> {
        let mut goals = [Goal::Roomy, Goal::Bed, Goal::Part].into_iter();
        goals.find_map(|goal| Some((outside(self.closed(goal), at, reach)?, goal)))
    }

    /// The best goal that can be reached from a place where this one can.
    fn best(&self, at: Point2, goal: Goal) -> Goal {
        let is_roomy = goal == Goal::Bed && self.narrow.locate(at) == Location::Outside;
        if is_roomy { Goal::Roomy } else { goal }
    }

    /// For how many more layers something goes on that stands on the part here.
    fn stands(&self, at: Point2, goal: Goal) -> Option<usize> {
        let is_here = goal == Goal::Part && self.floor.locate(at) != Location::Outside;
        is_here.then_some(usize::MAX)
    }
}

/// The nearest point outside of an area, or `None` if it is more than `reach` away.
fn outside(area: &Locator, at: Point2, reach: f64) -> Option<Point2> {
    /// How far outside of the boundary it is, in mm. Closer places count as on it.
    const BEYOND: f64 = 2.5 * ACCURACY;
    if area.locate(at) == Location::Outside {
        return Some(at);
    }
    let nearest = area.nearest(at, reach)?;
    let away = (nearest - at).normalized();
    let directions = match away {
        Some(away) => vec![away],
        // On the boundary itself, where the way out is not known.
        None => vec![Vec2::X, Vec2::Y, -Vec2::X, -Vec2::Y],
    };
    // On the boundary, rounding decides on which side a point is.
    let directions = directions.into_iter().flat_map(|away| [away, -away]);
    let mut places = directions.map(|away| nearest + away * BEYOND);
    places.find(|&place| area.locate(place) == Location::Outside)
}

/// How branches go down by a layer.
struct Way {
    /// The largest movement in this layer, in mm.
    step: f64,
    /// Height of the layer, in mm.
    height: f64,
    /// The largest movement down to the bed, in mm.
    left: f64,
    /// Distance from the middle of a tip to the part where there is room, in mm.
    clearance: f64,
}

/// The branches one layer lower. Each branch gets the position of the one below it.
fn lowered(branches: &mut [Branch], around: &Obstacles, way: &Way) -> Vec<Branch> {
    let partners = partners(branches, 2.0 * way.left);
    let mut is_done = vec![false; branches.len()];
    let mut lowered = Vec::with_capacity(branches.len());
    for index in 0..branches.len() {
        if std::mem::replace(&mut is_done[index], true) {
            continue;
        }
        let branch = branches[index];
        let mut next = Branch {
            length: branch.length + way.height,
            below: None,
            ..branch
        };
        if let Some(left) = branch.stands {
            // What is inside of the part is cut off later.
            let left = left.min(drop_of(way.height));
            if left > 0 {
                next.stands = Some(left - 1);
                branches[index].below = Some(lowered.len());
                lowered.push(next);
            }
            continue;
        }
        let area = around.closed(next.goal);
        let is_open = |place: Point2| area.locate(place) == Location::Outside;
        let limited = |wanted: Vec2| {
            let length = wanted.norm();
            branch.at + wanted * (way.step / length.max(way.step))
        };
        let mut joined = None;
        let mut tries = Vec::new();
        // To where it has room, first for a tip and later for its size.
        let away = |clearance: f64| {
            let near = around.near.iter().filter_map(|near| {
                let place = near.nearest(branch.at, clearance)?;
                Some((place.distance(branch.at), place))
            });
            let (distance, place) = near.min_by(|a, b| a.0.total_cmp(&b.0))?;
            let away = (branch.at - place).normalized()?;
            Some(limited(away * (clearance - distance)))
        };
        tries.extend(away(way.clearance));
        if let Some(partner) = partners[index] {
            let other = branches[partner];
            let between = other.at - branch.at;
            let middle = branch.at + between / 2.0;
            // They become one where both can go.
            let is_mutual = partners[partner] == Some(index) && !is_done[partner];
            if is_mutual && between.norm() <= way.step && is_open(middle) {
                is_done[partner] = true;
                joined = Some(partner);
                next.radius = next.radius.max(other.radius);
                next.length = next.length.max(other.length + way.height);
                next.spread = next.spread.max(other.spread) + between.norm() / 2.0;
                tries.insert(0, middle);
            } else {
                tries.push(limited(between / 2.0));
            }
        } else {
            tries.extend(away(way.clearance + branch.radius));
        }
        tries.push(branch.at);
        let place = tries.iter().copied().find(|&place| is_open(place));
        // The part of the movement that is not used otherwise is for rounding here.
        let place = place.or_else(|| outside(area, branch.at, way.step / USED));
        // Rounding can still close the way, or the best one. Then another one is good enough, and even leaning a little more
        // is better than a branch that ends in the air.
        let place = place.or_else(|| {
            let goals = [Goal::Bed, Goal::Part];
            let mut goals = goals.into_iter().filter(|goal| *goal >= branch.goal);
            goals.find_map(|goal| {
                let area = around.closed(goal);
                let open = tries.iter().copied();
                let mut open = open.filter(|&place| area.locate(place) == Location::Outside);
                let place = open
                    .next()
                    .or_else(|| outside(area, branch.at, 2.0 * way.step))?;
                next.goal = goal;
                Some(place)
            })
        });
        let Some(place) = place else {
            // What is above it is removed later.
            continue;
        };
        next.at = place;
        next.goal = around.best(place, next.goal);
        next.stands = around.stands(place, next.goal);
        for from in [Some(index), joined].into_iter().flatten() {
            branches[from].below = Some(lowered.len());
        }
        lowered.push(next);
    }
    lowered
}

/// The nearest other branch that each one could join before `reach` mm sideways are used up.
fn partners(branches: &[Branch], reach: f64) -> Vec<Option<usize>> {
    let mut order: Vec<usize> = (0..branches.len()).collect();
    order.sort_by(|&a, &b| branches[a].at.x.total_cmp(&branches[b].at.x));
    let mut partners = vec![None; branches.len()];
    for (position, &index) in order.iter().enumerate() {
        let branch = &branches[index];
        if branch.stands.is_some() {
            continue;
        }
        let mut nearest = reach.min(2.0 * MOST_SPREAD);
        let mut look = |other: usize| {
            let candidate = &branches[other];
            if (candidate.at.x - branch.at.x).abs() >= nearest {
                return false;
            }
            let distance = candidate.at.distance(branch.at);
            let spread = distance / 2.0 + branch.spread.max(candidate.spread);
            if distance < nearest && spread <= MOST_SPREAD && is_alike(candidate, branch) {
                nearest = distance;
                partners[index] = Some(other);
            }
            true
        };
        for &other in &order[position + 1..] {
            if !look(other) {
                break;
            }
        }
        for &other in order[..position].iter().rev() {
            if !look(other) {
                break;
            }
        }
    }
    partners
}

/// Whether two branches can become one.
fn is_alike(one: &Branch, other: &Branch) -> bool {
    one.goal == other.goal && one.stands.is_none() && other.stands.is_none()
}

/// Places in an area for tips: along its boundary, because corners hang most, and then inside.
fn places(area: &Region2, apart: f64) -> Vec<Point2> {
    const COARSE: f64 = 0.05;
    let mut places = Vec::new();
    for path in area.loops() {
        let corners = path.flatten(COARSE);
        for sides in corners.windows(2) {
            let pieces = (sides[0].distance(sides[1]) / apart).ceil().max(1.0);
            places.extend((0..pieces as usize).map(|piece| {
                let share = piece as f64 / pieces;
                sides[0].lerp(sides[1], share)
            }));
        }
    }
    let Some(bounds) = area.bounds(COARSE) else {
        return places;
    };
    let locator = Locator::new(Outline::new(area, COARSE));
    let (min, max) = (bounds.min(), bounds.max());
    // The same places for all layers.
    let range = |min: f64, max: f64| (min / apart).ceil() as i64..=(max / apart).floor() as i64;
    for row in range(min.y, max.y) {
        for column in range(min.x, max.x) {
            let place = Point2::new(column as f64 * apart, row as f64 * apart);
            if locator.locate(place) == Location::Inside {
                places.push(place);
            }
        }
    }
    places
}

/// The points that are held up, to keep a distance between them. Each layer has its own, because each one adds a strip to
/// a slope that something must hold up.
struct Tips {
    apart: f64,
    cells: HashMap<[i64; 2], Vec<Point2>>,
}

impl Tips {
    fn new(apart: f64) -> Self {
        Self {
            apart,
            cells: HashMap::new(),
        }
    }

    fn cell(&self, place: Point2) -> [i64; 2] {
        [place.x, place.y].map(|value| (value / self.apart).floor() as i64)
    }

    fn is_free(&self, place: Point2) -> bool {
        let [x, y] = self.cell(place);
        let around = (0..9).map(|i| [x + i % 3 - 1, y + i / 3 - 1]);
        let mut near = around.filter_map(|cell| self.cells.get(&cell)).flatten();
        // A little less, so that points exactly this far apart are both used.
        near.all(|other| other.distance(place) > 0.999 * self.apart)
    }

    fn add(&mut self, place: Point2) {
        let cell = self.cell(place);
        self.cells.entry(cell).or_default().push(place);
    }
}

#[cfg(test)]
mod tests {
    use slicerin_cam::planar::Layer;
    use slicerin_kernel::Tolerance;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::plan::testing::rectangle;
    use crate::settings::{ProcessSettings, SupportStyle};

    const HEIGHT: f64 = 0.2;

    fn grown(sections: &[Region2], process: &ProcessSettings) -> Vec<Support> {
        let layer = |index: usize| Layer {
            bottom: index as f64 * HEIGHT,
            top: (index + 1) as f64 * HEIGHT,
        };
        let layers: Vec<Layer> = (0..sections.len()).map(layer).collect();
        let supporting = Supporting {
            sections,
            layers: &layers,
            process,
            chosen: None,
            tolerance: &Tolerance::default(),
        };
        branches(&supporting, || true).unwrap().layers
    }

    fn organic() -> ProcessSettings {
        ProcessSettings {
            supports: true,
            support_style: SupportStyle::Organic,
            support_air_mm: HEIGHT,
            ..ProcessSettings::default()
        }
    }

    /// Checks what must hold for all branches: they do not touch the part, everything stands on something, and they are
    /// right below what hangs.
    fn check(sections: &[Region2], supports: &[Support], process: &ProcessSettings) {
        let tolerance = &Tolerance::default();
        let round = |region: &Region2, distance: f64| {
            let moved = region.offset(distance, crate::support::ROUND, tolerance);
            moved.unwrap().region
        };
        let slope = libm::tan(process.support_branch_angle_deg.to_radians());
        for (index, support) in supports.iter().enumerate() {
            // A gap is as high as a layer.
            let near = index..(index + 2).min(sections.len());
            for section in &sections[near] {
                let beside = round(section, process.bead_width_mm / 2.0 - 0.02);
                let touching = beside.intersection(&support.area, tolerance);
                assert!(touching.unwrap().region.area(1e-3) < 1e-3, "layer {index}");
            }
            let Some(below) = index.checked_sub(1) else {
                continue;
            };
            // Rounded corners of the opening are a little outside.
            let mut ground = supports[below].area.clone();
            if let Some(part) = index.checked_sub(1) {
                ground = ground.union(&sections[part], tolerance).unwrap().region;
            }
            let ground = round(&ground, slope * HEIGHT + 0.05);
            let branches = support.area.difference(&support.roof, tolerance);
            let hanging = branches.unwrap().region.difference(&ground, tolerance);
            assert!(hanging.unwrap().region.area(1e-3) < 1e-3, "layer {index}");
        }
    }

    fn volume(supports: &[Support]) -> f64 {
        supports
            .iter()
            .map(|support| support.area.area(1e-3) * HEIGHT)
            .sum()
    }

    #[test]
    fn branches_join_below_a_table() {
        let leg = rectangle((0.0, 0.0), (4.0, 20.0));
        let top = rectangle((0.0, 0.0), (24.0, 20.0));
        let mut sections = vec![leg; 100];
        sections.extend(vec![top; 3]);
        let process = organic();
        let supports = grown(&sections, &process);
        check(&sections, &supports, &process);
        let count = |index: usize| supports[index].area.parts().len();
        // Many tips under the roof, and few trunks on the bed.
        assert!(!supports[98].roof.is_empty() && supports[99].area.is_empty());
        assert!(count(95) > 20, "{}", count(95));
        assert!((1..=6).contains(&count(0)), "{}", count(0));
        // The tips reach the edges of the table.
        let bounds = supports[96].area.bounds(1e-3).unwrap();
        assert!(bounds.max().x > 23.0 && bounds.min().x > 4.15, "{bounds:?}");
        // The sheets would need all of the space below the table.
        assert!(volume(&supports) < 0.4 * 20.0 * 20.0 * 20.0);
    }

    #[test]
    fn a_branch_goes_around_the_part() {
        // An arm far above a plate that lies on the bed.
        let plate = rectangle((-6.0, -6.0), (6.0, 6.0));
        let post = rectangle((-6.0, -1.0), (-4.0, 1.0));
        let arm = rectangle((-6.0, -1.0), (5.0, 1.0));
        let mut sections = vec![plate; 15];
        sections.extend(vec![post; 80]);
        sections.extend(vec![arm; 5]);
        let process = organic();
        let supports = grown(&sections, &process);
        check(&sections, &supports, &process);
        // It reaches the bed beside the plate, and is strong all the way.
        for support in &supports[..50] {
            assert!(support.area.area(1e-3) > 3.0, "{}", support.area.area(1e-3));
        }
    }

    #[test]
    fn a_branch_stands_on_the_part_if_there_is_no_other_way() {
        // An arm inside of a box without a lid.
        let floor = rectangle((-10.0, -10.0), (10.0, 10.0));
        let hollow = rectangle((-8.0, -8.0), (8.0, 8.0));
        let walls = floor
            .difference(&hollow, &Tolerance::default())
            .unwrap()
            .region;
        let arm = rectangle((-10.0, -2.0), (0.0, 2.0));
        let with_arm = walls.union(&arm, &Tolerance::default()).unwrap().region;
        let mut sections = vec![floor; 5];
        sections.extend(vec![walls; 30]);
        sections.extend(vec![with_arm; 5]);
        let process = organic();
        let supports = grown(&sections, &process);
        check(&sections, &supports, &process);
        assert!(supports[..5].iter().all(|support| support.area.is_empty()));
        assert!(
            supports[5..34]
                .iter()
                .all(|support| !support.area.is_empty())
        );
    }

    /// The part of what hangs in a layer that is over a support or the part at most some mm away.
    fn held(
        sections: &[Region2],
        supports: &[Support],
        process: &ProcessSettings,
        reach: f64,
    ) -> f64 {
        let tolerance = &Tolerance::default();
        let gap = 1;
        let slope = libm::tan(process.support_angle_deg.to_radians());
        let round = |region: &Region2, distance: f64| {
            let moved = region.offset(distance, crate::support::ROUND, tolerance);
            moved.unwrap().region
        };
        let (mut all, mut good) = (0.0, 0.0);
        for index in gap + 1..sections.len() {
            let safe = round(&sections[index - 1], slope * HEIGHT);
            let hanging = sections[index].difference(&safe, tolerance).unwrap().region;
            // Tips on a slope are some layers apart.
            let mut around = Region2::EMPTY;
            let layers = (reach / HEIGHT) as usize;
            let own = index - gap - 1;
            let near = own.saturating_sub(layers)..(own + layers + 1).min(supports.len());
            for support in &supports[near] {
                around = around.union(&support.area, tolerance).unwrap().region;
            }
            let held = hanging.intersection(&round(&around, reach), tolerance);
            all += hanging.area(1e-3);
            good += held.unwrap().region.area(1e-3);
        }
        good / all
    }

    #[test]
    fn tips_are_right_below_a_slope() {
        // Each layer is 0.4 mm longer: 63° from the vertical.
        let sections: Vec<_> = (0..60)
            .map(|index| rectangle((0.0, 0.0), (5.0 + 0.4 * f64::from(index), 15.0)))
            .collect();
        let process = organic();
        let supports = grown(&sections, &process);
        check(&sections, &supports, &process);
        let gap = 1;
        // Where a branch starts, it is below the strip of the layer that it holds up, or nothing is.
        let tolerance = &Tolerance::default();
        let mut starts = 0;
        for index in 5..58 - gap {
            let strip = sections[index + gap + 1]
                .difference(&sections[index + gap], tolerance)
                .unwrap()
                .region;
            let below = strip
                .intersection(&supports[index].area, tolerance)
                .unwrap();
            starts += usize::from(below.region.area(1e-3) > 0.05);
        }
        assert!(starts >= 6, "{starts}");
        let share = held(&sections, &supports, &process, 1.6);
        assert!(share > 0.95, "{share}");
    }

    #[test]
    fn nothing_starts_in_the_air_or_on_an_edge() {
        // An arm over a pin that is too narrow to stand on, inside of walls that close the way to the bed.
        let tolerance = &Tolerance::default();
        let floor = rectangle((-10.0, -10.0), (10.0, 10.0));
        let hollow = rectangle((-8.0, -8.0), (8.0, 8.0));
        let walls = floor.difference(&hollow, tolerance).unwrap().region;
        let pin = rectangle((-3.0, -0.5), (-2.0, 0.5));
        let with_pin = walls.union(&pin, tolerance).unwrap().region;
        let arm = rectangle((-10.0, -2.0), (0.0, 2.0));
        let with_arm = walls.union(&arm, tolerance).unwrap().region;
        let mut sections = vec![floor; 5];
        sections.extend(vec![with_pin; 20]);
        sections.extend(vec![walls; 20]);
        sections.extend(vec![with_arm; 5]);
        let process = organic();
        let supports = grown(&sections, &process);
        check(&sections, &supports, &process);
        // What stands on the floor is wide.
        for part in supports[5].area.parts() {
            let area = Region2::from(part.clone()).area(1e-3);
            assert!(area > 3.0, "{area}");
        }
        assert!(held(&sections, &supports, &process, 1.6) > 0.9);
    }
}

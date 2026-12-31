//! What to print in one layer.

use std::cell::RefCell;
use std::f64::consts::FRAC_PI_4;

use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::{Diagnostic, DiagnosticCode, Evidence, FloatingPiece};
use slicerin_cam::planar::Layer;
use slicerin_kernel::{
    Bounds2, Curve as _, Curve2, FillRule, Join, Line, Location, Locator, Outline, Path2, Point2,
    Region2, RegionError, Rotation2, Tolerance,
};
use slicerin_motion::Role;

use crate::bead::Bead;
use crate::bridge;
use crate::continuous;
use crate::infill::{self, Chain};
use crate::plan::Preparation;
use crate::route::{Room, Task};
use crate::settings::{FdmSettings, InfillPattern, SolidPattern, SupportStyle};
use crate::support::{Loose, Support};
use crate::surfaces::{self, Common};
use crate::walls::{self, Beads, Stroke};

/// Accuracy of areas that are only compared, in mm².
const AREA_ACCURACY: f64 = 1e-4;

/// What to print in a layer, before it has an order.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LayerPlan {
    pub(crate) islands: Vec<IslandPlan>,
    pub(crate) supports: Vec<Task>,
    /// Those with thinner beads, right below the next layer of the parts. They come before all others.
    pub(crate) low_supports: Vec<Task>,
    /// Lines between the supports and the parts.
    pub(crate) ties: Vec<Task>,
    /// Lines around everything, in this order.
    pub(crate) skirt: Vec<Task>,
    pub(crate) diagnostics: Vec<Diagnostic>,
}

/// What to print in a connected part of a layer.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub(crate) struct IslandPlan {
    /// Groups that must keep their order.
    pub tasks: Vec<Vec<Task>>,
    pub room: Room,
}

impl IslandPlan {
    /// Distance from a point to where the island may start.
    pub fn distance(&self, from: Point2) -> f64 {
        let paths = self.tasks.iter().flatten().map(|task| &task.path);
        let distances = paths.map(|path| from.distance(path.start()));
        distances.fold(f64::INFINITY, f64::min)
    }
}

/// Plans layers one by one. Neighbouring layers share part of the work.
pub(crate) struct LayerPlanner<'a> {
    settings: &'a FdmSettings,
    tolerance: &'a Tolerance,
    layers: &'a [Layer],
    sections: &'a [Region2],
    supports: &'a [Support],
    loose: &'a [Loose],
    common: Common<'a>,
    diagnostics: RefCell<Vec<Diagnostic>>,
}

/// The part of the supports of a layer with beads of the same height.
struct SheetPart<'a> {
    area: &'a Region2,
    roof: &'a Region2,
    /// Whether its beads are thinner than the layer.
    is_low: bool,
}

/// What to print in a connected part of a layer.
#[derive(Default)]
struct Island {
    /// From the innermost to the outermost.
    walls: Vec<Region2>,
    strokes: Vec<Stroke>,
    bridges: Vec<Chain>,
    solid: Vec<Chain>,
    sparse: Vec<Chain>,
    room: Room,
}

impl<'a> LayerPlanner<'a> {
    pub fn new(preparation: &'a Preparation) -> Self {
        Self {
            settings: &preparation.settings,
            tolerance: &preparation.tolerance,
            layers: &preparation.layers,
            sections: &preparation.sections,
            supports: &preparation.supports,
            loose: &preparation.loose,
            common: Common::new(&preparation.sections, &preparation.tolerance),
            diagnostics: RefCell::default(),
        }
    }

    pub fn layer(&self, index: usize) -> Result<LayerPlan, RegionError> {
        let section = &self.sections[index];
        let bead = Bead {
            width: self.settings.process.bead_width_mm,
            // Not the difference of two heights, whose rounding could make a bead higher than wide.
            height: self.settings.layer_heights().of(index),
        };
        let covered = self.covered(index)?;
        let parts = section.parts().iter().cloned().map(Region2::from);
        let islands = parts.map(|part| self.island(index, &part, &covered, bead));
        let mut islands = islands.collect::<Result<Vec<_>, _>>()?;
        islands.retain(|island| !island.is_empty());
        let [supports, low_supports] = self.support(index, bead)?;
        let mut skirt = Vec::new();
        if index == 0 && !(islands.is_empty() && supports.is_empty() && low_supports.is_empty()) {
            let base = section
                .union(&self.supports[0].area, self.tolerance)?
                .region;
            skirt = self.skirt(&base, bead)?;
        }
        let task = |Chain { path, bead, widths }| Task {
            path,
            bead,
            widths,
            role: Role::Support,
            is_loop: false,
        };
        let islands = islands.into_iter().map(|island| island.plan(bead));
        let mut islands: Vec<_> = islands.collect();
        let mut supports: Vec<_> = supports.into_iter().map(task).collect();
        let ties: Vec<_> = self.ties(index, bead)?.into_iter().map(task).collect();
        let mut low_supports: Vec<_> = low_supports.into_iter().map(task).collect();
        if self.settings.machine.has_beziers() {
            let tasks = islands.iter_mut().flat_map(|island| &mut island.tasks);
            let tasks = tasks.flatten().chain(&mut supports);
            let tasks = tasks.chain(&mut low_supports).chain(&mut skirt);
            // The widths of the others belong to their joints.
            for task in tasks.filter(|task| task.widths.is_empty()) {
                let fitted = task
                    .path
                    .with_beziers(self.settings.process.arc_tolerance_mm);
                task.path = fitted.path;
            }
        }
        let loose = self.loose.iter().filter(|loose| loose.layer == index);
        let loose =
            loose.map(|loose| Diagnostic::new(DiagnosticCode::LooseSupport, index, loose.at));
        self.diagnostics.borrow_mut().extend(loose);
        Ok(LayerPlan {
            islands,
            supports,
            low_supports,
            ties,
            skirt,
            diagnostics: self.diagnostics.take(),
        })
    }

    /// The lines of the supports of a layer, first those as high as the layer and then the thinner ones.
    fn support(&self, index: usize, bead: Bead) -> Result<[Vec<Chain>; 2], RegionError> {
        let Support { area, roof, low } = &self.supports[index];
        if low.is_empty() {
            return Ok([
                self.support_lines(index, area, roof, bead, false)?,
                Vec::new(),
            ]);
        }
        let high = area.difference(low, self.tolerance)?.region;
        let roofs = [
            roof.difference(low, self.tolerance)?.region,
            roof.intersection(low, self.tolerance)?.region,
        ];
        let thinner = Bead {
            height: bead.height - self.settings.process.support_air_mm,
            ..bead
        };
        Ok([
            self.support_lines(index, &high, &roofs[0], bead, false)?,
            self.support_lines(index, low, &roofs[1], thinner, true)?,
        ])
    }

    /// Branches have two walls and are hollow, but for their feet and where they become thin.
    fn support_lines(
        &self,
        index: usize,
        area: &Region2,
        roof: &Region2,
        bead: Bead,
        is_low: bool,
    ) -> Result<Vec<Chain>, RegionError> {
        /// Part of a roof that is filled. Every bead above touches some line, and they can still be pulled off.
        const DENSITY: f64 = 0.7;
        const WALLS: usize = 2;
        let process = &self.settings.process;
        let top = self.layers[index].top;
        let lines = |area: &Region2, density: f64, direction: Rotation2| {
            if area.is_empty() {
                return Ok::<_, RegionError>(Vec::new());
            }
            let how = (InfillPattern::Lines, density);
            // The distance between lines depends on the height of the bead, but they must lie on those below.
            let usual = Bead {
                height: process.layer_height_mm,
                ..bead
            };
            let mut lines = infill::sparse(area, how, top, direction, usual, self.tolerance)?;
            for line in &mut lines {
                line.bead = bead;
            }
            Ok(lines)
        };
        let dense = DENSITY.max(process.support_density);
        if process.support_style == SupportStyle::Lines {
            let part = SheetPart { area, roof, is_low };
            return self.sheets(index, part, dense, bead, lines);
        }
        let mut chains = lines(roof, dense, Rotation2::QUARTER_TURN)?;
        let others = if roof.is_empty() {
            area.clone()
        } else {
            area.difference(roof, self.tolerance)?.region
        };
        let mut level = others.offset(-bead.width / 2.0, Join::Round, self.tolerance)?;
        for wall in 0.. {
            if wall == 1 && index > 0 {
                // Lines reach from wall to wall over the hollow layer below. Rings would hang in it.
                let filled = self.under_an_edge(index, &level.region)?;
                if !filled.is_empty() {
                    let inside = filled.offset(bead.width / 2.0, Join::Round, self.tolerance)?;
                    chains.extend(lines(&inside.region, 1.0, Rotation2::IDENTITY)?);
                    level.region = level.region.difference(&filled, self.tolerance)?.region;
                }
            }
            if wall == WALLS && index > 0 {
                break;
            }
            let loops = level.region.loops();
            // A shorter one is only a dot.
            let loops = loops.filter(|path| path.length(self.tolerance.fit) > bead.width);
            chains.extend(loops.map(|path| Chain::new(path.clone(), bead)));
            if level.region.is_empty() {
                break;
            }
            let inner = level
                .region
                .offset(-bead.spacing(), Join::Round, self.tolerance);
            level = inner?;
        }
        Ok(chains)
    }

    /// The parts of the inside of branches that must be filled, because the wall of the next layer would lie on air there.
    fn under_an_edge(&self, index: usize, inside: &Region2) -> Result<Region2, RegionError> {
        let Some(next) = self.supports.get(index + 1) else {
            return Ok(Region2::EMPTY);
        };
        let mut filled = Vec::new();
        for part in inside.parts().iter().cloned().map(Region2::from) {
            let covered = part.intersection(&next.area, self.tolerance)?.region;
            let open = part.difference(&next.area, self.tolerance)?.region;
            if !covered.is_empty() && !open.is_empty() {
                filled.extend(part.loops().cloned());
            }
        }
        Ok(Region2::from_loops(&filled, FillRule::NonZero, self.tolerance)?.region)
    }

    /// At regular heights, a line from each support to the nearest place of the outline of the parts. Both are printed
    /// before, so that its ends hold.
    ///
    /// # References
    ///
    /// - [Nearest neighbour search](https://en.wikipedia.org/wiki/Nearest_neighbor_search)
    fn ties(&self, index: usize, bead: Bead) -> Result<Vec<Chain>, RegionError> {
        /// The longest line, in mm. Longer ones would sink before they reach the part.
        const LONGEST: f64 = 15.0;
        /// Distance between the places from which a line may start, in mm.
        const SPACING: f64 = 0.5;
        let process = &self.settings.process;
        let (layer, section) = (&self.layers[index], &self.sections[index]);
        let number = |height: f64| (height / process.support_tie_height_mm + 1e-9).floor();
        let is_here = index > 0 && number(layer.top) > number(layer.bottom);
        if !process.support_ties || !is_here || section.is_empty() {
            return Ok(Vec::new());
        }
        let Support { area, low, .. } = &self.supports[index];
        // The highest beads are thinner, so a line would not touch them.
        let area = area.difference(low, self.tolerance)?.region;
        let outline = Locator::new(Outline::new(section, self.tolerance.fit));
        let mut ties = Vec::new();
        for part in area.parts() {
            let corners = part.loops().map(|path| path.flatten(self.tolerance.fit));
            let sides: Vec<[Point2; 2]> = corners
                .flat_map(|corners| {
                    let sides = corners.windows(2).map(|side| [side[0], side[1]]);
                    sides.collect::<Vec<_>>()
                })
                .collect();
            let places = sides.iter().flat_map(|&[start, end]| {
                let count = (start.distance(end) / SPACING).ceil().max(1.0) as usize;
                (0..count).map(move |index| start.lerp(end, index as f64 / count as f64))
            });
            let mut nearest: Option<(f64, Point2, Point2)> = None;
            for place in places {
                let reach = nearest.map_or(LONGEST, |(distance, ..)| distance);
                if let Some(end) = outline.nearest(place, reach) {
                    nearest = Some((place.distance(end), place, end));
                }
            }
            let Some((_, start, end)) = nearest else {
                continue;
            };
            let Some(along) = (end - start).normalized() else {
                continue; // They touch already.
            };
            // From the middle of the wall of the support to the outer side of that of the part.
            let start = start - along * (bead.width / 2.0);
            ties.push(Chain::new(Curve2::from(Line::new(start, end)).into(), bead));
        }
        Ok(ties)
    }

    /// Straight lines with a wall around them, so that no end is in the air, and closer lines across them below what hangs.
    fn sheets(
        &self,
        index: usize,
        part: SheetPart,
        dense: f64,
        bead: Bead,
        lines: impl Fn(&Region2, f64, Rotation2) -> Result<Vec<Chain>, RegionError>,
    ) -> Result<Vec<Chain>, RegionError> {
        let SheetPart { area, roof, is_low } = part;
        let offset = |area: &Region2, distance: f64| {
            let moved = area.offset(distance, Join::Round, self.tolerance);
            moved.map(|resolved| resolved.region)
        };
        let difference = |area: &Region2, other: &Region2| {
            let left = area.difference(other, self.tolerance);
            left.map(|resolved| resolved.region)
        };
        // The ends of the lines are on the wall.
        let within = |area: &Region2| offset(area, -0.75 * bead.width);
        let density = self.settings.process.support_density;
        let sheets = |area: &Region2| {
            let usual = Bead {
                height: self.settings.process.layer_height_mm,
                ..bead
            };
            let spacing = usual.spacing() / density;
            infill::straight(area, spacing, bead, self.tolerance)
        };

        let mut chains = Vec::new();
        let (roof, inside) = if is_low {
            // They are between others, or stand on their own.
            (roof.clone(), area.clone())
        } else {
            for part in area.parts().iter().cloned().map(Region2::from) {
                let wall = offset(&part, -bead.width / 2.0)?;
                if wall.is_empty() {
                    chains.extend(lines(&part, dense, Rotation2::QUARTER_TURN)?);
                }
                chains.extend(wall.loops().map(|path| Chain::new(path.clone(), bead)));
            }
            let inside = within(area)?;
            let roof = roof.intersection(&inside, self.tolerance)?.region;
            (roof, inside)
        };
        let mut across = lines(&roof, dense, Rotation2::QUARTER_TURN)?;
        if let Some(below) = index.checked_sub(1).filter(|_| !across.is_empty()) {
            // A short line between the sheets would lie on nothing.
            let support = &self.supports[below];
            let wall = difference(&support.area, &offset(&support.area, -bead.width)?)?;
            let others = sheets(&difference(&within(&support.area)?, &support.roof)?);
            let ground = [&support.roof, &self.sections[below], &wall];
            across.retain(|chain| self.lies_on(&chain.path, &others, ground));
        }
        chains.extend(across);
        chains.extend(sheets(&difference(&inside, &roof)?));
        Ok(chains)
    }

    /// Whether a line crosses others of the layer below, or is over one of some areas of it.
    fn lies_on(&self, path: &Path2, lines: &[Chain], areas: [&Region2; 3]) -> bool {
        /// Distance between the places where it is tried, in mm. Less than the width of a bead.
        const SPACING: f64 = 0.2;
        let tolerance = self.tolerance.fit;
        let places = path.curves().iter().flat_map(|curve| {
            let count = (curve.length(tolerance) / SPACING).ceil().max(1.0) as usize;
            (0..=count).map(move |index| curve.point(index as f64 / count as f64))
        });
        let places: Vec<Point2> = places.collect();
        let is_over = |area: &&Region2| {
            let outline = Outline::new(area, tolerance);
            let mut places = places.iter();
            places.any(|&place| outline.locate(place) != Location::Outside)
        };
        areas.iter().filter(|area| !area.is_empty()).any(is_over)
            || lines.iter().any(|line| {
                let reach = line.bead.width / 2.0;
                let near = line.path.bounds(tolerance).expanded(reach);
                let near = places
                    .iter()
                    .filter(|place| near.is_some_and(|near| near.contains(**place)));
                let mut curves = near
                    .flat_map(|place| line.path.curves().iter().map(move |curve| (place, curve)));
                curves.any(|(&place, curve)| {
                    // They are straight, or short connections.
                    let (start, end) = (curve.start(), curve.end());
                    let along = end - start;
                    let share = (place - start).dot(along) / along.norm_squared();
                    place.distance(start + along * share.clamp(0.0, 1.0)) <= reach
                })
            })
    }

    /// The area where the layers above and below hide this one.
    fn covered(&self, index: usize) -> Result<Region2, RegionError> {
        let process = &self.settings.process;
        if process.infill_density >= 1.0 {
            return Ok(Region2::EMPTY); // Everything is solid.
        }
        let (top, bottom) = (process.top_layers as usize, process.bottom_layers as usize);
        let count = self.sections.len();
        if top >= count - index || bottom > index {
            return Ok(Region2::EMPTY); // One of them is missing.
        }
        let above = self.common.of(index + 1..index + 1 + top)?;
        let below = self.common.of(index - bottom..index)?;
        self.common.forget_before(index - bottom);
        let common = match (above, below) {
            (Some(above), Some(below)) => Some(above.intersection(&below, self.tolerance)?.region),
            (Some(one), None) | (None, Some(one)) => Some(Region2::clone(&one)),
            (None, None) => None,
        };
        // Without solid layers, the layer itself is the limit.
        Ok(common.unwrap_or_else(|| self.sections[index].clone()))
    }

    fn island(
        &self,
        index: usize,
        part: &Region2,
        covered: &Region2,
        bead: Bead,
    ) -> Result<Island, RegionError> {
        let process = &self.settings.process;
        let beads = Beads {
            usual: bead,
            min_width: process.min_bead_width_mm,
        };
        let walls = walls::walls(part, process.walls, beads, self.tolerance)?;
        if process.walls > 0 {
            let nothing = Region2::EMPTY;
            let outer = walls.levels.first().unwrap_or(&nothing);
            self.report_thin(index, part, outer, &walls.strokes, beads)?;
        }
        let spacing = bead.spacing();
        let fill = surfaces::divide(&walls.inside, covered, spacing, self.tolerance)?;
        // The lines of each layer cross those of the one below.
        let direction = Rotation2::from_angle(FRAC_PI_4);
        let direction = if index.is_multiple_of(2) {
            direction
        } else {
            Rotation2::QUARTER_TURN * direction
        };
        let below = index.checked_sub(1).map(|below| &self.sections[below]);
        let mut solid = fill.solid;
        let mut bridges = Vec::new();
        if let Some(below) = below.filter(|_| !solid.is_empty()) {
            for bridge in bridge::bridges(&solid, below, bead.width, self.tolerance)? {
                let lines = infill::solid(&bridge.area, bridge.direction, bead, self.tolerance)?;
                bridges.extend(lines);
                solid = solid.difference(&bridge.area, self.tolerance)?.region;
            }
        }
        let accuracy = self.tolerance.fit;
        let room = Room {
            wall: Outline::new(walls.levels.first().unwrap_or(part), accuracy),
            inside: Outline::new(&walls.inside, accuracy),
            reach: bead.width + f64::from(process.walls) * spacing,
        };
        let how = (process.infill_pattern, process.infill_density);
        let fill_solid = match process.solid_infill_pattern {
            SolidPattern::Lines => infill::solid,
            SolidPattern::Continuous => continuous::solid,
        };
        let top = self.layers[index].top;
        let mut levels = walls.levels;
        levels.reverse();
        let island = Island {
            walls: levels,
            strokes: walls.strokes,
            bridges,
            solid: fill_solid(&solid, direction, bead, self.tolerance)?,
            sparse: infill::sparse(&fill.sparse, how, top, direction, bead, self.tolerance)?,
            room,
        };
        if let (Some(below), false) = (below, process.supports) {
            self.report_floating(index, part, below, !island.is_empty())?;
        }
        Ok(island)
    }

    /// Reports a part of a layer that touches nothing below.
    fn report_floating(
        &self,
        layer: usize,
        part: &Region2,
        below: &Region2,
        is_printed: bool,
    ) -> Result<(), RegionError> {
        // Most parts have some corner above the layer below, which is fast to find out.
        let outline = Outline::new(below, self.tolerance.chord);
        let mut starts = part.loops().map(Path2::start);
        if starts.any(|start| outline.locate(start) != Location::Outside) {
            return Ok(());
        }
        if part.intersection(below, self.tolerance)?.region.is_empty() {
            let floating = FloatingPiece {
                is_printed,
                joins: self.joins(layer, part)?,
            };
            let bounds = part.parts()[0].outer().bounds(self.tolerance.chord);
            self.diagnostics.borrow_mut().push(Diagnostic {
                floating: Some(floating),
                evidence: Some(Evidence::Floating {
                    area_mm2: part.area(AREA_ACCURACY),
                    bead_mm: self.settings.process.bead_width_mm,
                }),
                ..about(DiagnosticCode::Floating, layer, bounds)
            });
        }
        Ok(())
    }

    /// The first layer above where a piece of a layer is connected to another piece. It follows
    /// what lies on the piece from layer to layer.
    fn joins(&self, layer: usize, piece: &Region2) -> Result<Option<usize>, RegionError> {
        let touch = |a: &Region2, b: &Region2| -> Result<bool, RegionError> {
            let chord = self.tolerance.chord;
            let near = a.bounds(chord).zip(b.bounds(chord));
            if !near.is_some_and(|(a, b)| a.intersects(b)) {
                return Ok(false);
            }
            Ok(!a.intersection(b, self.tolerance)?.region.is_empty())
        };
        let parts = |layer: usize| {
            self.sections[layer]
                .parts()
                .iter()
                .cloned()
                .map(Region2::from)
        };
        let mut piece = piece.clone();
        let end = self
            .sections
            .len()
            .min(layer + 1 + FloatingPiece::LAYERS_AHEAD);
        for above in layer + 1..end {
            let mut others = Vec::new();
            for other in parts(above - 1) {
                if !touch(&other, &piece)? {
                    others.push(other);
                }
            }
            let mut grown = Region2::EMPTY;
            for part in parts(above) {
                if !touch(&part, &piece)? {
                    continue;
                }
                for other in &others {
                    if touch(&part, other)? {
                        return Ok(Some(above));
                    }
                }
                grown = grown.union(&part, self.tolerance)?.region;
            }
            if grown.is_empty() {
                break;
            }
            piece = grown;
        }
        Ok(None)
    }

    /// Reports where a part is narrower than a bead. A bead cannot reach the tip of a
    /// corner either, so only areas larger than the square of its width count.
    fn report_thin(
        &self,
        layer: usize,
        part: &Region2,
        outer: &Region2,
        strokes: &[Stroke],
        beads: Beads,
    ) -> Result<(), RegionError> {
        let bead = beads.usual;
        let reach = bead.width / 2.0 + self.tolerance.fit;
        let printed = outer.offset(reach, Join::Round, self.tolerance)?.region;
        let missing = part.difference(&printed, self.tolerance)?.region;
        for thin in missing.parts() {
            let outline = Outline::new(&thin.clone().into(), self.tolerance.chord);
            let is_there = |stroke: &Stroke| {
                let mut curves = stroke.path.curves().iter();
                curves.any(|curve| outline.locate(curve.point(0.5)) != Location::Outside)
            };
            if strokes.iter().any(is_there) {
                continue;
            }
            let place = Region2::from(thin.clone());
            let area = place.area(AREA_ACCURACY);
            let limit = bead.width * bead.width;
            if area > limit {
                let bounds = thin.outer().bounds(self.tolerance.chord);
                let perimeter = place.perimeter(self.tolerance.chord);
                self.diagnostics.borrow_mut().push(Diagnostic {
                    evidence: Some(Evidence::Thin {
                        area_mm2: area,
                        width_mm: mean_width(area, perimeter),
                        narrowest_bead_mm: beads.narrowest(),
                        limit_mm2: limit,
                    }),
                    ..about(DiagnosticCode::ThinFeature, layer, bounds)
                });
            }
        }
        Ok(())
    }

    /// Lines around everything in the first layer, from the outside to the inside: first the
    /// skirt, and then the brim, which touches the part.
    ///
    /// # References
    ///
    /// - [Parallel curve](https://en.wikipedia.org/wiki/Parallel_curve)
    fn skirt(&self, section: &Region2, bead: Bead) -> Result<Vec<Task>, RegionError> {
        let process = &self.settings.process;
        let spacing = bead.spacing();
        let brim_lines = (process.brim_width_mm / spacing).round();
        let brim = brim_lines * spacing;
        let far = brim + process.skirt_distance_mm + bead.width / 2.0;
        let skirt = (0..process.skirt_loops).map(|i| (Role::Skirt, far + f64::from(i) * spacing));
        // The outermost wall ends at the outline, where the first line of the brim begins.
        let near = spacing - bead.width / 2.0;
        let brim = (0..brim_lines as u32).map(|i| (Role::Brim, near + f64::from(i) * spacing));
        let mut tasks = Vec::new();
        for (role, distance) in skirt.rev().chain(brim.rev()) {
            let around = section.offset(distance, Join::Round, self.tolerance)?;
            let loops = around.region.parts().iter().map(|part| Task {
                path: part.outer().clone(),
                bead,
                widths: Vec::new(),
                role,
                is_loop: true,
            });
            tasks.extend(loops);
        }
        Ok(tasks)
    }
}

/// The width of a rectangle with this area and perimeter, in mm: the smaller root of
/// `w² - (p / 2) w + a = 0`. It is that of a long strip, however it bends. Something rounder than
/// a square has no such rectangle, and counts as a square with this perimeter.
///
/// # References
///
/// - [Rectangle](https://en.wikipedia.org/wiki/Rectangle#Formulae)
/// - [Quadratic formula](https://en.wikipedia.org/wiki/Quadratic_formula)
fn mean_width(area: f64, perimeter: f64) -> f64 {
    let half = perimeter / 2.0;
    (half - (half * half - 4.0 * area).max(0.0).sqrt()) / 2.0
}

/// A diagnostic about everything inside some bounds.
fn about(code: DiagnosticCode, layer: usize, bounds: Bounds2) -> Diagnostic {
    let size = bounds.size();
    Diagnostic {
        size: Some([size.x, size.y]),
        ..Diagnostic::new(code, layer, bounds.center())
    }
}

impl Island {
    fn is_empty(&self) -> bool {
        let chains = [&self.bridges, &self.solid, &self.sparse];
        self.walls.is_empty()
            && self.strokes.is_empty()
            && chains.iter().all(|chains| chains.is_empty())
    }

    /// What to print, in groups that must keep their order. The outermost wall comes
    /// after the others, so it has something to lean on where it overhangs.
    fn plan(self, bead: Bead) -> IslandPlan {
        let count = self.walls.len();
        let task = |path: &Path2, role: Role| Task {
            path: path.clone(),
            bead,
            widths: Vec::new(),
            role,
            is_loop: true,
        };
        let stroke = |stroke: Stroke| Task {
            bead: bead.with_width(stroke.widest()),
            path: stroke.path,
            widths: stroke.widths,
            role: if stroke.is_outer {
                Role::OuterWall
            } else {
                Role::InnerWall
            },
            is_loop: false,
        };
        let (outer, inner): (Vec<_>, Vec<_>) =
            self.strokes.into_iter().partition(|stroke| stroke.is_outer);
        // Outer strokes are on the outside too, so they are printed with the outermost wall.
        let mut groups = vec![inner.into_iter().map(stroke).collect::<Vec<_>>()];
        for (index, level) in self.walls.iter().enumerate() {
            let role = if index + 1 == count {
                Role::OuterWall
            } else {
                Role::InnerWall
            };
            groups.push(level.loops().map(|path| task(path, role)).collect());
        }
        if count == 0 {
            groups.push(Vec::new());
        }
        if let Some(last) = groups.last_mut() {
            last.extend(outer.into_iter().map(stroke));
        }
        let fill = [
            (self.bridges, Role::Bridge),
            (self.solid, Role::SolidInfill),
            (self.sparse, Role::Infill),
        ];
        let fill = fill.into_iter().map(|(chains, role)| {
            let task = |Chain { path, bead, widths }| Task {
                path,
                bead,
                widths,
                role,
                is_loop: false,
            };
            chains.into_iter().map(task).collect()
        });
        IslandPlan {
            tasks: groups.into_iter().chain(fill).collect(),
            room: self.room,
        }
    }
}

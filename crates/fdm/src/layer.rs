//! What to print in one layer.

use std::cell::RefCell;
use std::f64::consts::FRAC_PI_4;

use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::{Diagnostic, DiagnosticCode, Evidence, FloatingPiece};
use slicerin_cam::planar::Layer;
use slicerin_kernel::{
    Bounds2, Curve as _, Join, Location, Outline, Path2, Point2, Region2, RegionError, Rotation2,
    Tolerance,
};
use slicerin_motion::Role;

use crate::bead::Bead;
use crate::bridge;
use crate::infill::{self, Chain};
use crate::plan::Preparation;
use crate::route::{Room, Task};
use crate::settings::{FdmSettings, InfillPattern};
use crate::surfaces::{self, Common};
use crate::walls::{self, Beads, Stroke};

/// Accuracy of areas that are only compared, in mm².
const AREA_ACCURACY: f64 = 1e-4;

/// What to print in a layer, before it has an order.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LayerPlan {
    pub(crate) islands: Vec<IslandPlan>,
    pub(crate) supports: Vec<Task>,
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
    supports: &'a [Region2],
    common: Common<'a>,
    diagnostics: RefCell<Vec<Diagnostic>>,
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
        let supports = self.support(index, bead)?;
        let mut skirt = Vec::new();
        if index == 0 && !(islands.is_empty() && supports.is_empty()) {
            let base = section.union(&self.supports[0], self.tolerance)?.region;
            skirt = self.skirt(&base, bead)?;
        }
        let supports = supports.into_iter().map(|Chain { path, bead }| Task {
            path,
            bead,
            widths: Vec::new(),
            role: Role::Support,
            is_loop: false,
        });
        let islands = islands.into_iter().map(|island| island.plan(bead));
        let mut islands: Vec<_> = islands.collect();
        let mut supports: Vec<_> = supports.collect();
        if self.settings.machine.has_beziers() {
            let tasks = islands.iter_mut().flat_map(|island| &mut island.tasks);
            let tasks = tasks.flatten().chain(&mut supports).chain(&mut skirt);
            // The widths of the others belong to their joints.
            for task in tasks.filter(|task| task.widths.is_empty()) {
                let fitted = task
                    .path
                    .with_beziers(self.settings.process.arc_tolerance_mm);
                task.path = fitted.path;
            }
        }
        Ok(LayerPlan {
            islands,
            supports,
            skirt,
            diagnostics: self.diagnostics.take(),
        })
    }

    /// The lines of the supports of a layer. They have the same direction in all layers, so
    /// that they can be removed as sheets.
    fn support(&self, index: usize, bead: Bead) -> Result<Vec<Chain>, RegionError> {
        let area = &self.supports[index];
        if area.is_empty() {
            return Ok(Vec::new());
        }
        let how = (InfillPattern::Lines, self.settings.process.support_density);
        let top = self.layers[index].top;
        infill::sparse(area, how, top, Rotation2::IDENTITY, bead, self.tolerance)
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
        let top = self.layers[index].top;
        let mut levels = walls.levels;
        levels.reverse();
        let island = Island {
            walls: levels,
            strokes: walls.strokes,
            bridges,
            solid: infill::solid(&solid, direction, bead, self.tolerance)?,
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
            let task = |Chain { path, bead }| Task {
                path,
                bead,
                widths: Vec::new(),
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

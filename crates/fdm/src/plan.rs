//! From a solid to a program.

use std::ops::Range;

use slicerin_cam::monitor::{Diagnostic, DiagnosticCode, Monitor, Stage};
use slicerin_cam::planar::{self, Layer, LayerError};
use slicerin_kernel::{
    Frame, LayerField, Path2, Point2, Point3, Region2, RegionError, Resolved, Solid, SolidError,
    Tolerance, Tops, Vec3,
};
use slicerin_motion::{Program, Role};
use thiserror::Error;

use crate::antialias;
use crate::curved::{self, Curved};
use crate::layer::{LayerPlan, LayerPlanner};
use crate::prime;
use crate::route::{Route, Task};
use crate::settings::FdmSettings;
use crate::support::{self, Loose, Support, Supporting};
use slicerin_cam::settings::InvalidSetting;

/// Part of the progress for cutting the solid. The rest is for filling the layers.
const CUTTING_SHARE: f64 = 0.2;

/// What to print.
#[derive(Debug, Clone, Copy)]
pub struct FdmInput<'a> {
    /// The parts, which are printed layer by layer at the same time. Where they overlap, they
    /// become one.
    pub parts: &'a [FdmPart<'a>],
    /// Accuracy of the geometry.
    pub tolerance: &'a Tolerance,
}

/// A solid and its place.
#[derive(Debug, Clone, Copy)]
pub struct FdmPart<'a> {
    /// The solid.
    pub solid: &'a Solid,
    /// The point of the solid, in its own coordinates, that goes to the origin of the
    /// machine. What is below it is not printed.
    pub origin: Point3,
    /// The surfaces that get supports, as triangles of the solid, whatever the settings say. `None` leaves it to
    /// [`ProcessSettings::supports`](crate::ProcessSettings::supports).
    pub supported: Option<&'a [[Point3; 3]]>,
}

/// Why a part cannot be printed.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum PlanError {
    /// Some settings are not valid.
    #[error("some settings are not valid: {}", join(.0))]
    Settings(Vec<InvalidSetting>),
    /// The part is larger than the machine or not completely above the bed.
    #[error(
        "the part goes from {:.1}, {:.1}, {:.1} to {:.1}, {:.1}, {:.1}, but the machine only \
         reaches from 0, 0, 0 to {:.1}, {:.1}, {:.1}",
        min.x, min.y, min.z, max.x, max.y, max.z, machine.x, machine.y, machine.z
    )]
    DoesNotFit {
        /// The smallest coordinates of the part on the machine.
        min: Point3,
        /// The largest ones.
        max: Point3,
        /// The size of the machine, in mm.
        machine: Vec3,
    },
    /// It cannot be divided into layers.
    #[error(transparent)]
    Layers(#[from] LayerError),
    /// There is nothing that a bead could make.
    #[error("the part is too small or too thin for a bead of {width} mm")]
    Nothing {
        /// Width of the bead, in mm.
        width: f64,
    },
    /// The geometry of a layer cannot be calculated.
    #[error("layer {}: {source}", layer + 1)]
    Region {
        /// The layer, counted from zero.
        layer: usize,
        /// What happened.
        source: RegionError,
    },
    /// The plan of a layer was made in another place and did not arrive as it was.
    #[error("the plan of layer {} is missing or damaged", layer + 1)]
    Missing {
        /// The layer, counted from zero.
        layer: usize,
    },
    /// The parts cannot be moved to the space of the curved layers.
    #[error("the layers cannot follow this part: {0}. Use flat layers")]
    Curved(SolidError),
    /// The monitor asked to stop.
    #[error("the job was cancelled")]
    Cancelled,
}

fn join(problems: &[InvalidSetting]) -> String {
    let problems: Vec<_> = problems.iter().map(ToString::to_string).collect();
    problems.join("; ")
}

/// Plans how to print some solids.
///
/// The volume deposited, without what is removed afterwards, is close to that of the solid if the infill
/// density is 1. It is a little lower: the round side of the outer wall leaves
/// `h² (1 - π / 4) / 2` for each mm of the outline free, and small gaps remain in corners and
/// where a bead does not fit. In places narrower than two beads it is higher.
///
/// The result is not verified. See [`verify`](slicerin_motion::verify()).
///
/// # References
///
/// - [Fused filament fabrication](https://en.wikipedia.org/wiki/Fused_filament_fabrication)
/// - [Slicer (3D printing)](https://en.wikipedia.org/wiki/Slicer_(3D_printing))
pub fn plan(
    input: &FdmInput,
    settings: &FdmSettings,
    monitor: &dyn Monitor,
) -> Result<Program, PlanError> {
    let preparation = Preparation::new(input, settings, monitor)?;
    crate::parallel::run(&preparation, monitor)
}

/// A print whose sections are known. Its layers can be planned in any order and in several
/// places at the same time. Putting them together needs all of them.
#[derive(Debug)]
pub struct Preparation {
    pub(crate) settings: FdmSettings,
    pub(crate) tolerance: Tolerance,
    pub(crate) layers: Vec<Layer>,
    pub(crate) sections: Vec<Region2>,
    pub(crate) supports: Vec<Support>,
    /// Where supports were cut off.
    pub(crate) loose: Vec<Loose>,
    /// The way back from the flat layers to the curved ones, if they are curved.
    pub(crate) field: Option<LayerField>,
    /// The surfaces that look up, if the beads on them follow them.
    pub(crate) surfaces: Option<Tops>,
}

impl Preparation {
    /// Cuts the parts into layers.
    pub fn new(
        input: &FdmInput,
        settings: &FdmSettings,
        monitor: &dyn Monitor,
    ) -> Result<Self, PlanError> {
        settings.validate().map_err(PlanError::Settings)?;
        let mut top = check_size(input, settings)?;
        let shape = settings.process.layer_shape;
        let curved = if shape.is_curved() {
            curved::prepare(input, settings, monitor)?
        } else {
            None
        };
        let (field, solids) = match curved {
            Some(Curved { field, solids }) => (Some(field), solids),
            None => (None, Vec::new()),
        };
        // The curved layers of these parts are flat.
        let flat = solids.iter().map(|solid| FdmPart {
            solid,
            origin: Point3::ORIGIN,
            supported: None,
        });
        let chosen = support::chosen(input, &settings.process, field.as_ref());
        let flat: Vec<FdmPart> = flat.collect();
        let input = &FdmInput {
            parts: if field.is_some() { &flat } else { input.parts },
            ..*input
        };
        if field.is_some() {
            let tops = solids.iter().map(|solid| solid.bounds().max().z);
            top = tops.fold(0.0, f64::max);
        }
        // With curved layers, these are the surfaces where the layers are flat.
        let surfaces = shape.is_antialiased().then(|| {
            let parts = input.parts.iter();
            Tops::new(parts.map(|part| (part.solid, Point3::ORIGIN - part.origin)))
        });
        let layers = settings.layer_heights().layers(0.0, top)?;
        let sections = cut(input, &layers, settings.process.arc_tolerance_mm, monitor)?;
        let supports = Supporting {
            sections: &sections,
            layers: &layers,
            process: &settings.process,
            chosen: chosen.as_deref(),
            tolerance: input.tolerance,
        };
        let supports = supports.plan(|| !monitor.is_cancelled());
        let supports = supports.map_err(|source| PlanError::Region { layer: 0, source })?;
        Ok(Self {
            settings: settings.clone(),
            tolerance: *input.tolerance,
            layers,
            sections,
            supports: supports.layers,
            loose: supports.loose,
            field,
            surfaces,
        })
    }

    /// The top of each layer, in mm.
    pub fn tops(&self) -> impl Iterator<Item = f64> {
        self.layers.iter().map(|layer| layer.top)
    }

    /// Number of layers.
    pub fn layer_count(&self) -> usize {
        self.layers.len()
    }

    /// Plans some layers, which is most of the work. The result is the same wherever it is
    /// done.
    pub fn plan_layers(
        &self,
        layers: Range<usize>,
        go_on: &dyn Fn() -> bool,
    ) -> Result<Vec<LayerPlan>, PlanError> {
        let planner = LayerPlanner::new(self);
        let plan = |index| {
            if !go_on() {
                return Err(PlanError::Cancelled);
            }
            let failed = |source| PlanError::Region {
                layer: index,
                source,
            };
            planner.layer(index).map_err(failed)
        };
        layers.map(plan).collect()
    }

    /// Puts all the layers in order into one program. There must be a plan for each layer.
    pub fn finish(
        &self,
        plans: impl IntoIterator<Item = Result<LayerPlan, PlanError>>,
        monitor: &dyn Monitor,
    ) -> Result<Program, PlanError> {
        let mut route = Route::new(&self.settings, self.tolerance.fit);
        let mut is_empty = true;
        let mut plans = plans.into_iter();
        for index in 0..self.layers.len() {
            let plan = plans.next().ok_or(PlanError::Missing { layer: index })?;
            if monitor.is_cancelled() {
                return Err(PlanError::Cancelled);
            }
            is_empty &= !self.add_layer(index, plan?, &mut route, monitor);
            let share = (index + 1) as f64 / self.layers.len() as f64;
            monitor.progress(CUTTING_SHARE + (1.0 - CUTTING_SHARE) * share);
        }
        if is_empty {
            let width = self.settings.process.bead_width_mm;
            return Err(PlanError::Nothing { width });
        }
        let mut program = route.finish();
        if let Some(tops) = &self.surfaces {
            let print = antialias::Print {
                settings: &self.settings,
                tolerance: &self.tolerance,
                layers: &self.layers,
                sections: &self.sections,
                supports: &self.supports,
                tops,
                field: self.field.as_ref(),
            };
            program = print.follow(program, monitor)?;
        }
        Ok(match &self.field {
            Some(field) => curved::lift(program, field, &self.settings, &self.tolerance),
            None => program,
        })
    }

    /// Prints a layer and returns whether there is something of the part in it.
    fn add_layer(
        &self,
        index: usize,
        plan: LayerPlan,
        route: &mut Route,
        monitor: &dyn Monitor,
    ) -> bool {
        let section = &self.sections[index];
        let below = index.checked_sub(1).map(|below| &self.sections[below]);
        if index == 0 {
            // Before the layer, so that it does not count as time to cool down.
            self.prime(&plan, route, monitor);
        }
        route.start_layer(index, section, below);
        for diagnostic in &plan.diagnostics {
            monitor.diagnostic(*diagnostic);
        }
        self.show(index, &plan, monitor);
        let LayerPlan {
            mut islands,
            supports,
            low_supports,
            ties,
            skirt,
            ..
        } = plan;
        if islands.is_empty() && supports.is_empty() && low_supports.is_empty() {
            return false;
        }
        let top = self.layers[index].top;
        let rooms = islands
            .iter_mut()
            .map(|island| std::mem::take(&mut island.room));
        route.set_rooms(rooms.collect());
        for around in skirt {
            route.print(vec![around], top);
        }
        // First, because the nozzle is lower than the rest of the layer.
        route.print(low_supports, top - self.settings.process.support_air_mm);
        route.print(supports, top);
        let is_part = !islands.is_empty();
        while !islands.is_empty() {
            let from = route.position();
            let distances = islands.iter().map(|island| island.distance(from));
            let nearest = distances.enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
            let nearest = nearest.map_or(0, |(index, _)| index);
            for tasks in islands.swap_remove(nearest).tasks {
                route.print(tasks, top);
            }
        }
        // Last, because they need both ends.
        route.print(ties, top);
        if let Some(short) = route.finish_layer() {
            let start = section.loops().next().map(Path2::start);
            let position = start.unwrap_or(Point2::ORIGIN);
            monitor.diagnostic(Diagnostic {
                evidence: Some(short),
                ..Diagnostic::new(DiagnosticCode::ShortLayer, index, position)
            });
        }
        is_part
    }

    /// Prints the prime line, unless something of the first layer is in its way.
    fn prime(&self, plan: &LayerPlan, route: &mut Route, monitor: &dyn Monitor) {
        let top = self.layers[0].top;
        let Some(prime) = prime::task(&self.settings, top) else {
            return;
        };
        let place = |task: &Task| {
            let bounds = task.path.bounds(self.tolerance.output);
            bounds.expanded(task.bead.width / 2.0).unwrap_or(bounds)
        };
        let islands = plan.islands.iter().flat_map(|island| &island.tasks);
        let others = islands
            .flatten()
            .chain(&plan.supports)
            .chain(&plan.low_supports);
        let mut others = others.chain(&plan.skirt);
        let own = place(&prime);
        let bed = self.settings.machine().work_area;
        let is_on_bed = own.min().x >= bed.min().x
            && own.min().y >= bed.min().y
            && own.max().x <= bed.max().x
            && own.max().y <= bed.max().y;
        if !is_on_bed || others.any(|other| place(other).intersects(own)) {
            let size = own.size();
            monitor.diagnostic(Diagnostic {
                size: Some([size.x, size.y]),
                ..Diagnostic::new(DiagnosticCode::NoRoomToPrime, 0, own.center())
            });
            return;
        }
        route.print(vec![prime], top);
    }

    /// Shows the intermediate results of a layer to the monitor.
    fn show(&self, layer: usize, plan: &LayerPlan, monitor: &dyn Monitor) {
        let section: Vec<Path2> = self.sections[layer].loops().cloned().collect();
        monitor.stage(Stage {
            layer,
            name: "section",
            paths: &section,
        });
        let tasks = plan.islands.iter().flat_map(|island| &island.tasks);
        let tasks = tasks.flatten().chain(&plan.supports);
        let tasks: Vec<_> = tasks.chain(&plan.low_supports).chain(&plan.ties).collect();
        for (name, roles) in [
            ("walls", &[Role::OuterWall, Role::InnerWall][..]),
            ("solid", &[Role::SolidInfill]),
            ("infill", &[Role::Infill]),
            ("bridges", &[Role::Bridge]),
            ("supports", &[Role::Support]),
        ] {
            let paths = tasks.iter().filter(|task| roles.contains(&task.role));
            let paths: Vec<Path2> = paths.map(|task| task.path.clone()).collect();
            let paths = &paths;
            monitor.stage(Stage { layer, name, paths });
        }
    }
}

/// Returns the height of the highest part on the machine.
fn check_size(input: &FdmInput, settings: &FdmSettings) -> Result<f64, PlanError> {
    let area = settings.machine().work_area;
    let mut top = 0.0_f64;
    for part in input.parts {
        let bounds = part.solid.bounds();
        let place = |point: Point3| Point3::ORIGIN + (point - part.origin);
        let (min, max) = (place(bounds.min()), place(bounds.max()));
        // Rounding the position must not reject a part of exactly the size of the machine.
        let is_inside = area
            .expanded(input.tolerance.grid)
            .is_some_and(|area| area.contains(min) && area.contains(max));
        if !is_inside {
            return Err(PlanError::DoesNotFit {
                min,
                max,
                machine: area.size(),
            });
        }
        top = top.max(max.z);
    }
    Ok(top)
}

/// The section of every layer. They are all needed at once, because what a layer needs
/// depends on its neighbours.
fn cut(
    input: &FdmInput,
    layers: &[Layer],
    arc_tolerance: f64,
    monitor: &dyn Monitor,
) -> Result<Vec<Region2>, PlanError> {
    let slices = input.parts.iter().map(|part| {
        let frame = Frame {
            origin: part.origin,
            ..Frame::WORLD
        };
        planar::slice(part.solid, &frame, layers, input.tolerance)
    });
    let mut slices: Vec<_> = slices.collect();
    let mut sections = Vec::with_capacity(layers.len());
    for layer in 0..layers.len() {
        if monitor.is_cancelled() {
            return Err(PlanError::Cancelled);
        }
        let failed = |source| PlanError::Region { layer, source };
        let mut all = Region2::EMPTY;
        for section in slices.iter_mut().filter_map(Iterator::next) {
            let Resolved { region, notes, .. } = section.map_err(failed)?;
            let round = region.with_arcs(arc_tolerance, input.tolerance);
            let round = round.map_err(failed)?;
            for note in notes.into_iter().chain(round.notes) {
                monitor.diagnostic(Diagnostic::from_note(note, layer));
            }
            all = if all.is_empty() {
                round.region
            } else {
                let united = all.union(&round.region, input.tolerance);
                united.map_err(failed)?.region
            };
        }
        sections.push(all);
        monitor.progress(CUTTING_SHARE * (layer + 1) as f64 / layers.len() as f64);
    }
    Ok(sections)
}

#[cfg(test)]
pub mod testing {
    use slicerin_kernel::{Arc2, Curve2, FillRule, Line, Path2, Point2, Region2, Tolerance};

    pub fn rectangle(min: (f64, f64), max: (f64, f64)) -> Region2 {
        let corners = [min, (max.0, min.1), max, (min.0, max.1)].map(|(x, y)| Point2::new(x, y));
        let side = |i: usize| Curve2::from(Line::new(corners[i], corners[(i + 1) % 4]));
        let path = Path2::new((0..4).map(side).collect(), 0.0).unwrap();
        region(path)
    }

    pub fn disc(center: (f64, f64), radius: f64) -> Region2 {
        let circle = Arc2::circle(Point2::new(center.0, center.1), radius).unwrap();
        region(Curve2::from(circle).into())
    }

    fn region(path: Path2) -> Region2 {
        let loops = Region2::from_loops(&[path], FillRule::NonZero, &Tolerance::default());
        loops.unwrap().region
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use slicerin_cam::monitor::{Evidence, Severity};
    use slicerin_kernel::Curve as _;
    use slicerin_motion::{Engagement, Statistics, verify};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::bead::Bead;

    /// Boxes given by two opposite corners. They may touch or overlap.
    fn boxes(boxes: &[[[f64; 3]; 2]]) -> Solid {
        let mut triangles = Vec::new();
        for [min, max] in boxes {
            let corner = |i: usize| {
                let axis = |axis: usize| {
                    if i >> axis & 1 == 0 {
                        min[axis]
                    } else {
                        max[axis]
                    }
                };
                Point3::new(axis(0), axis(1), axis(2))
            };
            // Each face counter-clockwise from outside.
            for [a, b, c, d] in [
                [0, 2, 3, 1],
                [4, 5, 7, 6],
                [0, 1, 5, 4],
                [2, 6, 7, 3],
                [0, 4, 6, 2],
                [1, 3, 7, 5],
            ] {
                triangles.push([corner(a), corner(b), corner(c)]);
                triangles.push([corner(a), corner(c), corner(d)]);
            }
        }
        let assembled = Solid::from_triangles(&triangles, &Tolerance::default());
        assembled.unwrap().solid
    }

    fn cube(size: f64) -> Solid {
        boxes(&[[[0.0; 3], [size; 3]]])
    }

    fn planned(
        solid: &Solid,
        settings: &FdmSettings,
        monitor: &dyn Monitor,
    ) -> Result<Program, PlanError> {
        let input = FdmInput {
            parts: &[FdmPart {
                solid,
                origin: Point3::new(-50.0, -50.0, 0.0),
                supported: None,
            }],
            tolerance: &Tolerance::default(),
        };
        plan(&input, settings, monitor)
    }

    fn statistics(solid: &Solid, settings: &FdmSettings) -> Statistics {
        let program = planned(solid, settings, &()).unwrap();
        let verified = verify(&program, &settings.machine(), &Tolerance::default());
        verified.unwrap().statistics().clone()
    }

    fn part_volume(statistics: &Statistics) -> f64 {
        let skirt = statistics.deposited.get(&Role::Skirt);
        statistics.total().volume - skirt.map_or(0.0, |skirt| skirt.volume)
    }

    fn dense() -> FdmSettings {
        let mut settings = FdmSettings::default();
        settings.process.infill_density = 1.0;
        settings
    }

    /// Without waiting for small layers to cool.
    fn patient() -> FdmSettings {
        let mut settings = FdmSettings::default();
        settings.material.min_layer_time_s = 0.0;
        settings
    }

    fn work(program: &Program) -> impl Iterator<Item = &slicerin_motion::Work> {
        program.steps.iter().filter_map(|step| match step {
            slicerin_motion::Step::Work(work) => Some(work),
            _ => None,
        })
    }

    /// Where the outermost walls start in each layer, for parts with one island.
    fn seams(program: &Program) -> Vec<Point3> {
        let mut last = Role::Skirt;
        let walls = work(program).filter(move |work| {
            let is_new = std::mem::replace(&mut last, work.role) != work.role;
            is_new && work.role == Role::OuterWall
        });
        walls.map(|work| work.curve.start()).collect()
    }

    #[test]
    fn seams_are_hidden_and_above_each_other() {
        // The letter L: its only corner that goes inwards is at (58, 58) on the machine.
        let part = boxes(&[
            [[0.0, 0.0, 0.0], [20.0, 8.0, 2.0]],
            [[0.0, 8.0, 0.0], [8.0, 20.0, 2.0]],
        ]);
        let found = seams(&planned(&part, &FdmSettings::default(), &()).unwrap());
        assert_eq!(found.len(), 10);
        for seam in found {
            assert!(
                (seam.x - 57.775).abs() < 0.01 && (seam.y - 57.775).abs() < 0.01,
                "{seam:?}"
            );
        }
        let mut settings = FdmSettings::default();
        settings.process.seam = crate::Seam::Aligned;
        for seam in seams(&planned(&cube(5.0), &settings, &()).unwrap()) {
            assert!((seam.y - 54.775).abs() < 0.01, "{seam:?}");
        }
    }

    #[test]
    fn small_layers_get_time_to_cool() {
        let settings = FdmSettings::default();
        let solid = cube(10.0);
        let program = planned(&solid, &settings, &()).unwrap();
        let verified = verify(&program, &settings.machine(), &Tolerance::default()).unwrap();
        // When each layer ends.
        let mut ends = std::collections::BTreeMap::new();
        for (step, end) in program.steps.iter().zip(&verified.timeline().ends) {
            if let slicerin_motion::Step::Work(work) = step {
                ends.insert((work.curve.end().z * 1000.0).round() as i64, end.time);
            }
        }
        let ends: Vec<f64> = ends.into_values().collect();
        for pair in ends.windows(2) {
            assert!(
                pair[1] - pair[0] > 0.95 * settings.material.min_layer_time_s,
                "{pair:?}"
            );
        }
        // The outer wall is the slowest, so nothing in its layer is faster if it had to change.
        let slow = work(&program).filter(|w| w.role == Role::OuterWall && w.speed < 19.0);
        let slow: Vec<_> = slow.map(|w| (w.curve.start().z, w.speed)).collect();
        assert!(!slow.is_empty());
        for bead in work(&program) {
            let limit = slow.iter().find(|(z, _)| *z == bead.curve.start().z);
            assert!(limit.is_none_or(|(_, speed)| bead.speed <= *speed));
        }
        let recorder = Recorder::default();
        planned(&cube(2.0), &settings, &recorder).unwrap();
        let found = recorder.diagnostics.borrow();
        assert!(found.iter().all(|d| d.code == DiagnosticCode::ShortLayer) && !found.is_empty());
        for short in found.iter() {
            let Some(Evidence::ShortLayer {
                time_s,
                moving_s,
                required_s,
                length_mm,
                needed_mm_s,
                lowest_mm_s,
            }) = short.evidence
            else {
                panic!("{short:?}");
            };
            assert!(time_s < required_s && needed_mm_s < lowest_mm_s);
            assert!(moving_s >= 0.0);
            // All beads are printed at the lowest speed, or at the one that would be needed.
            assert!((moving_s + length_mm / lowest_mm_s - time_s).abs() < 1e-9);
            assert!((moving_s + length_mm / needed_mm_s - required_s).abs() < 1e-9);
        }
    }

    #[test]
    fn a_brim_touches_the_part() {
        let mut settings = FdmSettings::default();
        settings.process.brim_width_mm = 4.0;
        let program = planned(&cube(10.0), &settings, &()).unwrap();
        let brim: Vec<_> = work(&program)
            .filter(|work| work.role == Role::Brim)
            .collect();
        // Where the lines cross the middle of the front, from the nearest to the furthest.
        let front = |role: Role| {
            let middles = work(&program).filter(|work| work.role == role);
            let middles = middles.map(|work| work.curve.point(0.5));
            let front = middles.filter(|p| (p.x - 55.0).abs() < 0.1 && p.y < 50.0);
            let mut front: Vec<f64> = front.map(|p| 50.0 - p.y).collect();
            front.sort_by(f64::total_cmp);
            front
        };
        let spacing = Bead {
            width: 0.45,
            height: 0.2,
        }
        .spacing();
        let lines = front(Role::Brim);
        assert_eq!(lines.len(), 10);
        for (index, distance) in lines.iter().enumerate() {
            let expected = (index + 1) as f64 * spacing - 0.225;
            assert!((distance - expected).abs() < 0.01, "{distance} {expected}");
        }
        // The skirt keeps its distance to the brim.
        assert!((front(Role::Skirt)[0] - (10.0 * spacing + 5.0 + 0.225)).abs() < 0.01);
        assert!(brim.iter().all(|work| work.curve.start().z < 0.21));
    }

    #[test]
    fn a_prime_line_comes_first_and_stays_away_from_the_part() {
        use crate::settings::PrimeLine;
        for side in [
            PrimeLine::Front,
            PrimeLine::Back,
            PrimeLine::Left,
            PrimeLine::Right,
        ] {
            let mut settings = FdmSettings::default();
            settings.process.prime_line = side;
            let program = planned(&cube(10.0), &settings, &()).unwrap();
            let roles: Vec<_> = work(&program).map(|work| work.role).collect();
            let count = roles.iter().filter(|role| **role == Role::PrimeLine);
            // Two passes and the short way between them.
            assert_eq!(count.count(), 3);
            assert!(roles[..3].iter().all(|role| *role == Role::PrimeLine));
            let line = work(&program).next().unwrap();
            assert!((line.curve.start().distance(line.curve.end()) - 100.0).abs() < 1e-9);
            assert_eq!(line.speed, 15.0);
            let (at, bed) = (line.curve.point(0.5), 220.0);
            let from_edge = match side {
                PrimeLine::Front => at.y,
                PrimeLine::Back => bed - at.y,
                PrimeLine::Left => at.x,
                _ => bed - at.x,
            };
            // The nearest way from the start may begin with the inner pass.
            assert!((5.4..6.3).contains(&from_edge), "{side:?} {from_edge}");
            slicerin_motion::verify(&program, &settings.machine(), &Tolerance::default()).unwrap();
        }
        assert!(
            work(&planned(&cube(10.0), &FdmSettings::default(), &()).unwrap())
                .all(|work| work.role != Role::PrimeLine)
        );
    }

    #[test]
    fn a_prime_line_without_room_is_left_out_and_reported() {
        let mut settings = FdmSettings::default();
        settings.process.prime_line = crate::settings::PrimeLine::Front;
        // The part is at 50 mm, and its skirt a little before.
        settings.process.prime_line_margin_mm = 43.0;
        let watcher = Recorder::default();
        let program = planned(&cube(10.0), &settings, &watcher).unwrap();
        assert!(work(&program).all(|work| work.role != Role::PrimeLine));
        let found = watcher.diagnostics.borrow();
        assert!(
            found
                .iter()
                .any(|one| one.code == DiagnosticCode::NoRoomToPrime)
        );
        // A bed without space for it.
        settings.process.prime_line_margin_mm = 110.0;
        assert!(planned(&cube(10.0), &settings, &()).is_ok());
    }

    /// A gate: two posts of 5 mm with a bar of 20 mm across.
    fn gate() -> Solid {
        boxes(&[
            [[0.0, 0.0, 0.0], [5.0, 8.0, 4.0]],
            [[15.0, 0.0, 0.0], [20.0, 8.0, 4.0]],
            [[0.0, 0.0, 4.0], [20.0, 8.0, 6.0]],
        ])
    }

    #[test]
    fn a_gate_has_a_bridge_or_supports() {
        let mut settings = patient();
        settings.material.bridge_fan_speed = 0.8;
        settings.material.fan_speed = 0.5;
        let program = planned(&gate(), &settings, &()).unwrap();
        let bridges: Vec<_> = work(&program)
            .filter(|work| work.role == Role::Bridge)
            .collect();
        assert!(!bridges.is_empty());
        for bridge in &bridges {
            let (start, end) = (bridge.curve.start(), bridge.curve.end());
            assert!((start.z - 4.2).abs() < 1e-9 && bridge.speed <= 25.0);
            // Along X, from post to post, or a short connection.
            assert!((start.y - end.y).abs() < 0.6);
        }
        let blows = |speed: f64| {
            let fan = slicerin_motion::Step::Event(slicerin_motion::Event::Fan(speed));
            program.steps.iter().filter(|step| **step == fan).count()
        };
        assert_eq!((blows(0.8), blows(0.5)), (1, 2));
        // The walls of that layer are slower over the air.
        let hanging = work(&program).filter(|work| {
            let middle = work.curve.point(0.5);
            work.role == Role::Overhang
                && (middle.z - 4.2).abs() < 1e-9
                && work.speed == 15.0
                && (55.0..65.0).contains(&middle.x)
        });
        assert_eq!(hanging.count(), 4);

        settings.process.supports = true;
        let program = planned(&gate(), &settings, &()).unwrap();
        let supports = work(&program).filter(|work| work.role == Role::Support);
        let below_bar = supports.filter_map(|work| {
            let middle = work.curve.point(0.5);
            let is_in_post = (50.0..55.0).contains(&middle.x) && (50.0..58.0).contains(&middle.y);
            assert!(!is_in_post);
            let is_below = (55.0..65.0).contains(&middle.x) && (50.0..58.0).contains(&middle.y);
            is_below.then_some(middle.z)
        });
        // The bar starts at 4 mm, and they touch it.
        let top = below_bar.fold(0.0, f64::max);
        assert!((top - 4.0).abs() < 1e-9, "{top}");
        verify(&program, &settings.machine(), &Tolerance::default()).unwrap();
    }

    #[test]
    fn a_part_in_the_air_is_reported() {
        let solid = boxes(&[[[0.0; 3], [5.0; 3]], [[7.0, 0.0, 2.0], [12.0, 5.0, 4.0]]]);
        let recorder = Recorder::default();
        planned(&solid, &patient(), &recorder).unwrap();
        let found = recorder.diagnostics.borrow();
        let found: Vec<_> = found.iter().map(|d| (d.code, d.layer)).collect();
        assert_eq!(found, [(DiagnosticCode::Floating, 10)]);
        let mut settings = patient();
        settings.process.supports = true;
        let recorder = Recorder::default();
        planned(&solid, &settings, &recorder).unwrap();
        assert_eq!(recorder.diagnostics.borrow()[..], []);
    }

    #[test]
    fn a_floating_piece_tells_its_size_and_what_happens_above() {
        // Pieces next to a post, which something connects to it later or never.
        let post = [[0.0; 3], [5.0, 5.0, 4.0]];
        let found = |others: &[[[f64; 3]; 2]]| {
            let recorder = Recorder::default();
            let solid = boxes(&[&[post], others].concat());
            planned(&solid, &patient(), &recorder).unwrap();
            let found = recorder.diagnostics.borrow();
            let mut found = found.iter().filter(|d| d.code == DiagnosticCode::Floating);
            let floating = *found.next().unwrap();
            assert_eq!(found.next(), None);
            (floating, floating.floating.unwrap(), floating.severity())
        };
        // A speck of relief that the next layer connects to the post.
        let speck = [[5.1, 1.0, 2.0], [5.3, 1.2, 2.2]];
        let relief = [[5.0, 0.9, 2.2], [5.3, 1.3, 3.0]];
        let (floating, piece, severity) = found(&[speck, relief]);
        assert_eq!(floating.layer, 10);
        assert!(floating.position.distance(Point2::new(55.2, 51.1)) < 1e-6);
        assert!(
            floating
                .size
                .unwrap()
                .iter()
                .all(|side| (side - 0.2).abs() < 1e-6)
        );
        assert_eq!((piece.is_printed, piece.joins), (false, Some(11)));
        let Some(Evidence::Floating { area_mm2, bead_mm }) = floating.evidence else {
            panic!("{floating:?}");
        };
        assert!((area_mm2 - 0.04).abs() < 1e-6 && bead_mm == 0.45);
        assert_eq!(severity, Severity::Harmless);
        // A large piece that is connected four layers later.
        let block = [[7.0, 0.0, 2.0], [12.0, 5.0, 3.0]];
        let bar = [[4.0, 0.0, 2.8], [12.0, 5.0, 3.0]];
        let (_, piece, severity) = found(&[block, bar]);
        assert_eq!((piece.is_printed, piece.joins), (true, Some(14)));
        assert_eq!(severity, Severity::Warning);
        // The same without the bar.
        let (_, piece, severity) = found(&[block]);
        assert_eq!((piece.is_printed, piece.joins), (true, None));
        assert_eq!(severity, Severity::Warning);
    }

    #[test]
    fn travels_go_around_walls() {
        // A box without a lid and with a slot from one side almost to the other one.
        let part = boxes(&[
            [[0.0, 0.0, 0.0], [20.0, 6.0, 1.0]],
            [[14.0, 6.0, 0.0], [20.0, 9.0, 1.0]],
            [[0.0, 9.0, 0.0], [20.0, 15.0, 1.0]],
        ]);
        let retractions = |detour: f64| {
            let mut settings = patient();
            settings.process.max_detour_mm = detour;
            settings.process.skirt_loops = 0;
            let program = planned(&part, &settings, &()).unwrap();
            verify(&program, &settings.machine(), &Tolerance::default()).unwrap();
            let retract = slicerin_motion::Step::Event(slicerin_motion::Event::Retract);
            program
                .steps
                .iter()
                .filter(|step| **step == retract)
                .count()
        };
        let (without, with) = (retractions(0.0), retractions(60.0));
        assert!(with < without, "{with} {without}");
    }

    #[test]
    fn a_dense_part_gets_its_volume() {
        let cup = boxes(&[
            [[0.0, 0.0, 0.0], [15.0, 15.0, 2.0]],
            [[0.0, 0.0, 2.0], [15.0, 5.0, 4.0]],
        ]);
        for (solid, volume) in [(cube(6.0), 216.0), (cup, 600.0)] {
            let error = part_volume(&statistics(&solid, &dense())) / volume - 1.0;
            assert!((-0.03..0.01).contains(&error), "{error}");
        }
    }

    #[test]
    fn only_the_top_and_bottom_are_solid() {
        let settings = FdmSettings::default();
        let statistics = statistics(&cube(10.0), &settings);
        let bead = |role| statistics.deposited[&role].volume;
        // 9 of 50 layers, inside two walls on each side.
        let inside = 10.0 - 2.0 * 0.85;
        let solid = 9.0 * 0.2 * inside * inside;
        assert!((bead(Role::SolidInfill) / solid - 1.0).abs() < 0.03);
        let sparse = 41.0 * 0.2 * inside * inside * 0.2;
        let share = bead(Role::Infill) / sparse;
        assert!((0.8..1.5).contains(&share), "{share}");
    }

    #[test]
    fn the_first_layer_is_different() {
        let settings = FdmSettings::default();
        let program = planned(&cube(2.0), &settings, &()).unwrap();
        for step in &program.steps {
            if let slicerin_motion::Step::Work(work) = step {
                let is_first = work.curve.start().z < 0.3;
                assert!(!is_first || work.speed <= 20.0);
                assert!(is_first || work.role != Role::Skirt);
            }
        }
    }

    #[derive(Default)]
    struct Recorder {
        progress: Cell<f64>,
        cancel_at: Option<f64>,
        diagnostics: RefCell<Vec<Diagnostic>>,
        stages: RefCell<Vec<(usize, &'static str, usize)>>,
    }

    impl Monitor for Recorder {
        fn progress(&self, share: f64) {
            assert!(share >= self.progress.get() && share <= 1.0 + 1e-12);
            self.progress.set(share);
        }
        fn diagnostic(&self, diagnostic: Diagnostic) {
            self.diagnostics.borrow_mut().push(diagnostic);
        }
        fn is_cancelled(&self) -> bool {
            self.cancel_at
                .is_some_and(|share| self.progress.get() >= share)
        }
        fn stage(&self, stage: Stage) {
            let entry = (stage.layer, stage.name, stage.paths.len());
            self.stages.borrow_mut().push(entry);
        }
    }

    #[test]
    fn a_monitor_sees_progress_and_stages() {
        let recorder = Recorder::default();
        planned(&cube(2.0), &patient(), &recorder).unwrap();
        assert!((recorder.progress.get() - 1.0).abs() < 1e-12);
        assert_eq!(recorder.diagnostics.borrow()[..], []);
        let stages = recorder.stages.borrow();
        assert_eq!(stages.len(), 10 * 6);
        assert_eq!(stages[..2], [(0, "section", 1), (0, "walls", 2)]);
    }

    #[test]
    fn a_job_can_be_cancelled() {
        for share in [0.0, 0.5] {
            let recorder = Recorder {
                cancel_at: Some(share),
                ..Recorder::default()
            };
            let result = planned(&cube(2.0), &FdmSettings::default(), &recorder);
            assert_eq!(result, Err(PlanError::Cancelled));
        }
    }

    #[test]
    fn thin_places_are_reported() {
        let blade = [[2.0, 1.0, 0.0], [12.0, 1.3, 1.0]];
        let recorder = Recorder::default();
        let solid = boxes(&[[[0.0; 3], [2.0, 2.0, 1.0]], blade]);
        planned(&solid, &patient(), &recorder).unwrap();
        let diagnostics = recorder.diagnostics.borrow();
        assert_eq!(diagnostics.len(), 5);
        assert!(
            diagnostics
                .iter()
                .all(|d| d.code == DiagnosticCode::ThinFeature)
        );
        // The blade is 10 mm long and 0.3 mm wide. The wall of the block covers a little of it.
        let Some(Evidence::Thin {
            area_mm2,
            width_mm,
            limit_mm2,
            ..
        }) = diagnostics[1].evidence
        else {
            panic!("{:?}", diagnostics[1]);
        };
        assert!((2.8..=3.0).contains(&area_mm2), "{area_mm2}");
        assert!((width_mm - 0.3).abs() < 0.01, "{width_mm}");
        assert!((limit_mm2 - 0.45 * 0.45).abs() < 1e-12);

        let result = planned(&boxes(&[blade]), &FdmSettings::default(), &());
        assert_eq!(result, Err(PlanError::Nothing { width: 0.45 }));
    }

    /// The difference of two heights is not exactly the height of a layer.
    #[test]
    fn beads_may_be_as_wide_as_high() {
        let mut settings = FdmSettings::default();
        settings.process.layer_height_mm = 0.2;
        settings.process.first_layer_height_mm = 0.2;
        settings.process.bead_width_mm = 0.2;
        let program = planned(&cube(3.0), &settings, &()).unwrap();
        for work in work(&program) {
            let Engagement::Deposit { height, .. } = work.engagement else {
                panic!("{work:?}");
            };
            assert_eq!(height, slicerin_motion::Profile::constant(0.2));
        }
        verify(&program, &settings.machine(), &Tolerance::default()).unwrap();
    }

    #[test]
    fn impossible_jobs_are_rejected() {
        let mut settings = FdmSettings::default();
        settings.machine.max_height_mm = 5.0;
        let error = planned(&cube(6.0), &settings, &()).unwrap_err();
        assert!(matches!(error, PlanError::DoesNotFit { .. }), "{error}");
        settings.process.layer_height_mm = 0.0;
        let error = planned(&cube(2.0), &settings, &()).unwrap_err();
        assert!(
            error.to_string().contains("process.layer_height_mm"),
            "{error}"
        );
    }
}

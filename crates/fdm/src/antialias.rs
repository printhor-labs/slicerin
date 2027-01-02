//! Beads of flat layers whose height follows the surface of the part (Z anti-aliasing).
//!
//! A slope that is almost level becomes a flight of steps, each as high as a layer. The beads that nothing will cover
//! are the treads of these steps. Here the nozzle goes up or down by at most half a layer along them, so that their
//! tops lie on the surface, and pushes as much more or less material as the bead is thicker or thinner.
//!
//! Curved layers are flat here too, because they are lifted afterwards. Only the limits of a bead are those of the lifted
//! one: its real height, and what the slope of its layer leaves.
//!
//! All else stays as it was planned: the sections, the order and the beads that something covers.

use std::f64::consts::FRAC_PI_4;

use slicerin_cam::monitor::{Diagnostic, DiagnosticCode, Monitor};
use slicerin_cam::planar::Layer;
use slicerin_kernel::{
    Bounds2, Curve as _, LayerField, Line, Locator, Outline, Point2, Point3, Region2, Tolerance,
    Tops, Vec2,
};
use slicerin_motion::{Engagement, Profile, Program, Role, Step, Travel, Work};

use crate::curved::{self, section};
use crate::plan::PlanError;
use crate::settings::FdmSettings;
use crate::support::Support;

/// Shorter movements have no direction, in mm.
const SHORTEST: f64 = 1e-6;

/// Distance between the places where the height of the surface is asked for, in mm.
const SPACING: f64 = 0.1;

/// Largest error of the height when places are left out, in mm. Smaller changes of the height are not made.
const FLATNESS: f64 = 0.004;

/// How much wider a bead gets for each mm that it gets higher, so that it fills the same distance between its neighbours:
/// that distance is `w - h (1 - π / 4)`, because the sides of a bead are round.
const ROUND: f64 = 1.0 - FRAC_PI_4;

/// A bead that is raised less than this is in nobody's way, in mm.
const HARMLESS: f64 = 0.02;

/// A flat print, to move its beads.
pub struct Print<'a> {
    pub settings: &'a FdmSettings,
    pub tolerance: &'a Tolerance,
    pub layers: &'a [Layer],
    pub sections: &'a [Region2],
    pub supports: &'a [Support],
    /// The surfaces of the parts where they are on the machine.
    pub tops: &'a Tops,
    /// The way back to curved layers, which comes later.
    pub field: Option<&'a LayerField>,
}

/// What the beads of a layer may do.
struct Treads<'a> {
    print: &'a Print<'a>,
    layer: Layer,
    /// What the next layer covers.
    above: Vec<Locator>,
    height: f64,
    /// The most that a bead moves, in mm.
    most: f64,
    slope: f64,
}

/// What a place allows, in the space where the layers are flat.
#[derive(Debug, Clone, Copy)]
struct Allowed {
    /// How far a bead may go down and up, in mm.
    lowest: f64,
    highest: f64,
    /// Its largest slope.
    slope: f64,
    /// How many mm of the machine 1 mm of height is.
    factor: f64,
}

/// A place on a bead.
#[derive(Debug, Clone, Copy)]
struct Place {
    /// Where it is in the flat layer.
    point: Point3,
    /// How far it is along the curve of its step, in mm.
    along: f64,
    /// How far it is along the whole bead, in mm.
    total: f64,
    /// How much higher the nozzle goes, in mm.
    rise: f64,
    /// The largest slope that is left for it here.
    slope: f64,
    /// How many mm of the machine 1 mm of height is.
    factor: f64,
    /// Whether the path may turn here.
    is_corner: bool,
}

/// Something that was printed higher than its layer.
struct Raised {
    bounds: Bounds2,
    top: f64,
}

impl Print<'_> {
    /// Moves the beads on the treads to the surface.
    ///
    /// The error of a tread was up to half a layer. What remains comes from places where the layer would be too thin or
    /// too thick, and from the ends of the treads, where a bead must be level because the next layer lies on it.
    ///
    /// # References
    ///
    /// - H.-C. Song, N. Ray, D. Sokolov and S. Lefebvre (2017), *Anti-aliasing for fused filament deposition*,
    ///   [doi:10.1016/j.cad.2017.04.001](https://doi.org/10.1016/j.cad.2017.04.001)
    pub fn follow(&self, flat: Program, progress: &dyn Monitor) -> Result<Program, PlanError> {
        let count = flat.steps.len();
        let mut way = Way {
            steps: Vec::with_capacity(count),
            end: None,
            raised: Vec::new(),
            reach: self.settings.machine.nozzle_tip_mm / 2.0,
            flow: self.settings.material.max_flow_mm3_s,
            is_changed: false,
        };
        let mut layers = Vec::with_capacity(flat.layers.len());
        let first = flat.layers.first().copied().unwrap_or(count);
        way.add(&flat.steps[..first], &[]);
        for (index, start) in flat.layers.iter().copied().enumerate() {
            if progress.is_cancelled() {
                return Err(PlanError::Cancelled);
            }
            let end = flat.layers.get(index + 1).copied().unwrap_or(count);
            let steps = &flat.steps[start..end];
            let moved = match self.treads(index) {
                Some(treads) => treads.moved(steps),
                None => Vec::new(),
            };
            layers.push(way.steps.len());
            way.raised.clear();
            way.add(steps, &moved);
        }
        let process = &self.settings.process;
        let highest = process.max_layer_height_mm.min(process.bead_width_mm);
        let code = if !way.is_changed {
            // Curved layers have followed something already.
            (self.field.is_none()).then_some(DiagnosticCode::NothingToFollow)
        } else {
            (highest - process.layer_height_mm <= FLATNESS).then_some(DiagnosticCode::OnlySinking)
        };
        if let Some(code) = code {
            let start = self.sections.iter().flat_map(Region2::loops).next();
            let place = start.map_or(Point2::ORIGIN, |path| path.start());
            progress.diagnostic(Diagnostic::new(code, 0, place));
        }
        Ok(Program {
            steps: way.steps,
            layers,
        })
    }

    /// `None` if the next layer covers all of this one, and for the first one, which has to stick to the bed.
    fn treads(&self, index: usize) -> Option<Treads<'_>> {
        let section = self.sections.get(index)?;
        let next = self.sections.get(index + 1);
        if index == 0 || section.is_empty() || next == Some(section) {
            return None;
        }
        let process = &self.settings.process;
        let layer = self.layers[index];
        let height = self.settings.layer_heights().of(index);
        let mut treads = Treads {
            print: self,
            layer,
            above: [
                next,
                self.supports.get(index + 1).map(|support| &support.area),
            ]
            .into_iter()
            .flatten()
            .filter(|region| !region.is_empty())
            .map(|region| Locator::new(Outline::new(region, self.tolerance.fit)))
            .collect(),
            height,
            most: height / 2.0,
            slope: curved::limits(self.settings).slope,
        };
        if self.field.is_none() {
            // It is the same everywhere.
            let allowed = treads.allowed(Point3::new(0.0, 0.0, layer.top), process.bead_width_mm);
            treads.most = allowed.lowest.max(allowed.highest);
        }
        (treads.most > FLATNESS).then_some(treads)
    }
}

impl Treads<'_> {
    /// The new places of the beads that move, for each step. `None` for the others.
    fn moved(&self, steps: &[Step]) -> Vec<Option<Vec<Place>>> {
        let mut moved = vec![None; steps.len()];
        let mut index = 0;
        while index < steps.len() {
            let start = index;
            index += 1;
            let Some(first) = tread(&steps[start]) else {
                continue;
            };
            let mut last = first;
            while let Some(next) = steps.get(index).and_then(tread) {
                let is_next = last.curve.end().distance(next.curve.start()) < SHORTEST;
                if !is_next || next.role != first.role {
                    break;
                }
                last = next;
                index += 1;
            }
            let bead: Vec<&Work> = steps[start..index].iter().filter_map(tread).collect();
            for (offset, places) in self.bead(&bead).into_iter().enumerate() {
                moved[start + offset] = places;
            }
        }
        moved
    }

    /// The places of a bead that is made in several steps.
    fn bead(&self, works: &[&Work]) -> Vec<Option<Vec<Place>>> {
        let width = works.iter().map(|work| widest(work)).fold(0.0, f64::max);
        let narrowest = works.iter().map(|work| narrowest(work));
        let narrowest = narrowest.fold(f64::MAX, f64::min);
        let mut places = Vec::new();
        let mut starts = Vec::with_capacity(works.len());
        let mut total = 0.0;
        for work in works {
            starts.push(places.len());
            total = self.places(work, [narrowest, width], total, &mut places);
        }
        if places.iter().all(|place| place.rise.abs() <= FLATNESS) {
            return vec![None; works.len()];
        }
        self.limit(&mut places);
        for place in &mut places {
            if place.rise.abs() <= FLATNESS {
                place.rise = 0.0;
            }
        }
        let ends = starts.iter().skip(1).copied().chain([places.len()]);
        let steps = starts.iter().zip(ends).map(|(start, end)| {
            let places = &places[*start..end];
            let is_moved = places.iter().any(|place| place.rise != 0.0);
            is_moved.then(|| thin_out(places))
        });
        steps.collect()
    }

    /// Adds the places along a step, and returns the length of the bead up to its end.
    ///
    /// Places are close to each other only where the bead may move. The distance `d` from what covers the layer changes by
    /// at most 1 mm for each mm, so between two places `l` mm apart it is at most `(d₁ + d₂ + l) / 2`.
    fn places(
        &self,
        work: &Work,
        [narrowest, width]: [f64; 2],
        before: f64,
        places: &mut Vec<Place>,
    ) -> f64 {
        // Half of the error is for the heights that are left out, and for arcs that become lines.
        let samples = work.curve.flatten(self.print.tolerance.output / 2.0);
        let points: Vec<Point3> = samples.iter().map(|sample| sample.point).collect();
        let reach = width / 2.0 + self.most / self.slope;
        let mut along = 0.0;
        let mut add = |point: Point3, along: f64, free: f64, is_corner: bool| {
            let free = free - width / 2.0;
            // Nothing is asked for where the next layer lies on the bead.
            let allowed = if free > 0.0 {
                self.allowed(point, narrowest)
            } else {
                Allowed {
                    lowest: 0.0,
                    highest: 0.0,
                    slope: self.slope,
                    factor: 1.0,
                }
            };
            places.push(Place {
                point,
                along,
                total: before + along,
                rise: self.rise(point, free, &allowed),
                slope: allowed.slope,
                factor: allowed.factor,
                is_corner,
            });
        };
        let Some(first) = points.first() else {
            return before;
        };
        let mut free = self.free(*first, reach);
        add(*first, 0.0, free, true);
        for pair in points.windows(2) {
            let [from, to] = [pair[0], pair[1]];
            let length = from.distance(to);
            let coarse = (length / width).ceil().max(1.0) as usize;
            for piece in 0..coarse {
                let share = |piece: usize| piece as f64 / coarse as f64;
                let (start, end) = (share(piece), share(piece + 1));
                let next = self.free(from.lerp(to, end), reach);
                let step = (end - start) * length;
                if (free + next + step) / 2.0 > width / 2.0 {
                    let fine = (step / SPACING).ceil().max(1.0) as usize;
                    for part in 1..fine {
                        let share = start + (end - start) * part as f64 / fine as f64;
                        let point = from.lerp(to, share);
                        add(
                            point,
                            along + share * length,
                            self.free(point, reach),
                            false,
                        );
                    }
                }
                let is_corner = piece + 1 == coarse;
                let point = if is_corner { to } else { from.lerp(to, end) };
                add(point, along + end * length, next, is_corner);
                free = next;
            }
            along += length;
        }
        before + along
    }

    /// How far a place is from what the next layer covers, but at most `reach` mm.
    fn free(&self, point: Point3, reach: f64) -> f64 {
        let place = Point2::new(point.x, point.y);
        let distances = self.above.iter().map(|above| above.distance(place, reach));
        distances.flatten().fold(reach, f64::min)
    }

    /// How much higher the surface is than the layer. A bead that is `free` mm away from the next layer may only move as far
    /// as it gets back on that way.
    fn rise(&self, point: Point3, free: f64, allowed: &Allowed) -> f64 {
        let limit = allowed.slope * free;
        if limit <= 0.0 {
            return 0.0;
        }
        // The sections say that the surface is between the middles of this layer and the next one. A level one may lie
        // exactly on either, and rounding would then lose it at some places and not at others.
        let middle = self.layer.middle();
        let (low, high) = (middle - FLATNESS, middle + self.layer.height() + FLATNESS);
        let place = Point2::new(point.x, point.y);
        let surface = self.print.tops.highest(place, low, high);
        let rise = surface.map_or(0.0, |surface| surface - self.layer.top);
        rise.clamp(-allowed.lowest, allowed.highest)
            .clamp(-limit, limit)
    }

    /// What a bead that is at least `narrowest` mm wide may do at a place.
    fn allowed(&self, point: Point3, narrowest: f64) -> Allowed {
        let settings = self.print.settings;
        let process = &settings.process;
        let place = from_above(point);
        let (factor, top, slope) = match self.print.field {
            None => (1.0, self.layer.top, self.slope),
            Some(field) => {
                let factor = field.factor(place);
                let left = self.slope - lean(field, place, point.z);
                (factor, field.height(place, point.z), left.max(0.0) / factor)
            }
        };
        let half = self.height / 2.0;
        // A bead is never higher than wide.
        let thickest = process.max_layer_height_mm.min(narrowest) / factor;
        let room = (settings.machine.max_height_mm - top) / factor;
        Allowed {
            lowest: (self.height - process.min_layer_height_mm / factor).clamp(0.0, half),
            highest: (thickest - self.height).min(room).clamp(0.0, half),
            slope,
            factor,
        }
    }

    /// Makes the way of the nozzle nowhere steeper than allowed. Each place only gets nearer to the flat layer, and as
    /// little as possible: `r(s) = min |r(t)| + m |s - t|` over all places `t`, for ways up and ways down on their own.
    ///
    /// # References
    ///
    /// - P. F. Felzenszwalb and D. P. Huttenlocher (2012), *Distance transforms of sampled functions*,
    ///   [doi:10.4086/toc.2012.v008a019](https://doi.org/10.4086/toc.2012.v008a019)
    fn limit(&self, places: &mut [Place]) {
        let last = places.len().saturating_sub(1);
        let mut near = |other: usize, index: usize| {
            let slope = places[index].slope.min(places[other].slope);
            let way = (places[index].total - places[other].total).abs() * slope;
            let rise = places[other].rise;
            let (low, high) = (rise.min(0.0) - way, rise.max(0.0) + way);
            places[index].rise = places[index].rise.clamp(low, high);
        };
        (1..=last).for_each(|index| near(index - 1, index));
        (0..last).rev().for_each(|index| near(index + 1, index));
    }
}

/// The program that is being made.
struct Way {
    steps: Vec<Step>,
    /// Where the nozzle is, if it is not where the flat program has it.
    end: Option<Point3>,
    /// What stands above the layer that is being printed.
    raised: Vec<Raised>,
    /// Radius of the tip of the nozzle, in mm.
    reach: f64,
    /// The most that the nozzle melts, in mm³/s.
    flow: f64,
    /// Whether any bead was moved.
    is_changed: bool,
}

impl Way {
    /// Adds the steps of a layer. `moved` has the places of the beads that are moved.
    fn add(&mut self, steps: &[Step], moved: &[Option<Vec<Place>>]) {
        for (index, step) in steps.iter().enumerate() {
            match (step, moved.get(index).and_then(Option::as_ref)) {
                (Step::Work(work), Some(places)) => self.work(work, places),
                (Step::Work(work), None) => {
                    self.go(work.curve.start(), work.speed);
                    self.steps.push(step.clone());
                }
                (Step::Travel(travel), _) => self.travel(travel),
                (Step::Lean(_) | Step::Event(_), _) => self.steps.push(step.clone()),
            }
        }
    }

    /// Goes straight to where the next bead starts, if the nozzle is not there yet.
    fn go(&mut self, to: Point3, speed: f64) {
        if let Some(from) = self.end.take().filter(|from| from.distance(to) >= SHORTEST) {
            let curve = Line::new(from, to).into();
            self.steps.push(Step::Travel(Travel { curve, speed }));
        }
    }

    /// Travels above everything that was raised in this layer. The nozzle goes down again where the next bead starts.
    fn travel(&mut self, travel: &Travel) {
        let (start, target) = (travel.curve.start(), travel.curve.end());
        let from = self.end.unwrap_or(start);
        let way =
            Bounds2::from_point(from_above(from)).union(Bounds2::from_point(from_above(target)));
        let way = way.expanded(self.reach).unwrap_or(way);
        let met = self
            .raised
            .iter()
            .filter(|raised| raised.bounds.intersects(way));
        let highest = met.map(|raised| raised.top).fold(f64::MIN, f64::max);
        let planned = start.z.max(target.z);
        if self.end.is_none() && highest <= planned {
            self.steps.push(Step::Travel(travel.clone()));
            return;
        }
        let z = highest.max(planned).max(from.z);
        let corners = [Point3 { z, ..from }, Point3 { z, ..target }];
        let mut position = from;
        for corner in corners {
            if position.distance(corner) >= SHORTEST {
                let curve = Line::new(position, corner).into();
                let speed = travel.speed;
                self.steps.push(Step::Travel(Travel { curve, speed }));
                position = corner;
            }
        }
        self.end = (position.distance(target) >= SHORTEST).then_some(position);
    }

    /// Prints a bead along its new places.
    fn work(&mut self, work: &Work, places: &[Place]) {
        let (Engagement::Deposit { width, height }, [first, .., last]) = (work.engagement, places)
        else {
            self.go(work.curve.start(), work.speed);
            self.steps.push(Step::Work(work.clone()));
            return;
        };
        self.is_changed = true;
        self.end = Some(self.end.unwrap_or(work.curve.start()));
        self.go(first.raised(), work.speed);
        for pair in places.windows(2) {
            let [from, to] = [pair[0].raised(), pair[1].raised()];
            let share = [pair[0], pair[1]].map(|place| place.along / last.along);
            let engagement = Engagement::Deposit {
                width: Profile {
                    start: width.at(share[0]) + pair[0].widening(),
                    end: width.at(share[1]) + pair[1].widening(),
                },
                height: Profile {
                    start: height.at(share[0]) + pair[0].rise,
                    end: height.at(share[1]) + pair[1].rise,
                },
            };
            let area = [0.0, 1.0].map(|at| section(engagement, at));
            self.steps.push(Step::Work(Work {
                curve: Line::new(from, to).into(),
                // The nozzle cannot melt more where the bead is thicker.
                speed: work.speed.min(self.flow / area[0].max(area[1])),
                engagement,
                role: work.role,
            }));
            if pair[0].rise.max(pair[1].rise) > HARMLESS {
                let bounds = Bounds2::from_point(from_above(from));
                let bounds = bounds.union(Bounds2::from_point(from_above(to)));
                self.raised.push(Raised {
                    bounds: bounds.expanded(widest(work) / 2.0).unwrap_or(bounds),
                    top: from.z.max(to.z),
                });
            }
        }
        self.end = (last.rise != 0.0).then(|| last.raised());
    }
}

impl Place {
    /// How much wider the bead gets, in mm.
    fn widening(&self) -> f64 {
        ROUND * self.rise * self.factor
    }

    /// Where the nozzle goes.
    fn raised(&self) -> Point3 {
        Point3 {
            z: self.point.z + self.rise,
            ..self.point
        }
    }
}

/// The slope of a curved layer at a place: how much its height changes for each mm in the steepest direction.
fn lean(field: &LayerField, place: Point2, flat: f64) -> f64 {
    /// Distance between the heights that are compared, in mm.
    const SPAN: f64 = 0.5;
    let change = |along: Vec2| {
        let half = along * (SPAN / 2.0);
        (field.height(place + half, flat) - field.height(place - half, flat)) / SPAN
    };
    Vec2::new(change(Vec2::X), change(Vec2::Y)).norm()
}

fn from_above(point: Point3) -> Point2 {
    Point2::new(point.x, point.y)
}

/// A bead that may be on a tread. The others hold something up or are hidden inside.
fn tread(step: &Step) -> Option<&Work> {
    let Step::Work(work) = step else { return None };
    let is_visible = matches!(
        work.role,
        Role::OuterWall | Role::InnerWall | Role::Overhang | Role::SolidInfill
    );
    let is_bead = matches!(work.engagement, Engagement::Deposit { .. });
    (is_visible && is_bead).then_some(work)
}

fn widest(work: &Work) -> f64 {
    match work.engagement {
        Engagement::Deposit { width, .. } => width.start.max(width.end),
        Engagement::Beam { width, .. } | Engagement::Mill { width, .. } => width,
    }
}

fn narrowest(work: &Work) -> f64 {
    match work.engagement {
        Engagement::Deposit { width, .. } => width.start.min(width.end),
        Engagement::Beam { width, .. } | Engagement::Mill { width, .. } => width,
    }
}

/// Leaves out the places whose height is on a line between others, up to [`FLATNESS`].
///
/// # References
///
/// - D. H. Douglas and T. K. Peucker (1973), *Algorithms for the reduction of the number of points required to represent a
///   digitized line or its caricature*,
///   [doi:10.3138/FM57-6770-U75U-7727](https://doi.org/10.3138/FM57-6770-U75U-7727)
/// - [Ramer–Douglas–Peucker algorithm](https://en.wikipedia.org/wiki/Ramer%E2%80%93Douglas%E2%80%93Peucker_algorithm)
fn thin_out(places: &[Place]) -> Vec<Place> {
    let mut is_kept: Vec<bool> = places.iter().map(|place| place.is_corner).collect();
    let corners: Vec<usize> = (0..places.len()).filter(|index| is_kept[*index]).collect();
    let mut open: Vec<(usize, usize)> = corners.windows(2).map(|pair| (pair[0], pair[1])).collect();
    while let Some((start, end)) = open.pop() {
        let (from, to) = (places[start], places[end]);
        let error = |index: &usize| {
            let share = (places[*index].along - from.along) / (to.along - from.along);
            (places[*index].rise - from.rise - (to.rise - from.rise) * share).abs()
        };
        let worst = (start + 1..end).max_by(|a, b| error(a).total_cmp(&error(b)));
        if let Some(worst) = worst.filter(|worst| error(worst) > FLATNESS) {
            is_kept[worst] = true;
            open.extend([(start, worst), (worst, end)]);
        }
    }
    let kept = places.iter().zip(is_kept).filter(|(_, is_kept)| *is_kept);
    kept.map(|(place, _)| *place).collect()
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use slicerin_kernel::Solid;
    use slicerin_motion::verify;

    use super::*;
    use crate::curved::tests::{distances, distances_from, dome, part, planned, settings};
    use crate::settings::LayerShape;

    fn checked(solid: &Solid, settings: &FdmSettings) -> Program {
        let program = planned(solid, settings);
        let verified = verify(&program, &settings.machine(), &Tolerance::default());
        assert!(verified.is_ok(), "{:?}", verified.err());
        let mut end: Option<Point3> = None;
        for step in &program.steps {
            let Some((curve, _)) = step.motion() else {
                continue;
            };
            let gap = end.map_or(0.0, |end| end.distance(curve.start()));
            // The planner leaves out movements that are this short.
            assert!(gap < 0.01, "a gap of {gap} mm");
            end = Some(curve.end());
        }
        program
    }

    fn beads(program: &Program) -> impl Iterator<Item = (&Work, Profile)> {
        program.steps.iter().filter_map(|step| match step {
            Step::Work(work) => match work.engagement {
                Engagement::Deposit { height, .. } => Some((work, height)),
                _ => None,
            },
            _ => None,
        })
    }

    /// Mean distance of the top beads from the surface, without what all have in common.
    fn roughness(distances: &[f64]) -> f64 {
        let count = distances.len() as f64;
        let mean = distances.iter().sum::<f64>() / count;
        distances.iter().map(|d| (d - mean).abs()).sum::<f64>() / count
    }

    #[test]
    fn the_beads_of_a_dome_lie_on_its_surface() {
        let solid = part(dome);
        let rough = [LayerShape::Flat, LayerShape::Antialiased]
            .map(|shape| roughness(&distances(&checked(&solid, &settings(shape)))));
        assert!(rough[1] < 0.4 * rough[0], "{rough:?}");
    }

    /// A roof that is too steep for curved layers next to a dome that they follow, or only a dome with few layers.
    #[test]
    fn curved_layers_can_be_smoother_with_antialiasing() {
        let steep = |x: f64, y: f64| dome(x, y) - 0.12 * (x - 15.0).max(0.0);
        for top in [&steep as &dyn Fn(f64, f64) -> f64, &dome] {
            let solid = part(top);
            let error = |shape| {
                let mut settings = settings(shape);
                // Less than the part needs, so that some steps stay.
                settings.process.max_layer_slope_deg = 6.0;
                let program = checked(&solid, &settings);
                roughness(&distances_from(&program, top))
            };
            let [curved, both] =
                [LayerShape::Conformal, LayerShape::ConformalAntialiased].map(error);
            assert!(both < 0.8 * curved, "{curved} and {both}");
        }
    }

    /// The limits are those of the finished print, not of the space in which it is planned.
    #[test]
    fn antialiased_curved_layers_keep_their_limits() {
        let mut settings = settings(LayerShape::ConformalAntialiased);
        settings.process.max_layer_slope_deg = 6.0;
        let program = checked(&part(dome), &settings);
        let slope = curved::limits(&settings).slope;
        for (work, height) in beads(&program) {
            for height in [height.start, height.end] {
                assert!((0.1 - 1e-3..=0.3 + 1e-3).contains(&height), "{work:?}");
            }
            let (from, to) = (work.curve.start(), work.curve.end());
            let level = from_above(from).distance(from_above(to));
            let most = level * slope * 1.05 + 2.0 * FLATNESS + 0.01;
            assert!((to.z - from.z).abs() <= most, "{work:?}");
        }
    }

    /// Without room to rise, half of the steps stay, and the user has to know why.
    #[test]
    fn beads_that_can_only_sink_are_reported() {
        let codes = |layer: f64| {
            let mut settings = settings(LayerShape::Antialiased);
            settings.process.layer_height_mm = layer;
            let found = std::cell::RefCell::new(Vec::new());
            struct Notes<'a>(&'a std::cell::RefCell<Vec<DiagnosticCode>>);
            impl Monitor for Notes<'_> {
                fn diagnostic(&self, diagnostic: Diagnostic) {
                    self.0.borrow_mut().push(diagnostic.code);
                }
            }
            let origin = Point3::new(-50.0, -50.0, 0.0);
            let input = crate::FdmInput {
                parts: &[crate::FdmPart {
                    solid: &part(dome),
                    origin,
                    supported: None,
                }],
                tolerance: &Tolerance::default(),
            };
            crate::plan(&input, &settings, &Notes(&found)).unwrap();
            found.into_inner().contains(&DiagnosticCode::OnlySinking)
        };
        assert_eq!([codes(0.2), codes(0.3), codes(0.4)], [false, true, true]);
    }

    /// Only a part that ends between two layers changes, and it gets its exact height.
    #[test]
    fn a_level_top_is_at_its_exact_height() {
        for (height, is_same) in [(4.0, true), (4.06, false), (3.95, false)] {
            let solid = part(|_, _| height);
            let [flat, moved] = [LayerShape::Flat, LayerShape::Antialiased]
                .map(|shape| checked(&solid, &settings(shape)));
            assert_eq!(flat == moved, is_same, "{height}");
            let top = beads(&moved).map(|(work, _)| work.curve.start().z);
            let top = top.fold(f64::MIN, f64::max);
            assert!((top - height).abs() < 1e-6, "{top} instead of {height}");
        }
    }

    /// The section of a layer is where its middle is inside the part, so a level top may lie exactly there. Rounding must
    /// not decide from place to place whether the beads sink to it.
    #[test]
    fn a_level_top_in_the_middle_of_a_layer_is_level() {
        for layer in 15..25 {
            let height = 0.2 * (f64::from(layer) + 0.5);
            // A slope next to it gives the level triangles many different corners.
            let solid = part(|x, y| height - 0.1 * (x + 0.37 * y - 22.3).max(0.0));
            let program = checked(&solid, &settings(LayerShape::Antialiased));
            let is_level = |point: Point3| {
                let (x, y) = (point.x - 50.0, point.y - 50.0);
                x + 0.37 * y < 21.0
            };
            let last = program.layers.last().copied().unwrap();
            let mut count = 0;
            for step in &program.steps[last..] {
                let Some(work) = tread(step) else { continue };
                for point in [work.curve.start(), work.curve.end()] {
                    if is_level(point) {
                        assert!((point.z - height).abs() < 1e-6, "{point:?} for {height}");
                        count += 1;
                    }
                }
            }
            assert!((50..1000).contains(&count), "{count} places for {height}");
        }
    }

    #[test]
    fn beads_keep_their_limits_and_their_flow() {
        let settings = settings(LayerShape::Antialiased);
        let program = checked(&part(dome), &settings);
        let slope = curved::limits(&settings).slope;
        let (mut thin, mut thick) = (f64::MAX, f64::MIN);
        for (work, height) in beads(&program) {
            for height in [height.start, height.end] {
                (thin, thick) = (thin.min(height), thick.max(height));
            }
            let (from, to) = (work.curve.start(), work.curve.end());
            let level = from_above(from).distance(from_above(to));
            assert!(
                (to.z - from.z).abs() <= level * slope + 2.0 * FLATNESS,
                "{work:?}"
            );
            let area = section(work.engagement, 0.0).max(section(work.engagement, 1.0));
            assert!(area * work.speed <= settings.material.max_flow_mm3_s * (1.0 + 1e-9));
        }
        assert!(
            thin >= 0.1 - 1e-9 && thick <= 0.3 + 1e-9,
            "from {thin} to {thick}"
        );
        assert!(thick - thin > 0.1, "from {thin} to {thick}");
    }

    /// The top of every bead is where the bottom of the bead and its height say, so that the next layer finds the top of
    /// this one level wherever it lies on it.
    #[test]
    fn what_the_next_layer_covers_is_level() {
        let program = checked(&part(dome), &settings(LayerShape::Antialiased));
        for (work, height) in beads(&program) {
            for (point, height) in [
                (work.curve.start(), height.start),
                (work.curve.end(), height.end),
            ] {
                let layers = (point.z - height) / 0.2;
                assert!((layers - layers.round()).abs() < 1e-6, "{work:?}");
                // The middle of the next layer is where its section is.
                let next = (layers.round() + 1.5) * 0.2;
                let surface = dome(point.x - 50.0, point.y - 50.0);
                if surface > next + 0.05 {
                    assert!((height - 0.2).abs() <= FLATNESS + 1e-9, "{work:?}");
                }
            }
        }
    }

    #[test]
    fn travels_stay_above_what_was_raised() {
        let program = checked(&part(dome), &settings(LayerShape::Antialiased));
        let mut raised: Vec<(Point3, Point3)> = Vec::new();
        for (index, step) in program.steps.iter().enumerate() {
            if program.layers.contains(&index) {
                raised.clear();
            }
            match step {
                Step::Work(work) => raised.push((work.curve.start(), work.curve.end())),
                Step::Travel(travel) => {
                    let (from, to) = (travel.curve.start(), travel.curve.end());
                    let length = from_above(from).distance(from_above(to));
                    for (start, end) in raised.iter().filter(|_| length > 0.5) {
                        let line = Line::new(from_above(from), from_above(to));
                        let top = [0.0, 0.25, 0.5, 0.75, 1.0].map(|at| start.lerp(*end, at));
                        for place in top {
                            let along = line.end - line.start;
                            let share =
                                (from_above(place) - line.start).dot(along) / along.norm_squared();
                            let near = from.lerp(to, share.clamp(0.0, 1.0));
                            let is_below = from_above(near).distance(from_above(place)) < 0.5;
                            assert!(
                                !is_below || near.z >= place.z - 2.0 * HARMLESS,
                                "{travel:?} {place:?}"
                            );
                        }
                    }
                }
                _ => {}
            }
        }
    }

    /// The volume grows and shrinks with the beads.
    #[test]
    fn the_volume_is_that_of_the_part() {
        let mut settings = settings(LayerShape::Antialiased);
        settings.process.infill_density = 1.0;
        let volume = |top: fn(f64, f64) -> f64, shape| {
            settings.process.layer_shape = shape;
            let program = checked(&part(top), &settings);
            let machine = settings.machine();
            let verified = verify(&program, &machine, &Tolerance::default()).unwrap();
            verified.statistics().total().volume
        };
        let mut volume = volume;
        let level = volume(|_, _| 4.0, LayerShape::Flat);
        let higher = volume(|_, _| 4.08, LayerShape::Antialiased);
        let expected = 30.0 * 24.0 * 0.08;
        assert!(
            ((higher - level) / expected - 1.0).abs() < 0.05,
            "{}",
            higher - level
        );
    }

    /// Steep and gentle slopes, tips and heights of layers: the head never meets the print.
    #[test]
    fn slopes_leave_room_for_the_head() {
        for (slope, layer_height_mm) in [
            (0.03, 0.2),
            (0.12, 0.2),
            (0.2, 0.1),
            (0.3, 0.28),
            (0.8, 0.2),
        ] {
            let mut settings = settings(LayerShape::Antialiased);
            settings.process.layer_height_mm = layer_height_mm;
            settings.process.min_layer_height_mm = 0.05;
            settings.process.max_layer_slope_deg = 45.0;
            checked(&part(|x, _| 2.0 + slope * x * 0.3), &settings);
            checked(
                &part(|x, y| 9.0 - slope * 0.25 * ((x - 15.0).abs() + (y - 12.0).abs())),
                &settings,
            );
        }
    }
}

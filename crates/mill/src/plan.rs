//! From solids to a program.

mod contour;
mod indexed;
mod leaning;

use std::cell::RefCell;
use std::sync::Arc;

use slicerin_cam::monitor::{Diagnostic, DiagnosticCode, Monitor, Portion, Stage};
use slicerin_cam::settings::InvalidSetting;
use slicerin_kernel::{
    Arc2, Bounds2, Bounds3, Curve, Cutter, CutterSurface, FillRule, HeightField, Join, Location,
    Obstacles, Outline, Part, Path2, Point2, Point3, Region2, RegionError, Solid, SolidError,
    Tolerance, Vec2, Vec3,
};
use slicerin_motion::{Blank, Event, Head, Machine, Material, Program, Role, Route, Turn};
use thiserror::Error;

use crate::adaptive::{self, Clearing, Task, Trip};
use crate::finish::{self, Free};
use crate::holes::{self, Hole};
use crate::settings::{ClearingPattern, FinishPattern, MillSettings, RotaryAxes, WorkOrigin};
use crate::shadow::{Edge, Shadows, bands};
use crate::way::{Bridges, Feeds, Way};

/// How much of the progress is over after each stage.
const SHARES: [f64; 3] = [0.1, 0.3, 0.35];

/// Sides of sections become arcs that are at most this far away, in mm.
const ARCS: f64 = 0.01;

/// The finest lines on which the material is followed, in mm, and the most of them.
const FINEST: f64 = 0.1;
const MOST_LINES: f64 = 1e6;

/// Where the part has nothing, far below everything.
const NOTHING: f64 = -1e4;

/// The smallest level face that gets a level of its own, in mm².
const LEVEL_AREA: f64 = 0.5;

/// The most levels.
const MOST_LEVELS: f64 = 10_000.0;

/// What to mill, and how accurately.
#[derive(Debug, Clone, Copy)]
pub struct MillInput<'a> {
    /// The parts. Where they overlap, they become one.
    pub parts: &'a [MillPart<'a>],
    /// Accuracy of the geometry.
    pub tolerance: &'a Tolerance,
}

/// A solid and its place.
#[derive(Debug, Clone, Copy)]
pub struct MillPart<'a> {
    /// The solid.
    pub solid: &'a Solid,
    /// The point of the solid, in its own coordinates, that goes to the front left of the bed at the
    /// lower side of the material.
    pub origin: Point3,
}

/// A program, and what is needed to verify and show it. Without rotary axes, Z = 0 is the top of the material, and X and
/// Y begin at the front left of the bed.
///
/// If the machine has rotary axes, that is so while they are at zero. After a
/// [`Turn`](slicerin_motion::Turn), the curves are still where the tool goes in the machine.
#[derive(Debug, Clone, PartialEq)]
pub struct MillPlan {
    /// The program.
    pub program: Program,
    /// The machine with the material in it, for [`verify`](slicerin_motion::verify()).
    pub machine: Machine,
    /// The box of the material.
    pub stock: Bounds3,
    /// Z where each level ends, from the highest one. If the part is turned, this is the highest point of
    /// the part for each side instead.
    pub levels: Vec<f64>,
    /// Where the G-code has its origin. With rotary axes it is the point where they meet.
    pub origin: Point3,
    /// The surface of the parts with all rotary axes at zero, if the machine has such axes.
    pub parts: Option<Obstacles>,
}

/// Why something cannot be milled.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum MillError {
    /// Some settings are not valid.
    #[error("some settings are not valid: {}", join(.0))]
    Settings(Vec<InvalidSetting>),
    /// The tool can only lean if the machine turns the work.
    #[error(
        "the finish `leaning` turns the material while the tool cuts, but the machine has no rotary axes. Choose \
         them in the settings `mill.rotary`, or another finish"
    )]
    NoAxesToLean,
    /// A head with one axis could only tilt, and not reach all around.
    #[error(
        "a head that tilts needs two rotary axes, but the machine has only one. Choose the axes `ac` or `bc` in the \
         settings `mill.rotary`, or the place `table`"
    )]
    HeadNeedsTwoAxes,
    /// The head has to go farther than the machine can.
    #[error(
        "with the pivot {pivot:.1} mm above the holder, the head has to go over {:.1} × {:.1} × {:.1} mm to tilt around \
         the part, but the machine only has {:.1} × {:.1} × {:.1} mm. Use a smaller part, shorter tools, or fewer sides",
        needed.x, needed.y, needed.z, available.x, available.y, available.z
    )]
    NoRoomForHead {
        /// How far the pivot is above the holder, in mm.
        pivot: f64,
        /// How far each axis has to go, in mm.
        needed: slicerin_kernel::Vec3,
        /// How far each axis can go, in mm.
        available: slicerin_kernel::Vec3,
    },
    /// Only a ball touches the surface in the same way however it leans.
    #[error(
        "the finish `leaning` needs a finisher with a ball end: with a diameter of {diameter:.2} mm, its corner \
         radius must be {:.2} mm. Change the finisher, or choose another finish",
        diameter / 2.0
    )]
    NoBall {
        /// The diameter of the finisher, in mm.
        diameter: f64,
    },
    /// There are too many samples of the material.
    #[error(
        "the material is too large to simulate a tool that leans. Use a smaller part or another finish"
    )]
    TooLargeToLean,
    /// There are no parts.
    #[error("there is nothing to mill")]
    Nothing,
    /// The part and the way of the cutter around it are larger than the bed.
    #[error(
        "the cutter has to go around the parts, {around:.1} mm outside of them, from X {:.1} to {:.1} \
         and from Y {:.1} to {:.1} mm, but the bed goes from 0 to {:.1} mm in X and to {:.1} mm in Y. \
         Move the parts towards the middle, turn them, make them smaller or use a thinner cutter",
        min.x, max.x, min.y, max.y, bed.x, bed.y
    )]
    DoesNotFit {
        /// The smallest coordinates.
        min: Point2,
        /// The largest ones.
        max: Point2,
        /// How far the axis of the cutter goes outside of the parts, in mm.
        around: f64,
        /// The size of the bed, in mm.
        bed: Vec2,
    },
    /// The material and the travels above it are higher than the machine.
    #[error(
        "milling this needs {:.1} mm of height, but the machine only has {available:.1} mm: the \
         material is {thickness:.1} mm thick, the tool goes {below:.1} mm below it and travels \
         {clearance:.1} mm above it. Lay the part on another side, divide it, or reduce the clearance",
        thickness + below + clearance
    )]
    TooHigh {
        /// The thickness of the material, in mm.
        thickness: f64,
        /// How far the tools go below it, in mm.
        below: f64,
        /// How far above it the travels are, in mm.
        clearance: f64,
        /// The height of the machine, in mm.
        available: f64,
    },
    /// The part cannot turn below the tool.
    #[error(
        "the tool has to move over {needed:.1} mm of height so that the material can turn below it, but \
         the machine only has {available:.1} mm. Use a smaller part, less material around it, or a \
         smaller table"
    )]
    NoRoomToTurn {
        /// The height that is needed, in mm.
        needed: f64,
        /// The height of the machine, in mm.
        available: f64,
    },
    /// The passes are too thin for the height.
    #[error(
        "there would be more than {MOST_LEVELS} levels; use deeper passes, or larger scallops for the finish"
    )]
    TooManyLevels,
    /// The geometry cannot be calculated.
    #[error(transparent)]
    Region(#[from] RegionError),
    /// A turned part cannot be calculated.
    #[error(transparent)]
    Solid(#[from] SolidError),
    /// The monitor asked to stop.
    #[error("the job was cancelled")]
    Cancelled,
}

fn join(problems: &[InvalidSetting]) -> String {
    let problems: Vec<_> = problems.iter().map(ToString::to_string).collect();
    problems.join("; ")
}

/// Plans how to mill some solids from above.
///
/// What a cutter from above cannot reach stays, such as the space below an overhang. The result is not
/// verified. See [`verify`](slicerin_motion::verify()), which follows the material and refuses a
/// program that would touch the part.
///
/// # References
///
/// - M. Held (1991), *On the Computational Geometry of Pocket Machining*,
///   [doi:10.1007/3-540-54103-9](https://doi.org/10.1007/3-540-54103-9)
/// - [Milling (machining)](https://en.wikipedia.org/wiki/Milling_(machining))
pub fn plan(
    input: &MillInput,
    settings: &MillSettings,
    monitor: &dyn Monitor,
) -> Result<MillPlan, MillError> {
    settings.validate().map_err(MillError::Settings)?;
    if settings.process.finish == FinishPattern::Leaning {
        let finisher = &settings.finisher;
        if settings.rotary.axes == RotaryAxes::None {
            return Err(MillError::NoAxesToLean);
        }
        if (finisher.corner_radius_mm - finisher.diameter_mm / 2.0).abs() > 1e-6 {
            return Err(MillError::NoBall {
                diameter: finisher.diameter_mm,
            });
        }
    }
    if settings.rotary.axes == RotaryAxes::A && settings.rotary.head().is_some() {
        return Err(MillError::HeadNeedsTwoAxes);
    }
    if settings.rotary.axes != RotaryAxes::None {
        return indexed::plan(input, settings, monitor);
    }
    let job = Job::new(input, settings)?;
    monitor.progress(SHARES[0] / 4.0);
    let shadows = job.shadows()?;
    if monitor.is_cancelled() {
        return Err(MillError::Cancelled);
    }
    monitor.progress(SHARES[0]);
    let cutter = &settings.cutter;
    let process = &settings.process;
    let feeds = Feeds {
        tool: cutter.tool(),
        spindle: cutter.spindle_rpm,
        feed: cutter.feed_mm_s,
        plunge: cutter.plunge_mm_s,
        depth: cutter.step_down_mm,
    };
    let mut way = Way {
        route: Route::default(),
        clearance: process.clearance_mm,
        travel: settings.machine.max_speed_xy_mm_s,
        slope: libm::tan(process.ramp_angle_deg.to_radians()),
        feeds,
    };
    let corner = Point3::new(job.stock.min().x, job.stock.min().y, way.clearance);
    way.route.travel(corner, way.travel);
    if settings.machine.coolant {
        way.route.event(Event::Coolant(true));
    }

    let start = settings.machine.spindle_start_s;
    way.use_tool(feeds, start);
    job.rough(&mut way, &shadows, monitor)?;
    if !job.holes.is_empty() {
        let drill = &settings.drill;
        way.route.event(Event::Spindle(0.0));
        let feeds = Feeds {
            tool: drill.tool(),
            spindle: drill.spindle_rpm,
            feed: drill.plunge_mm_s,
            plunge: drill.plunge_mm_s,
            depth: drill.peck_mm,
        };
        way.use_tool(feeds, start);
        holes::drill(&mut way, &job.holes, drill, process.through_mm, 0.0);
    }
    monitor.progress(SHARES[2]);
    if process.finish != FinishPattern::None {
        let finisher = &settings.finisher;
        way.route.event(Event::Spindle(0.0));
        let feeds = Feeds {
            tool: finisher.tool(),
            spindle: finisher.spindle_rpm,
            feed: finisher.feed_mm_s,
            plunge: finisher.plunge_mm_s,
            depth: process.allowance_mm.max(process.scallop_mm),
        };
        way.use_tool(feeds, start);
        // The finish begins where the other tools ended.
        let machine = job.machine()?;
        let blanks = match &machine.head {
            Head::Spindle { blanks, .. } => &blanks[..],
            _ => &[],
        };
        let mut material = Material::new(blanks).ok_or(MillError::Nothing)?;
        indexed::simulate(&mut material, way.route.steps(), &mut None, input);
        let finishing = Portion::new(monitor, [SHARES[2] + 0.05, 1.0]);
        finishing.progress(0.0);
        job.finish(&mut way, &shadows, material.surface(), &finishing)?;
    }
    way.up();
    way.route.event(Event::Spindle(0.0));
    if settings.machine.coolant {
        way.route.event(Event::Coolant(false));
    }
    way.route.travel(corner, way.travel);
    if monitor.is_cancelled() {
        return Err(MillError::Cancelled);
    }
    monitor.progress(1.0);
    Ok(MillPlan {
        program: way.route.finish(),
        machine: job.machine()?,
        stock: job.stock,
        origin: match settings.machine.origin {
            WorkOrigin::StockCorner => Point3::new(job.stock.min().x, job.stock.min().y, 0.0),
            WorkOrigin::StockCenter => {
                let center = job.stock.center();
                Point3::new(center.x, center.y, 0.0)
            }
            WorkOrigin::Bed => Point3::ORIGIN,
        },
        levels: job.levels,
        parts: None,
    })
}

/// The most pockets whose clearing is kept for the next levels.
const KEPT: usize = 8;

/// A pocket that was cleared, with the step between its lines and the radius of the cutter.
struct Cleared {
    pocket: Region2,
    step: f64,
    radius: f64,
    clearing: Arc<Clearing>,
}

/// What does not change while planning.
struct Job<'a> {
    settings: &'a MillSettings,
    tolerance: &'a Tolerance,
    /// The solids with how much they move.
    parts: Vec<(&'a Solid, Vec3)>,
    surface: CutterSurface,
    stock: Bounds3,
    /// Z where each level of the first cutter ends, from the highest one.
    levels: Vec<f64>,
    /// The same for the lines of equal height of the finish.
    waterlines: Vec<f64>,
    holes: Vec<Hole>,
    /// The last pockets. Along a vertical wall, each level has the same one as the level before.
    cleared: RefCell<Vec<Cleared>>,
}

impl<'a> Job<'a> {
    fn new(input: &MillInput<'a>, settings: &'a MillSettings) -> Result<Self, MillError> {
        let bounds = |part: &MillPart| {
            let bounds = part.solid.bounds();
            let place = |point: Point3| Point3::ORIGIN + (point - part.origin);
            Bounds3::from_point(place(bounds.min())).union(Bounds3::from_point(place(bounds.max())))
        };
        let all = input.parts.iter().map(bounds).reduce(Bounds3::union);
        let all = all.ok_or(MillError::Nothing)?;
        let thickness = all.max().z + settings.stock.top_margin_mm;
        let process = &settings.process;
        let radius = settings
            .cutter
            .diameter_mm
            .max(settings.finisher.diameter_mm)
            / 2.0;
        let around = radius + process.allowance_mm;
        let machine = &settings.machine;
        let below = holes::lowest(&settings.drill, process.through_mm);
        let (min, max) = (
            Point2::new(all.min().x - around, all.min().y - around),
            Point2::new(all.max().x + around, all.max().y + around),
        );
        let is_inside = min.x >= 0.0
            && min.y >= 0.0
            && max.x <= machine.bed_width_mm
            && max.y <= machine.bed_depth_mm;
        if !is_inside {
            return Err(MillError::DoesNotFit {
                min,
                max,
                around,
                bed: Vec2::new(machine.bed_width_mm, machine.bed_depth_mm),
            });
        }
        let clearance = process.clearance_mm;
        if thickness + below + clearance > machine.max_height_mm {
            return Err(MillError::TooHigh {
                thickness,
                below,
                clearance,
                available: machine.max_height_mm,
            });
        }
        // The material may not be larger than the bed.
        let margin = settings.stock.side_margin_mm;
        let corners = [
            Point3::new(
                (all.min().x - margin).max(0.0),
                (all.min().y - margin).max(0.0),
                -thickness,
            ),
            Point3::new(
                (all.max().x + margin).min(machine.bed_width_mm),
                (all.max().y + margin).min(machine.bed_depth_mm),
                0.0,
            ),
        ];
        let stock = Bounds3::from_point(corners[0]).union(Bounds3::from_point(corners[1]));
        // From the coordinates of each solid to those of the machine, where the top is zero.
        let parts = input.parts.iter().map(|part| {
            let offset = Point3::ORIGIN - part.origin - Vec3::new(0.0, 0.0, thickness);
            (part.solid, offset)
        });
        let parts: Vec<_> = parts.collect();
        let surface = CutterSurface::new(parts.iter().copied());
        let holes = holes::find(
            &parts,
            &surface,
            &settings.drill,
            -thickness,
            process.through_mm,
            input.tolerance,
        );
        let last = -thickness - process.through_mm;
        let mut wanted = level_faces(&parts, 0.0);
        wanted.retain(|height| *height < 0.0 && *height > -thickness);
        wanted.push(last);
        if process.tabs > 0 {
            // The bridges begin at a level.
            wanted.push((process.tab_height_mm - thickness).min(-1e-3));
        }
        let mut waterlines = Vec::new();
        if matches!(
            process.finish,
            FinishPattern::Waterline | FinishPattern::Both
        ) {
            let step = finish::spacing(settings.finisher.tool().cutter, process.scallop_mm);
            waterlines = divided(&[last], 0.0, step)?;
        }
        Ok(Self {
            levels: divided(&wanted, 0.0, settings.cutter.step_down_mm)?,
            waterlines,
            settings,
            tolerance: input.tolerance,
            parts,
            surface,
            stock,
            holes,
            cleared: RefCell::default(),
        })
    }

    /// Where the parts are at all heights that a cutter needs.
    fn shadows(&self) -> Result<Shadows, MillError> {
        let mut heights = vec![self.stock.min().z];
        let settings = self.settings;
        for (levels, cutter, edge) in [
            (&self.levels, settings.cutter.tool().cutter, Edge::Outside),
            (
                &self.waterlines,
                settings.finisher.tool().cutter,
                Edge::Close,
            ),
        ] {
            let bands = bands(cutter, edge);
            for level in levels {
                heights.extend(bands.iter().map(|(up, _)| self.above_bottom(level + up)));
            }
        }
        Ok(Shadows::new(&self.parts, heights, ARCS, self.tolerance)?)
    }

    /// There is nothing to cut through below the parts, but what is above still counts.
    fn above_bottom(&self, height: f64) -> f64 {
        height.max(self.stock.min().z)
    }

    /// Where the axis of a cutter must not be at a height.
    fn blocked(
        &self,
        shadows: &Shadows,
        cutter: (Cutter, Edge),
        height: f64,
        margin: f64,
    ) -> Result<Region2, MillError> {
        let height = self.above_bottom(height);
        let bands = bands(cutter.0, cutter.1);
        Ok(shadows.blocked(&bands, height, margin, self.tolerance)?)
    }

    /// Removes the material at each level.
    fn rough(
        &self,
        way: &mut Way,
        shadows: &Shadows,
        monitor: &dyn Monitor,
    ) -> Result<(), MillError> {
        let (settings, tolerance) = (self.settings, self.tolerance);
        let process = &settings.process;
        let cutter = way.feeds.tool.cutter;
        let radius = cutter.radius();
        let margin = if process.finish == FinishPattern::None {
            0.0
        } else {
            process.allowance_mm
        };
        let bottom = shadows.at(self.stock.min().z);
        let grown = |region: &Region2, distance: f64| {
            let grown = region.offset(distance, Join::Round, tolerance);
            grown.map(|grown| grown.region)
        };
        // Only what the part needs is removed, and not the rest of the material.
        let filled: Vec<Path2> = bottom.parts().iter().map(|p| p.outer().clone()).collect();
        let filled = Region2::from_loops(&filled, FillRule::NonZero, tolerance)?.region;
        let everything = grown(&filled, radius + margin)?;
        let drilled = self.drilled()?;
        let mut bridges = Bridges::new(
            bottom.parts().iter().map(slicerin_kernel::Part::outer),
            process.tabs,
            process.tab_width_mm,
        );
        bridges.top = self.stock.min().z + process.tab_height_mm;
        self.report_narrow(bottom, &drilled, cutter, monitor)?;

        let step = settings.cutter.step_over * settings.cutter.diameter_mm;
        let mut above = 0.0;
        let count = self.levels.len();
        for (index, &height) in self.levels.iter().enumerate() {
            if monitor.is_cancelled() {
                return Err(MillError::Cancelled);
            }
            let mut blocked = self.blocked(shadows, (cutter, Edge::Outside), height, margin)?;
            if !drilled.is_empty() {
                blocked = blocked.union(&drilled, tolerance)?.region;
            }
            let has_bridges = process.tabs > 0 && height < bridges.top - 1e-9;
            let reach = if has_bridges { &filled } else { &everything };
            let area = reach.difference(&blocked, tolerance)?.region;
            let walls = Outline::new(&blocked, 2.0 * tolerance.fit);
            let mut contours: Vec<&Path2> = blocked.loops().collect();
            // Every pocket is finished before the next one.
            let mut pockets: Vec<_> = area.parts().iter().collect();
            while !pockets.is_empty() {
                let pocket = pockets.swap_remove(nearest(&pockets, way.place()));
                let pocket = self.normalized(pocket)?;
                // Where the pocket ends without a wall, its own edge is also a ring.
                let is_wall = |path: &Path2| {
                    let curves = path.curves().iter();
                    let mut points = curves.flat_map(|curve| [curve.start(), curve.point(0.5)]);
                    points.all(|point| walls.locate(point) == Location::Boundary)
                };
                let levels = [above, height];
                let free = self.clear_pocket(way, &pocket, is_wall, Role::Rough, step, levels)?;
                let border = Outline::new(&pocket, 2.0 * tolerance.fit);
                let (own, others) = contours.into_iter().partition(|path| {
                    let mut starts = path.curves().iter().map(slicerin_kernel::Curve::start);
                    starts.any(|start| border.locate(start) != Location::Outside)
                });
                contours = others;
                let own: Vec<&Path2> = own;
                for path in own {
                    let bridges = has_bridges.then_some(&bridges);
                    let levels = [above, height];
                    self.around(way, path, false, levels, Role::Cut, Some(&free), bridges);
                }
            }
            for path in contours {
                // The outline of a drilled hole is not a contour of the part.
                let is_drilled = self.holes.iter().any(|hole| {
                    let bounds = path.bounds(tolerance.fit);
                    hole.center.distance(bounds.center()) < tolerance.fit
                        && blocked_by(&drilled, path)
                });
                if !is_drilled {
                    let bridges = has_bridges.then_some(&bridges);
                    self.around(way, path, false, [above, height], Role::Cut, None, bridges);
                }
            }
            let paths: Vec<Path2> = blocked.loops().cloned().collect();
            monitor.stage(Stage {
                layer: index,
                name: "contours",
                paths: &paths,
            });
            let share = (index + 1) as f64 / count as f64;
            monitor.progress(SHARES[0] + (SHARES[1] - SHARES[0]) * share);
            above = height;
        }
        way.up();
        Ok(())
    }

    /// A part of a region as a region of its own.
    fn normalized(&self, part: &Part) -> Result<Region2, MillError> {
        let loops: Vec<Path2> = part.loops().cloned().collect();
        Ok(Region2::from_loops(&loops, FillRule::Positive, self.tolerance)?.region)
    }

    /// Removes the material in a pocket between two heights. At its edges, except where they are walls
    /// for the caller, the cutter goes along them. Returns where the cutter can move freely.
    fn clear_pocket(
        &self,
        way: &mut Way,
        pocket: &Region2,
        is_wall: impl Fn(&Path2) -> bool,
        edge_role: Role,
        step: f64,
        levels: [f64; 2],
    ) -> Result<Outline, MillError> {
        let tolerance = self.tolerance;
        let grown = |distance: f64| {
            let grown = pocket.offset(distance, Join::Round, tolerance);
            grown.map(|grown| grown.region)
        };
        let mut rings = Vec::new();
        loop {
            // From the original each time, so that errors do not add up.
            let inner = grown(-step * (rings.len() + 1) as f64)?;
            if inner.is_empty() {
                break;
            }
            rings.push(inner);
        }
        let free = Outline::new(&grown(0.02)?, tolerance.fit);
        let edges: Vec<&Path2> = pocket.loops().filter(|path| !is_wall(path)).collect();
        let is_cleared = self.settings.process.clearing == ClearingPattern::Adaptive
            && self.clear(way, pocket, &rings, step, levels)?;
        if is_cleared {
            rings.clear();
        }
        for ring in rings.iter().rev() {
            for path in ring.loops() {
                self.around(way, path, true, levels, Role::Rough, Some(&free), None);
            }
        }
        // Clearing leaves a film at the edges, and the next level comes down fast beside it.
        for path in edges {
            self.around(way, path, true, levels, edge_role, Some(&free), None);
        }
        Ok(free)
    }

    /// Goes around a closed line with the part at the side that the settings ask for.
    ///
    /// The spindle turns clockwise. If the material is at the right of the cutter, its edge moves
    /// against the feed.
    ///
    /// # References
    ///
    /// - [Milling: climb and conventional](https://en.wikipedia.org/wiki/Milling_cutter#Conventional_milling_versus_climb_milling)
    #[allow(clippy::too_many_arguments)] // They all differ from one call to the next.
    fn around(
        &self,
        way: &mut Way,
        path: &Path2,
        is_material_right: bool,
        levels: [f64; 2],
        role: Role,
        free: Option<&Outline>,
        bridges: Option<&Bridges>,
    ) {
        if is_material_right == self.settings.process.climb {
            way.around(path, levels, role, free, bridges);
        } else {
            way.around(&path.reversed(), levels, role, free, bridges);
        }
    }

    /// Clears a pocket with a limited contact. Returns whether nothing is left for rings.
    fn clear(
        &self,
        way: &mut Way,
        pocket: &Region2,
        rings: &[Region2],
        step: f64,
        [above, height]: [f64; 2],
    ) -> Result<bool, MillError> {
        let radius = way.feeds.tool.cutter.radius();
        let known = self.cleared.borrow().iter().find_map(|known| {
            let is_same = known.step == step && known.radius == radius && known.pocket == *pocket;
            is_same.then(|| known.clearing.clone())
        });
        let clearing = match known {
            Some(clearing) => clearing,
            None => {
                let clearing = Arc::new(self.cleared(pocket, rings, step, radius)?);
                let mut cleared = self.cleared.borrow_mut();
                if cleared.len() == KEPT {
                    cleared.remove(0);
                }
                cleared.push(Cleared {
                    pocket: pocket.clone(),
                    step,
                    radius,
                    clearing: clearing.clone(),
                });
                clearing
            }
        };
        for trip in &clearing.trips {
            match trip {
                Trip::Enter(circle) => {
                    // The material that is left is outside of the circle, on its right.
                    self.around(way, circle, true, [above, height], Role::Rough, None, None);
                }
                Trip::Pass { path, is_linked } => {
                    let start = path.start();
                    let start = Point3::new(start.x, start.y, height);
                    if *is_linked {
                        way.cut_to(start, way.feeds.feed, Role::Rough);
                    } else {
                        way.arrive(path.start(), above);
                        way.cut_to(start, way.feeds.plunge, Role::Entry);
                    }
                    way.along(path, [height; 2], way.feeds.feed, Role::Rough);
                }
            }
        }
        Ok(!clearing.is_partial)
    }

    /// The way through a pocket with a limited contact.
    fn cleared(
        &self,
        pocket: &Region2,
        rings: &[Region2],
        step: f64,
        radius: f64,
    ) -> Result<Clearing, RegionError> {
        let (min, max) = (self.stock.min(), self.stock.max());
        let corners = [min, max].map(|corner| Point2::new(corner.x, corner.y));
        adaptive::clear(&Task {
            pocket,
            rings,
            step,
            radius,
            stock: Bounds2::from_point(corners[0]).union(Bounds2::from_point(corners[1])),
            // The contact on a straight line.
            contact: libm::acos((1.0 - step / radius).clamp(-1.0, 1.0)),
            is_right: self.settings.process.climb,
            tolerance: self.tolerance,
        })
    }

    /// Where the drill makes the holes, so that the cutter stays out.
    fn drilled(&self) -> Result<Region2, MillError> {
        // The cutter passes over the edge of the hole, but its axis is outside.
        let radius = self.settings.drill.diameter_mm / 2.0;
        let discs = self.holes.iter().filter_map(|hole| {
            let circle = Arc2::circle(hole.center, radius)?;
            Path2::new(vec![circle.into()], 0.0).ok()
        });
        let discs: Vec<Path2> = discs.collect();
        Ok(Region2::from_loops(&discs, FillRule::NonZero, self.tolerance)?.region)
    }

    /// Tells where the cutter does not fit.
    ///
    /// # References
    ///
    /// - [Opening (morphology)](https://en.wikipedia.org/wiki/Opening_(morphology))
    fn report_narrow(
        &self,
        bottom: &Region2,
        drilled: &Region2,
        cutter: Cutter,
        monitor: &dyn Monitor,
    ) -> Result<(), MillError> {
        let tolerance = self.tolerance;
        let radius = cutter.radius();
        let solid = bottom.union(drilled, tolerance)?.region;
        let closed = solid.offset(radius, Join::Round, tolerance)?.region;
        let closed = closed.offset(-radius, Join::Round, tolerance)?.region;
        let left = closed.difference(&solid, tolerance)?.region;
        for part in left.parts() {
            let loops: Vec<Path2> = part.loops().cloned().collect();
            let region = Region2::from_loops(&loops, FillRule::Positive, tolerance)?.region;
            // The round corners that every cutter leaves are not worth a warning.
            if region.area(1e-3) > 0.5 * radius * radius
                && let Some(bounds) = region.bounds(tolerance.fit)
            {
                let size = bounds.size();
                monitor.diagnostic(Diagnostic {
                    size: Some([size.x, size.y]),
                    ..Diagnostic::new(
                        DiagnosticCode::CutterTooLarge,
                        self.levels.len() - 1,
                        bounds.center(),
                    )
                });
            }
        }
        Ok(())
    }

    /// Makes the final surface.
    fn finish(
        &self,
        way: &mut Way,
        shadows: &Shadows,
        left: &HeightField,
        monitor: &dyn Monitor,
    ) -> Result<(), MillError> {
        let process = &self.settings.process;
        let cutter = way.feeds.tool.cutter;
        let lowest = self.stock.min().z - process.through_mm;
        let bottom = shadows.at(self.stock.min().z);
        let mut bridges = Bridges::new(
            bottom.parts().iter().map(slicerin_kernel::Part::outer),
            process.tabs,
            process.tab_width_mm,
        );
        bridges.top = self.stock.min().z + process.tab_height_mm;
        let drilled = self.drilled()?;
        let mut free = Free { left, last: None };
        let has_parallel = matches!(
            process.finish,
            FinishPattern::Parallel | FinishPattern::Both
        );
        let [lines, parallel] = finish::shares(!self.waterlines.is_empty(), has_parallel)
            .map(|range| Portion::new(monitor, range));
        for (index, &height) in self.waterlines.iter().enumerate() {
            if monitor.is_cancelled() {
                return Err(MillError::Cancelled);
            }
            lines.progress(index as f64 / self.waterlines.len() as f64);
            let mut blocked = self.blocked(shadows, (cutter, Edge::Close), height, 0.0)?;
            if !drilled.is_empty() {
                blocked = blocked.union(&drilled, self.tolerance)?.region;
            }
            let is_near_bridge = |place: Point2| {
                let reach = f64::midpoint(process.tab_width_mm, 2.0 * cutter.radius());
                let mut places = bridges.places.iter();
                process.tabs > 0 && places.any(|bridge| bridge.distance(place) < reach)
            };
            let floor = |place| {
                if is_near_bridge(place) {
                    height.max(bridges.top)
                } else {
                    height
                }
            };
            for path in blocked.loops() {
                let path = if process.climb {
                    path.reversed()
                } else {
                    path.clone()
                };
                finish::waterline(way, &self.surface, &path, &free, floor);
            }
            free.last = Some((blocked, height));
        }
        way.up();
        if has_parallel && let Some(area) = bottom.bounds(self.tolerance.fit) {
            let area = area.expanded(cutter.radius()).unwrap_or(area);
            let spacing = finish::spacing(cutter, process.scallop_mm);
            // Above the bridges, so that they stay.
            let lowest = if process.tabs > 0 {
                bridges.top.max(lowest)
            } else {
                lowest
            };
            finish::parallel(way, &self.surface, area, lowest, spacing, &parallel);
        }
        Ok(())
    }

    /// The machine with the material in it.
    fn machine(&self) -> Result<Machine, MillError> {
        let settings = self.settings;
        let machine = &settings.machine;
        let (min, max) = (self.stock.min(), self.stock.max());
        let corners = [Point2::new(min.x, min.y), Point2::new(max.x, max.y)];
        let area = Bounds2::from_point(corners[0]).union(Bounds2::from_point(corners[1]));
        let size: Vec2 = area.size();
        let step = (size.x * size.y / MOST_LINES).sqrt().max(FINEST);
        let stock = HeightField::new(area, step, 0.0).ok_or(MillError::Nothing)?;
        let mut part = HeightField::new(area, step, NOTHING).ok_or(MillError::Nothing)?;
        let mut undersides = part.clone();
        let mut part_volume = 0.0;
        for (solid, offset) in &self.parts {
            part.cover(solid, *offset);
            undersides.cover_undersides(solid, *offset);
            part_volume += solid.volume();
        }
        let below = holes::lowest(&settings.drill, settings.process.through_mm);
        let corners = [
            Point3::new(0.0, 0.0, min.z - below),
            Point3::new(
                machine.bed_width_mm,
                machine.bed_depth_mm,
                settings.process.clearance_mm,
            ),
        ];
        let area = Bounds3::from_point(corners[0]).union(Bounds3::from_point(corners[1]));
        Ok(Machine {
            work_area: area,
            motion: settings.limits(),
            head: Head::Spindle {
                max_speed: machine.max_spindle_rpm,
                blanks: Arc::new([Blank {
                    turn: Turn::NONE,
                    stock,
                    part,
                    undersides,
                    lowest: min.z,
                    holding: None,
                    part_volume,
                }]),
                swing: 0.0,
                rotary: None,
                leaning: None,
                nose: machine.nose(),
            },
        })
    }
}

/// Whether a line is the edge of the holes for the drill.
fn blocked_by(drilled: &Region2, path: &Path2) -> bool {
    let start = path.start();
    drilled.loops().any(|hole| {
        hole.curves()
            .iter()
            .any(|curve| curve.closest(start, 1e-3).point.distance(start) < 1e-2)
    })
}

/// The area that starts nearest to a place.
fn nearest(pockets: &[&Part], from: Point2) -> usize {
    let distances = pockets.iter().map(|pocket| {
        let start = pocket.outer().starting_near(from).start();
        start.distance(from)
    });
    let nearest = distances.enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
    nearest.map_or(0, |(index, _)| index)
}

/// The heights of the level faces that look up. Each one needs a pass that ends there. The corners of a
/// face may differ by `error`, because turning a part rounds them; then its highest point counts.
fn level_faces(parts: &[(&Solid, Vec3)], error: f64) -> Vec<f64> {
    let mut faces: Vec<(f64, f64)> = Vec::new();
    for (solid, offset) in parts {
        for [a, b, c] in solid.mesh().corners() {
            let double = (b - a).cross(c - a);
            let (low, high) = (a.z.min(b.z).min(c.z), a.z.max(b.z).max(c.z));
            // Triangles that are small and steep may also have almost the same heights.
            let is_level = high == low || high - low <= error && double.z > 0.999 * double.norm();
            if is_level && double.z > 0.0 {
                faces.push((high + offset.z, double.z / 2.0));
            }
        }
    }
    faces.sort_by(|a, b| a.0.total_cmp(&b.0));
    let groups = faces.chunk_by(|a, b| b.0 - a.0 <= error);
    let large = groups.filter(|group| group.iter().map(|face| face.1).sum::<f64>() >= LEVEL_AREA);
    large.map(|group| group[group.len() - 1].0).collect()
}

/// From a top to the lowest of some heights below it, with at most `step` between two of them. All of them
/// are there.
fn divided(wanted: &[f64], top: f64, step: f64) -> Result<Vec<f64>, MillError> {
    let mut wanted = wanted.to_vec();
    wanted.sort_by(|a, b| b.total_cmp(a));
    wanted.dedup();
    let mut levels = Vec::new();
    let mut last = top;
    for height in wanted {
        let count = ((last - height) / step - 1e-9).ceil().max(1.0);
        if count + levels.len() as f64 > MOST_LEVELS {
            return Err(MillError::TooManyLevels);
        }
        for index in 1..=count as u32 {
            let share = f64::from(index) / count;
            levels.push(if index == count as u32 {
                height
            } else {
                last + (height - last) * share
            });
        }
        last = height;
    }
    Ok(levels)
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use slicerin_kernel::{Affine3, Line, Rotation3};
    use slicerin_motion::{Problem, Statistics, Step, verify};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const TOLERANCE: Tolerance = Tolerance {
        grid: 1e-6,
        chord: 1e-3,
        fit: 1e-2,
        output: 1e-2,
    };

    fn polygon(points: &[(f64, f64)]) -> Path2 {
        let points: Vec<_> = points.iter().map(|(x, y)| Point2::new(*x, *y)).collect();
        let sides = (0..points.len()).map(|i| Line::new(points[i], points[(i + 1) % points.len()]));
        Path2::new(sides.map(Into::into).collect(), 0.0).unwrap()
    }

    fn circle(x: f64, y: f64, radius: f64) -> Path2 {
        let circle = Arc2::circle(Point2::new(x, y), radius).unwrap();
        Path2::new(vec![circle.into()], 0.0).unwrap()
    }

    fn block(paths: &[Path2], height: f64) -> Solid {
        let region = Region2::from_loops(paths, FillRule::EvenOdd, &TOLERANCE).unwrap();
        Solid::extrusion(&region.region, height, &TOLERANCE).unwrap()
    }

    fn rectangle(x: f64, y: f64, width: f64, depth: f64) -> Path2 {
        polygon(&[
            (x, y),
            (x + width, y),
            (x + width, y + depth),
            (x, y + depth),
        ])
    }

    fn at(solid: &Solid) -> MillPart<'_> {
        MillPart {
            solid,
            origin: Point3::new(-50.0, -50.0, solid.bounds().min().z),
        }
    }

    #[derive(Default)]
    struct Codes(RefCell<Vec<DiagnosticCode>>);
    impl Monitor for Codes {
        fn diagnostic(&self, diagnostic: Diagnostic) {
            self.0.borrow_mut().push(diagnostic.code);
        }
    }

    /// Plans and verifies. Also returns the largest height that remains above the part.
    fn milled(
        solid: &Solid,
        settings: &MillSettings,
    ) -> (MillPlan, Statistics, f64, Vec<DiagnosticCode>) {
        let codes = Codes::default();
        let input = MillInput {
            parts: &[at(solid)],
            tolerance: &TOLERANCE,
        };
        let plan = plan(&input, settings, &codes).unwrap();
        let verified = verify(&plan.program, &plan.machine, &TOLERANCE);
        let verified = verified.unwrap_or_else(|problems| panic!("{problems:?}"));
        let Head::Spindle { blanks, .. } = &plan.machine.head else {
            unreachable!()
        };
        let left = verified.remains()[0].heights();
        let wanted = blanks[0].part.heights();
        let above = left.iter().zip(wanted);
        // Some lines at the walls are always on the wrong side, and a ball does not reach the foot of
        // a steep one.
        let share = if settings.process.finish == FinishPattern::None {
            97
        } else {
            80
        };
        let mut above: Vec<f32> = above
            .filter(|(_, wanted)| **wanted > NOTHING as f32)
            .map(|(left, wanted)| left - wanted)
            .collect();
        above.sort_by(f32::total_cmp);
        let above = f64::from(above[above.len() * share / 100]);
        let statistics = verified.statistics().clone();
        (plan, statistics, above, codes.0.into_inner())
    }

    #[test]
    fn a_plate_with_a_hole_is_cut_out() {
        let plate = block(
            &[rectangle(0.0, 0.0, 60.0, 40.0), circle(30.0, 20.0, 8.0)],
            6.0,
        );
        let (plan, statistics, above, codes) = milled(&plate, &MillSettings::default());
        assert!(above < 1e-3, "{above}");
        assert_eq!(codes, []);
        assert_eq!(plan.levels.last(), Some(&-6.2));
        assert_eq!(plan.origin, Point3::new(40.0, 40.0, 0.0));
        // A slot of 6 mm around it and the hole, 6.2 mm deep but without the bridges.
        let slot = 6.0 * (200.0 + std::f64::consts::PI * 6.0);
        let hole = std::f64::consts::PI * 64.0;
        let expected = 6.0 * (slot + hole) + 0.2 * (slot + hole);
        let bridges = 4.0 * 5.0 * 6.0 * 1.7;
        let difference = statistics.removed - (expected - bridges);
        assert!(
            difference.abs() < 0.03 * expected,
            "{difference} {expected}"
        );
    }

    /// Between two lines of equal height, a new place may still have material from a level of the first cutter.
    #[test]
    fn a_ball_is_finished_with_all_lines() {
        let half = Arc2::new(
            Point2::ORIGIN,
            15.0,
            -std::f64::consts::FRAC_PI_2,
            std::f64::consts::PI,
        )
        .unwrap();
        let axis = Line::new(half.end(), half.start());
        let half = Path2::new(vec![half.into(), axis.into()], 1e-9).unwrap();
        let half = Region2::from_loops(&[half], FillRule::NonZero, &TOLERANCE)
            .unwrap()
            .region;
        let ball = Solid::revolution(&half, std::f64::consts::TAU, &TOLERANCE).unwrap();
        let mut settings = MillSettings::default();
        settings.process.finish = FinishPattern::Both;
        settings.finisher.diameter_mm = 3.0;
        settings.finisher.corner_radius_mm = 1.5;
        let input = MillInput {
            parts: &[at(&ball)],
            tolerance: &TOLERANCE,
        };
        let plan = plan(&input, &settings, &()).unwrap();
        if let Err(problems) = verify(&plan.program, &plan.machine, &TOLERANCE) {
            panic!("{problems:?}");
        }
    }

    /// The ball of the finish is partly above the upper edge of a wall there.
    #[test]
    fn upper_edges_stay_with_coarse_lines() {
        let cube = block(&[rectangle(0.0, 0.0, 20.0, 20.0)], 20.0);
        let mut settings = MillSettings::default();
        settings.process.finish = FinishPattern::Waterline;
        for scallop in [0.05, 0.1, 0.2, 0.4] {
            settings.process.scallop_mm = scallop;
            let input = MillInput {
                parts: &[at(&cube)],
                tolerance: &TOLERANCE,
            };
            let plan = plan(&input, &settings, &()).unwrap();
            if let Err(problems) = verify(&plan.program, &plan.machine, &TOLERANCE) {
                panic!("{scallop}: {problems:?}");
            }
        }
    }

    #[test]
    fn adaptive_clearing_leaves_the_same_part() {
        let plate = block(&[rectangle(0.0, 0.0, 60.0, 40.0)], 10.0);
        let hole = block(
            &[
                rectangle(8.0, 8.0, 44.0, 24.0),
                circle(30.0, 20.0, 4.0),
                // A slot that is too narrow for more than rings.
                rectangle(51.0, 16.0, 5.0, 7.0),
            ],
            20.0,
        );
        let up = Affine3::translation(Vec3::new(0.0, 0.0, 4.5));
        let hole = hole.transformed(up, &TOLERANCE).unwrap();
        let part = plate.difference(&hole, &TOLERANCE).unwrap();
        let mut settings = MillSettings::default();
        let (_, rings, _, _) = milled(&part, &settings);
        settings.process.clearing = ClearingPattern::Adaptive;
        for climb in [true, false] {
            settings.process.climb = climb;
            let (_, statistics, above, _) = milled(&part, &settings);
            assert!(above < 1e-3, "{above}");
            let difference = statistics.removed - rings.removed;
            assert!(difference.abs() < 0.01 * rings.removed, "{difference}");
        }
    }

    /// A film stayed at the edges that are not walls and grew with each level, until a pass came down fast in it.
    #[test]
    fn clearing_leaves_nothing_at_the_edges() {
        let mut settings = MillSettings::default();
        settings.process.clearing = ClearingPattern::Adaptive;
        settings.process.tabs = 0;
        settings.cutter.diameter_mm = 2.0;
        settings.cutter.step_down_mm = 2.0;
        settings.cutter.cutting_length_mm = 40.0;
        settings.cutter.length_mm = 60.0;
        let base = block(&[rectangle(0.0, 0.0, 30.0, 20.0)], 2.0);
        let tower = block(&[rectangle(10.0, 7.0, 8.0, 6.0)], 20.0);
        let step = block(&[rectangle(1.0, 3.0, 6.0, 12.0)], 8.0);
        let part = base.union(&tower, &TOLERANCE).unwrap();
        let part = part.union(&step, &TOLERANCE).unwrap();
        milled(&part, &settings);
    }

    #[test]
    fn pockets_have_a_flat_floor() {
        let plate = block(&[rectangle(0.0, 0.0, 60.0, 40.0)], 10.0);
        let hole = block(&[rectangle(10.0, 10.0, 40.0, 20.0)], 20.0);
        let up = Affine3::translation(Vec3::new(0.0, 0.0, 4.5));
        let hole = hole.transformed(up, &TOLERANCE).unwrap();
        let part = plate.difference(&hole, &TOLERANCE).unwrap();
        let mut settings = MillSettings::default();
        settings.stock.top_margin_mm = 1.0;
        for climb in [true, false] {
            settings.process.climb = climb;
            let (plan, _, above, codes) = milled(&part, &settings);
            assert!(above < 1e-3, "{above}");
            assert_eq!(codes, []);
            assert!(plan.levels.contains(&-6.5) && plan.levels.contains(&-1.0));
        }
    }

    #[test]
    fn a_narrow_place_is_reported() {
        let part = block(
            &[
                rectangle(0.0, 0.0, 60.0, 40.0),
                rectangle(10.0, 18.0, 40.0, 4.0),
            ],
            5.0,
        );
        let (_, _, _, codes) = milled(&part, &MillSettings::default());
        assert_eq!(codes, [DiagnosticCode::CutterTooLarge]);
    }

    #[test]
    fn holes_are_drilled_a_little_at_a_time() {
        let holes = [10.0, 30.0, 50.0].map(|x| circle(x, 20.0, 1.5));
        let part = block(
            &[vec![rectangle(0.0, 0.0, 60.0, 40.0)], holes.to_vec()].concat(),
            10.0,
        );
        let mut settings = MillSettings::default();
        settings.drill.is_used = true;
        let (plan, _, above, codes) = milled(&part, &settings);
        assert!(above < 1e-3, "{above}");
        assert_eq!(codes, []);
        let drilled = plan.program.steps.iter().filter_map(|step| match step {
            Step::Work(work) if work.role == Role::Drill => Some(work),
            _ => None,
        });
        let drilled: Vec<_> = drilled.collect();
        // 11.1 mm deep in steps of 3 mm.
        assert_eq!(drilled.len(), 3 * 4);
        assert!(drilled.iter().all(|work| work.curve.length(1e-6) < 3.6));
    }

    #[test]
    fn slopes_are_finished_with_a_ball() {
        let turn = Rotation3::from_axis_angle(Vec3::X, std::f64::consts::FRAC_PI_2).unwrap();
        // Parallel lines are for gentle slopes, and lines of equal height for steep ones.
        for (pattern, height) in [
            (FinishPattern::Parallel, 8.0),
            (FinishPattern::Waterline, 16.0),
        ] {
            let roof = polygon(&[(0.0, 0.0), (12.0, 0.0), (6.0, height)]);
            let roof = block(&[roof], 20.0);
            let roof = roof
                .transformed(Affine3::rotation(turn), &TOLERANCE)
                .unwrap();
            let mut settings = MillSettings::default();
            settings.process.scallop_mm = 0.05;
            settings.process.tabs = 0;
            let (_, _, rough, _) = milled(&roof, &settings);
            assert!(rough > 0.5, "{rough}");
            settings.process.finish = pattern;
            let (plan, _, fine, _) = milled(&roof, &settings);
            assert!(fine < 0.2 * rough, "{pattern:?} {fine} {rough}");
            let tools = plan.program.steps.iter();
            let tools = tools.filter(|step| matches!(step, Step::Event(Event::Tool(_))));
            assert_eq!(tools.count(), 2);
        }
    }

    /// Below a ledge whose wall leans inwards, the part is widest at the ledge itself.
    #[test]
    fn a_ledge_over_a_leaning_wall_is_not_cut() {
        let turn = Rotation3::from_axis_angle(Vec3::X, std::f64::consts::FRAC_PI_2).unwrap();
        let profile = polygon(&[
            (3.0, 0.0),
            (27.0, 0.0),
            (30.0, 10.0),
            (20.0, 10.0),
            (20.0, 16.0),
            (10.0, 16.0),
            (10.0, 10.0),
            (0.0, 10.0),
        ]);
        let part = block(&[profile], 20.0);
        let part = part
            .transformed(Affine3::rotation(turn), &TOLERANCE)
            .unwrap();
        // It panics if the verification finds that the part is touched.
        milled(&part, &MillSettings::default());
    }

    #[test]
    fn a_short_tool_is_refused_by_the_verification() {
        let part = block(&[rectangle(0.0, 0.0, 60.0, 40.0)], 20.0);
        let mut settings = MillSettings::default();
        settings.cutter.cutting_length_mm = 8.0;
        settings.cutter.length_mm = 10.0;
        let input = MillInput {
            parts: &[at(&part)],
            tolerance: &TOLERANCE,
        };
        let plan = plan(&input, &settings, &()).unwrap();
        let problems = verify(&plan.program, &plan.machine, &TOLERANCE).unwrap_err();
        assert!(
            matches!(
                problems[..],
                [Problem::Holder {
                    length: 10.0,
                    needed: 20.2,
                    ..
                }]
            ),
            "{problems:?}"
        );
        // The length that it asks for is enough.
        settings.cutter.length_mm = 20.2;
        milled(&part, &settings);
        // A wide spindle close above the holder needs a longer one, but only if its size is known.
        settings.cutter.cutting_length_mm = 21.0;
        settings.cutter.length_mm = 21.0;
        settings.cutter.holder_diameter_mm = 6.0;
        milled(&part, &settings);
        settings.stock.side_margin_mm = 40.0;
        settings.machine.head_diameter_mm = 100.0;
        settings.machine.head_height_mm = 0.0;
        settings.cutter.length_mm = 15.0;
        settings.cutter.cutting_length_mm = 15.0;
        let plan = super::plan(&input, &settings, &()).unwrap();
        let problems = verify(&plan.program, &plan.machine, &TOLERANCE).unwrap_err();
        let is_spindle =
            |problem: &Problem| matches!(problem, Problem::Spindle { length: 15.0, .. });
        assert!(problems.iter().any(is_spindle), "{problems:?}");
    }

    #[test]
    fn what_does_not_fit_is_explained() {
        let part = block(&[rectangle(0.0, 0.0, 290.0, 40.0)], 5.0);
        let input = MillInput {
            parts: &[at(&part)],
            tolerance: &TOLERANCE,
        };
        let result = plan(&input, &MillSettings::default(), &());
        assert!(matches!(result, Err(MillError::DoesNotFit { .. })));
        let part = block(&[rectangle(0.0, 0.0, 60.0, 40.0)], 78.0);
        let input = MillInput {
            parts: &[at(&part)],
            tolerance: &TOLERANCE,
        };
        let error = plan(&input, &MillSettings::default(), &()).unwrap_err();
        assert!(matches!(error, MillError::TooHigh { .. }));
        let text = error.to_string();
        assert!(
            text.contains("83.2 mm") && text.contains("80.0 mm"),
            "{text}"
        );
        let nothing = MillInput {
            parts: &[],
            tolerance: &TOLERANCE,
        };
        let result = plan(&nothing, &MillSettings::default(), &());
        assert_eq!(result.unwrap_err(), MillError::Nothing);
    }
}

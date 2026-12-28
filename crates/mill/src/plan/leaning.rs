//! A finish for which the rotary axes turn while the tool cuts, so that a ball leans beside the surface.

use std::f64::consts::TAU;

use slicerin_cam::monitor::{Diagnostic, DiagnosticCode, Monitor, Portion};
use slicerin_kernel::{
    Bounds3, Cutter, HeightField, MaterialField, Obstacles, Point2, Point3, RotaryTable, SeenFrom,
    TableMotion, TablePosition, TiltingHead, ToolBody, ToolPose, Vec3,
};
use slicerin_motion::{
    Blank, CONTACT, Counted, Engagement, Lean, Leaning, Nose, RamRoom, Role, Turn,
};

use super::contour::{Levels, Loop, Surroundings, Touch};
use super::{MillError, MillSettings};
use crate::finish;
use crate::settings::RotaryAxes;
use crate::way::Way;

/// How deep the plan lets the tool touch the parts, in mm. Less than [`CONTACT`], so that rounding does not decide.
const DEEP: f64 = 0.4 * CONTACT;

/// How exactly the distance to the parts is calculated, in mm.
const ACCURACY: f64 = 4e-3;

/// How far the tip may leave its line because the table turns, in mm.
const DEVIATION: f64 = 8e-3;

/// How far the holder stays away from everything, in mm.
const ROOM: f64 = 0.5;

/// The inclinations that are tried, in degrees.
const INCLINATION: f64 = 10.0;

/// The ball only cuts well up to this angle from its tip, in degrees.
const WIDEST: f64 = 85.0;

/// The distance between the places where an inclination is tried, in mm.
const TRIED: f64 = 2.0;

/// Between two levels there may be this many times more, where the surface is almost level.
const FINER: u32 = 4;

/// Up to this angle a surface counts as level, in degrees. The lines of [`FINER`] levels are close enough together
/// where it is steeper.
const LEVEL: f64 = 4.0;

/// Up to this angle a surface is exactly level, in degrees. The sides mill it if it looks up.
const EXACT: f64 = 0.1;

/// The directions that are tried for the tool on a level surface.
const AROUND: u32 = 8;

/// The most samples of the material along the longest side.
const MOST_SAMPLES: f64 = 300.0;

/// How much a pass before the finish removes, as a share of the radius of the ball.
const PASS: f64 = 0.5;

/// The most passes before the finish.
const MOST_PASSES: u32 = 12;

/// How far the tip of a head may leave a straight travel, in mm. All travels have more room than this.
const ASTRAY: f64 = 0.2;

/// The shortest piece of a line that is worth its way, in mm.
const SHORTEST: f64 = 1.0;

/// What is known about the machine and the work.
pub struct Bench<'a> {
    pub settings: &'a MillSettings,
    pub parts: &'a [slicerin_kernel::Solid],
    pub holding: &'a [slicerin_kernel::Solid],
    /// The material that may be removed.
    pub stock: Bounds3,
    /// Around everything that turns.
    pub all: Bounds3,
    /// Where the rotary axes meet.
    pub center: Point3,
    /// Z where nothing is in the way, however the work is turned.
    pub height: f64,
}

/// Where the ball touches and how the tool leans there.
#[derive(Clone, Copy)]
struct Spot {
    touch: Touch,
    axis: Vec3,
}

/// The finish of one work.
struct Planner<'a> {
    bench: &'a Bench<'a>,
    /// The table with its real limits, and one that turns without an end.
    tables: [RotaryTable; 2],
    counted: [Option<Counted>; 3],
    /// The head with the finisher in it, if a head tilts.
    head: Option<TiltingHead>,
    /// What the part of the head that does not tilt may hit.
    room: Option<RamRoom>,
    leaning: Leaning,
    material: MaterialField,
    whole: ToolBody,
    /// The shaft and the holder.
    above: ToolBody,
    cutting: ToolBody,
    radius: f64,
    /// How far the ball stays from the surface in this pass, in mm. Zero for the finish.
    extra: f64,
    /// The axis that turns without an end.
    up: Vec3,
    at: TablePosition,
    /// What was left out, in mm.
    lost: f64,
    lost_at: Option<Point3>,
}

/// Finishes the surface that a ball reaches while it leans, and returns what the simulation needs for it. The tool
/// must already turn, and be where nothing is in the way. `turn` is where the rotary axes are, and `surfaces` what
/// is left of the material, seen from each side.
///
/// The ball goes around the parts at one level after another, also below overhangs. On each line it leans by the
/// same angle from the axis of the table, so that only the table turns all the time and the cradle stands still. It
/// is the first angle at which neither the tool nor its holder touches anything it should not.
///
/// Where the sides that were milled before left more than a ball can take at once, it goes around farther away first.
///
/// Surfaces that are almost level, and those that look down, get parallel lines after that. On each of them the tool
/// keeps one direction.
///
/// # References
///
/// - A. Lasemi, D. Xue and P. Gu (2010), *Recent development in CNC machining of freeform surfaces: A
///   state-of-the-art review*, [doi:10.1016/j.cad.2010.04.002](https://doi.org/10.1016/j.cad.2010.04.002)
pub fn finish(
    way: &mut Way,
    bench: &Bench,
    turn: &Turn,
    (blanks, surfaces): (&[Blank], &[HeightField]),
    monitor: &dyn Monitor,
) -> Result<Leaning, MillError> {
    let settings = bench.settings;
    let rotary = &settings.rotary;
    let is_chuck = rotary.axes == RotaryAxes::A;
    let tables = [rotary.table(), rotary.endless_table()];
    let [Some(table), Some(endless)] = tables else {
        return Err(MillError::Nothing);
    };
    let size = bench.stock.size();
    let longest = size.x.max(size.y).max(size.z);
    let degrees = [rotary.first_speed_deg_s, rotary.table_speed_deg_s];
    let leaning = Leaning {
        parts: Obstacles::new(bench.parts.iter().map(|solid| (solid, Vec3::ZERO))),
        holding: Obstacles::new(bench.holding.iter().map(|solid| (solid, Vec3::ZERO))),
        bounds: bench.all,
        step: (longest / MOST_SAMPLES).max(0.25),
        speed: degrees.map(f64::to_radians),
        acceleration: [rotary.acceleration_deg_s2.to_radians(); 2],
        jerk: [settings
            .machine
            .controller
            .planned_jerk(rotary.jerk_deg_s3)
            .to_radians(); 2],
    };
    let seen = blanks.iter().zip(surfaces);
    let seen = seen.map(|(blank, field)| SeenFrom {
        field,
        place: blank.turn.place(),
    });
    let material = MaterialField::below(leaning.bounds, leaning.step, &seen.collect::<Vec<_>>());
    let tool = way.feeds.tool;
    let end = tool.cutter;
    let bodies = || {
        let flat = |radius| Cutter::new(radius, 0.0);
        let top = tool.length + tool.length.max(tool.holder_radius);
        let nose = settings.machine.nose();
        let top = nose.map_or(top, |nose| tool.length + nose.height.max(CONTACT));
        let holder = flat(tool.holder_radius + ROOM)?;
        let mut above = ToolBody::default().with(holder, tool.length - ROOM, top)?;
        if let Some(nose) = nose {
            above = above.with(flat(nose.radius + ROOM)?, top - ROOM, top + Nose::LENGTH)?;
        }
        if tool.length > tool.cutting_length {
            above = above.with(flat(end.radius())?, tool.cutting_length, tool.length)?;
        }
        let cutting = ToolBody::default().with(end, 0.0, tool.cutting_length)?;
        let whole = above.clone().with(end, 0.0, tool.cutting_length)?;
        Some((whole, above, cutting))
    };
    let (whole, above, cutting) = bodies().ok_or(MillError::Nothing)?;
    let counted = rotary.counted();
    let mut angles = [0.0; 2];
    for (written, counted) in turn.angles.iter().zip(counted) {
        if let (Some(written), Some(counted)) = (written, counted) {
            let angle = written.to_radians();
            angles[counted.angle] = if counted.is_reversed { -angle } else { angle };
        }
    }
    let tip = way.route.position().ok_or(MillError::Nothing)?;
    let room = turn.tilt.and_then(|tilt| tilt.ram);
    let room = room.and_then(|ram| RamRoom::new(ram, &blanks.first()?.stock));
    let mut planner = Planner {
        bench,
        tables: [table, endless],
        counted,
        head: turn.tilt.map(|tilt| tilt.head(Some(&tool))),
        room,
        leaning,
        material: material.ok_or(MillError::TooLargeToLean)?,
        whole,
        above,
        cutting,
        radius: end.radius(),
        extra: 0.0,
        up: if is_chuck { Vec3::X } else { Vec3::Z },
        at: TablePosition { tip, angles },
        lost: 0.0,
        lost_at: None,
    };
    let chains = planner.chains(&Portion::new(monitor, [0.0, 0.2]))?;
    let passes = planner.passes(&chains);
    // Every pass goes around all of the parts.
    let whole = Portion::new(monitor, [0.2, 1.0]);
    for pass in (1..=passes).rev() {
        planner.extra = f64::from(pass) * PASS * planner.radius;
        let own = Portion::step(&whole, (passes - pass) as usize, passes as usize + 1);
        let chains = planner.chains(&Portion::new(&own, [0.0, 0.3]))?;
        planner.lines(way, &chains, &Portion::new(&own, [0.3, 0.8]))?;
        planner.strips(way, &Portion::new(&own, [0.8, 1.0]))?;
    }
    planner.extra = 0.0;
    let own = Portion::step(&whole, passes as usize, passes as usize + 1);
    planner.lines(way, &chains, &Portion::new(&own, [0.0, 0.7]))?;
    planner.strips(way, &Portion::new(&own, [0.7, 1.0]))?;
    // Back to where everything began.
    planner.lift(way);
    let corner = Point3::new(bench.stock.min().x, bench.stock.min().y, bench.height);
    let home = TablePosition {
        tip: corner,
        angles: [0.0; 2],
    };
    planner.travel(way, home);
    if planner.lost > 10.0 * planner.radius
        && let Some(place) = planner.lost_at
    {
        let place = Point2::new(place.x, place.y);
        monitor.diagnostic(Diagnostic::new(DiagnosticCode::UnfinishedSurface, 0, place));
    }
    Ok(planner.leaning)
}

/// How far the farthest point of one level is from another one, measured on the surface.
fn gap(from: &[Loop], to: &[Loop]) -> f64 {
    let feet = |loops: &'_ [Loop]| -> Vec<Point3> {
        let touches = loops.iter().flat_map(|line| &line.touches);
        touches.map(|touch| touch.foot).collect()
    };
    let (from, to) = (feet(from), feet(to));
    let mut largest: f64 = 0.0;
    for place in &from {
        let nearest = to.iter().map(|other| (*other - *place).norm_squared());
        largest = largest.max(nearest.fold(f64::INFINITY, f64::min));
    }
    largest.sqrt()
}

impl Planner<'_> {
    /// The most material that the ball takes at once, in mm.
    fn most(&self) -> f64 {
        self.radius + self.bench.settings.process.allowance_mm
    }

    /// How much material is above a place of the surface, in mm.
    fn thickness(&self, touch: &Touch) -> f64 {
        /// Farther away it does not matter.
        const FAR: f64 = 100.0;
        let normal = (touch.center - touch.foot).normalized();
        normal.map_or(0.0, |normal| {
            self.material.thickness(touch.foot, normal, FAR)
        })
    }

    /// How many passes are needed before the finish.
    fn passes(&self, chains: &[Vec<Loop>]) -> u32 {
        let touches = chains.iter().flatten().flat_map(|line| &line.touches);
        let own = touches.filter(|touch| touch.is_part);
        let thickest = own.map(|touch| self.thickness(touch)).fold(0.0, f64::max);
        let more = (thickest - self.most()) / (PASS * self.radius);
        (more.ceil().max(0.0) as u32).min(MOST_PASSES)
    }

    /// The lines of all levels from the top, in groups that follow each other down the same wall.
    fn chains(&self, monitor: &dyn Monitor) -> Result<Vec<Vec<Loop>>, MillError> {
        let bench = self.bench;
        let up = self.up;
        let [u, v] = if up == Vec3::X {
            [Vec3::Y, Vec3::Z]
        } else {
            [Vec3::X, Vec3::Y]
        };
        let along = |place: Point3, way: Vec3| (place - Point3::ORIGIN).dot(way);
        let parts = bench.parts.iter().map(slicerin_kernel::Solid::bounds);
        let parts = parts.reduce(Bounds3::union).ok_or(MillError::Nothing)?;
        let (low, high) = (parts.min(), parts.max());
        let levels = Levels {
            u,
            v,
            up,
            min: [along(low, u), along(low, v)],
            max: [along(high, u), along(high, v)],
        };
        // Whether there is room beside what holds them depends on how the tool leans.
        let around = Surroundings::new(bench.parts, &[]);
        let cutter = Cutter::new(self.radius, self.radius).ok_or(MillError::Nothing)?;
        let is_finish = self.extra == 0.0;
        let spacing = if is_finish {
            finish::spacing(cutter, bench.settings.process.scallop_mm)
        } else {
            PASS * self.radius
        };
        // The centre of the ball is this far from the surface.
        let far = self.radius + self.extra;
        // The ball stays above what holds the parts, and below them there is a neck as high as it needs.
        let bottom = along(bench.stock.min(), up) + self.radius + CONTACT;
        let bottom = bottom.max(along(low, up));
        let top = along(high, up) + far - 0.02 * spacing;
        let count = ((top - bottom).max(0.0) / spacing).ceil().max(1.0) as u32;
        let height = |index: u32| top + (bottom - top) * f64::from(index) / f64::from(count);
        let mut chains: Vec<(usize, Vec<Loop>)> = Vec::new();
        let mut level = 0;
        let mut last: Option<(f64, Vec<Loop>)> = None;
        for index in 0..=count {
            if monitor.is_cancelled() {
                return Err(MillError::Cancelled);
            }
            let next = (height(index), around.loops(&levels, height(index), far));
            let mut between = Vec::new();
            if let Some(last) = last.as_ref().filter(|_| is_finish) {
                let limit = 1.3 * spacing;
                refine(last, &next, limit, FINER, &mut between, &|height| {
                    around.loops(&levels, height, far)
                });
            }
            for (_, loops) in between.iter().chain([&next]) {
                level += 1;
                for line in loops {
                    let start = line.touches[0].center;
                    let near = |(at, chain): &(usize, Vec<Loop>)| {
                        let touches = chain.last().filter(|_| *at + 1 == level)?.touches.iter();
                        let nearest = touches.map(|touch| touch.center.distance(start));
                        Some(nearest.fold(f64::INFINITY, f64::min))
                    };
                    let nearest = chains.iter().enumerate();
                    let nearest = nearest.filter_map(|(index, chain)| Some((near(chain)?, index)));
                    let nearest = nearest.min_by(|a, b| a.0.total_cmp(&b.0));
                    match nearest.filter(|(distance, _)| *distance < 3.0 * spacing) {
                        Some((_, index)) => {
                            chains[index].0 = level;
                            chains[index].1.push(line.clone());
                        }
                        None => chains.push((level, vec![line.clone()])),
                    }
                }
            }
            last = Some(next);
            monitor.progress(f64::from(index) / f64::from(count));
        }
        Ok(chains.into_iter().map(|(_, chain)| chain).collect())
    }

    /// Goes along all lines of some chains.
    fn lines(
        &mut self,
        way: &mut Way,
        chains: &[Vec<Loop>],
        monitor: &dyn Monitor,
    ) -> Result<(), MillError> {
        let count = chains.iter().map(Vec::len).sum::<usize>();
        for (done, line) in chains.iter().flatten().enumerate() {
            if monitor.is_cancelled() {
                return Err(MillError::Cancelled);
            }
            monitor.progress(done as f64 / count as f64);
            self.line(way, line);
        }
        Ok(())
    }

    /// Whether a surface with a normal needs lines of its own, because it is almost level.
    fn is_level(&self, normal: Vec3) -> bool {
        let from_up = angle(normal, self.up).to_degrees();
        (EXACT..LEVEL).contains(&from_up) || from_up > 180.0 - LEVEL
    }

    /// Cuts the surfaces that are almost level, line by line. A chuck cannot lean the tool enough for them.
    ///
    /// # References
    ///
    /// - A. Lasemi, D. Xue and P. Gu (2010), *Recent development in CNC machining of freeform surfaces: A
    ///   state-of-the-art review*, [doi:10.1016/j.cad.2010.04.002](https://doi.org/10.1016/j.cad.2010.04.002)
    fn strips(&mut self, way: &mut Way, monitor: &dyn Monitor) -> Result<(), MillError> {
        if matches!(self.table(), RotaryTable::Single(_)) {
            return Ok(());
        }
        let bench = self.bench;
        let bounds = bench.parts.iter().map(slicerin_kernel::Solid::bounds);
        let bounds = bounds.reduce(Bounds3::union).ok_or(MillError::Nothing)?;
        // The parts stand on their lowest surface.
        let stands = |place: Point3| place.z < bounds.min().z + 2.0 * CONTACT;
        let triangles = bench.parts.iter().flat_map(|part| part.mesh().corners());
        let level = triangles.filter(|[a, b, c]| {
            let normal = (*b - *a).cross(*c - *a).normalized();
            normal.is_some_and(|normal| self.is_level(normal))
                && ![a, b, c].into_iter().all(|corner| stands(*corner))
        });
        let level: Vec<Point3> = level.flatten().collect();
        let Some(area) = Bounds3::from_points(level) else {
            return Ok(());
        };
        let cutter = Cutter::new(self.radius, self.radius).ok_or(MillError::Nothing)?;
        let spacing = if self.extra == 0.0 {
            finish::spacing(cutter, bench.settings.process.scallop_mm)
        } else {
            PASS * self.radius
        };
        let far = self.radius + self.extra;
        let around = Surroundings::new(bench.parts, &[]);
        // Each line is where a plane across X cuts what the centre of the ball can reach.
        let levels = Levels {
            u: Vec3::Y,
            v: Vec3::Z,
            up: Vec3::X,
            // Only a line around all of a part is closed.
            min: [bounds.min().y, bounds.min().z],
            max: [bounds.max().y, bounds.max().z],
        };
        let count = (area.size().x / spacing).ceil().max(1.0) as u32;
        for index in 0..=count {
            if monitor.is_cancelled() {
                return Err(MillError::Cancelled);
            }
            monitor.progress(f64::from(index) / f64::from(count + 1));
            let x = area.min().x + area.size().x * f64::from(index) / f64::from(count);
            for line in around.loops(&levels, x, far) {
                for run in self.level_runs(&line, stands) {
                    self.strip(way, run);
                }
            }
        }
        Ok(())
    }

    /// The pieces of a line on surfaces that are almost level.
    fn level_runs(&self, line: &Loop, stands: impl Fn(Point3) -> bool) -> Vec<Vec<Touch>> {
        let is_wanted = |touch: &Touch| {
            let normal = (touch.center - touch.foot).normalized();
            touch.is_part
                && normal.is_some_and(|normal| self.is_level(normal))
                && !stands(touch.foot)
                && (self.extra == 0.0 || self.thickness(touch) > self.extra + self.material.step())
        };
        let count = line.touches.len();
        let Some(first) = line.touches.iter().position(|touch| !is_wanted(touch)) else {
            return Vec::new();
        };
        let mut runs = vec![Vec::new()];
        for index in 1..=count {
            // A straight line only has its ends, so places in between are added.
            let [before, touch] = [index - 1, index].map(|at| line.touches[(first + at) % count]);
            if !is_wanted(&touch) {
                runs.push(Vec::new());
                continue;
            }
            let run = runs.last_mut();
            let Some(run) = run else { continue };
            if !run.is_empty() {
                let way = before.center.distance(touch.center);
                let pieces = (way / (0.5 * self.radius)).ceil().max(1.0) as u32;
                run.extend((1..pieces).map(|piece| {
                    let share = f64::from(piece) / f64::from(pieces);
                    Touch {
                        center: before.center.lerp(touch.center, share),
                        foot: before.foot.lerp(touch.foot, share),
                        is_part: true,
                    }
                }));
            }
            run.push(touch);
        }
        runs.retain(|run| run.len() > 1);
        runs
    }

    /// Cuts along an open line. The tool keeps the direction in which most of the line is free.
    fn strip(&mut self, way: &mut Way, mut line: Vec<Touch>) {
        let ball = {
            let motion = self.motion(self.at, self.at);
            let (tip, axis) = motion.seen_from_work(0.0);
            tip + axis * self.radius
        };
        let last = line.len() - 1;
        if line[last].center.distance(ball) < line[0].center.distance(ball) {
            line.reverse();
        }
        let (rotary, lead) = (
            &self.bench.settings.rotary,
            self.bench.settings.process.lead_angle_deg,
        );
        let looks_down = (line[0].center - line[0].foot).dot(self.up) < 0.0;
        // From above, the tip must not rub. From below, the side of the ball cuts.
        let tilts = if looks_down {
            [180.0 - WIDEST, 180.0 - WIDEST + INCLINATION, 180.0 - 60.0]
        } else {
            [lead, lead + 2.0 * INCLINATION, lead + 4.0 * INCLINATION]
        };
        let mut best: Option<(usize, Vec<Spot>, Vec<bool>)> = None;
        'all: for tilt in tilts
            .into_iter()
            .filter(|tilt| *tilt <= rotary.max_tilt_deg)
        {
            let (sine, cosine) = libm::sincos(tilt.to_radians());
            for index in 0..AROUND {
                let turn = TAU * f64::from(index) / f64::from(AROUND);
                let (across, along) = libm::sincos(turn);
                let axis = self.up * cosine + (Vec3::X * along + Vec3::Y * across) * sine;
                let spots: Vec<Spot> = line
                    .iter()
                    .map(|touch| Spot {
                        touch: *touch,
                        axis,
                    })
                    .collect();
                let is_free: Vec<bool> = spots.iter().map(|spot| self.is_free(spot)).collect();
                let free = is_free.iter().filter(|is_free| **is_free).count();
                if best.as_ref().is_none_or(|(most, ..)| free > *most) {
                    best = Some((free, spots, is_free));
                }
                if free == line.len() {
                    break 'all;
                }
            }
        }
        let Some((_, spots, is_free)) = best.filter(|(free, ..)| *free > 0) else {
            self.lose(&line);
            return;
        };
        let mut others: Vec<Vec<Touch>> = Vec::new();
        let mut first = 0;
        while first < spots.len() {
            let kind = is_free[first];
            let same = is_free[first..]
                .iter()
                .take_while(|is_free| **is_free == kind);
            let end = first + same.count();
            if kind {
                let run = &spots[first..end];
                if run.len() > 1 && !self.cut(way, run) {
                    self.lose(&line[first..end]);
                }
            } else {
                // Up to the places that are cut on both sides, so that there is no gap.
                others.push(line[first.saturating_sub(1)..(end + 1).min(line.len())].to_vec());
            }
            first = end;
        }
        for other in others {
            // Another direction may be better for what is left. It becomes shorter each time.
            if other.len() > 1 && other.len() < line.len() {
                self.strip(way, other);
            } else {
                self.lose(&other);
            }
        }
    }

    fn table(&self) -> RotaryTable {
        self.tables[0]
    }

    /// Cuts along one line, or along the pieces of it that the tool reaches.
    fn line(&mut self, way: &mut Way, line: &Loop) {
        let line = self.arranged(line);
        let count = line.len();
        // Before the finish, it only goes where it cuts something. Whether that is too much for the finish does not
        // matter, because in a corner this shows at another place.
        let needed: Vec<bool> = if self.extra == 0.0 {
            vec![true; count]
        } else {
            let own = line.iter().map(|touch| {
                touch.is_part && self.thickness(touch) > self.extra + self.material.step()
            });
            let own: Vec<bool> = own.collect();
            // And a little farther, so that it cuts its way in.
            (0..count)
                .map(|index| {
                    own[index] || own[(index + 1) % count] || own[(index + count - 1) % count]
                })
                .collect()
        };
        if !needed.contains(&true) {
            return;
        }
        let outwards = outwards(&line, self.up, self.radius);
        let Some((spots, is_free)) = self.leaned(&line, &outwards, &needed) else {
            self.lose(&line);
            return;
        };
        let mut runs: Vec<Vec<Spot>> = Vec::new();
        if is_free.iter().all(|is_free| *is_free) {
            // The table may have no room for a whole turn from here, but from somewhere else.
            let around = (0..4).map(|quarter| {
                let start = quarter * count / 4;
                let mut run: Vec<Spot> = (0..count)
                    .map(|index| spots[(start + index) % count])
                    .collect();
                // A little farther than once around, so that no mark is left.
                let mut length = 0.0;
                for index in 0..count {
                    run.push(run[index]);
                    length += run[index]
                        .touch
                        .center
                        .distance(run[index + 1].touch.center);
                    if length > SHORTEST {
                        break;
                    }
                }
                run
            });
            let around: Vec<_> = around.collect();
            let possible = around.iter().find(|run| self.places(run).is_some());
            let run = possible.unwrap_or(&around[0]).clone();
            runs.push(run);
        } else {
            let first = is_free.iter().position(|is_free| !is_free).unwrap_or(0);
            let mut run = Vec::new();
            for index in (first..first + count).map(|index| index % count) {
                if is_free[index] {
                    run.push(spots[index]);
                } else {
                    self.lose_at(line[index], line[(index + 1) % count]);
                    runs.push(std::mem::take(&mut run));
                }
            }
            runs.push(run);
        }
        for run in runs {
            let pairs = run.windows(2);
            let length = pairs.map(|pair| pair[0].touch.center.distance(pair[1].touch.center));
            if length.sum::<f64>() < SHORTEST {
                continue;
            }
            if !self.cut(way, &run) {
                for pair in run.windows(2) {
                    self.lose_at(pair[0].touch, pair[1].touch);
                }
            }
        }
    }

    fn lose(&mut self, line: &[Touch]) {
        for pair in line.windows(2) {
            self.lose_at(pair[0], pair[1]);
        }
    }

    fn lose_at(&mut self, from: Touch, to: Touch) {
        // What holds the parts needs no fine surface.
        if from.is_part && self.extra == 0.0 {
            self.lost += from.center.distance(to.center);
            self.lost_at.get_or_insert(from.foot);
        }
    }

    /// The line in the wanted direction, from the place that is nearest to the tool.
    fn arranged(&self, line: &Loop) -> Vec<Touch> {
        let mut touches = line.touches.clone();
        if !self.bench.settings.process.climb {
            touches.reverse();
        }
        let motion = TableMotion::new(self.table(), self.bench.center, self.at, self.at);
        let (tip, axis) = motion.seen_from_work(0.0);
        let ball = tip + axis * self.radius;
        let distances = touches.iter().map(|touch| touch.center.distance(ball));
        let nearest = distances.enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
        touches.rotate_left(nearest.map_or(0, |(index, _)| index));
        touches
    }

    /// Chooses how much the tool leans on a line. Returns where it can be, or `None` if that is nowhere.
    fn leaned(
        &self,
        line: &[Touch],
        outwards: &[Vec3],
        needed: &[bool],
    ) -> Option<(Vec<Spot>, Vec<bool>)> {
        let settings = self.bench.settings;
        let lead = settings.process.lead_angle_deg.to_radians();
        let normal = |touch: &Touch| (touch.center - touch.foot).normalized().unwrap_or(self.up);
        let is_chuck = matches!(self.table(), RotaryTable::Single(_));
        // How much the surface leans on the whole.
        let lean = line.iter().map(|touch| angle(normal(touch), self.up));
        let lean = lean.sum::<f64>() / line.len() as f64;
        let mut tilts: Vec<f64> = if is_chuck {
            vec![90.0]
        } else {
            let most = (settings.rotary.max_tilt_deg / INCLINATION).floor() as u32;
            (0..=most)
                .map(|index| f64::from(index) * INCLINATION)
                .collect()
        };
        // Halfway between the tip and the side of the ball, but no farther than needed.
        let best = (lean - 45.0_f64.to_radians()).max(0.0).to_degrees();
        tilts.sort_by(|a, b| (a - best).abs().total_cmp(&(b - best).abs()));
        let posed = |tilt: f64| -> Vec<Spot> {
            let (sine, cosine) = libm::sincos(tilt.to_radians());
            let (across, straight) = libm::sincos(if is_chuck { lead } else { 0.0 });
            let spots = line.iter().zip(outwards).map(|(touch, out)| {
                // A chuck cannot lean the tool along the part, so it leans it to one side.
                let out = *out * straight + self.up.cross(*out) * across;
                Spot {
                    touch: *touch,
                    axis: self.up * cosine + out * sine,
                }
            });
            spots.collect()
        };
        let is_wrong = |spot: &Spot| {
            let from_tip = angle(normal(&spot.touch), spot.axis);
            from_tip < lead - 1e-6 || from_tip > WIDEST.to_radians()
        };
        let mut chosen: Option<(f64, Vec<Spot>)> = None;
        for tilt in tilts {
            let spots = posed(tilt);
            let limit = chosen.as_ref().map_or(f64::INFINITY, |chosen| chosen.0);
            let mut bad = 0.0;
            let mut since = f64::INFINITY;
            for (index, spot) in spots.iter().enumerate() {
                if index > 0 {
                    since += spot.touch.center.distance(line[index - 1].center);
                }
                if since < TRIED || !needed[index] {
                    continue;
                }
                since = 0.0;
                if !self.is_free(spot) {
                    bad += 1.0;
                } else if is_wrong(spot) {
                    // The tip rubs, but this is better than nothing.
                    bad += 0.1;
                }
                if bad >= limit {
                    break;
                }
            }
            if bad < limit {
                chosen = Some((bad, spots));
            }
            if bad == 0.0 {
                break;
            }
        }
        let (_, spots) = chosen?;
        let is_free = spots.iter().zip(needed);
        let is_free: Vec<bool> = is_free
            .map(|(spot, needed)| *needed && self.is_free(spot))
            .collect();
        is_free
            .iter()
            .any(|is_free| *is_free)
            .then_some((spots, is_free))
    }

    fn pose(&self, spot: &Spot) -> ToolPose {
        ToolPose {
            tip: spot.touch.center - spot.axis * self.radius,
            axis: spot.axis,
        }
    }

    /// Whether the tool may be at a place.
    fn is_free(&self, spot: &Spot) -> bool {
        let pose = self.pose(spot);
        let normal = spot.touch.center - spot.touch.foot;
        if normal.normalized().is_none() || !spot.touch.is_part {
            return false;
        }
        let (parts, holding) = (&self.leaning.parts, &self.leaning.holding);
        let is_clear = |obstacles: &Obstacles, limit: f64| {
            let nearest = obstacles.nearest(&self.whole, &pose, limit, ACCURACY);
            nearest.is_none()
        };
        let pivot = pose.tip + pose.axis * self.head.map_or(0.0, |head| head.pivot);
        self.has_room(&[pivot, pivot])
            && is_clear(parts, -DEEP)
            && is_clear(holding, 0.0)
            && self.thickness(&spot.touch) <= self.extra + self.most() + self.material.step()
            && self.is_out(&self.above, &pose)
    }

    /// Whether the part of a head that does not tilt hits nothing while the pivot goes from place to place.
    fn has_room(&self, pivots: &[Point3]) -> bool {
        self.room.as_ref().is_none_or(|room| {
            let mut ways = pivots.windows(2);
            ways.all(|way| room.deepest(way[0], way[1]).is_none())
        })
    }

    /// Whether a part of the tool is outside of the material that was left. This never becomes more.
    fn is_out(&self, body: &ToolBody, pose: &ToolPose) -> bool {
        let deepest = self.material.deepest(body, pose, self.material.error());
        deepest.is_none()
    }

    /// Cuts along some places without a stop. Returns `false` if there is no way to them.
    fn cut(&mut self, way: &mut Way, run: &[Spot]) -> bool {
        let Some(places) = self.places(run) else {
            return false;
        };
        let first = places[0];
        if !self.go_on(way, first) {
            let Some(free) = self.free_above(first) else {
                return false;
            };
            self.lift(way);
            let above = TablePosition {
                tip: Point3::new(first.tip.x, first.tip.y, self.at.tip.z),
                ..first
            };
            self.travel(way, above);
            self.travel(way, free);
            self.lean(way, first, Some((way.feeds.plunge, Role::Entry)));
        }
        for index in self.stations(run, &places) {
            self.follow(way, places[index], 0);
        }
        true
    }

    /// The places at which a movement has to end. In between, the ball and the axes go on in the same way.
    fn stations(&self, run: &[Spot], places: &[TablePosition]) -> Vec<usize> {
        /// The most places that are left out together.
        const MOST: usize = 64;
        let is_straight = |from: usize, to: usize| {
            let motion = self.motion(places[from], places[to]);
            if motion.deviation() > DEVIATION {
                return false;
            }
            let [start, end] = [from, to].map(|index| run[index].touch.center);
            let way = end - start;
            (from + 1..to).all(|index| {
                let offset = run[index].touch.center - start;
                let share = offset.dot(way) / way.norm_squared();
                let axis = run[from].axis * (1.0 - share) + run[to].axis * share;
                (0.0..=1.0).contains(&share)
                    && (offset - way * share).norm() < 0.5 * DEVIATION
                    && (axis - run[index].axis).norm() < 1e-3
            })
        };
        let mut stations = Vec::new();
        let mut from = 0;
        while from + 1 < places.len() {
            let last = (from + MOST).min(places.len() - 1);
            let mut to = from + 1;
            while to < last && is_straight(from, to + 1) {
                to += 1;
            }
            stations.push(to);
            from = to;
        }
        stations
    }

    /// Where all axes are along some places. The table may have to turn back first, because it has an end.
    fn places(&self, run: &[Spot]) -> Option<Vec<TablePosition>> {
        let [table, endless] = self.tables;
        let mut near = self.at.angles;
        let mut places = Vec::with_capacity(run.len());
        for spot in run {
            let pose = self.pose(spot);
            let place = endless.reach(self.bench.center, pose.tip, pose.axis, near)?;
            near = place.angles;
            places.push(place);
        }
        let turning = match table {
            RotaryTable::Single(_) => 0,
            RotaryTable::Double(_) => 1,
        };
        let allowed = |turns: f64| {
            let mut all = places.iter().map(|place| {
                let mut angles = place.angles;
                angles[turning] += turns * TAU;
                angles
            });
            all.all(|angles| table.allows(angles))
        };
        let most = self.bench.settings.rotary.max_turns;
        // The nearest one first.
        let turns = (0..=2 * most).flat_map(|turns| [f64::from(turns), -f64::from(turns)]);
        let turns = turns.into_iter().find(|turns| allowed(*turns))?;
        for place in &mut places {
            place.angles[turning] += turns * TAU;
        }
        Some(places)
    }

    fn motion(&self, from: TablePosition, to: TablePosition) -> TableMotion {
        TableMotion::new(self.table(), self.bench.center, from, to).with_head(self.head)
    }

    /// Goes to a place next to the last one without going up. Returns whether it did.
    fn go_on(&mut self, way: &mut Way, to: TablePosition) -> bool {
        let motion = self.motion(self.at, to);
        let ends = [0.0, 1.0].map(|share| motion.seen_from_work(share).0);
        let has_begun = matches!(
            way.route.steps().last(),
            Some(slicerin_motion::Step::Lean(_))
        );
        if !has_begun
            || ends[0].distance(ends[1]) > 3.0 * self.radius
            || motion.turning() > 0.5
            || motion.deviation() > self.radius
        {
            return false;
        }
        // Straight there, or a little above the surface.
        for lift in [0.0, 0.5, 2.0] {
            let up = |place: TablePosition| TablePosition {
                tip: place.tip + Vec3::Z * lift,
                ..place
            };
            let stops = if lift == 0.0 {
                vec![self.at, to]
            } else {
                vec![self.at, up(self.at), up(to), to]
            };
            let is_possible = stops.windows(2).all(|pair| {
                let motion = self.motion(pair[0], pair[1]);
                self.is_clear(&motion) && {
                    let (tip, axis) = motion.seen_from_work(0.5);
                    self.is_out(&self.above, &ToolPose { tip, axis })
                }
            });
            if is_possible {
                for stop in &stops[1..] {
                    self.lean(way, *stop, Some((way.feeds.feed, Role::Entry)));
                }
                return true;
            }
        }
        false
    }

    /// Whether the tool touches neither the parts nor what holds them during a movement.
    fn is_clear(&self, motion: &TableMotion) -> bool {
        let lean = self.leaned_by(*motion, 1.0, None);
        let motion = lean.seen_from_work();
        let (parts, holding) = (&self.leaning.parts, &self.leaning.holding);
        let touches = |obstacles: &Obstacles, clearance: f64| {
            let contact = obstacles.first_contact(&self.whole, &motion, clearance, ACCURACY);
            contact.is_some()
        };
        !touches(parts, -1.5 * DEEP)
            && !touches(holding, -DEEP)
            && self.has_room(&lean.pivots(0.5 * CONTACT))
    }

    /// The lowest place above another one at which the tool is outside of the material. `None` if there is
    /// something else in between.
    fn free_above(&self, place: TablePosition) -> Option<TablePosition> {
        let at = |up: f64| TablePosition {
            tip: place.tip + Vec3::Z * up,
            ..place
        };
        let high = (self.bench.height - place.tip.z).max(0.0);
        let motion = self.motion(at(high), place);
        if !self.is_clear(&motion) {
            return None;
        }
        let step = 2.0 * self.material.step();
        let count = (high / step).ceil() as u32;
        let mut free = 0;
        for index in 0..count {
            let (tip, axis) = self
                .motion(place, at(f64::from(index) * step))
                .seen_from_work(1.0);
            let pose = ToolPose { tip, axis };
            if !self.is_out(&self.whole, &pose) {
                free = index + 1;
                if !self.is_out(&self.above, &pose) {
                    return None;
                }
            }
        }
        // Everywhere above it is free, so the first cut starts here.
        Some(at((f64::from(free) * step + ROOM).min(high)))
    }

    /// Cuts to a place, with as many stations in between as the turning needs.
    fn follow(&mut self, way: &mut Way, to: TablePosition, depth: u32) {
        let motion = self.motion(self.at, to);
        if depth < 8 && motion.deviation() > DEVIATION {
            // The middle of the line in the work, not of the axes.
            let ends = [0.0, 1.0].map(|share| motion.seen_from_work(share));
            let ball = |(tip, axis): (Point3, Vec3)| tip + axis * self.radius;
            let axis = (ends[0].1 + ends[1].1).normalized();
            let middle = axis.and_then(|axis| {
                let tip = ball(ends[0]).lerp(ball(ends[1]), 0.5) - axis * self.radius;
                self.tables[1].reach(self.bench.center, tip, axis, self.at.angles)
            });
            if let Some(middle) = middle {
                self.follow(way, middle, depth + 1);
                self.follow(way, to, depth + 1);
                return;
            }
        }
        self.lean(way, to, Some((way.feeds.feed, Role::Finish)));
    }

    /// Up along the tool to where nothing is in the way.
    fn lift(&mut self, way: &mut Way) {
        let tip = Point3::new(self.at.tip.x, self.at.tip.y, self.bench.height);
        self.travel(way, TablePosition { tip, ..self.at });
    }

    /// Goes straight on with the tip, while the tool leans in another way.
    fn travel(&mut self, way: &mut Way, to: TablePosition) {
        let from = self.at;
        let count = self.head.map_or(1, |head| {
            // The pivot goes straight on in each piece, so the tip leaves its line a little, and could come too low.
            let far = [from, to].map(|end| end.tip.distance(self.bench.center));
            let reach = far[0].max(far[1]) + head.pivot;
            let pieces = self.motion(from, to).turning() * (reach / (8.0 * ASTRAY)).sqrt();
            pieces.ceil().max(1.0) as u32
        });
        for index in 1..count {
            let share = f64::from(index) / f64::from(count);
            let angle =
                |axis: usize| from.angles[axis] + (to.angles[axis] - from.angles[axis]) * share;
            let between = TablePosition {
                tip: from.tip.lerp(to.tip, share),
                angles: [angle(0), angle(1)],
            };
            self.lean(way, between, None);
        }
        self.lean(way, to, None);
    }

    fn leaned_by(
        &self,
        motion: TableMotion,
        seconds: f64,
        work: Option<(Engagement, Role)>,
    ) -> Lean {
        Lean {
            motion,
            counted: self.counted,
            seconds,
            work,
        }
    }

    /// Moves all axes. Without a speed for the ball it goes as fast as the slowest axis can.
    fn lean(&mut self, way: &mut Way, to: TablePosition, work: Option<(f64, Role)>) {
        let from = self.at;
        if from == to {
            return;
        }
        let motion = self.motion(from, to);
        let limits = self.bench.settings.limits().speed;
        let go = motion.axes(1.0).tip - motion.axes(0.0).tip;
        let turn = [0, 1].map(|axis| (to.angles[axis] - from.angles[axis]).abs());
        let mut seconds = (go.x.abs() / limits.x)
            .max(go.y.abs() / limits.y)
            .max(go.z.abs() / limits.z)
            .max(turn[0] / self.leaning.speed[0])
            .max(turn[1] / self.leaning.speed[1]);
        let mut engagement = None;
        if let Some((speed, role)) = work {
            let ball = [0.0, 1.0].map(|share| {
                let (tip, axis) = motion.seen_from_work(share);
                tip + axis * self.radius
            });
            seconds = seconds.max(ball[0].distance(ball[1]) / speed);
            let process = &self.bench.settings.process;
            let mill = Engagement::Mill {
                width: 2.0 * self.radius,
                depth: process.allowance_mm.max(process.scallop_mm),
            };
            engagement = Some((mill, role));
        }
        let lean = self.leaned_by(motion, seconds.max(1e-4), engagement);
        if self.extra > 0.0 && engagement.is_some() {
            // The next pass must know what is gone.
            let step = self.material.step();
            self.material
                .remove(&self.cutting, &lean.seen_from_work(), step, false);
        }
        way.route.lean(lean);
        self.at = to;
    }
}

/// The angle between two directions.
fn angle(a: Vec3, b: Vec3) -> f64 {
    libm::atan2(a.cross(b).norm(), a.dot(b))
}

/// Finds levels between two others until the surface has no larger gap between them.
fn refine(
    above: &(f64, Vec<Loop>),
    below: &(f64, Vec<Loop>),
    limit: f64,
    depth: u32,
    between: &mut Vec<(f64, Vec<Loop>)>,
    loops: &impl Fn(f64) -> Vec<Loop>,
) {
    let largest = gap(&above.1, &below.1).max(gap(&below.1, &above.1));
    if depth == 0 || largest <= limit {
        return;
    }
    let height = f64::midpoint(above.0, below.0);
    let middle = (height, loops(height));
    refine(above, &middle, limit, depth - 1, between, loops);
    between.push(middle.clone());
    refine(&middle, below, limit, depth - 1, between, loops);
}

/// The direction away from the wall at each place of a line, in the plane of its level. It turns slowly, also in
/// corners: it is the mean over a stretch as long as the diameter of the ball.
///
/// # References
///
/// - [Moving average](https://en.wikipedia.org/wiki/Moving_average)
fn outwards(line: &[Touch], up: Vec3, radius: f64) -> Vec<Vec3> {
    let count = line.len();
    let at = |index: usize| line[index % count].center;
    let sides: Vec<f64> = (0..count)
        .map(|index| at(index).distance(at(index + 1)))
        .collect();
    let flat = |vector: Vec3| vector - up * vector.dot(up);
    let own: Vec<Vec3> = (0..count)
        .map(|index| {
            let away = flat(line[index].center - line[index].foot) / radius;
            // On an almost level surface this is not known well, but the line goes around it.
            away.normalized()
                .filter(|_| away.norm() > 0.02)
                .unwrap_or(Vec3::ZERO)
        })
        .collect();
    let total: f64 = sides.iter().sum();
    let window = radius.min(total / 8.0);
    let mut smooth = Vec::with_capacity(count);
    for index in 0..count {
        let mut sum = own[index] * (sides[index] + 1e-6);
        let mut done = sides[index];
        for step in 1..count {
            if done > window {
                break;
            }
            let next = (index + step) % count;
            sum += own[next] * sides[next];
            done += sides[next];
        }
        let mut done = 0.0;
        for step in 1..count {
            let before = (index + count - step) % count;
            if done > window {
                break;
            }
            sum += own[before] * sides[before];
            done += sides[before];
        }
        let last = smooth.last().copied().unwrap_or(own[index]);
        smooth.push(sum.normalized().unwrap_or(last));
    }
    // Nothing was known yet at the first ones.
    let known = smooth.iter().find(|out| out.norm() > 0.5).copied();
    let known = known.or_else(|| up.cross(at(1) - at(0)).normalized());
    for out in &mut smooth {
        if out.norm() < 0.5 {
            *out = known.unwrap_or(Vec3::Y);
        }
    }
    smooth
}

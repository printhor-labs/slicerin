//! What a host needs to draw. It is not an operation, because it only makes sense on a
//! screen and is too large for JSON.

use std::ops::Range;

use slicerin_cam::monitor::Diagnostic;
use slicerin_kernel::{Curve, HeightField, Line, Point2, Point3, Tolerance};
use slicerin_motion::{Clock, Engagement, Event, Heater, Role, Step, Verified};

/// The line of a cutter is drawn with this share of its width, or it would hide the others.
pub(crate) const PATH_SHARE: f64 = 0.12;

/// How thick lines are drawn that lay down no material, in mm.
const PATH_HEIGHT: f64 = 0.05;

use crate::document::ObjectId;
use crate::error::OperationError;
use crate::operations::{Occurrence, PlanId};
use crate::session::{Plan, Session};

/// The movements of a plan as straight pieces, in the coordinates of the machine.
///
/// The numbers are in flat lists, so that they can go to a graphics card or to another
/// thread as they are.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Preview {
    /// [`STRIDE`](Self::STRIDE) numbers for each piece: start (X, Y, Z), end (X, Y, Z), width
    /// and height of the bead, requested speed, and the kind of movement. Lengths are in mm
    /// and speeds in mm/s. The top of the bead is at the height of the points.
    pub pieces: Vec<f32>,
    /// For each layer, the number of pieces up to its end.
    pub layers: Vec<u32>,
    /// The movements, in order. Each one has at least one piece.
    pub movements: Vec<Movement>,
    /// What the tools do, whenever it changes.
    pub changes: Vec<Change>,
    /// Where the nozzle is at each time. Heating and finding the origin take no time.
    pub clock: Clock,
    /// What is left of the material after milling, as triangles: X, Y and Z of three corners each, in
    /// mm. There are none for other machines.
    pub remains: Vec<f32>,
}

/// One movement: a line, or a curve made of several pieces.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Movement {
    /// The number of pieces up to its end.
    pub pieces: u32,
    /// When it starts, in seconds.
    pub start: f64,
    /// When it ends, in seconds. The next one may start later, for example because the
    /// filament has to be pulled back first.
    pub end: f64,
    /// The length of the whole path up to its end, in mm.
    pub distance: f64,
    /// The lines of the G-code before its first one, and up to its last one. Both are zero if no
    /// G-code was written with it.
    pub lines: [u32; 2],
}

/// The state of the tools from some moment on.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Change {
    /// The number of movements before it.
    pub movements: u32,
    /// When it happens, in seconds.
    pub time: f64,
    /// The new state.
    pub tools: Tools,
}

/// What the tools of a machine do.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Tools {
    /// The fan that cools the layers, from 0 (off) to 1.
    pub fan: f64,
    /// The requested temperature of the nozzle, in °C. Zero is off.
    pub nozzle_c: f64,
    /// The requested temperature of the bed, in °C. Zero is off.
    pub bed_c: f64,
    /// Whether the filament is pulled back, so that nothing leaves the nozzle.
    pub is_retracted: bool,
    /// Whether the beam is ready. It only burns while it works.
    pub has_beam: bool,
    /// Speed of the spindle, in turns per minute. Zero is off.
    pub spindle_rpm: f64,
    /// The number of the tool in the spindle, or zero.
    pub tool: u32,
    /// Whether coolant or air flows.
    pub has_coolant: bool,
}

/// How much of the movements is done.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Moment {
    /// The latest movement that has started, counted from zero.
    pub movement: usize,
    /// The piece where the nozzle is, counted from zero. Those before it are complete.
    pub piece: u32,
    /// How much of that piece is done, from 0 to 1.
    pub share: f32,
    /// Whether the nozzle stands still, waiting for a tool.
    pub is_waiting: bool,
}

impl Preview {
    /// How many numbers describe a piece.
    pub const STRIDE: usize = 10;

    /// The kinds of movement that work: they lay down material, or cut. The number of a kind is its position.
    pub const ROLES: [Role; 16] = [
        Role::OuterWall,
        Role::InnerWall,
        Role::SolidInfill,
        Role::Infill,
        Role::Skirt,
        Role::Bridge,
        Role::Support,
        Role::Brim,
        Role::PrimeLine,
        Role::Cut,
        Role::Engrave,
        Role::Score,
        Role::Rough,
        Role::Finish,
        Role::Drill,
        Role::Entry,
    ];

    /// The number of the movements without work.
    pub const TRAVEL: usize = Self::ROLES.len();

    pub(crate) fn new(
        verified: &Verified,
        plan: &Plan,
        lines: &[u32],
        tolerance: &Tolerance,
    ) -> Self {
        let (program, timeline) = (verified.program(), verified.timeline());
        let (tops, lift) = (&plan.tops, plan.lift);
        // A print grows, and a cutter goes down.
        let is_down = tops.len() > 1 && tops[0] > tops[tops.len() - 1];
        let mut preview = Self {
            clock: timeline.clock.clone(),
            ..Self::default()
        };
        let mut tools = Tools::default();
        let mut start = 0.0;
        // The number of pieces up to the last one with material.
        let mut worked = 0;
        for (index, (step, end)) in program.steps.iter().zip(&timeline.ends).enumerate() {
            let start = std::mem::replace(&mut start, end.time);
            if let Step::Event(event) = step
                && tools.update(*event)
            {
                preview.changes.push(Change {
                    movements: preview.movements.len() as u32,
                    time: start,
                    tools,
                });
            }
            let Some((curve, speed)) = step.motion() else {
                continue;
            };
            let samples = curve.flatten(tolerance.output);
            // Only material tells the layer, because travels also go above it. They belong to the
            // layer that follows, and the last ones to the last layer.
            if let (Step::Work(_), Some(end)) = (step, samples.last()) {
                let is_above = |top: &f64| {
                    if is_down {
                        end.point.z < top - tolerance.grid
                    } else {
                        end.point.z > top + tolerance.grid
                    }
                };
                while tops.get(preview.layers.len()).is_some_and(is_above) {
                    preview.layers.push(worked);
                }
            }
            let (engagement, kind) = match step {
                Step::Work(work) => (Some(work.engagement), kind(work.role)),
                Step::Travel(_) | Step::Event(_) => (None, Self::TRAVEL),
            };
            let pieces = samples.len().saturating_sub(1) as f64;
            for (index, pair) in samples.windows(2).enumerate() {
                let (width, height) = match engagement {
                    Some(Engagement::Deposit { width, height }) => {
                        (width.at((index as f64 + 0.5) / pieces), height)
                    }
                    Some(Engagement::Beam { width, .. }) => (width.max(0.1), PATH_HEIGHT),
                    Some(Engagement::Mill { width, .. }) => (width * PATH_SHARE, PATH_HEIGHT),
                    None => (0.0, 0.0),
                };
                let [a, b] = [pair[0].point, pair[1].point];
                let numbers = [
                    a.x,
                    a.y,
                    a.z + lift,
                    b.x,
                    b.y,
                    b.z + lift,
                    width,
                    height,
                    speed,
                ];
                preview.pieces.extend(numbers.map(|number| number as f32));
                preview.pieces.push(kind as f32);
            }
            if engagement.is_some() {
                worked = preview.len();
            }
            preview.movements.push(Movement {
                pieces: preview.len(),
                start,
                end: end.time,
                distance: end.distance,
                lines: {
                    let up_to = |step: Option<usize>| {
                        step.and_then(|step| lines.get(step)).copied().unwrap_or(0)
                    };
                    [up_to(index.checked_sub(1)), up_to(Some(index))]
                },
            });
        }
        preview.layers.resize(tops.len(), preview.len());
        if let Some(remains) = verified.remains() {
            preview.remains = surface(remains, lift);
        }
        preview
    }

    /// The number of pieces.
    pub fn len(&self) -> u32 {
        (self.pieces.len() / Self::STRIDE) as u32
    }

    /// Whether nothing moves.
    pub fn is_empty(&self) -> bool {
        self.pieces.is_empty()
    }

    /// The movements of a layer, counted from zero: the first one, and the one after the last.
    pub fn movements_of(&self, layer: usize) -> Range<usize> {
        let count = |layer: usize| {
            let pieces = self.layers.get(layer).copied().unwrap_or(self.len());
            let is_before = |movement: &Movement| movement.pieces <= pieces;
            self.movements.partition_point(is_before)
        };
        let start = layer.checked_sub(1).map_or(0, count);
        start..count(layer).max(start)
    }

    /// The length of a movement, in mm.
    pub fn length(&self, movement: usize) -> f64 {
        let end = |index: usize| self.movements.get(index).map_or(0.0, |one| one.distance);
        end(movement) - movement.checked_sub(1).map_or(0.0, end)
    }

    /// The average speed of a movement, in mm/s: its length divided by its time, so it includes
    /// the acceleration. It is zero for a movement that takes no time.
    ///
    /// # References
    ///
    /// - [Speed](https://en.wikipedia.org/wiki/Speed#Average_speed)
    pub fn average_speed(&self, movement: usize) -> f64 {
        let time = self
            .movements
            .get(movement)
            .map_or(0.0, |one| one.end - one.start);
        if time > 0.0 {
            self.length(movement) / time
        } else {
            0.0
        }
    }

    /// The first `count` movements are complete, and nothing else has started.
    pub fn moment_after(&self, count: usize) -> Moment {
        let last = count.min(self.movements.len()).checked_sub(1);
        last.map_or_else(Moment::default, |movement| Moment {
            movement,
            piece: self.movements[movement].pieces - 1,
            share: 1.0,
            is_waiting: false,
        })
    }

    /// Where the nozzle is at a time, in seconds.
    ///
    /// The pieces of a curve are chords, a little shorter than the curve, so the nozzle is at
    /// the same fraction of both.
    pub fn moment_at(&self, time: f64) -> Moment {
        let movement = self.movements.partition_point(|one| one.end <= time);
        let Some(current) = self.movements.get(movement) else {
            return Moment {
                is_waiting: time < self.clock.duration(),
                ..self.moment_after(movement)
            };
        };
        if time < current.start {
            return Moment {
                is_waiting: true,
                ..self.moment_after(movement)
            };
        }
        let length = self.length(movement);
        let left = current.distance - self.clock.distance_at(time);
        let share = if length > 0.0 {
            (1.0 - left / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let before = movement.checked_sub(1);
        let first = before.map_or(0, |index| self.movements[index].pieces);
        let chords = (first..current.pieces).map(|piece| {
            let [start, end] = self.ends(piece);
            start.distance(end)
        });
        let mut rest = share * chords.clone().sum::<f64>();
        for (piece, chord) in (first..).zip(chords) {
            if rest < chord {
                let share = (rest / chord) as f32;
                return Moment {
                    movement,
                    piece,
                    share,
                    is_waiting: false,
                };
            }
            rest -= chord;
        }
        self.moment_after(movement + 1)
    }

    /// When the first `lines` lines of the G-code are done, in seconds. All lines of a movement
    /// count as equally long, which is so for beads whose width changes. The time is found by
    /// halving, because the tool never goes back on its path.
    ///
    /// # References
    ///
    /// - [Bisection method](https://en.wikipedia.org/wiki/Bisection_method)
    pub fn time_after(&self, lines: u32) -> f64 {
        let done = self.movements.partition_point(|one| one.lines[1] <= lines);
        let before = done.checked_sub(1);
        let before = before.map_or(0.0, |index| self.movements[index].end);
        match self.movements.get(done) {
            Some(one) if lines > one.lines[0] => {
                let [first, last] = one.lines.map(f64::from);
                let share = (f64::from(lines) - first) / (last - first);
                let wanted = one.distance - self.length(done) * (1.0 - share);
                let (mut early, mut late) = (one.start, one.end);
                for _ in 0..40 {
                    let middle = f64::midpoint(early, late);
                    if self.clock.distance_at(middle) < wanted {
                        early = middle;
                    } else {
                        late = middle;
                    }
                }
                late
            }
            _ => before,
        }
    }

    /// Where a piece starts and ends.
    fn ends(&self, piece: u32) -> [Point3; 2] {
        let numbers = &self.pieces[piece as usize * Self::STRIDE..][..6];
        let point = |i: usize| {
            let [x, y, z] = [0, 1, 2].map(|axis| f64::from(numbers[i + axis]));
            Point3::new(x, y, z)
        };
        [point(0), point(3)]
    }

    /// The height where a layer begins, in mm: the bottom of its first bead. Without one, it is
    /// the top of the last bead before the layer, or the bed.
    pub fn floor(&self, layer: usize) -> f64 {
        let end = |layer: usize| self.layers.get(layer).copied().unwrap_or(self.len());
        let start = layer.checked_sub(1).map_or(0, end);
        let is_bead = |piece: &u32| {
            let kind = self.pieces[*piece as usize * Self::STRIDE + Self::STRIDE - 1];
            (kind as usize) < Self::TRAVEL
        };
        let top = |piece: u32| self.ends(piece)[1].z;
        if let Some(piece) = (start..end(layer)).find(is_bead) {
            let height = self.pieces[piece as usize * Self::STRIDE + 7];
            return top(piece) - f64::from(height);
        }
        (0..start).rev().find(is_bead).map_or(0.0, top)
    }

    /// The height where a layer ends, in mm.
    pub fn top(&self, layer: usize) -> f64 {
        self.floor(layer + 1)
    }

    /// The movement that a diagnostic is about: in its layer, the one with material that is nearest
    /// to its position. If the place has a size, movements inside go before others, because
    /// something else may be nearer to the middle of a ring. If nothing is printed in the layer, it
    /// is the first movement after the layers below.
    pub fn movement_near(&self, diagnostic: &Diagnostic) -> usize {
        let middle = diagnostic.position;
        let is_inside = |point: Point2| {
            diagnostic.size.is_some_and(|[width, depth]| {
                let from_middle = point - middle;
                from_middle.x.abs() <= width / 2.0 && from_middle.y.abs() <= depth / 2.0
            })
        };
        let movements = self.movements_of(diagnostic.layer);
        let first = movements.start;
        let distances = movements.filter_map(|movement| {
            let end = self.movements[movement].pieces;
            let before = movement.checked_sub(1);
            let start = before.map_or(0, |index| self.movements[index].pieces);
            let kind = self.pieces[start as usize * Self::STRIDE + Self::STRIDE - 1];
            if kind as usize == Self::TRAVEL {
                return None;
            }
            let pieces = (start..end).map(|piece| {
                // Seen from above, because all beads of a layer have the same height.
                let [start, end] = self.ends(piece).map(|end| Point2::new(end.x, end.y));
                let line = Line::new(start, end);
                // The distance to a straight line is exact, whatever the tolerance.
                let distance = line.closest(middle, 0.0).point.distance(middle);
                (!is_inside(line.point(0.5)), distance)
            });
            let nearest = pieces.min_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
            Some((nearest?, movement))
        });
        let nearest = distances.min_by(|(a, _), (b, _)| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        nearest.map_or(first, |(_, movement)| movement)
    }

    /// The position of the nozzle, or `None` if nothing moves.
    pub fn position(&self, moment: Moment) -> Option<Point3> {
        if moment.piece >= self.len() {
            return None;
        }
        let [start, end] = self.ends(moment.piece);
        Some(start + (end - start) * f64::from(moment.share))
    }

    /// The state of the tools during a movement.
    pub fn tools_during(&self, movement: usize) -> Tools {
        let count = |change: &Change| change.movements as usize <= movement;
        self.tools(self.changes.partition_point(count))
    }

    /// The state of the tools at a time, in seconds.
    pub fn tools_at(&self, time: f64) -> Tools {
        self.tools(self.changes.partition_point(|change| change.time <= time))
    }

    /// The state after some of the changes. Before the first one, everything is off.
    fn tools(&self, changes: usize) -> Tools {
        let last = changes.checked_sub(1).and_then(|i| self.changes.get(i));
        last.map_or_else(Tools::default, |change| change.tools)
    }
}

impl Tools {
    /// Returns whether something changed.
    fn update(&mut self, event: Event) -> bool {
        let before = *self;
        match event {
            Event::Temperature {
                heater, celsius, ..
            } => match heater {
                Heater::Nozzle => self.nozzle_c = celsius,
                Heater::Bed => self.bed_c = celsius,
            },
            Event::Fan(speed) => self.fan = speed,
            Event::Retract => self.is_retracted = true,
            Event::Prime => self.is_retracted = false,
            Event::Beam(is_on) => self.has_beam = is_on,
            Event::Spindle(speed) => self.spindle_rpm = speed,
            Event::Coolant(is_on) => self.has_coolant = is_on,
            Event::Tool(tool) => self.tool = tool.number,
            Event::Dwell(_) | Event::Home => {}
        }
        *self != before
    }
}

fn kind(role: Role) -> usize {
    let mut roles = Preview::ROLES.into_iter();
    // A test checks that all of them are there.
    roles.position(|known| known == role).unwrap_or(0)
}

/// The top of the material as triangles, with fewer points than it has.
///
/// # References
///
/// - [Triangulated irregular network and grids](https://en.wikipedia.org/wiki/Digital_elevation_model)
fn surface(field: &HeightField, lift: f64) -> Vec<f32> {
    /// The most points along each side.
    const MOST: usize = 280;
    let [columns, rows] = field.size();
    if columns < 2 || rows < 2 {
        return Vec::new();
    }
    let picks = |count: usize| -> Vec<usize> {
        let steps = (count - 1).min(MOST);
        (0..=steps)
            .map(|index| index * (count - 1) / steps)
            .collect()
    };
    let (columns_used, rows_used) = (picks(columns), picks(rows));
    let point = |column: usize, row: usize| {
        let place = field.place(column, row);
        let height = f64::from(field.heights()[row * columns + column]) + lift;
        [place.x as f32, place.y as f32, height.max(0.0) as f32]
    };
    let mut triangles = Vec::new();
    for row in rows_used.windows(2) {
        for column in columns_used.windows(2) {
            let corner = |i: usize, j: usize| point(column[i], row[j]);
            let [a, b, c, d] = [corner(0, 0), corner(1, 0), corner(1, 1), corner(0, 1)];
            for corner in [a, b, c, a, c, d] {
                triangles.extend(corner);
            }
        }
    }
    triangles
}

impl Session {
    /// All diagnostics of a plan, one by one, in the order in which they were found.
    pub fn occurrences(&self, plan: PlanId) -> Result<&[Occurrence], OperationError> {
        Ok(&self.find_plan(plan)?.occurrences)
    }

    /// The movements of a plan, to draw them. The plan is verified, because its times are those
    /// of the verified motion.
    pub fn preview(&self, plan: PlanId) -> Result<Preview, OperationError> {
        let plan = self.find_plan(plan)?;
        let verified = plan.verify(&self.tolerance)?;
        Ok(Preview::new(&verified, plan, &[], &self.tolerance))
    }

    /// The triangles of an object, scaled and turned, to draw them. The origin is on the bed,
    /// below the middle of the object.
    pub fn triangles(&self, object: ObjectId) -> Result<Vec<[Point3; 3]>, OperationError> {
        let placed = self.document().object(object)?;
        let solid = placed.solid(&self.tolerance)?;
        let bounds = solid.bounds();
        let center = bounds.center();
        let shift = Point3::ORIGIN - Point3::new(center.x, center.y, bounds.min().z);
        let corners = solid.mesh().corners();
        Ok(corners
            .map(|corners| corners.map(|corner| corner + shift))
            .collect())
    }
}

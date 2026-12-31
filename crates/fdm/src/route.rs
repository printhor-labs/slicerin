//! The order of the beads and the travels between them.

use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::Evidence;
use slicerin_kernel::{
    Curve, Frame, Line, Location, Outline, Path2, Point2, Point3, Region2, Stretch, Vec3,
};
use slicerin_motion::Heater::{self, Bed, Nozzle};
use slicerin_motion::{Engagement, Event, Profile, Program, Role, Step, Travel, Work};

use crate::bead::Bead;
use crate::settings::{FdmSettings, Seam};

/// Height of the nozzle above the bed where a program starts, in mm.
const START_HEIGHT: f64 = 5.0;

/// How far the nozzle goes up at the end, in mm.
const END_LIFT: f64 = 10.0;

/// Accuracy of the areas in which the nozzle travels without pulling the filament back,
/// in mm.
const AREA_ACCURACY: f64 = 0.01;

/// Movements shorter than this are not needed, in mm.
const MIN_MOVE: f64 = 1e-6;

/// A corner that hides the seam completely is worth this distance to the seam of the layer
/// below, in mm.
const SEAM_REACH: f64 = 30.0;

/// Accuracy of the lengths from which the time of a layer is estimated, in mm.
const LENGTH_ACCURACY: f64 = 0.01;

/// Something to print without interruption.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Task {
    pub path: Path2,
    /// The bead, or the widest place of a bead whose width changes.
    pub bead: Bead,
    /// The width at each joint, if it changes.
    pub widths: Vec<f64>,
    pub role: Role,
    /// Whether it ends where it starts, so that it can start at any joint.
    pub is_loop: bool,
}

/// Where a task may start: at a curve, or at the end to go backwards.
#[derive(Debug, Clone, Copy)]
enum Entry {
    Curve(usize),
    End,
}

/// The inside of an island, where the nozzle can travel without crossing walls.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Room {
    /// The centre line of the outermost wall.
    pub wall: Outline,
    /// What is inside all walls.
    pub inside: Outline,
    /// Largest distance from a bead of the island to its inside, in mm.
    pub reach: f64,
}

impl Task {
    fn entries(&self) -> Vec<(Entry, Point2)> {
        let curves = self.path.curves();
        if self.is_loop {
            let starts = curves.iter().enumerate();
            starts
                .map(|(index, curve)| (Entry::Curve(index), curve.start()))
                .collect()
        } else {
            vec![
                (Entry::Curve(0), self.path.start()),
                (Entry::End, self.path.end()),
            ]
        }
    }

    /// The entry closest to a point, and its distance.
    fn nearest(&self, from: Point2) -> (Entry, f64) {
        let entries = self.entries().into_iter();
        let entries = entries.map(|(entry, at)| (entry, from.distance(at)));
        let nearest = entries.min_by(|a, b| a.1.total_cmp(&b.1));
        nearest.unwrap_or((Entry::Curve(0), f64::INFINITY))
    }

    /// The joint of a loop where the seam should be, and its position.
    ///
    /// Each joint has a cost between 0 and 1 for how visible a seam is there: least in a
    /// corner of 90° or more that goes into the part, medium in one that goes out, and most
    /// where the wall is smooth. The distance to the seams of the layer below is added, so
    /// that they are one above the other where there are several equal corners or none.
    ///
    /// # References
    ///
    /// - [Prusa: seam position](https://help.prusa3d.com/article/seam-position_151069)
    fn seam(&self, how: Seam, before: &[Point2], from: Point2) -> Option<(Entry, Point2)> {
        let curves = self.path.curves();
        let cost = |index: usize| {
            let at = curves[index].start();
            let distances = before.iter().map(|seam| seam.distance(at));
            let distance = distances.min_by(f64::total_cmp);
            if how == Seam::Aligned {
                // The first one is at the back.
                return distance.unwrap_or(-at.y);
            }
            let last = &curves[(index + curves.len() - 1) % curves.len()];
            let into = last.derivative(1.0).normalized();
            let out = curves[index].derivative(0.0).normalized();
            let visible = into.zip(out).map_or(1.0, |(into, out)| {
                let turn = (1.0 - into.dot(out)).min(1.0);
                // The material is on the left, so a turn to the right goes into the part.
                let is_inwards = into.cross(out) < 0.0;
                1.0 - if is_inwards { turn } else { turn / 2.0 }
            });
            visible + distance.unwrap_or_else(|| from.distance(at)) / SEAM_REACH
        };
        let costs = (0..curves.len()).map(|index| (index, cost(index)));
        let (index, _) = costs.min_by(|a, b| a.1.total_cmp(&b.1))?;
        Some((Entry::Curve(index), curves[index].start()))
    }

    /// The same task from another entry.
    fn starting_at(mut self, entry: Entry, max_gap: f64) -> Self {
        match entry {
            Entry::Curve(0) => {}
            Entry::Curve(index) => {
                let mut curves = self.path.curves().to_vec();
                curves.rotate_left(index);
                // The ends of a loop are as close as its other joints.
                if let Ok(path) = Path2::new(curves, max_gap) {
                    self.path = path;
                }
            }
            Entry::End => {
                self.path = self.path.reversed();
                self.widths.reverse();
            }
        }
        self
    }
}

/// Builds a program and remembers what the machine is doing.
pub struct Route<'a> {
    settings: &'a FdmSettings,
    /// Largest gap between two curves, in mm.
    max_gap: f64,
    steps: Vec<Step>,
    position: Point3,
    is_retracted: bool,
    /// Largest speed while printing, in mm/s.
    max_speed: f64,
    /// The section of the layer. Inside it, travels may leave some material.
    area: Outline,
    /// The section of the layer below, unless that is the bed.
    below: Option<Outline>,
    /// The islands of the layer.
    rooms: Vec<Room>,
    /// Where the outermost walls of the layer below start.
    seams: Vec<Point2>,
    /// The same for this layer, up to now.
    new_seams: Vec<Point2>,
    /// The speed of the fan now, and the usual one in this layer.
    fan: f64,
    layer_fan: f64,
    /// The first step of the layer.
    first_step: usize,
    /// The first step of all layers up to now.
    layers: Vec<usize>,
}

impl<'a> Route<'a> {
    /// Heats and finds the origin. The bed goes first, because it is slow and the nozzle
    /// would lose material while it waits.
    pub fn new(settings: &'a FdmSettings, max_gap: f64) -> Self {
        let mut route = Self {
            settings,
            max_gap,
            steps: Vec::new(),
            position: Point3::new(0.0, 0.0, START_HEIGHT.min(settings.machine.max_height_mm)),
            is_retracted: false,
            max_speed: settings.process.first_layer_speed_mm_s,
            area: Outline::default(),
            below: None,
            rooms: Vec::new(),
            seams: Vec::new(),
            new_seams: Vec::new(),
            fan: 0.0,
            layer_fan: 0.0,
            first_step: 0,
            layers: Vec::new(),
        };
        let material = &settings.material;
        if material.bed_temperature_c > 0.0 {
            route.heat(Bed, material.bed_temperature_c, true);
        }
        route.event(Event::Home);
        route.heat(Nozzle, material.first_layer_nozzle_temperature_c, true);
        route
    }

    /// Starts a layer, counted from zero, with its section and that of the layer below.
    pub fn start_layer(&mut self, index: usize, section: &Region2, below: Option<&Region2>) {
        let material = &self.settings.material;
        self.area = Outline::new(section, AREA_ACCURACY);
        self.below = below.map(|below| Outline::new(below, AREA_ACCURACY));
        self.rooms.clear();
        self.seams = std::mem::take(&mut self.new_seams);
        self.first_step = self.steps.len();
        self.layers.push(self.first_step);
        if index == 1 {
            self.max_speed = f64::INFINITY;
            if material.nozzle_temperature_c != material.first_layer_nozzle_temperature_c {
                self.heat(Nozzle, material.nozzle_temperature_c, false);
            }
        }
        if index == material.layers_without_fan as usize {
            self.layer_fan = material.fan_speed;
            self.blow(self.layer_fan);
        }
    }

    /// Tells where the nozzle can travel in this layer.
    pub fn set_rooms(&mut self, rooms: Vec<Room>) {
        self.rooms = rooms;
    }

    /// Ends a layer: makes it slower if it would not have enough time to cool down. If it still
    /// has not, returns an [`Evidence::ShortLayer`].
    ///
    /// The beads faster than some speed get that speed, so the slowest ones, which are those
    /// that can be seen, change last. If the beads above the speed `c` have a length `L` and
    /// everything else takes the time `t`, the layer takes `L / c + t`. The time to accelerate
    /// is not counted, so the real time is a little longer than requested.
    ///
    /// # References
    ///
    /// - [Prusa: cooling](https://help.prusa3d.com/article/cooling_127569)
    pub fn finish_layer(&mut self) -> Option<Evidence> {
        let material = &self.settings.material;
        let retraction = self.settings.retraction_time();
        let mut beads = Vec::new();
        let mut rest = material.min_layer_time_s;
        for step in &self.steps[self.first_step..] {
            match step {
                Step::Travel(travel) => rest -= travel.curve.length(LENGTH_ACCURACY) / travel.speed,
                Step::Work(work) => beads.push((work.speed, work.curve.length(LENGTH_ACCURACY))),
                Step::Event(Event::Retract | Event::Prime) => rest -= retraction,
                // A printer never moves like this.
                Step::Lean(_) | Step::Event(_) => {}
            }
        }
        beads.sort_by(|a, b| b.0.total_cmp(&a.0));
        rest -= beads
            .iter()
            .map(|(speed, length)| length / speed)
            .sum::<f64>();
        if rest <= 0.0 || beads.is_empty() {
            return None;
        }
        let printing = |speed: f64| {
            let times = beads.iter().map(|bead| bead.1 / bead.0.min(speed));
            times.sum::<f64>()
        };
        let required = material.min_layer_time_s;
        let moving = required - rest - printing(f64::INFINITY);
        let mut length = 0.0;
        let mut limit = f64::INFINITY;
        for (index, bead) in beads.iter().enumerate() {
            // Now `rest` is the time for all beads up to this one.
            rest += bead.1 / bead.0;
            length += bead.1;
            limit = length / rest;
            if beads.get(index + 1).is_none_or(|next| next.0 <= limit) {
                break;
            }
        }
        let slowest = material.min_print_speed_mm_s;
        for step in &mut self.steps[self.first_step..] {
            if let Step::Work(work) = step {
                work.speed = work.speed.min(limit.max(slowest));
            }
        }
        (limit < slowest).then(|| Evidence::ShortLayer {
            time_s: moving + printing(slowest),
            moving_s: moving,
            required_s: required,
            length_mm: beads.iter().map(|bead| bead.1).sum(),
            needed_mm_s: limit,
            lowest_mm_s: slowest,
        })
    }

    fn blow(&mut self, speed: f64) {
        if self.fan != speed {
            self.fan = speed;
            self.event(Event::Fan(speed));
        }
    }

    /// Where a task should start, and the distance to there.
    fn entry(&self, task: &Task) -> (Entry, f64) {
        let from = self.position();
        let how = self.settings.process.seam;
        if task.role == Role::OuterWall && task.is_loop && how != Seam::Nearest {
            let seam = task.seam(how, &self.seams, from);
            if let Some((entry, at)) = seam {
                return (entry, from.distance(at));
            }
        }
        task.nearest(from)
    }

    /// Where the nozzle is, seen from above.
    pub fn position(&self) -> Point2 {
        Point2::new(self.position.x, self.position.y)
    }

    /// Prints all tasks with their top at the height `z`, always continuing with the
    /// nearest one.
    ///
    /// # References
    ///
    /// - [Nearest neighbour algorithm](https://en.wikipedia.org/wiki/Nearest_neighbour_algorithm)
    pub fn print(&mut self, mut tasks: Vec<Task>, z: f64) {
        while !tasks.is_empty() {
            let options = tasks.iter().map(|task| self.entry(task)).enumerate();
            let nearest = options.min_by(|a, b| a.1.1.total_cmp(&b.1.1));
            let Some((index, (entry, _))) = nearest else {
                return;
            };
            let task = tasks.remove(index).starting_at(entry, self.max_gap);
            self.follow(&task, z);
        }
    }

    fn follow(&mut self, task: &Task, z: f64) {
        let frame = Frame {
            origin: Point3::new(0.0, 0.0, z),
            ..Frame::WORLD
        };
        let start = task.path.start();
        self.travel(frame.lift(start));
        if task.role == Role::OuterWall && task.is_loop {
            self.new_seams.push(start);
        }
        self.blow(if task.role == Role::Bridge {
            self.settings.material.bridge_fan_speed
        } else {
            self.layer_fan
        });
        if std::mem::take(&mut self.is_retracted) {
            self.event(Event::Prime);
        }
        let speed = self.speed(task);
        for (Stretch { path, is_inside }, engagement) in self.held(task) {
            let (role, speed) = if is_inside {
                (task.role, speed)
            } else {
                let most = self.settings.process.overhang_speed_mm_s;
                (Role::Overhang, speed.min(most))
            };
            for curve in path.curves() {
                let curve = curve.lifted(&frame);
                self.position = curve.end();
                self.steps.push(Step::Work(Work {
                    curve,
                    speed,
                    engagement,
                    role,
                }));
            }
        }
    }

    /// The path of a task with the shape of its bead, and which parts of it the layer below holds up. Only walls are
    /// divided. More than half of the bead is over the air where its centre is.
    fn held(&self, task: &Task) -> Vec<(Stretch, Engagement)> {
        let below = self.below.as_ref();
        let is_wall = matches!(task.role, Role::OuterWall | Role::InnerWall);
        let below = below.filter(|_| is_wall);
        if !task.widths.is_empty() {
            // Its lines are short, so each is either held up or not.
            let lines = task.path.curves().iter().zip(task.widths.windows(2));
            let lines = lines.map(|(curve, widths)| {
                let middle = curve.point(0.5);
                let stretch = Stretch {
                    path: curve.clone().into(),
                    is_inside: below.is_none_or(|below| below.locate(middle) != Location::Outside),
                };
                let width = Profile {
                    start: widths[0],
                    end: widths[1],
                };
                let height = Profile::constant(task.bead.height);
                (stretch, Engagement::Deposit { width, height })
            });
            return lines.collect();
        }
        let stretches = match below {
            Some(below) => below.divide(&task.path),
            None => vec![Stretch {
                path: task.path.clone(),
                is_inside: true,
            }],
        };
        let engagement = task.bead.engagement();
        let with_shape = stretches.into_iter().map(|stretch| (stretch, engagement));
        with_shape.collect()
    }

    /// The speed for a role, unless the nozzle cannot melt so much material.
    ///
    /// # References
    ///
    /// - [Volumetric flow rate](https://en.wikipedia.org/wiki/Volumetric_flow_rate)
    fn speed(&self, task: &Task) -> f64 {
        let process = &self.settings.process;
        let speed = match task.role {
            Role::OuterWall => process.outer_wall_speed_mm_s,
            Role::InnerWall => process.inner_wall_speed_mm_s,
            Role::SolidInfill => process.solid_infill_speed_mm_s,
            Role::Infill => process.infill_speed_mm_s,
            Role::Bridge => process.bridge_speed_mm_s,
            Role::Overhang => process.overhang_speed_mm_s,
            Role::Support => process.support_speed_mm_s,
            Role::PrimeLine => process.prime_line_speed_mm_s,
            Role::Brim | Role::Skirt => process.first_layer_speed_mm_s,
            // Only machines that remove material have these.
            Role::Cut
            | Role::Engrave
            | Role::Score
            | Role::Rough
            | Role::Finish
            | Role::Drill
            | Role::Entry => process.first_layer_speed_mm_s,
        };
        let melted = self.settings.material.max_flow_mm3_s / task.bead.area();
        speed.min(self.max_speed).min(melted)
    }

    /// Goes to a point. The nozzle first goes up, or goes down at the end, so it never
    /// moves sideways below the higher of both ends.
    ///
    /// If the straight way crosses a wall, it goes around inside the island. If that is not
    /// possible or too long, it pulls the filament back.
    fn travel(&mut self, to: Point3) {
        let from = self.position();
        let line = Line::new(from, Point2::new(to.x, to.y));
        let is_long = from.distance(line.end) > self.settings.process.min_retraction_travel_mm;
        let mut corners = Vec::new();
        if is_long && !self.area.contains_segment(line) {
            corners = self.detour(line).unwrap_or_default();
            if corners.is_empty() && !self.is_retracted {
                self.retract();
            }
        }
        let z = self.position.z.max(to.z);
        self.straight(Point3 { z, ..self.position });
        for Point2 { x, y } in corners {
            self.straight(Point3::new(x, y, z));
        }
        self.straight(Point3 { z, ..to });
        self.straight(to);
    }

    /// The corners of a way around the walls, if there is one that is not too long.
    fn detour(&self, line: Line<Point2>) -> Option<Vec<Point2>> {
        let longest = self.settings.process.max_detour_mm;
        if longest <= 0.0 || self.area.locate(line.end) == Location::Outside {
            return None;
        }
        self.rooms.iter().find_map(|room| {
            let way = room.inside.way(line.start, line.end, room.reach)?;
            let last = way.len() - 1;
            let is_free = |a: usize, b: usize| {
                // The ends are on the walls or outside of them.
                let is_end = a == 0 || b == last;
                let outline = if is_end { &self.area } else { &room.wall };
                outline.contains_segment(Line::new(way[a], way[b]))
            };
            if !(is_free(0, 1) && is_free(last - 1, last)) {
                return None;
            }
            let way = Outline::shortcut(&way, is_free);
            let length: f64 = way.windows(2).map(|pair| pair[0].distance(pair[1])).sum();
            let is_short = length <= line.start.distance(line.end) + longest;
            is_short.then(|| way[1..way.len() - 1].to_vec())
        })
    }

    fn straight(&mut self, to: Point3) {
        if self.position.distance(to) <= MIN_MOVE {
            return;
        }
        self.steps.push(Step::Travel(Travel {
            curve: Line::new(self.position, to).into(),
            speed: self.settings.process.travel_speed_mm_s,
        }));
        self.position = to;
    }

    fn retract(&mut self) {
        self.is_retracted = true;
        self.event(Event::Retract);
    }

    /// Leaves the part, turns everything off and moves the bed to the front.
    pub fn finish(mut self) -> Program {
        if !self.is_retracted {
            self.retract();
        }
        let machine = &self.settings.machine;
        let up = self.position + Vec3::Z * END_LIFT;
        let up = Point3 {
            z: up.z.min(machine.max_height_mm),
            ..up
        };
        self.straight(up);
        self.straight(Point3::new(0.0, machine.bed_depth_mm, up.z));
        self.blow(0.0);
        self.heat(Nozzle, 0.0, false);
        self.heat(Bed, 0.0, false);
        Program {
            steps: self.steps,
            layers: self.layers,
        }
    }

    fn event(&mut self, event: Event) {
        self.steps.push(Step::Event(event));
    }

    fn heat(&mut self, heater: Heater, celsius: f64, wait: bool) {
        self.event(Event::Temperature {
            heater,
            celsius,
            wait,
        });
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::plan::testing::rectangle;

    const BEAD: Bead = Bead {
        width: 0.45,
        height: 0.2,
    };

    fn line(a: (f64, f64), b: (f64, f64)) -> Task {
        let line = Line::new(Point2::new(a.0, a.1), Point2::new(b.0, b.1));
        Task {
            path: Path2::from(slicerin_kernel::Curve2::from(line)),
            bead: BEAD,
            widths: Vec::new(),
            role: Role::Infill,
            is_loop: false,
        }
    }

    fn work(steps: &[Step]) -> Vec<(Point3, Point3)> {
        let work = steps.iter().filter_map(|step| match step {
            Step::Work(work) => Some((work.curve.start(), work.curve.end())),
            _ => None,
        });
        work.collect()
    }

    #[test]
    fn the_nearest_end_is_next() {
        let settings = FdmSettings::default();
        let mut route = Route::new(&settings, 0.01);
        let square = rectangle((20.0, 5.0), (30.0, 15.0));
        let square = Task {
            path: square.parts()[0].outer().clone(),
            is_loop: true,
            ..line((0.0, 0.0), (1.0, 0.0))
        };
        route.print(vec![square, line((9.0, 5.0), (2.0, 5.0))], 0.2);
        let work = work(&route.steps);
        assert_eq!(work[0].0, Point3::new(2.0, 5.0, 0.2));
        assert_eq!(work[1].0, Point3::new(20.0, 5.0, 0.2));
        assert_eq!((work.len(), work[4].1), (5, work[1].0));
    }

    #[test]
    fn only_travels_outside_pull_the_filament_back() {
        let settings = FdmSettings::default();
        let retractions = |area: &Region2, distance: f64| {
            let mut route = Route::new(&settings, 0.01);
            route.start_layer(1, area, None);
            route.print(vec![line((1.0, 1.0), (5.0, 1.0))], 0.2);
            route.steps.clear();
            route.print(vec![line((5.0 + distance, 1.0), (30.0, 1.0))], 0.2);
            let retract = Step::Event(Event::Retract);
            let found = route.steps.iter().filter(|step| **step == retract);
            found.count()
        };
        let area = rectangle((0.0, 0.0), (40.0, 40.0));
        assert_eq!(retractions(&area, 10.0), 0);
        assert_eq!(retractions(&Region2::EMPTY, 10.0), 1);
        assert_eq!(retractions(&Region2::EMPTY, 1.0), 0);
    }

    #[test]
    fn the_flow_limits_the_speed() {
        let mut settings = FdmSettings::default();
        settings.material.max_flow_mm3_s = 2.0;
        let mut route = Route::new(&settings, 0.01);
        let task = line((1.0, 1.0), (5.0, 1.0));
        assert_eq!(route.speed(&task), settings.process.first_layer_speed_mm_s);
        route.start_layer(1, &Region2::EMPTY, None);
        assert!((route.speed(&task) - 2.0 / BEAD.area()).abs() < 1e-12);
    }

    #[test]
    fn the_nozzle_never_goes_down_sideways() {
        let settings = FdmSettings::default();
        let mut route = Route::new(&settings, 0.01);
        route.print(vec![line((1.0, 1.0), (5.0, 1.0))], 0.2);
        route.print(vec![line((9.0, 1.0), (12.0, 1.0))], 0.4);
        for step in &route.finish().steps {
            if let Step::Travel(travel) = step {
                let (from, to) = (travel.curve.start(), travel.curve.end());
                let is_vertical = (from.x, from.y) == (to.x, to.y);
                assert!(is_vertical || from.z == to.z, "{from:?} {to:?}");
            }
        }
    }
}

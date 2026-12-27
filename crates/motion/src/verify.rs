//! Checks before a program reaches a machine.

use std::collections::BTreeMap;
use std::sync::Arc;

use slicerin_kernel::{
    Bounds3, Certificate, Curve, Curve3, Cutter, HeightField, InvalidTolerance, KinematicsError,
    Leg, MotionLimits, Point3, Tolerance, Vec3, plan_speed,
};
use thiserror::Error;

use crate::{Engagement, Event, Heater, Instant, Program, Role, Step, Timeline, Tool};

/// Accuracy of lengths without a closed form, in mm.
const LENGTH_ACCURACY: f64 = 1e-6;

/// How much a cutter may touch what it must not, in mm. Offsets, arcs and rounded coordinates add up
/// to less than this.
pub const CONTACT: f64 = 0.05;

/// What a machine can do.
#[derive(Debug, Clone, PartialEq)]
pub struct Machine {
    /// Where the tip of the tool may go.
    pub work_area: Bounds3,
    /// Speeds and accelerations.
    pub motion: MotionLimits,
    /// What it works with.
    pub head: Head,
}

/// What a machine works with. Each one has its own rules.
#[derive(Debug, Clone, PartialEq)]
pub enum Head {
    /// Melts filament.
    Extruder {
        /// The nozzle must have reached this temperature to deposit material, in °C.
        deposit_temperature: f64,
        /// Time to retract the filament or to prime it again, in seconds.
        retraction_time: f64,
    },
    /// Burns with light.
    Laser,
    /// Turns a cutter.
    Spindle {
        /// Its highest speed, in turns per minute.
        max_speed: f64,
        /// The material, to follow what is left of it.
        blank: Arc<Blank>,
    },
}

/// The material before milling, and the part that must not be touched. Both have the same lines.
#[derive(Debug, Clone, PartialEq)]
pub struct Blank {
    /// The top of the material.
    pub stock: HeightField,
    /// The lowest surface that the cutter may reach.
    pub part: HeightField,
    /// On each line, the highest place where a face of the part looks down. Below it, material remains
    /// that no cutter from above can reach, unless it is the bottom of the material.
    pub undersides: HeightField,
    /// The volume of the part, in mm³.
    pub part_volume: f64,
}

impl Head {
    fn retraction_time(&self) -> f64 {
        match self {
            Self::Extruder {
                retraction_time, ..
            } => *retraction_time,
            Self::Laser | Self::Spindle { .. } => 0.0,
        }
    }
}

/// A program that is safe for a machine, within what [`verify`] checks.
#[derive(Debug, Clone, PartialEq)]
pub struct Verified<'a> {
    program: &'a Program,
    statistics: Statistics,
    certificate: Certificate,
    timeline: Timeline,
    remains: Option<HeightField>,
}

/// Totals of a program.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Statistics {
    /// Length without work, in mm.
    pub travel: f64,
    /// Material and length for each purpose.
    pub deposited: BTreeMap<Role, Deposited>,
    /// Volume that a cutter removes, in mm³.
    pub removed: f64,
    /// Estimated time, in seconds, with the acceleration of the machine. The time to heat
    /// and to find the origin is not known and not included. A controller that plans in another way, such as
    /// that of most printers, takes a somewhat different time.
    pub duration: f64,
}

/// Work for one purpose, with the material that it lays down.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Deposited {
    /// Length, in mm.
    pub length: f64,
    /// Volume, in mm³.
    pub volume: f64,
}

/// Why a program cannot run on a machine. Steps are counted from zero.
#[derive(Debug, Clone, Copy, PartialEq, Error)]
pub enum Problem {
    /// The tolerance makes no sense.
    #[error(transparent)]
    Tolerance(#[from] InvalidTolerance),
    /// The limits of the machine make no sense.
    #[error("the machine is not valid: {0}")]
    Machine(KinematicsError),
    /// The requested speed is zero, negative or not finite.
    #[error("step {step}: the speed must be positive and finite, but it is {speed} mm/s")]
    Speed {
        /// The step.
        step: usize,
        /// The speed.
        speed: f64,
    },
    /// The curve has coordinates that are not finite.
    #[error("step {step}: the curve is not finite")]
    NotFinite {
        /// The step.
        step: usize,
    },
    /// The curve does not start where the previous one ended.
    #[error("step {step}: it starts {distance} mm away from the end of the previous one")]
    Gap {
        /// The step.
        step: usize,
        /// Size of the gap, in mm.
        distance: f64,
    },
    /// The tool would leave the machine.
    #[error(
        "step {step}: the machine cannot reach {:.3}, {:.3}, {:.3}",
        position.x, position.y, position.z
    )]
    OutOfReach {
        /// The step.
        step: usize,
        /// The first point found outside.
        position: Point3,
    },
    /// The bead cannot have this shape.
    #[error(
        "step {step}: a bead must be at least as wide as high, but it is {width} mm wide \
         and {height} mm high"
    )]
    Bead {
        /// The step.
        step: usize,
        /// The smallest width, in mm.
        width: f64,
        /// The height, in mm.
        height: f64,
    },
    /// The nozzle is too cold to deposit material.
    #[error("step {step}: the nozzle may be at {celsius} °C, but it needs {needed} °C")]
    Cold {
        /// The step.
        step: usize,
        /// The temperature that is certain to have been reached.
        celsius: f64,
        /// The temperature that the machine needs.
        needed: f64,
    },
    /// The filament is not where this step needs it.
    #[error(
        "step {step}: the filament {} retracted here",
        if *retracted { "must not be" } else { "should be" }
    )]
    Filament {
        /// The step.
        step: usize,
        /// Whether it is retracted.
        retracted: bool,
    },
    /// The time to retract is negative or not finite.
    #[error("the retraction time must be zero or more, but it is {seconds} s")]
    RetractionTime {
        /// The time, in seconds.
        seconds: f64,
    },
    /// The value of an event is out of range.
    #[error("step {step}: {value} is not valid for this event")]
    Event {
        /// The step.
        step: usize,
        /// The value.
        value: f64,
    },
    /// The machine has another kind of tool.
    #[error("step {step}: the machine has no tool for this")]
    WrongTool {
        /// The step.
        step: usize,
    },
    /// The beam or the spindle is not on, or there is no tool in it.
    #[error("step {step}: the beam or the spindle is not ready to work")]
    NotReady {
        /// The step.
        step: usize,
    },
    /// The tool is changed while it turns.
    #[error("step {step}: the spindle must stand still to change the tool")]
    Turning {
        /// The step.
        step: usize,
    },
    /// The beam or the spindle is still on at the end.
    #[error("the beam or the spindle is still on at the end")]
    StillOn,
    /// A fast movement goes through material.
    #[error(
        "a fast movement would go {depth:.2} mm deep into the material at X {:.1}, Y {:.1}, Z {:.1} \
         (step {step}). The path is wrong there, so do not mill it: turn the part or try another cutter",
        position.x, position.y, position.z
    )]
    Crash {
        /// The step.
        step: usize,
        /// Where.
        position: Point3,
        /// How deep, in mm.
        depth: f64,
    },
    /// The cutter removes something of the part.
    #[error(
        "the cutter would cut {depth:.2} mm into the part itself at X {:.1}, Y {:.1}, Z {:.1} \
         (step {step}). Turn the part, or try a thinner cutter or another finish",
        position.x, position.y, position.z
    )]
    Gouge {
        /// The step.
        step: usize,
        /// Where.
        position: Point3,
        /// How deep, in mm.
        depth: f64,
    },
    /// The shaft of the tool, above its cutting part, would touch the material.
    #[error(
        "the cutting part of tool {tool} is too short: it is {length:.1} mm long, but at X {:.1}, \
         Y {:.1} it needs at least {needed:.1} mm, or the shaft would rub against the material. Use a \
         tool with a longer cutting part, or lay the part so that it is less high",
        position.x, position.y
    )]
    Shaft {
        /// The step where most is missing.
        step: usize,
        /// Where.
        position: Point3,
        /// The number of the tool.
        tool: u32,
        /// How long its cutting part is, in mm.
        length: f64,
        /// How long it must be for the whole program, in mm.
        needed: f64,
    },
    /// The holder of the tool would touch the material.
    #[error(
        "tool {tool} does not reach deep enough: it sticks {length:.1} mm out of its holder, but at \
         X {:.1}, Y {:.1} it needs at least {needed:.1} mm, or the holder would hit the material. Let \
         the tool stick out further, use a longer one, or lay the part so that it is less high",
        position.x, position.y
    )]
    Holder {
        /// The step where most is missing.
        step: usize,
        /// Where.
        position: Point3,
        /// The number of the tool.
        tool: u32,
        /// How far it sticks out of its holder, in mm.
        length: f64,
        /// How far it must stick out for the whole program, in mm.
        needed: f64,
    },
}

impl<'a> Verified<'a> {
    /// The program.
    pub fn program(&self) -> &'a Program {
        self.program
    }

    /// Lengths, material and time.
    pub fn statistics(&self) -> &Statistics {
        &self.statistics
    }

    /// Proof that the planned motion is within the limits.
    pub fn certificate(&self) -> &Certificate {
        &self.certificate
    }

    /// The planned motion in time.
    pub fn timeline(&self) -> &Timeline {
        &self.timeline
    }

    /// What a cutter leaves of the material.
    pub fn remains(&self) -> Option<&HeightField> {
        self.remains.as_ref()
    }
}

impl Statistics {
    /// All material laid down.
    pub fn total(&self) -> Deposited {
        let start = Deposited::default();
        let all = self.deposited.values();
        all.fold(start, |sum, part| Deposited {
            length: sum.length + part.length,
            volume: sum.volume + part.volume,
        })
    }
}

/// Checks a program, plans its speed and measures it. Returns all problems found.
///
/// - Values are finite and within their range.
/// - Each curve starts where the previous one ends, within `tolerance.output`.
/// - The tool never leaves the machine by more than `tolerance.output`. The curve is
///   closer than that to a polyline, whose corners are all inside. The machine is convex,
///   so the whole polyline is.
/// - The nozzle is hot while it deposits, and the filament is not retracted.
/// - A beam is ready while it burns, and off at the end.
/// - The spindle turns while it cuts, and stands still at the end and while the tool changes. On the
///   lines of the [`Blank`], no fast movement touches material, no movement touches the part, and
///   neither the shaft nor the holder touches anything, each within [`CONTACT`].
/// - The speeds and accelerations have a valid certificate; see [`plan_speed`].
///
/// # References
///
/// - [Convex set](https://en.wikipedia.org/wiki/Convex_set)
/// - [G-code](https://en.wikipedia.org/wiki/G-code)
pub fn verify<'a>(
    program: &'a Program,
    machine: &Machine,
    tolerance: &Tolerance,
) -> Result<Verified<'a>, Vec<Problem>> {
    tolerance.validate().map_err(|error| vec![error.into()])?;
    let limits = machine.motion.validate();
    limits.map_err(|error| vec![Problem::Machine(error)])?;
    let seconds = machine.head.retraction_time();
    if !(seconds.is_finite() && seconds >= 0.0) {
        return Err(vec![Problem::RetractionTime { seconds }]);
    }

    let (mut problems, milling) = find_problems(program, machine, tolerance.output);
    // What a damaged program cuts says nothing.
    let (removed, remains) = match milling.filter(|_| problems.is_empty()) {
        Some(blank) => {
            let (removed, remains) = simulate(program, blank, tolerance.output, &mut problems);
            (removed, Some(remains))
        }
        None => (0.0, None),
    };
    if !problems.is_empty() {
        return Err(problems);
    }
    let (timeline, certificate) =
        plan(program, machine, tolerance.output).map_err(|error| vec![error])?;
    let statistics = Statistics {
        duration: timeline.clock.duration(),
        removed,
        ..measure(program)
    };
    Ok(Verified {
        program,
        statistics,
        certificate,
        timeline,
        remains,
    })
}

/// Also returns the material, if it is milled.
fn find_problems<'a>(
    program: &Program,
    machine: &'a Machine,
    tolerance: f64,
) -> (Vec<Problem>, Option<&'a Blank>) {
    let mut problems = Vec::new();
    let mut last: Option<Point3> = None;
    let mut nozzle = Nozzle::default();
    let mut retracted = false;
    // Whether the beam is ready or the spindle turns, and whether it has a tool.
    let (mut is_on, mut has_tool) = (false, false);
    for (step, action) in program.steps.iter().enumerate() {
        if let Some((curve, speed)) = action.motion() {
            if !(speed.is_finite() && speed > 0.0) {
                problems.push(Problem::Speed { step, speed });
            }
            if !curve.is_finite() {
                problems.push(Problem::NotFinite { step });
                last = None;
                continue;
            }
            let distance = last.map_or(0.0, |last| last.distance(curve.start()));
            if distance > tolerance {
                problems.push(Problem::Gap { step, distance });
            }
            last = Some(curve.end());
            let samples = curve.flatten(tolerance);
            let mut points = samples.iter().map(|sample| sample.point);
            if let Some(position) = points.find(|&point| !machine.work_area.contains(point)) {
                problems.push(Problem::OutOfReach { step, position });
            }
        }
        match action {
            Step::Travel(_) => {}
            Step::Work(work) => match (work.engagement, &machine.head) {
                (
                    Engagement::Deposit { width, height },
                    Head::Extruder {
                        deposit_temperature,
                        ..
                    },
                ) => {
                    if retracted {
                        problems.push(Problem::Filament { step, retracted });
                    }
                    let width = width.start.min(width.end);
                    let is_bead = height > 0.0 && width >= height && width.is_finite();
                    if !is_bead {
                        problems.push(Problem::Bead {
                            step,
                            width,
                            height,
                        });
                    }
                    let (celsius, needed) = (nozzle.certain, *deposit_temperature);
                    if celsius < needed {
                        problems.push(Problem::Cold {
                            step,
                            celsius,
                            needed,
                        });
                    }
                }
                (Engagement::Beam { power, .. }, Head::Laser) => {
                    if !(0.0..=1.0).contains(&power) {
                        problems.push(Problem::Event { step, value: power });
                    }
                    if !is_on {
                        problems.push(Problem::NotReady { step });
                    }
                }
                (Engagement::Mill { .. }, Head::Spindle { .. }) => {
                    if !(is_on && has_tool) {
                        problems.push(Problem::NotReady { step });
                    }
                }
                _ => problems.push(Problem::WrongTool { step }),
            },
            Step::Event(event) => {
                if let Err(value) = check_event(*event) {
                    problems.push(Problem::Event { step, value });
                }
                match (event, &machine.head) {
                    (Event::Beam(on), Head::Laser) => is_on = *on,
                    (Event::Spindle(speed), Head::Spindle { max_speed, .. }) => {
                        if speed > max_speed {
                            problems.push(Problem::Event {
                                step,
                                value: *speed,
                            });
                        }
                        is_on = *speed > 0.0;
                    }
                    (Event::Tool(_), Head::Spindle { .. }) => {
                        if is_on {
                            problems.push(Problem::Turning { step });
                        }
                        has_tool = true;
                    }
                    (Event::Beam(_) | Event::Spindle(_) | Event::Tool(_), _)
                    | (
                        Event::Temperature { .. } | Event::Fan(_) | Event::Retract | Event::Prime,
                        Head::Laser | Head::Spindle { .. },
                    ) => {
                        problems.push(Problem::WrongTool { step });
                    }
                    _ => {}
                }
                nozzle.update(*event);
                match event {
                    Event::Home => last = None,
                    Event::Retract | Event::Prime => {
                        let is_retract = *event == Event::Retract;
                        if retracted == is_retract {
                            problems.push(Problem::Filament { step, retracted });
                        }
                        retracted = is_retract;
                    }
                    _ => {}
                }
            }
        }
    }
    if is_on {
        problems.push(Problem::StillOn);
    }
    let blank = match &machine.head {
        Head::Spindle { blank, .. } => Some(&**blank),
        Head::Extruder { .. } | Head::Laser => None,
    };
    (problems, blank)
}

/// A tool that is too short, at the place where most is missing.
struct Shortage {
    is_holder: bool,
    step: usize,
    position: Point3,
    tool: u32,
    length: f64,
    needed: f64,
}

impl From<Shortage> for Problem {
    fn from(shortage: Shortage) -> Self {
        let Shortage {
            is_holder,
            step,
            position,
            tool,
            length,
            needed,
        } = shortage;
        // Rounded up to what is written, so that this length is enough.
        let needed = (needed * 10.0 - 1e-3).ceil() / 10.0;
        if is_holder {
            Self::Holder {
                step,
                position,
                tool,
                length,
                needed,
            }
        } else {
            Self::Shaft {
                step,
                position,
                tool,
                length,
                needed,
            }
        }
    }
}

/// Follows what a cutter leaves of the material, and returns the volume that it removed. Only the
/// first cut into the part and the first fast movement in material are reported, because the others
/// usually follow from them. A tool that is too short is reported once, with the length that it needs.
///
/// # References
///
/// - [Numerical control: simulation](https://en.wikipedia.org/wiki/Computer-aided_manufacturing)
/// - T. Van Hook (1986), *Real-time shaded NC milling display*,
///   [doi:10.1145/15886.15887](https://doi.org/10.1145/15886.15887)
fn simulate(
    program: &Program,
    blank: &Blank,
    tolerance: f64,
    problems: &mut Vec<Problem>,
) -> (f64, HeightField) {
    let mut left = blank.stock.clone();
    let mut removed = 0.0;
    let mut tool: Option<Tool> = None;
    let mut found = [false; 2];
    let mut shortages: Vec<Shortage> = Vec::new();
    let mut report = |kind: usize, problem: Problem| {
        if !std::mem::replace(&mut found[kind], true) {
            problems.push(problem);
        }
    };
    let up = |height: f64| Vec3::new(0.0, 0.0, height);
    for (step, action) in program.steps.iter().enumerate() {
        let (curve, is_work): (&Curve3, bool) = match action {
            Step::Travel(travel) => (&travel.curve, false),
            Step::Work(work) => (&work.curve, true),
            Step::Event(Event::Tool(next)) => {
                tool = Some(*next);
                continue;
            }
            Step::Event(_) => continue,
        };
        let Some(tool) = tool else {
            continue;
        };
        let inner = tool.cutter.without_rim(CONTACT);
        // The shaft is as wide as the cutter, and the holder is above it.
        let shaft = Cutter::new(tool.cutter.radius() - CONTACT, 0.0);
        let holder = Cutter::new(tool.holder_radius, 0.0);
        let samples = curve.flatten(tolerance);
        for pair in samples.windows(2) {
            let [from, to] = [pair[0].point, pair[1].point];
            if let Some(inner) = inner {
                if let Some(bite) = blank.part.deepest(inner, from, to, CONTACT) {
                    let (position, depth) = (bite.place, bite.depth);
                    report(
                        0,
                        Problem::Gouge {
                            step,
                            position,
                            depth,
                        },
                    );
                }
                if !is_work && let Some(bite) = left.deepest(inner, from, to, CONTACT) {
                    let (position, depth) = (bite.place, bite.depth);
                    report(
                        1,
                        Problem::Crash {
                            step,
                            position,
                            depth,
                        },
                    );
                }
            }
            // Before the cut, because only the cutting part makes room.
            for (is_holder, shape, height) in [
                (false, shaft, tool.cutting_length),
                (true, holder, tool.length),
            ] {
                let bite = shape.and_then(|shape| {
                    left.deepest(shape, from + up(height), to + up(height), CONTACT)
                });
                if let Some(bite) = bite {
                    let shortage = Shortage {
                        is_holder,
                        step,
                        position: bite.place,
                        tool: tool.number,
                        length: height,
                        needed: height + bite.depth,
                    };
                    let known = shortages
                        .iter_mut()
                        .find(|known| known.is_holder == is_holder && known.tool == tool.number);
                    match known {
                        Some(known) if known.needed < shortage.needed => *known = shortage,
                        Some(_) => {}
                        None => shortages.push(shortage),
                    }
                }
            }
            if is_work {
                removed += left.remove(tool.cutter, from, to);
            }
        }
    }
    problems.extend(shortages.into_iter().map(Problem::from));
    (removed, left)
}

/// Returns the value if it is out of range.
fn check_event(event: Event) -> Result<(), f64> {
    let (value, largest) = match event {
        Event::Temperature { celsius, .. } => (celsius, 1000.0),
        Event::Fan(speed) => (speed, 1.0),
        Event::Dwell(seconds) => (seconds, 86_400.0),
        Event::Spindle(speed) => (speed, 1e6),
        Event::Tool(tool) => (tool.length - tool.cutting_length, 1000.0),
        Event::Home | Event::Retract | Event::Prime | Event::Beam(_) | Event::Coolant(_) => {
            return Ok(());
        }
    };
    if (0.0..=largest).contains(&value) {
        Ok(())
    } else {
        Err(value)
    }
}

/// What is known about the temperature of the nozzle.
#[derive(Debug, Clone, Copy, Default)]
struct Nozzle {
    /// It is at least this hot, in °C.
    certain: f64,
}

impl Nozzle {
    fn update(&mut self, event: Event) {
        if let Event::Temperature {
            heater: Heater::Nozzle,
            celsius,
            wait,
        } = event
        {
            // Without waiting, it may already have cooled down, but not yet heated up.
            self.certain = if wait {
                celsius
            } else {
                self.certain.min(celsius)
            };
        }
    }
}

/// Motion and certificate of the whole program. The machine stops when it waits, retracts or
/// finds its origin.
fn plan(
    program: &Program,
    machine: &Machine,
    max_gap: f64,
) -> Result<(Timeline, Certificate), Problem> {
    let mut planner = Planner {
        timeline: Timeline::default(),
        certificate: Certificate::default(),
        now: Instant::default(),
    };
    let steps = &program.steps;
    let mut first = 0;
    for (index, step) in steps.iter().enumerate() {
        let wait = match step {
            Step::Event(Event::Dwell(seconds)) => *seconds,
            Step::Event(Event::Retract | Event::Prime) => machine.head.retraction_time(),
            Step::Event(
                Event::Temperature { wait: true, .. }
                | Event::Home
                | Event::Tool(_)
                | Event::Spindle(_),
            ) => 0.0,
            _ => continue,
        };
        planner.run(&steps[first..index], machine, max_gap)?;
        planner.wait(wait);
        first = index + 1;
    }
    planner.run(&steps[first..], machine, max_gap)?;
    planner.timeline.clock.instants.push(planner.now);
    Ok((planner.timeline, planner.certificate))
}

/// The motion up to now.
struct Planner {
    timeline: Timeline,
    certificate: Certificate,
    now: Instant,
}

impl Planner {
    /// Steps without a stop between them.
    fn run(&mut self, steps: &[Step], machine: &Machine, max_gap: f64) -> Result<(), Problem> {
        let legs = steps.iter().filter_map(Step::motion);
        let legs: Vec<Leg> = legs.map(|(curve, speed)| Leg { curve, speed }).collect();
        // The curves were already checked, so only the limits can be wrong.
        let plan = plan_speed(&legs, &machine.motion, max_gap).map_err(Problem::Machine)?;
        self.certificate = self.certificate.combined(plan.certificate);
        let mut phases = plan.phases.iter().peekable();
        let mut leg = 0;
        for step in steps {
            if step.motion().is_some() {
                while let Some(phase) = phases.next_if(|phase| phase.leg == leg) {
                    self.now.speed = phase.start_speed;
                    self.timeline.clock.instants.push(self.now);
                    self.now = Instant {
                        time: self.now.time + phase.duration(),
                        distance: self.now.distance + phase.length,
                        speed: phase.end_speed,
                    };
                }
                leg += 1;
            }
            self.timeline.ends.push(self.now);
        }
        Ok(())
    }

    /// A step in which nothing moves.
    fn wait(&mut self, seconds: f64) {
        self.now.speed = 0.0;
        self.timeline.clock.instants.push(self.now);
        self.now.time += seconds;
        self.timeline.ends.push(self.now);
    }
}

fn measure(program: &Program) -> Statistics {
    let mut statistics = Statistics::default();
    for step in &program.steps {
        match step {
            Step::Travel(travel) => statistics.travel += travel.curve.length(LENGTH_ACCURACY),
            Step::Work(work) => {
                let length = work.curve.length(LENGTH_ACCURACY);
                let total = statistics.deposited.entry(work.role).or_default();
                total.length += length;
                total.volume += work.engagement.volume(length, 0.0, 1.0);
            }
            Step::Event(_) => {}
        }
    }
    statistics
}

#[cfg(test)]
mod tests {
    use slicerin_kernel::{Arc2, Curve2, Curve3, Frame, Line, Point2, Vec3};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::{Profile, Travel, Work};

    fn machine() -> Machine {
        let corners = [Point3::ORIGIN, Point3::new(200.0, 200.0, 180.0)];
        Machine {
            work_area: Bounds3::from_points(corners).unwrap(),
            motion: MotionLimits {
                speed: Vec3::new(200.0, 200.0, 10.0),
                acceleration: Vec3::new(1000.0, 1000.0, 100.0),
                deviation: 0.01,
            },
            head: Head::Extruder {
                deposit_temperature: 180.0,
                retraction_time: 0.5,
            },
        }
    }

    fn at(x: f64, y: f64) -> Point3 {
        Point3::new(x, y, 0.2)
    }

    fn travel(from: Point3, to: Point3) -> Step {
        Step::Travel(Travel {
            curve: Line::new(from, to).into(),
            speed: 100.0,
        })
    }

    fn work(curve: Curve3) -> Step {
        Step::Work(Work {
            curve,
            speed: 50.0,
            engagement: Engagement::Deposit {
                width: Profile::constant(0.4),
                height: 0.2,
            },
            role: Role::OuterWall,
        })
    }

    fn heat(celsius: f64, wait: bool) -> Step {
        Step::Event(Event::Temperature {
            heater: Heater::Nozzle,
            celsius,
            wait,
        })
    }

    fn problems(steps: Vec<Step>) -> Vec<Problem> {
        let program = Program { steps };
        let result = verify(&program, &machine(), &Tolerance::default());
        result.err().unwrap_or_default()
    }

    #[test]
    fn a_good_program_is_measured() {
        let steps = vec![
            heat(200.0, true),
            travel(at(10.0, 10.0), at(20.0, 10.0)),
            work(Line::new(at(20.0, 10.0), at(120.0, 10.0)).into()),
            Step::Event(Event::Dwell(3.0)),
        ];
        let program = Program { steps };
        let verified = verify(&program, &machine(), &Tolerance::default()).unwrap();
        let statistics = verified.statistics();
        assert!((statistics.travel - 10.0).abs() < 1e-9);
        let total = statistics.total();
        assert!((total.length - 100.0).abs() < 1e-9);
        // 0.2 (0.4 - 0.2) + π 0.2² / 4 = 0.0714159 mm².
        assert!((total.volume - 7.141_592_653).abs() < 1e-6, "{total:?}");
        // Travel: 5 mm up to 100 mm/s, 1.25 mm at that speed and 3.75 mm down to 50 mm/s.
        // Then 98.75 mm at that speed and 1.25 mm to stop.
        let expected = (0.1 + 0.0125 + 0.05) + (1.975 + 0.05) + 3.0;
        assert!(
            (statistics.duration - expected).abs() < 1e-4,
            "{statistics:?}"
        );
        assert!(verified.certificate().acceleration_use <= 1.0);
    }

    #[test]
    fn curves_must_be_connected() {
        let steps = vec![
            travel(at(0.0, 0.0), at(10.0, 0.0)),
            travel(at(10.0, 0.005), at(20.0, 0.0)),
            travel(at(20.0, 1.0), at(30.0, 0.0)),
        ];
        let expected = Problem::Gap {
            step: 2,
            distance: 1.0,
        };
        assert_eq!(problems(steps), [expected]);
    }

    #[test]
    fn the_whole_curve_must_be_inside_the_machine() {
        // Both ends are inside, but not the lowest point of the arc.
        let arc = Arc2::new(Point2::new(50.0, 1.0), 5.0, -3.0, 2.8).unwrap();
        let frame = Frame {
            origin: Point3::new(0.0, 0.0, 0.2),
            ..Frame::WORLD
        };
        let found = problems(vec![
            heat(200.0, true),
            work(Curve2::from(arc).lifted(&frame)),
        ]);
        assert!(matches!(found[..], [Problem::OutOfReach { step: 1, .. }]));
        // The edge itself can be reached.
        assert_eq!(problems(vec![travel(at(0.0, 0.0), at(200.0, 200.0))]), []);
    }

    #[test]
    fn the_nozzle_must_be_hot() {
        let line = || work(Line::new(at(0.0, 0.0), at(9.0, 0.0)).into());
        let cold = |step, celsius| Problem::Cold {
            step,
            celsius,
            needed: 180.0,
        };
        assert_eq!(problems(vec![line()]), [cold(0, 0.0)]);
        assert_eq!(problems(vec![heat(200.0, false), line()]), [cold(1, 0.0)]);
        let cooling = vec![heat(200.0, true), heat(90.0, false), line()];
        assert_eq!(problems(cooling), [cold(2, 90.0)]);
        let hotter = vec![heat(200.0, true), heat(220.0, false), line()];
        assert_eq!(problems(hotter), []);
    }

    #[test]
    fn the_filament_must_be_ready() {
        let line = || work(Line::new(at(0.0, 0.0), at(9.0, 0.0)).into());
        let [retract, prime] =
            [Event::Retract, Event::Prime].map(|event| move || Step::Event(event));
        let filament = |step, retracted| Problem::Filament { step, retracted };
        let hot = || heat(200.0, true);
        assert_eq!(problems(vec![hot(), retract(), prime(), line()]), []);
        assert_eq!(
            problems(vec![hot(), retract(), line()]),
            [filament(2, true)]
        );
        assert_eq!(problems(vec![retract(), retract()]), [filament(1, true)]);
        assert_eq!(problems(vec![prime()]), [filament(0, false)]);

        let program = Program {
            steps: vec![retract(), prime()],
        };
        let verified = verify(&program, &machine(), &Tolerance::default()).unwrap();
        assert_eq!(verified.statistics().duration, 1.0);
        let broken = Machine {
            head: Head::Extruder {
                deposit_temperature: 180.0,
                retraction_time: f64::NAN,
            },
            ..machine()
        };
        assert!(verify(&program, &broken, &Tolerance::default()).is_err());
    }

    #[test]
    fn the_position_is_unknown_after_homing() {
        let steps = |event| {
            vec![
                travel(at(0.0, 0.0), at(9.0, 0.0)),
                Step::Event(event),
                travel(at(50.0, 0.0), at(9.0, 0.0)),
            ]
        };
        assert_eq!(problems(steps(Event::Home)), []);
        assert_eq!(problems(steps(Event::Fan(1.0))).len(), 1);
    }

    #[test]
    fn all_values_are_checked() {
        let bead = |width, height| {
            let Step::Work(mut work) = work(Line::new(at(0.0, 0.0), at(9.0, 0.0)).into()) else {
                unreachable!()
            };
            work.engagement = Engagement::Deposit { width, height };
            vec![heat(200.0, true), Step::Work(work)]
        };
        let narrow = Profile {
            start: 0.4,
            end: 0.1,
        };
        for steps in [
            bead(narrow, 0.2),
            bead(Profile::constant(0.4), 0.0),
            bead(Profile::constant(f64::NAN), 0.2),
        ] {
            let found = problems(steps);
            assert!(
                matches!(found[..], [Problem::Bead { step: 1, .. }]),
                "{found:?}"
            );
        }
        let events = [Event::Fan(1.5), Event::Dwell(-1.0), Event::Fan(f64::NAN)];
        assert_eq!(problems(events.map(Step::Event).to_vec()).len(), 3);
        assert!(matches!(
            problems(vec![travel(at(0.0, f64::NAN), at(1.0, 0.0))])[..],
            [Problem::NotFinite { step: 0 }]
        ));
        let stopped = Step::Travel(Travel {
            curve: Line::new(at(0.0, 0.0), at(1.0, 0.0)).into(),
            speed: 0.0,
        });
        let expected = Problem::Speed {
            step: 0,
            speed: 0.0,
        };
        assert_eq!(problems(vec![stopped]), [expected]);
    }

    fn line(from: [f64; 3], to: [f64; 3]) -> Curve3 {
        let point = |[x, y, z]: [f64; 3]| Point3::new(x, y, z);
        Line::new(point(from), point(to)).into()
    }

    fn cut(curve: Curve3, engagement: Engagement) -> Step {
        Step::Work(Work {
            curve,
            speed: 20.0,
            engagement,
            role: Role::Cut,
        })
    }

    fn move_to(from: [f64; 3], to: [f64; 3]) -> Step {
        Step::Travel(Travel {
            curve: line(from, to),
            speed: 100.0,
        })
    }

    #[test]
    fn a_beam_must_be_ready_and_end_off() {
        let beam = |power| {
            let engagement = Engagement::Beam { power, width: 0.1 };
            cut(line([0.0; 3], [9.0, 0.0, 0.0]), engagement)
        };
        let laser = Machine {
            head: Head::Laser,
            ..machine()
        };
        let problems = |steps: Vec<Step>| {
            let program = Program { steps };
            let result = verify(&program, &laser, &Tolerance::default());
            result.err().unwrap_or_default()
        };
        let [on, off] = [true, false].map(|on| Step::Event(Event::Beam(on)));
        assert_eq!(problems(vec![on.clone(), beam(0.5), off.clone()]), []);
        assert_eq!(problems(vec![beam(0.5)]), [Problem::NotReady { step: 0 }]);
        assert_eq!(problems(vec![on.clone(), beam(0.5)]), [Problem::StillOn]);
        let wrong = Problem::Event {
            step: 1,
            value: 1.5,
        };
        assert_eq!(problems(vec![on, beam(1.5), off]), [wrong]);
        let hot = vec![heat(200.0, true)];
        assert_eq!(problems(hot), [Problem::WrongTool { step: 0 }]);
    }

    /// A block of 40 × 40 × 10 mm with its top at zero, and a part of 20 × 40 × 6 mm at its left.
    fn mill() -> Machine {
        let corners = [Point2::ORIGIN, Point2::new(40.0, 40.0)];
        let area = slicerin_kernel::Bounds2::from_points(corners).unwrap();
        let stock = HeightField::new(area, 0.25, 0.0).unwrap();
        let mut part = HeightField::new(area, 0.25, -20.0).unwrap();
        let left = slicerin_kernel::Region2::from_loops(
            &[slicerin_kernel::Path2::new(
                [
                    (0.0, 0.0),
                    (20.0, 0.0),
                    (20.0, 40.0),
                    (0.0, 40.0),
                    (0.0, 0.0),
                ]
                .windows(2)
                .map(|p| {
                    let [a, b] = [p[0], p[1]].map(|(x, y)| Point2::new(x, y));
                    Line::new(a, b).into()
                })
                .collect(),
                0.0,
            )
            .unwrap()],
            slicerin_kernel::FillRule::NonZero,
            &Tolerance::default(),
        );
        let solid =
            slicerin_kernel::Solid::extrusion(&left.unwrap().region, 6.0, &Tolerance::default());
        part.cover(&solid.unwrap(), Vec3::new(0.0, 0.0, -6.0));
        let corners = [
            Point3::new(-50.0, -50.0, -10.0),
            Point3::new(200.0, 200.0, 50.0),
        ];
        Machine {
            work_area: Bounds3::from_points(corners).unwrap(),
            head: Head::Spindle {
                max_speed: 12_000.0,
                blank: Arc::new(Blank {
                    undersides: part.clone(),
                    part_volume: 0.0,
                    stock,
                    part,
                }),
            },
            ..machine()
        }
    }

    #[test]
    fn a_cutter_may_not_touch_the_part_nor_travel_through_material() {
        let tool = Tool {
            number: 1,
            cutter: Cutter::new(3.0, 0.0).unwrap(),
            cutting_length: 8.0,
            length: 20.0,
            holder_radius: 15.0,
        };
        let machine = mill();
        let run = |ways: Vec<Step>| {
            let mut steps = vec![
                Step::Event(Event::Tool(tool)),
                Step::Event(Event::Spindle(9000.0)),
            ];
            steps.extend(ways);
            steps.push(Step::Event(Event::Spindle(0.0)));
            let program = Program { steps };
            let verified = verify(&program, &machine, &Tolerance::default());
            verified.map(|verified| verified.statistics().removed)
        };
        let mill = |from, to| {
            let engagement = Engagement::Mill {
                width: 6.0,
                depth: 2.0,
            };
            cut(line(from, to), engagement)
        };
        // Along the side of the part, which it touches but does not cut.
        let (start, end) = ([23.0, -5.0, -2.0], [23.0, 45.0, -2.0]);
        let removed = run(vec![mill(start, end), move_to(end, start)]).unwrap();
        assert!((removed - 6.0 * 40.0 * 2.0).abs() < 25.0, "{removed}");
        let crash = run(vec![move_to(start, end)]).unwrap_err();
        assert!(matches!(crash[..], [Problem::Crash { step: 2, depth, .. }] if depth == 2.0));
        let (start, end) = ([22.0, -5.0, -2.0], [22.0, 45.0, -2.0]);
        let gouge = run(vec![mill(start, end)]).unwrap_err();
        assert!(matches!(gouge[..], [Problem::Gouge { step: 2, depth, .. }] if depth == 2.0));
        let (start, end) = ([30.0, -5.0, -9.0], [30.0, 45.0, -9.0]);
        let deep = run(vec![mill(start, end)]).unwrap_err();
        // The slot is 9 mm deep, and only 8 mm of the tool cut.
        assert!(
            matches!(
                deep[..],
                [Problem::Shaft {
                    step: 2,
                    tool: 1,
                    length: 8.0,
                    needed: 9.0,
                    ..
                }]
            ),
            "{deep:?}"
        );
        let still = [Event::Tool(tool), Event::Spindle(9e3), Event::Tool(tool)];
        let still = Program {
            steps: still.map(Step::Event).to_vec(),
        };
        let still = verify(&still, &machine, &Tolerance::default()).unwrap_err();
        assert_eq!(still, [Problem::Turning { step: 2 }, Problem::StillOn]);
    }

    #[test]
    fn the_machine_must_make_sense() {
        let mut broken = machine();
        broken.motion.acceleration.x = 0.0;
        let program = Program::default();
        let result = verify(&program, &broken, &Tolerance::default());
        assert!(matches!(result.unwrap_err()[..], [Problem::Machine(_)]));
    }
}

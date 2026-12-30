//! Checks before a program reaches a machine.

use std::collections::BTreeMap;
use std::sync::Arc;

use slicerin_kernel::{
    Affine3, Bounds3, Certificate, Curve, Curve3, Cutter, HeightField, InvalidTolerance, JointLeg,
    KinematicsError, Leg, MaterialField, MotionLimits, Point3, SeenFrom, TiltingHead, Tolerance,
    Vec3, plan_joints, plan_speed,
};
use thiserror::Error;

use crate::leaning;
use crate::nozzle::PrintHead;
use crate::{
    Clock, Engagement, Event, Heater, Instant, Lean, Leaning, Material, Program, Role,
    RotaryLimits, Slew, Step, Timeline, Tool, Travel, Turn, Work,
};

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
        /// The shape of the head, to check that it touches nothing. `None` if it is not known; then programs with
        /// layers that are not flat are refused.
        print_head: Option<PrintHead>,
    },
    /// Burns with light.
    Laser,
    /// Turns a cutter.
    Spindle {
        /// Its highest speed, in turns per minute.
        max_speed: f64,
        /// The material, to follow what is left of it: once for each side that the program turns up. The
        /// first one is up at the start.
        blanks: Arc<[Blank]>,
        /// How far the work, and all that turns with it, reaches from the point where the rotary axes
        /// meet, in mm. The tool must be higher while they turn.
        swing: f64,
        /// What the rotary axes can do. `None` if the machine has none.
        rotary: Option<RotaryLimits>,
        /// What is needed to turn the work while it is cut. `None` if the machine cannot do that.
        leaning: Option<Arc<Leaning>>,
        /// The machine above the holder. `None` if its size is not known; then nothing checks it.
        nose: Option<Nose>,
    },
}

/// The lower end of the spindle and all that moves with it, as a cylinder around the tool that is open above.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Nose {
    /// Its radius, in mm.
    pub radius: f64,
    /// How far it is above the lower end of the holder, in mm.
    pub height: f64,
}

impl Nose {
    /// How much of it is followed when the tool leans, in mm.
    pub const LENGTH: f64 = 400.0;
}

/// The material before milling, and the part that must not be touched. Both have the same lines.
#[derive(Debug, Clone, PartialEq)]
pub struct Blank {
    /// How the work is turned.
    pub turn: Turn,
    /// The top of the material.
    pub stock: HeightField,
    /// The lowest surface that the cutter may reach.
    pub part: HeightField,
    /// On each line, the highest place where a face of the part looks down. Below it, material remains
    /// that no cutter from above can reach, unless it is the bottom of the material.
    pub undersides: HeightField,
    /// The surface of what holds the part on a machine that turns it. The field `part` has it too, because
    /// it must not be touched either.
    pub holding: Option<HeightField>,
    /// The lower side of the material.
    pub lowest: f64,
    /// The volume of the part, in mm³.
    pub part_volume: f64,
}

impl Head {
    fn leaning(&self) -> Option<&Leaning> {
        match self {
            Self::Spindle { leaning, .. } => leaning.as_deref(),
            Self::Extruder { .. } | Self::Laser => None,
        }
    }

    fn rotary(&self) -> Option<&RotaryLimits> {
        match self {
            Self::Spindle { rotary, .. } => rotary.as_ref(),
            Self::Extruder { .. } | Self::Laser => None,
        }
    }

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
    remains: Vec<HeightField>,
    material: Option<MaterialField>,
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
    /// The nozzle or the head of a printer touches what is already printed.
    #[error(
        "the {} would hit the print by {depth:.2} mm at X {:.1}, Y {:.1}, Z {:.1} (step {step}). Allow less slope of the \
         layers{}",
        if *is_head { "print head" } else { "nozzle" },
        position.x, position.y, position.z,
        if *is_head { ", or use a longer nozzle" } else { ", or use a more pointed nozzle" }
    )]
    HeadHitsPrint {
        /// The step.
        step: usize,
        /// Whether it is what is above the nozzle, and not the nozzle itself.
        is_head: bool,
        /// Where.
        position: Point3,
        /// How deep, in mm.
        depth: f64,
    },
    /// Layers are not flat, but the shape of the head is not known or not possible.
    #[error("the layers are not flat, so the shape of the nozzle and of the head must be known")]
    NoHead,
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
    /// The machine does not know this position of its rotary axes.
    #[error("step {step}: the material is not known for this position of the rotary axes")]
    UnknownSide {
        /// The step.
        step: usize,
    },
    /// The work would turn into the tool.
    #[error(
        "step {step}: the tool is at Z {height:.1} mm while the work turns, but the work reaches up to \
         {needed:.1} mm"
    )]
    TurnTooLow {
        /// The step.
        step: usize,
        /// Z of the tip of the tool, in mm.
        height: f64,
        /// How high it must be, in mm.
        needed: f64,
    },
    /// The rotary axes are not where this step begins.
    #[error("step {step}: the rotary axes are not where this movement begins")]
    WrongAngles {
        /// The step.
        step: usize,
    },
    /// The rotary axes cannot go there.
    #[error("step {step}: the rotary axes cannot reach these angles")]
    AnglesOutOfReach {
        /// The step.
        step: usize,
    },
    /// The work may be in any position, but this step needs to know which side is up.
    #[error("step {step}: after a movement of all axes, only such movements are possible")]
    AfterLeaning {
        /// The step.
        step: usize,
    },
    /// There are too many samples of the material, or its values make no sense.
    #[error(
        "the material is too large to simulate a tool that leans. Use a smaller part, or less material \
         around it"
    )]
    TooLarge,
    /// The tool touches what holds the part.
    #[error(
        "the tool would go {depth:.2} mm deep into the table, the chuck or the foot of the part, next to \
         X {:.1}, Y {:.1}, Z {:.1} of the work (step {step}). Use a longer tool, a thinner holder or more \
         foot, or let the tool lean less",
        position.x, position.y, position.z
    )]
    HitsTable {
        /// The step.
        step: usize,
        /// Where, in the coordinates of the work.
        position: Point3,
        /// How deep, in mm.
        depth: f64,
    },
    /// The shaft or the holder of a tool that leans touches the material.
    #[error(
        "the shaft or the holder would go {depth:.2} mm deep into the material next to X {:.1}, Y {:.1}, \
         Z {:.1} of the work (step {step}). Use a longer tool or a thinner holder, or let it lean more",
        position.x, position.y, position.z
    )]
    LeansIntoMaterial {
        /// The step.
        step: usize,
        /// Where, in the coordinates of the work.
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
        /// The first step where it touches something.
        first: usize,
        /// Where.
        position: Point3,
        /// The number of the tool.
        tool: u32,
        /// How long its cutting part is, in mm.
        length: f64,
        /// How long it must be for the whole program, in mm.
        needed: f64,
    },
    /// The spindle above the holder would touch the material.
    #[error(
        "the spindle would hit the material: tool {tool} sticks {length:.1} mm out of its holder, but at \
         X {:.1}, Y {:.1} it needs at least {needed:.1} mm. Let the tool stick out further, use a longer \
         one, or lay the part so that it is less high",
        position.x, position.y
    )]
    Spindle {
        /// The step where most is missing.
        step: usize,
        /// The first step where it touches something.
        first: usize,
        /// Where.
        position: Point3,
        /// The number of the tool.
        tool: u32,
        /// How far it sticks out of its holder, in mm.
        length: f64,
        /// How far it must stick out for the whole program, in mm.
        needed: f64,
    },
    /// What carries a head that tilts is in the way.
    #[error(
        "the part of the head that does not tilt would go {depth:.1} mm into the material or the table at X {:.1}, \
         Y {:.1}, Z {:.1} (step {step}). Use a longer tool, a thicker foot or a smaller part, or tilt the head less",
        position.x, position.y, position.z
    )]
    Ram {
        /// The step where it is deepest.
        step: usize,
        /// The first step where it hits something.
        first: usize,
        /// Where, with all rotary axes at zero.
        position: Point3,
        /// How deep, in mm.
        depth: f64,
    },
    /// The length of a tool can only be measured, and is only added, along Z.
    #[error("step {step}: the head must stand upright to change the tool")]
    ToolWhileTilted {
        /// The step.
        step: usize,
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
        /// The first step where it touches something.
        first: usize,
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

impl Problem {
    /// The first step that is wrong. Without that step and those after it, this problem is not there. `None` if it is
    /// not about a step.
    pub fn first_step(&self) -> Option<usize> {
        match *self {
            Self::Tolerance(_)
            | Self::Machine(_)
            | Self::RetractionTime { .. }
            | Self::StillOn
            | Self::NoHead
            | Self::TooLarge => None,
            Self::Shaft { first, .. }
            | Self::Spindle { first, .. }
            | Self::Holder { first, .. }
            | Self::Ram { first, .. } => Some(first),
            Self::Speed { step, .. }
            | Self::NotFinite { step }
            | Self::Gap { step, .. }
            | Self::OutOfReach { step, .. }
            | Self::Bead { step, .. }
            | Self::Cold { step, .. }
            | Self::Filament { step, .. }
            | Self::Event { step, .. }
            | Self::WrongTool { step }
            | Self::NotReady { step }
            | Self::Turning { step }
            | Self::HeadHitsPrint { step, .. }
            | Self::Crash { step, .. }
            | Self::Gouge { step, .. }
            | Self::UnknownSide { step }
            | Self::TurnTooLow { step, .. }
            | Self::WrongAngles { step }
            | Self::AnglesOutOfReach { step }
            | Self::AfterLeaning { step }
            | Self::HitsTable { step, .. }
            | Self::LeansIntoMaterial { step, .. }
            | Self::ToolWhileTilted { step } => Some(step),
        }
    }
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

    /// What a cutter leaves of the material at the end, seen from each side of the
    /// [`Head::Spindle`]. Empty for other machines.
    pub fn remains(&self) -> &[HeightField] {
        &self.remains
    }

    /// What a cutter leaves at the end, if it leans while it cuts. Then [`remains`](Self::remains) is only what
    /// there was before that. Its coordinates are those of the work with all rotary axes at zero.
    pub fn material(&self) -> Option<&MaterialField> {
        self.material.as_ref()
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
/// - The work only turns while the tool is above everything that turns with it.
/// - While the tool leans, it touches neither the part nor what holds it, at any moment. Nothing but its cutting
///   part touches the material.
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
    verify_watched(program, machine, tolerance, &|_| {})
}

/// The same as [`verify`], and tells the share of the work that is done, from 0 to 1. Following the material of a
/// milled part takes long.
pub fn verify_watched<'a>(
    program: &'a Program,
    machine: &Machine,
    tolerance: &Tolerance,
    progress: &dyn Fn(f64),
) -> Result<Verified<'a>, Vec<Problem>> {
    /// The share of the sides if the tool also leans, and of all material.
    const SIDES: f64 = 0.4;
    const MATERIAL: f64 = 0.95;
    tolerance.validate().map_err(|error| vec![error.into()])?;
    let limits = machine.motion.validate();
    limits.map_err(|error| vec![Problem::Machine(error)])?;
    let seconds = machine.head.retraction_time();
    if !(seconds.is_finite() && seconds >= 0.0) {
        return Err(vec![Problem::RetractionTime { seconds }]);
    }

    let nose = match machine.head {
        Head::Spindle { nose, .. } => nose,
        Head::Extruder { .. } | Head::Laser => None,
    };
    let (mut problems, milling) = find_problems(program, machine, tolerance.output);
    // What a damaged program cuts says nothing.
    let leans = program
        .steps
        .iter()
        .any(|step| matches!(step, Step::Lean(_)));
    let sides = if leans { SIDES } else { MATERIAL };
    let (mut removed, remains) = match milling.filter(|_| problems.is_empty()) {
        Some(material) => {
            let progress = |share: f64| progress(sides * share);
            let output = tolerance.output;
            simulate(program, material, (nose, output), &mut problems, &progress)
        }
        None => (0.0, Vec::new()),
    };
    let leaning = machine
        .head
        .leaning()
        .filter(|_| leans && problems.is_empty());
    let mut material = None;
    if let Some(leaning) = leaning {
        let blanks: &[Blank] = match &machine.head {
            Head::Spindle { blanks, .. } => blanks,
            Head::Extruder { .. } | Head::Laser => &[],
        };
        let surfaces = remains.iter().zip(blanks).map(|(field, blank)| SeenFrom {
            field,
            place: blank.turn.place(),
        });
        let surfaces: Vec<SeenFrom> = surfaces.collect();
        let field = Some(leaning).filter(|leaning| leaning.is_valid());
        let field =
            field.and_then(|field| MaterialField::below(field.bounds, field.step, &surfaces));
        match field {
            Some(mut field) => {
                let progress = |share: f64| progress(SIDES + (MATERIAL - SIDES) * share);
                let machine = (leaning, nose);
                removed +=
                    leaning::simulate(program, machine, &mut field, &mut problems, &progress);
                material = Some(field);
            }
            None => problems.push(Problem::TooLarge),
        }
    }
    if problems.is_empty()
        && let Head::Spindle { blanks, .. } = &machine.head
        && let Some(blank) = blanks.first()
    {
        crate::ram::check(program, &blank.stock, &mut problems);
    }
    if problems.is_empty()
        && let Head::Extruder { print_head, .. } = &machine.head
    {
        let progress = |share: f64| progress(MATERIAL * share);
        crate::nozzle::check(
            program,
            print_head.as_ref(),
            tolerance.output,
            &mut problems,
            &progress,
        );
    }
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
        material,
    })
}

/// Also returns the material, if it is milled.
fn find_problems<'a>(
    program: &Program,
    machine: &'a Machine,
    tolerance: f64,
) -> (Vec<Problem>, Option<Material<'a>>) {
    let mut problems = Vec::new();
    let mut last: Option<Point3> = None;
    let mut nozzle = Nozzle::default();
    // The angles of the rotary axes in degrees, and whether the tool has leaned already.
    let mut angles = [None; 3];
    let mut leans = false;
    // How a head stands, and with which tool. The linear axes only go where the tip goes if it is upright.
    let mut stands = Turn::NONE;
    let mut tool: Option<Tool> = None;
    let mut place = Affine3::IDENTITY;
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
            let mut points = samples.iter().map(|sample| place * sample.point);
            if let Some(position) = points.find(|&point| !machine.work_area.contains(point)) {
                problems.push(Problem::OutOfReach { step, position });
            }
        }
        let needs_side = matches!(
            action,
            Step::Travel(_) | Step::Work(_) | Step::Event(Event::Turn(_))
        );
        if leans && needs_side {
            problems.push(Problem::AfterLeaning { step });
        }
        match action {
            Step::Travel(_) => {}
            Step::Lean(lean) => {
                let machine = LeaningMachine {
                    machine,
                    angles,
                    last,
                    is_ready: is_on && has_tool,
                    head: stands.tilt.map(|tilt| tilt.head(tool.as_ref())),
                    tolerance,
                };
                machine.check(step, lean, &mut problems);
                (angles, last) = (lean.degrees(1.0), Some(lean.motion.position(1.0).tip));
                leans = true;
            }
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
                    // Both change linearly, so what holds at the ends holds in between.
                    let ends = [(width.start, height.start), (width.end, height.end)];
                    let wrong = ends.into_iter().find(|&(width, height)| {
                        !(height > 0.0 && width >= height && width.is_finite())
                    });
                    if let Some((width, height)) = wrong {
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
                if let Err(value) = check_event(event) {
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
                    (Event::Tool(next), Head::Spindle { .. }) => {
                        if !stands.is_upright() {
                            problems.push(Problem::ToolWhileTilted { step });
                        }
                        tool = Some(*next);
                        place = stands.in_machine(tool.as_ref());
                        if is_on {
                            problems.push(Problem::Turning { step });
                        }
                        has_tool = true;
                    }
                    (Event::Turn(turn), Head::Spindle { blanks, swing, .. }) => {
                        if blanks.iter().all(|blank| blank.turn != **turn) {
                            problems.push(Problem::UnknownSide { step });
                        }
                        angles = turn.angles;
                        let tip = last.unwrap_or(turn.center);
                        let ways =
                            turn.movements_from(Some(&stands), tip, tool.as_ref(), tolerance);
                        let mut ways = ways.iter().map(|way| way.axes(1.0).tip);
                        let area = machine.work_area;
                        if let Some(position) = ways.find(|way| !area.contains(*way)) {
                            problems.push(Problem::OutOfReach { step, position });
                        }
                        (stands, place) = (**turn, turn.in_machine(tool.as_ref()));
                        let needed = turn.center.z + swing;
                        // Without a position, it is not known where the tool is.
                        let height = last.map_or(f64::NEG_INFINITY, |last| last.z);
                        if turn.angles.iter().any(Option::is_some) && height < needed - tolerance {
                            problems.push(Problem::TurnTooLow {
                                step,
                                height,
                                needed,
                            });
                        }
                    }
                    (Event::Beam(_) | Event::Spindle(_) | Event::Tool(_) | Event::Turn(_), _)
                    | (
                        Event::Temperature { .. } | Event::Fan(_) | Event::Retract | Event::Prime,
                        Head::Laser | Head::Spindle { .. },
                    ) => {
                        problems.push(Problem::WrongTool { step });
                    }
                    _ => {}
                }
                nozzle.update(event);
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
    let material = match &machine.head {
        Head::Spindle { blanks, .. } => Material::new(blanks),
        Head::Extruder { .. } | Head::Laser => None,
    };
    (problems, material)
}

/// What is known when all axes begin to move.
struct LeaningMachine<'a> {
    machine: &'a Machine,
    angles: [Option<f64>; 3],
    last: Option<Point3>,
    is_ready: bool,
    /// The head that tilts, with the tool that it has.
    head: Option<TiltingHead>,
    tolerance: f64,
}

impl LeaningMachine<'_> {
    fn check(&self, step: usize, lean: &Lean, problems: &mut Vec<Problem>) {
        let ends = [0.0, 1.0].map(|share| lean.motion.position(share));
        let numbers = ends.iter().flat_map(|end| {
            let [a, b] = end.angles;
            [end.tip.x, end.tip.y, end.tip.z, a, b]
        });
        if !numbers.chain([lean.motion.rate(1.0)]).all(f64::is_finite) {
            problems.push(Problem::NotFinite { step });
            return;
        }
        if self.machine.head.leaning().is_none() || lean.motion.head() != self.head {
            problems.push(Problem::WrongTool { step });
        }
        if !(lean.seconds.is_finite() && lean.seconds > 0.0) {
            let speed = lean.length() / lean.seconds;
            problems.push(Problem::Speed { step, speed });
        }
        // Without a position it is not known what is in the way.
        let gap = self.last.map(|last| last.distance(ends[0].tip));
        let distance = gap.unwrap_or(f64::INFINITY);
        if distance > self.tolerance {
            problems.push(Problem::Gap { step, distance });
        }
        // Closer than what is written in the G-code.
        let is_there = self
            .angles
            .iter()
            .zip(lean.degrees(0.0))
            .all(|pair| match pair {
                (Some(is), Some(needed)) => (is - needed).abs() < 1e-6,
                (is, needed) => is.is_none() && needed.is_none(),
            });
        if !is_there {
            problems.push(Problem::WrongAngles { step });
        }
        let table = lean.motion.table();
        if !ends.iter().all(|end| table.allows(end.angles)) {
            problems.push(Problem::AnglesOutOfReach { step });
        }
        // The linear axes move straight on, so the ends tell about all of it.
        let area = self.machine.work_area;
        let mut ends = [0.0, 1.0]
            .map(|share| lean.motion.axes(share).tip)
            .into_iter();
        if let Some(position) = ends.find(|end| !area.contains(*end)) {
            problems.push(Problem::OutOfReach { step, position });
        }
        if let Some((engagement, _)) = lean.work {
            if !matches!(engagement, Engagement::Mill { .. }) {
                problems.push(Problem::WrongTool { step });
            }
            if !self.is_ready {
                problems.push(Problem::NotReady { step });
            }
        }
    }
}

/// What is above the part of a tool that cuts.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Above {
    Shaft,
    Holder,
    Nose,
}

/// A tool that is too short, at the place where most is missing.
struct Shortage {
    above: Above,
    step: usize,
    /// The first step where something is missing.
    first: usize,
    position: Point3,
    tool: u32,
    length: f64,
    needed: f64,
}

impl From<Shortage> for Problem {
    fn from(shortage: Shortage) -> Self {
        let Shortage {
            above,
            step,
            first,
            position,
            tool,
            length,
            needed,
        } = shortage;
        // Rounded up to what is written, so that this length is enough.
        let needed = (needed * 10.0 - 1e-3).ceil() / 10.0;
        match above {
            Above::Shaft => Self::Shaft {
                step,
                first,
                position,
                tool,
                length,
                needed,
            },
            Above::Holder => Self::Holder {
                step,
                first,
                position,
                tool,
                length,
                needed,
            },
            Above::Nose => Self::Spindle {
                step,
                first,
                position,
                tool,
                length,
                needed,
            },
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
    mut material: Material,
    (nose, tolerance): (Option<Nose>, f64),
    problems: &mut Vec<Problem>,
    progress: &dyn Fn(f64),
) -> (f64, Vec<HeightField>) {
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
    let count = program.steps.len();
    for (step, action) in program.steps.iter().enumerate() {
        progress(step as f64 / count as f64);
        let (curve, is_work): (&Curve3, bool) = match action {
            Step::Travel(travel) => (&travel.curve, false),
            Step::Work(work) => (&work.curve, true),
            Step::Event(Event::Tool(next)) => {
                tool = Some(*next);
                continue;
            }
            Step::Event(Event::Turn(turn)) => {
                if let Some(side) = material.side_of(turn) {
                    material.turn(side);
                }
                continue;
            }
            Step::Lean(_) | Step::Event(_) => continue,
        };
        let Some(tool) = tool else {
            continue;
        };
        let inner = tool.cutter.without_rim(CONTACT);
        // The shaft is as wide as the cutter, and the holder is above it.
        let shaft = Cutter::new(tool.cutter.radius() - CONTACT, 0.0);
        let holder = Cutter::new(tool.holder_radius, 0.0);
        let spindle = nose.and_then(|nose| Cutter::new(nose.radius, 0.0));
        let nose_height = nose.map_or(0.0, |nose| nose.height);
        let samples = curve.flatten(tolerance);
        for pair in samples.windows(2) {
            let [from, to] = [pair[0].point, pair[1].point];
            if let Some(inner) = inner {
                if let Some(bite) = material.deepest_in_part(inner, from, to, CONTACT) {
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
                if !is_work && let Some(bite) = material.deepest(inner, from, to, CONTACT) {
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
            for (above, shape, height, length) in [
                (
                    Above::Shaft,
                    shaft,
                    tool.cutting_length,
                    tool.cutting_length,
                ),
                (Above::Holder, holder, tool.length, tool.length),
                (Above::Nose, spindle, tool.length + nose_height, tool.length),
            ] {
                let bite = shape.and_then(|shape| {
                    material.deepest(shape, from + up(height), to + up(height), CONTACT)
                });
                if let Some(bite) = bite {
                    let shortage = Shortage {
                        above,
                        step,
                        first: step,
                        position: bite.place,
                        tool: tool.number,
                        length,
                        needed: length + bite.depth,
                    };
                    let known = shortages
                        .iter_mut()
                        .find(|known| known.above == above && known.tool == tool.number);
                    match known {
                        Some(known) if known.needed < shortage.needed => {
                            let first = known.first;
                            *known = Shortage { first, ..shortage };
                        }
                        Some(_) => {}
                        None => shortages.push(shortage),
                    }
                }
            }
            if is_work {
                removed += material.cut(tool.cutter, from, to);
            }
        }
    }
    problems.extend(shortages.into_iter().map(Problem::from));
    (removed, material.finish())
}

/// Returns the value if it is out of range.
fn check_event(event: &Event) -> Result<(), f64> {
    let (value, largest) = match *event {
        Event::Temperature { celsius, .. } => (celsius, 1000.0),
        Event::Fan(speed) => (speed, 1.0),
        Event::Dwell(seconds) => (seconds, 86_400.0),
        Event::Spindle(speed) => (speed, 1e6),
        Event::Tool(ref tool) => (tool.length - tool.cutting_length, 1000.0),
        Event::Turn(ref turn) => {
            let known = turn.angles.iter().flatten();
            (known.map(|angle| angle.abs()).fold(0.0, f64::max), 36_000.0)
        }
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
    fn update(&mut self, event: &Event) {
        if let Event::Temperature {
            heater: Heater::Nozzle,
            celsius,
            wait,
        } = *event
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
        stands: Turn::NONE,
        tip: None,
        tool: None,
    };
    let steps = &program.steps;
    let mut first = 0;
    for (index, step) in steps.iter().enumerate() {
        if index < first {
            continue;
        }
        let wait = match step {
            Step::Lean(_) => {
                planner.run(&steps[first..index], machine, max_gap)?;
                let rest = steps[index..].iter();
                let leans = rest.map_while(|step| match step {
                    Step::Lean(lean) => Some(**lean),
                    _ => None,
                });
                let leans: Vec<Lean> = leans.collect();
                planner.lean(&leans, machine)?;
                first = index + leans.len();
                continue;
            }
            Step::Event(Event::Dwell(seconds)) => *seconds,
            Step::Event(Event::Retract | Event::Prime) => machine.head.retraction_time(),
            Step::Event(
                Event::Temperature { wait: true, .. }
                | Event::Home
                | Event::Tool(_)
                | Event::Turn(_)
                | Event::Spindle(_),
            ) => 0.0,
            Step::Travel(Travel { curve, .. }) | Step::Work(Work { curve, .. }) => {
                planner.tip = Some(curve.end());
                continue;
            }
            _ => continue,
        };
        planner.run(&steps[first..index], machine, max_gap)?;
        match step {
            Step::Event(Event::Turn(turn)) => planner.turn(index, turn, machine, max_gap)?,
            _ => planner.wait(wait),
        }
        if let Step::Event(Event::Tool(tool)) = step {
            planner.tool = Some(*tool);
        }
        first = index + 1;
    }
    planner.run(&steps[first..], machine, max_gap)?;
    planner.timeline.clock.instants.push(planner.now);
    Ok((planner.timeline, planner.certificate))
}

/// The rotary axes cannot move.
const NO_SPEED: Problem = Problem::Machine(KinematicsError::InvalidLimit {
    name: "speed of the rotary axes",
    value: 0.0,
});

/// The motion up to now.
struct Planner {
    timeline: Timeline,
    certificate: Certificate,
    now: Instant,
    /// How the work and the head are turned.
    stands: Turn,
    /// Where the last curve ended.
    tip: Option<Point3>,
    /// The tool in the spindle.
    tool: Option<Tool>,
}

impl Planner {
    /// Turns the rotary axes as fast as they can. The linear axes follow a head that tilts.
    fn turn(
        &mut self,
        step: usize,
        turn: &Turn,
        machine: &Machine,
        tolerance: f64,
    ) -> Result<(), Problem> {
        let before = std::mem::replace(&mut self.stands, *turn);
        let way = turn.way_from(&before);
        let Some(rotary) = machine.head.rotary().filter(|_| way != [0.0; 2]) else {
            self.wait(0.0);
            return Ok(());
        };
        let limits = rotary.limits(&machine.motion);
        let tip = self.tip.unwrap_or(turn.center);
        let ways = turn.movements_from(Some(&before), tip, self.tool.as_ref(), tolerance);
        let count = ways.len().max(1) as f64;
        // No axis can be faster.
        let slowest = (way[0].abs() / rotary.speed[0]).max(way[1].abs() / rotary.speed[1]);
        let seconds = slowest / count;
        let mut legs: Vec<_> = ways.iter().map(|way| way.leg(seconds)).collect();
        if legs.is_empty() {
            legs.push(JointLeg {
                way: [0.0, 0.0, 0.0, way[0], way[1]],
                seconds,
                far: 0.0,
            });
        }
        let plan = plan_joints(&legs, &limits).ok_or(NO_SPEED)?;
        self.certificate = self.certificate.combined(plan.certificate);
        let mut clock = Clock::default();
        let mut now = Instant::default();
        for phase in &plan.phases {
            let [start, end] = phase.speeds.map(|speed| speed / (seconds * count));
            now.speed = start;
            clock.instants.push(now);
            now = Instant {
                time: now.time + phase.seconds,
                distance: now.distance + phase.share / count,
                speed: end,
            };
        }
        clock.instants.push(now);
        self.wait(now.time);
        self.timeline.slews.push(Slew { step, clock });
        Ok(())
    }

    /// Steps without a stop between them.
    fn run(&mut self, steps: &[Step], machine: &Machine, max_gap: f64) -> Result<(), Problem> {
        let limits = self.stands.limits(&machine.motion);
        let legs = steps.iter().filter_map(Step::motion);
        let legs: Vec<Leg> = legs.map(|(curve, speed)| Leg { curve, speed }).collect();
        // The curves were already checked, so only the limits can be wrong.
        let plan = plan_speed(&legs, &limits, max_gap).map_err(Problem::Machine)?;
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

    /// Movements of all axes without a stop between them.
    fn lean(&mut self, leans: &[Lean], machine: &Machine) -> Result<(), Problem> {
        let limits = machine
            .head
            .rotary()
            .map(|rotary| rotary.limits(&machine.motion));
        let legs: Vec<_> = leans.iter().map(Lean::leg).collect();
        let plan = limits.and_then(|limits| plan_joints(&legs, &limits));
        // The movements were already checked.
        let plan = plan.ok_or(NO_SPEED)?;
        self.certificate = self.certificate.combined(plan.certificate);
        let mut phases = plan.phases.iter().peekable();
        for (index, lean) in leans.iter().enumerate() {
            let length = lean.length();
            while let Some(phase) = phases.next_if(|phase| phase.leg == index) {
                let [start, end] = phase.speeds.map(|speed| speed * length / lean.seconds);
                if (self.now.speed - start).abs() > 1e-9 * start {
                    // The speed of the tip jumps, although that of no axis does.
                    self.timeline.clock.instants.push(self.now);
                }
                self.now.speed = start;
                self.timeline.clock.instants.push(self.now);
                self.now = Instant {
                    time: self.now.time + phase.seconds,
                    distance: self.now.distance + phase.share * length,
                    speed: end,
                };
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
            Step::Lean(lean) => match lean.work {
                Some((_, role)) => {
                    let total = statistics.deposited.entry(role).or_default();
                    total.length += lean.length();
                }
                None => statistics.travel += lean.length(),
            },
            Step::Event(_) => {}
        }
    }
    statistics
}

#[cfg(test)]
mod tests {
    use crate::Counted;
    use slicerin_kernel::{
        Arc2, Bounds2, Curve2, Curve3, Frame, Line, Obstacles, Point2, RotaryAxis, RotaryTable,
        Rotation2, Rotation3, Solid, TableMotion, TablePosition, Vec3,
    };
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::{Profile, Route};

    fn machine() -> Machine {
        let corners = [Point3::ORIGIN, Point3::new(200.0, 200.0, 180.0)];
        Machine {
            work_area: Bounds3::from_points(corners).unwrap(),
            motion: MotionLimits {
                speed: Vec3::new(200.0, 200.0, 10.0),
                acceleration: Vec3::new(1000.0, 1000.0, 100.0),
                jerk: MotionLimits::ANY_JERK,
                deviation: 0.01,
            },
            head: Head::Extruder {
                deposit_temperature: 180.0,
                retraction_time: 0.5,
                print_head: None,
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
                height: Profile::constant(0.2),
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
        let program = Program {
            steps,
            ..Program::default()
        };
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
        let program = Program {
            steps,
            ..Program::default()
        };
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
            [Event::Retract, Event::Prime].map(|event| move || Step::Event(event.clone()));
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
            ..Program::default()
        };
        let verified = verify(&program, &machine(), &Tolerance::default()).unwrap();
        assert_eq!(verified.statistics().duration, 1.0);
        let broken = Machine {
            head: Head::Extruder {
                deposit_temperature: 180.0,
                retraction_time: f64::NAN,
                print_head: None,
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
            let height = Profile::constant(height);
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
            let program = Program {
                steps,
                ..Program::default()
            };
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
                blanks: Arc::new([Blank {
                    turn: Turn::NONE,
                    undersides: part.clone(),
                    part_volume: 0.0,
                    lowest: -10.0,
                    holding: None,
                    stock,
                    part,
                }]),
                swing: 0.0,
                rotary: None,
                leaning: None,
                nose: None,
            },
            ..machine()
        }
    }

    /// A block with a part in it, a machine that turns it by a quarter, and the program that cuts a slot
    /// from above and then crosses it from the front.
    #[test]
    fn material_that_one_side_removed_is_gone_for_the_next_one() {
        let center = Point3::new(20.0, 20.0, -20.0);
        let quarter = Rotation3::from_axis_angle(Vec3::X, -std::f64::consts::FRAC_PI_2).unwrap();
        let sides = [Rotation3::IDENTITY, quarter].map(|rotation| Turn {
            angles: [Some(rotation.angle().to_degrees()), None, None],
            axes: None,
            rotation,
            center,
            tilt: None,
        });
        // A cube of 40 mm looks the same from both sides.
        let area = Bounds2::from_points([Point2::ORIGIN, Point2::new(40.0, 40.0)]).unwrap();
        let blanks = sides.map(|turn| Blank {
            turn,
            stock: HeightField::new(area, 0.25, 0.0).unwrap(),
            part: HeightField::new(area, 0.25, -30.0).unwrap(),
            undersides: HeightField::new(area, 0.25, -1e4).unwrap(),
            lowest: -40.0,
            holding: None,
            part_volume: 0.0,
        });
        let swing = 20.0 * 3.0_f64.sqrt();
        let corners = [
            Point3::new(-10.0, -10.0, -40.0),
            Point3::new(60.0, 60.0, 50.0),
        ];
        let machine = Machine {
            work_area: Bounds3::from_points(corners).unwrap(),
            head: Head::Spindle {
                max_speed: 12_000.0,
                blanks: Arc::new(blanks),
                swing,
                rotary: None,
                leaning: None,
                nose: None,
            },
            ..machine()
        };
        let tool = Tool {
            number: 1,
            cutter: Cutter::new(3.0, 0.0).unwrap(),
            cutting_length: 25.0,
            length: 40.0,
            holder_radius: 10.0,
        };
        let run = |height: f64| {
            let engagement = Engagement::Mill {
                width: 6.0,
                depth: 5.0,
            };
            let mut route = Route::default();
            let at = |x: f64, y: f64, z: f64| Point3::new(x, y, z);
            route.event(Event::Tool(tool));
            route.event(Event::Spindle(9000.0));
            route.travel(at(-6.0, 20.0, 5.0), 50.0);
            route.travel(at(-6.0, 20.0, -20.0), 50.0);
            // Through the whole block, 20 mm deep.
            let slot = Line::new(at(-6.0, 20.0, -20.0), at(46.0, 20.0, -20.0));
            route.work(slot.into(), 20.0, engagement, Role::Rough);
            route.travel(at(46.0, 20.0, height), 50.0);
            route.event(Event::Turn(Box::new(sides[1])));
            // From the front the slot is open, from 17 to 23 mm behind it.
            route.travel(at(20.0, 46.0, 5.0), 50.0);
            route.travel(at(20.0, 46.0, -10.0), 50.0);
            let cross = Line::new(at(20.0, 46.0, -10.0), at(20.0, -6.0, -10.0));
            route.work(cross.into(), 20.0, engagement, Role::Rough);
            route.travel(at(20.0, -6.0, 5.0), 50.0);
            route.event(Event::Spindle(0.0));
            route.finish()
        };
        let program = run(20.0);
        let verified = verify(&program, &machine, &Tolerance::default()).unwrap();
        let [above, front] = verified.remains() else {
            unreachable!()
        };
        // Seen from above, the second way is a tunnel or a notch, 10 mm deep behind the front.
        let near =
            |field: &HeightField, x: f64, y: f64| field.height_near(Point2::new(x, y)).unwrap();
        assert!((near(above, 5.0, 20.0) + 20.0).abs() < 0.5);
        assert_eq!(near(above, 5.0, 5.0), 0.0);
        assert_eq!(near(front, 5.0, 5.0), 0.0);
        assert!((near(front, 20.0, 5.0) + 10.0).abs() < 0.5);
        // The front view and the slot agree about where it is: its height is 20 mm of 40.
        let removed = verified.statistics().removed;
        let expected = 6.0 * 40.0 * 20.0 + 6.0 * 40.0 * 10.0;
        assert!((removed - expected).abs() < 0.02 * expected, "{removed}");
        // While it turns, a corner of the block would hit the tool.
        let program = run(5.0);
        let low = verify(&program, &machine, &Tolerance::default());
        assert!(matches!(low.unwrap_err()[..], [Problem::TurnTooLow { .. }]));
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
            let program = Program {
                steps,
                ..Program::default()
            };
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
            ..Program::default()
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

    /// A block of 30 × 30 × 20 mm on a table, with a part 1 mm below its surface. It stands on the table with its
    /// lower side at zero, and the table turns about Z and tilts about X, 10 mm below.
    struct Bench {
        machine: Machine,
        table: RotaryTable,
        center: Point3,
        at: TablePosition,
        steps: Vec<Step>,
    }

    const COUNTED: [Option<Counted>; 3] = [
        Some(Counted {
            angle: 0,
            is_reversed: false,
        }),
        None,
        Some(Counted {
            angle: 1,
            is_reversed: true,
        }),
    ];

    impl Bench {
        fn new() -> Self {
            let center = Point3::new(0.0, 0.0, -10.0);
            let axis = |way, limits| RotaryAxis::new(way, limits).unwrap();
            let tilt = axis(Vec3::X, [-0.1, 2.0]);
            let table = RotaryTable::Double([tilt, axis(Vec3::Z, [-20.0, 20.0])]);
            let tolerance = Tolerance::default();
            let block = |size, z: f64| {
                let solid = Solid::cuboid(size, &tolerance).unwrap();
                (solid, Vec3::new(0.0, 0.0, z))
            };
            let (part, plate) = (
                block([28.0, 28.0, 19.0], 0.0),
                block([60.0, 60.0, 5.0], -5.0),
            );
            let corners = [Point2::new(-15.0, -15.0), Point2::new(15.0, 15.0)];
            let area = Bounds2::from_points(corners).unwrap();
            let stock = HeightField::new(area, 0.25, 20.0).unwrap();
            let mut surface = HeightField::new(area, 0.25, -20.0).unwrap();
            surface.cover(&part.0, part.1);
            let turn = Turn {
                angles: [Some(0.0), None, Some(0.0)],
                axes: None,
                rotation: Rotation3::IDENTITY,
                center,
                tilt: None,
            };
            let blank = Blank {
                turn,
                undersides: surface.clone(),
                part_volume: 0.0,
                lowest: 0.0,
                holding: None,
                stock,
                part: surface,
            };
            let corners = [[-15.0, -15.0, 0.0], [15.0, 15.0, 20.0]];
            let bounds = corners.map(|[x, y, z]| Point3::new(x, y, z));
            let leaning = Leaning {
                parts: Obstacles::new([(&part.0, part.1)]),
                holding: Obstacles::new([(&plate.0, plate.1)]),
                bounds: Bounds3::from_points(bounds).unwrap(),
                step: 0.25,
            };
            let area = [-150.0, 150.0].map(|at| Point3::new(at, at, at));
            let start = Point3::new(0.0, 0.0, 80.0);
            let tool = Tool {
                number: 1,
                cutter: Cutter::new(3.0, 3.0).unwrap(),
                cutting_length: 12.0,
                length: 35.0,
                holder_radius: 10.0,
            };
            Self {
                machine: Machine {
                    work_area: Bounds3::from_points(area).unwrap(),
                    head: Head::Spindle {
                        max_speed: 12_000.0,
                        blanks: Arc::new([blank]),
                        swing: 60.0,
                        rotary: Some(RotaryLimits {
                            speed: [1.0, 2.0],
                            acceleration: [10.0, 20.0],
                            jerk: [f64::INFINITY; 2],
                        }),
                        leaning: Some(Arc::new(leaning)),
                        nose: None,
                    },
                    ..machine()
                },
                table,
                center,
                at: TablePosition {
                    tip: start,
                    angles: [0.0; 2],
                },
                steps: vec![
                    move_to([0.0, 0.0, 85.0], [0.0, 0.0, 80.0]),
                    Step::Event(Event::Turn(Box::new(turn))),
                    Step::Event(Event::Tool(tool)),
                    Step::Event(Event::Spindle(9000.0)),
                ],
            }
        }

        /// Goes on to a place of the work, with the tool in a direction.
        fn go(&mut self, tip: [f64; 3], axis: [f64; 3], seconds: f64, is_work: bool) {
            let [tip, axis] = [tip, axis].map(|[x, y, z]| Vec3::new(x, y, z));
            let table = self.table;
            let to = table.reach(self.center, Point3::ORIGIN + tip, axis, self.at.angles);
            let to = to.unwrap();
            let mill = Engagement::Mill {
                width: 6.0,
                depth: 1.0,
            };
            self.steps.push(Step::Lean(Box::new(Lean {
                motion: TableMotion::new(table, self.center, self.at, to),
                counted: COUNTED,
                seconds,
                work: is_work.then_some((mill, Role::Finish)),
            })));
            self.at = to;
        }

        fn check(mut self) -> Result<(Statistics, MaterialField), Vec<Problem>> {
            self.steps.push(Step::Event(Event::Spindle(0.0)));
            let program = Program {
                steps: self.steps,
                ..Program::default()
            };
            let verified = verify(&program, &self.machine, &Tolerance::default())?;
            let material = verified.material().unwrap().clone();
            Ok((verified.statistics().clone(), material))
        }
    }

    /// The side at X = 15, 1 mm deep, with a ball that leans over by 45° and then by 70°.
    #[test]
    fn a_ball_that_leans_cuts_a_side() {
        let mut bench = Bench::new();
        let ways = |angle: f64| Rotation2::from_angle(angle).direction();
        let lean = |angle: f64| [ways(angle).y, 0.0, ways(angle).x];
        // The middle of the ball is 3 mm from the part, however it leans.
        let tip = |angle: f64, y: f64| [17.0 - 3.0 * ways(angle).y, y, 12.0 - 3.0 * ways(angle).x];
        let (from, to) = (0.8, 1.2);
        bench.go([60.0, -25.0, 60.0], lean(from), 1.0, false);
        bench.go(tip(from, -25.0), lean(from), 1.0, false);
        let count = 40;
        for index in 1..=count {
            let share = f64::from(index) / f64::from(count);
            let angle = from + (to - from) * share;
            bench.go(tip(angle, 50.0 * share - 25.0), lean(angle), 0.1, true);
        }
        bench.go([60.0, 25.0, 60.0], lean(to), 1.0, false);
        let (statistics, material) = bench.check().unwrap();
        assert!((statistics.deposited[&Role::Finish].length - 50.0).abs() < 0.1);
        // A segment of a circle with a radius of 3 mm and a height of 1 mm, 30 mm long: `r² acos(2/3) - …`.
        let segment = 9.0 * 0.841_068_670_567_930_3 - 2.0 * 5.0_f64.sqrt();
        let volume = statistics.removed / (30.0 * segment);
        assert!((volume - 1.0).abs() < 0.1, "{volume}");
        let left = material.thickness(Point3::new(14.0, 0.0, 12.0), Vec3::X, 5.0);
        assert!(left.abs() < 0.1, "{left}");
        let left = material.thickness(Point3::new(14.0, 0.0, 5.0), Vec3::X, 5.0);
        assert!((left - 1.0).abs() < 0.3, "{left}");
        assert!(statistics.duration > 4.0 + 3.0, "{}", statistics.duration);
    }

    #[test]
    fn what_a_leaning_tool_must_not_touch() {
        let side = [1.0, 0.0, 0.0];
        // Both ends are free, but on the way the tool swings through the part.
        let mut bench = Bench::new();
        bench.go([0.0, 0.0, 30.0], [0.0, 0.0, 1.0], 1.0, false);
        bench.go([22.0, 0.0, 10.0], side, 1.0, false);
        let problems = bench.check().unwrap_err();
        assert!(
            problems
                .iter()
                .any(|one| matches!(one, Problem::Gouge { step: 5, .. })),
            "{problems:?}"
        );

        // Beside the part, the holder reaches below the top of the table.
        let mut bench = Bench::new();
        bench.go([60.0, 0.0, 60.0], side, 1.0, false);
        bench.go([20.0, 0.0, 9.0], side, 1.0, false);
        assert!(bench.check().is_ok());
        let mut bench = Bench::new();
        bench.go([60.0, 0.0, 60.0], side, 1.0, false);
        bench.go([-6.0, 0.0, 9.0], side, 1.0, false);
        let problems = bench.check().unwrap_err();
        assert!(
            problems
                .iter()
                .any(|one| matches!(one, Problem::Gouge { .. }))
        );
        let mut bench = Bench::new();
        bench.go([60.0, 0.0, 60.0], side, 1.0, false);
        bench.go([-14.0, 25.0, 4.0], side, 1.0, false);
        let problems = bench.check().unwrap_err();
        let hits = |one: &Problem| matches!(one, Problem::HitsTable { step: 5, .. });
        assert!(problems.iter().any(hits), "{problems:?}");

        // Fast into the margin around the part.
        let mut bench = Bench::new();
        bench.go([60.0, 0.0, 60.0], [0.0, 0.0, 1.0], 1.0, false);
        bench.go([17.3, 0.0, 30.0], [0.0, 0.0, 1.0], 1.0, false);
        bench.go([17.3, 0.0, 10.0], [0.0, 0.0, 1.0], 1.0, false);
        let problems = bench.check().unwrap_err();
        assert!(
            matches!(problems[..], [Problem::Crash { step: 6, .. }]),
            "{problems:?}"
        );
    }

    #[test]
    fn a_leaning_tool_goes_on_where_it_is() {
        let start = |bench: &mut Bench| bench.go([40.0, 0.0, 60.0], [1.0, 0.0, 1.0], 1.0, false);
        let mut bench = Bench::new();
        start(&mut bench);
        bench
            .steps
            .push(move_to([0.0, 0.0, 80.0], [0.0, 0.0, 81.0]));
        let found = bench.check().unwrap_err();
        assert!(
            found.contains(&Problem::AfterLeaning { step: 5 }),
            "{found:?}"
        );
        let mut bench = Bench::new();
        bench.at.angles[1] = 0.1;
        start(&mut bench);
        assert_eq!(
            bench.check().unwrap_err(),
            [Problem::WrongAngles { step: 4 }]
        );
        let mut bench = Bench::new();
        bench.at.tip.z = 79.0;
        start(&mut bench);
        assert!(matches!(
            bench.check().unwrap_err()[..],
            [Problem::Gap { step: 4, .. }]
        ));
        let mut bench = Bench::new();
        bench.go([40.0, 0.0, 60.0], [1.0, 0.0, 1.0], f64::NAN, false);
        assert!(matches!(
            bench.check().unwrap_err()[..],
            [Problem::Speed { .. }]
        ));
        // A machine that only turns between the cuts.
        let mut bench = Bench::new();
        start(&mut bench);
        if let Head::Spindle { leaning, .. } = &mut bench.machine.head {
            *leaning = None;
        }
        assert_eq!(bench.check().unwrap_err(), [Problem::WrongTool { step: 4 }]);
    }
}

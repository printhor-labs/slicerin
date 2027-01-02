//! From a program to what a machine reads.

use std::f64::consts::FRAC_PI_4;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::{Monitor, Portion};
use slicerin_cam::settings::Controller;
use slicerin_fdm::Firmware;
use slicerin_gcode::{Dialect, Retraction, write_with_lines};
use slicerin_kernel::Tolerance;
use slicerin_motion::{Event, Problem, Program, Role, Step, Verified};

use super::{Effect, Operation, PlanId};
use crate::error::OperationError;
use crate::milled::{Difference, difference};
use crate::removal::Turned;
use crate::session::{Plan, Session};
use crate::settings::Profile;
use crate::template::{self, Facts};
use crate::view::Preview;

/// Checks that a plan is safe for its machine and measures it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct VerifyPlan {
    /// The plan.
    pub plan: PlanId,
}

/// Writes a plan as G-code. It is verified first, and an unsafe one is not written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct WriteGcode {
    /// The plan.
    pub plan: PlanId,
}

/// What a plan needs. It passed all checks.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Report {
    /// Estimated time, in seconds, without heating and homing. The controller of the machine
    /// plans its own accelerations, so the real time is somewhat different.
    pub duration_s: f64,
    /// Length of filament, in mm.
    pub filament_mm: f64,
    /// Volume of material that a printer lays down, in mm³.
    pub volume_mm3: f64,
    /// Volume that a milling cutter removes, in mm³. It comes from the simulation of the cutter in the
    /// material.
    pub removed_mm3: f64,
    /// How what milling leaves differs from the parts. Nothing for other machines.
    pub difference: Option<Difference>,
    /// Material or work for each purpose.
    pub deposits: Vec<Deposit>,
    /// Length without work, in mm.
    pub travel_mm: f64,
    /// The nozzle can follow the plan without leaving the path further than this, in mm.
    pub deviation_mm: f64,
    /// Largest speed of an axis, as a fraction of its limit.
    pub speed_use: f64,
    /// Largest acceleration of an axis, as a fraction of its limit.
    pub acceleration_use: f64,
    /// Largest jerk of an axis along the path, as a fraction of its limit. Zero if the machine has no such limit.
    pub jerk_use: f64,
}

/// Material or work for one purpose.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Deposit {
    /// The purpose.
    pub role: Role,
    /// Length of the beads or cuts, in mm.
    pub length_mm: f64,
    /// Volume that is laid down, in mm³.
    pub volume_mm3: f64,
}

/// A program for a machine.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Gcode {
    /// The commands.
    pub text: String,
    /// What the program needs.
    pub report: Report,
}

pub(crate) fn report(verified: &Verified, plan: &Plan) -> Report {
    let settings = &plan.settings;
    let filament_diameter = settings.material.filament_diameter_mm;
    let (statistics, certificate) = (verified.statistics(), verified.certificate());
    let volume = statistics.total().volume;
    let deposits = statistics.deposited.iter().map(|(&role, part)| Deposit {
        role,
        length_mm: part.length,
        volume_mm3: part.volume,
    });
    Report {
        duration_s: statistics.duration,
        filament_mm: volume / (FRAC_PI_4 * filament_diameter * filament_diameter),
        volume_mm3: volume,
        removed_mm3: statistics.removed,
        difference: difference(verified, plan),
        deposits: deposits.collect(),
        travel_mm: statistics.travel,
        deviation_mm: certificate.deviation,
        speed_use: certificate.speed_use,
        acceleration_use: certificate.acceleration_use,
        jerk_use: certificate.jerk_use,
    }
}

impl Operation for VerifyPlan {
    type Response = Report;
    const NAME: &'static str = "verify_plan";
    const SUMMARY: &'static str = "Checks that a plan is safe for its machine and measures it.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, monitor: &dyn Monitor) -> Result<Report, OperationError> {
        let plan = session.find_plan(self.plan)?;
        let verified = plan.verify(&session.tolerance, monitor)?;
        Ok(report(&verified, plan))
    }
}

impl Operation for WriteGcode {
    type Response = Gcode;
    const NAME: &'static str = "write_gcode";
    const SUMMARY: &'static str = "Verifies a plan and writes it as G-code for its machine.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, monitor: &dyn Monitor) -> Result<Gcode, OperationError> {
        let plan = session.find_plan(self.plan)?;
        let verified = plan.verify(&session.tolerance, monitor)?;
        Ok(gcode(plan, &verified, &session.tolerance)?.0)
    }
}

fn controlled_by(controller: Controller) -> Dialect {
    match controller {
        Controller::Grbl => Dialect::Grbl,
        Controller::Printhor => Dialect::Printhor,
    }
}

/// The G-code, and the number of its lines up to the end of each step.
fn gcode(
    plan: &Plan,
    verified: &Verified,
    tolerance: &Tolerance,
) -> Result<(Gcode, Vec<u32>), OperationError> {
    let (machine, material) = (&plan.settings.machine, &plan.settings.material);
    let (laser, mill) = (&plan.settings.laser.machine, &plan.settings.mill.machine);
    let (dialect, arcs) = match (plan.settings.profile, machine.firmware) {
        (Profile::Printer, Firmware::Marlin) => (Dialect::Marlin, machine.arcs),
        (Profile::Printer, Firmware::Klipper) => (Dialect::Klipper, machine.arcs),
        (Profile::Printer, Firmware::Printhor) => (Dialect::Printhor, machine.arcs),
        (Profile::Laser, _) => (controlled_by(laser.controller), laser.arcs),
        (Profile::Mill, _) => (controlled_by(mill.controller), mill.arcs),
    };
    let facts = Facts {
        print_height: plan.tops.iter().copied().fold(0.0, f64::max),
        layers: plan.tops.len(),
    };
    let [start, end] = template::commands(&plan.settings, facts)?;
    let settings = slicerin_gcode::Settings {
        dialect,
        volumetric: machine.volumetric_extrusion,
        pressure_advance: material.advance(),
        firmware_retraction: machine.firmware_retraction,
        start,
        end,
        filament_diameter: material.filament_diameter_mm,
        arcs,
        splines: plan.settings.profile == Profile::Printer && machine.has_beziers(),
        retraction: Retraction {
            length: machine.retraction_length_mm,
            speed: machine.retraction_speed_mm_s,
        },
        full_power: laser.full_power,
        full_speed: mill.max_spindle_rpm,
        has_tool_changer: mill.tool_changer,
        origin: plan.origin,
    };
    let (text, lines) = write_with_lines(verified, &settings, tolerance)?;
    let report = report(verified, plan);
    Ok((Gcode { text, report }, lines))
}

/// The steps of a program before one of them, with the beam or the spindle turned off after them.
fn until(program: &Program, step: usize) -> Program {
    let mut steps = program.steps[..step].to_vec();
    let last = steps.iter().rev().find_map(|step| match step {
        Step::Event(Event::Beam(true)) => Some(Some(Event::Beam(false))),
        Step::Event(Event::Spindle(speed)) if *speed > 0.0 => Some(Some(Event::Spindle(0.0))),
        Step::Event(Event::Beam(_) | Event::Spindle(_)) => Some(None),
        _ => None,
    });
    steps.extend(last.flatten().map(Step::Event));
    let layers = program.layers.iter().copied();
    let layers = layers.take_while(|first| *first < steps.len()).collect();
    Program { steps, layers }
}

impl Session {
    /// The result of [`WriteGcode`] and what [`preview`](Self::preview) returns. Both need the
    /// verified plan, which takes most of the time, so this is almost twice as fast.
    pub fn write_with_preview(&self, plan: PlanId) -> Result<(Gcode, Preview), OperationError> {
        self.write_watched(plan, &())
    }

    /// The same as [`write_with_preview`](Self::write_with_preview), and tells the monitor how far it is.
    pub fn write_watched(
        &self,
        plan: PlanId,
        monitor: &dyn Monitor,
    ) -> Result<(Gcode, Preview), OperationError> {
        let plan = self.find_plan(plan)?;
        let verified = plan.verify(&self.tolerance, monitor)?;
        let (gcode, lines) = gcode(plan, &verified, &self.tolerance)?;
        let preview = Preview::new(&verified, plan, &lines, &self.tolerance);
        Ok((gcode, preview))
    }

    /// What a plan does before the first of the problems that made it [`Unsafe`](OperationError::Unsafe), to show the
    /// user where it fails. This part is verified like any other program, but nothing writes it as G-code. `None` if
    /// nothing moves before that, or if the problems are not about a step.
    pub fn preview_until_problem(
        &self,
        plan: PlanId,
        problems: &[Problem],
        monitor: &dyn Monitor,
    ) -> Result<Option<(Report, Preview)>, OperationError> {
        /// Some problems are only looked for when there are no others.
        const ATTEMPTS: usize = 4;
        let first = |problems: &[Problem]| problems.iter().filter_map(Problem::first_step).min();
        let mut plan = self.find_plan(plan)?.clone();
        let mut end = first(problems);
        for attempt in 0..ATTEMPTS {
            let Some(step) = end.filter(|step| *step < plan.program.steps.len()) else {
                break;
            };
            plan.program = until(&plan.program, step);
            let own = Portion::step(monitor, attempt, ATTEMPTS);
            match plan.verify(&self.tolerance, &own) {
                Ok(verified) => {
                    let mut preview = Preview::new(&verified, &plan, &[], &self.tolerance);
                    let turned = preview.turned.as_mut();
                    if let Some(wanted) = turned.and_then(Turned::wanted_mut) {
                        wanted.without_outer();
                    }
                    // Without the layers that it does not reach.
                    let count = preview.layers.partition_point(|end| *end < preview.len());
                    preview.layers.truncate(count + 1);
                    let report = report(&verified, &plan);
                    return Ok((!preview.is_empty()).then_some((report, preview)));
                }
                Err(OperationError::Unsafe(problems)) => end = first(&problems),
                Err(error) => return Err(error),
            }
        }
        Ok(None)
    }
}

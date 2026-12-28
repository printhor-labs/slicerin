//! From a program to what a machine reads.

use std::f64::consts::FRAC_PI_4;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::Monitor;
use slicerin_cam::settings::Controller;
use slicerin_fdm::Firmware;
use slicerin_gcode::{Dialect, Retraction, write_with_lines};
use slicerin_kernel::Tolerance;
use slicerin_motion::{Role, Verified};

use super::{Effect, Operation, PlanId};
use crate::error::OperationError;
use crate::milled::{Difference, difference};
use crate::session::{Plan, Session};
use crate::settings::Profile;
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
    let settings = slicerin_gcode::Settings {
        dialect,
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
}

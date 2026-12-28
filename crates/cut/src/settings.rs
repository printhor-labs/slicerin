//! What the user decides. Every name says its unit.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::settings::{Controller, InvalidSetting, check};
use slicerin_kernel::{Bounds3, MotionLimits, Point3, Vec3};
use slicerin_motion::{Head, Machine};

/// Everything that a cut with a laser depends on, apart from the part.
///
/// Values that are missing when it is read get their default. Unknown names are an error.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CutSettings {
    /// The laser.
    pub machine: LaserMachine,
    /// The sheet, and what the beam needs for it.
    pub material: SheetSettings,
    /// How to cut.
    pub process: CutProcess,
}

/// A laser that moves along X and Y. The origin is at the front left of the bed, and Z = 0 is where
/// the beam is in focus on the sheet.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct LaserMachine {
    /// Size of the bed along X, in mm.
    pub bed_width_mm: f64,
    /// Size of the bed along Y, in mm.
    pub bed_depth_mm: f64,
    /// Largest speed along X and along Y, in mm/s.
    pub max_speed_xy_mm_s: f64,
    /// Largest speed along Z, in mm/s. It only matters if the focus goes down with each pass.
    pub max_speed_z_mm_s: f64,
    /// Largest acceleration, in mm/s².
    pub max_acceleration_mm_s2: f64,
    /// Largest change of the acceleration, in mm/s³: the limit of an S-curve, which is M800 J in Printhor. Zero if the
    /// machine has no such limit. Only the estimated time depends on it, so set the value of the machine.
    pub max_jerk_mm_s3: f64,
    /// The program that runs in the machine.
    pub controller: Controller,
    /// The number that means full power for the controller: the setting `$30` of GRBL.
    pub full_power: f64,
    /// Whether the controller understands arcs (G2 and G3).
    pub arcs: bool,
}

/// The sheet, and the power and speed that it needs. Try them on a piece that is left over.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct SheetSettings {
    /// Width of the cut, in mm. The outline moves by half of it, so that the part has its size.
    pub kerf_width_mm: f64,
    /// Power to cut through, from 0 to 1.
    pub cut_power: f64,
    /// Speed to cut through, in mm/s.
    pub cut_speed_mm_s: f64,
    /// How often the beam follows each outline to cut through.
    pub cut_passes: u32,
    /// How much the focus goes down after each pass, in mm. Zero for a laser without a Z axis.
    pub pass_depth_mm: f64,
    /// Power to engrave areas, from 0 to 1.
    pub engrave_power: f64,
    /// Speed to engrave areas, in mm/s.
    pub engrave_speed_mm_s: f64,
    /// Power to draw lines on the surface, from 0 to 1.
    pub score_power: f64,
    /// Speed to draw lines on the surface, in mm/s.
    pub score_speed_mm_s: f64,
    /// Whether air blows on the cut. It keeps the lens clean and the flames small.
    pub air_assist: bool,
}

/// What happens with areas of a drawing that have a colour inside.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Filled {
    /// Their outline is cut, like that of all others.
    #[default]
    Cut,
    /// They are filled with lines, and not cut.
    Engrave,
}

/// How to cut.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CutProcess {
    /// What happens with areas of a drawing that have a colour inside.
    pub filled: Filled,
    /// Radius of the arc on which the beam arrives at an outline and leaves it, in mm. So the hole
    /// where it begins is in the waste. It is smaller at outlines of less than twenty times its size.
    /// Zero for none.
    pub lead_radius_mm: f64,
    /// Number of bridges that hold each part in the sheet.
    pub tabs: u32,
    /// Width of each bridge, in mm.
    pub tab_width_mm: f64,
    /// Distance between the lines that fill an area, in mm.
    pub line_spacing_mm: f64,
    /// Angle of the lines that fill an area, in degrees.
    pub line_angle_deg: f64,
    /// Speed between cuts, in mm/s.
    pub travel_speed_mm_s: f64,
}

impl Default for LaserMachine {
    /// A desktop laser with a diode.
    fn default() -> Self {
        Self {
            bed_width_mm: 400.0,
            bed_depth_mm: 400.0,
            max_speed_xy_mm_s: 150.0,
            max_speed_z_mm_s: 5.0,
            max_acceleration_mm_s2: 1000.0,
            max_jerk_mm_s3: 0.0,
            controller: Controller::Grbl,
            full_power: 1000.0,
            arcs: true,
        }
    }
}

impl Default for SheetSettings {
    /// Plywood of 3 mm for a diode of 10 W.
    fn default() -> Self {
        Self {
            kerf_width_mm: 0.15,
            cut_power: 1.0,
            cut_speed_mm_s: 5.0,
            cut_passes: 1,
            pass_depth_mm: 0.0,
            engrave_power: 0.3,
            engrave_speed_mm_s: 50.0,
            score_power: 0.3,
            score_speed_mm_s: 25.0,
            air_assist: true,
        }
    }
}

impl Default for CutProcess {
    fn default() -> Self {
        Self {
            filled: Filled::Cut,
            lead_radius_mm: 1.0,
            tabs: 0,
            tab_width_mm: 0.5,
            line_spacing_mm: 0.1,
            line_angle_deg: 0.0,
            travel_speed_mm_s: 100.0,
        }
    }
}

impl CutSettings {
    /// Checks that all values can be used, and returns those that cannot.
    pub fn validate(&self) -> Result<(), Vec<InvalidSetting>> {
        const LARGE: f64 = 10_000.0;
        let (machine, sheet, process) = (&self.machine, &self.material, &self.process);
        #[rustfmt::skip]
        let checks = [
            ("laser.machine.bed_width_mm", machine.bed_width_mm, 1.0, LARGE),
            ("laser.machine.bed_depth_mm", machine.bed_depth_mm, 1.0, LARGE),
            ("laser.machine.max_speed_xy_mm_s", machine.max_speed_xy_mm_s, 0.1, LARGE),
            ("laser.machine.max_speed_z_mm_s", machine.max_speed_z_mm_s, 0.1, LARGE),
            ("laser.machine.max_acceleration_mm_s2", machine.max_acceleration_mm_s2, 1.0, 1e6),
            ("laser.machine.max_jerk_mm_s3", machine.max_jerk_mm_s3, 0.0, 1e9),
            ("laser.machine.full_power", machine.full_power, 1.0, 1e6),
            ("laser.material.kerf_width_mm", sheet.kerf_width_mm, 0.0, 10.0),
            ("laser.material.cut_power", sheet.cut_power, 0.0, 1.0),
            ("laser.material.cut_speed_mm_s", sheet.cut_speed_mm_s, 0.1, LARGE),
            ("laser.material.cut_passes", f64::from(sheet.cut_passes), 1.0, 100.0),
            ("laser.material.pass_depth_mm", sheet.pass_depth_mm, 0.0, 10.0),
            ("laser.material.engrave_power", sheet.engrave_power, 0.0, 1.0),
            ("laser.material.engrave_speed_mm_s", sheet.engrave_speed_mm_s, 0.1, LARGE),
            ("laser.material.score_power", sheet.score_power, 0.0, 1.0),
            ("laser.material.score_speed_mm_s", sheet.score_speed_mm_s, 0.1, LARGE),
            ("laser.process.lead_radius_mm", process.lead_radius_mm, 0.0, 50.0),
            ("laser.process.tabs", f64::from(process.tabs), 0.0, 100.0),
            ("laser.process.tab_width_mm", process.tab_width_mm, 0.0, 100.0),
            ("laser.process.line_spacing_mm", process.line_spacing_mm, 0.02, 100.0),
            ("laser.process.line_angle_deg", process.line_angle_deg, -360.0, 360.0),
            ("laser.process.travel_speed_mm_s", process.travel_speed_mm_s, 0.1, LARGE),
        ];
        check(checks)
    }

    /// The machine, for [`verify`](slicerin_motion::verify()).
    pub fn machine(&self) -> Machine {
        let machine = &self.machine;
        let lowest = f64::from(self.material.cut_passes) * self.material.pass_depth_mm;
        let corner = |x: f64, y: f64, z: f64| Bounds3::from_point(Point3::new(x, y, z));
        let (speed, acceleration) = (machine.max_speed_xy_mm_s, machine.max_acceleration_mm_s2);
        let jerk = machine.controller.planned_jerk(machine.max_jerk_mm_s3);
        Machine {
            work_area: corner(0.0, 0.0, -lowest).union(corner(
                machine.bed_width_mm,
                machine.bed_depth_mm,
                0.0,
            )),
            motion: MotionLimits {
                speed: Vec3::new(speed, speed, machine.max_speed_z_mm_s),
                acceleration: Vec3::new(acceleration, acceleration, acceleration),
                jerk: Vec3::new(jerk, jerk, jerk),
                deviation: 0.02,
            },
            head: Head::Laser,
        }
    }
}

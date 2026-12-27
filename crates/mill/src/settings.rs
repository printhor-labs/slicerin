//! What the user decides. Every name says its unit.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::settings::{InvalidSetting, check};
use slicerin_kernel::{Cutter, MotionLimits, Vec3};
use slicerin_motion::Tool;

/// Everything that milling depends on, apart from the part.
///
/// Values that are missing when it is read get their default. Unknown names are an error.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct MillSettings {
    /// The milling machine.
    pub machine: MillMachine,
    /// The material before milling.
    pub stock: StockSettings,
    /// The cutter that removes most of the material.
    pub cutter: CutterSettings,
    /// The cutter for the final surface. It is only used if the process has a finish.
    pub finisher: FinisherSettings,
    /// The drill, for vertical holes with its diameter.
    pub drill: DrillSettings,
    /// How to mill.
    pub process: MillProcess,
}

/// Where the coordinates of the G-code begin. The user sets the origin of the machine there. Z = 0 is
/// always the top of the material.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum WorkOrigin {
    /// The front left corner of the material.
    #[default]
    StockCorner,
    /// The middle of the material.
    StockCenter,
    /// The front left corner of the bed.
    Bed,
}

/// A milling machine with three axes.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct MillMachine {
    /// Size of the bed along X, in mm.
    pub bed_width_mm: f64,
    /// Size of the bed along Y, in mm.
    pub bed_depth_mm: f64,
    /// How far the spindle moves along Z, in mm.
    pub max_height_mm: f64,
    /// Largest speed along X and along Y, in mm/s.
    pub max_speed_xy_mm_s: f64,
    /// Largest speed along Z, in mm/s.
    pub max_speed_z_mm_s: f64,
    /// Largest acceleration, in mm/s².
    pub max_acceleration_mm_s2: f64,
    /// Highest speed of the spindle, in turns per minute.
    pub max_spindle_rpm: f64,
    /// How long the machine waits until the spindle has its speed, in seconds.
    pub spindle_start_s: f64,
    /// Whether the machine changes its tools by itself (M6). Otherwise it stops and waits.
    pub tool_changer: bool,
    /// Whether to turn the coolant or the air on (M8).
    pub coolant: bool,
    /// Whether the controller understands arcs (G2 and G3).
    pub arcs: bool,
    /// Where the coordinates of the G-code begin.
    pub origin: WorkOrigin,
}

/// The block or board that the part is milled from. Its thickness is that of the highest part and the
/// margin above it.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct StockSettings {
    /// How much material there is at each side of the parts, in mm.
    pub side_margin_mm: f64,
    /// How much material there is above the highest part, in mm. It is removed.
    pub top_margin_mm: f64,
}

/// A cutter, and how fast it goes through the material.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct CutterSettings {
    /// Its number in the machine.
    pub number: u32,
    /// Its diameter, in mm.
    pub diameter_mm: f64,
    /// Radius of its edge, in mm: zero for a flat end, half of the diameter for a ball.
    pub corner_radius_mm: f64,
    /// Length of the part that cuts, in mm.
    pub cutting_length_mm: f64,
    /// How far it sticks out of its holder, in mm.
    pub length_mm: f64,
    /// Diameter of the holder, in mm.
    pub holder_diameter_mm: f64,
    /// Speed of the spindle, in turns per minute.
    pub spindle_rpm: f64,
    /// Speed through the material, in mm/s.
    pub feed_mm_s: f64,
    /// Speed downwards into the material, in mm/s.
    pub plunge_mm_s: f64,
    /// How deep each pass goes, in mm.
    pub step_down_mm: f64,
    /// Distance between two passes side by side, as a fraction of the diameter. With at most 0.5
    /// nothing is left between them.
    pub step_over: f64,
}

/// The cutter for the final surface.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct FinisherSettings {
    /// Its number in the machine.
    pub number: u32,
    /// Its diameter, in mm.
    pub diameter_mm: f64,
    /// Radius of its edge, in mm: zero for a flat end, half of the diameter for a ball.
    pub corner_radius_mm: f64,
    /// Length of the part that cuts, in mm.
    pub cutting_length_mm: f64,
    /// How far it sticks out of its holder, in mm.
    pub length_mm: f64,
    /// Diameter of the holder, in mm.
    pub holder_diameter_mm: f64,
    /// Speed of the spindle, in turns per minute.
    pub spindle_rpm: f64,
    /// Speed through the material, in mm/s.
    pub feed_mm_s: f64,
    /// Speed downwards into the material, in mm/s.
    pub plunge_mm_s: f64,
}

/// The drill.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DrillSettings {
    /// Whether vertical holes with the diameter of the drill are drilled. The others are milled.
    pub is_used: bool,
    /// Its number in the machine.
    pub number: u32,
    /// Its diameter, in mm.
    pub diameter_mm: f64,
    /// Length of the part that cuts, in mm.
    pub cutting_length_mm: f64,
    /// How far it sticks out of its holder, in mm.
    pub length_mm: f64,
    /// Diameter of the holder, in mm.
    pub holder_diameter_mm: f64,
    /// Speed of the spindle, in turns per minute.
    pub spindle_rpm: f64,
    /// Speed downwards, in mm/s.
    pub plunge_mm_s: f64,
    /// How deep it goes before it comes up to clear the hole, in mm.
    pub peck_mm: f64,
}

/// How the final surface is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FinishPattern {
    /// It is what the first cutter leaves. This is right for plates with vertical walls.
    #[default]
    None,
    /// Lines at the same height around the part, for steep walls.
    Waterline,
    /// Parallel lines that go up and down over the part, for gentle slopes.
    Parallel,
    /// Both.
    Both,
}

/// How to mill.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct MillProcess {
    /// How far above the material the tool travels, in mm.
    pub clearance_mm: f64,
    /// Angle at which the cutter goes down into the material along its way, in degrees.
    pub ramp_angle_deg: f64,
    /// Whether to climb mill: each tooth starts where the chip is thickest, which gives a cleaner
    /// wall. Without it, the cutter goes the other way around, which is better for a machine with play
    /// in its axes.
    pub climb: bool,
    /// How much deeper than the part the last pass goes, in mm, so that it comes free. Something that
    /// may be damaged must be below.
    pub through_mm: f64,
    /// Number of bridges that hold each part.
    pub tabs: u32,
    /// Width of each bridge, in mm.
    pub tab_width_mm: f64,
    /// Height of each bridge, in mm.
    pub tab_height_mm: f64,
    /// How the final surface is made.
    pub finish: FinishPattern,
    /// How much material the first cutter leaves on the walls for the finish, in mm.
    pub allowance_mm: f64,
    /// Height of the ridges between two lines of the finish, in mm.
    pub scallop_mm: f64,
}

impl Default for MillMachine {
    /// A small router for wood, plastic and aluminium.
    fn default() -> Self {
        Self {
            bed_width_mm: 300.0,
            bed_depth_mm: 300.0,
            max_height_mm: 80.0,
            max_speed_xy_mm_s: 50.0,
            max_speed_z_mm_s: 15.0,
            max_acceleration_mm_s2: 200.0,
            max_spindle_rpm: 24_000.0,
            spindle_start_s: 3.0,
            tool_changer: false,
            coolant: false,
            arcs: true,
            origin: WorkOrigin::StockCorner,
        }
    }
}

impl Default for StockSettings {
    fn default() -> Self {
        Self {
            side_margin_mm: 10.0,
            top_margin_mm: 0.0,
        }
    }
}

impl Default for CutterSettings {
    /// A cutter with two edges in wood or plastic.
    fn default() -> Self {
        Self {
            number: 1,
            diameter_mm: 6.0,
            corner_radius_mm: 0.0,
            cutting_length_mm: 22.0,
            length_mm: 35.0,
            holder_diameter_mm: 40.0,
            spindle_rpm: 16_000.0,
            feed_mm_s: 20.0,
            plunge_mm_s: 5.0,
            step_down_mm: 2.0,
            step_over: 0.4,
        }
    }
}

impl Default for FinisherSettings {
    /// A ball.
    fn default() -> Self {
        Self {
            number: 2,
            diameter_mm: 6.0,
            corner_radius_mm: 3.0,
            cutting_length_mm: 22.0,
            length_mm: 35.0,
            holder_diameter_mm: 40.0,
            spindle_rpm: 18_000.0,
            feed_mm_s: 25.0,
            plunge_mm_s: 5.0,
        }
    }
}

impl Default for DrillSettings {
    fn default() -> Self {
        Self {
            is_used: false,
            number: 3,
            diameter_mm: 3.0,
            cutting_length_mm: 30.0,
            length_mm: 40.0,
            holder_diameter_mm: 40.0,
            spindle_rpm: 6_000.0,
            plunge_mm_s: 2.0,
            peck_mm: 3.0,
        }
    }
}

impl Default for MillProcess {
    fn default() -> Self {
        Self {
            clearance_mm: 5.0,
            ramp_angle_deg: 5.0,
            climb: true,
            through_mm: 0.2,
            tabs: 4,
            tab_width_mm: 5.0,
            tab_height_mm: 1.5,
            finish: FinishPattern::None,
            allowance_mm: 0.3,
            scallop_mm: 0.02,
        }
    }
}

/// A tool of these sizes. The values must be valid.
fn tool(number: u32, [diameter, corner]: [f64; 2], [cutting, length, holder]: [f64; 3]) -> Tool {
    let flat = || Cutter::new(1.0, 0.0);
    let cutter = Cutter::new(diameter / 2.0, corner.min(diameter / 2.0)).or_else(flat);
    Tool {
        number,
        cutter: cutter.unwrap_or_else(|| unreachable!("a flat cutter of 1 mm is possible")),
        cutting_length: cutting,
        length,
        holder_radius: holder / 2.0,
    }
}

impl CutterSettings {
    pub(crate) fn tool(&self) -> Tool {
        tool(
            self.number,
            [self.diameter_mm, self.corner_radius_mm],
            [
                self.cutting_length_mm,
                self.length_mm,
                self.holder_diameter_mm,
            ],
        )
    }
}

impl FinisherSettings {
    pub(crate) fn tool(&self) -> Tool {
        tool(
            self.number,
            [self.diameter_mm, self.corner_radius_mm],
            [
                self.cutting_length_mm,
                self.length_mm,
                self.holder_diameter_mm,
            ],
        )
    }
}

impl DrillSettings {
    pub(crate) fn tool(&self) -> Tool {
        tool(
            self.number,
            [self.diameter_mm, 0.0],
            [
                self.cutting_length_mm,
                self.length_mm,
                self.holder_diameter_mm,
            ],
        )
    }
}

impl MillSettings {
    /// Checks that all values can be used, and returns those that cannot.
    pub fn validate(&self) -> Result<(), Vec<InvalidSetting>> {
        const LARGE: f64 = 10_000.0;
        let (machine, stock, process) = (&self.machine, &self.stock, &self.process);
        let (cutter, finisher, drill) = (&self.cutter, &self.finisher, &self.drill);
        let fastest = machine.max_spindle_rpm.clamp(1.0, 1e6);
        let half = |diameter: f64| (diameter / 2.0).max(0.0);
        #[rustfmt::skip]
        let checks = [
            ("mill.machine.bed_width_mm", machine.bed_width_mm, 1.0, LARGE),
            ("mill.machine.bed_depth_mm", machine.bed_depth_mm, 1.0, LARGE),
            ("mill.machine.max_height_mm", machine.max_height_mm, 1.0, LARGE),
            ("mill.machine.max_speed_xy_mm_s", machine.max_speed_xy_mm_s, 0.1, LARGE),
            ("mill.machine.max_speed_z_mm_s", machine.max_speed_z_mm_s, 0.1, LARGE),
            ("mill.machine.max_acceleration_mm_s2", machine.max_acceleration_mm_s2, 1.0, 1e6),
            ("mill.machine.max_spindle_rpm", machine.max_spindle_rpm, 1.0, 1e6),
            ("mill.machine.spindle_start_s", machine.spindle_start_s, 0.0, 600.0),
            ("mill.stock.side_margin_mm", stock.side_margin_mm, 0.0, LARGE),
            ("mill.stock.top_margin_mm", stock.top_margin_mm, 0.0, 1000.0),
            ("mill.cutter.diameter_mm", cutter.diameter_mm, 0.2, 100.0),
            ("mill.cutter.corner_radius_mm", cutter.corner_radius_mm, 0.0, half(cutter.diameter_mm)),
            ("mill.cutter.cutting_length_mm", cutter.cutting_length_mm, 0.1, 500.0),
            ("mill.cutter.length_mm", cutter.length_mm, cutter.cutting_length_mm.max(0.1), 1000.0),
            ("mill.cutter.holder_diameter_mm", cutter.holder_diameter_mm, 1.0, 500.0),
            ("mill.cutter.spindle_rpm", cutter.spindle_rpm, 1.0, fastest),
            ("mill.cutter.feed_mm_s", cutter.feed_mm_s, 0.01, 1000.0),
            ("mill.cutter.plunge_mm_s", cutter.plunge_mm_s, 0.01, 1000.0),
            ("mill.cutter.step_down_mm", cutter.step_down_mm, 0.01, 100.0),
            ("mill.cutter.step_over", cutter.step_over, 0.01, 0.5),
            ("mill.finisher.diameter_mm", finisher.diameter_mm, 0.2, 100.0),
            ("mill.finisher.corner_radius_mm", finisher.corner_radius_mm, 0.0, half(finisher.diameter_mm)),
            ("mill.finisher.cutting_length_mm", finisher.cutting_length_mm, 0.1, 500.0),
            ("mill.finisher.length_mm", finisher.length_mm, finisher.cutting_length_mm.max(0.1), 1000.0),
            ("mill.finisher.holder_diameter_mm", finisher.holder_diameter_mm, 1.0, 500.0),
            ("mill.finisher.spindle_rpm", finisher.spindle_rpm, 1.0, fastest),
            ("mill.finisher.feed_mm_s", finisher.feed_mm_s, 0.01, 1000.0),
            ("mill.finisher.plunge_mm_s", finisher.plunge_mm_s, 0.01, 1000.0),
            ("mill.drill.diameter_mm", drill.diameter_mm, 0.2, 100.0),
            ("mill.drill.cutting_length_mm", drill.cutting_length_mm, 0.1, 500.0),
            ("mill.drill.length_mm", drill.length_mm, drill.cutting_length_mm.max(0.1), 1000.0),
            ("mill.drill.holder_diameter_mm", drill.holder_diameter_mm, 1.0, 500.0),
            ("mill.drill.spindle_rpm", drill.spindle_rpm, 1.0, fastest),
            ("mill.drill.plunge_mm_s", drill.plunge_mm_s, 0.01, 1000.0),
            ("mill.drill.peck_mm", drill.peck_mm, 0.1, 500.0),
            ("mill.process.clearance_mm", process.clearance_mm, 0.5, 500.0),
            ("mill.process.ramp_angle_deg", process.ramp_angle_deg, 0.5, 45.0),
            ("mill.process.through_mm", process.through_mm, 0.0, 10.0),
            ("mill.process.tabs", f64::from(process.tabs), 0.0, 100.0),
            ("mill.process.tab_width_mm", process.tab_width_mm, 0.1, 100.0),
            ("mill.process.tab_height_mm", process.tab_height_mm, 0.1, 100.0),
            ("mill.process.allowance_mm", process.allowance_mm, 0.0, 10.0),
            ("mill.process.scallop_mm", process.scallop_mm, 0.001, 1.0),
        ];
        check(checks)
    }

    pub(crate) fn limits(&self) -> MotionLimits {
        let machine = &self.machine;
        let (speed, acceleration) = (machine.max_speed_xy_mm_s, machine.max_acceleration_mm_s2);
        MotionLimits {
            speed: Vec3::new(speed, speed, machine.max_speed_z_mm_s),
            acceleration: Vec3::new(acceleration, acceleration, acceleration),
            deviation: 0.01,
        }
    }
}

//! What the user decides. Every name says its unit.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::settings::{Controller, InvalidSetting, check};
use slicerin_kernel::{Cutter, HeadAxes, MotionLimits, Point3, RotaryAxis, RotaryTable, Vec3};
use slicerin_motion::{Counted, Nose, Ram, RotaryLimits, Tilt, Tool, Turn, TurnedAxes};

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
    /// The axes that turn the material, to mill several sides.
    pub rotary: RotarySettings,
}

/// The rotary axes of a machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RotaryAxes {
    /// None. The part is only milled from above.
    #[default]
    None,
    /// A chuck that turns about X. It holds the material at its left end, and reaches the sides that are
    /// around X.
    A,
    /// A table that turns about Z (C), on a cradle that tilts about X (A).
    Ac,
    /// A table that turns about Z (C), on a cradle that tilts about Y (B).
    Bc,
}

/// Which part of the machine has the rotary axes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum RotaryPlace {
    /// All of them are under the material. The spindle always points down.
    #[default]
    Table,
    /// The head tilts the spindle with the first axis (A or B), and the material stands on a table that turns (C).
    HeadAndTable,
    /// The head tilts the spindle and turns it (C). The material does not move.
    Head,
}

/// How the material is turned to mill it from several sides. The program finds the sides by itself. The
/// axes stand still while the tool cuts, except with the finish `leaning`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct RotarySettings {
    /// The rotary axes of the machine. With any, the G-code has its origin where they meet, and the
    /// middle of the material must be there too: on the axis of the chuck, or above the middle of the
    /// table.
    pub axes: RotaryAxes,
    /// Which part of the machine has these axes. A head needs two axes, `ac` or `bc`. With a head, the origin of the
    /// G-code is on the surface of the table, at the axis on which it turns or, if it does not turn, below the middle of
    /// the material. It counts for the tip of the tool while the head is upright.
    pub place: RotaryPlace,
    /// How far the axis that tilts the head is above the lower end of the holder of the tool, in mm. Measure it: an
    /// error here moves the tip as soon as the head tilts. It only matters for a head.
    pub pivot_mm: f64,
    /// Diameter of the part of the head above the pivot, which carries the rest and does not tilt, in mm. With it, the
    /// program is refused if that part would hit the material or the table. Zero if you do not know it; then it is not
    /// checked. It only matters for a head.
    pub ram_diameter_mm: f64,
    /// How far the lower end of that part is above the pivot, in mm. Negative if it is below.
    pub ram_height_mm: f64,
    /// The most sides that are milled, with the one that is up at first.
    pub max_sides: u32,
    /// Largest angle to which the cradle or the head tilts, in degrees. A cradle only tilts to one side, a head to both.
    pub max_tilt_deg: f64,
    /// How far the surface of the table is above the axis of the cradle, in mm. Negative if it is below. It does not
    /// matter for a head.
    pub table_height_mm: f64,
    /// Diameter of the table or of the chuck, in mm. No tool may touch it. A head that tilts comes close to the table,
    /// so a table that does not turn must count with all of its width.
    pub holder_diameter_mm: f64,
    /// How much material there is between the part and the table or the chuck, in mm. It stays, and holds
    /// the part; cut it off at the end.
    pub foot_mm: f64,
    /// How many full turns the table, the chuck or the axis C of the head can make from its start in each direction. After these it
    /// has to turn back. It only matters if the axes turn while the tool cuts.
    pub max_turns: u32,
    /// Highest speed of the first axis, the cradle, the chuck or the tilt of the head, in degrees each second.
    pub first_speed_deg_s: f64,
    /// Highest speed of the axis C, in degrees each second.
    pub table_speed_deg_s: f64,
    /// Highest acceleration of the rotary axes, in degrees each second squared.
    pub acceleration_deg_s2: f64,
    /// Largest change of the acceleration of the rotary axes, in degrees each second cubed. Zero if the machine has no
    /// such limit. Only the estimated time depends on it.
    pub jerk_deg_s3: f64,
    /// Whether the first axis turns the other way. Without it, a positive angle turns the material, or the head if it
    /// has this axis, counter-clockwise when the axis points at you.
    pub reverse_first: bool,
    /// Whether the axis C turns the other way.
    pub reverse_table: bool,
}

/// Where the coordinates of the G-code begin. The user sets the origin of the machine there. Z = 0 is
/// the top of the material. With rotary axes this does not count: the origin is where they meet.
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
    /// Largest change of the acceleration, in mm/s³: the limit of an S-curve, which is M800 J in Printhor. Zero if the
    /// machine has no such limit. Only the estimated time depends on it, so set the value of the machine.
    pub max_jerk_mm_s3: f64,
    /// The program that runs in the machine.
    pub controller: Controller,
    /// Highest speed of the spindle, in turns per minute.
    pub max_spindle_rpm: f64,
    /// How long the machine waits until the spindle has its speed, in seconds.
    pub spindle_start_s: f64,
    /// Diameter of the wide part of the spindle above the holder, with all that moves with it, in mm. With it, the
    /// program is refused if that part would hit something. Zero if you do not know it; then it is not checked.
    pub head_diameter_mm: f64,
    /// How far that part is above the lower end of the holder, in mm.
    pub head_height_mm: f64,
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

/// How the material inside an area is removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ClearingPattern {
    /// Lines at a constant distance. The first one and the corners load the whole cutter.
    #[default]
    Rings,
    /// The cutter always turns so that no more of it is in the material than on a straight line with this
    /// step over. This allows deeper passes. Slots about as wide as the cutter still load all of it.
    Adaptive,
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
    /// Lines around the part, also below overhangs, while the rotary axes turn all the time and the tool
    /// leans away from the wall. It needs rotary axes and a finisher with a ball end. Next to the foot, a strip
    /// as high as the radius of the ball keeps the allowance.
    Leaning,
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
    /// How the material inside an area is removed.
    pub clearing: ClearingPattern,
    /// How the final surface is made.
    pub finish: FinishPattern,
    /// How much material the first cutter leaves on the walls for the finish, in mm.
    pub allowance_mm: f64,
    /// Height of the ridges between two lines of the finish, in mm.
    pub scallop_mm: f64,
    /// Smallest angle between the tool and the surface normal for the finish `leaning`, in degrees. The tip
    /// of a ball does not turn fast enough to cut.
    pub lead_angle_deg: f64,
}

impl MillMachine {
    /// The spindle above the holder, if its size is known.
    pub(crate) fn nose(&self) -> Option<Nose> {
        (self.head_diameter_mm > 0.0).then(|| Nose {
            radius: self.head_diameter_mm / 2.0,
            height: self.head_height_mm,
        })
    }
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
            max_jerk_mm_s3: 0.0,
            controller: Controller::Grbl,
            max_spindle_rpm: 24_000.0,
            spindle_start_s: 3.0,
            head_diameter_mm: 0.0,
            head_height_mm: 30.0,
            tool_changer: false,
            coolant: false,
            arcs: true,
            origin: WorkOrigin::StockCorner,
        }
    }
}

impl Default for RotarySettings {
    fn default() -> Self {
        Self {
            axes: RotaryAxes::None,
            place: RotaryPlace::Table,
            pivot_mm: 150.0,
            ram_diameter_mm: 0.0,
            ram_height_mm: 0.0,
            max_sides: 6,
            max_tilt_deg: 110.0,
            table_height_mm: 0.0,
            holder_diameter_mm: 80.0,
            foot_mm: 15.0,
            max_turns: 1,
            first_speed_deg_s: 30.0,
            table_speed_deg_s: 60.0,
            acceleration_deg_s2: 300.0,
            jerk_deg_s3: 0.0,
            reverse_first: false,
            reverse_table: false,
        }
    }
}

impl RotarySettings {
    /// Which axes a head has, or `None` if they are all under the material.
    pub(crate) fn head(&self) -> Option<HeadAxes> {
        match self.place {
            RotaryPlace::Table => None,
            RotaryPlace::HeadAndTable => Some(HeadAxes::First),
            RotaryPlace::Head => Some(HeadAxes::All),
        }
    }

    /// The part of the head that does not tilt, if there is one and its size is known.
    pub(crate) fn ram(&self) -> Option<Ram> {
        (self.head().is_some() && self.ram_diameter_mm > 0.0).then(|| Ram {
            radius: self.ram_diameter_mm / 2.0,
            height: self.ram_height_mm,
        })
    }

    /// How the controller counts the angles, for A, B and C. An axis in the head turns the other way, because the plan
    /// turns the material below a tool that stands still.
    pub(crate) fn counted(&self) -> [Option<Counted>; 3] {
        let of = |angle, is_reversed| Some(Counted { angle, is_reversed });
        let is_in_head = [self.head().is_some(), self.head() == Some(HeadAxes::All)];
        let first = of(0, self.reverse_first != is_in_head[0]);
        let second = of(1, self.reverse_table != is_in_head[1]);
        match self.axes {
            RotaryAxes::None => [None; 3],
            RotaryAxes::A => [first, None, None],
            RotaryAxes::Ac => [first, None, second],
            RotaryAxes::Bc => [None, first, second],
        }
    }

    /// The axes with their limits, or `None` without any.
    pub(crate) fn table(&self) -> Option<RotaryTable> {
        self.table_with(f64::from(self.max_turns))
    }

    /// The same axes, but the table or the chuck goes on without an end.
    pub(crate) fn endless_table(&self) -> Option<RotaryTable> {
        self.table_with(1e4)
    }

    fn table_with(&self, turns: f64) -> Option<RotaryTable> {
        let turning = [-360.0 * turns, 360.0 * turns].map(f64::to_radians);
        let most = self.max_tilt_deg.to_radians();
        let tilting = [if self.head().is_some() { -most } else { 0.0 }, most];
        let double = |tilt: Vec3| {
            let axes = [
                RotaryAxis::new(tilt, tilting)?,
                RotaryAxis::new(Vec3::Z, turning)?,
            ];
            Some(RotaryTable::Double(axes))
        };
        match self.axes {
            RotaryAxes::None => None,
            RotaryAxes::A => RotaryAxis::new(Vec3::X, turning).map(RotaryTable::Single),
            RotaryAxes::Ac => double(Vec3::X),
            RotaryAxes::Bc => double(Vec3::Y),
        }
    }

    /// The position of the axes that turns a direction up. The angles are rounded to what the G-code
    /// has, and the position is that of the rounded ones.
    pub(crate) fn turn_for(
        &self,
        table: &RotaryTable,
        direction: Vec3,
        center: Point3,
    ) -> Option<Turn> {
        let degrees = table.angles_for(direction).first()?.map(|angle| {
            // Without a negative zero.
            (angle.to_degrees() * 1000.0).round() / 1000.0 + 0.0
        });
        if self.axes == RotaryAxes::None {
            return None;
        }
        let angles = degrees.map(f64::to_radians);
        let written = |counted: Counted| {
            let angle = degrees[counted.angle];
            if counted.is_reversed {
                0.0 - angle
            } else {
                angle
            }
        };
        Some(Turn {
            angles: self.counted().map(|counted| counted.map(written)),
            axes: Some(TurnedAxes {
                table: *table,
                angles,
            }),
            tilt: self.head().map(|axes| Tilt {
                axes,
                to_holder: self.pivot_mm,
                ram: self.ram(),
            }),
            rotation: table.rotation(angles),
            center,
        })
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
            clearing: ClearingPattern::Rings,
            finish: FinishPattern::None,
            allowance_mm: 0.3,
            scallop_mm: 0.02,
            lead_angle_deg: 15.0,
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
        let rotary = &self.rotary;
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
            ("mill.machine.max_jerk_mm_s3", machine.max_jerk_mm_s3, 0.0, 1e9),
            ("mill.machine.max_spindle_rpm", machine.max_spindle_rpm, 1.0, 1e6),
            ("mill.machine.spindle_start_s", machine.spindle_start_s, 0.0, 600.0),
            ("mill.machine.head_diameter_mm", machine.head_diameter_mm, 0.0, 1000.0),
            ("mill.machine.head_height_mm", machine.head_height_mm, 0.0, 1000.0),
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
            ("mill.rotary.pivot_mm", rotary.pivot_mm, 0.0, 2000.0),
            ("mill.rotary.ram_diameter_mm", rotary.ram_diameter_mm, 0.0, 2000.0),
            ("mill.rotary.ram_height_mm", rotary.ram_height_mm, -1000.0, 1000.0),
            ("mill.rotary.max_sides", f64::from(rotary.max_sides), 1.0, 40.0),
            ("mill.rotary.max_tilt_deg", rotary.max_tilt_deg, 0.0, 180.0),
            ("mill.rotary.table_height_mm", rotary.table_height_mm, -1000.0, 1000.0),
            ("mill.rotary.holder_diameter_mm", rotary.holder_diameter_mm, 1.0, 2000.0),
            ("mill.rotary.foot_mm", rotary.foot_mm, 1.0, 500.0),
            ("mill.rotary.max_turns", f64::from(rotary.max_turns), 1.0, 1000.0),
            ("mill.rotary.first_speed_deg_s", rotary.first_speed_deg_s, 0.1, LARGE),
            ("mill.rotary.table_speed_deg_s", rotary.table_speed_deg_s, 0.1, LARGE),
            ("mill.rotary.acceleration_deg_s2", rotary.acceleration_deg_s2, 1.0, 1e6),
            ("mill.rotary.jerk_deg_s3", rotary.jerk_deg_s3, 0.0, 1e9),
            ("mill.process.lead_angle_deg", process.lead_angle_deg, 0.0, 45.0),
        ];
        check(checks)
    }

    pub(crate) fn rotary_limits(&self) -> RotaryLimits {
        let rotary = &self.rotary;
        let jerk = self.machine.controller.planned_jerk(rotary.jerk_deg_s3);
        RotaryLimits {
            speed: [rotary.first_speed_deg_s, rotary.table_speed_deg_s].map(f64::to_radians),
            acceleration: [rotary.acceleration_deg_s2.to_radians(); 2],
            jerk: [jerk.to_radians(); 2],
        }
    }

    pub(crate) fn limits(&self) -> MotionLimits {
        let machine = &self.machine;
        let (speed, acceleration) = (machine.max_speed_xy_mm_s, machine.max_acceleration_mm_s2);
        let jerk = machine.controller.planned_jerk(machine.max_jerk_mm_s3);
        MotionLimits {
            speed: Vec3::new(speed, speed, machine.max_speed_z_mm_s),
            acceleration: Vec3::new(acceleration, acceleration, acceleration),
            jerk: Vec3::new(jerk, jerk, jerk),
            deviation: 0.01,
        }
    }
}

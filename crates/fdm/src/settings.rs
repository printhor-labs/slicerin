//! What the user decides. Every name says its unit.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::planar::LayerHeights;
use slicerin_cam::settings::{InvalidSetting, planned_jerk};
use slicerin_kernel::{Bounds3, MotionLimits, NozzleShape, Point3, Vec3};
use slicerin_motion::{Head, Machine, PrintHead};

/// Everything that a print depends on, apart from the part.
///
/// Values that are missing when it is read get their default. Unknown names are an error.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct FdmSettings {
    /// The printer.
    pub machine: MachineSettings,
    /// The filament.
    pub material: MaterialSettings,
    /// How to print.
    pub process: ProcessSettings,
}

/// A printer that moves along X, Y and Z. The origin is at the front left of the bed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct MachineSettings {
    /// Size of the bed along X, in mm.
    pub bed_width_mm: f64,
    /// Size of the bed along Y, in mm.
    pub bed_depth_mm: f64,
    /// Largest height of the nozzle above the bed, in mm.
    pub max_height_mm: f64,
    /// Diameter of the hole of the nozzle, in mm.
    pub nozzle_diameter_mm: f64,
    /// Largest speed along X and along Y, in mm/s.
    pub max_speed_xy_mm_s: f64,
    /// Largest speed along Z, in mm/s.
    pub max_speed_z_mm_s: f64,
    /// Largest acceleration along X and along Y, in mm/s².
    pub max_acceleration_xy_mm_s2: f64,
    /// Largest acceleration along Z, in mm/s².
    pub max_acceleration_z_mm_s2: f64,
    /// Largest change of the acceleration along X and along Y, in mm/s³: the limit of an S-curve, which is M800 J in
    /// Printhor. It is not the jerk of M205. Zero if the machine has no such limit. Only the estimated time depends on
    /// it, so set the value of the machine.
    pub max_jerk_xy_mm_s3: f64,
    /// Largest change of the acceleration along Z, in mm/s³. Zero if the machine has no such limit.
    pub max_jerk_z_mm_s3: f64,
    /// How far the nozzle may leave the path at a corner, in mm. Only the estimated time
    /// depends on it, because the controller decides how it moves.
    pub corner_deviation_mm: f64,
    /// Length of filament that is pulled back before a travel, in mm.
    pub retraction_length_mm: f64,
    /// Speed of the filament when it is pulled back, in mm/s.
    pub retraction_speed_mm_s: f64,
    /// Whether the firmware pulls the filament back by itself, `G10` and `G11`. It then uses its own length and speed (`M207`), and
    /// those here only count for the estimated time. The firmware needs this function: without it, some do nothing and others
    /// end the print.
    pub firmware_retraction: bool,
    /// Whether the controller understands arcs, `G2` and `G3`.
    pub arcs: bool,
    /// Whether chains of short movements become cubic Bézier curves, `G5`, in addition to arcs. Only the
    /// firmware Printhor understands them; the others ignore this.
    pub bezier_curves: bool,
    /// Whether the G-code gives the filament as a volume in mm³, and not as a length in mm. It tells the firmware so with
    /// `M200` at the start, and goes back to lengths at the end. Only for the firmware Printhor, which needs its feature
    /// `with-volumetric-extrusion`; the others ignore this.
    pub volumetric_extrusion: bool,
    /// The firmware of the controller, which decides the commands.
    pub firmware: Firmware,
    /// Your own G-code before the print, such as a mesh of the bed. Heating and homing come before it, unless it does
    /// them itself (`M140` or `M190`, `M104` or `M109`, `G28`). Names in braces become values, such as `{bed_temperature}`,
    /// `{first_layer_temperature}`, `{print_height_mm}` or any setting, such as `{bed_width_mm}`. Filament is a length in mm.
    /// Nobody checks it, so try it with care.
    pub start_gcode: String,
    /// Your own G-code after the print, when the nozzle has left the part and before the fan and the heaters turn off. It has the
    /// same names in braces as the one before the print. Nobody checks it, so try it with care.
    pub end_gcode: String,
    /// Diameter of the flat end of the nozzle around its hole, in mm. Only curved layers and
    /// beads that follow the surface need it. The larger it is, the less slope they may have.
    pub nozzle_tip_mm: f64,
    /// Angle of the cone of the nozzle, from side to side, in degrees. Only curved layers and beads that
    /// follow the surface need it.
    pub nozzle_cone_deg: f64,
    /// How far the nozzle comes out below everything else that moves with it, such as the heater block or the fan duct,
    /// in mm. Curved layers rise less than this below the head, so measure it.
    pub nozzle_length_mm: f64,
    /// Diameter of a circle around the nozzle that contains everything that moves with it, in mm. Only curved layers
    /// and beads that follow the surface need it.
    pub head_diameter_mm: f64,
}

/// The program that runs in a printer.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Firmware {
    /// Used by many printers.
    #[default]
    Marlin,
    /// Runs on a small computer next to the printer.
    Klipper,
    /// Marlin's commands with extensions, such as splines.
    Printhor,
}

/// Where the walls start and end, which leaves a mark.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Seam {
    /// In a corner, best in one that goes inwards, where it is hard to see.
    #[default]
    Hidden,
    /// In a line from bottom to top, that starts at the back.
    Aligned,
    /// As near as possible to where the nozzle comes from. It is the fastest.
    Nearest,
}

/// Who decides the pressure advance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PressureAdvance {
    /// It stays as it is in the machine.
    #[default]
    Machine,
    /// It is turned off for the print. The firmware needs this function, or it refuses the command.
    Off,
    /// It gets the factor of the filament. The firmware needs this function, or it refuses the command.
    On,
}

impl MaterialSettings {
    /// The factor that the G-code sets, if it does.
    pub fn advance(&self) -> Option<f64> {
        match self.pressure_advance {
            PressureAdvance::Machine => None,
            PressureAdvance::Off => Some(0.0),
            PressureAdvance::On => Some(self.pressure_advance_factor),
        }
    }
}

/// The shape of the layers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum LayerShape {
    /// All layers are level. It is right for most parts.
    #[default]
    Flat,
    /// The layers follow the top of the part where it is almost level, so that it has no steps. The nozzle also moves
    /// up and down while it prints. Measure the nozzle and the head of the printer first.
    Conformal,
    /// The layers are level, but the beads that nothing covers rise and sink to the surface of the part, by at most half a
    /// layer (Z anti-aliasing). It hides the steps of slopes that are almost level, and needs less room for the head than
    /// curved layers.
    Antialiased,
    /// Curved layers, whose beads that nothing covers also rise and sink to the surface. The layers follow what they can,
    /// and the beads hide the steps that remain. It has the most movements of Z.
    ConformalAntialiased,
}

impl LayerShape {
    /// Whether the layers follow the top of the part.
    pub fn is_curved(self) -> bool {
        matches!(self, Self::Conformal | Self::ConformalAntialiased)
    }

    /// Whether the beads that nothing covers follow the surface.
    pub fn is_antialiased(self) -> bool {
        matches!(self, Self::Antialiased | Self::ConformalAntialiased)
    }
}

/// The shape of the infill with gaps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum InfillPattern {
    /// Parallel lines that cross those of the next layer. It is the fastest.
    #[default]
    Lines,
    /// Lines in two directions in every layer. It is strong from above.
    Grid,
    /// A curved surface, about equally strong in all directions.
    Gyroid,
}

/// The way of the nozzle in the infill without gaps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SolidPattern {
    /// Parallel lines. Behind a hole or a corner, the nozzle stops and starts again at another place.
    #[default]
    Lines,
    /// Parallel lines with a bead around them. The nozzle goes along it from some lines to the next ones and never
    /// stops within a connected area. Where it passes twice, each pass has half of the material.
    Continuous,
}

/// The form of the supports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SupportStyle {
    /// Sheets of lines, straight down. They hold up any shape firmly.
    #[default]
    Lines,
    /// Branches that become thicker and join on their way down, around the part. They touch it less, need less
    /// material and are easier to remove.
    Organic,
}

/// Where thick lines are printed before everything else, to clean and fill the nozzle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrimeLine {
    /// Without them.
    #[default]
    Off,
    /// Along the front of the bed.
    Front,
    /// Along the back of the bed.
    Back,
    /// Along the left side of the bed.
    Left,
    /// Along the right side of the bed.
    Right,
}

/// A filament.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct MaterialSettings {
    /// Diameter of the filament, in mm.
    pub filament_diameter_mm: f64,
    /// Temperature of the nozzle, in °C.
    pub nozzle_temperature_c: f64,
    /// Temperature of the nozzle for the first layer, in °C.
    pub first_layer_nozzle_temperature_c: f64,
    /// Below this temperature, the filament must not be pushed, in °C.
    pub min_nozzle_temperature_c: f64,
    /// Temperature of the bed, in °C. Zero leaves it off.
    pub bed_temperature_c: f64,
    /// Speed of the fan, from 0 to 1.
    pub fan_speed: f64,
    /// Number of layers at the bottom without fan, so that they stick to the bed.
    pub layers_without_fan: u32,
    /// Most material that the nozzle can melt, in mm³/s. It limits the speed.
    pub max_flow_mm3_s: f64,
    /// Whether the G-code sets the pressure advance, which pushes the filament ahead of the speed so that corners and seams
    /// stay clean. Marlin calls it linear advance.
    pub pressure_advance: PressureAdvance,
    /// The factor of the pressure advance when it is on, in seconds: how many millimetres of filament go ahead for each
    /// mm/s of its speed. It is `M900 K`. Direct extruders need about 0.02 to 0.1, and long tubes up to 1.
    pub pressure_advance_factor: f64,
    /// Speed of the fan over the air, from 0 to 1.
    pub bridge_fan_speed: f64,
    /// Each layer takes at least this time to cool down, in seconds. The fastest beads become
    /// slower first.
    pub min_layer_time_s: f64,
    /// Cooling never makes the beads slower than this, in mm/s.
    pub min_print_speed_mm_s: f64,
}

/// How to print.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct ProcessSettings {
    /// Whether the layers are flat or follow the top of the part, or only the beads that can be seen from above do.
    pub layer_shape: LayerShape,
    /// Height of the layers, in mm.
    pub layer_height_mm: f64,
    /// Height of the first layer, in mm.
    pub first_layer_height_mm: f64,
    /// Height of the thinnest place of a curved layer, or of a bead that follows the surface, in mm.
    pub min_layer_height_mm: f64,
    /// Height of the thickest place of a curved layer, or of a bead that follows the surface, in mm. A curved layer is
    /// at most as high as the narrowest bead is wide, and a bead as high as it is wide. Beads can only rise if this is more than
    /// the height of the layers.
    pub max_layer_height_mm: f64,
    /// Largest slope of a curved layer, or of a bead that follows the surface, in degrees. The shape of the nozzle and the
    /// head may allow less.
    pub max_layer_slope_deg: f64,
    /// Width of the beads, in mm.
    pub bead_width_mm: f64,
    /// Number of walls.
    pub walls: u32,
    /// Number of layers without gaps below each surface that faces up.
    pub top_layers: u32,
    /// Number of layers without gaps above each surface that faces down.
    pub bottom_layers: u32,
    /// Part of the inside that is filled, from 0 to 1.
    pub infill_density: f64,
    /// Speed of the outermost wall, in mm/s.
    pub outer_wall_speed_mm_s: f64,
    /// Speed of the other walls, in mm/s.
    pub inner_wall_speed_mm_s: f64,
    /// Speed of the infill without gaps, in mm/s.
    pub solid_infill_speed_mm_s: f64,
    /// Speed of the infill with gaps, in mm/s.
    pub infill_speed_mm_s: f64,
    /// Largest speed in the first layer, except for travels, in mm/s.
    pub first_layer_speed_mm_s: f64,
    /// Speed without printing, in mm/s.
    pub travel_speed_mm_s: f64,
    /// Shorter travels do not pull the filament back, in mm.
    pub min_retraction_travel_mm: f64,
    /// Number of lines around the part in the first layer.
    pub skirt_loops: u32,
    /// Distance between the part and the skirt, in mm.
    pub skirt_distance_mm: f64,
    /// The side of the bed for the prime line: thick lines that clean and fill the nozzle before
    /// the print starts. They are left out if something else is there.
    pub prime_line: PrimeLine,
    /// Length of the prime line, in mm. It gets shorter if the bed is smaller.
    pub prime_line_length_mm: f64,
    /// Width of the prime line, in mm. A thick one pushes more filament through the nozzle.
    pub prime_line_width_mm: f64,
    /// How many times the prime line goes from one end to the other.
    pub prime_line_passes: u32,
    /// Distance between the prime line and the edges of the bed, in mm.
    pub prime_line_margin_mm: f64,
    /// Speed of the prime line, in mm/s.
    pub prime_line_speed_mm_s: f64,
    /// Width of the brim in mm: lines that touch the part in the first layer, so that it
    /// sticks better to the bed. Zero leaves it out.
    pub brim_width_mm: f64,
    /// Where the walls start and end.
    pub seam: Seam,
    /// Width of the narrowest bead, in mm, but at most the usual width. Narrow places get beads between this width and
    /// about twice as much. Narrower places are left out. It must be at least half the diameter of the nozzle.
    pub min_bead_width_mm: f64,
    /// Straight sides of the model become arcs where both are at most this far apart, in mm.
    /// It makes round parts round again. Bézier curves may be this far from the path too. Zero keeps the sides.
    pub arc_tolerance_mm: f64,
    /// The shape of the infill with gaps.
    pub infill_pattern: InfillPattern,
    /// The way of the nozzle in the infill without gaps, such as the top and the bottom. Bridges always have lines.
    pub solid_infill_pattern: SolidPattern,
    /// How much longer a travel may be to go around the walls instead of over them, in mm.
    pub max_detour_mm: f64,
    /// Speed of the walls that hang over the air, in mm/s.
    pub overhang_speed_mm_s: f64,
    /// Speed of the lines over the air between two sides, in mm/s.
    pub bridge_speed_mm_s: f64,
    /// Whether what hangs in the air gets supports, to be removed afterwards.
    pub supports: bool,
    /// Whether overhangs that are held at both ends, such as the top of a window, are left out when all of them get
    /// supports at once. The nozzle crosses them as bridges. Those longer than 30 mm still get supports.
    pub support_skip_bridges: bool,
    /// The form of the supports.
    pub support_style: SupportStyle,
    /// Surfaces that lean more than this from the vertical are overhangs, which need supports, in degrees.
    pub support_angle_deg: f64,
    /// Largest angle of organic branches from the vertical, in degrees.
    pub support_branch_angle_deg: f64,
    /// Diameter that organic branches reach far below their tips, in mm. They stay thinner where there is no room.
    pub support_branch_diameter_mm: f64,
    /// Part of the supports that is filled, from 0 to 1. With organic ones, it decides how far the tips of the branches are apart.
    pub support_density: f64,
    /// Height of the air between the supports and what they hold up, in mm. With zero they touch, which holds best. If they
    /// are hard to remove, 0.1 or 0.2 helps, but the first beads sink a little. If it is not as high as some layers, the
    /// highest bead of the supports is thinner.
    pub support_air_mm: f64,
    /// Whether lines hold on to the supports: at regular heights, one joins each support with the nearest place of the
    /// outline of the part, so that high and thin supports do not fall over. The lines leave small marks.
    pub support_ties: bool,
    /// Height between two of these lines, in mm.
    pub support_tie_height_mm: f64,
    /// Older settings had a gap here that was too large to hold anything up, at first in whole layers and then as
    /// `support_gap_mm`. Both are read and ignored.
    #[doc(hidden)]
    #[serde(skip_serializing, alias = "support_gap_mm")]
    #[schemars(skip)]
    pub support_gap_layers: serde::de::IgnoredAny,
    /// Distance between the supports and the sides of the part, in mm.
    pub support_distance_mm: f64,
    /// Speed of the supports, in mm/s.
    pub support_speed_mm_s: f64,
}

impl Default for MachineSettings {
    /// A common printer with a bed of 220 mm, slower than most.
    fn default() -> Self {
        Self {
            bed_width_mm: 220.0,
            bed_depth_mm: 220.0,
            max_height_mm: 250.0,
            nozzle_diameter_mm: 0.4,
            max_speed_xy_mm_s: 200.0,
            max_speed_z_mm_s: 10.0,
            max_acceleration_xy_mm_s2: 1000.0,
            max_acceleration_z_mm_s2: 100.0,
            max_jerk_xy_mm_s3: 0.0,
            max_jerk_z_mm_s3: 0.0,
            corner_deviation_mm: 0.02,
            retraction_length_mm: 1.0,
            retraction_speed_mm_s: 30.0,
            arcs: false,
            firmware_retraction: false,
            bezier_curves: false,
            volumetric_extrusion: false,
            firmware: Firmware::Marlin,
            start_gcode: String::new(),
            end_gcode: String::new(),
            nozzle_tip_mm: 1.0,
            nozzle_cone_deg: 90.0,
            nozzle_length_mm: 4.0,
            head_diameter_mm: 60.0,
        }
    }
}

impl Default for MaterialSettings {
    /// PLA.
    fn default() -> Self {
        Self {
            filament_diameter_mm: 1.75,
            nozzle_temperature_c: 210.0,
            first_layer_nozzle_temperature_c: 215.0,
            min_nozzle_temperature_c: 180.0,
            bed_temperature_c: 60.0,
            fan_speed: 1.0,
            layers_without_fan: 1,
            max_flow_mm3_s: 8.0,
            pressure_advance: PressureAdvance::Machine,
            pressure_advance_factor: 0.05,
            bridge_fan_speed: 1.0,
            min_layer_time_s: 8.0,
            min_print_speed_mm_s: 10.0,
        }
    }
}

impl Default for ProcessSettings {
    fn default() -> Self {
        Self {
            layer_shape: LayerShape::Flat,
            layer_height_mm: 0.2,
            first_layer_height_mm: 0.2,
            min_layer_height_mm: 0.1,
            max_layer_height_mm: 0.3,
            max_layer_slope_deg: 15.0,
            bead_width_mm: 0.45,
            walls: 2,
            top_layers: 5,
            bottom_layers: 4,
            infill_density: 0.2,
            outer_wall_speed_mm_s: 30.0,
            inner_wall_speed_mm_s: 50.0,
            solid_infill_speed_mm_s: 50.0,
            infill_speed_mm_s: 60.0,
            first_layer_speed_mm_s: 20.0,
            travel_speed_mm_s: 150.0,
            min_retraction_travel_mm: 1.5,
            skirt_loops: 2,
            skirt_distance_mm: 5.0,
            prime_line: PrimeLine::Off,
            prime_line_length_mm: 100.0,
            prime_line_width_mm: 0.8,
            prime_line_passes: 2,
            prime_line_margin_mm: 5.0,
            prime_line_speed_mm_s: 15.0,
            brim_width_mm: 0.0,
            seam: Seam::Hidden,
            min_bead_width_mm: 0.3,
            arc_tolerance_mm: 0.025,
            infill_pattern: InfillPattern::Lines,
            solid_infill_pattern: SolidPattern::Lines,
            max_detour_mm: 30.0,
            overhang_speed_mm_s: 15.0,
            bridge_speed_mm_s: 25.0,
            supports: false,
            support_skip_bridges: true,
            support_style: SupportStyle::Lines,
            support_angle_deg: 50.0,
            support_branch_angle_deg: 40.0,
            support_branch_diameter_mm: 4.0,
            support_density: 0.15,
            support_air_mm: 0.0,
            support_ties: false,
            support_tie_height_mm: 5.0,
            support_gap_layers: serde::de::IgnoredAny,
            support_distance_mm: 0.7,
            support_speed_mm_s: 50.0,
        }
    }
}

impl MachineSettings {
    /// Whether the machine gets Bézier curves: they are wanted, and the firmware understands them.
    pub fn has_beziers(&self) -> bool {
        self.bezier_curves && self.firmware == Firmware::Printhor
    }
}

impl FdmSettings {
    /// Checks all values and returns all problems.
    ///
    /// A bead must be at least as wide as high, or it would not be pressed against the
    /// layer below, and the nozzle cannot press one that is higher than its hole.
    pub fn validate(&self) -> Result<(), Vec<InvalidSetting>> {
        /// Lengths and speeds that no machine reaches, and the smallest useful ones.
        const LARGE: f64 = 10_000.0;
        const SMALL: f64 = 0.01;
        let (machine, material, process) = (&self.machine, &self.material, &self.process);
        // A wrong diameter or width has its own error.
        let or_large = |value: f64| if value > SMALL { value } else { LARGE };
        let nozzle = or_large(machine.nozzle_diameter_mm);
        let highest = or_large(process.bead_width_mm).min(nozzle);
        // A wider hole cannot draw the plastic out so thin. A wrong diameter has its own error.
        let narrowest = if nozzle < LARGE { 0.5 * nozzle } else { SMALL };
        let hottest = 500.0;
        let count = |value: u32| f64::from(value);
        let checks = [
            ("machine.bed_width_mm", machine.bed_width_mm, 1.0, LARGE),
            ("machine.bed_depth_mm", machine.bed_depth_mm, 1.0, LARGE),
            ("machine.max_height_mm", machine.max_height_mm, 1.0, LARGE),
            (
                "machine.nozzle_diameter_mm",
                machine.nozzle_diameter_mm,
                0.05,
                10.0,
            ),
            (
                "machine.max_speed_xy_mm_s",
                machine.max_speed_xy_mm_s,
                0.1,
                LARGE,
            ),
            (
                "machine.max_speed_z_mm_s",
                machine.max_speed_z_mm_s,
                0.1,
                LARGE,
            ),
            (
                "machine.max_acceleration_xy_mm_s2",
                machine.max_acceleration_xy_mm_s2,
                1.0,
                1e6,
            ),
            (
                "machine.max_acceleration_z_mm_s2",
                machine.max_acceleration_z_mm_s2,
                1.0,
                1e6,
            ),
            (
                "machine.max_jerk_xy_mm_s3",
                machine.max_jerk_xy_mm_s3,
                0.0,
                1e9,
            ),
            (
                "machine.max_jerk_z_mm_s3",
                machine.max_jerk_z_mm_s3,
                0.0,
                1e9,
            ),
            (
                "machine.corner_deviation_mm",
                machine.corner_deviation_mm,
                1e-4,
                1.0,
            ),
            (
                "machine.retraction_length_mm",
                machine.retraction_length_mm,
                0.0,
                20.0,
            ),
            (
                "machine.retraction_speed_mm_s",
                machine.retraction_speed_mm_s,
                0.1,
                1000.0,
            ),
            (
                "material.filament_diameter_mm",
                material.filament_diameter_mm,
                0.5,
                10.0,
            ),
            (
                "material.min_nozzle_temperature_c",
                material.min_nozzle_temperature_c,
                0.0,
                hottest,
            ),
            (
                "material.nozzle_temperature_c",
                material.nozzle_temperature_c,
                material.min_nozzle_temperature_c.max(0.0),
                hottest,
            ),
            (
                "material.first_layer_nozzle_temperature_c",
                material.first_layer_nozzle_temperature_c,
                material.min_nozzle_temperature_c.max(0.0),
                hottest,
            ),
            (
                "material.bed_temperature_c",
                material.bed_temperature_c,
                0.0,
                200.0,
            ),
            ("material.fan_speed", material.fan_speed, 0.0, 1.0),
            (
                "material.max_flow_mm3_s",
                material.max_flow_mm3_s,
                0.01,
                1000.0,
            ),
            (
                "material.pressure_advance_factor",
                material.pressure_advance_factor,
                0.0,
                10.0,
            ),
            (
                "process.layer_height_mm",
                process.layer_height_mm,
                SMALL,
                highest,
            ),
            (
                "process.first_layer_height_mm",
                process.first_layer_height_mm,
                SMALL,
                highest,
            ),
            ("machine.nozzle_tip_mm", machine.nozzle_tip_mm, 0.05, 20.0),
            (
                "machine.nozzle_cone_deg",
                machine.nozzle_cone_deg,
                10.0,
                170.0,
            ),
            (
                "machine.nozzle_length_mm",
                machine.nozzle_length_mm,
                0.1,
                1000.0,
            ),
            (
                "machine.head_diameter_mm",
                machine.head_diameter_mm,
                1.0,
                1000.0,
            ),
            (
                "process.min_layer_height_mm",
                process.min_layer_height_mm,
                SMALL,
                10.0,
            ),
            (
                "process.max_layer_height_mm",
                process.max_layer_height_mm,
                SMALL,
                10.0,
            ),
            (
                "process.max_layer_slope_deg",
                process.max_layer_slope_deg,
                1.0,
                60.0,
            ),
            (
                "process.bead_width_mm",
                process.bead_width_mm,
                0.5 * nozzle.min(LARGE),
                3.0 * nozzle,
            ),
            ("process.walls", count(process.walls), 0.0, 1000.0),
            ("process.infill_density", process.infill_density, 0.0, 1.0),
            (
                "process.outer_wall_speed_mm_s",
                process.outer_wall_speed_mm_s,
                0.1,
                LARGE,
            ),
            (
                "process.inner_wall_speed_mm_s",
                process.inner_wall_speed_mm_s,
                0.1,
                LARGE,
            ),
            (
                "process.solid_infill_speed_mm_s",
                process.solid_infill_speed_mm_s,
                0.1,
                LARGE,
            ),
            (
                "process.infill_speed_mm_s",
                process.infill_speed_mm_s,
                0.1,
                LARGE,
            ),
            (
                "process.first_layer_speed_mm_s",
                process.first_layer_speed_mm_s,
                0.1,
                LARGE,
            ),
            (
                "process.travel_speed_mm_s",
                process.travel_speed_mm_s,
                0.1,
                LARGE,
            ),
            (
                "process.min_retraction_travel_mm",
                process.min_retraction_travel_mm,
                0.0,
                LARGE,
            ),
            (
                "process.skirt_loops",
                count(process.skirt_loops),
                0.0,
                100.0,
            ),
            (
                "process.skirt_distance_mm",
                process.skirt_distance_mm,
                0.0,
                1000.0,
            ),
            (
                "material.bridge_fan_speed",
                material.bridge_fan_speed,
                0.0,
                1.0,
            ),
            (
                "material.min_layer_time_s",
                material.min_layer_time_s,
                0.0,
                3600.0,
            ),
            (
                "material.min_print_speed_mm_s",
                material.min_print_speed_mm_s,
                0.1,
                LARGE,
            ),
            (
                "process.prime_line_length_mm",
                process.prime_line_length_mm,
                1.0,
                LARGE,
            ),
            (
                "process.prime_line_width_mm",
                process.prime_line_width_mm,
                0.5 * nozzle.min(LARGE),
                4.0 * nozzle,
            ),
            (
                "process.prime_line_passes",
                count(process.prime_line_passes),
                1.0,
                20.0,
            ),
            (
                "process.prime_line_margin_mm",
                process.prime_line_margin_mm,
                0.0,
                1000.0,
            ),
            (
                "process.prime_line_speed_mm_s",
                process.prime_line_speed_mm_s,
                0.1,
                LARGE,
            ),
            ("process.brim_width_mm", process.brim_width_mm, 0.0, 1000.0),
            (
                "process.min_bead_width_mm",
                process.min_bead_width_mm,
                narrowest,
                100.0,
            ),
            (
                "process.arc_tolerance_mm",
                process.arc_tolerance_mm,
                0.0,
                1.0,
            ),
            ("process.max_detour_mm", process.max_detour_mm, 0.0, LARGE),
            (
                "process.overhang_speed_mm_s",
                process.overhang_speed_mm_s,
                0.1,
                LARGE,
            ),
            (
                "process.bridge_speed_mm_s",
                process.bridge_speed_mm_s,
                0.1,
                LARGE,
            ),
            (
                "process.support_angle_deg",
                process.support_angle_deg,
                0.0,
                89.0,
            ),
            (
                "process.support_branch_angle_deg",
                process.support_branch_angle_deg,
                1.0,
                70.0,
            ),
            (
                "process.support_branch_diameter_mm",
                process.support_branch_diameter_mm,
                0.5,
                50.0,
            ),
            (
                "process.support_density",
                process.support_density,
                0.01,
                1.0,
            ),
            ("process.support_air_mm", process.support_air_mm, 0.0, 10.0),
            (
                "process.support_tie_height_mm",
                process.support_tie_height_mm,
                0.1,
                LARGE,
            ),
            (
                "process.support_distance_mm",
                process.support_distance_mm,
                0.0,
                100.0,
            ),
            (
                "process.support_speed_mm_s",
                process.support_speed_mm_s,
                0.1,
                LARGE,
            ),
        ];
        slicerin_cam::settings::check(checks)
    }

    /// The heights of the layers.
    pub fn layer_heights(&self) -> LayerHeights {
        LayerHeights {
            first: self.process.first_layer_height_mm,
            other: self.process.layer_height_mm,
        }
    }

    /// The machine, for [`verify`](slicerin_motion::verify()).
    pub fn machine(&self) -> Machine {
        let machine = &self.machine;
        let size = Vec3::new(
            machine.bed_width_mm,
            machine.bed_depth_mm,
            machine.max_height_mm,
        );
        let corner = Bounds3::from_point(Point3::ORIGIN + size);
        let (speed, acceleration) = (machine.max_speed_xy_mm_s, machine.max_acceleration_xy_mm_s2);
        let is_printhor = machine.firmware == Firmware::Printhor;
        let [jerk, jerk_z] = [machine.max_jerk_xy_mm_s3, machine.max_jerk_z_mm_s3]
            .map(|largest| planned_jerk(largest, is_printhor));
        Machine {
            work_area: Bounds3::from_point(Point3::ORIGIN).union(corner),
            motion: MotionLimits {
                speed: Vec3::new(speed, speed, machine.max_speed_z_mm_s),
                acceleration: Vec3::new(
                    acceleration,
                    acceleration,
                    machine.max_acceleration_z_mm_s2,
                ),
                jerk: Vec3::new(jerk, jerk, jerk_z),
                deviation: machine.corner_deviation_mm,
            },
            head: Head::Extruder {
                deposit_temperature: self.material.min_nozzle_temperature_c,
                retraction_time: self.retraction_time(),
                print_head: Some(self.print_head()),
            },
        }
    }

    /// The shape of what moves above the print.
    pub fn print_head(&self) -> PrintHead {
        let machine = &self.machine;
        PrintHead {
            shape: NozzleShape {
                tip_radius: machine.nozzle_tip_mm / 2.0,
                rise: 1.0 / libm::tan(machine.nozzle_cone_deg.to_radians() / 2.0),
                length: machine.nozzle_length_mm,
                head_radius: machine.head_diameter_mm / 2.0,
            },
            // A nozzle always flattens the beads beside it by a part of a layer.
            rubbing: self.process.layer_height_mm,
        }
    }

    /// Time to retract the filament or to prime it again, in seconds.
    pub fn retraction_time(&self) -> f64 {
        self.machine.retraction_length_mm / self.machine.retraction_speed_mm_s
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    fn wrong(change: impl Fn(&mut FdmSettings)) -> Vec<&'static str> {
        let mut settings = FdmSettings::default();
        change(&mut settings);
        let problems = settings.validate().err().unwrap_or_default();
        problems.iter().map(|problem| problem.name).collect()
    }

    #[test]
    fn defaults_are_valid() {
        assert_eq!(wrong(|_| {}), [""; 0]);
    }

    #[test]
    fn all_problems_are_found() {
        let found = wrong(|settings| {
            settings.process.infill_density = 1.5;
            settings.machine.bed_width_mm = f64::NAN;
            settings.material.nozzle_temperature_c = 100.0;
        });
        let expected = [
            "machine.bed_width_mm",
            "material.nozzle_temperature_c",
            "process.infill_density",
        ];
        assert_eq!(found, expected);
    }

    #[test]
    fn a_bead_must_be_pressed_down() {
        let high = wrong(|settings| settings.process.layer_height_mm = 0.41);
        assert_eq!(high, ["process.layer_height_mm"]);
        // Only the value that is wrong is reported.
        let narrow = wrong(|settings| settings.process.bead_width_mm = 0.0);
        assert_eq!(narrow, ["process.bead_width_mm"]);
    }

    #[test]
    fn the_narrowest_bead_must_suit_the_nozzle() {
        let with = |nozzle: f64, narrowest: f64| {
            wrong(|settings| {
                settings.machine.nozzle_diameter_mm = nozzle;
                settings.process.min_bead_width_mm = narrowest;
            })
        };
        assert_eq!(with(0.4, 0.2), [""; 0]);
        assert_eq!(with(0.4, 0.19), ["process.min_bead_width_mm"]);
        assert_eq!(with(0.8, 0.3), ["process.min_bead_width_mm"]);
        assert_eq!(with(0.8, 0.4), [""; 0]);
        // A wrong nozzle says nothing about the narrowest bead.
        assert!(!with(0.0, 0.3).contains(&"process.min_bead_width_mm"));
    }

    #[test]
    fn an_error_tells_what_is_accepted() {
        let mut settings = FdmSettings::default();
        settings.material.fan_speed = 2.0;
        let problems = settings.validate().unwrap_err();
        let expected = "`material.fan_speed` must be from 0 to 1, but it is 2";
        assert_eq!(problems[0].to_string(), expected);
    }
}

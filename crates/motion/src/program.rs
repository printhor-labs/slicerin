//! The central representation of a job.

use std::f64::consts::FRAC_PI_4;

use crate::Ram;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_kernel::{
    Affine3, Curve3, Cutter, HeadAxes, MotionLimits, Point3, RotaryTable, Rotation3, TableMotion,
    TablePosition, TiltingHead, Vec3,
};

/// Everything that a machine does, in order.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Program {
    /// The steps. Each curve starts where the previous one ends.
    pub steps: Vec<Step>,
    /// The first step of each layer, if the program is divided into layers. Curved layers overlap in height, so
    /// nothing else tells them apart.
    pub layers: Vec<usize>,
}

/// One thing that a machine does.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Moves without touching the material.
    Travel(Travel),
    /// Moves while it works.
    Work(Work),
    /// Moves all axes at once, so that the tool leans in another way at the end.
    ///
    /// It is in a box, because it is much larger than the others and rare.
    Lean(Box<Lean>),
    /// Changes the state of the machine.
    Event(Event),
}

/// A movement in which the work may turn while the tool moves. All axes begin and end together.
///
/// After the first one of a program, the tool only moves in this way, because the work may be in any position.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Lean {
    /// How the axes move, with the tip in the coordinates of the machine.
    pub motion: TableMotion,
    /// How the controller counts the angles, for its axes A, B and C. `None` for an axis that the machine does
    /// not have.
    pub counted: [Option<Counted>; 3],
    /// The requested time, in seconds. The machine takes longer where an axis is not fast enough.
    pub seconds: f64,
    /// What happens to the material, and what it is for. `None` if it does not touch any.
    pub work: Option<(Engagement, Role)>,
}

/// How a controller counts the angle of a rotary axis.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Counted {
    /// Which angle of a [`TablePosition`] it is: 0 or 1.
    pub angle: usize,
    /// Whether it counts the other way round.
    pub is_reversed: bool,
}

/// A movement without work.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Travel {
    /// The path of the tool's tip.
    pub curve: Curve3,
    /// Requested speed, in mm/s.
    pub speed: f64,
}

/// A movement that adds or removes material.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Work {
    /// The path of the tool's tip.
    pub curve: Curve3,
    /// Requested speed, in mm/s.
    pub speed: f64,
    /// What happens to the material.
    pub engagement: Engagement,
    /// What it is for. It does not change the motion.
    pub role: Role,
}

/// What a tool does to the material along a curve.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Engagement {
    /// Lays down a bead of molten material.
    Deposit {
        /// Width of the bead, in mm.
        width: Profile,
        /// Height of the bead, in mm. Its top is at the height of the curve. It changes where a curved layer is
        /// thicker on one side than on the other.
        height: Profile,
    },
    /// Burns a line with a beam.
    Beam {
        /// Part of the full power, from 0 to 1.
        power: f64,
        /// Width of the line, in mm.
        width: f64,
    },
    /// Removes material with a cutter that turns.
    Mill {
        /// Diameter of the cutter, in mm.
        width: f64,
        /// How much the pass removes along Z, at most, in mm.
        depth: f64,
    },
}

/// The purpose of a movement, for previews and statistics.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Role {
    /// The visible outline.
    OuterWall,
    /// The outlines inside the visible one.
    InnerWall,
    /// The parts of walls that are more over the air than over the layer below.
    Overhang,
    /// The inside of a surface that must be closed, such as the top and the bottom.
    SolidInfill,
    /// The inside of the part, with gaps.
    Infill,
    /// Lines without gaps over the air, between two sides.
    Bridge,
    /// Holds up what hangs in the air. It is removed afterwards.
    Support,
    /// Around the part and touching it, so that it sticks to the bed. It is removed afterwards.
    Brim,
    /// A line around the part, which fills the nozzle before the part starts.
    Skirt,
    /// Thick lines at a side of the bed before everything else, which clean and fill the nozzle.
    /// They are removed afterwards.
    PrimeLine,
    /// Cuts through the sheet, or along the final outline of a milled part.
    Cut,
    /// Fills an area with lines to change its look.
    Engrave,
    /// Draws a line on the surface without cutting through.
    Score,
    /// Removes most of the material quickly and leaves a little.
    Rough,
    /// Removes the last material down to the final surface.
    Finish,
    /// Makes a hole with a drill.
    Drill,
    /// Goes into the material, usually slowly, or out of it beside the part.
    Entry,
}

/// A value that changes linearly with the length along a curve.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Profile {
    /// The value at the start.
    pub start: f64,
    /// The value at the end.
    pub end: f64,
}

/// A change in the state of the machine.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    /// Sets the temperature of a heater.
    Temperature {
        /// Which heater.
        heater: Heater,
        /// The temperature, in °C. Zero turns it off.
        celsius: f64,
        /// Whether the machine stops until it is reached.
        wait: bool,
    },
    /// Sets the fan that cools the part, from 0 (off) to 1.
    Fan(f64),
    /// Stops for some seconds.
    Dwell(f64),
    /// Finds the origin of the axes. Afterwards the tool may be anywhere.
    Home,
    /// Pulls the filament back, so that no material leaves the nozzle while it travels.
    Retract,
    /// Pushes the filament forward again after [`Retract`](Self::Retract).
    Prime,
    /// Makes the beam ready, or turns it off. While it is ready, it only burns during work.
    Beam(bool),
    /// Turns air or another coolant on or off.
    Coolant(bool),
    /// Turns the spindle clockwise, in turns per minute. Zero stops it.
    Spindle(f64),
    /// Puts another tool into the spindle.
    Tool(Tool),
    /// Turns the work, so that another side of it is up. The tool stays where it is. The curves that
    /// follow are the way of the tool as before, in the coordinates of the machine, which do not turn.
    ///
    /// If a head tilts the tool instead ([`Turn::tilt`]), all this is the same in the frame that tilts with it.
    ///
    /// It is in a box for the same reason as [`Step::Lean`].
    Turn(Box<Turn>),
}

/// A position of the rotary axes of a machine.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Turn {
    /// The angles of the axes A, B and C, in degrees and as the controller counts them. `None` for an
    /// axis that the machine does not have.
    pub angles: [Option<f64>; 3],
    /// The rotary axes and their angles, to know how they get from one position to the next. `None` for a machine
    /// without them.
    pub axes: Option<TurnedAxes>,
    /// How the work is turned, compared with all axes at zero.
    pub rotation: Rotation3,
    /// The point where all axes meet. The axes of a head do not go through it, but the frame that tilts with the
    /// head turns about it.
    pub center: Point3,
    /// How the head stands, if it has some of the axes. Then the coordinates are those of a frame that tilts with
    /// it. `None` if all axes are under the work.
    pub tilt: Option<Tilt>,
}

/// The rotary axes of a machine in some position.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct TurnedAxes {
    /// All of them. Those of a head turn the other way here, as a table would.
    pub table: RotaryTable,
    /// Their angles in radians.
    pub angles: [f64; 2],
}

/// How a head stands that tilts the tool.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Tilt {
    /// Which of them the head has.
    pub axes: HeadAxes,
    /// How far the lower end of the holder of the tool is from the pivot, where the axes of the head meet, in mm.
    pub to_holder: f64,
    /// The part of the head above the pivot, which does not tilt. `None` if its size is not known; then nothing checks
    /// it.
    pub ram: Option<Ram>,
}

impl Tilt {
    /// The head with a tool in it.
    pub fn head(&self, tool: Option<&Tool>) -> TiltingHead {
        TiltingHead {
            axes: self.axes,
            pivot: self.to_holder + tool.map_or(0.0, |tool| tool.length),
        }
    }
}

impl Turn {
    /// The position in which nothing is turned, for a machine without rotary axes.
    pub const NONE: Self = Self {
        angles: [None; 3],
        axes: None,
        rotation: Rotation3::IDENTITY,
        center: Point3::ORIGIN,
        tilt: None,
    };

    /// From where something is with all axes at zero to where it is now.
    pub fn place(&self) -> Affine3 {
        Affine3::rotation_about(self.center, self.rotation)
    }

    /// How the work itself is turned in the machine. This only differs from [`rotation`](Self::rotation) if a head has
    /// some of the axes.
    pub fn turn_of_work(&self) -> Rotation3 {
        let tilted = self.tilt.zip(self.axes);
        tilted.map_or(self.rotation, |(tilt, axes)| {
            tilt.head(None).turn_of_work(&axes.table, axes.angles)
        })
    }

    /// The angles of both axes in radians. Zero for those that the machine does not have.
    fn both(&self) -> [f64; 2] {
        self.axes.map_or([0.0; 2], |axes| axes.angles)
    }

    /// How far both axes turn to get here from another position, in radians.
    pub fn way_from(&self, before: &Self) -> [f64; 2] {
        let (from, to) = (before.both(), self.both());
        [to[0] - from[0], to[1] - from[1]]
    }

    /// The position after a share of the way from another one, from 0 to 1. Both axes begin and end together.
    pub fn on_the_way(&self, before: &Self, share: f64) -> Self {
        let Some(axes) = self.axes.filter(|_| share < 1.0) else {
            return *self;
        };
        let between = |from: f64, to: f64| from + (to - from) * share;
        let (from, to) = (before.both(), axes.angles);
        let angles = [0, 1].map(|axis| between(from[axis], to[axis]));
        Self {
            angles: [0, 1, 2].map(|axis| {
                self.angles[axis].map(|to| between(before.angles[axis].unwrap_or(0.0), to))
            }),
            axes: Some(TurnedAxes { angles, ..axes }),
            rotation: axes.table.rotation(angles),
            ..*self
        }
    }

    /// From the coordinates of the curves to where the linear axes of the machine have to be. This only differs if a
    /// head tilts the tool.
    pub fn in_machine(&self, tool: Option<&Tool>) -> Affine3 {
        let tilt = self.tilt.zip(self.axes).map(|(tilt, axes)| {
            let head = tilt.head(tool);
            head.place(&axes.table, self.center, axes.angles)
        });
        tilt.unwrap_or(Affine3::IDENTITY)
    }

    /// From the tip of the tool to the pivot of the head, seen from the work. Zero without such a head.
    pub fn arm(&self, tool: Option<&Tool>) -> Vec3 {
        let length = self.tilt.map_or(0.0, |tilt| tilt.head(tool).pivot);
        self.rotation.inverse() * Vec3::Z * length
    }

    /// Whether the tool stands as in the machine without rotary axes, so that its length can be measured.
    pub fn is_upright(&self) -> bool {
        (self.in_machine(None) * Vec3::Z - Vec3::Z).norm() < 1e-9
    }

    /// How a head gets here from another position while the tip stays at a place of its frame. The linear axes have to
    /// move too, because they carry the pivot. In each of these movements all axes go straight on, and the tip leaves
    /// its place by at most `tolerance` mm. Empty if there is no such head.
    ///
    /// The pivot goes straight on, but it should follow an arc: the tip turns about the centre at a distance `r`, and the
    /// pivot about the tip at a distance `l`. For an angle `w`, a line leaves such an arc by at most `w² (r + l) / 8`.
    ///
    /// # References
    ///
    /// - [Linear interpolation](https://en.wikipedia.org/wiki/Linear_interpolation)
    pub fn movements_from(
        &self,
        before: Option<&Self>,
        tip: Point3,
        tool: Option<&Tool>,
        tolerance: f64,
    ) -> Vec<TableMotion> {
        let Some((tilt, axes)) = self.tilt.zip(self.axes) else {
            return Vec::new();
        };
        let from = before.map_or([0.0; 2], Self::both);
        let angles = |share: f64| {
            [0, 1].map(|index| from[index] + (axes.angles[index] - from[index]) * share)
        };
        let between = |start: f64, end: f64| {
            let [from, to] = [start, end].map(|share| TablePosition {
                tip,
                angles: angles(share),
            });
            let motion = TableMotion::new(axes.table, self.center, from, to);
            motion.with_head(Some(tilt.head(tool)))
        };
        let reach = tip.distance(self.center) + tilt.head(tool).pivot;
        let turning = between(0.0, 1.0).turning();
        let count = (turning * (reach / (8.0 * tolerance)).sqrt()).ceil();
        let count = count.clamp(1.0, 4096.0) as u32;
        let share = |index: u32| f64::from(index) / f64::from(count);
        (0..count)
            .map(|index| between(share(index), share(index + 1)))
            .collect()
    }

    /// What the machine can do along the axes of the curves. If the head is tilted, a movement along one of them
    /// needs several axes of the machine. The limits are such that no movement within them asks too much of any.
    pub fn limits(&self, limits: &MotionLimits) -> MotionLimits {
        if self.tilt.is_none() {
            return *limits;
        }
        let place = self.in_machine(None);
        // How much of each axis of the machine a movement along each axis of the curves needs.
        let parts = [Vec3::X, Vec3::Y, Vec3::Z]
            .map(|axis| place * axis)
            .map(|part| [part.x.abs(), part.y.abs(), part.z.abs()]);
        let along = |limit: Vec3| {
            let limit = [limit.x, limit.y, limit.z];
            let alone = parts.map(|part| {
                let own = part.iter().zip(limit).filter(|(part, _)| **part > 1e-9);
                own.map(|(part, limit)| limit / part)
                    .fold(f64::INFINITY, f64::min)
            });
            let share = (0..3).map(|axis| {
                let sum = parts.iter().zip(alone).map(|(part, own)| part[axis] * own);
                limit[axis] / sum.sum::<f64>()
            });
            let share = share.fold(1.0, f64::min);
            Vec3::new(alone[0], alone[1], alone[2]) * share
        };
        let jerk = if limits.jerk == MotionLimits::ANY_JERK {
            limits.jerk
        } else {
            let known = |jerk: f64| jerk.min(1e12);
            let jerk = limits.jerk;
            along(Vec3::new(known(jerk.x), known(jerk.y), known(jerk.z)))
        };
        MotionLimits {
            speed: along(limits.speed),
            acceleration: along(limits.acceleration),
            jerk,
            ..*limits
        }
    }
}

/// A tool of a milling machine.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Tool {
    /// Its number.
    pub number: u32,
    /// The shape of the part that cuts.
    pub cutter: Cutter,
    /// How far up it cuts, in mm.
    pub cutting_length: f64,
    /// How far it sticks out of its holder, in mm.
    pub length: f64,
    /// Radius of the holder, in mm.
    pub holder_radius: f64,
}

/// Something that a printer heats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Heater {
    /// The nozzle that melts the material.
    Nozzle,
    /// The surface under the part.
    Bed,
}

impl Counted {
    /// The angle in degrees, as the controller counts it.
    pub fn degrees(self, position: &TablePosition) -> f64 {
        let angle = position.angles.get(self.angle).copied();
        let angle = angle.unwrap_or(0.0).to_degrees();
        if self.is_reversed { -angle } else { angle }
    }
}

impl Lean {
    /// Places of the pivot of a head during the movement; see [`TableMotion::pivots`].
    pub fn pivots(&self, tolerance: f64) -> Vec<Point3> {
        self.motion.pivots(tolerance)
    }

    /// The angles of A, B and C, in degrees and as the controller counts them, at some share of the movement.
    pub fn degrees(&self, share: f64) -> [Option<f64>; 3] {
        let position = self.motion.position(share);
        self.counted
            .map(|counted| counted.map(|counted| counted.degrees(&position)))
    }
}

impl Step {
    /// The path and the requested speed. `None` for an event, and if all axes move.
    pub fn motion(&self) -> Option<(&Curve3, f64)> {
        match self {
            Self::Travel(travel) => Some((&travel.curve, travel.speed)),
            Self::Work(work) => Some((&work.curve, work.speed)),
            Self::Lean(_) | Self::Event(_) => None,
        }
    }
}

impl Profile {
    /// The same value everywhere.
    pub fn constant(value: f64) -> Self {
        Self {
            start: value,
            end: value,
        }
    }

    /// The value at a fraction of the length.
    ///
    /// # References
    ///
    /// - [Linear interpolation](https://en.wikipedia.org/wiki/Linear_interpolation)
    pub fn at(self, share: f64) -> f64 {
        (1.0 - share) * self.start + share * self.end
    }

    /// Whether the value is the same everywhere.
    pub fn is_constant(self) -> bool {
        self.start == self.end
    }

    /// How much larger the value is at the end than at the start.
    pub fn change(self) -> f64 {
        self.end - self.start
    }

    /// The average between two fractions of the length: the value halfway.
    pub fn mean(self, from: f64, to: f64) -> f64 {
        self.at(f64::midpoint(from, to))
    }
}

impl Engagement {
    /// Material added between two fractions of a curve's length, in mm³. Nothing if it is removed.
    ///
    /// The section of a bead is a rectangle with two half circles at its sides, with the
    /// area `h (w - h) + π h² / 4`. The width `w` and the height `h` are linear along the length, so the
    /// average of a product is the product of the averages plus a twelfth of the product of the
    /// changes. The result is exact, apart from rounding.
    ///
    /// # References
    ///
    /// - [Stadium](https://en.wikipedia.org/wiki/Stadium_(geometry))
    /// - [Simpson's rule](https://en.wikipedia.org/wiki/Simpson%27s_rule), which is exact for these products
    pub fn volume(self, length: f64, from: f64, to: f64) -> f64 {
        match self {
            Self::Deposit { width, height } => {
                let [wider, higher] = [width, height].map(|profile| profile.change() * (to - from));
                let width = width.mean(from, to);
                // Rounding must not change a bead with the same height everywhere.
                let height = if height.is_constant() {
                    height.start
                } else {
                    height.mean(from, to)
                };
                let area = height * (width - height) + FRAC_PI_4 * height * height;
                let varying = higher * (wider - (1.0 - FRAC_PI_4) * higher) / 12.0;
                (area + varying) * length * (to - from)
            }
            Self::Beam { .. } | Self::Mill { .. } => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use slicerin_kernel::RotaryAxis;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    /// A print has millions of steps, and a browser has little memory.
    #[test]
    fn rare_steps_do_not_make_all_of_them_large() {
        let [step, work] = [size_of::<Step>(), size_of::<Work>()];
        assert!(
            step <= work + size_of::<f64>(),
            "{step} bytes, {work} for work"
        );
    }

    #[test]
    fn a_round_bead_is_a_cylinder() {
        let bead = Engagement::Deposit {
            width: Profile::constant(0.4),
            height: Profile::constant(0.4),
        };
        let cylinder = std::f64::consts::PI * 0.2 * 0.2 * 10.0;
        assert!((bead.volume(10.0, 0.0, 1.0) - cylinder).abs() < 1e-12);
    }

    #[test]
    fn parts_of_a_bead_add_up() {
        let bead = Engagement::Deposit {
            width: Profile {
                start: 0.3,
                end: 0.7,
            },
            height: Profile::constant(0.2),
        };
        let whole = bead.volume(5.0, 0.0, 1.0);
        let parts = bead.volume(5.0, 0.0, 0.3) + bead.volume(5.0, 0.3, 1.0);
        assert!((whole - parts).abs() < 1e-12);
        assert!(bead.volume(5.0, 0.0, 0.5) < whole / 2.0);
    }

    /// The volume is compared with a sum over many thin slices, in which the bead hardly changes.
    #[test]
    fn a_bead_that_gets_higher_has_the_exact_volume() {
        for (width, height) in [([0.4, 0.4], [0.1, 0.3]), ([0.7, 0.4], [0.1, 0.3])] {
            let profile = |[start, end]: [f64; 2]| Profile { start, end };
            let (width, height) = (profile(width), profile(height));
            let bead = Engagement::Deposit { width, height };
            let count = 10_000;
            let slices = (0..count).map(|slice| {
                let share = (f64::from(slice) + 0.5) / f64::from(count);
                let (width, height) = (width.at(share), height.at(share));
                height * (width - height) + FRAC_PI_4 * height * height
            });
            let expected = 5.0 * slices.sum::<f64>() / f64::from(count);
            let whole = bead.volume(5.0, 0.0, 1.0);
            assert!((whole - expected).abs() < 1e-8, "{whole} {expected}");
            let parts = bead.volume(5.0, 0.0, 0.3) + bead.volume(5.0, 0.3, 1.0);
            assert!((whole - parts).abs() < 1e-12);
        }
    }

    /// A head that tilts about Y, above a table that turns.
    fn turn(tilt: f64) -> Turn {
        let axis = |way, limit: f64| RotaryAxis::new(way, [-limit, limit]).unwrap();
        let table = RotaryTable::Double([axis(Vec3::Y, 2.0), axis(Vec3::Z, 7.0)]);
        let angles = [tilt, 0.5];
        Turn {
            angles: [None, Some(-tilt.to_degrees()), Some(28.65)],
            rotation: table.rotation(angles),
            center: Point3::new(5.0, 6.0, 7.0),
            axes: Some(TurnedAxes { table, angles }),
            tilt: Some(Tilt {
                axes: HeadAxes::First,
                to_holder: 120.0,
                ram: None,
            }),
        }
    }

    #[test]
    fn a_head_turns_without_moving_its_tip() {
        let tool = Tool {
            number: 1,
            cutter: Cutter::new(3.0, 0.0).unwrap(),
            cutting_length: 20.0,
            length: 40.0,
            holder_radius: 10.0,
        };
        let (before, after) = (turn(0.0), turn(1.4));
        assert!(before.is_upright() && !after.is_upright());
        let tip = Point3::new(9.0, 8.0, 60.0);
        let ways = after.movements_from(Some(&before), tip, Some(&tool), 0.01);
        assert!(ways.len() > 10, "{}", ways.len());
        let place = after.in_machine(Some(&tool));
        assert!(ways.last().unwrap().axes(1.0).tip.distance(place * tip) < 1e-9);
        assert!(ways[0].axes(0.0).tip.distance(tip) < 1e-9);
        for way in ways {
            assert!(way.position(0.5).tip.distance(tip) < 0.01);
        }
        assert_eq!(Turn::NONE.movements_from(None, tip, None, 0.01), []);
    }

    #[test]
    fn axes_go_straight_on_between_two_positions() {
        let (before, after) = (turn(0.0), turn(1.4));
        assert_eq!(after.way_from(&before), [1.4, 0.0]);
        assert_eq!(after.on_the_way(&before, 1.0), after);
        let half = after.on_the_way(&before, 0.5);
        assert_eq!(half.axes, turn(0.7).axes);
        assert_eq!(half.rotation, turn(0.7).rotation);
        assert!((half.angles[1].unwrap() + 0.7_f64.to_degrees()).abs() < 1e-12);
        // Without axes there is nothing in between.
        assert_eq!(Turn::NONE.on_the_way(&after, 0.5), Turn::NONE);
    }

    #[test]
    fn a_tilted_head_keeps_the_limits_of_each_axis() {
        let limits = MotionLimits {
            speed: Vec3::new(50.0, 40.0, 10.0),
            acceleration: Vec3::new(200.0, 200.0, 100.0),
            jerk: Vec3::new(2000.0, f64::INFINITY, 1000.0),
            deviation: 0.01,
        };
        let close = |a: Vec3, b: Vec3| (a - b).norm() < 1e-6;
        assert!(close(turn(0.0).limits(&limits).speed, limits.speed));
        let quarter = turn(std::f64::consts::FRAC_PI_2).limits(&limits).speed;
        assert!(close(quarter, Vec3::new(10.0, 40.0, 50.0)), "{quarter:?}");
        let jerk = turn(std::f64::consts::FRAC_PI_2).limits(&limits).jerk;
        assert!(
            (jerk.x - 1000.0).abs() < 1e-6 && (jerk.z - 2000.0).abs() < 1e-6 && jerk.y > 1e11,
            "{jerk:?}"
        );
        // All corners of the box, with the head halfway.
        for tilt in [0.3, 0.8, -1.2] {
            let turn = turn(tilt);
            let speed = turn.limits(&limits).speed;
            assert!(speed.x > 5.0 && speed.y > 5.0 && speed.z > 5.0);
            for signs in 0..8 {
                let sign = |bit: u8| if signs >> bit & 1 == 0 { 1.0 } else { -1.0 };
                let way = Vec3::new(speed.x * sign(0), speed.y * sign(1), speed.z * sign(2));
                let needed = turn.in_machine(None) * way;
                assert!(needed.x.abs() <= 50.0 + 1e-6);
                assert!(needed.y.abs() <= 40.0 + 1e-6);
                assert!(needed.z.abs() <= 10.0 + 1e-6);
            }
        }
    }
}

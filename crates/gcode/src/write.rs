//! From programs to text.

use std::fmt::{self, Write as _};

use slicerin_kernel::{Affine3, Curve, Curve3, Point2, Point3, Tolerance, Vec2, Vec3};
use slicerin_motion::{Engagement, Event, Heater, Lean, Step, Tool, Turn, Verified, Work};
use thiserror::Error;

use crate::filament_area;
use crate::lower::{Lowered, Shape, Shapes, lower};

/// Units of a coordinate: thousandths of a millimetre.
const PER_MM: f64 = 1e3;
/// Units of an amount of filament: hundred-thousandths of a millimetre.
const PER_FILAMENT_MM: f64 = 1e5;
/// Units of a speed: tenths of a millimetre per minute.
const PER_SPEED: f64 = 10.0;

/// The number that means everything for Printhor.
const FULL: f64 = 255.0;

/// Units of an angle, in degrees.
const PER_DEGREE: f64 = 1000.0;

/// Units of the inverse of a time, in movements each minute.
const PER_TIME: f64 = 1000.0;

/// Largest distance between a point and its rounded coordinates, `√3 / 2` units.
const POINT_ROUNDING: f64 = 0.9e-3;

/// Largest error of an arc whose ends and centre are rounded, in mm. The centre is wrong
/// by up to `√2 / 2` units, the radius by twice as much, and the height by half a unit.
const ARC_ROUNDING: f64 = 2.5e-3;

/// The longest line that is left out while printing, in units. It is shorter than a step of most
/// printers, but its direction and its flow are mostly rounding: the firmware brakes as if there was a
/// corner, and with pressure advance the extruder jumps.
const SLIVER: i64 = 5;

/// Accuracy of lengths without a closed form, in mm.
const LENGTH_ACCURACY: f64 = 1e-6;

/// The commands that a controller understands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Dialect {
    /// The firmware [Marlin](https://marlinfw.org), used by many printers.
    #[default]
    Marlin,
    /// The firmware [Klipper](https://www.klipper3d.org). It understands Marlin's commands,
    /// except that waiting for a temperature always includes cooling down, without `R`.
    Klipper,
    /// The firmware [Printhor](https://github.com/printhor-labs/printhor). It understands
    /// Marlin's commands, and cubic splines, `G5`. It also moves lasers and milling machines, whose
    /// power and speed it counts from 0 to 255.
    Printhor,
    /// The firmware [GRBL](https://github.com/gnea/grbl) and those that follow it, for lasers and
    /// milling machines.
    Grbl,
}

/// How to write a program.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// The commands to use.
    pub dialect: Dialect,
    /// Diameter of the filament, in mm.
    pub filament_diameter: f64,
    /// Whether the controller understands arcs, `G2` and `G3`.
    pub arcs: bool,
    /// Whether cubic Bézier curves are written as splines, `G5`, and not as lines. Only
    /// [`Dialect::Printhor`] has them; the others ignore this.
    pub splines: bool,
    /// Whether amounts of filament are volumes in mm³ and not lengths in mm. The text tells the controller so with
    /// `M200`, and goes back to lengths at its end. Only for [`Dialect::Printhor`]; the others ignore this.
    pub volumetric: bool,
    /// The factor of the pressure advance (linear advance) in seconds: how many millimetres of filament go ahead for each mm/s of its
    /// speed. It is set before the first movement of a print, with `M900 K` or `SET_PRESSURE_ADVANCE`, and zero turns it off.
    /// `None` leaves it as it is in the machine.
    pub pressure_advance: Option<f64>,
    /// Whether the controller pulls the filament back by itself, `G10` and `G11`, with its own length and speed.
    /// `retraction` is not written then.
    pub firmware_retraction: bool,
    /// Commands of the user before the first movement of a print, one per line. What they do not do themselves comes
    /// before them: heating the bed (`M140`, `M190`) and the nozzle (`M104`, `M109`), and homing (`G28`). A heater
    /// that they only turn on is waited for after them. Filament is always a length in them, and relative unless they change that.
    /// They are not part of the verified program, so nobody checks them.
    pub start: String,
    /// Commands of the user after the last movement of a print, before the fan and the heaters are turned off. Like
    /// those in `start`, nobody checks them.
    pub end: String,
    /// How to hold back the filament while travelling.
    pub retraction: Retraction,
    /// The number that means the full power of a beam, for [`Dialect::Grbl`]. It is the setting `$30`
    /// of the controller.
    pub full_power: f64,
    /// The highest speed of the spindle, in turns per minute, for [`Dialect::Printhor`], which only
    /// gets the share of it.
    pub full_speed: f64,
    /// Whether the machine changes its tools by itself (`M6`). Otherwise it waits for the user.
    pub has_tool_changer: bool,
    /// Where the text has its origin, in the coordinates of the program.
    pub origin: Vec3,
}

/// How far and how fast the filament moves at [`Event::Retract`] and [`Event::Prime`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Retraction {
    /// Length of filament, in mm. With zero, nothing happens.
    pub length: f64,
    /// Speed of the filament, in mm/s.
    pub speed: f64,
}

/// Why a program cannot be written.
#[derive(Debug, Clone, Copy, PartialEq, Error)]
pub enum WriteError {
    /// The diameter is zero, negative or not finite.
    #[error("the filament diameter must be positive and finite, but it is {diameter} mm")]
    FilamentDiameter {
        /// The diameter.
        diameter: f64,
    },
    /// The length is negative or not finite, or the speed is not positive and finite.
    #[error("a pressure advance of {factor} s is not possible")]
    PressureAdvance {
        /// The factor in the settings.
        factor: f64,
    },
    /// The retraction is negative or not a number.
    #[error("a retraction of {length} mm at {speed} mm/s is not possible")]
    Retraction {
        /// The length, in mm.
        length: f64,
        /// The speed, in mm/s.
        speed: f64,
    },
    /// The number is zero, negative or not finite.
    #[error("the number for full power must be positive and finite, but it is {full_power}")]
    FullPower {
        /// The number.
        full_power: f64,
    },
    /// The speed is zero, negative or not finite.
    #[error("the highest speed of the spindle must be positive and finite, but it is {full_speed}")]
    FullSpeed {
        /// The speed, in turns per minute.
        full_speed: f64,
    },
    /// The commands are not for this kind of machine.
    #[error("step {step}: these commands are not for a machine with this kind of tool")]
    Dialect {
        /// The step.
        step: usize,
    },
    /// The controller cannot turn the work. If it left out the command, the tool would hit it.
    #[error("step {step}: only the dialects of GRBL and Printhor have rotary axes")]
    Rotary {
        /// The step.
        step: usize,
    },
    /// Coordinates are rounded more than the tolerance allows.
    #[error(
        "the output tolerance must be above {} mm, but it is {output} mm",
        ARC_ROUNDING
    )]
    ToleranceTooFine {
        /// The tolerance.
        output: f64,
    },
}

/// Writes a program for a machine.
///
/// The path is at most `tolerance.output` from that of the program, including the rounding
/// of the numbers. The machine must know its position, so the program should start with
/// [`Event::Home`]. At the start and after homing, the text moves to the start of the next
/// curve at its speed.
///
/// With [`Dialect::Grbl`], the power is part of each movement and every travel has zero, so a beam
/// cannot stay on by mistake. The controller also needs its laser mode, `$32=1`, to adapt the power
/// to the speed.
///
/// Rotary axes turn with `G0` and the words `A`, `B` and `C`, in degrees. The original GRBL has none, and
/// refuses them; its successors [grblHAL](https://github.com/grblHAL/core) and
/// [FluidNC](https://github.com/bdring/FluidNC) have them. Printhor ignores words that it does not know, so its program
/// must not run on a firmware without these axes; a [`Stream`](crate::Stream) refuses it then.
///
/// If a head tilts the tool ([`Turn::tilt`]), the text has the places of the linear axes, which carry the pivot. The
/// controller does not need to know the machine, and must not add a compensation of its own (`G43.4`).
///
/// If the work turns while the tool cuts, each movement has its time instead of a speed (`G93`), because
/// controllers do not agree about what a speed means for millimetres and degrees together.
///
/// With [`Settings::volumetric`], the amount of filament is its volume, so it does not depend on the diameter. The
/// diameter is part of `M200`, and the controller calculates the length from it.
///
/// Filament is given for each movement (`M83`). The rounding error of the total is carried
/// to the next movement, so it never adds up.
///
/// # References
///
/// - [G-code](https://en.wikipedia.org/wiki/G-code)
/// - [Error diffusion](https://en.wikipedia.org/wiki/Error_diffusion)
/// - [Marlin's commands](https://marlinfw.org/meta/gcode/)
/// - [Marlin: firmware retraction, G10](https://marlinfw.org/docs/gcode/G010.html)
/// - [Marlin: linear advance, M900](https://marlinfw.org/docs/gcode/M900.html)
/// - [Klipper: pressure advance](https://www.klipper3d.org/Pressure_Advance.html)
/// - [Marlin: volumetric extrusion, M200](https://marlinfw.org/docs/gcode/M200.html)
/// - [Feeds and speeds: inverse time, G93](https://linuxcnc.org/docs/html/gcode/g-code.html#gcode:g93-g94-g95)
/// - [Printhor's commands](https://github.com/printhor-labs/printhor)
/// - [Grbl: laser mode](https://github.com/gnea/grbl/wiki/Grbl-v1.1-Laser-Mode)
pub fn write(
    program: &Verified,
    settings: &Settings,
    tolerance: &Tolerance,
) -> Result<String, WriteError> {
    Ok(write_with_lines(program, settings, tolerance)?.0)
}

/// The same as [`write()`], and for each step of the program the number of lines up to its end. So
/// what a machine does can be found in the program.
pub fn write_with_lines(
    program: &Verified,
    settings: &Settings,
    tolerance: &Tolerance,
) -> Result<(String, Vec<u32>), WriteError> {
    let diameter = settings.filament_diameter;
    if !(diameter.is_finite() && diameter > 0.0) {
        return Err(WriteError::FilamentDiameter { diameter });
    }
    let Retraction { length, speed } = settings.retraction;
    let is_possible = length.is_finite() && length >= 0.0 && speed.is_finite() && speed > 0.0;
    if !is_possible {
        return Err(WriteError::Retraction { length, speed });
    }
    let output = tolerance.output;
    let fine_enough = output > ARC_ROUNDING;
    if !fine_enough {
        return Err(WriteError::ToleranceTooFine { output });
    }
    let full_power = settings.full_power;
    if !(full_power.is_finite() && full_power > 0.0) {
        return Err(WriteError::FullPower { full_power });
    }
    let full_speed = settings.full_speed;
    if !(full_speed.is_finite() && full_speed > 0.0) {
        return Err(WriteError::FullSpeed { full_speed });
    }
    let is_grbl = settings.dialect == Dialect::Grbl;
    let steps = &program.program().steps;
    let is_cut = |step: &Step| matches!(step, Step::Work(work) if !matches!(work.engagement, Engagement::Deposit { .. }));
    let is_cutting = is_grbl || settings.dialect == Dialect::Printhor && steps.iter().any(is_cut);
    let is_for_printer = |step: &Step| matches!(step, Step::Work(work) if matches!(work.engagement, Engagement::Deposit { .. }));
    let is_wrong = |step: &Step| match step {
        Step::Work(_) => is_for_printer(step) == is_cutting,
        _ => false,
    };
    if let Some(step) = steps.iter().position(is_wrong) {
        return Err(WriteError::Dialect { step });
    }
    let turns = |step: &Step| matches!(step, Step::Lean(_) | Step::Event(Event::Turn(_)));
    if let Some(step) = steps
        .iter()
        .position(turns)
        .filter(|_| !is_grbl && settings.dialect != Dialect::Printhor)
    {
        return Err(WriteError::Rotary { step });
    }
    let (firmware, wait) = match settings.dialect {
        Dialect::Marlin => ("Marlin", "R"),
        Dialect::Klipper => ("Klipper", "S"),
        Dialect::Printhor => ("Printhor", "R"),
        Dialect::Grbl => ("GRBL", ""),
    };

    let advance = settings.pressure_advance.filter(|_| !is_cutting);
    if let Some(factor) = advance.filter(|factor| !(*factor >= 0.0 && factor.is_finite())) {
        return Err(WriteError::PressureAdvance { factor });
    }
    let advance = advance.map(|factor| match settings.dialect {
        Dialect::Klipper => format!("SET_PRESSURE_ADVANCE ADVANCE={factor}\n"),
        _ => format!("M900 K{factor} ; pressure advance\n"),
    });
    let is_volumetric = settings.volumetric && settings.dialect == Dialect::Printhor && !is_cutting;
    let [start, end] = [&settings.start, &settings.end].map(|own| {
        let own = if is_cutting { "" } else { own.trim() };
        own.lines().map(str::trim_end).collect::<Vec<_>>()
    });

    let mut writer = Writer {
        text: String::new(),
        shapes: Shapes {
            arcs: settings.arcs,
            splines: settings.splines && settings.dialect == Dialect::Printhor,
        },
        tolerance: output - POINT_ROUNDING,
        sliver: if is_cutting {
            0
        } else {
            SLIVER.min((output * PER_MM / 2.0) as i64)
        },
        width_step: 2.0 * output,
        area: if is_volumetric {
            1.0
        } else {
            filament_area(diameter)
        },
        is_retracted_by_firmware: settings.firmware_retraction,
        retraction: Retraction {
            length: if is_volumetric {
                length * filament_area(diameter)
            } else {
                length
            },
            speed,
        },
        wait,
        position: None,
        speed: None,
        filament: 0.0,
        written_filament: 0,
        is_grbl,
        is_cutting,
        full_power,
        full_speed,
        has_tool_changer: settings.has_tool_changer,
        origin: settings.origin,
        power: 0,
        written_power: None,
        angles: [None; 3],
        stands: Turn::NONE,
        tool: None,
        place: Affine3::IDENTITY,
        tip: Point3::ORIGIN,
        has_times: false,
    };
    writer
        .text
        .push_str(&format!("; Generated by Slicerin for {firmware}.\n"));
    if is_cutting {
        let tilts =
            |step: &Step| matches!(step, Step::Event(Event::Turn(turn)) if turn.tilt.is_some());
        if !is_grbl && steps.iter().any(turns) {
            writer.text.push_str(
                "; Never run it with a firmware without rotary axes: it would ignore them, and the tool would hit the part.\n",
            );
        }
        writer.text.push_str(if steps.iter().any(tilts) {
            "; Set the origin on the table, on its axis, with the tip of the tool and the head upright, and all axes \
             that turn to zero, before running it.\n\
             ; The places of X, Y and Z are only right for the pivot in the settings and the length of each tool.\n"
        } else if steps.iter().any(turns) {
            "; Set the origin where the rotary axes meet, and all axes that turn to zero, before running it.\n"
        } else {
            "; Set the origin of the work before running it.\n"
        });
        writer.text.push_str(
            "\
             G21 ; millimetres\n\
             G90 ; absolute coordinates\n\
             G17 ; arcs in the XY plane\n\
             G94 ; speeds per minute\n",
        );
        if is_grbl {
            writer.text.push_str("G54 ; origin of the work\n");
        }
    } else if !steps.contains(&Step::Event(Event::Home)) {
        writer
            .text
            .push_str("; Home the machine before running it.\n");
    }
    if !is_cutting {
        writer.text.push_str(MODES);
    }
    let count = |text: &str| text.bytes().filter(|byte| *byte == b'\n').count() as u32;
    let mut lines = count(&writer.text);
    let mut ends = Vec::with_capacity(steps.len());
    // What the user wants goes between the preparation and the first movement, and after the last one.
    // The filament moves too, and its amounts depend on `M200`.
    let is_movement = |step: &Step| {
        !matches!(step, Step::Event(_))
            || matches!(step, Step::Event(Event::Retract | Event::Prime))
    };
    let first = steps.iter().position(is_movement).unwrap_or(steps.len());
    let last = steps
        .iter()
        .rposition(is_movement)
        .map_or(steps.len(), |last| last + 1);
    let preparation = Preparation::new(&start);
    for (index, step) in steps.iter().enumerate() {
        if index == first {
            lines += writer.begin(
                &start,
                &preparation,
                &steps[..first],
                advance.as_deref(),
                is_volumetric.then_some(diameter),
            );
        }
        if index == last {
            lines += writer.end(&end, is_volumetric);
        }
        if index < first && preparation.replaces(step) {
            ends.push(lines);
            continue;
        }
        let is_event = matches!(step, Step::Event(_));
        if let Some(end) = ends
            .last_mut()
            .filter(|_| !is_event && writer.position.is_none())
        {
            // The way to the start of the first movement is not part of it.
            *end = lines + if is_cutting { 2 } else { 1 };
        }
        let before = writer.text.len();
        match step {
            Step::Travel(travel) => writer.follow(&travel.curve, travel.speed, None),
            Step::Work(work) => writer.work(work),
            Step::Lean(lean) => writer.lean(lean),
            Step::Event(event) => writer.event(event),
        }
        lines += count(&writer.text[before..]);
        ends.push(lines);
    }
    if first < steps.len() && last == steps.len() {
        writer.end(&end, is_volumetric);
    }
    if writer.has_times {
        // Whatever runs next expects speeds.
        writer.text.push_str("G94 ; speeds per minute\n");
        if let Some(end) = ends.last_mut() {
            *end += 1;
        }
    }
    Ok((writer.text, ends))
}

/// How a print gives its coordinates and its filament.
const MODES: &str = "\
    G21 ; millimetres\n\
    G90 ; absolute coordinates\n\
    M83 ; relative filament\n";

/// Which of the preparations of a print the commands of the user do themselves.
#[derive(Default)]
struct Preparation {
    homes: bool,
    /// Whether the bed and the nozzle get a temperature, and whether the machine waits for it.
    heats: [bool; 2],
    waits: [bool; 2],
}

impl Preparation {
    fn new(commands: &[&str]) -> Self {
        let mut found = Self::default();
        for line in commands {
            match line.split([' ', '\t', ';']).find(|word| !word.is_empty()) {
                Some("G28") => found.homes = true,
                Some("M140") => found.heats[0] = true,
                Some("M190") => (found.heats[0], found.waits[0]) = (true, true),
                Some("M104") => found.heats[1] = true,
                Some("M109") => (found.heats[1], found.waits[1]) = (true, true),
                _ => {}
            }
        }
        found
    }

    fn index(heater: Heater) -> usize {
        match heater {
            Heater::Bed => 0,
            Heater::Nozzle => 1,
        }
    }

    /// Whether the commands of the user take the place of this step.
    fn replaces(&self, step: &Step) -> bool {
        match step {
            Step::Event(Event::Home) => self.homes,
            Step::Event(Event::Temperature { heater, .. }) => self.heats[Self::index(*heater)],
            _ => false,
        }
    }

    /// Whether the machine still has to wait for the heater of this step after those commands.
    fn still_waits(&self, step: &Step) -> bool {
        match step {
            Step::Event(Event::Temperature {
                heater, wait: true, ..
            }) => {
                let index = Self::index(*heater);
                self.heats[index] && !self.waits[index]
            }
            _ => false,
        }
    }
}

/// Writes commands and remembers what the machine knows.
struct Writer {
    text: String,
    shapes: Shapes,
    tolerance: f64,
    /// The longest line that is left out, in units.
    sliver: i64,
    /// Largest change of the width of a bead within a movement.
    width_step: f64,
    is_retracted_by_firmware: bool,
    /// Material for each unit of filament: the section of the filament in mm², or 1 if its amounts are volumes.
    area: f64,
    /// The parameter for a temperature that must be reached.
    wait: &'static str,
    retraction: Retraction,
    /// Current position, in units. `None` before the first movement.
    position: Option<[i64; 3]>,
    /// Current speed, in units.
    speed: Option<i64>,
    /// Filament needed so far, in mm or mm³.
    filament: f64,
    /// Filament written so far, in units.
    written_filament: i64,
    is_grbl: bool,
    /// Whether the machine has a beam or a cutter.
    is_cutting: bool,
    full_power: f64,
    full_speed: f64,
    has_tool_changer: bool,
    origin: Vec3,
    /// Power of the beam while it works, in the numbers of the controller.
    power: i64,
    /// The latest power that was written.
    written_power: Option<i64>,
    /// Where the rotary axes are, in units.
    angles: [Option<i64>; 3],
    /// How the work and the head are turned, and the tool in it.
    stands: Turn,
    tool: Option<Tool>,
    /// From the coordinates of the curves to those of the linear axes.
    place: Affine3,
    /// Where the tip is, in the coordinates of the curves.
    tip: Point3,
    /// Whether the numbers after F are times and not speeds.
    has_times: bool,
}

impl Writer {
    /// Writes what comes before the first movement: the commands of the user, the pressure advance, and `M200` with the diameter of the
    /// filament if its amounts are volumes. Returns the number of lines.
    fn begin(
        &mut self,
        own: &[&str],
        preparation: &Preparation,
        before: &[Step],
        advance: Option<&str>,
        diameter: Option<f64>,
    ) -> u32 {
        let start = self.text.len();
        if !own.is_empty() {
            self.lines(own);
            for step in before.iter().filter(|step| preparation.still_waits(step)) {
                if let Step::Event(event) = step {
                    self.event(event);
                }
            }
            // They may have changed the modes, and nobody knows where the nozzle is.
            self.text.push_str(MODES);
            (self.position, self.speed) = (None, None);
        }
        self.text.push_str(advance.unwrap_or_default());
        if let Some(diameter) = diameter {
            self.text
                .push_str(&format!("M200 S1 D{diameter} ; filament in mm3\n"));
        }
        self.count_from(start)
    }

    /// Writes what comes after the last movement, with filament as a length again. Returns the number of lines.
    fn end(&mut self, own: &[&str], is_volumetric: bool) -> u32 {
        let start = self.text.len();
        if is_volumetric {
            self.text.push_str("M200 S0 ; filament in mm\n");
        }
        self.lines(own);
        self.count_from(start)
    }

    fn lines(&mut self, lines: &[&str]) {
        for line in lines {
            self.text.push_str(line);
            self.text.push('\n');
        }
    }

    fn count_from(&self, start: usize) -> u32 {
        self.text[start..]
            .bytes()
            .filter(|byte| *byte == b'\n')
            .count() as u32
    }

    /// A movement has a constant flow. If the width or the height changes, the curve is divided.
    fn work(&mut self, work: &Work) {
        let change = match work.engagement {
            Engagement::Deposit { width, height } => {
                width.change().abs().max(height.change().abs())
            }
            Engagement::Beam { power, .. } => {
                let full = if self.is_grbl { self.full_power } else { FULL };
                self.power = (power * full).round() as i64;
                if !self.is_grbl && self.written_power != Some(self.power) {
                    // It takes effect with the next movement that is not a travel.
                    self.text.push_str(&format!("M4 S{}\n", self.power));
                    self.written_power = Some(self.power);
                }
                return self.follow(&work.curve, work.speed, Some(0.0));
            }
            Engagement::Mill { .. } => {
                return self.follow(&work.curve, work.speed, Some(0.0));
            }
        };
        let count = (change / self.width_step).ceil();
        let count = count.max(1.0) as u32;
        let length = work.curve.length(LENGTH_ACCURACY);
        let share = |i: u32| f64::from(i) / f64::from(count);
        let parameter = |i: u32| match i {
            0 => 0.0,
            i if i == count => 1.0,
            i => {
                let curve = &work.curve;
                curve.parameter_at_length(length * share(i), LENGTH_ACCURACY)
            }
        };
        for i in 0..count {
            let volume = work.engagement.volume(length, share(i), share(i + 1));
            // A part without length has no material either, unless it is the only one.
            let part = if count == 1 {
                Some(work.curve.clone())
            } else {
                work.curve.trim(parameter(i), parameter(i + 1))
            };
            match part {
                Some(part) => self.follow(&part, work.speed, Some(volume)),
                None => self.filament += volume / self.area,
            }
        }
    }

    /// Turns the work or the head as fast as the axes can. The linear axes follow the pivot of a head in small steps, so
    /// that the tip does not come lower.
    fn turn(&mut self, turn: Turn) {
        let tool = self.tool;
        let ways = turn.movements_from(Some(&self.stands), self.tip, tool.as_ref(), self.tolerance);
        let count = ways.len().max(1);
        let before = self.stands.angles;
        for index in 1..=count {
            // The last one has the angles without any rounding.
            let share = index as f64 / count as f64;
            let angles = [0, 1, 2].map(|axis| {
                turn.angles[axis].map(|to| {
                    let from = before[axis].unwrap_or(0.0);
                    let angle = if index == count {
                        to
                    } else {
                        from + (to - from) * share
                    };
                    (angle * PER_DEGREE).round() as i64
                })
            });
            self.text.push_str("G0");
            if let (Some(way), Some(from)) = (ways.get(index - 1), self.position) {
                let to = units(way.axes(1.0).tip - self.origin);
                for (axis, letter) in ["X", "Y", "Z"].into_iter().enumerate() {
                    if from[axis] != to[axis] {
                        self.word(letter, to[axis], PER_MM);
                    }
                }
                self.position = Some(to);
            }
            for (letter, angle) in ["A", "B", "C"].into_iter().zip(angles) {
                if let Some(angle) = angle {
                    self.word(letter, angle, PER_DEGREE);
                }
            }
            self.text.push('\n');
            self.angles = angles;
        }
        self.stands = turn;
        self.place = turn.in_machine(tool.as_ref());
    }

    /// A curve in the XY plane of an upright head, whose place may still be turned about Z.
    fn placed(&self, shape: Shape) -> Shape {
        let place = |point: Point2| {
            let placed = self.place * Point3::new(point.x, point.y, 0.0);
            Point2::new(placed.x, placed.y)
        };
        match shape {
            Shape::Line => Shape::Line,
            Shape::Arc {
                center,
                is_clockwise,
            } => Shape::Arc {
                center: place(center),
                is_clockwise,
            },
            Shape::Spline(points) => Shape::Spline(points.map(place)),
        }
    }

    /// Moves all axes at once, in a time.
    fn lean(&mut self, lean: &Lean) {
        let to = units(lean.motion.axes(1.0).tip - self.origin);
        let degrees = lean.degrees(1.0);
        let angles = degrees.map(|angle| angle.map(|angle| (angle * PER_DEGREE).round() as i64));
        let has_moved = self.position != Some(to) || self.angles != angles;
        if !has_moved {
            return; // Shorter than what can be written.
        }
        if !self.has_times {
            self.text.push_str("G93 ; times instead of speeds\n");
            (self.has_times, self.speed) = (true, None);
        }
        self.text.push_str("G1");
        for (axis, letter) in ["X", "Y", "Z"].into_iter().enumerate() {
            if self.position.is_none_or(|from| from[axis] != to[axis]) {
                self.word(letter, to[axis], PER_MM);
            }
        }
        for (axis, letter) in ["A", "B", "C"].into_iter().enumerate() {
            if let Some(angle) = angles[axis].filter(|_| self.angles[axis] != angles[axis]) {
                self.word(letter, angle, PER_DEGREE);
            }
        }
        // How often it could be done in a minute. It only counts for this line.
        let times = (60.0 / lean.seconds * PER_TIME).round() as i64;
        self.word("F", times.max(1), PER_TIME);
        self.text.push('\n');
        (self.position, self.angles) = (Some(to), angles);
    }

    /// Moves along a curve while depositing a volume, in mm³.
    fn follow(&mut self, curve: &Curve3, speed: f64, volume: Option<f64>) {
        if self.position.is_none() {
            let start = Lowered {
                to: self.place * curve.start(),
                share: 0.0,
                shape: Shape::Line,
            };
            if self.is_cutting {
                // First up, because nobody knows what is in between.
                let height = units(start.to - self.origin)[2];
                self.text.push_str("G0");
                self.word("Z", height, PER_MM);
                if !self.is_grbl {
                    self.speed(speed);
                }
                self.text.push('\n');
            }
            self.move_to(&start, speed, false);
        }
        let start = self.filament;
        let filament = volume.unwrap_or(0.0) / self.area;
        let shapes = if self.stands.is_upright() {
            self.shapes
        } else {
            // The controller only has curves in the XY plane.
            Shapes {
                arcs: false,
                splines: false,
            }
        };
        // What was left out before this curve makes its first movement start elsewhere.
        let begin = units(self.place * curve.start() - self.origin);
        let missing = self.position.map_or(0.0, |from| distance(from, begin));
        let tolerance = self.tolerance - missing.min(self.sliver as f64) / PER_MM;
        let moves = lower(curve, shapes, tolerance);
        if volume.is_some() && matches!(moves[..], [only] if self.is_sliver(&only)) {
            // The next movement starts here, and takes its filament. The distance counts from what
            // was written, so that many of them do not add up.
            self.filament = start + filament;
            self.tip = curve.end();
            return;
        }
        for mut lowered in moves {
            if self.stands.tilt.is_some() {
                lowered.shape = self.placed(lowered.shape);
                lowered.to = self.place * lowered.to;
            }
            self.filament = start + filament * lowered.share;
            self.move_to(&lowered, speed, volume.is_some());
        }
        self.filament = start + filament;
        self.tip = curve.end();
    }

    fn move_to(&mut self, lowered: &Lowered, speed: f64, is_work: bool) {
        let to = units(lowered.to - self.origin);
        let from = self.position;
        if from == Some(to) {
            return; // Shorter than what can be written. The next one takes its filament.
        }
        self.text.push_str(match lowered.shape {
            Shape::Arc { is_clockwise, .. } if is_clockwise => "G2",
            Shape::Arc { .. } => "G3",
            Shape::Spline(_) => "G5",
            Shape::Line if is_work => "G1",
            Shape::Line => "G0",
        });
        for (axis, letter) in ["X", "Y", "Z"].into_iter().enumerate() {
            // Curves always give X and Y, because a controller may need both.
            let needed = lowered.shape != Shape::Line && axis < 2;
            if needed || from.is_none_or(|from| from[axis] != to[axis]) {
                self.word(letter, to[axis], PER_MM);
            }
        }
        if let Some(from) = from {
            match lowered.shape {
                Shape::Line => {}
                Shape::Arc { center, .. } => self.offset(["I", "J"], center, from),
                Shape::Spline([first, second]) => {
                    self.offset(["I", "J"], first, from);
                    self.offset(["P", "Q"], second, to);
                }
            }
        }
        if is_work {
            let total = (self.filament * PER_FILAMENT_MM).round() as i64;
            if total > self.written_filament {
                self.word("E", total - self.written_filament, PER_FILAMENT_MM);
                self.written_filament = total;
            }
        }
        if let Some(written) = self.written_power.filter(|_| self.is_grbl) {
            let power = if is_work { self.power } else { 0 };
            if power != written {
                self.word("S", power, 1.0);
                self.written_power = Some(power);
            }
        }
        // These controllers always travel as fast as they can.
        if is_work || !self.is_grbl {
            self.speed(speed);
        }
        self.text.push('\n');
        self.position = Some(to);
    }

    /// Whether a movement is a line that is too short to be worth it.
    fn is_sliver(&self, lowered: &Lowered) -> bool {
        let to = units(self.place * lowered.to - self.origin);
        lowered.shape == Shape::Line
            && self
                .position
                .is_some_and(|from| distance(from, to) <= self.sliver as f64)
    }

    /// Writes a point as its distance from a position.
    fn offset(&mut self, letters: [&str; 2], point: Point2, from: [i64; 3]) {
        let point = point - Vec2::new(self.origin.x, self.origin.y);
        for (letter, value, from) in [
            (letters[0], point.x, from[0]),
            (letters[1], point.y, from[1]),
        ] {
            let offset = (value * PER_MM - from as f64).round() as i64;
            self.word(letter, offset, PER_MM);
        }
    }

    /// Ends a line with the speed, in mm/s, if it changes.
    fn speed(&mut self, speed: f64) {
        let speed = ((speed * 60.0 * PER_SPEED).round() as i64).max(1);
        if self.speed != Some(speed) {
            self.word("F", speed, PER_SPEED);
            self.speed = Some(speed);
        }
    }

    /// Moves only the filament. The rounded length is the same in both directions, so
    /// it does not change the total.
    fn move_filament(&mut self, direction: i64) {
        if self.is_retracted_by_firmware {
            let command = if direction < 0 { "G10\n" } else { "G11\n" };
            return self.text.push_str(command);
        }
        let length = (self.retraction.length * PER_FILAMENT_MM).round() as i64;
        if length > 0 {
            self.text.push_str("G1");
            self.word("E", direction * length, PER_FILAMENT_MM);
            self.speed(self.retraction.speed);
            self.text.push('\n');
        }
    }

    /// Temperatures use the parameter that also waits for the heater to cool down.
    ///
    /// # References
    ///
    /// - [Klipper: G-codes](https://www.klipper3d.org/G-Codes.html)
    /// - [Marlin: M109](https://marlinfw.org/docs/gcode/M109.html)
    fn event(&mut self, event: &Event) {
        if let Event::Tool(tool) = event {
            self.tool = Some(*tool);
            self.place = self.stands.in_machine(Some(tool));
        }
        let line = match *event {
            Event::Temperature {
                heater,
                celsius,
                wait,
            } => {
                let command = match (heater, wait) {
                    (Heater::Nozzle, false) => "M104 S",
                    (Heater::Nozzle, true) => "M109 ",
                    (Heater::Bed, false) => "M140 S",
                    (Heater::Bed, true) => "M190 ",
                };
                let parameter = if wait { self.wait } else { "" };
                format!("{command}{parameter}{}", celsius.round())
            }
            Event::Fan(speed) => match (speed * 255.0).round() {
                0.0 => "M107".to_owned(),
                speed => format!("M106 S{speed}"),
            },
            // In seconds.
            Event::Dwell(seconds) if self.is_grbl => {
                let milliseconds = (seconds * 1000.0).round() as i64;
                self.text.push_str("G4");
                self.word("P", milliseconds, 1000.0);
                self.text.push('\n');
                return;
            }
            Event::Dwell(seconds) => format!("G4 P{}", (seconds * 1000.0).round()),
            Event::Home => {
                self.position = None;
                if self.is_grbl { "$H" } else { "G28" }.to_owned()
            }
            // The power adapts to the speed, and is zero while the machine stands still.
            // Printhor turns it off in each travel, so it only gets it before the work.
            Event::Beam(true) if !self.is_grbl => return,
            Event::Beam(true) => {
                self.written_power = Some(0);
                "M4 S0".to_owned()
            }
            Event::Beam(false) => {
                self.written_power = None;
                "M5".to_owned()
            }
            Event::Coolant(true) => "M8".to_owned(),
            Event::Coolant(false) => "M9".to_owned(),
            Event::Spindle(0.0) => "M5".to_owned(),
            Event::Spindle(speed) if !self.is_grbl => {
                let share = (speed / self.full_speed * FULL).round();
                format!("M3 S{}", share.clamp(1.0, FULL))
            }
            Event::Spindle(speed) => format!("M3 S{}", speed.round()),
            Event::Tool(tool) if self.has_tool_changer => format!("T{} M6", tool.number),
            Event::Tool(tool) => {
                let (diameter, corner) = (2.0 * tool.cutter.radius(), tool.cutter.corner());
                let number = tool.number;
                format!(
                    "M0 ; put in tool {number}, diameter {diameter} mm, edge radius {corner} mm, \
                     and go on"
                )
            }
            Event::Turn(ref turn) => return self.turn(**turn),
            Event::Retract => return self.move_filament(-1),
            Event::Prime => return self.move_filament(1),
        };
        self.text.push_str(&line);
        self.text.push('\n');
    }

    fn word(&mut self, letter: &str, units: i64, per_unit: f64) {
        let number = Decimal {
            units,
            per_unit: per_unit as i64,
        };
        // Writing to a string cannot fail.
        let _ = write!(self.text, " {letter}{number}");
    }
}

fn units(point: Point3) -> [i64; 3] {
    [point.x, point.y, point.z].map(|x| (x * PER_MM).round() as i64)
}

/// The distance between two positions, in units.
fn distance(a: [i64; 3], b: [i64; 3]) -> f64 {
    let squares = a.iter().zip(b).map(|(a, b)| (b - a).pow(2));
    (squares.sum::<i64>() as f64).sqrt()
}

/// A decimal number without trailing zeros. It is calculated with integers, so it is the
/// same on all platforms.
struct Decimal {
    units: i64,
    /// A power of ten.
    per_unit: i64,
}

impl fmt::Display for Decimal {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        let (whole, mut rest) = (
            self.units.abs() / self.per_unit,
            self.units.abs() % self.per_unit,
        );
        if self.units < 0 {
            f.write_str("-")?;
        }
        write!(f, "{whole}")?;
        if rest > 0 {
            f.write_str(".")?;
        }
        let mut place = self.per_unit / 10;
        while rest > 0 {
            write!(f, "{}", rest / place)?;
            rest %= place;
            place /= 10;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn numbers_are_short_and_exact() {
        for (units, text) in [
            (0, "0"),
            (1, "0.001"),
            (-50, "-0.05"),
            (-1200, "-1.2"),
            (205_000, "205"),
            (10_010, "10.01"),
        ] {
            let number = Decimal {
                units,
                per_unit: 1000,
            };
            assert_eq!(number.to_string(), text);
        }
    }
}

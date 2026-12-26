//! From programs to text.

use std::fmt::{self, Write as _};

use slicerin_kernel::{Curve, Curve3, Point2, Point3, Tolerance};
use slicerin_motion::{Engagement, Event, Heater, Step, Verified, Work};
use thiserror::Error;

use crate::filament_area;
use crate::lower::{Lowered, Shape, Shapes, lower};

/// Units of a coordinate: thousandths of a millimetre.
const PER_MM: f64 = 1e3;
/// Units of an amount of filament: hundred-thousandths of a millimetre.
const PER_FILAMENT_MM: f64 = 1e5;
/// Units of a speed: tenths of a millimetre per minute.
const PER_SPEED: f64 = 10.0;

/// Largest distance between a point and its rounded coordinates, `√3 / 2` units.
const POINT_ROUNDING: f64 = 0.9e-3;

/// Largest error of an arc whose ends and centre are rounded, in mm. The centre is wrong
/// by up to `√2 / 2` units, the radius by twice as much, and the height by half a unit.
const ARC_ROUNDING: f64 = 2.5e-3;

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
    /// Marlin's commands, and cubic splines, `G5`.
    Printhor,
}

/// How to write a program.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Settings {
    /// The commands to use.
    pub dialect: Dialect,
    /// Diameter of the filament, in mm.
    pub filament_diameter: f64,
    /// Whether the controller understands arcs, `G2` and `G3`, and with
    /// [`Dialect::Printhor`] also splines, `G5`.
    pub arcs: bool,
    /// How to hold back the filament while travelling.
    pub retraction: Retraction,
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
    #[error("a retraction of {length} mm at {speed} mm/s is not possible")]
    Retraction {
        /// The length, in mm.
        length: f64,
        /// The speed, in mm/s.
        speed: f64,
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
/// Filament is given for each movement (`M83`). The rounding error of the total is carried
/// to the next movement, so it never adds up.
///
/// # References
///
/// - [G-code](https://en.wikipedia.org/wiki/G-code)
/// - [Error diffusion](https://en.wikipedia.org/wiki/Error_diffusion)
/// - [Marlin's commands](https://marlinfw.org/meta/gcode/)
/// - [Printhor's commands](https://github.com/printhor-labs/printhor)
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
    let (firmware, wait) = match settings.dialect {
        Dialect::Marlin => ("Marlin", "R"),
        Dialect::Klipper => ("Klipper", "S"),
        Dialect::Printhor => ("Printhor", "R"),
    };

    let mut writer = Writer {
        text: String::new(),
        shapes: Shapes {
            arcs: settings.arcs,
            splines: settings.arcs && settings.dialect == Dialect::Printhor,
        },
        tolerance: output - POINT_ROUNDING,
        width_step: 2.0 * output,
        area: filament_area(diameter),
        retraction: settings.retraction,
        wait,
        position: None,
        speed: None,
        filament: 0.0,
        written_filament: 0,
    };
    let steps = &program.program().steps;
    writer
        .text
        .push_str(&format!("; Generated by Slicerin for {firmware}.\n"));
    if !steps.contains(&Step::Event(Event::Home)) {
        writer
            .text
            .push_str("; Home the machine before running it.\n");
    }
    writer.text.push_str(
        "G21 ; millimetres\n\
         G90 ; absolute coordinates\n\
         M83 ; relative filament\n",
    );
    let count = |text: &str| text.bytes().filter(|byte| *byte == b'\n').count() as u32;
    let mut lines = count(&writer.text);
    let mut ends = Vec::with_capacity(steps.len());
    for step in steps {
        let is_event = matches!(step, Step::Event(_));
        if let Some(end) = ends
            .last_mut()
            .filter(|_| !is_event && writer.position.is_none())
        {
            // The way to the start of the first movement is not part of it.
            *end = lines + 1;
        }
        let before = writer.text.len();
        match step {
            Step::Travel(travel) => writer.follow(&travel.curve, travel.speed, None),
            Step::Work(work) => writer.work(work),
            Step::Event(event) => writer.event(*event),
        }
        lines += count(&writer.text[before..]);
        ends.push(lines);
    }
    Ok((writer.text, ends))
}

/// Writes commands and remembers what the machine knows.
struct Writer {
    text: String,
    shapes: Shapes,
    tolerance: f64,
    /// Largest change of the width of a bead within a movement.
    width_step: f64,
    /// Section of the filament, in mm².
    area: f64,
    /// The parameter for a temperature that must be reached.
    wait: &'static str,
    retraction: Retraction,
    /// Current position, in units. `None` before the first movement.
    position: Option<[i64; 3]>,
    /// Current speed, in units.
    speed: Option<i64>,
    /// Filament needed so far, in mm.
    filament: f64,
    /// Filament written so far, in units.
    written_filament: i64,
}

impl Writer {
    /// A movement has a constant flow. If the width changes, the curve is divided.
    fn work(&mut self, work: &Work) {
        let Engagement::Deposit { width, .. } = work.engagement;
        let count = ((width.end - width.start).abs() / self.width_step).ceil();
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

    /// Moves along a curve while depositing a volume, in mm³.
    fn follow(&mut self, curve: &Curve3, speed: f64, volume: Option<f64>) {
        if self.position.is_none() {
            let start = Lowered {
                to: curve.start(),
                share: 0.0,
                shape: Shape::Line,
            };
            self.move_to(&start, speed, false);
        }
        let start = self.filament;
        let filament = volume.unwrap_or(0.0) / self.area;
        for lowered in lower(curve, self.shapes, self.tolerance) {
            self.filament = start + filament * lowered.share;
            self.move_to(&lowered, speed, volume.is_some());
        }
        self.filament = start + filament;
    }

    fn move_to(&mut self, lowered: &Lowered, speed: f64, is_work: bool) {
        let to = units(lowered.to);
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
        self.speed(speed);
        self.text.push('\n');
        self.position = Some(to);
    }

    /// Writes a point as its distance from a position.
    fn offset(&mut self, letters: [&str; 2], point: Point2, from: [i64; 3]) {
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
    fn event(&mut self, event: Event) {
        let line = match event {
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
            Event::Dwell(seconds) => format!("G4 P{}", (seconds * 1000.0).round()),
            Event::Home => {
                self.position = None;
                "G28".to_owned()
            }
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

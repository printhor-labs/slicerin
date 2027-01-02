//! From text back to movements.

use std::f64::consts::TAU;

use slicerin_kernel::{Arc2, Arc3, Bezier, Curve3, Frame, Line, Point2, Point3, Vec3};
use slicerin_motion::{Event, Heater};
use thiserror::Error;

use crate::filament_area;

/// What a command does.
#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    /// Moves the tool.
    Move(Move),
    /// Changes the state of the machine.
    Event(Event),
}

/// A movement of the tool.
#[derive(Debug, Clone, PartialEq)]
pub struct Move {
    /// The path.
    pub curve: Curve3,
    /// Speed, in mm/s.
    pub speed: f64,
    /// Material deposited, in mm³.
    pub volume: f64,
}

/// Why a text cannot be read.
#[derive(Debug, Clone, PartialEq, Error)]
#[error("line {line}: {kind}")]
pub struct ParseError {
    /// The line, counted from one.
    pub line: usize,
    /// What is wrong.
    pub kind: ParseErrorKind,
}

/// What is wrong with a line.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum ParseErrorKind {
    /// It is not made of letters followed by numbers.
    #[error("`{0}` is not a letter followed by a number")]
    Word(String),
    /// A letter appears twice.
    #[error("`{0}` is repeated")]
    Repeated(char),
    /// The command is not one of those that [`write()`](crate::write()) uses.
    #[error("the command `{0}` is not supported")]
    Unsupported(String),
    /// The command does not have this parameter, or not in this mode.
    #[error("the parameter `{0}` is not supported here")]
    Parameter(char),
    /// The command needs a parameter.
    #[error("the parameter `{0}` is missing or not valid")]
    Missing(char),
    /// The first movement does not give all coordinates.
    #[error("the position is not known yet")]
    UnknownPosition,
}

/// Reads the commands that [`write()`](crate::write()) uses. It never panics. Those of the user at the start and the
/// end ([`Settings::start`](crate::Settings::start)) may be others, which are an error.
///
/// The first movement, and the first one after homing, must give all coordinates. It only
/// sets the position, because where the tool comes from is unknown.
///
/// # References
///
/// - [G-code](https://en.wikipedia.org/wiki/G-code)
/// - [Marlin's commands](https://marlinfw.org/meta/gcode/)
pub fn parse(text: &str, filament_diameter: f64) -> Result<Vec<Command>, ParseError> {
    let mut reader = Reader {
        position: None,
        speed: None,
        is_relative: false,
        section: filament_area(filament_diameter),
        is_volumetric: false,
    };
    let mut commands = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let command = Words::read(line).and_then(|words| match words {
            Some(words) => reader.command(words),
            None => Ok(None),
        });
        let line = index + 1;
        commands.extend(command.map_err(|kind| ParseError { line, kind })?);
    }
    Ok(commands)
}

/// A command and its parameters.
struct Words {
    name: String,
    parameters: Vec<(char, f64)>,
}

impl Words {
    /// `None` if the line is empty or only has a comment.
    fn read(line: &str) -> Result<Option<Self>, ParseErrorKind> {
        let code = line.split(';').next().unwrap_or_default();
        let mut words = code.split_whitespace();
        // The commands of Klipper have names instead of letters. Only this one is used, like `M900`.
        let Some(first) = words
            .next()
            .filter(|first| *first != "SET_PRESSURE_ADVANCE")
        else {
            return Ok(None);
        };
        let mut parameters: Vec<(char, f64)> = Vec::new();
        for word in words {
            let (letter, value) = read_word(word)?;
            if parameters.iter().any(|(other, _)| *other == letter) {
                return Err(ParseErrorKind::Repeated(letter));
            }
            parameters.push((letter, value));
        }
        Ok(Some(Self {
            name: first.to_owned(),
            parameters,
        }))
    }

    /// Removes a parameter and returns its value.
    fn take(&mut self, letter: char) -> Option<f64> {
        let index = self.parameters.iter().position(|(l, _)| *l == letter)?;
        Some(self.parameters.remove(index).1)
    }

    /// The temperature to wait for: `R` for Marlin, where `S` would not wait while the heater
    /// cools down, or `S` for Klipper, which always does.
    fn target(&mut self) -> Result<f64, ParseErrorKind> {
        self.take('R').map_or_else(|| self.need('S'), Ok)
    }

    fn only_moves_filament(&self) -> bool {
        let has = |letter| self.parameters.iter().any(|(l, _)| *l == letter);
        has('E') && !['X', 'Y', 'Z'].into_iter().any(has)
    }

    fn need(&mut self, letter: char) -> Result<f64, ParseErrorKind> {
        self.take(letter).ok_or(ParseErrorKind::Missing(letter))
    }
}

/// Only plain decimal numbers. Rust would also accept `inf`, `NaN` and exponents.
fn read_word(word: &str) -> Result<(char, f64), ParseErrorKind> {
    let error = || ParseErrorKind::Word(word.to_owned());
    let mut characters = word.chars();
    let letter = characters.next().filter(char::is_ascii_uppercase);
    let number = characters.as_str();
    let is_plain = |c: char| c.is_ascii_digit() || matches!(c, '-' | '+' | '.');
    if !number.chars().all(is_plain) {
        return Err(error());
    }
    let value: f64 = number.parse().map_err(|_| error())?;
    let value = Some(value).filter(|value| value.is_finite());
    Ok((letter.ok_or_else(error)?, value.ok_or_else(error)?))
}

/// The kinds of movements.
enum Path {
    Line,
    Arc { is_clockwise: bool },
    Spline,
}

/// What the machine knows.
struct Reader {
    position: Option<Point3>,
    /// In mm/s.
    speed: Option<f64>,
    /// Whether filament is given for each movement.
    is_relative: bool,
    /// Section of the filament, in mm².
    section: f64,
    /// Whether filament is given as a volume.
    is_volumetric: bool,
}

impl Reader {
    fn command(&mut self, mut words: Words) -> Result<Option<Command>, ParseErrorKind> {
        let temperature = |heater, celsius, wait| {
            Command::Event(Event::Temperature {
                heater,
                celsius,
                wait,
            })
        };
        let command = match words.name.as_str() {
            "G1" if words.only_moves_filament() => Some(Command::Event(self.filament(&mut words)?)),
            "G0" | "G1" => self.travel(&mut words, Path::Line)?.map(Command::Move),
            "G2" => self
                .travel(&mut words, Path::Arc { is_clockwise: true })?
                .map(Command::Move),
            "G3" => self
                .travel(
                    &mut words,
                    Path::Arc {
                        is_clockwise: false,
                    },
                )?
                .map(Command::Move),
            "G5" => self.travel(&mut words, Path::Spline)?.map(Command::Move),
            "G4" => Some(Command::Event(Event::Dwell(words.need('P')? / 1000.0))),
            "G21" | "G90" => None,
            "G28" => {
                self.position = None;
                Some(Command::Event(Event::Home))
            }
            "M83" => {
                self.is_relative = true;
                None
            }
            "G10" => Some(Command::Event(Event::Retract)),
            "G11" => Some(Command::Event(Event::Prime)),
            // How the filament follows its speed changes neither the path nor the amount.
            "M900" => words.need('K').map(|_| None)?,
            "M200" => {
                let (is_on, diameter) = (words.take('S'), words.take('D'));
                let has_diameter = diameter.is_some_and(|diameter| diameter > 0.0);
                self.is_volumetric = is_on.map_or(has_diameter, |is_on| is_on != 0.0);
                None
            }
            "M104" => Some(temperature(Heater::Nozzle, words.need('S')?, false)),
            "M109" => Some(temperature(Heater::Nozzle, words.target()?, true)),
            "M140" => Some(temperature(Heater::Bed, words.need('S')?, false)),
            "M190" => Some(temperature(Heater::Bed, words.target()?, true)),
            "M106" => Some(Command::Event(Event::Fan(words.need('S')? / 255.0))),
            "M107" => Some(Command::Event(Event::Fan(0.0))),
            _ => return Err(ParseErrorKind::Unsupported(words.name)),
        };
        match words.parameters.first() {
            Some((letter, _)) => Err(ParseErrorKind::Parameter(*letter)),
            None => Ok(command),
        }
    }

    /// Filament that moves alone is retracted or primed. How far is not part of a program.
    fn filament(&mut self, words: &mut Words) -> Result<Event, ParseErrorKind> {
        if !self.is_relative {
            return Err(ParseErrorKind::Parameter('E'));
        }
        if let Some(speed) = words.take('F') {
            self.speed = Some(speed / 60.0).filter(|speed| *speed > 0.0);
        }
        let is_retract = words.need('E')? < 0.0;
        Ok(if is_retract {
            Event::Retract
        } else {
            Event::Prime
        })
    }

    /// Moves along a path of this kind.
    fn travel(&mut self, words: &mut Words, path: Path) -> Result<Option<Move>, ParseErrorKind> {
        let mut axis = |letter, current: Option<f64>| {
            let value = words.take(letter).or(current);
            value.ok_or(ParseErrorKind::UnknownPosition)
        };
        let from = self.position;
        let to = Point3::new(
            axis('X', from.map(|p| p.x))?,
            axis('Y', from.map(|p| p.y))?,
            axis('Z', from.map(|p| p.z))?,
        );
        if let Some(speed) = words.take('F') {
            self.speed = Some(speed / 60.0).filter(|speed| *speed > 0.0);
        }
        let speed = self.speed.ok_or(ParseErrorKind::Missing('F'))?;
        let filament = match words.take('E') {
            Some(_) if !self.is_relative => return Err(ParseErrorKind::Parameter('E')),
            filament => filament.unwrap_or(0.0),
        };
        self.position = Some(to);
        let Some(from) = from else {
            return match path {
                Path::Line => Ok(None),
                _ => Err(ParseErrorKind::UnknownPosition),
            };
        };
        let curve = match path {
            Path::Line => Line::new(from, to).into(),
            Path::Spline => {
                let first = Vec3::new(words.need('I')?, words.need('J')?, 0.0);
                let second = Vec3::new(words.need('P')?, words.need('Q')?, 0.0);
                // It rises evenly.
                let rise = Vec3::new(0.0, 0.0, (to.z - from.z) / 3.0);
                Bezier::new([from, from + first + rise, to + second - rise, to]).into()
            }
            Path::Arc { is_clockwise } => {
                let (i, j) = (words.need('I')?, words.need('J')?);
                let center = Point2::new(from.x + i, from.y + j);
                let arc = arc(from, to, center, is_clockwise);
                arc.ok_or(ParseErrorKind::Missing('I'))?.into()
            }
        };
        Ok(Some(Move {
            curve,
            speed,
            volume: filament
                * if self.is_volumetric {
                    1.0
                } else {
                    self.section
                },
        }))
    }
}

/// The arc from a point to the direction of another one. A complete turn if both are the
/// same.
///
/// # References
///
/// - [Marlin: G2, G3](https://marlinfw.org/docs/gcode/G002-G003.html)
fn arc(from: Point3, to: Point3, center: Point2, clockwise: bool) -> Option<Arc3> {
    let start = Point2::new(from.x, from.y) - center;
    let end = Point2::new(to.x, to.y) - center;
    let mut sweep = start.angle_to(end);
    if clockwise && sweep >= 0.0 {
        sweep -= TAU;
    } else if !clockwise && sweep <= 0.0 {
        sweep += TAU;
    }
    let arc = Arc2::new(center, start.norm(), start.angle(), sweep)?;
    let frame = Frame {
        origin: Point3::new(0.0, 0.0, from.z),
        ..Frame::WORLD
    };
    Arc3::new(arc, frame, to.z - from.z)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use slicerin_kernel::Curve;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const START: &str = "M83\nG0 X0 Y0 Z0.2 F600\n";

    fn kind(line: &str) -> ParseErrorKind {
        let error = parse(&format!("{START}{line}"), 1.75).unwrap_err();
        assert_eq!(error.line, 3);
        error.kind
    }

    #[test]
    fn values_stay_until_they_change() {
        let text = format!("{START}G1 X10 E1 ; comment\n\nG1 Y5 F1200");
        let commands = parse(&text, 2.0).unwrap();
        let [Command::Move(first), Command::Move(second)] = &commands[..] else {
            panic!("{commands:?}");
        };
        assert_eq!(first.speed, 10.0);
        assert!((first.volume - std::f64::consts::PI).abs() < 1e-12);
        assert_eq!(second.curve.start(), Point3::new(10.0, 0.0, 0.2));
        assert_eq!(second.curve.end(), Point3::new(10.0, 5.0, 0.2));
        assert_eq!((second.speed, second.volume), (20.0, 0.0));
    }

    #[test]
    fn arcs_turn_in_their_direction() {
        for (command, length) in [("G3", 0.25), ("G2", 0.75)] {
            // From (0, 0) to (10, 10) around (0, 10).
            let text = format!("{START}{command} X10 Y10 I0 J10");
            let commands = parse(&text, 1.75).unwrap();
            let [Command::Move(arc)] = &commands[..] else {
                panic!("{commands:?}");
            };
            let expected = length * TAU * 10.0;
            assert!((arc.curve.length(1e-9) - expected).abs() < 1e-9);
        }
    }

    #[test]
    fn errors_tell_what_is_wrong() {
        assert_eq!(kind("G1 X1 X2"), ParseErrorKind::Repeated('X'));
        assert_eq!(kind("G1 Xinf"), ParseErrorKind::Word("Xinf".into()));
        assert_eq!(kind("G1 X"), ParseErrorKind::Word("X".into()));
        assert_eq!(kind("G91"), ParseErrorKind::Unsupported("G91".into()));
        assert_eq!(kind("G5 X1 Y1 I1 J1 P0"), ParseErrorKind::Missing('Q'));
        assert_eq!(kind("G2 X1 Y1 R5"), ParseErrorKind::Missing('I'));
        assert_eq!(kind("G1 X1 S5"), ParseErrorKind::Parameter('S'));
        assert_eq!(kind("G2 X0 Y0 I0 J0"), ParseErrorKind::Missing('I'));
        let error = parse("G1 X1", 1.75).unwrap_err();
        assert_eq!(error.kind, ParseErrorKind::UnknownPosition);
        assert_eq!(error.to_string(), "line 1: the position is not known yet");
    }

    proptest! {
        #[test]
        fn no_text_makes_it_panic(text in "([GMXYZEFIJPQRS][-+.0-9]{0,4}[ ;\n]?|.){0,60}") {
            let _ = parse(&text, 1.75);
            let _ = parse(&format!("{START}{text}"), 1.75);
        }
    }
}

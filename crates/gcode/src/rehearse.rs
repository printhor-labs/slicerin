//! The same movements without filament and without heat.

use thiserror::Error;

/// Why a text cannot be rehearsed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error("line {line}: a dry run does not know the command `{command}`, so nothing was sent")]
pub struct RehearsalError {
    /// The line, counted from one.
    pub line: usize,
    /// The command.
    pub command: String,
}

/// Changes what [`write()`](crate::write()) wrote into a dry run: the machine follows the same path
/// at the same speeds, but no filament moves and no heater turns on. Heaters that were on before
/// are turned off at the start.
///
/// For a laser, the path stays and the beam is off. A cutter that does not turn would break in the
/// material, so its programs are an error.
///
/// Only known commands are kept. Any other one is an error, because it could do either of both.
///
/// # References
///
/// - [G-code](https://en.wikipedia.org/wiki/G-code)
/// - [Marlin's commands](https://marlinfw.org/meta/gcode/)
pub fn rehearse(text: &str) -> Result<String, RehearsalError> {
    let mut rehearsal = String::new();
    for (_, command) in commands(text)? {
        rehearsal.push_str(&command);
        rehearsal.push('\n');
    }
    Ok(rehearsal)
}

/// The commands of a dry run, each with its line in the text, counted from one. Those at the start
/// have none.
pub(crate) fn commands(text: &str) -> Result<Vec<(u32, String)>, RehearsalError> {
    let is_command = |line: &str, command| line.split([' ', ';']).next() == Some(command);
    if text.lines().any(|line| is_command(line, "M4")) {
        return without_beam(text);
    }
    let mut rehearsal = vec![(0, "M104 S0".to_owned()), (0, "M140 S0".to_owned())];
    // The speed of a movement that was left out still holds for the next ones.
    let mut speed: Option<&str> = None;
    for (index, line) in text.lines().enumerate() {
        let code = line.split(';').next().unwrap_or_default().trim();
        let mut words = code.split_whitespace();
        let Some(command) = words.next() else {
            continue;
        };
        match command {
            "G0" | "G1" | "G2" | "G3" | "G5" => {
                let mut words: Vec<_> = words.filter(|word| !word.starts_with('E')).collect();
                let own = words.iter().position(|word| word.starts_with('F'));
                if words.iter().all(|word| word.starts_with('F')) {
                    speed = own.map(|index| words[index]).or(speed);
                    continue;
                }
                if own.is_none() {
                    words.extend(speed);
                }
                speed = None;
                words.insert(0, command);
                rehearsal.push((index as u32 + 1, words.join(" ")));
            }
            // Without filament, how it is measured does not matter.
            "M104"
            | "M109"
            | "M140"
            | "M190"
            | "M200"
            | "G10"
            | "G11"
            | "M572"
            | "M900"
            | "SET_PRESSURE_ADVANCE" => {}
            "G92" => {
                let count = words.clone().count();
                let places: Vec<_> = words.filter(|word| !word.starts_with('E')).collect();
                // Alone, it sets everything to zero.
                if count == 0 || !places.is_empty() {
                    let words: Vec<_> = std::iter::once(command).chain(places).collect();
                    rehearsal.push((index as u32 + 1, words.join(" ")));
                }
            }
            // The last ones only come from the commands of the user at the start and the end. They neither heat nor
            // move filament.
            "G4" | "G21" | "G28" | "G90" | "M83" | "M106" | "M107" | "G29" | "G91" | "M17"
            | "M18" | "M82" | "M84" | "M117" | "M201" | "M203" | "M204" | "M205" | "M220"
            | "M221" | "M300" | "M400" | "M420" | "M593" => {
                rehearsal.push((index as u32 + 1, code.to_owned()));
            }
            _ => {
                return Err(RehearsalError {
                    line: index + 1,
                    command: command.to_owned(),
                });
            }
        }
    }
    Ok(rehearsal)
}

/// The movements of a laser without its beam.
fn without_beam(text: &str) -> Result<Vec<(u32, String)>, RehearsalError> {
    let mut rehearsal = vec![(0, "M5".to_owned())];
    for (index, line) in text.lines().enumerate() {
        let code = line.split(';').next().unwrap_or_default().trim();
        let mut words = code.split_whitespace();
        let Some(command) = words.next() else {
            continue;
        };
        match command {
            "G0" | "G1" | "G2" | "G3" => {
                let words = words.filter(|word| !word.starts_with('S'));
                let words: Vec<_> = std::iter::once(command).chain(words).collect();
                rehearsal.push((index as u32 + 1, words.join(" ")));
            }
            "M4" | "M5" | "M8" | "M9" => {}
            "G4" | "G17" | "G21" | "G28" | "G54" | "G90" | "G94" | "$H" => {
                rehearsal.push((index as u32 + 1, code.to_owned()));
            }
            _ => {
                return Err(RehearsalError {
                    line: index + 1,
                    command: command.to_owned(),
                });
            }
        }
    }
    Ok(rehearsal)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn filament_and_heat_are_left_out() {
        let text = "; By hand.\nG21 ; millimetres\nM83\nM190 R60\nG28\nM109 R215\nM104 S200\n\
                    G1 E-1 F1800\nG0 X0 Y0 Z5 F9000\nG1 E1 F1800\nG1 X9 E0.2\nM106 S255\n\
                    G2 X1 Y2 I3 J4 E0.5 F1200\nG1 X3 E1\nM107\nM104 S0\nM140 S0\n";
        let expected = "M104 S0\nM140 S0\nG21\nM83\nG28\nG0 X0 Y0 Z5 F9000\nG1 X9 F1800\nM106 S255\n\
                        G2 X1 Y2 I3 J4 F1200\nG1 X3\nM107\n";
        assert_eq!(rehearse(text).unwrap(), expected);
    }

    #[test]
    fn a_beam_stays_off() {
        let text = "G21\n$H\nM8\nM4 S0\nG0 X1\nG1 X5 S800 F600\nG2 X1 Y2 I3 J4\nM5\nM9\n";
        let expected = "M5\nG21\n$H\nG0 X1\nG1 X5 F600\nG2 X1 Y2 I3 J4\n";
        assert_eq!(rehearse(text).unwrap(), expected);
        // A cutter must turn.
        assert!(rehearse("G21\nM3 S9000\nG1 Z-1\n").is_err());
        assert!(rehearse("M4 S0\nM3 S9000\n").is_err());
    }

    #[test]
    fn commands_of_the_user_stay_without_filament() {
        let text = "G28\nG29\nG92 E0\nG92 X0 E0\nG92\nM420 S1\nM200 S1 D1.75\nG1 X5 E2 F600\nM200 S0\nG10\nG11\nM900 K0.05\nM84\n";
        let expected = "M104 S0\nM140 S0\nG28\nG29\nG92 X0\nG92\nM420 S1\nG1 X5 F600\nM84\n";
        assert_eq!(rehearse(text).unwrap(), expected);
    }

    #[test]
    fn unknown_commands_are_refused() {
        for command in ["M303", "G12", "M141", "T1", "g1", "G1X5E1"] {
            let error = rehearse(&format!("G28\n{command} S200\n")).unwrap_err();
            assert_eq!((error.line, error.command.as_str()), (2, command));
        }
    }
}

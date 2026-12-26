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
            "M104" | "M109" | "M140" | "M190" => {}
            "G4" | "G21" | "G28" | "G90" | "M83" | "M106" | "M107" => {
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
    fn unknown_commands_are_refused() {
        for command in ["M303", "G10", "M141", "T1", "g1", "G1X5E1"] {
            let error = rehearse(&format!("G28\n{command} S200\n")).unwrap_err();
            assert_eq!((error.line, error.command.as_str()), (2, command));
        }
    }
}

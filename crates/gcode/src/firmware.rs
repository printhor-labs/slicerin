//! What a firmware tells about itself: its settings (`M503`) and its abilities (`M115`).

/// The settings and abilities of a machine, as it tells them. [`Stream::ask_settings`](crate::Stream::ask_settings)
/// gets them.
///
/// The settings are those in use. They are those of the EEPROM, unless a command has changed them since the start.
///
/// # References
///
/// - [Marlin: M503](https://marlinfw.org/docs/gcode/M503.html)
/// - [Marlin: M115](https://marlinfw.org/docs/gcode/M115.html)
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FirmwareReport {
    /// Each command with a letter of it and the number behind.
    values: Vec<(String, char, f64)>,
    abilities: Vec<(String, String)>,
}

impl FirmwareReport {
    /// Takes a line of the answers, such as `echo:  M203 X200.0 Y200.0`, `Cap:ARCS:1` or a comment. Returns whether it had something.
    pub fn read(&mut self, line: &str) -> bool {
        if let Some((name, value)) = line
            .strip_prefix("Cap:")
            .and_then(|cap| cap.split_once(':'))
        {
            self.abilities
                .push((name.to_owned(), value.trim().to_owned()));
            return true;
        }
        let line = line.strip_prefix("echo:").unwrap_or(line).trim_start();
        let mut is_found = false;
        // Printhor has two commands in one line: `M220 S100 ; M221 S100`.
        for part in line.split(';') {
            let mut words = part.split_whitespace();
            let is_code = |word: &&str| {
                let number = word.strip_prefix(['G', 'M']);
                number.is_some_and(|number| number.parse::<u32>().is_ok())
            };
            let Some(command) = words.next().filter(is_code) else {
                // The rest is a comment.
                break;
            };
            let values = words.filter_map(|word| {
                let letter = word.chars().next().filter(char::is_ascii_uppercase)?;
                let value: f64 = word[1..].parse().ok()?;
                value.is_finite().then_some((letter, value))
            });
            let values: Vec<_> = values.collect();
            is_found = true;
            // Only the first extruder. In `M204` and `M205` this letter is something else.
            let has_tools = !matches!(command, "M204" | "M205");
            if has_tools
                && values
                    .iter()
                    .any(|(letter, tool)| *letter == 'T' && *tool > 0.0)
            {
                continue;
            }
            for (letter, value) in values {
                self.values.push((command.to_owned(), letter, value));
            }
        }
        is_found
    }

    /// Whether there are no settings. Some firmwares are built without `M503`.
    pub fn is_empty(&self) -> bool {
        self.values.is_empty()
    }

    /// The number behind a letter of a command, such as `X` in `M203`. The last one counts.
    pub fn value(&self, command: &str, letter: char) -> Option<f64> {
        let mut values = self.values.iter().rev();
        let found = values.find(|(name, key, _)| name == command && *key == letter);
        found.map(|(_, _, value)| *value)
    }

    /// What follows the name of an ability, such as `1` in `Cap:ARCS:1`.
    pub fn ability(&self, name: &str) -> Option<&str> {
        let mut abilities = self.abilities.iter().rev();
        let found = abilities.find(|(key, _)| key == name);
        found.map(|(_, value)| value.as_str())
    }

    /// Whether the firmware has an ability, if it says so.
    pub fn has(&self, name: &str) -> Option<bool> {
        self.ability(name).map(|value| value != "0")
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn the_settings_of_printhor_are_read() {
        let mut report = FirmwareReport::default();
        assert!(report.is_empty());
        for line in [
            "echo:; Maximum feedrates (units/s):",
            "echo:  M203 X200.0 Y180.0 Z12.0 E50.0",
            "echo:  M204 P500.0 R1200.0 T800.0",
            "echo:  M205 X6.0 Y6.0",
            "echo:  M205 Z1.5",
            "echo:  M220 S100 ; M221 S95",
            "echo:  M83",
            "echo:  M200 S1 D1.75 L0.00",
            "Cap:ARCS:1",
            "Cap:VOLUMETRIC:0",
            "Cap:ROTARY_AXES:BC",
        ] {
            assert_eq!(report.read(line), !line.contains(":;"), "{line}");
        }
        for (command, letter, expected) in [
            ("M203", 'Y', Some(180.0)),
            ("M204", 'T', Some(800.0)),
            ("M205", 'X', Some(6.0)),
            ("M205", 'Z', Some(1.5)),
            ("M221", 'S', Some(95.0)),
            ("M200", 'S', Some(1.0)),
            ("M203", 'A', None),
        ] {
            assert_eq!(report.value(command, letter), expected, "{command}");
        }
        assert_eq!(report.has("ARCS"), Some(true));
        assert_eq!(report.has("VOLUMETRIC"), Some(false));
        assert_eq!(report.has("BEZIERS"), None);
        assert_eq!(report.ability("ROTARY_AXES"), Some("BC"));
    }

    #[test]
    fn the_settings_of_marlin_are_read() {
        let mut report = FirmwareReport::default();
        for line in [
            "echo:  G21    ; Units in mm (mm)",
            "echo:  M203 X500.00 Y500.00 Z5.00 E25.00 ; (units/s)",
            "echo:M201 X500.00 Y500.00 Z100.00",
            "  M201 T0 E5000.00",
            "  M201 T1 E1.00",
            "echo:  M205 B20000.00 S0.00 T0.00 J0.01",
        ] {
            assert!(report.read(line), "{line}");
        }
        for line in ["ok", "echo:busy: processing", "T:20.0 /0.0", "echo:"] {
            assert!(!report.read(line), "{line}");
        }
        assert_eq!(report.value("M201", 'E'), Some(5000.0));
        assert_eq!(report.value("M201", 'Z'), Some(100.0));
        assert_eq!(report.value("M205", 'J'), Some(0.01));
    }
}

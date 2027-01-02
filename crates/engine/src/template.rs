//! The G-code of the user before and after a print, whose names in braces become values.

use serde_json::Value;
use thiserror::Error;

use crate::settings::{Profile, Settings};

/// What other slicers call some settings, so that their G-code can be used here.
const OTHER_NAMES: [(&str, &str); 22] = [
    (
        "first_layer_temperature",
        "first_layer_nozzle_temperature_c",
    ),
    (
        "nozzle_temperature_initial_layer",
        "first_layer_nozzle_temperature_c",
    ),
    ("temperature", "nozzle_temperature_c"),
    ("nozzle_temperature", "nozzle_temperature_c"),
    ("bed_temperature", "bed_temperature_c"),
    ("first_layer_bed_temperature", "bed_temperature_c"),
    ("bed_temperature_initial_layer", "bed_temperature_c"),
    ("bed_temperature_initial_layer_single", "bed_temperature_c"),
    ("layer_height", "layer_height_mm"),
    ("first_layer_height", "first_layer_height_mm"),
    ("initial_layer_print_height", "first_layer_height_mm"),
    ("nozzle_diameter", "nozzle_diameter_mm"),
    ("filament_diameter", "filament_diameter_mm"),
    ("bed_width", "bed_width_mm"),
    ("bed_depth", "bed_depth_mm"),
    ("max_print_height", "max_height_mm"),
    ("printable_height", "max_height_mm"),
    ("retract_length", "retraction_length_mm"),
    ("retraction_length", "retraction_length_mm"),
    ("print_height", "print_height_mm"),
    ("max_layer_z", "print_height_mm"),
    ("total_layer_count", "layer_count"),
];

/// What a print has apart from its settings.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(crate) struct Facts {
    /// Height of its top, in mm.
    pub print_height: f64,
    /// How many layers it has.
    pub layers: usize,
}

/// The G-code of the user has a name without a value.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[error(
    "`{setting}`, line {line}: `{name}` has no value. Use a name such as `bed_temperature`, `first_layer_temperature`, \
     `print_height_mm` or that of a setting, without calculations or conditions"
)]
pub struct TemplateError {
    /// The setting with the G-code.
    pub setting: &'static str,
    /// The line, counted from one.
    pub line: usize,
    /// The name.
    pub name: String,
}

/// Checks that all names have values.
pub(crate) fn check(settings: &Settings) -> Result<(), TemplateError> {
    commands(settings, Facts::default()).map(|_| ())
}

/// The commands before and after a print. Other machines have none.
pub(crate) fn commands(settings: &Settings, facts: Facts) -> Result<[String; 2], TemplateError> {
    let machine = &settings.machine;
    let is_empty = machine.start_gcode.is_empty() && machine.end_gcode.is_empty();
    if settings.profile != Profile::Printer || is_empty {
        return Ok(Default::default());
    }
    // Serialising numbers cannot fail.
    let values = serde_json::to_value(settings).unwrap_or_default();
    let find = |name: &str| value(&values, facts, name);
    Ok([
        fill("machine.start_gcode", &machine.start_gcode, &find)?,
        fill("machine.end_gcode", &machine.end_gcode, &find)?,
    ])
}

fn value(settings: &Value, facts: Facts, name: &str) -> Option<String> {
    // Other slicers have several extruders. Here there is only the first one.
    let name = name.trim();
    let name = name.strip_suffix("[0]").unwrap_or(name);
    let mut others = OTHER_NAMES.iter();
    let name = others
        .find(|(other, _)| *other == name)
        .map_or(name, |(_, own)| own);
    match name {
        // Without what comes from rounding.
        "print_height_mm" => {
            return Some(((facts.print_height * 1e3).round() / 1e3).to_string());
        }
        "layer_count" => return Some(facts.layers.to_string()),
        _ => {}
    }
    let mut parts = ["machine", "material", "process"].iter();
    let value = parts.find_map(|part| settings.get(part)?.get(name))?;
    match value {
        // `60` and not `60.0`.
        Value::Number(number) => Some(number.as_f64()?.to_string()),
        Value::Bool(flag) => Some(u8::from(*flag).to_string()),
        _ => None,
    }
}

/// Puts values in the place of names: `{name}`, and `[name]` if there is such a value. Comments stay as they are.
fn fill(
    setting: &'static str,
    text: &str,
    value: &dyn Fn(&str) -> Option<String>,
) -> Result<String, TemplateError> {
    let mut filled = String::new();
    for (index, line) in text.lines().enumerate() {
        let (mut code, comment) = line.split_at(line.find(';').unwrap_or(line.len()));
        while let Some(start) = code.find(['{', '[']) {
            filled.push_str(&code[..start]);
            let is_brace = code[start..].starts_with('{');
            let rest = &code[start + 1..];
            let end = rest.find(if is_brace { '}' } else { ']' });
            let name = &rest[..end.unwrap_or(rest.len())];
            code = match (end, value(name).filter(|_| end.is_some())) {
                (Some(end), Some(value)) => {
                    filled.push_str(&value);
                    &rest[end + 1..]
                }
                _ if is_brace => {
                    return Err(TemplateError {
                        setting,
                        line: index + 1,
                        name: name.trim().to_owned(),
                    });
                }
                _ => {
                    filled.push('[');
                    rest
                }
            };
        }
        filled.push_str(code);
        filled.push_str(comment);
        filled.push('\n');
    }
    Ok(filled)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const FACTS: Facts = Facts {
        print_height: 0.1 + 0.2,
        layers: 7,
    };

    fn filled(text: &str) -> Result<String, TemplateError> {
        let mut settings = Settings::default();
        settings.machine.start_gcode = text.to_owned();
        commands(&settings, FACTS).map(|[start, _]| start)
    }

    #[test]
    fn names_become_values() {
        for (text, expected) in [
            ("M190 S{bed_temperature}", "M190 S60\n"),
            (
                "M109 S[first_layer_temperature] ; [0] {x}",
                "M109 S215 ; [0] {x}\n",
            ),
            ("M104 S{nozzle_temperature_initial_layer[0]}", "M104 S215\n"),
            (
                "G1 X{ bed_width_mm } E{filament_diameter}\r\nG1",
                "G1 X220 E1.75\nG1\n",
            ),
            (
                "G0 Z{max_layer_z}\nM117 {layer_count} [of]",
                "G0 Z0.3\nM117 7 [of]\n",
            ),
            ("", ""),
        ] {
            assert_eq!(filled(text).as_deref(), Ok(expected), "{text}");
        }
    }

    #[test]
    fn a_name_without_a_value_is_an_error() {
        for (text, name) in [
            ("G28\nG0 Z{max_layer_z + 5}", "max_layer_z + 5"),
            ("G28\n{if layer_height}", "if layer_height"),
            ("G28\nG0 Z{bed_width", "bed_width"),
            // Not a number.
            ("G28\nM117 {end_gcode}", "end_gcode"),
        ] {
            let error = filled(text).unwrap_err();
            assert_eq!((error.line, error.name.as_str()), (2, name));
            assert!(
                error
                    .to_string()
                    .starts_with("`machine.start_gcode`, line 2")
            );
        }
    }

    #[test]
    fn every_other_name_means_a_value() {
        for (name, _) in OTHER_NAMES {
            assert!(filled(&format!("{{{name}}}")).is_ok(), "{name}");
        }
    }

    #[test]
    fn only_printers_have_them() {
        let mut settings = Settings::default();
        settings.machine.end_gcode = "{wrong}".to_owned();
        assert!(check(&settings).is_err());
        settings.profile = Profile::Mill;
        assert_eq!(commands(&settings, FACTS), Ok(Default::default()));
    }
}

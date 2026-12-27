//! What the settings of all processes have in common.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// The program that runs in a laser or a milling machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Controller {
    /// Used by many small machines, also in newer versions such as grblHAL and FluidNC.
    #[default]
    Grbl,
    /// Counts the power and the speed of the spindle from 0 to 255.
    Printhor,
}

/// A setting with a value that cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Error)]
#[error("`{name}` must be from {min} to {max}, but it is {value}")]
pub struct InvalidSetting {
    /// Where the setting is, such as `process.walls`.
    pub name: &'static str,
    /// Its value.
    pub value: f64,
    /// The smallest value accepted.
    pub min: f64,
    /// The largest value accepted.
    pub max: f64,
}

/// Checks that values are between their smallest and largest ones. Each one has a name, the value and
/// both limits.
pub fn check(
    values: impl IntoIterator<Item = (&'static str, f64, f64, f64)>,
) -> Result<(), Vec<InvalidSetting>> {
    let wrong = values.into_iter().filter_map(|(name, value, min, max)| {
        // Written so that NaN is rejected too.
        let is_valid = value >= min && value <= max;
        (!is_valid).then_some(InvalidSetting {
            name,
            value,
            min,
            max,
        })
    });
    let wrong: Vec<_> = wrong.collect();
    if wrong.is_empty() { Ok(()) } else { Err(wrong) }
}

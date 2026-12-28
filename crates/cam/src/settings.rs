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

impl Controller {
    /// The jerk to plan with, given the largest one of the machine, in mm/s³ or in degrees each second cubed. Zero means
    /// that it has no limit.
    pub fn planned_jerk(self, largest: f64) -> f64 {
        planned_jerk(largest, self == Self::Printhor)
    }
}

/// The constant jerk with which a change of the speed takes as long as in the machine.
///
/// Printhor makes the acceleration grow along the curve `3 t² - 2 t³`. Its largest jerk is 1.5 times the average one,
/// so the average one is two thirds of the setting `M800 J`.
///
/// # References
///
/// - [Smoothstep](https://en.wikipedia.org/wiki/Smoothstep)
pub fn planned_jerk(largest: f64, is_printhor: bool) -> f64 {
    if largest <= 0.0 {
        f64::INFINITY
    } else if is_printhor {
        largest * 2.0 / 3.0
    } else {
        largest
    }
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

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn a_smooth_change_takes_as_long_as_one_with_the_planned_jerk() {
        let (largest, change) = (40_000.0, 3000.0);
        // The derivative of 3 t² - 2 t³ is largest in the middle, 1.5, so Printhor needs this time for the change.
        let time = 1.5 * change / largest;
        let planned = Controller::Printhor.planned_jerk(largest);
        assert!((change / planned - time).abs() < 1e-12);
        assert_eq!(Controller::Grbl.planned_jerk(largest), largest);
    }

    #[test]
    fn no_jerk_means_no_limit() {
        for controller in [Controller::Grbl, Controller::Printhor] {
            assert_eq!(controller.planned_jerk(0.0), f64::INFINITY);
        }
    }
}

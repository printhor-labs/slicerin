//! The central representation of a job.

use std::f64::consts::FRAC_PI_4;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_kernel::Curve3;

/// Everything that a machine does, in order.
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Program {
    /// The steps. Each curve starts where the previous one ends.
    pub steps: Vec<Step>,
}

/// One thing that a machine does.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// Moves without touching the material.
    Travel(Travel),
    /// Moves while it works.
    Work(Work),
    /// Changes the state of the machine.
    Event(Event),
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
        /// Height of the bead, in mm. Its top is at the height of the curve.
        height: f64,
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
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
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

impl Step {
    /// The path and the requested speed, unless it is an event.
    pub fn motion(&self) -> Option<(&Curve3, f64)> {
        match self {
            Self::Travel(travel) => Some((&travel.curve, travel.speed)),
            Self::Work(work) => Some((&work.curve, work.speed)),
            Self::Event(_) => None,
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

    /// The average between two fractions of the length: the value halfway.
    pub fn mean(self, from: f64, to: f64) -> f64 {
        self.at(f64::midpoint(from, to))
    }
}

impl Engagement {
    /// Material added between two fractions of a curve's length, in mm³.
    ///
    /// The section of a bead is a rectangle with two half circles at its sides, with the
    /// area `h (w - h) + π h² / 4`. It is linear in the width `w`, so the integral is the
    /// length times the area for the average width.
    ///
    /// # References
    ///
    /// - [Stadium](https://en.wikipedia.org/wiki/Stadium_(geometry))
    pub fn volume(self, length: f64, from: f64, to: f64) -> f64 {
        match self {
            Self::Deposit { width, height } => {
                let width = width.mean(from, to);
                let area = height * (width - height) + FRAC_PI_4 * height * height;
                area * length * (to - from)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn a_round_bead_is_a_cylinder() {
        let bead = Engagement::Deposit {
            width: Profile::constant(0.4),
            height: 0.4,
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
            height: 0.2,
        };
        let whole = bead.volume(5.0, 0.0, 1.0);
        let parts = bead.volume(5.0, 0.0, 0.3) + bead.volume(5.0, 0.3, 1.0);
        assert!((whole - parts).abs() < 1e-12);
        assert!(bead.volume(5.0, 0.0, 0.5) < whole / 2.0);
    }
}

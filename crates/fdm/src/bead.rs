//! The shape of a bead and the distance between neighbours.

use std::f64::consts::FRAC_PI_4;

use serde::{Deserialize, Serialize};
use slicerin_motion::{Engagement, Profile};

/// A bead of constant section, in mm.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bead {
    pub width: f64,
    pub height: f64,
}

impl Bead {
    /// Distance between the centres of parallel beads that fill a layer without gaps.
    ///
    /// The section of a bead is a rectangle with round sides, of area
    /// `h (w - h) + π h² / 4`. Dividing it by the height gives `w - h (1 - π / 4)`. So the
    /// material of neighbouring beads is exactly that of the layer, and they overlap to
    /// fill the corners between their round sides.
    ///
    /// # References
    ///
    /// - [Stadium](https://en.wikipedia.org/wiki/Stadium_(geometry))
    /// - [Slic3r manual: flow math](https://manual.slic3r.org/advanced/flow-math)
    pub fn spacing(self) -> f64 {
        self.width - self.height * (1.0 - FRAC_PI_4)
    }

    /// The bead of the same height that has another spacing. It is never narrower than
    /// high, which is impossible, so for a tiny spacing it is wider than requested.
    ///
    /// # References
    ///
    /// - [Stadium](https://en.wikipedia.org/wiki/Stadium_(geometry))
    pub fn with_spacing(self, spacing: f64) -> Self {
        let width = spacing + self.height * (1.0 - FRAC_PI_4);
        Self {
            width: width.max(self.height),
            ..self
        }
    }

    /// The bead of the same height with another width.
    pub fn with_width(self, width: f64) -> Self {
        Self { width, ..self }
    }

    pub fn engagement(self) -> Engagement {
        Engagement::Deposit {
            width: Profile::constant(self.width),
            height: Profile::constant(self.height),
        }
    }

    /// Area of the section, in mm².
    pub fn area(self) -> f64 {
        self.engagement().volume(1.0, 0.0, 1.0)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn neighbours_fill_the_layer() {
        let bead = Bead {
            width: 0.45,
            height: 0.2,
        };
        assert!((bead.area() - bead.spacing() * bead.height).abs() < 1e-15);
        let wider = bead.with_spacing(0.5);
        assert!((wider.spacing() - 0.5).abs() < 1e-15);
        assert_eq!(bead.with_spacing(0.01).width, 0.2);
    }
}

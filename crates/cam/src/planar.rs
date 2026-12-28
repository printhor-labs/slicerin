//! Strategies in parallel planes: layers.
//!
//! # References
//!
//! - [Slicer (3D printing)](https://en.wikipedia.org/wiki/Slicer_(3D_printing))

use slicerin_kernel::{Frame, RegionError, Resolved, Solid, Tolerance};
use thiserror::Error;

/// Thickness of the layers, in mm.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerHeights {
    /// The first layer. It is often thicker, to stick better to an uneven bed.
    pub first: f64,
    /// All other layers.
    pub other: f64,
}

/// A horizontal slab of a solid, treated as if all its sections were equal.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Layer {
    /// Z of its lower side, in mm.
    pub bottom: f64,
    /// Z of its upper side, in mm.
    pub top: f64,
}

/// Why a solid cannot be divided into layers.
#[derive(Debug, Clone, Copy, PartialEq, Error)]
pub enum LayerError {
    /// A layer height is zero, negative or not finite.
    #[error("the layer height must be positive and finite, but it is {height} mm")]
    InvalidHeight {
        /// The height, in mm.
        height: f64,
    },
    /// There would be too many layers.
    #[error(
        "layers of {height} mm are too thin: there would be more than {}",
        MAX_LAYERS
    )]
    TooMany {
        /// The layer height, in mm.
        height: f64,
    },
}

/// The largest number of layers.
pub const MAX_LAYERS: usize = 1_000_000;

impl Layer {
    /// Z of the plane that represents the layer, halfway up.
    pub fn middle(&self) -> f64 {
        f64::midpoint(self.bottom, self.top)
    }

    /// Thickness, in mm.
    pub fn height(&self) -> f64 {
        self.top - self.bottom
    }
}

impl LayerHeights {
    /// The height of a layer, counted from zero, in mm. It is exactly the one that was asked for, while the
    /// difference between both sides of a [`Layer`] is rounded.
    pub fn of(&self, index: usize) -> f64 {
        if index == 0 { self.first } else { self.other }
    }

    /// The layers between two heights, from bottom to top.
    ///
    /// A layer exists if its middle is below `top`. So the height of the result differs
    /// from the requested one by at most half a layer.
    pub fn layers(&self, bottom: f64, top: f64) -> Result<Vec<Layer>, LayerError> {
        for height in [self.first, self.other] {
            if !(height.is_finite() && height > 0.0) {
                return Err(LayerError::InvalidHeight { height });
            }
        }
        // Calculated from the start every time, so that errors do not add up.
        let level = |index: usize| match index.checked_sub(1) {
            None => bottom,
            Some(others) => bottom + self.first + others as f64 * self.other,
        };
        let layer = |index: usize| Layer {
            bottom: level(index),
            top: level(index + 1),
        };
        let all = (0..=MAX_LAYERS).map(layer);
        let layers: Vec<Layer> = all.take_while(|layer| layer.middle() < top).collect();
        if layers.len() > MAX_LAYERS {
            return Err(LayerError::TooMany { height: self.other });
        }
        Ok(layers)
    }
}

/// The layers of a solid, from its lowest to its highest point.
pub fn layers(solid: &Solid, heights: &LayerHeights) -> Result<Vec<Layer>, LayerError> {
    let bounds = solid.bounds();
    heights.layers(bounds.min().z, bounds.max().z)
}

/// The section of a solid halfway up each layer, in the coordinates of a frame. The layers
/// are at heights above its XY plane. Each section is computed when the iterator reaches
/// it.
///
/// The volume of a layer is its height times the area of its section. This is the
/// midpoint rule, whose error decreases with the square of the height.
///
/// # References
///
/// - [Midpoint rule](https://en.wikipedia.org/wiki/Riemann_sum#Midpoint_rule)
pub fn slice<'a>(
    solid: &'a Solid,
    frame: &Frame,
    layers: &[Layer],
    tolerance: &'a Tolerance,
) -> impl Iterator<Item = Result<Resolved, RegionError>> + use<'a> {
    let middles = layers.iter().map(Layer::middle).collect();
    solid.sections(frame, middles, tolerance)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use slicerin_kernel::Point3;

    use super::*;

    const HEIGHTS: LayerHeights = LayerHeights {
        first: 0.3,
        other: 0.2,
    };

    /// A pyramid with a square base of 10 mm at Z = 5, and 6 mm high.
    fn pyramid() -> Solid {
        let p = |x: f64, y: f64, z: f64| Point3::new(x, y, z);
        let base = [
            p(0.0, 0.0, 5.0),
            p(10.0, 0.0, 5.0),
            p(10.0, 10.0, 5.0),
            p(0.0, 10.0, 5.0),
        ];
        let [a, b, c, d] = base;
        let mut triangles = vec![[a, c, b], [a, d, c]];
        let tip = p(5.0, 5.0, 11.0);
        triangles.extend([0, 1, 2, 3].map(|i| [base[i], base[(i + 1) % 4], tip]));
        let assembled = Solid::from_triangles(&triangles, &Tolerance::default());
        assembled.unwrap().solid
    }

    #[test]
    fn the_first_layer_may_be_different() {
        let layers = HEIGHTS.layers(5.0, 6.0).unwrap();
        let expected = [(5.0, 5.3), (5.3, 5.5), (5.5, 5.7), (5.7, 5.9)];
        assert_eq!(layers.len(), expected.len());
        for (layer, (bottom, top)) in layers.iter().zip(expected) {
            assert!((layer.bottom - bottom).abs() < 1e-12, "{layer:?}");
            assert!((layer.top - top).abs() < 1e-12, "{layer:?}");
        }
        for pair in layers.windows(2) {
            assert_eq!(pair[0].top, pair[1].bottom);
        }
    }

    #[test]
    fn the_total_height_is_right_within_half_a_layer() {
        for steps in 1..100 {
            let top = f64::from(steps) * 0.137;
            let layers = HEIGHTS.layers(0.0, top).unwrap();
            let reached = layers.last().map_or(0.0, |layer| layer.top);
            assert!((reached - top).abs() <= 0.15 + 1e-12, "{reached} {top}");
        }
    }

    #[test]
    fn heights_must_make_sense() {
        for height in [0.0, -0.2, f64::NAN, f64::INFINITY] {
            let heights = LayerHeights {
                other: height,
                ..HEIGHTS
            };
            let error = heights.layers(0.0, 1.0).unwrap_err();
            assert!(matches!(error, LayerError::InvalidHeight { .. }));
        }
        let thin = LayerHeights {
            other: 1e-9,
            ..HEIGHTS
        };
        let error = LayerError::TooMany { height: 1e-9 };
        assert_eq!(thin.layers(0.0, 10.0), Err(error));
    }

    #[test]
    fn layers_add_up_to_the_volume() {
        let solid = pyramid();
        let tolerance = Tolerance::default();
        let layers = layers(&solid, &HEIGHTS).unwrap();
        let sections = slice(&solid, &Frame::WORLD, &layers, &tolerance);
        let volumes = layers.iter().zip(sections).map(|(layer, section)| {
            let section = section.unwrap();
            assert_eq!(section.notes, []);
            layer.height() * section.region.area(1e-9)
        });
        let volume: f64 = volumes.sum();
        assert!((volume - 200.0).abs() < 0.1, "{volume}");
    }
}

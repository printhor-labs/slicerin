//! The shape of a milling tool, to draw it where it cuts.

use std::f64::consts::{FRAC_PI_2, TAU};
use std::sync::Arc;

use eframe::egui::Color32;
use slicerin_engine::{Point3, Rotation3, Tool, Vec3};

use super::render::Shape;
use crate::theme;

/// How many sides a round tool is drawn with.
const SIDES: u32 = 48;
/// How many steps the round edge of a cutter is drawn with.
const EDGE_STEPS: u32 = 10;
/// How much of the holder is visible, in mm. The settings do not say how high it is.
const HOLDER: f64 = 12.0;

/// The parts of a tool in their real size, with the tip at the origin.
#[derive(Debug, Clone)]
pub struct ToolShape {
    parts: Vec<(Arc<Vec<[Point3; 3]>>, Color32)>,
}

impl ToolShape {
    /// The part that cuts, the shaft above it, and the lower end of the holder.
    pub fn new(tool: &Tool) -> Self {
        let (radius, corner) = (tool.cutter.radius(), tool.cutter.corner());
        let cutting = tool.cutting_length.max(corner);
        let length = tool.length.max(cutting);
        let mut edge = vec![[0.0, 0.0]];
        if corner > 0.0 {
            edge.extend((0..=EDGE_STEPS).map(|step| {
                let angle = FRAC_PI_2 * f64::from(step) / f64::from(EDGE_STEPS);
                let [cos, sin] = direction(angle);
                [radius - corner + corner * sin, corner * (1.0 - cos)]
            }));
        } else {
            edge.push([radius, 0.0]);
        }
        edge.push([radius, cutting]);
        let holder = tool.holder_radius.max(radius);
        let top = length + HOLDER;
        let parts = [
            (edge, theme::CUTTER),
            (vec![[radius, cutting], [radius, length]], theme::SHAFT),
            (
                vec![[0.0, length], [holder, length], [holder, top], [0.0, top]],
                theme::HOLDER,
            ),
        ];
        Self {
            parts: parts
                .map(|(profile, color)| (Arc::new(turned(&profile)), color))
                .into(),
        }
    }

    /// Its parts with the tip at a place and the spindle in a direction.
    pub fn at(&self, place: Point3, axis: Vec3) -> Vec<Shape> {
        let rotation = Rotation3::between(Vec3::Z, axis).unwrap_or(Rotation3::IDENTITY);
        let shapes = self.parts.iter().map(|(triangles, color)| Shape {
            triangles: Arc::clone(triangles),
            place,
            rotation,
            color: *color,
        });
        shapes.collect()
    }
}

/// The point of the unit circle at an angle.
fn direction(angle: f64) -> [f64; 2] {
    let turn = Rotation3::from_axis_angle(Vec3::Z, angle).unwrap_or(Rotation3::IDENTITY);
    let at = turn * Vec3::X;
    [at.x, at.y]
}

/// The surface that a line around the Z axis makes. Each point has its distance from the axis and its
/// height.
///
/// # References
///
/// - [Surface of revolution](https://en.wikipedia.org/wiki/Surface_of_revolution)
fn turned(profile: &[[f64; 2]]) -> Vec<[Point3; 3]> {
    let corner = |[radius, height]: [f64; 2], side: u32| {
        let [cos, sin] = direction(TAU * f64::from(side % SIDES) / f64::from(SIDES));
        Point3::new(radius * cos, radius * sin, height)
    };
    let mut triangles = Vec::new();
    for ends in profile.windows(2) {
        for side in 0..SIDES {
            let [a, b] = [corner(ends[0], side), corner(ends[0], side + 1)];
            let [c, d] = [corner(ends[1], side + 1), corner(ends[1], side)];
            // At the axis, one of them has no area.
            if ends[0][0] > 0.0 {
                triangles.push([a, b, c]);
            }
            if ends[1][0] > 0.0 {
                triangles.push([a, c, d]);
            }
        }
    }
    triangles
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use slicerin_engine::Cutter;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn a_tool_has_its_real_size_and_shape() {
        for corner in [0.0, 1.0, 3.0] {
            let cutter = Cutter::new(3.0, corner).unwrap();
            let shape = ToolShape::new(&Tool {
                number: 1,
                cutter,
                cutting_length: 12.0,
                length: 30.0,
                holder_radius: 10.0,
            });
            let [cuts, shaft, holder] = &shape.parts[..] else {
                panic!("a tool has three parts");
            };
            for point in cuts.0.iter().flatten().filter(|point| point.z < 12.0) {
                let distance = (point.x * point.x + point.y * point.y).sqrt();
                let height = cutter.height_at(distance.min(3.0)).unwrap();
                let is_side = (distance - 3.0).abs() < 1e-9;
                assert!((point.z - height).abs() < 1e-6 || is_side, "{point:?}");
            }
            let range = |triangles: &[[Point3; 3]]| {
                let heights = triangles.iter().flatten().map(|point| point.z);
                heights.fold([f64::MAX, f64::MIN], |[low, high], z| {
                    [low.min(z), high.max(z)]
                })
            };
            assert_eq!(range(&cuts.0), [0.0, 12.0]);
            assert_eq!(range(&shaft.0), [12.0, 30.0]);
            assert_eq!(range(&holder.0)[0], 30.0);
            // All faces look outwards: the volume of a closed surface is positive.
            let volume: f64 = holder
                .0
                .iter()
                .map(|[a, b, c]| {
                    let [a, b, c] = [a, b, c].map(|point| *point - Point3::new(0.0, 0.0, 30.0));
                    a.dot(b.cross(c)) / 6.0
                })
                .sum();
            let expected = std::f64::consts::PI * 100.0 * HOLDER;
            assert!(
                (volume / expected - 1.0).abs() < 0.01,
                "{volume} {expected}"
            );
        }
    }
}

//! A tool that leans: where all of it is, and how far a place is from it.

use crate::primitives::{Bounds3, Point3, Vec3};

use super::Cutter;

/// A part of a tool: a body of revolution about the axis of the tool.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Piece {
    /// The shape of its lower end.
    end: Cutter,
    /// Where it begins and ends, measured from the tip along the axis, in mm.
    from: f64,
    to: f64,
}

/// A tool with everything that moves with it: the part that cuts, the shaft and the holder.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ToolBody {
    pieces: Vec<Piece>,
}

/// Where a tool is: its tip, and the direction from there to the spindle.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ToolPose {
    /// The lowest point of its axis.
    pub tip: Point3,
    /// The direction of its axis, with length 1.
    pub axis: Vec3,
}

/// A movement in which a tool may also lean more or less.
///
/// It has no formula of its own, because that depends on the axes of the machine.
#[derive(Debug, Clone, Copy)]
pub struct ToolMotion<F> {
    /// Where the tool is, from 0 (start) to 1 (end).
    pub pose: F,
    /// The tip never moves faster than this, in mm for the whole movement. All that is said about the time
    /// between two positions depends on it and on `turning`.
    pub rate: f64,
    /// The axis never turns faster than this, in radians for the whole movement.
    pub turning: f64,
}

impl<F> ToolMotion<F> {
    /// No point that is at most `reach` mm from the tip moves faster than this, in mm for the whole movement.
    pub fn rate_at(&self, reach: f64) -> f64 {
        self.rate + self.turning * reach
    }
}

/// A part of a tool that is longer than this many times its diameter is divided to find contacts, because its lower
/// end is near the surface and moves little, while its upper end moves far and has room.
const SLENDER: f64 = 1.5;

impl Piece {
    /// The distance of a place, given by its distance from the axis and its height above the tip, and how it
    /// changes with both.
    ///
    /// It is the exact signed distance of a convex body, so it is a convex function.
    #[inline]
    fn distance(&self, across: f64, along: f64) -> (f64, [f64; 2]) {
        let (radius, corner) = (self.end.radius(), self.end.corner());
        let (height, top) = (along - self.from, along - self.to);
        let side = if height < corner {
            let out = (across - (radius - corner)).max(0.0);
            let down = corner - height;
            let far = (out * out + down * down).sqrt();
            (far - corner, [out / far, -down / far])
        } else if across - radius > -height {
            (across - radius, [1.0, 0.0])
        } else {
            (-height, [0.0, -1.0])
        };
        if side.0 > 0.0 && top > 0.0 {
            // Beside and above: the nearest place is the upper edge.
            let out = (across - radius).max(0.0);
            let far = (out * out + top * top).sqrt();
            (far, [out / far, top / far])
        } else if side.0 > top {
            side
        } else {
            (top, [0.0, 1.0])
        }
    }
}

/// The distance of a place from one part of a tool, and how it changes with the place.
#[derive(Debug, Clone, Copy)]
pub(super) struct Slope {
    pub distance: f64,
    pub gradient: Vec3,
}

impl ToolPose {
    /// The distance of a place from the axis, its height above the tip, and the direction away from the axis,
    /// which is zero on it.
    fn around(&self, place: Point3) -> (f64, f64, Vec3) {
        let offset = place - self.tip;
        let along = offset.dot(self.axis);
        let away = offset - self.axis * along;
        // These lengths are neither huge nor tiny, and this is needed millions of times.
        let across = away.norm_squared().sqrt();
        let outwards = if across > 0.0 {
            away / across
        } else {
            Vec3::ZERO
        };
        (across, along, outwards)
    }
}

impl ToolBody {
    /// Adds a part around the axis, from one height above the tip to another one, in mm. Its lower end has
    /// the shape of a cutter. `None` if it is not higher than its round edge.
    #[must_use]
    pub fn with(mut self, end: Cutter, from: f64, to: f64) -> Option<Self> {
        let is_possible =
            from.is_finite() && to.is_finite() && to - from >= end.corner() && to > from;
        is_possible.then(|| self.pieces.push(Piece { end, from, to }))?;
        Some(self)
    }

    /// How far a place is from the tool, in mm. Negative inside.
    ///
    /// Outside of a single part it is the exact distance. Inside, and between several parts, it is never
    /// larger than the exact one, and its sign is always right. It never changes by more than the
    /// distance between two places, so one value says something about everything around it.
    ///
    /// # References
    ///
    /// - [Signed distance function](https://en.wikipedia.org/wiki/Signed_distance_function)
    /// - [Lipschitz continuity](https://en.wikipedia.org/wiki/Lipschitz_continuity)
    pub fn distance(&self, pose: &ToolPose, place: Point3) -> f64 {
        let (across, along, _) = pose.around(place);
        let pieces = self.pieces.iter();
        let distances = pieces.map(|piece| piece.distance(across, along).0);
        distances.fold(f64::INFINITY, f64::min)
    }

    /// The [`distance`](Self::distance) of places in a row along X that are `step` mm from each other.
    pub(super) fn distances<const N: usize>(
        &self,
        pose: &ToolPose,
        first: Point3,
        step: f64,
    ) -> [f64; N] {
        let (offset, axis) = (first - pose.tip, pose.axis);
        // What all of them have in common. The order of the operations is that of `ToolPose::around`.
        let [up_y, up_z] = [offset.y * axis.y, offset.z * axis.z];
        std::array::from_fn(|index| {
            let x = first.x + index as f64 * step - pose.tip.x;
            let along = x * axis.x + up_y + up_z;
            let away = Vec3::new(
                x - axis.x * along,
                offset.y - axis.y * along,
                offset.z - axis.z * along,
            );
            let across = away.norm_squared().sqrt();
            let mut nearest = f64::INFINITY;
            for piece in &self.pieces {
                nearest = nearest.min(piece.distance(across, along).0);
            }
            nearest
        })
    }

    /// The same tool as pieces that are not much longer than wide, each one as a tool of its own.
    pub(super) fn pieces(&self) -> Vec<Self> {
        let mut pieces = Vec::new();
        for piece in &self.pieces {
            let low = 2.0 * piece.end.radius();
            let flat = Cutter::new(piece.end.radius(), 0.0);
            let is_slender = piece.to - piece.from > SLENDER * low;
            let parts = match flat.filter(|_| is_slender) {
                Some(flat) => vec![
                    Piece {
                        to: piece.from + low,
                        ..*piece
                    },
                    Piece {
                        end: flat,
                        from: piece.from + low,
                        to: piece.to,
                    },
                ],
                None => vec![*piece],
            };
            pieces.extend(parts.into_iter().map(|piece| Self {
                pieces: vec![piece],
            }));
        }
        pieces
    }

    /// The number of parts.
    pub(super) fn count(&self) -> usize {
        self.pieces.len()
    }

    /// The distance from one part only. It is a convex function of the place, so everywhere else it is at least
    /// what the gradient promises.
    ///
    /// # References
    ///
    /// - [Convex function](https://en.wikipedia.org/wiki/Convex_function)
    pub(super) fn slope(&self, part: usize, pose: &ToolPose, place: Point3) -> Slope {
        let (across, along, outwards) = pose.around(place);
        let (distance, [out, up]) = self.pieces[part].distance(across, along);
        Slope {
            distance,
            gradient: outwards * out + pose.axis * up,
        }
    }

    /// Nothing in a box is nearer to the tool than this, in mm. The box is given by its middle and by half of its
    /// size, and `radius` is half of its diagonal.
    pub(super) fn least(&self, pose: &ToolPose, middle: Point3, half: Vec3, radius: f64) -> f64 {
        let (across, along, outwards) = pose.around(middle);
        let least = self.pieces.iter().map(|piece| {
            let (distance, [out, up]) = piece.distance(across, along);
            let gradient = outwards * out + pose.axis * up;
            distance - gradient.abs().dot(half).min(radius)
        });
        least.fold(f64::INFINITY, f64::min)
    }

    /// The distance from the tip to the farthest point, in mm. Zero without any part.
    pub fn reach(&self) -> f64 {
        let ends = self.pieces.iter().map(|piece| {
            let far = piece.from.abs().max(piece.to.abs());
            (far * far + piece.end.radius() * piece.end.radius()).sqrt()
        });
        ends.fold(0.0, f64::max)
    }

    /// A box around the tool. `None` without any part.
    pub fn bounds(&self, pose: &ToolPose) -> Option<Bounds3> {
        let boxes = self.pieces.iter().filter_map(|piece| {
            // A disk reaches `r √(1 - a²)` along each axis.
            let flat = |a: f64| piece.end.radius() * (1.0 - a * a).max(0.0).sqrt();
            let size = Vec3::new(flat(pose.axis.x), flat(pose.axis.y), flat(pose.axis.z));
            let ends = [piece.from, piece.to].map(|height| pose.tip + pose.axis * height);
            Bounds3::from_points(ends.into_iter().flat_map(|end| [end - size, end + size]))
        });
        boxes.reduce(Bounds3::union)
    }
}

#[cfg(test)]
pub(super) mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    pub fn tool(corner: f64) -> ToolBody {
        let cutter = Cutter::new(3.0, corner).unwrap();
        let holder = Cutter::new(10.0, 0.0).unwrap();
        let body = ToolBody::default().with(cutter, 0.0, 25.0).unwrap();
        body.with(holder, 25.0, 40.0).unwrap()
    }

    pub fn pose(tip: [f64; 3], axis: [f64; 3]) -> ToolPose {
        ToolPose {
            tip: Point3::new(tip[0], tip[1], tip[2]),
            axis: Vec3::new(axis[0], axis[1], axis[2]).normalized().unwrap(),
        }
    }

    #[test]
    fn distances_around_a_tool_that_lies_down() {
        let pose = pose([1.0, 0.0, 0.0], [1.0, 0.0, 0.0]);
        let at = |tool: &ToolBody, x, z| tool.distance(&pose, Point3::new(x, 0.0, z));
        let (ball, flat) = (tool(3.0), tool(0.0));
        assert!((at(&ball, -1.0, 0.0) - 2.0).abs() < 1e-12);
        assert!((at(&ball, 11.0, 5.0) - 2.0).abs() < 1e-12);
        // At 45° a ball is farther away than the edge of a flat end.
        assert!((at(&ball, -2.0, 6.0) - (72.0_f64.sqrt() - 3.0)).abs() < 1e-12);
        assert!((at(&flat, -3.0, 6.0) - 5.0).abs() < 1e-12);
        // Next to the holder, and behind it.
        assert!((at(&flat, 30.0, 12.0) - 2.0).abs() < 1e-12);
        assert!((at(&flat, 44.0, 14.0) - 5.0).abs() < 1e-12);
        assert!((at(&flat, 11.0, 0.0) + 3.0).abs() < 1e-12);
        assert_eq!(
            ToolBody::default().distance(&pose, Point3::ORIGIN),
            f64::INFINITY
        );
        assert!(
            ToolBody::default()
                .with(Cutter::new(3.0, 3.0).unwrap(), 0.0, 2.0)
                .is_none()
        );
    }

    proptest! {
        #[test]
        fn a_row_has_the_same_distances(
            tip in proptest::array::uniform3(-9.0..9.0_f64),
            axis in proptest::array::uniform3(0.1..1.0_f64),
            first in proptest::array::uniform3(-20.0..20.0_f64),
            corner in 0.0..3.0_f64,
            step in 0.1..0.9_f64,
        ) {
            let (tool, pose) = (tool(corner), pose(tip, axis));
            let first = Point3::new(first[0], first[1], first[2]);
            let row: [f64; 8] = tool.distances(&pose, first, step);
            for (index, distance) in row.into_iter().enumerate() {
                let place = first + Vec3::X * (index as f64 * step);
                prop_assert_eq!(distance.to_bits(), tool.distance(&pose, place).to_bits());
            }
        }

        #[test]
        fn a_distance_never_changes_faster_than_the_place(
            corner in 0.0..3.0_f64,
            axis in proptest::array::uniform3(-1.0..1.0_f64),
            from in proptest::array::uniform3(-45.0..45.0_f64),
            by in proptest::array::uniform3(-4.0..4.0_f64),
        ) {
            prop_assume!(axis.iter().map(|a| a * a).sum::<f64>() > 0.01);
            let (tool, pose) = (tool(corner), pose([0.0; 3], axis));
            let from = Point3::new(from[0], from[1], from[2]);
            let by = Vec3::new(by[0], by[1], by[2]);
            let (a, b) = (tool.distance(&pose, from), tool.distance(&pose, from + by));
            prop_assert!((a - b).abs() <= by.norm() + 1e-9, "{a} {b}");
            // One value and its slope say how small it can be anywhere else.
            for part in 0..tool.count() {
                let [here, there] = [from, from + by].map(|place| tool.slope(part, &pose, place));
                let least = here.distance + here.gradient.dot(by);
                prop_assert!(there.distance >= least - 1e-9, "{here:?} {there:?}");
            }
            // What is inside is in the box, and nothing is farther than the reach.
            if a <= 0.0 {
                prop_assert!(tool.bounds(&pose).unwrap().expanded(1e-9).unwrap().contains(from));
                prop_assert!(from.distance(pose.tip) <= tool.reach() + 1e-9);
            }
        }
    }
}

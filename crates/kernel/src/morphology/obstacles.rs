//! What a tool must not touch while it moves and leans.

use crate::distance::closest_of_triangle;
use crate::geometry::Solid;
use crate::primitives::{Bounds3, Point3, Vec3};
use crate::spatial::SpaceTree;

use super::{ToolBody, ToolMotion, ToolPose};

/// Surfaces of solids, prepared to ask how close a tool comes to them.
#[derive(Debug, Clone, PartialEq)]
pub struct Obstacles {
    triangles: Vec<[Point3; 3]>,
    tree: Option<SpaceTree>,
}

/// Where a tool comes too close to something.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Contact {
    /// Which part of the movement was done, from 0 to 1.
    pub share: f64,
    /// The place on the surface.
    pub place: Point3,
    /// How far it is from the tool, in mm. Negative inside of it.
    pub distance: f64,
}

impl Obstacles {
    /// The surfaces of solids, each one moved by its offset.
    pub fn new<'a>(solids: impl IntoIterator<Item = (&'a Solid, Vec3)>) -> Self {
        let mut triangles = Vec::new();
        for (solid, offset) in solids {
            let corners = solid.mesh().corners();
            triangles.extend(corners.map(|corners| corners.map(|corner| corner + offset)));
        }
        let boxes = triangles
            .iter()
            .filter_map(|corners| Bounds3::from_points(*corners));
        let tree = SpaceTree::new(&boxes.collect::<Vec<_>>());
        Self { triangles, tree }
    }

    /// The triangles of the surfaces.
    pub fn triangles(&self) -> &[[Point3; 3]] {
        &self.triangles
    }

    /// How far a place is from the surfaces, in mm, if that is less than `limit`.
    pub fn distance(&self, place: Point3, limit: f64) -> Option<f64> {
        let measure = |index: usize| {
            (closest_of_triangle(place, self.triangles[index]) - place).norm_squared()
        };
        let found = self.tree.as_ref()?.nearest(place, limit * limit, measure)?;
        Some(found.1.sqrt())
    }

    /// The place on the surfaces that is nearest to a tool, with its distance, if that is less than `limit`
    /// mm. No place is nearer than this by more than `accuracy` mm.
    ///
    /// The distance from each part of the tool is a convex function of the place. So its value and its slope in
    /// the middle of a triangle say how small it can be on the rest of it, and a triangle is only divided while
    /// that is less than what is known already. Next to the smallest value the slope is almost right, so few
    /// divisions are needed.
    ///
    /// # References
    ///
    /// - [Branch and bound](https://en.wikipedia.org/wiki/Branch_and_bound)
    /// - [Convex function](https://en.wikipedia.org/wiki/Convex_function)
    pub fn nearest(
        &self,
        tool: &ToolBody,
        pose: &ToolPose,
        limit: f64,
        accuracy: f64,
    ) -> Option<(Point3, f64)> {
        let tree = self.tree.as_ref()?;
        let mut best = (Point3::ORIGIN, limit);
        let mut is_found = false;
        let mut pending = Vec::new();
        for part in 0..tool.count() {
            let bound = |bounds: Bounds3| {
                let middle = tool.slope(part, pose, bounds.center());
                let half = bounds.size() / 2.0;
                middle.distance - middle.gradient.abs().dot(half)
            };
            let found = tree.smallest(bound, best.1, |index| {
                pending.push(self.triangles[index]);
                while let Some([a, b, c]) = pending.pop() {
                    let center = a + ((b - a) + (c - a)) / 3.0;
                    let middle = tool.slope(part, pose, center);
                    if middle.distance < best.1 {
                        best = (center, middle.distance);
                    }
                    let falls = [a, b, c].map(|corner| middle.gradient.dot(corner - center));
                    let least = middle.distance + falls.into_iter().fold(0.0, f64::min);
                    if least < best.1 - accuracy {
                        let [ab, bc, ca] = [a.midpoint(b), b.midpoint(c), c.midpoint(a)];
                        pending.extend([[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]);
                    }
                }
                best.1
            });
            is_found |= found.is_some();
        }
        is_found.then_some(best)
    }

    /// The first moment of a movement in which something is nearer to a tool than `clearance` mm, which is
    /// negative if the tool may go that deep. Otherwise nothing comes nearer than that at any moment, also
    /// between the positions that were calculated, except by three times the `accuracy`.
    ///
    /// The distances at two moments say how near something can come in between, and only if that is too near, the
    /// moment in the middle is looked at too. Something that is inside of the tool all the time without touching
    /// its surface is found too, but a tool that is inside of a solid from the start is not.
    ///
    /// # References
    ///
    /// - B. O. Shubert (1972), *A Sequential Method Seeking the Global Maximum of a Function*,
    ///   [doi:10.1137/0709036](https://doi.org/10.1137/0709036)
    /// - M. Tang, Y. J. Kim and D. Manocha (2009), *C²A: Controlled conservative advancement for continuous
    ///   collision detection of polygonal models*,
    ///   [doi:10.1109/robot.2009.5152234](https://doi.org/10.1109/robot.2009.5152234)
    pub fn first_contact(
        &self,
        tool: &ToolBody,
        motion: &ToolMotion<impl Fn(f64) -> ToolPose>,
        clearance: f64,
        accuracy: f64,
    ) -> Option<Contact> {
        // What moves slowly is near the surface, and what moves fast usually has room, so each piece has its own
        // pace.
        let contacts = tool.pieces().into_iter().filter_map(|piece| {
            let rate = motion.rate_at(piece.reach());
            self.first_of(&piece, &motion.pose, rate, clearance, accuracy)
        });
        contacts.min_by(|a, b| a.share.total_cmp(&b.share))
    }

    fn first_of(
        &self,
        tool: &ToolBody,
        pose: &impl Fn(f64) -> ToolPose,
        rate: f64,
        clearance: f64,
        accuracy: f64,
    ) -> Option<Contact> {
        let look = |share: f64, limit: f64| {
            let found = self.nearest(tool, &pose(share), limit, accuracy);
            // Without anything that near, the limit is what is known.
            let distance = found.map_or(limit, |found| found.1);
            let contact = found.map(|(place, distance)| Contact {
                share,
                place,
                distance,
            });
            (
                distance,
                contact.filter(|contact| contact.distance < clearance),
            )
        };
        // What is farther away cannot come too close until the end.
        let limit = |way: f64| clearance + way * rate + accuracy;
        let (mut before, contact) = look(0.0, limit(1.0));
        if contact.is_some() {
            return contact;
        }
        if before >= limit(1.0) {
            return None;
        }
        let (after, last) = look(1.0, limit(1.0));
        // The ends of the stretches that are still to be examined, the nearest one last.
        let mut share = 0.0;
        let mut ends = vec![(1.0, after, last)];
        while let Some((end, after, contact)) = ends.pop() {
            let way = (end - share) * rate;
            // Coming from both sides, nothing is nearer than this in between.
            let least = 0.5 * (before + after - way) - accuracy;
            if least >= clearance || way <= accuracy {
                if contact.is_some() {
                    return contact;
                }
                (share, before) = (end, after);
                continue;
            }
            let middle = f64::midpoint(share, end);
            let (between, found) = look(middle, limit(end - share));
            ends.push((end, after, contact));
            ends.push((middle, between, found));
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::FRAC_PI_2;

    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::super::tool_body::tests::{pose, tool};
    use super::*;
    use crate::primitives::{Rotation3, Tolerance};

    fn block() -> Obstacles {
        // Its top is at zero.
        let solid = Solid::cuboid([20.0, 20.0, 10.0], &Tolerance::default()).unwrap();
        Obstacles::new([(&solid, Vec3::Z * -10.0)])
    }

    #[test]
    fn the_nearest_place_of_a_block() {
        let (block, ball) = (block(), tool(3.0));
        let above = pose([1.0, 2.0, 4.0], [0.3, 0.0, 1.0]);
        let (place, distance) = block.nearest(&ball, &above, 50.0, 1e-3).unwrap();
        // The middle of the ball is 3 mm along the axis.
        let expected = 4.0 + 3.0 * above.axis.z - 3.0;
        assert!((distance - expected).abs() < 1e-3, "{distance} {expected}");
        assert_eq!(place.z, 0.0);
        assert_eq!(block.nearest(&ball, &above, 3.0, 1e-3), None);
        // A holder that leans too much meets the edge before the ball does.
        let low = pose([0.0, 0.0, 0.0], [1.0, 0.0, 0.05]);
        let (_, distance) = block.nearest(&ball, &low, 50.0, 1e-3).unwrap();
        assert!(distance < -2.0);
    }

    #[test]
    fn a_contact_between_two_good_positions_is_found() {
        let (block, ball) = (block(), tool(3.0));
        // It turns about its tip, from one side to the other. Halfway it is upside down.
        let motion = ToolMotion {
            pose: |share: f64| {
                let turn = Rotation3::from_axis_angle(Vec3::Y, 4.0 * FRAC_PI_2 * share).unwrap();
                ToolPose {
                    tip: Point3::new(0.0, 0.0, 14.0),
                    axis: turn * Vec3::Z,
                }
            },
            rate: 0.0,
            turning: 4.0 * FRAC_PI_2,
        };
        for share in [0.0, 1.0] {
            let there = (motion.pose)(share);
            assert!(block.nearest(&ball, &there, 100.0, 1e-3).unwrap().1 > 10.0);
        }
        let contact = block.first_contact(&ball, &motion, 0.0, 1e-3).unwrap();
        assert!((0.2..0.5).contains(&contact.share), "{contact:?}");
        assert!((-0.01..0.0).contains(&contact.distance), "{contact:?}");
        assert!(contact.place.z.abs() < 0.01, "{contact:?}");
    }

    #[test]
    fn a_ball_may_slide_along_a_face() {
        let (block, ball) = (block(), tool(3.0));
        let slide = |height: f64| {
            let motion = ToolMotion {
                pose: |share: f64| {
                    let axis = Vec3::new(0.3, 0.2 * share, 1.0).normalized().unwrap();
                    // The ball touches the plane, however it leans.
                    let middle = Point3::new(16.0 * share - 8.0, 0.0, 3.0 + height);
                    ToolPose {
                        tip: middle - axis * 3.0,
                        axis,
                    }
                },
                rate: 16.0 + 0.3 * 3.0,
                turning: 0.3,
            };
            block.first_contact(&ball, &motion, -0.05, 2e-3)
        };
        assert_eq!(slide(0.0), None);
        assert_eq!(slide(-0.04), None);
        assert!(slide(-0.06).is_some());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(40))]
        #[test]
        fn no_place_is_nearer(
            tip in proptest::array::uniform3(-15.0..15.0_f64),
            axis in proptest::array::uniform3(-1.0..1.0_f64),
            corner in 0.0..3.0_f64,
        ) {
            prop_assume!(axis.iter().map(|a| a * a).sum::<f64>() > 0.01);
            let (block, tool, pose) = (block(), tool(corner), pose(tip, axis));
            let (_, distance) = block.nearest(&tool, &pose, 1e3, 1e-2).unwrap();
            for [a, b, c] in &block.triangles {
                for i in 0..=20 {
                    for j in 0..=20 - i {
                        let [u, v] = [i, j].map(|k| f64::from(k) / 20.0);
                        let place = *a + (*b - *a) * u + (*c - *a) * v;
                        prop_assert!(tool.distance(&pose, place) >= distance - 1e-2 - 1e-9);
                    }
                }
            }
        }
    }
}

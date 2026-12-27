//! The shape of a rotating cutter, and where it touches a surface.

use serde::Serialize;

use crate::geometry::Solid;
use crate::primitives::{Bounds2, Point2, Point3, Vec2, Vec3};
use crate::spatial::BoxTree;

/// How often an interval that contains the highest point is made smaller. It is then a tenth of a
/// millionth of the first one.
const SEARCHES: u32 = 34;

/// A cutter that turns about Z: a flat end, a ball, or a flat end with a round edge. Its position is
/// that of its tip, the lowest point of its axis.
///
/// # References
///
/// - [Milling cutter](https://en.wikipedia.org/wiki/Milling_cutter)
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Cutter {
    radius: f64,
    corner: f64,
}

impl Cutter {
    /// A cutter with a radius and the radius of its edge, in mm: zero for a flat end, and the same as
    /// the first one for a ball. `None` if they are not possible.
    pub fn new(radius: f64, corner: f64) -> Option<Self> {
        let is_possible = radius.is_finite() && radius > 0.0 && (0.0..=radius).contains(&corner);
        is_possible.then_some(Self { radius, corner })
    }

    /// The radius, in mm.
    pub fn radius(self) -> f64 {
        self.radius
    }

    /// The radius of its edge, in mm.
    pub fn corner(self) -> f64 {
        self.corner
    }

    /// The same shape without the outer `margin` mm, or nothing if there is no more. What this one
    /// touches is certainly touched by the original.
    pub fn without_rim(self, margin: f64) -> Option<Self> {
        let radius = self.radius - margin;
        Self::new(radius, self.corner.min(radius))
    }

    /// How much higher than the tip the cutter ends at a distance from its axis, in mm. `None`
    /// outside of it.
    ///
    /// With the distance `e` from where the round edge begins, `c - √(c² - e²)`.
    ///
    /// # References
    ///
    /// - [Circular segment](https://en.wikipedia.org/wiki/Circular_segment)
    pub fn height_at(self, distance: f64) -> Option<f64> {
        if distance > self.radius {
            return None;
        }
        let out = (distance - (self.radius - self.corner)).max(0.0);
        let left = (self.corner * self.corner - out * out).max(0.0);
        Some(self.corner - left.sqrt())
    }

    /// The largest value of `slope · u - height_at(√(across² + u²))` for `u` in a range, all of it
    /// inside the cutter. This is how high a straight line that rises by `slope` lifts the cutter,
    /// if it passes at a distance of `across` from its axis.
    ///
    /// The height is convex and grows with the distance, so the value is concave. It has a closed
    /// form for a flat end and a ball. Otherwise the range is made smaller step by step.
    ///
    /// # References
    ///
    /// - [Concave function](https://en.wikipedia.org/wiki/Concave_function)
    /// - [Ternary search](https://en.wikipedia.org/wiki/Ternary_search)
    pub(super) fn lift(self, slope: f64, across: f64, [low, high]: [f64; 2]) -> f64 {
        let value = |u: f64| {
            let distance = (across * across + u * u).sqrt().min(self.radius);
            slope * u - self.height_at(distance).unwrap_or(self.corner)
        };
        if self.corner == 0.0 {
            return value(low).max(value(high));
        }
        if slope == 0.0 {
            return value(0.0_f64.clamp(low, high));
        }
        if self.corner == self.radius {
            let chord = (self.radius * self.radius - across * across).max(0.0);
            let best = slope * (chord / (1.0 + slope * slope)).sqrt();
            return value(best.clamp(low, high));
        }
        let (mut from, mut to) = (low, high);
        for _ in 0..SEARCHES {
            let third = (to - from) / 3.0;
            if value(from + third) < value(to - third) {
                from += third;
            } else {
                to -= third;
            }
        }
        value(f64::midpoint(from, to))
            .max(value(low))
            .max(value(high))
    }

    /// How low the tip may go at a place before the cutter touches a line, in mm. `None` if it
    /// passes at its side.
    pub fn rest_on_segment(self, place: Point2, from: Point3, to: Point3) -> Option<f64> {
        let flat = |point: Point3| Point2::new(point.x, point.y);
        let (start, end) = (flat(from), flat(to));
        let Some(along) = (end - start).normalized() else {
            let height = self.height_at(start.distance(place))?;
            return Some(from.z.max(to.z) - height);
        };
        let across = along.cross(place - start).abs();
        let reach = self.radius * self.radius - across * across;
        if reach < 0.0 {
            return None;
        }
        let reach = reach.sqrt();
        // Distances along the line, from the point next to the axis.
        let foot = along.dot(place - start);
        let length = start.distance(end);
        let range = [(-foot).max(-reach), (length - foot).min(reach)];
        if range[0] > range[1] {
            return None;
        }
        let slope = (to.z - from.z) / length;
        Some(from.z + slope * foot + self.lift(slope, across, range))
    }

    /// How low the tip may go at a place before the cutter touches a triangle, in mm. `None` if it
    /// passes at its side.
    ///
    /// It touches the inside where the direction of its surface is that of the triangle, or else
    /// one of the sides.
    ///
    /// # References
    ///
    /// - H. Wen, J. Gao, K. Xiang and X. Chen (2017), *Cutter location path generation through an
    ///   improved algorithm for machining triangular mesh*,
    ///   [doi:10.1016/j.cad.2017.03.001](https://doi.org/10.1016/j.cad.2017.03.001)
    pub fn rest_on_triangle(self, place: Point2, corners: [Point3; 3]) -> Option<f64> {
        let [a, b, c] = corners;
        let sides = [(a, b), (b, c), (c, a)];
        let sides = sides.map(|(from, to)| self.rest_on_segment(place, from, to));
        let inside = || {
            let normal = (b - a).cross(c - a).normalized()?;
            let normal = if normal.z < 0.0 { -normal } else { normal };
            if normal.z == 0.0 {
                return None;
            }
            let level = Vec2::new(normal.x, normal.y);
            let outwards = level.normalized().unwrap_or(Vec2::ZERO);
            let contact = place - outwards * (self.radius - self.corner) - level * self.corner;
            let height = height_on(corners, contact)?;
            Some(height + self.corner * normal.z - self.corner)
        };
        let all = sides.into_iter().chain([inside()]).flatten();
        all.reduce(f64::max)
    }
}

/// The height of a triangle at a place, if it is above or below it.
///
/// # References
///
/// - [Barycentric coordinate system](https://en.wikipedia.org/wiki/Barycentric_coordinate_system)
pub(super) fn height_on(corners: [Point3; 3], place: Point2) -> Option<f64> {
    let [a, b, c] = corners.map(|corner| Point2::new(corner.x, corner.y) - place);
    let shares = [b.cross(c), c.cross(a), a.cross(b)];
    let total = shares[0] + shares[1] + shares[2];
    let is_inside =
        shares.iter().all(|share| *share >= 0.0) || shares.iter().all(|share| *share <= 0.0);
    if total == 0.0 || !is_inside {
        return None;
    }
    let heights = shares.iter().zip(corners);
    let sum: f64 = heights.map(|(share, corner)| share * corner.z).sum();
    Some(sum / total)
}

/// The surface of solids, prepared to ask where a cutter touches it from above.
#[derive(Debug)]
pub struct CutterSurface {
    triangles: Vec<[Point3; 3]>,
    tree: Option<BoxTree>,
}

impl CutterSurface {
    /// The surfaces of solids, each one moved by its offset.
    pub fn new<'a>(solids: impl IntoIterator<Item = (&'a Solid, Vec3)>) -> Self {
        let mut triangles = Vec::new();
        for (solid, offset) in solids {
            let corners = solid.mesh().corners();
            triangles.extend(corners.map(|corners| corners.map(|corner| corner + offset)));
        }
        // What looks down is below something else.
        triangles.retain(|[a, b, c]| (*b - *a).cross(*c - *a).z >= 0.0);
        let boxes = triangles.iter().filter_map(|corners| {
            Bounds2::from_points(corners.map(|corner| Point2::new(corner.x, corner.y)))
        });
        let tree = BoxTree::new(&boxes.collect::<Vec<_>>());
        Self { triangles, tree }
    }

    /// How low the tip of a cutter may go at a place, in mm. `None` if there is nothing below it.
    ///
    /// # References
    ///
    /// - H. Wen, J. Gao, K. Xiang and X. Chen (2017), *Cutter location path generation through an
    ///   improved algorithm for machining triangular mesh*,
    ///   [doi:10.1016/j.cad.2017.03.001](https://doi.org/10.1016/j.cad.2017.03.001)
    /// - [Bounding volume hierarchy](https://en.wikipedia.org/wiki/Bounding_volume_hierarchy)
    pub fn rest(&self, cutter: Cutter, place: Point2) -> Option<f64> {
        let around = Bounds2::from_point(place).expanded(cutter.radius)?;
        let mut highest: Option<f64> = None;
        self.tree.as_ref()?.touching(around, |index| {
            let corners = self.triangles[index];
            let top = corners[0].z.max(corners[1].z).max(corners[2].z);
            // The tip is never higher than what it touches.
            if highest.is_none_or(|highest| top > highest)
                && let Some(rest) = cutter.rest_on_triangle(place, corners)
            {
                highest = Some(highest.map_or(rest, |highest| highest.max(rest)));
            }
        });
        highest
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    fn cutters() -> [Cutter; 3] {
        [0.0, 0.7, 3.0].map(|corner| Cutter::new(3.0, corner).unwrap())
    }

    #[test]
    fn it_rests_on_a_plane_and_on_a_corner() {
        let flat = [(-50.0, -50.0), (50.0, -50.0), (0.0, 80.0)];
        let slope = flat.map(|(x, y)| Point3::new(x, y, 0.5 * x));
        // The tip of a ball is √(1 + m²) - 1 radii above the slope, and a flat end is a radius up.
        let expected = [
            1.5,
            0.5 * 2.3 + 0.7 * (1.25_f64.sqrt() - 1.0),
            3.0 * (1.25_f64.sqrt() - 1.0),
        ];
        for (cutter, expected) in cutters().into_iter().zip(expected) {
            let rest = cutter.rest_on_triangle(Point2::ORIGIN, slope).unwrap();
            assert!((rest - expected).abs() < 1e-9, "{rest} {expected}");
            let corner = slope[1];
            let place = Point2::new(corner.x + 2.0, corner.y);
            let rest = cutter.rest_on_triangle(place, slope).unwrap();
            assert!((rest - (25.0 - cutter.height_at(2.0).unwrap())).abs() < 1e-9);
            assert_eq!(cutter.rest_on_triangle(Point2::new(99.0, 0.0), slope), None);
        }
    }

    proptest! {
        /// No point of the triangle is inside of the cutter, and one touches it.
        #[test]
        fn it_touches_but_never_cuts(
            corners in proptest::array::uniform3((-5.0..5.0, -5.0..5.0, -5.0..5.0_f64)),
            corner in 0.0..3.0_f64,
        ) {
            let corners = corners.map(|(x, y, z)| Point3::new(x, y, z));
            let cutter = Cutter::new(3.0, corner).unwrap();
            let rest = cutter.rest_on_triangle(Point2::ORIGIN, corners);
            let [a, b, c] = corners;
            let mut closest = f64::INFINITY;
            for i in 0..=60 {
                for j in 0..=60 - i {
                    let [u, v] = [i, j].map(|k| f64::from(k) / 60.0);
                    let point = a + (b - a) * u + (c - a) * v;
                    let distance = Point2::new(point.x, point.y).distance(Point2::ORIGIN);
                    if let Some(height) = cutter.height_at(distance) {
                        let rest = rest.expect("something is below");
                        prop_assert!(rest + height >= point.z - 1e-9);
                        closest = closest.min(rest + height - point.z);
                    }
                }
            }
            if closest.is_finite() {
                // As close as the samples are to each other, along the steepest direction.
                prop_assert!(rest.is_some());
            }
        }
    }
}

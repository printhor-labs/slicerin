//! The height of the surfaces that look up.

use crate::geometry::Solid;
use crate::primitives::{Bounds2, Point2, Point3, Vec3};
use crate::spatial::BoxTree;

/// The triangles of some solids that look up, prepared to ask many times how high they are at a place.
///
/// ```
/// use slicerin_kernel::{Point2, Point3, Solid, Tolerance, Tops, Vec3};
///
/// let [o, x, y, z] = [[0.0; 3], [6.0, 0.0, 0.0], [0.0, 6.0, 0.0], [0.0, 0.0, 6.0]]
///     .map(|[x, y, z]| Point3::new(x, y, z));
/// let triangles = [[o, y, x], [o, x, z], [x, y, z], [y, o, z]];
/// let solid = Solid::from_triangles(&triangles, &Tolerance::default()).unwrap().solid;
/// let tops = Tops::new([(&solid, Vec3::Z * 10.0)]);
/// let height = tops.highest(Point2::new(1.0, 2.0), 10.0, 16.0).unwrap();
/// assert!((height - 13.0).abs() < 1e-12);
/// assert_eq!(tops.highest(Point2::new(1.0, 2.0), 14.0, 16.0), None);
/// ```
#[derive(Debug)]
pub struct Tops {
    triangles: Vec<[Point3; 3]>,
    tree: Option<BoxTree>,
}

impl Tops {
    /// Prepares the search in solids, each one moved by a vector.
    pub fn new<'a>(solids: impl IntoIterator<Item = (&'a Solid, Vec3)>) -> Self {
        let corners = solids.into_iter().flat_map(|(solid, offset)| {
            let corners = solid.mesh().corners();
            corners.map(move |corners| corners.map(|corner| corner + offset))
        });
        // A vertical one has no height, and its neighbours have the same edges.
        let triangles: Vec<_> = corners
            .filter(|corners| area_from_above(corners.map(from_above)) > 0.0)
            .collect();
        let boxes = triangles.iter().map(|corners| {
            let [a, b, c] = corners.map(|corner| Bounds2::from_point(from_above(corner)));
            a.union(b).union(c)
        });
        let tree = BoxTree::new(&boxes.collect::<Vec<_>>());
        Self { triangles, tree }
    }

    /// The highest of these surfaces at a place, if there is one between two heights, in mm. The triangles are the
    /// surface, not the exact shapes that they may come from. It is calculated with `f64`, so it is a height and not
    /// a decision of what is inside.
    ///
    /// The height is that of the corners, weighted with the areas of the triangles opposite to them:
    /// `z = (A₁ z₁ + A₂ z₂ + A₃ z₃) / (A₁ + A₂ + A₃)`.
    ///
    /// # References
    ///
    /// - [Barycentric coordinate system](https://en.wikipedia.org/wiki/Barycentric_coordinate_system#Barycentric_coordinates_on_triangles)
    /// - [Bounding volume hierarchy](https://en.wikipedia.org/wiki/Bounding_volume_hierarchy)
    pub fn highest(&self, place: Point2, low: f64, high: f64) -> Option<f64> {
        /// Rounding of a share of the area. Without it, a place on an edge could be on neither side.
        const ROUNDING: f64 = 1e-9;
        let mut highest: Option<f64> = None;
        self.tree
            .as_ref()?
            .touching(Bounds2::from_point(place), |index| {
                let corners = self.triangles[index];
                let [a, b, c] = corners.map(from_above);
                let whole = area_from_above([a, b, c]);
                let shares = [[place, b, c], [a, place, c], [a, b, place]]
                    .map(|part| area_from_above(part) / whole);
                if shares.iter().any(|share| *share < -ROUNDING) {
                    return;
                }
                let height: f64 = shares.iter().zip(corners).map(|(s, p)| s * p.z).sum();
                if (low..=high).contains(&height) && highest.is_none_or(|other| height > other) {
                    highest = Some(height);
                }
            });
        highest
    }
}

fn from_above(point: Point3) -> Point2 {
    Point2::new(point.x, point.y)
}

/// Twice the area of a triangle, positive if it is counter-clockwise: then it looks up.
fn area_from_above([a, b, c]: [Point2; 3]) -> f64 {
    (b - a).cross(c - a)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::Tolerance;
    use crate::testing::sphere;

    #[test]
    fn a_sphere_has_the_height_of_its_upper_half() {
        let solid = Solid::from_triangles(&sphere(10.0, 5), &Tolerance::default())
            .unwrap()
            .solid;
        let above = Vec3::Z * 30.0;
        let tops = Tops::new([(&solid, Vec3::ZERO), (&solid, above)]);
        for step in 0..90 {
            let (x, y) = (f64::from(step) / 10.0, f64::from(step % 7) / 10.0);
            let expected = (100.0 - x * x - y * y).sqrt();
            let place = Point2::new(x, y);
            let low = tops.highest(place, -20.0, 15.0).unwrap();
            let high = tops.highest(place, -20.0, 50.0).unwrap();
            assert!((low - expected).abs() < 0.1, "{x} {y}: {low}");
            assert!((high - low - 30.0).abs() < 1e-9);
        }
        assert_eq!(tops.highest(Point2::new(0.0, 0.0), 11.0, 15.0), None);
        assert_eq!(tops.highest(Point2::new(10.5, 0.0), -20.0, 50.0), None);
    }

    #[test]
    fn nothing_has_no_height() {
        assert_eq!(
            Tops::new([]).highest(Point2::ORIGIN, f64::MIN, f64::MAX),
            None
        );
    }
}

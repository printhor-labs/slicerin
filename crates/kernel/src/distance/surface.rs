//! The point of a solid that is closest to another one.

use crate::geometry::Solid;
use crate::primitives::{Bounds3, Point3};
use crate::spatial::SpaceTree;

/// The triangles of a solid, prepared to ask many times which point is closest.
///
/// ```
/// use slicerin_kernel::{NearSurface, Point3, Solid, Tolerance};
///
/// let [o, x, y, z] = [[0.0; 3], [6.0, 0.0, 0.0], [0.0, 6.0, 0.0], [0.0, 0.0, 6.0]]
///     .map(|[x, y, z]| Point3::new(x, y, z));
/// let triangles = [[o, y, x], [o, x, z], [x, y, z], [y, o, z]];
/// let solid = Solid::from_triangles(&triangles, &Tolerance::default()).unwrap().solid;
/// let near = NearSurface::new(&solid).closest(Point3::new(1.0, 1.0, -2.0), f64::INFINITY).unwrap();
/// assert_eq!((near.point, near.distance), (Point3::new(1.0, 1.0, 0.0), 2.0));
/// ```
#[derive(Debug, Clone)]
pub struct NearSurface {
    triangles: Vec<[Point3; 3]>,
    tree: Option<SpaceTree>,
}

/// The closest point of a surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SurfacePoint {
    /// Where it is.
    pub point: Point3,
    /// How far it is, in mm.
    pub distance: f64,
    /// The triangle of the solid that it lies on. If several are equally far, the first one.
    pub triangle: usize,
}

impl NearSurface {
    /// Prepares the search.
    pub fn new(solid: &Solid) -> Self {
        let triangles: Vec<[Point3; 3]> = solid.mesh().corners().collect();
        let boxes = triangles.iter().map(|[a, b, c]| {
            let first = Bounds3::from_point(*a);
            first
                .union(Bounds3::from_point(*b))
                .union(Bounds3::from_point(*c))
        });
        let tree = SpaceTree::new(&boxes.collect::<Vec<_>>());
        Self { triangles, tree }
    }

    /// The closest point of the surface that is less than `limit` mm away. The triangles are the
    /// surface, not the exact shapes that they may come from. It is calculated with `f64`, so it is
    /// not a decision of what is inside.
    ///
    /// # References
    ///
    /// - N. Roussopoulos, S. Kelley and F. Vincent (1995), *Nearest neighbor queries*,
    ///   [doi:10.1145/223784.223794](https://doi.org/10.1145/223784.223794)
    /// - [Bounding volume hierarchy](https://en.wikipedia.org/wiki/Bounding_volume_hierarchy)
    pub fn closest(&self, place: Point3, limit: f64) -> Option<SurfacePoint> {
        let on = |triangle: usize| closest_of_triangle(place, self.triangles[triangle]);
        let measure = |triangle| (on(triangle) - place).norm_squared();
        let (triangle, squared) = self.tree.as_ref()?.nearest(place, limit * limit, measure)?;
        Some(SurfacePoint {
            point: on(triangle),
            distance: squared.sqrt(),
            triangle,
        })
    }
}

/// The point of a triangle that is closest to another point.
///
/// It is the foot of the perpendicular if that lies inside, and otherwise on one of the sides.
///
/// # References
///
/// - [Distance from a point to a plane](https://en.wikipedia.org/wiki/Distance_from_a_point_to_a_plane)
/// - [Distance from a point to a line](https://en.wikipedia.org/wiki/Distance_from_a_point_to_a_line)
pub(crate) fn closest_of_triangle(point: Point3, corners: [Point3; 3]) -> Point3 {
    let [a, b, c] = corners;
    let sides = [[a, b], [b, c], [c, a]];
    if let Some(normal) = (b - a).cross(c - a).normalized() {
        let foot = point - normal * (point - a).dot(normal);
        let is_inside =
            |[start, end]: [Point3; 2]| (end - start).cross(foot - start).dot(normal) >= 0.0;
        if sides.into_iter().all(is_inside) {
            return foot;
        }
    }
    let on_sides = sides.map(|[start, end]| {
        let along = end - start;
        let share = (point - start).dot(along) / along.norm_squared();
        start.lerp(
            end,
            if share.is_nan() {
                0.0
            } else {
                share.clamp(0.0, 1.0)
            },
        )
    });
    let mut best = on_sides[0];
    for other in on_sides {
        if other.distance(point) < best.distance(point) {
            best = other;
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use proptest::{collection::vec, prelude::*};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::Tolerance;
    use crate::testing::{point3, sphere};

    #[test]
    fn a_sphere_is_a_radius_from_its_center() {
        let solid = Solid::from_triangles(&sphere(10.0, 24), &Tolerance::default())
            .unwrap()
            .solid;
        let surface = NearSurface::new(&solid);
        for (x, expected) in [(0.0, 10.0), (4.0, 6.0), (13.0, 3.0)] {
            let near = surface
                .closest(Point3::new(x, 0.0, 0.0), f64::INFINITY)
                .unwrap();
            assert!((near.distance - expected).abs() < 0.15, "{x} {near:?}");
        }
        assert_eq!(surface.closest(Point3::new(13.0, 0.0, 0.0), 1.0), None);
    }

    proptest! {
        #[test]
        fn agrees_with_all_triangles(
            corners in vec(proptest::array::uniform3(point3()), 0..60),
            place in point3(),
            limit in 1.0..3000.0,
        ) {
            // Some twice, to have equal distances.
            let triangles: Vec<_> = corners.iter().chain(corners.iter().take(9)).copied().collect();
            let boxes: Vec<_> = triangles
                .iter()
                .map(|corners| Bounds3::from_points(*corners).unwrap())
                .collect();
            let surface = NearSurface { tree: SpaceTree::new(&boxes), triangles };
            let all = surface.triangles.iter().enumerate().map(|(triangle, corners)| {
                ((closest_of_triangle(place, *corners) - place).norm_squared(), triangle)
            });
            let expected = all.filter(|found| found.0 < limit * limit);
            let expected = expected.min_by(|a, b| a.partial_cmp(b).unwrap());
            let found = surface.closest(place, limit);
            prop_assert_eq!(found.map(|near| near.triangle), expected.map(|near| near.1));
        }

        /// No other point of the triangle is closer.
        #[test]
        fn the_point_of_a_triangle_beats_all_samples(
            corners in proptest::array::uniform3(point3()),
            place in point3(),
        ) {
            let [a, b, c] = corners;
            let distance = closest_of_triangle(place, corners).distance(place);
            for i in 0..=20 {
                for j in 0..=20 - i {
                    let [u, v] = [i, j].map(|k| f64::from(k) / 20.0);
                    let point = a + (b - a) * u + (c - a) * v;
                    prop_assert!(point.distance(place) >= distance - 1e-6);
                }
            }
        }
    }
}

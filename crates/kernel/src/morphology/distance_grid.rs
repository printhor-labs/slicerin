//! How far places are from the surface of a part, prepared to be asked very often.

use crate::primitives::{Bounds3, Point3, Vec3};

use super::Obstacles;

/// Largest number of samples. More would need too much memory in a browser.
const MOST: usize = 8_000_000;

/// The signed distance from a surface at the samples of a regular grid, in mm: negative inside.
///
/// Farther away than a limit it only says that it is at least that far. Between the samples it is interpolated,
/// which is exact next to a flat face. Next to an edge it may be wrong by half of the diagonal of a cell. So it is made
/// to be looked at, and decides nothing.
///
/// # References
///
/// - S. F. Frisken, R. N. Perry, A. P. Rockwood and T. R. Jones (2000), *Adaptively sampled distance fields*,
///   [doi:10.1145/344779.344899](https://doi.org/10.1145/344779.344899)
#[derive(Debug, Clone, PartialEq)]
pub struct DistanceGrid {
    origin: Point3,
    step: f64,
    size: [usize; 3],
    limit: f64,
    /// Along X first, then Y, then Z.
    values: Vec<f32>,
}

impl DistanceGrid {
    /// The distances from closed surfaces in a box. `None` if the step or the limit is not possible, or if there
    /// would be too many samples.
    ///
    /// The sign is the winding number along vertical lines.
    ///
    /// # References
    ///
    /// - [Point in polygon](https://en.wikipedia.org/wiki/Point_in_polygon)
    pub fn new(surfaces: &Obstacles, bounds: Bounds3, step: f64, limit: f64) -> Option<Self> {
        let is_possible = |value: f64| value.is_finite() && value > 0.0;
        if !is_possible(step) || !is_possible(limit) {
            return None;
        }
        let extent = bounds.size();
        let along = |length: f64| (length / step).ceil() + 1.0;
        let size = [extent.x, extent.y, extent.z].map(along);
        if size.iter().product::<f64>() > MOST as f64 {
            return None;
        }
        let mut grid = Self {
            origin: bounds.min(),
            step,
            size: size.map(|count| count as usize),
            limit,
            values: Vec::new(),
        };
        let windings = grid.windings(surfaces);
        let values = windings.iter().enumerate().map(|(index, winding)| {
            let far = surfaces.distance(grid.place(index), limit).unwrap_or(limit);
            (if *winding > 0 { -far } else { far }) as f32
        });
        grid.values = values.collect();
        Some(grid)
    }

    /// How often the surfaces go around each sample.
    fn windings(&self, surfaces: &Obstacles) -> Vec<i32> {
        let [columns, rows, levels] = self.size;
        // How the winding number changes from one level to the next.
        let mut changes = vec![0; columns * rows * levels];
        let index = |place: f64, start: f64| (place - start) / self.step;
        for corners in surfaces.triangles() {
            let [a, b, c] = *corners;
            let normal = (b - a).cross(c - a);
            if normal.z == 0.0 {
                continue;
            }
            let Some(bounds) = Bounds3::from_points(*corners) else {
                continue;
            };
            let range = |low: f64, high: f64, count: usize| {
                low.ceil().max(0.0) as usize..((high.floor() + 1.0).max(0.0) as usize).min(count)
            };
            let (min, max) = (bounds.min(), bounds.max());
            let (x, y) = (self.origin.x, self.origin.y);
            for row in range(index(min.y, y), index(max.y, y), rows) {
                for column in range(index(min.x, x), index(max.x, x), columns) {
                    let at = self.place(column + columns * row);
                    let crossed = [(a, b), (b, c), (c, a)].into_iter();
                    if crossed.filter(|(a, b)| is_left_of(at, *a, *b)).count() % 2 == 0 {
                        continue;
                    }
                    let way = (at.x - a.x) * normal.x + (at.y - a.y) * normal.y;
                    let height = (a.z - way / normal.z).clamp(min.z, max.z);
                    // The samples below are inside of a face that looks up.
                    let first = index(height, self.origin.z).ceil().max(0.0) as usize;
                    let side = if normal.z > 0.0 { 1 } else { -1 };
                    let line = column + columns * row;
                    changes[line] += side;
                    if first < levels {
                        changes[line + columns * rows * first] -= side;
                    }
                }
            }
        }
        for index in columns * rows..changes.len() {
            changes[index] += changes[index - columns * rows];
        }
        changes
    }

    /// The first sample.
    pub fn origin(&self) -> Point3 {
        self.origin
    }

    /// The distance between two samples, in mm.
    pub fn step(&self) -> f64 {
        self.step
    }

    /// The number of samples along X, Y and Z.
    pub fn size(&self) -> [usize; 3] {
        self.size
    }

    /// Farther away than this, in mm, the distance is not known.
    pub fn limit(&self) -> f64 {
        self.limit
    }

    /// The distances, along X first, then Y, then Z.
    pub fn values(&self) -> &[f32] {
        &self.values
    }

    /// A grid with known distances. `None` if their number is not right.
    pub fn from_values(
        origin: Point3,
        step: f64,
        size: [usize; 3],
        limit: f64,
        values: Vec<f32>,
    ) -> Option<Self> {
        let [x, y, z] = size;
        let count = x.checked_mul(y)?.checked_mul(z)?;
        let is_valid = count > 0 && count == values.len() && step > 0.0 && limit > 0.0;
        is_valid.then_some(Self {
            origin,
            step,
            size,
            limit,
            values,
        })
    }

    /// Where a sample is.
    pub fn place(&self, index: usize) -> Point3 {
        let [x, y, _] = self.size;
        let [i, j, k] = [index % x, index / x % y, index / (x * y)].map(|at| at as f64 * self.step);
        self.origin + Vec3::new(i, j, k)
    }

    /// The sample that is nearest to a place.
    pub fn nearest(&self, place: Point3) -> usize {
        let [i, j, k] = self.cell(place, 0.5).map(|(index, _)| index);
        i + self.size[0] * (j + self.size[1] * k)
    }

    /// The cell with a place, moved by some steps, and where in it the place is, along each axis.
    fn cell(&self, place: Point3, shift: f64) -> [(usize, f64); 3] {
        let way = place - self.origin;
        let along = [(way.x, 0), (way.y, 1), (way.z, 2)];
        along.map(|(way, axis)| {
            let last = (self.size[axis] - 1) as f64;
            let at = (way / self.step + shift).clamp(0.0, last);
            (at.floor() as usize, at.fract())
        })
    }

    /// How far a place is from the surface, in mm. Negative inside. Outside of the box it is as at its side.
    ///
    /// # References
    ///
    /// - [Trilinear interpolation](https://en.wikipedia.org/wiki/Trilinear_interpolation)
    pub fn distance(&self, place: Point3) -> f64 {
        let cell = self.cell(place, 0.0);
        let mut sum = 0.0;
        for corner in 0..8_usize {
            let (mut weight, mut index, mut stride) = (1.0, 0, 1);
            for (axis, (first, share)) in cell.into_iter().enumerate() {
                let is_far = corner >> axis & 1 == 1;
                weight *= if is_far { share } else { 1.0 - share };
                index += stride * (first + usize::from(is_far));
                stride *= self.size[axis];
            }
            if weight > 0.0 {
                sum += weight * f64::from(self.values[index]);
            }
        }
        sum
    }
}

/// Whether a line from a place along X crosses an edge, seen from above. Both triangles at an edge get the same answer,
/// so no line slips through between them.
fn is_left_of(place: Point3, a: Point3, b: Point3) -> bool {
    if (a.y <= place.y) == (b.y <= place.y) {
        return false;
    }
    let (low, high) = if a.y < b.y { (a, b) } else { (b, a) };
    place.x < low.x + (place.y - low.y) / (high.y - low.y) * (high.x - low.x)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::geometry::Solid;
    use crate::primitives::Tolerance;

    #[test]
    fn distances_have_the_sign_of_the_side() {
        let block = Solid::cuboid([10.0, 8.0, 6.0], &Tolerance::default()).unwrap();
        // Its corner is at the origin.
        let shift = Point3::ORIGIN - block.bounds().min();
        let bounds = Bounds3::from_point(Point3::new(-2.0, -2.0, -2.0))
            .union(Bounds3::from_point(Point3::new(12.0, 10.0, 8.0)));
        let surfaces = Obstacles::new([(&block, shift)]);
        // Some samples are exactly at the edges.
        let grid = DistanceGrid::new(&surfaces, bounds, 0.5, 1.5).unwrap();
        for (place, expected) in [
            ([5.0, 4.0, 6.7], 0.7),
            ([5.0, 4.0, 5.2], -0.8),
            ([9.1, 4.3, 3.0], -0.9),
            ([-1.2, 4.3, 3.0], 1.2),
            ([5.0, 4.0, 3.0], -1.5),
            ([12.0, 10.0, 8.0], 1.5),
            ([90.0, 4.0, 3.0], 1.5),
        ] {
            let [x, y, z] = place;
            let found = grid.distance(Point3::new(x, y, z));
            assert!((found - expected).abs() < 1e-6, "{place:?}: {found}");
        }
        let same = DistanceGrid::from_values(
            grid.origin(),
            grid.step(),
            grid.size(),
            grid.limit(),
            grid.values().to_vec(),
        );
        assert_eq!(same.as_ref(), Some(&grid));
        let near = grid.place(grid.nearest(Point3::new(5.1, 4.2, 2.9)));
        assert_eq!(near, Point3::new(5.0, 4.0, 3.0));
        assert!(DistanceGrid::new(&surfaces, bounds, 1e-3, 1.0).is_none());
    }
}

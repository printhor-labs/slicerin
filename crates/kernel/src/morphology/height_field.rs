//! What is left of a block while a cutter moves through it.

use super::cutter::{Cutter, height_on};
use crate::geometry::Solid;
use crate::primitives::{Bounds2, Point2, Point3, Vec3};

/// The shortest way in the plane that has a direction, in mm. It is far below the distance between two
/// lines.
const SHORTEST: f64 = 1e-6;

/// The most lines of a field.
const MOST_LINES: f64 = 16e6;

/// The height of a surface on vertical lines with the same distance between them.
///
/// On each line, what a cutter leaves is calculated without approximation, for its whole way and
/// not only for some positions. What lies between two lines is not seen. A cutter on three axes
/// never leaves anything above an empty space, so one height is enough for each line.
///
/// # References
///
/// - T. Van Hook (1986), *Real-time shaded NC milling display*,
///   [doi:10.1145/15886.15887](https://doi.org/10.1145/15886.15887)
#[derive(Debug, Clone, PartialEq)]
pub struct HeightField {
    /// The first line.
    first: Point2,
    step: f64,
    columns: usize,
    rows: usize,
    heights: Vec<f32>,
}

/// Where a cutter goes deepest below a surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bite {
    /// The point of the surface.
    pub place: Point3,
    /// How far the cutter goes below it, in mm.
    pub depth: f64,
}

impl HeightField {
    /// A level surface with lines that are `step` mm apart, the first ones half a step from the
    /// sides. `None` if there would be none, or too many.
    pub fn new(area: Bounds2, step: f64, height: f64) -> Option<Self> {
        let size = area.size();
        let [columns, rows] = [size.x, size.y].map(|size| (size / step).round().max(1.0));
        let is_possible = step > 0.0 && size.x > 0.0 && size.y > 0.0 && height.is_finite();
        if !is_possible || columns * rows > MOST_LINES || !(columns * rows).is_finite() {
            return None;
        }
        let middle = area.center();
        let first = |middle: f64, count: f64| middle - (count - 1.0) / 2.0 * step;
        Some(Self {
            first: Point2::new(first(middle.x, columns), first(middle.y, rows)),
            step,
            columns: columns as usize,
            rows: rows as usize,
            heights: vec![height as f32; (columns * rows) as usize],
        })
    }

    /// A surface whose heights are known, row by row. `None` if they do not fill the rows.
    pub fn from_heights(
        first: Point2,
        step: f64,
        columns: usize,
        heights: Vec<f32>,
    ) -> Option<Self> {
        let is_whole = columns > 0 && !heights.is_empty() && heights.len().is_multiple_of(columns);
        (is_whole && step.is_finite() && step > 0.0).then(|| Self {
            first,
            step,
            columns,
            rows: heights.len() / columns,
            heights,
        })
    }

    /// Only one of `every` lines along X and along Y, from the first one. Their heights are the same.
    pub fn thinned(&self, every: usize) -> Self {
        let every = every.max(1);
        let rows = self.heights.chunks(self.columns).step_by(every);
        Self {
            first: self.first,
            step: self.step * every as f64,
            columns: self.columns.div_ceil(every),
            rows: self.rows.div_ceil(every),
            heights: rows
                .flat_map(|row| row.iter().step_by(every))
                .copied()
                .collect(),
        }
    }

    /// The distance between two lines, in mm.
    pub fn step(&self) -> f64 {
        self.step
    }

    /// The number of lines along X and along Y.
    pub fn size(&self) -> [usize; 2] {
        [self.columns, self.rows]
    }

    /// The heights, row by row.
    pub fn heights(&self) -> &[f32] {
        &self.heights
    }

    /// The place of a line.
    pub fn place(&self, column: usize, row: usize) -> Point2 {
        let along = |first: f64, index: usize| first + index as f64 * self.step;
        Point2::new(along(self.first.x, column), along(self.first.y, row))
    }

    /// The lines from one coordinate to another.
    fn between(&self, from: f64, to: f64, first: f64, count: usize) -> std::ops::Range<usize> {
        let index = |x: f64| ((x - first) / self.step).clamp(-1.0, count as f64);
        let start = index(from).ceil().max(0.0) as usize;
        let end = (index(to).floor() + 1.0).max(0.0) as usize;
        start..end.min(count).max(start)
    }

    /// Raises the surface to the top of a solid that is moved by an offset, where that is higher.
    pub fn cover(&mut self, solid: &Solid, offset: Vec3) {
        self.cover_with(solid.mesh().corners(), offset);
    }

    /// Like [`cover`](Self::cover), but only with the faces that look down. So a line has the height
    /// below which the solid is empty for the first time, seen from above.
    pub fn cover_undersides(&mut self, solid: &Solid, offset: Vec3) {
        let corners = solid.mesh().corners();
        let undersides = corners.filter(|[a, b, c]| (*b - *a).cross(*c - *a).z < 0.0);
        self.cover_with(undersides, offset);
    }

    fn cover_with(&mut self, triangles: impl Iterator<Item = [Point3; 3]>, offset: Vec3) {
        for corners in triangles {
            let corners = corners.map(|corner| corner + offset);
            let flat = corners.map(|corner| Point2::new(corner.x, corner.y));
            let Some(bounds) = Bounds2::from_points(flat) else {
                continue;
            };
            let (min, max) = (bounds.min(), bounds.max());
            for row in self.between(min.y, max.y, self.first.y, self.rows) {
                for column in self.between(min.x, max.x, self.first.x, self.columns) {
                    if let Some(height) = height_on(corners, self.place(column, row)) {
                        let old = &mut self.heights[row * self.columns + column];
                        *old = old.max(height as f32);
                    }
                }
            }
        }
    }

    /// Calls `visit` with each line that a cutter meets on a straight way, and the lowest height
    /// of the cutter there.
    ///
    /// Seen from the line, the cutter is a line that moves past it, so this is the same problem as
    /// that of a cutter that rests on a line, upside down.
    fn swept(
        &self,
        cutter: Cutter,
        [from, to]: [Point3; 2],
        mut visit: impl FnMut(usize, usize, f64),
    ) {
        let (start, end) = (Point2::new(from.x, from.y), Point2::new(to.x, to.y));
        let radius = cutter.radius();
        let length = start.distance(end);
        // A shorter way is vertical: rounding would decide its slope.
        let along = (end - start).normalized().filter(|_| length > SHORTEST);
        let slope = if length > SHORTEST {
            (to.z - from.z) / length
        } else {
            0.0
        };
        let [low, high] = [start.y.min(end.y) - radius, start.y.max(end.y) + radius];
        for row in self.between(low, high, self.first.y, self.rows) {
            // The part of the way whose circles reach this row limits the columns.
            let y = self.place(0, row).y;
            let (mut left, mut right) = (start.x.min(end.x), start.x.max(end.x));
            if start.y != end.y {
                let at = |y: f64| {
                    let share = ((y - start.y) / (end.y - start.y)).clamp(0.0, 1.0);
                    start.x + (end.x - start.x) * share
                };
                let (one, other) = (at(y - radius), at(y + radius));
                (left, right) = (one.min(other), one.max(other));
            }
            for column in self.between(left - radius, right + radius, self.first.x, self.columns) {
                let place = self.place(column, row);
                let bottom = if let Some(along) = along {
                    let across = along.cross(place - start);
                    let reach = radius * radius - across * across;
                    if reach < 0.0 {
                        continue;
                    }
                    let reach = reach.sqrt();
                    let foot = along.dot(place - start);
                    let range = [(-foot).max(-reach), (length - foot).min(reach)];
                    if range[0] > range[1] {
                        continue;
                    }
                    from.z + slope * foot - cutter.lift(-slope, across.abs(), range)
                } else {
                    match cutter.height_at(place.distance(start)) {
                        Some(height) => from.z.min(to.z) + height,
                        None => continue,
                    }
                };
                visit(column, row, bottom);
            }
        }
    }

    /// Removes what a cutter meets on a straight way, and returns its volume, in mm³.
    ///
    /// # References
    ///
    /// - T. Van Hook (1986), *Real-time shaded NC milling display*,
    ///   [doi:10.1145/15886.15887](https://doi.org/10.1145/15886.15887)
    pub fn remove(&mut self, cutter: Cutter, from: Point3, to: Point3) -> f64 {
        let mut heights = std::mem::take(&mut self.heights);
        let mut removed = 0.0;
        self.swept(cutter, [from, to], |column, row, bottom| {
            let height = &mut heights[row * self.columns + column];
            if f64::from(*height) > bottom {
                removed += f64::from(*height) - bottom;
                *height = bottom as f32;
            }
        });
        self.heights = heights;
        removed * self.step * self.step
    }

    /// Where a cutter goes deepest below the surface on a straight way, if it does so by more than
    /// `allowed` mm.
    pub fn deepest(&self, cutter: Cutter, from: Point3, to: Point3, allowed: f64) -> Option<Bite> {
        let mut deepest: Option<Bite> = None;
        self.swept(cutter, [from, to], |column, row, bottom| {
            let height = f64::from(self.heights[row * self.columns + column]);
            let depth = height - bottom;
            if depth > deepest.map_or(allowed, |bite| bite.depth) {
                let place = self.place(column, row);
                deepest = Some(Bite {
                    place: Point3::new(place.x, place.y, height),
                    depth,
                });
            }
        });
        deepest
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    fn block() -> HeightField {
        let corners = [Point2::ORIGIN, Point2::new(40.0, 30.0)];
        HeightField::new(Bounds2::from_points(corners).unwrap(), 0.1, 0.0).unwrap()
    }

    #[test]
    fn a_slot_has_its_volume() {
        let mut block = block();
        assert_eq!(block.size(), [400, 300]);
        let flat = Cutter::new(3.0, 0.0).unwrap();
        let (from, to) = (Point3::new(10.0, 10.0, -2.0), Point3::new(30.0, 20.0, -2.0));
        let volume = block.remove(flat, from, to);
        let area = 6.0 * from.distance(to) + std::f64::consts::PI * 9.0;
        assert!((volume - 2.0 * area).abs() < 0.01 * volume, "{volume}");
        // There is nothing left on the same way, but beside it there is.
        assert_eq!(block.remove(flat, from, to), 0.0);
        assert_eq!(block.deepest(flat, to, from, 0.0), None);
        let side = Vec3::new(0.0, 1.0, 0.0);
        let bite = block.deepest(flat, from + side, to + side, 0.0).unwrap();
        assert!((bite.depth - 2.0).abs() < 1e-6);
    }

    #[test]
    fn fewer_lines_have_the_same_heights() {
        let mut block = block();
        let ball = Cutter::new(3.0, 3.0).unwrap();
        block.remove(
            ball,
            Point3::new(5.0, 5.0, -1.0),
            Point3::new(30.0, 20.0, -4.0),
        );
        let thin = block.thinned(7);
        assert_eq!(thin.size(), [58, 43]);
        for (column, row) in [(0, 0), (20, 13), (57, 42)] {
            let place = block.place(column * 7, row * 7);
            assert!(thin.place(column, row).distance(place) < 1e-9);
            let old = block.heights()[row * 7 * 400 + column * 7];
            assert_eq!(thin.heights()[row * 58 + column], old);
        }
        let heights = thin.heights().to_vec();
        let again = HeightField::from_heights(thin.place(0, 0), thin.step(), 58, heights);
        assert_eq!(again, Some(thin));
        assert_eq!(
            HeightField::from_heights(Point2::ORIGIN, 1.0, 2, vec![0.0; 3]),
            None
        );
    }

    /// Rounding makes a movement along Z a very steep one, whose slope has no meaning.
    #[test]
    fn an_almost_vertical_way_goes_no_deeper_than_its_ends() {
        let wide = Cutter::new(20.0, 0.0).unwrap();
        let mut block = block();
        let (from, to) = (
            Point3::new(20.5, 17.0, -10.2),
            Point3::new(20.499_999_999_999_97, 17.0, -8.5),
        );
        let bite = block.deepest(wide, from, to, 0.0).unwrap();
        assert!((bite.depth - 10.2).abs() < 1e-6, "{}", bite.depth);
        block.remove(wide, from, to);
        let lowest = block.heights().iter().copied().fold(0.0, f32::min);
        assert!((lowest + 10.2).abs() < 1e-5, "{lowest}");
    }

    proptest! {
        /// Many separate positions leave a little more than the whole way.
        #[test]
        fn a_way_is_the_sum_of_its_positions(
            ends in proptest::array::uniform2((2.0..12.0, 2.0..12.0, -3.0..0.0_f64)),
            corner in prop_oneof![Just(0.0), Just(2.0), 0.0..2.0_f64],
        ) {
            let corners = [Point2::ORIGIN, Point2::new(14.0, 14.0)];
            let area = Bounds2::from_points(corners).unwrap();
            let mut way = HeightField::new(area, 0.5, 0.0).unwrap();
            let mut steps = way.clone();
            let cutter = Cutter::new(2.0, corner).unwrap();
            let [from, to] = ends.map(|(x, y, z)| Point3::new(x, y, z));
            way.remove(cutter, from, to);
            for index in 0..=1000 {
                let place = from + (to - from) * (f64::from(index) / 1000.0);
                steps.remove(cutter, place, place);
            }
            for (whole, positions) in way.heights().iter().zip(steps.heights()) {
                prop_assert!(whole <= &(positions + 1e-5), "{whole} {positions}");
            }
            let missing = way.heights().iter().zip(steps.heights());
            let missing = missing.filter(|(whole, positions)| *positions - *whole > 0.1);
            // Only at the rim, which may pass a line between two positions.
            prop_assert!(missing.count() < 40);
        }
    }
}

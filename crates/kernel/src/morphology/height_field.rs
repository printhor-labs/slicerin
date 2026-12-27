//! What is left of a block while a cutter moves through it.

use super::cutter::{Cutter, height_on};
use crate::geometry::Solid;
use crate::primitives::{Affine3, Bounds2, Point2, Point3, Vec2, Vec3};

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

/// A surface that was made with the work in another position.
#[derive(Debug, Clone, Copy)]
pub struct SeenFrom<'a> {
    /// The surface.
    pub field: &'a HeightField,
    /// From the coordinates of the new position to those in which the surface was made.
    pub place: Affine3,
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

    /// One line for each square of `every` × `every` lines, in its middle and with the greatest height of all of them. So
    /// it is nowhere lower than this surface, up to half of the diagonal of a square to the side.
    pub fn raised(&self, every: usize) -> Self {
        let every = every.max(1);
        let columns = self.columns.div_ceil(every);
        let rows = self.rows.div_ceil(every);
        let mut heights = vec![f32::NEG_INFINITY; columns * rows];
        for (index, height) in self.heights.iter().enumerate() {
            let (row, column) = (index / self.columns, index % self.columns);
            let highest = &mut heights[row / every * columns + column / every];
            *highest = highest.max(*height);
        }
        let middle = (every - 1) as f64 / 2.0 * self.step;
        Self {
            first: self.first + Vec2::new(middle, middle),
            step: self.step * every as f64,
            columns,
            rows,
            heights,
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

    /// The height at the line next to a place, or `None` outside.
    pub fn height_near(&self, place: Point2) -> Option<f64> {
        let index = |at: f64, first: f64, count: usize| {
            let index = ((at - first) / self.step).round();
            (index >= 0.0 && index < count as f64).then_some(index as usize)
        };
        let column = index(place.x, self.first.x, self.columns)?;
        let row = index(place.y, self.first.y, self.rows)?;
        Some(f64::from(self.heights[row * self.columns + column]))
    }

    /// Lowers the surface to the material that is also below all the others, which were made from
    /// other sides. Lines without any get `lowest`.
    ///
    /// A cutter that comes from one side leaves what is below a surface, seen from there. So after
    /// several sides, the material is what is below all of these surfaces. The highest point of it
    /// on each line is found by going down in steps as long as the distance between two lines, and
    /// then by halving the last one. A wall that is thinner than this may be missed, and a wall that
    /// is parallel to a line may be off by one line of the other surface.
    ///
    /// # References
    ///
    /// - A. Laurentini (1994), *The visual hull concept for silhouette-based image understanding*,
    ///   [doi:10.1109/34.273735](https://doi.org/10.1109/34.273735)
    /// - [Bisection method](https://en.wikipedia.org/wiki/Bisection_method)
    pub fn lower_to(&mut self, others: &[SeenFrom], lowest: f64) {
        self.lower(others, lowest, true);
    }

    fn lower(&mut self, others: &[SeenFrom], lowest: f64, skips_air: bool) {
        /// How often the last step is halved.
        const HALVINGS: u32 = 4;
        if others.is_empty() {
            return;
        }
        let step = self.step;
        // Steps that are looked at together: over them, no line leaves a block and those around it.
        let highest: Vec<Highest> = others
            .iter()
            .map(|other| Highest::new(other.field))
            .collect();
        let finest = others.iter().map(|other| other.field.step);
        let finest = finest.fold(f64::INFINITY, f64::min);
        let many = (Highest::BLOCK as f64 * finest / step).floor().max(1.0) as u32;
        for index in 0..self.heights.len() {
            let top = f64::from(self.heights[index]);
            if top <= lowest {
                continue;
            }
            let place = self.place(index % self.columns, index / self.columns);
            let at = |z: f64| Point3::new(place.x, place.y, z);
            // In the coordinates of each other surface, the line is a line too.
            let is_full = |z: f64| {
                others.iter().all(|other| {
                    let point = other.place * at(z);
                    let height = other.field.height_near(Point2::new(point.x, point.y));
                    height.is_some_and(|height| point.z <= height)
                })
            };
            let is_air = |from: f64, to: f64| {
                others.iter().zip(&highest).any(|(other, highest)| {
                    let [a, b] = [from, to].map(|z| other.place * at(z));
                    let middle = Point2::new(f64::midpoint(a.x, b.x), f64::midpoint(a.y, b.y));
                    a.z.min(b.z) > highest.around(other.field, middle)
                })
            };
            // A level face at the top itself belongs to the material.
            let height_of = |step_down: u32| (top - step * f64::from(step_down) - 1e-3).max(lowest);
            let mut empty = top;
            let mut full = None;
            let count = ((top - lowest) / step).ceil().max(1.0) as u32;
            let mut step_down = 0;
            while step_down <= count {
                if skips_air && step_down.is_multiple_of(many) {
                    let last = (step_down + many - 1).min(count);
                    if is_air(height_of(step_down), height_of(last)) {
                        empty = height_of(last);
                        step_down = last + 1;
                        continue;
                    }
                }
                let z = height_of(step_down);
                if is_full(z) {
                    full = Some(z);
                    break;
                }
                empty = z;
                step_down += 1;
            }
            self.heights[index] = match full {
                None => lowest as f32,
                Some(z) if empty >= top => (z + 1e-3).min(top) as f32,
                Some(mut full) => {
                    for _ in 0..HALVINGS {
                        let middle = f64::midpoint(full, empty);
                        if is_full(middle) {
                            full = middle;
                        } else {
                            empty = middle;
                        }
                    }
                    full as f32
                }
            };
        }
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

    /// Raises the surface to some triangles, where they are higher.
    pub fn cover_triangles(&mut self, triangles: impl IntoIterator<Item = [Point3; 3]>) {
        self.cover_with(triangles.into_iter(), Vec3::ZERO);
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

/// The highest points of a field in square blocks of lines, to find out quickly that something passes
/// above it. It stays right while material is removed, because that only lowers the field.
#[derive(Debug, Clone, PartialEq)]
pub struct Ceiling {
    first: Point2,
    step: f64,
    columns: usize,
    rows: usize,
    heights: Vec<f32>,
}

impl Ceiling {
    /// Lines along each side of a block.
    const BLOCK: usize = 16;

    /// The highest points of a field as it is now.
    pub fn new(field: &HeightField) -> Self {
        let columns = field.columns.div_ceil(Self::BLOCK);
        let rows = field.rows.div_ceil(Self::BLOCK);
        let mut heights = vec![f32::NEG_INFINITY; columns * rows];
        for (index, height) in field.heights.iter().enumerate() {
            let (column, row) = (index % field.columns, index / field.columns);
            let highest = &mut heights[row / Self::BLOCK * columns + column / Self::BLOCK];
            *highest = highest.max(*height);
        }
        Self {
            first: field.first,
            step: field.step,
            columns,
            rows,
            heights,
        }
    }

    /// Whether a cutter on a straight way is certainly nowhere more than `allowed` mm below the field:
    /// then [`HeightField::deepest`] finds nothing. It may be so also if this says no.
    pub fn is_clear(&self, cutter: Cutter, from: Point3, to: Point3, allowed: f64) -> bool {
        let lowest = from.z.min(to.z) + allowed;
        let blocks = |low: f64, high: f64, first: f64, count: usize| {
            // One line more at each side, for rounding.
            let index = |at: f64, more: f64| {
                (((at - first) / self.step + more) / Self::BLOCK as f64).floor()
            };
            let reach = cutter.radius();
            let start = index(low - reach, -1.0).max(0.0) as usize;
            let end = (index(high + reach, 1.0) + 1.0).clamp(0.0, count as f64) as usize;
            start..end
        };
        let columns = blocks(
            from.x.min(to.x),
            from.x.max(to.x),
            self.first.x,
            self.columns,
        );
        let mut rows = blocks(from.y.min(to.y), from.y.max(to.y), self.first.y, self.rows);
        rows.all(|row| {
            let mut columns = columns.clone();
            columns.all(|column| f64::from(self.heights[row * self.columns + column]) <= lowest)
        })
    }
}

/// The highest point of a field in square blocks of lines, each one with those around it.
struct Highest {
    columns: usize,
    rows: usize,
    heights: Vec<f32>,
}

impl Highest {
    /// Lines along each side of a block.
    const BLOCK: usize = 16;

    fn new(field: &HeightField) -> Self {
        let (columns, rows) = (
            field.columns.div_ceil(Self::BLOCK),
            field.rows.div_ceil(Self::BLOCK),
        );
        let mut heights = vec![f32::NEG_INFINITY; columns * rows];
        for (index, height) in field.heights.iter().enumerate() {
            let (column, row) = (index % field.columns, index / field.columns);
            let (column, row) = (column / Self::BLOCK, row / Self::BLOCK);
            for row in row.saturating_sub(1)..(row + 2).min(rows) {
                for column in column.saturating_sub(1)..(column + 2).min(columns) {
                    let highest = &mut heights[row * columns + column];
                    *highest = highest.max(*height);
                }
            }
        }
        Self {
            columns,
            rows,
            heights,
        }
    }

    /// The highest point within a block of a place, or nothing far outside of the field.
    fn around(&self, field: &HeightField, place: Point2) -> f64 {
        let block = |at: f64, first: f64, lines: usize, count: usize| {
            let index = ((at - first) / field.step).round();
            let is_near = index >= -(Self::BLOCK as f64) && index < (lines + Self::BLOCK) as f64;
            // A block outside sees at most the first or the last one.
            is_near.then(|| (index.max(0.0) as usize / Self::BLOCK).min(count - 1))
        };
        let column = block(place.x, field.first.x, field.columns, self.columns);
        let row = block(place.y, field.first.y, field.rows, self.rows);
        column.zip(row).map_or(f64::NEG_INFINITY, |(column, row)| {
            f64::from(self.heights[row * self.columns + column])
        })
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
    fn a_raised_surface_hides_nothing() {
        let mut block = block();
        let flat = Cutter::new(3.0, 0.0).unwrap();
        block.remove(
            flat,
            Point3::new(5.0, 5.0, -4.0),
            Point3::new(33.0, 21.0, -9.0),
        );
        let raised = block.raised(7);
        assert_eq!(raised.size(), [58, 43]);
        let reach = 0.5 * raised.step() * std::f64::consts::SQRT_2 + 1e-9;
        for row in 0..300 {
            for column in 0..400 {
                let place = block.place(column, row);
                let near = raised.place(column / 7, row / 7);
                assert!(near.distance(place) < reach);
                let highest = raised.heights()[row / 7 * 58 + column / 7];
                assert!(highest >= block.heights()[row * 400 + column]);
            }
        }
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

    /// A block that is cut from above and from the front keeps the common part of both.
    #[test]
    fn what_two_sides_leave_is_below_both_surfaces() {
        use crate::primitives::Rotation3;
        // 40 × 30 mm, and 20 mm high.
        let mut above = block();
        let wide = Cutter::new(5.0, 0.0).unwrap();
        let end = |x: f64, y: f64, z: f64| Point3::new(x, y, z);
        above.remove(wide, end(10.0, 0.0, -4.0), end(10.0, 30.0, -4.0));
        // The front, where Y is zero, comes up.
        let turn = Rotation3::from_axis_angle(Vec3::X, -std::f64::consts::FRAC_PI_2).unwrap();
        let turn = Affine3::rotation(turn);
        let front = turn * end(0.0, 0.0, -20.0);
        let back = turn * end(40.0, 30.0, 0.0);
        let corners = [front, back].map(|corner| Point2::new(corner.x, corner.y));
        let area = Bounds2::from_points(corners).unwrap();
        let mut side = HeightField::new(area, 0.1, front.z.max(back.z)).unwrap();
        let place = turn.inverse().unwrap();
        side.lower_to(
            &[SeenFrom {
                field: &above,
                place,
            }],
            -30.0,
        );
        let at = |x: f64, z: f64| {
            let point = turn * end(x, 0.0, z);
            side.height_near(Point2::new(point.x, point.y)).unwrap()
        };
        // The front is still there below the slot, and nothing is left where it went through.
        assert!((at(10.0, -10.0) - 0.0).abs() < 1e-3);
        assert!((at(30.0, -2.0) - 0.0).abs() < 1e-3);
        assert!((at(10.0, -2.0) + 30.0).abs() < 1e-3);
        assert_eq!(side.height_near(Point2::new(-1.0, 0.0)), None);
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
        /// What is said to be clear never touches the surface.
        #[test]
        fn a_clear_way_has_no_bite(
            ends in proptest::array::uniform4((-9.0..49.0, -9.0..39.0, -6.0..3.0_f64)),
            radius in 0.5..12.0_f64,
        ) {
            let mut block = block();
            let [a, b, from, to] = ends.map(|(x, y, z)| Point3::new(x, y, z));
            block.remove(Cutter::new(6.0, 2.0).unwrap(), a, b);
            let ceiling = Ceiling::new(&block);
            let cutter = Cutter::new(radius, radius / 2.0).unwrap();
            if ceiling.is_clear(cutter, from, to, 0.05) {
                prop_assert_eq!(block.deepest(cutter, from, to, 0.05), None);
            } else if from.z.min(to.z) > 0.0 {
                prop_assert!(false, "everything is below zero");
            }
        }

        /// Leaving out air at once changes nothing.
        #[test]
        fn air_can_be_skipped(
            axis in proptest::array::uniform3(-1.0..1.0_f64),
            angle in -3.0..3.0_f64,
            ways in proptest::collection::vec((0.0..40.0, 0.0..30.0, -25.0..0.0_f64), 2..8),
            step in 0.2..0.9_f64,
        ) {
            use crate::primitives::Rotation3;
            let corners = [Point2::ORIGIN, Point2::new(40.0, 30.0)];
            let area = Bounds2::from_points(corners).unwrap();
            let mut above = HeightField::new(area, 0.4, 0.0).unwrap();
            let cutter = Cutter::new(3.0, 1.0).unwrap();
            for pair in ways.windows(2) {
                let [from, to] = [pair[0], pair[1]].map(|(x, y, z)| Point3::new(x, y, z));
                above.remove(cutter, from, to);
            }
            let turn = Rotation3::from_axis_angle(Vec3::new(axis[0], axis[1], axis[2]), angle);
            prop_assume!(turn.is_some());
            let middle = Point3::new(20.0, 15.0, -15.0);
            let place = Affine3::rotation_about(middle, turn.unwrap());
            let area = Bounds2::from_point(Point2::new(20.0, 15.0)).expanded(30.0).unwrap();
            let mut quick = HeightField::new(area, step, 20.0).unwrap();
            let mut slow = quick.clone();
            let others = [SeenFrom { field: &above, place }];
            quick.lower(&others, -50.0, true);
            slow.lower(&others, -50.0, false);
            prop_assert_eq!(quick, slow);
        }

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

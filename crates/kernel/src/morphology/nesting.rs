//! Places for shapes on a sheet, by their outlines.

use crate::geometry::{Curve, Line, Solid};
use crate::primitives::{Bounds2, Point2, Point3, Vec2};

/// Half of the diagonal of a square with sides of one.
const HALF_DIAGONAL: f64 = std::f64::consts::FRAC_1_SQRT_2;

/// Most squares along a side of a shape or a sheet.
const MOST_SQUARES: f64 = 16_384.0;

/// What a solid covers when it is seen from above, as squares of a grid. Its holes stay free.
///
/// A square counts as covered if any point of it may be covered, so two shapes without common squares
/// never overlap.
///
/// # References
///
/// - J. A. Bennell, J. F. Oliveira (2008), *The geometry of nesting problems: A tutorial*,
///   [doi:10.1016/j.ejor.2006.11.038](https://doi.org/10.1016/j.ejor.2006.11.038)
#[derive(Debug, Clone, PartialEq)]
pub struct Footprint {
    squares: Squares,
    /// From the corner of the first square to the corner of the box around the solid, in mm.
    inset: Vec2,
    step: f64,
}

/// A sheet on which shapes are placed one after another.
#[derive(Debug, Clone, PartialEq)]
pub struct Sheet {
    squares: Squares,
    step: f64,
}

/// Rows of squares, 64 in each number, the first one in the lowest bit.
#[derive(Debug, Clone, PartialEq)]
struct Squares {
    columns: usize,
    rows: usize,
    /// Numbers in each row.
    words: usize,
    bits: Vec<u64>,
}

impl Squares {
    fn new(columns: usize, rows: usize) -> Self {
        let words = columns.div_ceil(64);
        Self {
            columns,
            rows,
            words,
            bits: vec![0; words * rows],
        }
    }

    fn row(&self, row: usize) -> &[u64] {
        &self.bits[row * self.words..][..self.words]
    }

    fn set(&mut self, column: usize, row: usize) {
        self.bits[row * self.words + column / 64] |= 1 << (column % 64);
    }

    fn count(&self) -> u32 {
        self.bits.iter().map(|word| word.count_ones()).sum()
    }

    /// The numbers of a row, moved some columns to the right, with their positions.
    fn moved(&self, row: usize, columns: usize) -> impl Iterator<Item = (usize, u64)> {
        let (skip, shift) = (columns / 64, columns % 64);
        let words = self.row(row).iter().enumerate();
        words
            .flat_map(move |(index, word)| {
                let high = if shift == 0 { 0 } else { word >> (64 - shift) };
                [(index + skip, word << shift), (index + skip + 1, high)]
            })
            .filter(|(_, word)| *word != 0)
    }

    /// Whether other squares, moved to a place, are free here. They must be inside.
    fn is_free(&self, other: &Self, column: usize, row: usize) -> bool {
        (0..other.rows).all(|index| {
            let own = self.row(row + index);
            let mut others = other.moved(index, column);
            others.all(|(word, bits)| own[word] & bits == 0)
        })
    }
}

impl Footprint {
    /// What a solid covers, and what is at most `margin` mm from it, on a grid of squares of `step` mm.
    /// `None` if the step is not positive or too small for the solid.
    ///
    /// Each triangle is projected on the plane. A square counts if its middle is no further from the
    /// triangle than the margin and half of the diagonal of the square, so none is missing, and
    /// some are covered whose nearest point is up to that much further away.
    ///
    /// # References
    ///
    /// - [Orthographic projection](https://en.wikipedia.org/wiki/Orthographic_projection)
    /// - [Rasterisation](https://en.wikipedia.org/wiki/Rasterisation)
    pub fn new(solid: &Solid, step: f64, margin: f64) -> Option<Self> {
        let bounds = solid.bounds();
        let flat = |point: Point3| Point2::new(point.x, point.y);
        let (min, max) = (flat(bounds.min()), flat(bounds.max()));
        // One more, for the diagonal of the squares at the edge.
        let border = (margin / step).ceil() + 1.0;
        let size = (max - min) / step;
        let [columns, rows] = [size.x, size.y].map(|size| size.ceil() + 2.0 * border);
        let is_possible = step > 0.0 && margin >= 0.0 && columns.max(rows) <= MOST_SQUARES;
        if !is_possible {
            return None;
        }
        let inset = Vec2::new(border, border) * step;
        let corner = min - inset;
        let mut squares = Squares::new(columns as usize, rows as usize);
        let reach = margin + HALF_DIAGONAL * step;
        for triangle in solid.mesh().corners() {
            let triangle = triangle.map(flat);
            let Some(around) = Bounds2::from_points(triangle).and_then(|b| b.expanded(reach))
            else {
                continue;
            };
            let range = |low: f64, high: f64, count: usize| {
                let first = (low / step - 0.5).ceil().max(0.0) as usize;
                let end = ((high / step - 0.5).floor() + 1.0).max(0.0) as usize;
                first..end.min(count)
            };
            let (low, high) = (around.min() - corner, around.max() - corner);
            for row in range(low.y, high.y, squares.rows) {
                for column in range(low.x, high.x, squares.columns) {
                    let middle = Vec2::new(column as f64 + 0.5, row as f64 + 0.5) * step;
                    if is_near(triangle, corner + middle, reach) {
                        squares.set(column, row);
                    }
                }
            }
        }
        Some(Self {
            squares,
            inset,
            step,
        })
    }

    /// The covered area with its margin, in mm². It is a little too large.
    pub fn area(&self) -> f64 {
        f64::from(self.squares.count()) * self.step * self.step
    }
}

/// Whether a point is inside a triangle or at most `reach` mm from it.
///
/// # References
///
/// - [Distance from a point to a line](https://en.wikipedia.org/wiki/Distance_from_a_point_to_a_line)
fn is_near(triangle: [Point2; 3], point: Point2, reach: f64) -> bool {
    let [a, b, c] = triangle;
    let sides = [(a, b), (b, c), (c, a)];
    let turns = sides.map(|(from, to)| (to - from).cross(point - from));
    let is_inside = turns.iter().all(|turn| *turn >= 0.0) || turns.iter().all(|turn| *turn <= 0.0);
    // A triangle that is seen from its side has no inside.
    let has_area = (b - a).cross(c - a) != 0.0;
    (is_inside && has_area)
        || sides.into_iter().any(|(from, to)| {
            from.distance(point) <= reach
                || (from != to
                    && Line::new(from, to)
                        .closest(point, 0.0)
                        .point
                        .distance(point)
                        <= reach)
        })
}

impl Sheet {
    /// An empty sheet of squares of `step` mm. `None` if it has none, or too many.
    pub fn new(width: f64, depth: f64, step: f64) -> Option<Self> {
        let [columns, rows] = [width, depth].map(|side| (side / step).floor());
        let is_possible =
            step > 0.0 && columns.min(rows) >= 1.0 && columns.max(rows) <= MOST_SQUARES;
        is_possible.then(|| Self {
            squares: Squares::new(columns as usize, rows as usize),
            step,
        })
    }

    /// The first free place for a shape: where the corner of the box around the solid goes, in mm from
    /// the corner of the sheet. The rows are searched from the front to the back, and each one from
    /// the left to the right, so it may also be inside a hole of another shape. Both must have
    /// squares of the same size.
    ///
    /// The shape is without margin at the edges of the sheet: only its own squares must be inside.
    ///
    /// # References
    ///
    /// - B. S. Baker, E. G. Coffman, R. L. Rivest (1980), *Orthogonal Packings in Two Dimensions*,
    ///   [doi:10.1137/0209064](https://doi.org/10.1137/0209064)
    pub fn find(&self, shape: &Footprint) -> Option<Vec2> {
        let (own, other) = (&self.squares, &shape.squares);
        let rows = own.rows.checked_sub(other.rows)?;
        let columns = own.columns.checked_sub(other.columns)?;
        let mut places = (0..=rows).flat_map(|row| (0..=columns).map(move |column| (column, row)));
        let (column, row) = places.find(|(column, row)| own.is_free(other, *column, *row))?;
        Some(Vec2::new(column as f64, row as f64) * self.step + shape.inset)
    }

    /// Covers the squares of a shape at a place from [`find`](Self::find), so that nothing else goes there.
    /// What would be outside of the sheet is left out.
    pub fn cover(&mut self, shape: &Footprint, place: Vec2) {
        let corner = (place - shape.inset) / self.step;
        let [column, row] = [corner.x, corner.y].map(|along| along.round() as i64);
        for index in 0..shape.squares.rows {
            let Ok(target) = usize::try_from(row + index as i64) else {
                continue;
            };
            if target >= self.squares.rows {
                break;
            }
            for from in 0..shape.squares.columns {
                let is_set = shape.squares.row(index)[from / 64] >> (from % 64) & 1 == 1;
                let to = usize::try_from(column + from as i64);
                if let Some(to) = to.ok().filter(|to| is_set && *to < self.squares.columns) {
                    self.squares.set(to, target);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::{FillRule, Path2, Region2, Tolerance};

    /// A plate of 1 mm with an outline through some points, and with a hole.
    fn plate(outer: &[(f64, f64)], hole: &[(f64, f64)]) -> Solid {
        let path = |points: &[(f64, f64)]| {
            let points: Vec<_> = points.iter().map(|&(x, y)| Point2::new(x, y)).collect();
            let next = points.iter().cycle().skip(1);
            let sides = points.iter().zip(next);
            let sides = sides.map(|(a, b)| Line::new(*a, *b).into());
            Path2::new(sides.collect(), 0.0).unwrap()
        };
        let mut loops = vec![path(outer)];
        if !hole.is_empty() {
            loops.push(path(hole));
        }
        let tolerance = Tolerance::default();
        let region = Region2::from_loops(&loops, FillRule::EvenOdd, &tolerance).unwrap();
        Solid::extrusion(&region.region, 1.0, &tolerance).unwrap()
    }

    fn square(side: f64) -> Vec<(f64, f64)> {
        vec![(0.0, 0.0), (side, 0.0), (side, side), (0.0, side)]
    }

    #[test]
    fn a_shape_covers_at_least_its_area() {
        let shape = plate(&square(20.0), &[]);
        for (step, margin) in [(0.5, 0.0), (0.7, 2.0), (1.0, 3.0)] {
            let area = Footprint::new(&shape, step, margin).unwrap().area();
            let side = 20.0 + 2.0 * margin;
            // Without the corners of the margin.
            let exact = side * side - (4.0 - std::f64::consts::PI) * margin * margin;
            assert!(area >= exact, "{area} {exact}");
            assert!(area <= (side + 3.0 * step) * (side + 3.0 * step), "{area}");
        }
        assert!(Footprint::new(&shape, 0.0, 1.0).is_none());
        assert!(Footprint::new(&shape, 1e-4, 1.0).is_none());
        assert!(Footprint::new(&shape, 1.0, f64::NAN).is_none());
    }

    #[test]
    fn a_small_part_goes_into_the_hole_of_a_large_one() {
        let hole = [(10.0, 10.0), (50.0, 10.0), (50.0, 50.0), (10.0, 50.0)];
        let (frame, small) = (plate(&square(60.0), &hole), plate(&square(20.0), &[]));
        let (step, gap) = (0.5, 3.0);
        let mut sheet = Sheet::new(64.0, 64.0, step).unwrap();
        let own = Footprint::new(&frame, step, 0.0).unwrap();
        let first = sheet.find(&own).unwrap();
        sheet.cover(&Footprint::new(&frame, step, gap).unwrap(), first);
        let own = Footprint::new(&small, step, 0.0).unwrap();
        let place = sheet.find(&own).unwrap() - first;
        for along in [place.x, place.y] {
            assert!((13.0..=15.0).contains(&along), "{place:?}");
        }
        // Then there is no room for a larger one.
        let large = Footprint::new(&plate(&square(35.0), &[]), step, 0.0).unwrap();
        assert_eq!(sheet.find(&large), None);
    }

    #[test]
    fn rows_longer_than_a_number_do_not_overlap() {
        let bar = plate(&[(0.0, 0.0), (90.0, 0.0), (90.0, 5.0), (0.0, 5.0)], &[]);
        let mut sheet = Sheet::new(200.0, 40.0, 0.5).unwrap();
        let (own, wide) = (
            Footprint::new(&bar, 0.5, 0.0).unwrap(),
            Footprint::new(&bar, 0.5, 2.0).unwrap(),
        );
        let mut places: Vec<Vec2> = Vec::new();
        while let Some(place) = sheet.find(&own) {
            sheet.cover(&wide, place);
            places.push(place);
        }
        // Two in each of five rows.
        assert_eq!(places.len(), 10);
        for (index, a) in places.iter().enumerate() {
            for b in &places[..index] {
                let apart = (*a - *b).abs();
                assert!(apart.x >= 92.0 || apart.y >= 7.0, "{a:?} {b:?}");
            }
        }
    }
}

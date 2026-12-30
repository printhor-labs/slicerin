//! What a printer has laid down, and whether its head touches it.

use super::height_field::Bite;
use crate::primitives::{Bounds2, Point2, Point3, Vec2};

/// The largest number of lines of a surface.
const MOST_LINES: f64 = 4e6;
/// Lines along each side of a block.
const BLOCK: usize = 8;

/// The shape of a nozzle and of what moves above it: a flat tip, a cone and a cylinder.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NozzleShape {
    /// Radius of the flat end around the hole, in mm.
    pub tip_radius: f64,
    /// How much the cone rises for each mm to the side.
    pub rise: f64,
    /// How far the head is above the tip, in mm.
    pub length: f64,
    /// Radius of the head, in mm.
    pub head_radius: f64,
}

/// Where a head touches what is printed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Touch {
    /// With the tip or the cone.
    Nozzle(Bite),
    /// With what is above the nozzle.
    Head(Bite),
}

/// A straight way, to find the lowest point of the head that passes a place.
struct Way {
    from: Point3,
    start: Point2,
    along: Vec2,
    length: f64,
    /// How much it rises for each mm to the side.
    slope: f64,
}

impl Way {
    fn new(from: Point3, to: Point3) -> Self {
        /// A shorter way is vertical: rounding would decide its slope.
        const SHORTEST: f64 = 1e-6;
        let start = Point2::new(from.x, from.y);
        let side = Point2::new(to.x, to.y) - start;
        let length = side.norm();
        if length <= SHORTEST {
            let from = if from.z <= to.z { from } else { to };
            let (along, length, slope) = (Vec2::new(1.0, 0.0), 0.0, 0.0);
            return Self {
                from,
                start,
                along,
                length,
                slope,
            };
        }
        Self {
            from,
            start,
            along: side / length,
            length,
            slope: (to.z - from.z) / length,
        }
    }

    /// How far along the way a place is, and its distance from the endless line.
    fn seen_from(&self, place: Point2) -> [f64; 2] {
        let offset = place - self.start;
        [offset.dot(self.along), self.along.cross(offset).abs()]
    }

    fn height(&self, foot: f64) -> f64 {
        self.from.z + self.slope * foot
    }

    fn distance(&self, [foot, across]: [f64; 2]) -> f64 {
        let beyond = foot - foot.clamp(0.0, self.length);
        (beyond * beyond + across * across).sqrt()
    }

    /// The lowest height of a level disc that covers the place on the way.
    fn disc(&self, [foot, across]: [f64; 2], radius: f64) -> Option<f64> {
        let reach = radius * radius - across * across;
        if reach < 0.0 {
            return None;
        }
        let reach = reach.sqrt();
        let (first, last) = ((foot - reach).max(0.0), (foot + reach).min(self.length));
        (first <= last).then(|| self.height(first).min(self.height(last)))
    }

    /// The lowest height of the nozzle at the place, without the limit of its length.
    ///
    /// The height of the cone is `z + g s + m (√(a² + (s − f)²) − r)`, a convex function of the way `s`. Its
    /// lowest point is at `s = f − g a / √(m² − g²)`.
    fn cone(&self, [foot, across]: [f64; 2], nozzle: &NozzleShape) -> f64 {
        let steeper = nozzle.rise * nozzle.rise - self.slope * self.slope;
        let lowest = if steeper > 0.0 {
            foot - self.slope * across / steeper.sqrt()
        } else {
            f64::INFINITY * -self.slope
        };
        let at = lowest.clamp(0.0, self.length);
        let distance = ((at - foot) * (at - foot) + across * across).sqrt();
        let cone = self.height(at) + nozzle.rise * (distance - nozzle.tip_radius);
        if distance >= nozzle.tip_radius {
            return cone;
        }
        // Then it is lowest at the side of the tip.
        self.disc([foot, across], nozzle.tip_radius).unwrap_or(cone)
    }
}

impl NozzleShape {
    /// Whether all sizes make sense.
    pub fn is_valid(&self) -> bool {
        let sizes = [self.tip_radius, self.rise, self.length, self.head_radius];
        sizes.iter().all(|size| size.is_finite() && *size > 0.0)
    }

    /// The radius of all that moves, in mm. The cone may be wider than the head.
    pub fn reach(&self) -> f64 {
        self.head_radius
            .max(self.tip_radius + self.length / self.rise)
    }
}

/// The surface of what a printer has laid down: its height on many vertical lines.
///
/// Each bead raises the lines that it covers. What a line has below its highest bead does not matter for a nozzle
/// that comes from above. For the head, the lowest height on its whole way is calculated at each line, and not only
/// at some positions. What is between two lines is not seen. The highest points of blocks of lines tell quickly that
/// the head passes above.
///
/// # References
///
/// - T. Van Hook (1986), *Real-time shaded NC milling display*,
///   [doi:10.1145/15886.15887](https://doi.org/10.1145/15886.15887)
#[derive(Debug, Clone)]
pub struct Printed {
    first: Point2,
    step: f64,
    columns: usize,
    rows: usize,
    heights: Vec<f32>,
    /// The highest line of each block, and the number of blocks in a row.
    blocks: Vec<f32>,
    wide: usize,
}

impl Printed {
    /// Nothing is printed yet. The lines are about `step` mm apart, more if there would be too many. `None` if the
    /// area is empty.
    pub fn new(area: Bounds2, step: f64) -> Option<Self> {
        let size = area.size();
        let step = step.max((size.x * size.y / MOST_LINES).sqrt());
        if !(step > 0.0 && step.is_finite() && size.x >= 0.0 && size.y >= 0.0) {
            return None;
        }
        let count = |size: f64| (size / step).ceil() as usize + 1;
        let (columns, rows) = (count(size.x), count(size.y));
        let wide = columns.div_ceil(BLOCK);
        Some(Self {
            first: area.min(),
            step,
            columns,
            rows,
            heights: vec![f32::NEG_INFINITY; columns * rows],
            blocks: vec![f32::NEG_INFINITY; wide * rows.div_ceil(BLOCK)],
            wide,
        })
    }

    /// The places of a grid that may be at most `reach` away from a way: the row, and the columns.
    fn near(
        way: &Way,
        reach: f64,
        (first, step): (Point2, f64),
        [columns, rows]: [usize; 2],
        mut visit: impl FnMut(usize, usize),
    ) {
        let end = way.start + way.along * way.length;
        let range = |low: f64, high: f64, first: f64, count: usize| {
            let index = |x: f64| ((x - first) / step).clamp(-1.0, count as f64);
            let start = index(low).ceil().max(0.0) as usize;
            start
                ..((index(high).floor() + 1.0).max(0.0) as usize)
                    .min(count)
                    .max(start)
        };
        let (low, high) = (way.start.y.min(end.y), way.start.y.max(end.y));
        for row in range(low - reach, high + reach, first.y, rows) {
            let y = first.y + row as f64 * step;
            let (mut left, mut right) = (way.start.x.min(end.x), way.start.x.max(end.x));
            if high > low {
                // Only the part of the way that is near this row matters.
                let at = |y: f64| {
                    let share = ((y - way.start.y) / (end.y - way.start.y)).clamp(0.0, 1.0);
                    way.start.x + (end.x - way.start.x) * share
                };
                let (one, other) = (at(y - reach), at(y + reach));
                (left, right) = (one.min(other), one.max(other));
            }
            for column in range(left - reach, right + reach, first.x, columns) {
                visit(column, row);
            }
        }
    }

    fn place(&self, column: usize, row: usize) -> Point2 {
        self.first + Vec2::new(column as f64, row as f64) * self.step
    }

    /// Adds a straight bead of some width, whose top is at the height of the way.
    pub fn add(&mut self, from: Point3, to: Point3, width: f64) {
        let way = Way::new(from, to);
        // A bead between two lines still has to be seen.
        let radius = (width / 2.0).max(self.step * 0.75);
        let size = [self.columns, self.rows];
        let grid = (self.first, self.step);
        Self::near(&way, radius, grid, size, |column, row| {
            let seen = way.seen_from(self.place(column, row));
            if way.distance(seen) > radius {
                return;
            }
            let top = way.height(seen[0].clamp(0.0, way.length)) as f32;
            let line = &mut self.heights[row * self.columns + column];
            if top > *line {
                *line = top;
                let block = &mut self.blocks[row / BLOCK * self.wide + column / BLOCK];
                *block = block.max(top);
            }
        });
    }

    /// Where the head goes deepest into what is printed on a straight way. The nozzle may do so by `rubbing` mm, because it
    /// is hot and pressed against the beads beside it, and the head by `allowed` mm.
    pub fn deepest(
        &self,
        nozzle: &NozzleShape,
        [from, to]: [Point3; 2],
        rubbing: f64,
        allowed: f64,
    ) -> Option<Touch> {
        let way = Way::new(from, to);
        let reach = nozzle.reach();
        let mut deepest: Option<(f64, Touch)> = None;
        let size = BLOCK as f64 * self.step;
        // From the middle of a block to its farthest line.
        let half = (BLOCK - 1) as f64 / 2.0 * self.step;
        let corner = half * std::f64::consts::SQRT_2;
        let first = self.first + Vec2::new(half, half);
        let blocks = [self.wide, self.blocks.len() / self.wide];
        let least = way.height(0.0).min(way.height(way.length));
        Self::near(
            &way,
            reach + corner,
            (first, size),
            blocks,
            |column, row| {
                let highest = f64::from(self.blocks[row * self.wide + column]);
                if highest <= least + allowed.min(rubbing) {
                    return;
                }
                let middle = first + Vec2::new(column as f64, row as f64) * size;
                let seen = way.seen_from(middle);
                if way.distance(seen) > reach + corner {
                    return;
                }
                // The cone is nowhere in the block lower than this.
                let cone = way.cone(seen, nozzle) - (nozzle.rise + way.slope.abs()) * corner;
                let head = way
                    .disc(seen, reach + corner)
                    .map(|height| height + nozzle.length);
                let is_clear =
                    highest <= cone + rubbing && head.is_none_or(|head| highest <= head + allowed);
                if is_clear {
                    return;
                }
                for row in row * BLOCK..((row + 1) * BLOCK).min(self.rows) {
                    for column in column * BLOCK..((column + 1) * BLOCK).min(self.columns) {
                        let height = f64::from(self.heights[row * self.columns + column]);
                        if height <= least + allowed.min(rubbing) {
                            continue;
                        }
                        let place = self.place(column, row);
                        let seen = way.seen_from(place);
                        if way.distance(seen) > reach {
                            continue;
                        }
                        let bite = |bottom: f64| Bite {
                            place: Point3::new(place.x, place.y, height),
                            depth: height - bottom,
                        };
                        let cone = bite(way.cone(seen, nozzle));
                        let head = way
                            .disc(seen, reach)
                            .map(|bottom| bite(bottom + nozzle.length));
                        let touches = [
                            Some((cone.depth - rubbing, Touch::Nozzle(cone))),
                            head.map(|head| (head.depth - allowed, Touch::Head(head))),
                        ];
                        for touch in touches.into_iter().flatten() {
                            if touch.0 > deepest.as_ref().map_or(0.0, |known| known.0) {
                                deepest = Some(touch);
                            }
                        }
                    }
                }
            },
        );
        deepest.map(|(_, touch)| touch)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const NOZZLE: NozzleShape = NozzleShape {
        tip_radius: 0.5,
        rise: 1.0,
        length: 5.0,
        head_radius: 12.0,
    };

    fn at(x: f64, y: f64, z: f64) -> Point3 {
        Point3::new(x, y, z)
    }

    fn printed(beads: &[[Point3; 2]]) -> Printed {
        let area = Bounds2::from_points([Point2::ORIGIN, Point2::new(40.0, 40.0)]).unwrap();
        let mut printed = Printed::new(area, 0.25).unwrap();
        for [from, to] in beads {
            printed.add(*from, *to, 0.5);
        }
        printed
    }

    #[test]
    fn a_cone_touches_a_high_bead_beside_it() {
        let wall = printed(&[[at(20.0, 0.0, 3.0), at(20.0, 40.0, 3.0)]]);
        let pass = |x: f64| wall.deepest(&NOZZLE, [at(x, 10.0, 1.0), at(x, 30.0, 1.0)], 0.1, 0.05);
        // The cone is 2 mm higher after 2.5 mm, and the bead begins 0.25 mm before its middle.
        assert_eq!(pass(20.0 - 2.8), None);
        let Some(Touch::Nozzle(bite)) = pass(20.0 - 2.0) else {
            panic!()
        };
        assert!((bite.depth - 0.75).abs() < 1e-6, "{bite:?}");
    }

    #[test]
    fn a_wide_head_touches_what_the_nozzle_does_not() {
        let tower = printed(&[[at(20.0, 20.0, 7.0), at(20.0, 20.5, 7.0)]]);
        let pass = |y: f64| tower.deepest(&NOZZLE, [at(0.0, y, 1.0), at(40.0, y, 1.0)], 0.1, 0.05);
        assert_eq!(pass(7.0), None);
        let Some(Touch::Head(bite)) = pass(10.0) else {
            panic!()
        };
        assert!((bite.depth - 1.0).abs() < 1e-6, "{bite:?}");
    }

    proptest! {
        /// The closed form for a whole way agrees with many positions on it.
        #[test]
        fn a_way_is_like_many_positions(
            ends in prop::array::uniform4(5.0..35.0_f64),
            heights in prop::array::uniform2(1.0..4.0_f64),
            tower in (5.0..35.0_f64, 5.0..35.0_f64, 1.0..12.0_f64),
        ) {
            let (x, y, z) = tower;
            let tower = printed(&[[at(x, y, z), at(x, y, z)]]);
            let (from, to) = (at(ends[0], ends[1], heights[0]), at(ends[2], ends[3], heights[1]));
            let depth = |touch: Option<Touch>| touch.map_or(0.0, |touch| match touch {
                Touch::Nozzle(bite) | Touch::Head(bite) => bite.depth,
            });
            let whole = depth(tower.deepest(&NOZZLE, [from, to], 0.0, 0.0));
            let count = 2000;
            let mut sampled = 0.0_f64;
            for index in 0..=count {
                let point = from + (to - from) * (f64::from(index) / f64::from(count));
                sampled = sampled.max(depth(tower.deepest(&NOZZLE, [point, point], 0.0, 0.0)));
            }
            prop_assert!(whole >= sampled - 1e-6, "{} < {}", whole, sampled);
            // The side of the head is vertical, so that samples may miss it by a step.
            let step = from.distance(to) / f64::from(count);
            prop_assert!(whole <= sampled + 20.0 * step + 1e-6 || sampled == 0.0, "{} > {}", whole, sampled);
        }
    }
}

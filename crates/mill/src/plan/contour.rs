//! Lines on which a ball touches the parts while its centre stays in a plane.

use std::collections::BTreeMap;

use slicerin_kernel::{NearSurface, Point3, Solid, Vec3};

/// How exactly the ball touches the surface, in mm.
const TOUCH: f64 = 1e-3;

/// How far the straight line between two points may be from the wanted one, in mm.
const FLATNESS: f64 = 4e-3;

/// How often a side of a line is divided at most.
const DEEPEST: u32 = 8;

/// The smallest number of samples along the radius of the ball.
const SAMPLES: f64 = 4.0;

/// The side of the largest squares that are left out at once, in samples.
const SQUARE: usize = 16;

/// The surface of the parts and of what holds them.
pub struct Surroundings {
    parts: Vec<Near>,
    holding: Vec<Near>,
}

struct Near {
    surface: NearSurface,
    normals: Vec<Vec3>,
}

/// What is closest to a place.
#[derive(Clone, Copy)]
struct Closest {
    foot: Point3,
    distance: f64,
    normal: Vec3,
    is_part: bool,
}

/// The directions along which a level is measured: two in its plane, and the one of its height. They are
/// right-handed.
#[derive(Clone, Copy)]
pub struct Levels {
    pub u: Vec3,
    pub v: Vec3,
    pub up: Vec3,
    /// The smallest and the largest coordinates along `u` and `v` that matter.
    pub min: [f64; 2],
    pub max: [f64; 2],
}

/// Where the ball touches.
#[derive(Debug, Clone, Copy)]
pub struct Touch {
    /// The centre of the ball.
    pub center: Point3,
    /// The place on the surface.
    pub foot: Point3,
    /// Whether that is on a part, and not on what holds it.
    pub is_part: bool,
}

/// A closed line. Its last point is not the first one again. The free side is at its left, seen from above.
#[derive(Debug, Clone)]
pub struct Loop {
    pub touches: Vec<Touch>,
}

impl Near {
    fn new(solid: &Solid) -> Self {
        let normal = |[a, b, c]: [Point3; 3]| (b - a).cross(c - a).normalized();
        let normals = solid.mesh().corners();
        Self {
            surface: NearSurface::new(solid),
            normals: normals.map(|at| normal(at).unwrap_or(Vec3::ZERO)).collect(),
        }
    }
}

impl Surroundings {
    pub fn new(parts: &[Solid], holding: &[Solid]) -> Self {
        let near = |solids: &[Solid]| solids.iter().map(Near::new).collect();
        Self {
            parts: near(parts),
            holding: near(holding),
        }
    }

    fn closest(&self, place: Point3, limit: f64) -> Option<Closest> {
        let mut best: Option<Closest> = None;
        let parts = self.parts.iter().map(|near| (near, true));
        for (near, is_part) in parts.chain(self.holding.iter().map(|near| (near, false))) {
            let limit = best.map_or(limit, |best| best.distance);
            if let Some(found) = near.surface.closest(place, limit) {
                best = Some(Closest {
                    foot: found.point,
                    distance: found.distance,
                    normal: near.normals[found.triangle],
                    is_part,
                });
            }
        }
        best
    }

    /// The lines on which a ball of some radius touches the surface while its centre is at a height: where the
    /// distance to the surface is the radius. They go around overhangs too.
    ///
    /// The distance changes by at most the way between two places, so large squares are left out after one look.
    /// Something that is narrower than a quarter of the radius may be missed.
    ///
    /// # References
    ///
    /// - W. E. Lorensen and H. E. Cline (1987), *Marching cubes: A high resolution 3D surface construction
    ///   algorithm*, [doi:10.1145/37401.37422](https://doi.org/10.1145/37401.37422)
    /// - [Marching squares](https://en.wikipedia.org/wiki/Marching_squares)
    /// - [Regula falsi](https://en.wikipedia.org/wiki/Regula_falsi)
    pub fn loops(&self, levels: &Levels, height: f64, radius: f64) -> Vec<Loop> {
        let step = radius / SAMPLES;
        let around = radius + 2.0 * step;
        let size = [0, 1].map(|axis| {
            let size = levels.max[axis] - levels.min[axis] + 2.0 * around;
            let cells = (size / step).ceil().max(1.0) as usize;
            cells.next_multiple_of(SQUARE)
        });
        let grid = Grid {
            levels: *levels,
            height,
            step,
            radius,
            around,
            size,
        };
        let mut values = vec![radius as f32; (size[0] + 1) * (size[1] + 1)];
        for row in (0..size[1]).step_by(SQUARE) {
            for column in (0..size[0]).step_by(SQUARE) {
                self.sample(&grid, [column, row], SQUARE, &mut values);
            }
        }
        let next = grid.crossings(&values, |at| self.above(at, radius));
        let mut points: BTreeMap<usize, Point3> = BTreeMap::new();
        for edge in next.keys() {
            points.insert(*edge, self.crossing(&grid, &values, *edge));
        }
        let mut is_done: BTreeMap<usize, bool> = BTreeMap::new();
        let mut loops = Vec::new();
        for start in next.keys() {
            let mut line = Vec::new();
            let mut edge = *start;
            while is_done.insert(edge, true).is_none() {
                line.extend(points.get(&edge));
                let Some(following) = next.get(&edge) else {
                    break;
                };
                edge = *following;
            }
            if edge == *start && line.len() > 2 {
                loops.extend(self.refined(&line, radius));
            }
        }
        loops
    }

    /// How far the surface of the ball is from the surroundings. Far away it is only the radius.
    fn above(&self, place: Point3, radius: f64) -> f64 {
        let found = self.closest(place, 2.0 * radius);
        found.map_or(radius, |found| found.distance - radius)
    }

    fn sample(&self, grid: &Grid, [column, row]: [usize; 2], side: usize, values: &mut [f32]) {
        let columns = grid.size[0] + 1;
        if side == 1 {
            // The last line of samples is outside of the squares, and far from everything.
            values[column + columns * row] =
                self.above(grid.place([column, row]), grid.radius) as f32;
            return;
        }
        let [low, high] = [
            grid.place([column, row]),
            grid.place([column + side, row + side]),
        ];
        let middle = low.lerp(high, 0.5);
        let reach = low.distance(high) / 2.0;
        let found = self.closest(middle, grid.radius + reach);
        let same = match found {
            None => return,
            Some(found) if found.distance + reach < grid.radius => found.distance - grid.radius,
            Some(_) => {
                let half = side / 2;
                for (x, y) in [(0, 0), (half, 0), (0, half), (half, half)] {
                    self.sample(grid, [column + x, row + y], half, values);
                }
                return;
            }
        };
        for row in row..row + side {
            for column in column..column + side {
                values[column + columns * row] = same as f32;
            }
        }
    }

    fn crossing(&self, grid: &Grid, values: &[f32], edge: usize) -> Point3 {
        let [from, to] = grid.ends(edge);
        let value = |at: [usize; 2]| f64::from(values[at[0] + (grid.size[0] + 1) * at[1]]);
        let mut ends = [(grid.place(from), value(from)), (grid.place(to), value(to))];
        for _ in 0..4 {
            let [(a, before), (b, after)] = ends;
            let share = (before / (before - after)).clamp(0.02, 0.98);
            let place = a.lerp(b, share);
            let between = self.above(place, grid.radius);
            if between.abs() < TOUCH {
                return place;
            }
            let side = usize::from((between > 0.0) == (after > 0.0));
            ends[side] = (place, between);
        }
        let [(a, before), (b, after)] = ends;
        a.lerp(b, before / (before - after))
    }

    /// Moves the centre of the ball until it touches. `None` if there is nothing, or if it does not fit.
    fn touching(&self, mut center: Point3, radius: f64) -> Option<(Touch, bool)> {
        let mut found = self.closest(center, 3.0 * radius)?;
        // In a corner it goes from one wall to the other, and comes nearer each time.
        for _ in 0..12 {
            if (found.distance - radius).abs() < TOUCH {
                break;
            }
            let way = (center - found.foot).normalized()?;
            center = found.foot + way * radius;
            found = self.closest(center, 3.0 * radius)?;
        }
        let touch = Touch {
            center,
            foot: found.foot,
            is_part: found.is_part && found.distance > radius - 5.0 * TOUCH,
        };
        Some((touch, (center - found.foot).dot(found.normal) > 0.0))
    }

    /// The line with as many points as it needs. `None` if it is inside of a solid.
    fn refined(&self, line: &[Point3], radius: f64) -> Option<Loop> {
        let touching = line.iter().filter_map(|at| self.touching(*at, radius));
        let touching: Vec<_> = touching.collect();
        // Next to an edge the side of a single triangle may be misleading.
        let outside = touching.iter().filter(|(_, is_outside)| *is_outside);
        if 2 * outside.count() <= touching.len() {
            return None;
        }
        let corners: Vec<Touch> = touching.into_iter().map(|(touch, _)| touch).collect();
        let mut touches: Vec<Touch> = Vec::new();
        for (index, from) in corners.iter().enumerate() {
            touches.push(*from);
            let to = corners[(index + 1) % corners.len()];
            self.divide(*from, to, radius, DEEPEST, &mut touches);
        }
        // Points on top of each other have no direction.
        let mut apart: Vec<Touch> = Vec::new();
        for touch in touches {
            let is_apart = |last: &Touch| last.center.distance(touch.center) > 5.0 * TOUCH;
            if apart.last().is_none_or(is_apart) {
                apart.push(touch);
            }
        }
        (apart.len() > 2).then_some(Loop { touches: apart })
    }

    fn divide(&self, from: Touch, to: Touch, radius: f64, depth: u32, touches: &mut Vec<Touch>) {
        let middle = from.center.lerp(to.center, 0.5);
        if depth == 0 || from.center.distance(to.center) < 10.0 * TOUCH {
            return;
        }
        let Some((touch, _)) = self.touching(middle, radius) else {
            return;
        };
        if touch.center.distance(middle) > FLATNESS {
            self.divide(from, touch, radius, depth - 1, touches);
            touches.push(touch);
            self.divide(touch, to, radius, depth - 1, touches);
        }
    }
}

struct Grid {
    levels: Levels,
    height: f64,
    step: f64,
    radius: f64,
    /// How far it goes beyond the levels.
    around: f64,
    /// The number of cells.
    size: [usize; 2],
}

impl Grid {
    fn place(&self, sample: [usize; 2]) -> Point3 {
        let [u, v] = [0, 1]
            .map(|axis| self.levels.min[axis] - self.around + sample[axis] as f64 * self.step);
        Point3::ORIGIN + self.levels.u * u + self.levels.v * v + self.levels.up * self.height
    }

    /// An edge begins at a sample, and goes on along `u` if its number is even, or else along `v`.
    fn ends(&self, edge: usize) -> [[usize; 2]; 2] {
        let columns = self.size[0] + 1;
        let (sample, is_along_v) = (edge / 2, edge % 2);
        let from = [sample % columns, sample / columns];
        [from, [from[0] + 1 - is_along_v, from[1] + is_along_v]]
    }

    /// For each edge where a line enters a cell, the one where it leaves it. The positive side is at the left.
    fn crossings(&self, values: &[f32], middle: impl Fn(Point3) -> f64) -> BTreeMap<usize, usize> {
        let columns = self.size[0] + 1;
        let mut next = BTreeMap::new();
        for row in 0..self.size[1] {
            for column in 0..self.size[0] {
                let first = column + columns * row;
                let corners = [first, first + 1, first + 1 + columns, first + columns];
                let is_free = corners.map(|corner| values[corner] > 0.0);
                if is_free == [is_free[0]; 4] {
                    continue;
                }
                let edges = [
                    2 * first,
                    2 * (first + 1) + 1,
                    2 * (first + columns),
                    2 * first + 1,
                ];
                let leaves = |side: usize| is_free[side] && !is_free[(side + 1) % 4];
                let enters = |side: usize| !is_free[side] && is_free[(side + 1) % 4];
                let is_saddle = is_free[0] == is_free[2] && is_free[1] == is_free[3];
                // On a saddle, the middle decides which corners are connected.
                let is_middle_free = is_saddle && {
                    let [low, high] = [[column, row], [column + 1, row + 1]];
                    middle(self.place(low).lerp(self.place(high), 0.5)) > 0.0
                };
                for from in (0..4).filter(|side| leaves(*side)) {
                    let to = if is_saddle {
                        Some((from + if is_middle_free { 1 } else { 3 }) % 4)
                    } else {
                        (0..4).find(|side| enters(*side))
                    };
                    if let Some(to) = to {
                        next.insert(edges[from], edges[to]);
                    }
                }
            }
        }
        next
    }
}

#[cfg(test)]
mod tests {
    use slicerin_kernel::{Affine3, Tolerance};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const LEVELS: Levels = Levels {
        u: Vec3::X,
        v: Vec3::Y,
        up: Vec3::Z,
        min: [-20.0; 2],
        max: [20.0; 2],
    };

    fn block(size: [f64; 3], at: [f64; 3]) -> Solid {
        let tolerance = Tolerance::default();
        let shift = Affine3::translation(Vec3::new(at[0], at[1], at[2]));
        let solid = Solid::cuboid(size, &tolerance).unwrap();
        solid.transformed(shift, &tolerance).unwrap()
    }

    fn area(line: &Loop) -> f64 {
        let at = |index: usize| line.touches[index % line.touches.len()].center;
        let cross = |index| at(index).x * at(index + 1).y - at(index + 1).x * at(index).y;
        (0..line.touches.len()).map(cross).sum::<f64>() / 2.0
    }

    #[test]
    fn a_ball_goes_around_a_block() {
        let table = block([60.0, 60.0, 5.0], [0.0, 0.0, -5.0]);
        let around = Surroundings::new(&[block([20.0, 10.0, 15.0], [0.0; 3])], &[table]);
        let loops = around.loops(&LEVELS, 8.0, 3.0);
        assert_eq!(loops.len(), 1);
        // The free side is at the left, so it goes around clockwise. The corners are round.
        let expected = 200.0 + 60.0 * 3.0 + std::f64::consts::PI * 9.0;
        assert!(
            (area(&loops[0]) + expected).abs() < 0.2,
            "{}",
            area(&loops[0])
        );
        for touch in &loops[0].touches {
            assert!((touch.center.distance(touch.foot) - 3.0).abs() < 0.01);
            assert!(touch.is_part && (touch.center.z - 8.0).abs() < 1e-6);
        }
        // Above the upper edge the ball comes closer.
        let higher = around.loops(&LEVELS, 17.0, 3.0);
        let out = 5.0_f64.sqrt();
        let expected = 200.0 + 60.0 * out + std::f64::consts::PI * 5.0;
        assert!((area(&higher[0]) + expected).abs() < 0.4);
        // Where it touches the table it does not touch the part.
        let lower = around.loops(&LEVELS, 2.0, 3.0);
        assert!(
            lower
                .iter()
                .flat_map(|line| &line.touches)
                .all(|touch| !touch.is_part)
        );
    }

    #[test]
    fn a_pocket_has_its_own_line() {
        let tolerance = Tolerance::default();
        let outer = block([30.0, 30.0, 15.0], [0.0; 3]);
        let part = outer.difference(&block([16.0, 12.0, 20.0], [0.0, 0.0, 5.0]), &tolerance);
        let around = Surroundings::new(&[part.unwrap()], &[]);
        let mut areas: Vec<f64> = around.loops(&LEVELS, 10.0, 3.0).iter().map(area).collect();
        areas.sort_by(f64::total_cmp);
        assert_eq!(areas.len(), 2, "{areas:?}");
        // 10 × 6 mm are left for the centre of the ball.
        assert!((areas[1] - 60.0).abs() < 0.2, "{areas:?}");
        assert!(areas[0] < -900.0);
    }
}

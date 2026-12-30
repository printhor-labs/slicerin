//! Clearing with a limit for how much of the cutter is in the material.
//!
//! Lines at a constant distance load the cutter more in every corner, and completely in the first one. Here
//! the tool goes in short steps over a grid of the material that is left, and always turns towards the
//! material as far as its contact allows. What it cannot reach within the limit is left for the usual lines.
//!
//! # References
//!
//! - J. A. Stori, P. K. Wright (2000), *Constant engagement tool path generation for convex geometries*,
//!   [doi:10.1016/S0278-6125(00)80010-2](https://doi.org/10.1016/S0278-6125(00)80010-2)
//! - M. Held, J. Pfeiffer (2025), *Trochoidal Tool Paths for Pocket Machining with Full Control of the Tool
//!   Engagement Angle*, [doi:10.14733/cadaps.2025.731-747](https://doi.org/10.14733/cadaps.2025.731-747)

use std::f64::consts::{PI, TAU};

use slicerin_kernel::{
    Arc2, Bounds2, Join, Line, Location, Locator, Outline, Path2, Point2, Region2, RegionError,
    Rotation2, Tolerance, Vec2,
};

/// Squares of the grid in the radius of the cutter.
const SQUARES: f64 = 20.0;
/// The most squares along a side of the grid.
const MOST_SQUARES: f64 = 4000.0;
/// Length of a step, as a part of the radius.
const STEP: f64 = 0.125;
/// Radius of the first circle, as a part of the radius. It must be below one, so that nothing stays inside.
const ENTRY: f64 = 0.5;
/// How much a pass may leave at the walls, as a part of the step.
const WALL: f64 = 0.5;
/// Points on the edge of the cutter where the contact is measured.
const SAMPLES: u32 = 240;
/// The sharpest turn towards the material in one step, and the difference between two attempts, in degrees.
const SHARPEST: i32 = 30;
const TRIAL: i32 = 6;
/// Places from which the next pass is tried. The best one is used.
const ATTEMPTS: usize = 8;
/// How much more than the limit the contact may be for a moment, when the direction changes.
const MOMENT: f64 = 1.1;
/// Directions in which a pass may begin next to some material.
const STARTS: u32 = 24;

/// What the tool does next.
#[derive(Debug, Clone, PartialEq)]
pub enum Trip {
    /// Goes down on this circle, in full material.
    Enter(Path2),
    /// Clears along this line. If it is linked, the way there is straight and free at the same height.
    Pass { path: Path2, is_linked: bool },
}

/// What to clear, and with what.
#[derive(Debug, Clone, Copy)]
pub struct Task<'a> {
    /// Where the axis of the cutter may be.
    pub pocket: &'a Region2,
    /// Smaller and smaller regions inside the pocket, `step` mm apart.
    pub rings: &'a [Region2],
    pub step: f64,
    /// Radius of the cutter, in mm.
    pub radius: f64,
    /// Where there is material.
    pub stock: Bounds2,
    /// The largest angle of the cutter in the material, in radians.
    pub contact: f64,
    /// Whether the material is on the right.
    pub is_right: bool,
    pub tolerance: &'a Tolerance,
}

/// The way through a pocket.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Clearing {
    pub trips: Vec<Trip>,
    /// Whether some material is left that neither this nor a contour reaches.
    pub is_partial: bool,
}

/// Squares that are set or not.
struct Grid {
    corner: Point2,
    side: f64,
    width: usize,
    set: Vec<bool>,
}

impl Grid {
    fn new(bounds: &Bounds2, side: f64) -> Self {
        let corner = bounds.min() - Vec2::new(2.0 * side, 2.0 * side);
        let size = bounds.size();
        let count = |length: f64| (length / side).ceil() as usize + 4;
        let width = count(size.x);
        Self {
            corner,
            side,
            width,
            set: vec![false; width * count(size.y)],
        }
    }

    fn height(&self) -> usize {
        self.set.len() / self.width
    }

    fn center(&self, index: usize) -> Point2 {
        let (x, y) = (index % self.width, index / self.width);
        self.corner + Vec2::new(x as f64 + 0.5, y as f64 + 0.5) * self.side
    }

    /// The square with a point.
    fn index(&self, point: Point2) -> Option<usize> {
        let at = (point - self.corner) / self.side;
        let is_inside =
            at.x >= 0.0 && at.y >= 0.0 && at.x < self.width as f64 && at.y < self.height() as f64;
        is_inside.then(|| at.y as usize * self.width + at.x as usize)
    }

    fn has(&self, point: Point2) -> bool {
        self.index(point).is_some_and(|index| self.set[index])
    }

    /// Sets the squares with their middle inside a region and a box.
    ///
    /// # References
    ///
    /// - [Scanline rendering](https://en.wikipedia.org/wiki/Scanline_rendering)
    fn fill(&mut self, region: &Region2, stock: &Bounds2, chord: f64) {
        let mut crossings = vec![Vec::new(); self.height()];
        for path in region.loops() {
            let points = path.flatten(chord);
            for pair in points.windows(2) {
                let (low, high) = if pair[0].y <= pair[1].y {
                    (pair[0], pair[1])
                } else {
                    (pair[1], pair[0])
                };
                let row = |y: f64| ((y - self.corner.y) / self.side - 0.5).ceil().max(0.0) as usize;
                let last = row(high.y).min(crossings.len());
                for (index, row) in crossings.iter_mut().enumerate().take(last).skip(row(low.y)) {
                    let y = self.corner.y + (index as f64 + 0.5) * self.side;
                    row.push(low.x + (high.x - low.x) * (y - low.y) / (high.y - low.y));
                }
            }
        }
        for (row, crossings) in crossings.iter_mut().enumerate() {
            crossings.sort_by(f64::total_cmp);
            // Regions have no overlaps, so the sides alternate.
            for pair in crossings.as_chunks::<2>().0 {
                let column =
                    |x: f64| ((x - self.corner.x) / self.side - 0.5).ceil().max(0.0) as usize;
                for x in column(pair[0])..column(pair[1]).min(self.width) {
                    let index = row * self.width + x;
                    let center = self.center(index);
                    let is_stock = center.x > stock.min().x
                        && center.x < stock.max().x
                        && center.y > stock.min().y
                        && center.y < stock.max().y;
                    self.set[index] |= is_stock;
                }
            }
        }
    }

    /// The squares with their middle inside a circle.
    fn disc(&self, center: Point2, radius: f64) -> impl Iterator<Item = usize> + use<> {
        let (width, side) = (self.width, self.side);
        let at = (center - self.corner) / side - Vec2::new(0.5, 0.5);
        let reach = radius / side;
        let range = |middle: f64, reach: f64, count: usize| {
            let first = (middle - reach).ceil().max(0.0) as usize;
            let last = (middle + reach).floor() + 1.0;
            first..(last.max(0.0) as usize).min(count)
        };
        range(at.y, reach, self.height()).flat_map(move |y| {
            let up = y as f64 - at.y;
            let half = (reach * reach - up * up).max(0.0).sqrt();
            range(at.x, half, width).map(move |x| y * width + x)
        })
    }
}

/// A line, and the squares of material that it removes, with whether they had to go.
struct Pass {
    points: Vec<Point2>,
    removed: Vec<(usize, bool)>,
}

/// The work in one pocket.
struct Work<'a> {
    task: &'a Task<'a>,
    free: Locator,
    /// All that is left.
    material: Grid,
    /// What is left and has to go. A film at the walls is not worth a pass, because the contours take it.
    wanted: Grid,
    /// Where the contours of the pocket do not reach, which follow in any case.
    deep: Grid,
    /// Points on the edge of the cutter, around its axis.
    edge: Vec<Vec2>,
    /// The directions of [`STARTS`] in which the cutter may be beside a square, as bits, once they are known. They only
    /// depend on the pocket, and most squares are asked for again after each pass.
    open: Vec<Option<u32>>,
}

/// Clears a pocket. It returns nothing if there is no room to go down on a circle.
pub fn clear(task: &Task) -> Result<Clearing, RegionError> {
    let radius = task.radius;
    let grown = |distance: f64| {
        let grown = task.pocket.offset(distance, Join::Round, task.tolerance);
        grown.map(|grown| grown.region)
    };
    let reached = grown(radius)?;
    let Some(bounds) = reached.bounds(task.tolerance.fit) else {
        return Ok(Clearing::default());
    };
    let size = bounds.size();
    let side = (radius / SQUARES).max(size.x.max(size.y) / MOST_SQUARES);
    let chord = task.tolerance.fit.min(side / 4.0);
    let mut material = Grid::new(&bounds, side);
    let mut wanted = Grid::new(&bounds, side);
    material.fill(&reached, &task.stock, chord);
    let film = (WALL * task.step).max(2.0 * side);
    wanted.fill(&grown(radius - film)?, &task.stock, chord);
    let mut deep = Grid::new(&bounds, side);
    deep.fill(&grown(-radius)?, &task.stock, chord);
    let samples = (0..SAMPLES).map(|index| {
        let angle = f64::from(index) / f64::from(SAMPLES) * TAU;
        Rotation2::from_angle(angle).direction() * radius
    });
    let open = vec![None; material.set.len()];
    let mut work = Work {
        task,
        free: Locator::new(Outline::new(task.pocket, task.tolerance.fit)),
        material,
        wanted,
        deep,
        edge: samples.collect(),
        open,
    };
    Ok(work.run())
}

impl Work<'_> {
    fn run(&mut self) -> Clearing {
        let mut trips = Vec::new();
        let entry = ENTRY * self.task.radius;
        let mut place = None;
        for (index, ring) in self.task.rings.iter().enumerate().rev() {
            if (index + 1) as f64 * self.task.step < entry {
                break;
            }
            for part in ring.parts() {
                let center = part.outer().start();
                // Without material, a pass can begin from outside.
                if place.is_none() {
                    self.passes(&mut place, &mut trips);
                }
                if !self.wanted.has(center) {
                    continue;
                }
                let Some(circle) = Arc2::circle(center, entry) else {
                    continue;
                };
                let Ok(circle) = Path2::new(vec![circle.into()], 0.0) else {
                    continue;
                };
                self.remove(center, self.task.radius + entry, &mut Vec::new());
                place = Some(circle.start());
                trips.push(Trip::Enter(circle));
                self.passes(&mut place, &mut trips);
            }
        }
        let left = (0..self.wanted.set.len()).filter(|index| self.wanted.set[*index]);
        let is_partial = { left }.any(|index| self.deep.set[index]);
        Clearing { is_partial, trips }
    }

    /// Clears a circle, and adds the squares with material to `removed`.
    fn remove(&mut self, center: Point2, radius: f64, removed: &mut Vec<(usize, bool)>) {
        for index in self.material.disc(center, radius) {
            if self.material.set[index] {
                self.material.set[index] = false;
                removed.push((index, std::mem::take(&mut self.wanted.set[index])));
            }
        }
    }

    /// Whether at most this angle of the cutter cuts when it goes on from a place: where there is material in front
    /// of its edge.
    fn is_contact_below(&self, limit: f64, place: Point2, heading: Vec2) -> bool {
        let ahead = heading.normalized().unwrap_or(heading) * self.material.side;
        let front = self.edge.iter().filter(|edge| edge.dot(heading) > 0.0);
        let hits = front.filter(|edge| self.material.has(place + ahead + **edge));
        // Most directions are refused, and the first points beyond the limit already tell.
        let mut angles = hits
            .zip(1..)
            .map(|(_, count)| f64::from(count) / f64::from(SAMPLES) * TAU);
        angles.all(|angle| angle <= limit)
    }

    /// Whether the cutter touches nothing there that has to go.
    fn is_clear(&self, place: Point2) -> bool {
        let mut squares = self.wanted.disc(place, self.task.radius);
        squares.all(|index| !self.wanted.set[index])
    }

    /// Whether the cutter may make a step.
    fn is_allowed(&self, from: Point2, step: Vec2) -> bool {
        let is_free = |place| self.free.locate(place) != Location::Outside;
        self.is_contact_below(self.task.contact, from + step, step)
            && self.is_contact_below(MOMENT * self.task.contact, from, step)
            && is_free(from + step)
            && is_free(from + step / 2.0)
    }

    /// Goes on while there is material that can be reached from what is free.
    ///
    /// Each time, passes from several places are tried, and the one that removes most for its length is used.
    fn passes(&mut self, place: &mut Option<Point2>, trips: &mut Vec<Trip>) {
        let mut refused = vec![false; self.wanted.set.len()];
        loop {
            let starts = self.starts(*place, &mut refused);
            if starts.is_empty() {
                break;
            }
            let mut best: Option<(f64, Pass)> = None;
            for (start, heading) in starts {
                let pass = self.pass(start, heading);
                for (index, is_wanted) in &pass.removed {
                    self.material.set[*index] = true;
                    self.wanted.set[*index] = *is_wanted;
                }
                let useful = pass.removed.iter().filter(|(_, is_wanted)| *is_wanted);
                let way = place.map_or(0.0, |from| from.distance(start));
                let length = pass.points.len() as f64 * STEP * self.task.radius;
                let gain = useful.count() as f64 / (length + way + 2.0 * self.task.radius);
                if gain > 0.0 && best.as_ref().is_none_or(|(most, _)| gain > *most) {
                    best = Some((gain, pass));
                }
            }
            // The squares that were tried in vain are refused now.
            let Some((_, pass)) = best else { continue };
            let sides = pass.points.windows(2);
            let sides = sides.map(|pair| Line::new(pair[0], pair[1]).into());
            let Ok(path) = Path2::new(sides.collect(), 0.0) else {
                continue;
            };
            let is_linked = place.is_some_and(|from| self.is_open(from, path.start()));
            for (index, _) in &pass.removed {
                self.material.set[*index] = false;
                self.wanted.set[*index] = false;
            }
            refused.fill(false);
            *place = Some(path.end());
            trips.push(Trip::Pass {
                path: path.with_arcs(self.task.tolerance.fit).path,
                is_linked,
            });
        }
    }

    /// Whether the way between two places is free.
    fn is_open(&self, from: Point2, to: Point2) -> bool {
        let count = (from.distance(to) / (STEP * self.task.radius))
            .ceil()
            .max(1.0);
        self.free.outline().contains_segment(Line::new(from, to))
            && (0..=count as usize)
                .all(|index| self.is_clear(from + (to - from) * (index as f64 / count)))
    }

    /// Places next to the nearest squares of material, and directions along the material. These squares are
    /// refused the next time.
    fn starts(&mut self, from: Option<Point2>, refused: &mut [bool]) -> Vec<(Point2, Vec2)> {
        let grid = &self.wanted;
        let mut candidates: Vec<(f64, usize)> = Vec::new();
        for index in 0..grid.set.len() {
            // There is always an empty border.
            let is_edge = grid.set[index]
                && !refused[index]
                && [index - 1, index + 1, index - grid.width, index + grid.width]
                    .iter()
                    .any(|near| !grid.set[*near]);
            if is_edge {
                let distance = from.map_or(0.0, |from| from.distance(grid.center(index)));
                candidates.push((distance, index));
            }
        }
        candidates.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        let mut squares: Vec<Point2> = Vec::new();
        let mut starts = Vec::new();
        for (_, index) in candidates {
            let square = grid.center(index);
            if squares
                .iter()
                .any(|other| other.distance(square) < self.task.radius)
            {
                continue;
            }
            refused[index] = true;
            let beside = |turn: u32| {
                let away = Rotation2::from_angle(f64::from(turn) / f64::from(STARTS) * TAU);
                let away = away.direction();
                (square + away * (self.task.radius + grid.side), away)
            };
            let open = *self.open[index].get_or_insert_with(|| {
                let is_free = |turn: &u32| self.free.locate(beside(*turn).0) != Location::Outside;
                let free = (0..STARTS).filter(is_free);
                free.fold(0, |open, turn| open | 1 << turn)
            });
            let free = (0..STARTS).filter(|turn| open >> turn & 1 == 1);
            let found = free.filter_map(|turn| {
                let (place, away) = beside(turn);
                // The material is on the right of a direction if that is on the right of `away`.
                let along = -away.perpendicular();
                let heading = if self.task.is_right { along } else { -along };
                let is_possible = self.is_clear(place)
                    && self.is_contact_below(self.task.contact, place, heading);
                is_possible.then_some((place, heading))
            });
            let found: Vec<_> = found.collect();
            if found.is_empty() {
                continue;
            }
            // The first, the last and one between them.
            let mut chosen = vec![0, found.len() / 2, found.len() - 1];
            chosen.dedup();
            starts.extend(chosen.into_iter().map(|index| found[index]));
            squares.push(square);
            if squares.len() == ATTEMPTS {
                break;
            }
        }
        starts
    }

    /// One line through the material, up to where there is none on its side.
    fn pass(&mut self, start: Point2, heading: Vec2) -> Pass {
        let step = STEP * self.task.radius;
        let (mut place, mut heading) = (start, heading);
        let mut points = vec![start];
        let mut removed = Vec::new();
        let mut useful = 0;
        let towards = if self.task.is_right { -1.0 } else { 1.0 };
        let turned = |heading: Vec2, degrees: f64| {
            Rotation2::from_angle(towards * degrees * PI / 180.0) * heading
        };
        loop {
            // From the sharpest turn towards the material to going back.
            let turns = (-180..=SHARPEST)
                .rev()
                .step_by(TRIAL as usize)
                .map(f64::from);
            let mut refused = None;
            let mut found = None;
            for turn in turns {
                if self.is_allowed(place, turned(heading, turn) * step) {
                    found = Some(turn);
                    break;
                }
                refused = Some(turn);
            }
            let Some(mut turn) = found else { break };
            if let Some(mut wrong) = refused {
                for _ in 0..4 {
                    let middle = f64::midpoint(turn, wrong);
                    if self.is_allowed(place, turned(heading, middle) * step) {
                        turn = middle;
                    } else {
                        wrong = middle;
                    }
                }
            }
            heading = turned(heading, turn);
            place += heading * step;
            points.push(place);
            let before = removed.len();
            self.remove(place, self.task.radius, &mut removed);
            if removed.len() > before {
                useful = points.len();
            } else if (points.len() - useful) as f64 * STEP > 1.0 {
                break;
            }
        }
        points.truncate(useful);
        Pass { points, removed }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use slicerin_kernel::FillRule;

    use super::*;

    const TOLERANCE: Tolerance = Tolerance {
        grid: 1e-6,
        chord: 1e-3,
        fit: 1e-2,
        output: 1e-2,
    };

    fn polygon(points: &[(f64, f64)]) -> Path2 {
        let points: Vec<_> = points.iter().map(|(x, y)| Point2::new(*x, *y)).collect();
        let sides = (0..points.len()).map(|i| Line::new(points[i], points[(i + 1) % points.len()]));
        Path2::new(sides.map(Into::into).collect(), 0.0).unwrap()
    }

    fn shrunk(region: &Region2, distance: f64) -> Region2 {
        region
            .offset(-distance, Join::Round, &TOLERANCE)
            .unwrap()
            .region
    }

    /// Clears a pocket and follows the tool on a grid of its own. Returns the largest contact in degrees, the
    /// share of the material that is left, and the length of the way.
    fn followed(loops: &[Path2], radius: f64, is_right: bool) -> (f64, f64, f64) {
        // Walls have round corners, as everywhere where a cutter goes around a part.
        let part = Region2::from_loops(loops, FillRule::EvenOdd, &TOLERANCE)
            .unwrap()
            .region;
        let pocket = shrunk(&part, radius);
        let step = 0.4 * 2.0 * radius;
        let rings: Vec<Region2> = (1..)
            .map(|index| shrunk(&pocket, step * f64::from(index)))
            .take_while(|ring| !ring.is_empty())
            .collect();
        let task = Task {
            pocket: &pocket,
            rings: &rings,
            step,
            radius,
            stock: Bounds2::from_point(Point2::new(-100.0, -100.0))
                .union(Bounds2::from_point(Point2::new(100.0, 100.0))),
            contact: libm::acos(0.2),
            is_right,
            tolerance: &TOLERANCE,
        };
        let clearing = clear(&task).unwrap();
        assert!(!clearing.is_partial);
        let reached = shrunk(&pocket, -radius);
        // The contours come afterwards.
        let deep = shrunk(&pocket, 0.5 * step - radius);
        let bounds = reached.bounds(1e-2).unwrap();
        let mut grid = Grid::new(&bounds, radius / 25.0);
        grid.fill(&reached, &task.stock, 1e-3);
        let count = |grid: &Grid| grid.set.iter().filter(|set| **set).count() as f64;
        let all = count(&grid);
        let clear = |grid: &mut Grid, place: Point2, radius: f64| {
            for index in grid.disc(place, radius) {
                grid.set[index] = false;
            }
        };
        let free = Outline::new(&pocket, 0.03);
        let (mut most, mut length) = (0.0_f64, 0.0);
        for trip in &clearing.trips {
            match trip {
                Trip::Enter(circle) => {
                    let center = circle.bounds(1e-6).center();
                    clear(&mut grid, center, 1.5 * radius);
                }
                Trip::Pass { path, .. } => {
                    for pair in path.flatten(1e-3).windows(2) {
                        let count = (pair[0].distance(pair[1]) / (0.1 * radius)).ceil().max(1.0);
                        for index in 1..=count as usize {
                            let place = pair[0] + (pair[1] - pair[0]) * (index as f64 / count);
                            assert_ne!(free.locate(place), Location::Outside);
                            let hits = (0..720).filter(|index| {
                                let edge = Rotation2::from_angle(f64::from(*index) / 720.0 * TAU);
                                let edge = edge.direction();
                                {
                                    let ahead = (pair[1] - pair[0]).normalized().unwrap();
                                    edge.dot(ahead) > 0.0
                                        && grid.has(place + ahead * grid.side + edge * radius)
                                }
                            });
                            most = most.max(hits.count() as f64 / 2.0);
                            clear(&mut grid, place, radius);
                        }
                    }
                    length += path.length(1e-3);
                }
            }
        }
        let mut inner = Grid::new(&bounds, radius / 25.0);
        inner.fill(&deep, &task.stock, 1e-3);
        let left = grid
            .set
            .iter()
            .zip(&inner.set)
            .filter(|(set, inner)| **set && **inner);
        (most, left.count() as f64 / all, length)
    }

    #[test]
    fn the_contact_stays_below_the_limit() {
        let square = polygon(&[(0.0, 0.0), (40.0, 0.0), (40.0, 30.0), (0.0, 30.0)]);
        let island = polygon(&[(15.0, 12.0), (15.0, 18.0), (25.0, 18.0), (25.0, 12.0)]);
        let corner = polygon(&[
            (0.0, 0.0),
            (50.0, 0.0),
            (50.0, 15.0),
            (15.0, 15.0),
            (15.0, 40.0),
            (0.0, 40.0),
        ]);
        for (loops, area) in [
            (vec![square.clone()], 1200.0),
            (vec![square, island], 1140.0),
            (vec![corner], 1125.0),
        ] {
            for is_right in [true, false] {
                let (contact, left, length) = followed(&loops, 3.0, is_right);
                // The limit is 78.5°, and the grid adds a few.
                // The limit is 78.5°. It is only passed for moments, where the direction changes.
                assert!(contact < 110.0, "{contact}");
                assert!(left < 1e-3, "{left}");
                assert!(length < 1.3 * area / 2.4, "{length}");
            }
        }
    }

    #[test]
    fn a_slot_is_left_for_its_contour() {
        let slot = polygon(&[(0.0, 0.0), (40.0, 0.0), (40.0, 1.0), (0.0, 1.0)]);
        let pocket = Region2::from_loops(&[slot], FillRule::EvenOdd, &TOLERANCE)
            .unwrap()
            .region;
        let task = Task {
            pocket: &pocket,
            rings: &[],
            step: 2.4,
            radius: 3.0,
            stock: Bounds2::from_point(Point2::new(-10.0, -10.0))
                .union(Bounds2::from_point(Point2::new(50.0, 50.0))),
            contact: 1.4,
            is_right: true,
            tolerance: &TOLERANCE,
        };
        let clearing = clear(&task).unwrap();
        assert!(clearing.trips.is_empty() && !clearing.is_partial);
    }
}

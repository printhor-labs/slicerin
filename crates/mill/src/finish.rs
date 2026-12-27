//! Lines over the final surface.

use slicerin_kernel::{Bounds2, Cutter, CutterSurface, Path2, Point2, Point3};
use slicerin_motion::Role;

use crate::way::Way;

/// Largest distance between two points where the height is calculated, in mm.
const LONGEST: f64 = 0.5;
/// Below this distance a jump of the height is a wall, in mm.
const SHORTEST: f64 = 0.004;
/// How far the straight line between two points may be from the calculated height, in mm.
const FLATNESS: f64 = 0.004;
/// How much of the rim of a cutter may touch a wall, in mm.
const RIM: f64 = 0.02;

/// The distance between two lines of a cutter that leaves ridges of some height, in mm: the chord of
/// a circle with the radius of the edge.
///
/// # References
///
/// - [Circular segment](https://en.wikipedia.org/wiki/Circular_segment)
pub fn spacing(cutter: Cutter, scallop: f64) -> f64 {
    let corner = cutter.corner();
    let height = scallop.min(corner);
    let chord = 2.0 * (height * (2.0 * corner - height)).max(0.0).sqrt();
    // A flat end leaves no ridges on a level surface, but steps on a slope.
    chord.max(0.05 * cutter.radius())
}

/// The part of a cutter that decides how deep it goes. Without its rim, a wall that it only touches
/// does not lift it.
fn probe(cutter: Cutter) -> Cutter {
    cutter.without_rim(RIM).unwrap_or(cutter)
}

/// Goes around the part at one height, or higher where the surface or a bridge needs it. `above` is
/// a height that is already free, and `floor` the wanted height at each place.
pub fn waterline(
    way: &mut Way,
    surface: &CutterSurface,
    path: &Path2,
    above: f64,
    floor: impl Fn(Point2) -> f64,
) {
    let cutter = probe(way.feeds.tool.cutter);
    let rest = |place: Point2| {
        let floor = floor(place);
        Some(surface.rest(cutter, place).map_or(floor, |z| z.max(floor)))
    };
    let path = path.starting_near(way.place());
    let points = path.flatten(FLATNESS / 2.0);
    let near = 0.2 * cutter.radius();
    let mut is_first = true;
    for pair in points.windows(2) {
        for run in follow(&rest, [pair[0], pair[1]]) {
            if is_first {
                let place = Point2::new(run[0].x, run[0].y);
                let is_down = way.route.position().is_some_and(|at| at.z < way.clearance);
                if !is_down || way.place().distance(place) > near {
                    way.arrive(place, above.max(run[0].z));
                }
                way.cut_to(run[0], way.feeds.plunge, Role::Entry);
                is_first = false;
            }
            for point in &run {
                way.cut_to(*point, way.feeds.feed, Role::Finish);
            }
        }
    }
}

/// Parallel lines along X, in turns forwards and backwards, on which the cutter always touches the
/// surface.
///
/// # References
///
/// - H. Wen, J. Gao, K. Xiang and X. Chen (2017), *Cutter location path generation through an
///   improved algorithm for machining triangular mesh*,
///   [doi:10.1016/j.cad.2017.03.001](https://doi.org/10.1016/j.cad.2017.03.001)
pub fn parallel(
    way: &mut Way,
    surface: &CutterSurface,
    area: Bounds2,
    lowest: f64,
    spacing: f64,
    is_cancelled: impl Fn() -> bool,
) {
    let cutter = probe(way.feeds.tool.cutter);
    let rest = |place: Point2| surface.rest(cutter, place).map(|z| z.max(lowest));
    let (min, size) = (area.min(), area.size());
    let rows = (size.y / spacing).ceil().max(1.0) as u32;
    let feed = way.feeds.feed;
    for row in 0..=rows {
        if is_cancelled() {
            return;
        }
        let y = min.y + size.y * f64::from(row) / f64::from(rows);
        let ends = [min.x, min.x + size.x].map(|x| Point2::new(x, y));
        let ends = if row % 2 == 0 {
            ends
        } else {
            [ends[1], ends[0]]
        };
        for run in follow(&rest, ends) {
            let first = run[0];
            let place = Point2::new(first.x, first.y);
            let from = way.place();
            // To the next line along the surface, if it is there.
            let is_near = from.distance(place) <= 2.0 * spacing;
            let is_down = way.route.position().is_some_and(|at| at.z < way.clearance);
            let mut link = Vec::new();
            if is_near && is_down {
                link = follow(&rest, [from, place]);
            }
            if let [link] = &link[..]
                && link[0].x == from.x
                && link[0].y == from.y
            {
                for point in link {
                    way.cut_to(*point, feed, Role::Finish);
                }
            } else {
                way.arrive(place, way.clearance);
                way.cut_to(first, way.feeds.plunge, Role::Entry);
            }
            for point in &run {
                way.cut_to(*point, feed, Role::Finish);
            }
        }
    }
    way.up();
}

/// The points of a cutter that follows the surface along a straight line, one list for each stretch
/// with something below. Walls become vertical movements.
fn follow(rest: &impl Fn(Point2) -> Option<f64>, [from, to]: [Point2; 2]) -> Vec<Vec<Point3>> {
    let count = (from.distance(to) / LONGEST).ceil().max(1.0) as u32;
    let at = |share: f64| from.lerp(to, share);
    let mut runs: Vec<Vec<Point3>> = Vec::new();
    let mut last = (from, rest(from));
    let start = |place: Point2, height: f64| vec![Point3::new(place.x, place.y, height)];
    if let Some(height) = last.1 {
        runs.push(start(from, height));
    }
    for index in 1..=count {
        let place = at(f64::from(index) / f64::from(count));
        let mut pending = vec![(place, rest(place))];
        while let Some((place, height)) = pending.pop() {
            let width = last.0.distance(place);
            let middle = last.0.lerp(place, 0.5);
            let is_fine = width <= SHORTEST;
            match (last.1, height) {
                (None, None) if is_fine || width <= LONGEST => {
                    last = (place, height);
                    continue;
                }
                (Some(a), Some(b)) => {
                    let between = rest(middle);
                    let is_flat = between
                        .is_some_and(|between| (between - f64::midpoint(a, b)).abs() <= FLATNESS);
                    if is_flat || is_fine {
                        if let Some(run) = runs.last_mut() {
                            // At a wall, up before and down after.
                            if !is_flat && b > a {
                                run.push(Point3::new(last.0.x, last.0.y, b));
                            } else if !is_flat {
                                run.push(Point3::new(place.x, place.y, a));
                            }
                            run.push(Point3::new(place.x, place.y, b));
                        }
                        last = (place, height);
                        continue;
                    }
                }
                _ if is_fine => {
                    if let Some(height) = height {
                        runs.push(start(place, height));
                    }
                    last = (place, height);
                    continue;
                }
                _ => {}
            }
            pending.push((place, height));
            pending.push((middle, rest(middle)));
        }
    }
    runs.into_iter().map(|run| simplified(&run)).collect()
}

/// Leaves out points that are on the straight line between others.
///
/// # References
///
/// - [Ramer–Douglas–Peucker algorithm](https://en.wikipedia.org/wiki/Ramer%E2%80%93Douglas%E2%80%93Peucker_algorithm)
fn simplified(points: &[Point3]) -> Vec<Point3> {
    let mut kept = vec![points[0]];
    let mut pending = vec![(0, points.len() - 1)];
    while let Some((first, last)) = pending.pop() {
        if last <= first {
            continue;
        }
        let (a, b) = (points[first], points[last]);
        let along = (b - a).normalized();
        let distance = |point: Point3| {
            let from = point - a;
            along.map_or(from.norm(), |along| (from - along * from.dot(along)).norm())
        };
        let inner = (first + 1..last).map(|index| (distance(points[index]), index));
        match inner.max_by(|a, b| a.0.total_cmp(&b.0)) {
            Some((far, index)) if far > FLATNESS / 2.0 => {
                pending.extend([(index, last), (first, index)]);
            }
            _ => kept.push(b),
        }
    }
    kept
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn ridges_have_the_height_that_was_asked_for() {
        let ball = Cutter::new(3.0, 3.0).unwrap();
        let spacing = spacing(ball, 0.02);
        let ridge = ball.height_at(spacing / 2.0).unwrap();
        assert!((ridge - 0.02).abs() < 1e-9);
    }

    #[test]
    fn a_wall_is_climbed_on_the_spot() {
        let step = |place: Point2| (place.x < 9.0).then_some(if place.x < 5.0 { 0.0 } else { 4.0 });
        let runs = follow(&step, [Point2::ORIGIN, Point2::new(10.0, 0.0)]);
        assert_eq!(runs.len(), 1);
        let run = &runs[0];
        assert_eq!(run.len(), 4, "{run:?}");
        assert!(run[1].x < 5.0 && run[1].x == run[2].x && run[2].z == 4.0);
        assert!((run[3].x - 9.0).abs() < 0.01);
    }
}

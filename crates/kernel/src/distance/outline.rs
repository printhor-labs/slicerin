//! The boundary of a region as chords, for many questions about the same region.

use serde::{Deserialize, Serialize};

use crate::geometry::{Curve, Curve2, Line, Path2, Region2};
use crate::numeric::Orientation;
use crate::primitives::{Bounds2, Point2, orientation};
use crate::spatial::overlapping_between;
use crate::topology::Location;

/// The boundary of a region, replaced by chords.
///
/// It answers the same questions as [`Region2`], but flattens the curves only once.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Outline {
    /// The points of each loop. The last one is joined to the first one.
    loops: Vec<Vec<Point2>>,
    /// Largest distance between the chords and the curves, in mm.
    tolerance: f64,
}

/// An [`Outline`] whose chords are sorted into rows, to locate very many points.
///
/// It gives the same answers as [`Outline::locate`], but only looks at the chords near the height of the point.
#[derive(Debug, Clone)]
pub struct Locator {
    outline: Outline,
    chords: Vec<Line<Point2>>,
    /// Y where the first row begins.
    bottom: f64,
    /// The height of a row, in mm.
    height: f64,
    /// Where the chords of each row begin in `members`, and where the last ones end.
    starts: Vec<usize>,
    members: Vec<usize>,
}

/// The most rows of a [`Locator`].
const MOST_ROWS: usize = 1024;

impl Locator {
    /// Sorts the chords of an outline into rows.
    ///
    /// # References
    ///
    /// - [Bucket (computing)](https://en.wikipedia.org/wiki/Bucket_(computing))
    /// - [Point location](https://en.wikipedia.org/wiki/Point_location)
    pub fn new(outline: Outline) -> Self {
        let chords: Vec<_> = outline.chords().collect();
        let ends = chords.iter().flat_map(|chord| [chord.start.y, chord.end.y]);
        let (bottom, top) = ends.fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), y| {
            (low.min(y), high.max(y))
        });
        let count = chords.len().clamp(1, MOST_ROWS);
        let mut locator = Self {
            height: (top - bottom) / count as f64,
            bottom,
            outline,
            chords,
            starts: Vec::with_capacity(count + 1),
            members: Vec::new(),
        };
        // More than `locate` looks around, so that rounding cannot leave a chord out.
        let reach = 4.0 * locator.outline.tolerance;
        let mut rows = vec![Vec::new(); count];
        for (index, chord) in locator.chords.iter().enumerate() {
            let (a, b) = (chord.start.y, chord.end.y);
            let first = locator.row(a.min(b) - reach, count);
            let last = locator.row(a.max(b) + reach, count);
            for row in &mut rows[first..=last] {
                row.push(index);
            }
        }
        for row in rows {
            locator.starts.push(locator.members.len());
            locator.members.extend(row);
        }
        locator.starts.push(locator.members.len());
        locator
    }

    /// The row at some height. What is below or above all rows belongs to the first or the last one.
    fn row(&self, y: f64, count: usize) -> usize {
        // It is zero if there is no height, also for a division by zero.
        let row = ((y - self.bottom) / self.height).max(0.0) as usize;
        row.min(count - 1)
    }

    /// The boundary as chords.
    pub fn outline(&self) -> &Outline {
        &self.outline
    }

    /// The same as [`Outline::locate`].
    pub fn locate(&self, point: Point2) -> Location {
        let row = self.row(point.y, self.starts.len() - 1);
        let members = &self.members[self.starts[row]..self.starts[row + 1]];
        let chords = members.iter().map(|index| self.chords[*index]);
        locate_among(chords, point, self.outline.tolerance)
    }

    /// How far a point is from the region, in mm: zero inside, and `None` if it is `reach` or more. It is the distance
    /// to the chords.
    pub fn distance(&self, point: Point2, reach: f64) -> Option<f64> {
        if self.chords.is_empty() {
            return None;
        }
        if self.locate(point) != Location::Outside {
            return Some(0.0);
        }
        let nearest = self.nearest(point, reach)?;
        Some(point.distance(nearest))
    }

    /// The point of the boundary that is nearest to another one, inside or outside, or `None` if it is `reach` mm away or
    /// more.
    ///
    /// # References
    ///
    /// - [Distance from a point to a line segment](https://en.wikipedia.org/wiki/Distance_from_a_point_to_a_line)
    pub fn nearest(&self, point: Point2, reach: f64) -> Option<Point2> {
        let count = self.starts.len() - 1;
        let first = self.row(point.y - reach, count);
        let last = self.row(point.y + reach, count);
        // A chord in several rows is only looked at again.
        let members = &self.members[self.starts[first]..self.starts[last + 1]];
        let near = members.iter().filter_map(|index| {
            let Line { start, end } = self.chords[*index];
            let is_far =
                point.x + reach < start.x.min(end.x) || point.x - reach > start.x.max(end.x);
            if is_far {
                return None;
            }
            let along = end - start;
            let share = (point - start).dot(along) / along.norm_squared();
            let share = if share.is_nan() {
                0.0
            } else {
                share.clamp(0.0, 1.0)
            };
            let place = start.lerp(end, share);
            Some((point.distance(place), place))
        });
        let near = near.filter(|(distance, _)| *distance < reach);
        let nearest = near.min_by(|a, b| a.0.total_cmp(&b.0));
        nearest.map(|(_, place)| place)
    }
}

/// A stretch of a path that does not cross the boundary of a region.
#[derive(Debug, Clone, PartialEq)]
pub struct Stretch {
    /// The stretch, in the direction of the whole path.
    pub path: Path2,
    /// Whether it is inside the region.
    pub is_inside: bool,
}

impl Outline {
    /// Replaces the boundary by chords that are at most `tolerance` mm away from it.
    pub fn new(region: &Region2, tolerance: f64) -> Self {
        let points = |path: &Path2| {
            let mut points = path.flatten(tolerance);
            points.dedup();
            if points.len() > 1 && points.first() == points.last() {
                points.pop();
            }
            points
        };
        Self {
            loops: region.loops().map(points).collect(),
            tolerance,
        }
    }

    /// Whether the region is empty.
    pub fn is_empty(&self) -> bool {
        self.loops.is_empty()
    }

    fn chords(&self) -> impl Iterator<Item = Line<Point2>> {
        self.loops.iter().flat_map(|points| {
            let next = points.iter().cycle().skip(1);
            let pairs = points.iter().zip(next);
            pairs.map(|(a, b)| Line::new(*a, *b))
        })
    }

    /// Whether a point is inside the region, outside, or at most the tolerance from a chord.
    /// Otherwise the winding number around it is computed with exact predicates.
    ///
    /// # References
    ///
    /// - [Point in polygon](https://en.wikipedia.org/wiki/Point_in_polygon#Winding_number_algorithm)
    pub fn locate(&self, point: Point2) -> Location {
        locate_among(self.chords(), point, self.tolerance)
    }

    /// Whether a straight segment is inside the region and touches no chord. With respect to
    /// the chords, the answer is exact.
    ///
    /// # References
    ///
    /// - [Line segment intersection](https://en.wikipedia.org/wiki/Intersection_(geometry)#Two_line_segments)
    pub fn contains_segment(&self, segment: Line<Point2>) -> bool {
        self.chords().all(|chord| !touch(segment, chord))
            && self.locate(segment.start) == Location::Inside
    }

    /// Cuts a path where it crosses the boundary, and tells which stretches are inside.
    ///
    /// The crossings are those of the chords of both, so they are within the tolerance of the
    /// real ones; the stretches are parts of the original curves. Each stretch is classified
    /// by the middle of its longest curve, so an error at one crossing does not affect the others.
    /// A crossing nearer to an end of its curve than the tolerance moves there, so the
    /// stretches together are the whole path. One that runs along the boundary counts as
    /// inside.
    ///
    /// # References
    ///
    /// - [Line clipping](https://en.wikipedia.org/wiki/Line_clipping)
    pub fn divide(&self, path: &Path2) -> Vec<Stretch> {
        // The chords of the path, with their curve and parameters.
        let mut pieces = Vec::new();
        for (index, curve) in path.curves().iter().enumerate() {
            for pair in curve.flatten(self.tolerance).windows(2) {
                pieces.push((index, [pair[0], pair[1]]));
            }
        }
        let chords: Vec<_> = self.chords().collect();
        let lines = pieces.iter().map(|(_, [a, b])| Line::new(a.point, b.point));
        let lines: Vec<_> = lines.collect();
        let boxes = |lines: &[Line<Point2>]| -> Vec<Bounds2> {
            let boxes = lines.iter().map(|line| {
                let bounds = Bounds2::from_point(line.start).union(Bounds2::from_point(line.end));
                bounds.expanded(self.tolerance).unwrap_or(bounds)
            });
            boxes.collect()
        };
        let mut cuts = Vec::new();
        overlapping_between(&boxes(&lines), &boxes(&chords), |line, chord| {
            let (curve, [start, end]) = &pieces[line];
            for share in crossings(lines[line], chords[chord]) {
                let range = end.parameter - start.parameter;
                cuts.push((*curve, start.parameter + share * range));
            }
        });
        cuts.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));

        let mut stretches: Vec<(Vec<Curve2>, bool)> = Vec::new();
        let mut current: Vec<Curve2> = Vec::new();
        let mut cuts = cuts.into_iter().peekable();
        for (index, curve) in path.curves().iter().enumerate() {
            let mut from = 0.0;
            while let Some((_, at)) = cuts.next_if(|cut| cut.0 == index) {
                if curve.point(from).distance(curve.point(at)) <= self.tolerance {
                    if from == 0.0 {
                        // The path is cut at the joint before this curve.
                        self.finish(&mut current, &mut stretches);
                    }
                    continue;
                }
                // Leaving the short rest out would open a gap.
                let is_end = curve.point(at).distance(curve.end()) <= self.tolerance;
                let at = if is_end { 1.0 } else { at };
                current.extend(curve.trim(from, at));
                self.finish(&mut current, &mut stretches);
                from = at;
            }
            if from < 1.0 {
                current.extend(curve.trim(from, 1.0));
            }
        }
        self.finish(&mut current, &mut stretches);
        let stretches = stretches.into_iter().filter_map(|(curves, is_inside)| {
            // The gaps are those of the path.
            let path = Path2::new(curves, f64::INFINITY).ok()?;
            Some(Stretch { path, is_inside })
        });
        stretches.collect()
    }

    /// Classifies some curves and adds them to a stretch.
    fn finish(&self, current: &mut Vec<Curve2>, stretches: &mut Vec<(Vec<Curve2>, bool)>) {
        // The middle of a short one may be too near to the boundary to know its side.
        let length = |curve: &Curve2| curve.length(self.tolerance);
        let longest = current
            .iter()
            .max_by(|a, b| length(a).total_cmp(&length(b)));
        let Some(longest) = longest else {
            return;
        };
        let is_inside = self.locate(longest.point(0.5)) != Location::Outside;
        match stretches.last_mut() {
            Some((curves, side)) if *side == is_inside => curves.append(current),
            _ => stretches.push((std::mem::take(current), is_inside)),
        }
    }

    /// A way between two points that never leaves the region, except for its first and its
    /// last step, which go straight to the boundary if a point is outside, by at most `reach`
    /// mm. Returns all its corners with both ends, or `None` if there is none.
    ///
    /// It goes straight, and where it meets a loop it follows it in the shorter direction to
    /// where the straight line leaves it for the last time. The result is not the shortest
    /// way; [`Self::shortcut`] improves it. Finding the shortest one needs the visibility
    /// between all corners, which is too slow for a model with thousands of them.
    ///
    /// # References
    ///
    /// - V. J. Lumelsky and A. A. Stepanov (1987), *Path-planning strategies for a point
    ///   mobile automaton moving amidst unknown obstacles of arbitrary shape*,
    ///   [doi:10.1007/BF01840369](https://doi.org/10.1007/BF01840369)
    /// - [Motion planning](https://en.wikipedia.org/wiki/Motion_planning)
    pub fn way(&self, from: Point2, to: Point2, reach: f64) -> Option<Vec<Point2>> {
        let (start, end) = (self.enter(from, reach)?, self.enter(to, reach)?);
        let mut way = vec![from];
        push(&mut way, start);
        let line = Line::new(start, end);
        // Where the line meets each loop: how far, which chord, and the point.
        let mut meetings: Vec<(f64, usize, usize, Point2)> = Vec::new();
        for (index, points) in self.loops.iter().enumerate() {
            for (chord, a) in points.iter().enumerate() {
                let b = points[(chord + 1) % points.len()];
                let shares = crossings(line, Line::new(*a, b));
                meetings.extend(shares.map(|share| (share, index, chord, line.point(share))));
            }
        }
        meetings.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut next = 0;
        while let Some(&(_, index, first, entry)) = meetings.get(next) {
            let last = meetings.iter().rposition(|meeting| meeting.1 == index)?;
            let (_, _, second, exit) = meetings[last];
            // Between two meetings in a row, the line may also be inside.
            let is_inside = || self.locate(entry.lerp(exit, 0.5)) == Location::Inside;
            let is_apart = last > next && (last > next + 1 || !is_inside());
            if is_apart {
                push(&mut way, entry);
                for corner in around(&self.loops[index], (first, entry), (second, exit)) {
                    push(&mut way, corner);
                }
                push(&mut way, exit);
            }
            next = last + 1;
        }
        push(&mut way, end);
        push(&mut way, to);
        Some(way)
    }

    /// Leaves out the corners of a way that are not needed to stay inside the region.
    /// `is_free` tells whether two corners, given by their positions, can see each other.
    ///
    /// From each corner it tries to skip 1, 2, 4... corners and keeps the furthest one that
    /// works, so the number of attempts is small also for thousands of corners.
    ///
    /// # References
    ///
    /// - [Any-angle path planning](https://en.wikipedia.org/wiki/Any-angle_path_planning)
    /// - [Exponential search](https://en.wikipedia.org/wiki/Exponential_search)
    pub fn shortcut(way: &[Point2], is_free: impl Fn(usize, usize) -> bool) -> Vec<Point2> {
        let mut kept = Vec::new();
        let mut at = 0;
        while at < way.len() {
            kept.push(way[at]);
            let mut best = at + 1;
            let last = way.len() - 1;
            if last > best && is_free(at, last) {
                best = last;
            } else {
                let mut step = way.len().next_power_of_two();
                while step > 0 {
                    let to = best + step;
                    if to < last && is_free(at, to) {
                        best = to;
                    }
                    step /= 2;
                }
            }
            at = best;
        }
        kept
    }

    /// The point itself if it is inside, or the nearest one of the boundary.
    fn enter(&self, point: Point2, reach: f64) -> Option<Point2> {
        if self.locate(point) == Location::Inside {
            return Some(point);
        }
        let nearest = self.chords().map(|chord| chord.closest(point, 0.0).point);
        let nearest = nearest.min_by(|a, b| point.distance(*a).total_cmp(&point.distance(*b)))?;
        (point.distance(nearest) <= reach).then_some(nearest)
    }
}

/// Where a point is, from all chords that are near it or cross its height, in any order.
fn locate_among(
    chords: impl Iterator<Item = Line<Point2>>,
    point: Point2,
    tolerance: f64,
) -> Location {
    let mut winding = 0;
    // Most chords are far away, which their boxes tell without calculating a distance.
    let reach = 2.0 * tolerance;
    for chord in chords {
        let (a, b) = (chord.start, chord.end);
        let is_far = point.x + reach < a.x.min(b.x)
            || point.x - reach > a.x.max(b.x)
            || point.y + reach < a.y.min(b.y)
            || point.y - reach > a.y.max(b.y);
        if !is_far {
            let nearest = chord.closest(point, tolerance).point;
            if point.distance(nearest) <= tolerance {
                return Location::Boundary;
            }
        }
        if a.y <= point.y && b.y > point.y {
            winding += i32::from(orientation(a, b, point) == Orientation::CounterClockwise);
        } else if a.y > point.y && b.y <= point.y {
            winding -= i32::from(orientation(a, b, point) == Orientation::Clockwise);
        }
    }
    if winding > 0 {
        Location::Inside
    } else {
        Location::Outside
    }
}

/// Adds a corner, unless the way is already there.
fn push(way: &mut Vec<Point2>, corner: Point2) {
    if way.last() != Some(&corner) {
        way.push(corner);
    }
}

/// The corners of a loop between two points on its chords, in the shorter direction.
fn around(
    points: &[Point2],
    (first, entry): (usize, Point2),
    (second, exit): (usize, Point2),
) -> Vec<Point2> {
    let count = points.len();
    let length = |corners: &[Point2]| {
        let all = std::iter::once(&entry).chain(corners);
        let next = corners.iter().chain(std::iter::once(&exit));
        all.zip(next).map(|(a, b)| a.distance(*b)).sum::<f64>()
    };
    // Forward, from the end of the first chord to the start of the second one. On the same
    // chord, one of the directions has no corners and the other one has all of them.
    let is_ahead = first != second || entry.distance(points[first]) <= exit.distance(points[first]);
    let steps = (second + count - first) % count;
    let steps = if steps == 0 && !is_ahead {
        count
    } else {
        steps
    };
    let forward: Vec<_> = (1..=steps).map(|i| points[(first + i) % count]).collect();
    let backward = (0..count - steps).map(|i| points[(first + count - i) % count]);
    let backward: Vec<_> = backward.collect();
    if length(&forward) <= length(&backward) {
        forward
    } else {
        backward
    }
}

/// Where a segment meets another one, as shares of the first one. If both are on one line, the
/// ends of the second one. Rounding may add a meeting very near to an end, or miss it.
///
/// # References
///
/// - [Line–line intersection](https://en.wikipedia.org/wiki/Line%E2%80%93line_intersection)
fn crossings(a: Line<Point2>, b: Line<Point2>) -> impl Iterator<Item = f64> {
    const ROUNDING: f64 = 1e-12;
    let (along_a, along_b) = (a.end - a.start, b.end - b.start);
    let between = b.start - a.start;
    let determinant = along_a.cross(along_b);
    let size = along_a.norm() * along_b.norm();
    let is_within = |share: f64| (-ROUNDING..=1.0 + ROUNDING).contains(&share);
    let found = if determinant.abs() > ROUNDING * size {
        let share = between.cross(along_b) / determinant;
        let other = between.cross(along_a) / determinant;
        [
            (is_within(share) && is_within(other)).then_some(share),
            None,
        ]
    } else if size > 0.0 && between.cross(along_a).abs() <= ROUNDING * size {
        let share = |point: Point2| (point - a.start).dot(along_a) / along_a.dot(along_a);
        [b.start, b.end].map(|end| Some(share(end)).filter(|share| is_within(*share)))
    } else {
        [None, None]
    };
    found
        .into_iter()
        .flatten()
        .map(|share| share.clamp(0.0, 1.0))
}

/// Whether two segments have a common point.
///
/// They are apart if one of them is entirely on one side of the line through the other.
/// If all points are on one line, they are apart if their boxes are.
pub(super) fn touch(a: Line<Point2>, b: Line<Point2>) -> bool {
    let boxes =
        [a, b].map(|line| Bounds2::from_point(line.start).union(Bounds2::from_point(line.end)));
    if !boxes[0].intersects(boxes[1]) {
        return false;
    }
    let on_one_side = |line: Line<Point2>, other: Line<Point2>| {
        let side = orientation(line.start, line.end, other.start);
        side != Orientation::Collinear && side == orientation(line.start, line.end, other.end)
    };
    !on_one_side(a, b) && !on_one_side(b, a)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::{Arc2, FillRule, Tolerance};

    fn at(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    #[test]
    fn the_distance_to_a_ring_ends_at_its_boundary() {
        let circles = [10.0, 5.0]
            .map(|radius| Path2::from(Curve2::from(Arc2::circle(Point2::ORIGIN, radius).unwrap())));
        let ring = Region2::from_loops(&circles, FillRule::EvenOdd, &Tolerance::default());
        let locator = Locator::new(Outline::new(&ring.unwrap().region, 1e-4));
        for step in 0..200 {
            let radius = f64::from(step) / 10.0;
            let (sin, cos) = (0.6, 0.8);
            let expected = (radius - 10.0).max(5.0 - radius).max(0.0);
            let found = locator.distance(at(radius * cos, radius * sin), 3.0);
            if (expected - 3.0).abs() > 0.01 {
                assert_eq!(found.is_some(), expected < 3.0, "{radius}: {found:?}");
            }
            assert!(
                (found.unwrap_or(expected) - expected).abs() < 2e-3,
                "{radius}: {found:?}"
            );
        }
        let nothing = Locator::new(Outline::new(&Region2::EMPTY, 1e-4));
        assert_eq!(nothing.distance(at(0.0, 0.0), 3.0), None);
    }

    fn polygon(corners: &[(f64, f64)]) -> Path2 {
        let corner = |i: usize| {
            let (x, y) = corners[i % corners.len()];
            at(x, y)
        };
        let sides = (0..corners.len()).map(|i| Line::new(corner(i), corner(i + 1)).into());
        Path2::new(sides.collect(), 0.0).unwrap()
    }

    fn outline(loops: &[Path2]) -> Outline {
        let region = Region2::from_loops(loops, FillRule::EvenOdd, &Tolerance::default());
        Outline::new(&region.unwrap().region, 1e-3)
    }

    fn outline_of(corners: &[(f64, f64)]) -> Outline {
        outline(&[polygon(corners)])
    }

    /// A disc of radius 10 with a hole of radius 5.
    fn ring() -> Outline {
        let circle =
            |radius| Path2::from(Curve2::from(Arc2::circle(Point2::ORIGIN, radius).unwrap()));
        outline(&[circle(10.0), circle(5.0)])
    }

    proptest! {
        #[test]
        fn rows_do_not_change_where_a_point_is(
            corners in proptest::collection::vec((-10.0..10.0_f64, -10.0..10.0_f64), 3..40),
            points in proptest::collection::vec((-12.0..12.0_f64, -12.0..12.0_f64), 50),
            tolerance in prop_oneof![Just(1e-3), Just(0.5)],
        ) {
            let region = Region2::from_loops(&[polygon(&corners)], FillRule::EvenOdd, &Tolerance::default());
            let outline = Outline::new(&region.unwrap().region, tolerance);
            let locator = Locator::new(outline.clone());
            // Corners and the middles of chords are where rows could leave something out.
            let middles = outline.chords().map(|chord| chord.start.lerp(chord.end, 0.5));
            let special = outline.chords().map(|chord| chord.start).chain(middles);
            for point in points.iter().map(|(x, y)| at(*x, *y)).chain(special) {
                prop_assert_eq!(locator.locate(point), outline.locate(point), "{:?}", point);
            }
        }
    }

    #[test]
    fn nothing_is_inside_of_no_rows() {
        let locator = Locator::new(Outline::default());
        assert_eq!(locator.locate(Point2::ORIGIN), Location::Outside);
    }

    /// The verification of a program only allows gaps as large as those of the path.
    #[test]
    fn dividing_a_path_opens_no_gaps() {
        let corners = [(0.0, 0.0), (10.0, 0.0), (10.0, 10.0), (0.0, 10.0)];
        let corners = corners.map(|(x, y)| Point2::new(x, y));
        let sides = (0..4).map(|i| Line::new(corners[i], corners[(i + 1) % 4]).into());
        let square = Path2::new(sides.collect(), 0.0).unwrap();
        let square = Region2::from_loops(&[square], FillRule::Positive, &Tolerance::default());
        let outline = Outline::new(&square.unwrap().region, 0.01);
        // The boundary is a little before a joint, on it, and a little after it.
        for joint in [10.005, 10.0, 9.995] {
            let points = [5.0, joint, 15.0].map(|x| Point2::new(x, 5.0));
            let lines = points
                .windows(2)
                .map(|ends| Line::new(ends[0], ends[1]).into());
            let path = Path2::new(lines.collect(), 0.0).unwrap();
            let stretches = outline.divide(&path);
            let sides: Vec<_> = stretches.iter().map(|stretch| stretch.is_inside).collect();
            assert_eq!(sides, [true, false], "{joint}");
            let curves = stretches.iter().flat_map(|stretch| stretch.path.curves());
            let curves: Vec<_> = curves.collect();
            assert_eq!(curves[0].start(), points[0]);
            assert_eq!(curves[curves.len() - 1].end(), points[2]);
            for pair in curves.windows(2) {
                let gap = pair[0].end().distance(pair[1].start());
                assert!(gap < 1e-9, "{joint}: {gap}");
            }
        }
    }

    #[test]
    fn a_path_is_cut_at_the_boundary() {
        let line = Path2::from(Curve2::from(Line::new(at(-20.0, 0.0), at(20.0, 0.0))));
        let found = ring().divide(&line);
        let ends: Vec<_> = found
            .iter()
            .map(|s| (s.path.end().x, s.is_inside))
            .collect();
        let expected = [
            (-10.0, false),
            (-5.0, true),
            (5.0, false),
            (10.0, true),
            (20.0, false),
        ];
        assert_eq!(ends.len(), expected.len(), "{ends:?}");
        for (found, expected) in ends.iter().zip(expected) {
            assert!(
                (found.0 - expected.0).abs() < 2e-3 && found.1 == expected.1,
                "{ends:?}"
            );
        }
        // Without crossings, the path stays whole.
        let circle = Path2::from(Curve2::from(Arc2::circle(Point2::ORIGIN, 7.0).unwrap()));
        let [inside] = &ring().divide(&circle)[..] else {
            panic!("it was cut");
        };
        assert_eq!((&inside.path, inside.is_inside), (&circle, true));
        let nothing = Outline::default().divide(&line);
        assert!(nothing.len() == 1 && !nothing[0].is_inside);
    }

    #[test]
    fn a_way_goes_around_what_is_outside() {
        // The letter U, with a gap from (4, 3) to (6, 10).
        let shape = [
            (0.0, 0.0),
            (10.0, 0.0),
            (10.0, 10.0),
            (6.0, 10.0),
            (6.0, 3.0),
            (4.0, 3.0),
            (4.0, 10.0),
            (0.0, 10.0),
        ];
        let outline = outline_of(&shape);
        let (from, to) = (at(3.0, 9.0), at(7.0, 9.0));
        let way = outline.way(from, to, 0.0).unwrap();
        assert_eq!((way[0], way[way.len() - 1]), (from, to));
        assert!(
            way.contains(&at(4.0, 3.0)) && way.contains(&at(6.0, 3.0)),
            "{way:?}"
        );
        assert_eq!(way.len(), 6);
        // With a little more room, the corners can see each other.
        let mut roomy = shape;
        roomy[3..7].copy_from_slice(&[(5.99, 10.0), (5.99, 3.01), (4.01, 3.01), (4.01, 10.0)]);
        let roomy = outline_of(&roomy);
        let is_free = |a: usize, b: usize| roomy.contains_segment(Line::new(way[a], way[b]));
        let shorter = Outline::shortcut(&way, is_free);
        assert_eq!(shorter, [from, at(4.0, 3.0), at(6.0, 3.0), to]);
        // A point a little outside goes in first. One that is far away does not.
        let near = outline.way(at(-0.5, 5.0), at(3.0, 5.0), 1.0).unwrap();
        assert_eq!(near, [at(-0.5, 5.0), at(0.0, 5.0), at(3.0, 5.0)]);
        assert_eq!(outline.way(at(-5.0, 5.0), at(3.0, 5.0), 1.0), None);
        assert_eq!(Outline::default().way(from, to, 1.0), None);
    }

    proptest! {
        #[test]
        fn stretches_are_the_path_and_know_their_side(
            corners in proptest::collection::vec((-12.0..12.0_f64, -12.0..12.0_f64), 2..8)
        ) {
            let ring = ring();
            let lines = corners.windows(2).map(|pair| {
                Curve2::from(Line::new(at(pair[0].0, pair[0].1), at(pair[1].0, pair[1].1)))
            });
            let path = Path2::new(lines.collect(), 0.0).unwrap();
            let stretches = ring.divide(&path);
            let total: f64 = stretches.iter().map(|s| s.path.length(1e-9)).sum();
            prop_assert!((total - path.length(1e-9)).abs() < 0.1);
            for Stretch { path, is_inside } in stretches {
                for curve in path.curves() {
                    let point = curve.point(0.5);
                    let radius = point.distance(Point2::ORIGIN);
                    let depth = (radius - 5.0).min(10.0 - radius);
                    prop_assert!(depth.abs() < 0.01 || (depth > 0.0) == is_inside);
                }
            }
        }

        #[test]
        fn ways_never_leave_the_region(a in 0.0..std::f64::consts::TAU, b in 0.0..std::f64::consts::TAU, r in 5.5..9.5_f64) {
            let ring = ring();
            let point = |angle: f64| at(r * libm::cos(angle), r * libm::sin(angle));
            let way = ring.way(point(a), point(b), 0.0).unwrap();
            for pair in way.windows(2) {
                for i in 0..=10 {
                    let radius = pair[0].lerp(pair[1], f64::from(i) / 10.0).distance(Point2::ORIGIN);
                    prop_assert!((4.99..10.01).contains(&radius), "{radius}");
                }
            }
        }
    }
}

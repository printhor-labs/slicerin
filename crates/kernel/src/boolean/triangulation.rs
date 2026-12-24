//! Exact triangulation of a drawing: areas between segments that may cross.
//!
//! 1. Points are sorted by x and then y, and equal ones are merged. Segments are cut where
//!    they cross and where a point lies on them.
//! 2. A vertical line sweeps the points from left to right. Between two neighbours of the
//!    segments that it cuts, it keeps the right border of what is already triangulated.
//! 3. Each new point is joined with all points of that border that it sees.
//!
//! The result follows every segment, so it has no corner in the middle of a side. It is not a
//! Delaunay triangulation, because nothing here depends on the shape of the triangles.
//!
//! # References
//!
//! - S. Hertel and K. Mehlhorn (1985), *Fast triangulation of the plane with respect to simple
//!   polygons*,
//!   [doi:10.1016/S0019-9958(85)80044-9](https://doi.org/10.1016/S0019-9958(85)80044-9)
//! - [Polygon triangulation](https://en.wikipedia.org/wiki/Polygon_triangulation)

use std::cmp::Ordering;

use crate::numeric::Orientation;
use crate::primitives::{Bounds2, ExactPoint2, Point2};
use crate::spatial::overlapping_pairs;

/// A point with an exact position in some plane.
pub(crate) trait Place: Clone {
    /// By x and then y.
    fn compare(&self, other: &Self) -> Ordering;
    /// Direction in which the path `a → b → c` turns.
    fn turn(a: &Self, b: &Self, c: &Self) -> Orientation;
    /// Where two segments cross that are known to do so.
    fn crossing(first: [&Self; 2], second: [&Self; 2]) -> Self;
    /// A box that contains the point.
    fn bounds(&self) -> Bounds2;
}

impl Place for ExactPoint2 {
    fn compare(&self, other: &Self) -> Ordering {
        self.x.cmp(&other.x).then_with(|| self.y.cmp(&other.y))
    }

    fn turn(a: &Self, b: &Self, c: &Self) -> Orientation {
        Self::orientation(a, b, c)
    }

    fn crossing(first: [&Self; 2], second: [&Self; 2]) -> Self {
        Self::crossing(first, second).expect("the segments cross")
    }

    fn bounds(&self) -> Bounds2 {
        let (x, y) = (self.x.interval(), self.y.interval());
        let low = Bounds2::from_point(Point2::new(x.low(), y.low()));
        low.union(Bounds2::from_point(Point2::new(x.high(), y.high())))
    }
}

/// A segment between two points, given by their positions in a list.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Side {
    pub ends: [u32; 2],
    /// How much more often the area on its left is surrounded than that on its right. Zero for
    /// segments that only divide the triangles.
    pub winding: i32,
}

/// Triangles that cover the area surrounded at least once.
#[derive(Debug)]
pub(crate) struct Triangulation<P> {
    /// The points, sorted, with those that were added at crossings.
    pub points: Vec<P>,
    /// Their corners run counter-clockwise.
    pub triangles: Vec<[u32; 3]>,
}

/// Part of a side between two points with nothing in between, from left to right.
#[derive(Debug, Clone, Copy)]
struct Piece {
    ends: [u32; 2],
    /// The ends of the side. Being simpler, their numbers are cheaper to calculate with.
    line: [u32; 2],
    winding: i32,
}

/// A piece that the sweep line cuts, with the area above it.
struct Strip {
    piece: u32,
    winding: i32,
    /// The border of the triangles in the area, from the left end of this piece to that of the
    /// next one. Its corners point to the right.
    border: Vec<u32>,
    /// Which of them is the last one that the sweep line reached.
    newest: usize,
}

/// Divides the area surrounded by some sides at least once into triangles. The sides may cross,
/// and must form closed loops, except for those without winding. Points that no side uses
/// become corners too.
pub(crate) fn triangulate<P: Place>(mut points: Vec<P>, sides: &[Side]) -> Triangulation<P> {
    let mut lines: Vec<Piece> = sides
        .iter()
        .map(|side| Piece {
            ends: side.ends,
            line: side.ends,
            winding: side.winding,
        })
        .collect();
    let mut is_used = vec![false; points.len()];
    lines.iter().for_each(|line| {
        line.ends
            .iter()
            .for_each(|&end| is_used[end as usize] = true)
    });
    // A point alone is a side without length.
    lines.extend(
        (0..points.len() as u32)
            .filter(|&p| !is_used[p as usize])
            .map(|p| Piece {
                ends: [p; 2],
                line: [p; 2],
                winding: 0,
            }),
    );

    let ranks = sort(&mut points);
    direct(&mut lines, &ranks);
    let cuts = find_cuts(&mut points, &mut lines);
    let pieces = cut(&points, &lines, cuts);
    let mut sweep = Sweep {
        points: &points,
        pieces: &pieces,
        line: Vec::new(),
        triangles: Vec::new(),
    };
    sweep.run();
    let triangles = sweep.triangles;
    Triangulation { points, triangles }
}

/// Sorts points, merges equal ones, and returns the new position of each.
fn sort<P: Place>(points: &mut Vec<P>) -> Vec<u32> {
    let mut order: Vec<u32> = (0..points.len() as u32).collect();
    let compare = |a: &u32, b: &u32| points[*a as usize].compare(&points[*b as usize]);
    order.sort_by(compare);
    let mut ranks = vec![0; points.len()];
    let mut sorted = Vec::with_capacity(points.len());
    for same in order.chunk_by(|a, b| compare(a, b) == Ordering::Equal) {
        same.iter()
            .for_each(|&point| ranks[point as usize] = sorted.len() as u32);
        sorted.push(points[same[0] as usize].clone());
    }
    *points = sorted;
    ranks
}

/// Numbers the ends of lines again, and lets them run from left to right.
fn direct(lines: &mut [Piece], ranks: &[u32]) {
    for line in lines {
        line.ends = line.ends.map(|end| ranks[end as usize]);
        if line.ends[0] > line.ends[1] {
            line.ends.reverse();
            line.winding = -line.winding;
        }
        line.line = line.ends;
    }
}

/// Finds the points inside each line, as pairs of both, sorted. Crossings become points.
fn find_cuts<P: Place>(points: &mut Vec<P>, lines: &mut [Piece]) -> Vec<(u32, u32)> {
    let bounds = |points: &[P], line: &Piece| {
        let [start, end] = line.ends.map(|end| points[end as usize].bounds());
        start.union(end)
    };
    lines.sort_by(|a, b| {
        let [a, b] = [a, b].map(|line| bounds(points, line).min().x);
        a.total_cmp(&b)
    });
    let boxes: Vec<Bounds2> = lines.iter().map(|line| bounds(points, line)).collect();
    let mut cuts: Vec<(u32, u32)> = Vec::new();
    let mut crossings = Vec::new();
    overlapping_pairs(&boxes, |i, j| {
        let (a, b) = (lines[i].ends, lines[j].ends);
        if a == b {
            return;
        }
        // On which side of a line the ends of another are.
        let sides = |of: [u32; 2], line: [u32; 2]| {
            of.map(|end| {
                if line.contains(&end) || line[0] == line[1] {
                    return Orientation::Collinear;
                }
                let [start, last, end] = [line[0], line[1], end].map(|p| &points[p as usize]);
                P::turn(start, last, end)
            })
        };
        let is_apart =
            |[start, end]: [Orientation; 2]| start == end && start != Orientation::Collinear;
        let of_b = sides(b, a);
        if is_apart(of_b) {
            return;
        }
        let of_a = sides(a, b);
        if is_apart(of_a) {
            return;
        }
        let is_on = |side: &Orientation| *side == Orientation::Collinear;
        if !of_a.iter().chain(&of_b).any(is_on) {
            crossings.push(([i as u32, j as u32], [a, b]));
            return;
        }
        for (ends, sides, other, index) in [(a, of_a, b, j), (b, of_b, a, i)] {
            for (end, side) in ends.into_iter().zip(sides) {
                // The points are sorted, so their numbers tell whether it is between the ends.
                if is_on(&side) && other[0] < end && end < other[1] {
                    cuts.push((index as u32, end));
                }
            }
        }
    });
    if !crossings.is_empty() {
        for (both, ends) in crossings {
            let [first, second] = ends.map(|ends| ends.map(|end| &points[end as usize]));
            let crossing = P::crossing(first, second);
            cuts.extend(both.map(|line| (line, points.len() as u32)));
            points.push(crossing);
        }
        let ranks = sort(points);
        direct(lines, &ranks);
        cuts.iter_mut()
            .for_each(|cut| cut.1 = ranks[cut.1 as usize]);
    }
    cuts.sort_unstable();
    cuts.dedup();
    cuts
}

/// Cuts lines into pieces, sorted by their left end and from bottom to top around it.
fn cut<P: Place>(points: &[P], lines: &[Piece], cuts: Vec<(u32, u32)>) -> Vec<Piece> {
    let mut pieces = Vec::with_capacity(lines.len() + cuts.len());
    let mut cuts = cuts.into_iter().peekable();
    for (index, line) in lines.iter().enumerate() {
        let [mut start, last] = line.ends;
        let inside = std::iter::from_fn(|| cuts.next_if(|cut| cut.0 as usize == index));
        for end in inside.map(|cut| cut.1).chain([last]) {
            if start != end {
                let ends = [start, end];
                pieces.push(Piece { ends, ..*line });
                start = end;
            }
        }
    }
    pieces.sort_unstable_by_key(|piece| (piece.ends, piece.line));
    let equal = pieces.chunk_by(|a, b| a.ends == b.ends);
    let mut merged: Vec<Piece> = equal
        .map(|equal| Piece {
            winding: equal.iter().map(|piece| piece.winding).sum(),
            ..equal[0]
        })
        .collect();
    for around in merged.chunk_by_mut(|a, b| a.ends[0] == b.ends[0]) {
        around.sort_by(|a, b| {
            let [start, a, b] = [a.ends[0], a.ends[1], b.ends[1]].map(|p| &points[p as usize]);
            match P::turn(start, a, b) {
                Orientation::CounterClockwise => Ordering::Less,
                Orientation::Collinear => Ordering::Equal,
                Orientation::Clockwise => Ordering::Greater,
            }
        });
    }
    merged
}

struct Sweep<'a, P> {
    points: &'a [P],
    pieces: &'a [Piece],
    /// From bottom to top.
    line: Vec<Strip>,
    triangles: Vec<[u32; 3]>,
}

impl<P: Place> Sweep<'_, P> {
    fn run(&mut self) {
        let mut first = 0;
        for point in 0..self.points.len() as u32 {
            let starting = self.pieces[first..].iter();
            let count = starting.take_while(|piece| piece.ends[0] == point).count();
            self.reach(point, first..first + count);
            first += count;
        }
        debug_assert!(self.line.is_empty(), "every piece ends at a point");
    }

    /// Moves the sweep line to a point where some pieces start.
    fn reach(&mut self, point: u32, starting: std::ops::Range<usize>) {
        let low = self
            .line
            .partition_point(|strip| self.is_under(strip, point));
        let ending = self.line[low..].iter();
        let ends_here = |strip: &&Strip| self.pieces[strip.piece as usize].ends[1] == point;
        let count = ending.take_while(ends_here).count();

        let winding = low
            .checked_sub(1)
            .map_or(0, |index| self.line[index].winding);
        // The borders of the areas under and over the point.
        let (mut under, mut over) = (vec![point], vec![point]);
        if count == 0 {
            if winding > 0 {
                let strip = &mut self.line[low - 1];
                let border = std::mem::take(&mut strip.border);
                let newest = strip.newest;
                under = self.look_down(&border[..=newest], point);
                over = self.look_up(&border[newest..], point);
            }
        } else {
            if winding > 0 {
                let border = std::mem::take(&mut self.line[low - 1].border);
                under = self.look_down(&border, point);
            }
            let last = low + count - 1;
            for index in low..=last {
                let border = std::mem::take(&mut self.line[index].border);
                if self.line[index].winding > 0 {
                    let rest = self.look_up(&border, point);
                    if index == last {
                        over = rest;
                    } else {
                        debug_assert_eq!(rest.len(), 2, "a point where two sides meet sees all");
                    }
                }
            }
        }

        let newest = under.len() - 1;
        if starting.is_empty() {
            under.extend(over.drain(1..));
        }
        if let Some(index) = low.checked_sub(1).filter(|_| winding > 0) {
            self.line[index].border = under;
            self.line[index].newest = newest;
        }
        let mut above = winding;
        let strips: Vec<Strip> = starting
            .clone()
            .map(|piece| {
                above += self.pieces[piece].winding;
                let is_last = piece + 1 == starting.end;
                Strip {
                    piece: piece as u32,
                    winding: above,
                    border: if is_last {
                        std::mem::take(&mut over)
                    } else {
                        vec![point]
                    },
                    newest: 0,
                }
            })
            .collect();
        self.line.splice(low..low + count, strips);
    }

    /// Whether a piece that the sweep line cuts passes under a point.
    fn is_under(&self, strip: &Strip, point: u32) -> bool {
        let piece = &self.pieces[strip.piece as usize];
        piece.ends[1] != point && self.turn(piece.line, point) == Orientation::CounterClockwise
    }

    fn turn(&self, line: [u32; 2], point: u32) -> Orientation {
        let [a, b, c] = [line[0], line[1], point].map(|p| &self.points[p as usize]);
        P::turn(a, b, c)
    }

    /// Joins a point with what it sees of a border, from its upper end downwards. Returns the
    /// border under the point.
    fn look_down(&mut self, border: &[u32], point: u32) -> Vec<u32> {
        let mut last = border.len() - 1;
        while last > 0 {
            let (low, high) = (border[last - 1], border[last]);
            if self.turn([high, low], point) != Orientation::CounterClockwise {
                break;
            }
            self.triangles.push([point, high, low]);
            last -= 1;
        }
        let mut under = border[..=last].to_vec();
        under.push(point);
        under
    }

    /// The same from the lower end upwards. Returns the border over the point.
    fn look_up(&mut self, border: &[u32], point: u32) -> Vec<u32> {
        let mut first = 0;
        while first + 1 < border.len() {
            let (low, high) = (border[first], border[first + 1]);
            if self.turn([high, low], point) != Orientation::CounterClockwise {
                break;
            }
            self.triangles.push([point, high, low]);
            first += 1;
        }
        let mut over = vec![point];
        over.extend(&border[first..]);
        over
    }
}

#[cfg(test)]
mod tests {
    use proptest::{collection::vec, prelude::*};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::assert_close;

    fn drawing(corners: &[(i32, i32)], winding: i32, points: &mut Vec<Point2>) -> Vec<Side> {
        let (first, count) = (points.len() as u32, corners.len() as u32);
        points.extend(
            corners
                .iter()
                .map(|&(x, y)| Point2::new(f64::from(x), f64::from(y))),
        );
        let side = |i| Side {
            ends: [first + i, first + (i + 1) % count],
            winding,
        };
        (0..count).map(side).collect()
    }

    fn area(points: &[Point2], sides: &[Side]) -> f64 {
        let exact = points.iter().copied().map(ExactPoint2::from).collect();
        let Triangulation { points, triangles } = triangulate(exact, sides);
        let mut edges = Vec::new();
        let areas = triangles.iter().map(|&[a, b, c]| {
            let corners = [a, b, c].map(|p| &points[p as usize]);
            let turn = ExactPoint2::orientation(corners[0], corners[1], corners[2]);
            assert_eq!(turn, Orientation::CounterClockwise);
            edges.extend([[a, b], [b, c], [c, a]]);
            let [a, b, c] = corners.map(ExactPoint2::to_point);
            (b - a).cross(c - a) / 2.0
        });
        let area = areas.sum();
        // No side is used twice in the same direction, so triangles do not overlap.
        let count = edges.len();
        edges.sort_unstable();
        edges.dedup();
        assert_eq!(edges.len(), count);
        area
    }

    #[test]
    fn a_square_with_a_hole_and_a_cut() {
        let mut points = Vec::new();
        let mut sides = drawing(&[(0, 0), (9, 0), (9, 9), (0, 9)], 1, &mut points);
        sides.extend(drawing(&[(3, 3), (3, 6), (6, 6), (6, 3)], 1, &mut points));
        assert_close!(area(&points, &sides), 72.0, 1e-9);
        sides.extend(drawing(&[(-1, -2), (12, 11)], 0, &mut points));
        points.push(Point2::new(1.0, 7.0));
        points.push(Point2::new(9.0, 7.0));
        assert_close!(area(&points, &sides), 72.0, 1e-9);
    }

    /// The area surrounded at least once, from vertical strips between all points and crossings.
    fn area_of_strips(points: &[Point2], sides: &[Side]) -> f64 {
        let ends = sides
            .iter()
            .map(|side| side.ends.map(|end| points[end as usize]));
        let ends: Vec<[Point2; 2]> = ends.filter(|[a, b]| a != b).collect();
        let mut places: Vec<f64> = points.iter().map(|point| point.x).collect();
        for (i, &[a, b]) in ends.iter().enumerate() {
            for &[c, d] in &ends[..i] {
                let share = (c - a).cross(d - c) / (b - a).cross(d - c);
                if (0.0..=1.0).contains(&share) {
                    places.push(a.lerp(b, share).x);
                }
            }
        }
        places.sort_by(f64::total_cmp);
        let strips = places.windows(2).map(|strip| {
            let middle = strip[0].midpoint(strip[1]);
            let crossed = ends.iter().filter_map(|&[a, b]| {
                let is_crossed = a.x.min(b.x) < middle && middle < a.x.max(b.x);
                let height = a.lerp(b, (middle - a.x) / (b.x - a.x)).y;
                is_crossed.then_some((height, if a.x < b.x { 1 } else { -1 }))
            });
            let mut crossed: Vec<(f64, i32)> = crossed.collect();
            crossed.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut winding = 0;
            let heights = crossed.windows(2).map(|pair| {
                winding += pair[0].1;
                if winding > 0 {
                    pair[1].0 - pair[0].0
                } else {
                    0.0
                }
            });
            heights.sum::<f64>() * (strip[1] - strip[0])
        });
        strips.sum()
    }

    proptest! {
        #[test]
        fn covers_what_is_surrounded(
            // A small grid, so that points coincide and lie on sides.
            corners in vec(vec((0..12, 0..12), 3..12), 1..4),
            cuts in vec((0..12, 0..12), 0..8),
        ) {
            let (mut points, mut sides) = (Vec::new(), Vec::new());
            for corners in &corners {
                sides.extend(drawing(corners, 1, &mut points));
            }
            let expected = area_of_strips(&points, &sides);
            let found = area(&points, &sides);
            prop_assert!((found - expected).abs() < 1e-9, "{found} instead of {expected}");
            // More lines and points do not change it.
            sides.extend(drawing(&cuts, 0, &mut points));
            points.push(Point2::new(5.0, 6.0));
            prop_assert!((area(&points, &sides) - expected).abs() < 1e-9);
        }
    }
}

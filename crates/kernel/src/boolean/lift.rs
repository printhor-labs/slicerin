//! Turns the polygons of a boolean operation back into curves.
//!
//! 1. Consecutive edges from the same curve form a run.
//! 2. Runs that lie on the curve of a neighbour are absorbed. They appear where two
//!    curves coincide and their chords cross many times.
//! 3. The ends of each run are moved to the exact intersection of both curves.
//! 4. The curves are trimmed, and the loop is compared with the polygon. If they
//!    differ too much, the polygon is used.
//!
//! Loops with straight sides only skip all this, because the polygon is exact already.

use super::arrangement::{Arrangement, Edge, Shape};
use super::crossing::Crossing;
use super::{Measured, Note, NoteKind, Resolved};
use crate::geometry::algorithms::approach;
use crate::geometry::{Curve, Curve2, Line, Part, Path2};
use crate::primitives::{Point2, Tolerance};

/// Grid steps within which a vertex of the result is an end of a chord.
const SNAPPED_STEPS: f64 = 4.0;

/// Consecutive edges that lie on the same curve.
#[derive(Debug, Clone, Copy)]
struct Run {
    /// Position of the curve. `None` for an auxiliary straight edge.
    curve: Option<usize>,
    /// Whether the run follows the curve in the direction of its parameter.
    forward: bool,
    /// Parameters of the first and last points.
    from: f64,
    to: f64,
    /// The first and last points, on the grid.
    start: Point2,
    end: Point2,
    /// Length of the edges, in mm.
    length: f64,
}

impl Run {
    /// Which curve is kept where two coincide: the first one that was added.
    fn priority(&self) -> usize {
        self.curve.unwrap_or(usize::MAX)
    }

    /// Whether a parameter advances from `a` to `b` in the direction of the run.
    fn advances(&self, a: f64, b: f64) -> bool {
        if self.forward { a <= b } else { b <= a }
    }
}

/// The runs of a loop, of which any can be taken out at once.
struct Ring {
    runs: Vec<Run>,
    /// The neighbours of each run.
    next: Vec<usize>,
    previous: Vec<usize>,
    /// Where the loop begins.
    first: usize,
    /// How many are left.
    count: usize,
}

impl Ring {
    fn new(runs: Vec<Run>) -> Self {
        let count = runs.len();
        Self {
            next: (0..count).map(|index| (index + 1) % count).collect(),
            previous: (0..count)
                .map(|index| (index + count - 1) % count)
                .collect(),
            first: 0,
            count,
            runs,
        }
    }

    fn remove(&mut self, index: usize) {
        let (previous, next) = (self.previous[index], self.next[index]);
        self.next[previous] = next;
        self.previous[next] = previous;
        if self.first == index {
            self.first = next;
        }
        self.count -= 1;
    }

    fn into_list(self) -> Vec<Run> {
        let following = |index: &usize| Some(self.next[*index]);
        let indices = std::iter::successors(Some(self.first), following).take(self.count);
        indices.map(|index| self.runs[index]).collect()
    }
}

/// How well the ends of two runs meet.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Meeting {
    /// Both ends were already together, or one of them is on a straight edge that only
    /// closes a gap.
    Joined,
    /// The curves cross there exactly once, at most this far away, in mm.
    Proven(f64),
    /// The curves seem to cross there.
    Unproven,
    /// The ends are apart.
    Loose,
}

impl Arrangement {
    /// Converts the result of [`solve`](Self::solve) into a region.
    pub fn lift(&self, shapes: &[Shape], tolerance: &Tolerance) -> Resolved {
        let mut result = Resolved::default();
        let lifter = Lifter {
            arrangement: self,
            chord: tolerance.chord,
            snapped: SNAPPED_STEPS * tolerance.grid,
        };
        for loops in shapes {
            let mut lifted = loops
                .iter()
                .map(|edges| lifter.lift_loop(edges, &mut result.notes, &mut result.error));
            // Without an outer boundary there are no holes.
            if let Some(outer) = lifted.next().flatten() {
                let holes = lifted.flatten().collect();
                result.region.parts.push(Part { outer, holes });
            }
        }
        result
    }
}

struct Lifter<'a> {
    arrangement: &'a Arrangement,
    /// Largest distance between a curve and its chords.
    chord: f64,
    /// Distance within which a vertex is an end of a chord.
    snapped: f64,
}

impl Lifter<'_> {
    /// Returns `None` if the loop is thinner than the tolerance.
    fn lift_loop(&self, edges: &[Edge], notes: &mut Vec<Note>, error: &mut f64) -> Option<Path2> {
        let mut note = |kind, position, measured| {
            notes.push(Note {
                kind,
                position,
                measured,
            });
        };
        let perimeter: f64 = edges.iter().map(|edge| edge.start.distance(edge.end)).sum();
        let area = area(edges);
        if area.abs() <= self.chord * perimeter {
            let measured = (perimeter > 0.0).then(|| Measured {
                value: area.abs() / perimeter,
                limit: self.chord,
            });
            note(NoteKind::DroppedLoop, edges[0].start, measured);
            return None;
        }

        if let Some(straight) = self.straight(edges) {
            return Some(straight);
        }

        let mut runs = self.runs(edges);
        self.absorb(&mut runs);
        let mut doubts = Vec::new();
        let mut largest: f64 = 0.0;
        for i in 0..runs.len() {
            let next = (i + 1) % runs.len();
            let vertex = runs[i].end;
            let (to, from, meeting) = self.intersect(&runs[i], &runs[next], vertex);
            runs[i].to = to;
            runs[next].from = from;
            match meeting {
                Meeting::Joined => {}
                Meeting::Proven(error) => largest = largest.max(error),
                Meeting::Unproven => {
                    doubts.push((NoteKind::UnprovenCrossing, vertex, i, self.snapped))
                }
                Meeting::Loose => doubts.push((NoteKind::LooseJoint, vertex, i, self.max_gap())),
            }
        }

        let lifted = self.trim(&runs).filter(|path| {
            let gap = path.end().distance(path.start());
            let closing = Line::new(path.end(), path.start());
            let lifted_area = path.area_integral(self.chord * perimeter)
                + crate::geometry::PlanarCurve::area_integral(&closing, self.chord);
            gap <= self.chord && (lifted_area - area).abs() <= 4.0 * self.chord * perimeter
        });
        if lifted.is_none() {
            note(NoteKind::LostCurves, edges[0].start, None);
            return Some(polygon(edges));
        }
        for (kind, vertex, i, limit) in doubts {
            let (run, next) = (&runs[i], &runs[(i + 1) % runs.len()]);
            let ends = self.curve(run).zip(self.curve(next));
            let measured = ends.map(|(a, b)| Measured {
                value: a.point(run.to).distance(b.point(next.from)),
                limit,
            });
            note(kind, vertex, measured);
        }
        *error = error.max(largest);
        lifted
    }

    /// The loop if all its sides are straight, with the original ends of the input
    /// instead of their positions on the grid. `None` if part of it is a curve.
    fn straight(&self, edges: &[Edge]) -> Option<Path2> {
        let chord = |edge: &Edge| edge.chord.map(|index| self.arrangement.chords[index]);
        let is_straight = |edge: &Edge| {
            chord(edge)
                .is_none_or(|chord| matches!(self.arrangement.curves[chord.curve], Curve2::Line(_)))
        };
        if !edges.iter().all(is_straight) {
            return None;
        }
        // The end of a line that was moved to a vertex of the grid.
        let original = |edge: &Edge, vertex: Point2| {
            let ends = chord(edge)?.ends.map(|end| end.point);
            let is_vertex = |end: &Point2| end.distance(vertex) <= self.snapped / SNAPPED_STEPS;
            ends.into_iter().find(is_vertex)
        };
        let mut corners = Vec::with_capacity(edges.len());
        for (edge, next) in edges.iter().zip(edges.iter().cycle().skip(1)) {
            // Other lines may have cut this one without leaving a corner.
            if edge.chord.is_none() || edge.chord != next.chord {
                let vertex = edge.end;
                let moved = original(edge, vertex).or_else(|| original(next, vertex));
                corners.push(moved.unwrap_or(vertex));
            }
        }
        let ends = corners.iter().zip(corners.iter().cycle().skip(1));
        let sides = ends.filter(|(start, end)| start != end);
        let sides = sides.map(|(&start, &end)| Line::new(start, end).into());
        Path2::new(sides.collect(), 0.0).ok()
    }

    /// Largest distance between the ends of consecutive curves.
    fn max_gap(&self) -> f64 {
        16.0 * self.chord
    }

    fn curve(&self, run: &Run) -> Option<&Curve2> {
        run.curve.map(|index| &self.arrangement.curves[index])
    }

    /// Groups the edges of a loop. No run continues in the next one.
    fn runs(&self, edges: &[Edge]) -> Vec<Run> {
        let mut runs: Vec<Run> = Vec::new();
        for edge in edges {
            let run = self.run_of(edge);
            match runs.last_mut() {
                Some(last) if self.continues(last, &run) => extend(last, &run),
                _ => runs.push(run),
            }
        }
        // The loop may start in the middle of a run.
        if runs.len() > 1 && self.continues(&runs[runs.len() - 1], &runs[0]) {
            let first = runs.remove(0);
            let last = runs.len() - 1;
            extend(&mut runs[last], &first);
        }
        runs
    }

    fn run_of(&self, edge: &Edge) -> Run {
        let length = edge.start.distance(edge.end);
        let Some(chord) = edge.chord.map(|index| self.arrangement.chords[index]) else {
            return Run {
                curve: None,
                forward: true,
                from: 0.0,
                to: 1.0,
                start: edge.start,
                end: edge.end,
                length,
            };
        };
        let [first, last] = chord.ends;
        let line = Line::new(first.point, last.point);
        let parameter = |point: Point2| {
            let (to_first, to_last) = (point.distance(first.point), point.distance(last.point));
            if to_first.min(to_last) > self.snapped {
                let share = line.closest(point, self.snapped).parameter;
                (1.0 - share) * first.parameter + share * last.parameter
            } else if to_first <= to_last {
                first.parameter
            } else {
                last.parameter
            }
        };
        Run {
            curve: Some(chord.curve),
            forward: (edge.end - edge.start).dot(last.point - first.point) >= 0.0,
            from: parameter(edge.start),
            to: parameter(edge.end),
            start: edge.start,
            end: edge.end,
            length,
        }
    }

    /// Whether `next` follows the same curve from where `run` ends.
    fn continues(&self, run: &Run, next: &Run) -> bool {
        let Some(curve) = self.curve(run) else {
            return false;
        };
        let distance = || (next.from - run.to).abs() * curve.derivative(run.to).norm();
        run.curve == next.curve
            && run.forward == next.forward
            && (next.from == run.to
                || (next.from - run.to).abs() < 0.5 && distance() <= 8.0 * self.chord)
    }

    /// Replaces runs that lie on the curve of a neighbour by more of that
    /// neighbour. Curves that were added first are kept, except that a run shorter
    /// than the tolerance gives way to any neighbour.
    ///
    /// The runs are a linked ring here, because taking one out of the middle of a list takes long if there are many.
    ///
    /// # References
    ///
    /// - [Doubly linked list](https://en.wikipedia.org/wiki/Doubly_linked_list)
    fn absorb(&self, list: &mut Vec<Run>) {
        let is_short = |run: &Run| run.length <= 4.0 * self.chord;
        let mut runs = Ring::new(std::mem::take(list));
        let mut at = 0;
        let mut unchanged = 0;
        while runs.count > 1 && unchanged < runs.count {
            let next = runs.next[at];
            let (a, b) = (runs.runs[at], runs.runs[next]);
            let keep_first = a.priority() < b.priority() || is_short(&b);
            let keep_second = b.priority() < a.priority() || is_short(&a);
            let merged = if self.continues(&a, &b) {
                Some(b)
            } else if keep_first && let Some(more) = self.follow(&a, &b, true) {
                Some(more)
            } else if keep_second && let Some(more) = self.follow(&b, &a, false) {
                // `more` ends where `b` starts.
                runs.runs[next] = join(&more, &b);
                let before = runs.previous[at];
                runs.remove(at);
                at = before;
                unchanged = 0;
                continue;
            } else if a.curve.is_none() && is_short(&a) || b.curve.is_none() && is_short(&b) {
                if a.curve.is_none() && is_short(&a) {
                    runs.remove(at);
                    at = next;
                } else {
                    // At the end of the loop it goes on with the new first run.
                    let is_end = next == runs.first;
                    runs.remove(next);
                    if is_end {
                        at = runs.first;
                    }
                }
                unchanged = 0;
                continue;
            } else {
                None
            };
            if let Some(more) = merged {
                extend(&mut runs.runs[at], &more);
                runs.remove(next);
                unchanged = 0;
            } else {
                at = next;
                unchanged += 1;
            }
        }
        *list = runs.into_list();
    }

    /// The part of the curve of `run` that replaces `other`, which comes right after
    /// it or right before. `None` if `other` is not on that curve.
    fn follow(&self, run: &Run, other: &Run, after: bool) -> Option<Run> {
        let curve = self.curve(run)?;
        let along = |share: f64| match self.curve(other) {
            Some(curve) => curve.point((1.0 - share) * other.from + share * other.to),
            None => other.start.lerp(other.end, share),
        };
        let locate = |point: Point2| {
            let closest = curve.closest(point, self.chord / 16.0);
            let is_near = closest.point.distance(point) <= 3.0 * self.chord;
            is_near.then_some(closest.parameter)
        };
        let far_end = locate(if after { other.end } else { other.start })?;
        let mut parameters = [0.0; 5];
        for (i, parameter) in parameters.iter_mut().enumerate().skip(1).take(3) {
            *parameter = locate(along(i as f64 / 4.0))?;
        }
        if after {
            (parameters[0], parameters[4]) = (run.to, far_end);
        } else {
            (parameters[0], parameters[4]) = (far_end, run.from);
        }
        // Near the common vertex the order may be wrong by the tolerance.
        let slack = |a: f64, b: f64| {
            run.advances(a, b) || curve.point(a).distance(curve.point(b)) <= 4.0 * self.chord
        };
        let ordered = parameters.windows(2).all(|pair| slack(pair[0], pair[1]));
        ordered.then_some(Run {
            from: parameters[0],
            to: parameters[4],
            start: other.start,
            end: other.end,
            length: other.length,
            ..*run
        })
    }

    /// Parameters where one run ends and the next one starts, and how well both
    /// curves meet there.
    fn intersect(&self, run: &Run, next: &Run, vertex: Point2) -> (f64, f64, Meeting) {
        let is_end = |t: f64| t == 0.0 || t == 1.0;
        match (self.curve(run), self.curve(next)) {
            (Some(a), Some(b)) => {
                if is_end(run.to) && is_end(next.from) {
                    return (run.to, next.from, Meeting::Joined);
                }
                if let Some((s, t, meeting)) = self.cross(a, b, (run.to, next.from), vertex) {
                    return (s, t, meeting);
                }
                let nearest = |curve: &Curve2, t: f64| {
                    if is_end(t) {
                        t
                    } else {
                        approach(curve, vertex, t)
                    }
                };
                let (s, t) = (nearest(a, run.to), nearest(b, next.from));
                let meets = a.point(s).distance(b.point(t)) <= self.snapped;
                let meeting = if meets {
                    Meeting::Unproven
                } else {
                    Meeting::Loose
                };
                (s, t, meeting)
            }
            (Some(a), None) => (approach(a, vertex, run.to), next.from, Meeting::Joined),
            (None, Some(b)) => (run.to, approach(b, vertex, next.from), Meeting::Joined),
            (None, None) => (run.to, next.from, Meeting::Joined),
        }
    }

    /// The crossing of two curves next to a vertex of their chords.
    ///
    /// Chords at most `ε` from their curves, which cross at an angle `α`, can
    /// displace the crossing by about `ε / sin α`. A result further away than that is
    /// another crossing, and is rejected. To be sure that the chords had the right
    /// topology, there must be no second crossing within that distance.
    fn cross(
        &self,
        a: &Curve2,
        b: &Curve2,
        near: (f64, f64),
        vertex: Point2,
    ) -> Option<(f64, f64, Meeting)> {
        let crossing = Crossing::near(a, b, near)?;
        let (s, t) = crossing.parameters;
        let displacement = a.point(s).distance(vertex);
        let meets = a.point(s).distance(b.point(t)) <= self.snapped * 1e-3;
        if !meets || displacement * crossing.sine > 4.0 * self.chord {
            return None;
        }
        let reach = displacement + 2.0 * self.chord / crossing.sine;
        let meeting = crossing.certify(a, b, reach);
        Some((s, t, meeting.map_or(Meeting::Unproven, Meeting::Proven)))
    }

    /// Cuts the curves at the ends of their runs.
    fn trim(&self, runs: &[Run]) -> Option<Path2> {
        let mut curves: Vec<Curve2> = Vec::with_capacity(runs.len());
        for run in runs {
            let Some(curve) = self.curve(run) else {
                curves.push(Line::new(run.start, run.end).into());
                continue;
            };
            if !run.advances(run.from, run.to) {
                continue; // Nothing is left between both intersections.
            }
            let part = curve.trim(run.from.min(run.to), run.from.max(run.to));
            curves.extend(part.map(|part| if run.forward { part } else { part.reversed() }));
        }
        Path2::new(self.closed(curves)?, self.chord).ok()
    }

    /// The curves of a loop with short sides where two of them do not meet, or `None` if one would have to be longer than
    /// the largest gap. What follows the boundary, such as a nozzle, cannot jump. Gaps of less than the tolerance stay.
    fn closed(&self, curves: Vec<Curve2>) -> Option<Vec<Curve2>> {
        let mut closed: Vec<Curve2> = Vec::with_capacity(curves.len());
        let starts: Vec<_> = curves.iter().map(Curve::start).collect();
        for (index, curve) in curves.into_iter().enumerate() {
            let side = Line::new(curve.end(), starts[(index + 1) % starts.len()]);
            closed.push(curve);
            let gap = side.start.distance(side.end);
            // Written so that a distance of NaN is rejected too.
            let is_small = gap <= self.max_gap();
            if !is_small {
                return None;
            }
            if gap > self.chord {
                closed.push(side.into());
            }
        }
        Some(closed)
    }
}

/// Adds the edges of the next run to a run.
fn extend(run: &mut Run, next: &Run) {
    *run = join(run, next);
}

/// Two consecutive runs on the same curve as one.
fn join(run: &Run, next: &Run) -> Run {
    Run {
        to: next.to,
        end: next.end,
        length: run.length + next.length,
        ..*run
    }
}

/// The signed area of a loop as it was on the grid.
///
/// # References
///
/// - [Shoelace formula](https://en.wikipedia.org/wiki/Shoelace_formula)
fn area(edges: &[Edge]) -> f64 {
    let double = |edge: &Edge| (edge.start - Point2::ORIGIN).cross(edge.end - Point2::ORIGIN);
    edges.iter().map(double).sum::<f64>() / 2.0
}

/// The loop as it was on the grid.
fn polygon(edges: &[Edge]) -> Path2 {
    let sides = edges.iter().map(|edge| Line::new(edge.start, edge.end));
    let mut curves: Vec<Curve2> = sides.map(Curve2::from).collect();
    curves.shrink_to_fit();
    Path2::new(curves, 0.0).expect("the edges of a loop are connected")
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use crate::boolean::FillRule;
    use crate::geometry::{Arc2, Curve, Line, Path2, Region2};
    use crate::primitives::{Point2, Tolerance};

    fn disc(x: f64, radius: f64) -> Region2 {
        let circle = Arc2::new(Point2::new(x, 0.0), radius, 0.3, TAU).unwrap();
        let path = Path2::new(vec![circle.into()], 0.0).unwrap();
        Region2::from_loops(&[path], FillRule::NonZero, &Tolerance::default())
            .unwrap()
            .region
    }

    /// The largest distance between consecutive curves of the boundary.
    fn widest_gap(region: &Region2) -> f64 {
        let loops = region.loops().map(|path| {
            let curves = path.curves();
            let pairs = curves.iter().zip(curves.iter().cycle().skip(1));
            pairs
                .map(|(a, b)| a.end().distance(b.start()))
                .fold(0.0, f64::max)
        });
        loops.fold(0.0, f64::max)
    }

    /// The outline goes from one circle to another in the form of an S, where they almost touch. Their crossing is not well
    /// defined there, and a program with a gap would be refused.
    #[test]
    fn curves_that_almost_touch_leave_no_gap() {
        let tolerance = Tolerance::default();
        for step in -100..100 {
            let depth = 2e-5 * f64::from(step);
            for (first, second) in [(0.354, 0.661), (0.7, 5.0), (9.0, 2.0)] {
                let far = first + second - depth;
                let corners = [(0.0, -first), (far, -first), (far, 0.0), (0.0, 0.0)];
                let corners = corners.map(|(x, y)| Point2::new(x, y));
                let side = |i: usize| Line::new(corners[i], corners[(i + 1) % 4]).into();
                let base = Path2::new((0..4).map(side).collect(), 0.0).unwrap();
                let base = Region2::from_loops(&[base], FillRule::NonZero, &tolerance);
                let round = base.unwrap().region.union(&disc(0.0, first), &tolerance);
                let cut = round.unwrap().region;
                let cut = cut.difference(&disc(far, second), &tolerance);
                let gap = widest_gap(&cut.unwrap().region);
                assert!(gap <= tolerance.chord, "{first} {second} {depth}: {gap} mm");
            }
        }
    }
}

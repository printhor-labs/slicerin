//! Sections of solids with planes.
//!
//! 1. The heights of all vertices above the plane are compared exactly with that of
//!    the section. A vertex on the plane counts as above it, so every triangle is
//!    either not cut or cut at exactly two edges.
//! 2. From a triangle that is cut, the section continues in its neighbour at the edge
//!    where it leaves. This gives closed loops without comparing coordinates.
//! 3. Where the surface has a gap, the loop stays open. Ends that are close are joined.
//! 4. Where the triangles know their exact surface, its curve with the plane replaces their lines.
//! 5. The loops become a region, so parts that overlap are united.
//!
//! # References
//!
//! - R. Minetto et al. (2017), *An optimal algorithm for 3D triangle mesh slicing*,
//!   [doi:10.1016/j.cad.2017.07.001](https://doi.org/10.1016/j.cad.2017.07.001)
//! - H. Edelsbrunner and E. P. Mücke (1990), *Simulation of simplicity: a technique to
//!   cope with degenerate cases in geometric algorithms*,
//!   [doi:10.1145/77635.77639](https://doi.org/10.1145/77635.77639)

use super::{Measured, Note, NoteKind, RegionError, Resolved};
use crate::geometry::{Curve2, Line, NO_SURFACE, Path2, Region2, Solid, Surface, Trace};
use crate::numeric::{Field, Formula, Interval, Rational, orientation_3d};
use crate::primitives::exact::Turned;
use crate::primitives::{Bounds2, Frame, Point2, Point3, Tolerance};
use crate::spatial::overlapping_pairs;
use crate::topology::{FillRule, ends};

/// Largest width, in grid steps, of an interval whose middle is used as the result.
const MAX_WIDTH: f64 = 1e-3;

/// A corner of a section, and the surface of the triangle that is cut after it.
#[derive(Debug, Clone, Copy)]
struct Corner {
    point: Point2,
    surface: u32,
}

impl Solid {
    /// The area where a plane cuts the solid, in the coordinates of the plane. The
    /// plane is the XY plane of `frame`.
    ///
    /// The curves of planes, cylinders, cones, balls and rings are exact, if the solid
    /// [knows them](crate::Mesh::surface) and they are lines, circles or ellipses. The others
    /// consist of the lines in which the triangles are cut.
    ///
    /// Where the plane contains a flat part of the surface, the result is the section
    /// just below it. So a cube has a section at its top, but none at its bottom.
    ///
    /// [`Resolved::notes`] has the places where the surface is not closed. If the
    /// surface has no gaps, neither has the section.
    ///
    /// ```
    /// use slicerin_kernel::{Frame, Point3, Solid, Tolerance, Vec3};
    ///
    /// let [o, x, y, z] = [[0.0; 3], [6.0, 0.0, 0.0], [0.0, 6.0, 0.0], [0.0, 0.0, 6.0]]
    ///     .map(|[x, y, z]| Point3::new(x, y, z));
    /// let triangles = [[o, y, x], [o, x, z], [x, y, z], [y, o, z]];
    /// let tolerance = Tolerance::default();
    /// let solid = Solid::from_triangles(&triangles, &tolerance).unwrap().solid;
    ///
    /// let plane = Frame::from_normal(Point3::new(0.0, 0.0, 2.0), Vec3::Z).unwrap();
    /// let section = solid.section(&plane, &tolerance).unwrap().region;
    /// assert!((section.area(1e-9) - 8.0).abs() < 1e-9);
    /// ```
    ///
    /// # References
    ///
    /// - [Cross section](https://en.wikipedia.org/wiki/Cross_section_(geometry))
    pub fn section(&self, frame: &Frame, tolerance: &Tolerance) -> Result<Resolved, RegionError> {
        let mut sections = self.sections(frame, vec![0.0], tolerance);
        sections.next().unwrap_or_else(|| Ok(Resolved::default()))
    }

    /// The sections with planes parallel to the XY plane of `frame`, at some heights
    /// above it in mm. Each is as in [`section`](Self::section), and is computed when
    /// the iterator reaches it.
    ///
    /// This is faster than cutting one by one, because each triangle is only visited
    /// for the planes that may cut it.
    ///
    /// # References
    ///
    /// - R. Minetto et al. (2017), *An optimal algorithm for 3D triangle mesh slicing*,
    ///   [doi:10.1016/j.cad.2017.07.001](https://doi.org/10.1016/j.cad.2017.07.001)
    pub fn sections<'a>(
        &'a self,
        frame: &Frame,
        heights: Vec<f64>,
        tolerance: &'a Tolerance,
    ) -> impl ExactSizeIterator<Item = Result<Resolved, RegionError>> + use<'a> {
        let mut cutter = Cutter::new(self, frame, &heights);
        let is_finite = [frame.origin.x, frame.origin.y, frame.origin.z]
            .iter()
            .all(|coordinate| coordinate.is_finite());
        heights.into_iter().enumerate().map(move |(index, height)| {
            tolerance.validate()?;
            if !(is_finite && height.is_finite()) {
                return Err(RegionError::InvalidHeight { height });
            }
            cutter.cut(index, height, tolerance)
        })
    }
}

/// Cuts a solid with several parallel planes.
struct Cutter<'a> {
    solid: &'a Solid,
    frame: Frame,
    /// Position of the planes: the opposite rotation as a quaternion, and the origin.
    placement: [f64; 7],
    /// The vertices in the coordinates of the frame.
    local: Vec<[Interval; 3]>,
    /// For each plane, the triangles that it may cut.
    candidates: Vec<Vec<u32>>,
    /// For each triangle, the last plane for which it was visited, counted from one.
    visited: Vec<usize>,
}

impl<'a> Cutter<'a> {
    fn new(solid: &'a Solid, frame: &Frame, heights: &[f64]) -> Self {
        let mesh = solid.mesh();
        let [w, x, y, z] = frame.rotation.inverse().quaternion();
        let origin = frame.origin;
        let placement = [w, x, y, z, origin.x, origin.y, origin.z];
        let to_local = |point: &Point3| Local::evaluate(&place(placement, *point));
        let local: Vec<[Interval; 3]> = mesh.vertices().iter().map(to_local).collect();

        let mut order: Vec<usize> = (0..heights.len()).collect();
        order.sort_by(|&a, &b| heights[a].total_cmp(&heights[b]));
        let mut candidates = vec![Vec::new(); heights.len()];
        for (number, triangle) in mesh.triangles().iter().enumerate() {
            let [a, b, c] = triangle.map(|vertex| local[vertex as usize][2]);
            let range = a.hull(b).hull(c);
            let first = order.partition_point(|&i| heights[i] < range.low());
            let reached = order[first..].iter();
            for &plane in reached.take_while(|&&i| heights[i] <= range.high()) {
                candidates[plane].push(number as u32);
            }
        }
        Self {
            solid,
            frame: *frame,
            placement,
            local,
            candidates,
            visited: vec![0; mesh.triangles().len()],
        }
    }

    fn cut(
        &mut self,
        plane: usize,
        height: f64,
        tolerance: &Tolerance,
    ) -> Result<Resolved, RegionError> {
        let edges = self.solid.mesh().edges();
        let triangles = std::mem::take(&mut self.candidates[plane]);
        let mut cuts: Vec<(usize, [usize; 2])> = Vec::with_capacity(triangles.len());
        for triangle in triangles {
            if let Some(cut) = self.crossed_edges(triangle as usize, height) {
                cuts.push((triangle as usize, cut));
            }
        }

        let precision = MAX_WIDTH * tolerance.grid;
        let (mut loops, mut open) = (Vec::new(), Vec::new());
        // Open lines start where no neighbour leads to. What remains are loops.
        let is_start = |cut: &&(usize, [usize; 2])| edges.twin(cut.1[0]).is_none();
        for &(start, _) in cuts.iter().filter(is_start).chain(&cuts) {
            let mut points = Vec::new();
            let mut next = Some(start);
            let mut last_edge = None;
            while let Some(triangle) = next.filter(|&t| self.visited[t] != plane + 1) {
                self.visited[triangle] = plane + 1;
                let Ok(found) = cuts.binary_search_by_key(&triangle, |cut| cut.0) else {
                    unreachable!("the neighbour at a cut edge is cut too");
                };
                let [enter, leave] = cuts[found].1;
                let surface = self.surface(triangle);
                if !self.is_flat(enter, surface) {
                    let point = self.crossing(enter, height, precision);
                    points.push(Corner { point, surface });
                }
                last_edge = Some(leave);
                next = edges.twin(leave).map(|twin| twin / 3);
            }
            match last_edge {
                Some(leave) if next.is_none() => {
                    let point = self.crossing(leave, height, precision);
                    let surface = NO_SURFACE;
                    points.push(Corner { point, surface });
                    open.push(points);
                }
                Some(_) => loops.push(points),
                None => {} // Visited before.
            }
        }

        let mut notes = Vec::new();
        loops.extend(join(open, tolerance.fit, &mut notes));
        let plane = Frame {
            origin: self.frame.to_world(Point3::new(0.0, 0.0, height)),
            ..self.frame
        };
        let paths = loops.iter().filter_map(|corners| {
            let exact = self.exact_path(corners, &plane, tolerance);
            exact.or_else(|| polygon(corners))
        });
        let paths: Vec<Path2> = paths.collect();
        let mut section = Region2::from_loops(&paths, FillRule::NonZero, tolerance)?;
        section.notes.extend(notes);
        Ok(section)
    }

    /// The half-edges where the section enters and leaves a triangle, with the
    /// material on its left, or `None` if the plane does not cut it.
    ///
    /// If the triangle runs counter-clockwise seen from outside, the section enters at
    /// the edge that goes down and leaves at the one that goes up.
    fn crossed_edges(&self, triangle: usize, height: f64) -> Option<[usize; 2]> {
        let vertices = self.solid.mesh().triangles()[triangle];
        let above = vertices.map(|vertex| self.is_above(vertex, height));
        let find = |from: bool| {
            let corner = (0..3).find(|&i| above[i] == from && above[(i + 1) % 3] != from);
            corner.map(|corner| 3 * triangle + corner)
        };
        Some([find(true)?, find(false)?])
    }

    fn surface(&self, triangle: usize) -> u32 {
        self.solid.mesh().surfaces().number(triangle)
    }

    /// Whether the triangles on both sides of an edge are in the same plane, so that the
    /// section has no corner there. This is common, because flat faces are divided into
    /// triangles. The first of them has the given surface.
    fn is_flat(&self, half_edge: usize, surface: u32) -> bool {
        let mesh = self.solid.mesh();
        let Some(twin) = mesh.edges().twin(half_edge) else {
            return false;
        };
        if self.surface(twin / 3) != surface {
            return false;
        }
        let point = |vertex: u32| {
            let point = mesh.vertices()[vertex as usize];
            [point.x, point.y, point.z]
        };
        let [a, b, c] = mesh.triangles()[half_edge / 3].map(point);
        let neighbour = mesh.triangles()[twin / 3];
        orientation_3d(a, b, c, point(neighbour[(twin + 2) % 3])).is_eq()
    }

    /// A loop with the exact curves of its surfaces, or `None` if there are none that are not
    /// straight.
    ///
    /// Corners on the same surface form a run, which becomes one curve. It ends where the
    /// curves of both surfaces meet. A run stays as it is if its surface has no such curve with
    /// the plane, or if a corner would move further than the triangles are from their surfaces.
    fn exact_path(
        &self,
        corners: &[Corner],
        plane: &Frame,
        tolerance: &Tolerance,
    ) -> Option<Path2> {
        let surfaces = self.solid.mesh().surfaces();
        let is_round = |corner: &Corner| {
            let surface = surfaces.at(corner.surface);
            surface.is_some_and(|surface| !matches!(surface, Surface::Plane(_) | Surface::Nurbs(_)))
        };
        if !corners.iter().any(is_round) {
            return None;
        }
        // A surface that several operations brought may have several numbers.
        let is_same = |a: u32, b: u32| {
            let both = || surfaces.at(a).zip(surfaces.at(b));
            a == b || both().is_some_and(|(a, b)| a.is_close(b, tolerance.grid))
        };
        let count = corners.len();
        let at = |index: usize| corners[index % count];
        let starts: Vec<usize> = (0..count)
            .filter(|&index| !is_same(at(index + count - 1).surface, at(index).surface))
            .collect();
        let is_whole = starts.is_empty();
        let starts = if is_whole { vec![0] } else { starts };
        // The points of each run, with the first one of the next.
        let mut runs: Vec<(Vec<Point2>, Option<Trace>)> = Vec::with_capacity(starts.len());
        for (place, &start) in starts.iter().enumerate() {
            let next = starts.get(place + 1).copied().unwrap_or(starts[0] + count);
            let points: Vec<Point2> = (start..=next).map(|index| at(index).point).collect();
            let surface = surfaces.at(at(start).surface);
            let trace = surface.and_then(|surface| exact_trace(surface, &points, plane, tolerance));
            runs.push((points, trace));
        }
        // Triangles of flat faces are exact already.
        let is_flat = |place: usize| !is_round(&at(starts[place]));
        let mut meetings: Vec<Point2> = Vec::with_capacity(runs.len());
        for place in 0..runs.len() {
            let previous = (place + runs.len() - 1) % runs.len();
            let corner = runs[place].0[0];
            let meeting = match (&runs[previous].1, &runs[place].1) {
                _ if is_whole => runs[0].1.and_then(|trace| trace.nearest(corner)),
                _ if is_flat(previous) && is_flat(place) => Some(corner),
                (None, None) => Some(corner),
                (Some(before), Some(after)) => before.meeting(after, corner),
                // The end of a line between triangles moves to the curve.
                (Some(trace), None) | (None, Some(trace)) => trace.nearest(corner),
            };
            let limit = CORNER_ERRORS * tolerance.fit;
            let meeting = meeting.filter(|meeting| meeting.distance(corner) <= limit);
            if meeting.is_none() {
                // Without an exact corner, the triangles are the better answer on both sides.
                (runs[previous].1, runs[place].1) = (None, None);
            }
            meetings.push(meeting.unwrap_or(corner));
        }

        let mut curves: Vec<Curve2> = Vec::new();
        for (place, (points, trace)) in runs.iter_mut().enumerate() {
            let last = points.len() - 1;
            points[0] = meetings[place];
            points[last] = meetings[(place + 1) % meetings.len()];
            let is_short = !is_whole && points[0].distance(points[last]) <= 2.0 * tolerance.grid;
            let curve = trace
                .filter(|_| !is_short)
                .and_then(|trace| trace.along(points));
            match curve {
                Some(curve) => curves.push(curve),
                None => {
                    let sides = points.windows(2).filter(|pair| pair[0] != pair[1]);
                    curves.extend(sides.map(|pair| Curve2::from(Line::new(pair[0], pair[1]))));
                }
            }
        }
        Path2::new(curves, tolerance.grid).ok()
    }

    /// Whether a vertex is above the plane or on it.
    fn is_above(&self, vertex: u32, height: f64) -> bool {
        let filtered = self.local[vertex as usize][2].compare(Interval::point(height));
        let order = filtered.unwrap_or_else(|| {
            let [_, _, z] = self.exact(vertex);
            z.minus(&Rational::exactly(height)).sign()
        });
        order.is_ge()
    }

    /// A vertex in the coordinates of the frame.
    fn exact(&self, vertex: u32) -> [Rational; 3] {
        let point = self.solid.mesh().vertices()[vertex as usize];
        Local::evaluate(&place(self.placement, point))
    }

    /// Where an edge crosses the plane, at most `precision` mm away from the exact point
    /// or as near as an `f64` can be. It is the same for both of its directions.
    fn crossing(&self, half_edge: usize, height: f64, precision: f64) -> Point2 {
        let [a, b] = ends(self.solid.mesh().triangles(), half_edge);
        let [a, b] = [a.min(b), a.max(b)];
        // An end on the plane is the crossing. Many edges may meet there, and must agree.
        for vertex in [a, b] {
            let [x, y, z] = self.local[vertex as usize];
            let precise = x.width() <= precision && y.width() <= precision;
            if precise && z.single() == Some(height) {
                return Point2::new(x.midpoint(), y.midpoint());
            }
        }
        let inputs = |[ax, ay, az]: [Interval; 3], [bx, by, bz]: [Interval; 3]| {
            [Interval::point(height), ax, ay, az, bx, by, bz]
        };
        let [x, y] = AtHeight::evaluate(&inputs(self.local[a as usize], self.local[b as usize]));
        if x.width() <= precision && y.width() <= precision {
            return Point2::new(x.midpoint(), y.midpoint());
        }
        let ([ax, ay, az], [bx, by, bz]) = (self.exact(a), self.exact(b));
        let exact = [Rational::exactly(height), ax, ay, az, bx, by, bz];
        let [x, y] = AtHeight::evaluate(&exact);
        Point2::new(x.to_f64(), y.to_f64())
    }
}

/// The inputs of [`Local`].
fn place<F: Field>([w, x, y, z, ox, oy, oz]: [f64; 7], point: Point3) -> [F; 10] {
    [w, x, y, z, ox, oy, oz, point.x, point.y, point.z].map(F::exactly)
}

/// `q (p - o) q* / (q q*)`: a point after moving the origin to `o` and turning.
struct Local;

impl Formula<10, 3> for Local {
    fn evaluate<F: Field>([w, i, j, k, ox, oy, oz, x, y, z]: &[F; 10]) -> [F; 3] {
        let [w, i, j, k] = [w, i, j, k].map(F::clone);
        Turned::evaluate(&[w, i, j, k, x.minus(ox), y.minus(oy), z.minus(oz)])
    }
}

/// X and Y of `a + t (b - a)`, with `t = (h - a_z) / (b_z - a_z)`.
struct AtHeight;

impl Formula<7, 2> for AtHeight {
    fn evaluate<F: Field>([height, ax, ay, az, bx, by, bz]: &[F; 7]) -> [F; 2] {
        let share = height.minus(az).over(&bz.minus(az));
        [(ax, bx), (ay, by)].map(|(a, b)| a.plus(&share.times(&b.minus(a))))
    }
}

/// How many times the error of a chord a corner may move to its exact place. Surfaces that meet at a
/// flat angle move it further than each of them is away.
const CORNER_ERRORS: f64 = 4.0;

/// The curve in which a plane cuts a surface, if some points of the section are as near to that
/// surface as triangles are.
fn exact_trace(
    surface: &Surface,
    points: &[Point2],
    plane: &Frame,
    tolerance: &Tolerance,
) -> Option<Trace> {
    let trace = surface.trace(plane, points[points.len() / 2])?;
    if matches!(surface, Surface::Plane(_)) {
        return Some(trace);
    }
    let is_near = |&point: &Point2| {
        let distance = surface.distance(plane.lift(point));
        distance <= 2.0 * tolerance.fit
    };
    points.iter().all(is_near).then_some(trace)
}

/// Joins the end of each open line with the start of a line at most `distance` away, the
/// nearest first, and returns those that become loops.
///
/// # References
///
/// - G. Barequet and M. Sharir (1995), *Filling gaps in the boundary of a polyhedron*,
///   [doi:10.1016/0167-8396(94)00011-G](https://doi.org/10.1016/0167-8396(94)00011-G)
fn join(mut lines: Vec<Vec<Corner>>, distance: f64, notes: &mut Vec<Note>) -> Vec<Vec<Corner>> {
    // The starts of all lines, and then their ends.
    let starts = lines.iter().map(|line| line[0].point);
    let points: Vec<Point2> = starts
        .chain(lines.iter().map(|line| line[line.len() - 1].point))
        .collect();
    let around = |&point: &Point2| {
        let bounds = Bounds2::from_point(point);
        // Slightly larger than needed, so that rounding loses no pair.
        bounds.expanded(0.51 * distance).unwrap_or(bounds)
    };
    let mut boxes: Vec<(Bounds2, usize)> = points.iter().map(around).zip(0..).collect();
    boxes.sort_by(|(a, _), (b, _)| a.min().x.total_cmp(&b.min().x));
    let (boxes, numbers): (Vec<Bounds2>, Vec<usize>) = boxes.into_iter().unzip();
    let mut pairs = Vec::new();
    overlapping_pairs(&boxes, |a, b| {
        // Starts come before ends.
        let (a, b) = (numbers[a], numbers[b]);
        let (start, end) = (a.min(b), a.max(b));
        let gap = points[start].distance(points[end]);
        if start < lines.len() && end >= lines.len() && gap <= distance {
            pairs.push((gap, end - lines.len(), start));
        }
    });
    pairs.sort_unstable_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));

    let mut after: Vec<Option<usize>> = vec![None; lines.len()];
    let mut has_previous = vec![false; lines.len()];
    for (gap, line, next) in pairs {
        if after[line].is_none() && !has_previous[next] {
            after[line] = Some(next);
            has_previous[next] = true;
            notes.push(Note {
                kind: NoteKind::ClosedGap,
                position: points[next],
                measured: Some(Measured {
                    value: gap,
                    limit: distance,
                }),
            });
        }
    }
    // Lines that nothing leads to stay open, with all that follow.
    let mut visited = vec![false; lines.len()];
    for start in (0..lines.len()).filter(|&line| !has_previous[line]) {
        let mut last = start;
        visited[start] = true;
        while let Some(next) = after[last] {
            last = next;
            visited[last] = true;
        }
        let ends = [points[start], points[lines.len() + last]];
        let measured = Some(Measured {
            value: ends[0].distance(ends[1]),
            limit: distance,
        });
        notes.extend(ends.map(|position| Note {
            kind: NoteKind::OpenBoundary,
            position,
            measured,
        }));
    }
    let mut loops = Vec::new();
    for start in 0..lines.len() {
        let mut points = Vec::new();
        let mut next = Some(start);
        while let Some(line) = next.filter(|&line| !visited[line]) {
            visited[line] = true;
            points.append(&mut lines[line]);
            next = after[line];
        }
        if !points.is_empty() {
            loops.push(points);
        }
    }
    loops
}

/// A closed path with straight sides, or `None` if it has no area for sure.
fn polygon(corners: &[Corner]) -> Option<Path2> {
    let points = corners.iter().map(|corner| corner.point);
    let next = points.clone().cycle().skip(1);
    let sides = points.zip(next).filter(|(start, end)| start != end);
    let lines: Vec<_> = sides
        .map(|(start, end)| Line::new(start, end).into())
        .collect();
    if lines.len() < 3 {
        return None;
    }
    Path2::new(lines, 0.0).ok()
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    /// Found with a random file: lines come in the order of the triangles, not from left to right.
    #[test]
    fn open_lines_are_joined_in_any_order() {
        let corners = [(9.0, 0.0), (9.0, 9.0), (0.0, 9.0), (0.0, 0.0)];
        let corners = corners.map(|(x, y)| Point2::new(x, y));
        // Each side ends shortly before the next one starts.
        let sides: Vec<Vec<Corner>> = (0..4)
            .map(|i| {
                let (from, to) = (corners[i], corners[(i + 1) % 4]);
                [from, from.lerp(to, 0.999)]
                    .map(|point| Corner {
                        point,
                        surface: NO_SURFACE,
                    })
                    .to_vec()
            })
            .collect();
        for first in 0..4 {
            let mut lines = sides.clone();
            lines.rotate_left(first);
            for lines in [lines.clone(), lines.into_iter().rev().collect()] {
                let mut notes = Vec::new();
                let loops = join(lines, 0.02, &mut notes);
                assert_eq!(loops.len(), 1, "{notes:?}");
                assert!(notes.iter().all(|note| note.kind == NoteKind::ClosedGap));
                assert_eq!(notes.len(), 4);
            }
        }
    }
}

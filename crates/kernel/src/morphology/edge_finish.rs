//! Rounded edges and chamfers.
//!
//! A ball rolls along the edge and touches both faces. What it cannot reach is removed from
//! an outer edge, or filled at an inner one. A chamfer is the same with a flat cut between the two
//! lines where a ball touches the faces.
//!
//! All edges of one kind are finished together with one closed tool:
//!
//! 1. Each edge has a profile across its middle: the arc between both faces, and three points
//!    slightly beyond them, so that the tool never ends exactly in a face.
//! 2. At its ends, the profile slides along the edge to a plane. Where two edges meet, it is
//!    the one that halves their angle, as in a mitre joint. Where an edge ends at a face, it is
//!    that face. Where three edges meet, a part of the ball lies between their profiles.
//! 3. Inner edges come first, because the outer ones then follow their round corners.
//!
//! # References
//!
//! - [Fillet](https://en.wikipedia.org/wiki/Fillet_(mechanics))
//! - [Chamfer](https://en.wikipedia.org/wiki/Chamfer)
//! - J. Vida, R. R. Martin and T. Várady (1994), *A survey of blending methods that use parametric
//!   surfaces*,
//!   [doi:10.1016/0010-4485(94)90023-X](https://doi.org/10.1016/0010-4485(94)90023-X)

use std::collections::BTreeMap;

use crate::distance::closest_of_triangle;
use crate::geometry::{Solid, SolidError};
use crate::primitives::{Point3, Tolerance, Vec3};
use crate::topology::ends;

/// Which side of an edge has the material.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeKind {
    /// It sticks out, like those of a box.
    Outer,
    /// It lies in a corner, like that between a wall and a floor.
    Inner,
}

/// Sharp edges one after another, without a sharp corner between them.
#[derive(Debug, Clone, PartialEq)]
pub struct SharpLine {
    /// Which side has the material.
    pub kind: EdgeKind,
    /// The corners. A closed line does not repeat the first one.
    pub points: Vec<Point3>,
    /// Whether the last corner is connected with the first one.
    pub is_closed: bool,
    /// The largest angle between the directions of both faces, in radians: half of π for the edges
    /// of a box.
    pub angle: f64,
}

/// What an edge becomes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Finish {
    /// Round, with a radius in mm.
    Round(f64),
    /// Flat, starting at a distance in mm from the edge on both faces.
    Chamfer(f64),
}

impl Solid {
    /// The edges where the direction of the surface changes by more than `sharp` radians.
    ///
    /// Faces so narrow that they only come from rounding do not count.
    pub fn sharp_lines(&self, sharp: f64, tolerance: &Tolerance) -> Vec<SharpLine> {
        let clean = self.simplified(10.0 * tolerance.grid, tolerance);
        let solid = clean.as_ref().unwrap_or(self); // An open surface stays as it is.
        let surface = Surface::new(solid, sharp);
        surface.lines().into_iter().map(|(line, _)| line).collect()
    }

    /// Rounds or chamfers the lines of [`sharp_lines`](Self::sharp_lines) that are chosen.
    /// `choose` is asked again for the outer edges after the inner ones are done.
    ///
    /// Round parts are at most `fit` away from the exact ones.
    pub fn finished(
        &self,
        finish: Finish,
        sharp: f64,
        choose: impl Fn(&SharpLine) -> bool,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        tolerance.validate()?;
        if !self.is_closed() {
            return Err(SolidError::Open);
        }
        let (Finish::Round(size) | Finish::Chamfer(size)) = finish;
        if size.is_nan() || size <= tolerance.grid {
            return Err(SolidError::Empty);
        }
        // Booleans leave points without a meaning in flat faces, and triangles so narrow that they have
        // no reliable direction.
        let cleaned = |solid: &Self| solid.simplified(10.0 * tolerance.grid, tolerance);
        let mut solid = cleaned(self)?;
        let mut is_changed = false;
        for kind in [EdgeKind::Inner, EdgeKind::Outer] {
            let surface = Surface::new(&solid, sharp);
            let lines = surface.lines().into_iter();
            let chosen = lines.filter(|(line, _)| line.kind == kind && choose(line));
            let edges: Vec<usize> = chosen.flat_map(|(_, edges)| edges).collect();
            if edges.is_empty() {
                continue;
            }
            is_changed = true;
            let tool = Tool::new(&surface, kind, finish, &edges, tolerance)?.surface()?;
            let tool = Self::from_triangles(&tool, tolerance)?.solid;
            solid = cleaned(&match kind {
                EdgeKind::Inner => solid.union(&tool, tolerance)?,
                EdgeKind::Outer => solid.difference(&tool, tolerance)?,
            })?;
        }
        if is_changed {
            Ok(solid)
        } else {
            Err(SolidError::NoEdges)
        }
    }
}

/// An edge between two faces.
struct Sharp {
    ends: [u32; 2],
    /// The triangles on its left and on its right, seen from outside.
    triangles: [usize; 2],
    kind: EdgeKind,
    angle: f64,
}

/// The surface of a solid, divided into faces by its sharp edges.
struct Surface<'a> {
    points: &'a [Point3],
    triangles: &'a [[u32; 3]],
    solid: &'a Solid,
    /// The directions of the triangles. Zero for those without area.
    normals: Vec<Vec3>,
    /// The face of each triangle.
    faces: Vec<usize>,
    /// The triangles at each vertex.
    around: Vec<Vec<usize>>,
    edges: Vec<Sharp>,
    /// The sharp edges at each vertex.
    sharp_at: Vec<Vec<usize>>,
    limit: f64,
}

impl<'a> Surface<'a> {
    fn new(solid: &'a Solid, limit: f64) -> Self {
        let mesh = solid.mesh();
        let (points, triangles) = (mesh.vertices(), mesh.triangles());
        let normals: Vec<Vec3> = mesh
            .corners()
            .map(|[a, b, c]| (b - a).cross(c - a).normalized().unwrap_or(Vec3::ZERO))
            .collect();
        let mut around = vec![Vec::new(); points.len()];
        for (index, triangle) in triangles.iter().enumerate() {
            triangle
                .iter()
                .for_each(|&vertex| around[vertex as usize].push(index));
        }
        let mut edges = Vec::new();
        let mut is_sharp = vec![false; 3 * triangles.len()];
        for half_edge in 0..3 * triangles.len() {
            let Some(twin) = mesh
                .edges()
                .twin(half_edge)
                .filter(|&twin| half_edge < twin)
            else {
                continue;
            };
            let sides = [half_edge / 3, twin / 3];
            let [first, second] = sides.map(|triangle| normals[triangle]);
            let angle = first.angle_to(second);
            if angle <= limit || first == Vec3::ZERO || second == Vec3::ZERO {
                continue;
            }
            let line = ends(triangles, half_edge);
            let [start, end] = line.map(|vertex| points[vertex as usize]);
            let bends_away = second.dot((end - start).cross(first)) > 0.0;
            is_sharp[half_edge] = true;
            is_sharp[twin] = true;
            edges.push(Sharp {
                ends: line,
                triangles: sides,
                kind: if bends_away {
                    EdgeKind::Outer
                } else {
                    EdgeKind::Inner
                },
                angle,
            });
        }
        let mut sharp_at = vec![Vec::new(); points.len()];
        for (index, edge) in edges.iter().enumerate() {
            edge.ends
                .iter()
                .for_each(|&vertex| sharp_at[vertex as usize].push(index));
        }

        // Triangles without a sharp edge in between belong to the same face.
        const NONE: usize = usize::MAX;
        let mut faces = vec![NONE; triangles.len()];
        let mut pending = Vec::new();
        for first in 0..triangles.len() {
            if faces[first] == NONE {
                faces[first] = first;
                pending.push(first);
            }
            while let Some(triangle) = pending.pop() {
                let smooth = (3 * triangle..3 * triangle + 3).filter(|&half| !is_sharp[half]);
                for twin in smooth.filter_map(|half| mesh.edges().twin(half)) {
                    if faces[twin / 3] == NONE {
                        faces[twin / 3] = first;
                        pending.push(twin / 3);
                    }
                }
            }
        }
        Self {
            points,
            triangles,
            solid,
            normals,
            faces,
            around,
            edges,
            sharp_at,
            limit,
        }
    }

    fn point(&self, vertex: u32) -> Point3 {
        self.points[vertex as usize]
    }

    fn corners(&self, triangle: usize) -> [Point3; 3] {
        self.triangles[triangle].map(|vertex| self.point(vertex))
    }

    /// The direction from a vertex along an edge.
    fn away(&self, edge: usize, vertex: u32) -> Vec3 {
        let other = self.other_end(edge, vertex);
        let direction = self.point(other) - self.point(vertex);
        direction.normalized().unwrap_or(Vec3::ZERO)
    }

    fn other_end(&self, edge: usize, vertex: u32) -> u32 {
        let [start, end] = self.edges[edge].ends;
        if start == vertex { end } else { start }
    }

    /// The edge that continues another one after a vertex.
    fn next(&self, edge: usize, vertex: u32) -> Option<usize> {
        let &[first, second] = self.sharp_at[vertex as usize].as_slice() else {
            return None;
        };
        let next = if first == edge { second } else { first };
        let turn = (-self.away(edge, vertex)).angle_to(self.away(next, vertex));
        let is_same = self.edges[edge].kind == self.edges[next].kind;
        (is_same && turn <= self.limit).then_some(next)
    }

    /// All lines, with the edges of each.
    fn lines(&self) -> Vec<(SharpLine, Vec<usize>)> {
        let mut visited = vec![false; self.edges.len()];
        let mut lines = Vec::new();
        for first in 0..self.edges.len() {
            if visited[first] {
                continue;
            }
            // Back to where the line starts, or around it.
            let (mut start, mut vertex) = (first, self.edges[first].ends[0]);
            while let Some(before) = self.next(start, vertex).filter(|&edge| edge != first) {
                vertex = self.other_end(before, vertex);
                start = before;
            }
            let is_closed = self.next(start, vertex).is_some();
            let (mut edges, mut points) = (Vec::new(), vec![self.point(vertex)]);
            let mut next = Some(start);
            while let Some(edge) = next.filter(|&edge| !visited[edge]) {
                visited[edge] = true;
                edges.push(edge);
                vertex = self.other_end(edge, vertex);
                points.push(self.point(vertex));
                next = self.next(edge, vertex);
            }
            if is_closed {
                points.pop();
            }
            let angles = edges.iter().map(|&edge| self.edges[edge].angle);
            let line = SharpLine {
                kind: self.edges[first].kind,
                points,
                is_closed,
                angle: angles.fold(0.0, f64::max),
            };
            lines.push((line, edges));
        }
        lines
    }

    /// The triangles of the face of `triangle` that come close to a point.
    fn patch(&self, triangle: usize, center: Point3, reach: f64) -> Vec<usize> {
        let mut found = vec![triangle];
        let mut next = 0;
        while let Some(&triangle) = found.get(next) {
            next += 1;
            for half_edge in 3 * triangle..3 * triangle + 3 {
                let twin = self.solid.mesh().edges().twin(half_edge);
                let Some(other) = twin.map(|twin| twin / 3) else {
                    continue;
                };
                if self.faces[other] == self.faces[triangle]
                    && !found.contains(&other)
                    && closest_of_triangle(center, self.corners(other)).distance(center) <= reach
                {
                    found.push(other);
                }
            }
        }
        found
    }
}

/// A cross section of the tool: the arc from the left face to the right one, and three points
/// outside of the solid that close it.
#[derive(Debug, Clone)]
struct Section {
    arc: Vec<Point3>,
    beyond_right: Point3,
    tip: Point3,
    beyond_left: Point3,
}

impl Section {
    fn points(&self) -> Vec<Point3> {
        let others = [self.beyond_right, self.tip, self.beyond_left];
        self.arc.iter().copied().chain(others).collect()
    }

    fn map(&self, place: impl Fn(Point3) -> Point3) -> Self {
        Self {
            arc: self.arc.iter().map(|&point| place(point)).collect(),
            beyond_right: place(self.beyond_right),
            tip: place(self.tip),
            beyond_left: place(self.beyond_left),
        }
    }

    /// The same as seen from the other end of the edge.
    fn reversed(&self) -> Self {
        Self {
            arc: self.arc.iter().rev().copied().collect(),
            beyond_right: self.beyond_left,
            tip: self.tip,
            beyond_left: self.beyond_right,
        }
    }

    fn middle(&self, other: &Self) -> Self {
        let pairs = self.arc.iter().zip(&other.arc);
        Self {
            arc: pairs.map(|(a, b)| a.midpoint(*b)).collect(),
            beyond_right: self.beyond_right.midpoint(other.beyond_right),
            tip: self.tip.midpoint(other.tip),
            beyond_left: self.beyond_left.midpoint(other.beyond_left),
        }
    }

    fn distance(&self, other: &Self) -> f64 {
        let pairs = self.arc.iter().zip(&other.arc);
        pairs.map(|(a, b)| a.distance(*b)).fold(0.0, f64::max)
    }
}

/// The ball at the middle of an edge.
struct Contact {
    center: Point3,
    radius: f64,
    /// The directions to the points where it touches the left and the right face.
    sides: [Vec3; 2],
}

/// Everything that is removed or added at the chosen edges.
struct Tool<'a> {
    surface: &'a Surface<'a>,
    edges: &'a [usize],
    contacts: BTreeMap<usize, Contact>,
    /// The chosen edges at each vertex.
    chosen_at: BTreeMap<u32, Vec<usize>>,
    /// The number of straight pieces of an arc.
    steps: u32,
    /// How far the tool goes beyond the faces.
    margin: f64,
    fit: f64,
    triangles: Vec<[Point3; 3]>,
}

/// The direction between two others, without a unit length if they are not perpendicular to it.
///
/// # References
///
/// - [Spherical linear interpolation](https://en.wikipedia.org/wiki/Spherical_linear_interpolation)
fn between([a, b]: [Vec3; 2], share: f64) -> Vec3 {
    let angle = a.angle_to(b);
    let mixed = a * libm::sin(angle * (1.0 - share)) + b * libm::sin(angle * share);
    mixed.normalized().unwrap_or(a)
}

/// The vector to where the planes with two normals meet that are one unit away.
fn to_corner([a, b]: [Vec3; 2]) -> Vec3 {
    (a + b) / (1.0 + a.dot(b))
}

/// Moves a point along a direction into a plane through `origin`.
fn slid(point: Point3, along: Vec3, origin: Point3, normal: Vec3) -> Point3 {
    point + along * ((origin - point).dot(normal) / along.dot(normal))
}

impl<'a> Tool<'a> {
    fn new(
        surface: &'a Surface<'a>,
        kind: EdgeKind,
        finish: Finish,
        edges: &'a [usize],
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        let mut contacts = BTreeMap::new();
        let mut chosen_at: BTreeMap<u32, Vec<usize>> = BTreeMap::new();
        for &edge in edges {
            let contact = Contact::new(surface, edge, kind, finish, tolerance.fit)?;
            contacts.insert(edge, contact);
            for vertex in surface.edges[edge].ends {
                chosen_at.entry(vertex).or_default().push(edge);
            }
        }
        let is_round = matches!(finish, Finish::Round(_));
        let steps = contacts.values().map(|contact| {
            let [left, right] = contact.sides;
            let most = 2.0 * libm::acos((1.0 - tolerance.fit / 2.0 / contact.radius).max(0.0));
            // Its pieces must not look like sharp edges themselves.
            let most = most.min(std::f64::consts::FRAC_PI_8);
            (left.angle_to(right) / most).ceil().max(1.0) as u32
        });
        Ok(Self {
            steps: if is_round {
                steps.max().unwrap_or(1)
            } else {
                1
            },
            surface,
            edges,
            contacts,
            chosen_at,
            margin: 2.0 * tolerance.fit,
            fit: tolerance.fit,
            triangles: Vec::new(),
        })
    }

    /// The surface of the tool.
    fn surface(mut self) -> Result<Vec<[Point3; 3]>, SolidError> {
        // The section at each end of each edge, in the direction of the edge.
        let mut sections: BTreeMap<(usize, u32), Section> = BTreeMap::new();
        let mut open: Vec<(usize, u32)> = Vec::new();
        for (vertex, edges) in self.chosen_at.clone() {
            let joined = match *edges.as_slice() {
                [first, second] => self.mitre(vertex, first, second),
                [first, second, third] => self.corner(vertex, [first, second, third]),
                _ => None,
            };
            if let Some(joined) = joined {
                let joined = joined.into_iter();
                sections.extend(joined.map(|(edge, section)| ((edge, vertex), section)));
                continue;
            }
            for &edge in &edges {
                let section = self.end(vertex, edge, edges.len() == 1)?;
                sections.insert((edge, vertex), section);
                open.push((edge, vertex));
            }
        }
        for &edge in self.edges {
            let [start, end] = self.surface.edges[edge].ends;
            let along = self.surface.away(edge, start);
            let [first, last] = [start, end].map(|vertex| sections[&(edge, vertex)].points());
            let count = first.len();
            // On the inner side of a bend, a very short edge may have nothing left. Then its
            // neighbours cross each other, which does no harm, unless they have nothing either.
            let room = |edge: usize| {
                let [start, end] = self.surface.edges[edge].ends;
                let along = self.surface.away(edge, start);
                let [first, last] = [start, end].map(|vertex| sections[&(edge, vertex)].points());
                let moves = first.iter().zip(&last).map(|(a, b)| (*b - *a).dot(along));
                moves.fold(f64::INFINITY, f64::min)
            };
            let mut total = room(edge);
            if total < 0.0 {
                let ends = [start, end].into_iter();
                let next = ends.flat_map(|vertex| self.chosen_at[&vertex].clone());
                total += next.filter(|&other| other != edge).map(room).sum::<f64>();
            }
            if total < -self.fit / 10.0 {
                return Err(SolidError::RadiusTooLarge {
                    at: self.surface.point(start),
                });
            }
            let center = first[count - 2]; // The tip sees all others.
            let areas = (0..count).map(|i| {
                let (a, b) = (first[i] - center, first[(i + 1) % count] - center);
                a.cross(b).dot(along)
            });
            let is_turned = areas.sum::<f64>() < 0.0;
            let mut add = |corners: [Point3; 3]| {
                let [a, b, c] = corners;
                self.triangles
                    .push(if is_turned { [a, c, b] } else { corners });
            };
            for i in 0..count {
                let j = (i + 1) % count;
                add([first[i], first[j], last[j]]);
                add([first[i], last[j], last[i]]);
            }
            for (points, vertex) in [(&first, start), (&last, end)] {
                if open.contains(&(edge, vertex)) {
                    let tip = points[count - 2];
                    for i in 0..count {
                        let (a, b) = (points[i], points[(i + 1) % count]);
                        let is_end = vertex == end;
                        add(if is_end { [tip, a, b] } else { [tip, b, a] });
                    }
                }
            }
        }
        let is_flat = |[a, b, c]: &[Point3; 3]| a == b || b == c || c == a;
        self.triangles.retain(|triangle| !is_flat(triangle));
        Ok(self.triangles)
    }

    /// The section of a ball between two faces, perpendicular to the edge.
    fn section(&self, center: Point3, radius: f64, sides: [Vec3; 2]) -> Section {
        let place = |step: u32| {
            let share = f64::from(step) / f64::from(self.steps);
            center + between(sides, share) * radius
        };
        let outer = radius + self.margin;
        Section {
            arc: (0..=self.steps).map(place).collect(),
            beyond_right: center + sides[1] * outer,
            tip: center + to_corner(sides) * outer,
            beyond_left: center + sides[0] * outer,
        }
    }

    /// The section of an edge, moved along it into a plane.
    fn section_in(&self, edge: usize, origin: Point3, normal: Vec3) -> Section {
        let Contact {
            center,
            radius,
            sides,
        } = self.contacts[&edge];
        let along = self.surface.away(edge, self.surface.edges[edge].ends[0]);
        let mut section = self.section(center, radius, sides);
        // Where a face is hollow, the edge is further out than the tangents.
        let outwards = to_corner(sides);
        let corner = self.surface.point(self.surface.edges[edge].ends[0]);
        let beyond = (corner - section.tip).dot(outwards) / outwards.norm_squared();
        if beyond > -self.margin {
            section.tip += outwards * (beyond + self.margin);
        }
        section.map(|point| slid(point, along, origin, normal))
    }

    /// The common section of two edges, half-way between their directions.
    ///
    /// # References
    ///
    /// - [Miter joint](https://en.wikipedia.org/wiki/Miter_joint)
    fn mitre(&self, vertex: u32, first: usize, second: usize) -> Option<Vec<(usize, Section)>> {
        let surface = self.surface;
        let point = surface.point(vertex);
        let arriving = -surface.away(first, vertex);
        let leaving = surface.away(second, vertex);
        if arriving.dot(leaving) < -0.5 {
            return None;
        }
        let normal = (arriving + leaving).normalized()?;
        // Both as seen by someone who comes along the first edge.
        let is_first_turned = surface.edges[first].ends[0] == vertex;
        let is_second_turned = surface.edges[second].ends[1] == vertex;
        let seen = |edge: usize, is_turned: bool| {
            let section = self.section_in(edge, point, normal);
            if is_turned {
                section.reversed()
            } else {
                section
            }
        };
        let a = seen(first, is_first_turned);
        let b = seen(second, is_second_turned);
        let distance = a.distance(&b);
        let radius = self.contacts[&first].radius;
        let exact = (0.05 * radius).max(2.0 * self.fit);
        if distance > exact.max(self.play([first, second], [is_first_turned, is_second_turned])) {
            return None;
        }
        let mut common = a.middle(&b);
        if distance > exact {
            // Between both, it must still be outside of the faces.
            let place = |point: Point3, away: Vec3| {
                let away = away - normal * away.dot(normal);
                away.normalized()
                    .map_or(point, |away| point + away * distance)
            };
            let [left, right] = self.sides_of(first, is_first_turned);
            common.beyond_left = place(common.beyond_left, left);
            common.beyond_right = place(common.beyond_right, right);
            common.tip = place(common.tip, left + right);
        }
        let turned = |is_turned: bool| {
            if is_turned {
                common.reversed()
            } else {
                common.clone()
            }
        };
        Some(vec![
            (first, turned(is_first_turned)),
            (second, turned(is_second_turned)),
        ])
    }

    /// The directions from the ball of an edge to its left and right face, seen along it or against it.
    fn sides_of(&self, edge: usize, is_turned: bool) -> [Vec3; 2] {
        let [left, right] = self.contacts[&edge].sides;
        if is_turned {
            [right, left]
        } else {
            [left, right]
        }
    }

    /// How far apart the sections of two edges may be because their faces are round ones that a file only has as
    /// flat pieces.
    ///
    /// A face that turns by `a` moves the points of contact by up to about `a · r / cos²(b / 2)`, if the
    /// normals of both faces differ by `b`. A sharp corner between two different faces gets no play.
    fn play(&self, edges: [usize; 2], is_turned: [bool; 2]) -> f64 {
        /// Both faces may turn, and the edge is not perpendicular to them.
        const SAFETY: f64 = 3.0;
        /// Two balls may touch the same flat piece, and still not be equally far from the edge. In radians.
        const LEAST: f64 = 0.02;
        let a = self.sides_of(edges[0], is_turned[0]);
        let b = self.sides_of(edges[1], is_turned[1]);
        let turn = a[0].angle_to(b[0]).max(a[1].angle_to(b[1]));
        if turn > self.surface.limit {
            return 0.0;
        }
        let steep = to_corner(a).norm_squared().max(to_corner(b).norm_squared());
        (SAFETY * turn + LEAST) * self.contacts[&edges[0]].radius * steep
    }

    /// The part of the ball at a corner with three faces, and the sections where the edges
    /// begin.
    fn corner(&mut self, vertex: u32, edges: [usize; 3]) -> Option<Vec<(usize, Section)>> {
        let surface = self.surface;
        let point = surface.point(vertex);
        // The direction of each face, from the two edges that it lies between.
        let mut faces: BTreeMap<usize, Vec<Vec3>> = BTreeMap::new();
        let mut radius = 0.0;
        for edge in edges {
            let contact = &self.contacts[&edge];
            radius += contact.radius / 3.0;
            for (side, triangle) in surface.edges[edge].triangles.into_iter().enumerate() {
                let face = faces.entry(surface.faces[triangle]).or_default();
                face.push(contact.sides[side]);
            }
        }
        let mut normals = BTreeMap::new();
        for (face, directions) in faces {
            let &[a, b] = directions.as_slice() else {
                return None;
            };
            if a.dot(b) < 0.98 {
                return None;
            }
            normals.insert(face, (a + b).normalized()?);
        }
        let all: Vec<Vec3> = normals.values().copied().collect();
        let all = <[Vec3; 3]>::try_from(all).ok()?;
        let center = point + Vec3::from_projections(all, [-radius; 3])?;
        let tip = point + Vec3::from_projections(all, [self.margin; 3])?;

        let mut sections = Vec::new();
        for edge in edges {
            let sides = surface.edges[edge]
                .triangles
                .map(|triangle| normals[&surface.faces[triangle]]);
            sections.push((edge, self.section(center, radius, sides)));
        }
        for normal in all {
            // The flat part beyond a face, between two edges.
            let start = center + normal * (radius + self.margin);
            let on_face = sections.iter().filter(|(_, section)| {
                let ends = [section.beyond_left, section.beyond_right];
                ends.iter().any(|end| end.is_close(start, self.fit / 10.0))
            });
            let tips: Vec<Point3> = on_face.map(|(_, section)| section.tip).collect();
            let &[a, b] = tips.as_slice() else {
                return None;
            };
            self.add_towards(normal, [start, a, tip]);
            self.add_towards(normal, [start, tip, b]);
        }
        self.add_ball(center, radius, all);
        Some(sections)
    }

    /// Adds a triangle that faces a direction.
    fn add_towards(&mut self, direction: Vec3, [a, b, c]: [Point3; 3]) {
        let is_turned = (b - a).cross(c - a).dot(direction) < 0.0;
        self.triangles
            .push(if is_turned { [a, c, b] } else { [a, b, c] });
    }

    /// The triangle of a ball between three directions, seen from inside.
    fn add_ball(&mut self, center: Point3, radius: f64, [a, b, c]: [Vec3; 3]) {
        let count = self.steps;
        let share = |step: u32| f64::from(step) / f64::from(count);
        let place = |i: u32, j: u32| {
            let k = count - i - j;
            let direction = match (i, j, k) {
                (0, _, _) => between([c, b], share(j)),
                (_, 0, _) => between([c, a], share(i)),
                (_, _, 0) => between([b, a], share(i)),
                _ => {
                    let angle = (a.angle_to(b) + b.angle_to(c) + c.angle_to(a)) / 3.0;
                    let weight = |step: u32| libm::sin(angle * share(step));
                    let mixed = a * weight(i) + b * weight(j) + c * weight(k);
                    mixed.normalized().unwrap_or(a)
                }
            };
            center + direction * radius
        };
        for i in 0..count {
            for j in 0..count - i {
                let (p, q, r) = (place(i, j), place(i + 1, j), place(i, j + 1));
                self.add_towards(center - p, [p, q, r]);
                if i + j + 1 < count {
                    self.add_towards(center - q, [q, place(i + 1, j + 1), r]);
                }
            }
        }
    }

    /// The section where the tool ends at a vertex.
    fn end(&self, vertex: u32, edge: usize, is_alone: bool) -> Result<Section, SolidError> {
        let surface = self.surface;
        let point = surface.point(vertex);
        let leaving = -surface.away(edge, vertex);
        let Sharp {
            triangles, kind, ..
        } = surface.edges[edge];
        let own = triangles.map(|triangle| surface.faces[triangle]);
        let others = surface.around[vertex as usize].iter().copied();
        let others = others.filter(|&triangle| !own.contains(&surface.faces[triangle]));
        let mut faces: BTreeMap<usize, Vec3> = BTreeMap::new();
        for triangle in others.filter(|&triangle| surface.normals[triangle] != Vec3::ZERO) {
            faces.insert(surface.faces[triangle], surface.normals[triangle]);
        }
        // Whether the line of the edge continues in the air.
        let is_free = !faces.is_empty() && faces.values().all(|n| n.dot(leaving) > 0.05);
        let is_outer = kind == EdgeKind::Outer;
        if !is_alone {
            // Outer edges may cross each other, because each only removes what is outside of
            // all balls. Others need a common shape.
            if !(is_outer && is_free) {
                return Err(SolidError::Corner { at: point });
            }
            let contact = &self.contacts[&edge];
            let reach = 2.0 * contact.radius * to_corner(contact.sides).norm();
            return Ok(self.section_in(edge, point + leaving * reach, leaving));
        }
        let single = faces.values().next().filter(|_| faces.len() == 1);
        let normal = single.filter(|normal| normal.dot(leaving).abs() > 0.2);
        let normal = normal.copied().unwrap_or(leaving);
        // Beyond the end, unless that would remove or add something there.
        let is_beyond = if is_outer {
            is_free
        } else {
            single.is_some_and(|normal| normal.dot(leaving) < 0.0)
        };
        let shift = if is_beyond { self.margin } else { 0.0 };
        Ok(self.section_in(edge, point + leaving * shift, normal))
    }
}

impl Contact {
    /// Finds the ball that touches both faces at the middle of an edge.
    ///
    /// For flat faces the first guess is exact. For curved ones, the faces are replaced by the
    /// planes at the closest points, again and again, which is Newton's method.
    ///
    /// # References
    ///
    /// - [Newton's method](https://en.wikipedia.org/wiki/Newton%27s_method)
    fn new(
        surface: &Surface,
        edge: usize,
        kind: EdgeKind,
        finish: Finish,
        fit: f64,
    ) -> Result<Self, SolidError> {
        let Sharp {
            ends, triangles, ..
        } = surface.edges[edge];
        let [start, end] = ends.map(|vertex| surface.point(vertex));
        let middle = start.midpoint(end);
        let too_large = SolidError::RadiusTooLarge { at: middle };
        let sign = if kind == EdgeKind::Outer { 1.0 } else { -1.0 };
        let mut sides = triangles.map(|triangle| surface.normals[triangle] * sign);
        let along = (end - start).normalized().ok_or(too_large)?;
        if sides[0].dot(sides[1]) < -0.99 {
            return Err(too_large);
        }
        let half = to_corner(sides);
        let radius = match finish {
            Finish::Round(radius) => radius,
            // The ball touches the faces at `radius · tan(angle / 2)` from the edge.
            Finish::Chamfer(distance) => distance / (half.norm_squared() - 1.0).max(0.0).sqrt(),
        };
        let mut center = middle - half * radius;
        let reach = 2.0 * radius * half.norm() + (end - start).norm();
        let patches = triangles.map(|triangle| surface.patch(triangle, middle, reach));
        let mut error = f64::INFINITY;
        for _ in 0..20 {
            let mut distances = [0.0; 2];
            for side in 0..2 {
                let feet = patches[side].iter().map(|&triangle| {
                    let foot = closest_of_triangle(center, surface.corners(triangle));
                    (foot.distance(center), foot, triangle)
                });
                let nearest = feet.min_by(|a, b| a.0.total_cmp(&b.0)).ok_or(too_large)?;
                let direction = (nearest.1 - center).normalized().ok_or(too_large)?;
                // At the border of a face, the ball no longer touches it but its edge.
                if direction.dot(surface.normals[nearest.2] * sign) < 0.9 {
                    return Err(too_large);
                }
                distances[side] = nearest.0 - radius;
                let across = direction - along * direction.dot(along);
                sides[side] = across.normalized().ok_or(too_large)?;
            }
            error = distances[0].abs().max(distances[1].abs());
            if error < 1e-9 {
                break;
            }
            let step = Vec3::from_projections(
                [sides[0], sides[1], along],
                [distances[0], distances[1], 0.0],
            );
            center += step.ok_or(too_large)?;
        }
        if error > fit {
            return Err(too_large);
        }
        Ok(Self {
            center,
            radius,
            sides,
        })
    }
}

//! Finding connected parts of a surface by a point on them: continuous surfaces, their borders, and
//! holes.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::{PI, TAU};

use super::patch::patched;
use super::reshape::Groups;
use crate::distance::{NearSurface, closest_of_triangle};
use crate::geometry::{Mesh, Solid, SolidError, Surface};
use crate::primitives::{Bounds3, Plane, Point3, Tolerance, Vec3};
use crate::topology::ends;

/// Half-edges, given by their numbers.
type Loop = Vec<usize>;

/// A connected part of the surface of a solid.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfacePatch {
    /// The numbers of its triangles in the mesh, sorted.
    pub triangles: Vec<usize>,
    /// Its area, in mm².
    pub area: f64,
    /// The middle of its area.
    pub center: Point3,
    /// The mean direction that it looks to, or `None` if it looks to all sides alike.
    pub normal: Option<Vec3>,
    /// The box around it.
    pub bounds: Bounds3,
    /// Whether all of it lies in one plane.
    pub is_flat: bool,
    /// The exact surface, if all its triangles share one.
    pub surface: Option<Surface>,
    /// The loops around it, the longest first. The last corner is connected with the first one.
    pub borders: Vec<Vec<Point3>>,
}

/// The kinds of holes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum HoleKind {
    /// It goes through the solid, and has at least two mouths.
    Through,
    /// It has one mouth: a pocket.
    Blind,
    /// It is closed on all sides, inside of the solid.
    Cavity,
    /// Some of the surface is missing there, so that the solid is not closed.
    Opening,
}

/// A hole of a solid, or in its surface.
#[derive(Debug, Clone, PartialEq)]
pub struct Hole {
    /// What kind it is.
    pub kind: HoleKind,
    /// The numbers of the triangles of its walls in the mesh, sorted. An opening has none, and neither has
    /// a window or a door, whose walls belong to surfaces that go on.
    pub triangles: Vec<usize>,
    /// The borders of its mouths, or that of the opening. The last corner is connected with the first
    /// one.
    pub mouths: Vec<Vec<Point3>>,
    /// The volume that fills it, in mm³. An opening has none. If a mouth is not flat, it is not exact.
    pub volume: f64,
    /// The box around it.
    pub bounds: Bounds3,
    /// The half-edges of the solid at the mouths, on the side of the walls, or at the opening.
    pub(super) borders: Vec<Loop>,
    /// A closed surface that fills a window or a door and reaches a little into the wall around it. Empty for
    /// other holes.
    pub(super) filling: Vec<[Point3; 3]>,
}

impl Hole {
    /// The distance from a point to its walls and mouths.
    pub fn distance(&self, solid: &Solid, point: Point3) -> f64 {
        let mesh = solid.mesh();
        let place = |vertex: u32| mesh.vertices()[vertex as usize];
        let walls = self.triangles.iter();
        let walls = walls.map(|&triangle| mesh.triangles()[triangle].map(place));
        let mouths = self.mouths.iter().flat_map(|mouth| fan(mouth));
        let corners = walls.chain(mouths);
        let distances = corners.map(|corners| closest_of_triangle(point, corners).distance(point));
        distances.fold(f64::INFINITY, f64::min)
    }
}

/// Triangles from the middle of a loop to its sides.
pub(super) fn fan(points: &[Point3]) -> impl Iterator<Item = [Point3; 3]> + '_ {
    let middle = middle(points);
    let next = points.iter().cycle().skip(1);
    let sides = points.iter().zip(next);
    sides.map(move |(&a, &b)| [a, b, middle])
}

/// Twice the area.
fn size([a, b, c]: &[Point3; 3]) -> f64 {
    (*b - *a).cross(*c - *a).norm()
}

pub(super) fn middle(points: &[Point3]) -> Point3 {
    let sum = points.iter().map(|&point| point - Point3::ORIGIN);
    Point3::ORIGIN + sum.fold(Vec3::ZERO, |a, b| a + b) * (1.0 / points.len().max(1) as f64)
}

fn length(points: &[Point3]) -> f64 {
    let next = points.iter().cycle().skip(1);
    points.iter().zip(next).map(|(a, b)| a.distance(*b)).sum()
}

/// What the search needs to know about the triangles.
pub(super) struct Shape<'a> {
    pub(super) mesh: &'a Mesh,
    /// The normals, or `None` for triangles so narrow that they have no reliable one.
    pub(super) normals: Vec<Option<Vec3>>,
    pub(super) tolerance: Tolerance,
}

impl<'a> Shape<'a> {
    pub(super) fn new(mesh: &'a Mesh, tolerance: &Tolerance) -> Self {
        let normals = mesh.corners().map(|[a, b, c]| {
            let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
            let double = (b - a).cross(c - a);
            let is_needle = double.norm() <= 10.0 * tolerance.grid * longest;
            double.normalized().filter(|_| !is_needle)
        });
        Self {
            mesh,
            normals: normals.collect(),
            tolerance: *tolerance,
        }
    }

    pub(super) fn corners(&self, triangle: usize) -> [Point3; 3] {
        let place = |vertex: u32| self.mesh.vertices()[vertex as usize];
        self.mesh.triangles()[triangle].map(place)
    }

    /// Adds neighbours to a triangle as long as `is_same` accepts them. It gets the direction on this
    /// side and the number of the new triangle. A triangle without a direction takes that of the
    /// neighbour from which it was reached.
    fn grown(
        &self,
        seed: usize,
        is_taken: &mut [bool],
        is_same: impl Fn(Option<Vec3>, usize) -> bool,
    ) -> Vec<usize> {
        let mut found = vec![seed];
        let mut pending = vec![(seed, self.normals[seed])];
        is_taken[seed] = true;
        while let Some((triangle, direction)) = pending.pop() {
            for half_edge in 3 * triangle..3 * triangle + 3 {
                let twin = self.mesh.edges().twin(half_edge).map(|twin| twin / 3);
                let twin = twin.filter(|&twin| !is_taken[twin] && is_same(direction, twin));
                if let Some(twin) = twin {
                    is_taken[twin] = true;
                    found.push(twin);
                    pending.push((twin, self.normals[twin].or(direction)));
                }
            }
        }
        found.sort_unstable();
        found
    }

    /// A surface whose direction changes by at most `angle` from triangle to triangle, and by at most
    /// `limit` from the first one.
    pub(super) fn smooth(
        &self,
        seed: usize,
        angle: f64,
        limit: f64,
        is_taken: &mut [bool],
    ) -> Vec<usize> {
        let first = self.normals[seed];
        self.grown(seed, is_taken, |direction, other| {
            let is_near = |from: Option<Vec3>, most: f64| match (from, self.normals[other]) {
                (Some(from), Some(to)) => libm::atan2(from.cross(to).norm(), from.dot(to)) <= most,
                _ => true,
            };
            is_near(direction, angle) && is_near(first, limit)
        })
    }

    /// The numbers of the flat areas of all triangles, the largest triangles first, and their normals.
    fn flat_areas(&self) -> (Vec<usize>, Vec<Option<Vec3>>) {
        let mut order: Vec<(usize, f64)> = (0..self.normals.len())
            .map(|triangle| {
                let [a, b, c] = self.corners(triangle);
                (triangle, (b - a).cross(c - a).norm())
            })
            .collect();
        order.sort_by(|a, b| b.1.total_cmp(&a.1));
        let mut is_taken = vec![false; order.len()];
        let mut numbers = vec![0; order.len()];
        let mut directions = Vec::new();
        for (seed, _) in order {
            if is_taken[seed] {
                continue;
            }
            let normal = self.normals[seed];
            let plane = normal.and_then(|normal| Plane::from_normal(self.corners(seed)[0], normal));
            let found = self.grown(seed, &mut is_taken, |_, other| {
                plane.is_some_and(|plane| self.is_in(plane, other))
            });
            for triangle in found {
                numbers[triangle] = directions.len();
            }
            directions.push(normal);
        }
        (numbers, directions)
    }

    /// Whether a triangle lies in a plane and looks to the same side.
    fn is_in(&self, plane: Plane, triangle: usize) -> bool {
        let limit = 0.1 * self.tolerance.fit;
        let is_same = |normal: Vec3| normal.dot(plane.normal()) > 0.0;
        self.normals[triangle].is_none_or(is_same)
            && self
                .corners(triangle)
                .iter()
                .all(|&corner| plane.signed_distance(corner).abs() <= limit)
    }

    /// The loops of half-edges at which the number of the triangles changes, or the surface ends. The
    /// triangles are on their left.
    ///
    /// At the end of a side, the triangles around the corner are followed as long as they have the same
    /// number.
    pub(super) fn borders(&self, numbers: &[usize]) -> Vec<Loop> {
        self.borders_from(numbers, 0..3 * numbers.len())
    }

    /// The same for the loops that start at some half-edges.
    fn borders_from(&self, numbers: &[usize], starts: impl Iterator<Item = usize>) -> Vec<Loop> {
        let edges = self.mesh.edges();
        let next = |half_edge: usize| half_edge - half_edge % 3 + (half_edge + 1) % 3;
        let inner = |half_edge: usize| {
            let twin = edges.twin(half_edge);
            twin.filter(|twin| numbers[twin / 3] == numbers[half_edge / 3])
        };
        let mut is_visited = vec![false; 3 * numbers.len()];
        let mut loops = Vec::new();
        for start in starts {
            let mut run = Vec::new();
            let mut current = start;
            while !is_visited[current] && inner(current).is_none() {
                is_visited[current] = true;
                run.push(current);
                current = next(current);
                while let Some(twin) = inner(current) {
                    current = next(twin);
                }
            }
            if !run.is_empty() {
                loops.push(run);
            }
        }
        loops
    }

    fn points(&self, border: &[usize]) -> Vec<Point3> {
        let start = |&half_edge: &usize| {
            let [start, _] = ends(self.mesh.triangles(), half_edge);
            self.mesh.vertices()[start as usize]
        };
        border.iter().map(start).collect()
    }

    /// The volume behind some triangles whose borders are closed with a fan each. It is positive if the
    /// triangles look out of it.
    fn volume(&self, triangles: &[usize], borders: &[Vec<Point3>]) -> f64 {
        let Some(&first) = triangles.first() else {
            return 0.0;
        };
        let origin = self.corners(first)[0];
        let signed = |corners: [Point3; 3]| {
            let [a, b, c] = corners.map(|corner| corner - origin);
            a.dot(b.cross(c)) / 6.0
        };
        let walls = triangles.iter().map(|&t| signed(self.corners(t)));
        let caps = borders.iter().flat_map(|border| fan(border));
        // The sides of a fan run in the other direction.
        walls.sum::<f64>() - caps.map(signed).sum::<f64>()
    }

    /// Whether triangles look to all sides around an axis: no gap between their directions is half a turn.
    fn goes_around(&self, triangles: &[usize], axis: Vec3) -> bool {
        let normals = triangles.iter().filter_map(|&t| self.normals[t]);
        let flat = normals.filter_map(|normal| (normal - axis * normal.dot(axis)).normalized());
        let flat: Vec<Vec3> = flat.collect();
        let Some(&first) = flat.first() else {
            return false;
        };
        let second = axis.cross(first);
        let turns = flat
            .iter()
            .map(|normal| libm::atan2(normal.dot(second), normal.dot(first)));
        let mut turns: Vec<f64> = turns.collect();
        turns.sort_by(f64::total_cmp);
        let last = turns[0] + TAU;
        let next = turns.iter().skip(1).chain([&last]);
        turns.iter().zip(next).all(|(a, b)| b - a < PI - 1e-3)
    }

    fn patch(&self, triangles: Vec<usize>) -> Option<SurfacePatch> {
        let mut numbers = vec![0; self.normals.len()];
        for &triangle in &triangles {
            numbers[triangle] = 1;
        }
        let borders = self.borders(&numbers).into_iter();
        let borders = borders.filter(|border| numbers[border[0] / 3] == 1);
        let mut borders: Vec<_> = borders.map(|border| self.points(&border)).collect();
        borders.sort_by(|a, b| length(b).total_cmp(&length(a)));
        let (mut area, mut sum, mut weighted) = (0.0, Vec3::ZERO, Vec3::ZERO);
        for &triangle in &triangles {
            let corners = self.corners(triangle);
            let [a, b, c] = corners;
            let double = (b - a).cross(c - a);
            area += double.norm() / 2.0;
            sum += double;
            weighted += (middle(&corners) - Point3::ORIGIN) * (double.norm() / 2.0);
        }
        let corners = triangles.iter().flat_map(|&t| self.corners(t));
        let bounds = Bounds3::from_points(corners)?;
        let center = if area > 0.0 {
            Point3::ORIGIN + weighted * (1.0 / area)
        } else {
            bounds.center()
        };
        let normal = sum.normalized().filter(|_| sum.norm() > 1e-3 * area);
        let plane = normal.and_then(|normal| Plane::from_normal(center, normal));
        let is_flat = plane.is_some_and(|plane| triangles.iter().all(|&t| self.is_in(plane, t)));
        let first = self.mesh.surface(*triangles.first()?);
        let mut others = triangles.iter();
        let is_exact = others.all(|&triangle| self.mesh.surface(triangle) == first);
        Some(SurfacePatch {
            surface: first.filter(|_| is_exact).cloned(),
            triangles,
            area,
            center,
            normal,
            bounds,
            is_flat,
            borders,
        })
    }

    /// The hole with these walls.
    fn hole(&self, walls: Vec<usize>) -> Option<Hole> {
        let mut numbers = vec![0; self.normals.len()];
        for &triangle in &walls {
            numbers[triangle] = 1;
        }
        let own = walls.iter().flat_map(|&t| 3 * t..3 * t + 3);
        let borders = self.borders_from(&numbers, own);
        let mouths: Vec<_> = borders.iter().map(|border| self.points(border)).collect();
        let corners = walls.iter().flat_map(|&t| self.corners(t));
        Some(Hole {
            kind: match mouths.len() {
                0 => HoleKind::Cavity,
                1 => HoleKind::Blind,
                _ => HoleKind::Through,
            },
            volume: -self.volume(&walls, &mouths),
            bounds: Bounds3::from_points(corners)?,
            triangles: walls,
            mouths,
            borders,
            filling: Vec::new(),
        })
    }

    /// The holes whose mouths are borders inside of flat areas.
    ///
    /// A border inside of a flat area runs clockwise. These borders divide the surface into pieces. With
    /// flat covers, the piece of a hole surrounds a volume that is outside of the solid, and that of
    /// something that stands on the area one that is inside. Pieces of holes that touch, such as those
    /// of a counterbore, are one hole, and so is what stands in them.
    fn holes_in_flat_areas(&self) -> Vec<Vec<usize>> {
        let (numbers, normals) = self.flat_areas();
        let mut is_mouth = vec![false; 3 * numbers.len()];
        for border in self.borders(&numbers) {
            let points = self.points(&border);
            let around = fan(&points).map(|[a, b, middle]| (a - middle).cross(b - middle));
            let around = around.fold(Vec3::ZERO, |a, b| a + b);
            let normal = normals[numbers[border[0] / 3]];
            if normal.is_some_and(|normal| normal.dot(around) < 0.0) {
                border
                    .iter()
                    .for_each(|&half_edge| is_mouth[half_edge] = true);
            }
        }
        let edges = self.mesh.edges();
        let is_crossed = |half_edge: usize| {
            let twin = edges.twin(half_edge);
            !is_mouth[half_edge] && twin.is_none_or(|twin| !is_mouth[twin])
        };
        let pieces = edges.component_numbers(is_crossed);
        let count = pieces.iter().max().map_or(0, |last| last + 1);
        let mut members = vec![Vec::new(); count];
        for (triangle, &piece) in pieces.iter().enumerate() {
            members[piece].push(triangle);
        }
        let mut borders = vec![Vec::new(); count];
        for border in self.borders(&pieces) {
            borders[pieces[border[0] / 3]].push(self.points(&border));
        }
        let is_hole: Vec<bool> = members
            .iter()
            .zip(&borders)
            .map(|(members, borders)| self.is_hollow(self.volume(members, borders)))
            .collect();
        // Something that stands in a hole starts at borders of the hole, and only has holes itself.
        let mut stands = vec![false; count];
        let mut is_outside = vec![false; count];
        let mut neighbours = Vec::new();
        for (half_edge, _) in is_mouth.iter().enumerate().filter(|(_, is)| **is) {
            if let Some(twin) = edges.twin(half_edge) {
                // The area with the border, and what is beyond it.
                let [from, to] = [half_edge, twin].map(|half_edge| pieces[half_edge / 3]);
                neighbours.push([from, to]);
                stands[to] |= is_hole[from];
                is_outside[to] |= !is_hole[from];
                is_outside[from] |= !is_hole[to];
            }
        }
        let is_part = |piece: usize| is_hole[piece] || (stands[piece] && !is_outside[piece]);
        let mut groups = Groups::new(count);
        for sides in neighbours {
            if sides.iter().all(|&side| is_part(side)) {
                groups.join(sides[0], sides[1]);
            }
        }
        let mut holes = vec![Vec::new(); count];
        for (piece, members) in members.into_iter().enumerate() {
            if is_part(piece) {
                holes[groups.find(piece)].extend(members);
            }
        }
        holes.retain(|hole| !hole.is_empty());
        holes
    }

    /// Whether a volume is outside of the solid, and more than rounding.
    fn is_hollow(&self, volume: f64) -> bool {
        let fit = self.tolerance.fit;
        volume < -(fit * fit * fit)
    }

    /// The holes that start in a round surface, such as one across a pin.
    ///
    /// Without that surface, the rest falls apart, and the piece of a hole surrounds a volume that is
    /// outside of the solid.
    fn holes_in_round_areas(&self, found: &[Vec<usize>]) -> Vec<Vec<usize>> {
        /// Surfaces with less area than others are left out after so many.
        const MOST: usize = 64;
        const KNOWN: usize = usize::MAX;
        let count = self.normals.len();
        let mut is_taken = vec![false; count];
        found.iter().flatten().for_each(|&t| is_taken[t] = true);
        // Each triangle belongs to one continuous area, or to a hole that is known.
        let mut numbers = vec![KNOWN; count];
        let mut members: Vec<Vec<usize>> = Vec::new();
        let mut round = Vec::new();
        for seed in 0..count {
            if is_taken[seed] {
                continue;
            }
            let area = self.smooth(seed, SMOOTH, f64::INFINITY, &mut is_taken);
            area.iter().for_each(|&t| numbers[t] = members.len());
            let plane = self.normals[area[0]]
                .and_then(|normal| Plane::from_normal(self.corners(area[0])[0], normal));
            let is_flat = plane.is_none_or(|plane| area.iter().all(|&t| self.is_in(plane, t)));
            if !is_flat {
                let sizes = area.iter().map(|&t| size(&self.corners(t)));
                round.push((sizes.sum::<f64>(), members.len()));
            }
            members.push(area);
        }
        round.sort_by(|a, b| b.0.total_cmp(&a.0));
        // Which areas are next to each other, and which are next to a known hole.
        let mut neighbours: Vec<Vec<usize>> = vec![Vec::new(); members.len()];
        let mut is_known = vec![false; members.len()];
        for (half_edge, &own) in numbers
            .iter()
            .enumerate()
            .flat_map(|(t, own)| [(3 * t, own), (3 * t + 1, own), (3 * t + 2, own)])
        {
            let twin = self
                .mesh
                .edges()
                .twin(half_edge)
                .map(|twin| numbers[twin / 3]);
            match twin {
                Some(other) if own != KNOWN && other != own => {
                    if other == KNOWN {
                        is_known[own] = true;
                    } else {
                        neighbours[own].push(other);
                    }
                }
                _ => {}
            }
        }
        for others in &mut neighbours {
            others.sort_unstable();
            others.dedup();
        }
        let mut holes = Vec::new();
        for (_, area) in round.into_iter().take(MOST) {
            let mut is_done = vec![false; members.len()];
            is_done[area] = true;
            for &seed in &neighbours[area] {
                if is_done[seed] {
                    continue;
                }
                is_done[seed] = true;
                let mut piece = vec![seed];
                let mut next = 0;
                while next < piece.len() {
                    for &other in &neighbours[piece[next]] {
                        if !is_done[other] {
                            is_done[other] = true;
                            piece.push(other);
                        }
                    }
                    next += 1;
                }
                if piece.iter().any(|&area| is_known[area]) {
                    continue;
                }
                let mut walls: Vec<usize> =
                    piece.iter().flat_map(|&a| members[a].clone()).collect();
                walls.sort_unstable();
                let hole = self.hole(walls);
                if let Some(hole) = hole.filter(|hole| self.is_hollow(-hole.volume)) {
                    piece.iter().for_each(|&area| is_known[area] = true);
                    holes.push(hole.triangles);
                }
            }
        }
        holes
    }
}

/// Moves the first `walls` triangles of a closed surface inwards by `distance` mm, and keeps the others in
/// their planes.
///
/// The move `d` of a corner solves `n · d = −distance` for the normals `n` of the walls around it, and
/// `n · d = 0` for the others. Projecting it on each of these planes in turn, from zero, gives the shortest
/// solution.
///
/// # References
///
/// - [Kaczmarz method](https://en.wikipedia.org/wiki/Kaczmarz_method)
fn move_walls(surface: &mut [[Point3; 3]], walls: usize, distance: f64) {
    const ROUNDS: usize = 400;
    let key = |point: Point3| [point.x, point.y, point.z].map(f64::to_bits);
    let mut planes: BTreeMap<[u64; 3], Vec<(Vec3, f64)>> = BTreeMap::new();
    for (index, &[a, b, c]) in surface.iter().enumerate() {
        let Some(normal) = (b - a).cross(c - a).normalized() else {
            continue;
        };
        let wanted = if index < walls { -distance } else { 0.0 };
        for corner in [a, b, c] {
            let planes = planes.entry(key(corner)).or_default();
            let is_same =
                |(other, same): &(Vec3, f64)| *same == wanted && (*other - normal).norm() < 1e-9;
            if !planes.iter().any(is_same) {
                planes.push((normal, wanted));
            }
        }
    }
    let moves = planes.into_iter().map(|(key, planes)| {
        let mut shift = Vec3::ZERO;
        for _ in 0..ROUNDS {
            let mut change = 0.0_f64;
            for &(normal, wanted) in &planes {
                let missing = wanted - normal.dot(shift);
                shift += normal * missing;
                change = change.max(missing.abs());
            }
            if change < 1e-9 * distance {
                break;
            }
        }
        (key, shift)
    });
    let moves: BTreeMap<[u64; 3], Vec3> = moves.collect();
    for corner in surface.iter_mut().flatten() {
        if let Some(&shift) = moves.get(&key(*corner)) {
            *corner += shift;
        }
    }
}

/// The angle up to which neighbouring triangles belong to one round surface, in radians.
pub(super) const SMOOTH: f64 = 0.6;

impl Solid {
    /// The number of the triangle that is nearest to a point.
    pub fn nearest_triangle(&self, point: Point3) -> usize {
        let distances = self.mesh().corners().enumerate();
        let distances = distances.map(|(index, corners)| {
            let nearest = closest_of_triangle(point, corners);
            (index, nearest.distance(point))
        });
        let nearest = distances.min_by(|a, b| a.1.total_cmp(&b.1));
        nearest.map_or(0, |(index, _)| index)
    }

    /// The continuous surface around the triangle nearest to a point. From each triangle to the next
    /// one, its direction changes by at most `angle` radians, and nowhere by more than `limit` radians
    /// from that at the point.
    ///
    /// The time grows with the number of triangles.
    ///
    /// # References
    ///
    /// - [Region growing](https://en.wikipedia.org/wiki/Region_growing)
    pub fn patch_at(
        &self,
        point: Point3,
        angle: f64,
        limit: f64,
        tolerance: &Tolerance,
    ) -> Option<SurfacePatch> {
        let shape = Shape::new(self.mesh(), tolerance);
        let mut is_taken = vec![false; shape.normals.len()];
        shape.patch(shape.smooth(self.nearest_triangle(point), angle, limit, &mut is_taken))
    }

    /// The loop nearest to a point among the borders of the continuous surface around it, as in
    /// [`patch_at`](Self::patch_at). `None` if the surface has no border.
    pub fn loop_at(&self, point: Point3, angle: f64, tolerance: &Tolerance) -> Option<Vec<Point3>> {
        let patch = self.patch_at(point, angle, f64::INFINITY, tolerance)?;
        let distance = |border: &Vec<Point3>| {
            let next = border.iter().cycle().skip(1);
            let sides = border.iter().zip(next);
            let distances = sides.map(|(&a, &b)| closest_of_triangle(point, [a, b, b]));
            distances
                .map(|near| near.distance(point))
                .fold(f64::INFINITY, f64::min)
        };
        let borders = patch.borders.into_iter();
        borders.min_by(|a, b| distance(a).total_cmp(&distance(b)))
    }

    /// The faces that go once around the solid through a point, such as the four sides of a box. They are
    /// all at a right angle to one direction, and the edge nearest to the point is parallel to it, so
    /// that the ring crosses this edge. `None` if no such faces go all the way around.
    ///
    /// A surface that goes around by itself, such as the wall of a hole, is that of
    /// [`patch_at`](Self::patch_at).
    ///
    /// # References
    ///
    /// - [Region growing](https://en.wikipedia.org/wiki/Region_growing)
    /// - [Gauss map](https://en.wikipedia.org/wiki/Gauss_map)
    pub fn ring_at(
        &self,
        point: Point3,
        angle: f64,
        tolerance: &Tolerance,
    ) -> Option<SurfacePatch> {
        /// Sides of the start that are tried, the nearest ones first.
        const MOST: usize = 32;
        /// The sine of the angle up to which a face counts as parallel to the axis.
        const ALONG: f64 = 0.02;
        let shape = Shape::new(self.mesh(), tolerance);
        let seed = self.nearest_triangle(point);
        let mut is_taken = vec![false; shape.normals.len()];
        let start = shape.smooth(seed, angle, f64::INFINITY, &mut is_taken);
        let edges = self.mesh().edges();
        // The directions of the edges around the start, each with its distance.
        let sides = start.iter().flat_map(|&t| 3 * t..3 * t + 3);
        let sides = sides.filter(|&half| edges.twin(half).is_some_and(|twin| !is_taken[twin / 3]));
        let mut axes: Vec<(f64, Vec3)> = sides
            .filter_map(|half| {
                let ends = ends(self.mesh().triangles(), half);
                let [a, b] = ends.map(|vertex| self.mesh().vertices()[vertex as usize]);
                let distance = closest_of_triangle(point, [a, b, b]).distance(point);
                Some((distance, (b - a).normalized()?))
            })
            .collect();
        axes.sort_by(|a, b| a.0.total_cmp(&b.0));
        let mut tried: Vec<Vec3> = Vec::new();
        for (_, axis) in axes {
            if tried.len() >= MOST {
                break;
            }
            if tried.iter().any(|old| old.cross(axis).norm() < ALONG) {
                continue;
            }
            tried.push(axis);
            let is_side = |triangle: usize| {
                shape.normals[triangle].is_none_or(|normal| normal.dot(axis).abs() <= ALONG)
            };
            if !is_side(seed) {
                continue;
            }
            let mut is_taken = vec![false; shape.normals.len()];
            let band = shape.grown(seed, &mut is_taken, |_, other| is_side(other));
            if shape.goes_around(&band, axis) {
                return shape.patch(band).filter(|band| band.borders.len() > 1);
            }
        }
        None
    }

    /// The holes of the solid: those through it, pockets, cavities inside of it, and openings in its
    /// surface. The largest volume comes first, and openings last.
    ///
    /// Windows and doors are holes too, although one can go around the wall that they lead through. They are
    /// as deep as the thinnest side of the wall around them.
    ///
    /// The mouth of a hole must have an edge around it, in a flat or a round surface. A hole that is
    /// rounded so much that its wall continues a round surface without any edge is not found.
    pub fn holes(&self, tolerance: &Tolerance) -> Vec<Hole> {
        let shape = Shape::new(self.mesh(), tolerance);
        let mut walls = shape.holes_in_flat_areas();
        walls.extend(shape.holes_in_round_areas(&walls));
        let mut holes: Vec<Hole> = walls
            .into_iter()
            .filter_map(|mut walls| {
                walls.sort_unstable();
                shape.hole(walls)
            })
            .collect();
        // The surface of a hole has no openings of its own.
        let is_open = |border: &Loop| {
            let mut edges = border.iter();
            edges.any(|&half_edge| self.mesh().edges().twin(half_edge).is_none())
        };
        holes.retain(|hole| !hole.borders.iter().any(is_open));
        if self.is_closed() {
            holes.extend(shape.passages(&holes));
        }
        holes.sort_by(|a, b| b.volume.total_cmp(&a.volume));
        let openings = shape.borders(&vec![0; shape.normals.len()]).into_iter();
        holes.extend(openings.filter_map(|border| {
            let points = shape.points(&border);
            Some(Hole {
                kind: HoleKind::Opening,
                triangles: Vec::new(),
                bounds: Bounds3::from_points(points.iter().copied())?,
                mouths: vec![points],
                volume: 0.0,
                borders: vec![border],
                filling: Vec::new(),
            })
        }));
        holes
    }

    /// The solid that fills a hole of this one exactly. It has flat ends where the mouths are flat.
    /// `clearance` is the distance in mm that it keeps from the walls.
    ///
    /// With a clearance, the walls move inwards along their normals, and flat ends stay in line with the
    /// surface around the mouths. Each corner moves to where the moved faces around it meet, so at inner
    /// corners the distance is larger than along a round edge. The result is measured: if a part of the
    /// hole is too narrow for the clearance, this is an error.
    ///
    /// # References
    ///
    /// - [Parallel curve](https://en.wikipedia.org/wiki/Parallel_curve)
    pub fn plug(
        &self,
        hole: &Hole,
        clearance: f64,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        tolerance.validate()?;
        if hole.kind == HoleKind::Opening {
            return Err(SolidError::Open);
        }
        let is_loose = clearance > tolerance.grid;
        if hole.is_passage() {
            return if is_loose {
                hole.loose_filling(self, clearance, tolerance)
            } else {
                hole.passage_filling(self, tolerance)
            };
        }
        let shape = Shape::new(self.mesh(), tolerance);
        let walls = hole.triangles.iter().map(|&t| shape.corners(t));
        // What looks out of this solid looks into the filling.
        let mut surface: Vec<[Point3; 3]> = walls.map(|[a, b, c]| [a, c, b]).collect();
        let mut sources: Vec<usize> = hole.triangles.clone();
        let walls = surface.len();
        for (border, points) in hole.borders.iter().zip(&hole.mouths) {
            let cover = patched(points, tolerance)?;
            // It continues the surface around the mouth, if that is flat.
            let around = border.iter().filter_map(|&h| self.mesh().edges().twin(h));
            let around: BTreeSet<usize> = around.map(|twin| twin / 3).collect();
            let plane = around.first().filter(|_| {
                let mut plane = around.iter().map(|&t| self.mesh().surface(t));
                let first = plane.next().flatten();
                matches!(first, Some(Surface::Plane(_))) && plane.all(|other| other == first)
            });
            let source = plane.copied().unwrap_or(usize::MAX);
            sources.extend(std::iter::repeat_n(source, cover.len()));
            surface.extend(cover);
        }
        if is_loose {
            move_walls(&mut surface, walls, clearance);
            // The moved faces are not those of the walls any more.
            sources
                .iter_mut()
                .take(walls)
                .for_each(|source| *source = usize::MAX);
        }
        let surfaces = self.mesh().surfaces().chosen(sources.into_iter());
        let plug = Self::from_faces(&surface, &surfaces, tolerance)?.solid;
        // Something that stands in the hole may reach its mouth, and moved walls may cross.
        let plug = if plug.defects().is_empty() && !is_loose {
            plug
        } else {
            Self::united(&[plug], tolerance).map_err(|error| match error {
                SolidError::Empty if is_loose => SolidError::NoRoom,
                other => other,
            })?
        };
        if !is_loose {
            return Ok(plug);
        }
        let around = NearSurface::new(self);
        let limit = clearance - tolerance.fit.min(0.05 * clearance);
        let is_far = |point: Point3| around.closest(point, limit).is_none();
        let is_right =
            |corners: [Point3; 3]| corners.into_iter().all(is_far) && is_far(middle(&corners));
        let is_right = plug.mesh().corners().all(is_right);
        is_right.then_some(plug).ok_or(SolidError::NoRoom)
    }

    /// The solid without a hole: filled, or with a cover over an opening.
    pub fn without_hole(&self, hole: &Hole, tolerance: &Tolerance) -> Result<Self, SolidError> {
        tolerance.validate()?;
        if hole.kind != HoleKind::Opening {
            if !hole.is_passage()
                && let Some(made) = self.walled_up(hole, tolerance)
            {
                return Ok(made);
            }
            let filling = if hole.is_passage() {
                Self::from_triangles(&hole.filling, tolerance)?.solid
            } else {
                self.plug(hole, 0.0, tolerance)?
            };
            return self
                .union(&filling, tolerance)?
                .no_worse_than(self, tolerance);
        }
        self.covered(&[hole], tolerance)
    }

    /// The solid with covers instead of the walls of a hole, or `None` if this is not what fills it: if
    /// something in the hole looks out of it, or is another part.
    fn walled_up(&self, hole: &Hole, tolerance: &Tolerance) -> Option<Self> {
        if self.shells() > 1 {
            return None;
        }
        let mut is_wall = vec![false; self.mesh().triangles().len()];
        hole.triangles.iter().for_each(|&t| is_wall[t] = true);
        let corners: Vec<[Point3; 3]> = self.mesh().corners().collect();
        let kept = (0..corners.len()).filter(|&triangle| !is_wall[triangle]);
        let mut sources: Vec<usize> = kept.collect();
        let mut surface: Vec<[Point3; 3]> = sources.iter().map(|&t| corners[t]).collect();
        for mouth in &hole.mouths {
            let cover = patched(mouth, tolerance).ok()?;
            let [a, b, c] = *cover.iter().max_by(|a, b| size(a).total_cmp(&size(b)))?;
            let plane = Plane::from_normal(a, (b - a).cross(c - a))?;
            let mut points = hole.triangles.iter().flat_map(|&t| corners[t]);
            if points.any(|point| plane.signed_distance(point) > 0.1 * tolerance.fit) {
                return None;
            }
            sources.extend(std::iter::repeat_n(usize::MAX, cover.len()));
            surface.extend(cover);
        }
        let surfaces = self.mesh().surfaces().chosen(sources.into_iter());
        let made = Self::from_faces(&surface, &surfaces, tolerance).ok()?.solid;
        let is_right = made.is_closed()
            && made.defects().len() <= self.defects().len()
            && (made.volume() - self.volume() - hole.volume).abs() <= 1e-6 * hole.volume.max(1.0);
        is_right.then_some(made)
    }

    /// The same with covers over the mouths of openings.
    pub(super) fn covered(
        &self,
        holes: &[&Hole],
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        let mut surface: Vec<[Point3; 3]> = self.mesh().corners().collect();
        let mut sources: Vec<usize> = (0..surface.len()).collect();
        for mouth in holes.iter().flat_map(|hole| &hole.mouths) {
            let cover = patched(mouth, tolerance)?;
            sources.extend(std::iter::repeat_n(usize::MAX, cover.len()));
            surface.extend(cover.into_iter().map(|[a, b, c]| [a, c, b]));
        }
        let surfaces = self.mesh().surfaces().chosen(sources.into_iter());
        Ok(Self::from_faces(&surface, &surfaces, tolerance)?.solid)
    }
}

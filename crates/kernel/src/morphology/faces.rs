//! The faces of a solid, moving them, and their outlines.

use std::collections::btree_map::Entry;
use std::collections::{BTreeMap, VecDeque};

use super::reshape::Groups;
use super::swept_solid::halves;
use crate::boolean::SolidOperand as Operand;
use crate::geometry::{
    Arc2, Curve, Curve2, Line, NO_SURFACE, Path2, Region2, Solid, SolidError, Surface, Surfaces,
};
use crate::primitives::{Affine3, Bounds3, Plane, Point2, Point3, Tolerance, Vec3};
use crate::topology::{FillRule, ends};

/// Two triangles of a file belong to the same curved face if their directions differ by less than
/// this, in radians: about 34°.
const SHARP: f64 = 0.6;
/// A flat area of a file is a face if it is this many times larger than each one that continues it
/// without a sharp edge. The strips of a coarse cylinder are not faces.
const LARGER: f64 = 4.0;
/// How far from a right angle the neighbours of a round face may be to move it, as a cosine.
const RIGHT: f64 = 1e-3;

/// A face of a solid: connected triangles that lie on the same surface.
///
/// # References
///
/// - [Boundary representation](https://en.wikipedia.org/wiki/Boundary_representation)
#[derive(Debug, Clone, PartialEq)]
pub struct SolidFace {
    /// The exact surface, or `None` if the face is only made of triangles, as that of a scan.
    pub surface: Option<Surface>,
    /// Its triangles, as positions in [`Mesh::triangles`](crate::Mesh::triangles).
    pub triangles: Vec<u32>,
    /// Its area, in mm².
    pub area: f64,
    /// The mean direction out of the material. Zero if the face is closed around the material.
    pub normal: Vec3,
    /// The smallest box around it.
    pub bounds: Bounds3,
    /// Whether it curves around the material, as a pin does, and not around a hole. Always `false`
    /// for planes, free forms and faces without a surface.
    pub is_convex: bool,
}

impl SolidFace {
    /// The plane of a flat face, with its normal out of the material.
    pub fn plane(&self) -> Option<Plane> {
        let Some(Surface::Plane(plane)) = &self.surface else {
            return None;
        };
        let sign = plane.normal().dot(self.normal).signum();
        Plane::from_normal(plane.project(self.bounds.center()), plane.normal() * sign)
    }
}

impl Solid {
    /// The faces, the largest first.
    ///
    /// Triangles that know their surface form a face with their neighbours on the same one. For the
    /// others, for example of a file, flat areas are recognised as planes; what is left is divided
    /// at the sharp edges and has no surface.
    ///
    /// # References
    ///
    /// - [Region growing](https://en.wikipedia.org/wiki/Region_growing)
    pub fn faces(&self, tolerance: &Tolerance) -> Vec<SolidFace> {
        let mesh = self.mesh();
        let corners: Vec<[Point3; 3]> = mesh.corners().collect();
        let doubles = corners.iter().map(|[a, b, c]| (*b - *a).cross(*c - *a));
        let doubles: Vec<Vec3> = doubles.collect();
        let count = corners.len();
        let neighbour = |half_edge: usize| mesh.edges().twin(half_edge).map(|twin| twin / 3);
        let mut groups = Groups::new(count);
        // Neighbours on the same surface. Each pair of surfaces is compared once.
        let numbers = mesh.surfaces();
        let mut compared = BTreeMap::new();
        for half_edge in 0..3 * count {
            let first = half_edge / 3;
            let Some(second) = neighbour(half_edge).filter(|&second| second > first) else {
                continue;
            };
            let pair = [numbers.number(first), numbers.number(second)];
            if pair[0] == NO_SURFACE || pair[1] == NO_SURFACE {
                continue;
            }
            let is_same = pair[0] == pair[1]
                || *compared.entry(pair).or_insert_with(|| {
                    let [a, b] = [first, second].map(|triangle| mesh.surface(triangle));
                    a.zip(b)
                        .is_some_and(|(a, b)| a.is_close(b, 10.0 * tolerance.grid))
                });
            if is_same {
                groups.join(first, second);
            }
        }
        let flat = self.flat_areas(&corners, &doubles, tolerance);
        // Flat areas without a surface, and what continues them without a sharp edge.
        let mut areas = vec![0.0; count];
        for (triangle, &seed) in flat.iter().enumerate() {
            if let Some(seed) = seed {
                areas[seed as usize] += doubles[triangle].norm();
            }
        }
        let mut is_plane = vec![true; count];
        let smooth = |a: usize, b: usize| doubles[a].angle_to(doubles[b]) < SHARP;
        for half_edge in 0..3 * count {
            let (a, Some(b)) = (half_edge / 3, neighbour(half_edge)) else {
                continue;
            };
            if let (Some(own), Some(other)) = (flat[a], flat[b])
                && own != other
                && areas[own as usize] < LARGER * areas[other as usize]
                && smooth(a, b)
            {
                is_plane[own as usize] = false;
            }
        }
        for half_edge in 0..3 * count {
            let (a, Some(b)) = (half_edge / 3, neighbour(half_edge)) else {
                continue;
            };
            if let (Some(own), Some(other)) = (flat[a], flat[b]) {
                let is_curved = !is_plane[own as usize] && !is_plane[other as usize];
                if own == other || is_curved && smooth(a, b) {
                    groups.join(a, b);
                }
            }
        }

        let mut members: BTreeMap<usize, Vec<u32>> = BTreeMap::new();
        for triangle in 0..count {
            let face = groups.find(triangle);
            members.entry(face).or_default().push(triangle as u32);
        }
        let faces = members.into_values().map(|triangles| {
            let first = triangles[0] as usize;
            let sum = |of: &dyn Fn(usize) -> Vec3| {
                let each = triangles.iter().map(|&triangle| of(triangle as usize));
                each.fold(Vec3::ZERO, |sum, vector| sum + vector)
            };
            let area = triangles.iter().map(|&t| doubles[t as usize].norm() / 2.0);
            let area: f64 = area.sum();
            let mean = sum(&|triangle| doubles[triangle]);
            let is_around = mean.norm() < 1e-6 * area;
            let points = triangles.iter().flat_map(|&t| corners[t as usize]);
            let surface = match flat[first] {
                Some(seed) if is_plane[seed as usize] => {
                    let normal = doubles[seed as usize];
                    Plane::from_normal(corners[seed as usize][0], normal).map(Surface::Plane)
                }
                Some(_) => None,
                None => mesh.surface(first).cloned(),
            };
            let is_convex = match &surface {
                None | Some(Surface::Plane(_) | Surface::Nurbs(_)) => false,
                Some(surface) => outwards(surface, corners[first], doubles[first]) > 0.0,
            };
            SolidFace {
                surface,
                area,
                normal: if is_around {
                    Vec3::ZERO
                } else {
                    mean.normalized().unwrap_or(Vec3::ZERO)
                },
                bounds: Bounds3::from_points(points).expect("a face has triangles"),
                is_convex,
                triangles,
            }
        });
        let mut faces: Vec<SolidFace> = faces.collect();
        faces.sort_by(|a, b| b.area.total_cmp(&a.area));
        faces
    }

    /// For each triangle without a surface, the one from which its flat area grew.
    fn flat_areas(
        &self,
        corners: &[[Point3; 3]],
        doubles: &[Vec3],
        tolerance: &Tolerance,
    ) -> Vec<Option<u32>> {
        let mesh = self.mesh();
        let mut areas = vec![None; corners.len()];
        let mut seeds: Vec<usize> = (0..corners.len())
            .filter(|&triangle| mesh.surface(triangle).is_none())
            .collect();
        seeds.sort_by(|&a, &b| doubles[b].norm().total_cmp(&doubles[a].norm()));
        // Files with 32 bits are not more exact.
        let height = 100.0 * tolerance.grid;
        for seed in seeds {
            if areas[seed].is_some() {
                continue;
            }
            areas[seed] = Some(seed as u32);
            let Some(plane) = Plane::from_normal(corners[seed][0], doubles[seed]) else {
                continue;
            };
            let mut pending = VecDeque::from([seed]);
            while let Some(triangle) = pending.pop_front() {
                for half_edge in 3 * triangle..3 * triangle + 3 {
                    let Some(next) = mesh.edges().twin(half_edge).map(|twin| twin / 3) else {
                        continue;
                    };
                    let is_flat = areas[next].is_none()
                        && mesh.surface(next).is_none()
                        && doubles[next].dot(plane.normal()) >= 0.0
                        && corners[next]
                            .iter()
                            .all(|&corner| plane.signed_distance(corner).abs() <= height);
                    if is_flat {
                        areas[next] = Some(seed as u32);
                        pending.push_back(next);
                    }
                }
            }
        }
        areas
    }

    /// The solid after one of its [`faces`](Self::faces) moved by a distance in mm, outwards if it
    /// is positive. The faces next to it get longer or shorter.
    ///
    /// Every point of the face moves along the normal there. If the faces next to it are at a right
    /// angle to it, they stay on their surfaces and only change their size. Where the result crosses
    /// itself, the inside is what the surface surrounds at least once, as in a union. Next to a
    /// slanted face, a flat face adds or removes the material straight below its old border.
    ///
    /// A round face gets another radius: a hole becomes wider if its face moves inwards, into the
    /// material. The surface must be known, and the faces next to it at a right angle.
    ///
    /// The triangles of a round face move with their corners, so their distance from the exact
    /// surface grows with the radius.
    ///
    /// # References
    ///
    /// - J. R. Rossignac and A. A. G. Requicha (1986), *Offsetting operations in solid
    ///   modelling*,
    ///   [doi:10.1016/0167-8396(86)90017-8](https://doi.org/10.1016/0167-8396(86)90017-8)
    /// - [Parallel surface](https://en.wikipedia.org/wiki/Parallel_curve#Parallel_(offset)_surfaces)
    pub fn with_moved_face(
        &self,
        face: &SolidFace,
        distance: f64,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        tolerance.validate()?;
        if !self.is_closed() {
            return Err(SolidError::Open);
        }
        if distance.abs() <= tolerance.grid {
            return Ok(self.clone());
        }
        let mesh = self.mesh();
        let place = |vertex: u32| mesh.vertices()[vertex as usize];
        let first = face.triangles.first().ok_or(SolidError::Empty)?;
        let corners = mesh.triangles()[*first as usize].map(place);
        let surface = face.surface.as_ref();
        let surface = surface.ok_or(SolidError::Rough { at: corners[0] })?;
        let double = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
        let sign = outwards(surface, corners, double).signum();
        let moved = surface.offset(sign * distance);
        if moved.is_none() && !matches!(surface, Surface::Nurbs(_)) {
            return Err(SolidError::Vanished);
        }
        let border = self.border(face);
        let direction = |point: Point3| {
            let normal = surface
                .normal(point)
                .ok_or(SolidError::Slanted { at: point })?;
            // Rounding must not tilt what is parallel to an axis, so that flat neighbours stay flat.
            let clean = |part: f64| if part.abs() < 1e-14 { 0.0 } else { part };
            let normal = Vec3::new(clean(normal.x), clean(normal.y), clean(normal.z));
            Ok::<_, SolidError>(normal * sign)
        };
        let is_flat = matches!(surface, Surface::Plane(_));
        let mut lifted = BTreeMap::new();
        for vertex in face
            .triangles
            .iter()
            .flat_map(|&triangle| mesh.triangles()[triangle as usize])
        {
            if let Entry::Vacant(entry) = lifted.entry(vertex) {
                let point = place(vertex);
                entry.insert((point, direction(point)?));
            }
        }
        // A point next to the face where another surface is not at a right angle to it.
        let is_inside = |triangle: usize| face.triangles.binary_search(&(triangle as u32)).is_ok();
        let others = (0..mesh.triangles().len()).filter(|&triangle| !is_inside(triangle));
        let slanted = others
            .filter_map(|triangle| {
                let corners = mesh.triangles()[triangle];
                let [a, b, c] = corners.map(place);
                let sides = [b - a, c - b, a - c];
                let longest = sides.iter().map(|side| side.norm()).fold(0.0, f64::max);
                let double = (b - a).cross(c - a);
                // Triangles that only come from rounding have no direction.
                if double.norm() <= 10.0 * tolerance.grid * longest {
                    return None;
                }
                let is_slanted = |vertex: &u32| {
                    let moved = lifted.get(vertex);
                    moved.is_some_and(|(_, way)| double.dot(*way).abs() > RIGHT * double.norm())
                };
                corners.iter().find(|vertex| is_slanted(vertex)).copied()
            })
            .next();
        if let Some(vertex) = slanted
            && !is_flat
        {
            return Err(SolidError::Slanted { at: place(vertex) });
        }
        let lifted: BTreeMap<u32, Point3> = lifted
            .into_iter()
            .map(|(vertex, (point, way))| (vertex, point + way * distance))
            .collect();
        if slanted.is_none() {
            let own = mesh.surfaces();
            let mut surfaces = Surfaces::joined([(own, mesh.triangles().len())].into_iter());
            let new = surfaces.add(moved);
            for &triangle in &face.triangles {
                surfaces.set(triangle as usize, new);
            }
            let mut points = mesh.vertices().to_vec();
            for (&vertex, &point) in &lifted {
                points[vertex as usize] = point;
            }
            // Earlier rounding may have left points a little beside a face along the axes. The
            // stretched triangles would then almost lie in one plane, and cross each other.
            for (index, corners) in mesh.triangles().iter().enumerate() {
                if let Some(Surface::Plane(plane)) = surfaces.get(index)
                    && plane.normal().max_norm() == 1.0
                {
                    for &vertex in corners {
                        points[vertex as usize] = plane.project(points[vertex as usize]);
                    }
                }
            }
            let triangles = mesh.triangles().iter();
            let triangles = triangles.map(|corners| corners.map(|v| points[v as usize]));
            let inside = |[count, _]: [i32; 2]| count > 0;
            let all: Vec<_> = triangles.map(|t| (t, Operand::First)).collect();
            return Self::from_arrangement(&all, &surfaces, inside, tolerance);
        }
        // The space that the face passes. If it moves inwards, everything is turned at the end.
        let mut shell = Vec::new();
        let mut surfaces = Surfaces::default();
        let (old, new) = (surfaces.add(Some(surface.clone())), surfaces.add(moved));
        for &triangle in &face.triangles {
            let [a, b, c] = mesh.triangles()[triangle as usize];
            shell.push([a, c, b].map(place));
            surfaces.push(old, 1);
            shell.push([a, b, c].map(|vertex| lifted[&vertex]));
            surfaces.push(new, 1);
        }
        for (half_edge, other) in border {
            let [start, end] = ends(mesh.triangles(), half_edge);
            let wall = [place(start), place(end), lifted[&end], lifted[&start]];
            // The neighbour continues where it can. Otherwise a straight edge makes a plane.
            let is_on = |surface: &&Surface| {
                let mut distances = wall.iter().map(|&corner| surface.distance(corner));
                distances.all(|distance| distance <= tolerance.fit)
            };
            let neighbour = mesh.surface(other);
            let is_straight = matches!(neighbour, Some(Surface::Plane(_)));
            let continued = neighbour.filter(is_on).cloned().or_else(|| {
                let plane = Plane::from_points(wall[0], wall[1], wall[2]);
                plane.filter(|_| is_straight && is_flat).map(Surface::Plane)
            });
            let number = surfaces.add(continued);
            shell.extend(halves(wall));
            surfaces.push(number, 2);
        }
        if distance < 0.0 {
            shell.iter_mut().for_each(|triangle| triangle.swap(1, 2));
        }
        let shell = Self::from_faces(&shell, &surfaces, tolerance)?.solid;
        if distance > 0.0 {
            self.union(&shell, tolerance)
        } else {
            self.difference(&shell, tolerance)
        }
    }

    /// The half-edges around a face with the triangles on their other side.
    fn border(&self, face: &SolidFace) -> Vec<(usize, usize)> {
        let mesh = self.mesh();
        let is_inside = |triangle: usize| face.triangles.binary_search(&(triangle as u32)).is_ok();
        let half_edges = face.triangles.iter().flat_map(|&triangle| {
            let first = 3 * triangle as usize;
            first..first + 3
        });
        let border = half_edges.filter_map(|half_edge| {
            let other = mesh.edges().twin(half_edge)? / 3;
            (!is_inside(other)).then_some((half_edge, other))
        });
        border.collect()
    }

    /// The outline of a flat face, with its holes, in the plane of `placement`: seen from the tip
    /// of its Z axis. Where the face ends at a cylinder, cone, ball or ring that stands straight on
    /// it, the outline has an exact arc.
    ///
    /// # References
    ///
    /// - [Conic section](https://en.wikipedia.org/wiki/Conic_section)
    pub fn face_outline(
        &self,
        face: &SolidFace,
        placement: Affine3,
        tolerance: &Tolerance,
    ) -> Result<Region2, SolidError> {
        tolerance.validate()?;
        let mesh = self.mesh();
        let rough = SolidError::Rough {
            at: face.bounds.center(),
        };
        let plane = face.plane().ok_or(rough)?;
        let to_local = placement.inverse().ok_or(rough)?;
        let local = |vertex: u32| {
            let point = to_local * mesh.vertices()[vertex as usize];
            Point2::new(point.x, point.y)
        };
        // The middle of the circle in which a surface crosses the plane.
        let middle = |surface: &Surface| {
            let center = match surface {
                Surface::Sphere { center, .. } => *center,
                Surface::Cylinder { axis, .. }
                | Surface::Cone { axis, .. }
                | Surface::Torus { axis, .. } => {
                    let is_straight = axis.direction().cross(plane.normal()).norm() < 1e-9;
                    is_straight.then_some(axis.origin())?
                }
                _ => return None,
            };
            let center = to_local * center;
            Some(Point2::new(center.x, center.y))
        };
        let mut sides: BTreeMap<u32, Vec<(u32, Option<Point2>)>> = BTreeMap::new();
        for (half_edge, other) in self.border(face) {
            let [start, end] = ends(mesh.triangles(), half_edge);
            let center = mesh.surface(other).and_then(middle);
            sides.entry(start).or_default().push((end, center));
        }
        let mut loops = Vec::new();
        while let Some((&start, _)) = sides.iter().next() {
            let mut chain = Vec::new();
            let mut at = start;
            while let Some(all) = sides.get_mut(&at) {
                let next = all.pop();
                if all.is_empty() {
                    sides.remove(&at);
                }
                let Some((end, center)) = next else { break };
                chain.push((local(at), local(end), center));
                at = end;
                if at == start {
                    break;
                }
            }
            let curves = joined(chain, tolerance);
            let path = Path2::new(curves, 10.0 * tolerance.grid);
            loops.push(path.map_err(|_| SolidError::Empty)?);
        }
        let resolved = Region2::from_loops(&loops, FillRule::NonZero, tolerance);
        Ok(resolved.map_err(|_| SolidError::Empty)?.region)
    }
}

/// How much the normal of a surface looks in the direction of a triangle on it.
fn outwards(surface: &Surface, [a, b, c]: [Point3; 3], double: Vec3) -> f64 {
    let middle = a + ((b - a) + (c - a)) / 3.0;
    let on = surface.project(middle);
    surface.normal(on).map_or(1.0, |normal| normal.dot(double))
}

/// The curves of a closed chain of sides. Neighbours around the same middle become one arc.
///
/// # References
///
/// - [Circular arc](https://en.wikipedia.org/wiki/Circular_arc)
fn joined(mut sides: Vec<(Point2, Point2, Option<Point2>)>, tolerance: &Tolerance) -> Vec<Curve2> {
    let is_same = |a: &(Point2, Point2, Option<Point2>), b: &(Point2, Point2, Option<Point2>)| matches!((a.2, b.2), (Some(p), Some(q)) if p.is_close(q, 10.0 * tolerance.grid));
    // Starts where something ends, so that no arc is divided.
    let count = sides.len();
    let first = (0..count).find(|&i| !is_same(&sides[(i + count - 1) % count], &sides[i]));
    sides.rotate_left(first.unwrap_or(0));
    let mut curves: Vec<Curve2> = Vec::new();
    // One line instead of two on the same straight edge, which booleans may have divided.
    let whole = |first: &Curve2, second: &Curve2| {
        let (Curve2::Line(first), Curve2::Line(second)) = (first, second) else {
            return None;
        };
        let whole = Line::new(first.start, second.end);
        let nearest = whole.closest(second.start, tolerance.grid).point;
        let is_straight = nearest.is_close(second.start, 10.0 * tolerance.grid);
        is_straight.then_some(Curve2::Line(whole))
    };
    for group in sides.chunk_by(is_same) {
        match arc(group, tolerance) {
            Some(arc) => curves.push(arc.into()),
            None => {
                for side in group {
                    let line = Line::new(side.0, side.1).into();
                    match curves.last().and_then(|last| whole(last, &line)) {
                        Some(whole) => *curves.last_mut().expect("there is one") = whole,
                        None => curves.push(line),
                    }
                }
            }
        }
    }
    if curves.len() > 2
        && let Some(whole) = whole(&curves[curves.len() - 1], &curves[0])
    {
        curves[0] = whole;
        curves.pop();
    }
    curves
}

/// The arc through the corners of some sides around the same middle, or `None` if they are not on
/// one.
fn arc(sides: &[(Point2, Point2, Option<Point2>)], tolerance: &Tolerance) -> Option<Arc2> {
    let (start, _, center) = *sides.first()?;
    let center = center?;
    let end = sides.last()?.1;
    let radius = start.distance(center);
    let is_on = |point: Point2| (point.distance(center) - radius).abs() <= tolerance.fit;
    if sides.len() < 2 || !sides.iter().all(|side| is_on(side.1)) {
        return None;
    }
    let turn = |side: &(Point2, Point2, Option<Point2>)| {
        let (from, to) = (side.0 - center, side.1 - center);
        libm::atan2(from.cross(to), from.dot(to))
    };
    let sweep: f64 = sides.iter().map(turn).sum();
    if start == end {
        // Exactly a full turn, so that it is closed.
        let whole = std::f64::consts::TAU.copysign(sweep);
        return Arc2::new(center, radius, (start - center).angle(), whole);
    }
    // Through three of its points, so that it meets its neighbours.
    Arc2::through(start, sides[sides.len() / 2].0, end)
}

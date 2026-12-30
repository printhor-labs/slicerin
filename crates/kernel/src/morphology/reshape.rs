//! Changing the resolution and the form of a surface.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BinaryHeap};

use crate::geometry::{Solid, SolidError};
use crate::primitives::{Bounds3, Point3, Tolerance, Vec3};
use crate::topology::ends;

/// The largest number of triangles that a refinement makes.
const MOST: usize = 3_000_000;

/// A change of the whole form. All happen along an axis with a start and a direction. What lies
/// before the start stays as it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Deformation {
    /// Turns about the axis, by this many radians for each mm.
    Twist(f64),
    /// Changes the size across the axis: at each distance along it, the factor grows by this much
    /// for each mm.
    Taper(f64),
    /// Bends the axis towards a direction, by this many radians for each mm. What is
    /// inside of the bend gets shorter and what is outside longer.
    Bend(f64, Vec3),
}

/// A triangle mesh that can be divided. Neighbours always share their vertices.
pub(super) struct Pieces {
    pub points: Vec<Point3>,
    pub triangles: Vec<[u32; 3]>,
}

fn key(a: u32, b: u32) -> [u32; 2] {
    [a.min(b), a.max(b)]
}

impl Pieces {
    pub fn new(solid: &Solid) -> Self {
        Self {
            points: solid.mesh().vertices().to_vec(),
            triangles: solid.mesh().triangles().to_vec(),
        }
    }

    /// Divides each triangle at those of its sides that have a point in `middles`. `divided`
    /// hears about each new triangle and the one it comes from, with the place of its corners: 0
    /// to 2 for the old ones, and 3 to 5 for the middle of the side that starts at 0 to 2.
    pub fn divide(
        &mut self,
        middles: &BTreeMap<[u32; 2], u32>,
        mut divided: impl FnMut(usize, [usize; 3]),
    ) -> Result<(), SolidError> {
        let mut result = Vec::with_capacity(self.triangles.len() * 2);
        for (index, &triangle) in self.triangles.iter().enumerate() {
            let [a, b, c] = triangle;
            let middle = [key(a, b), key(b, c), key(c, a)].map(|side| middles.get(&side).copied());
            let names = [Some(a), Some(b), Some(c), middle[0], middle[1], middle[2]];
            let mut add = |corners: [usize; 3]| {
                let [Some(a), Some(b), Some(c)] = corners.map(|corner| names[corner]) else {
                    return;
                };
                result.push([a, b, c]);
                divided(index, corners);
            };
            let count = middle.iter().flatten().count();
            // The side that is alone: the divided one, or the one that is whole.
            let alone = middle.iter().position(|m| m.is_some() == (count == 1));
            let i = alone.unwrap_or(0);
            let (j, k) = ((i + 1) % 3, (i + 2) % 3);
            match count {
                0 => add([0, 1, 2]),
                1 => {
                    add([i, 3 + i, k]);
                    add([3 + i, j, k]);
                }
                2 => {
                    // The shorter diagonal of the four corners at the whole side.
                    add([3 + j, k, 3 + k]);
                    let place = |corner: usize| names[corner].map(|p| self.points[p as usize]);
                    let length = |a: usize, b: usize| match (place(a), place(b)) {
                        (Some(a), Some(b)) => a.distance(b),
                        _ => 0.0,
                    };
                    if length(i, 3 + j) <= length(j, 3 + k) {
                        add([i, j, 3 + j]);
                        add([i, 3 + j, 3 + k]);
                    } else {
                        add([i, j, 3 + k]);
                        add([j, 3 + j, 3 + k]);
                    }
                }
                _ => {
                    add([0, 3, 5]);
                    add([3, 1, 4]);
                    add([5, 4, 2]);
                    add([3, 4, 5]);
                }
            }
            if result.len() > MOST {
                return Err(SolidError::TooFine);
            }
        }
        self.triangles = result;
        Ok(())
    }

    /// Divides sides until none is longer than `longest` that comes into the box.
    pub fn shorten(&mut self, longest: f64, within: Option<Bounds3>) -> Result<(), SolidError> {
        loop {
            let mut middles = BTreeMap::new();
            for [a, b, c] in self.triangles.clone() {
                for [start, end] in [[a, b], [b, c], [c, a]] {
                    let [p, q] = [start, end].map(|vertex| self.points[vertex as usize]);
                    let is_near = || {
                        let around = Bounds3::from_point(p).union(Bounds3::from_point(q));
                        within.is_none_or(|within| within.intersects(around))
                    };
                    if p.distance(q) > longest && is_near() {
                        middles.entry(key(start, end)).or_insert_with(|| {
                            self.points.push(p.midpoint(q));
                            self.points.len() as u32 - 1
                        });
                    }
                }
            }
            if middles.is_empty() {
                return Ok(());
            }
            self.divide(&middles, |_, _| ())?;
        }
    }

    /// The corners of all triangles.
    pub fn corners(&self) -> Vec<[Point3; 3]> {
        let corner = |vertex: u32| self.points[vertex as usize];
        self.triangles.iter().map(|t| t.map(corner)).collect()
    }

    pub fn solid(&self, tolerance: &Tolerance) -> Result<Solid, SolidError> {
        Ok(Solid::from_triangles(&self.corners(), tolerance)?.solid)
    }
}

/// The direction of the surface at each corner of each triangle. Corners that no edge sharper than
/// `sharp` separates have the same one.
///
/// It is the mean of the directions of the triangles around, weighted with their angle there.
/// Triangles in one plane count as one face, and large faces count more: a face weighs with the
/// square of its area. So a flat face stays flat next to a round one made of narrow strips.
///
/// # References
///
/// - G. Thürmer and C. A. Wüthrich (1998), *Computing vertex normals from polygonal facets*,
///   [doi:10.1080/10867651.1998.10487487](https://doi.org/10.1080/10867651.1998.10487487)
fn directions(solid: &Solid, sharp: f64) -> (Vec<[Vec3; 3]>, Vec<bool>) {
    let mesh = solid.mesh();
    let triangles = mesh.triangles();
    let count = 3 * triangles.len();
    let corners: Vec<[Point3; 3]> = mesh.corners().collect();
    let doubles = corners.iter().map(|[a, b, c]| (*b - *a).cross(*c - *a));
    let doubles: Vec<Vec3> = doubles.collect();
    let normals: Vec<Vec3> = doubles
        .iter()
        .map(|double| double.normalized().unwrap_or(Vec3::ZERO))
        .collect();
    let mut planes = Groups::new(triangles.len());
    let mut wedges = Groups::new(count);
    let mut is_sharp = vec![false; count];
    for half_edge in 0..count {
        let Some(twin) = mesh.edges().twin(half_edge) else {
            is_sharp[half_edge] = true;
            continue;
        };
        let (own, other) = (normals[half_edge / 3], normals[twin / 3]);
        let is_flat = own == Vec3::ZERO || other == Vec3::ZERO;
        let angle = if is_flat { 0.0 } else { own.angle_to(other) };
        if angle < 1e-3 {
            planes.join(half_edge / 3, twin / 3);
        }
        if angle > sharp {
            is_sharp[half_edge] = true;
        } else {
            // Its start is the end of the other one.
            wedges.join(half_edge, next(twin));
            wedges.join(next(half_edge), twin);
        }
    }
    let mut areas = vec![0.0; triangles.len()];
    for (triangle, double) in doubles.iter().enumerate() {
        areas[planes.find(triangle)] += double.norm();
    }
    let mut sums = vec![Vec3::ZERO; count];
    for corner in 0..count {
        let triangle = corner / 3;
        let at = |i: usize| corners[triangle][(corner + i) % 3];
        let angle = (at(1) - at(0)).angle_to(at(2) - at(0));
        let area = areas[planes.find(triangle)];
        let wedge = wedges.find(corner);
        sums[wedge] += normals[triangle] * (angle * area * area);
    }
    let direction = |corner: usize, wedges: &mut Groups| {
        let sum = sums[wedges.find(corner)].normalized();
        sum.unwrap_or(normals[corner / 3])
    };
    let all = (0..triangles.len())
        .map(|t| [0, 1, 2].map(|i| direction(3 * t + i, &mut wedges)))
        .collect();
    (all, is_sharp)
}

/// The half-edge after one in its triangle, which is also the corner where it ends.
pub(super) fn next(half_edge: usize) -> usize {
    half_edge - half_edge % 3 + (half_edge + 1) % 3
}

/// Numbers in groups that can be joined.
///
/// # References
///
/// - [Disjoint-set data structure](https://en.wikipedia.org/wiki/Disjoint-set_data_structure)
pub(super) struct Groups(Vec<usize>);

impl Groups {
    pub fn new(count: usize) -> Self {
        Self((0..count).collect())
    }

    pub fn find(&mut self, mut member: usize) -> usize {
        while self.0[member] != member {
            self.0[member] = self.0[self.0[member]];
            member = self.0[member];
        }
        member
    }

    pub fn join(&mut self, a: usize, b: usize) {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a.max(b)] = a.min(b);
    }
}

impl Solid {
    /// The same form with more triangles where the surface is meant to be round: the flat faces of
    /// a coarse cylinder become a round one. Edges sharper than `sharp` radians stay, and
    /// flat faces stay flat. The old corners do not move.
    ///
    /// Each side becomes a curve that is perpendicular to the surface directions at its ends, or
    /// follows the neighbours if it is a sharp edge. Where its middle is more than `accuracy` mm
    /// away from the straight side, the triangles are divided there. This repeats until
    /// everything is close enough.
    ///
    /// The cubic curve with tangents `t₀` and `t₁` has its middle at `(p + q)/2 + (t₀ − t₁)/8`.
    ///
    /// # References
    ///
    /// - A. Vlachos et al. (2001), *Curved PN triangles*,
    ///   [doi:10.1145/364338.364387](https://doi.org/10.1145/364338.364387)
    /// - [Cubic Hermite spline](https://en.wikipedia.org/wiki/Cubic_Hermite_spline)
    pub fn refined(
        &self,
        accuracy: f64,
        sharp: f64,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        const MOST_ROUNDS: usize = 12;
        tolerance.validate()?;
        let accuracy = accuracy.max(tolerance.grid);
        // Points without a meaning, as booleans leave them, would hide how long the sides are.
        let clean = if self.is_closed() {
            self.simplified(10.0 * tolerance.grid, tolerance)?
        } else {
            self.clone()
        };
        let (mut normals, is_sharp) = directions(&clean, sharp);
        let mut pieces = Pieces::new(&clean);
        let mut creases = creases(&clean, &is_sharp, sharp);
        for _ in 0..MOST_ROUNDS {
            let mut middles = BTreeMap::new();
            for (triangle, normals) in pieces.triangles.clone().into_iter().zip(&normals) {
                for i in 0..3 {
                    let j = (i + 1) % 3;
                    let side = key(triangle[i], triangle[j]);
                    let [p, q] = [triangle[i], triangle[j]].map(|v| pieces.points[v as usize]);
                    let along = q - p;
                    let bulge = match creases.get(&side) {
                        // The tangents run from the smaller number to the larger one, but the
                        // middle is the same in both directions.
                        Some([first, last]) => (*first - *last) * (along.norm() / 8.0),
                        None => {
                            let (n, m) = (normals[i], normals[j]);
                            (m * along.dot(m) - n * along.dot(n)) / 8.0
                        }
                    };
                    if bulge.norm() > accuracy {
                        middles.entry(side).or_insert_with(|| {
                            pieces.points.push(p.midpoint(q) + bulge);
                            pieces.points.len() as u32 - 1
                        });
                    }
                }
            }
            if middles.is_empty() {
                break;
            }
            for (&[start, end], &middle) in &middles {
                let Some([first, last]) = creases.remove(&[start, end]) else {
                    continue;
                };
                let along = pieces.points[end as usize] - pieces.points[start as usize];
                let tangent = along * 1.5 - (first + last) * (along.norm() / 4.0);
                let tangent = tangent.normalized().unwrap_or(first);
                // A new point has the largest number, so the second half runs backwards.
                creases.insert([start, middle], [first, tangent]);
                creases.insert([end, middle], [-last, -tangent]);
            }
            let old = std::mem::take(&mut normals);
            let triangles = pieces.triangles.clone();
            let points = pieces.points.clone();
            pieces.divide(&middles, |index, corners| {
                let own = old[index];
                normals.push(corners.map(|corner| {
                    if corner < 3 {
                        return own[corner];
                    }
                    let (i, j) = (corner - 3, (corner - 2) % 3);
                    let [p, q] = [i, j].map(|k| points[triangles[index][k] as usize]);
                    let (sum, along) = (own[i] + own[j], q - p);
                    let tilt = 2.0 * along.dot(sum) / along.norm_squared();
                    // Neighbours see the same side in opposite directions, and get the same.
                    (sum - along * tilt).normalized().unwrap_or(own[i])
                }));
            })?;
        }
        pieces.solid(tolerance)
    }

    /// The solid after a deformation along an axis. Its triangles are divided first, so that the
    /// result is about `fit` away from the exact one.
    ///
    /// # References
    ///
    /// - A. H. Barr (1984), *Global and local deformations of solid primitives*,
    ///   [doi:10.1145/800031.808573](https://doi.org/10.1145/800031.808573)
    pub fn deformed(
        &self,
        start: Point3,
        axis: Vec3,
        deformation: Deformation,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        tolerance.validate()?;
        let axis = axis.normalized().ok_or(SolidError::Empty)?;
        let aside = |point: Point3| {
            let offset = point - start;
            offset - axis * offset.dot(axis)
        };
        let widest = self.mesh().vertices().iter().map(|&p| aside(p).norm());
        let widest = widest.fold(0.0, f64::max).max(tolerance.fit);
        // A chord of length `l` is about `κ l² / 8` away from a curve with curvature `κ`.
        let curvature = match deformation {
            Deformation::Twist(rate) => widest * rate * rate + 2.0 * rate.abs(),
            Deformation::Taper(rate) => 2.0 * rate.abs(),
            Deformation::Bend(rate, _) => rate.abs() * (1.0 + widest * rate.abs()),
        };
        let mut pieces = Pieces::new(self);
        if curvature > 0.0 {
            pieces.shorten((8.0 * tolerance.fit / curvature).sqrt(), None)?;
        }
        let towards = match deformation {
            Deformation::Bend(_, towards) => {
                let across = towards - axis * towards.dot(axis);
                across.normalized().ok_or(SolidError::Empty)?
            }
            _ => Vec3::ZERO,
        };
        for point in &mut pieces.points {
            let height = (*point - start).dot(axis);
            if height <= 0.0 {
                continue;
            }
            let offset = aside(*point);
            *point = match deformation {
                Deformation::Twist(rate) => {
                    let (sin, cos) = libm::sincos(rate * height);
                    start + axis * height + offset * cos + axis.cross(offset) * sin
                }
                Deformation::Taper(rate) => {
                    let factor = 1.0 + rate * height;
                    if factor <= 0.0 {
                        return Err(SolidError::TightBend { at: *point });
                    }
                    start + axis * height + offset * factor
                }
                Deformation::Bend(rate, _) if rate != 0.0 => {
                    let radius = 1.0 / rate;
                    let depth = offset.dot(towards);
                    if (1.0 - depth * rate) <= 0.0 {
                        return Err(SolidError::TightBend { at: *point });
                    }
                    let (sin, cos) = libm::sincos(rate * height);
                    let side = offset - towards * depth;
                    start
                        + side
                        + axis * ((radius - depth) * sin)
                        + towards * (radius - (radius - depth) * cos)
                }
                Deformation::Bend(..) => *point,
            };
        }
        pieces.solid(tolerance)
    }

    /// The solid after moving its surface by a height in mm that depends on the place and the
    /// direction there. Sharp edges stay where they are.
    ///
    /// Triangles are divided until their sides are at most `step` mm long. Only what lies in the box
    /// changes, if there is one.
    ///
    /// # References
    ///
    /// - [Displacement mapping](https://en.wikipedia.org/wiki/Displacement_mapping)
    pub fn textured(
        &self,
        step: f64,
        sharp: f64,
        within: Option<Bounds3>,
        height: impl Fn(Point3, Vec3) -> f64,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        tolerance.validate()?;
        let mut pieces = Pieces::new(self);
        pieces.shorten(step.max(tolerance.fit), within)?;
        let fine = pieces.solid(tolerance)?;
        let (normals, is_sharp) = directions(&fine, sharp);
        let mut pieces = Pieces::new(&fine);
        let mut moves = vec![None; pieces.points.len()];
        for (triangle, normals) in pieces.triangles.iter().zip(normals) {
            for (&vertex, normal) in triangle.iter().zip(normals) {
                moves[vertex as usize] = Some(normal);
            }
        }
        for half_edge in (0..is_sharp.len()).filter(|&half_edge| is_sharp[half_edge]) {
            for vertex in ends(&pieces.triangles, half_edge) {
                moves[vertex as usize] = None;
            }
        }
        for (point, normal) in pieces.points.iter_mut().zip(moves) {
            let is_inside = within.is_none_or(|within| within.contains(*point));
            if let Some(normal) = normal.filter(|_| is_inside) {
                *point = *point + normal * height(*point, normal);
            }
        }
        let solid = pieces.solid(tolerance)?;
        // Most of the small triangles are not needed.
        if solid.is_closed() {
            solid.simplified(tolerance.fit, tolerance)
        } else {
            Ok(solid)
        }
    }

    /// The same form with fewer triangles. Details smaller than `error` mm may disappear.
    ///
    /// Triangles disappear when two neighbouring points become one. Each point keeps the planes of
    /// all original triangles that it stands for. The pair with the smallest sum of squared
    /// distances to them comes first, which a quadric tells without visiting the planes. The two
    /// only become one point if it is at most `error` away from every one of the planes.
    ///
    /// # References
    ///
    /// - M. Garland and P. S. Heckbert (1997), *Surface simplification using quadric error
    ///   metrics*,
    ///   [doi:10.1145/258734.258849](https://doi.org/10.1145/258734.258849)
    pub fn simplified(&self, error: f64, tolerance: &Tolerance) -> Result<Self, SolidError> {
        tolerance.validate()?;
        if !self.is_closed() {
            return Err(SolidError::Open);
        }
        let mut reduction = Reduction::new(self, 10.0 * tolerance.grid);
        reduction.run(error);
        reduction.pieces.solid(tolerance)
    }

    /// The same form without the vertices inside of a box that it does not need: those within a flat area
    /// or on a straight edge. All others stay where they are, and no part of the surface moves by more than a
    /// tenth of `fit`.
    ///
    /// The result never has more defects than this solid. If that is not possible, it stays as it is.
    ///
    /// # References
    ///
    /// - M. Garland and P. S. Heckbert (1997), *Surface simplification using quadric error
    ///   metrics*,
    ///   [doi:10.1145/258734.258849](https://doi.org/10.1145/258734.258849)
    pub fn without_spare_vertices(
        &self,
        within: Bounds3,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        tolerance.validate()?;
        if !self.is_closed() {
            return Err(SolidError::Open);
        }
        let mut reduction = Reduction::new(self, 10.0 * tolerance.grid);
        let within = within.expanded(tolerance.fit).unwrap_or(within);
        let points = reduction.pieces.points.iter();
        reduction.is_fixed = points.map(|&point| !within.contains(point)).collect();
        reduction.run(0.1 * tolerance.fit);
        let less = reduction.pieces.solid(tolerance)?;
        let is_sound = less.is_closed()
            && less.shells() == self.shells()
            && less.defects().len() <= self.defects().len();
        Ok(if is_sound { less } else { self.clone() })
    }
}

/// The tangents at both ends of each sharp edge, from the end with the smaller number.
fn creases(solid: &Solid, is_sharp: &[bool], sharp: f64) -> BTreeMap<[u32; 2], [Vec3; 2]> {
    let mesh = solid.mesh();
    let sides = (0..is_sharp.len()).filter(|&half_edge| is_sharp[half_edge]);
    let mut sides: Vec<[u32; 2]> = sides
        .map(|half_edge| ends(mesh.triangles(), half_edge))
        .map(|[a, b]| key(a, b))
        .collect();
    sides.sort_unstable();
    sides.dedup();
    let mut around: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    for &[a, b] in &sides {
        around.entry(a).or_default().push(b);
        around.entry(b).or_default().push(a);
    }
    let point = |vertex: u32| mesh.vertices()[vertex as usize];
    // The direction at `from` towards `to`: that of the circle through both neighbours, unless
    // there is a corner.
    let tangent = |from: u32, to: u32| {
        let ahead = point(to) - point(from);
        let own = ahead.normalized().unwrap_or(Vec3::ZERO);
        let others = &around[&from];
        let other = others.iter().find(|&&other| other != to);
        let Some(&other) = other.filter(|_| others.len() == 2) else {
            return own;
        };
        let behind = point(from) - point(other);
        if behind.angle_to(ahead) > sharp {
            return own;
        }
        // A long side next to a short one is where a straight line becomes an arc.
        let (long, short) = if ahead.norm() > behind.norm() {
            (ahead, behind)
        } else {
            (behind, ahead)
        };
        if long.norm() > 4.0 * short.norm() {
            return long.normalized().unwrap_or(own);
        }
        let mean = ahead / ahead.norm_squared() + behind / behind.norm_squared();
        mean.normalized().unwrap_or(own)
    };
    let both = |[a, b]: [u32; 2]| ([a, b], [tangent(a, b), -tangent(b, a)]);
    sides.into_iter().map(both).collect()
}

/// The sum of squared distances to some planes: `pᵀAp + 2b·p + c`, with `p` relative to a
/// common origin.
#[derive(Debug, Clone, Copy, Default)]
struct Quadric([f64; 10]);

impl Quadric {
    fn of_plane(n: Vec3, d: f64) -> Self {
        Self([
            n.x * n.x,
            n.x * n.y,
            n.x * n.z,
            n.y * n.y,
            n.y * n.z,
            n.z * n.z,
            n.x * d,
            n.y * d,
            n.z * d,
            d * d,
        ])
    }

    fn plus(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] + other.0[i]))
    }

    fn at(self, p: Vec3) -> f64 {
        let [xx, xy, xz, yy, yz, zz, x, y, z, one] = self.0;
        let square = xx * p.x * p.x + yy * p.y * p.y + zz * p.z * p.z;
        let mixed = xy * p.x * p.y + xz * p.x * p.z + yz * p.y * p.z;
        (square + 2.0 * (mixed + x * p.x + y * p.y + z * p.z) + one).max(0.0)
    }
}

/// Two neighbours that may become one point. The cheapest is the greatest.
struct Candidate {
    cost: f64,
    ends: [u32; 2],
    /// How often each end had changed.
    versions: [u32; 2],
    place: Point3,
}

impl PartialEq for Candidate {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Candidate {}

impl PartialOrd for Candidate {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Candidate {
    fn cmp(&self, other: &Self) -> Ordering {
        let by_cost = other.cost.total_cmp(&self.cost);
        by_cost.then_with(|| other.ends.cmp(&self.ends))
    }
}

struct Reduction {
    pieces: Pieces,
    center: Point3,
    quadrics: Vec<Quadric>,
    /// The planes of the original triangles that each vertex stands for, in order.
    origins: Vec<Vec<u32>>,
    /// The different planes: normals, and distances from the common origin.
    planes: Vec<(Vec3, f64)>,
    versions: Vec<u32>,
    /// The triangles at each vertex. Those that disappeared have equal corners.
    around: Vec<Vec<u32>>,
    /// The smallest height of a new triangle, in mm.
    thinnest: f64,
    /// The vertices that stay where they are.
    is_fixed: Vec<bool>,
}

impl Reduction {
    fn new(solid: &Solid, thinnest: f64) -> Self {
        let pieces = Pieces::new(solid);
        let center = solid.bounds().center();
        let count = pieces.points.len();
        let mut quadrics = vec![Quadric::default(); count];
        let mut around = vec![Vec::new(); count];
        let mut origins = vec![Vec::new(); count];
        // Triangles in the same plane count once, or large flat faces would take very long.
        let mut planes = Vec::new();
        let mut names = BTreeMap::new();
        for (index, corners) in solid.mesh().corners().enumerate() {
            let [a, b, c] = corners;
            let normal = (b - a).cross(c - a).normalized();
            for vertex in pieces.triangles[index] {
                around[vertex as usize].push(index as u32);
                if let Some(normal) = normal {
                    let distance = -normal.dot(a - center);
                    let name = [normal.x, normal.y, normal.z, distance];
                    let name = name.map(|value| (value * 1e9).round() as i64);
                    let name = *names.entry(name).or_insert_with(|| {
                        planes.push((normal, distance));
                        planes.len() as u32 - 1
                    });
                    origins[vertex as usize].push(name);
                    let plane = Quadric::of_plane(normal, distance);
                    quadrics[vertex as usize] = quadrics[vertex as usize].plus(plane);
                }
            }
        }
        for origins in &mut origins {
            origins.sort_unstable();
            origins.dedup();
        }
        Self {
            pieces,
            center,
            quadrics,
            origins,
            planes,
            versions: vec![0; count],
            around,
            thinnest,
            is_fixed: vec![false; count],
        }
    }

    fn point(&self, vertex: u32) -> Point3 {
        self.pieces.points[vertex as usize]
    }

    fn candidate(&self, ends: [u32; 2]) -> Candidate {
        let [a, b] = ends.map(|vertex| vertex as usize);
        let quadric = self.quadrics[a].plus(self.quadrics[b]);
        let [p, q] = ends.map(|vertex| self.point(vertex));
        let places = match ends.map(|vertex| self.is_fixed[vertex as usize]) {
            [true, _] => [p; 3],
            [_, true] => [q; 3],
            _ => [p, q, p.midpoint(q)],
        };
        let costs = places.map(|place| (quadric.at(place - self.center), place));
        let mut best = costs[0];
        for other in costs {
            if other.0 < best.0 {
                best = other;
            }
        }
        Candidate {
            // In flat places all are equally good. Short sides first, or one point would become the
            // neighbour of all others.
            cost: best.0 + 1e-6 * (q - p).norm_squared(),
            ends,
            versions: [self.versions[a], self.versions[b]],
            place: best.1,
        }
    }

    fn neighbours(&self, vertex: u32) -> Vec<u32> {
        let triangles = self.around[vertex as usize].iter();
        let corners = triangles.flat_map(|&t| self.pieces.triangles[t as usize]);
        let mut found: Vec<u32> = corners.filter(|&other| other != vertex).collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    fn run(&mut self, error: f64) {
        let mut queue = BinaryHeap::new();
        for vertex in 0..self.pieces.points.len() as u32 {
            for other in self.neighbours(vertex).into_iter().filter(|&o| o > vertex) {
                queue.push(self.candidate([vertex, other]));
            }
        }
        while let Some(candidate) = queue.pop() {
            let [kept, lost] = candidate.ends;
            let versions = candidate.ends.map(|vertex| self.versions[vertex as usize]);
            let is_fixed = candidate.ends.map(|end| self.is_fixed[end as usize]);
            if versions != candidate.versions
                || is_fixed == [true; 2]
                || !self.is_close(&candidate, error)
                || !self.is_possible(&candidate)
            {
                continue;
            }
            self.pieces.points[kept as usize] = candidate.place;
            self.is_fixed[kept as usize] = is_fixed.contains(&true);
            let other = self.quadrics[lost as usize];
            self.quadrics[kept as usize] = self.quadrics[kept as usize].plus(other);
            let origins = std::mem::take(&mut self.origins[lost as usize]);
            let own = &mut self.origins[kept as usize];
            own.extend(origins);
            own.sort_unstable();
            own.dedup();
            let mut all = std::mem::take(&mut self.around[lost as usize]);
            all.extend(&self.around[kept as usize]);
            all.sort_unstable();
            all.dedup();
            for &index in &all {
                for corner in &mut self.pieces.triangles[index as usize] {
                    if *corner == lost {
                        *corner = kept;
                    }
                }
            }
            let is_flat = |[a, b, c]: [u32; 3]| a == b || b == c || c == a;
            let (gone, all): (Vec<u32>, Vec<u32>) = all
                .into_iter()
                .partition(|&index| is_flat(self.pieces.triangles[index as usize]));
            for index in gone {
                for vertex in self.pieces.triangles[index as usize] {
                    self.around[vertex as usize].retain(|&other| other != index);
                }
            }
            self.around[kept as usize] = all;
            self.versions[lost as usize] += 1;
            self.versions[kept as usize] += 1;
            for other in self.neighbours(kept) {
                queue.push(self.candidate([kept.min(other), kept.max(other)]));
            }
        }
        let is_flat = |[a, b, c]: &[u32; 3]| a == b || b == c || c == a;
        self.pieces.triangles.retain(|triangle| !is_flat(triangle));
    }

    fn is_close(&self, candidate: &Candidate, error: f64) -> bool {
        let place = candidate.place - self.center;
        candidate.ends.into_iter().all(|vertex| {
            self.origins[vertex as usize].iter().all(|&index| {
                let (normal, distance) = self.planes[index as usize];
                (normal.dot(place) + distance).abs() <= error
            })
        })
    }

    /// Whether the surface stays closed and no triangle turns over.
    ///
    /// Both ends must have exactly two neighbours in common, or parts of the surface would touch.
    ///
    /// # References
    ///
    /// - [Edge contraction](https://en.wikipedia.org/wiki/Edge_contraction)
    fn is_possible(&self, candidate: &Candidate) -> bool {
        let [a, b] = candidate.ends;
        let others = self.neighbours(b);
        let common = self.neighbours(a).into_iter();
        if common.filter(|n| others.binary_search(n).is_ok()).count() != 2 {
            return false;
        }
        candidate.ends.into_iter().all(|vertex| {
            self.around[vertex as usize].iter().all(|&index| {
                let triangle = self.pieces.triangles[index as usize];
                if triangle.contains(&a) && triangle.contains(&b) {
                    return true; // It disappears.
                }
                let before = triangle.map(|corner| self.point(corner));
                let after = triangle.map(|corner| {
                    if corner == vertex {
                        candidate.place
                    } else {
                        self.point(corner)
                    }
                });
                let normal = |[a, b, c]: [Point3; 3]| (b - a).cross(c - a);
                let (old, new) = (normal(before), normal(after));
                // The height of the triangle over its longest side.
                let is_needle = |corners: [Point3; 3], double: Vec3| {
                    let sides = [0, 1, 2].map(|i| corners[i].distance(corners[(i + 1) % 3]));
                    double.norm() <= self.thinnest * sides.into_iter().fold(0.0, f64::max)
                };
                // Neither turned by much, nor a new needle. Old ones have no reliable direction, and
                // only disappear if they may move.
                if is_needle(before, old) {
                    is_needle(after, new)
                } else {
                    !is_needle(after, new) && new.dot(old) > 0.5 * new.norm() * old.norm()
                }
            })
        })
    }
}

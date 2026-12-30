//! Making a sound solid of a surface with defects.

use std::collections::BTreeMap;

use crate::geometry::{Mesh, Solid, SolidError};
use crate::primitives::{Point3, Tolerance, Vec3};
use crate::topology::{DefectKind, ends};

/// What was changed to make a solid sound.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Mended {
    /// Triangles that were there twice, or that lay on each other and surrounded nothing.
    pub doubled: usize,
    /// Triangles of loose sheets, which hang on the rest at an edge that has enough triangles without
    /// them.
    pub loose: usize,
    /// Triangles that looked to the wrong side.
    pub turned: usize,
    /// Openings that got a cover.
    pub covered: usize,
    /// Edges and points where parts only touched, which are now a little apart.
    pub separated: usize,
}

/// Triangles with the number of the old one that each comes from.
struct Sheet {
    corners: Vec<[Point3; 3]>,
    sources: Vec<usize>,
}

impl Sheet {
    fn of(mesh: &Mesh) -> Self {
        Self {
            corners: mesh.corners().collect(),
            sources: (0..mesh.triangles().len()).collect(),
        }
    }

    fn solid(&self, from: &Solid, tolerance: &Tolerance) -> Result<Solid, SolidError> {
        let sources = self.sources.iter().copied();
        let surfaces = from.mesh().surfaces().chosen(sources);
        Ok(Solid::from_faces(&self.corners, &surfaces, tolerance)?.solid)
    }

    fn keep(&mut self, is_kept: &[bool]) {
        let mut index = 0;
        self.corners.retain(|_| {
            index += 1;
            is_kept[index - 1]
        });
        let mut index = 0;
        self.sources.retain(|_| {
            index += 1;
            is_kept[index - 1]
        });
    }
}

impl Solid {
    /// The solid after an operation on `before`, without edges and points at which parts touch, unless there were
    /// as many before.
    ///
    /// An exact union also finds places far away where a file touches itself. The parts are moved apart there.
    pub(super) fn no_worse_than(
        self,
        before: &Self,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        let most = before.defects().len();
        if self.defects().len() <= most {
            return Ok(self);
        }
        let apart = separated(self.mesh(), tolerance.fit).solid(&self, tolerance)?;
        if apart.is_closed() && apart.defects().len() <= most {
            return Ok(apart);
        }
        let (mended, _) = self.mended(tolerance)?;
        let is_sound = mended.is_closed() && mended.defects().len() <= most;
        is_sound.then_some(mended).ok_or(SolidError::Touching)
    }

    /// A closed solid without defects, as far as that is possible, and what had to change.
    ///
    /// One after another:
    ///
    /// 1. Triangles that are there twice remain once, and pairs that look to opposite sides disappear.
    /// 2. Loose sheets, which end in the open at edges that are complete without them, disappear.
    /// 3. All triangles of a connected part look to the same side, that of most of its area, and the
    ///    outermost parts look outwards.
    /// 4. Openings are covered, as in [`without_hole`](Self::without_hole).
    /// 5. Walls inside of the material disappear, also where bodies overlap: what is inside of any
    ///    body belongs to the solid.
    /// 6. Parts that still only touch at an edge or a point are moved `fit` apart there.
    ///
    /// # References
    ///
    /// - A. Guéziec et al. (2001), *Cutting and stitching: converting sets of polygons to manifold
    ///   surfaces*, [doi:10.1109/2945.928166](https://doi.org/10.1109/2945.928166)
    /// - M. Attene (2010), *A lightweight approach to repairing digitized polygon meshes*,
    ///   [doi:10.1007/s00371-010-0416-3](https://doi.org/10.1007/s00371-010-0416-3)
    pub fn mended(&self, tolerance: &Tolerance) -> Result<(Self, Mended), SolidError> {
        tolerance.validate()?;
        let mut done = Mended::default();
        let mut solid = self.clone();
        let mut sheet = Sheet::of(solid.mesh());
        done.doubled = without_doubles(solid.mesh(), &mut sheet);
        if done.doubled > 0 {
            solid = sheet.solid(&solid, tolerance)?;
        }
        // Without one sheet, another one may turn out to be loose.
        loop {
            let mut sheet = Sheet::of(solid.mesh());
            let count = without_loose(solid.mesh(), &mut sheet);
            if count == 0 {
                break;
            }
            done.loose += count;
            solid = sheet.solid(&solid, tolerance)?;
        }
        let mut sheet = Sheet::of(solid.mesh());
        done.turned = turn(solid.mesh(), &mut sheet, tolerance);
        if done.turned > 0 {
            solid = sheet.solid(&solid, tolerance)?;
        }
        // A cover may close one opening and leave a smaller one, but never more of them.
        let mut open = usize::MAX;
        while !solid.is_closed() {
            let holes = solid.holes(tolerance);
            let openings: Vec<_> = holes
                .iter()
                .filter(|hole| hole.kind == super::HoleKind::Opening)
                .collect();
            if openings.len() >= open {
                return Err(SolidError::Open);
            }
            open = openings.len();
            done.covered += open;
            solid = solid.covered(&openings, tolerance)?;
        }
        if done.covered > 0 {
            let mut sheet = Sheet::of(solid.mesh());
            let turned = turn(solid.mesh(), &mut sheet, tolerance);
            if turned > 0 {
                solid = sheet.solid(&solid, tolerance)?;
            }
        }
        solid = Self::united(&[solid], tolerance)?;
        let defects = solid.defects().len();
        if defects > 0 {
            let apart = separated(solid.mesh(), tolerance.fit).solid(&solid, tolerance)?;
            let left = apart.defects().len();
            if left < defects && apart.is_closed() {
                done.separated = defects - left;
                solid = apart;
            }
        }
        Ok((solid, done))
    }
}

/// Removes triangles between the same points. Returns how many.
fn without_doubles(mesh: &Mesh, sheet: &mut Sheet) -> usize {
    // For each set of points, the triangles that go around it in one and the other direction.
    let mut same: BTreeMap<[u32; 3], [Vec<usize>; 2]> = BTreeMap::new();
    for (index, &corners) in mesh.triangles().iter().enumerate() {
        let [a, b, c] = corners;
        let least = a.min(b).min(c);
        let [_, second, third] = if least == a {
            [a, b, c]
        } else if least == b {
            [b, c, a]
        } else {
            [c, a, b]
        };
        let key = [least, second.min(third), second.max(third)];
        same.entry(key).or_default()[usize::from(second > third)].push(index);
    }
    let mut is_kept = vec![true; mesh.triangles().len()];
    for [forward, backward] in same.values() {
        let kept = usize::from(forward.is_empty() != backward.is_empty());
        for list in [forward, backward] {
            list.iter()
                .skip(kept)
                .for_each(|&index| is_kept[index] = false);
        }
    }
    sheet.keep(&is_kept);
    is_kept.iter().filter(|is_kept| !**is_kept).count()
}

/// The edges with their half-edges.
fn edges(mesh: &Mesh) -> BTreeMap<[u32; 2], Vec<usize>> {
    let mut edges: BTreeMap<[u32; 2], Vec<usize>> = BTreeMap::new();
    for half_edge in 0..3 * mesh.triangles().len() {
        let [a, b] = ends(mesh.triangles(), half_edge);
        edges
            .entry([a.min(b), a.max(b)])
            .or_default()
            .push(half_edge);
    }
    edges
}

/// The number of the part to which each triangle belongs, if edges with more than two triangles do not
/// connect them. The directions of the triangles do not matter.
fn parts(mesh: &Mesh, edges: &BTreeMap<[u32; 2], Vec<usize>>) -> (Vec<usize>, usize) {
    let mut groups = super::reshape::Groups::new(mesh.triangles().len());
    for around in edges.values() {
        if let [a, b] = around[..] {
            groups.join(a / 3, b / 3);
        }
    }
    let mut numbers = BTreeMap::new();
    let all = (0..mesh.triangles().len()).map(|triangle| {
        let count = numbers.len();
        *numbers.entry(groups.find(triangle)).or_insert(count)
    });
    let all = all.collect();
    (all, numbers.len())
}

/// Removes sheets with an open border that hang on edges with at least three triangles. Returns how
/// many triangles.
fn without_loose(mesh: &Mesh, sheet: &mut Sheet) -> usize {
    let has_crowded = mesh.edges().edge_defects().iter();
    let mut has_crowded = has_crowded.map(|defect| defect.0);
    if !has_crowded.any(|kind| kind == DefectKind::CrowdedEdge) {
        return 0;
    }
    let edges = edges(mesh);
    let (parts, count) = parts(mesh, &edges);
    let mut is_open = vec![false; count];
    let mut hangs = vec![false; count];
    for around in edges.values() {
        match around[..] {
            [only] => is_open[parts[only / 3]] = true,
            [_, _] => {}
            _ => around.iter().for_each(|&h| hangs[parts[h / 3]] = true),
        }
    }
    let mut is_loose: Vec<bool> = (0..count)
        .map(|part| is_open[part] && hangs[part])
        .collect();
    // The rest must be complete: an edge may not lose its last but one triangle.
    for around in edges.values().filter(|around| around.len() > 2) {
        let left = around.iter().filter(|&&h| !is_loose[parts[h / 3]]).count();
        if left == 1 {
            around.iter().for_each(|&h| is_loose[parts[h / 3]] = false);
        }
    }
    if is_loose.iter().all(|&is_loose| is_loose) {
        return 0;
    }
    let is_kept: Vec<bool> = parts.iter().map(|&part| !is_loose[part]).collect();
    sheet.keep(&is_kept);
    is_kept.iter().filter(|is_kept| !**is_kept).count()
}

/// Lets the triangles of each part look to the same side, and the parts that are not inside of another
/// one outwards. Returns how many were turned.
///
/// # References
///
/// - [Orientability](https://en.wikipedia.org/wiki/Orientability)
fn turn(mesh: &Mesh, sheet: &mut Sheet, tolerance: &Tolerance) -> usize {
    let edges = edges(mesh);
    let triangles = mesh.triangles();
    let mut neighbours: Vec<Vec<(usize, bool)>> = vec![Vec::new(); triangles.len()];
    for around in edges.values() {
        if let [a, b] = around[..] {
            // Neighbours that look to the same side run along their edge in opposite directions.
            let is_opposite = ends(triangles, a)[0] == ends(triangles, b)[0];
            neighbours[a / 3].push((b / 3, is_opposite));
            neighbours[b / 3].push((a / 3, is_opposite));
        }
    }
    let area = |triangle: usize| {
        let [a, b, c] = sheet.corners[triangle];
        (b - a).cross(c - a).norm()
    };
    let mut is_turned: Vec<Option<bool>> = vec![None; triangles.len()];
    let mut parts: Vec<Vec<usize>> = Vec::new();
    for start in 0..triangles.len() {
        if is_turned[start].is_some() {
            continue;
        }
        is_turned[start] = Some(false);
        let mut part = vec![start];
        let mut next = 0;
        while let Some(&triangle) = part.get(next) {
            next += 1;
            let own = is_turned[triangle] == Some(true);
            for &(other, is_opposite) in &neighbours[triangle] {
                if is_turned[other].is_none() {
                    is_turned[other] = Some(own != is_opposite);
                    part.push(other);
                }
            }
        }
        let sides = part.iter().fold([0.0, 0.0], |mut sides, &triangle| {
            sides[usize::from(is_turned[triangle] == Some(true))] += area(triangle);
            sides
        });
        if sides[1] > sides[0] {
            for &triangle in &part {
                is_turned[triangle] = is_turned[triangle].map(|is_turned| !is_turned);
            }
        }
        parts.push(part);
    }
    let turned = |triangle: usize| is_turned[triangle] == Some(true);
    let corners: Vec<[Point3; 3]> = (0..triangles.len())
        .map(|triangle| {
            let [a, b, c] = sheet.corners[triangle];
            if turned(triangle) {
                [a, c, b]
            } else {
                [a, b, c]
            }
        })
        .collect();
    let volumes: Vec<f64> = parts
        .iter()
        .map(|part| {
            let origin = corners[part[0]][0];
            let signed = part.iter().map(|&triangle| {
                let [a, b, c] = corners[triangle].map(|corner| corner - origin);
                a.dot(b.cross(c)) / 6.0
            });
            signed.sum()
        })
        .collect();
    let mut is_inside_out = vec![false; parts.len()];
    for (index, part) in parts.iter().enumerate() {
        if volumes[index] >= -(tolerance.fit * tolerance.fit * tolerance.fit) {
            continue;
        }
        // Inside of another part, it is a cavity.
        let point = corners[part[0]][0];
        let mut others = parts
            .iter()
            .enumerate()
            .filter(|(other, _)| *other != index);
        is_inside_out[index] = !others.any(|(_, other)| {
            let angles = other.iter().map(|&t| solid_angle(corners[t], point));
            angles.sum::<f64>().abs() > std::f64::consts::TAU
        });
    }
    let mut count = 0;
    for (part, is_inside_out) in parts.iter().zip(is_inside_out) {
        for &triangle in part {
            if turned(triangle) != is_inside_out {
                sheet.corners[triangle].swap(1, 2);
                count += 1;
            }
        }
    }
    count
}

/// The solid angle of a triangle seen from a point, positive if the triangle looks away from it.
///
/// # References
///
/// - A. van Oosterom and J. Strackee (1983), *The solid angle of a plane triangle*,
///   [doi:10.1109/TBME.1983.325207](https://doi.org/10.1109/TBME.1983.325207)
/// - [Solid angle](https://en.wikipedia.org/wiki/Solid_angle#Tetrahedron)
fn solid_angle(corners: [Point3; 3], point: Point3) -> f64 {
    let [a, b, c] = corners.map(|corner| corner - point);
    let [x, y, z] = [a, b, c].map(Vec3::norm);
    let below = x * y * z + a.dot(b) * z + b.dot(c) * x + c.dot(a) * y;
    2.0 * libm::atan2(a.dot(b.cross(c)), below)
}

/// Moves the parts of the surface that meet at an edge or a point apart, by `distance` mm. Each corner
/// moves into the material of its own part.
///
/// Around an edge with several pairs of triangles, those that follow each other with material between
/// them belong together.
fn separated(mesh: &Mesh, distance: f64) -> Sheet {
    let triangles = mesh.triangles();
    let place = |vertex: u32| mesh.vertices()[vertex as usize];
    // The corners of triangles that share a point, connected across the edges.
    let mut fans = super::reshape::Groups::new(3 * triangles.len());
    let corner_at = |half_edge: usize, vertex: u32| {
        let triangle = half_edge / 3;
        let position = triangles[triangle].iter().position(|&v| v == vertex);
        3 * triangle + position.unwrap_or(0)
    };
    for ([a, b], around) in edges(mesh) {
        let mut pairs = Vec::new();
        if let [first, second] = around[..] {
            pairs.push([first, second]);
        } else {
            let axis = (place(b) - place(a)).normalized().unwrap_or(Vec3::Z);
            let across = |half_edge: usize| {
                let third = triangles[half_edge / 3].iter().find(|&&v| v != a && v != b);
                let out = place(third.copied().unwrap_or(a)) - place(a);
                out - axis * out.dot(axis)
            };
            let zero = across(around[0]);
            let side = axis.cross(zero);
            let mut order: Vec<(f64, usize)> = around
                .iter()
                .map(|&half_edge| {
                    let out = across(half_edge);
                    let angle = libm::atan2(out.dot(side) / axis.norm(), out.dot(zero));
                    (angle.rem_euclid(std::f64::consts::TAU), half_edge)
                })
                .collect();
            order.sort_by(|a, b| a.0.total_cmp(&b.0));
            // A triangle that runs along the axis looks to larger angles, so its material is at smaller
            // ones.
            let starts = |half_edge: usize| ends(triangles, half_edge)[0] == a;
            for index in 0..order.len() {
                let [one, other] = [order[index].1, order[(index + 1) % order.len()].1];
                if starts(other) && !starts(one) {
                    pairs.push([one, other]);
                }
            }
        }
        for [one, other] in pairs {
            for vertex in [a, b] {
                fans.join(corner_at(one, vertex), corner_at(other, vertex));
            }
        }
    }
    // How many fans each point has, and into which direction each one goes.
    let mut directions: BTreeMap<usize, Vec3> = BTreeMap::new();
    let mut count: BTreeMap<u32, usize> = BTreeMap::new();
    for (triangle, corners) in triangles.iter().enumerate() {
        let [a, b, c] = corners.map(place);
        let normal = (b - a).cross(c - a).normalized().unwrap_or(Vec3::ZERO);
        for (position, &vertex) in corners.iter().enumerate() {
            let fan = fans.find(3 * triangle + position);
            if fan == 3 * triangle + position {
                *count.entry(vertex).or_default() += 1;
            }
            let direction = directions.entry(fan).or_insert(Vec3::ZERO);
            *direction -= normal;
        }
    }
    let mut sheet = Sheet::of(mesh);
    for (triangle, corners) in triangles.iter().enumerate() {
        for (position, vertex) in corners.iter().enumerate() {
            if count.get(vertex).is_some_and(|&count| count > 1) {
                let direction = directions[&fans.find(3 * triangle + position)];
                let direction = direction.normalized().unwrap_or(Vec3::ZERO);
                let corner = &mut sheet.corners[triangle][position];
                *corner += direction * distance;
            }
        }
    }
    sheet
}

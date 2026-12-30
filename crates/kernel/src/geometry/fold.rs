//! Parts of a surface that lie on each other after rounding.

use std::collections::{BTreeSet, HashMap};

use crate::primitives::{Bounds2, InfiniteLine, Point2, Point3};
use crate::spatial::overlapping_between;

/// A change of the area by less than this share is only rounding.
const ROUNDING: f64 = 1e-9;
/// How many exchanges there may be for each triangle. Few parts need more than one.
const MOST: usize = 8;

/// The triangles of a surface without folds: places where it goes to a line and comes back at most
/// `limit` mm beside itself. Each triangle comes with the number of the old one whose surface it has.
/// `None` if nothing changes.
///
/// Where two solids share a face, rounding the corners of the result may move its two sides apart,
/// and a film without thickness remains. Its two sides have different triangles. Two triangles that
/// share a side and lie in the same plane are exchanged for the two others with the same four corners,
/// if that makes the area smaller. This closes a fold like a zip. At the end, both triangles
/// have the same corners and disappear.
///
/// Where the surface does not come back, triangles in the same plane are exchanged if that makes them
/// rounder. There is only one best division of a flat area, so both parts of the fold get the same one.
///
/// No vertex moves, so the surface moves by at most `limit`, and it stays closed.
///
/// # References
///
/// - [Flip graph](https://en.wikipedia.org/wiki/Flip_graph), for the exchange of the side of two triangles
/// - [Minimal surface](https://en.wikipedia.org/wiki/Minimal_surface), for the area as what decides
pub(super) fn without_folds(
    points: &[Point3],
    triangles: &[[u32; 3]],
    seeds: impl Iterator<Item = usize>,
    limit: f64,
) -> Option<(Vec<[u32; 3]>, Vec<usize>)> {
    let mut pending: BTreeSet<usize> = seeds.collect();
    if pending.is_empty() {
        return None;
    }
    let mut folding = Folding {
        points,
        limit,
        triangles: triangles.iter().copied().map(Some).collect(),
        sources: (0..triangles.len()).collect(),
        owners: HashMap::with_capacity(3 * triangles.len()),
    };
    for (index, &triangle) in triangles.iter().enumerate() {
        folding.add(index, triangle);
    }
    let mut is_changed = false;
    for _ in 0..MOST * triangles.len() {
        let Some(index) = pending.pop_first() else {
            break;
        };
        if let Some(changed) = folding.improve(index) {
            is_changed = true;
            pending.extend(changed);
        }
    }
    let Folding {
        triangles, sources, ..
    } = folding;
    let kept = triangles.into_iter().zip(sources);
    let kept = kept.filter_map(|(triangle, source)| Some((triangle?, source)));
    is_changed.then(|| kept.unzip())
}

/// The triangles after dividing them where a vertex lies on a side of them, at most `limit` mm away,
/// and for each one the number of the old one. `None` if nothing changes.
///
/// Where two parts of a surface lie on each other, only one of them may have a corner somewhere. All
/// triangles of a side are divided in the same way, so the surface stays closed. A triangle that is only
/// a line gets pieces with twice the same corner, which have to be left out.
///
/// # References
///
/// - [T-vertices](https://en.wikipedia.org/wiki/T-vertices)
pub(super) fn with_shared_corners(
    points: &[Point3],
    triangles: &[[u32; 3]],
    limit: f64,
) -> Option<(Vec<[u32; 3]>, Vec<usize>)> {
    let name = |[a, b, _]: [u32; 3]| [a.min(b), a.max(b)];
    let all = triangles.iter().flat_map(|&triangle| sides(triangle));
    let mut names: Vec<[u32; 2]> = all.map(name).collect();
    names.sort_unstable();
    names.dedup();
    let place = |vertex: u32| points[vertex as usize];
    let flat = |point: Point3| Bounds2::from_point(Point2::new(point.x, point.y));
    let around = |bounds: Bounds2| bounds.expanded(limit).unwrap_or(bounds);
    let left = |bounds: &Bounds2| bounds.min().x;
    let side_box = |[a, b]: [u32; 2]| around(flat(place(a)).union(flat(place(b))));
    let mut sided: Vec<(Bounds2, [u32; 2])> = names.iter().map(|&n| (side_box(n), n)).collect();
    sided.sort_by(|a, b| left(&a.0).total_cmp(&left(&b.0)).then(a.1.cmp(&b.1)));
    let mut corners: Vec<(Bounds2, u32)> = (0..points.len() as u32)
        .map(|vertex| (flat(place(vertex)), vertex))
        .collect();
    corners.sort_by(|a, b| left(&a.0).total_cmp(&left(&b.0)).then(a.1.cmp(&b.1)));
    let side_boxes: Vec<Bounds2> = sided.iter().map(|side| side.0).collect();
    let corner_boxes: Vec<Bounds2> = corners.iter().map(|corner| corner.0).collect();

    let mut found: HashMap<[u32; 2], Vec<(f64, u32)>> = HashMap::new();
    overlapping_between(&side_boxes, &corner_boxes, |side, corner| {
        let ([a, b], vertex) = (sided[side].1, corners[corner].1);
        let (start, end, point) = (place(a), place(b), place(vertex));
        let Some(line) = InfiniteLine::through(start, end) else {
            return;
        };
        let along = line.position_of(point);
        let is_inside = limit < along && along < start.distance(end) - limit;
        if vertex != a && vertex != b && is_inside && line.distance(point) <= limit {
            found.entry([a, b]).or_default().push((along, vertex));
        }
    });
    if found.is_empty() {
        return None;
    }
    for corners in found.values_mut() {
        corners.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    }
    let (mut pieces, mut sources) = (Vec::with_capacity(triangles.len()), Vec::new());
    for (index, &triangle) in triangles.iter().enumerate() {
        let new = sides(triangle).map(|side| {
            let own = found.get(&name(side)).into_iter().flatten();
            let mut own: Vec<u32> = own.map(|corner| corner.1).collect();
            if side[0] > side[1] {
                own.reverse();
            }
            own
        });
        divide(triangle, &new, &mut pieces);
        sources.resize(pieces.len(), index);
    }
    Some((pieces, sources))
}

/// The triangles after dividing each one that has vertices in its middle, at most `limit` mm away, at
/// the first of them, and the number of the old one for each. `None` if nothing changes.
///
/// # References
///
/// - [Barycentric coordinate system](https://en.wikipedia.org/wiki/Barycentric_coordinate_system)
pub(super) fn with_inner_corners(
    points: &[Point3],
    triangles: &[[u32; 3]],
    limit: f64,
) -> Option<(Vec<[u32; 3]>, Vec<usize>)> {
    let place = |vertex: u32| points[vertex as usize];
    let flat = |vertex: u32| Bounds2::from_point(Point2::new(place(vertex).x, place(vertex).y));
    let left = |bounds: &Bounds2| bounds.min().x;
    let sorted = |mut boxes: Vec<(Bounds2, usize)>| {
        boxes.sort_by(|a, b| left(&a.0).total_cmp(&left(&b.0)).then(a.1.cmp(&b.1)));
        let result: (Vec<Bounds2>, Vec<usize>) = boxes.into_iter().unzip();
        result
    };
    let faces = triangles.iter().map(|triangle| {
        let [a, b, c] = triangle.map(flat);
        let bounds = a.union(b).union(c);
        bounds.expanded(limit).unwrap_or(bounds)
    });
    let (face_boxes, faces) = sorted(faces.zip(0..).collect());
    let corners = (0..points.len()).map(|vertex| (flat(vertex as u32), vertex));
    let (corner_boxes, corners) = sorted(corners.collect());
    let mut inner: Vec<Option<u32>> = vec![None; triangles.len()];
    overlapping_between(&face_boxes, &corner_boxes, |face, corner| {
        let (face, vertex) = (faces[face], corners[corner] as u32);
        let triangle = triangles[face];
        if triangle.contains(&vertex) || inner[face].is_some_and(|known| known <= vertex) {
            return;
        }
        let [a, b, c] = triangle.map(place);
        let point = place(vertex);
        let Some(normal) = (b - a).cross(c - a).normalized() else {
            return;
        };
        let is_inside = [[a, b], [b, c], [c, a]].into_iter().all(|[a, b]| {
            let distance = (b - a).cross(point - a).dot(normal);
            distance > limit * a.distance(b)
        });
        if is_inside && normal.dot(point - a).abs() <= limit {
            inner[face] = Some(vertex);
        }
    });
    if inner.iter().all(Option::is_none) {
        return None;
    }
    let (mut pieces, mut sources) = (Vec::with_capacity(triangles.len()), Vec::new());
    for (index, (&triangle, corner)) in triangles.iter().zip(inner).enumerate() {
        match corner {
            Some(corner) => pieces.extend(sides(triangle).map(|[a, b, _]| [a, b, corner])),
            None => pieces.push(triangle),
        }
        sources.resize(pieces.len(), index);
    }
    Some((pieces, sources))
}

/// Divides a triangle at new corners of its sides, which are given in order for each of them.
pub(crate) fn divide<P: Copy>(corners: [P; 3], sides: &[Vec<P>; 3], pieces: &mut Vec<[P; 3]>) {
    let Some(longest) = (0..3)
        .max_by_key(|&i| sides[i].len())
        .filter(|&i| !sides[i].is_empty())
    else {
        pieces.push(corners);
        return;
    };
    let turn = |i: usize| (longest + i) % 3;
    let [a, b, c] = [0, 1, 2].map(|i| corners[turn(i)]);
    let points = &sides[longest];
    let middle = points.len() / 2;
    let new = points[middle];
    let (before, after) = (points[..middle].to_vec(), points[middle + 1..].to_vec());
    let [next, last] = [1, 2].map(|i| sides[turn(i)].clone());
    divide([a, new, c], &[before, Vec::new(), last], pieces);
    divide([new, b, c], &[after, next, Vec::new()], pieces);
}

fn sides([a, b, c]: [u32; 3]) -> [[u32; 3]; 3] {
    [[a, b, c], [b, c, a], [c, a, b]]
}

struct Folding<'a> {
    points: &'a [Point3],
    limit: f64,
    /// `None` for those that disappeared.
    triangles: Vec<Option<[u32; 3]>>,
    sources: Vec<usize>,
    /// The triangles that have a side in some direction.
    owners: HashMap<[u32; 2], Vec<usize>>,
}

impl Folding<'_> {
    fn add(&mut self, index: usize, triangle: [u32; 3]) {
        self.triangles[index] = Some(triangle);
        for [a, b, _] in sides(triangle) {
            self.owners.entry([a, b]).or_default().push(index);
        }
    }

    fn remove(&mut self, index: usize) {
        let Some(triangle) = self.triangles[index].take() else {
            return;
        };
        for [a, b, _] in sides(triangle) {
            if let Some(owners) = self.owners.get_mut(&[a, b]) {
                owners.retain(|&owner| owner != index);
            }
        }
    }

    /// Exchanges or removes a triangle and one of its neighbours, if that is better. Returns the
    /// triangles that should be looked at again.
    fn improve(&mut self, index: usize) -> Option<Vec<usize>> {
        let triangle = self.triangles[index]?;
        for [a, b, c] in sides(triangle) {
            let owners = self.owners.get(&[b, a]).cloned().unwrap_or_default();
            // The same triangle from behind comes first.
            let far = |other: usize| {
                let mut corners = self.triangles[other].into_iter().flatten();
                corners.find(|&corner| corner != a && corner != b)
            };
            let mut others: Vec<(bool, usize, u32)> = owners
                .into_iter()
                .filter_map(|other| far(other).map(|d| (d != c, other, d)))
                .collect();
            others.sort_unstable();
            for (is_different, other, d) in others {
                let old = [[a, b, c], [b, a, d]];
                let new = [[a, d, c], [d, b, c]];
                if is_different && !self.is_better(old, new) {
                    continue;
                }
                self.remove(index);
                self.remove(other);
                if is_different {
                    // Each piece keeps the surface of the triangle whose side it has.
                    self.add(index, new[0]);
                    self.add(other, new[1]);
                }
                let around = old.into_iter().flat_map(sides);
                let around = around.flat_map(|[a, b, _]| [[a, b], [b, a]]);
                let around = around.filter_map(|side| self.owners.get(&side)).flatten();
                let mut changed: Vec<usize> = around.copied().collect();
                changed.extend([index, other]);
                return Some(changed);
            }
        }
        None
    }

    /// How many triangles have a side in one of its directions.
    fn uses(&self, [a, b]: [u32; 2]) -> usize {
        let owners = [[a, b], [b, a]].map(|side| self.owners.get(&side).map_or(0, Vec::len));
        owners[0] + owners[1]
    }

    /// Whether two triangles in the same plane are nearer to closing a fold than two others.
    fn is_better(&self, old: [[u32; 3]; 2], new: [[u32; 3]; 2]) -> bool {
        let [a, b, c] = old[0].map(|corner| self.points[corner as usize]);
        let d = self.points[old[1][2] as usize];
        let double = |triangle: [u32; 3]| {
            let [a, b, c] = triangle.map(|corner| self.points[corner as usize]);
            (b - a).cross(c - a).norm()
        };
        let areas = old.map(double);
        let volume = (b - a).cross(c - a).dot(d - a).abs();
        // The height of the fourth corner above the larger triangle.
        if volume > self.limit * areas[0].max(areas[1]) {
            return false;
        }
        let (before, after) = (areas[0] + areas[1], new.map(double).iter().sum::<f64>());
        let change = before - after;
        if change.abs() > ROUNDING * before {
            return change > 0.0;
        }
        let is_thin = |triangle: &[u32; 3]| {
            let lengths = sides(*triangle)
                .map(|[a, b, _]| self.points[a as usize].distance(self.points[b as usize]));
            double(*triangle) <= self.limit * lengths.into_iter().fold(0.0, f64::max)
        };
        let thin = |triangles: &[[u32; 3]]| triangles.iter().filter(|t| is_thin(t)).count();
        let (thin_before, thin_after) = (thin(&old), thin(&new));
        if thin_before != thin_after {
            return thin_after < thin_before;
        }
        let [a, b, c, d] = [old[0][0], old[0][1], old[0][2], old[1][2]];
        let normals = old.map(|triangle| {
            let [a, b, c] = triangle.map(|corner| self.points[corner as usize]);
            (b - a).cross(c - a)
        });
        let is_fold = normals[0].dot(normals[1]) < 0.0;
        // Both parts of a fold get the same triangles, because there is only one best division.
        if is_fold {
            let length = |a: u32, b: u32| self.points[a as usize].distance(self.points[b as usize]);
            return length(c, d) < (1.0 - ROUNDING) * length(a, b);
        }
        self.uses([a, b]) == 2 && self.is_rounder([a, b, c, d])
    }

    /// Whether the line from the third to the fourth of four corners divides them into better triangles
    /// than that between the first two: the angles opposite to it are smaller together. If they are
    /// equal, the line from the corner with the lowest number is better.
    ///
    /// The sum of two angles is more than half a turn if that of their cotangents is negative.
    ///
    /// # References
    ///
    /// - [Delaunay triangulation](https://en.wikipedia.org/wiki/Delaunay_triangulation#Visual_Delaunay_definition:_Flipping)
    /// - C. L. Lawson (1977), *Software for C¹ surface interpolation*,
    ///   [doi:10.1016/B978-0-12-587260-7.50011-X](https://doi.org/10.1016/B978-0-12-587260-7.50011-X)
    fn is_rounder(&self, [a, b, c, d]: [u32; 4]) -> bool {
        const EQUAL: f64 = 1e-6;
        let place = |corner: u32| self.points[corner as usize];
        let cotangent = |at: u32| {
            let (u, v) = (place(a) - place(at), place(b) - place(at));
            u.dot(v) / u.cross(v).norm()
        };
        let sum = cotangent(c) + cotangent(d);
        if sum.abs() > EQUAL {
            return sum < 0.0;
        }
        c.min(d) < a.min(b)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    /// A film over a square, whose sides are divided along different diagonals.
    #[test]
    fn a_film_disappears() {
        for height in [0.0, 1e-9] {
            let corners = [[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
            let mut points = corners.map(|[x, y]| Point3::new(x, y, 0.0));
            points[2].z = height;
            let triangles = [[0, 1, 2], [0, 2, 3], [1, 0, 3], [1, 3, 2]];
            let (left, _) = without_folds(&points, &triangles, 0..4, 1e-6).unwrap();
            assert_eq!(left, [[0; 3]; 0]);
        }
    }

    #[test]
    fn a_solid_stays() {
        let corners = [[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        let points = corners.map(|[x, y, z]| Point3::new(x, y, z));
        let triangles = [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]];
        assert_eq!(without_folds(&points, &triangles, 0..4, 1e-6), None);
    }
}

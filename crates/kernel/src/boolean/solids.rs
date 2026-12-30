//! Union, difference and intersection of solids.
//!
//! 0. Where round faces lie on the same surface, they get the same triangles (`shared.rs`).
//! 1. Exact predicates find where each triangle touches others, of both solids or of the
//!    same one. Points are kept exact: each is defined by the triangles that meet there.
//! 2. Each triangle is divided along those lines. Then two triangles share a side, a
//!    corner or nothing. Where several lie in the same place, only the first one remains.
//! 3. Triangles that are connected by sides without others form patches. A line from one point
//!    of each patch crosses the solids, which tells how often each of them surrounds both sides
//!    of the patch.
//! 4. The patches with the inside on one side only are the surface of the result.
//!
//! Counting how often a solid surrounds a point also gives the right result if its surface
//! crosses itself, or if its parts overlap. Only the last step rounds points, and removes the
//! triangles that are only a line afterwards.
//!
//! This is the method of Zhou et al., with two differences: a triangulation that follows the
//! lines replaces that of Delaunay, and coplanar triangles need no triangulation of their own,
//! because only one of them is kept. Methods that divide space instead (EMBER) are faster for
//! large meshes, but need coordinates of few bits.
//!
//! # References
//!
//! - Q. Zhou, E. Grinspun, D. Zorin and A. Jacobson (2016), *Mesh arrangements for solid
//!   geometry*, [doi:10.1145/2897824.2925901](https://doi.org/10.1145/2897824.2925901)
//! - P. Guigue and O. Devillers (2005), *Fast and robust triangle-triangle overlap test using
//!   orientation predicates*,
//!   [doi:10.1201/b10628-19](https://doi.org/10.1201/b10628-19)

use std::cmp::Ordering;
use std::collections::HashMap;

use super::shared::with_shared_surfaces;
use super::triangulation::{Place, Side, triangulate};
use crate::geometry::{Solid, SolidError, Surfaces};
use crate::numeric::{Exact, Orientation, orientation_2d, orientation_3d};
use crate::primitives::exact::{CrossingInSpace, EdgeCrossing, Turn, WeightedMean};
use crate::primitives::{Bounds2, Bounds3, ExactPoint3, Point2, Point3, Tolerance};
use crate::spatial::{overlapping_between, overlapping_pairs};

/// Largest width of an interval, in grid steps, whose middle is used as the result.
const MAX_WIDTH: f64 = 1e-3;

/// Largest width of an interval, in mm, of a point that is compared with many faces.
const WIDEST: f64 = 1e-9;

/// Two sides of a surface that are this many grid steps apart may only be apart because corners on
/// both of them were rounded and joined.
const FILM: f64 = 4.0;

/// The number of a point that has none yet.
const NEW: u32 = u32::MAX;

/// Which solid a triangle belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operand {
    First,
    Second,
}

impl Solid {
    /// Everything that is in at least one of two solids.
    ///
    /// Both surfaces must be closed. They may cross themselves, and may share faces with each
    /// other. Decisions are exact, and the corners of the result are rounded.
    ///
    /// # References
    ///
    /// - [Constructive solid geometry](https://en.wikipedia.org/wiki/Constructive_solid_geometry)
    pub fn union(&self, other: &Self, tolerance: &Tolerance) -> Result<Self, SolidError> {
        self.combined(other, |[a, b]| a > 0 || b > 0, tolerance)
    }

    /// Everything that is in both solids. See [`union`](Self::union).
    pub fn intersection(&self, other: &Self, tolerance: &Tolerance) -> Result<Self, SolidError> {
        self.combined(other, |[a, b]| a > 0 && b > 0, tolerance)
    }

    /// Everything that is in this solid but not in the other. See [`union`](Self::union).
    pub fn difference(&self, other: &Self, tolerance: &Tolerance) -> Result<Self, SolidError> {
        self.combined(other, |[a, b]| a > 0 && b <= 0, tolerance)
    }

    /// Everything that is in at least one of several solids, in a single step. See
    /// [`union`](Self::union).
    pub fn united(solids: &[Self], tolerance: &Tolerance) -> Result<Self, SolidError> {
        if !solids.iter().all(Self::is_closed) {
            return Err(SolidError::Open);
        }
        let all = solids.iter().flat_map(|solid| solid.mesh().corners());
        let all: Vec<_> = all.map(|corners| (corners, Operand::First)).collect();
        let surfaces = surfaces_of(solids.iter());
        Self::from_arrangement(&all, &surfaces, |[count, _]| count > 0, tolerance)
    }

    fn combined(
        &self,
        other: &Self,
        is_inside: impl Fn([i32; 2]) -> bool,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        if !(self.is_closed() && other.is_closed()) {
            return Err(SolidError::Open);
        }
        let first = self
            .mesh()
            .corners()
            .map(|corners| (corners, Operand::First));
        let second = other
            .mesh()
            .corners()
            .map(|corners| (corners, Operand::Second));
        let triangles: Vec<_> = first.chain(second).collect();
        let surfaces = surfaces_of([self, other].into_iter());
        Self::from_arrangement(&triangles, &surfaces, is_inside, tolerance)
    }

    /// The solid of the points where `is_inside` holds. It receives how often the triangles of
    /// each operand surround a point. They must form closed surfaces, with any crossings.
    pub(crate) fn from_arrangement(
        triangles: &[([Point3; 3], Operand)],
        surfaces: &Surfaces,
        is_inside: impl Fn([i32; 2]) -> bool,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        tolerance.validate()?;
        if triangles.len() > Self::MAX_TRIANGLES {
            let count = triangles.len();
            return Err(SolidError::TooManyTriangles { count });
        }
        let is_finite = |point: &Point3| (*point - Point3::ORIGIN).norm().is_finite();
        let broken = |(corners, _): &([Point3; 3], Operand)| !corners.iter().all(is_finite);
        if let Some(index) = triangles.iter().position(broken) {
            return Err(SolidError::NotFinite { index });
        }
        let shared = with_shared_surfaces(triangles, surfaces, tolerance);
        let (triangles, surfaces) = shared
            .as_ref()
            .map_or((triangles, surfaces), |(triangles, surfaces)| {
                (triangles.as_slice(), surfaces)
            });
        let mut arrangement = Arrangement::new(triangles);
        arrangement.divide();
        let (surface, sources) = arrangement.surface(is_inside, MAX_WIDTH * tolerance.grid);
        let surfaces = surfaces.chosen(sources.into_iter());
        let solid = Self::from_faces(&surface, &surfaces, tolerance)?.solid;
        // Rounding leaves them where a line of contact ends beside a corner. Without this, each
        // boolean of a long chain would find more places where the surface crosses itself.
        let solid = solid
            .without_folds(tolerance.grid)
            .ok_or(SolidError::Empty)?;
        let solid = solid.without_slivers(tolerance.grid);
        let solid = solid
            .without_folds(tolerance.grid)
            .ok_or(SolidError::Empty)?;
        solid
            .without_films(FILM * tolerance.grid)
            .ok_or(SolidError::Empty)
    }
}

/// The surfaces of the triangles of some solids, one after another.
fn surfaces_of<'a>(solids: impl Iterator<Item = &'a Solid>) -> Surfaces {
    Surfaces::joined(solids.map(|solid| {
        let mesh = solid.mesh();
        (mesh.surfaces(), mesh.triangles().len())
    }))
}

/// An input triangle with area.
struct Face {
    corners: [Point3; 3],
    /// The numbers of its corners.
    points: [u32; 3],
    operand: Operand,
    view: View,
    /// Its place in the input.
    source: usize,
}

/// A direction along one of the axes in which a triangle has an area, and how it looks from
/// there.
#[derive(Clone, Copy)]
struct View {
    axis: usize,
    /// Whether its corners run counter-clockwise, seen from the tip of the axis.
    is_front: bool,
}

/// Something in a face where it touches another one: a line, or a point if both ends are equal.
type Contact = (u32, [u32; 2]);

/// Part of a face.
struct Tile {
    points: [u32; 3],
    face: u32,
}

/// How often each operand surrounds the two sides of a tile.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Sides {
    /// Where the normal points to.
    front: [i32; 2],
    back: [i32; 2],
}

struct Arrangement {
    faces: Vec<Face>,
    points: Vec<ExactPoint3>,
    tiles: Vec<Tile>,
}

fn coordinates(point: Point3) -> [f64; 3] {
    [point.x, point.y, point.z]
}

/// The two coordinates that remain when looking along an axis, so that X, Y and the axis are
/// right-handed.
fn flat([x, y, z]: [f64; 3], axis: usize) -> [f64; 2] {
    [[y, z], [z, x], [x, y]][axis]
}

fn flat_turn(corners: [Point3; 3], axis: usize) -> Orientation {
    let [a, b, c] = corners.map(|corner| flat(coordinates(corner), axis));
    orientation_2d(a, b, c)
}

fn height(corners: [Point3; 3], point: Point3) -> Ordering {
    let [a, b, c] = corners.map(coordinates);
    orientation_3d(a, b, c, coordinates(point))
}

impl View {
    /// The view that shows the triangle largest, or `None` if it has no area.
    fn new(corners: [Point3; 3]) -> Option<Self> {
        let [a, b, c] = corners;
        let normal = coordinates(Point3::ORIGIN + (b - a).cross(c - a));
        let mut axes = [0, 1, 2];
        axes.sort_by(|&i, &j| normal[j].abs().total_cmp(&normal[i].abs()));
        axes.into_iter()
            .find_map(|axis| match flat_turn(corners, axis) {
                Orientation::Collinear => None,
                turn => Some(Self {
                    axis,
                    is_front: turn == Orientation::CounterClockwise,
                }),
            })
    }
}

impl Face {
    /// Whether a point of the plane of this face is in it, or on its border.
    fn contains(&self, point: Point3) -> bool {
        let [a, b, c] = self.corners;
        let turns = [[a, b], [b, c], [c, a]].map(|[a, b]| flat_turn([a, b, point], self.view.axis));
        agree(turns)
    }

    fn bounds(&self) -> Bounds3 {
        let [a, b, c] = self.corners.map(Bounds3::from_point);
        a.union(b).union(c)
    }

    /// The box around it, seen along an axis.
    fn flat_bounds(&self, axis: usize) -> Bounds2 {
        let [a, b, c] = self.corners.map(|corner| {
            let [x, y] = flat(coordinates(corner), axis);
            Bounds2::from_point(Point2::new(x, y))
        });
        a.union(b).union(c)
    }
}

/// Whether no two of three turns are opposite.
fn agree(turns: [Orientation; 3]) -> bool {
    !(turns.contains(&Orientation::Clockwise) && turns.contains(&Orientation::CounterClockwise))
}

impl Arrangement {
    fn new(triangles: &[([Point3; 3], Operand)]) -> Self {
        // Adding zero turns a negative zero into a positive one.
        let clean = |p: Point3| Point3::new(p.x + 0.0, p.y + 0.0, p.z + 0.0);
        let compare = |a: &Point3, b: &Point3| {
            let (a, b) = (coordinates(*a), coordinates(*b));
            let orders = [0, 1, 2].map(|axis| a[axis].total_cmp(&b[axis]));
            orders[0].then(orders[1]).then(orders[2])
        };
        let all = triangles.iter().flat_map(|(corners, _)| corners.map(clean));
        let mut points: Vec<Point3> = all.collect();
        points.sort_unstable_by(compare);
        points.dedup();
        let faces = triangles
            .iter()
            .enumerate()
            .filter_map(|(source, &(corners, operand))| {
                let corners = corners.map(clean);
                // A triangle without area surrounds nothing, and others touch its sides too.
                let view = View::new(corners)?;
                let number = |corner: Point3| {
                    let found = points.binary_search_by(|point| compare(point, &corner));
                    found.expect("all corners are in the list") as u32
                };
                Some(Face {
                    corners,
                    points: corners.map(number),
                    operand,
                    view,
                    source,
                })
            });
        Self {
            faces: faces.collect(),
            points: points.iter().copied().map(ExactPoint3::from).collect(),
            tiles: Vec::new(),
        }
    }

    /// Steps 1 and 2.
    fn divide(&mut self) {
        let mut order: Vec<u32> = (0..self.faces.len() as u32).collect();
        let left = |&face: &u32| self.faces[face as usize].flat_bounds(2).min().x;
        order.sort_by(|a, b| left(a).total_cmp(&left(b)));
        let boxes = order
            .iter()
            .map(|&face| self.faces[face as usize].flat_bounds(2));
        let boxes: Vec<Bounds2> = boxes.collect();
        let bounds: Vec<Bounds3> = self.faces.iter().map(Face::bounds).collect();
        let mut touching = Touching {
            faces: &self.faces,
            points: &mut self.points,
            known: HashMap::new(),
            contacts: Vec::new(),
            coplanar: Vec::new(),
        };
        overlapping_pairs(&boxes, |i, j| {
            let (a, b) = (order[i].min(order[j]), order[i].max(order[j]));
            if bounds[a as usize].intersects(bounds[b as usize]) {
                touching.compare(a, b);
            }
        });
        let Touching {
            mut contacts,
            mut coplanar,
            ..
        } = touching;
        contacts.sort_unstable();
        contacts.dedup();
        coplanar.sort_unstable();

        let mut contacts = contacts.as_slice();
        let mut coplanar = coplanar.as_slice();
        // The points that may have several numbers.
        let mut doubtful = Vec::new();
        for index in 0..self.faces.len() as u32 {
            let own = contacts.partition_point(|contact| contact.0 == index);
            let above = coplanar.partition_point(|pair| pair.0 == index);
            let first = self.tiles.len();
            if own == 0 {
                self.tiles.push(Tile {
                    points: self.faces[index as usize].points,
                    face: index,
                });
            } else {
                self.divide_face(index, &contacts[..own]);
                doubtful.extend(self.tiles[first..].iter().flat_map(|tile| tile.points));
            }
            // An earlier face in the same plane has the area that it shares with this one.
            for &(_, earlier) in &coplanar[..above] {
                let mut kept = first;
                for tile in first..self.tiles.len() {
                    if !self.is_covered(tile, earlier) {
                        self.tiles.swap(kept, tile);
                        kept += 1;
                    }
                }
                self.tiles.truncate(kept);
            }
            (contacts, coplanar) = (&contacts[own..], &coplanar[above..]);
        }
        self.join_points(doubtful);
    }

    /// Divides a face along its contacts.
    fn divide_face(&mut self, index: u32, contacts: &[Contact]) {
        let face = &self.faces[index as usize];
        let [a, b, c] = face.points;
        let mut numbers: Vec<u32> = vec![a, b, c];
        numbers.extend(contacts.iter().flat_map(|contact| contact.1));
        numbers.sort_unstable();
        numbers.dedup();
        let position = |number: u32| numbers.partition_point(|&other| other < number) as u32;
        let points = numbers
            .iter()
            .map(|&number| FacePoint::new(number, &self.points[number as usize], face.view));
        let border = [[a, b], [b, c], [c, a]].map(|ends| Side {
            ends: ends.map(position),
            winding: 1,
        });
        let inner = contacts.iter().map(|contact| Side {
            ends: contact.1.map(position),
            winding: 0,
        });
        let sides: Vec<Side> = border.into_iter().chain(inner).collect();
        let result = triangulate(points.collect(), &sides);

        // Only the points that are used, because lines may continue outside the face.
        let mut numbers: Vec<u32> = result.points.iter().map(|point| point.number).collect();
        for triangle in result.triangles {
            let points = triangle.map(|corner| {
                let number = &mut numbers[corner as usize];
                if *number == NEW {
                    *number = self.points.len() as u32;
                    self.points
                        .push(result.points[corner as usize].in_space(face.view));
                }
                *number
            });
            self.tiles.push(Tile {
                points,
                face: index,
            });
        }
    }

    /// Whether a tile is in an earlier face of the same plane.
    fn is_covered(&self, tile: usize, face: u32) -> bool {
        let face = &self.faces[face as usize];
        let middle = self.inner_point(&self.tiles[tile], 0);
        agree(flat_turns(&middle, face, face.view.axis))
    }

    /// A point of a tile that is not on its border. There is another one for each attempt.
    ///
    /// # References
    ///
    /// - [Barycentric coordinate system](https://en.wikipedia.org/wiki/Barycentric_coordinate_system)
    fn inner_point(&self, tile: &Tile, attempt: u32) -> ExactPoint3 {
        let [a, b, c] = tile.points.map(|point| &self.points[point as usize]);
        let n = f64::from(attempt);
        let weights = [1.0, 1.0 + n, 1.0 + n * (n + 2.0)].map(Exact::new);
        let [r, s, t] = weights.each_ref();
        let inputs = [
            &a.x, &a.y, &a.z, &b.x, &b.y, &b.z, &c.x, &c.y, &c.z, r, s, t,
        ];
        let [x, y, z] = Exact::calculate::<WeightedMean, 12, 3>(inputs.map(Exact::clone));
        // Where almost parallel faces cross, nothing is known about the point without its exact value.
        // It would have to be compared with every face, each time with very long fractions.
        let [x, y, z] = [x, y, z].map(|coordinate| coordinate.narrowed(WIDEST));
        ExactPoint3 { x, y, z }
    }

    /// Gives points at the same place the same number.
    fn join_points(&mut self, mut numbers: Vec<u32>) {
        numbers.sort_unstable();
        numbers.dedup();
        let compare = |&a: &u32, &b: &u32| {
            if a == b {
                return Ordering::Equal;
            }
            let (a, b) = (&self.points[a as usize], &self.points[b as usize]);
            let by_y = || a.y.cmp(&b.y);
            a.x.cmp(&b.x).then_with(by_y).then_with(|| a.z.cmp(&b.z))
        };
        numbers.sort_by(compare);
        let mut joined: Vec<u32> = (0..self.points.len() as u32).collect();
        for same in numbers.chunk_by(|a, b| compare(a, b) == Ordering::Equal) {
            for &number in same {
                joined[number as usize] = same[0]; // The smallest, because the sort is stable.
            }
        }
        for tile in &mut self.tiles {
            tile.points = tile.points.map(|point| joined[point as usize]);
        }
    }

    /// Steps 3 and 4. Also tells of which triangle of the input each one is a part.
    fn surface(
        &self,
        is_inside: impl Fn([i32; 2]) -> bool,
        precision: f64,
    ) -> (Vec<[Point3; 3]>, Vec<usize>) {
        let sides = self.classify();
        let mut rounded: Vec<Option<Point3>> = vec![None; self.points.len()];
        let (mut surface, mut sources) = (Vec::new(), Vec::new());
        for (tile, sides) in self.tiles.iter().zip(sides) {
            let is_turned = match (is_inside(sides.front), is_inside(sides.back)) {
                (false, true) => false,
                (true, false) => true,
                _ => continue,
            };
            let [a, b, c] = tile.points.map(|point| {
                let position = &mut rounded[point as usize];
                *position.get_or_insert_with(|| round(&self.points[point as usize], precision))
            });
            surface.push(if is_turned { [a, c, b] } else { [a, b, c] });
            sources.push(self.faces[tile.face as usize].source);
        }
        (surface, sources)
    }

    /// How often the operands surround both sides of each tile.
    fn classify(&self) -> Vec<Sides> {
        // The sides of the tiles, next to those of others at the same place.
        let mut edges: Vec<([u32; 2], u32, bool)> = Vec::with_capacity(3 * self.tiles.len());
        for (index, tile) in (0..).zip(&self.tiles) {
            let [a, b, c] = tile.points;
            for [start, end] in [[a, b], [b, c], [c, a]] {
                edges.push(([start.min(end), start.max(end)], index, start < end));
            }
        }
        edges.sort_unstable();
        // For each tile, its neighbours and whether they look to the same side.
        let mut links: Vec<[Option<(u32, bool)>; 3]> = vec![[None; 3]; self.tiles.len()];
        for edge in edges.chunk_by(|a, b| a.0 == b.0) {
            if let &[(_, a, forward), (_, b, other)] = edge {
                for (tile, neighbour) in [(a, b), (b, a)] {
                    let free = links[tile as usize].iter_mut().find(|link| link.is_none());
                    *free.expect("a tile has three sides") = Some((neighbour, forward != other));
                }
            }
        }

        // One tile of each patch, and for each tile its patch and whether both look alike.
        let mut leaders: Vec<u32> = Vec::new();
        let mut patches: Vec<Option<(u32, bool)>> = vec![None; self.tiles.len()];
        let mut pending = Vec::new();
        for start in 0..self.tiles.len() as u32 {
            if patches[start as usize].is_some() {
                continue;
            }
            let patch = leaders.len() as u32;
            leaders.push(start);
            patches[start as usize] = Some((patch, true));
            pending.push((start, true));
            while let Some((tile, is_alike)) = pending.pop() {
                for (neighbour, is_same) in links[tile as usize].iter().flatten() {
                    let place = &mut patches[*neighbour as usize];
                    if place.is_none() {
                        *place = Some((patch, is_alike == *is_same));
                        pending.push((*neighbour, is_alike == *is_same));
                    }
                }
            }
        }

        let found = self.surrounding(&leaders);
        let sides = patches.into_iter().flatten().map(|(patch, is_alike)| {
            let Sides { front, back } = found[patch as usize];
            if is_alike {
                Sides { front, back }
            } else {
                Sides {
                    front: back,
                    back: front,
                }
            }
        });
        sides.collect()
    }

    /// Counts what a line from the middle of each tile crosses. If it meets the border of
    /// a face, it starts again from another point.
    ///
    /// # References
    ///
    /// - [Point in polygon](https://en.wikipedia.org/wiki/Point_in_polygon#Ray_casting_algorithm)
    /// - [Winding number](https://en.wikipedia.org/wiki/Winding_number)
    fn surrounding(&self, tiles: &[u32]) -> Vec<Sides> {
        let none = Sides {
            front: [0; 2],
            back: [0; 2],
        };
        let mut found = vec![none; tiles.len()];
        for axis in 0..3 {
            let view =
                |&index: &usize| self.faces[self.tiles[tiles[index] as usize].face as usize].view;
            let mut pending: Vec<usize> = (0..tiles.len())
                .filter(|index| view(index).axis == axis)
                .collect();
            if pending.is_empty() {
                continue;
            }
            let bounds: Vec<Bounds2> = self.faces.iter().map(|f| f.flat_bounds(axis)).collect();
            for attempt in 0.. {
                let starts = pending
                    .iter()
                    .map(|&index| self.inner_point(&self.tiles[tiles[index] as usize], attempt));
                let starts: Vec<ExactPoint3> = starts.collect();
                let boxes = starts
                    .iter()
                    .map(|start| FacePoint::seen(start, axis).bounds());
                let boxes: Vec<Bounds2> = boxes.collect();
                // `None` once it met a border.
                let mut counts = vec![Some(none); starts.len()];
                overlapping_between(&boxes, &bounds, |start, face| {
                    let face = &self.faces[face];
                    let is_counted =
                        |sides: &mut Sides| count_crossing(&starts[start], face, axis, sides);
                    if !counts[start].as_mut().is_some_and(is_counted) {
                        counts[start] = None;
                    }
                });
                let mut unknown = Vec::new();
                for (index, counts) in pending.into_iter().zip(counts) {
                    match counts {
                        Some(Sides { front, back }) if view(&index).is_front => {
                            found[index] = Sides { front, back };
                        }
                        Some(Sides { front, back }) => {
                            found[index] = Sides {
                                front: back,
                                back: front,
                            };
                        }
                        None => unknown.push(index),
                    }
                }
                pending = unknown;
                if pending.is_empty() {
                    break;
                }
            }
        }
        found
    }
}

/// Adds what a line upwards from a point crosses in a face. The front is above the point, and the
/// back below. Returns `false` if the line meets the border of the face.
fn count_crossing(start: &ExactPoint3, face: &Face, axis: usize, sides: &mut Sides) -> bool {
    let turns = flat_turns(start, face, axis);
    if !agree(turns) {
        return true;
    }
    if turns.contains(&Orientation::Collinear) {
        return false;
    }
    let is_front = turns[0] == Orientation::CounterClockwise;
    let [a, b, c] = face.corners.map(ExactPoint3::from);
    let height = ExactPoint3::orientation(&a, &b, &c, start);
    let below = if is_front {
        Ordering::Less
    } else {
        Ordering::Greater
    };
    let step = if is_front { 1 } else { -1 };
    if height == below {
        sides.front[face.operand as usize] += step;
    }
    if height == below || height == Ordering::Equal {
        sides.back[face.operand as usize] += step;
    }
    true
}

/// How the sides of a face turn around a point, seen along an axis.
fn flat_turns(point: &ExactPoint3, face: &Face, axis: usize) -> [Orientation; 3] {
    let [x, y] = seen(point, axis);
    let [a, b, c] = face
        .corners
        .map(|corner| flat(coordinates(corner), axis).map(Exact::new));
    [[&a, &b], [&b, &c], [&c, &a]]
        .map(|[a, b]| Exact::sign_of::<Turn, 6>([&a[0], &a[1], &b[0], &b[1], x, y]).into())
}

fn seen(point: &ExactPoint3, axis: usize) -> [&Exact; 2] {
    let ExactPoint3 { x, y, z } = point;
    [[y, z], [z, x], [x, y]][axis]
}

/// The nearest number that both sides of a face have in common after small errors: a multiple of
/// `2⁻⁴⁰`, which is about 10⁻¹² mm.
///
/// Points that should be the same, or have the same height, are calculated in several ways, and the
/// results differ in their last digits. Large numbers have no more digits than this anyway.
///
/// # References
///
/// - [Fixed-point arithmetic](https://en.wikipedia.org/wiki/Fixed-point_arithmetic)
pub(super) fn settled(value: f64) -> f64 {
    const STEPS: f64 = (1_u64 << 40) as f64;
    libm::rint(value * STEPS) / STEPS
}

/// The point with `f64` coordinates, at most `precision` mm away. Those that are not known exactly
/// are [settled](settled).
fn round(point: &ExactPoint3, precision: f64) -> Point3 {
    let [x, y, z] = [&point.x, &point.y, &point.z].map(|coordinate| {
        let interval = coordinate.interval();
        if interval.width() <= precision {
            interval
                .single()
                .unwrap_or_else(|| settled(interval.midpoint()))
        } else {
            coordinate.to_f64()
        }
    });
    Point3::new(x, y, z)
}

/// A point of a face, in the coordinates in which the face runs counter-clockwise.
#[derive(Clone)]
struct FacePoint {
    number: u32,
    x: Exact,
    y: Exact,
    z: Exact,
}

impl FacePoint {
    fn new(number: u32, point: &ExactPoint3, view: View) -> Self {
        let mut point = Self::seen(point, view.axis);
        if !view.is_front {
            std::mem::swap(&mut point.x, &mut point.y);
        }
        Self { number, ..point }
    }

    /// A point seen along an axis, which becomes Z.
    fn seen(point: &ExactPoint3, axis: usize) -> Self {
        let ExactPoint3 { x, y, z } = point.clone();
        let [x, y, z] = [
            [y.clone(), z.clone(), x.clone()],
            [z.clone(), x.clone(), y.clone()],
            [x, y, z],
        ][axis]
            .clone();
        Self {
            number: NEW,
            x,
            y,
            z,
        }
    }

    fn in_space(&self, view: View) -> ExactPoint3 {
        let (mut x, mut y, z) = (self.x.clone(), self.y.clone(), self.z.clone());
        if !view.is_front {
            std::mem::swap(&mut x, &mut y);
        }
        match view.axis {
            0 => ExactPoint3 { x: z, y: x, z: y },
            1 => ExactPoint3 { x: y, y: z, z: x },
            _ => ExactPoint3 { x, y, z },
        }
    }
}

impl Place for FacePoint {
    fn compare(&self, other: &Self) -> Ordering {
        if self.number == other.number && self.number != NEW {
            return Ordering::Equal;
        }
        self.x.cmp(&other.x).then_with(|| self.y.cmp(&other.y))
    }

    fn turn(a: &Self, b: &Self, c: &Self) -> Orientation {
        Exact::sign_of::<Turn, 6>([&a.x, &a.y, &b.x, &b.y, &c.x, &c.y]).into()
    }

    fn crossing([a, b]: [&Self; 2], [c, d]: [&Self; 2]) -> Self {
        let inputs = [
            &a.x, &a.y, &a.z, &b.x, &b.y, &b.z, &c.x, &c.y, &c.z, &d.x, &d.y, &d.z,
        ];
        let [x, y, z] = Exact::calculate::<CrossingInSpace, 12, 3>(inputs.map(Exact::clone));
        Self {
            number: NEW,
            x,
            y,
            z,
        }
    }

    fn bounds(&self) -> Bounds2 {
        let (x, y) = (self.x.interval(), self.y.interval());
        let low = Bounds2::from_point(Point2::new(x.low(), y.low()));
        low.union(Bounds2::from_point(Point2::new(x.high(), y.high())))
    }
}

/// Step 1: where faces touch.
struct Touching<'a> {
    faces: &'a [Face],
    points: &'a mut Vec<ExactPoint3>,
    /// The numbers of the points where an edge crosses a face.
    known: HashMap<[u32; 3], u32>,
    contacts: Vec<Contact>,
    /// Faces in the same plane that share an area, the later one first.
    coplanar: Vec<(u32, u32)>,
}

impl Touching<'_> {
    fn compare(&mut self, first: u32, second: u32) {
        let (a, b) = (&self.faces[first as usize], &self.faces[second as usize]);
        // On which side of one face the corners of the other are.
        let sides = |of: &Face, face: &Face| {
            [0, 1, 2].map(|i| {
                if face.points.contains(&of.points[i]) {
                    Ordering::Equal
                } else {
                    height(face.corners, of.corners[i])
                }
            })
        };
        let is_apart = |sides: [Ordering; 3]| sides[0].is_ne() && sides == [sides[0]; 3];
        let of_b = sides(b, a);
        if is_apart(of_b) {
            return;
        }
        if of_b.iter().all(|side| side.is_eq()) {
            return self.compare_coplanar(first, second);
        }
        let of_a = sides(a, b);
        if is_apart(of_a) {
            return;
        }
        let mut ends = Vec::new();
        self.crossings(first, second, of_a, &mut ends);
        self.crossings(second, first, of_b, &mut ends);
        // Both faces are convex, so they share a line, whose ends are among these points.
        ends.sort_unstable();
        ends.dedup();
        let mut different: Vec<u32> = Vec::new();
        for end in ends {
            let point = &self.points[end as usize];
            if different
                .iter()
                .all(|&other| self.points[other as usize] != *point)
            {
                different.push(end);
            }
        }
        debug_assert!(different.len() <= 2, "{different:?}");
        if let (Some(&start), Some(&end)) = (different.first(), different.last()) {
            self.add(first, [start, end]);
            self.add(second, [start, end]);
        }
    }

    /// The points of the border of a face that are in another one, which has another plane.
    fn crossings(&mut self, face: u32, other: u32, sides: [Ordering; 3], ends: &mut Vec<u32>) {
        let (face, target) = (&self.faces[face as usize], &self.faces[other as usize]);
        for i in 0..3 {
            let j = (i + 1) % 3;
            let (start, end) = (face.corners[i], face.corners[j]);
            if sides[i].is_eq() {
                if target.points.contains(&face.points[i]) || target.contains(start) {
                    ends.push(face.points[i]);
                }
            } else if sides[j] == sides[i].reverse() {
                // The edge crosses the plane. It crosses the face if it has all sides of it on
                // its left, or all on its right.
                let [a, b, c] = target.corners;
                let turns = [[a, b], [b, c], [c, a]].map(|[a, b]| {
                    let [start, end, a, b] = [start, end, a, b].map(coordinates);
                    orientation_3d(start, end, a, b).into()
                });
                if agree(turns) {
                    let edge = [face.points[i], face.points[j]];
                    let key = [edge[0].min(edge[1]), edge[0].max(edge[1]), other];
                    let points = &mut *self.points;
                    let number = *self.known.entry(key).or_insert_with(|| {
                        let [a, b] = [key[0], key[1]].map(|end| points[end as usize].clone());
                        let [c, d, e] = target.corners.map(ExactPoint3::from);
                        let inputs = [a, b, c, d, e].map(|p| [p.x, p.y, p.z]);
                        let inputs: [Exact; 15] =
                            std::array::from_fn(|i| inputs[i / 3][i % 3].clone());
                        let [x, y, z] = Exact::calculate::<EdgeCrossing, 15, 3>(inputs);
                        points.push(ExactPoint3 { x, y, z });
                        points.len() as u32 - 1
                    });
                    ends.push(number);
                }
            }
        }
    }

    fn compare_coplanar(&mut self, first: u32, second: u32) {
        let (a, b) = (&self.faces[first as usize], &self.faces[second as usize]);
        let axis = a.view.axis;
        // Whether a side of one face has the other one entirely on its outer side.
        let is_separated = |face: &Face, other: &Face| {
            let inner = flat_turn(face.corners, axis);
            (0..3).any(|i| {
                let (start, end) = (face.corners[i], face.corners[(i + 1) % 3]);
                other
                    .corners
                    .iter()
                    .zip(other.points)
                    .all(|(&corner, point)| {
                        point == face.points[i]
                            || point == face.points[(i + 1) % 3]
                            || flat_turn([start, end, corner], axis) != inner
                    })
            })
        };
        let is_apart = is_separated(a, b) || is_separated(b, a);
        for (face, other) in [(first, second), (second, first)] {
            let (target, source) = (&self.faces[face as usize], &self.faces[other as usize]);
            if is_apart {
                // They may still share points of their borders.
                for (&corner, point) in source.corners.iter().zip(source.points) {
                    if !target.points.contains(&point) && target.contains(corner) {
                        self.add(face, [point; 2]);
                    }
                }
            } else {
                let [a, b, c] = source.points;
                for side in [[a, b], [b, c], [c, a]] {
                    self.add(face, side);
                }
            }
        }
        if !is_apart {
            self.coplanar.push((second, first));
        }
    }

    /// Adds a contact, unless it is a corner or a whole side of the face.
    fn add(&mut self, face: u32, [start, end]: [u32; 2]) {
        let own = &self.faces[face as usize].points;
        if !(own.contains(&start) && own.contains(&end)) {
            self.contacts.push((face, [start.min(end), start.max(end)]));
        }
    }
}

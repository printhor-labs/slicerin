//! Gives round faces that lie on the same surface the same triangles.
//!
//! The triangles of a cylinder or a cone are flat strips between lines on the surface. Two solids
//! that share such a surface may be divided along different lines, for example if one was turned.
//! Their strips then cross many times, although the faces are the same, and a boolean would leave
//! thin pieces between them. So before it decides anything:
//!
//! 1. Surfaces that differ by less than the grid become one. From here on, only their numbers are
//!    compared.
//! 2. All lines along which the triangles of a surface are divided are collected.
//! 3. Corners move to the strips between all those lines. They stay on the flat faces and on the
//!    strips of other shared surfaces that meet there.
//! 4. Each side of a triangle that crosses a line gets a corner there, on the surface. Both of its
//!    triangles are divided at it, so the solids stay closed.
//!
//! Corners move at most a few times as far as the strips are from the surface, and new ones are
//! nearer to it than the side was.
//!
//! # References
//!
//! - [Ruled surface](https://en.wikipedia.org/wiki/Ruled_surface)
//! - [Developable surface](https://en.wikipedia.org/wiki/Developable_surface)

use std::collections::{BTreeMap, HashMap};
use std::f64::consts::{PI, TAU};

use super::solids::{Operand, settled};
use crate::geometry::{NO_SURFACE, Surface, Surfaces, divide};
use crate::primitives::{InfiniteLine, Plane, Point3, Tolerance, Vec3};

/// How many times `fit` a corner may move. Otherwise it stays where it is.
const FURTHEST: f64 = 4.0;
/// Planes that meet at a smaller angle, as a sine, do not define a corner together.
const FLATTEST: f64 = 0.05;

/// The share of the grid that a step has to exceed. Smaller ones are only rounding.
const ROUNDING: f64 = 1e-3;

type Triangle = ([Point3; 3], Operand);
/// The coordinates of a point as bits, so that it can be a key.
type Key = [u64; 3];

fn key(point: Point3) -> Key {
    // Adding zero turns a negative zero into a positive one.
    [point.x, point.y, point.z].map(|coordinate| (coordinate + 0.0).to_bits())
}

/// Triangles that surround the same volume, in which round faces on the same surface are divided
/// along the same lines, with their surfaces. `None` if nothing has to change.
pub(super) fn with_shared_surfaces(
    triangles: &[Triangle],
    surfaces: &Surfaces,
    tolerance: &Tolerance,
) -> Option<(Vec<Triangle>, Surfaces)> {
    let (first, shared) = united(surfaces, tolerance.grid);
    if shared.is_empty() {
        return None;
    }
    let number = |triangle: usize| {
        let number = surfaces.number(triangle);
        first.get(number as usize).copied().unwrap_or(NO_SURFACE)
    };
    let mut strips = BTreeMap::new();
    for &surface in &shared {
        let round = surfaces.at(surface).and_then(Round::new);
        let own = (0..triangles.len()).filter(|&triangle| number(triangle) == surface);
        let own: Vec<[Point3; 3]> = own.map(|triangle| triangles[triangle].0).collect();
        let made = round.and_then(|round| Strips::new(round, &own, tolerance.grid));
        if let Some(made) = made {
            strips.insert(surface, made);
        }
    }
    if strips.is_empty() {
        return None;
    }
    let mut division = Division {
        surfaces,
        strips,
        limit: FURTHEST * tolerance.fit,
        near: tolerance.grid,
        corners: HashMap::new(),
        sides: HashMap::new(),
    };
    division.find(triangles, number);

    let mut result = Vec::with_capacity(triangles.len());
    let mut kept = Vec::with_capacity(triangles.len());
    for (index, (corners, operand)) in triangles.iter().enumerate() {
        for piece in division.divided(corners, number(index)) {
            result.push((piece.map(settled_point), *operand));
            kept.push(number(index));
        }
    }
    let surfaces = surfaces.renumbered(kept.into_iter());
    Some((result, surfaces))
}

fn settled_point(point: Point3) -> Point3 {
    Point3::new(settled(point.x), settled(point.y), settled(point.z))
}

/// For each surface, the first one that is the same, and those that are the first of several.
fn united(surfaces: &Surfaces, tolerance: f64) -> (Vec<u32>, Vec<u32>) {
    // Only those with about the same size are compared.
    let size = |surface: &Surface| match surface {
        Surface::Cylinder { radius, .. } => Some(*radius),
        Surface::Cone { angle, .. } => Some(-*angle),
        _ => None,
    };
    let sized = |number| {
        surfaces
            .at(number)
            .and_then(size)
            .map(|size| (size, number))
    };
    let mut order: Vec<(f64, u32)> = (0..surfaces.count()).filter_map(sized).collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    let mut first: Vec<u32> = (0..surfaces.count()).collect();
    let mut shared = Vec::new();
    for (place, &(size, number)) in order.iter().enumerate() {
        if first[number as usize] != number {
            continue;
        }
        let Some(own) = surfaces.at(number) else {
            continue;
        };
        let mut is_shared = false;
        for &(other_size, other) in &order[place + 1..] {
            if other_size - size > tolerance {
                break;
            }
            let is_free = first[other as usize] == other;
            let is_same = surfaces
                .at(other)
                .is_some_and(|surface| own.is_close(surface, tolerance));
            if is_free && is_same {
                first[other as usize] = number;
                is_shared = true;
            }
        }
        if is_shared {
            shared.push(number);
        }
    }
    shared.sort_unstable();
    (first, shared)
}

/// A cylinder or a cone, with the directions from which angles about its axis are measured.
struct Round {
    surface: Surface,
    axis: InfiniteLine<Point3>,
    x: Vec3,
    y: Vec3,
}

impl Round {
    fn new(surface: &Surface) -> Option<Self> {
        let (Surface::Cylinder { axis, .. } | Surface::Cone { axis, .. }) = surface else {
            return None;
        };
        let x = axis.direction().any_perpendicular()?;
        Some(Self {
            surface: surface.clone(),
            axis: *axis,
            x,
            y: axis.direction().cross(x),
        })
    }

    /// The angle of a point about the axis, from 0 to a turn, and its distance from the axis.
    fn polar(&self, point: Point3) -> (f64, f64) {
        let out = point - self.axis.project(point);
        let angle = libm::atan2(out.dot(self.y), out.dot(self.x));
        (angle.rem_euclid(TAU), out.norm())
    }

    fn out(&self, angle: f64) -> Vec3 {
        let (sin, cos) = libm::sincos(angle);
        self.x * cos + self.y * sin
    }

    /// The point of the line on the surface with some angle that is at the height of another one.
    fn on_line(&self, angle: f64, point: Point3) -> Point3 {
        let foot = self.axis.project(point);
        let radius = match &self.surface {
            Surface::Cylinder { radius, .. } => *radius,
            Surface::Cone { angle, .. } => self.axis.position_of(point) * libm::tan(*angle),
            _ => 0.0,
        };
        foot + self.out(angle) * radius
    }
}

/// Where a point is: on a line if even, and between two of them if odd.
type Place = usize;

/// A round surface and all lines along which it is divided.
struct Strips {
    round: Round,
    /// The angles of the lines, sorted.
    angles: Vec<f64>,
    /// Angles that are nearer than this are the same.
    same: f64,
}

impl Strips {
    /// `None` if no side of a triangle crosses a line, so that all of them fit already.
    fn new(round: Round, triangles: &[[Point3; 3]], grid: f64) -> Option<Self> {
        let mut widest: f64 = 0.0;
        let mut angles = Vec::new();
        for &corner in triangles.iter().flatten() {
            let (angle, distance) = round.polar(corner);
            widest = widest.max(distance);
            let is_on = distance > FURTHEST * grid && round.surface.distance(corner) <= grid;
            if is_on {
                angles.push(angle);
            }
        }
        if angles.is_empty() {
            return None;
        }
        let same = FURTHEST * grid / widest;
        angles.sort_by(f64::total_cmp);
        angles.dedup_by(|next, kept| *next - *kept <= same);
        if angles.len() > 1 && angles[angles.len() - 1] - angles[0] >= TAU - same {
            angles.pop();
        }
        let strips = Self {
            round,
            angles,
            same,
        };
        let crosses = |[a, b, c]: &[Point3; 3]| {
            let sides = [[a, b], [b, c], [c, a]];
            sides
                .iter()
                .any(|[a, b]| !strips.crossed(**a, **b).is_empty())
        };
        triangles.iter().any(crosses).then_some(strips)
    }

    /// `None` for a point on the axis, which is on all lines.
    fn place(&self, point: Point3) -> Option<Place> {
        let (angle, distance) = self.round.polar(point);
        if distance == 0.0 {
            return None;
        }
        let count = self.angles.len();
        let next = self.angles.partition_point(|&line| line < angle);
        let gap = |line: usize| {
            let gap = (self.angles[line % count] - angle).rem_euclid(TAU);
            gap.min(TAU - gap)
        };
        let before = (next + count - 1) % count;
        for line in [next % count, before] {
            if gap(line) <= self.same {
                return Some(2 * line);
            }
        }
        Some(2 * before + 1)
    }

    /// The lines between the ends of a side, in order from the first one. Sides that go half
    /// around or more are left out.
    fn crossed(&self, start: Point3, end: Point3) -> Vec<usize> {
        let (Some(from), Some(to)) = (self.place(start), self.place(end)) else {
            return Vec::new();
        };
        let turn = self.round.polar(end).0 - self.round.polar(start).0;
        let turn = turn - TAU * libm::round(turn / TAU);
        if turn.abs() >= PI - self.same || from == to {
            return Vec::new();
        }
        let count = 2 * self.angles.len();
        let (low, high) = if turn > 0.0 { (from, to) } else { (to, from) };
        let steps = (high + count - low) % count;
        let between = (1..steps).map(|step| (low + step) % count);
        let mut lines: Vec<usize> = between
            .filter(|place| place % 2 == 0)
            .map(|place| place / 2)
            .collect();
        if turn < 0.0 {
            lines.reverse();
        }
        lines
    }

    /// The planes that meet in a line: one through the axis, and the one that touches the surface.
    fn line_planes(&self, line: usize, near: Point3) -> Vec<Plane> {
        let angle = self.angles[line];
        let out = self.round.out(angle);
        let across = self.round.axis.direction().cross(out);
        let point = self.round.on_line(angle, near);
        let normal = match &self.round.surface {
            Surface::Cone { angle, .. } => {
                let (sin, cos) = libm::sincos(*angle);
                out * cos - self.round.axis.direction() * sin
            }
            _ => out,
        };
        let planes = [
            Plane::from_normal(self.round.axis.origin(), across),
            Plane::from_normal(point, normal),
        ];
        planes.into_iter().flatten().collect()
    }

    /// The plane of the strip after a line.
    fn strip_plane(&self, line: usize, near: Point3) -> Option<Plane> {
        let next = (line + 1) % self.angles.len();
        let [a, b] = [line, next].map(|line| self.round.on_line(self.angles[line], near));
        let along = match &self.round.surface {
            Surface::Cone { axis, .. } => a - axis.origin(),
            _ => self.round.axis.direction(),
        };
        Plane::from_normal(a, (b - a).cross(along))
    }

    /// The planes on which a point with some place has to be.
    fn planes(&self, place: Option<Place>, near: Point3) -> Vec<Plane> {
        match place {
            None => Vec::new(),
            Some(place) if place % 2 == 0 => self.line_planes(place / 2, near),
            Some(place) => self.strip_plane(place / 2, near).into_iter().collect(),
        }
    }
}

/// The nearest point to another one that is on some planes, if they can be met near it. Planes
/// that are almost defined by those before them do not count.
///
/// Each plane moves the point only in the direction that all planes before it allow. Steps of at most
/// `rounding` are left out, so that points of a vertical line keep exactly the same X and Y.
///
/// # References
///
/// - [Gram–Schmidt process](https://en.wikipedia.org/wiki/Gram%E2%80%93Schmidt_process)
fn on_planes(point: Point3, planes: &[Plane], rounding: f64) -> Point3 {
    let mut fixed: Vec<Vec3> = Vec::new();
    let mut result = point;
    for plane in planes {
        let normal = plane.normal();
        let mut free = normal;
        for direction in &fixed {
            free -= *direction * free.dot(*direction);
        }
        if free.norm() < FLATTEST {
            continue;
        }
        let Some(free) = free.normalized() else {
            continue;
        };
        let step = plane.signed_distance(result) / free.dot(normal);
        if step.abs() > rounding {
            result -= free * step;
        }
        fixed.push(free);
    }
    result
}

/// How the triangles change.
struct Division<'a> {
    surfaces: &'a Surfaces,
    strips: BTreeMap<u32, Strips>,
    /// How far a corner may move.
    limit: f64,
    /// Corners that would move less than this stay.
    near: f64,
    /// Where corners go.
    corners: HashMap<Key, Point3>,
    /// The new corners of each side, from its end with the lower key to the other one.
    sides: HashMap<[Key; 2], Vec<Point3>>,
}

impl Division<'_> {
    fn find(&mut self, triangles: &[Triangle], number: impl Fn(usize) -> u32) {
        // The surfaces at each corner and at each side of the shared faces.
        let mut at_corner: BTreeMap<Key, (Point3, Vec<u32>)> = BTreeMap::new();
        let mut at_side: BTreeMap<[Key; 2], ([Point3; 2], Vec<u32>)> = BTreeMap::new();
        let is_shared = |triangle: usize| self.strips.contains_key(&number(triangle));
        for (corners, _) in (0..triangles.len())
            .filter(|&t| is_shared(t))
            .map(|t| &triangles[t])
        {
            for i in 0..3 {
                let (a, b) = (corners[i], corners[(i + 1) % 3]);
                at_corner.entry(key(a)).or_insert((a, Vec::new()));
                let ends = if key(a) < key(b) { [a, b] } else { [b, a] };
                at_side.entry(ends.map(key)).or_insert((ends, Vec::new()));
            }
        }
        for (index, (corners, _)) in triangles.iter().enumerate() {
            let own = number(index);
            for i in 0..3 {
                let (a, b) = (key(corners[i]), key(corners[(i + 1) % 3]));
                if let Some(found) = at_corner.get_mut(&a) {
                    found.1.push(own);
                }
                if let Some(found) = at_side.get_mut(&[a.min(b), a.max(b)]) {
                    found.1.push(own);
                }
            }
        }
        for (_, around) in at_corner.values_mut() {
            around.sort_unstable();
            around.dedup();
        }
        for (_, around) in at_side.values_mut() {
            around.sort_unstable();
            around.dedup();
        }
        for (name, (point, around)) in &at_corner {
            let place = |surface: u32| self.strips.get(&surface)?.place(*point);
            let moved = self.placed(around, *point, place);
            let is_on_line = around
                .iter()
                .any(|&surface| place(surface).is_some_and(|place| place % 2 == 0));
            let distance = moved.distance(*point);
            // On a line, all corners must agree as well as they can.
            if distance <= self.limit && (is_on_line || distance > self.near) {
                self.corners.insert(*name, moved);
            }
        }
        for (name, ([start, end], around)) in &at_side {
            let mut found: Vec<(f64, Point3)> = Vec::new();
            for surface in around {
                let Some(strips) = self.strips.get(surface) else {
                    continue;
                };
                for line in strips.crossed(*start, *end) {
                    let angle = strips.angles[line];
                    let across = strips.round.axis.direction().cross(strips.round.out(angle));
                    let [before, after] =
                        [*start, *end].map(|p| across.dot(p - strips.round.axis.origin()));
                    let share = (before / (before - after)).clamp(0.0, 1.0);
                    let point = start.lerp(*end, share);
                    let place = |other: u32| {
                        if other == *surface {
                            return Some(2 * line);
                        }
                        self.strips.get(&other)?.place(point)
                    };
                    let moved = self.placed(around, point, place);
                    let is_near = moved.distance(point) <= self.limit;
                    let moved = if is_near {
                        moved
                    } else {
                        strips.round.on_line(angle, point)
                    };
                    found.push((share, moved));
                }
            }
            found.sort_by(|a, b| a.0.total_cmp(&b.0));
            if !found.is_empty() {
                let points = found.into_iter().map(|found| found.1).collect();
                self.sides.insert(*name, points);
            }
        }
    }

    /// The point near another one that is on all surfaces around it.
    fn placed(
        &self,
        around: &[u32],
        point: Point3,
        place: impl Fn(u32) -> Option<Place>,
    ) -> Point3 {
        let line = around.iter().find_map(|&surface| {
            let strips = self.strips.get(&surface)?;
            let line = place(surface).filter(|place| place % 2 == 0)? / 2;
            Some(strips.round.on_line(strips.angles[line], point))
        });
        let planes = self.planes(around, point, place);
        on_planes(line.unwrap_or(point), &planes, ROUNDING * self.near)
    }

    /// The planes at a corner: first those of the lines, then those of the strips, and those of the
    /// flat faces at the end.
    fn planes(
        &self,
        around: &[u32],
        near: Point3,
        place: impl Fn(u32) -> Option<Place>,
    ) -> Vec<Plane> {
        let mut found: Vec<(usize, Vec<Plane>)> = Vec::new();
        for &surface in around {
            if let Some(strips) = self.strips.get(&surface) {
                let place = place(surface);
                let order = place.map_or(1, |place| place % 2);
                found.push((order, strips.planes(place, near)));
            } else if let Some(Surface::Plane(plane)) = self.surfaces.at(surface) {
                found.push((2, vec![*plane]));
            }
        }
        found.sort_by_key(|found| found.0);
        found.into_iter().flat_map(|found| found.1).collect()
    }

    /// The pieces of a triangle.
    fn divided(&self, corners: &[Point3; 3], surface: u32) -> Vec<[Point3; 3]> {
        let mut ring: Vec<(Point3, Option<Place>)> = Vec::new();
        let strips = self.strips.get(&surface);
        let place = |point: Point3| strips.and_then(|strips| strips.place(point));
        let moved = |corner: Point3| *self.corners.get(&key(corner)).unwrap_or(&corner);
        let mut chains: [Vec<Point3>; 3] = Default::default();
        for i in 0..3 {
            let (a, b) = (corners[i], corners[(i + 1) % 3]);
            let (first, last) = (key(a), key(b));
            let mut points = self
                .sides
                .get(&[first.min(last), first.max(last)])
                .cloned()
                .unwrap_or_default();
            if first > last {
                points.reverse();
            }
            ring.push((moved(a), place(a)));
            ring.extend(points.iter().map(|&point| (point, place(point))));
            chains[i] = points;
        }
        let corners = corners.map(moved);
        let mut pieces = Vec::new();
        match strips {
            Some(strips) if ring.len() > 3 => pieces = in_strips(&ring, 2 * strips.angles.len()),
            _ => divide(corners, &chains, &mut pieces),
        }
        pieces.retain(|[a, b, c]| a != b && b != c && c != a);
        pieces
    }
}

/// The triangles of a face after dividing it along the lines of its surface.
fn in_strips(ring: &[(Point3, Option<Place>)], count: usize) -> Vec<[Point3; 3]> {
    // A triangle covers less than half of the turn, so its places follow the largest gap.
    let mut places: Vec<Place> = ring.iter().filter_map(|corner| corner.1).collect();
    places.sort_unstable();
    places.dedup();
    let gap = |i: usize| {
        let next = places[(i + 1) % places.len()];
        (next + count - places[i] - 1) % count
    };
    let Some(widest) = (0..places.len()).max_by_key(|&i| gap(i)) else {
        return Vec::new();
    };
    let start = places[(widest + 1) % places.len()];
    let start = start - start % 2;
    let position = |place: Place| (place + count - start) % count;
    let last = places
        .iter()
        .map(|&place| position(place))
        .max()
        .unwrap_or(0);
    let mut pieces = Vec::new();
    for low in (0..last.max(1)).step_by(2) {
        let is_inside = |place: &Option<Place>| {
            place.is_none_or(|place| (low..=low + 2).contains(&position(place)))
        };
        let strip = ring.iter().filter(|corner| is_inside(&corner.1));
        let strip: Vec<Point3> = strip.map(|corner| corner.0).collect();
        for i in 1..strip.len().saturating_sub(1) {
            pieces.push([strip[0], strip[i], strip[i + 1]]);
        }
    }
    pieces
}

//! Windows and doors: holes through a wall whose other side is not closed.
//!
//! The holes of `selection.rs` are what flat covers over their mouths separate from the outside. A window
//! of a room with a door is not like that: with a cover over it, one can still go in through the door.
//! So what counts here is only the edge of the mouth and the wall around it.

use std::collections::{BTreeMap, BTreeSet};
use std::f64::consts::PI;

use super::patch::patched;
use super::selection::{Hole, HoleKind, SMOOTH, Shape, middle};
use crate::distance::NearSurface;
use crate::geometry::{Solid, SolidError};
use crate::primitives::{Bounds3, Point3, Tolerance, Vec3};
use crate::topology::ends;

/// How far the edges of a doorway turn at least, in radians. Two parallel sides with a lintel turn by half
/// a turn.
const DOORWAY: f64 = 0.85 * PI;
/// Edges that turn the other way by more than this end a doorway.
const BACK: f64 = 0.35;
/// How much deeper a wall may be at one place of its edge than where it is thinnest.
const DEEPER: f64 = 1.3;
/// The largest share of the depth by which the filling reaches into the wall around it, and the most, in mm.
/// Then no gap remains where the wall is not at a right angle to the mouth.
const INTO: (f64, f64) = (0.25, 0.3);

/// The edge of a mouth, with the surface around it on its left.
struct Mouth {
    half_edges: Vec<usize>,
    points: Vec<Point3>,
    /// Whether the last point is connected with the first one by a line on the floor.
    is_doorway: bool,
}

/// A hole through a wall, before it is one.
struct Passage {
    /// The surfaces of the wall inside of the mouth.
    walls: BTreeSet<usize>,
    /// The number of the hole to which the walls belong.
    room: usize,
    near: Vec<Point3>,
    far: Vec<Point3>,
    depth: f64,
}

impl Shape<'_> {
    /// The windows and doors that are not among the other holes, `known`. A room whose windows are all
    /// closed by their covers is one hole, and has its windows as well, since they are much smaller.
    ///
    /// A mouth is a line of convex edges of a continuous surface that runs clockwise around the opening. It
    /// is closed, or it is a doorway, which ends at a floor on both sides. The wall behind these edges
    /// tells how deep the hole is: up to where the thinnest side of it ends.
    pub(super) fn passages(&self, known: &[Hole]) -> Vec<Hole> {
        const NONE: usize = usize::MAX;
        /// How many times larger than all its windows a room is at least.
        const ROOM: f64 = 2.0;
        let mut owner = vec![NONE; self.normals.len()];
        for (index, hole) in known.iter().enumerate() {
            hole.triangles.iter().for_each(|&t| owner[t] = index);
        }
        let (numbers, areas) = self.smooth_areas();
        let mut borders: Vec<Vec<usize>> = vec![Vec::new(); areas.len()];
        let loops = self.borders(&numbers);
        for border in &loops {
            borders[numbers[border[0] / 3]].extend(border);
        }
        // The surfaces with the largest area first: what is outside is larger than what is inside.
        let mut order: Vec<&Vec<usize>> = loops.iter().collect();
        order.sort_by(|a, b| areas[numbers[b[0] / 3]].total_cmp(&areas[numbers[a[0] / 3]]));
        let mut found: Vec<Passage> = Vec::new();
        for mouth in order.into_iter().flat_map(|border| self.mouths(border)) {
            let twins = mouth.half_edges.iter();
            let twins = twins.filter_map(|&half_edge| self.mesh.edges().twin(half_edge));
            let owners: Vec<usize> = twins.map(|twin| owner[twin / 3]).collect();
            // The hole that has most of the edge.
            let room = owners.get(owners.len() / 2).copied().unwrap_or(NONE);
            if known
                .get(room)
                .is_some_and(|room| room.kind != HoleKind::Through)
            {
                continue;
            }
            let Some(passage) = self.passage(&mouth, room, &numbers, &borders) else {
                continue;
            };
            // The same one seen from the other side of the wall, or from a frame around it.
            let is_same = |other: &Passage| {
                let distance = middle(&other.near).distance(middle(&passage.near));
                distance <= 1.5 * other.depth.max(passage.depth)
                    && !other.walls.is_disjoint(&passage.walls)
            };
            if !found.iter().any(is_same) {
                found.push(passage);
            }
        }
        let holes = found.into_iter().filter_map(|passage| {
            let cover = self.cover(&passage.near).ok()?;
            let filling = between(&passage.near, &passage.far, &cover);
            let volume = volume(&filling);
            let fit = self.tolerance.fit;
            (volume > fit * fit * fit).then_some(())?;
            let into = (INTO.0 * passage.depth).min(INTO.1);
            let wide = widened(&passage.far, into);
            let hole = Hole {
                kind: HoleKind::Through,
                triangles: Vec::new(),
                bounds: Bounds3::from_points(passage.near.iter().chain(&passage.far).copied())?,
                filling: between(&passage.near, &wide, &cover),
                mouths: vec![passage.near, passage.far],
                volume,
                borders: Vec::new(),
            };
            Some((passage.room, hole))
        });
        let holes: Vec<(usize, Hole)> = holes.collect();
        let mut sums = vec![0.0; known.len()];
        for (room, hole) in &holes {
            if let Some(sum) = sums.get_mut(*room) {
                *sum += hole.volume;
            }
        }
        // The sections of a simple hole are no windows.
        let is_window = |room: usize| {
            let room = known.get(room).zip(sums.get(room));
            room.is_none_or(|(room, sum)| room.volume > ROOM * sum)
        };
        let holes = holes.into_iter().filter(|(room, _)| is_window(*room));
        holes.map(|(_, hole)| hole).collect()
    }

    /// The number of the continuous surface of each triangle, and the areas of these surfaces.
    fn smooth_areas(&self) -> (Vec<usize>, Vec<f64>) {
        let count = self.normals.len();
        let (mut numbers, mut is_taken) = (vec![0; count], vec![false; count]);
        let mut areas = Vec::new();
        for seed in 0..count {
            if is_taken[seed] {
                continue;
            }
            let members = self.smooth(seed, SMOOTH, f64::INFINITY, &mut is_taken);
            let mut area = 0.0;
            for member in members {
                let [a, b, c] = self.corners(member);
                area += (b - a).cross(c - a).norm() / 2.0;
                numbers[member] = areas.len();
            }
            areas.push(area);
        }
        (numbers, areas)
    }

    fn ends(&self, half_edge: usize) -> [Point3; 2] {
        ends(self.mesh.triangles(), half_edge).map(|vertex| self.mesh.vertices()[vertex as usize])
    }

    /// The parts of a border that go around a mouth.
    fn mouths(&self, border: &[usize]) -> Vec<Mouth> {
        let direction = |half_edge: usize| {
            let [start, end] = self.ends(half_edge);
            (end - start).normalized()
        };
        let normal = |half_edge: usize| self.normals[half_edge / 3];
        // `None` if a triangle is too narrow to tell.
        let is_convex = |half_edge: usize| {
            let twin = self.mesh.edges().twin(half_edge)?;
            let (own, other) = (normal(half_edge)?, self.normals[twin / 3]?);
            Some(own.cross(other).dot(direction(half_edge)?) > 0.0)
        };
        let is_open = |&half_edge: &usize| self.mesh.edges().twin(half_edge).is_none();
        if border.iter().any(is_open) {
            return Vec::new();
        }
        // The angle from one edge to the next one, positive to the left.
        let turn = |from: usize, to: usize| {
            let normal = normal(from).or_else(|| normal(to));
            let (Some(a), Some(b), Some(normal)) = (direction(from), direction(to), normal) else {
                return 0.0;
            };
            libm::atan2(a.cross(b).dot(normal), a.dot(b))
        };
        let count = border.len();
        let turns: Vec<f64> = (0..count)
            .map(|index| turn(border[index], border[(index + 1) % count]))
            .collect();
        let is_bound: Vec<bool> = border
            .iter()
            .map(|&half_edge| is_convex(half_edge) == Some(false))
            .collect();
        let mouth = |half_edges: Vec<usize>, is_doorway: bool| {
            let mut points: Vec<Point3> = half_edges.iter().map(|&h| self.ends(h)[0]).collect();
            if is_doorway && let Some(&last) = half_edges.last() {
                points.push(self.ends(last)[1]);
            }
            Mouth {
                half_edges,
                points,
                is_doorway,
            }
        };
        let Some(start) = is_bound.iter().position(|is_bound| *is_bound) else {
            let is_clockwise = turns.iter().sum::<f64>() < -PI;
            let whole = is_clockwise.then(|| mouth(border.to_vec(), false));
            return whole.into_iter().collect();
        };
        // The runs of convex edges between the others.
        let mut found = Vec::new();
        let mut run: Vec<usize> = Vec::new();
        for step in 1..=count {
            let index = (start + step) % count;
            if !is_bound[index] {
                run.push(index);
                continue;
            }
            let run = std::mem::take(&mut run);
            let inner = run.iter().take(run.len().saturating_sub(1));
            let angles: Vec<f64> = inner.map(|&index| turns[index]).collect();
            let is_doorway =
                angles.iter().sum::<f64>() <= -DOORWAY && angles.iter().all(|&angle| angle <= BACK);
            if is_doorway {
                let half_edges = run.iter().map(|&index| border[index]).collect();
                found.push(mouth(half_edges, true));
            }
        }
        found
    }

    /// Finds how deep the wall is behind a mouth. `borders` has those of all surfaces.
    fn passage(
        &self,
        mouth: &Mouth,
        room: usize,
        numbers: &[usize],
        borders: &[Vec<usize>],
    ) -> Option<Passage> {
        // The surface around a mouth is on the left of its edges, so they run clockwise.
        let into = around(&mouth.points).normalized()?;
        let twins: Vec<usize> = mouth
            .half_edges
            .iter()
            .map(|&half_edge| self.mesh.edges().twin(half_edge))
            .collect::<Option<_>>()?;
        let is_mouth: BTreeSet<usize> = twins.iter().copied().collect();
        let walls: BTreeSet<usize> = twins.iter().map(|twin| numbers[twin / 3]).collect();
        // Where the sides of the walls end that do not run into the hole.
        let far_sides = |wall: usize| -> Vec<[Point3; 2]> {
            let sides = borders[wall].iter().filter(|side| !is_mouth.contains(side));
            let sides = sides.map(|&side| self.ends(side));
            let is_across = |[a, b]: &[Point3; 2]| {
                (*b - *a)
                    .normalized()
                    .is_some_and(|along| along.dot(into).abs() < 0.7)
            };
            sides.filter(is_across).collect()
        };
        let mut depths: Vec<Option<f64>> = vec![None; mouth.points.len()];
        let mut thinnest = f64::INFINITY;
        for &wall in &walls {
            let sides = far_sides(wall);
            let mut own = Vec::new();
            for (index, twin) in twins.iter().enumerate() {
                if numbers[twin / 3] != wall {
                    continue;
                }
                let from = mouth.points[index];
                let depth = self.depth(from, into, &sides);
                own.extend(depth);
                depths[index] = depths[index].or(depth);
            }
            own.sort_by(f64::total_cmp);
            // A few narrow triangles say nothing about the wall.
            let is_part = 50 * own.len() >= twins.len();
            if let Some(&usual) = own.get(own.len() / 2).filter(|_| is_part) {
                thinnest = thinnest.min(usual);
            }
        }
        if !thinnest.is_finite() {
            return None;
        }
        // A floor or a wall that goes on inside does not tell where the hole ends.
        let depth = |own: Option<f64>| {
            let own = own.filter(|own| *own <= DEEPER * thinnest);
            own.unwrap_or(thinnest)
        };
        let far = mouth.points.iter().zip(depths);
        let far: Vec<Point3> = far.map(|(&near, own)| near + into * depth(own)).collect();
        // A doorway is higher than its wall is thick, or it is only a step.
        let size = Bounds3::from_points(mouth.points.iter().copied())?.size();
        if mouth.is_doorway && size.norm() < thinnest {
            return None;
        }
        Some(Passage {
            walls,
            room,
            near: mouth.points.clone(),
            far,
            depth: thinnest,
        })
    }

    /// How far a line from a point goes along a wall to the nearest of its sides.
    fn depth(&self, from: Point3, into: Vec3, sides: &[[Point3; 2]]) -> Option<f64> {
        let nearest = sides.iter().filter_map(|&[a, b]| {
            let flat = |point: Point3| {
                let away = point - from;
                away - into * away.dot(into)
            };
            let (start, end) = (flat(a), flat(b));
            let along = end - start;
            let share = if along.norm_squared() > 0.0 {
                (-start.dot(along) / along.norm_squared()).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let depth = (a.lerp(b, share) - from).dot(into);
            (depth > self.tolerance.fit).then(|| ((start + along * share).norm(), depth))
        });
        let nearest = nearest.min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        nearest.map(|(_, depth)| depth)
    }

    /// The triangles of a cover over a loop, by the numbers of its points.
    fn cover(&self, points: &[Point3]) -> Result<Vec<[usize; 3]>, SolidError> {
        let key = |point: Point3| [point.x, point.y, point.z].map(f64::to_bits);
        let places = points.iter().enumerate();
        let places: BTreeMap<_, _> = places.map(|(index, &point)| (key(point), index)).collect();
        let cover = patched(points, &self.tolerance)?.into_iter();
        // Its corners are the points of the loop.
        Ok(cover
            .map(|corners| corners.map(|corner| places.get(&key(corner)).copied().unwrap_or(0)))
            .collect())
    }
}

/// A closed surface between two loops with the same number of points, whose covers have the same
/// triangles. The first one runs clockwise seen from outside.
fn between(near: &[Point3], far: &[Point3], cover: &[[usize; 3]]) -> Vec<[Point3; 3]> {
    let mut surface: Vec<[Point3; 3]> = Vec::with_capacity(2 * (cover.len() + near.len()));
    surface.extend(cover.iter().map(|corners| corners.map(|index| far[index])));
    // The covers look to opposite sides, away from each other.
    surface.extend(
        cover
            .iter()
            .map(|&[a, b, c]| [a, c, b].map(|index| near[index])),
    );
    let count = near.len();
    for index in 0..count {
        let next = (index + 1) % count;
        surface.push([near[index], near[next], far[next]]);
        surface.push([near[index], far[next], far[index]]);
    }
    surface
}

/// Twice the area of a loop, along its normal.
///
/// # References
///
/// - [Vector area](https://en.wikipedia.org/wiki/Vector_area)
fn around(points: &[Point3]) -> Vec3 {
    let center = middle(points);
    let next = points.iter().cycle().skip(1);
    let crosses = points.iter().zip(next);
    let crosses = crosses.map(|(&a, &b)| (a - center).cross(b - center));
    crosses.fold(Vec3::ZERO, |a, b| a + b)
}

fn volume(surface: &[[Point3; 3]]) -> f64 {
    let origin = surface.first().map_or(Point3::ORIGIN, |first| first[0]);
    let signed = |corners: &[Point3; 3]| {
        let [a, b, c] = corners.map(|corner| corner - origin);
        a.dot(b.cross(c)) / 6.0
    };
    surface.iter().map(signed).sum()
}

/// A loop whose sides are moved outwards by `distance` mm.
fn widened(points: &[Point3], distance: f64) -> Vec<Point3> {
    let Some(normal) = around(points).normalized() else {
        return points.to_vec();
    };
    let count = points.len();
    let outwards = |index: usize| {
        let side = points[(index + 1) % count] - points[index];
        side.cross(normal).normalized()
    };
    (0..count)
        .map(|index| {
            let (before, after) = (outwards((index + count - 1) % count), outwards(index));
            let (before, after) = match (before, after) {
                (Some(before), Some(after)) => (before, after),
                (Some(one), None) | (None, Some(one)) => (one, one),
                (None, None) => return points[index],
            };
            // At sharp corners it moves less than their sides would need.
            points[index] + (before + after) * (distance / (1.0 + before.dot(after)).max(0.5))
        })
        .collect()
}

impl Hole {
    /// What fills a window or a door exactly.
    pub(super) fn passage_filling(
        &self,
        solid: &Solid,
        tolerance: &Tolerance,
    ) -> Result<Solid, SolidError> {
        let filling = Solid::from_triangles(&self.filling, tolerance)?.solid;
        let exact = filling.difference(solid, tolerance)?;
        // The filling reached into the wall, and little pieces may remain in its corners.
        let parts = exact.mesh().edges().component_numbers(|_| true);
        let count = parts.iter().max().map_or(0, |last| last + 1);
        let mut pieces = vec![Vec::new(); count];
        for (corners, &part) in exact.mesh().corners().zip(&parts) {
            pieces[part].push(corners);
        }
        let largest = pieces.into_iter().map(|piece| (volume(&piece), piece));
        let largest = largest.max_by(|a, b| a.0.total_cmp(&b.0));
        let (_, largest) = largest.ok_or(SolidError::Empty)?;
        Ok(Solid::from_triangles(&largest, tolerance)?.solid)
    }

    /// What fits into a window or a door with a gap of `clearance` mm around it. Its ends are flush with
    /// the wall.
    pub(super) fn loose_filling(
        &self,
        solid: &Solid,
        clearance: f64,
        tolerance: &Tolerance,
    ) -> Result<Solid, SolidError> {
        /// Walls that are not at a right angle to the mouth need more than the clearance.
        const FACTORS: [f64; 5] = [1.0, 1.1, 1.25, 1.5, 2.0];
        let [near, far] = [0, 1].map(|index| self.mouths.get(index).map_or(&[][..], |m| m));
        let around = NearSurface::new(solid);
        let limit = clearance - tolerance.fit.min(0.05 * clearance);
        let is_far = |point: Point3| around.closest(point, limit).is_none();
        let shape = Shape::new(solid.mesh(), tolerance);
        for factor in FACTORS {
            let [near, far] = [near, far].map(|loop_| widened(loop_, -factor * clearance));
            let surface = between(&near, &far, &shape.cover(&near)?);
            let made = Solid::from_triangles(&surface, tolerance)?.solid;
            let is_free = made
                .mesh()
                .corners()
                .all(|corners| corners.into_iter().all(is_far) && is_far(middle(&corners)));
            if volume(&surface) > 0.0 && is_free {
                return if made.defects().is_empty() {
                    Ok(made)
                } else {
                    Solid::united(&[made], tolerance)
                };
            }
        }
        Err(SolidError::NoRoom)
    }

    /// Whether it is a window or a door, whose walls belong to other surfaces.
    pub(super) fn is_passage(&self) -> bool {
        !self.filling.is_empty()
    }

    /// How far along the line between two points it first goes through a mouth, from 0 to 1.
    ///
    /// # References
    ///
    /// - [Möller–Trumbore intersection algorithm](https://en.wikipedia.org/wiki/M%C3%B6ller%E2%80%93Trumbore_intersection_algorithm)
    /// - T. Möller and B. Trumbore (1997), *Fast, minimum storage ray-triangle intersection*,
    ///   [doi:10.1080/10867651.1997.10487468](https://doi.org/10.1080/10867651.1997.10487468)
    pub fn crossed(&self, from: Point3, to: Point3) -> Option<f64> {
        let direction = to - from;
        let shares = self
            .mouths
            .iter()
            .flat_map(|mouth| super::selection::fan(mouth));
        // The share and the place in the triangle solve three linear equations.
        let shares = shares.filter_map(|[a, b, c]| {
            let (first, second) = (b - a, c - a);
            let across = direction.cross(second);
            let volume = first.dot(across);
            if volume == 0.0 {
                return None;
            }
            let away = from - a;
            let u = away.dot(across) / volume;
            let other = away.cross(first);
            let v = direction.dot(other) / volume;
            let share = second.dot(other) / volume;
            let is_inside = u >= 0.0 && v >= 0.0 && u + v <= 1.0;
            (is_inside && (0.0..=1.0).contains(&share)).then_some(share)
        });
        shares.min_by(f64::total_cmp)
    }
}

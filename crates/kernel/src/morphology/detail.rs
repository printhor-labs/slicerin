//! Taking details away: holes, bosses, letters, and what is not flat.

use super::reshape::Groups;
use crate::boolean::{Side, triangulate};
use crate::geometry::{Solid, SolidError};
use crate::primitives::{Bounds3, ExactPoint2, Frame, Plane, Point2, Point3, Tolerance, Vec3};
use crate::topology::ends;

impl Solid {
    /// The solid without the details that lie entirely inside a box, such as a hole, a boss or
    /// letters. The flat faces around them are closed.
    ///
    /// Triangles with all corners in the box disappear. The borders that remain must lie in planes.
    /// Those in the same plane are closed together, so that one may lie in another.
    pub fn without_details(
        &self,
        within: Bounds3,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        tolerance.validate()?;
        if !self.is_closed() {
            return Err(SolidError::Open);
        }
        let within = within.expanded(tolerance.fit).unwrap_or(within);
        let mesh = self.mesh();
        let is_lost = |corners: &[Point3; 3]| corners.iter().all(|&corner| within.contains(corner));
        let lost: Vec<bool> = mesh.corners().map(|corners| is_lost(&corners)).collect();
        if !lost.contains(&true) {
            return Err(SolidError::Detail);
        }
        let point = |vertex: u32| mesh.vertices()[vertex as usize];
        self.closed_without(&lost, point, None, tolerance)
    }

    /// The solid without some triangles, whose borders are closed with flat faces. `point` gives
    /// the vertices their places. All borders lie in `plane`, or each one in its own if it is not
    /// known.
    fn closed_without(
        &self,
        lost: &[bool],
        point: impl Fn(u32) -> Point3,
        plane: Option<Plane>,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        let mesh = self.mesh();
        let kept = mesh.triangles().iter().zip(lost);
        let kept = kept.filter(|(_, is_lost)| !**is_lost);
        let mut surface: Vec<[Point3; 3]> = kept.map(|(corners, _)| corners.map(&point)).collect();
        // The sides of lost triangles whose neighbour stays, in the direction of the lost one.
        let border = (0..3 * lost.len()).filter(|&half_edge| {
            let twin = mesh.edges().twin(half_edge);
            lost[half_edge / 3] && twin.is_some_and(|twin| !lost[twin / 3])
        });
        let border = border.map(|half_edge| ends(mesh.triangles(), half_edge));
        let groups = match plane {
            Some(plane) => vec![(plane, border.collect())],
            None => planar_loops(border.collect(), &point, tolerance)?,
        };
        for (plane, sides) in groups {
            let frame = Frame::from_normal(plane.project(Point3::ORIGIN), plane.normal());
            let frame = frame.ok_or(SolidError::Detail)?;
            let mut points = Vec::new();
            let mut around = Vec::new();
            for side in sides {
                let first = points.len() as u32;
                points.extend(side.map(|vertex| {
                    let local = frame.to_local(point(vertex));
                    ExactPoint2::from(Point2::new(local.x, local.y))
                }));
                around.push(Side {
                    ends: [first, first + 1],
                    winding: 1,
                });
            }
            let cover = triangulate(points, &around);
            let places: Vec<Point3> = cover
                .points
                .iter()
                .map(|place| frame.lift(place.to_point()))
                .collect();
            let corners = cover.triangles.iter();
            surface.extend(corners.map(|t| t.map(|corner| places[corner as usize])));
        }
        let solid = Self::from_triangles(&surface, tolerance)?.solid;
        if solid.is_closed() {
            Ok(solid)
        } else {
            Err(SolidError::Detail)
        }
    }

    /// The solid with a flat face where its surface is at most `reach` mm away from a plane and
    /// looks to the same side, within 60°. What rises above the plane by less than that is removed,
    /// and what is less deep is filled. Holes and pockets that go deeper stay.
    ///
    /// The points of that surface move into the plane, straight along its normal. The triangles that
    /// end up in it are replaced by one face with the same border. Only points in the box
    /// move, if there is one.
    ///
    /// # References
    ///
    /// - [Orthographic projection](https://en.wikipedia.org/wiki/Orthographic_projection)
    pub fn flattened(
        &self,
        plane: Plane,
        reach: f64,
        within: Option<Bounds3>,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        tolerance.validate()?;
        let mesh = self.mesh();
        let normal = plane.normal();
        // Triangles so narrow that they only come from rounding have no direction.
        let is_needle = |[a, b, c]: [Point3; 3]| {
            let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
            (b - a).cross(c - a).norm() <= 10.0 * tolerance.grid * longest
        };
        let count = mesh.vertices().len();
        let mut is_facing = vec![false; count];
        let mut is_opposite = vec![false; count];
        for (triangle, [a, b, c]) in mesh.triangles().iter().zip(mesh.corners()) {
            let double = (b - a).cross(c - a);
            let share = double.dot(normal) / double.norm();
            for vertex in triangle.map(|vertex| vertex as usize) {
                is_facing[vertex] |= share > 0.5;
                is_opposite[vertex] |= share < -0.5 && !is_needle([a, b, c]);
            }
        }
        let is_near = |vertex: usize| {
            let point = mesh.vertices()[vertex];
            plane.signed_distance(point).abs() <= reach
                && within.is_none_or(|within| within.contains(point))
        };
        let mut is_moved: Vec<bool> = (0..count)
            .map(|vertex| {
                let is_above = plane.signed_distance(mesh.vertices()[vertex]) > 0.0;
                is_near(vertex) && (is_above || is_facing[vertex])
            })
            .collect();
        // The other points are on steep walls. Those of a hollow that ends within reach move too,
        // but not those of a hole that goes deeper.
        let mut hollows = Groups::new(count);
        let sides = mesh.triangles().iter();
        let sides = sides.flat_map(|&[a, b, c]| [[a, b], [b, c], [c, a]]);
        for [a, b] in sides.map(|side| side.map(|vertex| vertex as usize)) {
            if !is_moved[a] && !is_moved[b] {
                hollows.join(a, b);
            }
        }
        let mut is_deep = vec![false; count];
        let stays = |vertex: usize| !is_moved[vertex] && (!is_near(vertex) || is_opposite[vertex]);
        for vertex in (0..count).filter(|&vertex| stays(vertex)) {
            is_deep[hollows.find(vertex)] = true;
        }
        for (vertex, is_moved) in is_moved.iter_mut().enumerate() {
            *is_moved |= !is_deep[hollows.find(vertex)];
        }
        let place = |vertex: u32| {
            let point = mesh.vertices()[vertex as usize];
            if is_moved[vertex as usize] {
                plane.project(point)
            } else {
                point
            }
        };
        let is_in_plane =
            |vertex: u32| plane.signed_distance(place(vertex)).abs() <= tolerance.grid;
        let lost = mesh.triangles().iter().zip(mesh.corners());
        let lost = lost.map(|(triangle, [a, b, c])| {
            let double = (b - a).cross(c - a);
            // Something else may end at the same height from the other side.
            let is_opposite = !is_needle([a, b, c]) && double.dot(normal) < -0.5 * double.norm();
            !is_opposite && triangle.iter().all(|&vertex| is_in_plane(vertex))
        });
        let lost: Vec<bool> = lost.collect();
        self.closed_without(&lost, place, Some(plane), tolerance)
    }
}

type Loops = Vec<(Plane, Vec<[u32; 2]>)>;

/// Joins sides into loops, and loops in one plane into one group.
///
/// The normal of a loop is the sum of the cross products of its corners, which is Newell's method.
///
/// # References
///
/// - [Newell's algorithm](https://en.wikipedia.org/wiki/Newell%27s_algorithm)
fn planar_loops(
    mut sides: Vec<[u32; 2]>,
    point: &impl Fn(u32) -> Point3,
    tolerance: &Tolerance,
) -> Result<Loops, SolidError> {
    let mut groups: Loops = Vec::new();
    sides.sort_unstable();
    while let Some(first) = sides.pop() {
        let mut run = vec![first];
        let mut last = first[1];
        while last != first[0] {
            let next = sides.iter().position(|side| side[0] == last);
            let side = sides.swap_remove(next.ok_or(SolidError::Detail)?);
            last = side[1];
            run.push(side);
        }
        let origin = point(first[0]);
        let crosses = run.iter().map(|side| {
            let [a, b] = side.map(|vertex| point(vertex) - origin);
            a.cross(b)
        });
        let normal = crosses.fold(Vec3::ZERO, |sum, cross| sum + cross);
        let plane = Plane::from_normal(origin, normal).ok_or(SolidError::Detail)?;
        let is_on = |plane: Plane, run: &[[u32; 2]]| {
            let mut distances = run.iter().map(|side| plane.signed_distance(point(side[0])));
            distances.all(|distance| distance.abs() <= tolerance.fit)
        };
        if !is_on(plane, &run) {
            return Err(SolidError::Detail);
        }
        // A border inside another one runs the other way round.
        let same = groups.iter_mut().find(|(other, _)| {
            other.normal().dot(plane.normal()).abs() > 0.999 && is_on(*other, &run)
        });
        match same {
            Some((other, sides)) => {
                // The larger one tells which side is outside.
                if area(&run, point) > area(sides, point) {
                    *other = plane;
                }
                sides.extend(run);
            }
            None => groups.push((plane, run)),
        }
    }
    Ok(groups)
}

fn area(sides: &[[u32; 2]], point: &impl Fn(u32) -> Point3) -> f64 {
    let origin = point(sides[0][0]);
    let crosses = sides.iter().map(|side| {
        let [a, b] = side.map(|vertex| point(vertex) - origin);
        a.cross(b)
    });
    crosses.fold(Vec3::ZERO, |sum, cross| sum + cross).norm()
}

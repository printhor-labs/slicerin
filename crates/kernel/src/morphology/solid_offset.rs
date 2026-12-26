//! Offsets of solids.
//!
//! A solid grows by the strip between its surface and the surface at the given distance. The
//! strip is the union of simple pieces: a prism on each triangle, a wedge at each edge and a
//! part of a ball at each corner. The arrangement of the booleans unites them, so the pieces may
//! overlap and the result has no crossings. A solid shrinks by the same strip on its inner side.

use crate::boolean::SolidOperand as Operand;
use crate::geometry::{Solid, SolidError};
use crate::primitives::{Point3, Tolerance, Vec3};
use crate::spatial::weld;
use crate::topology::ends;

impl Solid {
    /// The solid after adding everything at most `distance` mm away, or, if it is negative,
    /// after removing everything at most that far from the outside.
    ///
    /// This is the Minkowski sum with a ball, or the erosion by it. The ball has flat faces, at
    /// most `fit` inside the round one. The surface must be closed. The time grows with the
    /// number of triangles much faster than that of other operations.
    ///
    /// # References
    ///
    /// - [Minkowski addition](https://en.wikipedia.org/wiki/Minkowski_addition)
    /// - J. R. Rossignac and A. A. G. Requicha (1986), *Offsetting operations in solid
    ///   modelling*,
    ///   [doi:10.1016/0167-8396(86)90017-8](https://doi.org/10.1016/0167-8396(86)90017-8)
    pub fn offset(&self, distance: f64, tolerance: &Tolerance) -> Result<Self, SolidError> {
        tolerance.validate()?;
        if !self.is_closed() {
            return Err(SolidError::Open);
        }
        if distance == 0.0 {
            return Ok(self.clone());
        }
        let mut strip = Strip {
            distance,
            step: largest_angle(distance.abs(), tolerance.fit),
            pieces: Vec::new(),
        };
        strip.cover(self);
        // Corners that only differ by rounding must be the same, to leave no gaps.
        let corners = strip.pieces.as_flattened();
        let same = weld(corners, tolerance.grid);
        let joined: Vec<Point3> = same
            .iter()
            .map(|&corner| corners[corner as usize])
            .collect();
        let own = self
            .mesh()
            .corners()
            .map(|corners| (corners, Operand::First));
        let strip = joined
            .as_chunks()
            .0
            .iter()
            .map(|corners| (*corners, Operand::Second));
        let all: Vec<_> = own.chain(strip).collect();
        // The faces that remain where they are keep their surfaces.
        let surfaces = self.mesh().surfaces();
        if distance > 0.0 {
            Self::from_arrangement(
                &all,
                surfaces,
                |[solid, strip]| solid > 0 || strip > 0,
                tolerance,
            )
        } else {
            Self::from_arrangement(
                &all,
                surfaces,
                |[solid, strip]| solid > 0 && strip <= 0,
                tolerance,
            )
        }
    }
}

/// The angle of an arc whose chord is `error` away from it. At most a sixth of a turn.
///
/// # References
///
/// - [Sagitta](https://en.wikipedia.org/wiki/Sagitta_(geometry))
fn largest_angle(radius: f64, error: f64) -> f64 {
    // A flat triangle between three points of a sphere is further away than a chord: with sides
    // of angle `a`, its middle is about `a² r / 6` inside, instead of `a² r / 8`.
    let angle = 2.0 * libm::acos((1.0 - 0.75 * error / radius).max(0.5));
    angle.min(std::f64::consts::FRAC_PI_3)
}

struct Strip {
    /// Positive outwards.
    distance: f64,
    /// Largest angle between two directions of a round part.
    step: f64,
    /// The surfaces of all pieces.
    pieces: Vec<[Point3; 3]>,
}

impl Strip {
    fn cover(&mut self, solid: &Solid) {
        let mesh = solid.mesh();
        let (vertices, triangles) = (mesh.vertices(), mesh.triangles());
        let normals = mesh
            .corners()
            .map(|[a, b, c]| (b - a).cross(c - a).normalized());
        let normals: Vec<Option<Vec3>> = normals.collect();
        // The normals around each vertex that is at a corner or an edge of the strip.
        let mut around: Vec<Vec<Vec3>> = vec![Vec::new(); vertices.len()];
        let mut is_corner = vec![false; vertices.len()];
        for ((triangle, corners), normal) in triangles.iter().zip(mesh.corners()).zip(&normals) {
            let Some(normal) = *normal else { continue };
            self.add_prism(
                &corners,
                &corners.map(|corner| corner + normal * self.distance),
            );
            for &vertex in triangle {
                around[vertex as usize].push(normal);
            }
        }
        for half_edge in 0..3 * triangles.len() {
            let twin = mesh
                .edges()
                .twin(half_edge)
                .filter(|&twin| half_edge < twin);
            let Some(twin) = twin else { continue };
            let (Some(first), Some(second)) = (normals[half_edge / 3], normals[twin / 3]) else {
                continue;
            };
            let edge = ends(triangles, half_edge);
            let [start, end] = edge.map(|vertex| vertices[vertex as usize]);
            // Whether the other face bends away from the side of the strip.
            let outwards = (end - start).cross(first);
            if second.dot(outwards) * self.distance > 0.0 {
                self.add_wedge([start, end], first, second);
                for vertex in edge {
                    is_corner[vertex as usize] = true;
                }
            }
        }
        for (vertex, mut directions) in around.into_iter().enumerate() {
            if is_corner[vertex] {
                let compare = |a: &Vec3, b: &Vec3| {
                    let by_x = a.x.total_cmp(&b.x);
                    by_x.then(a.y.total_cmp(&b.y)).then(a.z.total_cmp(&b.z))
                };
                directions.sort_by(compare);
                directions.dedup_by(|a, b| (*a - *b).norm() < 1e-9);
                self.add_corner(vertices[vertex], &directions);
            }
        }
    }

    /// The space between two polygons with as many corners each.
    fn add_prism(&mut self, bottom: &[Point3], top: &[Point3]) {
        let first = self.pieces.len();
        for i in 1..bottom.len() - 1 {
            self.pieces.push([bottom[0], bottom[i + 1], bottom[i]]);
            self.pieces.push([top[0], top[i], top[i + 1]]);
        }
        for i in 0..bottom.len() {
            let j = (i + 1) % bottom.len();
            // The diagonal starts at the same corner for both neighbours.
            let (a, b, c, d) = (bottom[i], bottom[j], top[j], top[i]);
            if (a.x, a.y, a.z) < (b.x, b.y, b.z) {
                self.pieces.extend([[a, b, c], [a, c, d]]);
            } else {
                self.pieces.extend([[a, b, d], [b, c, d]]);
            }
        }
        self.direct(first);
    }

    /// The space between two faces that meet at an edge.
    fn add_wedge(&mut self, edge: [Point3; 2], first: Vec3, second: Vec3) {
        let angle = libm::atan2(first.cross(second).norm(), first.dot(second));
        let steps = (angle / self.step).ceil().max(1.0) as u32;
        let direction = |step: u32| {
            if step == 0 {
                return Some(first);
            } else if step == steps {
                return Some(second);
            }
            // The spherical interpolation of both, up to its length.
            let part = angle * f64::from(step) / f64::from(steps);
            (first * libm::sin(angle - part) + second * libm::sin(part)).normalized()
        };
        let directions: Vec<Vec3> = (0..=steps).filter_map(direction).collect();
        let [bottom, top] = edge.map(|end| {
            let border = directions
                .iter()
                .map(|&direction| end + direction * self.distance);
            std::iter::once(end).chain(border).collect::<Vec<Point3>>()
        });
        self.add_prism(&bottom, &top);
    }

    /// The part of the ball around a corner that may be its nearest points.
    ///
    /// Their directions are sums of the normals of the faces with positive factors: moving
    /// against all normals leads into the solid. By the theorem of Carathéodory, three normals
    /// are enough for each direction, and one of them can always be the same.
    ///
    /// # References
    ///
    /// - [Carathéodory's theorem](https://en.wikipedia.org/wiki/Carath%C3%A9odory%27s_theorem_(convex_hull))
    /// - [Normal cone](https://en.wikipedia.org/wiki/Dual_cone_and_polar_cone)
    fn add_corner(&mut self, corner: Point3, directions: &[Vec3]) {
        for i in 1..directions.len() {
            for j in i + 1..directions.len() {
                self.add_cone(corner, [directions[0], directions[i], directions[j]]);
            }
        }
    }

    /// A part of a ball between three directions.
    fn add_cone(&mut self, corner: Point3, directions: [Vec3; 3]) {
        let [a, b, c] = directions;
        if a.cross(b).dot(c).abs() < 1e-12 {
            return; // Flat: the wedges cover it.
        }
        let angle = |a: Vec3, b: Vec3| libm::atan2(a.cross(b).norm(), a.dot(b));
        let largest = angle(a, b).max(angle(b, c)).max(angle(c, a));
        let (mut faces, mut borders) = (vec![directions], vec![[a, b], [b, c], [c, a]]);
        let mut size = largest;
        while size > self.step {
            let middle = |a: Vec3, b: Vec3| (a + b).normalized().unwrap_or(a);
            faces = faces
                .iter()
                .flat_map(|&[a, b, c]| {
                    let [ab, bc, ca] = [middle(a, b), middle(b, c), middle(c, a)];
                    [[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]
                })
                .collect();
            borders = borders
                .iter()
                .flat_map(|&[a, b]| [[a, middle(a, b)], [middle(a, b), b]])
                .collect();
            size /= 2.0;
        }
        let first = self.pieces.len();
        let place = |direction: Vec3| corner + direction * self.distance;
        self.pieces
            .extend(faces.into_iter().map(|face| face.map(place)));
        let sides = borders
            .into_iter()
            .map(|[a, b]| [corner, place(b), place(a)]);
        self.pieces.extend(sides);
        self.direct(first);
    }

    /// Turns the last piece if it is inside out.
    fn direct(&mut self, first: usize) {
        let piece = &mut self.pieces[first..];
        let origin = piece[0][0];
        let volumes = piece.iter().map(|corners| {
            let [a, b, c] = corners.map(|corner| corner - origin);
            a.dot(b.cross(c))
        });
        if volumes.sum::<f64>() < 0.0 {
            piece.iter_mut().for_each(|corners| corners.swap(1, 2));
        }
    }
}

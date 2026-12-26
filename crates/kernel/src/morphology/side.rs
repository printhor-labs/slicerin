//! Finding the face of a solid that looks in some direction, to put something on it.

use std::collections::BTreeMap;

use super::reshape::Groups;
use crate::geometry::Solid;
use crate::primitives::{Affine3, Bounds3, Plane, Point3, Tolerance, Vec3};

/// A triangle belongs to a face if it looks at most this far away from its direction, in radians:
/// 45°, because the surfaces of scans are rough.
const SPREAD: f64 = std::f64::consts::FRAC_PI_4;
/// A face that is turned less than this from the direction looks in that direction, in radians. The
/// mean direction of a rough one is not more exact.
const SAME: f64 = 0.05;
/// The part of a face around its middle that tells how high it is there.
const MIDDLE: f64 = 0.25;

/// A side of a solid. It may be rough or a little round.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FaceSpot {
    /// The middle of the face.
    pub center: Point3,
    /// The direction to the right, for someone who looks at the face from outside.
    pub right: Vec3,
    /// The direction upwards on the face. On a horizontal face it is that of Y.
    pub up: Vec3,
    /// The direction out of the material.
    pub normal: Vec3,
    /// Its size to the right and upwards, in mm.
    pub size: [f64; 2],
    /// Its area, in mm².
    pub area: f64,
    /// How far parts of the face are below its middle, in mm. Zero if it is flat.
    pub depth: f64,
}

impl FaceSpot {
    /// Brings something from the XY plane to the face: the origin to the middle, X to the right,
    /// Y upwards and Z outwards.
    pub fn placement(&self) -> Affine3 {
        Affine3 {
            x_axis: self.right,
            y_axis: self.up,
            z_axis: self.normal,
            translation: self.center - Point3::ORIGIN,
        }
    }
}

impl Solid {
    /// The largest face that looks in a direction, or `None` if there is none. If there is a box,
    /// only what is inside it counts.
    ///
    /// The triangles that look at most 45° away from the direction and that touch each other are
    /// one face. The one with the largest area, seen from that direction, is chosen.
    ///
    /// # References
    ///
    /// - [Orthographic projection](https://en.wikipedia.org/wiki/Orthographic_projection)
    /// - [Connected component](https://en.wikipedia.org/wiki/Component_(graph_theory))
    pub fn face_towards(
        &self,
        direction: Vec3,
        within: Option<Bounds3>,
        tolerance: &Tolerance,
    ) -> Option<FaceSpot> {
        let towards = direction.normalized()?;
        let mesh = self.mesh();
        let least = libm::cos(SPREAD);
        // The triangles that may belong to it, with their double area as a vector.
        let mut chosen = Vec::new();
        for (triangle, [a, b, c]) in mesh.triangles().iter().zip(mesh.corners()) {
            let double = (b - a).cross(c - a);
            if double.dot(towards) <= least * double.norm() {
                continue;
            }
            // A triangle becomes a fan of them where the box cuts it.
            let inside = match within {
                Some(within) => clipped([a, b, c], within),
                None => vec![a, b, c],
            };
            for side in inside.get(1..).unwrap_or_default().windows(2) {
                let corners = [inside[0], side[0], side[1]];
                let double = (side[0] - inside[0]).cross(side[1] - inside[0]);
                if double.dot(towards) > 0.0 {
                    chosen.push((*triangle, corners, double));
                }
            }
        }
        let mut faces = Groups::new(mesh.vertices().len());
        for ([a, b, c], ..) in &chosen {
            faces.join(*a as usize, *b as usize);
            faces.join(*b as usize, *c as usize);
        }
        let mut areas: BTreeMap<usize, f64> = BTreeMap::new();
        for ([a, ..], _, double) in &chosen {
            *areas.entry(faces.find(*a as usize)).or_default() += double.dot(towards);
        }
        let largest = areas
            .into_iter()
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)));
        let (face, _) = largest?;
        chosen.retain(|([a, ..], ..)| faces.find(*a as usize) == face);

        let sum = chosen
            .iter()
            .fold(Vec3::ZERO, |sum, (.., double)| sum + *double);
        let mean = sum.normalized()?;
        let normal = if mean.angle_to(towards) < SAME {
            towards
        } else {
            mean
        };
        let is_level = normal.cross(Vec3::Z).norm() < 1e-9;
        let upwards = if is_level { Vec3::Y } else { Vec3::Z };
        let right = upwards.cross(normal).normalized()?;
        let up = normal.cross(right);

        // Its box in the directions of the face.
        let origin = chosen.first()?.1[0];
        let local = |point: Point3| [right, up, normal].map(|axis| (point - origin).dot(axis));
        let mut least = [f64::INFINITY; 3];
        let mut most = [f64::NEG_INFINITY; 3];
        for place in chosen.iter().flat_map(|(_, corners, _)| corners.map(local)) {
            for axis in 0..3 {
                least[axis] = least[axis].min(place[axis]);
                most[axis] = most[axis].max(place[axis]);
            }
        }
        let size = [most[0] - least[0], most[1] - least[1]];
        let [x, y] = [0, 1].map(|axis| (least[axis] + most[axis]) / 2.0);
        // Where it is flat, the plane goes exactly through its corners.
        let height = if most[2] - least[2] <= 10.0 * tolerance.grid {
            0.0
        } else {
            let mean = |is_near: &dyn Fn([f64; 3]) -> bool| {
                let near = chosen.iter().filter_map(|(_, corners, double)| {
                    let [a, b, c] = *corners;
                    let place = local(a + ((b - a) + (c - a)) / 3.0);
                    is_near(place).then(|| (place[2], double.norm()))
                });
                let sums = near.fold((0.0, 0.0), |sums, (height, area)| {
                    (sums.0 + height * area, sums.1 + area)
                });
                (sums.1 > 0.0).then(|| sums.0 / sums.1)
            };
            let is_near = |place: [f64; 3]| {
                (place[0] - x).abs() <= MIDDLE * size[0] && (place[1] - y).abs() <= MIDDLE * size[1]
            };
            mean(&is_near).or_else(|| mean(&|_| true))?
        };
        let place = origin + right * x + up * y;
        let center = Plane::from_normal(origin, normal)?.project(place) + normal * height;
        let area = chosen.iter().map(|(.., double)| double.norm() / 2.0).sum();
        Some(FaceSpot {
            center,
            right,
            up,
            normal,
            size,
            area,
            depth: if height == 0.0 {
                0.0
            } else {
                (height - least[2]).max(0.0)
            },
        })
    }
}

/// The part of a triangle that is in a box, as the corners of a convex polygon.
///
/// # References
///
/// - I. E. Sutherland and G. W. Hodgman (1974), *Reentrant polygon clipping*,
///   [doi:10.1145/360767.360802](https://doi.org/10.1145/360767.360802)
fn clipped(corners: [Point3; 3], within: Bounds3) -> Vec<Point3> {
    let mut polygon = corners.to_vec();
    for (point, axis) in [(within.min(), -1.0), (within.max(), 1.0)] {
        for out in [Vec3::X, Vec3::Y, Vec3::Z].map(|direction| direction * axis) {
            let height = |place: Point3| (place - point).dot(out);
            let mut kept = Vec::with_capacity(polygon.len() + 1);
            for (index, &end) in polygon.iter().enumerate() {
                let start = polygon[(index + polygon.len() - 1) % polygon.len()];
                let (before, after) = (height(start), height(end));
                if (before > 0.0) != (after > 0.0) {
                    kept.push(start + (end - start) * (before / (before - after)));
                }
                if after <= 0.0 {
                    kept.push(end);
                }
            }
            polygon = kept;
        }
    }
    polygon
}

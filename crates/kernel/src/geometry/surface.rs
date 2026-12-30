//! Surfaces that a face of a solid can lie on.
//!
//! They extend beyond the face, and do not know on which side the material is. The triangles of
//! the solid tell both.

use serde::{Deserialize, Serialize};

use super::curve::{Arc2, Curve, Curve2, Nurbs};
use crate::primitives::{Affine3, InfiniteLine, Plane, Point2, Point3, Vec3};

/// The exact form of a face.
///
/// # References
///
/// - [Boundary representation](https://en.wikipedia.org/wiki/Boundary_representation)
/// - [Quadric](https://en.wikipedia.org/wiki/Quadric)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Surface {
    /// A plane.
    Plane(Plane),
    /// The points at some distance from a line.
    Cylinder {
        /// The line.
        axis: InfiniteLine<Point3>,
        /// The distance, in mm.
        radius: f64,
    },
    /// The points whose direction from the apex has some angle with the axis.
    Cone {
        /// A line from the apex into the cone.
        axis: InfiniteLine<Point3>,
        /// The angle, in radians, between 0 and a quarter of a turn.
        angle: f64,
    },
    /// The points at some distance from another one.
    Sphere {
        /// The middle.
        center: Point3,
        /// The distance, in mm.
        radius: f64,
    },
    /// A circle turned about a line in its plane.
    Torus {
        /// The line. Its origin is the middle of the ring.
        axis: InfiniteLine<Point3>,
        /// From the line to the middle of the circle, in mm.
        radius: f64,
        /// Radius of the circle, in mm.
        thickness: f64,
    },
    /// A free form.
    Nurbs(NurbsSurface),
}

impl Surface {
    /// The surface that a curve of the XY plane covers when it moves along Z, between two heights
    /// for free forms and without end for the others. `None` for a curve without length.
    ///
    /// # References
    ///
    /// - [Cylinder](https://en.wikipedia.org/wiki/Cylinder#Cylindrical_surfaces)
    pub fn extruded(curve: &Curve2, [low, high]: [f64; 2]) -> Option<Self> {
        let nurbs = match curve {
            Curve2::Line(line) => {
                let along = line.end - line.start;
                let start = Point3::new(line.start.x, line.start.y, low);
                let normal = Vec3::new(along.y, -along.x, 0.0);
                return Plane::from_normal(start, normal).map(Self::Plane);
            }
            Curve2::Arc(arc) => {
                let center = Point3::new(arc.center().x, arc.center().y, 0.0);
                return Some(Self::Cylinder {
                    axis: InfiniteLine::new(center, Vec3::Z)?,
                    radius: arc.radius(),
                });
            }
            Curve2::Bezier(bezier) => bezier.to_nurbs(),
            Curve2::Nurbs(nurbs) => nurbs.clone(),
        };
        let at = |z: f64| nurbs.map_points(|point| Point3::new(point.x, point.y, z));
        let rows = vec![at(low), at(high)];
        Some(Self::Nurbs(NurbsSurface {
            degree: 1,
            knots: vec![0.0, 0.0, 1.0, 1.0],
            rows,
        }))
    }

    /// The surface that a curve covers when it turns about the Z axis. X of the curve is the
    /// distance from the axis, and Y becomes Z. `None` for a curve without length or on the axis.
    ///
    /// # References
    ///
    /// - [Surface of revolution](https://en.wikipedia.org/wiki/Surface_of_revolution)
    /// - L. Piegl and W. Tiller (1997), *The NURBS Book*, chapter 8,
    ///   [doi:10.1007/978-3-642-59223-2](https://doi.org/10.1007/978-3-642-59223-2)
    pub fn revolved(curve: &Curve2) -> Option<Self> {
        let axis_at = |z: f64, direction| InfiniteLine::new(Point3::new(0.0, 0.0, z), direction);
        let nurbs = match curve {
            Curve2::Line(line) => {
                let along = line.end - line.start;
                if along.x == 0.0 {
                    let radius = line.start.x;
                    return (radius > 0.0 && along.y != 0.0).then_some(Self::Cylinder {
                        axis: axis_at(0.0, Vec3::Z)?,
                        radius,
                    });
                }
                if along.y == 0.0 {
                    let point = Point3::new(0.0, 0.0, line.start.y);
                    return Plane::from_normal(point, Vec3::Z).map(Self::Plane);
                }
                let rise = along.y / along.x;
                return Some(Self::Cone {
                    axis: axis_at(line.start.y - line.start.x * rise, Vec3::Z * rise.signum())?,
                    angle: libm::atan(1.0 / rise.abs()),
                });
            }
            Curve2::Arc(arc) if arc.center().x == 0.0 => {
                return Some(Self::Sphere {
                    center: Point3::new(0.0, 0.0, arc.center().y),
                    radius: arc.radius(),
                });
            }
            Curve2::Arc(arc) => {
                return Some(Self::Torus {
                    axis: axis_at(arc.center().y, Vec3::Z)?,
                    radius: arc.center().x,
                    thickness: arc.radius(),
                });
            }
            Curve2::Bezier(bezier) => bezier.to_nurbs(),
            Curve2::Nurbs(nurbs) => nurbs.clone(),
        };
        let circle = Arc2::circle(Point2::ORIGIN, 1.0)?.to_nurbs();
        let rows = circle.points().iter().zip(circle.weights());
        let rows = rows.map(|(turn, &weight)| {
            let place = |point: Point2| Point3::new(turn.x * point.x, turn.y * point.x, point.y);
            nurbs.map_points(place).weighted(weight)
        });
        Some(Self::Nurbs(NurbsSurface {
            degree: circle.degree(),
            knots: circle.knots().to_vec(),
            rows: rows.collect(),
        }))
    }

    /// The point of the surface that is nearest to another one. If several are, any of them.
    ///
    /// Exact for all but free forms, for which it is searched as described at
    /// [`NurbsSurface::closest`].
    ///
    /// # References
    ///
    /// - [Projection](https://en.wikipedia.org/wiki/Projection_(linear_algebra))
    pub fn project(&self, point: Point3) -> Point3 {
        // The point in the half-plane of an axis: the direction away from it and the distances.
        let around = |axis: &InfiniteLine<Point3>| {
            let foot = axis.project(point);
            let out = point - foot;
            let any = || axis.direction().any_perpendicular().unwrap_or(Vec3::X);
            let direction = out.normalized().unwrap_or_else(any);
            (foot, direction, out.norm())
        };
        match self {
            Self::Plane(plane) => plane.project(point),
            Self::Cylinder { axis, radius } => {
                let (foot, out, _) = around(axis);
                foot + out * *radius
            }
            Self::Cone { axis, angle } => {
                let (_, out, distance) = around(axis);
                let (sin, cos) = libm::sincos(*angle);
                let along = axis.position_of(point) * cos + distance * sin;
                axis.origin() + (axis.direction() * cos + out * sin) * along.max(0.0)
            }
            Self::Sphere { center, radius } => {
                let out = (point - *center).normalized().unwrap_or(Vec3::Z);
                *center + out * *radius
            }
            Self::Torus {
                axis,
                radius,
                thickness,
            } => {
                let (_, out, _) = around(axis);
                let middle = axis.origin() + out * *radius;
                let away = (point - middle).normalized().unwrap_or(axis.direction());
                middle + away * *thickness
            }
            Self::Nurbs(nurbs) => nurbs.closest(point),
        }
    }

    /// The distance of a point from the surface, in mm.
    ///
    /// # References
    ///
    /// - [Euclidean distance](https://en.wikipedia.org/wiki/Euclidean_distance)
    pub fn distance(&self, point: Point3) -> f64 {
        point.distance(self.project(point))
    }

    /// The direction across the surface at a point of it: away from the axis or the middle, that
    /// of the plane, or `∂S/∂u × ∂S/∂v` of a free form. `None` where there is none, such as at an
    /// apex.
    ///
    /// # References
    ///
    /// - [Normal](https://en.wikipedia.org/wiki/Normal_(geometry))
    pub fn normal(&self, point: Point3) -> Option<Vec3> {
        let out = |axis: &InfiniteLine<Point3>| (point - axis.project(point)).normalized();
        match self {
            Self::Plane(plane) => Some(plane.normal()),
            Self::Cylinder { axis, .. } => out(axis),
            Self::Cone { axis, angle } => {
                let (sin, cos) = libm::sincos(*angle);
                Some(out(axis)? * cos - axis.direction() * sin)
            }
            Self::Sphere { center, .. } => (point - *center).normalized(),
            Self::Torus { axis, radius, .. } => {
                let middle = axis.origin() + out(axis)? * *radius;
                (point - middle).normalized()
            }
            Self::Nurbs(nurbs) => nurbs.normal(point),
        }
    }

    /// The surface at a distance from this one, in mm, in the direction of its
    /// [normals](Self::normal). `None` if nothing is left of it, and for free forms, whose offset
    /// is not one of these surfaces.
    ///
    /// # References
    ///
    /// - [Parallel surface](https://en.wikipedia.org/wiki/Parallel_curve#Parallel_(offset)_surfaces)
    pub fn offset(&self, distance: f64) -> Option<Self> {
        let grown = |radius: f64| Some(radius + distance).filter(|&radius| radius > 0.0);
        match self {
            Self::Plane(plane) => {
                let point = plane.project(Point3::ORIGIN) + plane.normal() * distance;
                Plane::from_normal(point, plane.normal()).map(Self::Plane)
            }
            Self::Cylinder { axis, radius } => Some(Self::Cylinder {
                axis: *axis,
                radius: grown(*radius)?,
            }),
            Self::Cone { axis, angle } => {
                let apex = axis.origin() - axis.direction() * (distance / libm::sin(*angle));
                Some(Self::Cone {
                    axis: InfiniteLine::new(apex, axis.direction())?,
                    angle: *angle,
                })
            }
            Self::Sphere { center, radius } => Some(Self::Sphere {
                center: *center,
                radius: grown(*radius)?,
            }),
            Self::Torus {
                axis,
                radius,
                thickness,
            } => Some(Self::Torus {
                axis: *axis,
                radius: *radius,
                thickness: grown(*thickness)?,
            }),
            Self::Nurbs(_) => None,
        }
    }

    /// The surface after a transform. `None` if it is no longer one of these: planes and free forms
    /// always stay, and the others if all directions are scaled equally.
    ///
    /// # References
    ///
    /// - [Similarity](https://en.wikipedia.org/wiki/Similarity_(geometry))
    pub fn transformed(&self, transform: &Affine3) -> Option<Self> {
        const EQUAL: f64 = 1e-12;
        let [x, y, z] = [transform.x_axis, transform.y_axis, transform.z_axis];
        let scale = x.norm();
        let is_similar = [y, z]
            .iter()
            .all(|axis| (axis.norm() - scale).abs() <= EQUAL * scale)
            && [x.dot(y), y.dot(z), z.dot(x)]
                .iter()
                .all(|product| product.abs() <= EQUAL * scale * scale);
        let line = |axis: &InfiniteLine<Point3>| {
            InfiniteLine::new(*transform * axis.origin(), *transform * axis.direction())
        };
        match self {
            Self::Plane(plane) => {
                let point = *transform * plane.project(Point3::ORIGIN);
                let normal = if is_similar {
                    *transform * plane.normal()
                } else {
                    let along = plane.normal().any_perpendicular()?;
                    (*transform * along).cross(*transform * plane.normal().cross(along))
                };
                Plane::from_normal(point, normal).map(Self::Plane)
            }
            Self::Nurbs(nurbs) => Some(Self::Nurbs(NurbsSurface {
                degree: nurbs.degree,
                knots: nurbs.knots.clone(),
                rows: nurbs
                    .rows
                    .iter()
                    .map(|row| row.map_points(|point| *transform * point))
                    .collect(),
            })),
            _ if !is_similar => None,
            Self::Cylinder { axis, radius } => Some(Self::Cylinder {
                axis: line(axis)?,
                radius: radius * scale,
            }),
            Self::Cone { axis, angle } => Some(Self::Cone {
                axis: line(axis)?,
                angle: *angle,
            }),
            Self::Sphere { center, radius } => Some(Self::Sphere {
                center: *transform * *center,
                radius: radius * scale,
            }),
            Self::Torus {
                axis,
                radius,
                thickness,
            } => Some(Self::Torus {
                axis: line(axis)?,
                radius: radius * scale,
                thickness: thickness * scale,
            }),
        }
    }

    /// Whether another surface is the same, within a distance in mm near its own origin.
    pub fn is_close(&self, other: &Self, tolerance: f64) -> bool {
        const PARALLEL: f64 = 1e-9;
        let near = |a: f64, b: f64| (a - b).abs() <= tolerance;
        let is_parallel = |a: Vec3, b: Vec3| a.cross(b).norm() <= PARALLEL;
        let same_line = |a: &InfiniteLine<Point3>, b: &InfiniteLine<Point3>| {
            is_parallel(a.direction(), b.direction()) && a.distance(b.origin()) <= tolerance
        };
        match (self, other) {
            (Self::Plane(a), Self::Plane(b)) => {
                let sign = a.normal().dot(b.normal()).signum();
                is_parallel(a.normal(), b.normal()) && near(a.offset(), sign * b.offset())
            }
            (Self::Cylinder { axis: a, radius: r }, Self::Cylinder { axis: b, radius: s }) => {
                same_line(a, b) && near(*r, *s)
            }
            (Self::Cone { axis: a, angle: r }, Self::Cone { axis: b, angle: s }) => {
                same_line(a, b)
                    && a.direction().dot(b.direction()) > 0.0
                    && a.origin().is_close(b.origin(), tolerance)
                    && (r - s).abs() <= PARALLEL
            }
            (
                Self::Sphere {
                    center: a,
                    radius: r,
                },
                Self::Sphere {
                    center: b,
                    radius: s,
                },
            ) => a.is_close(*b, tolerance) && near(*r, *s),
            (
                Self::Torus {
                    axis: a,
                    radius: r,
                    thickness: t,
                },
                Self::Torus {
                    axis: b,
                    radius: s,
                    thickness: u,
                },
            ) => {
                same_line(a, b)
                    && a.origin().is_close(b.origin(), tolerance)
                    && near(*r, *s)
                    && near(*t, *u)
            }
            (a, b) => a == b,
        }
    }
}

/// A free form: a grid of control points that attract it with the force of their weights.
///
/// It is stored as curves in the direction of `v`, whose control points are those of curves in the
/// direction of `u`. Both parameters run from 0 to 1.
///
/// # References
///
/// - [Non-uniform rational B-spline](https://en.wikipedia.org/wiki/Non-uniform_rational_B-spline)
/// - L. Piegl and W. Tiller (1997), *The NURBS Book*, chapter 4,
///   [doi:10.1007/978-3-642-59223-2](https://doi.org/10.1007/978-3-642-59223-2)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NurbsSurface {
    degree: usize,
    knots: Vec<f64>,
    /// All have the same degree and knots.
    rows: Vec<Nurbs<Point3>>,
}

/// Why curves on a surface are valid.
const VALID: &str = "the rows are valid, and weights between positive ones are positive";

impl NurbsSurface {
    /// The curve on the surface with one value of `v`. It runs along `u`.
    pub fn across(&self, v: f64) -> Nurbs<Point3> {
        let points = self.rows.iter().map(|row| row.point(v)).collect();
        let weights = self.rows.iter().map(|row| row.weight(v)).collect();
        self.curve(points, weights)
    }

    /// The point with some parameters.
    pub fn point(&self, [u, v]: [f64; 2]) -> Point3 {
        self.across(v).point(u)
    }

    /// The curve on the surface with one value of `u`. It runs along `v`.
    pub fn along(&self, u: f64) -> Nurbs<Point3> {
        let first = &self.rows[0];
        let columns = (0..first.points().len()).map(|column| {
            let points = self.rows.iter().map(|row| row.points()[column]).collect();
            let weights = self.rows.iter().map(|row| row.weights()[column]).collect();
            self.curve(points, weights)
        });
        let columns: Vec<Nurbs<Point3>> = columns.collect();
        let points = columns.iter().map(|column| column.point(u)).collect();
        let weights = columns.iter().map(|column| column.weight(u)).collect();
        Nurbs::new(first.degree(), first.knots().to_vec(), points, weights).expect(VALID)
    }

    fn curve(&self, points: Vec<Point3>, weights: Vec<f64>) -> Nurbs<Point3> {
        Nurbs::new(self.degree, self.knots.clone(), points, weights).expect(VALID)
    }

    /// The derivatives with respect to `u` and `v`, in mm.
    fn derivatives(&self, [u, v]: [f64; 2]) -> [Vec3; 2] {
        [self.across(v).derivative(u), self.along(u).derivative(v)]
    }

    /// The parameters of the nearest point: the best of several samples in each piece, improved.
    ///
    /// # References
    ///
    /// - L. Piegl and W. Tiller (1997), *The NURBS Book*, chapter 6,
    ///   [doi:10.1007/978-3-642-59223-2](https://doi.org/10.1007/978-3-642-59223-2)
    fn nearest(&self, target: Point3) -> [f64; 2] {
        const SAMPLES: usize = 6;
        const SAME: f64 = 1e-9;
        let samples = |knots: &[f64]| {
            let mut places = Vec::new();
            for pair in knots.windows(2).filter(|pair| pair[0] < pair[1]) {
                let at = |i: usize| pair[0] + (pair[1] - pair[0]) * i as f64 / SAMPLES as f64;
                places.extend((0..SAMPLES).map(at));
            }
            places.push(1.0);
            places
        };
        let mut found: Vec<([f64; 2], f64)> = Vec::new();
        for v in samples(self.rows[0].knots()) {
            let across = self.across(v);
            for u in samples(&self.knots) {
                found.push(([u, v], across.point(u).distance(target)));
            }
        }
        let least = found
            .iter()
            .map(|sample| sample.1)
            .fold(f64::INFINITY, f64::min);
        // A closed surface has two equal samples at its seam, one for each side of it.
        found.retain(|sample| sample.1 <= least + SAME);
        let improved = found.into_iter().map(|best| self.improved(target, best));
        let nearest = improved.min_by(|a, b| a.1.total_cmp(&b.1));
        nearest.map_or([0.0; 2], |nearest| nearest.0)
    }

    /// Better parameters and their distance, found with the Gauss-Newton method.
    ///
    /// # References
    ///
    /// - [Gauss–Newton algorithm](https://en.wikipedia.org/wiki/Gauss%E2%80%93Newton_algorithm)
    fn improved(&self, target: Point3, mut best: ([f64; 2], f64)) -> ([f64; 2], f64) {
        const STEPS: usize = 50;
        const HALVES: usize = 12;
        for _ in 0..STEPS {
            let [u, v] = best.0;
            let gap = target - self.point(best.0);
            let [du, dv] = self.derivatives(best.0);
            let (a, b, c) = (du.dot(du), du.dot(dv), dv.dot(dv));
            let determinant = a * c - b * b;
            if determinant <= 0.0 {
                break;
            }
            let (e, f) = (gap.dot(du), gap.dot(dv));
            let step = [(c * e - b * f) / determinant, (a * f - b * e) / determinant];
            // Shorter steps where the surface bends more than the method assumes.
            let mut share = 1.0;
            let better = std::iter::repeat_with(|| {
                let next = [u + share * step[0], v + share * step[1]];
                let next = next.map(|value| value.clamp(0.0, 1.0));
                share /= 2.0;
                (next, self.point(next).distance(target))
            });
            let Some(next) = better.take(HALVES).find(|next| next.1 < best.1) else {
                break;
            };
            best = next;
        }
        best
    }

    /// A point of the surface that is nearest to another one, found by a search. For a surface with
    /// many narrow folds inside one piece, there may be a nearer one.
    pub fn closest(&self, target: Point3) -> Point3 {
        self.point(self.nearest(target))
    }

    fn normal(&self, point: Point3) -> Option<Vec3> {
        let [du, dv] = self.derivatives(self.nearest(point));
        du.cross(dv).normalized()
    }
}

/// The surfaces of the triangles of a solid.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub(crate) struct Surfaces {
    all: Vec<Surface>,
    /// For each triangle, its place in `all`, or [`NO_SURFACE`]. Empty if none has any.
    of: Vec<u32>,
}

/// The mark of a triangle that is only a triangle.
pub(crate) const NO_SURFACE: u32 = u32::MAX;

impl Surfaces {
    /// Adds a surface, and returns its number.
    pub fn add(&mut self, surface: Option<Surface>) -> u32 {
        surface.map_or(NO_SURFACE, |surface| {
            self.all.push(surface);
            self.all.len() as u32 - 1
        })
    }

    /// Says on which surface the next triangles lie.
    pub fn push(&mut self, surface: u32, triangles: usize) {
        self.of.extend(std::iter::repeat_n(surface, triangles));
    }

    /// Whether the numbers fit to each other and to a number of triangles.
    pub fn is_valid(&self, triangles: usize) -> bool {
        let is_known = |&number: &u32| number == NO_SURFACE || (number as usize) < self.all.len();
        (self.of.is_empty() || self.of.len() == triangles) && self.of.iter().all(is_known)
    }

    /// Changes the surface of a triangle.
    pub fn set(&mut self, triangle: usize, surface: u32) {
        self.of[triangle] = surface;
    }

    pub fn number(&self, triangle: usize) -> u32 {
        self.of.get(triangle).copied().unwrap_or(NO_SURFACE)
    }

    pub fn get(&self, triangle: usize) -> Option<&Surface> {
        self.at(self.number(triangle))
    }

    /// How many different numbers there are.
    pub fn count(&self) -> u32 {
        self.all.len() as u32
    }

    /// The surface with some number.
    pub fn at(&self, number: u32) -> Option<&Surface> {
        self.all.get(number as usize)
    }

    /// Those of the triangles of several solids, one after another.
    pub fn joined<'a>(parts: impl Iterator<Item = (&'a Self, usize)>) -> Self {
        let mut result = Self::default();
        for (surfaces, triangles) in parts {
            let first = result.all.len() as u32;
            result.all.extend_from_slice(&surfaces.all);
            result.of.extend((0..triangles).map(|triangle| {
                let number = surfaces.number(triangle);
                if number == NO_SURFACE {
                    number
                } else {
                    first + number
                }
            }));
        }
        result
    }

    /// Those of some of the triangles, or of parts of them. Surfaces that none uses disappear.
    pub fn chosen(&self, triangles: impl Iterator<Item = usize>) -> Self {
        if self.all.is_empty() {
            return Self::default();
        }
        let mut result = Self::default();
        let mut numbers = vec![NO_SURFACE; self.all.len()];
        for triangle in triangles {
            let old = self.number(triangle);
            let number = match numbers.get_mut(old as usize) {
                Some(number) => {
                    if *number == NO_SURFACE {
                        *number = result.add(self.all.get(old as usize).cloned());
                    }
                    *number
                }
                None => NO_SURFACE,
            };
            result.of.push(number);
        }
        if result.all.is_empty() {
            result.of = Vec::new();
        }
        result
    }

    /// Gives triangles on one of several surfaces the number that another list has for them.
    pub fn renumbered(&self, triangles: impl Iterator<Item = u32>) -> Self {
        let all = Self {
            all: self.all.clone(),
            of: triangles.collect(),
        };
        let count = all.of.len();
        all.chosen(0..count)
    }

    /// Changes each surface. Triangles whose surface becomes `None` have none any more.
    pub fn map(&self, change: impl Fn(&Surface) -> Option<Surface>) -> Self {
        let mut result = Self::default();
        let changed = self.all.iter().map(|surface| result.add(change(surface)));
        let numbers: Vec<u32> = changed.collect();
        let new = |&old: &u32| numbers.get(old as usize).copied().unwrap_or(NO_SURFACE);
        result.of = self.of.iter().map(new).collect();
        result
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;
    use crate::{Bezier, Rotation3};

    /// The surface of a curve and the points that it should have, for a height or an angle.
    fn made(curve: &Curve2, is_turned: bool, t: f64, s: f64) -> Option<(Surface, Point3)> {
        let point = curve.point(t);
        if is_turned {
            let (sin, cos) = libm::sincos(s);
            let place = Point3::new(cos * point.x, sin * point.x, point.y);
            Some((Surface::revolved(curve)?, place))
        } else {
            let place = Point3::new(point.x, point.y, s);
            Some((Surface::extruded(curve, [0.0, 7.0])?, place))
        }
    }

    fn curves() -> Vec<Curve2> {
        let p = Point2::new;
        let bezier = Bezier {
            points: [p(3.0, 0.0), p(6.0, 1.0), p(2.0, 4.0), p(5.0, 6.0)],
        };
        vec![
            crate::Line::new(p(2.0, 1.0), p(5.0, 3.0)).into(),
            crate::Line::new(p(4.0, 1.0), p(4.0, 3.0)).into(),
            crate::Line::new(p(4.0, 1.0), p(1.0, 1.0)).into(),
            Arc2::new(p(6.0, 2.0), 2.0, 0.5, 2.0).unwrap().into(),
            Arc2::new(p(0.0, 2.0), 3.0, -1.0, 2.0).unwrap().into(),
            bezier.into(),
            bezier.to_nurbs().into(),
        ]
    }

    proptest! {
        #[test]
        fn surfaces_contain_what_their_curve_covers(
            t in 0.0..1.0, s in 0.0..7.0, turn in rotation3(), d in 0.1..0.9,
        ) {
            for curve in curves() {
                for is_turned in [false, true] {
                    let (surface, point) = made(&curve, is_turned, t, f64::min(s, std::f64::consts::TAU - 1e-3)).unwrap();
                    prop_assert!(surface.distance(point) < 1e-6, "{surface:?}");
                    // The nearest point to one beside it is where it came from.
                    let normal = surface.normal(point).unwrap();
                    prop_assert!((normal.norm() - 1.0).abs() < 1e-9);
                    let beside = point + normal * d;
                    prop_assert!((surface.distance(beside) - d).abs() < 1e-4, "{surface:?}");
                    if let Some(other) = surface.offset(d) {
                        prop_assert!(other.distance(beside) < 1e-9, "{surface:?}");
                    }
                    let transform = Affine3::rotation(turn) * Affine3::scale(Vec3::new(2.0, 2.0, 2.0));
                    let moved = surface.transformed(&transform).unwrap();
                    let off = moved.distance(transform * point);
                    prop_assert!(off < 1e-6, "{off} from {surface:?}");
                }
            }
        }
    }

    #[test]
    fn unequal_scales_only_keep_planes_and_free_forms() {
        let stretch = Affine3::scale(Vec3::new(2.0, 1.0, 1.0))
            * Affine3::rotation(Rotation3::from_axis_angle(Vec3::Z, 0.4).unwrap());
        for curve in curves() {
            let (surface, point) = made(&curve, false, 0.3, 2.0).unwrap();
            let is_kept = !matches!(curve, Curve2::Arc(_));
            let moved = surface.transformed(&stretch);
            assert_eq!(moved.is_some(), is_kept);
            if let Some(moved) = moved {
                assert!(moved.distance(stretch * point) < 1e-6);
            }
        }
    }

    #[test]
    fn surfaces_can_be_compared() {
        let all: Vec<Surface> = curves().iter().filter_map(Surface::revolved).collect();
        for (i, a) in all.iter().enumerate() {
            for (j, b) in all.iter().enumerate().take(6) {
                // The last two are the same curve in two forms.
                assert_eq!(a.is_close(b, 1e-6), i == j || i == 6 && j == 5, "{i} {j}");
            }
        }
    }
}

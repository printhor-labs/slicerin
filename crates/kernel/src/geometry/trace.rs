//! The curves in which planes cut surfaces.

use std::f64::consts::TAU;

use super::curve::{Arc2, Curve2, Line};
use super::surface::Surface;
use crate::primitives::{Affine2, Frame, InfiniteLine, Point, Point2, Point3, Vec2, Vec3};

/// Largest cosine of the angle between two directions, or sine, that counts as zero.
const ROUNDING: f64 = 1e-12;

/// The line in which a plane cuts a surface, without ends and in the coordinates of the plane.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Trace {
    Line(InfiniteLine<Point2>),
    Circle {
        center: Point2,
        radius: f64,
    },
    /// The points `center + cos(t) major + sin(t) minor`, with two directions at a right angle.
    Ellipse {
        center: Point2,
        major: Vec2,
        minor: Vec2,
    },
}

impl Surface {
    /// Where the XY plane of a frame cuts the surface, near a point of that plane. That point
    /// chooses one of two lines or circles.
    ///
    /// `None` if they do not cross, and for curves that are none of these: those of free forms, the
    /// parabolas and hyperbolas of a cone, its ellipses, and the curves of a torus that is not cut
    /// at a right angle to its axis.
    ///
    /// A plane whose normal has an angle `θ` with the axis of a cylinder cuts it in an ellipse,
    /// whose larger half is `r / cos θ` along the slope of the axis.
    ///
    /// # References
    ///
    /// - [Cylindric section](https://en.wikipedia.org/wiki/Cylinder#Cylindric_sections)
    /// - [Spherical circle](https://en.wikipedia.org/wiki/Spherical_circle)
    /// - [Toric section](https://en.wikipedia.org/wiki/Toric_section)
    pub(crate) fn trace(&self, frame: &Frame, near: Point2) -> Option<Trace> {
        let local = |point: Point3| frame.to_local(point);
        let turned = |vector: Vec3| frame.rotation.inverse() * vector;
        // The height of the plane above the origin of an axis that is at a right angle to it.
        let across = |axis: &InfiniteLine<Point3>| {
            let direction = turned(axis.direction());
            let origin = local(axis.origin());
            let is_across = Vec2::new(direction.x, direction.y).norm() <= ROUNDING;
            is_across.then(|| (flat(origin), -origin.z * direction.z.signum()))
        };
        match self {
            Self::Plane(plane) => {
                let normal = turned(plane.normal());
                let slope = Vec2::new(normal.x, normal.y);
                let length = slope.norm();
                if length <= ROUNDING {
                    return None;
                }
                let height = plane.signed_distance(frame.lift(near));
                let point = near - slope * (height / (length * length));
                InfiniteLine::new(point, slope.perpendicular()).map(Trace::Line)
            }
            Self::Cylinder { axis, radius } => {
                let direction = turned(axis.direction());
                let origin = local(axis.origin());
                let slope = Vec2::new(direction.x, direction.y);
                if slope.norm() <= ROUNDING {
                    return circle(flat(origin), *radius);
                }
                if direction.z.abs() <= ROUNDING {
                    // Two lines, at the same distance from the axis.
                    let half = libm::sqrt(radius * radius - origin.z * origin.z);
                    let line = InfiniteLine::new(flat(origin), slope)?;
                    let side = line.direction().perpendicular();
                    let side = if side.dot(near - flat(origin)) < 0.0 {
                        -side
                    } else {
                        side
                    };
                    let origin = flat(origin) + side * half;
                    return (half > 0.0).then_some(Trace::Line(InfiniteLine::new(origin, slope)?));
                }
                let center = flat(origin) - slope * (origin.z / direction.z);
                let along = slope.normalized()?;
                Some(Trace::Ellipse {
                    center,
                    major: along * (radius / direction.z.abs()),
                    minor: along.perpendicular() * *radius,
                })
            }
            Self::Cone { axis, angle } => {
                let (center, height) = across(axis)?;
                circle(center, height * libm::tan(*angle))
            }
            Self::Sphere { center, radius } => {
                let center = local(*center);
                circle(
                    flat(center),
                    libm::sqrt(radius * radius - center.z * center.z),
                )
            }
            Self::Torus {
                axis,
                radius,
                thickness,
            } => {
                let (center, height) = across(axis)?;
                let half = libm::sqrt(thickness * thickness - height * height);
                let is_outer = near.distance(center) > *radius;
                circle(
                    center,
                    if is_outer {
                        radius + half
                    } else {
                        radius - half
                    },
                )
            }
            Self::Nurbs(_) => None,
        }
    }
}

fn flat(point: Point3) -> Point2 {
    Point2::new(point.x, point.y)
}

/// `None` if the radius is not positive. A plane that does not reach a surface gives NaN.
fn circle(center: Point2, radius: f64) -> Option<Trace> {
    (radius > 0.0).then_some(Trace::Circle { center, radius })
}

impl Trace {
    /// About the distance of a point, with a sign, and the direction in which it grows. Exact for
    /// lines and circles. `None` where there is no direction.
    ///
    /// For an ellipse, it is `(|q| - 1) / |∇|q||`, where `q` are the coordinates of the point
    /// measured with both halves.
    ///
    /// # References
    ///
    /// - G. Taubin (1994), *Distance approximations for rasterizing implicit curves*,
    ///   [doi:10.1145/174462.174531](https://doi.org/10.1145/174462.174531)
    pub fn gap(&self, point: Point2) -> Option<(f64, Vec2)> {
        match self {
            Self::Line(line) => Some((
                line.signed_distance(point),
                line.direction().perpendicular(),
            )),
            Self::Circle { center, radius } => {
                let out = point - *center;
                Some((out.norm() - radius, out.normalized()?))
            }
            Self::Ellipse {
                center,
                major,
                minor,
            } => {
                let out = point - *center;
                let (a, b) = (major.dot(*major), minor.dot(*minor));
                let q = Vec2::new(out.dot(*major) / a, out.dot(*minor) / b);
                let length = q.norm();
                let slope = *major * (q.x / a) + *minor * (q.y / b);
                let steepness = slope.norm() / length;
                (length > 0.0).then_some(())?;
                Some(((length - 1.0) / steepness, slope.normalized()?))
            }
        }
    }

    /// Where the trace meets another one, near a point: Newton's method on both distances. Where
    /// they touch without crossing, a point of this trace near both. `None` if there is no such
    /// point.
    ///
    /// # References
    ///
    /// - [Newton's method](https://en.wikipedia.org/wiki/Newton%27s_method#Systems_of_equations)
    pub fn meeting(&self, other: &Self, near: Point2) -> Option<Point2> {
        const STEPS: usize = 20;
        const SETTLED: f64 = 1e-13;
        const TOUCHING: f64 = 1e-2;
        let mut point = near;
        for _ in 0..STEPS {
            let ((g, n), (h, m)) = (self.gap(point)?, other.gap(point)?);
            let sine = n.cross(m);
            if sine.abs() < TOUCHING {
                return self.nearest(near);
            }
            // The step `s` with `n · s = -g` and `m · s = -h`.
            let step = Vec2::new(h * n.y - g * m.y, g * m.x - h * n.x) / sine;
            point += step;
            if step.norm() <= SETTLED * (1.0 + near.distance(Point2::ORIGIN)) {
                break;
            }
        }
        point.is_finite().then_some(point)
    }

    /// The point of the trace that is nearest to another one, or almost for an ellipse.
    ///
    /// # References
    ///
    /// - [Newton's method](https://en.wikipedia.org/wiki/Newton%27s_method)
    pub fn nearest(&self, target: Point2) -> Option<Point2> {
        const STEPS: usize = 8;
        let mut point = target;
        for _ in 0..STEPS {
            let (gap, out) = self.gap(point)?;
            point -= out * gap;
        }
        point.is_finite().then_some(point)
    }

    /// The piece of the trace that starts near the first of some points, ends near the last one and
    /// passes the others in between. They are less than half a turn apart.
    pub fn along(&self, points: &[Point2]) -> Option<Curve2> {
        let (&start, &end) = (points.first()?, points.last()?);
        let turn = |angle: &dyn Fn(Point2) -> f64| {
            let steps = points.windows(2);
            let steps = steps.map(|pair| {
                let step = angle(pair[1]) - angle(pair[0]);
                step - TAU * libm::round(step / TAU)
            });
            let sweep: f64 = steps.sum();
            (angle(start), sweep.clamp(-TAU, TAU))
        };
        match self {
            Self::Line(_) => Some(Line::new(start, end).into()),
            Self::Circle { center, radius } => {
                let (first, sweep) = turn(&|point| (point - *center).angle());
                Arc2::new(*center, *radius, first, sweep).map(Curve2::from)
            }
            Self::Ellipse {
                center,
                major,
                minor,
            } => {
                let (a, b) = (major.dot(*major), minor.dot(*minor));
                let (first, sweep) = turn(&|point| {
                    let out = point - *center;
                    Vec2::new(out.dot(*major) / a, out.dot(*minor) / b).angle()
                });
                let arc = Arc2::new(Point2::ORIGIN, 1.0, first, sweep)?;
                let place = Affine2 {
                    x_axis: *major,
                    y_axis: *minor,
                    translation: *center - Point2::ORIGIN,
                };
                Some(Curve2::from(arc).transformed(&place))
            }
        }
    }
}

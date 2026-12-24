//! Straight segments.

use super::{Curve, PlanarCurve, Sample, VectorOf};
use crate::primitives::{Bounds2, Point, Point2, Vec2, Vector};
use serde::{Deserialize, Serialize};

/// A straight segment. Both ends may be the same point.
///
/// # References
///
/// - [Line segment](https://en.wikipedia.org/wiki/Line_segment)
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Line<P> {
    /// The first point.
    pub start: P,
    /// The last point.
    pub end: P,
}

impl<P: Point> Line<P> {
    /// Creates the segment between two points.
    pub const fn new(start: P, end: P) -> Self {
        Self { start, end }
    }
}

impl<P: Point> Curve for Line<P> {
    type Point = P;

    /// Linear interpolation, `(1 - t) p + t q`.
    ///
    /// # References
    ///
    /// - [Linear interpolation](https://en.wikipedia.org/wiki/Linear_interpolation)
    fn point(&self, t: f64) -> P {
        self.start.lerp(self.end, t)
    }

    fn derivative(&self, _t: f64) -> VectorOf<Self> {
        self.end - self.start
    }

    fn second_derivative(&self, _t: f64) -> VectorOf<Self> {
        P::Vector::ZERO
    }

    fn split(&self, t: f64) -> Option<(Self, Self)> {
        if !(0.0 < t && t < 1.0) {
            return None;
        }
        let middle = self.point(t);
        Some((Self::new(self.start, middle), Self::new(middle, self.end)))
    }

    fn reversed(&self) -> Self {
        Self::new(self.end, self.start)
    }

    fn length(&self, _tolerance: f64) -> f64 {
        self.start.distance(self.end)
    }

    fn parameter_at_length(&self, length: f64, tolerance: f64) -> f64 {
        let total = self.length(tolerance);
        if total > 0.0 {
            (length / total).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Projects the point on the line, `t = (p - a) · (b - a) / ‖b - a‖²`, and
    /// limits the result to the segment.
    ///
    /// # References
    ///
    /// - [Vector projection](https://en.wikipedia.org/wiki/Vector_projection)
    fn closest(&self, target: P, _tolerance: f64) -> Sample<P> {
        let direction = self.end - self.start;
        let length_squared = direction.dot(direction);
        let parameter = if length_squared > 0.0 {
            ((target - self.start).dot(direction) / length_squared).clamp(0.0, 1.0)
        } else {
            0.0
        };
        Sample {
            parameter,
            point: self.point(parameter),
        }
    }

    fn flatten(&self, _tolerance: f64) -> Vec<Sample<P>> {
        vec![
            Sample {
                parameter: 0.0,
                point: self.start,
            },
            Sample {
                parameter: 1.0,
                point: self.end,
            },
        ]
    }
}

impl PlanarCurve for Line<Point2> {
    fn bounds(&self, _tolerance: f64) -> Bounds2 {
        Bounds2::from_point(self.start).union(Bounds2::from_point(self.end))
    }

    /// Area of the triangle with the origin, `½ a × b`. Added up over a polygon,
    /// this is the shoelace formula.
    ///
    /// # References
    ///
    /// - [Shoelace formula](https://en.wikipedia.org/wiki/Shoelace_formula)
    fn area_integral(&self, _tolerance: f64) -> f64 {
        (self.start - Point2::ORIGIN).cross(self.end - Point2::ORIGIN) / 2.0
    }

    /// Area of the triangle with the origin times its centroid, `(a + b) / 3`.
    fn moment_integral(&self, tolerance: f64) -> Vec2 {
        let corners = (self.start - Point2::ORIGIN) + (self.end - Point2::ORIGIN);
        corners * (self.area_integral(tolerance) / 3.0)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::Point3;

    #[test]
    fn closest_point_is_limited_to_the_segment() {
        let line = Line::new(Point2::ORIGIN, Point2::new(10.0, 0.0));
        let parameter = |x| line.closest(Point2::new(x, 5.0), 1e-9).parameter;
        assert_eq!([-3.0, 4.0, 12.0].map(parameter), [0.0, 0.4, 1.0]);
    }

    #[test]
    fn a_segment_may_be_a_point() {
        let p = Point3::new(1.0, 2.0, 3.0);
        let line = Line::new(p, p);
        assert_eq!(line.length(1e-9), 0.0);
        assert_eq!(line.parameter_at_length(1.0, 1e-9), 0.0);
        assert_eq!(line.closest(Point3::ORIGIN, 1e-9).point, p);
    }

    #[test]
    fn a_square_has_its_area() {
        let corners = [(1.0, 1.0), (4.0, 1.0), (4.0, 4.0), (1.0, 4.0), (1.0, 1.0)];
        let corners = corners.map(|(x, y)| Point2::new(x, y));
        let sides = corners.windows(2).map(|c| Line::new(c[0], c[1]));
        assert_eq!(sides.map(|s| s.area_integral(1e-9)).sum::<f64>(), 9.0);
    }
}

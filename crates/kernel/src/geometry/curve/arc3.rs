//! Circular arcs and helices in space.

use serde::Serialize;
use std::f64::consts::FRAC_PI_2;

use super::algorithms::{self, Piece, Subdivide, assert_positive};
use super::{Arc2, Curve, Sample};
use crate::primitives::{Frame, Point2, Point3, Vec2, Vec3};

/// An arc drawn in the X and Y of a frame, which may also rise along its Z at a constant
/// rate: part of a helix, up to one turn.
///
/// Point at `t`: that of the plane arc, raised by `t · rise`.
///
/// # References
///
/// - [Helix](https://en.wikipedia.org/wiki/Helix)
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Arc3 {
    arc: Arc2,
    frame: Frame,
    rise: f64,
}

impl Arc3 {
    /// Creates part of a helix. `rise` is the distance along the frame's Z between both
    /// ends, in mm; it may be negative.
    ///
    /// Returns `None` unless the rise and the origin are finite.
    pub fn new(arc: Arc2, frame: Frame, rise: f64) -> Option<Self> {
        let origin = frame.origin - Point3::ORIGIN;
        let valid = rise.is_finite() && origin.max_norm().is_finite();
        valid.then_some(Self { arc, frame, rise })
    }

    /// An arc without rise.
    pub(super) fn flat(arc: Arc2, frame: Frame) -> Self {
        Self {
            arc,
            frame,
            rise: 0.0,
        }
    }

    /// The arc as seen along the frame's Z.
    pub fn arc(&self) -> &Arc2 {
        &self.arc
    }

    /// Where the arc is drawn. Its Z is the axis of the helix.
    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    /// Distance along the frame's Z between both ends, in mm.
    pub fn rise(&self) -> f64 {
        self.rise
    }

    fn place(&self, vector: Vec2, z: f64) -> Vec3 {
        self.frame.rotation * Vec3::new(vector.x, vector.y, z)
    }

    /// The same frame, higher by a distance along its Z.
    fn raised(&self, distance: f64) -> Frame {
        Frame {
            origin: self.frame.origin + self.frame.z_axis() * distance,
            ..self.frame
        }
    }
}

impl Curve for Arc3 {
    type Point = Point3;

    fn point(&self, t: f64) -> Point3 {
        let point = self.arc.point(t);
        self.frame
            .to_world(Point3::new(point.x, point.y, self.rise * t))
    }

    fn derivative(&self, t: f64) -> Vec3 {
        self.place(self.arc.derivative(t), self.rise)
    }

    fn second_derivative(&self, t: f64) -> Vec3 {
        self.place(self.arc.second_derivative(t), 0.0)
    }

    fn split(&self, t: f64) -> Option<(Self, Self)> {
        let (before, after) = self.arc.split(t)?;
        let height = self.rise * t;
        Some((
            Self {
                arc: before,
                rise: height,
                ..*self
            },
            Self {
                arc: after,
                frame: self.raised(height),
                rise: self.rise - height,
            },
        ))
    }

    fn reversed(&self) -> Self {
        Self {
            arc: self.arc.reversed(),
            frame: self.raised(self.rise),
            rise: -self.rise,
        }
    }

    /// `√((r · sweep)² + rise²)`.
    ///
    /// # References
    ///
    /// - [Helix](https://en.wikipedia.org/wiki/Helix#Arc_length,_curvature_and_torsion)
    fn length(&self, tolerance: f64) -> f64 {
        libm::hypot(self.arc.length(tolerance), self.rise)
    }

    fn parameter_at_length(&self, length: f64, tolerance: f64) -> f64 {
        (length / self.length(tolerance)).clamp(0.0, 1.0)
    }

    /// For an arc, the closest point to the projection on its plane. A helix may have
    /// several points that are locally closest, so all of it is searched.
    ///
    /// # References
    ///
    /// - [Branch and bound](https://en.wikipedia.org/wiki/Branch_and_bound)
    fn closest(&self, target: Point3, tolerance: f64) -> Sample<Point3> {
        if self.rise != 0.0 {
            return algorithms::closest(self, target, tolerance);
        }
        let local = self.frame.to_local(target);
        let nearest = self.arc.closest(Point2::new(local.x, local.y), tolerance);
        Sample {
            parameter: nearest.parameter,
            point: self.point(nearest.parameter),
        }
    }

    /// Equal steps. The distance to the chord is below `r θ² / 8` for an angle `θ`, so
    /// the largest step is `√(8 tolerance / r)`. Steps never exceed a quarter turn.
    ///
    /// # References
    ///
    /// - [Linear interpolation](https://en.wikipedia.org/wiki/Linear_interpolation#Accuracy)
    fn flatten(&self, tolerance: f64) -> Vec<Sample<Point3>> {
        assert_positive(tolerance);
        let step = (8.0 * tolerance / self.arc.radius()).sqrt().min(FRAC_PI_2);
        let count = (self.arc.sweep().abs() / step).ceil().max(1.0) as usize;
        let sample = |i: usize| {
            let parameter = i as f64 / count as f64;
            Sample {
                parameter,
                point: self.point(parameter),
            }
        };
        (0..=count).map(sample).collect()
    }
}

impl Subdivide for Arc3 {
    fn pieces(&self) -> Vec<Piece<Self>> {
        vec![Piece {
            curve: *self,
            from: 0.0,
            to: 1.0,
        }]
    }

    /// The error of linear interpolation: an eighth of the largest second derivative,
    /// `r θ²`. The rise adds nothing, because it is already linear.
    ///
    /// # References
    ///
    /// - [Linear interpolation](https://en.wikipedia.org/wiki/Linear_interpolation#Accuracy)
    fn deviation(&self) -> f64 {
        let sweep = self.arc.sweep();
        self.arc.radius() * sweep * sweep / 8.0
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{PI, TAU};

    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::Curve2;
    use crate::testing::*;

    fn helix(radius: f64, rise: f64) -> Arc3 {
        let circle = Arc2::circle(Point2::ORIGIN, radius).unwrap();
        Arc3::new(circle, Frame::WORLD, rise).unwrap()
    }

    #[test]
    fn a_turn_of_a_helix_has_known_points_and_length() {
        let helix = helix(3.0, 8.0 * PI);
        assert_close!(helix.point(0.25), Point3::new(0.0, 3.0, 2.0 * PI), 1e-12);
        assert_close!(helix.end(), Point3::new(3.0, 0.0, 8.0 * PI), 1e-12);
        assert_close!(helix.length(1e-9), 10.0 * PI, 1e-12); // A 3-4-5 triangle.
    }

    #[test]
    fn the_closest_point_of_a_helix_may_be_at_another_height() {
        let helix = helix(10.0, 2.0);
        // On the axis all angles are equally far, so only the height matters.
        let found = helix.closest(Point3::new(0.0, 0.0, 1.5), 1e-9);
        assert_close!(found.point.z, 1.5, 1e-3);
        // Next to both ends, the lower one is closer.
        let found = helix.closest(Point3::new(10.0, 0.0, -1.0), 1e-9);
        assert_close!(found.parameter, 0.0, 1e-6);
    }

    #[test]
    fn values_must_be_finite() {
        let arc = Arc2::circle(Point2::ORIGIN, 1.0).unwrap();
        assert!(Arc3::new(arc, Frame::WORLD, f64::NAN).is_none());
        let far = Frame {
            origin: Point3::new(0.0, f64::INFINITY, 0.0),
            ..Frame::WORLD
        };
        assert!(Arc3::new(arc, far, 1.0).is_none());
    }

    proptest! {
        #[test]
        fn lifting_places_every_point(curve in curve2(), frame in frame(), t in 0.0..=1.0) {
            let lifted = curve.lifted(&frame);
            assert_close!(lifted.point(t), frame.lift(curve.point(t)), 1e-9);
            assert_close!(lifted.length(1e-6), curve.length(1e-6), 1e-5);
        }

        #[test]
        fn splitting_and_reversing_keep_the_points(
            curve in curve3(), t in 0.01..0.99, u in 0.0..=1.0,
        ) {
            assert_close!(curve.reversed().point(1.0 - u), curve.point(u), 1e-8);
            let (before, after) = curve.split(t).unwrap();
            assert_close!(before.point(u), curve.point(t * u), 1e-8);
            assert_close!(after.point(u), curve.point(t + (1.0 - t) * u), 1e-8);
        }

        #[test]
        fn derivatives_match_differences(helix in arc3(), t in 0.01..0.99) {
            let h = 1e-5;
            let change = (helix.point(t + h) - helix.point(t - h)) / (2.0 * h);
            assert_close!(helix.derivative(t), change, 1e-4);
            let change = (helix.derivative(t + h) - helix.derivative(t - h)) / (2.0 * h);
            assert_close!(helix.second_derivative(t), change, 1e-3);
        }

        #[test]
        fn chords_stay_within_the_tolerance(helix in arc3(), tolerance in 1e-3..1.0) {
            let samples = helix.flatten(tolerance);
            prop_assert_eq!(samples[samples.len() - 1].point, helix.end());
            for pair in samples.windows(2) {
                let chord = crate::Line::new(pair[0].point, pair[1].point);
                for u in [0.25, 0.5, 0.75] {
                    let (from, to) = (pair[0].parameter, pair[1].parameter);
                    let on_arc = helix.point(from + (to - from) * u);
                    let distance = on_arc.distance(chord.closest(on_arc, 1e-9).point);
                    prop_assert!(distance <= tolerance + 1e-9, "{distance}");
                }
            }
        }

        #[test]
        fn no_point_of_a_helix_is_closer(helix in arc3(), target in point3(), t in 0.0..=1.0) {
            let found = helix.closest(target, 1e-3);
            assert_close!(helix.point(found.parameter), found.point, 1e-9);
            let distance = target.distance(found.point);
            prop_assert!(distance <= target.distance(helix.point(t)) + 1e-3);
        }
    }

    #[test]
    fn the_kind_of_curve_is_kept() {
        let arc = Arc2::new(Point2::ORIGIN, 1.0, 0.0, TAU).unwrap();
        let lifted = Curve2::from(arc).lifted(&Frame::WORLD);
        assert!(matches!(lifted, crate::Curve3::Arc(_)));
    }
}

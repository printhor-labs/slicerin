//! Chains of curves.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::geometry::{Curve, Curve2, Line, PlanarCurve};
use crate::primitives::{Affine2, Bounds2, Point2, Vec2};

/// A chain of plane curves, each of which starts where the previous one ends.
///
/// # References
///
/// - [Composite Bézier curve](https://en.wikipedia.org/wiki/Composite_B%C3%A9zier_curve)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Path2 {
    curves: Vec<Curve2>,
}

/// Why some curves do not form a [`Path2`].
#[derive(Debug, Clone, Copy, PartialEq, Error)]
pub enum InvalidPath {
    /// There are no curves.
    #[error("a path needs at least one curve")]
    Empty,
    /// A curve does not start where the previous one ends.
    #[error("curve {index} starts {distance} mm away from the end of the previous one")]
    Gap {
        /// Position of the curve in the list.
        index: usize,
        /// Size of the gap, in mm.
        distance: f64,
    },
}

impl Path2 {
    /// Creates a path from curves whose ends are at most `max_gap` mm apart. The
    /// curves are not modified, so small gaps remain.
    pub fn new(curves: Vec<Curve2>, max_gap: f64) -> Result<Self, InvalidPath> {
        if curves.is_empty() {
            return Err(InvalidPath::Empty);
        }
        for (i, pair) in curves.windows(2).enumerate() {
            let distance = pair[0].end().distance(pair[1].start());
            // Written so that a distance of NaN is rejected too.
            let connected = distance <= max_gap;
            if !connected {
                return Err(InvalidPath::Gap {
                    index: i + 1,
                    distance,
                });
            }
        }
        Ok(Self { curves })
    }

    /// The curves, in order. There is at least one.
    pub fn curves(&self) -> &[Curve2] {
        &self.curves
    }

    /// The first point.
    pub fn start(&self) -> Point2 {
        self.curves[0].start()
    }

    /// The last point.
    pub fn end(&self) -> Point2 {
        self.curves[self.curves.len() - 1].end()
    }

    /// Whether the path ends at most `max_gap` mm from where it starts.
    pub fn is_closed(&self, max_gap: f64) -> bool {
        self.start().distance(self.end()) <= max_gap
    }

    /// The same points in the opposite direction.
    pub fn reversed(&self) -> Self {
        Self {
            curves: self.curves.iter().rev().map(Curve::reversed).collect(),
        }
    }

    /// This path after an affine transform. See [`Curve2::transformed`].
    pub fn transformed(&self, transform: &Affine2) -> Self {
        let curves = self.curves.iter();
        Self {
            curves: curves.map(|curve| curve.transformed(transform)).collect(),
        }
    }

    /// Arc length, in mm, with an estimated error below `tolerance`.
    ///
    /// # References
    ///
    /// - [Arc length](https://en.wikipedia.org/wiki/Arc_length)
    pub fn length(&self, tolerance: f64) -> f64 {
        let share = tolerance / self.curves.len() as f64;
        self.curves.iter().map(|curve| curve.length(share)).sum()
    }

    /// The parts between some lengths, in mm, which must be in order. Each one comes with the length
    /// where it starts. Those without length are left out, as are those between lengths that differ by
    /// less than `accuracy`, which is that of the lengths.
    ///
    /// # References
    ///
    /// - [Arc length](https://en.wikipedia.org/wiki/Arc_length)
    pub fn divided(&self, lengths: &[f64], accuracy: f64) -> Vec<(f64, Self)> {
        let mut parts = Vec::new();
        let mut current: Vec<Curve2> = Vec::new();
        let (mut done, mut first) = (0.0, 0.0);
        // Where the current part really starts: at a joint, if `first` is next to it.
        let mut start = 0.0;
        let mut cuts = lengths.iter().copied().peekable();
        for curve in &self.curves {
            let length = curve.length(accuracy);
            let mut from = 0.0;
            while let Some(cut) = cuts.next_if(|cut| *cut < done + length) {
                first = if cut <= start + accuracy {
                    // Nothing is between them.
                    cut
                } else {
                    let (at, place) = if cut <= done + accuracy {
                        (0.0, done)
                    } else if cut >= done + length - accuracy {
                        (1.0, done + length)
                    } else {
                        (curve.parameter_at_length(cut - done, accuracy), cut)
                    };
                    current.extend(curve.trim(from, at));
                    if !current.is_empty() {
                        let curves = std::mem::take(&mut current);
                        parts.push((first, Self { curves }));
                    }
                    (from, start) = (at.max(from), place);
                    cut
                };
            }
            current.extend(curve.trim(from, 1.0));
            done += length;
        }
        if !current.is_empty() && (done > start || parts.is_empty()) {
            parts.push((first, Self { curves: current }));
        }
        parts
    }

    /// The same closed path, but it starts at the joint of two curves that is nearest to a point.
    /// An open one only changes its direction, if that brings its start nearer.
    pub fn starting_near(&self, point: Point2) -> Self {
        if !self.is_closed(1e-3 * self.length(1e-3)) {
            let is_far = self.end().distance(point) < self.start().distance(point);
            return if is_far {
                self.reversed()
            } else {
                self.clone()
            };
        }
        let distances = self
            .curves
            .iter()
            .map(|curve| curve.start().distance(point));
        let nearest = distances.enumerate().min_by(|a, b| a.1.total_cmp(&b.1));
        let mut curves = self.curves.clone();
        curves.rotate_left(nearest.map_or(0, |(index, _)| index));
        Self { curves }
    }

    /// Green integral, in mm², with an estimated error below `tolerance` mm². For
    /// a closed path this is the enclosed area, positive if it runs
    /// counter-clockwise. See [`PlanarCurve::area_integral`].
    ///
    /// # References
    ///
    /// - [Green's theorem](https://en.wikipedia.org/wiki/Green%27s_theorem#Area_calculation)
    ///
    /// Small gaps between curves count as straight lines. Otherwise the result would
    /// depend on how far the path is from the origin.
    pub fn area_integral(&self, tolerance: f64) -> f64 {
        let share = tolerance / self.curves.len() as f64;
        let curves = self.curves.iter().map(|curve| curve.area_integral(share));
        let gaps = self.gaps().map(|gap| gap.area_integral(share));
        curves.chain(gaps).sum()
    }

    /// Integral of the area times the position, in mm³. For a closed path, this is
    /// the enclosed area times its centroid. See [`PlanarCurve::moment_integral`].
    ///
    /// # References
    ///
    /// - [Centroid](https://en.wikipedia.org/wiki/Centroid)
    pub fn moment_integral(&self, tolerance: f64) -> Vec2 {
        let share = tolerance / self.curves.len() as f64;
        let curves = self.curves.iter().map(|curve| curve.moment_integral(share));
        let gaps = self.gaps().map(|gap| gap.moment_integral(share));
        curves
            .chain(gaps)
            .fold(Vec2::ZERO, |sum, moment| sum + moment)
    }

    /// The straight lines between the end of each curve and the start of the next.
    fn gaps(&self) -> impl Iterator<Item = Line<Point2>> {
        let joints = self.curves.windows(2);
        joints.map(|pair| Line::new(pair[0].end(), pair[1].start()))
    }

    /// A box that contains the path and extends at most `tolerance` beyond it on
    /// each side.
    ///
    /// # References
    ///
    /// - [Minimum bounding box](https://en.wikipedia.org/wiki/Minimum_bounding_box)
    pub fn bounds(&self, tolerance: f64) -> Bounds2 {
        let start = Bounds2::from_point(self.start());
        let curves = self.curves.iter();
        curves
            .map(|curve| curve.bounds(tolerance))
            .fold(start, Bounds2::union)
    }

    /// Points of a polyline that is never further than `tolerance` from the path.
    /// Points shared by two curves appear once, taken from the first curve. See
    /// [`Curve::flatten`].
    ///
    /// # References
    ///
    /// - [Polygonal chain](https://en.wikipedia.org/wiki/Polygonal_chain)
    pub fn flatten(&self, tolerance: f64) -> Vec<Point2> {
        let mut points = vec![self.start()];
        for curve in &self.curves {
            points.extend(curve.flatten(tolerance)[1..].iter().map(|s| s.point));
        }
        points
    }
}

impl From<Curve2> for Path2 {
    fn from(curve: Curve2) -> Self {
        Self {
            curves: vec![curve],
        }
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, PI};

    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;
    use crate::{Arc2, Rotation2};

    /// A 10 × 4 mm slot with round ends, counter-clockwise.
    fn slot() -> Path2 {
        let line = |a: (f64, f64), b: (f64, f64)| {
            Curve2::from(Line::new(Point2::new(a.0, a.1), Point2::new(b.0, b.1)))
        };
        let end = |x, angle| Curve2::from(Arc2::new(Point2::new(x, 0.0), 2.0, angle, PI).unwrap());
        let curves = vec![
            line((-3.0, -2.0), (3.0, -2.0)),
            end(3.0, -FRAC_PI_2),
            line((3.0, 2.0), (-3.0, 2.0)),
            end(-3.0, FRAC_PI_2),
        ];
        Path2::new(curves, 1e-9).unwrap()
    }

    #[test]
    fn a_path_is_divided_where_the_lengths_say() {
        let corners = [(0.0, 0.0), (10.0, 0.0), (10.0, 5.0), (0.0, 0.0)];
        let corners = corners.map(|(x, y)| Point2::new(x, y));
        let sides = corners
            .windows(2)
            .map(|pair| Line::new(pair[0], pair[1]).into());
        let path = Path2::new(sides.collect(), 0.0).unwrap();
        let parts = path.divided(&[0.0, 4.0, 10.0, 12.0, 99.0], 1e-6);
        let starts: Vec<f64> = parts.iter().map(|part| part.0).collect();
        assert_eq!(starts, [0.0, 4.0, 10.0, 12.0]);
        let lengths = parts.iter().map(|part| part.1.length(1e-6));
        for (length, expected) in lengths.zip([4.0, 6.0, 2.0, 3.0 + 125.0_f64.sqrt()]) {
            assert!((length - expected).abs() < 1e-5, "{length} {expected}");
        }
        let turned = path.starting_near(Point2::new(9.0, 9.0));
        assert_eq!(turned.start(), corners[2]);
        assert!((turned.length(1e-6) - path.length(1e-6)).abs() < 1e-9);
    }

    /// Lengths that were added in another order differ in their last digits from those of the curves.
    #[test]
    fn a_division_next_to_a_joint_leaves_no_part_without_length() {
        let corners = [
            (134.5, 165.4),
            (137.7, 161.9),
            (141.3, 170.2),
            (134.5, 165.4),
        ];
        let corners = corners.map(|(x, y)| Point2::new(x, y));
        let sides = corners
            .windows(2)
            .map(|pair| Line::new(pair[0], pair[1]).into());
        let path = Path2::new(sides.collect(), 0.0).unwrap();
        let first = path.curves()[0].length(1e-3);
        let whole = path.length(1e-3);
        for (joint, count) in [(0.0, 1), (first, 2), (2.0, 2), (whole, 1)] {
            for cuts in [
                vec![joint.next_down()],
                vec![joint],
                vec![joint.next_up()],
                vec![joint.next_down(), joint, joint.next_up()],
            ] {
                let parts = path.divided(&cuts, 1e-3);
                assert_eq!(parts.len(), count, "{cuts:?}: {parts:?}");
                let lengths = parts.iter().map(|part| part.1.length(1e-3));
                assert!(lengths.clone().all(|length| length > 1e-3), "{parts:?}");
                assert!((lengths.sum::<f64>() - whole).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn a_slot_has_its_measurements() {
        let slot = slot();
        assert!(slot.is_closed(1e-9));
        assert_close!(slot.length(1e-9), 12.0 + 4.0 * PI, 1e-13);
        assert_close!(slot.area_integral(1e-9), 24.0 + 4.0 * PI, 1e-13);
        assert_close!(slot.bounds(1e-9).size(), Vec2::new(10.0, 4.0), 1e-13);
    }

    #[test]
    fn reversing_changes_the_sign_of_the_area() {
        let reversed = slot().reversed();
        assert!(Path2::new(reversed.curves().to_vec(), 1e-9).is_ok());
        assert_close!(reversed.area_integral(1e-9), -(24.0 + 4.0 * PI), 1e-13);
    }

    #[test]
    fn transforming_scales_the_area_by_the_determinant() {
        let transform =
            Affine2::rotation(Rotation2::from_angle(0.3)) * Affine2::scale(Vec2::new(-2.0, 3.0));
        let result = slot().transformed(&transform);
        assert!(result.is_closed(1e-9));
        let expected = -6.0 * (24.0 + 4.0 * PI);
        assert_close!(result.area_integral(1e-9), expected, 1e-9);
    }

    #[test]
    fn flattening_does_not_repeat_the_joints() {
        let points = slot().flatten(0.01);
        assert!(points.windows(2).all(|p| p[0].distance(p[1]) > 0.1));
    }

    #[test]
    fn disconnected_curves_are_rejected() {
        assert_eq!(Path2::new(vec![], 1.0), Err(InvalidPath::Empty));
        let line = |from, to| Line::new(Point2::new(from, 0.0), Point2::new(to, 0.0)).into();
        let curves = vec![line(0.0, 1.0), line(1.5, 2.0)];
        let gap = InvalidPath::Gap {
            index: 1,
            distance: 0.5,
        };
        assert_eq!(Path2::new(curves.clone(), 0.1), Err(gap));
        assert!(Path2::new(curves, 0.5).is_ok());
    }
}

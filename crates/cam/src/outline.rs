//! Strategies for the way along the outline of a part: where to begin, how to arrive, and what holds
//! the part until the end.

use std::f64::consts::FRAC_PI_2;

use slicerin_kernel::{Arc2, Curve, Curve2, Path2, Point2};

/// Small bridges that hold a part while everything else around it is cut.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tabs {
    /// How many there are along each outline.
    pub count: u32,
    /// Length of each one along the outline, in mm.
    pub width: f64,
}

impl Tabs {
    /// Where the tabs of an outline with this length start and end, in mm. They are evenly spaced, and
    /// none is at the start. If they would take more than half of the outline, there are fewer.
    pub fn ranges(&self, length: f64) -> Vec<[f64; 2]> {
        if self.width <= 0.0 {
            return Vec::new();
        }
        let most = (length / (2.0 * self.width)).floor().max(0.0);
        let count = f64::from(self.count).min(most) as u32;
        let middle = |index: u32| (f64::from(index) + 0.5) / f64::from(count) * length;
        let range = |middle: f64| [middle - self.width / 2.0, middle + self.width / 2.0];
        (0..count).map(middle).map(range).collect()
    }
}

/// Which end of a path a lead belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lead {
    /// From the waste to the start.
    In,
    /// From the end back into the waste.
    Out,
}

/// A quarter of a circle between a path and the waste at its right, which it touches in the
/// direction of the path. So the mark of the beam or cutter that begins there is not on the part.
///
/// If something is in the way, the radius is halved up to four times. `is_free` tells whether a point
/// is in the waste.
///
/// # References
///
/// - [Tangent circles](https://en.wikipedia.org/wiki/Tangent_circles)
pub fn lead(
    path: &Path2,
    lead: Lead,
    radius: f64,
    is_free: impl Fn(Point2) -> bool,
) -> Option<Curve2> {
    let (place, tangent) = match lead {
        Lead::In => (path.start(), path.curves().first()?.derivative(0.0)),
        Lead::Out => (path.end(), path.curves().last()?.derivative(1.0)),
    };
    let tangent = tangent.normalized()?;
    let left = tangent.perpendicular();
    let sizes = std::iter::successors(Some(radius), |radius| Some(radius / 2.0));
    sizes.take(5).find_map(|radius| {
        let center = place - left * radius;
        let from = match lead {
            Lead::In => -tangent,
            Lead::Out => left,
        };
        let arc = Curve2::from(Arc2::new(center, radius, from.angle(), -FRAC_PI_2)?);
        let shares = [0.0, 0.3, 0.6, 0.9].map(|share| match lead {
            Lead::In => share,
            Lead::Out => 1.0 - share,
        });
        let is_clear = shares.iter().all(|share| is_free(arc.point(*share)));
        is_clear.then_some(arc)
    })
}

#[cfg(test)]
mod tests {
    use slicerin_kernel::Line;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn tabs_are_even_and_leave_half_of_the_outline() {
        let tabs = Tabs {
            count: 4,
            width: 5.0,
        };
        let ranges = tabs.ranges(100.0);
        assert_eq!(ranges.len(), 4);
        assert_eq!(ranges[0], [10.0, 15.0]);
        assert_eq!(tabs.ranges(25.0).len(), 2);
        assert_eq!(tabs.ranges(8.0), Vec::<[f64; 2]>::new());
    }

    #[test]
    fn leads_come_from_the_right_in_the_direction_of_the_path() {
        let path = Line::new(Point2::ORIGIN, Point2::new(10.0, 0.0));
        let path = Path2::new(vec![path.into()], 0.0).unwrap();
        let start = lead(&path, Lead::In, 2.0, |_| true).unwrap();
        assert!(start.start().distance(Point2::new(-2.0, -2.0)) < 1e-9);
        assert!(start.end().distance(path.start()) < 1e-9);
        assert!(start.derivative(1.0).normalized().unwrap().y.abs() < 1e-9);
        let end = lead(&path, Lead::Out, 2.0, |_| true).unwrap();
        assert!(end.start().distance(path.end()) < 1e-9);
        assert!(end.end().distance(Point2::new(12.0, -2.0)) < 1e-9);
        // Less room makes it smaller, and without room there is none.
        let near = lead(&path, Lead::In, 2.0, |point| point.y > -1.1).unwrap();
        assert!(near.start().distance(Point2::new(-1.0, -1.0)) < 1e-9);
        assert_eq!(lead(&path, Lead::In, 2.0, |_| false), None);
    }
}

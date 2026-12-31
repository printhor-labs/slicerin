//! Distance engine: which points are near, inside or outside.
//!
//! The closest point of a single curve is [`Curve::closest`](crate::geometry::Curve::closest).

mod medial;
mod outline;
mod surface;
mod tops;

pub use medial::MiddleLine;
pub use outline::{Locator, Outline, Stretch};
pub(crate) use surface::closest_of_triangle;
pub use surface::{NearSurface, SurfacePoint};
pub use tops::Tops;

use crate::geometry::{Line, Region2};
use crate::primitives::Point2;
use crate::topology::Location;

impl Region2 {
    /// Whether a point is inside the region, outside, or at most `tolerance` mm from
    /// its boundary.
    ///
    /// The boundary is replaced by chords within half the tolerance. A point further
    /// than that from every chord is on the same side of the chords as of the
    /// curves, and the winding number around it is computed with exact predicates.
    ///
    /// # References
    ///
    /// - [Point in polygon](https://en.wikipedia.org/wiki/Point_in_polygon#Winding_number_algorithm)
    pub fn locate(&self, point: Point2, tolerance: f64) -> Location {
        Outline::new(self, tolerance / 2.0).locate(point)
    }

    /// Whether a straight segment is inside the region without touching its boundary.
    ///
    /// The boundary is replaced by chords within `tolerance` mm, so a segment closer to it
    /// may get either answer. With respect to the chords, the answer is exact: the
    /// segment starts inside, and predicates of orientation tell that it meets no chord.
    ///
    /// # References
    ///
    /// - [Line segment intersection](https://en.wikipedia.org/wiki/Intersection_(geometry)#Two_line_segments)
    pub fn contains_segment(&self, segment: Line<Point2>, tolerance: f64) -> bool {
        Outline::new(self, tolerance).contains_segment(segment)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::outline::touch;
    use super::*;
    use crate::{Arc2, Curve2, FillRule, Path2, Tolerance};

    #[test]
    fn a_segment_must_not_touch_the_boundary() {
        let circle =
            |radius| Path2::from(Curve2::from(Arc2::circle(Point2::ORIGIN, radius).unwrap()));
        let loops = [circle(10.0), circle(5.0)];
        let ring = Region2::from_loops(&loops, FillRule::EvenOdd, &Tolerance::default());
        let ring = ring.unwrap().region;
        let contains = |a: (f64, f64), b: (f64, f64)| {
            let segment = Line::new(Point2::new(a.0, a.1), Point2::new(b.0, b.1));
            ring.contains_segment(segment, 1e-3)
        };
        assert!(contains((-7.0, 0.0), (0.0, 7.5)));
        assert!(contains((7.0, 0.0), (7.0, 0.0)));
        // Through the hole, into the hole, inside it, outside, and out and in again.
        assert!(!contains((-7.0, 0.0), (7.0, 0.0)));
        assert!(!contains((-7.0, 0.0), (0.0, 0.0)));
        assert!(!contains((-1.0, 0.0), (1.0, 0.0)));
        assert!(!contains((-20.0, 0.0), (-11.0, 0.0)));
        assert!(!contains((-7.0, 0.0), (0.0, 20.0)));
    }

    #[test]
    fn segments_touch_at_ends_and_along_lines() {
        let line =
            |a: (f64, f64), b: (f64, f64)| Line::new(Point2::new(a.0, a.1), Point2::new(b.0, b.1));
        let base = line((0.0, 0.0), (4.0, 0.0));
        for (other, expected) in [
            (line((2.0, -1.0), (2.0, 1.0)), true),
            (line((2.0, 0.0), (2.0, 1.0)), true),
            (line((4.0, 0.0), (5.0, 3.0)), true),
            (line((3.0, 0.0), (9.0, 0.0)), true),
            (line((5.0, 0.0), (9.0, 0.0)), false),
            (line((0.0, 1.0), (4.0, 1.0)), false),
            (line((3.0, 2.0), (6.0, -2.0)), false),
        ] {
            assert_eq!(touch(base, other), expected, "{other:?}");
            assert_eq!(touch(other, base), expected, "{other:?}");
        }
    }
}

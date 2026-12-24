//! Axis-aligned bounding boxes.

use crate::primitives::{Point2, Point3, Vec2, Vec3};

/// The smallest axis-aligned rectangle around something in the plane.
///
/// It always contains at least one point; "no points" is `None`.
///
/// # References
///
/// - [Minimum bounding box](https://en.wikipedia.org/wiki/Minimum_bounding_box#Axis-aligned_minimum_bounding_box)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds2 {
    min: Point2,
    max: Point2,
}

/// The smallest axis-aligned box around something in space.
///
/// It always contains at least one point; "no points" is `None`.
///
/// # References
///
/// - [Minimum bounding box](https://en.wikipedia.org/wiki/Minimum_bounding_box#Axis-aligned_minimum_bounding_box)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Bounds3 {
    min: Point3,
    max: Point3,
}

/// Implements a box as one closed interval per axis.
macro_rules! impl_bounds {
    ($Bounds:ident, $Point:ident, $Vector:ident, $($axis:ident),+) => {
        impl $Bounds {
            /// Creates the box around a single point.
            pub fn from_point(point: $Point) -> Self {
                Self { min: point, max: point }
            }

            /// Creates the smallest box around some points, or `None` if there are
            /// no points.
            pub fn from_points(points: impl IntoIterator<Item = $Point>) -> Option<Self> {
                points.into_iter().map(Self::from_point).reduce(Self::union)
            }

            /// The corner with the smallest coordinates.
            pub fn min(self) -> $Point {
                self.min
            }

            /// The corner with the largest coordinates.
            pub fn max(self) -> $Point {
                self.max
            }

            /// Length of each side, in mm.
            pub fn size(self) -> $Vector {
                self.max - self.min
            }

            /// The point halfway between opposite corners.
            pub fn center(self) -> $Point {
                self.min.midpoint(self.max)
            }

            /// The smallest box that contains both boxes.
            pub fn union(self, other: Self) -> Self {
                Self {
                    min: $Point { $($axis: self.min.$axis.min(other.min.$axis)),+ },
                    max: $Point { $($axis: self.max.$axis.max(other.max.$axis)),+ },
                }
            }

            /// The part that both boxes share, or `None` if they are apart.
            pub fn intersection(self, other: Self) -> Option<Self> {
                self.intersects(other).then(|| Self {
                    min: $Point { $($axis: self.min.$axis.max(other.min.$axis)),+ },
                    max: $Point { $($axis: self.max.$axis.min(other.max.$axis)),+ },
                })
            }

            /// The box after moving every side outwards by `distance` mm, or inwards
            /// if it is negative. Returns `None` if nothing is left.
            pub fn expanded(self, distance: f64) -> Option<Self> {
                let min = $Point { $($axis: self.min.$axis - distance),+ };
                let max = $Point { $($axis: self.max.$axis + distance),+ };
                ($(min.$axis <= max.$axis)&&+).then_some(Self { min, max })
            }

            /// Whether the point is inside the box or on its boundary.
            pub fn contains(self, point: $Point) -> bool {
                $(self.min.$axis <= point.$axis && point.$axis <= self.max.$axis)&&+
            }

            /// Whether the boxes share at least one point. Touching is enough.
            pub fn intersects(self, other: Self) -> bool {
                $(self.min.$axis <= other.max.$axis && other.min.$axis <= self.max.$axis)&&+
            }
        }
    };
}

impl_bounds!(Bounds2, Point2, Vec2, x, y);
impl_bounds!(Bounds3, Point3, Vec3, x, y, z);

#[cfg(test)]
mod tests {
    use proptest::{collection::vec, prelude::*};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;

    #[test]
    fn no_points_have_no_bounds() {
        assert_eq!(Bounds2::from_points([]), None);
        assert_eq!(Bounds3::from_points([]), None);
    }

    #[test]
    fn size_and_center() {
        let corners = [Point3::new(4.0, 0.0, 1.0), Point3::new(0.0, 2.0, 7.0)];
        let bounds = Bounds3::from_points(corners).unwrap();
        assert_eq!(bounds.min(), Point3::new(0.0, 0.0, 1.0));
        assert_eq!(bounds.max(), Point3::new(4.0, 2.0, 7.0));
        assert_eq!(bounds.size(), Vec3::new(4.0, 2.0, 6.0));
        assert_eq!(bounds.center(), Point3::new(2.0, 1.0, 4.0));
    }

    #[test]
    fn touching_boxes_intersect_and_separate_ones_do_not() {
        let square = |x: f64| {
            Bounds2::from_points([Point2::new(x, 0.0), Point2::new(x + 1.0, 1.0)]).unwrap()
        };
        assert!(square(0.0).intersects(square(1.0)));
        assert!(!square(0.0).intersects(square(1.5)));
        assert!(!square(1.5).intersects(square(0.0)));
        assert_eq!(square(0.0).intersection(square(1.5)), None);
        let shared = square(0.0).intersection(square(0.5)).unwrap();
        assert_eq!(shared.size(), Vec2::new(0.5, 1.0));
    }

    #[test]
    fn a_box_can_grow_and_shrink_until_it_vanishes() {
        let corners = [Point2::ORIGIN, Point2::new(4.0, 2.0)];
        let bounds = Bounds2::from_points(corners).unwrap();
        assert_eq!(bounds.expanded(1.0).unwrap().size(), Vec2::new(6.0, 4.0));
        assert_eq!(bounds.expanded(-1.0).unwrap().size(), Vec2::new(2.0, 0.0));
        assert_eq!(bounds.expanded(-1.5), None);
    }

    proptest! {
        #[test]
        fn bounds_contain_their_points_and_are_tight(points in vec(point3(), 1..20)) {
            let bounds = Bounds3::from_points(points.iter().copied()).unwrap();
            prop_assert!(points.iter().all(|&p| bounds.contains(p)));
            prop_assert!(points.iter().any(|p| p.x == bounds.min().x));
            prop_assert!(points.iter().any(|p| p.z == bounds.max().z));
        }

        #[test]
        fn boxes_with_a_common_point_intersect(p in point2(), q in point2(), r in point2()) {
            let first = Bounds2::from_points([p, q]).unwrap();
            let second = Bounds2::from_points([q, r]).unwrap();
            prop_assert!(first.intersects(second) && second.intersects(first));
        }
    }
}

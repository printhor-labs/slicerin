//! Exact turning direction.

use super::Point2;
use crate::numeric::{Orientation, orientation_2d};

/// Direction in which the path `a → b → c` turns: the sign of
/// `(b - a) × (c - a)`.
///
/// The sign is exact for the given coordinates, without any tolerance, unless
/// intermediate products overflow or underflow. Evaluating the formula directly
/// can give the wrong sign for nearly collinear points, and even contradictory
/// answers for the same three points, which breaks algorithms that rely on it.
///
/// Shewchuk's adaptive method was chosen because it is exact, yet costs little
/// more than the plain formula unless the points are nearly collinear.
///
/// # References
///
/// - J. R. Shewchuk (1997), *Adaptive Precision Floating-Point Arithmetic and Fast
///   Robust Geometric Predicates*,
///   [doi:10.1007/PL00009321](https://doi.org/10.1007/PL00009321)
/// - L. Kettner et al. (2008), *Classroom examples of robustness problems in
///   geometric computations*,
///   [doi:10.1016/j.comgeo.2007.06.003](https://doi.org/10.1016/j.comgeo.2007.06.003)
pub fn orientation(a: Point2, b: Point2, c: Point2) -> Orientation {
    orientation_2d([a.x, a.y], [b.x, b.y], [c.x, c.y])
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;

    #[test]
    fn simple_turns() {
        let (a, b) = (Point2::ORIGIN, Point2::new(1.0, 0.0));
        let turn = |y| orientation(a, b, Point2::new(2.0, y));
        assert_eq!(turn(1.0), Orientation::CounterClockwise);
        assert_eq!(turn(-1.0), Orientation::Clockwise);
        assert_eq!(turn(0.0), Orientation::Collinear);
        assert_eq!(orientation(a, a, b), Orientation::Collinear);
    }

    /// The first example of Kettner et al.: points a few rounding units away from
    /// the diagonal through `b` and `c`. The answer is known exactly, because it
    /// only depends on which side of the diagonal `a` is.
    #[test]
    fn nearly_collinear_points_are_classified_exactly() {
        let (b, c) = (Point2::new(12.0, 12.0), Point2::new(24.0, 24.0));
        let mut plain_formula_errors = 0;
        for i in 0..64 {
            for j in 0..64 {
                let offset = |steps: i32| 0.5 + f64::from(steps) * f64::EPSILON / 2.0;
                let a = Point2::new(offset(i), offset(j));
                let expected = match j.cmp(&i) {
                    std::cmp::Ordering::Greater => Orientation::CounterClockwise,
                    std::cmp::Ordering::Less => Orientation::Clockwise,
                    std::cmp::Ordering::Equal => Orientation::Collinear,
                };
                assert_eq!(orientation(a, b, c), expected, "a = {a:?}");

                let plain = (b - a).cross(c - a);
                let expected_sign = f64::from((j - i).signum());
                if plain != 0.0 && plain.signum() != expected_sign || plain == 0.0 && i != j {
                    plain_formula_errors += 1;
                }
            }
        }
        assert!(plain_formula_errors > 0, "the example should be difficult");
    }

    proptest! {
        #[test]
        fn cyclic_order_keeps_and_swapping_reverses(a in point2(), b in point2(), c in point2()) {
            let turn = orientation(a, b, c);
            let reversed = match turn {
                Orientation::CounterClockwise => Orientation::Clockwise,
                Orientation::Clockwise => Orientation::CounterClockwise,
                Orientation::Collinear => Orientation::Collinear,
            };
            prop_assert_eq!(orientation(b, c, a), turn);
            prop_assert_eq!(orientation(c, a, b), turn);
            prop_assert_eq!(orientation(b, a, c), reversed);
        }
    }
}

//! Proven error of approximate offsets.

use crate::geometry::Bezier;
use crate::geometry::enclosure::SmoothPart;
use crate::numeric::{Bernstein, Field, Interval};
use crate::primitives::Point2;

/// A certified bound, in mm, of the distance between a cubic Bézier curve `q` and the
/// offset `c + d N` of a curve `c`, comparing points with the same parameter. It is
/// infinite if nothing can be proven.
///
/// The offset contains a square root, but its error can be bounded with polynomials
/// only. Let `v = q - c`, and let `T` and `N` be the unit tangent and normal of `c`.
/// The exact offset has `v · T = 0` and `v · N = d`, so the error has two parts:
///
/// - Along the curve, `|v · T| = |v · c'| / ‖c'‖`.
/// - Across it, with `n = v · N`, `|n - d| = |n² - d²| / (|n| + |d|)`. This is at most
///   `(|‖v‖² - d²| + (v · T)²) / |d|` if `n` has the sign of `d`.
///
/// The curve may be rational, `c = x / w`. Then `w q - x` and `x' w - x w'` replace `v`
/// and `c'`, and the powers of `w` are divided out. The coefficients in the Bernstein
/// basis, calculated with intervals, bound each polynomial over the whole curve.
///
/// If the curve stops at an end, because its control points coincide there, `c'` is
/// divided by the distance to that end, which does not change its direction.
///
/// # References
///
/// - [Parallel curve](https://en.wikipedia.org/wiki/Parallel_curve)
/// - [Bernstein polynomial](https://en.wikipedia.org/wiki/Bernstein_polynomial)
/// - G. Elber et al. (1997), *Comparing offset curve approximation methods*,
///   [doi:10.1109/38.586019](https://doi.org/10.1109/38.586019)
pub(super) fn offset_error(curve: &SmoothPart, distance: f64, offset: &Bezier<Point2>) -> f64 {
    let coordinate = |of: fn(&Point2) -> f64| {
        let values = offset.points.iter().map(|p| Interval::point(of(p)));
        Bernstein::new(values.collect())
    };
    let [q_x, q_y] = [coordinate(|p| p.x), coordinate(|p| p.y)];
    let [x, y] = &curve.scaled;
    let v = match &curve.weight {
        Some(w) => [q_x.times(w).minus(x), q_y.times(w).minus(y)],
        None => [q_x.minus(x), q_y.minus(y)],
    };
    let tangent = without_stops(curve.scaled_derivative());

    let one = Interval::exactly(1.0);
    let weight = curve.weight.as_ref().map_or(one, Bernstein::range);
    let lightest = Interval::point(weight.low());
    let size = Interval::point(distance.abs());
    let square = |x: Interval| x.times(&x);

    let [v_x, v_y] = &v;
    let [t_x, t_y] = &tangent;
    let speed = t_x.times(t_x).plus(&t_y.times(t_y)).range().low();
    let slowest = Interval::point(speed.max(0.0).sqrt().next_down());
    let normal_part = t_x.times(v_y).minus(&t_y.times(v_x)).range();
    let is_on_its_side = normal_part.sign() == Interval::point(distance).sign();
    if slowest.low() <= 0.0 || !is_on_its_side {
        return f64::INFINITY;
    }

    let along = v_x.times(t_x).plus(&v_y.times(t_y)).range().magnitude();
    let along = Interval::point(along).over(&lightest.times(&slowest));

    let squared_size = Interval::point(distance).times(&Interval::point(distance));
    let squared_radius = match &curve.weight {
        Some(w) => w.times(w).scaled(squared_size),
        None => Bernstein::new(vec![squared_size]),
    };
    let excess = v_x.times(v_x).plus(&v_y.times(v_y)).minus(&squared_radius);
    let excess = Interval::point(excess.range().magnitude()).over(&square(lightest));
    let across = excess.plus(&square(along)).over(&size);

    let sum = square(along).plus(&square(across)).high();
    sum.sqrt().next_up()
}

/// The direction of a derivative without the factors that make it zero at the ends.
fn without_stops([mut x, mut y]: [Bernstein; 2]) -> [Bernstein; 2] {
    for _ in 0..2 {
        while let (Some(a), Some(b)) = (x.without_root_at_start(), y.without_root_at_start()) {
            (x, y) = (a, b);
        }
        (x, y) = (x.reversed(), y.reversed());
    }
    [x, y]
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;

    const P: fn(f64, f64) -> Point2 = Point2::new;

    /// A straight curve along the x axis, and its offset by 2 with one inner control
    /// point moved.
    fn error_of_moved_point(x: f64, y: f64) -> f64 {
        let axis = [0.0, 1.0, 2.0, 3.0].map(|x| P(x, 0.0));
        let mut offset = axis.map(|p| P(p.x, 2.0));
        offset[1] = P(offset[1].x + x, offset[1].y + y);
        let curve = SmoothPart::of_bezier(&Bezier::new(axis), 0.0, 1.0);
        offset_error(&curve, 2.0, &Bezier::new(offset))
    }

    #[test]
    fn the_bound_is_close_to_known_errors() {
        assert!(error_of_moved_point(0.0, 0.0) < 1e-14);
        // The basis function of the point is at most 4/9.
        for (x, y) in [(1e-3, 0.0), (0.0, 1e-3), (0.0, -1e-3)] {
            let (error, exact) = (error_of_moved_point(x, y), 4.0 / 9.0 * 1e-3);
            assert!((exact..3.0 * exact).contains(&error), "{error}");
        }
    }

    #[test]
    fn the_wrong_side_is_never_accepted() {
        let axis = [0.0, 1.0, 2.0, 3.0].map(|x| P(x, 0.0));
        let curve = SmoothPart::of_bezier(&Bezier::new(axis), 0.0, 1.0);
        let offset = Bezier::new(axis.map(|p| P(p.x, 2.0)));
        assert_eq!(offset_error(&curve, -2.0, &offset), f64::INFINITY);
    }

    #[test]
    fn curves_that_stop_at_an_end_have_a_bound() {
        let stops = [P(0.0, 0.0), P(0.0, 0.0), P(3.0, 0.0), P(3.0, 0.0)];
        let offset = Bezier::new(stops.map(|p| P(p.x, 1.0)));
        let curve = SmoothPart::of_bezier(&Bezier::new(stops), 0.0, 1.0);
        assert_close!(offset_error(&curve, 1.0, &offset), 0.0, 1e-14);
    }
}

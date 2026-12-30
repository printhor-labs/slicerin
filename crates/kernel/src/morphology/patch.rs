//! Covers over loops of points.

use std::collections::BTreeMap;

use crate::boolean::{Side, triangulate};
use crate::geometry::SolidError;
use crate::primitives::{ExactPoint2, Frame, Point2, Point3, Tolerance, Vec3};

/// Longer loops are shortened first, because the time grows with the third power of the length.
const MOST: usize = 400;

/// Triangles between the points of a loop, in whose direction their sides run.
///
/// A flat loop gets a flat cover, and any other one that with the smallest area.
pub(super) fn patched(
    points: &[Point3],
    tolerance: &Tolerance,
) -> Result<Vec<[Point3; 3]>, SolidError> {
    if points.len() < 3 {
        return Ok(Vec::new());
    }
    Ok(flat(points, tolerance).unwrap_or_else(|| smallest(points)))
}

/// The cover of a loop that lies in a plane and does not cross itself.
fn flat(points: &[Point3], tolerance: &Tolerance) -> Option<Vec<[Point3; 3]>> {
    let origin = points[0];
    let next = points.iter().cycle().skip(1);
    let crosses = points.iter().zip(next);
    let crosses = crosses.map(|(&a, &b)| (a - origin).cross(b - origin));
    let double = crosses.fold(Vec3::ZERO, |sum, cross| sum + cross);
    let frame = Frame::from_normal(origin, double)?;
    let local: Vec<Point3> = points.iter().map(|&point| frame.to_local(point)).collect();
    if local
        .iter()
        .any(|point| point.z.abs() > 0.1 * tolerance.fit)
    {
        return None;
    }
    let key = |x: f64, y: f64| (x.to_bits(), y.to_bits());
    let mut places = BTreeMap::new();
    for (local, &point) in local.iter().zip(points) {
        places.entry(key(local.x, local.y)).or_insert(point);
    }
    let count = points.len() as u32;
    let sides: Vec<Side> = (0..count)
        .map(|index| Side {
            ends: [index, (index + 1) % count],
            winding: 1,
        })
        .collect();
    let flat = local
        .iter()
        .map(|point| ExactPoint2::from(Point2::new(point.x, point.y)));
    let cover = triangulate(flat.collect(), &sides);
    // The corners stay exactly where they are, or there would be gaps.
    let corners = cover.points.iter().map(|point| {
        let point = point.to_point();
        places.get(&key(point.x, point.y)).copied()
    });
    let corners: Option<Vec<Point3>> = corners.collect();
    let corners = corners?; // It crosses itself if there is a new point.
    let triangles: Vec<[Point3; 3]> = cover
        .triangles
        .iter()
        .map(|triangle| triangle.map(|corner| corners[corner as usize]))
        .collect();
    let area = |[a, b, c]: &[Point3; 3]| (*b - *a).cross(*c - *a).norm();
    let sum: f64 = triangles.iter().map(area).sum();
    // Where it goes around something twice, the areas differ.
    ((sum - double.norm()).abs() <= 1e-6 * sum).then_some(triangles)
}

/// The triangles with the smallest area together, found by dynamic programming: the best cover between
/// the points `i` and `k` consists of a triangle with some point `m` between them, and the best covers
/// from `i` to `m` and from `m` to `k`.
///
/// # References
///
/// - G. Barequet and M. Sharir (1995), *Filling gaps in the boundary of a polyhedron*,
///   [doi:10.1016/0167-8396(94)00011-G](https://doi.org/10.1016/0167-8396(94)00011-G)
/// - [Dynamic programming](https://en.wikipedia.org/wiki/Dynamic_programming)
fn smallest(points: &[Point3]) -> Vec<[Point3; 3]> {
    let (points, mut triangles) = shortened(points);
    let count = points.len();
    let mut best = vec![(0.0_f64, 0_usize); count * count];
    for width in 2..count {
        for first in 0..count - width {
            let last = first + width;
            let across = points[last] - points[first];
            let covers = (first + 1..last).map(|middle| {
                let area = across.cross(points[middle] - points[first]).norm() / 2.0;
                let rest = best[first * count + middle].0 + best[middle * count + last].0;
                (area + rest, middle)
            });
            let cover = covers.min_by(|a, b| a.0.total_cmp(&b.0));
            best[first * count + last] = cover.unwrap_or_default();
        }
    }
    let mut pending = vec![(0, count - 1)];
    while let Some((first, last)) = pending.pop() {
        if last - first > 1 {
            let middle = best[first * count + last].1;
            triangles.push([points[first], points[middle], points[last]]);
            pending.extend([(first, middle), (middle, last)]);
        }
    }
    triangles
}

/// Cuts corners off a loop, the smallest first, until it is short enough. Returns the rest of the loop
/// and the corners.
fn shortened(points: &[Point3]) -> (Vec<Point3>, Vec<[Point3; 3]>) {
    let mut points = points.to_vec();
    let mut corners = Vec::new();
    while points.len() > MOST {
        // Every other point at most, so that the loop becomes coarser everywhere.
        let mut order: Vec<usize> = (0..points.len()).collect();
        let count = points.len();
        let across = |i: usize| points[(i + count - 1) % count].distance(points[(i + 1) % count]);
        order.sort_by(|&a, &b| across(a).total_cmp(&across(b)));
        let mut is_kept = vec![true; count];
        let mut extra = count - MOST;
        for index in order {
            let (before, after) = ((index + count - 1) % count, (index + 1) % count);
            if extra > 0 && is_kept[before] && is_kept[after] {
                is_kept[index] = false;
                corners.push([points[before], points[index], points[after]]);
                extra -= 1;
            }
        }
        let kept = points.iter().zip(&is_kept).filter(|(_, is_kept)| **is_kept);
        points = kept.map(|(point, _)| *point).collect();
    }
    (points, corners)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use std::f64::consts::TAU;

    use super::*;
    use crate::testing::assert_close;

    fn area(triangles: &[[Point3; 3]]) -> f64 {
        let areas = triangles
            .iter()
            .map(|[a, b, c]| (*b - *a).cross(*c - *a).norm());
        areas.sum::<f64>() / 2.0
    }

    /// Each side of the loop belongs to one triangle, and all others to two.
    fn assert_covers(points: &[Point3], triangles: &[[Point3; 3]]) {
        assert_eq!(triangles.len(), points.len() - 2);
        let key = |p: Point3| [p.x, p.y, p.z].map(f64::to_bits);
        let mut open: BTreeMap<_, i32> = BTreeMap::new();
        for [a, b, c] in triangles.iter().map(|t| t.map(key)) {
            for (from, to) in [(a, b), (b, c), (c, a)] {
                *open.entry((from, to)).or_default() += 1;
                *open.entry((to, from)).or_default() -= 1;
            }
        }
        for (index, &point) in points.iter().enumerate() {
            let next = points[(index + 1) % points.len()];
            *open.entry((key(point), key(next))).or_default() -= 1;
            *open.entry((key(next), key(point))).or_default() += 1;
        }
        assert!(open.values().all(|&count| count == 0));
    }

    #[test]
    fn a_flat_loop_gets_its_area() {
        // An L, whose middle is outside.
        let points = [[0, 0], [9, 0], [9, 1], [1, 1], [1, 9], [0, 9]];
        let points = points.map(|[x, y]| Point3::new(f64::from(x), 3.0, -f64::from(y)));
        let cover = patched(&points, &Tolerance::default()).unwrap();
        assert_covers(&points, &cover);
        assert_close!(area(&cover), 17.0, 1e-9);
    }

    #[test]
    fn a_bent_loop_gets_the_smallest_cover() {
        // Two flat halves that meet at a right angle have 4 mm², and cutting off the corners is better.
        let corners = [
            [0, 0, 0],
            [2, 0, 0],
            [2, 1, 0],
            [2, 1, 1],
            [0, 1, 1],
            [0, 1, 0],
        ];
        let points = corners.map(|[x, y, z]| Point3::new(f64::from(x), f64::from(y), f64::from(z)));
        let cover = patched(&points, &Tolerance::default()).unwrap();
        assert_covers(&points, &cover);
        assert_close!(area(&cover), 1.0 + libm::sqrt(8.0), 1e-9);
    }

    #[test]
    fn a_long_loop_is_covered_soon() {
        let point = |i: usize| {
            let (y, x) = libm::sincos(TAU * i as f64 / 3000.0);
            Point3::new(10.0 * x, 10.0 * y, x * x)
        };
        let points: Vec<Point3> = (0..3000).map(point).collect();
        let cover = patched(&points, &Tolerance::default()).unwrap();
        assert_covers(&points, &cover);
        assert!(area(&cover) < 1.05 * 100.0 * TAU / 2.0);
    }
}

//! Points that are the same within a distance.

use std::collections::HashMap;

use crate::primitives::Point3;

/// Side of a cell, in radii. Larger cells hold more points, and smaller ones make it
/// more likely that neighbouring cells must be searched too.
const CELL_SIZE: f64 = 4.0;

/// For each point, the number of the point that replaces it: the nearest one at most
/// `radius` away that is kept, or itself.
///
/// Points are visited in order and kept if no kept point is near. So no point moves
/// further than `radius`, and points that were kept are more than `radius` apart.
/// Space is divided into cells, stored in a hash table, and only the cells within the
/// radius are searched.
///
/// `radius` must be positive.
///
/// # References
///
/// - [Hash table](https://en.wikipedia.org/wiki/Hash_table)
/// - G. Barequet and M. Sharir (1995), *Filling gaps in the boundary of a polyhedron*,
///   [doi:10.1016/0167-8396(94)00011-G](https://doi.org/10.1016/0167-8396(94)00011-G)
pub(crate) fn weld(points: &[Point3], radius: f64) -> Vec<u32> {
    const LAST: u32 = u32::MAX;
    let cell = |coordinate: f64| (coordinate / (CELL_SIZE * radius)).floor() as i64;
    // The points kept in each cell form a list: the first is in the table, and each one
    // knows the next.
    let mut first: HashMap<[i64; 3], u32> = HashMap::with_capacity(points.len() / 4);
    let mut next = vec![LAST; points.len()];
    let mut replacement = Vec::with_capacity(points.len());
    for (index, &point) in points.iter().enumerate() {
        let index = index as u32;
        let range = |coordinate: f64| cell(coordinate - radius)..=cell(coordinate + radius);
        let mut nearest: Option<(f64, u32)> = None;
        for x in range(point.x) {
            for y in range(point.y) {
                for z in range(point.z) {
                    let mut other = first.get(&[x, y, z]).copied().unwrap_or(LAST);
                    while other != LAST {
                        let distance = point.distance(points[other as usize]);
                        let is_nearer = nearest.is_none_or(|best| (distance, other) < best);
                        if distance <= radius && is_nearer {
                            nearest = Some((distance, other));
                        }
                        other = next[other as usize];
                    }
                }
            }
        }
        replacement.push(nearest.map_or(index, |(_, other)| other));
        if nearest.is_none() {
            let place = [cell(point.x), cell(point.y), cell(point.z)];
            next[index as usize] = first.insert(place, index).unwrap_or(LAST);
        }
    }
    replacement
}

#[cfg(test)]
mod tests {
    use proptest::{collection::vec, prelude::*};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::point3;

    #[test]
    fn zeros_of_both_signs_are_the_same_point() {
        let points = [Point3::new(0.0, 0.0, 0.0), Point3::new(-0.0, 0.0, -0.0)];
        assert_eq!(weld(&points, 1e-6), [0, 0]);
    }

    proptest! {
        #[test]
        fn agrees_with_comparing_all(points in vec(point3(), 0..60), radius in 1.0..500.0) {
            let mut expected: Vec<u32> = Vec::new();
            for (index, point) in points.iter().enumerate() {
                let kept = (0..index).filter(|&i| expected[i] == i as u32);
                let nearest = kept
                    .map(|i| (point.distance(points[i]), i))
                    .filter(|near| near.0 <= radius)
                    .min_by(|a, b| a.partial_cmp(b).unwrap());
                expected.push(nearest.map_or(index, |near| near.1) as u32);
            }
            prop_assert_eq!(weld(&points, radius), expected);
        }
    }
}

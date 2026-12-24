//! The points that are nearest to a place.

use crate::primitives::{Point3, Vec3};

/// Points in a leaf. Fewer make the tree deeper, and more are compared in vain.
const LEAF: usize = 8;

/// Finds the nearest of many points quickly.
///
/// The points are divided in two halves along X, each half along Y, then along Z, and so on. The
/// halves of a range are next to each other in memory, so no pointers are needed.
/// Points at the same distance are ordered by their number, so the result does not depend on the
/// shape of the tree.
///
/// # References
///
/// - J. L. Bentley (1975), *Multidimensional binary search trees used for associative
///   searching*, [doi:10.1145/361002.361007](https://doi.org/10.1145/361002.361007)
/// - [k-d tree](https://en.wikipedia.org/wiki/K-d_tree)
#[derive(Debug, Clone, PartialEq)]
pub struct PointTree {
    /// The points with their numbers, in the order of the tree.
    points: Vec<(Point3, u32)>,
}

/// A point that was found.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Near {
    /// The square of its distance, in mm².
    pub distance_squared: f64,
    /// Its number.
    pub index: u32,
}

impl Near {
    fn key(&self) -> (f64, u32) {
        (self.distance_squared, self.index)
    }
}

fn along(vector: Vec3, axis: usize) -> f64 {
    [vector.x, vector.y, vector.z][axis]
}

impl PointTree {
    /// Prepares the search. The coordinates must be finite.
    pub fn new(points: &[Point3]) -> Self {
        let mut points: Vec<(Point3, u32)> = points.iter().copied().zip(0..).collect();
        divide(&mut points);
        Self { points }
    }

    /// The `count` points nearest to `place` that are at most `radius` away, the nearest first.
    /// They replace what is in `found`.
    pub fn nearest(&self, place: Point3, count: usize, radius: f64, found: &mut Vec<Near>) {
        found.clear();
        if count > 0 {
            search(&self.points, place, count, radius * radius, found);
        }
    }

    /// The nearest point.
    pub fn first(&self, place: Point3) -> Option<Near> {
        let mut found = Vec::with_capacity(2);
        self.nearest(place, 1, f64::INFINITY, &mut found);
        found.first().copied()
    }
}

/// Puts the middle point of each range in the middle, and the smaller ones before it.
fn divide(points: &mut [(Point3, u32)]) {
    let mut ranges = vec![(points, 0)];
    while let Some((range, axis)) = ranges.pop() {
        if range.len() <= LEAF {
            continue;
        }
        let middle = range.len() / 2;
        let key = |entry: &(Point3, u32)| (along(entry.0 - Point3::ORIGIN, axis), entry.1);
        range.select_nth_unstable_by(middle, |a, b| {
            let (a, b) = (key(a), key(b));
            a.0.total_cmp(&b.0).then(a.1.cmp(&b.1))
        });
        let (low, high) = range.split_at_mut(middle);
        ranges.push((low, (axis + 1) % 3));
        ranges.push((&mut high[1..], (axis + 1) % 3));
    }
}

fn search(
    points: &[(Point3, u32)],
    place: Point3,
    count: usize,
    limit: f64,
    found: &mut Vec<Near>,
) {
    let try_point = |entry: &(Point3, u32), found: &mut Vec<Near>| {
        let near = Near {
            distance_squared: (entry.0 - place).norm_squared(),
            index: entry.1,
        };
        if near.distance_squared > limit {
            return;
        }
        if found.len() == count {
            if found.last().is_some_and(|last| last.key() <= near.key()) {
                return;
            }
            found.pop();
        }
        let position = found.partition_point(|other| other.key() < near.key());
        found.insert(position, near);
    };
    // Ranges that may have nearer points, with the square of the distance to their half space.
    let mut ranges = vec![(points, 0, 0.0)];
    while let Some((range, axis, apart)) = ranges.pop() {
        let is_full = found.len() == count;
        let farthest = found.last().filter(|_| is_full);
        if apart > farthest.map_or(limit, |last| last.distance_squared) {
            continue;
        }
        if range.len() <= LEAF {
            range.iter().for_each(|entry| try_point(entry, found));
            continue;
        }
        let middle = range.len() / 2;
        let offset = along(place - range[middle].0, axis);
        let (low, high) = (&range[..middle], &range[middle + 1..]);
        let (near, far) = if offset < 0.0 {
            (low, high)
        } else {
            (high, low)
        };
        let next = (axis + 1) % 3;
        ranges.push((far, next, apart.max(offset * offset)));
        ranges.push((near, next, apart));
        try_point(&range[middle], found);
    }
}

#[cfg(test)]
mod tests {
    use proptest::{collection::vec, prelude::*};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::point3;

    proptest! {
        #[test]
        fn agrees_with_comparing_all(
            points in vec(point3(), 0..200),
            place in point3(),
            count in 0_usize..12,
            radius in 1.0..2000.0,
        ) {
            // Some points twice, to have equal distances.
            let points: Vec<_> = points.iter().chain(points.iter().take(20)).copied().collect();
            let near = points.iter().zip(0..).map(|(point, index)| Near {
                distance_squared: (*point - place).norm_squared(),
                index,
            });
            let mut expected: Vec<Near> =
                near.filter(|near| near.distance_squared <= radius * radius).collect();
            expected.sort_by(|a, b| a.key().partial_cmp(&b.key()).unwrap());
            expected.truncate(count);
            let mut found = Vec::new();
            PointTree::new(&points).nearest(place, count, radius, &mut found);
            prop_assert_eq!(found, expected);
        }
    }
}

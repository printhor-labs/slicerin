//! Triangles that are only a line after rounding.

use std::collections::{BTreeSet, HashMap};

use crate::primitives::Point3;

/// The triangles of a surface without most of those that have a corner at most `limit` away from the
/// opposite side, and for each one the number of the old triangle whose plane it has. `None` if
/// nothing changes.
///
/// Such a triangle has no direction, because rounding its corners may turn it to any side. It then
/// crosses its neighbours, and each boolean would divide all of them again. The corner is treated as
/// a point of the side: the side disappears, and the triangle beyond it is divided at the corner.
/// No vertex moves, so the surface moves by at most `limit`, and it stays closed.
///
/// A triangle stays if its neighbour is as thin or if two triangles would then share more than a
/// side. Each change leaves one thin triangle less, so this comes to an end.
///
/// # References
///
/// - [Flip graph](https://en.wikipedia.org/wiki/Flip_graph), for the exchange of the side of two triangles
/// - M. Botsch and L. P. Kobbelt (2001), [*A robust procedure to eliminate degenerate faces from triangle
///   meshes*](https://graphics.rwth-aachen.de/publication/03134), Vision, Modeling, and Visualization, for
///   these triangles, which it calls caps. It removes them in another way.
pub(super) fn without_slivers(
    points: &[Point3],
    triangles: &[[u32; 3]],
    limit: f64,
) -> Option<(Vec<[u32; 3]>, Vec<usize>)> {
    let thin_corner = |triangle: [u32; 3]| thin_corner(points, triangle, limit);
    let is_thin = |triangle: &[u32; 3]| thin_corner(*triangle).is_some();
    let thin = (0..triangles.len()).filter(|&index| is_thin(&triangles[index]));
    let mut pending: BTreeSet<usize> = thin.collect();
    if pending.is_empty() {
        return None;
    }

    /// The mark of a side that several triangles have in the same direction.
    const SEVERAL: usize = usize::MAX;
    let sides = |[a, b, c]: [u32; 3]| [[a, b], [b, c], [c, a]];
    // Which triangle has a side in this direction.
    let mut owners: HashMap<[u32; 2], usize> = HashMap::with_capacity(3 * triangles.len());
    for (index, &triangle) in triangles.iter().enumerate() {
        for side in sides(triangle) {
            owners
                .entry(side)
                .and_modify(|owner| *owner = SEVERAL)
                .or_insert(index);
        }
    }

    let mut triangles = triangles.to_vec();
    let mut sources: Vec<usize> = (0..triangles.len()).collect();
    let mut is_changed = false;
    while let Some(index) = pending.pop_first() {
        let Some([start, end, corner]) = thin_corner(triangles[index]) else {
            continue;
        };
        let owner = |side: [u32; 2]| owners.get(&side).copied();
        let Some(other) = owner([end, start]).filter(|&other| other != SEVERAL) else {
            continue;
        };
        if owner([start, end]) != Some(index) {
            continue;
        }
        let mut others = triangles[other].into_iter();
        let far = others.find(|&vertex| vertex != start && vertex != end);
        let Some(far) = far.filter(|&far| far != corner) else {
            continue;
        };
        if owner([corner, far]).is_some() || owner([far, corner]).is_some() {
            continue;
        }
        let divided = [[corner, start, far], [corner, far, end]];
        if divided.iter().any(is_thin) {
            continue;
        }
        for side in [[start, end], [end, start]] {
            owners.remove(&side);
        }
        sources[index] = sources[other];
        for (place, triangle) in [index, other].into_iter().zip(divided) {
            triangles[place] = triangle;
            for side in sides(triangle) {
                // Sides that several triangles have keep their mark.
                let known = owners.entry(side).or_insert(place);
                if *known != SEVERAL {
                    *known = place;
                }
            }
        }
        // A thin neighbour may have waited for this.
        for [a, b] in divided.into_iter().flat_map(sides) {
            if let Some(&next) = owners.get(&[b, a])
                && next != SEVERAL
                && is_thin(&triangles[next])
            {
                pending.insert(next);
            }
        }
        is_changed = true;
    }
    is_changed.then_some((triangles, sources))
}

/// The corners of a triangle, with the one opposite the longest side at the end, if that one is at
/// most `limit` away from the side.
///
/// # References
///
/// - [Altitude of a triangle](https://en.wikipedia.org/wiki/Altitude_(triangle))
fn thin_corner(points: &[Point3], [a, b, c]: [u32; 3], limit: f64) -> Option<[u32; 3]> {
    let length = |[start, end, _]: [u32; 3]| points[start as usize].distance(points[end as usize]);
    let turned = [[a, b, c], [b, c, a], [c, a, b]].into_iter();
    let longest = turned.max_by(|one, other| length(*one).total_cmp(&length(*other)))?;
    let [start, end, corner] = longest.map(|vertex| points[vertex as usize]);
    let area = (end - start).cross(corner - start).norm();
    (area <= limit * length(longest)).then_some(longest)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    /// A tetrahedron with a point on one of its edges that is a little beside it.
    fn points(beside: f64) -> Vec<Point3> {
        let corners = [
            [0.0, 0.0, 0.0],
            [10.0, 0.0, 0.0],
            [0.0, 10.0, 0.0],
            [0.0, 0.0, 10.0],
            [5.0, beside, 0.0],
        ];
        corners.map(|[x, y, z]| Point3::new(x, y, z)).to_vec()
    }

    const TRIANGLES: [[u32; 3]; 6] = [
        [0, 2, 4],
        [4, 2, 1],
        [0, 4, 1],
        [0, 1, 3],
        [1, 2, 3],
        [2, 0, 3],
    ];

    #[test]
    fn a_corner_on_the_opposite_side_divides_the_neighbour() {
        let (triangles, sources) = without_slivers(&points(1e-9), &TRIANGLES, 1e-6).unwrap();
        assert_eq!(triangles.len(), 6);
        assert_eq!(sources, [0, 1, 3, 3, 4, 5]);
        let edges = crate::topology::TriangleEdges::new(&triangles);
        assert_eq!(edges.edge_defects(), []);
        let is_thin = |triangle| thin_corner(&points(1e-9), triangle, 1e-6).is_some();
        assert!(!triangles.into_iter().any(is_thin));
    }

    #[test]
    fn real_triangles_stay() {
        assert_eq!(without_slivers(&points(1e-3), &TRIANGLES, 1e-6), None);
    }
}

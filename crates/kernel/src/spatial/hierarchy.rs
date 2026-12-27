//! Bounding volume hierarchy.

use crate::primitives::{Bounds2, Point2};

/// Largest number of boxes in a leaf.
const LEAF_SIZE: usize = 8;

/// A group of boxes. Its children, if any, are at `2 i + 1` and `2 i + 2`.
#[derive(Debug)]
struct Node {
    bounds: Bounds2,
    first: usize,
    last: usize,
}

/// Groups of boxes in a binary tree that halves them in the order of a curve that fills the
/// plane, so boxes that are close to each other share a group.
///
/// A tree was chosen over a uniform grid because the pieces of a boundary may have very
/// different lengths. Sorting once by a number is several times faster than choosing the best
/// division at each level, and the groups are almost as good.
///
/// # References
///
/// - [Bounding volume hierarchy](https://en.wikipedia.org/wiki/Bounding_volume_hierarchy)
/// - I. Kamel and C. Faloutsos (1993), *On Packing R-trees*,
///   [doi:10.1145/170088.170403](https://doi.org/10.1145/170088.170403)
#[derive(Debug)]
struct Hierarchy {
    nodes: Vec<Node>,
    first_leaf: usize,
    /// The boxes in the order of the leaves, to read them one after another, with their
    /// original positions.
    boxes: Vec<(Bounds2, u32)>,
}

impl Hierarchy {
    /// Returns `None` without boxes.
    fn new(boxes: &[Bounds2]) -> Option<Self> {
        let everything = boxes.iter().copied().reduce(Bounds2::union)?;
        // The position is the lower half, so equal places keep their order.
        let mut order: Vec<u64> = boxes
            .iter()
            .zip(0..)
            .map(|(bounds, i)| u64::from(hilbert(bounds.center(), everything)) << 32 | i)
            .collect();
        order.sort_unstable();
        let boxes: Vec<(Bounds2, u32)> = order
            .iter()
            .map(|key| (boxes[(key & 0xffff_ffff) as usize], *key as u32))
            .collect();

        // Halving gives groups whose sizes differ by at most one, so the tree is complete
        // and its depth is known.
        let mut levels = 0;
        while boxes.len() >> levels > LEAF_SIZE {
            levels += 1;
        }
        let first_leaf = (1 << levels) - 1;
        let mut nodes: Vec<Node> = Vec::with_capacity((2 << levels) - 1);
        nodes.push(Node {
            bounds: everything,
            first: 0,
            last: boxes.len(),
        });
        for parent in 0..first_leaf {
            let Node { first, last, .. } = nodes[parent];
            let middle = usize::midpoint(first, last);
            nodes.extend([(first, middle), (middle, last)].map(|(first, last)| Node {
                bounds: everything,
                first,
                last,
            }));
        }
        for node in (0..nodes.len()).rev() {
            nodes[node].bounds = if node < first_leaf {
                nodes[2 * node + 1].bounds.union(nodes[2 * node + 2].bounds)
            } else {
                let group = boxes[nodes[node].first..nodes[node].last].iter();
                let bounds = group.map(|(bounds, _)| *bounds).reduce(Bounds2::union);
                bounds.unwrap_or(everything)
            };
        }
        Some(Self {
            nodes,
            first_leaf,
            boxes,
        })
    }

    /// The boxes of a leaf with their original positions. `None` if it is not a leaf.
    fn leaf(&self, node: usize) -> Option<impl Iterator<Item = (Bounds2, usize)> + Clone> {
        let Node { first, last, .. } = self.nodes[node];
        let boxes = self.boxes[first..last].iter();
        (node >= self.first_leaf).then(|| boxes.map(|(bounds, i)| (*bounds, *i as usize)))
    }
}

/// Boxes, to find those that touch another one.
#[derive(Debug)]
pub(crate) struct BoxTree(Hierarchy);

impl BoxTree {
    /// Returns `None` without boxes.
    pub fn new(boxes: &[Bounds2]) -> Option<Self> {
        Hierarchy::new(boxes).map(Self)
    }

    /// Calls `visit` with the position of each box that overlaps or touches another one.
    ///
    /// # References
    ///
    /// - [Bounding volume hierarchy](https://en.wikipedia.org/wiki/Bounding_volume_hierarchy)
    pub fn touching(&self, bounds: Bounds2, mut visit: impl FnMut(usize)) {
        self.descend(0, bounds, &mut visit);
    }

    fn descend(&self, node: usize, bounds: Bounds2, visit: &mut impl FnMut(usize)) {
        if !self.0.nodes[node].bounds.intersects(bounds) {
            return;
        }
        if let Some(leaf) = self.0.leaf(node) {
            let found = leaf.filter(|(other, _)| other.intersects(bounds));
            found.for_each(|(_, index)| visit(index));
        } else {
            self.descend(2 * node + 1, bounds, visit);
            self.descend(2 * node + 2, bounds, visit);
        }
    }
}

/// The position of a point on the Hilbert curve that fills a box, divided into 2¹⁶ × 2¹⁶ cells.
///
/// From the largest square to the smallest one, it adds the cells of the quadrants before that
/// of the point, and turns that quadrant so that its curve starts at the origin. Unlike the
/// Z-order curve it never jumps, so its groups are smaller and overlap less.
///
/// # References
///
/// - [Hilbert curve](https://en.wikipedia.org/wiki/Hilbert_curve#Applications_and_mapping_algorithms)
fn hilbert(point: Point2, bounds: Bounds2) -> u32 {
    // Without a size, the quotient is not a number, which becomes zero.
    let cell = |distance: f64, size: f64| (distance / size * 65_535.0) as u32;
    let (from, size) = (point - bounds.min(), bounds.size());
    let (mut x, mut y) = (cell(from.x, size.x), cell(from.y, size.y));
    let mut position = 0;
    for bit in (0..16).rev() {
        let (right, up) = (x >> bit & 1, y >> bit & 1);
        position = position << 2 | (3 * right) ^ up;
        // Without branches: a mirror for the last quadrant, and then x and y change places
        // in the first and the last one.
        let mirror = (right & (up ^ 1)).wrapping_neg();
        (x, y) = (x ^ mirror, y ^ mirror);
        let swap = (x ^ y) & up.wrapping_sub(1);
        (x, y) = (x ^ swap, y ^ swap);
    }
    position
}

/// Comparisons for each box up to which a sweep is faster than a hierarchy.
const SWEPT: usize = 24;

/// Calls `visit` once for every pair of boxes that overlap or touch, with the smaller
/// position first. The boxes must be sorted by their left side.
///
/// Most boundaries are made of short pieces, so only a few boxes share any vertical line.
/// Then each box is compared with the next ones, as far as its right side. If that would be
/// too many, a hierarchy discards two groups together if their bounds are apart.
///
/// # References
///
/// - [Sweep and prune](https://en.wikipedia.org/wiki/Sweep_and_prune)
/// - [Bounding volume hierarchy](https://en.wikipedia.org/wiki/Bounding_volume_hierarchy)
pub(crate) fn overlapping_pairs(boxes: &[Bounds2], mut visit: impl FnMut(usize, usize)) {
    debug_assert!(boxes.is_sorted_by(|a, b| a.min().x <= b.min().x));
    // Up to where each box must be compared.
    let mut allowed = SWEPT * boxes.len();
    let mut lasts = Vec::with_capacity(boxes.len());
    for (i, bounds) in boxes.iter().enumerate() {
        let right = bounds.max().x;
        let next = boxes[i + 1..].iter().take(allowed + 1);
        let count = next.take_while(|other| other.min().x <= right).count();
        if count > allowed {
            break;
        }
        allowed -= count;
        lasts.push(i + 1 + count);
    }
    if lasts.len() < boxes.len() {
        return overlapping_in_groups(boxes, visit);
    }
    for (i, (bounds, last)) in boxes.iter().zip(lasts).enumerate() {
        let (low, high) = (bounds.min().y, bounds.max().y);
        for (j, other) in boxes[i + 1..last].iter().enumerate() {
            if other.min().y <= high && low <= other.max().y {
                visit(i, i + 1 + j);
            }
        }
    }
}

/// The same with a hierarchy, for boxes in any order.
fn overlapping_in_groups(boxes: &[Bounds2], mut visit: impl FnMut(usize, usize)) {
    let Some(tree) = Hierarchy::new(boxes) else {
        return;
    };
    let mut report = |(a, i): (Bounds2, usize), (b, j): (Bounds2, usize)| {
        if a.intersects(b) {
            visit(i.min(j), i.max(j));
        }
    };
    let mut pending = vec![(0, 0)];
    while let Some((a, b)) = pending.pop() {
        if a == b {
            if let Some(mut leaf) = tree.leaf(a) {
                while let Some(first) = leaf.next() {
                    leaf.clone().for_each(|second| report(first, second));
                }
            } else {
                let (left, right) = (2 * a + 1, 2 * a + 2);
                pending.extend([(left, left), (right, right), (left, right)]);
            }
        } else if tree.nodes[a].bounds.intersects(tree.nodes[b].bounds) {
            // Both are at the same level.
            if let (Some(firsts), Some(seconds)) = (tree.leaf(a), tree.leaf(b)) {
                for first in firsts {
                    seconds.clone().for_each(|second| report(first, second));
                }
            } else {
                for i in [2 * a + 1, 2 * a + 2] {
                    pending.extend([(i, 2 * b + 1), (i, 2 * b + 2)]);
                }
            }
        }
    }
}

/// Calls `visit` once for every box of the first list and every one of the second list that
/// overlap or touch, with both positions.
///
/// # References
///
/// - [Bounding volume hierarchy](https://en.wikipedia.org/wiki/Bounding_volume_hierarchy)
pub(crate) fn overlapping_between(
    firsts: &[Bounds2],
    seconds: &[Bounds2],
    mut visit: impl FnMut(usize, usize),
) {
    let (Some(one), Some(other)) = (Hierarchy::new(firsts), Hierarchy::new(seconds)) else {
        return;
    };
    let mut pending = vec![(0, 0)];
    while let Some((a, b)) = pending.pop() {
        if !one.nodes[a].bounds.intersects(other.nodes[b].bounds) {
            continue;
        }
        match (one.leaf(a), other.leaf(b)) {
            (Some(firsts), Some(seconds)) => {
                for (first, i) in firsts {
                    for (second, j) in seconds.clone() {
                        if first.intersects(second) {
                            visit(i, j);
                        }
                    }
                }
            }
            (None, Some(_)) => pending.extend([(2 * a + 1, b), (2 * a + 2, b)]),
            (Some(_), None) => pending.extend([(a, 2 * b + 1), (a, 2 * b + 2)]),
            (None, None) => {
                for i in [2 * a + 1, 2 * a + 2] {
                    pending.extend([(i, 2 * b + 1), (i, 2 * b + 2)]);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use proptest::{collection::vec, prelude::*};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    proptest! {
        #[test]
        fn finds_the_same_pairs_as_comparing_all(
            corners in vec((0..40, 0..40, 0..9, 0..9), 0..250),
        ) {
            let boxes: Vec<Bounds2> = corners
                .into_iter()
                .filter_map(|(x, y, width, height)| {
                    let corner = |x, y| Point2::new(f64::from(x), f64::from(y));
                    Bounds2::from_points([corner(x, y), corner(x + width, y + height)])
                })
                .collect();
            let mut found = Vec::new();
            overlapping_in_groups(&boxes, |i, j| found.push((i, j)));
            found.sort_unstable();
            let all = (0..boxes.len()).flat_map(|i| (i + 1..boxes.len()).map(move |j| (i, j)));
            let expected: Vec<_> = all.filter(|&(i, j)| boxes[i].intersects(boxes[j])).collect();
            prop_assert_eq!(found, expected);

            // Sorted, with a sweep or with a hierarchy.
            let mut sorted = boxes.clone();
            sorted.sort_by(|a, b| a.min().x.total_cmp(&b.min().x));
            let (mut found, mut expected) = (Vec::new(), Vec::new());
            overlapping_pairs(&sorted, |i, j| found.push((i, j)));
            overlapping_in_groups(&sorted, |i, j| expected.push((i, j)));
            found.sort_unstable();
            expected.sort_unstable();
            prop_assert_eq!(found, expected);

            // Between two groups of different sizes.
            let (firsts, seconds) = boxes.split_at(boxes.len() / 4);
            let mut found = Vec::new();
            overlapping_between(firsts, seconds, |i, j| found.push((i, j)));
            found.sort_unstable();
            let all = (0..firsts.len()).flat_map(|i| (0..seconds.len()).map(move |j| (i, j)));
            let expected: Vec<_> =
                all.filter(|&(i, j)| firsts[i].intersects(seconds[j])).collect();
            prop_assert_eq!(found, expected);
        }
    }
}

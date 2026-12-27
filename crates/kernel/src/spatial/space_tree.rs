//! Boxes in space, to find what is nearest to a point.

use crate::primitives::{Bounds3, Point3, Vec3};

/// Largest number of boxes in a leaf.
const LEAF: usize = 4;

/// Groups of boxes in a binary tree. Each group is halved along the longest side of the box around
/// its centers.
///
/// The halves of a range are next to each other in memory. The bounds of the groups are stored in the
/// order in which the ranges are divided, so the first half of a group follows it.
///
/// # References
///
/// - [Bounding volume hierarchy](https://en.wikipedia.org/wiki/Bounding_volume_hierarchy)
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct SpaceTree {
    nodes: Vec<Node>,
    /// The boxes in the order of the leaves, with their original positions.
    boxes: Vec<(Bounds3, u32)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
struct Node {
    bounds: Bounds3,
    first: u32,
    last: u32,
    /// Position of the second half. Zero for a leaf.
    second: u32,
}

fn sides(vector: Vec3) -> [f64; 3] {
    [vector.x, vector.y, vector.z]
}

/// The square of the distance from a point to a box, or zero inside.
fn apart(bounds: Bounds3, place: Point3) -> f64 {
    let (low, high) = (sides(bounds.min() - place), sides(place - bounds.max()));
    let along = |axis: usize| low[axis].max(high[axis]).max(0.0);
    (0..3).map(|axis| along(axis) * along(axis)).sum()
}

impl SpaceTree {
    /// Returns `None` without boxes.
    pub fn new(boxes: &[Bounds3]) -> Option<Self> {
        let mut boxes: Vec<(Bounds3, u32)> = boxes.iter().copied().zip(0..).collect();
        let mut nodes: Vec<Node> = Vec::new();
        // Ranges, with the group whose second half they are.
        let mut pending = vec![(0, boxes.len(), None)];
        while let Some((first, last, parent)) = pending.pop() {
            let group = &mut boxes[first..last];
            let bounds = group.iter().map(|entry| entry.0).reduce(Bounds3::union)?;
            let index = nodes.len();
            if let Some(parent) = parent {
                let parent: &mut Node = &mut nodes[parent];
                parent.second = index as u32;
            }
            nodes.push(Node {
                bounds,
                first: first as u32,
                last: last as u32,
                second: 0,
            });
            if last - first <= LEAF {
                continue;
            }
            let centers = Bounds3::from_points(group.iter().map(|entry| entry.0.center()))?;
            let size = sides(centers.size());
            let longest = (0..3).fold(
                0,
                |best, axis| if size[axis] > size[best] { axis } else { best },
            );
            let key = |entry: &(Bounds3, u32)| sides(entry.0.center() - Point3::ORIGIN)[longest];
            let middle = group.len() / 2;
            group.select_nth_unstable_by(middle, |a, b| {
                key(a).total_cmp(&key(b)).then(a.1.cmp(&b.1))
            });
            // The last one is taken first, and becomes the next group.
            pending.push((first + middle, last, Some(index)));
            pending.push((first, first + middle, None));
        }
        Some(Self { nodes, boxes })
    }

    /// The position of the shape nearest to a point, with the square of its distance, if that is less
    /// than `limit`. `measure` returns the square of the distance to the shape in a box. Of several at
    /// the same distance, it is the one with the smallest position.
    ///
    /// Groups that are further than the best one so far are left out, and the nearer half of a group
    /// comes first.
    ///
    /// # References
    ///
    /// - N. Roussopoulos, S. Kelley and F. Vincent (1995), *Nearest neighbor queries*,
    ///   [doi:10.1145/223784.223794](https://doi.org/10.1145/223784.223794)
    pub fn nearest(
        &self,
        place: Point3,
        limit: f64,
        measure: impl FnMut(usize) -> f64,
    ) -> Option<(usize, f64)> {
        self.smallest(|bounds| apart(bounds, place), limit, measure)
    }

    /// The position of the shape with the smallest value, with that value, if it is less than `limit`.
    /// `bound` returns a value for a box that nothing inside of it is below, and `measure` returns that of
    /// a shape. Of several with the same value, it is the one with the smallest position.
    ///
    /// # References
    ///
    /// - [Branch and bound](https://en.wikipedia.org/wiki/Branch_and_bound)
    pub fn smallest(
        &self,
        bound: impl Fn(Bounds3) -> f64,
        limit: f64,
        mut measure: impl FnMut(usize) -> f64,
    ) -> Option<(usize, f64)> {
        let mut best: Option<(f64, u32)> = None;
        let mut pending = vec![(0, bound(self.nodes[0].bounds))];
        while let Some((index, distance)) = pending.pop() {
            let farthest = best.map_or(limit, |best| best.0);
            if distance > farthest {
                continue;
            }
            let node = self.nodes[index];
            if node.second == 0 {
                for (bounds, position) in &self.boxes[node.first as usize..node.last as usize] {
                    let farthest = best.map_or(limit, |best| best.0);
                    if bound(*bounds) > farthest {
                        continue;
                    }
                    let found = (measure(*position as usize), *position);
                    if found.0 < limit && best.is_none_or(|best| found < best) {
                        best = Some(found);
                    }
                }
                continue;
            }
            let halves = [index + 1, node.second as usize];
            let [near, far] = halves.map(|half| (half, bound(self.nodes[half].bounds)));
            if near.1 <= far.1 {
                pending.extend([far, near]);
            } else {
                pending.extend([near, far]);
            }
        }
        best.map(|(distance, position)| (position as usize, distance))
    }
}

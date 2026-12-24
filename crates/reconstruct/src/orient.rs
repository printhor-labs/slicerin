//! Which side of each point is the outside.

use std::cmp::Reverse;
use std::collections::BinaryHeap;

use slicerin_kernel::{PointTree, Vec3};

use crate::samples::{NEIGHBOURS, Sample};

/// Turns the directions so that neighbours agree and look outwards.
///
/// The direction goes from each point to a neighbour, first along the pairs that leave the least
/// doubt: a minimum spanning tree. To compare two directions, one is mirrored on the plane between
/// both points. On a circle through both, the mirrored direction is exactly the other one, so this
/// also goes around sharp edges, where the directions themselves are perpendicular.
///
/// Newer methods look at all points together. They need a global solution many times, while
/// here [`reconstruct`](crate::reconstruct) only uses its own to correct what is still wrong.
///
/// # References
///
/// - H. Hoppe et al. (1992), *Surface reconstruction from unorganized points*,
///   [doi:10.1145/133994.134011](https://doi.org/10.1145/133994.134011)
/// - N. Schertler, B. Savchynskyy, S. Gumhold (2017), *Towards globally optimal normal orientations
///   for large point clouds*, [doi:10.1111/cgf.12795](https://doi.org/10.1111/cgf.12795)
/// - [Prim's algorithm](https://en.wikipedia.org/wiki/Prim%27s_algorithm)
pub fn orient(samples: &mut [Sample], tree: &PointTree) {
    let neighbours = |index: usize, found: &mut Vec<_>| {
        tree.nearest(samples[index].point, NEIGHBOURS, f64::INFINITY, found);
    };
    // Neighbours are not mutual, so each pair is stored at both ends.
    let mut pairs: Vec<Vec<u32>> = vec![Vec::new(); samples.len()];
    let mut found = Vec::new();
    for index in 0..samples.len() {
        neighbours(index, &mut found);
        for near in &found {
            if near.index as usize != index {
                pairs[index].push(near.index);
                pairs[near.index as usize].push(index as u32);
            }
        }
    }
    let mut is_done = vec![false; samples.len()];
    for start in 0..samples.len() {
        if is_done[start] {
            continue;
        }
        let mut group = Vec::new();
        let mut waiting = BinaryHeap::from([Reverse((0_u32, start as u32, start as u32))]);
        while let Some(Reverse((_, index, from))) = waiting.pop() {
            let index = index as usize;
            if std::mem::replace(&mut is_done[index], true) {
                continue;
            }
            if agreement(&samples[from as usize], &samples[index]) < 0.0 {
                samples[index].normal = -samples[index].normal;
            }
            group.push(index);
            for &next in pairs[index].iter().filter(|next| !is_done[**next as usize]) {
                let agreement = agreement(&samples[index], &samples[next as usize]);
                // Whole numbers have an order. This is finer than the noise.
                let doubt = ((1.0 - agreement.abs()).max(0.0) * 1e6) as u32;
                waiting.push(Reverse((doubt, next, index as u32)));
            }
        }
        face_outwards(samples, &group);
    }
}

/// Positive if two directions agree, and close to one if there is no doubt.
pub fn agreement(a: &Sample, b: &Sample) -> f64 {
    let mirrored = match (b.point - a.point).normalized() {
        Some(way) => a.normal - way * (2.0 * way.dot(a.normal)),
        None => a.normal,
    };
    mirrored.dot(b.normal)
}

/// Turns a group whose directions agree so that it encloses a positive volume.
///
/// # References
///
/// - [Divergence theorem](https://en.wikipedia.org/wiki/Divergence_theorem)
fn face_outwards(samples: &mut [Sample], group: &[usize]) {
    let count = group.len() as f64;
    let origin = samples[group[0]].point;
    let offsets = group.iter().map(|&index| samples[index].point - origin);
    let middle = origin + offsets.fold(Vec3::ZERO, |sum, offset| sum + offset) / count;
    let flow = group.iter().map(|&index| {
        let sample = &samples[index];
        sample.area * sample.normal.dot(sample.point - middle)
    });
    if flow.sum::<f64>() < 0.0 {
        for &index in group {
            samples[index].normal = -samples[index].normal;
        }
    }
}

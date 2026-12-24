//! Cleaning: from what a scanner measured to evenly spaced points with a direction and an area.

use std::collections::HashMap;
use std::f64::consts::PI;

use slicerin_kernel::{Near, Point3, PointCloud, PointTree, Vec3};

use crate::symmetric::eigen;

/// Points around each one that decide its direction. Fewer follow the noise, and more round off
/// edges.
pub const NEIGHBOURS: usize = 16;

/// A point of the surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sample {
    pub point: Point3,
    /// The direction out of the material, of length one. Before
    /// [`orient`](crate::orient::orient), it may be the opposite one.
    pub normal: Vec3,
    /// The surface that it stands for, in mm².
    pub area: f64,
}

/// The mean of the points in each cell of a grid, in the order in which the cells first appear.
/// This makes the density even and averages the noise.
///
/// # References
///
/// - [Voxel](https://en.wikipedia.org/wiki/Voxel)
pub fn thinned(cloud: &PointCloud, cell: f64) -> PointCloud {
    let mut numbers: HashMap<[i64; 3], usize> = HashMap::new();
    let mut sums: Vec<(Vec3, Vec3, f64)> = Vec::new();
    for (index, point) in cloud.points.iter().enumerate() {
        let key = [point.x, point.y, point.z].map(|value| (value / cell).floor() as i64);
        let number = *numbers.entry(key).or_insert(sums.len());
        if number == sums.len() {
            sums.push((Vec3::ZERO, Vec3::ZERO, 0.0));
        }
        let normal = cloud.normals.get(index).copied().unwrap_or(Vec3::ZERO);
        let sum = &mut sums[number];
        sum.0 += *point - Point3::ORIGIN;
        sum.1 += normal.normalized().unwrap_or(Vec3::ZERO);
        sum.2 += 1.0;
    }
    let points = sums
        .iter()
        .map(|(sum, _, count)| Point3::ORIGIN + *sum / *count);
    let normals = sums.iter().map(|(_, normal, _)| *normal);
    PointCloud {
        points: points.collect(),
        normals: if cloud.normals.is_empty() {
            Vec::new()
        } else {
            normals.collect()
        },
    }
}

/// Typical distance between neighbours, in mm: the side of a square with the area that each point
/// stands for. It is measured at some points spread over the cloud.
pub fn spacing(points: &[Point3], tree: &PointTree) -> f64 {
    const MOST: usize = 2000;
    let step = points.len().div_ceil(MOST).max(1);
    let mut found = Vec::new();
    let sides = points.iter().step_by(step).map(|point| {
        tree.nearest(*point, NEIGHBOURS, f64::INFINITY, &mut found);
        area(&found).sqrt()
    });
    median(sides.collect())
}

pub fn median(mut values: Vec<f64>) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let middle = values.len() / 2;
    *values.select_nth_unstable_by(middle, f64::total_cmp).1
}

/// The area of a disc with these neighbours, divided among them. The farthest one is on its edge.
fn area(found: &[Near]) -> f64 {
    let Some((last, others)) = found.split_last() else {
        return 0.0;
    };
    PI * last.distance_squared / others.len().max(1) as f64
}

/// Which points belong to the surface: those whose neighbours are not much further away than
/// usual, and which are part of a group that is not tiny.
///
/// The usual distance is a median, not a mean as in the paper, because a few points that are very
/// far away would change the mean.
///
/// # References
///
/// - R. B. Rusu et al. (2008), *Towards 3D point cloud based object maps for household
///   environments*, [doi:10.1016/j.robot.2008.08.005](https://doi.org/10.1016/j.robot.2008.08.005)
/// - [Disjoint-set data structure](https://en.wikipedia.org/wiki/Disjoint-set_data_structure)
pub fn without_outliers(points: &[Point3], tree: &PointTree) -> Vec<bool> {
    /// How much farther than usual the neighbours may be.
    const FAR: f64 = 3.0;
    /// The smallest group, as a part of all points.
    const SMALLEST: f64 = 0.002;
    const FEW: usize = 6;
    let mut found = Vec::new();
    let mut distances = Vec::with_capacity(points.len());
    for point in points {
        tree.nearest(*point, FEW + 1, f64::INFINITY, &mut found);
        let sum: f64 = found.iter().map(|near| near.distance_squared.sqrt()).sum();
        distances.push(sum / FEW as f64);
    }
    let limit = FAR * median(distances.clone());
    let mut keep: Vec<bool> = distances
        .iter()
        .map(|distance| *distance <= limit)
        .collect();

    let mut groups = Groups::new(points.len());
    for (index, point) in points.iter().enumerate().filter(|(index, _)| keep[*index]) {
        tree.nearest(*point, FEW + 1, limit * 1.5, &mut found);
        for near in found.iter().filter(|near| keep[near.index as usize]) {
            groups.join(index, near.index as usize);
        }
    }
    let mut sizes = vec![0_usize; points.len()];
    let roots: Vec<usize> = (0..points.len()).map(|index| groups.find(index)).collect();
    roots.iter().for_each(|root| sizes[*root] += 1);
    let smallest = (SMALLEST * points.len() as f64).max(NEIGHBOURS as f64) as usize;
    for (keep, root) in keep.iter_mut().zip(&roots) {
        *keep &= sizes[*root] >= smallest;
    }
    keep
}

/// Points that belong together.
pub struct Groups(Vec<usize>);

impl Groups {
    pub fn new(count: usize) -> Self {
        Self((0..count).collect())
    }

    pub fn find(&mut self, mut member: usize) -> usize {
        while self.0[member] != member {
            self.0[member] = self.0[self.0[member]];
            member = self.0[member];
        }
        member
    }

    /// Returns whether they were apart. The one that comes first gives its name to the group.
    pub fn join(&mut self, a: usize, b: usize) -> bool {
        let (a, b) = (self.find(a), self.find(b));
        self.0[a.max(b)] = a.min(b);
        a != b
    }
}

/// The samples of some points, and the noise: the typical distance of a point from the plane
/// through its neighbours, in mm.
///
/// The direction is the one in which the neighbours vary least.
///
/// # References
///
/// - H. Hoppe et al. (1992), *Surface reconstruction from unorganized points*,
///   [doi:10.1145/133994.134011](https://doi.org/10.1145/133994.134011)
/// - [Principal component analysis](https://en.wikipedia.org/wiki/Principal_component_analysis)
pub fn samples(points: &[Point3], tree: &PointTree) -> (Vec<Sample>, f64) {
    let mut found = Vec::new();
    let mut residuals = Vec::with_capacity(points.len());
    let mut samples = Vec::with_capacity(points.len());
    for &point in points {
        tree.nearest(point, NEIGHBOURS, f64::INFINITY, &mut found);
        let near = || found.iter().map(|near| points[near.index as usize]);
        let middle = Point3::mean(near()).unwrap_or(point);
        let mut spread = [[0.0; 3]; 3];
        for other in near() {
            let d = other - middle;
            let d = [d.x, d.y, d.z];
            for (row, a) in spread.iter_mut().zip(d) {
                for (entry, b) in row.iter_mut().zip(d) {
                    *entry += a * b;
                }
            }
        }
        let [(least, [x, y, z]), ..] = eigen(spread);
        residuals.push((least.max(0.0) / found.len().max(1) as f64).sqrt());
        samples.push(Sample {
            point,
            normal: Vec3::new(x, y, z),
            area: area(&found),
        });
    }
    (samples, median(residuals))
}

//! Moving one scan onto another.

use slicerin_kernel::{Affine3, Near, Point3, PointTree, Rotation3, Vec3};

use crate::samples::{NEIGHBOURS, Sample, median};
use crate::symmetric::{eigen, solve};

/// How a scan was moved.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Alignment {
    /// The movement.
    pub movement: Affine3,
    /// The part of its points that lie on what the other scans measured, from 0 to 1.
    pub overlap: f64,
    /// Typical distance of these points from the surface of the other scans, in mm.
    pub error: f64,
}

impl Alignment {
    /// That of a scan that has not been aligned yet.
    pub(crate) const NONE: Self = Self {
        movement: Affine3::IDENTITY,
        overlap: 0.0,
        error: 0.0,
    };
}

/// A scan that takes part in an alignment.
#[derive(Debug, Clone, Default)]
pub struct View {
    samples: Vec<Sample>,
    /// Whether each sample is at the edge of what the scanner saw.
    is_edge: Vec<bool>,
}

impl View {
    /// `tree` has the points of the samples.
    pub fn new(samples: Vec<Sample>, tree: &PointTree) -> Self {
        /// How far the middle of the neighbours is from a sample, as a part of their distance. On a
        /// straight edge it is about 0.4, and on a corner more.
        const ASIDE: f64 = 0.25;
        let mut found: Vec<Near> = Vec::new();
        let is_edge = samples.iter().map(|sample| {
            tree.nearest(sample.point, NEIGHBOURS, f64::INFINITY, &mut found);
            let near = found.iter().map(|near| samples[near.index as usize].point);
            let reach = found
                .last()
                .map_or(0.0, |near| near.distance_squared.sqrt());
            Point3::mean(near).is_some_and(|middle| middle.distance(sample.point) > ASIDE * reach)
        });
        Self {
            is_edge: is_edge.collect(),
            samples,
        }
    }

    /// Adds another scan, moved.
    pub fn add(&mut self, other: &Self, movement: Affine3) {
        self.samples
            .extend(other.samples.iter().map(|sample| Sample {
                point: movement * sample.point,
                normal: movement * sample.normal,
                area: sample.area,
            }));
        self.is_edge.extend(&other.is_edge);
    }

    /// The scans except for one, each with its movement.
    pub fn without(views: &[Self], movements: &[Affine3], left_out: usize) -> Self {
        let mut all = Self::default();
        for (index, (view, movement)) in views.iter().zip(movements).enumerate() {
            if index != left_out {
                all.add(view, *movement);
            }
        }
        all
    }
}

/// The overlap of scans that certainly fit.
pub const GOOD: f64 = 0.6;

/// Where the next scan may be, if the object turns or moves by the same step between scans: the places
/// of the others, and one step before and after them. The last ones come first.
pub fn starts(places: &[Affine3]) -> Vec<Affine3> {
    let mut steps = places
        .windows(2)
        .filter_map(|pair| Some(pair[1] * pair[0].inverse()?));
    let last = steps.next_back();
    let around = last
        .into_iter()
        .flat_map(|step| [Some(step), step.inverse()]);
    let around: Vec<Affine3> = around.flatten().collect();
    let places = places.iter().rev();
    places
        .flat_map(|place| {
            let moved = around.iter().map(|step| *step * *place);
            std::iter::once(*place).chain(moved)
        })
        .collect()
}

/// What a scan is moved onto.
pub struct Target<'a> {
    view: &'a View,
    tree: PointTree,
    spacing: f64,
}

/// Points of the moving scan that are compared. More would hardly change the result.
const MOST: usize = 6000;
/// Most steps to find a place, and to improve it. It usually ends earlier.
const STEPS: usize = 80;
const FEW_STEPS: usize = 20;

impl<'a> Target<'a> {
    pub fn new(view: &'a View, spacing: f64) -> Self {
        let points: Vec<Point3> = view.samples.iter().map(|sample| sample.point).collect();
        let tree = PointTree::new(&points);
        Self {
            view,
            tree,
            spacing,
        }
    }

    /// The movement that brings a scan onto the target. If it does not fit where it is, it is also
    /// tried from the places in `starts`, and with its middle and main directions on those of the
    /// target, in the four ways that do not mirror it.
    pub fn align(&self, scan: &View, starts: &[Affine3]) -> Alignment {
        /// Points that are enough to compare places.
        const FEW: usize = 1000;
        let few = some(&scan.samples, FEW);
        let search = |start| self.refine(&few, start, f64::INFINITY, STEPS);
        let mut best = search(Affine3::IDENTITY);
        if best.overlap < GOOD {
            let poses = Pose::new(&few).zip(Pose::new(&self.view.samples));
            let turned = poses.into_iter().flat_map(|(from, to)| from.onto(&to));
            for start in starts.iter().copied().chain(turned) {
                let found = search(start);
                // Without a clear reason, the scan stays near its place.
                if found.overlap > best.overlap + 0.05 {
                    best = found;
                }
            }
        }
        self.refine(
            &some(&scan.samples, MOST),
            best.movement,
            f64::INFINITY,
            STEPS,
        )
    }

    /// Improves a movement that is almost right.
    pub fn improve(&self, scan: &View, start: Affine3) -> Alignment {
        self.refine(
            &some(&scan.samples, MOST),
            start,
            4.0 * self.spacing,
            FEW_STEPS,
        )
    }

    /// Improves a movement step by step: each point is paired with the nearest one of the target,
    /// and the scan is moved so that the points come close to the planes of their partners. The
    /// distance from a plane lets flat parts slide, so it converges faster than the distance between
    /// points. Pairs that are much farther apart than usual, or whose surfaces look to other
    /// directions, do not count, because scans only overlap in part. For the same reason, a point does
    /// not count if its partner is at the edge of a scan: it lies beyond the edge, and would pull the
    /// scan back.
    ///
    /// # References
    ///
    /// - P. J. Besl, N. D. McKay (1992), *A method for registration of 3-D shapes*,
    ///   [doi:10.1109/34.121791](https://doi.org/10.1109/34.121791)
    /// - Y. Chen, G. Medioni (1992), *Object modelling by registration of multiple range images*,
    ///   [doi:10.1016/0262-8856(92)90066-C](https://doi.org/10.1016/0262-8856(92)90066-C)
    /// - S. Rusinkiewicz, M. Levoy (2001), *Efficient variants of the ICP algorithm*,
    ///   [doi:10.1109/IM.2001.924423](https://doi.org/10.1109/IM.2001.924423)
    /// - G. Turk, M. Levoy (1994), *Zippered polygon meshes from range images*,
    ///   [doi:10.1145/192161.192241](https://doi.org/10.1145/192161.192241)
    fn refine(&self, scan: &[Sample], start: Affine3, mut reach: f64, steps: usize) -> Alignment {
        /// Smallest cosine between the directions of a pair.
        const ALIKE: f64 = 0.7;
        let mut movement = start;
        let mut found: Vec<Near> = Vec::new();
        for _ in 0..steps {
            let mut pairs = Vec::with_capacity(scan.len());
            for sample in scan {
                let point = movement * sample.point;
                self.tree.nearest(point, 1, reach, &mut found);
                let Some(near) = found.first() else { continue };
                let other = &self.view.samples[near.index as usize];
                if self.view.is_edge[near.index as usize] {
                    continue;
                }
                if (movement * sample.normal).dot(other.normal).abs() >= ALIKE {
                    pairs.push((point, other, near.distance_squared.sqrt()));
                }
            }
            let usual = median(pairs.iter().map(|pair| pair.2).collect());
            reach = reach.min((3.0 * usual).max(2.0 * self.spacing));
            pairs.retain(|pair| pair.2 <= reach);
            let Some((step, size)) = step(&pairs) else {
                break;
            };
            movement = step * movement;
            if size < 1e-4 * self.spacing {
                break;
            }
        }
        self.judge(scan, movement)
    }

    fn judge(&self, scan: &[Sample], movement: Affine3) -> Alignment {
        let mut errors = Vec::new();
        for sample in scan {
            let point = movement * sample.point;
            let Some(near) = self.tree.first(point) else {
                continue;
            };
            let other = &self.view.samples[near.index as usize];
            let height = (point - other.point).dot(other.normal).abs();
            let is_alike = (movement * sample.normal).dot(other.normal).abs() >= 0.7;
            let is_beside = near.distance_squared <= 4.0 * self.spacing * self.spacing;
            if is_beside && is_alike && height <= self.spacing / 2.0 {
                errors.push(height);
            }
        }
        Alignment {
            movement,
            overlap: errors.len() as f64 / scan.len().max(1) as f64,
            error: median(errors),
        }
    }
}

/// Some of the samples, spread over all of them.
fn some(samples: &[Sample], most: usize) -> Vec<Sample> {
    let step = samples.len().div_ceil(most).max(1);
    samples.iter().step_by(step).copied().collect()
}

/// The small movement that brings points closest to the planes of their partners, and how far it
/// moves the farthest of them.
///
/// For a small rotation, the distances depend linearly on the six unknowns, so this is a
/// [least squares](https://en.wikipedia.org/wiki/Linear_least_squares) problem. A little is added to
/// the diagonal, so that a scan does not slide along a surface that does not hold it.
fn step(pairs: &[(Point3, &Sample, f64)]) -> Option<(Affine3, f64)> {
    let middle = Point3::mean(pairs.iter().map(|pair| pair.0))?;
    let size = pairs.iter().map(|pair| pair.0.distance(middle));
    let size = size.fold(0.0, f64::max);
    if pairs.len() < 6 || size == 0.0 {
        return None;
    }
    let mut matrix = [[0.0; 6]; 6];
    let mut right = [0.0; 6];
    for (point, other, _) in pairs {
        // The rotation is measured by how far it moves the farthest point.
        let turn = ((*point - middle) / size).cross(other.normal);
        let row = [
            turn.x,
            turn.y,
            turn.z,
            other.normal.x,
            other.normal.y,
            other.normal.z,
        ];
        let distance = (other.point - *point).dot(other.normal);
        for i in 0..6 {
            right[i] += row[i] * distance;
            for j in 0..6 {
                matrix[i][j] += row[i] * row[j];
            }
        }
    }
    for (i, row) in matrix.iter_mut().enumerate() {
        row[i] += 1e-6 * pairs.len() as f64;
    }
    let [a, b, c, x, y, z] = solve(matrix, right)?;
    let turn = Vec3::new(a, b, c) / size;
    let shift = Vec3::new(x, y, z);
    let rotation = Rotation3::from_axis_angle(turn, turn.norm());
    let rotation = rotation.map_or(Affine3::IDENTITY, |r| Affine3::rotation_about(middle, r));
    let movement = Affine3::translation(shift) * rotation;
    Some((movement, turn.norm() * size + shift.norm()))
}

/// The middle and the main directions of a scan.
struct Pose {
    middle: Point3,
    axes: [Vec3; 3],
}

impl Pose {
    fn new(samples: &[Sample]) -> Option<Self> {
        let middle = Point3::mean(samples.iter().map(|sample| sample.point))?;
        let mut spread = [[0.0; 3]; 3];
        for sample in samples {
            let d = sample.point - middle;
            let d = [d.x, d.y, d.z];
            for i in 0..3 {
                for j in 0..3 {
                    spread[i][j] += d[i] * d[j];
                }
            }
        }
        let [x, y, _] = eigen(spread).map(|(_, [x, y, z])| Vec3::new(x, y, z));
        Some(Self {
            middle,
            axes: [x, y, x.cross(y)],
        })
    }

    /// The movements that bring this pose onto another one.
    fn onto(&self, other: &Self) -> [Affine3; 4] {
        [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)].map(|(a, b)| {
            let [x, y, z] = other.axes;
            let axes = [x * a, y * b, z * (a * b)];
            // From the coordinates along the own axes to the world.
            let turned = |v: Vec3| {
                let along = self.axes.map(|axis| axis.dot(v));
                axes[0] * along[0] + axes[1] * along[1] + axes[2] * along[2]
            };
            let rotation = Affine3 {
                x_axis: turned(Vec3::X),
                y_axis: turned(Vec3::Y),
                z_axis: turned(Vec3::Z),
                translation: Vec3::ZERO,
            };
            let from = Affine3::translation(Point3::ORIGIN - self.middle);
            let to = Affine3::translation(other.middle - Point3::ORIGIN);
            to * rotation * from
        })
    }
}

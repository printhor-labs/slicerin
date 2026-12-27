//! Reconstruction: point clouds in, an ordinary [`Solid`] out.
//!
//! 1. `samples`: the points are thinned, those that belong to nothing are left out, and each one
//!    gets a direction and an area.
//! 2. `align`: the scans after the first one are moved onto the others.
//! 3. `orient`: the directions are turned outwards.
//! 4. `field`: a function is calculated that is positive inside.
//! 5. `surface`: its middle value is the surface, which is always closed.
//!
//! What no point measured is closed with the smoothest surface. This is a guess, so each result
//! says which areas it concerns.

mod align;
mod field;
mod orient;
mod photos;
mod samples;
mod surface;
mod symmetric;

use std::collections::{BTreeMap, HashMap};

use slicerin_kernel::{
    Affine3, Bounds3, Near, Point3, PointCloud, PointTree, Solid, SolidError, Tolerance, Vec3,
};
use thiserror::Error;

pub use crate::align::Alignment;
use crate::align::{Target, View};
use crate::field::Field;
pub use crate::photos::object::{
    PhotoError, PhotoOptions, PhotoReport, PhotoUse, reconstruct_photos,
};
pub use crate::photos::photo::Photo;
pub use crate::photos::sheet::pdf as photo_sheet;
pub use crate::photos::sight::{COMPARABLE, Sight, Stand, stands};
use crate::samples::{Groups, Sample};
use crate::surface::Surface;

/// Most cells along the longest side, by default and at all. The memory grows with the square.
const USUAL_CELLS: f64 = 200.0;
const MOST_CELLS: f64 = 500.0;
/// Fewer points do not describe a surface.
const FEWEST: usize = 50;
/// The smallest overlap of two scans.
const OVERLAP: f64 = 0.25;

/// How a surface is reconstructed.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Options {
    /// Size of the smallest details, in mm. By default it follows from the distance between the
    /// points and their noise.
    pub detail: Option<f64>,
    /// Only the points in this box are used, after the scans were aligned.
    pub within: Option<Bounds3>,
    /// The scans are already in the right place with respect to each other.
    pub is_aligned: bool,
    /// Closed spaces inside of the object are filled, because nothing could be measured there.
    pub without_cavities: bool,
}

/// The surface of an object that was measured.
#[derive(Debug, Clone, PartialEq)]
pub struct Reconstruction {
    /// The object. Its surface is closed.
    pub solid: Solid,
    /// What is known about it.
    pub report: Report,
}

/// How well a surface is known.
#[derive(Debug, Clone, PartialEq)]
pub struct Report {
    /// Points in the files.
    pub points: usize,
    /// Points that belong to nothing, or that are outside of the box, as a part of all, from 0
    /// to 1.
    pub left_out: f64,
    /// Typical distance between neighbouring points, in mm.
    pub spacing: f64,
    /// Typical distance of a point from the surface through its neighbours, in mm.
    pub noise: f64,
    /// Size of the smallest details that were reconstructed, in mm.
    pub detail: f64,
    /// Bound of the distance from the points to the surface: half of them are closer, in mm.
    pub usual_distance: f64,
    /// Bound of the distance from the points to the surface: 99 of 100 are closer, in mm.
    pub largest_distance: f64,
    /// How the scans after the first one were moved.
    pub alignments: Vec<Alignment>,
    /// The part of the surface where nothing was measured, from 0 to 1.
    pub guessed: f64,
    /// The places where nothing was measured, the largest first.
    pub gaps: Vec<Gap>,
}

/// A place where nothing was measured, so that the surface is a guess.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gap {
    /// Its area, in mm².
    pub area: f64,
    /// The box around it.
    pub bounds: Bounds3,
}

/// The caller does not need the result any more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stopped;

/// Why a surface cannot be reconstructed.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum ReconstructError {
    /// There are too few points.
    #[error("only {found} points are left, but a surface needs at least {FEWEST}")]
    TooFew {
        /// How many there are.
        found: usize,
    },
    /// All points are in one place or have coordinates that are too large.
    #[error("the points are all in one place or too far apart")]
    NoSize,
    /// The details would need too much memory.
    #[error(
        "details of {detail} mm are too small for an object of {size:.1} mm: use at least \
         {least:.3} mm, or a smaller box"
    )]
    TooFine {
        /// The size of the details.
        detail: f64,
        /// The longest side of the object, in mm.
        size: f64,
        /// The smallest size that is possible.
        least: f64,
    },
    /// A scan does not fit to the others.
    #[error(
        "scan {scan} does not fit to the ones before it: only {percent:.0} % of its points lie on \
         them. Scans must overlap; put it roughly in its place first"
    )]
    NotAligned {
        /// Its number, starting with one.
        scan: usize,
        /// The part of its points that fit, in percent.
        percent: f64,
    },
    /// The surface is not a solid.
    #[error(transparent)]
    Solid(#[from] SolidError),
    /// It was cancelled.
    #[error("the reconstruction was cancelled")]
    Cancelled,
}

impl From<Stopped> for ReconstructError {
    fn from(_: Stopped) -> Self {
        Self::Cancelled
    }
}

/// Reconstructs the surface of an object from one or several scans, in mm.
///
/// `report` receives the part that is done, from 0 to 1, and returns [`Stopped`] to cancel. The
/// result only depends on the scans and the options.
///
/// Screened Poisson reconstruction was chosen because it closes gaps smoothly and averages noise;
/// [a decision record](https://github.com/printhor-labs/slicerin/blob/main/docs/decisions/0013-point-clouds.md)
/// compares it with newer methods.
///
/// # References
///
/// - M. Kazhdan, H. Hoppe (2013), *Screened Poisson surface reconstruction*,
///   [doi:10.1145/2487228.2487237](https://doi.org/10.1145/2487228.2487237)
pub fn reconstruct(
    scans: &[PointCloud],
    options: &Options,
    tolerance: &Tolerance,
    report: &mut dyn FnMut(f64) -> Result<(), Stopped>,
) -> Result<Reconstruction, ReconstructError> {
    tolerance.validate().map_err(SolidError::from)?;
    let count: usize = scans.iter().map(|scan| scan.points.len()).sum();
    let (cloud, alignments) = joined(scans, options, &mut |part| report(0.2 * part))?;
    report(0.2)?;
    let inside = match options.within {
        Some(within) => filtered(&cloud, |index| within.contains(cloud.points[index])),
        None => cloud,
    };
    let cleaned = clean(&inside)?;
    let mut spacing = cleaned.spacing;
    let bounds = cleaned.cloud.bounds().ok_or(ReconstructError::NoSize)?;
    let size = bounds.size().max_norm();
    let least = size / MOST_CELLS;
    let (_, noise) = samples::samples(&cleaned.cloud.points, &cleaned.tree);
    let step = match options.detail {
        Some(detail) if !(detail >= least && detail <= size / 4.0) => {
            return Err(ReconstructError::TooFine {
                detail,
                size,
                least,
            });
        }
        Some(detail) => detail,
        None => spacing.max(3.0 * noise).max(size / USUAL_CELLS),
    };
    report(0.3)?;

    // Several points in each cell say no more than their mean.
    let cloud = samples::thinned(&cleaned.cloud, step * 0.75);
    let tree = PointTree::new(&cloud.points);
    spacing = spacing.max(samples::spacing(&cloud.points, &tree));
    let (mut samples, _) = samples::samples(&cloud.points, &tree);
    let is_known = |normal: &Vec3| normal.normalized().is_some();
    if !cloud.normals.is_empty() && cloud.normals.iter().all(is_known) {
        for (sample, normal) in samples.iter_mut().zip(&cloud.normals) {
            // The own direction has less noise, but the scanner knows the outside.
            if sample.normal.dot(*normal) < 0.0 {
                sample.normal = -sample.normal;
            }
        }
    } else {
        orient(&mut samples, &cloud, step);
        correct(&mut samples, bounds, step)?;
    }
    report(0.4)?;

    let field = Field::new(&samples, bounds, step, &mut |part| report(0.4 + 0.4 * part))?;
    let surface = surface::surface(&field);
    drop(field);
    report(0.85)?;
    let (surface, distances) = measured(surface, &samples, options.without_cavities);
    let (guessed, gaps) = gaps(&surface, &tree, 3.0 * spacing.max(step));
    let corners = surface.triangles.iter();
    let corners = corners.map(|corners| corners.map(|corner| surface.points[corner as usize]));
    let triangles: Vec<[Point3; 3]> = corners.collect();
    drop(surface);
    let solid = Solid::from_triangles(&triangles, tolerance)?.solid;
    report(0.9)?;
    let solid = solid.simplified(step / SIMPLER, tolerance)?;
    Ok(Reconstruction {
        solid,
        report: Report {
            points: count,
            left_out: 1.0 - cleaned.kept as f64 / count.max(1) as f64,
            spacing: cleaned.spacing,
            noise,
            detail: step,
            usual_distance: distances[0] + step / SIMPLER,
            largest_distance: distances[1] + step / SIMPLER,
            alignments,
            guessed,
            gaps,
        },
    })
}

/// The surface moves by at most this part of a detail when it is simplified.
const SIMPLER: f64 = 10.0;

/// All scans in one.
///
/// Each one is moved onto those that are already in their place, first with few points and then
/// with more. One that hardly overlaps them waits for the others. Small errors would add up around
/// the object, so afterwards each one is moved a little onto all others, a few times.
///
/// # References
///
/// - K. Pulli (1999), *Multiview registration for large data sets*,
///   [doi:10.1109/IM.1999.805346](https://doi.org/10.1109/IM.1999.805346)
fn joined(
    scans: &[PointCloud],
    options: &Options,
    report: &mut dyn FnMut(f64) -> Result<(), Stopped>,
) -> Result<(PointCloud, Vec<Alignment>), ReconstructError> {
    /// Cells along the longest side, to find the place and to improve it.
    const CELLS: [f64; 2] = [100.0, 300.0];
    const ROUNDS: usize = 3;
    let mut movements = vec![Affine3::IDENTITY; scans.len()];
    let mut alignments = Vec::new();
    if scans.len() > 1 && !options.is_aligned {
        let count = scans.len() as f64;
        let mut cleaned = Vec::with_capacity(scans.len());
        for (index, scan) in scans.iter().enumerate() {
            cleaned.push(clean(scan)?);
            report(0.3 * index as f64 / count)?;
        }
        let sizes = cleaned.iter().filter_map(|scan| scan.cloud.bounds());
        let size = sizes.map(|bounds| bounds.size().max_norm());
        let size = size.fold(0.0, f64::max);
        let spacing = cleaned.iter().map(|scan| scan.spacing).fold(0.0, f64::max);
        let [(coarse, coarse_spacing), (fine, fine_spacing)] =
            CELLS.map(|cells| views(&cleaned, (size / cells).max(spacing)));
        drop(cleaned);
        report(0.4)?;
        alignments = vec![Alignment::NONE; scans.len() - 1];

        let [mut coarse_target, mut fine_target] = [coarse[0].clone(), fine[0].clone()];
        let mut places = vec![Affine3::IDENTITY];
        let mut waiting: Vec<usize> = (1..scans.len()).collect();
        while !waiting.is_empty() {
            let starts = align::starts(&places);
            let target = Target::new(&coarse_target, coarse_spacing);
            // The first one that certainly fits, or else the best one.
            let mut best = (0, Alignment::NONE);
            for (number, index) in waiting.iter().enumerate() {
                let found = target.align(&coarse[*index], &starts);
                if number == 0 || found.overlap > best.1.overlap {
                    best = (number, found);
                }
                if found.overlap >= align::GOOD {
                    break;
                }
                report(0.4 + 0.3 * places.len() as f64 / count)?;
            }
            let (number, rough) = best;
            let index = waiting.remove(number);
            if rough.overlap < OVERLAP {
                return Err(ReconstructError::NotAligned {
                    scan: index + 1,
                    percent: 100.0 * rough.overlap,
                });
            }
            let target = Target::new(&fine_target, fine_spacing);
            alignments[index - 1] = target.improve(&fine[index], rough.movement);
            movements[index] = alignments[index - 1].movement;
            coarse_target.add(&coarse[index], movements[index]);
            fine_target.add(&fine[index], movements[index]);
            places.push(movements[index]);
        }
        // With two there is nothing to share.
        let rounds = if scans.len() > 2 { ROUNDS } else { 0 };
        for round in 0..rounds {
            for index in 1..scans.len() {
                let others = View::without(&fine, &movements, index);
                let target = Target::new(&others, fine_spacing);
                let better = target.improve(&fine[index], movements[index]);
                movements[index] = better.movement;
                alignments[index - 1] = better;
                let done = round as f64 + index as f64 / count;
                report(0.7 + 0.3 * done / ROUNDS as f64)?;
            }
        }
    }
    let mut all = PointCloud::default();
    let has_normals = scans
        .iter()
        .all(|scan| scan.normals.len() == scan.points.len());
    for (scan, movement) in scans.iter().zip(movements) {
        let moved = scan.transformed(movement);
        all.points.extend(moved.points);
        if has_normals {
            all.normals.extend(moved.normals);
        }
    }
    Ok((all, alignments))
}

/// The scans with at most one point in each cell, and the usual distance between these.
fn views(scans: &[Cleaned], cell: f64) -> (Vec<View>, f64) {
    let mut spacing: f64 = 0.0;
    let views = scans.iter().map(|scan| {
        let cloud = samples::thinned(&scan.cloud, cell);
        let tree = PointTree::new(&cloud.points);
        spacing = spacing.max(samples::spacing(&cloud.points, &tree));
        View::new(samples::samples(&cloud.points, &tree).0, &tree)
    });
    (views.collect(), spacing)
}

struct Cleaned {
    cloud: PointCloud,
    tree: PointTree,
    spacing: f64,
    /// How many points of the scan are represented.
    kept: usize,
}

/// The box where almost all points are, with as much space again on each side. A single point that
/// is very far away does not change it.
fn usual_box(cloud: &PointCloud) -> Bounds3 {
    const TAIL: f64 = 0.01;
    let ends = |values: Vec<f64>| {
        let mut values = values;
        let tail = (TAIL * values.len() as f64) as usize;
        let last = values.len() - 1 - tail;
        let low = *values.select_nth_unstable_by(tail, f64::total_cmp).1;
        let high = *values.select_nth_unstable_by(last, f64::total_cmp).1;
        [low, high]
    };
    let points = &cloud.points;
    let [x, y, z] = [
        ends(points.iter().map(|point| point.x).collect()),
        ends(points.iter().map(|point| point.y).collect()),
        ends(points.iter().map(|point| point.z).collect()),
    ];
    let [low, high] = [0, 1].map(|end| Point3::new(x[end], y[end], z[end]));
    let bounds = Bounds3::from_point(low).union(Bounds3::from_point(high));
    bounds.expanded(bounds.size().max_norm()).unwrap_or(bounds)
}

/// Leaves out what belongs to nothing, and thins what is much denser than can be used.
fn clean(cloud: &PointCloud) -> Result<Cleaned, ReconstructError> {
    /// Largest coordinate, in mm. Much larger ones have no meaning, and would overflow.
    const FARTHEST: f64 = 1e7;
    if cloud.points.len() < FEWEST {
        let found = cloud.points.len();
        return Err(ReconstructError::TooFew { found });
    }
    let bounds = cloud.bounds().ok_or(ReconstructError::NoSize)?;
    let size = bounds.size().max_norm();
    if size.is_nan() || size <= 0.0 {
        return Err(ReconstructError::NoSize);
    }
    let near = usual_box(cloud);
    let cloud = &filtered(cloud, |index| near.contains(cloud.points[index]));
    let count = cloud.points.len();
    let bounds = cloud.bounds().ok_or(ReconstructError::NoSize)?;
    let size = bounds.size().max_norm();
    let farthest = (bounds.min() - Point3::ORIGIN)
        .max_norm()
        .max((bounds.max() - Point3::ORIGIN).max_norm());
    if size <= 0.0 || farthest > FARTHEST {
        return Err(ReconstructError::NoSize);
    }
    // Points far away make the cells large, so this is repeated without them.
    let mut thin = samples::thinned(cloud, size / (2.0 * MOST_CELLS));
    let mut share = 1.0;
    for _ in 0..2 {
        let tree = PointTree::new(&thin.points);
        let keep = samples::without_outliers(&thin.points, &tree);
        let kept = filtered(&thin, |index| keep[index]);
        let part = kept.points.len() as f64 / thin.points.len() as f64;
        let Some(new) = kept.bounds() else {
            return Err(ReconstructError::TooFew { found: 0 });
        };
        if new.size().max_norm() > 0.5 * size {
            thin = kept;
            share *= part;
            break;
        }
        let near = new.expanded(size / MOST_CELLS).unwrap_or(new);
        let near = filtered(cloud, |index| near.contains(cloud.points[index]));
        share = near.points.len() as f64 / count as f64;
        let cell = new.size().max_norm() / (2.0 * MOST_CELLS);
        if cell <= 0.0 {
            return Err(ReconstructError::NoSize);
        }
        thin = samples::thinned(&near, cell);
    }
    let found = thin.points.len();
    if found < FEWEST {
        return Err(ReconstructError::TooFew { found });
    }
    let tree = PointTree::new(&thin.points);
    let spacing = samples::spacing(&thin.points, &tree);
    if spacing <= 0.0 {
        return Err(ReconstructError::NoSize);
    }
    Ok(Cleaned {
        cloud: thin,
        tree,
        spacing,
        kept: (share * count as f64).round() as usize,
    })
}

fn filtered(cloud: &PointCloud, keep: impl Fn(usize) -> bool) -> PointCloud {
    let chosen = || (0..cloud.points.len()).filter(|index| keep(*index));
    PointCloud {
        points: chosen().map(|index| cloud.points[index]).collect(),
        normals: chosen()
            .filter_map(|index| cloud.normals.get(index).copied())
            .collect(),
    }
}

/// Turns the directions outwards. The neighbours are compared in a cloud with fewer points, whose
/// directions have less noise, and each sample then follows the nearest of them. Walls that become
/// one there are too thin for the details anyway.
fn orient(samples: &mut [Sample], cloud: &PointCloud, step: f64) {
    let coarse = samples::thinned(cloud, 2.0 * step);
    let tree = PointTree::new(&coarse.points);
    let (mut coarse, _) = samples::samples(&coarse.points, &tree);
    orient::orient(&mut coarse, &tree);
    for sample in samples {
        let near = tree.first(sample.point);
        let guide = near.map(|near| coarse[near.index as usize]);
        if guide.is_some_and(|guide| orient::agreement(&guide, sample) < 0.0) {
            sample.normal = -sample.normal;
        }
    }
}

/// Corrects directions that neighbours could not decide: the function is calculated on a coarse
/// grid, and samples that contradict it are turned, until nothing changes.
///
/// # References
///
/// - F. Hou et al. (2022), *Iterative Poisson surface reconstruction (iPSR) for unoriented points*,
///   [doi:10.1145/3528223.3530096](https://doi.org/10.1145/3528223.3530096)
fn correct(samples: &mut [Sample], bounds: Bounds3, step: f64) -> Result<(), Stopped> {
    const MOST_TIMES: usize = 8;
    /// Cells along the longest side.
    const CELLS: f64 = 64.0;
    let step = step.max(bounds.size().max_norm() / CELLS);
    for _ in 0..MOST_TIMES {
        let field = Field::new(samples, bounds, step, &mut |_| Ok(()))?;
        let mut memory = HashMap::new();
        let mut turned = 0;
        for sample in samples.iter_mut() {
            memory.clear();
            let (_, gradient) = field.at(sample.point, &mut memory);
            if gradient.dot(sample.normal) > 0.0 {
                sample.normal = -sample.normal;
                turned += 1;
            }
        }
        if turned * 1000 <= samples.len() {
            break;
        }
    }
    Ok(())
}

/// Keeps the parts of the surface that some sample is on, and measures how far the samples are
/// from it: the distance that half of them do not exceed, and that of 99 of 100.
///
/// The distance to the triangles around the nearest corner is never less than the true one.
fn measured(
    mut surface: Surface,
    samples: &[Sample],
    without_cavities: bool,
) -> (Surface, [f64; 2]) {
    let tree = PointTree::new(&surface.points);
    let mut around: Vec<Vec<u32>> = vec![Vec::new(); surface.points.len()];
    let mut parts = Groups::new(surface.points.len());
    for (number, corners) in (0..).zip(&surface.triangles) {
        for corner in corners {
            around[*corner as usize].push(number);
            parts.join(corners[0] as usize, *corner as usize);
        }
    }
    let mut votes: HashMap<usize, usize> = HashMap::new();
    let mut distances = Vec::with_capacity(samples.len());
    for sample in samples {
        let Some(near) = tree.first(sample.point) else {
            continue;
        };
        let corner = near.index as usize;
        *votes.entry(parts.find(corner)).or_default() += 1;
        let triangles = around[corner].iter();
        let nearest = triangles.map(|number| {
            let corners = surface.triangles[*number as usize];
            let corners = corners.map(|corner| surface.points[corner as usize]);
            distance(sample.point, corners)
        });
        distances.push(nearest.fold(f64::INFINITY, f64::min));
    }
    // A part with very few of the points is an error of them, such as a bubble in a corner.
    const SMALLEST: usize = 200;
    let largest = votes.values().max().copied().unwrap_or(0);
    let least = samples::NEIGHBOURS.max(largest / SMALLEST);
    // The surface of a cavity looks inwards, so its volume is negative.
    let mut volumes: HashMap<usize, f64> = HashMap::new();
    if without_cavities {
        for corners in &surface.triangles {
            let [a, b, c] = corners.map(|corner| surface.points[corner as usize] - Point3::ORIGIN);
            let part = parts.find(corners[0] as usize);
            *volumes.entry(part).or_default() += a.dot(b.cross(c));
        }
    }
    surface.triangles.retain(|corners| {
        let part = parts.find(corners[0] as usize);
        votes.get(&part).is_some_and(|votes| *votes >= least)
            && volumes.get(&part).is_none_or(|volume| *volume > 0.0)
    });
    distances.sort_unstable_by(f64::total_cmp);
    let at = |part: f64| {
        let index = (part * distances.len() as f64) as usize;
        distances.get(index).or(distances.last()).copied()
    };
    let [usual, largest] = [0.5, 0.99].map(|part| at(part).unwrap_or(0.0));
    (surface, [usual, largest])
}

/// The distance from a point to a triangle.
///
/// # References
///
/// - [Barycentric coordinate system](https://en.wikipedia.org/wiki/Barycentric_coordinate_system)
fn distance(point: Point3, [a, b, c]: [Point3; 3]) -> f64 {
    let normal = (b - a).cross(c - a);
    let sides = [(a, b), (b, c), (c, a)];
    let is_above = sides
        .iter()
        .all(|(from, to)| (*to - *from).cross(point - *from).dot(normal) >= 0.0);
    if is_above && normal != Vec3::ZERO {
        return ((point - a).dot(normal) / normal.norm()).abs();
    }
    let distances = sides.map(|(from, to)| {
        let way = to - from;
        let length = way.norm_squared();
        let part = if length > 0.0 {
            ((point - from).dot(way) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        point.distance(from + way * part)
    });
    distances[0].min(distances[1]).min(distances[2])
}

/// Where the surface has no sample within `reach`: the part of the whole area, and the largest
/// connected areas.
fn gaps(surface: &Surface, tree: &PointTree, reach: f64) -> (f64, Vec<Gap>) {
    const MOST: usize = 20;
    let mut found: Vec<Near> = Vec::new();
    let mut parts = Groups::new(surface.points.len());
    let (mut total, mut empty) = (0.0, Vec::new());
    for corners in &surface.triangles {
        let [a, b, c] = corners.map(|corner| surface.points[corner as usize]);
        let area = (b - a).cross(c - a).norm() / 2.0;
        total += area;
        let middle = a + ((b - a) + (c - a)) / 3.0;
        tree.nearest(middle, 1, reach, &mut found);
        if found.is_empty() {
            for corner in corners {
                parts.join(corners[0] as usize, *corner as usize);
            }
            empty.push((corners[0] as usize, area, [a, b, c]));
        }
    }
    let mut gaps: BTreeMap<usize, Gap> = BTreeMap::new();
    let mut guessed = 0.0;
    for (corner, area, points) in empty {
        guessed += area;
        let Some(bounds) = Bounds3::from_points(points) else {
            continue;
        };
        let gap = gaps
            .entry(parts.find(corner))
            .or_insert(Gap { area: 0.0, bounds });
        gap.area += area;
        gap.bounds = gap.bounds.union(bounds);
    }
    let mut gaps: Vec<Gap> = gaps.into_values().collect();
    gaps.retain(|gap| gap.area > reach * reach);
    gaps.sort_by(|a, b| b.area.total_cmp(&a.area));
    gaps.truncate(MOST);
    let part = if total > 0.0 { guessed / total } else { 0.0 };
    (part, gaps)
}

#[cfg(test)]
mod tests;

/// The examples of the README are tests too.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

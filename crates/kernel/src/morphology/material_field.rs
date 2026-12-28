//! What is left of a block of material that tools cut from any direction.

use std::sync::Arc;

use crate::primitives::{Bounds3, Point2, Point3, Vec2, Vec3};

use super::height_field::Extremes;
use super::{SeenFrom, ToolBody, ToolMotion, ToolPose};

/// Samples along each side of a block.
const SIDE: usize = 8;

/// Samples in a block.
const COUNT: usize = SIDE * SIDE * SIDE;

/// Half of the diagonal of a cube, compared with its side: `√3 / 2`.
const HALF_DIAGONAL: f64 = 0.866_025_403_784_438_6;

/// How far from the surface the distances are kept, in steps. More than the way from a sample to its
/// neighbours, which is what looking for the surface needs.
const BAND: f64 = 3.0;

/// Largest number of samples along one side, and of blocks. More would need too much memory in a browser.
const MOST: usize = 4096;
const MOST_BLOCKS: usize = 4_000_000;

/// Blocks along each side of a cube for the surface.
const CUBE: usize = 3;

/// A cube of samples.
#[derive(Debug, Clone, PartialEq)]
enum Block {
    /// There is no material in it, nor close to it.
    Empty,
    /// It is all material, and the surface is not close.
    Full,
    /// The surface is in it or close to it: the distance at each sample.
    /// Copies of the field share it until one of them changes.
    Mixed(Arc<[f32; COUNT]>),
}

impl Block {
    /// Whether two blocks are the same without looking at their samples, so it may miss that they are equal.
    fn is_shared_with(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Mixed(own), Self::Mixed(other)) => Arc::ptr_eq(own, other),
            (Self::Empty, Self::Empty) | (Self::Full, Self::Full) => true,
            _ => false,
        }
    }
}

/// Material as a signed distance field: at each sample of a grid, how far the surface is, negative inside.
///
/// Only cubes near the surface have samples, so the memory grows with the surface and not with the volume.
/// A value never says that the surface is farther away than it is, and its sign is right at the sample.
/// Where the surface is between the samples is known up to half of the diagonal of a cell, or better if it is
/// smooth there.
///
/// A copy is cheap, because it shares the samples with the original until one of both changes.
///
/// # References
///
/// - S. F. Frisken, R. N. Perry, A. P. Rockwood and T. R. Jones (2000), *Adaptively sampled distance fields*,
///   [doi:10.1145/344779.344899](https://doi.org/10.1145/344779.344899)
/// - K. Museth (2013), *VDB: High-resolution sparse volumes with dynamic topology*,
///   [doi:10.1145/2487228.2487235](https://doi.org/10.1145/2487228.2487235)
#[derive(Debug, Clone, PartialEq)]
pub struct MaterialField {
    /// The place of the first sample.
    origin: Point3,
    step: f64,
    /// Blocks along X, Y and Z.
    size: [usize; 3],
    /// Along X first, then Y, then Z.
    blocks: Vec<Block>,
}

fn sides(vector: Vec3) -> [f64; 3] {
    [vector.x, vector.y, vector.z]
}

impl MaterialField {
    /// The material inside of a box, given by a function that returns a signed distance in mm, negative in the
    /// material. The function must never change by more than the way between two places. `None` if the step
    /// is not possible, or so small that there would be too many samples.
    pub fn new(bounds: Bounds3, step: f64, distance: impl Fn(Point3) -> f64) -> Option<Self> {
        if !(step.is_finite() && step > 0.0) {
            return None;
        }
        // One sample more on each side, so that the surface is always between two of them.
        let along = |length: f64| {
            let samples = (length / step).ceil() + 3.0;
            (samples <= MOST as f64).then(|| (samples as usize).div_ceil(SIDE))
        };
        let [x, y, z] = sides(bounds.size()).map(along);
        let size = [x?, y?, z?];
        let count = size.iter().product::<usize>();
        if count > MOST_BLOCKS {
            return None;
        }
        let mut field = Self {
            origin: bounds.min() - Vec3::new(step, step, step),
            step,
            size,
            blocks: vec![Block::Empty; count],
        };
        for index in 0..count {
            let middle = distance(field.middle(index));
            if middle.abs() > field.radius() + field.band() {
                if middle < 0.0 {
                    field.blocks[index] = Block::Full;
                }
                continue;
            }
            // Deeper inside than the band makes no difference, but would cost time at each cut.
            let deepest = -field.band();
            let samples = field.samples(index, |place| distance(place).max(deepest));
            field.blocks[index] = Block::Mixed(samples);
        }
        Some(field)
    }

    /// The material inside of a box that is below all of some surfaces: what is left after cutting it from several
    /// sides, as in [`HeightField::lower_to`](super::HeightField::lower_to). `None` as for [`new`](Self::new).
    ///
    /// A surface only knows the height above a sample, and a wall beside it may be much nearer. So a value is no
    /// larger than half a step next to a sample with the other sign.
    ///
    /// # References
    ///
    /// - A. Laurentini (1994), *The visual hull concept for silhouette-based image understanding*,
    ///   [doi:10.1109/34.273735](https://doi.org/10.1109/34.273735)
    pub fn below(bounds: Bounds3, step: f64, surfaces: &[SeenFrom]) -> Option<Self> {
        Self::below_all(bounds, step, surfaces, true)
    }

    /// `skips` leaves out blocks that are clearly on one side, which only saves time.
    fn below_all(bounds: Bounds3, step: f64, surfaces: &[SeenFrom], skips: bool) -> Option<Self> {
        let mut field = Self::new(bounds, step, |_| f64::INFINITY)?;
        let band = field.band();
        let height = |place: Point3| {
            let above = surfaces.iter().map(|surface| {
                let place = surface.place * place;
                let place_on = Point2::new(place.x, place.y);
                let near = surface.field.height_near(place_on).or_else(|| {
                    // The last line may be up to one step before the end of the material.
                    let [columns, rows] = surface.field.size();
                    let middle = surface.field.place(columns / 2, rows / 2);
                    let inwards = middle - place_on;
                    let by = |way: f64| way.signum() * way.abs().min(surface.field.step());
                    let inside = place_on + Vec2::new(by(inwards.x), by(inwards.y));
                    surface.field.height_near(inside)
                });
                near.map_or(band, |height| place.z - height)
            });
            // No surface says where the material ends below.
            let out = [bounds.min() - place, place - bounds.max()].map(sides);
            let out = out.into_iter().flatten().fold(-band, f64::max);
            above.fold(out, f64::max).min(band)
        };
        let radius = field.radius();
        let extremes = surfaces
            .iter()
            .map(|surface| Extremes::new(surface.field, radius));
        let extremes: Vec<Extremes> = extremes.collect();
        // Rounding must not decide.
        let sure = band + 1e-6;
        for index in 0..field.blocks.len() {
            let middle = field.middle(index);
            let out = [bounds.min() - middle, middle - bounds.max()].map(sides);
            let out = out.into_iter().flatten().fold(f64::NEG_INFINITY, f64::max);
            let (mut is_empty, mut is_full) = (out - radius >= sure, out + radius <= -sure);
            for (surface, extremes) in surfaces.iter().zip(&extremes) {
                let place = surface.place * middle;
                let place_on = Point2::new(place.x, place.y);
                let [lowest, highest] = extremes.around(place_on);
                is_empty |= place.z - radius - highest >= sure;
                is_full &=
                    place.z + radius - lowest <= -sure && extremes.goes_on(place_on, radius + 1e-6);
            }
            field.blocks[index] = if skips && is_empty {
                Block::Empty
            } else if skips && is_full {
                Block::Full
            } else {
                Self::packed(field.samples(index, height), band)
            };
        }
        let count = field.size.map(|blocks| blocks * SIDE);
        let mut near = Vec::new();
        for (index, block) in field.blocks.iter().enumerate() {
            let is_inside = match block {
                // The one with material tells about both.
                Block::Empty => continue,
                Block::Full => None,
                Block::Mixed(samples) => Some(samples),
            };
            let first = field.first(index);
            for sample in 0..COUNT {
                let offset = [sample % SIDE, sample / SIDE % SIDE, sample / (SIDE * SIDE)];
                // Only the border of a full block has other neighbours.
                let is_border = offset.iter().any(|index| [0, SIDE - 1].contains(index));
                if is_inside.map_or(!is_border, |samples| samples[sample] > 0.0) {
                    continue;
                }
                let at = [0, 1, 2].map(|axis| first[axis] + offset[axis]);
                for axis in 0..3 {
                    for next in [at[axis].checked_sub(1), Some(at[axis] + 1)] {
                        let mut other = at;
                        let Some(next) = next.filter(|next| *next < count[axis]) else {
                            continue;
                        };
                        other[axis] = next;
                        if field.sample(other.map(|index| index as f64)) > 0.0 {
                            near.extend([at, other]);
                        }
                    }
                }
            }
        }
        let half = 0.5 * step as f32;
        for at in near {
            let [i, j, k] = at.map(|index| index / SIDE);
            let index = i + field.size[0] * (j + field.size[1] * k);
            let block = &mut field.blocks[index];
            let value = match block {
                Block::Mixed(_) => None,
                Block::Full => Some(-band),
                Block::Empty => Some(band),
            };
            if let Some(value) = value {
                *block = Block::Mixed(Arc::new([value as f32; COUNT]));
            }
            if let Block::Mixed(samples) = block {
                let [i, j, k] = at.map(|index| index % SIDE);
                let sample = &mut Arc::make_mut(samples)[i + SIDE * (j + SIDE * k)];
                *sample = sample.clamp(-half, half);
            }
        }
        Some(field)
    }

    /// A block without its samples if they say nothing more.
    fn packed(samples: Arc<[f32; COUNT]>, band: f64) -> Block {
        let band = band as f32;
        if samples.iter().all(|sample| *sample >= band) {
            Block::Empty
        } else if samples.iter().all(|sample| *sample <= -band) {
            Block::Full
        } else {
            Block::Mixed(samples)
        }
    }

    /// The distance between two samples, in mm.
    pub fn step(&self) -> f64 {
        self.step
    }

    /// How far a surface may be from where the samples show it, in mm, however rough it is: half of the
    /// diagonal of a cell.
    pub fn error(&self) -> f64 {
        HALF_DIAGONAL * self.step
    }

    fn band(&self) -> f64 {
        BAND * self.step
    }

    /// From the middle of a block to its farthest sample, in mm.
    fn radius(&self) -> f64 {
        HALF_DIAGONAL * (SIDE - 1) as f64 * self.step
    }

    /// The first sample of a block, counted along each axis.
    fn first(&self, block: usize) -> [usize; 3] {
        let [x, y, _] = self.size;
        [block % x, block / x % y, block / (x * y)].map(|index| index * SIDE)
    }

    fn place(&self, sample: [usize; 3]) -> Point3 {
        let [x, y, z] = sample.map(|index| index as f64 * self.step);
        self.origin + Vec3::new(x, y, z)
    }

    fn middle(&self, block: usize) -> Point3 {
        let half = 0.5 * (SIDE - 1) as f64 * self.step;
        self.place(self.first(block)) + Vec3::new(half, half, half)
    }

    /// The values of a function at all samples of a block.
    fn samples(&self, block: usize, value: impl Fn(Point3) -> f64) -> Arc<[f32; COUNT]> {
        let start = self.place(self.first(block));
        let mut samples = [0.0; COUNT];
        for (index, sample) in samples.iter_mut().enumerate() {
            let offset = [index % SIDE, index / SIDE % SIDE, index / (SIDE * SIDE)];
            let [x, y, z] = offset.map(|index| index as f64 * self.step);
            *sample = value(start + Vec3::new(x, y, z)) as f32;
        }
        Arc::new(samples)
    }

    /// The blocks that a box touches.
    fn blocks_in(&self, bounds: Bounds3) -> impl Iterator<Item = usize> + use<> {
        let side = SIDE as f64 * self.step;
        let low = sides(bounds.min() - self.origin);
        let high = sides(bounds.max() - self.origin);
        let size = self.size;
        let range = move |axis: usize| {
            // Samples of a block end one step before the next one begins.
            let first = (low[axis] / side).floor().max(0.0) as usize;
            let last = (high[axis] / side).floor();
            let last = if last < 0.0 { 0 } else { last as usize + 1 };
            first..last.min(size[axis])
        };
        let [columns, rows, _] = size;
        range(2).flat_map(move |z| {
            range(1).flat_map(move |y| range(0).map(move |x| x + columns * (y + rows * z)))
        })
    }

    /// How far a place is from the surface of the material, in mm. Negative inside. Farther away than some
    /// steps it only says that it is at least that far.
    ///
    /// Between the samples it is interpolated.
    ///
    /// # References
    ///
    /// - [Trilinear interpolation](https://en.wikipedia.org/wiki/Trilinear_interpolation)
    pub fn distance(&self, place: Point3) -> f64 {
        let at = sides(place - self.origin).map(|length| length / self.step);
        let low = at.map(f64::floor);
        let mut sum = 0.0;
        for corner in 0..8_usize {
            let mut weight = 1.0;
            let mut sample = [0.0; 3];
            for axis in 0..3 {
                let is_far = corner >> axis & 1 == 1;
                let share = at[axis] - low[axis];
                weight *= if is_far { share } else { 1.0 - share };
                sample[axis] = low[axis] + f64::from(u8::from(is_far));
            }
            if weight > 0.0 {
                sum += weight * self.sample(sample);
            }
        }
        sum
    }

    /// The value of a sample, which may be outside of the grid.
    fn sample(&self, sample: [f64; 3]) -> f64 {
        let [x, y, z] = self.size;
        let is_outside =
            |axis: usize| !(0.0..(self.size[axis] * SIDE) as f64).contains(&sample[axis]);
        if (0..3).any(is_outside) {
            return self.band();
        }
        let sample = sample.map(|index| index as usize);
        let [i, j, k] = sample.map(|index| index / SIDE);
        debug_assert!(i < x && j < y && k < z);
        match &self.blocks[i + x * (j + y * k)] {
            Block::Empty => self.band(),
            Block::Full => -self.band(),
            Block::Mixed(samples) => {
                let [i, j, k] = sample.map(|index| index % SIDE);
                let value = f64::from(samples[i + SIDE * (j + SIDE * k)]);
                value.clamp(-self.band(), self.band())
            }
        }
    }

    /// Volume of the material, in mm³.
    ///
    /// A cell around a sample is full, empty or, where the surface crosses it, partly full: the share that a
    /// flat surface at that distance would leave.
    pub fn volume(&self) -> f64 {
        let cell = self.step * self.step * self.step;
        let share = |value: f32| (0.5 - f64::from(value) / self.step).clamp(0.0, 1.0);
        let blocks = self.blocks.iter().map(|block| match block {
            Block::Empty => 0.0,
            Block::Full => COUNT as f64,
            Block::Mixed(samples) => samples.iter().map(|value| share(*value)).sum(),
        });
        cell * blocks.sum::<f64>()
    }

    /// Removes what a tool meets during a movement, and returns its volume, in mm³.
    ///
    /// Material without a tool is the larger one of its own distance and the negative distance of the tool.
    /// The tool is placed so often that no point of it moves by more than `spacing` mm in between. So what the
    /// field still has of the swept volume is nowhere deeper than half of that, and it never loses anything
    /// that the tool does not touch. If a movement `goes_on` where the last one with the same tool ended, its first
    /// position is already done.
    ///
    /// # References
    ///
    /// - [Constructive solid geometry](https://en.wikipedia.org/wiki/Constructive_solid_geometry)
    /// - S.-W. Lee and A. Nestler (2011), *Complete swept volume generation, Part I: Swept volume of a
    ///   piecewise C1-continuous cutter at five-axis milling via Gauss map*,
    ///   [doi:10.1016/j.cad.2010.12.010](https://doi.org/10.1016/j.cad.2010.12.010)
    pub fn remove(
        &mut self,
        tool: &ToolBody,
        motion: &ToolMotion<impl Fn(f64) -> ToolPose>,
        spacing: f64,
        goes_on: bool,
    ) -> f64 {
        let count = (motion.rate_at(tool.reach()) / spacing)
            .ceil()
            .clamp(1.0, 1e9) as u32;
        let mut removed = 0.0;
        for index in u32::from(goes_on)..=count {
            let pose = (motion.pose)(f64::from(index) / f64::from(count));
            removed += self.remove_at(tool, &pose);
        }
        removed
    }

    fn remove_at(&mut self, tool: &ToolBody, pose: &ToolPose) -> f64 {
        let (band, radius) = (self.band(), self.radius());
        let Some(bounds) = tool.bounds(pose).and_then(|bounds| bounds.expanded(band)) else {
            return 0.0;
        };
        let cell = self.step * self.step * self.step;
        let step = self.step as f32;
        let share = |value: f32| (0.5 - value / step).clamp(0.0, 1.0);
        // From the middle of a block or of a row to its ends.
        let half = 0.5 * (SIDE - 1) as f64 * self.step;
        let block_size = Vec3::new(half, half, half);
        let mut removed = 0.0;
        for index in self.blocks_in(bounds) {
            if self.blocks[index] == Block::Empty {
                continue;
            }
            let middle = self.middle(index);
            // No sample is deeper than the band, so the tool only changes those that are nearer to it.
            if tool.least(pose, middle, block_size, radius) >= band {
                continue;
            }
            let mut samples = match std::mem::replace(&mut self.blocks[index], Block::Empty) {
                Block::Mixed(samples) => samples,
                _ => Arc::new([-band as f32; COUNT]),
            };
            let start = self.place(self.first(index));
            let mut lost = 0.0;
            for (row, samples) in Arc::make_mut(&mut samples)
                .as_chunks_mut::<SIDE>()
                .0
                .iter_mut()
                .enumerate()
            {
                let [y, z] = [row % SIDE, row / SIDE].map(|index| index as f64 * self.step);
                let deepest = samples.iter().copied().fold(f32::INFINITY, f32::min);
                let first = start + Vec3::new(0.0, y, z);
                let nearest = tool.least(pose, first + Vec3::X * half, Vec3::X * half, half);
                if nearest >= -f64::from(deepest) {
                    continue;
                }
                let distances: [f64; SIDE] = tool.distances(pose, first, self.step);
                for (sample, distance) in samples.iter_mut().zip(distances) {
                    let left = sample.max(-distance as f32);
                    lost += share(*sample) - share(left);
                    *sample = left;
                }
            }
            removed += f64::from(lost);
            // If not, nothing is left here, nor close enough to matter.
            if samples.iter().any(|sample| f64::from(*sample) < band) {
                self.blocks[index] = Block::Mixed(samples);
            }
        }
        removed * cell
    }

    /// The number of cubes for [`surface`](Self::surface).
    pub fn cubes(&self) -> usize {
        self.size
            .map(|blocks| blocks.div_ceil(CUBE))
            .iter()
            .product()
    }

    /// The blocks of a cube along each axis.
    fn blocks_of(&self, cube: usize) -> [std::ops::Range<usize>; 3] {
        let [x, y, _] = self.size.map(|blocks| blocks.div_ceil(CUBE));
        let at = [cube % x, cube / x % y, cube / (x * y)];
        [0, 1, 2].map(|axis| at[axis] * CUBE..((at[axis] + 1) * CUBE).min(self.size[axis]))
    }

    /// Whether the surface in a cube may be another one than in an earlier copy of this field.
    pub fn has_changed(&self, earlier: &Self, cube: usize) -> bool {
        if self.size != earlier.size {
            return true;
        }
        // The surface also depends on the samples next to the cube.
        let near = self.blocks_of(cube);
        let [x, y, z] = [0, 1, 2].map(|axis| {
            near[axis].start.saturating_sub(1)..(near[axis].end + 1).min(self.size[axis])
        });
        z.into_iter().any(|k| {
            y.clone().any(|j| {
                x.clone().any(|i| {
                    let index = i + self.size[0] * (j + self.size[1] * k);
                    !self.blocks[index].is_shared_with(&earlier.blocks[index])
                })
            })
        })
    }

    /// The surface of the material in one of the [`cubes`](Self::cubes), as triangles that look outwards. Those of
    /// all cubes together are closed. It is made to be looked at: sharp edges lose up to one step.
    ///
    /// Each cell with a surface has one corner, in the middle of the places where the surface crosses its edges.
    ///
    /// # References
    ///
    /// - S. F. Gibson (1998), *Constrained elastic surface nets: Generating smooth surfaces from binary
    ///   segmented data*, [doi:10.1007/BFb0056277](https://doi.org/10.1007/BFb0056277)
    pub fn surface(&self, cube: usize) -> Vec<[Point3; 3]> {
        let mut triangles = Vec::new();
        let [x, y, z] = self.blocks_of(cube);
        for k in z {
            for j in y.clone() {
                for i in x.clone() {
                    let index = i + self.size[0] * (j + self.size[1] * k);
                    // Next to the surface, all samples are kept.
                    if matches!(self.blocks[index], Block::Mixed(_)) {
                        self.surface_of(index, &mut triangles);
                    }
                }
            }
        }
        triangles
    }

    /// Adds the surface that crosses the edges that begin at the samples of a block.
    fn surface_of(&self, block: usize, triangles: &mut Vec<[Point3; 3]>) {
        /// The samples of the block, one before and one after them.
        const WIDE: usize = SIDE + 2;
        /// From a sample to the next one along each axis.
        const NEXT: [usize; 3] = [1, WIDE, WIDE * WIDE];
        let first = self.first(block).map(|index| index as f64 - 1.0);
        let offset = |index: usize| [index % WIDE, index / WIDE % WIDE, index / (WIDE * WIDE)];
        let mut samples = [0.0; WIDE * WIDE * WIDE];
        for (index, sample) in samples.iter_mut().enumerate() {
            let at = offset(index);
            *sample = self.sample([0, 1, 2].map(|axis| first[axis] + at[axis] as f64));
        }
        // The corner in the cell that begins at a sample.
        let corner = |cell: usize| {
            let (mut sum, mut count) = ([0.0; 3], 0.0);
            for axis in 0..3 {
                let others = [NEXT[(axis + 1) % 3], NEXT[(axis + 2) % 3]];
                for side in 0..4_usize {
                    let start = cell + (side & 1) * others[0] + (side >> 1) * others[1];
                    let [a, b] = [samples[start], samples[start + NEXT[axis]]];
                    if (a <= 0.0) == (b <= 0.0) {
                        continue;
                    }
                    let at = offset(start);
                    for (index, sum) in sum.iter_mut().enumerate() {
                        *sum += first[index] + at[index] as f64;
                    }
                    sum[axis] += a / (a - b);
                    count += 1.0;
                }
            }
            let [x, y, z] = sum.map(|sum| sum / count * self.step);
            self.origin + Vec3::new(x, y, z)
        };
        for index in 0..samples.len() {
            if offset(index).iter().any(|at| !(1..=SIDE).contains(at)) {
                continue;
            }
            let is_inside = samples[index] <= 0.0;
            for axis in 0..3 {
                if is_inside == (samples[index + NEXT[axis]] <= 0.0) {
                    continue;
                }
                let [u, v] = [NEXT[(axis + 1) % 3], NEXT[(axis + 2) % 3]];
                // The four cells around the edge, counter-clockwise if one looks against the axis.
                let mut four = [index - u - v, index - v, index, index - u].map(corner);
                if !is_inside {
                    four.reverse();
                }
                let [a, b, c, d] = four;
                triangles.extend([[a, b, c], [a, c, d]]);
            }
        }
    }

    /// Where a tool goes deepest into the material at a place, if by more than `allowed` mm. The depth is known
    /// up to [`error`](Self::error).
    pub fn deepest(&self, tool: &ToolBody, pose: &ToolPose, allowed: f64) -> Option<(Point3, f64)> {
        let radius = self.radius();
        let mut deepest: Option<(Point3, f64)> = None;
        for index in self.blocks_in(tool.bounds(pose)?) {
            let limit = deepest.map_or(allowed, |(_, depth)| depth);
            if self.blocks[index] == Block::Empty
                || tool.distance(pose, self.middle(index)) > radius - limit
            {
                continue;
            }
            let start = self.first(index);
            for sample in 0..COUNT {
                let material = match &self.blocks[index] {
                    Block::Mixed(samples) => f64::from(samples[sample]),
                    _ => -self.band(),
                };
                if material > 0.0 {
                    continue;
                }
                let offset = [sample % SIDE, sample / SIDE % SIDE, sample / (SIDE * SIDE)];
                let place = self.place([0, 1, 2].map(|axis| start[axis] + offset[axis]));
                let depth = -tool.distance(pose, place);
                if depth > deepest.map_or(allowed, |(_, depth)| depth) {
                    deepest = Some((place, depth));
                }
            }
        }
        deepest
    }

    /// How much material is on a place of a surface: how far one can go outwards before it ends, at most
    /// `limit` mm. Negative if it ends that far below the place, so that something is missing there.
    ///
    /// The distance to the surface tells how far away the next look can be.
    ///
    /// # References
    ///
    /// - [Ray marching](https://en.wikipedia.org/wiki/Ray_marching)
    pub fn thickness(&self, place: Point3, outwards: Vec3, limit: f64) -> f64 {
        let smallest = 0.02 * self.step;
        let is_inside = self.distance(place) <= 0.0;
        let way = if is_inside { outwards } else { -outwards };
        let mut gone = 0.0;
        while gone < limit {
            let value = self.distance(place + way * gone);
            let left = if is_inside { -value } else { value };
            if left <= 0.0 {
                break;
            }
            gone += left.max(smallest);
        }
        let gone = gone.min(limit);
        if is_inside { gone } else { -gone }
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::{FRAC_PI_2, PI};

    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::super::Cutter;
    use super::super::tool_body::tests::{pose, tool};
    use super::*;
    use crate::primitives::Rotation3;

    /// A block with its top at zero.
    fn block(step: f64) -> MaterialField {
        let [low, high] = [[-12.0, -10.0, -10.0], [12.0, 10.0, 0.0]];
        let [min, max] = [low, high].map(|[x, y, z]| Point3::new(x, y, z));
        let bounds = Bounds3::from_points([min, max]).unwrap();
        let distance = |place: Point3| {
            let out = [min - place, place - max].map(sides);
            out.into_iter().flatten().fold(f64::NEG_INFINITY, f64::max)
        };
        MaterialField::new(bounds, step, distance).unwrap()
    }

    fn straight(from: ToolPose, to: Point3) -> ToolMotion<impl Fn(f64) -> ToolPose> {
        ToolMotion {
            pose: move |share: f64| ToolPose {
                tip: from.tip.lerp(to, share),
                axis: from.axis,
            },
            rate: from.tip.distance(to),
            turning: 0.0,
        }
    }

    #[test]
    fn a_groove_has_its_volume() {
        let mut material = block(0.25);
        let whole = 24.0 * 20.0 * 10.0;
        assert!(
            (material.volume() / whole - 1.0).abs() < 0.01,
            "{}",
            material.volume()
        );
        let cutter = Cutter::new(3.0, 3.0).unwrap();
        let ball = ToolBody::default().with(cutter, 0.0, 25.0).unwrap();
        // Along X, 3 mm deep: half a cylinder.
        let start = pose([-20.0, 0.0, -3.0], [0.0, 0.0, 1.0]);
        let along = straight(start, Point3::new(20.0, 0.0, -3.0));
        let removed = material.remove(&ball, &along, 0.2, false);
        let expected = 0.5 * PI * 9.0 * 24.0;
        assert!(
            (removed / expected - 1.0).abs() < 0.02,
            "{removed} {expected}"
        );
        let left = material.volume();
        assert!((left + removed - whole).abs() < 0.01 * whole);
        assert!(
            material.remove(&ball, &along, 0.2, true).abs() < 1e-6,
            "it is gone already"
        );
        // The bottom of the groove, its side and what nothing touched.
        let depth = |x, y| material.thickness(Point3::new(x, y, -9.0), Vec3::Z, 20.0) - 9.0;
        assert!((depth(1.0, 0.0) + 3.0).abs() < 0.03, "{}", depth(1.0, 0.0));
        assert!(
            (depth(1.0, 2.0) + 5.0_f64.sqrt()).abs() < 0.03,
            "{}",
            depth(1.0, 2.0)
        );
        assert!(depth(1.0, 6.0).abs() < 1e-3, "{}", depth(1.0, 6.0));
    }

    #[test]
    fn its_surface_is_closed_and_only_changes_where_a_tool_cuts() {
        let volume = |material: &MaterialField| {
            let triangles = (0..material.cubes()).flat_map(|cube| material.surface(cube));
            let volumes = triangles.map(|[a, b, c]| {
                let [a, b, c] = [a, b, c].map(|corner| corner - Point3::ORIGIN);
                a.dot(b.cross(c)) / 6.0
            });
            volumes.sum::<f64>()
        };
        let mut material = block(0.5);
        let before = material.clone();
        assert!((0..material.cubes()).all(|cube| !material.has_changed(&before, cube)));
        assert!(
            (volume(&material) / 4800.0 - 1.0).abs() < 0.01,
            "{}",
            volume(&material)
        );

        let cutter = Cutter::new(3.0, 3.0).unwrap();
        let ball = ToolBody::default().with(cutter, 0.0, 25.0).unwrap();
        let start = pose([-20.0, 6.0, -3.0], [0.0, 0.0, 1.0]);
        material.remove(
            &ball,
            &straight(start, Point3::new(-6.0, 6.0, -3.0)),
            0.2,
            false,
        );
        assert!(volume(&before) > volume(&material) + 50.0);
        assert!((volume(&material) / material.volume() - 1.0).abs() < 0.01);
        // Every side of a triangle has another one that goes the other way, also between two cubes.
        let mut sides = std::collections::HashMap::new();
        for triangle in (0..material.cubes()).flat_map(|cube| material.surface(cube)) {
            let corners = triangle.map(|at| [at.x, at.y, at.z].map(f64::to_bits));
            for index in 0..3 {
                *sides
                    .entry((corners[index], corners[(index + 1) % 3]))
                    .or_insert(0) += 1;
            }
        }
        assert!(
            sides
                .iter()
                .all(|((a, b), count)| sides.get(&(*b, *a)) == Some(count))
        );
        let (mut same, mut other) = (0, 0);
        for cube in 0..material.cubes() {
            if material.has_changed(&before, cube) {
                other += 1;
            } else {
                assert_eq!(material.surface(cube), before.surface(cube));
                same += 1;
            }
        }
        assert!(same > 0 && other > 0, "{same} {other}");
    }

    #[test]
    fn a_tool_that_leans_over_cuts_below_an_edge() {
        let mut material = block(0.25);
        // It lies down and cuts a slot in the side at X = 12, which nothing from above can reach.
        let start = pose([8.0, -20.0, -5.0], [1.0, 0.0, 0.0]);
        let cutter = Cutter::new(2.0, 0.0).unwrap();
        let flat = ToolBody::default().with(cutter, 0.0, 30.0).unwrap();
        let removed = material.remove(
            &flat,
            &straight(start, Point3::new(8.0, 20.0, -5.0)),
            0.2,
            false,
        );
        assert!(
            (removed / (4.0 * 4.0 * 20.0) - 1.0).abs() < 0.03,
            "{removed}"
        );
        assert!(material.distance(Point3::new(10.0, 0.0, -5.0)) > 0.5);
        assert!(material.distance(Point3::new(10.0, 0.0, -1.0)) < -0.5);
        assert!(material.distance(Point3::new(10.0, 0.0, -9.0)) < -0.5);
        // It fits into its own slot, but not one millimetre lower.
        let inside = pose([8.0, 0.0, -5.0], [1.0, 0.0, 0.0]);
        assert_eq!(material.deepest(&flat, &inside, material.error()), None);
        let lower = pose([8.0, 0.0, -6.0], [1.0, 0.0, 0.0]);
        let (place, depth) = material.deepest(&flat, &lower, material.error()).unwrap();
        assert!(
            (depth - 1.0).abs() < 0.25 && place.z <= -7.0,
            "{depth} {place:?}"
        );
    }

    #[test]
    fn a_tool_that_swings_removes_what_it_passes() {
        // The tip stays where it is while the axis turns by a right angle in the plane of X and Z.
        let mut material = block(0.25);
        let cutter = Cutter::new(1.0, 0.0).unwrap();
        let flat = ToolBody::default().with(cutter, 0.0, 6.0).unwrap();
        let swing = ToolMotion {
            pose: |share: f64| {
                let turn = Rotation3::from_axis_angle(Vec3::Y, FRAC_PI_2 * share).unwrap();
                ToolPose {
                    tip: Point3::new(0.0, 0.0, -8.0),
                    axis: turn * Vec3::Z,
                }
            },
            rate: 0.0,
            turning: FRAC_PI_2,
        };
        material.remove(&flat, &swing, 0.1, false);
        for angle in [0.0, 0.4, 0.8, 1.2, 1.55] {
            let way = Vec3::new(libm::sin(angle), 0.0, libm::cos(angle));
            let at = |far: f64| material.distance(Point3::new(0.0, 0.0, -8.0) + way * far);
            assert!(at(5.5) > 0.2, "{angle}: {}", at(5.5));
            assert!(at(6.8) < -0.2, "{angle}: {}", at(6.8));
        }
        assert!(material.distance(Point3::new(-3.0, 0.0, -4.0)) < -0.5);
    }

    #[test]
    fn material_below_two_surfaces() {
        use super::super::HeightField;
        use crate::primitives::{Affine3, Bounds2};

        // From above there is a step at X = 0, and from the front nothing above Z = 6.
        let area = Bounds2::from_points([Point2::new(-10.0, -10.0), Point2::new(10.0, 10.0)]);
        let mut above = HeightField::new(area.unwrap(), 0.2, 10.0).unwrap();
        let cutter = Cutter::new(10.0, 0.0).unwrap();
        let [from, to] = [-20.0, 20.0].map(|y| Point3::new(10.0, y, 4.0));
        above.remove(cutter, from, to);
        let front = HeightField::new(area.unwrap(), 0.2, 10.0).unwrap();
        let turn = Rotation3::from_axis_angle(Vec3::X, FRAC_PI_2).unwrap();
        // The front is up when Y points down, so the height there is -Y.
        let turned = SeenFrom {
            field: &front,
            place: Affine3::rotation(turn.inverse()),
        };
        let surfaces = [
            SeenFrom {
                field: &above,
                place: Affine3::IDENTITY,
            },
            turned,
        ];
        let corners = [
            Point3::new(-10.0, -10.0, 0.0),
            Point3::new(10.0, 10.0, 10.0),
        ];
        let bounds = Bounds3::from_points(corners).unwrap();
        let mut material = MaterialField::below(bounds, 0.25, &surfaces).unwrap();
        for step in [0.25, 0.33, 0.7] {
            let [quick, slow] =
                [true, false].map(|skips| MaterialField::below_all(bounds, step, &surfaces, skips));
            assert!(quick.is_some() && quick == slow, "{step}");
        }
        let expected = 10.0 * 20.0 * 10.0 + 10.0 * 20.0 * 4.0;
        assert!(
            (material.volume() / expected - 1.0).abs() < 0.06,
            "{}",
            material.volume()
        );
        // The wall is not farther away than it seems, though the top is high above.
        let wall = material.distance(Point3::new(-0.2, 0.0, 6.0));
        assert!((-0.25..0.25).contains(&wall), "{wall}");
        assert!(material.distance(Point3::new(-1.0, 0.0, 6.0)) < 0.0);
        assert!(material.distance(Point3::new(1.0, 0.0, 6.0)) > 0.0);
        let ball = tool(3.0);
        assert!(
            material
                .deepest(&ball, &pose([5.0, 0.0, 4.5], [0.0, 0.0, 1.0]), 0.3)
                .is_none()
        );
        assert!(
            material
                .deepest(&ball, &pose([5.0, 0.0, 3.0], [0.0, 0.0, 1.0]), 0.3)
                .is_some()
        );
        let slot = straight(
            pose([5.0, -20.0, 3.0], [0.0, 0.0, 1.0]),
            Point3::new(5.0, 20.0, 3.0),
        );
        assert!(material.remove(&ball, &slot, 0.2, false) > 0.0);
    }

    #[test]
    fn the_memory_grows_with_the_surface() {
        let count = |step| {
            let blocks = block(step).blocks;
            let mixed = blocks
                .iter()
                .filter(|block| matches!(block, Block::Mixed(_)));
            mixed.count() as f64
        };
        let growth = count(0.1) / count(0.2);
        assert!((3.0..5.0).contains(&growth), "{growth}");
        let bounds = Bounds3::from_points([Point3::ORIGIN, Point3::new(1e3, 1.0, 1.0)]).unwrap();
        assert_eq!(MaterialField::new(bounds, 1e-3, |_| 1.0), None);
        assert_eq!(MaterialField::new(bounds, f64::NAN, |_| 1.0), None);
    }

    /// The time for a finish with a leaning ball around a dome, with
    /// `cargo test --release -p slicerin-kernel --lib speed_of_a_leaning -- --ignored --nocapture`.
    #[test]
    #[ignore = "it only measures the time"]
    #[cfg(not(target_arch = "wasm32"))]
    #[allow(clippy::print_stdout)]
    fn speed_of_a_leaning_finish() {
        let tolerance = crate::primitives::Tolerance::default();
        let radius = 30.0;
        let soup = crate::testing::sphere(radius, 6);
        let part = crate::geometry::Solid::from_triangles(&soup, &tolerance);
        let part = part.unwrap().solid;
        let obstacles = super::super::Obstacles::new([(&part, Vec3::ZERO)]);
        let side = Vec3::new(35.0, 35.0, 35.0);
        let bounds = Bounds3::from_points([Point3::ORIGIN - side, Point3::ORIGIN + side]).unwrap();
        let distance = |place: Point3| place.distance(Point3::ORIGIN) - radius - 0.5;
        let start = std::time::Instant::now();
        let mut material = MaterialField::new(bounds, 0.25, distance).unwrap();
        println!("the field: {:?}", start.elapsed());
        let (ball, mut length, mut times) = (tool(3.0), 0.0, [0.0; 2]);
        let end = Cutter::new(3.0, 3.0).unwrap();
        let cutting = ToolBody::default().with(end, 0.0, 15.0).unwrap();
        let mut contacts = 0;
        for turn in 1..60 {
            let angle = |share: f64| (f64::from(turn) + share) * 0.025;
            let motions = (0..60).map(|part| {
                let pose = move |share: f64| {
                    let round = (f64::from(part) + share) / 60.0;
                    let (sin, cos) = libm::sincos(round * 2.0 * PI);
                    let (out, up) = libm::sincos(angle(round));
                    let normal = Vec3::new(out * cos, out * sin, up);
                    let axis = (normal + Vec3::Z * 0.5).normalized().unwrap();
                    let middle = Point3::ORIGIN + normal * (radius + 3.0);
                    ToolPose {
                        tip: middle - axis * 3.0,
                        axis,
                    }
                };
                let way = 2.0 * PI * libm::sin(angle(1.0)) / 60.0;
                (
                    ToolMotion {
                        pose,
                        rate: way * radius,
                        turning: way,
                    },
                    way * radius,
                )
            });
            for (motion, way) in motions {
                length += way;
                let start = std::time::Instant::now();
                let contact = obstacles.first_contact(&ball, &motion, -0.05, 5e-3);
                contacts += u32::from(contact.is_some());
                times[0] += start.elapsed().as_secs_f64();
                let start = std::time::Instant::now();
                material.remove(&cutting, &motion, 0.3, false);
                times[1] += start.elapsed().as_secs_f64();
            }
        }
        println!(
            "{length:.0} mm, {} triangles, {contacts} contacts",
            part.mesh().corners().count()
        );
        println!("collisions {:.2} s, material {:.2} s", times[0], times[1]);
        assert_eq!(contacts, 0);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(30))]
        /// Only what the tool touches is gone, and all of it except for the spacing.
        #[test]
        fn what_is_gone_was_touched(
            from in proptest::array::uniform3(-10.0..5.0_f64),
            to in proptest::array::uniform3(-10.0..5.0_f64),
            axis in proptest::array::uniform3(-1.0..1.0_f64),
            corner in 0.0..3.0_f64,
        ) {
            prop_assume!(axis.iter().map(|a| a * a).sum::<f64>() > 0.01);
            let (before, tool, spacing) = (block(0.5), tool(corner), 0.3);
            let motion = straight(pose(from, axis), Point3::new(to[0], to[1], to[2]));
            let mut after = before.clone();
            after.remove(&tool, &motion, spacing, false);
            for x in -11..=11 {
                for y in -9..=9 {
                    for z in -9..0 {
                        // At the samples themselves, where the sign is exact.
                        let place = Point3::new(f64::from(x), f64::from(y), f64::from(z));
                        if before.distance(place) > -1e-3 {
                            continue;
                        }
                        let nearest = (0..=400).map(|index| {
                            tool.distance(&(motion.pose)(f64::from(index) / 400.0), place)
                        });
                        let nearest = nearest.fold(f64::INFINITY, f64::min);
                        let slack = motion.rate_at(tool.reach()) / 800.0 + 1e-4;
                        if after.distance(place) > 1e-4 {
                            prop_assert!(nearest < slack, "{place:?} {nearest}");
                        } else {
                            prop_assert!(nearest > -0.5 * spacing - slack, "{place:?} {nearest}");
                        }
                    }
                }
            }
        }
    }
}

//! A function that is positive inside the object and negative outside: the screened Poisson
//! equation on a grid that is fine only near the samples.
//!
//! The samples say where the function must jump from outside to inside, and in which direction. The
//! function whose gradient is as close as possible to these jumps, and which is zero at the
//! samples, solves a sparse system of linear equations.
//!
//! 1. The coarsest grid covers all space around the object. Outside of it the function is that of
//!    empty space, so the surface is always closed.
//! 2. Each finer grid has half the step and consists of blocks near the samples. On its border, it
//!    takes the values of the coarser one, and solves the same equation inside.
//!
//! So memory grows with the surface of the object and not with its volume, and the values are
//! continuous between grids. Differences on a staggered grid replace the finite elements on an octree
//! of the paper: each equation has the same few terms, so the matrix need not be stored.
//!
//! # References
//!
//! - M. Kazhdan, H. Hoppe (2013), *Screened Poisson surface reconstruction*,
//!   [doi:10.1145/2487228.2487237](https://doi.org/10.1145/2487228.2487237)
//! - [Discrete Poisson equation](https://en.wikipedia.org/wiki/Discrete_Poisson_equation)

use std::collections::HashMap;

use slicerin_kernel::{Bounds3, Point3, Vec3};

use crate::Stopped;
use crate::samples::Sample;

/// Side of a block, in cells.
const SIDE: usize = 8;
const BLOCK: usize = SIDE * SIDE * SIDE;
const NONE: u32 = u32::MAX;
/// The value of empty space.
const EMPTY: f32 = -0.5;
/// Most blocks of the longest side of the coarsest grid.
const COARSEST: f64 = 6.0;
/// Empty space around the object, as a part of its size.
const MARGIN: f64 = 0.3;
/// How far from a sample the grid is fine, in cells.
const BAND: f64 = 3.0;
/// How much it matters that the function is zero at the samples. It is the value of the paper.
const SCREENING: f64 = 4.0;

/// A node of a grid.
pub type Node = [i32; 3];

pub struct Field {
    origin: Point3,
    /// From coarse to fine.
    levels: Vec<Level>,
    /// The value on the surface.
    pub surface: f32,
}

pub struct Level {
    pub step: f64,
    /// Number of blocks along each axis.
    size: [usize; 3],
    /// Where each block is stored.
    places: Vec<u32>,
    /// The stored blocks. They have the nodes of the cells of this grid, also those on the far side,
    /// which belong to the next block.
    blocks: Vec<Node>,
    /// Whether the cells of a stored block are part of this grid.
    is_active: Vec<bool>,
    values: Vec<f32>,
}

/// How a sample acts on the eight nodes around it.
struct Pull {
    nodes: [u32; 8],
    weights: [f32; 8],
    strength: f32,
}

impl Level {
    fn place(&self, block: Node) -> Option<usize> {
        let [x, y, z] = block.map(|index| index as usize);
        let [nx, ny, nz] = self.size;
        // Negative numbers became huge ones.
        if x >= nx || y >= ny || z >= nz {
            return None;
        }
        let place = self.places[(x * ny + y) * nz + z];
        (place != NONE).then_some(place as usize)
    }

    /// Where the value of a node is stored.
    fn index(&self, node: Node) -> Option<usize> {
        let block = self.place(node.map(|index| index >> 3))?;
        let [x, y, z] = node.map(|index| (index & 7) as usize);
        Some(block * BLOCK + (x * SIDE + y) * SIDE + z)
    }

    pub fn is_active(&self, block: Node) -> bool {
        self.place(block).is_some_and(|place| self.is_active[place])
    }

    pub fn active_blocks(&self) -> impl Iterator<Item = Node> {
        let blocks = self.blocks.iter().zip(&self.is_active);
        blocks
            .filter(|(_, is_active)| **is_active)
            .map(|(block, _)| *block)
    }

    fn new(step: f64, size: [usize; 3], active: &[bool]) -> Self {
        let number = |[x, y, z]: [usize; 3]| (x * size[1] + y) * size[2] + z;
        let mut level = Self {
            step,
            size,
            places: vec![NONE; active.len()],
            blocks: Vec::new(),
            is_active: Vec::new(),
            values: Vec::new(),
        };
        for x in 0..size[0] {
            for y in 0..size[1] {
                for z in 0..size[2] {
                    // It has nodes of the cells of the blocks before it.
                    let is_needed = (0..8_usize).any(|corner| {
                        let back = [corner & 1, corner >> 1 & 1, corner >> 2];
                        let [x, y, z] = [(x, back[0]), (y, back[1]), (z, back[2])]
                            .map(|(index, back)| index.wrapping_sub(back));
                        x < size[0] && y < size[1] && z < size[2] && active[number([x, y, z])]
                    });
                    if is_needed {
                        let here = number([x, y, z]);
                        level.places[here] = level.blocks.len() as u32;
                        level.blocks.push([x as i32, y as i32, z as i32]);
                        level.is_active.push(active[here]);
                    }
                }
            }
        }
        level.values = vec![EMPTY; level.blocks.len() * BLOCK];
        level
    }

    /// Whether each node of a block is inside the grid and not on its border. It depends only on
    /// which of its coordinates are the first ones of the block.
    fn free(&self, block: usize) -> [bool; 8] {
        let [x, y, z] = self.blocks[block];
        let around: [bool; 8] = std::array::from_fn(|corner| {
            let corner = corner as i32;
            self.is_active([x - (corner & 1), y - (corner >> 1 & 1), z - (corner >> 2)])
        });
        std::array::from_fn(|firsts| (0..8).all(|c| c & !firsts != 0 || around[c]))
    }
}

/// The three weights of a quadratic B-spline around a place, and the first node.
///
/// # References
///
/// - [B-spline](https://en.wikipedia.org/wiki/B-spline)
fn spline(place: f64) -> (i32, [f64; 3]) {
    let middle = (place + 0.5).floor();
    let f = place - middle;
    let (low, high) = (0.5 - f, 0.5 + f);
    let weights = [low * low / 2.0, 0.75 - f * f, high * high / 2.0];
    (middle as i32 - 1, weights)
}

impl Field {
    /// Solves the equation for some samples, with cells of `step` mm where they are.
    ///
    /// # References
    ///
    /// - M. Kazhdan, H. Hoppe (2013), *Screened Poisson surface reconstruction*,
    ///   [doi:10.1145/2487228.2487237](https://doi.org/10.1145/2487228.2487237)
    pub fn new(
        samples: &[Sample],
        bounds: Bounds3,
        step: f64,
        report: &mut dyn FnMut(f64) -> Result<(), Stopped>,
    ) -> Result<Self, Stopped> {
        let extent = bounds.size();
        let margin = (extent.max_norm() * MARGIN).max(4.0 * step);
        let extent = [extent.x, extent.y, extent.z].map(|size| size + 2.0 * margin);
        let longest = extent[0].max(extent[1]).max(extent[2]);
        let mut count = 1;
        let mut coarsest = step;
        while longest / (coarsest * SIDE as f64) > COARSEST {
            coarsest *= 2.0;
            count += 1;
        }
        let size = extent.map(|size| (size / (coarsest * SIDE as f64)).ceil().max(1.0));
        // The last blocks only have nodes of the border.
        let sizes = |level: usize| size.map(|size| ((size as usize) << level) + 1);
        let half = Vec3::new(size[0], size[1], size[2]) * (coarsest * SIDE as f64 / 2.0);
        let origin = bounds.center() - half;

        // From fine to coarse, because a block needs the one that contains it.
        let mut active: Vec<Vec<bool>> = vec![Vec::new(); count];
        for level in (0..count).rev() {
            let [nx, ny, nz] = sizes(level);
            let mut here = vec![false; nx * ny * nz];
            if level == 0 {
                for x in 0..nx - 1 {
                    for y in 0..ny - 1 {
                        for z in 0..nz - 1 {
                            here[(x * ny + y) * nz + z] = true;
                        }
                    }
                }
                active[0] = here;
                break;
            }
            let step = coarsest / (1_u64 << level) as f64;
            for sample in samples {
                // Where the samples are sparse, small cells would only show their pattern.
                if sample.area.sqrt() > 2.0 * step {
                    continue;
                }
                let place = (sample.point - origin) / step;
                let block = |value: f64| (value / SIDE as f64).floor().max(0.0) as usize;
                let range = |value: f64| block(value - BAND)..=block(value + BAND);
                for x in range(place.x) {
                    for y in range(place.y) {
                        for z in range(place.z) {
                            here[(x * ny + y) * nz + z] = true;
                        }
                    }
                }
            }
            if level + 1 < count {
                let [_, fy, fz] = sizes(level + 1);
                for (number, _) in active[level + 1].iter().enumerate().filter(|(_, a)| **a) {
                    let [x, y, z] = [number / (fy * fz), number / fz % fy, number % fz];
                    here[((x / 2) * ny + y / 2) * nz + z / 2] = true;
                }
            }
            active[level] = here;
        }

        let mut field = Self {
            origin,
            levels: Vec::new(),
            surface: 0.0,
        };
        let work: Vec<f64> = active
            .iter()
            .map(|blocks| blocks.iter().filter(|block| **block).count() as f64)
            .collect();
        let total: f64 = work.iter().sum();
        let mut done = 0.0;
        for (number, active) in active.iter().enumerate() {
            let step = coarsest / (1_u64 << number) as f64;
            let mut level = Level::new(step, sizes(number), active);
            if number > 0 {
                field.continue_from_coarse(&mut level, number);
            }
            let share = work[number] / total;
            level.solve(samples, origin, &mut |part| report(done + share * part))?;
            done += share;
            field.levels.push(level);
        }
        field.surface = field.mean(samples);
        Ok(field)
    }

    pub fn levels(&self) -> &[Level] {
        &self.levels
    }

    /// Starts a grid with the values of the coarser ones.
    fn continue_from_coarse(&self, level: &mut Level, number: usize) {
        let mut memory = HashMap::new();
        for (block, values) in level
            .blocks
            .iter()
            .zip(level.values.as_chunks_mut::<BLOCK>().0)
        {
            // Only values next to this block can be needed again.
            memory.clear();
            let [x, y, z] = block.map(|index| index * SIDE as i32);
            for (index, value) in values.iter_mut().enumerate() {
                let [i, j, k] = [index / (SIDE * SIDE), index / SIDE % SIDE, index % SIDE];
                let node = [x + i as i32, y + j as i32, z + k as i32];
                *value = self.between(number, node, &mut memory);
            }
        }
    }

    /// The value at a node of a grid, which may be missing there.
    pub fn value(&self, level: usize, node: Node, memory: &mut Memory) -> f32 {
        let found = self.levels[level].index(node);
        if let Some(index) = found {
            return self.levels[level].values[index];
        }
        if level == 0 {
            return EMPTY;
        }
        if let Some(value) = memory.get(&(level, node)) {
            return *value;
        }
        let value = self.between(level, node, memory);
        memory.insert((level, node), value);
        value
    }

    /// The mean of the nodes of the next coarser grid around a node.
    fn between(&self, level: usize, node: Node, memory: &mut Memory) -> f32 {
        let low = node.map(|index| index >> 1);
        let odd = node.map(|index| index & 1);
        let (mut sum, mut count) = (0.0_f32, 0.0_f32);
        for x in 0..=odd[0] {
            for y in 0..=odd[1] {
                for z in 0..=odd[2] {
                    let node = [low[0] + x, low[1] + y, low[2] + z];
                    sum += self.value(level - 1, node, memory);
                    count += 1.0;
                }
            }
        }
        sum / count
    }

    pub fn place(&self, level: usize, node: Node) -> Point3 {
        let [x, y, z] = node.map(f64::from);
        self.origin + Vec3::new(x, y, z) * self.levels[level].step
    }

    /// The value at a sample, and the gradient in mm⁻¹, on the finest grid.
    pub fn at(&self, point: Point3, memory: &mut Memory) -> (f64, Vec3) {
        let level = self.levels.len() - 1;
        let step = self.levels[level].step;
        let (node, [x, y, z]) = cell((point - self.origin) / step);
        let v: [f64; 8] = std::array::from_fn(|corner| {
            let corner = corner as i32;
            let node = [
                node[0] + (corner >> 2),
                node[1] + (corner >> 1 & 1),
                node[2] + (corner & 1),
            ];
            f64::from(self.value(level, node, memory))
        });
        let mix = |a: f64, b: f64, t: f64| a + (b - a) * t;
        let face =
            |a: f64, b: f64, c: f64, d: f64, s: f64, t: f64| mix(mix(a, b, t), mix(c, d, t), s);
        let low = face(v[0], v[1], v[2], v[3], y, z);
        let high = face(v[4], v[5], v[6], v[7], y, z);
        let gradient = Vec3::new(
            high - low,
            face(v[2] - v[0], v[3] - v[1], v[6] - v[4], v[7] - v[5], x, z),
            face(v[1] - v[0], v[3] - v[2], v[5] - v[4], v[7] - v[6], x, y),
        );
        (mix(low, high, x), gradient / step)
    }

    /// The value and the gradient in mm⁻¹ of a smooth function through the values of the finest grid:
    /// a quadratic B-spline. The function of [`at`](Self::at) has bends at the faces of the cells, which
    /// would be visible as a pattern on the surface.
    ///
    /// # References
    ///
    /// - [B-spline](https://en.wikipedia.org/wiki/B-spline)
    pub fn smooth(&self, point: Point3, memory: &mut Memory) -> (f64, Vec3) {
        let level = self.levels.len() - 1;
        let step = self.levels[level].step;
        let place = (point - self.origin) / step;
        // The weights and their derivatives.
        let parts = [place.x, place.y, place.z].map(|place| {
            let (first, weights) = spline(place);
            let f = place - f64::from(first + 1);
            (first, weights, [f - 0.5, -2.0 * f, f + 0.5])
        });
        let [x, y, z] = &parts;
        let (mut value, mut gradient) = (0.0, Vec3::ZERO);
        for i in 0..3 {
            for j in 0..3 {
                for k in 0..3 {
                    let node = [x.0 + i as i32, y.0 + j as i32, z.0 + k as i32];
                    let here = f64::from(self.value(level, node, memory));
                    value += x.1[i] * y.1[j] * z.1[k] * here;
                    gradient += Vec3::new(
                        x.2[i] * y.1[j] * z.1[k],
                        x.1[i] * y.2[j] * z.1[k],
                        x.1[i] * y.1[j] * z.2[k],
                    ) * here;
                }
            }
        }
        (value, gradient / step)
    }

    /// The mean value at the samples.
    fn mean(&self, samples: &[Sample]) -> f32 {
        let mut memory = HashMap::new();
        let (mut sum, mut weight) = (0.0, 0.0);
        for sample in samples {
            memory.clear();
            sum += sample.area * self.smooth(sample.point, &mut memory).0;
            weight += sample.area;
        }
        (sum / weight) as f32
    }
}

/// Values between nodes that were already calculated.
pub type Memory = HashMap<(usize, Node), f32>;

/// The cell of a place, and where it is inside, from 0 to 1.
fn cell(place: Vec3) -> (Node, [f64; 3]) {
    let place = [place.x, place.y, place.z];
    let first = place.map(f64::floor);
    (
        first.map(|index| index as i32),
        std::array::from_fn(|i| place[i] - first[i]),
    )
}

impl Level {
    /// Solves the equation on this grid. The nodes on its border keep their values.
    ///
    /// The previous grid gives a good start, and no node is far from the border, so the method of
    /// conjugate gradients needs few steps without a multigrid method.
    ///
    /// # References
    ///
    /// - M. R. Hestenes, E. Stiefel (1952), *Methods of conjugate gradients for solving linear
    ///   systems*, [doi:10.6028/jres.049.044](https://doi.org/10.6028/jres.049.044)
    /// - [Conjugate gradient method](https://en.wikipedia.org/wiki/Conjugate_gradient_method)
    fn solve(
        &mut self,
        samples: &[Sample],
        origin: Point3,
        report: &mut dyn FnMut(f64) -> Result<(), Stopped>,
    ) -> Result<(), Stopped> {
        const MOST_STEPS: usize = 150;
        /// The part of the first error that may remain.
        const ENOUGH: f64 = 1e-3;
        let size = self.values.len();
        let (mut right, pulls, mut diagonal) = self.assemble(samples, origin);
        let free: Vec<[bool; 8]> = (0..self.blocks.len())
            .map(|block| self.free(block))
            .collect();
        let is_free = |index: usize| {
            let [i, j, k] = [
                index / (SIDE * SIDE) % SIDE,
                index / SIDE % SIDE,
                index % SIDE,
            ];
            let firsts = usize::from(i == 0) | usize::from(j == 0) << 1 | usize::from(k == 0) << 2;
            free[index / BLOCK][firsts]
        };
        let neighbours = self.neighbours();
        let mut product = vec![0.0_f32; size];
        multiply(&self.values, &neighbours, &pulls, &mut product);
        for (index, ((right, product), diagonal)) in right
            .iter_mut()
            .zip(&product)
            .zip(&mut diagonal)
            .enumerate()
        {
            // From here on, it is what is still missing. The inverse of zero marks the border.
            let is_free = is_free(index);
            *right = if is_free { *right - product } else { 0.0 };
            *diagonal = if is_free { 1.0 / *diagonal } else { 0.0 };
        }
        let mut rest = right;
        let mut way: Vec<f32> = rest.iter().zip(&diagonal).map(|(r, d)| r * d).collect();
        let mut error = dot(&rest, &way);
        let enough = error * ENOUGH * ENOUGH;
        for step in 0..MOST_STEPS {
            if error <= enough || error <= 0.0 {
                break;
            }
            report(step as f64 / MOST_STEPS as f64)?;
            multiply(&way, &neighbours, &pulls, &mut product);
            for (product, diagonal) in product.iter_mut().zip(&diagonal) {
                if *diagonal == 0.0 {
                    *product = 0.0;
                }
            }
            let length = (error / dot(&way, &product)) as f32;
            for (value, way) in self.values.iter_mut().zip(&way) {
                *value += length * way;
            }
            for (rest, product) in rest.iter_mut().zip(&product) {
                *rest -= length * product;
            }
            let scaled = rest.iter().zip(&diagonal);
            let next: f64 = scaled.map(|(r, d)| f64::from(*r) * f64::from(r * d)).sum();
            let keep = (next / error) as f32;
            for ((way, rest), diagonal) in way.iter_mut().zip(&rest).zip(&diagonal) {
                *way = rest * diagonal + keep * *way;
            }
            error = next;
        }
        Ok(())
    }

    /// The right side of the equations, what the samples add to their left side, and its diagonal.
    fn assemble(&self, samples: &[Sample], origin: Point3) -> (Vec<f32>, Vec<Pull>, Vec<f32>) {
        let mut right = vec![0.0_f32; self.values.len()];
        let mut diagonal = vec![6.0_f32; self.values.len()];
        let mut pulls = Vec::with_capacity(samples.len());
        let square = self.step * self.step;
        for sample in samples {
            let place = (sample.point - origin) / self.step;
            let place = [place.x, place.y, place.z];
            // Into the object, where the function is larger.
            let jump = sample.normal * (-sample.area / square);
            let jump = [jump.x, jump.y, jump.z];
            for (axis, jump) in jump.into_iter().enumerate() {
                // The jumps along an axis are in the middle between two nodes.
                let mut parts = [(0, [0.0; 4]); 3];
                for (other, part) in parts.iter_mut().enumerate() {
                    let shift = if other == axis { 0.5 } else { 0.0 };
                    let (first, [a, b, c]) = spline(place[other] - shift);
                    // Each one is taken from the node before it, and given to the one after it.
                    let weights = if other == axis {
                        [-a, a - b, b - c, c]
                    } else {
                        [a, b, c, 0.0]
                    };
                    *part = (first, weights);
                }
                for (x, wx) in (parts[0].0..).zip(parts[0].1) {
                    for (y, wy) in (parts[1].0..).zip(parts[1].1) {
                        for (z, wz) in (parts[2].0..).zip(parts[2].1) {
                            let weight = wx * wy * wz * jump;
                            if weight != 0.0
                                && let Some(index) = self.index([x, y, z])
                            {
                                right[index] += weight as f32;
                            }
                        }
                    }
                }
            }
            if let Some(pull) = self.pull(sample, place, square) {
                for (node, weight) in pull.nodes.iter().zip(pull.weights) {
                    diagonal[*node as usize] += pull.strength * weight * weight;
                }
                pulls.push(pull);
            }
        }
        (right, pulls, diagonal)
    }

    fn pull(&self, sample: &Sample, [x, y, z]: [f64; 3], square: f64) -> Option<Pull> {
        let (node, [x, y, z]) = cell(Vec3::new(x, y, z));
        let mut nodes = [0; 8];
        let mut weights = [0.0; 8];
        for corner in 0..8 {
            let far = [corner >> 2, corner >> 1 & 1, corner & 1];
            let at = std::array::from_fn(|axis| node[axis] + far[axis] as i32);
            nodes[corner] = self.index(at)? as u32;
            let part = |far: usize, t: f64| if far == 1 { t } else { 1.0 - t };
            weights[corner] = (part(far[0], x) * part(far[1], y) * part(far[2], z)) as f32;
        }
        Some(Pull {
            nodes,
            weights,
            strength: (SCREENING * sample.area / square) as f32,
        })
    }

    /// The blocks before and after each one along the three axes.
    fn neighbours(&self) -> Vec<[u32; 6]> {
        let blocks = self.blocks.iter().map(|&[x, y, z]| {
            let around = [
                [x - 1, y, z],
                [x + 1, y, z],
                [x, y - 1, z],
                [x, y + 1, z],
                [x, y, z - 1],
                [x, y, z + 1],
            ];
            around.map(|block| self.place(block).map_or(NONE, |place| place as u32))
        });
        blocks.collect()
    }
}

fn dot(a: &[f32], b: &[f32]) -> f64 {
    let products = a.iter().zip(b).map(|(a, b)| f64::from(*a) * f64::from(*b));
    products.sum()
}

/// The left side of the equations. It is only right for nodes that are not on the border.
fn multiply(values: &[f32], neighbours: &[[u32; 6]], pulls: &[Pull], product: &mut [f32]) {
    const ACROSS: [usize; 3] = [SIDE * SIDE, SIDE, 1];
    let (values_of, _) = values.as_chunks::<BLOCK>();
    let (products, _) = product.as_chunks_mut::<BLOCK>();
    for ((here, product), neighbours) in values_of.iter().zip(products).zip(neighbours) {
        for (product, value) in product.iter_mut().zip(here) {
            *product = 6.0 * value;
        }
        for (axis, across) in ACROSS.into_iter().enumerate() {
            let [before, after] = [neighbours[2 * axis], neighbours[2 * axis + 1]];
            let is_first = |index: usize| (index / across).is_multiple_of(SIDE);
            // Inside the block.
            for index in across..BLOCK {
                if !is_first(index) {
                    product[index] -= here[index - across];
                    product[index - across] -= here[index];
                }
            }
            // Between blocks.
            let far = (SIDE - 1) * across;
            for index in (0..BLOCK).filter(|index| is_first(*index)) {
                if before != NONE {
                    product[index] -= values_of[before as usize][index + far];
                }
                if after != NONE {
                    product[index + far] -= values_of[after as usize][index];
                }
            }
        }
    }
    for pull in pulls {
        let nodes = pull.nodes.iter().zip(pull.weights);
        let value: f32 = nodes
            .map(|(node, weight)| values[*node as usize] * weight)
            .sum();
        for (node, weight) in pull.nodes.iter().zip(pull.weights) {
            product[*node as usize] += pull.strength * value * weight;
        }
    }
}

//! The surface where a [`Field`] has its middle value, as triangles.

use std::collections::HashMap;

use slicerin_kernel::Point3;

use crate::field::{Field, Memory, Node};

/// Corners and triangles, counter-clockwise when seen from outside.
#[derive(Debug, Default)]
pub struct Surface {
    pub points: Vec<Point3>,
    pub triangles: Vec<[u32; 3]>,
}

/// Follows the surface through the cells of the finest grid.
///
/// Each cell is divided into six tetrahedra around its diagonal, and each of them has at most two
/// triangles. There are no ambiguous cases, and a node has the same value for all cells around it, so
/// the surface is closed. Dual methods give better triangles, but need more care to be closed, and
/// the triangles are simplified afterwards anyway.
///
/// # References
///
/// - [Marching tetrahedra](https://en.wikipedia.org/wiki/Marching_tetrahedra)
/// - W. E. Lorensen, H. E. Cline (1987), *Marching cubes: a high resolution 3D surface
///   construction algorithm*, [doi:10.1145/37401.37422](https://doi.org/10.1145/37401.37422)
pub fn surface(field: &Field) -> Surface {
    let mut walk = Walk {
        field,
        finest: field.levels().len() - 1,
        memory: HashMap::new(),
        crossings: HashMap::new(),
        surface: Surface::default(),
    };
    for (number, level) in field.levels().iter().enumerate() {
        for block in level.active_blocks() {
            for cell in 0..512 {
                let inside = [cell >> 6, cell >> 3 & 7, cell & 7];
                let node = std::array::from_fn(|axis| block[axis] * 8 + inside[axis]);
                walk.visit(number, node);
            }
        }
    }
    walk.surface
}

struct Walk<'a> {
    field: &'a Field,
    finest: usize,
    memory: Memory,
    /// The corner of the surface between two nodes.
    crossings: HashMap<[Node; 2], u32>,
    surface: Surface,
}

impl Walk<'_> {
    /// Visits a cell, unless a finer grid covers it.
    fn visit(&mut self, level: usize, node: Node) {
        if level < self.finest {
            let block = node.map(|index| index >> 2);
            if self.field.levels()[level + 1].is_active(block) {
                return;
            }
        }
        self.divide(level, node);
    }

    fn divide(&mut self, level: usize, node: Node) {
        let mut values = [0.0; 8];
        for (corner, value) in values.iter_mut().enumerate() {
            *value = self
                .field
                .value(level, corner_of(node, corner), &mut self.memory);
        }
        // The function between the corners is a mean of them, so it cannot reach further.
        let is_inside = values.map(|value| value > self.field.surface);
        if is_inside.iter().all(|inside| *inside == is_inside[0]) {
            return;
        }
        if level == self.finest {
            self.march(node, values);
            return;
        }
        for corner in 0..8 {
            self.divide(level + 1, corner_of(node.map(|index| 2 * index), corner));
        }
    }

    fn march(&mut self, node: Node, values: [f32; 8]) {
        /// The corners of the cell on the ways along its edges to the opposite corner. Seen from the
        /// first one, the other three run in the same direction.
        const TETRAHEDRA: [[usize; 4]; 6] = [
            [0, 4, 6, 7],
            [0, 2, 3, 7],
            [0, 1, 5, 7],
            [0, 4, 7, 5],
            [0, 1, 7, 3],
            [0, 2, 7, 6],
        ];
        for corners in TETRAHEDRA {
            let ends = corners.map(|corner| (corner_of(node, corner), values[corner]));
            let mask = (0..4)
                .filter(|&i| ends[i].1 > self.field.surface)
                .fold(0, |mask, i| mask | 1 << i);
            // The edges with a crossing, with the material on the back of the triangles.
            let faces: &[[[usize; 2]; 3]] = match mask {
                0b0001 => &[[[0, 1], [0, 2], [0, 3]]],
                0b0010 => &[[[1, 0], [1, 3], [1, 2]]],
                0b0100 => &[[[2, 0], [2, 1], [2, 3]]],
                0b1000 => &[[[3, 0], [3, 2], [3, 1]]],
                0b1110 => &[[[0, 1], [0, 3], [0, 2]]],
                0b1101 => &[[[1, 0], [1, 2], [1, 3]]],
                0b1011 => &[[[2, 0], [2, 3], [2, 1]]],
                0b0111 => &[[[3, 0], [3, 1], [3, 2]]],
                0b0011 => &[[[0, 2], [0, 3], [1, 3]], [[0, 2], [1, 3], [1, 2]]],
                0b1100 => &[[[0, 2], [1, 3], [0, 3]], [[0, 2], [1, 2], [1, 3]]],
                0b0101 => &[[[0, 1], [2, 3], [0, 3]], [[0, 1], [2, 1], [2, 3]]],
                0b1010 => &[[[0, 1], [0, 3], [2, 3]], [[0, 1], [2, 3], [2, 1]]],
                0b1001 => &[[[0, 1], [0, 2], [3, 2]], [[0, 1], [3, 2], [3, 1]]],
                0b0110 => &[[[0, 1], [3, 2], [0, 2]], [[0, 1], [3, 1], [3, 2]]],
                _ => continue,
            };
            for face in faces {
                let triangle = face.map(|[a, b]| self.crossing(ends[a], ends[b]));
                self.surface.triangles.push(triangle);
            }
        }
    }

    /// Moves a corner to where the smooth function has the middle value, at most half a cell.
    ///
    /// # References
    ///
    /// - [Newton's method](https://en.wikipedia.org/wiki/Newton%27s_method)
    fn settle(&mut self, start: Point3) -> Point3 {
        const STEPS: usize = 2;
        let farthest = self.field.levels()[self.finest].step / 2.0;
        let mut point = start;
        for _ in 0..STEPS {
            let (value, gradient) = self.field.smooth(point, &mut self.memory);
            let slope = gradient.norm_squared();
            if slope <= 0.0 {
                return start;
            }
            point += gradient * ((f64::from(self.field.surface) - value) / slope);
            // Where the function is almost flat, this method does not work.
            if point.distance(start).is_nan() || point.distance(start) > farthest {
                return start;
            }
        }
        point
    }

    /// The corner between two nodes, in proportion to their values.
    ///
    /// It keeps a small distance from both, because corners in the same place would become one and
    /// leave edges with four triangles.
    fn crossing(&mut self, mut a: (Node, f32), mut b: (Node, f32)) -> u32 {
        const APART: f64 = 0.02;
        if a.0 > b.0 {
            std::mem::swap(&mut a, &mut b);
        }
        let next = self.surface.points.len() as u32;
        let number = *self.crossings.entry([a.0, b.0]).or_insert(next);
        if number == next {
            let (low, high) = (f64::from(a.1), f64::from(b.1));
            let part = (f64::from(self.field.surface) - low) / (high - low);
            let [start, end] = [a.0, b.0].map(|node| self.field.place(self.finest, node));
            let part = part.clamp(APART, 1.0 - APART);
            let point = self.settle(start.lerp(end, part));
            self.surface.points.push(point);
        }
        number
    }
}

fn corner_of([x, y, z]: Node, corner: usize) -> Node {
    let corner = corner as i32;
    [x + (corner >> 2), y + (corner >> 1 & 1), z + (corner & 1)]
}

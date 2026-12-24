//! Lattices: solids given by a function, for light infill and porous parts.
//!
//! 1. Space is divided into cubes, and each cube into six tetrahedra around one of its
//!    diagonals. The function is evaluated at their corners.
//! 2. Where its sign changes along an edge, the crossing is found by halving. Each tetrahedron
//!    then has one or two triangles, whose corners are shared with its neighbours.
//!
//! Unlike marching cubes, there are no ambiguous cases, so the surface is always closed.
//!
//! # References
//!
//! - [Marching tetrahedra](https://en.wikipedia.org/wiki/Marching_tetrahedra)
//! - W. E. Lorensen and H. E. Cline (1987), *Marching cubes: a high resolution 3D surface
//!   construction algorithm*, [doi:10.1145/37401.37422](https://doi.org/10.1145/37401.37422)

use std::collections::HashMap;
use std::f64::consts::TAU;

use crate::geometry::{Solid, SolidError};
use crate::primitives::{Bounds3, Point3, Tolerance, Vec3};

/// Largest number of cubes. More would need too much memory in a browser.
const MAX_CUBES: f64 = 8e6;

/// The surface that a lattice follows. All of them repeat along the three axes and have no
/// overhangs that need supports over large areas.
///
/// # References
///
/// - [Triply periodic minimal surface](https://en.wikipedia.org/wiki/Triply_periodic_minimal_surface)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LatticeKind {
    /// Smooth channels without straight lines.
    ///
    /// # References
    ///
    /// - [Gyroid](https://en.wikipedia.org/wiki/Gyroid)
    Gyroid,
    /// Straight channels along the three axes.
    ///
    /// # References
    ///
    /// - [Schwarz minimal surface](https://en.wikipedia.org/wiki/Schwarz_minimal_surface)
    Primitive,
}

/// Walls that follow a periodic surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lattice {
    /// The surface in the middle of the walls.
    pub kind: LatticeKind,
    /// Distance after which it repeats, in mm.
    pub cell: f64,
    /// How much of the space the walls fill, between 0 and 1.
    pub density: f64,
}

/// A solid that approximates another one.
#[derive(Debug, Clone, PartialEq)]
pub struct Approximated {
    /// The solid.
    pub solid: Solid,
    /// Certified bound of the distance from its surface to the exact one, in mm. Walls
    /// thinner than the divisions of space may be missing.
    pub error: f64,
}

impl LatticeKind {
    /// The function that is zero on the surface, for a period of one turn, and its gradient.
    fn evaluate(self, p: Vec3) -> (f64, Vec3) {
        let ((sx, cx), (sy, cy)) = (libm::sincos(p.x), libm::sincos(p.y));
        let (sz, cz) = libm::sincos(p.z);
        match self {
            Self::Gyroid => (
                sx * cy + sy * cz + sz * cx,
                Vec3::new(cx * cy - sz * sx, cy * cz - sx * sy, cz * cx - sy * sz),
            ),
            Self::Primitive => (cx + cy + cz, Vec3::new(-sx, -sy, -sz)),
        }
    }

    /// Bound of the second derivative of the function in any direction: the largest sum of the
    /// absolute values in a row of the matrix of second derivatives. For the gyroid it is made
    /// of two pairs such as `|sin x cos y| + |cos x sin y|`, which are at most one.
    ///
    /// # References
    ///
    /// - [Gershgorin circle theorem](https://en.wikipedia.org/wiki/Gershgorin_circle_theorem)
    fn curvature(self) -> f64 {
        match self {
            Self::Gyroid => 2.0,
            Self::Primitive => 1.0,
        }
    }

    /// The value that the function reaches, up to its sign, in a share of the space.
    fn level(self, density: f64) -> f64 {
        const SAMPLES: u32 = 32;
        let place = |i: u32| TAU * (f64::from(i) + 0.5) / f64::from(SAMPLES);
        let mut values = Vec::with_capacity(SAMPLES.pow(3) as usize);
        for i in 0..SAMPLES {
            for j in 0..SAMPLES {
                for k in 0..SAMPLES {
                    let point = Vec3::new(place(i), place(j), place(k));
                    values.push(self.evaluate(point).0.abs());
                }
            }
        }
        values.sort_unstable_by(f64::total_cmp);
        values[((density * values.len() as f64) as usize).min(values.len() - 1)]
    }
}

impl Solid {
    /// The part of the solid that the walls of a lattice fill.
    ///
    /// The walls are at most `accuracy` mm away from the exact ones, and the number of
    /// triangles grows with the inverse of it. The surface of the solid must be closed.
    pub fn filled(
        &self,
        lattice: &Lattice,
        accuracy: f64,
        tolerance: &Tolerance,
    ) -> Result<Approximated, SolidError> {
        tolerance.validate()?;
        let is_valid = lattice.cell > tolerance.fit
            && lattice.cell.is_finite()
            && lattice.density > 0.0
            && lattice.density < 1.0
            && accuracy > tolerance.grid;
        if !is_valid {
            return Err(SolidError::Lattice);
        }
        let mut divisions = 8.0;
        loop {
            let mut walls = Walls::new(lattice, self.bounds(), lattice.cell / divisions)?;
            walls.march();
            if walls.error <= accuracy {
                let error = walls.error;
                let walls = Self::from_triangles(&walls.surface, tolerance)?.solid;
                let solid = self.intersection(&walls, tolerance)?;
                return Ok(Approximated { solid, error });
            }
            divisions *= 1.25;
        }
    }
}

struct Walls<'a> {
    lattice: &'a Lattice,
    level: f64,
    /// The first corner of the grid, the side of its cubes and their number along each axis.
    origin: Point3,
    step: f64,
    size: [usize; 3],
    values: Vec<f64>,
    crossings: HashMap<[u32; 2], Point3>,
    surface: Vec<[Point3; 3]>,
    error: f64,
}

impl<'a> Walls<'a> {
    fn new(lattice: &'a Lattice, bounds: Bounds3, step: f64) -> Result<Self, SolidError> {
        // Two cubes more on each side: the outermost corners are empty, to close the surface.
        let size = bounds.size();
        let count = [size.x, size.y, size.z].map(|size| (size / step).ceil() + 4.0);
        if count.iter().product::<f64>() > MAX_CUBES {
            return Err(SolidError::TooFine);
        }
        let size = count.map(|count| count as usize);
        let mut walls = Self {
            lattice,
            level: lattice.kind.level(lattice.density),
            origin: bounds.min() - Vec3::new(2.0, 2.0, 2.0) * step,
            step,
            size,
            values: Vec::new(),
            crossings: HashMap::new(),
            surface: Vec::new(),
            error: 0.0,
        };
        for i in 0..=size[0] {
            for j in 0..=size[1] {
                for k in 0..=size[2] {
                    let is_outermost = [i, j, k].iter().zip(size).any(|(&i, n)| i == 0 || i == n);
                    let value = if is_outermost {
                        f64::INFINITY
                    } else {
                        walls.value(walls.place([i, j, k]))
                    };
                    walls.values.push(value);
                }
            }
        }
        Ok(walls)
    }

    fn place(&self, [i, j, k]: [usize; 3]) -> Point3 {
        self.origin + Vec3::new(i as f64, j as f64, k as f64) * self.step
    }

    /// Negative inside the walls.
    fn value(&self, point: Point3) -> f64 {
        let place = (point - Point3::ORIGIN) * (TAU / self.lattice.cell);
        self.lattice.kind.evaluate(place).0.abs() - self.level
    }

    fn march(&mut self) {
        /// The corners of a cube on the ways along its edges to the opposite corner.
        const WAYS: [[usize; 3]; 6] = [
            [0, 1, 2],
            [1, 2, 0],
            [2, 0, 1],
            [0, 2, 1],
            [2, 1, 0],
            [1, 0, 2],
        ];
        for i in 0..self.size[0] {
            for j in 0..self.size[1] {
                for k in 0..self.size[2] {
                    for (way, axes) in WAYS.into_iter().enumerate() {
                        let mut corner = [i, j, k];
                        let mut corners = [corner; 4];
                        for (step, axis) in axes.into_iter().enumerate() {
                            corner[axis] += 1;
                            corners[step + 1] = corner;
                        }
                        if way >= 3 {
                            corners.swap(2, 3); // The mirrored ones, for the same direction.
                        }
                        self.visit(corners);
                    }
                }
            }
        }
    }

    /// Adds the triangles of a tetrahedron, whose last three corners run counter-clockwise when
    /// seen from the outside.
    fn visit(&mut self, corners: [[usize; 3]; 4]) {
        let [_, columns, rows] = self.size.map(|size| size + 1);
        let numbers = corners.map(|[i, j, k]| ((i * columns + j) * rows + k) as u32);
        let is_inside = numbers.map(|number| self.values[number as usize] < 0.0);
        let mask = (0..4)
            .filter(|&i| is_inside[i])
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
            _ => return,
        };
        let is_border = numbers
            .iter()
            .any(|&n| self.values[n as usize].is_infinite());
        for face in faces {
            let triangle = face
                .map(|[a, b]| self.crossing([numbers[a], numbers[b]], [corners[a], corners[b]]));
            self.surface.push(triangle);
            if !is_border {
                self.error = self.error.max(self.distance(triangle));
            }
        }
    }

    /// Where the sign changes along an edge.
    ///
    /// # References
    ///
    /// - [Bisection method](https://en.wikipedia.org/wiki/Bisection_method)
    fn crossing(&mut self, numbers: [u32; 2], corners: [[usize; 3]; 2]) -> Point3 {
        let is_sorted = numbers[0] < numbers[1];
        let key = if is_sorted {
            numbers
        } else {
            [numbers[1], numbers[0]]
        };
        if let Some(point) = self.crossings.get(&key) {
            return *point;
        }
        let [mut inside, mut outside] = corners.map(|corner| self.place(corner));
        if self.values[numbers[0] as usize] >= 0.0 {
            std::mem::swap(&mut inside, &mut outside);
        }
        let mut point = inside.midpoint(outside);
        if key
            .iter()
            .all(|&number| self.values[number as usize].is_finite())
        {
            for _ in 0..40 {
                if self.value(point) < 0.0 {
                    inside = point;
                } else {
                    outside = point;
                }
                point = inside.midpoint(outside);
            }
        }
        self.crossings.insert(key, point);
        point
    }

    /// Bound of the distance from a triangle, whose corners are on the exact surface, to it.
    ///
    /// Every point of the triangle is at most `r = d / √3` from a corner, where `d` is its
    /// longest side. A function whose second derivatives are at most `m`, and which is zero at the
    /// corners, is at most `m r² / 2` in between. From there it reaches zero within the distance
    /// `e` if its gradient, which changes by at most `m` per mm, stays large enough.
    ///
    /// # References
    ///
    /// - [Jung's theorem](https://en.wikipedia.org/wiki/Jung%27s_theorem)
    /// - S. Waldron (1998), *The error in linear interpolation at the vertices of a simplex*,
    ///   [doi:10.1137/S0036142996313154](https://doi.org/10.1137/S0036142996313154)
    fn distance(&self, [a, b, c]: [Point3; 3]) -> f64 {
        let scale = TAU / self.lattice.cell;
        let bend = self.lattice.kind.curvature() * scale * scale;
        let side = a.distance(b).max(b.distance(c)).max(c.distance(a));
        let radius = side / 3.0_f64.sqrt();
        let value = bend * radius * radius / 2.0;
        let slopes = [a, b, c].map(|corner| {
            let (_, gradient) = self
                .lattice
                .kind
                .evaluate((corner - Point3::ORIGIN) * scale);
            gradient.norm() * scale
        });
        // Up to half a radius further than the triangle, which must be enough.
        let slope = slopes[0].min(slopes[1]).min(slopes[2]) - bend * 1.5 * radius;
        if slope <= 0.0 || value / slope > radius / 2.0 {
            return f64::INFINITY;
        }
        value / slope
    }
}

//! Patterns on surfaces.

use std::f64::consts::TAU;

use slicerin_kernel::{Bounds3, Point3, Vec3};

use super::TextureName;

/// Which surfaces get a pattern, and how it lies on them.
pub(super) enum Side {
    /// Those that look to a direction.
    Facing {
        normal: Vec3,
        across: Vec3,
        up: Vec3,
    },
    /// Those around an axis. `count` is how often the pattern repeats in a turn.
    Around {
        center: Point3,
        axis: Vec3,
        across: Vec3,
        count: f64,
    },
}

/// A pattern of some size and height.
pub(super) struct Texture {
    pub pattern: TextureName,
    pub size: f64,
    pub depth: f64,
    pub side: Side,
    pub within: Option<Bounds3>,
}

/// From 1 at whole numbers to 0 half-way between them.
fn tent(x: f64) -> f64 {
    let part = x - x.floor();
    (2.0 * part - 1.0).abs()
}

impl Texture {
    /// How many triangles a repetition needs.
    pub fn step(&self) -> f64 {
        match self.pattern {
            TextureName::Rough => self.size / 2.0,
            _ => self.size / 8.0,
        }
    }

    /// From 0 at the border of the box to 1 as far inside as the pattern is high. A step there would
    /// be a sharp ledge without support. Only borders that cross the surface count.
    fn share(&self, point: Point3, normal: Vec3) -> f64 {
        let Some(within) = self.within else {
            return 1.0;
        };
        let (from, to) = (point - within.min(), within.max() - point);
        let axes = [
            (normal.x, from.x.min(to.x)),
            (normal.y, from.y.min(to.y)),
            (normal.z, from.z.min(to.z)),
        ];
        let crossing = axes
            .into_iter()
            .filter(|(direction, _)| direction.abs() < 0.7);
        let inside = crossing
            .map(|(_, inside)| inside)
            .fold(f64::INFINITY, f64::min);
        (inside / self.depth.abs().max(1e-9)).clamp(0.0, 1.0)
    }

    /// The height of the pattern at a place where the surface has some direction.
    pub fn height(&self, point: Point3, normal: Vec3) -> f64 {
        // The place in repetitions.
        let place = match self.side {
            Side::Facing {
                normal: wanted,
                across,
                up,
            } => {
                let offset = point - Point3::ORIGIN;
                let is_there = normal.dot(wanted) > std::f64::consts::FRAC_1_SQRT_2;
                is_there.then(|| [offset.dot(across), offset.dot(up)].map(|x| x / self.size))
            }
            Side::Around {
                center,
                axis,
                across,
                count,
            } => {
                let offset = point - center;
                let height = offset.dot(axis);
                let radial = offset - axis * height;
                let is_there = radial.dot(normal) > 0.5 * radial.norm();
                is_there.then(|| {
                    let other = axis.cross(across);
                    let angle = libm::atan2(radial.dot(other), radial.dot(across));
                    [angle / TAU * count, height / self.size]
                })
            }
        };
        let Some([u, v]) = place else {
            return 0.0;
        };
        self.depth
            * self.share(point, normal)
            * match self.pattern {
                TextureName::Ribs => 0.5 + 0.5 * libm::cos(TAU * u),
                TextureName::Diamonds => tent(u + v).min(tent(u - v)),
                TextureName::Bumps => {
                    let near = |x: f64| x - x.round();
                    let share = (near(u) * near(u) + near(v) * near(v)) / 0.16;
                    (1.0 - share).max(0.0).sqrt()
                }
                TextureName::Rough => noise(point, self.size),
            }
    }
}

/// Random values from 0 to 1 at the points of a grid, smoothly mixed in between.
///
/// # References
///
/// - [Value noise](https://en.wikipedia.org/wiki/Value_noise)
/// - [Smoothstep](https://en.wikipedia.org/wiki/Smoothstep)
fn noise(point: Point3, size: f64) -> f64 {
    let place = [point.x, point.y, point.z].map(|x| x / size);
    let cell = place.map(f64::floor);
    let share = [0, 1, 2].map(|i| {
        let part = place[i] - cell[i];
        part * part * (3.0 - 2.0 * part)
    });
    let mut sum = 0.0;
    for corner in 0..8_u32 {
        let mut weight = 1.0;
        let mut hash = 0xcbf2_9ce4_8422_2325_u64;
        for axis in 0..3 {
            let is_far = corner >> axis & 1 == 1;
            weight *= if is_far {
                share[axis]
            } else {
                1.0 - share[axis]
            };
            let number = cell[axis] as i64 + i64::from(is_far);
            hash = (hash ^ number as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            hash ^= hash >> 32;
        }
        sum += weight * (hash >> 32) as f64 / f64::from(u32::MAX);
    }
    sum
}

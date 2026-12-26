//! Taking the roughness off a surface.

use std::f64::consts::TAU;

use super::reshape::{Groups, Pieces, next};
use crate::geometry::{Solid, SolidError};
use crate::primitives::{Bounds3, Point3, Tolerance, Vec3};
use crate::topology::ends;

/// Triangles whose directions differ less than this, in radians, are in one plane.
const FLAT: f64 = 1e-3;
/// Sharp edges shorter than this many times the size of the details are roughness too.
const SHORTEST_EDGE: f64 = 4.0;
/// Steps of the solver. It needs some hundred for the finest meshes.
const MOST_STEPS: usize = 2000;
/// The solver ends when the error is about this part of the first one.
const ACCURACY: f64 = 1e-4;

/// Points that are connected like springs, to make them smooth.
struct Network {
    /// The neighbours of each point, with their weights. Both directions have the same weight.
    neighbours: Vec<Vec<(u32, f64)>>,
    /// How much of the surface or of the line belongs to each point.
    shares: Vec<f64>,
    /// Points that may move.
    is_free: Vec<bool>,
}

impl Network {
    fn new(is_free: Vec<bool>) -> Self {
        Self {
            neighbours: vec![Vec::new(); is_free.len()],
            shares: vec![0.0; is_free.len()],
            is_free,
        }
    }

    fn connect(&mut self, a: u32, b: u32, weight: f64) {
        self.neighbours[a as usize].push((b, weight));
        self.neighbours[b as usize].push((a, weight));
    }

    /// The Laplacian at a point, times its share.
    fn laplacian(&self, values: &[Vec3], point: usize) -> Vec3 {
        let own = values[point];
        let around = self.neighbours[point].iter();
        around.fold(Vec3::ZERO, |sum, &(other, weight)| {
            sum + (own - values[other as usize]) * weight
        })
    }

    /// Takes away what repeats after less than `wavelength` mm.
    ///
    /// The result `x` minimises `∫ |x − x₀|² + (λ/2π)⁴ |Δx|²`, so a wave with the length `l` keeps
    /// `1 / (1 + (λ/l)⁴)` of its height, as in a Butterworth filter. Unlike repeated averaging,
    /// which keeps `1 / (1 + (λ/l)²)`, this hardly shrinks what is large. The conjugate gradient
    /// method solves the linear equations.
    ///
    /// # References
    ///
    /// - M. Desbrun et al. (1999), *Implicit fairing of irregular meshes using diffusion and
    ///   curvature flow*, [doi:10.1145/311535.311576](https://doi.org/10.1145/311535.311576)
    /// - G. Taubin (1995), *A signal processing approach to fair surface design*,
    ///   [doi:10.1145/218380.218473](https://doi.org/10.1145/218380.218473)
    /// - [Butterworth filter](https://en.wikipedia.org/wiki/Butterworth_filter)
    /// - [Conjugate gradient method](https://en.wikipedia.org/wiki/Conjugate_gradient_method)
    fn smooth(&mut self, points: &mut [Point3], wavelength: f64) {
        // Needles have next to no area, and would make the equations hard to solve.
        let free: Vec<usize> = (0..points.len()).filter(|&p| self.is_free[p]).collect();
        let mean = free.iter().map(|&p| self.shares[p]).sum::<f64>() / free.len().max(1) as f64;
        for share in &mut self.shares {
            *share = share.max(0.1 * mean).max(f64::MIN_POSITIVE);
        }
        let square = (wavelength / TAU) * (wavelength / TAU);
        let strength = square * square;
        // A guess of the diagonal of the equations, which makes them easier.
        let scale = free.iter().map(|&point| {
            let around = &self.neighbours[point];
            let sum: f64 = around.iter().map(|(_, weight)| weight).sum();
            let others = around
                .iter()
                .filter(|(other, _)| self.is_free[*other as usize]);
            let others = others.map(|&(other, w)| w * w / self.shares[other as usize]);
            let stiffness = sum * sum / self.shares[point] + others.sum::<f64>();
            1.0 / (self.shares[point] + strength * stiffness)
        });
        let scale: Vec<f64> = scale.collect();
        // The lists have one entry for each free point, except for these two, which have all.
        let mut first = vec![Vec3::ZERO; points.len()];
        let mut values: Vec<Vec3> = points.iter().map(|&point| point - Point3::ORIGIN).collect();
        // The Laplacian of the Laplacian.
        let mut roughness = |values: &[Vec3]| -> Vec<Vec3> {
            for &point in &free {
                first[point] = self.laplacian(values, point) / self.shares[point];
            }
            let second = free.iter().map(|&point| self.laplacian(&first, point));
            second.collect()
        };
        let dot = |a: &[Vec3], b: &[Vec3]| -> f64 { a.iter().zip(b).map(|(a, b)| a.dot(*b)).sum() };
        let scaled = |values: &[Vec3]| -> Vec<Vec3> {
            values.iter().zip(&scale).map(|(v, s)| *v * *s).collect()
        };
        let rough = roughness(&values).into_iter();
        let mut rest: Vec<Vec3> = rough.map(|rough| -rough * strength).collect();
        let mut moves = vec![Vec3::ZERO; free.len()];
        let mut direction = scaled(&rest);
        let mut error = dot(&rest, &direction);
        let enough = error * ACCURACY * ACCURACY;
        values.fill(Vec3::ZERO);
        for _ in 0..MOST_STEPS {
            if error <= enough {
                break;
            }
            for (&point, direction) in free.iter().zip(&direction) {
                values[point] = *direction;
            }
            let applied = roughness(&values).into_iter().zip(&free);
            let applied = applied
                .map(|(rough, &point)| values[point] * self.shares[point] + rough * strength);
            let applied: Vec<Vec3> = applied.collect();
            let step = error / dot(&direction, &applied);
            for index in 0..free.len() {
                moves[index] += direction[index] * step;
                rest[index] -= applied[index] * step;
            }
            let ahead = scaled(&rest);
            let before = std::mem::replace(&mut error, dot(&rest, &ahead));
            for (direction, ahead) in direction.iter_mut().zip(&ahead) {
                *direction = *ahead + *direction * (error / before);
            }
        }
        for (&point, along) in free.iter().zip(moves) {
            points[point] += along;
        }
    }
}

impl Solid {
    /// The solid with a smoother surface: bumps and hollows narrower than about `size` mm
    /// disappear. One that is as wide as that loses half its height, and wide forms stay, so the
    /// part does not shrink.
    ///
    /// Flat faces wider than `size` stay flat, and long edges sharper than `sharp` radians stay
    /// sharp, but become smooth along their way. Short ones count as roughness. Only points in the
    /// box move, if there is one.
    ///
    /// The Laplacian of the mesh has the cotangents of the angles as weights, so the result hardly
    /// depends on how the surface is divided into triangles. Long triangles are divided first.
    ///
    /// # References
    ///
    /// - U. Pinkall and K. Polthier (1993), *Computing discrete minimal surfaces and their
    ///   conjugates*,
    ///   [doi:10.1080/10586458.1993.10504266](https://doi.org/10.1080/10586458.1993.10504266)
    /// - [Discrete Laplace operator](https://en.wikipedia.org/wiki/Discrete_Laplace_operator)
    pub fn smoothed(
        &self,
        size: f64,
        sharp: f64,
        within: Option<Bounds3>,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        tolerance.validate()?;
        if !self.is_closed() {
            return Err(SolidError::Open);
        }
        let size = size.max(tolerance.fit);
        let mut pieces = Pieces::new(&self.simplified(10.0 * tolerance.grid, tolerance)?);
        pieces.shorten(size, within)?;
        let fine = pieces.solid(tolerance)?;
        let mut pieces = Pieces::new(&fine);
        let sides = kept_edges(&fine, size, sharp);

        let is_inside = |point: &Point3| within.is_none_or(|within| within.contains(*point));
        let is_inside: Vec<bool> = pieces.points.iter().map(is_inside).collect();
        let mut around = vec![Vec::new(); pieces.points.len()];
        for &[a, b] in &sides {
            around[a as usize].push(b);
            around[b as usize].push(a);
        }
        // Along an edge everything can move, except for its corners. How much it turns is seen from
        // as far away as the size of the details, because a rough edge turns at every point.
        let far = |start: usize, first: u32| {
            let own = pieces.points[start];
            let (mut before, mut place) = (start as u32, first);
            while own.distance(pieces.points[place as usize]) < size && place as usize != start {
                let &[a, b] = around[place as usize].as_slice() else {
                    break;
                };
                (before, place) = (place, if a == before { b } else { a });
            }
            pieces.points[place as usize]
        };
        let is_along = |(point, others): (usize, &Vec<u32>)| {
            let &[before, after] = others.as_slice() else {
                return false;
            };
            let own = pieces.points[point];
            let turn = (own - far(point, before)).angle_to(far(point, after) - own);
            is_inside[point] && turn <= sharp
        };
        let mut edges = Network::new(around.iter().enumerate().map(is_along).collect());
        for &[a, b] in &sides {
            let length = pieces.points[a as usize].distance(pieces.points[b as usize]);
            edges.connect(a, b, 1.0 / length.max(tolerance.grid));
            edges.shares[a as usize] += length / 2.0;
            edges.shares[b as usize] += length / 2.0;
        }
        edges.smooth(&mut pieces.points, 2.0 * size);

        let is_free = around.iter().zip(&is_inside);
        let is_free = is_free.map(|(around, is_inside)| around.is_empty() && *is_inside);
        let mut surface = Network::new(is_free.collect());
        for &triangle in &pieces.triangles {
            for i in 0..3 {
                let [tip, a, b] = [0, 1, 2].map(|k| triangle[(i + k) % 3]);
                let [tip, p, q] = [tip, a, b].map(|v| fine.mesh().vertices()[v as usize]);
                let (u, v) = (p - tip, q - tip);
                let double = u.cross(v).norm();
                surface.shares[a as usize] += double / 6.0;
                // Obtuse and very narrow corners count as right and as narrow ones.
                let cotangent = u.dot(v) / double.max(f64::MIN_POSITIVE);
                surface.connect(a, b, cotangent.clamp(0.0, 10.0) / 2.0);
            }
        }
        surface.smooth(&mut pieces.points, 2.0 * size);
        pieces
            .solid(tolerance)?
            .simplified(tolerance.fit, tolerance)
    }
}

/// The sides of triangles that smoothing keeps: those of flat faces and sharp ones, if they are
/// long together.
fn kept_edges(solid: &Solid, size: f64, sharp: f64) -> Vec<[u32; 2]> {
    let mesh = solid.mesh();
    let triangles = mesh.triangles();
    let corners = mesh.corners();
    let doubles: Vec<Vec3> = corners.map(|[a, b, c]| (b - a).cross(c - a)).collect();
    let angle = |a: usize, b: usize| {
        let sides = [doubles[a], doubles[b]].map(Vec3::normalized);
        let [Some(a), Some(b)] = sides else {
            return 0.0;
        };
        a.angle_to(b)
    };
    let twins: Vec<Option<usize>> = (0..3 * triangles.len())
        .map(|half_edge| mesh.edges().twin(half_edge))
        .collect();
    let mut planes = Groups::new(triangles.len());
    for (half_edge, twin) in twins.iter().enumerate() {
        if let Some(twin) = twin.filter(|twin| angle(half_edge / 3, twin / 3) < FLAT) {
            planes.join(half_edge / 3, twin / 3);
        }
    }
    let mut areas = vec![0.0; triangles.len()];
    for (triangle, double) in doubles.iter().enumerate() {
        areas[planes.find(triangle)] += double.norm() / 2.0;
    }
    // A strip of a coarse cylinder is long, but no flat face of the form.
    let mut around = vec![0.0; triangles.len()];
    for (half_edge, twin) in twins.iter().enumerate() {
        let own = planes.find(half_edge / 3);
        if twin.is_none_or(|twin| planes.find(twin / 3) != own) {
            let [a, b] = [half_edge, next(half_edge)].map(|h| triangles[h / 3][h % 3]);
            let [a, b] = [a, b].map(|vertex| mesh.vertices()[vertex as usize]);
            around[own] += a.distance(b);
        }
    }
    let mut is_face = |triangle: usize| {
        let plane = planes.find(triangle);
        // For a long strip, twice the area divided by the length around is its width.
        2.0 * areas[plane] > size * around[plane]
    };
    let mut kept: Vec<[u32; 2]> = Vec::new();
    for (half_edge, twin) in twins.iter().enumerate() {
        let Some(twin) = twin.filter(|twin| half_edge < *twin) else {
            continue;
        };
        let (own, other) = (half_edge / 3, twin / 3);
        let angle = angle(own, other);
        if angle > sharp || angle >= FLAT && (is_face(own) || is_face(other)) {
            kept.push(ends(triangles, half_edge));
        }
    }
    let mut lines = Groups::new(mesh.vertices().len());
    for &[a, b] in &kept {
        lines.join(a as usize, b as usize);
    }
    let mut lengths = vec![0.0; mesh.vertices().len()];
    let length = |[a, b]: [u32; 2]| {
        let [a, b] = [a, b].map(|vertex| mesh.vertices()[vertex as usize]);
        a.distance(b)
    };
    for &side in &kept {
        lengths[lines.find(side[0] as usize)] += length(side);
    }
    kept.retain(|side| lengths[lines.find(side[0] as usize)] >= SHORTEST_EDGE * size);
    kept
}

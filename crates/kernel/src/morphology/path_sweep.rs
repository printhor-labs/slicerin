//! Areas that move along a path in space.

use std::f64::consts::TAU;

use super::swept_solid::{Profile, halves};
use crate::geometry::{Curve, Curve3, Region2, Solid, SolidError};
use crate::primitives::{Point2, Point3, Rotation3, Tolerance, Vec3};

/// How an area changes on its way along a path.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sweep {
    /// The direction that Y of the area points to at the start, as far as the path allows.
    pub up: Vec3,
    /// How much it turns about the path until the end, in radians.
    pub twist: f64,
    /// Its size at the end, compared with that at the start.
    pub end_scale: f64,
}

impl Default for Sweep {
    fn default() -> Self {
        Self {
            up: Vec3::Z,
            twist: 0.0,
            end_scale: 1.0,
        }
    }
}

/// A place where the area stops on its way.
struct Station {
    point: Point3,
    /// Distance from the start along the path.
    length: f64,
}

impl Solid {
    /// The solid that an area leaves behind when its origin moves along a path. The area stays
    /// perpendicular to the path and does not turn about it, except for the given twist.
    ///
    /// Each curve must start where the previous one ends. At a corner, both straight parts meet
    /// as in a mitre joint. A path that ends where it starts gives a closed ring, if the area
    /// neither twists nor changes its size. Curves are at most `fit` away from the exact ones.
    ///
    /// Among the frames that follow a curve, this one turns least about it. Between two straight
    /// pieces it is the smallest rotation from one direction to the other. Wang et al. show that
    /// this approximates the exact frame, and their method converges faster for coarse steps.
    ///
    /// # References
    ///
    /// - W. Wang et al. (2008), *Computation of rotation minimizing frames*,
    ///   [doi:10.1145/1330511.1330513](https://doi.org/10.1145/1330511.1330513)
    /// - [Parallel transport](https://en.wikipedia.org/wiki/Parallel_transport)
    /// - [Miter joint](https://en.wikipedia.org/wiki/Miter_joint)
    pub fn sweep(
        region: &Region2,
        path: &[Curve3],
        sweep: &Sweep,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        tolerance.validate()?;
        let profile = Profile::new(region, tolerance.fit / 2.0);
        let distances = profile.points.iter().map(|&p| (p - Point2::ORIGIN).norm());
        let reach = distances.fold(0.0, f64::max) * sweep.end_scale.max(1.0);
        if profile.triangles.is_empty() || reach == 0.0 {
            return Err(SolidError::Empty);
        }
        let step = 2.0 * libm::acos((1.0 - tolerance.fit / 2.0 / reach).max(0.7));
        let is_changing = sweep.twist != 0.0 || sweep.end_scale != 1.0;
        // Between two places, a side of length `l` that turns by `a` covers a saddle, whose two
        // triangles are at most `a l / 4` away from it.
        let sides = profile.border.iter().map(|side| {
            let [start, end] = side.map(|end| profile.points[end as usize]);
            start.distance(end)
        });
        let longest = sides.fold(0.0, f64::max) * sweep.end_scale.max(1.0);
        let twist_step = step.min(2.0 * tolerance.fit / longest);
        let twist_steps = (sweep.twist.abs() / twist_step).ceil().max(1.0);
        let stations = stations(path, step, twist_steps as usize, tolerance)?;
        let count = stations.len() - 1;
        let (first, last) = (&stations[0], &stations[count]);
        let is_ring = !is_changing && count > 2 && first.point.is_close(last.point, tolerance.fit);

        let chords: Vec<Vec3> = stations
            .windows(2)
            .filter_map(|pair| (pair[1].point - pair[0].point).normalized())
            .collect();
        if chords.len() != count {
            return Err(SolidError::Empty);
        }
        // Y of the area at each piece of the path, and X on its left side seen from above.
        let mut ups = Vec::with_capacity(count);
        let mut up = sweep.up.rejected_from(chords[0]).and_then(Vec3::normalized);
        if up.is_none_or(|_| sweep.up.cross(chords[0]).norm() < 1e-3 * sweep.up.norm()) {
            // Straight up or down: as in an extrusion.
            up = Vec3::Y.rejected_from(chords[0]).and_then(Vec3::normalized);
        }
        let mut up = up
            .or_else(|| chords[0].any_perpendicular())
            .ok_or(SolidError::Empty)?;
        ups.push(up);
        for pair in chords.windows(2) {
            let turn = Rotation3::between(pair[0], pair[1]);
            up = turn.ok_or(SolidError::TightBend { at: first.point })? * up;
            ups.push(up);
        }
        // What a closed path turned the area is shared by all its pieces.
        let mut excess = 0.0;
        if is_ring {
            let turn = Rotation3::between(chords[count - 1], chords[0]);
            let back = turn.ok_or(SolidError::TightBend { at: first.point })? * up;
            excess = libm::atan2(back.cross(ups[0]).dot(chords[0]), back.dot(ups[0]));
        }
        let length = last.length;
        // The place of the area at a station, carried there along one of its pieces.
        let place = |station: usize, chord: usize| {
            let along = chords[chord];
            let plane = match (station, is_ring) {
                (0, true) => chords[count - 1] + chords[0],
                (0, false) => tangent(path, 0.0).unwrap_or(along),
                (s, true) if s == count => chords[count - 1] + chords[0],
                (s, false) if s == count => tangent(path, 1.0).unwrap_or(along),
                (s, _) => chords[s - 1] + chords[s],
            };
            let share = stations[station].length / length;
            let angle = sweep.twist * share + excess * share;
            let scale = 1.0 + (sweep.end_scale - 1.0) * share;
            let turn = Rotation3::from_axis_angle(along, angle).unwrap_or(Rotation3::IDENTITY);
            let y = turn * ups[chord];
            let x = y.cross(along);
            let origin = stations[station].point;
            move |point: Point2| {
                let offset = (x * point.x + y * point.y) * scale;
                origin + offset - along * (offset.dot(plane) / along.dot(plane))
            }
        };
        let mut surface = Vec::new();
        for (chord, along) in chords.iter().enumerate() {
            let (before, after) = (place(chord, chord), place(chord + 1, chord));
            for ends in &profile.border {
                let [start, end] = ends.map(|end| profile.points[end as usize]);
                if (after(start) - before(start)).dot(*along) < -tolerance.grid {
                    let at = stations[chord].point;
                    return Err(SolidError::TightBend { at });
                }
                surface.extend(halves([
                    before(start),
                    before(end),
                    after(end),
                    after(start),
                ]));
            }
        }
        if !is_ring {
            let (start, end) = (place(0, 0), place(count, count - 1));
            for triangle in &profile.triangles {
                let [a, b, c] = triangle.map(|corner| profile.points[corner as usize]);
                surface.push([start(a), start(c), start(b)]);
                surface.push([end(a), end(b), end(c)]);
            }
        }
        Ok(Self::from_triangles(&surface, tolerance)?.solid)
    }
}

/// The direction at the start or at the end of a path.
fn tangent(path: &[Curve3], end: f64) -> Option<Vec3> {
    let curve = if end == 0.0 {
        path.first()
    } else {
        path.last()
    };
    curve?.derivative(end).normalized()
}

/// Points of the path between which its direction changes by at most `step` radians, except at
/// its corners. There are at least `least` pieces, evenly shared by length.
fn stations(
    path: &[Curve3],
    step: f64,
    least: usize,
    tolerance: &Tolerance,
) -> Result<Vec<Station>, SolidError> {
    const MOST: usize = 100_000;
    let total: f64 = path.iter().map(|curve| curve.length(tolerance.fit)).sum();
    if total.is_nan() || total <= tolerance.fit {
        return Err(SolidError::Empty);
    }
    let longest = total / least as f64;
    let mut points: Vec<Point3> = Vec::new();
    for curve in path {
        let flat = curve.flatten(tolerance.fit / 2.0);
        if points
            .last()
            .is_none_or(|last| !last.is_close(curve.start(), tolerance.grid))
        {
            points.push(curve.start());
        }
        for pair in flat.windows(2) {
            let (from, to) = (pair[0].parameter, pair[1].parameter);
            let direction = |t: f64| curve.derivative(t).normalized().unwrap_or(Vec3::ZERO);
            // The direction may change unevenly, so the middle counts too.
            let middle = direction((from + to) / 2.0);
            let bend = direction(from).angle_to(middle) + middle.angle_to(direction(to));
            let pieces = (bend / step).max(pair[0].point.distance(pair[1].point) / longest);
            let pieces = pieces.ceil().max(1.0) as usize;
            if points.len() + pieces > MOST {
                return Err(SolidError::TooFine);
            }
            for piece in 1..=pieces {
                let t = from + (to - from) * piece as f64 / pieces as f64;
                let point = curve.point(t);
                if points
                    .last()
                    .is_none_or(|last| !last.is_close(point, tolerance.grid))
                {
                    points.push(point);
                }
            }
        }
    }
    if points.len() < 2 {
        return Err(SolidError::Empty);
    }
    let mut length = 0.0;
    let mut before = points[0];
    let stations = points.into_iter().map(|point| {
        length += point.distance(before);
        before = point;
        Station { point, length }
    });
    debug_assert!(step < TAU);
    Ok(stations.collect())
}

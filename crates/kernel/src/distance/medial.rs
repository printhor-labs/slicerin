//! Lines in the middle of narrow places.

use std::f64::consts::FRAC_PI_6;

use crate::geometry::{Curve, Curve2, Region2};
use crate::primitives::{Bounds2, Point2, Rotation2, Vec2};
use crate::spatial::overlapping_between;

/// Largest cosine between the normals of two opposite sides. Sides that meet at 60° or more
/// are a corner of the region and not a narrow place.
const OPPOSITE: f64 = -0.5;

/// Part of the radius of a circle by which it may reach over other sides. It only has to be
/// less than one half, so that a line ends about half its width before the end of the place.
const OVERLAP: f64 = 0.1;

/// A line in the middle of a narrow place.
#[derive(Debug, Clone, PartialEq)]
pub struct MiddleLine {
    /// Points in the middle of two opposite sides, with the distance between these, in mm. If
    /// the line is closed, the last one is also the first one.
    pub points: Vec<(Point2, f64)>,
}

/// A point of the boundary.
struct Sample {
    point: Point2,
    /// Unit vector into the region.
    inwards: Vec2,
    /// The loop that it belongs to.
    path: usize,
}

/// A straight piece of the boundary.
struct Side {
    start: Point2,
    end: Point2,
    inwards: Vec2,
    /// The first sample after it, which tells where it is on the boundary.
    position: usize,
}

impl Region2 {
    /// Lines in the middle of the places narrower than `width` mm, from points about `step` mm
    /// apart.
    ///
    /// They are the part of the medial axis whose circles touch two opposite sides. Each point
    /// of the boundary gives the circle that touches it and the nearest opposite side, with its
    /// centre on the normal: for a point `q` of that side at `d = q - p`, its radius is
    /// `|d|² / (2 n · d)`. The points along the boundary are in order, and so are the centres,
    /// so no Voronoi diagram is needed. Each line appears once, although both of its sides give
    /// the same circles.
    ///
    /// The result is an approximation for choosing where to put material, not a decision about
    /// topology. The curves are replaced by chords at most `tolerance` mm away.
    ///
    /// # References
    ///
    /// - [Medial axis](https://en.wikipedia.org/wiki/Medial_axis)
    /// - J. Ma, S. W. Bae and S. Choi (2011), *3D medial axis point approximation using nearest
    ///   neighbors and the normal field*,
    ///   [doi:10.1007/s00371-011-0594-7](https://doi.org/10.1007/s00371-011-0594-7)
    pub fn middle_lines(&self, width: f64, step: f64, tolerance: f64) -> Vec<MiddleLine> {
        let (samples, sides) = boundary(self, step, tolerance);
        let points = samples
            .iter()
            .map(|sample| Bounds2::from_point(sample.point));
        let points: Vec<_> = points.collect();
        let around = sides.iter().map(|side| {
            let bounds = Bounds2::from_point(side.start).union(Bounds2::from_point(side.end));
            bounds.expanded(width).unwrap_or(bounds)
        });
        let around: Vec<_> = around.collect();
        let mut near = vec![Vec::new(); samples.len()];
        overlapping_between(&points, &around, |sample, side| {
            near[sample].push(&sides[side]);
        });
        let circles = samples.iter().zip(&near).enumerate();
        let circles = circles.map(|(index, (sample, near))| {
            let (center, radius, position) = circle(sample, near)?;
            (2.0 * radius < width && position > index).then_some((center, 2.0 * radius))
        });
        let circles: Vec<_> = circles.collect();
        join(chains(&samples, &circles, step))
    }
}

/// Points of the boundary and its chords, in the same order.
fn boundary(region: &Region2, step: f64, tolerance: f64) -> (Vec<Sample>, Vec<Side>) {
    let (mut samples, mut sides) = (Vec::new(), Vec::new());
    for (path, curves) in region.loops().map(|path| path.curves()).enumerate() {
        for (index, curve) in curves.iter().enumerate() {
            let inwards = |curve: &Curve2, t: f64| {
                let along = curve.derivative(t).normalized();
                along.map(Vec2::perpendicular)
            };
            let last = &curves[(index + curves.len() - 1) % curves.len()];
            // Around a corner that goes into the region, the normal turns.
            if let Some((from, to)) = inwards(last, 1.0).zip(inwards(curve, 0.0)) {
                let turn = from.angle_to(to);
                let count = (-turn / FRAC_PI_6).ceil().max(0.0) as u32;
                samples.extend((0..count).map(|i| {
                    let share = (f64::from(i) + 0.5) / f64::from(count);
                    Sample {
                        point: curve.start(),
                        inwards: Rotation2::from_angle(turn * share) * from,
                        path,
                    }
                }));
            }
            let points = curve.flatten(tolerance);
            for pair in points.windows(2) {
                let (start, end) = (pair[0], pair[1]);
                let along = end.point - start.point;
                let Some(direction) = along.normalized() else {
                    continue;
                };
                sides.push(Side {
                    start: start.point,
                    end: end.point,
                    inwards: direction.perpendicular(),
                    position: samples.len(),
                });
                let count = (along.norm() / step).ceil().max(1.0) as u32;
                samples.extend((0..count).filter_map(|i| {
                    let share = (f64::from(i) + 0.5) / f64::from(count);
                    let t = start.parameter + share * (end.parameter - start.parameter);
                    Some(Sample {
                        point: curve.point(t),
                        inwards: inwards(curve, t)?,
                        path,
                    })
                }));
            }
        }
    }
    (samples, sides)
}

/// The circle that touches a point of the boundary and the nearest opposite side, with the
/// position of that side, if no other side is in its way.
fn circle(sample: &Sample, near: &[&Side]) -> Option<(Point2, f64, usize)> {
    let opposite = near
        .iter()
        .filter(|side| side.inwards.dot(sample.inwards) < OPPOSITE);
    let circles = opposite.filter_map(|side| {
        // The radius for a point of the side has its minimum where the circle touches the
        // line of the side, or at one of its ends.
        let radius = |point: Point2| {
            let to_point = point - sample.point;
            let depth = to_point.dot(sample.inwards);
            (depth > 0.0).then(|| to_point.norm_squared() / (2.0 * depth))
        };
        // The centre c = p + r n is at the distance r from the line: (c - a) · m = r.
        let height = (sample.point - side.start).dot(side.inwards);
        let touching = height / (1.0 - sample.inwards.dot(side.inwards));
        let foot = sample.point + (sample.inwards - side.inwards) * touching;
        let along = side.end - side.start;
        let share = (foot - side.start).dot(along) / along.norm_squared();
        let found = if touching > 0.0 && (0.0..=1.0).contains(&share) {
            Some(touching)
        } else {
            let ends = [side.start, side.end].into_iter().filter_map(radius);
            ends.min_by(f64::total_cmp)
        };
        found.map(|radius| (radius, side.position))
    });
    // Two sides with a common end may be equally near. The result must not depend on their order.
    let nearest = |a: &(f64, usize), b: &(f64, usize)| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1));
    let (radius, position) = circles.min_by(nearest)?;
    let center = sample.point + sample.inwards * radius;
    let is_free = near.iter().all(|side| {
        let along = side.end - side.start;
        let share = (center - side.start).dot(along) / along.norm_squared();
        let nearest = side.start + along * share.clamp(0.0, 1.0);
        center.distance(nearest) >= (1.0 - OVERLAP) * radius
    });
    is_free.then_some((center, radius, position))
}

/// Circles of neighbouring samples whose centres are close to each other.
fn chains(
    samples: &[Sample],
    circles: &[Option<(Point2, f64)>],
    step: f64,
) -> Vec<Vec<(Point2, f64)>> {
    let mut chains: Vec<Vec<(Point2, f64)>> = Vec::new();
    let mut before = None;
    for (sample, circle) in samples.iter().zip(circles) {
        let Some((center, width)) = *circle else {
            before = None;
            continue;
        };
        let is_next = before.is_some_and(|(path, last): (usize, Point2)| {
            path == sample.path && last.distance(center) <= width.max(2.0 * step)
        });
        match chains.last_mut().filter(|_| is_next) {
            Some(chain) => chain.push((center, width)),
            None => chains.push(vec![(center, width)]),
        }
        before = Some((sample.path, center));
    }
    chains
}

/// Joins chains whose ends are closer than their width, the closest ones first. They are
/// apart where the line changes from one side to the other, and at corners.
fn join(mut chains: Vec<Vec<(Point2, f64)>>) -> Vec<MiddleLine> {
    let gap = |a: (Point2, f64), b: (Point2, f64)| {
        let distance = a.0.distance(b.0);
        (distance <= f64::midpoint(a.1, b.1)).then_some(distance)
    };
    // The ends of the chain `i` are `2 i` and `2 i + 1`.
    let ends: Vec<_> = chains
        .iter()
        .flat_map(|chain| [chain[0], chain[chain.len() - 1]])
        .collect();
    let pairs = (0..ends.len()).flat_map(|a| (a + 1..ends.len()).map(move |b| (a, b)));
    let pairs = pairs.filter(|(a, b)| a / 2 != b / 2);
    let near = pairs.filter_map(|(a, b)| Some((gap(ends[a], ends[b])?, a, b)));
    let mut near: Vec<_> = near.collect();
    near.sort_by(|a, b| a.0.total_cmp(&b.0));

    // The end that each end is joined to, and the group of each chain.
    let mut partner = vec![None; ends.len()];
    let mut group: Vec<usize> = (0..chains.len()).collect();
    for (_, a, b) in near {
        let (old, new) = (group[b / 2], group[a / 2]);
        if partner[a].is_none() && partner[b].is_none() && old != new {
            (partner[a], partner[b]) = (Some(b), Some(a));
            for group in &mut group {
                if *group == old {
                    *group = new;
                }
            }
        }
    }

    // Chains without loops, so each has two free ends. Follow them from the first one.
    let mut lines = Vec::new();
    for start in 0..ends.len() {
        if partner[start].is_some() || chains[start / 2].is_empty() {
            continue;
        }
        let mut points = Vec::new();
        let mut next = Some(start);
        while let Some(end) = next {
            let mut chain = std::mem::take(&mut chains[end / 2]);
            if end % 2 == 1 {
                chain.reverse();
            }
            points.extend(chain);
            next = partner[end ^ 1];
        }
        let (first, last) = (points[0], points[points.len() - 1]);
        let length: f64 = points.windows(2).map(|p| p[0].0.distance(p[1].0)).sum();
        // Otherwise a short line would become a loop.
        if length > 4.0 * first.1 && gap(first, last).is_some() {
            points.push(first);
        }
        lines.push(MiddleLine { points });
    }
    lines
}

#[cfg(test)]
mod tests {
    use std::f64::consts::TAU;

    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::testing::*;
    use crate::{Arc2, FillRule, Line, Path2, Tolerance};

    fn region(corners: &[(f64, f64)]) -> Region2 {
        let points: Vec<_> = corners.iter().map(|&(x, y)| Point2::new(x, y)).collect();
        let next = points.iter().cycle().skip(1);
        let sides = points
            .iter()
            .zip(next)
            .map(|(a, b)| Line::new(*a, *b).into());
        of(Path2::new(sides.collect(), 0.0).unwrap())
    }

    fn of(path: Path2) -> Region2 {
        let resolved = Region2::from_loops(&[path], FillRule::NonZero, &Tolerance::default());
        resolved.unwrap().region
    }

    fn lines(region: &Region2) -> Vec<MiddleLine> {
        region.middle_lines(1.0, 0.1, 1e-3)
    }

    fn length(line: &MiddleLine) -> f64 {
        let pairs = line.points.windows(2);
        pairs.map(|pair| pair[0].0.distance(pair[1].0)).sum()
    }

    #[test]
    fn a_strip_has_one_line() {
        let strip = region(&[(0.0, 0.0), (10.0, 0.0), (10.0, 0.6), (0.0, 0.6)]);
        let [line] = &lines(&strip)[..] else {
            panic!("one line");
        };
        for (point, width) in &line.points {
            assert_close!(point.y, 0.3, 1e-6);
            assert_close!(*width, 0.6, 1e-6);
        }
        // It ends half its width before the ends of the strip.
        assert!((length(line) - 9.4).abs() < 0.2, "{}", length(line));
        assert_eq!(
            lines(&region(&[(0.0, 0.0), (10.0, 0.0), (10.0, 1.2), (0.0, 1.2)])),
            []
        );
        assert_eq!(lines(&Region2::EMPTY), []);
    }

    #[test]
    fn a_ring_has_a_closed_line() {
        let disc = |radius| of(Curve2::from(Arc2::circle(Point2::ORIGIN, radius).unwrap()).into());
        let ring = disc(5.5).difference(&disc(5.0), &Tolerance::default());
        let [line] = &lines(&ring.unwrap().region)[..] else {
            panic!("one line");
        };
        assert_eq!(line.points.first(), line.points.last());
        assert!((length(line) - TAU * 5.25).abs() < 0.05, "{}", length(line));
        for (point, width) in &line.points {
            assert_close!(point.distance(Point2::ORIGIN), 5.25, 2e-3);
            assert_close!(*width, 0.5, 4e-3);
        }
    }

    #[test]
    fn a_wedge_gets_narrower() {
        // 10 mm long, from 2 mm to nothing.
        let wedge = region(&[(0.0, -1.0), (10.0, 0.0), (0.0, 1.0)]);
        let [line] = &lines(&wedge)[..] else {
            panic!("one line");
        };
        for (point, width) in &line.points {
            assert_close!(point.y, 0.0, 1e-6);
            // The distance to a side is (10 - x) sin(α), with tan(α) = 0.1.
            assert_close!(
                *width,
                2.0 * (10.0 - point.x) * 0.1 / libm::sqrt(1.01),
                1e-6
            );
        }
        assert!(length(line) > 4.8);
        // The corners of a square are no narrow places.
        assert_eq!(
            lines(&region(&[(0.0, 0.0), (5.0, 0.0), (5.0, 5.0), (0.0, 5.0)])),
            []
        );
    }

    #[test]
    fn a_bent_strip_has_one_line() {
        let bent = region(&[
            (0.0, 0.0),
            (8.0, 0.0),
            (8.0, 8.0),
            (7.5, 8.0),
            (7.5, 0.5),
            (0.0, 0.5),
        ]);
        let [line] = &lines(&bent)[..] else {
            panic!("one line: {:?}", lines(&bent));
        };
        assert!((length(line) - 15.0).abs() < 0.4, "{}", length(line));
    }
}

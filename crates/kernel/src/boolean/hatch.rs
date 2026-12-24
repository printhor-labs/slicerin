//! Filling regions with parallel lines.

use crate::geometry::region::closing;
use crate::geometry::{Curve, Curve2, Line, Region2};
use crate::primitives::{Point2, Rotation2, Vec2};

/// Halvings of a parameter interval, enough to use all the digits of an f64.
const MAX_STEPS: usize = 64;

/// One segment of a hatching.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HatchLine {
    /// Which of the parallel lines it is part of. Neighbouring lines have
    /// consecutive numbers, and line 0 passes through the origin.
    pub row: i64,
    /// The segment. All of them run in the same direction.
    pub line: Line<Point2>,
}

impl Region2 {
    /// The parts inside the region of a family of parallel lines `spacing` mm apart,
    /// in the direction that `rotation` turns X into.
    ///
    /// The lines are `n · p = row · spacing`, where `n` is the normal. They do not
    /// depend on the region, so the hatchings of neighbouring layers are aligned.
    /// The result is sorted by row and then along the line.
    ///
    /// Ends are computed on the curves, not on their chords. Segments where a line
    /// only grazes the region by less than `tolerance` mm may be missing.
    ///
    /// Panics if `spacing` or `tolerance` is not positive.
    ///
    /// # References
    ///
    /// - [Hatching](https://en.wikipedia.org/wiki/Hatching)
    /// - [Scanline rendering](https://en.wikipedia.org/wiki/Scanline_rendering)
    pub fn hatch(&self, rotation: Rotation2, spacing: f64, tolerance: f64) -> Vec<HatchLine> {
        assert!(
            spacing > 0.0,
            "the spacing must be positive, but it is {spacing}"
        );
        let along = rotation * Vec2::X;
        let across = rotation * Vec2::Y;
        // Each crossing is a row and a position along it.
        let mut crossings: Vec<(i64, f64)> = Vec::new();
        for path in self.loops() {
            let joints = path.curves().windows(2);
            let gaps = joints.map(|pair| Line::new(pair[0].end(), pair[1].start()));
            let gaps: Vec<_> = gaps.chain([closing(path)]).map(Curve2::from).collect();
            for curve in path.curves().iter().chain(&gaps) {
                let height = |p: Point2| (p - Point2::ORIGIN).dot(across) / spacing;
                for pair in curve.flatten(tolerance).windows(2) {
                    let heights = [height(pair[0].point), height(pair[1].point)];
                    let high = heights[0].max(heights[1]);
                    // Half-open, so that a common end of two chords counts once.
                    let mut row = heights[0].min(heights[1]).ceil();
                    while row < high {
                        let offset = |t| height(curve.point(t)) - row;
                        let t = crossing(offset, pair[0].parameter, pair[1].parameter);
                        let position = (curve.point(t) - Point2::ORIGIN).dot(along);
                        crossings.push((row as i64, position));
                        row += 1.0;
                    }
                }
            }
        }
        crossings.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.total_cmp(&b.1)));
        crossings
            .chunk_by(|a, b| a.0 == b.0)
            .flat_map(|row| row.as_chunks::<2>().0)
            .filter(|pair| pair[0].1 < pair[1].1)
            .map(|pair| {
                let point = |position: f64| {
                    let height = pair[0].0 as f64 * spacing;
                    Point2::ORIGIN + along * position + across * height
                };
                HatchLine {
                    row: pair[0].0,
                    line: Line::new(point(pair[0].1), point(pair[1].1)),
                }
            })
            .collect()
    }
}

/// Finds where a continuous function changes its sign between two parameters.
///
/// Combines the secant method, which is fast and exact for lines, with bisection,
/// which always succeeds.
///
/// # References
///
/// - [Bisection method](https://en.wikipedia.org/wiki/Bisection_method)
/// - [Secant method](https://en.wikipedia.org/wiki/Secant_method)
fn crossing(f: impl Fn(f64) -> f64, mut a: f64, mut b: f64) -> f64 {
    let (mut at_a, mut at_b) = (f(a), f(b));
    for step in 0..MAX_STEPS {
        if at_a == 0.0 {
            return a;
        }
        if at_b == 0.0 {
            return b;
        }
        let secant = a - at_a * (b - a) / (at_b - at_a);
        let is_inside = a < secant && secant < b;
        let t = if step % 2 == 0 && is_inside {
            secant
        } else {
            f64::midpoint(a, b)
        };
        if t <= a || t >= b {
            break; // No numbers are left between them.
        }
        let at_t = f(t);
        if at_t.signum() == at_a.signum() {
            (a, at_a) = (t, at_t);
        } else {
            (b, at_b) = (t, at_t);
        }
    }
    if at_a.abs() <= at_b.abs() { a } else { b }
}

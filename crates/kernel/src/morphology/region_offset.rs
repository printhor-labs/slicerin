//! Growing and shrinking regions.

use std::f64::consts::{FRAC_PI_2, TAU};

use crate::boolean::arrangement::{Arrangement, Operand, Operation, Tag};
use crate::boolean::{RegionError, Resolved};
use crate::geometry::{Arc2, Curve, Curve2, Line, Path2, Region2, Sample};
use crate::numeric::Orientation;
use crate::primitives::{Point2, Tolerance, Vec2};
use crate::topology::FillRule;

/// Turn, in radians, above which a corner is filled even if its strips overlap.
///
/// Where the boundary almost turns back on itself, the side of the turn may be
/// decided by details smaller than the tolerance, and leaving the wedge out by
/// mistake would be a large error. Adding it is always correct, because all of its
/// points are within the offset distance of the corner.
const ALWAYS_FILLED: f64 = FRAC_PI_2;

/// The shape of the boundary at corners that open when offsetting.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Join {
    /// An arc around the corner. Every point of the new boundary is then exactly at
    /// the offset distance from the old one.
    Round,
    /// Both sides are extended until they meet.
    ///
    /// # References
    ///
    /// - [Miter joint](https://en.wikipedia.org/wiki/Miter_joint)
    Miter {
        /// Largest distance from the corner to the tip, in multiples of the offset
        /// distance. Sharper corners are round.
        limit: f64,
    },
}

/// A curve of the boundary with the points between which it is swept.
struct Strip {
    /// Points of the original curve.
    inner: Vec<Point2>,
    /// The corresponding points of its offset.
    outer: Vec<Point2>,
}

impl Region2 {
    /// The region after moving its boundary outwards by `distance` mm, or inwards if
    /// it is negative. Parts and holes appear, merge, split and vanish as needed.
    ///
    /// The strip that the boundary sweeps when it moves is added to the region or
    /// removed from it. With round joins, this is the dilation or erosion by a disc.
    ///
    /// Each strip is divided into small triangles, all with the same orientation, so
    /// that their winding numbers never cancel. Offsetting only the boundary is
    /// simpler and common, but gives false results where the curvature is greater
    /// than `1 / distance`: a disc of radius 1 moved inwards by 2 would come back as
    /// a disc of radius 1.
    ///
    /// Lines and arcs are exact. Other curves are approximated, with a proven error of
    /// at most the `fit` tolerance.
    ///
    /// # References
    ///
    /// - [Minkowski addition](https://en.wikipedia.org/wiki/Minkowski_addition)
    /// - [Parallel curve](https://en.wikipedia.org/wiki/Parallel_curve)
    /// - X. Chen and S. McMains (2005), *Polygon Offsetting by Computing Winding
    ///   Numbers*, [doi:10.1115/DETC2005-85513](https://doi.org/10.1115/DETC2005-85513)
    pub fn offset(
        &self,
        distance: f64,
        join: Join,
        tolerance: &Tolerance,
    ) -> Result<Resolved, RegionError> {
        tolerance.validate()?;
        if !distance.is_finite() {
            return Err(RegionError::InvalidDistance { distance });
        }
        if distance == 0.0 {
            return Ok(Resolved {
                region: self.clone(),
                ..Resolved::default()
            });
        }
        let (arrangement, triangles, error) = self.sweep(distance, join, tolerance);
        let mut resolved = arrangement.resolve_with_triangles(
            Operation::Union,
            FillRule::Positive,
            triangles,
            tolerance,
        )?;
        resolved.error = resolved.error.max(error);
        Ok(resolved)
    }

    /// The region and the strips swept by its boundary, with the orientation that the
    /// triangles of the strips must have and a certified bound of the error of their
    /// curves.
    pub(crate) fn sweep(
        &self,
        distance: f64,
        join: Join,
        tolerance: &Tolerance,
    ) -> (Arrangement, Orientation, f64) {
        let mut sweep = Sweep {
            arrangement: Arrangement::default(),
            to_left: -distance,
            join,
            tolerance: *tolerance,
            error: 0.0,
        };
        for path in self.loops() {
            sweep.add_loop(path);
        }
        let triangles = if distance > 0.0 {
            Orientation::CounterClockwise
        } else {
            Orientation::Clockwise
        };
        (sweep.arrangement, triangles, sweep.error)
    }
}

/// Collects the region and the strips swept by its boundary.
struct Sweep {
    arrangement: Arrangement,
    /// Signed distance to the left of the boundary, where the material is.
    to_left: f64,
    join: Join,
    tolerance: Tolerance,
    /// Certified bound of the error of the curves added so far.
    error: f64,
}

/// Where the segments between a curve and its offset cross, for each two neighbours that do:
/// the part of the way to the offset, and the point.
///
/// That is next to the centre of curvature, and it happens where the curve bends towards its
/// offset more than `1 / distance` allows. There all such segments cross each other. Dividing
/// the strip at these points gives triangles whose common sides cancel on both parts, so only
/// the crossings that matter remain. The points need not be exact, because both triangles at a
/// side use the same ones.
///
/// # References
///
/// - [Evolute](https://en.wikipedia.org/wiki/Evolute)
fn turning_points(inner: &[Point2], outer: &[Point2]) -> Vec<Option<(f64, Point2)>> {
    let turn = |(inner, outer): (&[Point2], &[Point2])| {
        // Between the segments there are two similar triangles, whose bases are the chords.
        let (near, far) = (inner[1] - inner[0], outer[1] - outer[0]);
        let share = near.norm() / (near.norm() + far.norm());
        let on = |i: usize| inner[i].lerp(outer[i], share);
        (near.dot(far) < 0.0).then(|| (share, on(0).midpoint(on(1))))
    };
    inner.windows(2).zip(outer.windows(2)).map(turn).collect()
}

impl Sweep {
    fn add_loop(&mut self, path: &Path2) {
        let curves = path.curves().iter();
        let strips: Vec<_> = curves.flat_map(|curve| self.add_curve(curve)).collect();
        for (i, strip) in strips.iter().enumerate() {
            let next = &strips[(i + 1) % strips.len()];
            let (inner, outer) = (&strip.inner, &strip.outer);
            let end = (inner[inner.len() - 1], outer[outer.len() - 1]);
            let start = (next.inner[0], next.outer[0]);
            self.add_boundary(end.0, start.0);
            self.add_joint(end, start);
        }
    }

    /// An edge of the original region. The strips cover both sides or cancel it, so
    /// it does not reach the result.
    fn add_boundary(&mut self, start: Point2, end: Point2) {
        self.arrangement
            .add_edge(start, end, Tag::AUXILIARY, Operand::First);
    }

    /// Adds the strips swept by the parts of a curve.
    fn add_curve(&mut self, curve: &Curve2) -> Vec<Strip> {
        let parts = curve.offset_parts(self.to_left, self.tolerance.fit);
        let mut strips = Vec::with_capacity(parts.len());
        for part in parts {
            self.error = self.error.max(part.error);
            let position = |u: f64| (1.0 - u) * part.from + u * part.to;
            // The same parameters are used on both sides, enough for either curve.
            let original = curve.trim(part.from, part.to);
            let curves = [original.as_ref(), part.curve.as_ref()];
            let mut parameters: Vec<f64> = curves
                .into_iter()
                .flatten()
                .flat_map(|curve| curve.flatten(self.tolerance.chord))
                .map(|sample| sample.parameter)
                .collect();
            parameters.sort_by(f64::total_cmp);
            parameters.dedup();

            let inner: Vec<_> = parameters
                .iter()
                .map(|&u| curve.point(position(u)))
                .collect();
            let outer: Vec<_> = match &part.curve {
                Some(offset) => parameters.iter().map(|&u| offset.point(u)).collect(),
                None => {
                    let tangent = curve.derivative(part.from).normalized();
                    let normal = tangent.map_or(Vec2::ZERO, Vec2::perpendicular);
                    vec![inner[0] + normal * self.to_left; inner.len()]
                }
            };
            let index = part.curve.map(|offset| self.arrangement.add_curve(offset));
            let turns = turning_points(&inner, &outer);
            for i in 1..parameters.len() {
                let tag = index.map_or(Tag::AUXILIARY, |index| {
                    let sample = |i: usize| Sample {
                        parameter: parameters[i],
                        point: outer[i],
                    };
                    self.arrangement
                        .add_chord(index, [sample(i - 1), sample(i)])
                });
                // Next to the triangle that cancels it.
                self.add_boundary(inner[i - 1], inner[i]);
                let (from, to) = ([inner[i - 1], inner[i]], [outer[i - 1], outer[i]]);
                let Some((share, turn)) = turns[i - 1] else {
                    self.add_triangle([from[0], from[1], to[1]], Tag::AUXILIARY);
                    self.add_triangle([to[1], to[0], from[0]], tag);
                    continue;
                };
                // Where the neighbours divide the sides before and after this point.
                let around = [i.checked_sub(2), Some(i)];
                let around = around.map(|i| turns.get(i?).copied().flatten());
                let before = around.map(|other| other.filter(|other| other.0 < share));
                let after = around.map(|other| other.filter(|other| other.0 > share));
                self.add_wedge(
                    from,
                    before.map(|other| Some(other?.1)),
                    turn,
                    Tag::AUXILIARY,
                );
                self.add_wedge(to, after.map(|other| Some(other?.1)), turn, tag);
            }
            strips.push(Strip { inner, outer });
        }
        strips
    }

    /// Adds the triangle between a chord, which may be part of the result, and the point where
    /// its sides meet. The points that divide the sides are used as corners.
    ///
    /// All long triangles go from one side to the other, so rounding cannot turn them over.
    fn add_wedge(
        &mut self,
        chord: [Point2; 2],
        divisions: [Option<Point2>; 2],
        tip: Point2,
        tag: Tag,
    ) {
        let [mut left, mut right] = chord;
        let mut tag = tag;
        for (is_left, division) in [true, false].into_iter().zip(divisions) {
            if let Some(division) = division {
                self.add_triangle([left, right, division], tag);
                *(if is_left { &mut left } else { &mut right }) = division;
                tag = Tag::AUXILIARY;
            }
        }
        self.add_triangle([left, right, tip], tag);
    }

    /// Adds a triangle whose first edge may be part of the result.
    fn add_triangle(&mut self, points: [Point2; 3], first: Tag) {
        let tags = [first, Tag::AUXILIARY, Tag::AUXILIARY];
        self.arrangement.add_triangle(points, tags);
    }

    /// Fills the wedge that opens between two strips. Each end is given by the
    /// original point and its offset.
    fn add_joint(&mut self, end: (Point2, Point2), start: (Point2, Point2)) {
        let corner = end.0;
        let (before, after) = (end.1 - end.0, start.1 - start.0);
        let turn = before.angle_to(after);
        let opens = turn * self.to_left < 0.0;
        if !opens && turn.abs() <= ALWAYS_FILLED {
            // The strips overlap. This only covers a gap between the curves.
            self.add_triangle([end.1, start.1, corner], Tag::AUXILIARY);
            self.add_triangle([start.0, start.1, corner], Tag::AUXILIARY);
            return;
        }
        self.add_triangle([start.0, start.1, corner], Tag::AUXILIARY);

        let miter_length = 1.0 / libm::cos(turn / 2.0).abs();
        match self.join {
            Join::Miter { limit } if opens && miter_length <= limit => {
                let tip = corner + (before + after) / (1.0 + libm::cos(turn));
                for line in [Line::new(end.1, tip), Line::new(tip, start.1)] {
                    self.add_fan(corner, &line.into(), line.start, line.end);
                }
            }
            _ => {
                // Away from the material, the long way round if the strips overlap.
                let sweep = if opens {
                    turn
                } else {
                    turn - TAU.copysign(turn)
                };
                let radius = self.to_left.abs();
                match Arc2::new(corner, radius, before.angle(), sweep) {
                    Some(arc) => self.add_fan(corner, &arc.into(), end.1, start.1),
                    None => self.add_triangle([end.1, start.1, corner], Tag::AUXILIARY),
                }
            }
        }
    }

    /// Adds the triangles between a point and a curve, whose ends are replaced by
    /// the given ones so that no gap remains next to them.
    fn add_fan(&mut self, center: Point2, curve: &Curve2, start: Point2, end: Point2) {
        let mut samples = curve.flatten(self.tolerance.chord);
        let last = samples.len() - 1;
        samples[0].point = start;
        samples[last].point = end;
        let index = self.arrangement.add_curve(curve.clone());
        for pair in samples.windows(2) {
            let tag = self.arrangement.add_chord(index, [pair[0], pair[1]]);
            self.add_triangle([pair[0].point, pair[1].point, center], tag);
        }
    }
}

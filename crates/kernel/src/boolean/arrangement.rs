//! The input of a boolean operation, as straight edges.
//!
//! Every curve is replaced by chords that remember where they come from. The
//! result says which chords form its boundary, and [`lift`](super::lift) turns them
//! back into curves.

use super::RegionError;
use super::subdivision::{Segment, Subdivision};
use crate::geometry::{Curve, Curve2, Path2, Sample};
use crate::numeric::Orientation;
use crate::primitives::{Bounds2, Point2, orientation};
use crate::topology::FillRule;

/// A boolean operation on two sets of loops.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operation {
    Union,
    Intersection,
    Difference,
    SymmetricDifference,
}

/// Which side of an operation an edge belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operand {
    First,
    Second,
}

/// Identifies the chord that an edge comes from. When edges coincide, the smallest
/// one wins, so the result does not depend on the order of processing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Tag(u32);

impl Tag {
    /// An auxiliary edge, which is not expected in the result.
    pub const AUXILIARY: Self = Self(u32::MAX);

    /// The position of the chord in [`Arrangement::chords`].
    pub fn chord(self) -> Option<usize> {
        (self != Self::AUXILIARY).then_some(self.0 as usize)
    }
}

/// A straight piece that replaces a small part of a curve.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Chord {
    /// Position of the curve in [`Arrangement::curves`].
    pub curve: usize,
    /// The ends of the part. The parameter grows from the first to the second.
    pub ends: [Sample<Point2>; 2],
}

/// An edge of the result, with material on its left.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Edge {
    pub start: Point2,
    pub end: Point2,
    /// The chord it is part of, in any direction. `None` for an auxiliary edge.
    pub chord: Option<usize>,
}

/// The loops of one connected part of the result. The first is its outer boundary.
pub(crate) type Shape = Vec<Vec<Edge>>;

/// A part of the input of a boolean operation.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Input {
    /// A directed edge of a loop.
    Edge {
        ends: [Point2; 2],
        tag: Tag,
        operand: Operand,
    },
    /// A triangle of the first operand. Edge `i` goes from point `i` to the next.
    Triangle { points: [Point2; 3], tags: [Tag; 3] },
}

/// The input of a boolean operation.
#[derive(Debug, Default)]
pub(crate) struct Arrangement {
    pub curves: Vec<Curve2>,
    pub chords: Vec<Chord>,
    pub(crate) inputs: Vec<Input>,
}

impl Arrangement {
    /// Registers a curve so that chords can refer to it.
    pub fn add_curve(&mut self, curve: Curve2) -> usize {
        self.curves.push(curve);
        self.curves.len() - 1
    }

    /// Registers a chord without adding an edge.
    pub fn add_chord(&mut self, curve: usize, ends: [Sample<Point2>; 2]) -> Tag {
        self.chords.push(Chord { curve, ends });
        Tag((self.chords.len() - 1) as u32)
    }

    /// Adds a directed edge of a loop.
    pub fn add_edge(&mut self, start: Point2, end: Point2, tag: Tag, operand: Operand) {
        self.inputs.push(Input::Edge {
            ends: [start, end],
            tag,
            operand,
        });
    }

    /// Adds a triangle to the first operand. Edge `i` goes from point `i` to the
    /// next. All triangles are given the same orientation when solving.
    ///
    /// Solving is faster if what cancels, such as the sides that two triangles share, is
    /// added one shortly after the other.
    pub fn add_triangle(&mut self, points: [Point2; 3], tags: [Tag; 3]) {
        self.inputs.push(Input::Triangle { points, tags });
    }

    /// Adds a loop, replacing its curves by chords at most `tolerance` away. Gaps
    /// are closed by straight edges.
    pub fn add_loop(&mut self, path: &Path2, operand: Operand, tolerance: f64) {
        let mut previous = path.end();
        for curve in path.curves() {
            let samples = curve.flatten(tolerance);
            let index = self.add_curve(curve.clone());
            self.add_edge(previous, samples[0].point, Tag::AUXILIARY, operand);
            for pair in samples.windows(2) {
                let tag = self.add_chord(index, [pair[0], pair[1]]);
                self.add_edge(pair[0].point, pair[1].point, tag, operand);
            }
            previous = curve.end();
        }
    }

    /// Computes the operation. `triangles` is the orientation that all triangles are
    /// given.
    ///
    /// The ends of the input edges are first moved to a grid of the given step, so
    /// that ends that should coincide do. From there on nothing is rounded.
    pub fn solve(
        &self,
        operation: Operation,
        fill: FillRule,
        triangles: Orientation,
        step: f64,
    ) -> Result<Vec<Shape>, RegionError> {
        let Some(grid) = self.grid(step)? else {
            return Ok(vec![]);
        };
        let segments = self.segments(&grid, triangles);
        let subdivision = Subdivision::new(segments);
        let is_inside = |windings: [i32; 2]| {
            let [first, second] = windings.map(|winding| fill.contains(winding));
            match operation {
                Operation::Union => first || second,
                Operation::Intersection => first && second,
                Operation::Difference => first && !second,
                Operation::SymmetricDifference => first != second,
            }
        };
        Ok(subdivision.boundary(is_inside, &grid))
    }

    /// The grid for this input, or `None` if there is no input.
    pub(super) fn grid(&self, step: f64) -> Result<Option<Grid>, RegionError> {
        let bounds = self.inputs.iter().filter_map(|input| match input {
            Input::Edge { ends, .. } => Bounds2::from_points(*ends),
            Input::Triangle { points, .. } => Bounds2::from_points(*points),
        });
        let Some(bounds) = bounds.reduce(Bounds2::union) else {
            return Ok(None);
        };
        let grid = Grid {
            center: bounds.center(),
            step,
            extent: bounds.size().max_norm() / (2.0 * step) + 2.0,
        };
        // Whole numbers of steps must be exact. Written so that NaN is rejected too.
        if grid.extent < (1_u64 << 52) as f64 {
            Ok(Some(grid))
        } else {
            Err(RegionError::TooLarge {
                size: bounds.size().max_norm(),
                grid: step,
            })
        }
    }

    /// All edges on the grid, those of the triangles included.
    fn segments(&self, grid: &Grid, triangles: Orientation) -> Vec<Segment> {
        let mut segments = Vec::with_capacity(self.inputs.len());
        for input in &self.inputs {
            match *input {
                Input::Edge { ends, tag, operand } => {
                    let windings = match operand {
                        Operand::First => [1, 0],
                        Operand::Second => [0, 1],
                    };
                    let ends = ends.map(|end| grid.snap(end));
                    add_or_cancel(
                        &mut segments,
                        Segment {
                            ends,
                            windings,
                            tag,
                        },
                    );
                }
                Input::Triangle { points, tags } => {
                    let points = points.map(|point| grid.snap(point));
                    let turn = orientation(points[0], points[1], points[2]);
                    let windings = match turn {
                        Orientation::Collinear => continue,
                        _ if turn == triangles => [1, 0],
                        _ => [-1, 0],
                    };
                    for i in 0..3 {
                        let segment = Segment {
                            ends: [points[i], points[(i + 1) % 3]],
                            windings,
                            tag: tags[i],
                        };
                        add_or_cancel(&mut segments, segment);
                    }
                }
            }
        }
        segments
    }
}

/// Adds a segment, unless one of the last ones cancels it. Most triangles have neighbours, or
/// lie on an edge, that were added just before them, so this leaves much less to sort.
///
/// Only auxiliary segments cancel here, because the tag of the others may be needed for a third
/// one in the same place.
fn add_or_cancel(segments: &mut Vec<Segment>, segment: Segment) {
    const NEAR: usize = 8;
    if segment.tag == Tag::AUXILIARY {
        let recent = segments.len().saturating_sub(NEAR);
        let ([start, end], [first, second]) = (segment.ends, segment.windings);
        let cancels = |other: &Segment| {
            other.tag == Tag::AUXILIARY
                && (other.ends == [end, start] && other.windings == [first, second]
                    || other.ends == [start, end] && other.windings == [-first, -second])
        };
        if let Some(index) = segments[recent..].iter().rposition(cancels) {
            // They are sorted later, so their order does not matter.
            segments.swap_remove(recent + index);
            return;
        }
    }
    segments.push(segment);
}

/// Converts between millimetres and whole steps from the centre of the input.
pub(super) struct Grid {
    center: Point2,
    step: f64,
    /// Largest coordinate, in steps.
    pub(super) extent: f64,
}

impl Grid {
    /// The nearest grid point, in steps.
    pub(super) fn snap(&self, point: Point2) -> Point2 {
        let offset = (point - self.center) / self.step;
        // Adding zero turns -0 into 0, so that equal numbers have equal bits.
        Point2::new(offset.x.round() + 0.0, offset.y.round() + 0.0)
    }

    /// The point in mm at some steps from the centre.
    pub(super) fn restore(&self, steps: Point2) -> Point2 {
        self.center + (steps - Point2::ORIGIN) * self.step
    }
}

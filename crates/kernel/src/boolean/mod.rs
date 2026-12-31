//! Boolean engine: regularised operations on regions, and sections of solids.
//!
//! Regularised means that the result is an area with its boundary: lines and points
//! without area are left out.
//!
//! # References
//!
//! - [Boolean operations on polygons](https://en.wikipedia.org/wiki/Boolean_operations_on_polygons)

pub(crate) mod arrangement;
mod crossing;
mod hatch;
mod lift;
#[cfg(test)]
mod reference;
mod section;
mod shared;
mod solids;
pub(crate) mod subdivision;
mod triangulation;

pub use hatch::HatchLine;
pub(crate) use solids::Operand as SolidOperand;
pub(crate) use triangulation::{Side, triangulate};

use thiserror::Error;

use crate::geometry::{Path2, Region2};
use crate::numeric::Orientation;
use crate::primitives::{InvalidTolerance, Point2, Tolerance};
use crate::topology::FillRule;
use arrangement::{Arrangement, Operand, Operation};

/// The result of an operation, with what could not be computed as usual.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Resolved {
    /// The resulting area.
    pub region: Region2,
    /// Places where the result is less exact. Usually empty.
    pub notes: Vec<Note>,
    /// Certified bound, in mm, of two errors: the distance between an approximate
    /// curve and the exact one, and the distance between the ends of two curves that
    /// were cut and the crossing of those curves. It does not cover the places in
    /// `notes`, the rounding of coordinates, or boundaries that are closer than a few
    /// `chord` tolerances, which become one.
    pub error: f64,
}

/// A place where the result of an operation is less exact. The error stays close to
/// the `chord` tolerance.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Note {
    /// What happened.
    pub kind: NoteKind,
    /// Where.
    pub position: Point2,
    /// The number that decided it, if there is a single one.
    pub measured: Option<Measured>,
}

/// The number that decided a [`Note`]. [`NoteKind`] says what it is.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Measured {
    /// What was found, in mm.
    pub value: f64,
    /// The tolerance that it was compared with, in mm.
    pub limit: f64,
}

/// What may happen in a [`Note`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoteKind {
    /// Two curves that touch or almost coincide have no well-defined intersection,
    /// so there is a small gap between them. A short side closes it if it is wider than the `chord` tolerance. It is
    /// measured, and the limit is the largest one that a loop may have.
    LooseJoint,
    /// Two curves were cut where they seem to cross, but it could not be proven that
    /// they cross there exactly once. They are almost parallel, or one of them turns
    /// very tightly. The distance between both at the cut is measured, and the limit is the
    /// one up to which they count as touching.
    UnprovenCrossing,
    /// A part or a hole thinner than about twice the tolerance was left out. This is
    /// normal where the boundaries of both regions coincide. Its area divided by its
    /// perimeter is measured, which is about half the width.
    DroppedLoop,
    /// The original curves could not be recovered, so this loop is a polygon.
    /// Nothing is measured, because there are several reasons.
    LostCurves,
    /// The surface of a solid has a gap here, at most as wide as the `fit` tolerance.
    /// The section closes it. Its width is measured.
    ClosedGap,
    /// The surface of a solid ends here. The line of the section that starts or ends
    /// here does not enclose an area, so it was left out. The distance between its two ends is
    /// measured, and the limit is that of a [`ClosedGap`](Self::ClosedGap).
    OpenBoundary,
}

/// Why an operation on regions is not possible.
#[derive(Debug, Clone, Copy, PartialEq, Error)]
pub enum RegionError {
    /// The tolerance is not valid.
    #[error(transparent)]
    Tolerance(#[from] InvalidTolerance),
    /// A loop does not end where it starts.
    #[error("loop {index} is open: its ends are {gap} mm apart")]
    Open {
        /// Position of the loop in the list.
        index: usize,
        /// Distance between its ends, in mm.
        gap: f64,
    },
    /// The coordinates do not fit in the integer grid.
    #[error("an area of {size} mm is too large for a grid of {grid} mm")]
    TooLarge {
        /// The largest side of the box around the input, in mm.
        size: f64,
        /// The grid step, in mm.
        grid: f64,
    },
    /// The plane of a section is not at a finite position.
    #[error("the plane of a section must be at a finite height, but it is at {height}")]
    InvalidHeight {
        /// The height, in mm.
        height: f64,
    },
    /// The offset distance is infinite or NaN.
    #[error("the offset distance must be finite, but it is {distance}")]
    InvalidDistance {
        /// The distance.
        distance: f64,
    },
}

impl Region2 {
    /// The area enclosed by some loops, which may cross themselves and each other.
    ///
    /// Gaps up to the `fit` tolerance are closed. Curves that need no cut are kept
    /// exactly.
    pub fn from_loops(
        loops: &[Path2],
        rule: FillRule,
        tolerance: &Tolerance,
    ) -> Result<Resolved, RegionError> {
        tolerance.validate()?;
        let mut arrangement = Arrangement::default();
        for (index, path) in loops.iter().enumerate() {
            let gap = path.start().distance(path.end());
            // Written so that a distance of NaN is rejected too.
            let closed = gap <= tolerance.fit;
            if !closed {
                return Err(RegionError::Open { index, gap });
            }
            arrangement.add_loop(path, Operand::First, tolerance.chord);
        }
        arrangement.resolve(Operation::Union, rule, tolerance)
    }

    /// This region with arcs in place of the straight sides of its boundary, where they are at
    /// most `distance` mm apart. See [`Path2::with_arcs`].
    ///
    /// Loops that were closer to each other than that may touch afterwards, so the topology is
    /// computed again. [`Resolved::error`] includes the distance between both boundaries.
    ///
    /// # References
    ///
    /// - G. Maier (2014), *Optimal arc spline approximation*,
    ///   [doi:10.1016/j.cagd.2014.02.011](https://doi.org/10.1016/j.cagd.2014.02.011)
    pub fn with_arcs(&self, distance: f64, tolerance: &Tolerance) -> Result<Resolved, RegionError> {
        let fitted: Vec<_> = self.loops().map(|path| path.with_arcs(distance)).collect();
        let error = fitted.iter().map(|fitted| fitted.error).fold(0.0, f64::max);
        if error == 0.0 {
            return Ok(Resolved {
                region: self.clone(),
                ..Resolved::default()
            });
        }
        let loops: Vec<_> = fitted.into_iter().map(|fitted| fitted.path).collect();
        let mut resolved = Self::from_loops(&loops, FillRule::Positive, tolerance)?;
        resolved.error += error;
        Ok(resolved)
    }

    /// The points in this region, in the other, or in both.
    pub fn union(&self, other: &Self, tolerance: &Tolerance) -> Result<Resolved, RegionError> {
        self.combine(other, Operation::Union, tolerance)
    }

    /// The points in both regions.
    pub fn intersection(
        &self,
        other: &Self,
        tolerance: &Tolerance,
    ) -> Result<Resolved, RegionError> {
        self.combine(other, Operation::Intersection, tolerance)
    }

    /// The points in this region that are not in the other.
    pub fn difference(&self, other: &Self, tolerance: &Tolerance) -> Result<Resolved, RegionError> {
        self.combine(other, Operation::Difference, tolerance)
    }

    /// The points in exactly one of both regions.
    pub fn symmetric_difference(
        &self,
        other: &Self,
        tolerance: &Tolerance,
    ) -> Result<Resolved, RegionError> {
        self.combine(other, Operation::SymmetricDifference, tolerance)
    }

    fn combine(
        &self,
        other: &Self,
        operation: Operation,
        tolerance: &Tolerance,
    ) -> Result<Resolved, RegionError> {
        tolerance.validate()?;
        self.arrangement(other, tolerance)
            .resolve(operation, FillRule::Positive, tolerance)
    }

    /// The boundaries of two regions as the input of an operation.
    pub(crate) fn arrangement(&self, other: &Self, tolerance: &Tolerance) -> Arrangement {
        let mut arrangement = Arrangement::default();
        for (region, operand) in [(self, Operand::First), (other, Operand::Second)] {
            for path in region.loops() {
                arrangement.add_loop(path, operand, tolerance.chord);
            }
        }
        arrangement
    }
}

impl Arrangement {
    /// Solves an operation without triangles and recovers the curves.
    fn resolve(
        &self,
        operation: Operation,
        rule: FillRule,
        tolerance: &Tolerance,
    ) -> Result<Resolved, RegionError> {
        self.resolve_with_triangles(operation, rule, Orientation::CounterClockwise, tolerance)
    }

    pub(crate) fn resolve_with_triangles(
        &self,
        operation: Operation,
        rule: FillRule,
        triangles: Orientation,
        tolerance: &Tolerance,
    ) -> Result<Resolved, RegionError> {
        let shapes = self.solve(operation, rule, triangles, tolerance.grid)?;
        Ok(self.lift(&shapes, tolerance))
    }
}

//! Topology engine: connectivity and what is inside or outside, without coordinates.

mod half_edges;
mod triangle_edges;

pub(crate) use half_edges::{HalfEdge, HalfEdges};
pub use triangle_edges::DefectKind;
pub(crate) use triangle_edges::{TriangleEdges, ends};

/// How often loops must surround a point for it to be inside.
///
/// # References
///
/// - [Winding number](https://en.wikipedia.org/wiki/Winding_number)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FillRule {
    /// An odd number of times, in any direction. A loop inside another is a hole.
    EvenOdd,
    /// More times in one direction than in the other.
    NonZero,
    /// More times counter-clockwise than clockwise.
    Positive,
}

/// Where a point is with respect to a region.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Location {
    /// Inside, further from the boundary than the tolerance.
    Inside,
    /// Closer to the boundary than the tolerance.
    Boundary,
    /// Outside, further from the boundary than the tolerance.
    Outside,
}

impl FillRule {
    /// Whether an area is inside if loops surround it `winding` times, counting
    /// counter-clockwise ones as positive and clockwise ones as negative.
    pub(crate) fn contains(self, winding: i32) -> bool {
        match self {
            Self::EvenOdd => winding % 2 != 0,
            Self::NonZero => winding != 0,
            Self::Positive => winding > 0,
        }
    }
}

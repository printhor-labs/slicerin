//! Areas bounded by curves.

use crate::primitives::{Affine2, Bounds2, Point2, Vec2};
use serde::Serialize;

use super::{Line, Path2, PlanarCurve};

/// An area of the plane bounded by curves. It may be empty, have several parts, and
/// have holes.
///
/// The boundaries do not cross, and keep the material on their left: outer
/// boundaries run counter-clockwise and holes clockwise. This holds because every
/// region is the result of an operation of this type.
///
/// ```
/// use slicerin_kernel::{Arc2, Curve2, FillRule, Path2, Point2, Region2, Tolerance};
///
/// let tolerance = Tolerance::default();
/// let disc = |x, radius| {
///     let circle = Arc2::circle(Point2::new(x, 0.0), radius).unwrap();
///     let path = Path2::from(Curve2::from(circle));
///     Region2::from_loops(&[path], FillRule::NonZero, &tolerance).unwrap().region
/// };
/// let ring = disc(0.0, 10.0).difference(&disc(0.0, 5.0), &tolerance).unwrap().region;
/// assert_eq!(ring.parts()[0].holes().len(), 1);
/// assert!((ring.area(1e-9) - 75.0 * std::f64::consts::PI).abs() < 1e-9);
/// ```
///
/// # References
///
/// - [Boolean operations on polygons](https://en.wikipedia.org/wiki/Boolean_operations_on_polygons)
#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct Region2 {
    pub(crate) parts: Vec<Part>,
}

/// A connected part of a region.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Part {
    pub(crate) outer: Path2,
    pub(crate) holes: Vec<Path2>,
}

impl Part {
    /// The outer boundary, counter-clockwise.
    pub fn outer(&self) -> &Path2 {
        &self.outer
    }

    /// The boundaries of the holes, clockwise.
    pub fn holes(&self) -> &[Path2] {
        &self.holes
    }

    /// All boundaries, the outer one first.
    pub fn loops(&self) -> impl Iterator<Item = &Path2> {
        std::iter::once(&self.outer).chain(&self.holes)
    }
}

impl From<Part> for Region2 {
    fn from(part: Part) -> Self {
        Self { parts: vec![part] }
    }
}

impl Region2 {
    /// The region without points.
    pub const EMPTY: Self = Self { parts: Vec::new() };

    /// The connected parts, in no particular order.
    pub fn parts(&self) -> &[Part] {
        &self.parts
    }

    /// All boundaries of all parts.
    pub fn loops(&self) -> impl Iterator<Item = &Path2> {
        self.parts.iter().flat_map(Part::loops)
    }

    /// Whether the region has no points.
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Area in mm², with an estimated error below `tolerance` mm².
    ///
    /// # References
    ///
    /// - [Green's theorem](https://en.wikipedia.org/wiki/Green%27s_theorem#Area_calculation)
    pub fn area(&self, tolerance: f64) -> f64 {
        let share = tolerance / self.loops().count().max(1) as f64;
        self.loops()
            .map(|path| path.area_integral(share) + closing(path).area_integral(share))
            .sum()
    }

    /// Total length of all boundaries in mm, with an estimated error below
    /// `tolerance`.
    ///
    /// # References
    ///
    /// - [Arc length](https://en.wikipedia.org/wiki/Arc_length)
    pub fn perimeter(&self, tolerance: f64) -> f64 {
        let share = tolerance / self.loops().count().max(1) as f64;
        self.loops().map(|path| path.length(share)).sum()
    }

    /// Centre of mass, or `None` if the region is empty. Its estimated error is
    /// below `tolerance` mm.
    ///
    /// # References
    ///
    /// - [Centroid](https://en.wikipedia.org/wiki/Centroid)
    pub fn centroid(&self, tolerance: f64) -> Option<Point2> {
        let area = self.area(tolerance);
        let share = tolerance * area / self.loops().count().max(1) as f64;
        let moment = self
            .loops()
            .map(|path| path.moment_integral(share) + closing(path).moment_integral(share))
            .fold(Vec2::ZERO, |sum, moment| sum + moment);
        (area > 0.0).then(|| Point2::ORIGIN + moment / area)
    }

    /// A box that contains the region and extends at most `tolerance` beyond it on
    /// each side, or `None` if the region is empty.
    ///
    /// # References
    ///
    /// - [Minimum bounding box](https://en.wikipedia.org/wiki/Minimum_bounding_box)
    pub fn bounds(&self, tolerance: f64) -> Option<Bounds2> {
        let outer = self.parts.iter().map(|part| part.outer.bounds(tolerance));
        outer.reduce(Bounds2::union)
    }

    /// This region after an affine transform, or `None` if the transform cannot be
    /// inverted, because it would flatten the region.
    ///
    /// Boundaries are reversed if the transform mirrors, to keep the material on
    /// their left.
    ///
    /// # References
    ///
    /// - [Affine transformation](https://en.wikipedia.org/wiki/Affine_transformation)
    pub fn transformed(&self, transform: &Affine2) -> Option<Self> {
        let determinant = transform.determinant();
        if !determinant.is_normal() {
            return None;
        }
        let apply = |path: &Path2| {
            let path = path.transformed(transform);
            if determinant < 0.0 {
                path.reversed()
            } else {
                path
            }
        };
        let parts = self.parts.iter().map(|part| Part {
            outer: apply(&part.outer),
            holes: part.holes.iter().map(apply).collect(),
        });
        Some(Self {
            parts: parts.collect(),
        })
    }
}

/// The straight line that closes a loop.
pub(crate) fn closing(path: &Path2) -> Line<Point2> {
    Line::new(path.end(), path.start())
}

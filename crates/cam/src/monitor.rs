//! What a planner tells the program that called it, and what it asks.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_kernel::{NoteKind, Path2, Point2};

/// Follows a planner while it works. All methods do nothing by default, so `()` is a
/// monitor that ignores everything.
///
/// The methods take `&self`, because a planner may only lend it. Implementations that
/// collect something need a [`RefCell`](std::cell::RefCell).
///
/// # References
///
/// - [Observer pattern](https://en.wikipedia.org/wiki/Observer_pattern)
pub trait Monitor {
    /// The part of the work that is done, from 0 to 1. It never decreases.
    fn progress(&self, _share: f64) {}

    /// Something that the user should know, although the result can be used.
    fn diagnostic(&self, _diagnostic: Diagnostic) {}

    /// Whether to stop. The planner asks at least once per layer.
    fn is_cancelled(&self) -> bool {
        false
    }

    /// An intermediate result, to look at while debugging.
    fn stage(&self, _stage: Stage) {}
}

impl Monitor for () {}

/// An intermediate result of one layer.
#[derive(Debug, Clone, Copy)]
pub struct Stage<'a> {
    /// The layer, counted from zero.
    pub layer: usize,
    /// What it is, such as `walls`. It can be used as part of a file name.
    pub name: &'static str,
    /// The curves, in the coordinates of the layer.
    pub paths: &'a [Path2],
}

/// A warning about a place of the part.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Diagnostic {
    /// What happened.
    pub code: DiagnosticCode,
    /// The layer, counted from zero.
    pub layer: usize,
    /// Where, in the coordinates of the layer.
    pub position: Point2,
}

/// What a [`Diagnostic`] is about.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum DiagnosticCode {
    /// The surface has a hole, so a line of the section encloses nothing.
    OpenSurface,
    /// The surface has a gap that was small enough to close.
    ClosedGap,
    /// A part or a hole was thinner than the tolerance.
    DroppedDetail,
    /// Curves could not be cut as exactly as usual.
    LessExact,
    /// The part is thinner here than the tool can make.
    ThinFeature,
    /// A part of the layer starts in the air, without anything below.
    Floating,
    /// The layer is so small that it is hot when the next one starts.
    ShortLayer,
}

impl From<NoteKind> for DiagnosticCode {
    fn from(kind: NoteKind) -> Self {
        match kind {
            NoteKind::OpenBoundary => Self::OpenSurface,
            NoteKind::ClosedGap => Self::ClosedGap,
            NoteKind::DroppedLoop => Self::DroppedDetail,
            NoteKind::LooseJoint | NoteKind::UnprovenCrossing | NoteKind::LostCurves => {
                Self::LessExact
            }
        }
    }
}

impl fmt::Display for DiagnosticCode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::OpenSurface => "the surface has a hole here, so a line was left out",
            Self::ClosedGap => "a small gap in the surface was closed",
            Self::DroppedDetail => "a part or hole thinner than the tolerance was left out",
            Self::LessExact => "the section is less exact here",
            Self::ThinFeature => "the part is too thin here, so it was left out",
            Self::Floating => "a part of the layer starts in the air, so it needs supports",
            Self::ShortLayer => "the layer has less time to cool than requested",
        })
    }
}

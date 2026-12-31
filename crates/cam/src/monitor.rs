//! What a planner tells the program that called it, and what it asks.

use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_kernel::{Note, NoteKind, Path2, Point2};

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

/// Follows one part of a longer work. Its progress from 0 to 1 becomes a range of the whole.
#[derive(Clone, Copy)]
pub struct Portion<'a> {
    inner: &'a dyn Monitor,
    range: [f64; 2],
}

impl<'a> Portion<'a> {
    /// The part of the work from one share of the whole to another one.
    pub fn new(inner: &'a dyn Monitor, range: [f64; 2]) -> Self {
        Self { inner, range }
    }

    /// One of several steps that take about as long as each other.
    pub fn step(inner: &'a dyn Monitor, index: usize, count: usize) -> Self {
        let share = |index: usize| index as f64 / count.max(1) as f64;
        Self::new(inner, [share(index), share(index + 1)])
    }
}

impl Monitor for Portion<'_> {
    fn progress(&self, share: f64) {
        let [from, to] = self.range;
        self.inner
            .progress(from + (to - from) * share.clamp(0.0, 1.0));
    }
    fn diagnostic(&self, diagnostic: Diagnostic) {
        self.inner.diagnostic(diagnostic);
    }
    fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }
    fn stage(&self, stage: Stage) {
        self.inner.stage(stage);
    }
}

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
    /// Width and depth of the place, in mm, if it has a size.
    pub size: Option<[f64; 2]>,
    /// More about a piece that starts in the air.
    pub floating: Option<FloatingPiece>,
    /// The numbers that it was decided with.
    pub evidence: Option<Evidence>,
}

/// The numbers that a [`Diagnostic`] was decided with: what was found, and what it was compared
/// with.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Evidence {
    /// A distance of the outline and the tolerance that it was compared with.
    Distance {
        /// What was found, in mm. For an open surface, the distance between both ends of the
        /// line; for a closed gap or a loose joint, its width; for a crossing, the distance
        /// between both curves; for a dropped detail, its area divided by its perimeter.
        found_mm: f64,
        /// The tolerance, in mm.
        limit_mm: f64,
    },
    /// A place that stays empty because it is too thin.
    Thin {
        /// Its area, in mm².
        area_mm2: f64,
        /// The width of a rectangle with the same area and perimeter, in mm.
        width_mm: f64,
        /// The narrowest bead that the settings allow in this layer, in mm.
        narrowest_bead_mm: f64,
        /// Smaller places are not reported: the square of the usual bead, in mm².
        limit_mm2: f64,
    },
    /// A piece without anything below.
    Floating {
        /// Its area, in mm². None of it lies on the layer below.
        area_mm2: f64,
        /// The width of the usual bead, in mm.
        bead_mm: f64,
    },
    /// A layer that is too short to cool. The times do not include the acceleration.
    ShortLayer {
        /// How long it takes at the lowest allowed speed, in seconds.
        time_s: f64,
        /// The part of that time in which nothing is printed, in seconds.
        moving_s: f64,
        /// The least time that the settings ask for, in seconds.
        required_s: f64,
        /// The length of everything that is printed, in mm.
        length_mm: f64,
        /// The speed that would take the required time, in mm/s.
        needed_mm_s: f64,
        /// The lowest speed that the settings allow, in mm/s.
        lowest_mm_s: f64,
    },
}

/// What happens with a piece of a layer that has nothing below.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FloatingPiece {
    /// Whether it is large enough to print something in this layer.
    pub is_printed: bool,
    /// The first layer above, counted from zero, where it is connected to another piece. `None`
    /// if there is none among the next [`LAYERS_AHEAD`](Self::LAYERS_AHEAD).
    pub joins: Option<usize>,
}

impl FloatingPiece {
    /// How many layers above a floating piece are examined.
    pub const LAYERS_AHEAD: usize = 20;
}

/// How much a [`Diagnostic`] matters.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema,
)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// The print is not affected, so there is nothing to do.
    Harmless,
    /// The print may fail or differ from the model.
    Warning,
}

impl Diagnostic {
    /// A diagnostic about a point.
    pub fn new(code: DiagnosticCode, layer: usize, position: Point2) -> Self {
        Self {
            code,
            layer,
            position,
            size: None,
            floating: None,
            evidence: None,
        }
    }

    /// The diagnostic for a note about the section of a layer.
    pub fn from_note(note: Note, layer: usize) -> Self {
        Self {
            evidence: note.measured.map(|measured| Evidence::Distance {
                found_mm: measured.value,
                limit_mm: measured.limit,
            }),
            ..Self::new(note.kind.into(), layer, note.position)
        }
    }

    /// How much it matters.
    ///
    /// A floating piece is harmless if nothing of it is printed and the next layer already
    /// connects it, because then no bead is ever laid in the air on its own.
    pub fn severity(&self) -> Severity {
        match self.code {
            DiagnosticCode::ClosedGap
            | DiagnosticCode::DroppedDetail
            | DiagnosticCode::LooseJoint
            | DiagnosticCode::UnprovenCrossing
            | DiagnosticCode::LostCurves
            | DiagnosticCode::NothingToFollow => Severity::Harmless,
            DiagnosticCode::Floating
                if self.floating.is_some_and(|piece| {
                    !piece.is_printed && piece.joins == Some(self.layer + 1)
                }) =>
            {
                Severity::Harmless
            }
            DiagnosticCode::OpenSurface
            | DiagnosticCode::ThinFeature
            | DiagnosticCode::Floating
            | DiagnosticCode::ShortLayer
            | DiagnosticCode::NoRoomToPrime
            | DiagnosticCode::PartsTooClose
            | DiagnosticCode::CutterTooLarge
            | DiagnosticCode::UnevenPart
            | DiagnosticCode::HiddenSurface
            | DiagnosticCode::UnfinishedSurface
            | DiagnosticCode::WeakHold
            | DiagnosticCode::OnlySinking
            | DiagnosticCode::LooseSupport
            | DiagnosticCode::PartlyFollowed => Severity::Warning,
        }
    }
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
    /// Two curves of the outline almost touch, and a tiny gap remains between their ends.
    LooseJoint,
    /// Two curves of the outline are almost parallel where they cross, so the exact point is
    /// not proven.
    UnprovenCrossing,
    /// A line of the outline has short straight sides instead of its curves.
    LostCurves,
    /// The part is thinner here than the tool can make.
    ThinFeature,
    /// A part of the layer starts in the air, without anything below.
    Floating,
    /// The layer is so small that it is hot when the next one starts.
    ShortLayer,
    /// Something else is where the prime line would be.
    NoRoomToPrime,
    /// Two parts are so close that the cut around one goes into the other.
    PartsTooClose,
    /// The cutter does not fit between two walls, so material is left there.
    CutterTooLarge,
    /// The outline of a part changes with the height, but a beam cuts the same one at all heights.
    UnevenPart,
    /// No side of the part that the machine can turn up reaches this surface.
    HiddenSurface,
    /// A tool that leans could not finish a part of the surface.
    UnfinishedSurface,
    /// The part hardly touches the material that holds it.
    WeakHold,
    /// The layers should follow the top of the part, but flat ones are as good for it.
    NothingToFollow,
    /// The layers follow only a part of the top.
    PartlyFollowed,
    /// The beads that follow the surface cannot rise.
    OnlySinking,
    /// A support had nothing to stand on, so it was left out from there up.
    LooseSupport,
}

impl DiagnosticCode {
    /// Why it happens and what it means for the print, if it matters this much.
    pub fn cause(self, severity: Severity) -> &'static str {
        match self {
            Self::OpenSurface => {
                "The triangles of the model do not close here, so the line of the section has no \
                 inside and nothing is printed for it. Walls may be missing in these layers."
            }
            Self::ClosedGap => {
                "Neighbouring triangles of the model are a few thousandths of a millimetre apart. \
                 They were joined, which cannot be seen in the print."
            }
            Self::DroppedDetail => {
                "The model has a sliver here of about two thousandths of a millimetre, much \
                 thinner than any bead. Leaving it out cannot be seen in the print."
            }
            Self::LooseJoint => {
                "Short sides of the model were replaced by arcs, and an arc is almost in line \
                 with its neighbour. A gap of at most a few hundredths of a millimetre remains \
                 between their ends. This is usual in small relief such as text or logos, and it \
                 cannot be seen in the print."
            }
            Self::UnprovenCrossing => {
                "Two lines of the outline cross at a very small angle, so the exact point is \
                 uncertain by some thousandths of a millimetre. This cannot be seen in the print."
            }
            Self::LostCurves => {
                "The curves of this outline are so close together that they could not be \
                 recovered. It has short straight sides, some thousandths of a millimetre away \
                 from the curves. This cannot be seen in the print."
            }
            Self::ThinFeature => {
                "The model is narrower here than the narrowest bead that the settings allow, so \
                 this place stays empty."
            }
            Self::Floating if severity == Severity::Harmless => {
                "This piece of the layer touches nothing in the layer below, but it is smaller than \
                 a bead, so nothing is printed there. The next layer already connects it to the \
                 part. It happens where small relief, such as text or a logo, begins on a wall."
            }
            Self::Floating => {
                "This piece of the layer touches nothing in the layer below, so the nozzle would \
                 lay the filament in the air. It happens where relief, text or an overhang begins."
            }
            Self::ShortLayer => {
                "Even at the lowest speed that the settings allow, the layer takes less than the \
                 minimum time. The plastic is still soft when the next layer starts, so small \
                 parts may lose their shape."
            }
            Self::NoRoomToPrime => {
                "Something of the first layer is in the way of the prime line, or the bed is too \
                 small for it. The nozzle is not cleaned before the print."
            }
            Self::PartsTooClose => {
                "The cut around one part goes through the edge of another one, because there is less \
                 room between them than the cut is wide."
            }
            Self::CutterTooLarge => {
                "The cutter does not fit between the walls here, so some material that is not part of \
                 the model remains."
            }
            Self::UnevenPart => {
                "The part does not have the same outline at all heights, because of a step, a slope or \
                 a pocket. The beam cuts straight down, so everything gets the outline at half the \
                 height of the part."
            }
            Self::HiddenSurface => {
                "Something is above this surface from each side that the machine can turn up, so \
                 material is left there."
            }
            Self::UnfinishedSurface => {
                "At any inclination, the finisher or its holder would touch the part, the table or too much \
                 material here, so the allowance for the finish is left."
            }
            Self::WeakHold => {
                "Only a small area of the part is connected with the material in the chuck or on the \
                 table. It may break off while it is milled."
            }
            Self::PartlyFollowed => {
                "A part of the top keeps its steps, because the layers would be too thin, too thick or too steep there, or \
                 would rise into the print head beside the nozzle."
            }
            Self::OnlySinking => {
                "The highest bead that the settings allow is not higher than a layer. So the beads on a slope only go down \
                 to the surface, never up, and about half of each step stays."
            }
            Self::LooseSupport => {
                "Nothing is below this support, neither the bed nor the part nor a wider piece of the support, so its beads would \
                 be laid in the air. It was left out from here up, and what it should hold up hangs."
            }
            Self::NothingToFollow => {
                "Following the surface helps where the top of the part is almost level but not flat. This part has no such \
                 surface that is large enough, or its slope is more than the head allows, so its layers are flat."
            }
        }
    }

    /// What the user can do about it, or nothing if it never needs anything.
    pub fn advice(self) -> Option<&'static str> {
        match self {
            Self::ClosedGap
            | Self::DroppedDetail
            | Self::LooseJoint
            | Self::UnprovenCrossing
            | Self::LostCurves => None,
            Self::OpenSurface => {
                Some("Close the hole in the program where the model was made, and export it again.")
            }
            Self::ThinFeature => Some(
                "Make this place thicker in the model, make the smallest bead width smaller, or \
                 use a thinner nozzle.",
            ),
            Self::Floating => Some(
                "Turn the supports on, turn the part so that this place grows from something \
                 below, or give it a slope of 45° in the model.",
            ),
            Self::ShortLayer => Some(
                "Print several parts at the same time, so that each layer takes longer, or make \
                 the smallest print speed lower.",
            ),
            Self::NoRoomToPrime => Some(
                "Choose another side of the bed for the prime line, make it shorter, or move the \
                 parts.",
            ),
            Self::PartsTooClose => Some("Move the parts apart, or arrange them with a larger gap."),
            Self::CutterTooLarge => {
                Some("Use a thinner cutter, or make this place of the model wider.")
            }
            Self::UnevenPart => {
                Some("Print or mill the part, or cut it from several sheets with one outline each.")
            }
            Self::HiddenSurface => Some(
                "Lay the part on another side, allow more sides or a larger tilt, or mill the rest \
                 with another setup.",
            ),
            Self::UnfinishedSurface => Some(
                "Use a longer or thinner finisher, a thinner holder or more foot, or allow a larger tilt.",
            ),
            Self::WeakHold => {
                Some("Turn the part so that a large flat face of it is at the table or the chuck.")
            }
            Self::PartlyFollowed => Some(
                "Measure how far the nozzle comes out below the head and how wide the head is, and put both into the \
                 settings of the printer: the usual values are careful. Thinner and thicker layers also help.",
            ),
            Self::OnlySinking => Some(
                "Make the largest layer height at least half more than the layer height, or use thinner layers. A bead can \
                 be at most as high as wide.",
            ),
            Self::LooseSupport => Some(
                "Look at this place in the preview. Turn the part, try the other form of supports, or make the distance between \
                 the supports and the sides of the part smaller.",
            ),
            Self::NothingToFollow => Some(
                "Nothing has to be done. Turn the part or allow more slope if the print should follow its surface.",
            ),
        }
    }
}

impl From<NoteKind> for DiagnosticCode {
    fn from(kind: NoteKind) -> Self {
        match kind {
            NoteKind::OpenBoundary => Self::OpenSurface,
            NoteKind::ClosedGap => Self::ClosedGap,
            NoteKind::DroppedLoop => Self::DroppedDetail,
            NoteKind::LooseJoint => Self::LooseJoint,
            NoteKind::UnprovenCrossing => Self::UnprovenCrossing,
            NoteKind::LostCurves => Self::LostCurves,
        }
    }
}

impl fmt::Display for DiagnosticCode {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(match self {
            Self::OpenSurface => "the surface has a hole here, so a line was left out",
            Self::ClosedGap => "a small gap in the surface was closed",
            Self::DroppedDetail => "a part or hole thinner than the tolerance was left out",
            Self::LooseJoint => "two curves of the outline do not meet exactly",
            Self::UnprovenCrossing => "the exact crossing of two curves is not proven",
            Self::LostCurves => "an outline has straight sides instead of curves",
            Self::ThinFeature => "the part is too thin here, so it was left out",
            Self::Floating => "a part of the layer starts in the air",
            Self::ShortLayer => "the layer has less time to cool than requested",
            Self::NoRoomToPrime => "the prime line has no room, so it was left out",
            Self::PartsTooClose => "the cut around a part goes into another one",
            Self::CutterTooLarge => "the cutter does not fit here, so material is left",
            Self::UnevenPart => "the part has other outlines above or below the cut",
            Self::HiddenSurface => "no side of the part reaches this surface",
            Self::UnfinishedSurface => "the finisher does not reach a part of the surface",
            Self::WeakHold => "the part hardly touches what holds it",
            Self::PartlyFollowed => "the layers follow only a part of the top",
            Self::OnlySinking => "the beads can only sink to the surface, not rise to it",
            Self::LooseSupport => "a support had nothing to stand on, so it was cut off",
            Self::NothingToFollow => {
                "flat layers are as good for this part, so the print does not follow its surface"
            }
        })
    }
}

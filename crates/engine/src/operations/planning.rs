//! From an object to a program.

use std::cell::RefCell;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::{Diagnostic, DiagnosticCode, Evidence, Monitor, Severity, Stage};
use slicerin_fdm::{FdmInput, FdmPart, FdmSettings, LayerPlan, PlanError, Preparation};
use slicerin_kernel::Point2;
use slicerin_motion::Program;

use super::{Effect, Operation};
use crate::document::ObjectId;
use crate::error::OperationError;
use crate::session::{Plan, Session};

/// Identifies a plan. Only the latest one is kept, because plans are large.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct PlanId(pub u32);

impl fmt::Display for PlanId {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        self.0.fmt(f)
    }
}

/// Plans how to print objects together, where they stand, with the current settings. Where
/// they overlap, they become one.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlanObjects {
    /// The objects. Without any, all objects of the document are printed.
    #[serde(default)]
    pub objects: Vec<ObjectId>,
}

/// A plan that can be verified and written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct PlanSummary {
    /// Its identifier, for other operations.
    pub plan: PlanId,
    /// Number of layers.
    pub layers: usize,
    /// Number of movements and other steps.
    pub steps: usize,
    /// Places where the print may not be as expected.
    pub diagnostics: Vec<DiagnosticGroup>,
}

/// Diagnostics of the same kind.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DiagnosticGroup {
    /// What happened.
    pub code: DiagnosticCode,
    /// How much the most serious one matters.
    pub severity: Severity,
    /// The code as a sentence.
    pub message: String,
    /// Why it happens and what it means for the print.
    pub cause: String,
    /// What the user can do about it, or nothing if there is no need.
    pub advice: Option<String>,
    /// How often.
    pub count: usize,
    /// The layer of the first one, counted from one.
    pub first_layer: usize,
    /// Position of the first one in that layer, in mm. For a plan, on the bed of the
    /// machine; for a section, in the coordinates of the object.
    pub first_position_mm: [f64; 2],
    /// The places, from the lowest one. The same place in consecutive layers is only there once.
    /// There are at most 50.
    pub places: Vec<DiagnosticPlace>,
    /// How many of `count` are in none of the places, because there are too many.
    pub not_listed: usize,
}

/// A place that a diagnostic is about, in one layer or in several consecutive ones.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct DiagnosticPlace {
    /// Its lowest layer, counted from one.
    pub first_layer: usize,
    /// Its highest layer, counted from one.
    pub last_layer: usize,
    /// Its middle in the lowest layer, in mm, with the coordinates of `first_position_mm`.
    pub position_mm: [f64; 3],
    /// Width and depth in the lowest layer, in mm, if it is more than a point.
    pub size_mm: Option<[f64; 2]>,
    /// How much it matters.
    pub severity: Severity,
    /// For a piece that starts in the air: whether it is large enough to print something in its
    /// lowest layer.
    pub is_printed: Option<bool>,
    /// For a piece that starts in the air: the layer, counted from one, where it is connected to
    /// another piece. Nothing if that does not happen in the next 20 layers.
    pub joins_layer: Option<usize>,
    /// The numbers that it was decided with, in its lowest layer.
    pub evidence: Option<Evidence>,
}

/// One diagnostic of a plan, exactly where it happened. The groups only have the first layer of
/// each place, and not all places.
///
/// It is not in the response of an operation, because there may be thousands.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Occurrence {
    /// What happened, with its layer counted from zero.
    pub diagnostic: Diagnostic,
    /// The position of its group in [`PlanSummary::diagnostics`].
    pub group: usize,
    /// The position of its place in that group, unless it is not listed.
    pub place: Option<usize>,
}

/// The most places of a group.
const MOST_PLACES: usize = 50;

/// How far a place may move from one layer to the next one, in mm.
const SAME_PLACE: f64 = 1.0;

impl DiagnosticPlace {
    /// Whether a diagnostic is about the same place in the next layer.
    fn continues(&self, found: &Diagnostic, latest: [f64; 2]) -> bool {
        // A layer that is too short is a place as a whole.
        let is_near = found.code == DiagnosticCode::ShortLayer
            || found.position.distance(Point2::new(latest[0], latest[1])) <= SAME_PLACE;
        // Layers of places are counted from one.
        self.last_layer == found.layer && self.severity == found.severity() && is_near
    }
}

/// Puts diagnostics of the same kind together, in the order in which they first appear. `height`
/// is the Z of a layer, counted from zero. Also returns where each one went.
pub fn group(
    diagnostics: impl IntoIterator<Item = Diagnostic>,
    height: impl Fn(usize) -> f64,
) -> (Vec<DiagnosticGroup>, Vec<Occurrence>) {
    let mut occurrences = Vec::new();
    let mut groups: Vec<DiagnosticGroup> = Vec::new();
    // Where each place of each group is in its highest layer.
    let mut latest: Vec<Vec<[f64; 2]>> = Vec::new();
    for found in diagnostics {
        let (code, severity) = (found.code, found.severity());
        let position = [found.position.x, found.position.y];
        let index = groups.iter().position(|group| group.code == code);
        let index = index.unwrap_or_else(|| {
            groups.push(DiagnosticGroup {
                code,
                severity,
                message: code.to_string(),
                cause: String::new(),
                advice: None,
                count: 0,
                first_layer: found.layer + 1,
                first_position_mm: position,
                places: Vec::new(),
                not_listed: 0,
            });
            latest.push(Vec::new());
            groups.len() - 1
        });
        let (group, latest) = (&mut groups[index], &mut latest[index]);
        group.count += 1;
        group.severity = group.severity.max(severity);
        group.cause = code.cause(group.severity).to_owned();
        if group.severity == Severity::Warning {
            group.advice = code.advice().map(str::to_owned);
        }
        let count = group.places.len();
        let places = group.places.iter_mut().zip(latest.iter_mut());
        let mut places = places.enumerate();
        let same = places.find(|(_, (place, at))| place.continues(&found, **at));
        let place = if let Some((number, (place, latest))) = same {
            place.last_layer += 1;
            *latest = position;
            Some(number)
        } else if count < MOST_PLACES {
            group.places.push(DiagnosticPlace {
                first_layer: found.layer + 1,
                last_layer: found.layer + 1,
                position_mm: [position[0], position[1], height(found.layer)],
                size_mm: found.size,
                severity,
                is_printed: found.floating.map(|piece| piece.is_printed),
                joins_layer: found.floating.and_then(|piece| Some(piece.joins? + 1)),
                evidence: found.evidence,
            });
            latest.push(position);
            Some(count)
        } else {
            group.not_listed += 1;
            None
        };
        occurrences.push(Occurrence {
            diagnostic: found,
            group: index,
            place,
        });
    }
    (groups, occurrences)
}

/// Keeps the diagnostics and passes everything on.
struct Collector<'a> {
    inner: &'a dyn Monitor,
    diagnostics: RefCell<Vec<Diagnostic>>,
}

impl<'a> Collector<'a> {
    fn new(inner: &'a dyn Monitor) -> Self {
        Self {
            inner,
            diagnostics: RefCell::default(),
        }
    }
}

impl Monitor for Collector<'_> {
    fn progress(&self, share: f64) {
        self.inner.progress(share);
    }
    fn diagnostic(&self, diagnostic: Diagnostic) {
        self.diagnostics.borrow_mut().push(diagnostic);
        self.inner.diagnostic(diagnostic);
    }
    fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }
    fn stage(&self, stage: Stage) {
        self.inner.stage(stage);
    }
}

impl Operation for PlanObjects {
    type Response = PlanSummary;
    const NAME: &'static str = "plan_objects";
    const SUMMARY: &'static str =
        "Plans how to print objects where they stand, with the current settings.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(
        &self,
        session: &mut Session,
        monitor: &dyn Monitor,
    ) -> Result<PlanSummary, OperationError> {
        let collector = Collector::new(monitor);
        let prepared = prepare(self, session, &collector)?;
        let program = prepared.plan_all(&collector)?;
        let diagnostics = collector.diagnostics.into_inner();
        Ok(keep(session, &prepared, program, diagnostics))
    }
}

/// A plan whose layers are not planned yet. That is most of the work, and it can be shared by
/// several places that do not have the same memory, such as the workers of a browser: each one
/// prepares the same plan, plans some groups of layers, and one of them puts all together. The
/// result is that of [`PlanObjects`], whoever does each group.
///
/// It is not an operation, because it only makes sense in a program that is running.
#[derive(Debug)]
pub struct PreparedPlan {
    preparation: Preparation,
    settings: FdmSettings,
    diagnostics: Vec<Diagnostic>,
}

impl PreparedPlan {
    /// Number of groups of layers.
    pub fn group_count(&self) -> usize {
        self.preparation.group_count()
    }

    /// Plans a group of layers. The result is only for
    /// [`finish_plan`](Session::finish_plan) of this same version of the program.
    pub fn plan_group(&self, group: usize) -> Result<Vec<u8>, OperationError> {
        let layers = self.preparation.group(group);
        let first = layers.start;
        let plans = self.preparation.plan_layers(layers, &|| true)?;
        // Writing to memory only fails without memory.
        let written = postcard::to_allocvec(&plans);
        Ok(written.map_err(|_| PlanError::Missing { layer: first })?)
    }

    fn plan_all(&self, monitor: &dyn Monitor) -> Result<Program, PlanError> {
        slicerin_fdm::plan_prepared(&self.preparation, monitor)
    }
}

impl Session {
    /// Prepares a plan, to share the rest of the work.
    pub fn prepare_plan(
        &self,
        request: &PlanObjects,
        monitor: &dyn Monitor,
    ) -> Result<PreparedPlan, OperationError> {
        let collector = Collector::new(monitor);
        let mut prepared = prepare(request, self, &collector)?;
        prepared.diagnostics = collector.diagnostics.into_inner();
        Ok(prepared)
    }

    /// Puts all groups together, in their order. The plan is then the latest one of the session.
    pub fn finish_plan(
        &mut self,
        prepared: PreparedPlan,
        groups: impl IntoIterator<Item = Vec<u8>>,
        monitor: &dyn Monitor,
    ) -> Result<PlanSummary, OperationError> {
        let preparation = &prepared.preparation;
        let plans = groups.into_iter().enumerate().flat_map(|(group, written)| {
            let layers = preparation.group(group);
            let plans: Option<Vec<LayerPlan>> = postcard::from_bytes(&written).ok();
            let plans = plans.filter(|plans| plans.len() == layers.len());
            let missing = Err(PlanError::Missing {
                layer: layers.start,
            });
            plans.map_or_else(
                || vec![missing],
                |plans| plans.into_iter().map(Ok).collect(),
            )
        });
        let collector = Collector::new(monitor);
        let program = preparation.finish(plans, &collector)?;
        let mut diagnostics = prepared.diagnostics.clone();
        diagnostics.extend(collector.diagnostics.into_inner());
        Ok(keep(self, &prepared, program, diagnostics))
    }
}

/// Cuts the objects into layers.
fn prepare(
    request: &PlanObjects,
    session: &Session,
    monitor: &dyn Monitor,
) -> Result<PreparedPlan, OperationError> {
    let document = session.document();
    let mut objects = request.objects.clone();
    if objects.is_empty() {
        objects = document.objects.keys().copied().collect();
    }
    // The same object twice is one object.
    objects.sort();
    objects.dedup();
    if objects.is_empty() {
        return Err(OperationError::NoObjects);
    }
    let mut solids = Vec::new();
    for object in objects {
        let placed = document.object(object)?;
        solids.push((placed.solid(&session.tolerance)?, placed.placement));
    }
    let settings = *session.settings();
    let machine = &settings.machine;
    let parts = solids.iter().map(|(solid, placement)| FdmPart {
        solid,
        origin: placement.origin(solid, machine.bed_width_mm, machine.bed_depth_mm),
    });
    let parts: Vec<_> = parts.collect();
    let input = FdmInput {
        parts: &parts,
        tolerance: &session.tolerance,
    };
    Ok(PreparedPlan {
        preparation: Preparation::new(&input, &settings, monitor)?,
        settings,
        diagnostics: Vec::new(),
    })
}

/// Makes a program the latest plan of a session.
fn keep(
    session: &mut Session,
    prepared: &PreparedPlan,
    program: Program,
    diagnostics: Vec<Diagnostic>,
) -> PlanSummary {
    let previous = session.plan.as_ref().map_or(0, |plan| plan.id.0);
    let id = PlanId(previous.wrapping_add(1));
    let tops: Vec<f64> = prepared.preparation.tops().collect();
    let (diagnostics, occurrences) = group(diagnostics, |layer| {
        tops.get(layer).copied().unwrap_or_default()
    });
    let summary = PlanSummary {
        plan: id,
        layers: tops.len(),
        steps: program.steps.len(),
        diagnostics,
    };
    session.plan = Some(Plan {
        id,
        program,
        settings: prepared.settings,
        tops,
        occurrences,
    });
    summary
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn a_place_in_consecutive_layers_is_one_place() {
        let thin = |layer: usize, x: f64| {
            Diagnostic::new(DiagnosticCode::ThinFeature, layer, Point2::new(x, 0.0))
        };
        // Two places side by side, of which one leans, and one of them again further up.
        let found = [
            thin(4, 0.0),
            thin(4, 9.0),
            thin(5, 0.8),
            thin(5, 9.0),
            thin(6, 1.6),
            thin(9, 9.0),
        ];
        let (groups, occurrences) = group(found, |layer| layer as f64);
        // Each one is still there, with its own position.
        let went = occurrences.iter().map(|one| one.place);
        assert!(went.eq([0, 1, 0, 1, 0, 2].map(Some)));
        assert_eq!(occurrences[4].diagnostic, found[4]);
        assert_eq!(groups.len(), 1);
        let places = groups[0].places.iter();
        let places: Vec<_> = places
            .map(|place| (place.first_layer, place.last_layer, place.position_mm))
            .collect();
        let expected = [
            (5, 7, [0.0, 0.0, 4.0]),
            (5, 6, [9.0, 0.0, 4.0]),
            (10, 10, [9.0, 0.0, 9.0]),
        ];
        assert_eq!(places, expected);
        assert_eq!((groups[0].count, groups[0].not_listed), (6, 0));
        assert!(groups[0].advice.is_some());
    }

    #[test]
    fn too_many_places_are_only_counted() {
        let point = |i: usize| Point2::new(10.0 * i as f64, 0.0);
        let found = (0..80).map(|i| Diagnostic::new(DiagnosticCode::LooseJoint, 0, point(i)));
        let (groups, occurrences) = group(found, |_| 0.2);
        assert_eq!(occurrences.len(), 80);
        assert_eq!(
            (occurrences[49].place, occurrences[50].place),
            (Some(49), None)
        );
        assert_eq!(groups[0].places.len(), MOST_PLACES);
        assert_eq!((groups[0].count, groups[0].not_listed), (80, 30));
        assert_eq!(groups[0].severity, Severity::Harmless);
        assert_eq!(groups[0].advice, None);
    }
}

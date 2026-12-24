//! From an object to a program.

use std::cell::RefCell;
use std::fmt;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::{Diagnostic, DiagnosticCode, Monitor, Stage};
use slicerin_fdm::{FdmInput, FdmPart, FdmSettings, LayerPlan, PlanError, Preparation};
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
    /// The same as a sentence.
    pub message: String,
    /// How often.
    pub count: usize,
    /// The layer of the first one, counted from one.
    pub first_layer: usize,
    /// Position of the first one in that layer, in mm. For a plan, on the bed of the
    /// machine; for a section, in the coordinates of the object.
    pub first_position_mm: [f64; 2],
}

/// Puts diagnostics of the same kind together, in the order in which they first appear.
pub fn group(diagnostics: impl IntoIterator<Item = Diagnostic>) -> Vec<DiagnosticGroup> {
    let mut groups: Vec<DiagnosticGroup> = Vec::new();
    for Diagnostic {
        code,
        layer,
        position,
    } in diagnostics
    {
        match groups.iter_mut().find(|group| group.code == code) {
            Some(group) => group.count += 1,
            None => groups.push(DiagnosticGroup {
                code,
                message: code.to_string(),
                count: 1,
                first_layer: layer + 1,
                first_position_mm: [position.x, position.y],
            }),
        }
    }
    groups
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
    let summary = PlanSummary {
        plan: id,
        layers: tops.len(),
        steps: program.steps.len(),
        diagnostics: group(diagnostics),
    };
    session.plan = Some(Plan {
        id,
        program,
        settings: prepared.settings,
        tops,
    });
    summary
}

//! The state that operations work on.

use std::sync::Arc;

use slicerin_cam::monitor::Monitor;
use slicerin_fdm::FdmSettings;
use slicerin_kernel::Tolerance;
use slicerin_motion::{Program, Verified, verify};

use crate::document::{Document, Form, History, ObjectId};
use crate::error::OperationError;
use crate::operations::{Effect, Occurrence, Operation, PlanId, materials};
use crate::recipe::ReadyScan;
use crate::stages::{StageFile, motion_files};

/// A document, its history and the latest plan. It has no user interface and touches no
/// files.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Session {
    pub(crate) history: History,
    pub(crate) plan: Option<Plan>,
    pub(crate) tolerance: Tolerance,
    /// Surfaces of scans that something else has calculated.
    pub(crate) ready_scans: Vec<Arc<ReadyScan>>,
    /// Whether scans are never calculated here.
    pub(crate) is_deferring: bool,
}

/// A program with the settings that it was made with, which may have changed since.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Plan {
    pub id: PlanId,
    pub program: Program,
    pub settings: FdmSettings,
    /// The top of each layer, in mm.
    pub tops: Vec<f64>,
    /// All its diagnostics.
    pub occurrences: Vec<Occurrence>,
}

impl Plan {
    /// The top of a layer, counted from one, in mm.
    pub fn top(&self, layer: usize) -> Result<f64, OperationError> {
        let count = self.tops.len();
        let top = layer.checked_sub(1).and_then(|index| self.tops.get(index));
        top.copied()
            .ok_or(OperationError::NoSuchLayer { layer, count })
    }

    /// Checks that the program is safe for its machine.
    pub fn verify(&self, tolerance: &Tolerance) -> Result<Verified<'_>, OperationError> {
        let machine = self.settings.machine();
        verify(&self.program, &machine, tolerance).map_err(OperationError::Unsafe)
    }
}

impl Session {
    /// Does what a request asks for. If it fails, the document does not change.
    pub fn run<O: Operation>(
        &mut self,
        operation: &O,
        monitor: &dyn Monitor,
    ) -> Result<O::Response, OperationError> {
        /// More results of scans than these are only kept until the objects that need them are
        /// there.
        const MOST_SCANS: usize = 8;
        let response = operation.run(self, monitor)?;
        if O::EFFECT != Effect::ReadOnly {
            let extra = self.ready_scans.len().saturating_sub(MOST_SCANS);
            self.ready_scans.drain(..extra);
        }
        Ok(response)
    }

    /// The current settings.
    pub fn settings(&self) -> &FdmSettings {
        &self.document().settings
    }

    /// The plan that operations can use, if there is one.
    pub fn latest_plan(&self) -> Option<PlanId> {
        self.plan.as_ref().map(|plan| plan.id)
    }

    /// Whether nothing was done yet, so that nothing can be lost.
    pub fn is_untouched(&self) -> bool {
        self.depth() == (0, 0) && self.document().objects.is_empty()
    }

    /// How many changes can be undone and redone.
    pub fn depth(&self) -> (usize, usize) {
        self.history.depth()
    }

    /// From now on, an operation that needs the surface of a scan fails with
    /// [`OperationError::NeedsScan`] instead of calculating it, which takes long. The host lets
    /// something else do it, gives the result to [`add_scan`](Self::add_scan) and tries again.
    pub fn defer_scans(&mut self) {
        self.is_deferring = true;
    }

    /// Takes the result of [`scan_surface`](crate::scan_surface), so that it is not calculated
    /// again.
    pub fn add_scan(&mut self, surface: &[u8]) -> Result<(), OperationError> {
        let ready = ReadyScan::unpack(surface, &self.tolerance)?;
        self.ready_scans.push(Arc::new(ready));
        Ok(())
    }

    /// The surfaces of all scans of the document, for [`add_scan`](Self::add_scan) of a session that
    /// opens the same document.
    pub fn scan_surfaces(&self) -> Result<Vec<Vec<u8>>, OperationError> {
        let materials = materials(self);
        let surfaces = materials.scans.iter().map(|scanned| {
            let ready = ReadyScan {
                request: scanned.request.clone(),
                solid: scanned.solid.clone(),
                summary: scanned.summary.clone(),
            };
            ready.pack()
        });
        surfaces.collect()
    }

    /// The form of an object, to compare it with an earlier one.
    pub fn form(&self, object: ObjectId) -> Result<Form, OperationError> {
        let placed = self.document().object(object)?;
        Ok(Form(Arc::clone(&placed.object)))
    }

    /// Files that show the movements of a layer, counted from one, to look at while
    /// debugging. See [`stage_files`](crate::stage_files) for the other stages.
    pub fn motion_files(
        &self,
        plan: PlanId,
        layer: usize,
    ) -> Result<Vec<StageFile>, OperationError> {
        let plan = self.find_plan(plan)?;
        let top = plan.top(layer)?;
        Ok(motion_files(&plan.program, layer, top, &self.tolerance))
    }

    pub(crate) fn document(&self) -> &Document {
        self.history.current()
    }

    pub(crate) fn find_plan(&self, id: PlanId) -> Result<&Plan, OperationError> {
        let plan = self.plan.as_ref();
        plan.filter(|plan| plan.id == id)
            .ok_or(OperationError::NoSuchPlan {
                plan: id,
                latest: plan.map(|plan| plan.id),
            })
    }
}

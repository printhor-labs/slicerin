//! The state that operations work on.

use std::sync::Arc;

use slicerin_cam::monitor::Monitor;
use slicerin_kernel::{Bounds3, Obstacles, Tolerance, Vec3};
use slicerin_motion::{Machine, Program, Verified, verify_watched};

use crate::document::{Document, Form, History, ObjectId};
use crate::error::OperationError;
use crate::operations::{
    Effect, Occurrence, Operation, PlanId, PlanSummary, Selection, ToolLibrary, materials,
};
use crate::recipe::{
    ReadyFile, ReadyPart, ReadyScan, ReadySurface, Smoothed, pack_scan, pack_smooth,
};
use crate::settings::Settings;
use crate::stages::{StageFile, motion_files};

/// A document, its history and the latest plan. It has no user interface and touches no
/// files.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Session {
    pub(crate) history: History,
    pub(crate) plan: Option<Plan>,
    pub(crate) tolerance: Tolerance,
    /// The tools that the user keeps. They are not part of the document.
    pub(crate) tools: ToolLibrary,
    /// What the user or an assistant points at. It is not part of the document.
    pub(crate) selection: Option<Selection>,
    /// Surfaces of scans that something else has calculated.
    pub(crate) ready_scans: Vec<Arc<ReadyScan>>,
    /// Smooth surfaces that something else has calculated.
    pub(crate) ready_smooth: Vec<Arc<Smoothed>>,
    /// Parts that something else has made.
    pub(crate) ready_parts: Vec<Arc<ReadyPart>>,
    /// Files that something else has read.
    pub(crate) ready_files: Vec<Arc<ReadyFile>>,
    /// Whether nothing that takes long is done here.
    pub(crate) is_deferring: bool,
}

/// A program with the settings that it was made with, which may have changed since.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Plan {
    pub id: PlanId,
    pub summary: PlanSummary,
    pub program: Program,
    pub settings: Settings,
    /// What the program is for, with the material in it.
    pub machine: Machine,
    /// The height of each layer in the program, in mm, in the order in which they are made: upwards
    /// for a print, and downwards for a machine that removes material.
    pub tops: Vec<f64>,
    /// Height of the origin of the program above the bed, in mm.
    pub lift: f64,
    /// The material before milling, in the coordinates of the program.
    pub stock: Option<Bounds3>,
    /// The surface of the parts in the same coordinates, if the machine turns them.
    pub parts: Option<Arc<Obstacles>>,
    /// Where the G-code has its origin, in the coordinates of the program.
    pub origin: Vec3,
    /// All its diagnostics.
    pub occurrences: Vec<Occurrence>,
    /// The document that it was made from. It shares its objects, so it is cheap.
    pub document: Document,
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
    pub fn verify(
        &self,
        tolerance: &Tolerance,
        monitor: &dyn Monitor,
    ) -> Result<Verified<'_>, OperationError> {
        let progress = |share| monitor.progress(share);
        verify_watched(&self.program, &self.machine, tolerance, &progress)
            .map_err(OperationError::Unsafe)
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
            let extra = self.ready_smooth.len().saturating_sub(MOST_SCANS);
            self.ready_smooth.drain(..extra);
            self.ready_files.clear();
            self.forget_parts(MOST_SCANS);
        }
        Ok(response)
    }

    /// The current settings.
    pub fn settings(&self) -> &Settings {
        &self.document().settings
    }

    /// The tools that the user keeps between projects. The host stores them after a change.
    pub fn tools(&self) -> &ToolLibrary {
        &self.tools
    }

    /// Takes the tools that the host has stored.
    pub fn use_tools(&mut self, tools: ToolLibrary) {
        self.tools = tools;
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

    /// From now on, an operation that needs something that takes long fails with
    /// [`OperationError::NeedsScan`] instead of doing it: the surface of a scan, a part with more
    /// than a few simple steps, or a large file. The host lets something else do it, gives the
    /// result to [`add_scan`](Self::add_scan) and tries again, until there is an answer.
    pub fn defer_scans(&mut self) {
        self.is_deferring = true;
    }

    /// Takes the result of [`scan_surface`](crate::scan_surface), so that it is not calculated
    /// again.
    pub fn add_scan(&mut self, surface: &[u8]) -> Result<(), OperationError> {
        match ReadySurface::unpack(surface)? {
            ReadySurface::Scan(ready) => self.ready_scans.push(Arc::new(ready)),
            ReadySurface::Smooth(ready) => self.ready_smooth.push(Arc::new(ready)),
            ReadySurface::File(ready) => self.ready_files.push(Arc::new(ready)),
            ReadySurface::Part(ready, surfaces) => {
                for surface in surfaces {
                    self.add_scan(&surface)?;
                }
                self.ready_parts.push(Arc::from(ready));
            }
        }
        Ok(())
    }

    /// The surfaces of all scans of the document and the smooth ones, for [`add_scan`](Self::add_scan) of a session that
    /// opens the same document.
    pub fn scan_surfaces(&self) -> Result<Vec<Vec<u8>>, OperationError> {
        let materials = materials(self);
        let surfaces = materials
            .scans
            .iter()
            .map(|scanned| pack_scan(&scanned.request, &scanned.solid, &scanned.summary));
        let smoothed = materials.smoothed.iter();
        surfaces
            .chain(smoothed.map(|smoothed| pack_smooth(smoothed)))
            .chain(self.parts_in_use().map(|part| Ok(part.packed.to_vec())))
            .collect()
    }

    /// The parts of objects that something else has made.
    fn parts_in_use(&self) -> impl Iterator<Item = &Arc<ReadyPart>> {
        let is_used = |part: &&Arc<ReadyPart>| {
            let mut objects = self.document().objects.values();
            objects.any(|placed| placed.object.solid == part.solid)
        };
        self.ready_parts.iter().filter(is_used)
    }

    /// Forgets the older parts, unless an object is made of them.
    fn forget_parts(&mut self, kept: usize) {
        let extra = self.ready_parts.len().saturating_sub(kept);
        if extra > 0 {
            let old = self.parts_in_use().cloned().collect::<Vec<_>>();
            let mut index = 0;
            self.ready_parts.retain(|part| {
                index += 1;
                index > extra || old.iter().any(|used| Arc::ptr_eq(used, part))
            });
        }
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

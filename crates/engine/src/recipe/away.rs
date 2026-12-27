//! Parts and files that something else makes, because a user interface must not wait for them.
//!
//! A [`Session`](crate::Session) that [defers](crate::Session::defer_scans) never makes a part that
//! may take long. Its operation fails with a [`ScanJob`](super::ScanJob) instead, which has all that
//! is needed. Another instance of the program does it, and when its result is there, the same
//! operation finds everything ready.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::Monitor;
use slicerin_kernel::{PackedSolid, Repairs, Solid, Tolerance};

use super::build::{Effect, Materials, Workshop};
use super::scan::{ReadySurface, ScanJob, ScanRequest, pack, pack_scan, pack_smooth};
use super::smooth::SmoothKey;
use super::{FileReference, ModelReference, Recipe};
use crate::document::{Object, Origin, Turned};
use crate::error::OperationError;
use crate::sheet::Outlines;

/// An object of a file, for another instance.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PackedObject {
    title: String,
    model: ModelReference,
    form: PackedSolid,
    repairs: Repairs,
    outlines: Option<Outlines>,
}

impl PackedObject {
    pub fn new(object: &Object) -> Option<Self> {
        Some(Self {
            title: object.title.clone(),
            model: object.model()?.clone(),
            form: object.solid.pack(),
            repairs: object.repairs,
            outlines: object.outlines.as_deref().cloned(),
        })
    }

    pub fn unpack(self) -> Result<Object, OperationError> {
        Ok(Object {
            title: self.title,
            origin: Origin::File(self.model),
            solid: unpack(self.form)?,
            repairs: self.repairs,
            turned: Turned::default(),
            outlines: self.outlines.map(Arc::new),
        })
    }
}

pub(super) fn unpack(form: PackedSolid) -> Result<Solid, OperationError> {
    form.unpack().ok_or(OperationError::DamagedScan)
}

/// A part to make.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PartRequest {
    /// The recipe as JSON, because its fields that are left out need a format with names.
    key: String,
    models: Vec<PackedObject>,
    /// The files with points, in the order of [`ScanJob::files`].
    clouds: Vec<FileReference>,
    /// The surfaces that are known already.
    surfaces: Vec<Vec<u8>>,
}

/// A part that was made somewhere else.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ReadyPart {
    pub key: String,
    pub solid: Solid,
    /// What each step did.
    pub changes: Vec<f64>,
    /// The surfaces that it uses.
    pub scans: Vec<ScanRequest>,
    pub smooth: Vec<SmoothKey>,
    /// Itself, for the next instance.
    pub packed: Arc<[u8]>,
}

/// The same as a message.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct PackedPart {
    key: String,
    form: PackedSolid,
    changes: Vec<f64>,
    scans: Vec<ScanRequest>,
    smooth: Vec<SmoothKey>,
    /// Surfaces that had to be calculated for it.
    pub surfaces: Vec<Vec<u8>>,
}

/// The objects of a file that was read somewhere else.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct ReadyFile {
    pub file: FileReference,
    pub objects: Vec<Object>,
}

/// What identifies a part: its recipe, which has the checksums of its files.
pub(crate) fn key(recipe: &Recipe) -> String {
    serde_json::to_string(recipe).unwrap_or_default()
}

/// Asks for a part.
pub(crate) fn request(recipe: &Recipe, workshop: &Workshop) -> Result<ScanJob, OperationError> {
    let materials = workshop.materials;
    let (mut references, mut files) = (Vec::new(), Vec::new());
    recipe.for_each_model(&mut |model| references.push(model.clone()));
    recipe.for_each_cloud(&mut |file| files.push(file.clone()));
    let models = materials.models.iter();
    let mut models: Vec<_> = models
        .filter(|object| {
            object
                .model()
                .is_some_and(|model| references.contains(model))
        })
        .collect();
    models.dedup_by(|a, b| a.model() == b.model());
    let clouds = materials.clouds.iter();
    let clouds: Vec<_> = clouds
        .filter(|cloud| files.contains(&cloud.file))
        .cloned()
        .collect();
    let is_used = |request: &ScanRequest| {
        request
            .files
            .iter()
            .all(|placed| files.contains(&placed.file))
    };
    let mut surfaces = Vec::new();
    for scan in materials.scans.iter().filter(|scan| is_used(&scan.request)) {
        surfaces.push(pack_scan(&scan.request, &scan.solid, &scan.summary)?);
    }
    for scan in workshop.ready.iter().filter(|scan| is_used(&scan.request)) {
        surfaces.push(scan.pack()?);
    }
    if recipe.is_smoothed() {
        for smoothed in materials.smoothed.iter().chain(workshop.ready_smooth) {
            surfaces.push(pack_smooth(smoothed)?);
        }
    }
    let is_measuring = !files.is_empty() && surfaces.is_empty();
    let request = PartRequest {
        key: key(recipe),
        models: models
            .into_iter()
            .filter_map(|object| PackedObject::new(object))
            .collect(),
        clouds: clouds.iter().map(|cloud| cloud.file.clone()).collect(),
        surfaces,
    };
    Ok(ScanJob::part(request, clouds, is_measuring))
}

impl PartRequest {
    /// Makes the part, with everything that it needs.
    pub fn run(
        self,
        files: &[Arc<[u8]>],
        tolerance: &Tolerance,
        monitor: &dyn Monitor,
    ) -> Result<PackedPart, OperationError> {
        let damaged = || OperationError::DamagedScan;
        let recipe: Recipe = serde_json::from_str(&self.key).map_err(|_| damaged())?;
        if files.len() != self.clouds.len() {
            return Err(damaged());
        }
        let mut materials = Materials::default();
        for model in self.models {
            materials.models.push(Arc::new(model.unpack()?));
        }
        for (file, content) in self.clouds.into_iter().zip(files) {
            let content = Arc::clone(content);
            materials
                .clouds
                .push(Arc::new(super::Cloud { file, content }));
        }
        let (mut ready, mut ready_smooth) = (Vec::new(), Vec::new());
        for surface in &self.surfaces {
            match ReadySurface::unpack(surface)? {
                ReadySurface::Scan(scan) => ready.push(Arc::new(scan)),
                ReadySurface::Smooth(smooth) => ready_smooth.push(Arc::new(smooth)),
                _ => return Err(damaged()),
            }
        }
        let workshop = Workshop {
            materials: &materials,
            ready: &ready,
            ready_smooth: &ready_smooth,
            is_deferring: false,
            used: Default::default(),
            used_smooth: Default::default(),
            tolerance,
            monitor,
        };
        let (solid, effects) = workshop.make(&recipe)?;
        let (used, used_smooth) = (
            workshop.used.into_inner(),
            workshop.used_smooth.into_inner(),
        );
        let mut surfaces = Vec::new();
        for scan in &used {
            if !ready.iter().any(|known| known.request == scan.request) {
                surfaces.push(pack_scan(&scan.request, &scan.solid, &scan.summary)?);
            }
        }
        for smooth in &used_smooth {
            if !ready_smooth.iter().any(|known| known.key == smooth.key) {
                surfaces.push(pack_smooth(smooth)?);
            }
        }
        Ok(PackedPart {
            key: self.key,
            form: solid.pack(),
            changes: effects.iter().map(|effect| effect.change).collect(),
            scans: used.iter().map(|scan| scan.request.clone()).collect(),
            smooth: used_smooth
                .iter()
                .map(|smooth| smooth.key.clone())
                .collect(),
            surfaces,
        })
    }
}

impl PackedPart {
    /// Takes the surfaces out, which the receiver keeps separately.
    pub fn unpack(mut self) -> Result<(ReadyPart, Vec<Vec<u8>>), OperationError> {
        let surfaces = std::mem::take(&mut self.surfaces);
        let packed = pack(&super::scan::Packed::Part(self.clone()))?;
        let part = ReadyPart {
            solid: unpack(self.form)?,
            key: self.key,
            changes: self.changes,
            scans: self.scans,
            smooth: self.smooth,
            packed: Arc::from(packed),
        };
        Ok((part, surfaces))
    }
}

impl Workshop<'_> {
    /// The part, if something else has made it. The surfaces that it uses count as used.
    pub fn recall(
        &self,
        parts: &[Arc<ReadyPart>],
        recipe: &Recipe,
    ) -> Result<Option<(Solid, Vec<Effect>)>, OperationError> {
        if parts.is_empty() {
            return Ok(None);
        }
        let key = key(recipe);
        let Some(part) = parts.iter().rev().find(|part| part.key == key) else {
            return Ok(None);
        };
        if !(self.use_scans(&part.scans) && self.use_smooth(&part.smooth)) {
            return Ok(None);
        }
        let effects = part.changes.iter().map(|&change| Effect { change });
        Ok(Some((part.solid.clone(), effects.collect())))
    }
}

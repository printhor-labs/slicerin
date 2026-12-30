//! Questions about an object.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::Monitor;
use slicerin_cam::planar::{self, LayerHeights};
use slicerin_kernel::{DefectKind, Frame, Path2, Point3, Solid, to_svg};

use super::planning::{DiagnosticGroup, group};
use super::{Effect, Operation};
use crate::document::{ObjectId, Origin};
use crate::error::OperationError;
use crate::recipe::ScanSummary;
use crate::session::Session;
use slicerin_cam::monitor::Diagnostic;

/// Accuracy of areas and lengths, in mm² and mm.
const ACCURACY: f64 = 1e-4;

/// Measures an object and looks for defects of its surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct InspectObject {
    /// The object.
    pub object: ObjectId,
}

/// Measures the section of one layer of an object.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SectionObject {
    /// The object.
    pub object: ObjectId,
    /// The layer, counted from one at the bottom.
    pub layer: usize,
    /// Height of the layers, in mm. By default that of the settings.
    #[serde(default)]
    pub layer_height_mm: Option<f64>,
    /// Height of the first layer, in mm. By default that of the settings.
    #[serde(default)]
    pub first_layer_height_mm: Option<f64>,
    /// Whether to draw the section too.
    #[serde(default)]
    pub draw: bool,
}

/// What is known about an object, scaled and turned. Positions are in its own coordinates,
/// after both.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Measurements {
    /// Size along X, Y and Z, in mm.
    pub size_mm: [f64; 3],
    /// The smallest coordinates, in mm.
    pub min_mm: [f64; 3],
    /// The largest coordinates, in mm.
    pub max_mm: [f64; 3],
    /// Number of triangles.
    pub triangles: usize,
    /// Number of different corners.
    pub vertices: usize,
    /// Number of surfaces that are not connected.
    pub shells: usize,
    /// Area of the surface, in mm².
    pub area_mm2: f64,
    /// Volume, in mm³. Only a closed surface has one.
    pub volume_mm3: Option<f64>,
    /// Whether the surface is closed.
    pub is_closed: bool,
    /// Whether it stands entirely on the bed and below the largest height. The skirt around
    /// it needs more room.
    pub is_inside_machine: bool,
    /// What was changed when the file was read.
    pub repairs: RepairSummary,
    /// What is still wrong with the surface.
    pub defects: Vec<DefectGroup>,
    /// How well the surface of each scan is known that the object is made of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub scans: Vec<ScanSummary>,
}

/// What was changed when a file was read.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, JsonSchema)]
pub struct RepairSummary {
    /// Vertices moved to close gaps.
    pub moved_vertices: usize,
    /// Triangles left out because they have no area.
    pub dropped_triangles: usize,
    /// Whether the surface was inside out.
    pub turned: bool,
    /// Longest distance that a vertex was moved, in mm.
    pub error_mm: f64,
}

/// Defects of the same kind.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, JsonSchema)]
pub struct DefectGroup {
    /// What is wrong.
    pub kind: DefectName,
    /// How often.
    pub count: usize,
    /// Position of the first one, in mm.
    pub first_mm: [f64; 3],
}

/// What can be wrong with a surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum DefectName {
    /// The edge of a hole.
    OpenEdge,
    /// An edge between triangles that face opposite sides.
    MisorientedEdge,
    /// An edge with more than two triangles.
    CrowdedEdge,
    /// A vertex where parts touch at a point.
    PinchedVertex,
}

/// What is known about a section.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct SectionSummary {
    /// Number of layers of the object.
    pub layers: usize,
    /// Where it was cut, in the coordinates of the object, in mm.
    pub z_mm: f64,
    /// Area, in mm².
    pub area_mm2: f64,
    /// Length of all outlines, in mm.
    pub perimeter_mm: f64,
    /// Number of parts that are not connected.
    pub parts: usize,
    /// Number of holes.
    pub holes: usize,
    /// Places where something is not as it should be.
    pub diagnostics: Vec<DiagnosticGroup>,
    /// A drawing in SVG format, if it was requested.
    pub svg: Option<String>,
}

impl From<DefectKind> for DefectName {
    fn from(kind: DefectKind) -> Self {
        match kind {
            DefectKind::OpenEdge => Self::OpenEdge,
            DefectKind::MisorientedEdge => Self::MisorientedEdge,
            DefectKind::CrowdedEdge => Self::CrowdedEdge,
            DefectKind::PinchedVertex => Self::PinchedVertex,
        }
    }
}

fn coordinates(point: Point3) -> [f64; 3] {
    [point.x, point.y, point.z]
}

/// The defects of a surface, with those of the same kind together.
pub(super) fn defects_of(solid: &Solid) -> Vec<DefectGroup> {
    let mut defects: Vec<DefectGroup> = Vec::new();
    for defect in solid.defects() {
        let kind = DefectName::from(defect.kind);
        match defects.iter_mut().find(|group| group.kind == kind) {
            Some(group) => group.count += 1,
            None => defects.push(DefectGroup {
                kind,
                count: 1,
                first_mm: coordinates(defect.position),
            }),
        }
    }
    defects
}

impl Operation for InspectObject {
    type Response = Measurements;
    const NAME: &'static str = "inspect_object";
    const SUMMARY: &'static str = "Measures an object and looks for defects of its surface.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Measurements, OperationError> {
        let placed = session.document().object(self.object)?;
        let solid = &*placed.solid(&session.tolerance)?;
        let repairs = placed.object.repairs;
        let machine = session.settings().work_space();
        let origin = placed.placement.origin(solid, machine.width, machine.depth);
        // The corners of the box, in the coordinates of the machine.
        let corners = [solid.bounds().min(), solid.bounds().max()].map(|corner| corner - origin);
        let (bounds, mesh) = (solid.bounds(), solid.mesh());
        let size = bounds.size();
        let is_closed = solid.is_closed();
        let defects = defects_of(solid);
        let scans = match &placed.object.origin {
            Origin::File(_) => Vec::new(),
            Origin::Recipe { materials, .. } => {
                let scans = materials.scans.iter();
                scans.map(|scan| scan.summary.clone()).collect()
            }
        };
        Ok(Measurements {
            size_mm: [size.x, size.y, size.z],
            min_mm: coordinates(bounds.min()),
            max_mm: coordinates(bounds.max()),
            triangles: mesh.triangles().len(),
            vertices: mesh.vertices().len(),
            shells: solid.shells(),
            area_mm2: solid.surface_area(),
            volume_mm3: is_closed.then(|| solid.volume()),
            is_closed,
            is_inside_machine: corners.iter().all(|corner| {
                let room = (0.0..=machine.width, 0.0..=machine.depth);
                room.0.contains(&corner.x)
                    && room.1.contains(&corner.y)
                    && corner.z <= machine.height
            }),
            repairs: RepairSummary {
                moved_vertices: repairs.moved_vertices,
                dropped_triangles: repairs.dropped_triangles,
                turned: repairs.turned,
                error_mm: repairs.error,
            },
            defects,
            scans,
        })
    }
}

impl Operation for SectionObject {
    type Response = SectionSummary;
    const NAME: &'static str = "section_object";
    const SUMMARY: &'static str = "Measures, and optionally draws, one layer of an object.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(
        &self,
        session: &mut Session,
        _: &dyn Monitor,
    ) -> Result<SectionSummary, OperationError> {
        let placed = session.document().object(self.object)?;
        let solid = &*placed.solid(&session.tolerance)?;
        let defaults = session.settings().printer().layer_heights();
        let heights = LayerHeights {
            first: self.first_layer_height_mm.unwrap_or(defaults.first),
            other: self.layer_height_mm.unwrap_or(defaults.other),
        };
        let layers = planar::layers(solid, &heights)?;
        let count = layers.len();
        let index = self.layer.checked_sub(1);
        let layer = index.and_then(|index| layers.get(index));
        let layer = *layer.ok_or(OperationError::NoSuchLayer {
            layer: self.layer,
            count,
        })?;

        let tolerance = &session.tolerance;
        let mut sections = planar::slice(solid, &Frame::WORLD, &[layer], tolerance);
        let section = sections.next().transpose()?.unwrap_or_default();
        let diagnostics = section
            .notes
            .iter()
            .map(|note| Diagnostic::from_note(*note, self.layer - 1));
        let region = &section.region;
        let svg = self.draw.then(|| {
            let paths: Vec<Path2> = region.loops().cloned().collect();
            to_svg(&paths, tolerance.output)
        });
        Ok(SectionSummary {
            layers: count,
            z_mm: layer.middle(),
            area_mm2: region.area(ACCURACY),
            perimeter_mm: region.perimeter(ACCURACY),
            parts: region.parts().len(),
            holes: region.parts().iter().map(|part| part.holes().len()).sum(),
            diagnostics: group(diagnostics, |_| layer.middle()).0,
            svg,
        })
    }
}

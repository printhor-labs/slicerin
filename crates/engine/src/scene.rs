//! Everything that is needed to look at the document or at a plan somewhere else, such as in the
//! conversation with an AI client, as one piece of data.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use slicerin_kernel::Point3;
use slicerin_motion::{Clock, Instant};

use crate::document::Placed;
use crate::error::OperationError;
use crate::milled::Milled;
use crate::operations::{Occurrence, PlanId, PlanSummary, Report};
use crate::removal::Turned;
use crate::session::Session;
use crate::settings::WorkSpace;
use crate::view::{Change, Movement, Preview};

/// What is on the bed, and maybe how it is made.
#[derive(Debug, Clone, PartialEq)]
pub struct Scene {
    /// The room of the machine.
    pub machine: WorkSpace,
    /// The objects. With a plan, they are as they were when it was made.
    pub parts: Vec<ScenePart>,
    /// The plan.
    pub plan: Option<ScenePlan>,
}

/// An object of a scene.
#[derive(Debug, Clone, PartialEq)]
pub struct ScenePart {
    /// Its name.
    pub name: String,
    /// Its surface, around the point on the bed below its middle.
    pub triangles: Arc<Vec<[Point3; 3]>>,
    /// Where that point is on the machine.
    pub place: Point3,
}

/// The plan of a scene.
#[derive(Debug, Clone, PartialEq)]
pub struct ScenePlan {
    /// Its layers and warnings.
    pub summary: PlanSummary,
    /// What it needs.
    pub report: Report,
    /// Its movements.
    pub preview: Preview,
    /// All its diagnostics, one by one.
    pub occurrences: Vec<Occurrence>,
}

/// The first number of the data. Another one means another version of the program.
const VERSION: u32 = 6;

/// The data as it is written.
#[derive(Serialize, Deserialize)]
struct Written {
    machine: [f64; 3],
    parts: Vec<WrittenPart>,
    plan: Option<WrittenPlan>,
}

#[derive(Serialize, Deserialize)]
struct WrittenPart {
    name: String,
    place: [f64; 3],
    /// Nine numbers for each triangle. More digits than these cannot be seen.
    corners: Vec<f32>,
}

#[derive(Serialize, Deserialize)]
struct WrittenPlan {
    /// The summary, the report and the diagnostics as JSON, because they leave out empty fields.
    texts: [String; 3],
    pieces: Vec<f32>,
    layers: Vec<u32>,
    movements: Vec<Movement>,
    changes: Vec<Change>,
    instants: Vec<Instant>,
    milled: Option<(Vec<f64>, Vec<f32>)>,
    turned: Option<(Vec<f64>, Vec<f32>)>,
    floors: Vec<f64>,
}

impl Session {
    /// What there is to look at: the plan, or the document if there is none.
    pub fn scene(&self, plan: Option<PlanId>) -> Result<Scene, OperationError> {
        let found = plan.map(|plan| self.find_plan(plan)).transpose()?;
        let document = found.map_or_else(|| self.document(), |plan| &plan.document);
        let machine = document.settings.work_space();
        let part = |placed: &Placed| {
            let [x, y] = placed.placement.offset_mm;
            Ok(ScenePart {
                name: placed.object.title.clone(),
                triangles: Arc::new(self.triangles_of(placed)?),
                place: Point3::new(machine.width / 2.0 + x, machine.depth / 2.0 + y, 0.0),
            })
        };
        let parts: Result<_, OperationError> = document.objects.values().map(part).collect();
        let plan = found.map(|plan| self.scene_plan(plan)).transpose()?;
        Ok(Scene {
            machine,
            parts: parts?,
            plan,
        })
    }
}

impl Scene {
    /// Writes it as bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        let WorkSpace {
            width,
            depth,
            height,
        } = self.machine;
        let parts = self.parts.iter().map(|part| {
            let corners = part.triangles.iter().flatten();
            WrittenPart {
                name: part.name.clone(),
                place: [part.place.x, part.place.y, part.place.z],
                corners: corners
                    .flat_map(|at| [at.x as f32, at.y as f32, at.z as f32])
                    .collect(),
            }
        });
        let written = Written {
            machine: [width, depth, height],
            parts: parts.collect(),
            plan: self.plan.as_ref().map(ScenePlan::written),
        };
        let start = postcard::to_allocvec(&VERSION).unwrap_or_default();
        // Writing to memory does not fail.
        postcard::to_extend(&written, start).unwrap_or_default()
    }

    /// Reads what [`to_bytes`](Self::to_bytes) wrote, or `None` for anything else.
    pub fn from_bytes(bytes: &[u8]) -> Option<Self> {
        let (version, bytes) = postcard::take_from_bytes::<u32>(bytes).ok()?;
        if version != VERSION {
            return None;
        }
        let written: Written = postcard::from_bytes(bytes).ok()?;
        let [width, depth, height] = written.machine;
        let parts = written.parts.into_iter().map(|part| {
            let point = |[x, y, z]: [f32; 3]| Point3::new(x.into(), y.into(), z.into());
            let (corners, _) = part.corners.as_chunks::<3>();
            let (triangles, _) = corners.as_chunks::<3>();
            let [x, y, z] = part.place;
            ScenePart {
                name: part.name,
                triangles: Arc::new(triangles.iter().map(|three| three.map(point)).collect()),
                place: Point3::new(x, y, z),
            }
        });
        Some(Self {
            machine: WorkSpace {
                width,
                depth,
                height,
            },
            parts: parts.collect(),
            plan: match written.plan {
                Some(plan) => Some(plan.read()?),
                None => None,
            },
        })
    }
}

impl ScenePlan {
    fn written(&self) -> WrittenPlan {
        let preview = &self.preview;
        WrittenPlan {
            texts: [
                serde_json::to_string(&self.summary),
                serde_json::to_string(&self.report),
                serde_json::to_string(&self.occurrences),
            ]
            .map(Result::unwrap_or_default),
            pieces: preview.pieces.clone(),
            layers: preview.layers.clone(),
            movements: preview.movements.clone(),
            changes: preview.changes.clone(),
            instants: preview.clock.instants.clone(),
            milled: preview.milled.as_ref().map(Milled::to_lists),
            turned: preview.turned.as_ref().map(Turned::to_lists),
            floors: preview.floors.clone(),
        }
    }
}

impl WrittenPlan {
    fn read(self) -> Option<ScenePlan> {
        let [summary, report, occurrences] = &self.texts;
        Some(ScenePlan {
            summary: serde_json::from_str(summary).ok()?,
            report: serde_json::from_str(report).ok()?,
            occurrences: serde_json::from_str(occurrences).ok()?,
            preview: Preview {
                pieces: self.pieces,
                layers: self.layers,
                movements: self.movements,
                changes: self.changes,
                clock: Clock {
                    instants: self.instants,
                },
                floors: self.floors,
                milled: match self.milled {
                    Some((numbers, lines)) => Some(Milled::from_lists(&numbers, &lines)?),
                    None => None,
                },
                turned: match self.turned {
                    Some((numbers, axes)) => Some(Turned::from_lists(&numbers, &axes)?),
                    None => None,
                },
            },
        })
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::operations::{
        AdjustSettings, Bytes, ImportModel, ListObjects, PlanObjects, RemoveObject,
    };
    use crate::settings::Profile;

    #[test]
    fn a_scene_travels_as_bytes_and_keeps_the_parts_of_its_plan() {
        for profile in [Profile::Printer, Profile::Mill] {
            let mut session = Session::default();
            let model = include_bytes!("../../../fixtures/step.stl");
            let request = ImportModel {
                name: "step.stl".to_owned(),
                content: Bytes(model.to_vec()),
                ..ImportModel::default()
            };
            session.run(&request, &()).unwrap();
            let settings = serde_json::json!({ "changes": { "profile": profile } });
            let settings: AdjustSettings = serde_json::from_value(settings).unwrap();
            session.run(&settings, &()).unwrap();
            let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
            // Changes after it do not matter.
            let object = session.run(&ListObjects {}, &()).unwrap().objects[0].object;
            session.run(&RemoveObject { object }, &()).unwrap();
            assert!(session.scene(None).unwrap().parts.is_empty());

            let scene = session.scene(Some(plan)).unwrap();
            assert_eq!(scene.parts.len(), 1);
            let read = Scene::from_bytes(&scene.to_bytes()).unwrap();
            assert_eq!(read.plan, scene.plan, "{profile:?}");
            assert_eq!(read.parts[0].place, scene.parts[0].place);
            let count = |scene: &Scene| scene.parts[0].triangles.len();
            assert_eq!(count(&read), count(&scene));
            assert_eq!(
                scene.plan.unwrap().preview.milled.is_some(),
                profile == Profile::Mill
            );
        }
    }

    #[test]
    fn other_data_is_not_a_scene() {
        let bytes = Session::default().scene(None).unwrap().to_bytes();
        assert!(Scene::from_bytes(&bytes).is_some());
        assert!(Scene::from_bytes(&bytes[1..]).is_none());
        assert!(Scene::from_bytes(&bytes[..bytes.len() - 1]).is_none());
        assert!(Scene::from_bytes(b"").is_none());
    }
}

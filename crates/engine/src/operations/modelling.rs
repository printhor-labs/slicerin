//! Making parts and changing them.

use std::collections::BTreeMap;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::Monitor;
use slicerin_kernel::{Bounds3, EdgeKind, Point3, Repairs, Rotation3, SolidFace, Surface, Vec3};

use super::documents::ObjectList;
use super::exchange::add_objects;
use super::inspection::{InspectObject, Measurements};
use super::selection::{Stand, free_name};
use super::{Effect, Operation};
use crate::document::{Command, Object, ObjectId, Origin, Placed, Turned};
use crate::error::{OperationError, RecipeError};
use crate::placement::Placement;
use crate::recipe::{
    Action, Body, Dimension, EdgeName, Edges, Materials, Recipe, Shape, Step, Turn, Workshop,
    chosen_lines, request_part,
};
use crate::session::Session;

/// The most objects that one request combines.
const MOST_COMBINED: usize = 100;

/// The most edges in an answer.
const MOST_EDGES: usize = 200;

/// Makes a part from a recipe and adds it to the document. Afterwards, look at it with
/// `draw_objects`, and change it with `edit_object`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateObject {
    /// Its name for the user, such as `shelf bracket`.
    pub name: String,
    /// How it is made.
    pub recipe: Recipe,
}

/// Returns how an object is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetRecipe {
    /// The object.
    pub object: ObjectId,
}

/// Lists the sharp edges of an object, to choose those that `round` and `chamfer` change. The
/// places are in the coordinates of the recipe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListEdges {
    /// The object.
    pub object: ObjectId,
    /// Only these, to try a choice before using it in a step. By default all.
    #[serde(default)]
    pub edges: Edges,
}

/// The sharp edges of an object.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct EdgeList {
    /// How many there are.
    pub count: usize,
    /// The longest ones, at most 200.
    pub edges: Vec<EdgeSummary>,
}

/// A sharp edge. One that goes around, such as the rim of a hole, counts once.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct EdgeSummary {
    /// `outer` or `inner`.
    pub kind: EdgeName,
    /// Its length, in mm.
    pub length_mm: f64,
    /// The largest angle between the directions of both faces, in radians: half of pi for a box.
    pub angle_rad: f64,
    /// Whether it goes around.
    pub is_closed: bool,
    /// The smallest coordinates of its box, in mm.
    pub from_mm: [f64; 3],
    /// The largest coordinates of its box, in mm.
    pub to_mm: [f64; 3],
}

/// Cuts an object into pieces with parallel flat cuts. Each piece becomes an object, and all of them
/// lie next to each other on the bed, in the place of the old one.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SplitObject {
    /// The object.
    pub object: ObjectId,
    /// The direction in which the pieces follow each other, as the object stands on the bed now:
    /// `x` from left to right, `y` from front to back, `z` from bottom to top.
    pub axis: Axis,
    /// The number of equal pieces, from 2 to 50. By default 2. Not used with `at_mm`.
    #[serde(default = "two")]
    #[schemars(range(min = 2, max = 50))]
    pub pieces: usize,
    /// Where to cut instead, in mm from the left, front or lower end of the object.
    #[serde(default)]
    pub at_mm: Vec<f64>,
}

fn two() -> usize {
    2
}

/// An axis of the bed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Axis {
    /// From left to right.
    X,
    /// From front to back.
    Y,
    /// From bottom to top.
    Z,
}

/// Lists the largest face of an object on each side, to put something on it with `on`. The places
/// are in the coordinates of the recipe.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListFaces {
    /// The object.
    pub object: ObjectId,
}

/// The faces of an object.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct FaceList {
    /// At most one for each side.
    pub faces: Vec<FaceSummary>,
    /// Those whose form is known exactly, the largest first, for `move_face` and `face_outline`.
    /// Rough surfaces, such as those of scans, are not here. At most 40.
    pub exact: Vec<ExactFace>,
    /// How many exact ones there are.
    pub exact_count: usize,
}

/// A face whose form is known exactly.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct ExactFace {
    /// Its form.
    pub kind: FaceName,
    /// Its area, in mm².
    pub area_mm2: f64,
    /// The smallest coordinates of the box around it, for `within`, in mm.
    pub from_mm: [f64; 3],
    /// The largest ones, in mm.
    pub to_mm: [f64; 3],
    /// Only for flat ones: the direction that it looks to, for `towards`.
    pub towards: Option<[f64; 3]>,
    /// Only for cylinders, balls and rings: the radius, in mm. That of a ring is from its axis to the
    /// middle of the tube.
    pub radius_mm: Option<f64>,
    /// Only for cylinders, cones and rings: the direction of the axis.
    pub axis: Option<[f64; 3]>,
    /// Whether it is round and goes around a hole or a hollow, and not around material.
    pub is_hollow: bool,
}

/// The forms of faces.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum FaceName {
    /// Flat.
    Plane,
    /// The side of a cylinder, such as the wall of a hole.
    Cylinder,
    /// The side of a cone.
    Cone,
    /// Part of a ball.
    Sphere,
    /// Part of a ring.
    Torus,
    /// A free form.
    FreeForm,
}

impl ExactFace {
    fn new(face: &SolidFace) -> Option<Self> {
        let numbers = |v: Vec3| [v.x, v.y, v.z];
        let (kind, radius_mm, axis) = match face.surface.as_ref()? {
            Surface::Plane(_) => (FaceName::Plane, None, None),
            Surface::Cylinder { axis, radius } => (FaceName::Cylinder, Some(*radius), Some(axis)),
            Surface::Cone { axis, .. } => (FaceName::Cone, None, Some(axis)),
            Surface::Sphere { radius, .. } => (FaceName::Sphere, Some(*radius), None),
            Surface::Torus { axis, radius, .. } => (FaceName::Torus, Some(*radius), Some(axis)),
            Surface::Nurbs(_) => (FaceName::FreeForm, None, None),
        };
        let [from_mm, to_mm] =
            [face.bounds.min(), face.bounds.max()].map(|p| numbers(p - Point3::ORIGIN));
        let is_round = !matches!(kind, FaceName::Plane | FaceName::FreeForm);
        Some(Self {
            kind,
            area_mm2: face.area,
            from_mm,
            to_mm,
            towards: face.plane().map(|plane| numbers(plane.normal())),
            radius_mm,
            axis: axis.map(|axis| numbers(axis.direction())),
            is_hollow: is_round && !face.is_convex,
        })
    }
}

/// A face. It may be rough or a little round.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct FaceSummary {
    /// The side, as the object stands on the bed now.
    pub side: Side,
    /// The direction for `on`. If the object was turned, it is not that of the bed.
    pub towards: [f64; 3],
    /// Its middle, in mm.
    pub center_mm: [f64; 3],
    /// Its size to the right and upwards for someone who looks at it, in mm.
    pub size_mm: [f64; 2],
    /// Its area, in mm².
    pub area_mm2: f64,
    /// How far parts of it are below its middle, in mm: 0 if it is flat.
    pub depth_mm: f64,
}

/// The sides of an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    /// Towards the user, against Y.
    Front,
    /// Along Y.
    Back,
    /// Against X.
    Left,
    /// Along X.
    Right,
    /// Along Z.
    Top,
    /// On the bed.
    Bottom,
}

impl Side {
    /// All of them.
    pub const ALL: [Self; 6] = [
        Self::Front,
        Self::Back,
        Self::Left,
        Self::Right,
        Self::Top,
        Self::Bottom,
    ];

    /// The direction in which it looks, in the coordinates of the recipe of an object that
    /// stands like this.
    pub fn towards(self, placement: &Placement) -> [f64; 3] {
        let direction = match self {
            Self::Front => -Vec3::Y,
            Self::Back => Vec3::Y,
            Self::Left => -Vec3::X,
            Self::Right => Vec3::X,
            Self::Top => Vec3::Z,
            Self::Bottom => -Vec3::Z,
        };
        let turned = placement.rotation().filter(|turn| turn.angle() != 0.0);
        let Vec3 { x, y, z } = turned.map_or(direction, |turn| turn.inverse() * direction);
        [x, y, z]
    }
}

/// Changes how an object is made: its dimensions, or some of its steps. What is not mentioned
/// stays as it is. The object keeps its identifier and its place.
///
/// An object of a file has one step, `model` or `scan`, so holes can be added to it, or parts of it
/// cut off.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditObject {
    /// The object.
    pub object: ObjectId,
    /// Another name for the user.
    #[serde(default)]
    pub name: Option<String>,
    /// Parameters that change or are new. `null` takes one away.
    #[serde(default)]
    pub parameters: BTreeMap<String, Option<Dimension>>,
    /// Changes of the steps, one after another.
    #[serde(default)]
    pub steps: Vec<StepChange>,
}

/// A change of the steps of a recipe.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum StepChange {
    /// Writes a step. It takes the place of the one with the same name. If there is none, it goes
    /// to the end, or before another one.
    Put {
        /// The whole step.
        step: Box<Step>,
        /// Name of the step that must come after it.
        #[serde(default)]
        before: Option<String>,
    },
    /// Takes a step away.
    Delete {
        /// Its name.
        name: String,
    },
}

/// Adds another object with the same form, next to the others.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CopyObject {
    /// The object.
    pub object: ObjectId,
    /// Name of the copy. By default that of the object.
    #[serde(default)]
    pub name: Option<String>,
}

/// Makes one object of several, as they stand on the bed now. They leave the document, and the
/// result can be edited: each of them is a step.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CombineObjects {
    /// The objects, at least two. The first one is the one that others are removed from.
    pub objects: Vec<ObjectId>,
    /// What remains.
    pub how: Combination,
    /// Name of the result for the user.
    pub name: String,
}

/// How objects are combined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Combination {
    /// Everything that is in any of them.
    Unite,
    /// The first one without the others.
    Subtract,
    /// Only what is in all of them.
    Intersect,
}

/// An object that was made or changed.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct MadeObject {
    /// Its identifier, for other operations.
    pub object: ObjectId,
    /// What each step did. If a step changed nothing, it is probably in the wrong place.
    pub steps: Vec<StepSummary>,
    /// Its size, volume and defects.
    pub measurements: Measurements,
}

/// What a step did.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct StepSummary {
    /// Its name.
    pub name: String,
    /// The volume that it added, or removed if it is negative, in mm³.
    pub volume_change_mm3: f64,
}

/// How an object is made.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct RecipeResponse {
    /// Its name.
    pub name: String,
    /// The recipe.
    pub recipe: Recipe,
    /// The smallest coordinates of the part, in those of the recipe, in mm.
    pub min_mm: [f64; 3],
    /// The largest coordinates of the part, in those of the recipe, in mm.
    pub max_mm: [f64; 3],
    /// Where it stands on the bed. This is not part of the recipe.
    pub placement: Placement,
}

/// Makes an object from a recipe, which may use some things of files.
pub(super) fn make(
    session: &Session,
    name: &str,
    recipe: &Recipe,
    materials: &Materials,
    monitor: &dyn Monitor,
) -> Result<(Object, Vec<StepSummary>), OperationError> {
    let workshop = Workshop {
        materials,
        ready: &session.ready_scans,
        ready_smooth: &session.ready_smooth,
        is_deferring: session.is_deferring,
        used: Default::default(),
        used_smooth: Default::default(),
        tolerance: &session.tolerance,
        monitor,
    };
    let (solid, effects) = match workshop.recall(&session.ready_parts, recipe)? {
        Some(ready) => ready,
        None if session.is_deferring && !recipe.is_quick() => {
            let job = request_part(recipe, &workshop)?;
            return Err(OperationError::NeedsScan(Box::new(job)));
        }
        None => workshop.make(recipe)?,
    };
    let steps = recipe.steps.iter().zip(effects);
    let steps = steps.map(|(step, effect)| StepSummary {
        name: step.name.clone(),
        volume_change_mm3: effect.change,
    });
    // Only those that are used, each once.
    let mut used = Materials::default();
    recipe.for_each_model(&mut |model| {
        let is_new = !used
            .models
            .iter()
            .any(|object| object.model() == Some(model));
        let mut found = materials
            .models
            .iter()
            .filter(|object| object.model() == Some(model));
        used.models.extend(found.next().filter(|_| is_new).cloned());
    });
    recipe.for_each_cloud(&mut |file| {
        let is_new = !used.clouds.iter().any(|cloud| cloud.file == *file);
        let mut found = materials.clouds.iter().filter(|cloud| cloud.file == *file);
        used.clouds.extend(found.next().filter(|_| is_new).cloned());
    });
    used.scans = workshop.used.into_inner();
    used.smoothed = workshop.used_smooth.into_inner();
    let object = Object {
        title: name.to_owned(),
        origin: Origin::Recipe {
            recipe: recipe.clone(),
            materials: used,
        },
        solid,
        repairs: Repairs::default(),
        turned: Turned::default(),
        outlines: None,
    };
    Ok((object, steps.collect()))
}

/// What the document knows from files.
pub(crate) fn materials(session: &Session) -> Materials {
    let mut all = Materials::default();
    for placed in session.document().objects.values() {
        match &placed.object.origin {
            Origin::File(_) => all.models.push(Arc::clone(&placed.object)),
            Origin::Recipe { materials, .. } => all.extend(materials),
        }
    }
    all
}

pub(super) fn recipe(object: &Object) -> Recipe {
    match &object.origin {
        Origin::File(model) => Recipe::of_model(model.clone()),
        Origin::Recipe { recipe, .. } => recipe.clone(),
    }
}

impl MadeObject {
    pub(super) fn new(
        session: &mut Session,
        object: ObjectId,
        steps: Vec<StepSummary>,
    ) -> Result<Self, OperationError> {
        Ok(Self {
            object,
            steps,
            measurements: session.run(&InspectObject { object }, &())?,
        })
    }
}

fn add(session: &mut Session, object: Object) -> Result<ObjectId, OperationError> {
    let added = add_objects(session, vec![object], None)?;
    let added = added.objects.first().map(|summary| summary.object);
    added.ok_or(OperationError::NoObjects)
}

/// Adds an object where there is room for it, scaled and turned like another one.
pub(super) fn add_standing(
    session: &mut Session,
    object: Object,
    like: Placement,
    supports: Option<Vec<[f64; 3]>>,
) -> Result<ObjectId, OperationError> {
    let placed = Placed {
        object: Arc::new(object),
        placement: like,
        supports,
    };
    let solid = placed.solid(&session.tolerance)?.clone();
    let mut trial = session.clone();
    let standing = Object {
        solid,
        outlines: None,
        ..(*placed.object).clone()
    };
    let id = add(&mut trial, standing)?;
    let placement = Placement {
        offset_mm: trial.document().object(id)?.placement.offset_mm,
        ..like
    };
    session.history.apply(Command::Add {
        objects: vec![Placed {
            placement,
            ..placed
        }],
        replaces: None,
    })?;
    Ok(id)
}

impl Operation for CreateObject {
    type Response = MadeObject;
    const NAME: &'static str = "create_object";
    const SUMMARY: &'static str = "Makes a new part from shapes such as boxes, cylinders, extruded or turned outlines, threads, letters, or outlines \
         along a path, with holes, patterns and named dimensions, and adds it to the document.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = false;

    fn run(
        &self,
        session: &mut Session,
        monitor: &dyn Monitor,
    ) -> Result<MadeObject, OperationError> {
        let (object, steps) = make(
            session,
            &self.name,
            &self.recipe,
            &materials(session),
            monitor,
        )?;
        let object = add(session, object)?;
        MadeObject::new(session, object, steps)
    }
}

impl Operation for GetRecipe {
    type Response = RecipeResponse;
    const NAME: &'static str = "get_recipe";
    const SUMMARY: &'static str =
        "Returns how an object is made: its parameters and steps, to change them with edit_object.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(
        &self,
        session: &mut Session,
        _: &dyn Monitor,
    ) -> Result<RecipeResponse, OperationError> {
        let placed = session.document().object(self.object)?;
        let bounds = placed.object.solid.bounds();
        let [min_mm, max_mm] = [bounds.min(), bounds.max()].map(|p| [p.x, p.y, p.z]);
        Ok(RecipeResponse {
            name: placed.object.title.clone(),
            recipe: recipe(&placed.object),
            min_mm,
            max_mm,
            placement: placed.placement,
        })
    }
}

impl Operation for ListFaces {
    type Response = FaceList;
    const NAME: &'static str = "list_faces";
    const SUMMARY: &'static str = "Lists the largest face on each side of an object with its middle and size, to extrude \
         something from it or cut into it, and the flat and round faces that can be moved, such as the walls of holes.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<FaceList, OperationError> {
        let placed = session.document().object(self.object)?;
        let solid = &placed.object.solid;
        let faces = Side::ALL.into_iter().filter_map(|side| {
            let towards = side.towards(&placed.placement);
            let [x, y, z] = towards;
            let face = solid.face_towards(Vec3::new(x, y, z), None, &session.tolerance)?;
            Some(FaceSummary {
                side,
                towards,
                center_mm: [face.center.x, face.center.y, face.center.z],
                size_mm: face.size,
                area_mm2: face.area,
                depth_mm: face.depth,
            })
        });
        /// The most exact faces of an answer.
        const MOST: usize = 40;
        let faces = faces.collect();
        let all = solid.faces(&session.tolerance);
        let mut exact: Vec<_> = all.iter().filter_map(ExactFace::new).collect();
        let exact_count = exact.len();
        exact.truncate(MOST);
        Ok(FaceList {
            faces,
            exact,
            exact_count,
        })
    }
}

impl Operation for SplitObject {
    type Response = ObjectList;
    const NAME: &'static str = "split_object";
    const SUMMARY: &'static str =
        "Cuts an object into several pieces, which become objects next to each other.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = false;

    fn run(
        &self,
        session: &mut Session,
        monitor: &dyn Monitor,
    ) -> Result<ObjectList, OperationError> {
        /// The most pieces of one request.
        const MOST: usize = 50;
        let placed = session.document().object(self.object)?.clone();
        let placement = placed.placement;
        let bounds = placed.solid(&session.tolerance)?.bounds();
        let direction = match self.axis {
            Axis::X => Vec3::X,
            Axis::Y => Vec3::Y,
            Axis::Z => Vec3::Z,
        };
        let length = bounds.size().dot(direction);
        let count = |count| {
            let is_fine = (2..=MOST).contains(&count);
            is_fine.then_some(count).ok_or(OperationError::Count {
                name: "pieces",
                count,
                most: MOST,
            })
        };
        let mut cuts = self.at_mm.clone();
        if cuts.is_empty() {
            let pieces = count(self.pieces)?;
            cuts = (1..pieces)
                .map(|index| length * index as f64 / pieces as f64)
                .collect();
        }
        count(cuts.len() + 1)?;
        cuts.sort_by(f64::total_cmp);
        cuts.dedup();
        for &value in &cuts {
            // Written so that NaN is rejected too.
            if !(value > 0.0 && value < length) {
                let error = RecipeError::Range {
                    name: "at_mm",
                    value,
                    min: 0.0,
                    max: length,
                };
                let step = String::new();
                return Err(OperationError::Recipe { step, error });
            }
        }

        // The planes in the coordinates of the recipe, before the object was scaled and turned.
        let back = placement
            .rotation()
            .unwrap_or(Rotation3::IDENTITY)
            .inverse();
        let [x, y, z] = placement.scale;
        let across = back * direction;
        let normal = Vec3::new(across.x * x, across.y * y, across.z * z);
        let numbers = |v: Vec3| [v.x, v.y, v.z].map(Dimension::Number);
        let plane = |cut: f64| {
            let point = back * (bounds.min() + direction * cut - Point3::ORIGIN);
            numbers(Vec3::new(point.x / x, point.y / y, point.z / z))
        };
        let all = materials(session);
        let whole = recipe(&placed.object);
        let (start, end) = (
            free_name(&whole, "cut before"),
            free_name(&whole, "cut after"),
        );
        let mut pieces = Vec::new();
        for index in 0..=cuts.len() {
            let mut recipe = whole.clone();
            let mut cut = |name: &str, at: f64, normal: Vec3| {
                recipe.steps.push(Step {
                    name: name.to_owned(),
                    action: Action::Cut {
                        at_mm: plane(at),
                        normal: numbers(normal),
                    },
                });
            };
            if let Some(&at) = index.checked_sub(1).and_then(|before| cuts.get(before)) {
                cut(&start, at, -normal);
            }
            if let Some(&at) = cuts.get(index) {
                cut(&end, at, normal);
            }
            let name = format!("{} {}", placed.object.title, index + 1);
            let (object, _) = make(session, &name, &recipe, &all, monitor)?;
            let object = Arc::new(object);
            pieces.push(Placed {
                object,
                placement,
                supports: None,
            });
        }

        // One after another in a row, also those that were above each other.
        let row = if self.axis == Axis::Y {
            Vec3::Y
        } else {
            Vec3::X
        };
        replace_with_row(session, self.object, pieces, bounds, row)
    }
}

/// Puts pieces of an object next to each other along `row`, in its place. `bounds` is its box.
fn replace_with_row(
    session: &mut Session,
    object: ObjectId,
    mut pieces: Vec<Placed>,
    bounds: Bounds3,
    row: Vec3,
) -> Result<ObjectList, OperationError> {
    /// Room between the pieces on the bed, in mm.
    const GAP: f64 = 5.0;
    let mut boxes = Vec::new();
    for piece in &pieces {
        boxes.push(piece.solid(&session.tolerance)?.bounds());
    }
    let lengths = boxes.iter().map(|bounds| bounds.size().dot(row));
    let total = lengths.sum::<f64>() + GAP * boxes.len().saturating_sub(1) as f64;
    let mut at = -total / 2.0;
    for (piece, own) in pieces.iter_mut().zip(&boxes) {
        let size = own.size().dot(row);
        // Across the row they stay in line with the whole.
        let aside = own.center() - bounds.center();
        let aside = aside - row * aside.dot(row) + row * (at + size / 2.0);
        let [x, y] = piece.placement.offset_mm;
        piece.placement.offset_mm = [x + aside.x, y + aside.y];
        at += size + GAP;
    }
    let first = session.document().next;
    session.history.apply(Command::Add {
        objects: pieces,
        replaces: Some(object),
    })?;
    let mut list = ObjectList::new(session.document());
    list.objects.retain(|summary| summary.object >= first);
    Ok(list)
}

/// Cuts an object with a plane or a box, and keeps one side of the cut or both. All places are as the object
/// stands on the bed now, in mm from the left, front and lower corner of the box around it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CutObject {
    /// The object.
    pub object: ObjectId,
    /// What to cut with.
    pub with: CutTool,
    /// What to keep. By default both, as two objects next to each other.
    #[serde(default)]
    pub keep: CutSide,
}

/// What an object is cut with.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum CutTool {
    /// A plane, which may be inclined.
    Plane {
        /// A point of the plane, in mm.
        at_mm: [f64; 3],
        /// The direction across the plane. What lies on the side that it points to is `outside`.
        normal: [f64; 3],
    },
    /// A box along the axes of the bed.
    Box {
        /// Its smallest coordinates, in mm.
        from_mm: [f64; 3],
        /// Its largest coordinates, in mm.
        to_mm: [f64; 3],
    },
}

/// A straight piece of the line in which a cut meets the surface of an object.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct CutMark {
    /// Its ends.
    pub ends: [Point3; 2],
    /// The direction out of the object there.
    pub normal: Vec3,
}

impl CutTool {
    /// Where the cut meets a surface, to show it before it is made. `corner` is the left, front and lower
    /// corner of the box around the object, in the coordinates of the triangles.
    ///
    /// It is only for drawing: the numbers are rounded, and the pieces are in no order. The cut itself is
    /// exact.
    ///
    /// # References
    ///
    /// - [Liang–Barsky algorithm](https://en.wikipedia.org/wiki/Liang%E2%80%93Barsky_algorithm)
    pub fn outline(&self, triangles: &[[Point3; 3]], corner: Point3) -> Vec<CutMark> {
        let vector = |[x, y, z]: [f64; 3]| Vec3::new(x, y, z);
        // The planes. The tool is behind all of them.
        let planes = match *self {
            Self::Plane { at_mm, normal } => vec![(corner + vector(at_mm), vector(normal))],
            Self::Box { from_mm, to_mm } => {
                let (from, to) = (corner + vector(from_mm), corner + vector(to_mm));
                let axes = [Vec3::X, Vec3::Y, Vec3::Z].into_iter();
                axes.flat_map(|axis| [(from, -axis), (to, axis)]).collect()
            }
        };
        let mut marks = Vec::new();
        for corners in triangles {
            let [a, b, c] = *corners;
            let Some(normal) = (b - a).cross(c - a).normalized() else {
                continue;
            };
            for (index, &(origin, across)) in planes.iter().enumerate() {
                let heights = corners.map(|corner| (corner - origin).dot(across));
                let crossed = (0..3).filter_map(|side| {
                    let next = (side + 1) % 3;
                    let (from, to) = (heights[side], heights[next]);
                    // A corner in the plane counts as above it.
                    let share = from / (from - to);
                    ((from < 0.0) != (to < 0.0)).then(|| corners[side].lerp(corners[next], share))
                });
                let crossed: Vec<Point3> = crossed.collect();
                let &[from, to] = crossed.as_slice() else {
                    continue;
                };
                let mut range = [0.0_f64, 1.0_f64];
                let others = planes.iter().enumerate();
                for (_, &(origin, across)) in others.filter(|(other, _)| *other != index) {
                    let start = (from - origin).dot(across);
                    let change = (to - from).dot(across);
                    if change > 0.0 {
                        range[1] = range[1].min(-start / change);
                    } else if change < 0.0 {
                        range[0] = range[0].max(-start / change);
                    } else if start > 0.0 {
                        range = [1.0, 0.0];
                    }
                }
                if range[0] < range[1] {
                    let ends = range.map(|share| from.lerp(to, share));
                    marks.push(CutMark { ends, normal });
                }
            }
        }
        marks
    }
}

/// What remains after a cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum CutSide {
    /// Both parts, as two objects.
    #[default]
    Both,
    /// What is inside of the box, or behind the plane.
    Inside,
    /// What is outside of the box, or in front of the plane.
    Outside,
}

impl CutObject {
    /// The steps that keep the inside, and those that keep the outside.
    fn steps(&self, placed: &Placed, session: &Session) -> Result<[Action; 2], OperationError> {
        let stand = Stand::new(placed, &session.tolerance)?;
        let bounds = placed.solid(&session.tolerance)?.bounds();
        let half = bounds.size() * 0.5;
        // From the corner of the box to below the middle of the object.
        let corner = Vec3::new(half.x, half.y, 0.0);
        let numbers = |v: Vec3| [v.x, v.y, v.z].map(Dimension::Number);
        let is_finite = |values: &[f64; 3]| values.iter().all(|value| value.is_finite());
        let cut = |[x, y, z]: [f64; 3], normal: Vec3| {
            let point = stand.to_recipe(Point3::new(x, y, z) - corner);
            Action::Cut {
                at_mm: numbers(point - Point3::ORIGIN),
                normal: numbers(stand.normal_to_recipe(normal)),
            }
        };
        match self.with {
            CutTool::Plane { at_mm, normal } => {
                let [x, y, z] = normal;
                let normal = Vec3::new(x, y, z).normalized();
                let normal = normal.ok_or(OperationError::NoDirection)?;
                if !is_finite(&at_mm) {
                    return Err(OperationError::NoPlace);
                }
                Ok([cut(at_mm, normal), cut(at_mm, -normal)])
            }
            CutTool::Box { from_mm, to_mm } => {
                let is_box = (0..3).all(|axis| to_mm[axis] - from_mm[axis] > 1e-3);
                if !(is_finite(&from_mm) && is_finite(&to_mm) && is_box) {
                    return Err(OperationError::NoBox);
                }
                let place = |[x, y, z]: [f64; 3]| stand.to_recipe(Point3::new(x, y, z) - corner);
                let shape = if stand.is_turned() {
                    // Its sides are not along the axes of the recipe: it is what six planes leave of a
                    // larger box.
                    let own = placed.object.solid.bounds();
                    let size = own.size();
                    let [x, y, z] = [size.x, size.y, size.z].map(|side| side + 2.0);
                    let mut steps = vec![Step {
                        name: "all".to_owned(),
                        action: Action::Add(Body {
                            at_mm: numbers(own.center() - Point3::ORIGIN - Vec3::Z * (z / 2.0)),
                            ..Shape::Box {
                                size_mm: [x, y, z].map(Dimension::Number),
                            }
                            .into()
                        }),
                    }];
                    let names = ["left", "right", "front", "back", "bottom", "top"];
                    let sides = [Vec3::X, Vec3::Y, Vec3::Z].into_iter();
                    let sides = sides.flat_map(|axis| [(from_mm, -axis), (to_mm, axis)]);
                    steps.extend(names.iter().zip(sides).map(|(name, (at, normal))| Step {
                        name: (*name).to_owned(),
                        action: cut(at, normal),
                    }));
                    let recipe = Recipe {
                        parameters: BTreeMap::new(),
                        steps,
                    };
                    Body::from(Shape::Part {
                        recipe: Box::new(recipe),
                        scale: [1.0; 3],
                    })
                } else {
                    let both = [place(from_mm), place(to_mm)];
                    let both = Bounds3::from_point(both[0]).union(Bounds3::from_point(both[1]));
                    let (size, middle) = (both.size(), both.center());
                    let base = Vec3::new(middle.x, middle.y, both.min().z);
                    Body {
                        at_mm: numbers(base),
                        ..Shape::Box {
                            size_mm: numbers(size),
                        }
                        .into()
                    }
                };
                Ok([Action::Intersect(shape.clone()), Action::Remove(shape)])
            }
        }
    }
}

impl Operation for CutObject {
    type Response = ObjectList;
    const NAME: &'static str = "cut_object";
    const SUMMARY: &'static str = "Cuts an object with a plane in any direction or with a box, and keeps one side or both as two objects.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = false;

    fn run(
        &self,
        session: &mut Session,
        monitor: &dyn Monitor,
    ) -> Result<ObjectList, OperationError> {
        let placed = session.document().object(self.object)?.clone();
        let [inside, outside] = self.steps(&placed, session)?;
        let whole = recipe(&placed.object);
        let all = materials(session);
        let volume = placed.object.solid.volume();
        let piece = |session: &Session, action: Action, name: &str| {
            let mut recipe = whole.clone();
            let step = Step {
                name: free_name(&whole, "cut"),
                action,
            };
            recipe.steps.push(step);
            let (object, _) = make(session, name, &recipe, &all, monitor).map_err(|error| {
                let is_missed = matches!(
                    error,
                    OperationError::Recipe {
                        error: RecipeError::Nothing,
                        ..
                    }
                );
                if is_missed {
                    OperationError::MissedCut
                } else {
                    error
                }
            })?;
            // The other side has nothing then.
            if (object.solid.volume() - volume).abs() <= 1e-9 * volume.abs() {
                return Err(OperationError::MissedCut);
            }
            Ok(Arc::new(object))
        };
        let title = &placed.object.title;
        let one = |action| (action, title.clone());
        let kept = match self.keep {
            CutSide::Inside => one(inside),
            CutSide::Outside => one(outside),
            CutSide::Both => {
                let mut pieces = Vec::new();
                for (index, action) in [inside, outside].into_iter().enumerate() {
                    pieces.push(Placed {
                        object: piece(session, action, &format!("{title} {}", index + 1))?,
                        placement: placed.placement,
                        supports: None,
                    });
                }
                let bounds = placed.solid(&session.tolerance)?.bounds();
                return replace_with_row(session, self.object, pieces, bounds, Vec3::X);
            }
        };
        let object = piece(session, kept.0, &kept.1)?;
        placed.placement.apply(&object.solid, &session.tolerance)?;
        let command = Command::Reshape(self.object, object);
        session.history.apply(command)?;
        let mut list = ObjectList::new(session.document());
        list.objects.retain(|summary| summary.object == self.object);
        Ok(list)
    }
}

impl Operation for ListEdges {
    type Response = EdgeList;
    const NAME: &'static str = "list_edges";
    const SUMMARY: &'static str =
        "Lists the sharp edges of an object with their place, to round or chamfer some of them.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<EdgeList, OperationError> {
        let object = &session.document().object(self.object)?.object;
        let tolerance = &session.tolerance;
        let lines = chosen_lines(&object.solid, &recipe(object), &self.edges, tolerance);
        let lines = lines.map_err(|error| OperationError::Recipe {
            step: String::new(),
            error,
        })?;
        let summaries = lines.iter().filter_map(|line| {
            let next = line.points.iter().skip(1);
            let mut length: f64 = line
                .points
                .iter()
                .zip(next)
                .map(|(a, b)| a.distance(*b))
                .sum();
            if let (true, Some(first), Some(last)) =
                (line.is_closed, line.points.first(), line.points.last())
            {
                length += last.distance(*first);
            }
            let bounds = Bounds3::from_points(line.points.iter().copied())?;
            let [from_mm, to_mm] = [bounds.min(), bounds.max()].map(|p| [p.x, p.y, p.z]);
            Some(EdgeSummary {
                kind: match line.kind {
                    EdgeKind::Outer => EdgeName::Outer,
                    EdgeKind::Inner => EdgeName::Inner,
                },
                length_mm: length,
                angle_rad: line.angle,
                is_closed: line.is_closed,
                from_mm,
                to_mm,
            })
        });
        let mut edges: Vec<EdgeSummary> = summaries.collect();
        let count = edges.len();
        edges.sort_by(|a, b| b.length_mm.total_cmp(&a.length_mm));
        edges.truncate(MOST_EDGES);
        Ok(EdgeList { count, edges })
    }
}

impl EditObject {
    fn change(&self, recipe: &mut Recipe) -> Result<(), OperationError> {
        for (name, value) in &self.parameters {
            match value {
                Some(value) => recipe.parameters.insert(name.clone(), value.clone()),
                None => recipe.parameters.remove(name),
            };
        }
        for change in &self.steps {
            let position = |steps: &[Step], name: &str| {
                let found = steps.iter().position(|step| step.name == name);
                found.ok_or_else(|| OperationError::Recipe {
                    step: name.to_owned(),
                    error: RecipeError::NoSuchStep(
                        steps.iter().map(|step| step.name.clone()).collect(),
                    ),
                })
            };
            match change {
                StepChange::Delete { name } => {
                    let index = position(&recipe.steps, name)?;
                    recipe.steps.remove(index);
                }
                StepChange::Put { step, before } => {
                    let old = recipe.steps.iter().position(|old| old.name == step.name);
                    if let Some(old) = old {
                        recipe.steps.remove(old);
                    }
                    let index = match before {
                        Some(name) => position(&recipe.steps, name)?,
                        None => old.unwrap_or(recipe.steps.len()),
                    };
                    recipe.steps.insert(index, (**step).clone());
                }
            }
        }
        Ok(())
    }
}

impl Operation for EditObject {
    type Response = MadeObject;
    const NAME: &'static str = "edit_object";
    const SUMMARY: &'static str = "Changes dimensions or steps of an object and makes it again: resize it, add or move holes, round or \
         chamfer edges, cut, hollow, flatten, erase details, refine, bend or twist it. Works for imported models too.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = true;

    fn run(
        &self,
        session: &mut Session,
        monitor: &dyn Monitor,
    ) -> Result<MadeObject, OperationError> {
        let before = Arc::clone(&session.document().object(self.object)?.object);
        let mut recipe = recipe(&before);
        self.change(&mut recipe)?;
        let name = self.name.as_ref().unwrap_or(&before.title);
        let (after, steps) = make(session, name, &recipe, &materials(session), monitor)?;
        let command = Command::Reshape(self.object, Arc::new(after));
        // The placement must be possible for the new form too.
        let placement = session.document().object(self.object)?.placement;
        if let Command::Reshape(_, object) = &command {
            placement.apply(&object.solid, &session.tolerance)?;
        }
        session.history.apply(command)?;
        MadeObject::new(session, self.object, steps)
    }
}

impl Operation for CopyObject {
    type Response = MadeObject;
    const NAME: &'static str = "copy_object";
    const SUMMARY: &'static str = "Adds another object with the same form, next to the others.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = false;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<MadeObject, OperationError> {
        let original = session.document().object(self.object)?.clone();
        let mut object = (*original.object).clone();
        if let Some(name) = &self.name {
            object.title.clone_from(name);
            // The name of an object of a file is not in a job, but that of a recipe is.
            let materials = match &object.origin {
                Origin::File(_) => Materials {
                    models: vec![Arc::clone(&original.object)],
                    ..Materials::default()
                },
                Origin::Recipe { materials, .. } => materials.clone(),
            };
            let recipe = recipe(&object);
            object.origin = Origin::Recipe { recipe, materials };
        }
        let id = add_standing(session, object, original.placement, original.supports)?;
        MadeObject::new(session, id, Vec::new())
    }
}

impl Operation for CombineObjects {
    type Response = MadeObject;
    const NAME: &'static str = "combine_objects";
    const SUMMARY: &'static str = "Unites objects as they stand on the bed, subtracts some from the first, or keeps what they share.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = false;

    fn run(
        &self,
        session: &mut Session,
        monitor: &dyn Monitor,
    ) -> Result<MadeObject, OperationError> {
        let count = self.objects.len();
        let mut different = self.objects.clone();
        different.sort_unstable();
        different.dedup();
        if !(2..=MOST_COMBINED).contains(&count) || different.len() != count {
            return Err(OperationError::Combined);
        }
        let mut steps = Vec::new();
        for (index, &id) in self.objects.iter().enumerate() {
            let placed = session.document().object(id)?;
            let solid = placed.solid(&session.tolerance)?;
            // The point that goes to the middle of the bed.
            let origin = placed.placement.origin(&solid, 0.0, 0.0);
            let at_mm = [-origin.x, -origin.y, -origin.z].map(Dimension::Number);
            let rotation = placed.placement.rotation();
            let turn = rotation.and_then(|rotation| {
                let axis = rotation.axis()?;
                Some(Turn {
                    axis: [axis.x, axis.y, axis.z].map(Dimension::Number),
                    angle_rad: Dimension::Number(rotation.angle()),
                })
            });
            let body = Body {
                shape: Shape::Part {
                    recipe: Box::new(recipe(&placed.object)),
                    scale: placed.placement.scale,
                },
                turn: turn.into_iter().collect(),
                at_mm,
                repeat: Vec::new(),
                on: Vec::new(),
            };
            steps.push(Step {
                name: format!("{} ({id})", placed.object.title),
                action: match self.how {
                    _ if index == 0 => Action::Add(body),
                    Combination::Unite => Action::Add(body),
                    Combination::Subtract => Action::Remove(body),
                    Combination::Intersect => Action::Intersect(body),
                },
            });
        }
        let recipe = Recipe {
            parameters: BTreeMap::new(),
            steps,
        };
        let (object, steps) = make(session, &self.name, &recipe, &materials(session), monitor)?;
        let center = object.solid.bounds().center();
        let placement = Placement {
            offset_mm: [center.x, center.y],
            ..Placement::default()
        };
        let id = session.document().next;
        let object = Arc::new(object);
        session.history.apply(Command::Combine {
            objects: self.objects.clone(),
            result: Placed {
                object,
                placement,
                supports: None,
            },
        })?;
        MadeObject::new(session, id, steps)
    }
}

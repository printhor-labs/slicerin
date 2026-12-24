//! Making parts and changing them.

use std::collections::BTreeMap;
use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::Monitor;
use slicerin_kernel::{Bounds3, EdgeKind, Repairs};

use super::exchange::add_objects;
use super::inspection::{InspectObject, Measurements};
use super::{Effect, Operation};
use crate::document::{Command, Object, ObjectId, Origin, Placed};
use crate::error::{OperationError, RecipeError};
use crate::placement::Placement;
use crate::recipe::{
    Action, Body, Dimension, EdgeName, Edges, Materials, Recipe, Shape, Step, Turn, Workshop,
    chosen_lines,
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
        is_deferring: session.is_deferring,
        used: Default::default(),
        tolerance: &session.tolerance,
        monitor,
    };
    let (solid, effects) = workshop.make(recipe)?;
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
    let object = Object {
        title: name.to_owned(),
        origin: Origin::Recipe {
            recipe: recipe.clone(),
            materials: used,
        },
        solid,
        repairs: Repairs::default(),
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
    fn new(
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
        // Room for it as it stands, and the same scale and rotation.
        let solid = original.solid(&session.tolerance)?.into_owned();
        let id = {
            let mut trial = session.clone();
            let standing = Object {
                solid,
                ..object.clone()
            };
            let id = add(&mut trial, standing)?;
            let place = trial.document().object(id)?.placement.offset_mm;
            let placement = Placement {
                offset_mm: place,
                ..original.placement
            };
            let object = Arc::new(object);
            let copy = Placed { object, placement };
            session.history.apply(Command::Add {
                objects: vec![copy],
                replaces: None,
            })?;
            id
        };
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
            result: Placed { object, placement },
        })?;
        MadeObject::new(session, id, steps)
    }
}

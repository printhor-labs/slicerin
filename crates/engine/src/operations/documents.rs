//! The document: its objects, its settings and its history.

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use slicerin_cam::monitor::Monitor;
use slicerin_cam::settings::InvalidSetting;
use slicerin_kernel::{Bounds2, Footprint, Point2, Rotation3, Sheet, Tolerance, Vec2, Vec3};

use super::exchange::{Bytes, objects_of};
use super::modelling::make;
use super::{Effect, Operation};
use crate::document::{Command, Document, History, Object, ObjectId, Placed};
use crate::error::OperationError;
use crate::job::{JobFile, JobObject};
use crate::placement::Placement;
use crate::recipe::{Cloud, FileReference, Materials};
use crate::session::Session;
use crate::settings::Settings;

/// Starts again with an empty document and the default settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CreateDocument {}

/// Replaces the document by that of a job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct OpenJob {
    /// The job.
    pub job: JobFile,
    /// The content of each different file, in the order in which the objects of the job, or their
    /// recipes, first refer to them. A file with several objects is given once.
    pub files: Vec<Bytes>,
}

/// Returns the document as a job, to repeat it later.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SaveJob {}

/// Lists the objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListObjects {}

/// Removes an object.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RemoveObject {
    /// The object.
    pub object: ObjectId,
}

/// Gives an object another name.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenameObject {
    /// The object.
    pub object: ObjectId,
    /// Its new name, with at most 200 characters.
    pub name: String,
}

/// Moves, turns and scales an object.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct PlaceObject {
    /// The object.
    pub object: ObjectId,
    /// Where it stands from now on. It replaces the previous placement.
    pub placement: Placement,
}

/// Turns an object so that one of its sides lies on the bed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct LayObject {
    /// The object.
    pub object: ObjectId,
    /// The direction that will point to the bed, as the object stands now. To lay it on a
    /// face, use the direction in which that face looks. The length does not matter.
    pub down: [f64; 3],
}

/// Turns an object about an axis.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct TurnObject {
    /// The object.
    pub object: ObjectId,
    /// The axis, as the bed sees it: X to the right, Y to the back and Z up. The length does not
    /// matter.
    pub axis: [f64; 3],
    /// The angle, in radians. Seen from the tip of the axis, a positive one is counter-clockwise.
    pub angle_rad: f64,
}

/// Moves all objects next to each other, around the middle of the bed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ArrangeObjects {
    /// Smallest distance between two objects, in mm.
    #[serde(default = "default_gap")]
    pub gap_mm: f64,
    /// How the parts share the bed. `outlines` needs the least material of a sheet.
    #[serde(default)]
    pub by: ArrangeBy,
}

/// What decides how near two objects may be.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ArrangeBy {
    /// The boxes around them. They keep their direction.
    #[default]
    Boxes,
    /// Their outlines from above, so that they fit into each other, also into holes. They may get
    /// quarter turns around the vertical.
    Outlines,
}

fn default_gap() -> f64 {
    ArrangeObjects::default().gap_mm
}

impl Default for ArrangeObjects {
    fn default() -> Self {
        Self {
            gap_mm: 5.0,
            by: ArrangeBy::Boxes,
        }
    }
}

/// Goes back to the document before the last change.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct UndoChange {}

/// Repeats the last change that was undone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RedoChange {}

/// Returns the settings.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetSettings {}

/// Replaces all settings.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChangeSettings {
    /// The new settings.
    pub settings: Settings,
}

/// Changes some settings and keeps the others.
///
/// # References
///
/// - P. Hoffman, J. Snell (2014), *JSON Merge Patch*,
///   [doi:10.17487/RFC7396](https://doi.org/10.17487/RFC7396)
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct AdjustSettings {
    /// The settings to change, in the form of `get_settings`. For example,
    /// `{"process": {"walls": 3}}`. A value of `null` brings back the default.
    pub changes: Map<String, Value>,
}

/// The document changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
pub struct Done {
    /// How many changes can be undone.
    pub undoable: usize,
    /// How many changes can be repeated.
    pub redoable: usize,
}

/// The objects of a document.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct ObjectList {
    /// The objects, in the order in which they were added.
    pub objects: Vec<ObjectSummary>,
}

/// An object in a list.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct ObjectSummary {
    /// Its identifier, for other operations.
    pub object: ObjectId,
    /// Its name: that in its file, or that of the file.
    pub name: String,
    /// Name of the file that it comes from, or nothing if it was made or changed here.
    pub file: Option<String>,
    /// Where it stands.
    pub placement: Placement,
}

/// The settings of a document.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct SettingsResponse {
    /// The settings.
    pub settings: Settings,
}

impl Done {
    fn new(session: &Session) -> Self {
        let (undoable, redoable) = session.history.depth();
        Self { undoable, redoable }
    }
}

impl ObjectList {
    pub(super) fn new(document: &Document) -> Self {
        let objects = document.objects.iter();
        let summary = |(id, placed): (&ObjectId, &Placed)| ObjectSummary {
            object: *id,
            name: placed.object.title.clone(),
            file: placed.object.model().map(|model| model.file.name.clone()),
            placement: placed.placement,
        };
        Self {
            objects: objects.map(summary).collect(),
        }
    }
}

impl Operation for CreateDocument {
    type Response = Done;
    const NAME: &'static str = "create_document";
    const SUMMARY: &'static str = "Starts again with an empty document and the default settings.";
    const EFFECT: Effect = Effect::Destructive;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Done, OperationError> {
        session.history = History::default();
        Ok(Done::new(session))
    }
}

impl Operation for OpenJob {
    type Response = ObjectList;
    const NAME: &'static str = "open_job";
    const SUMMARY: &'static str = "Replaces the document by that of a job.";
    const EFFECT: Effect = Effect::Destructive;
    const IS_IDEMPOTENT: bool = true;

    fn run(
        &self,
        session: &mut Session,
        monitor: &dyn Monitor,
    ) -> Result<ObjectList, OperationError> {
        let Self { job, files } = self;
        if job.version != JobFile::VERSION {
            return Err(OperationError::JobVersion {
                version: job.version,
                supported: JobFile::VERSION,
            });
        }
        let sources = job.files();
        if sources.len() != files.len() {
            return Err(OperationError::JobFiles {
                expected: sources.len(),
                given: files.len(),
            });
        }
        job.settings.validate().map_err(OperationError::Settings)?;
        let mut document = Document {
            settings: job.settings.clone(),
            ..Document::default()
        };
        let mut materials = Materials::default();
        let (mut with_models, mut with_points) = (Vec::new(), Vec::new());
        for object in &job.objects {
            match &object.recipe {
                None => with_models.push(object.model().file),
                Some(recipe) => {
                    recipe.for_each_model(&mut |model| with_models.push(model.file.clone()));
                    recipe.for_each_cloud(&mut |file| with_points.push(file));
                }
            }
        }
        for (source, file) in sources.iter().zip(files) {
            if FileReference::new(&source.name, &file.0) != *source {
                let name = source.name.clone();
                return Err(OperationError::JobContent { name });
            }
            if with_points.contains(&source) {
                materials.clouds.push(Arc::new(Cloud {
                    file: source.clone(),
                    content: Arc::from(&*file.0),
                }));
            }
            if with_models.contains(source) {
                let objects = objects_of(session, &source.name, &file.0)?;
                materials.models.extend(objects.into_iter().map(Arc::new));
            }
        }
        for reference in &job.objects {
            let placement = reference.placement;
            placement.validate().map_err(OperationError::Settings)?;
            let object = if let Some(recipe) = &reference.recipe {
                Arc::new(make(session, &reference.name, recipe, &materials, monitor)?.0)
            } else {
                let model = reference.model();
                let mut models = materials.models.iter();
                let found = models.find(|object| object.model() == Some(&model));
                let found = found.ok_or_else(|| OperationError::JobContent {
                    name: reference.name.clone(),
                })?;
                match &reference.title {
                    Some(title) if *title != found.title => {
                        let mut renamed = Object::clone(found);
                        renamed.title.clone_from(title);
                        Arc::new(renamed)
                    }
                    _ => Arc::clone(found),
                }
            };
            let supports = reference.supports.clone();
            let object = Placed {
                object,
                placement,
                supports,
            };
            let used = document.objects.insert(reference.id, object);
            let next = reference.id.0.checked_add(1).filter(|_| used.is_none());
            let next = next.ok_or(OperationError::JobIdentifier {
                object: reference.id,
            })?;
            document.next = document.next.max(ObjectId(next));
        }
        session.history = History::new(document);
        Ok(ObjectList::new(session.document()))
    }
}

impl Operation for SaveJob {
    type Response = JobFile;
    const NAME: &'static str = "save_job";
    const SUMMARY: &'static str = "Returns the document as a job, to repeat it later.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<JobFile, OperationError> {
        let document = session.document();
        let objects = document.objects.iter();
        Ok(JobFile {
            version: JobFile::VERSION,
            objects: objects
                .map(|(id, object)| JobObject::new(*id, object))
                .collect(),
            settings: document.settings.clone(),
        })
    }
}

impl Operation for ListObjects {
    type Response = ObjectList;
    const NAME: &'static str = "list_objects";
    const SUMMARY: &'static str = "Lists the objects of the document.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<ObjectList, OperationError> {
        Ok(ObjectList::new(session.document()))
    }
}

impl Operation for RemoveObject {
    type Response = Done;
    const NAME: &'static str = "remove_object";
    const SUMMARY: &'static str = "Removes an object from the document.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = false;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Done, OperationError> {
        session.history.apply(Command::Remove(self.object))?;
        Ok(Done::new(session))
    }
}

impl Operation for RenameObject {
    type Response = Done;
    const NAME: &'static str = "rename_object";
    const SUMMARY: &'static str = "Gives an object another name.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Done, OperationError> {
        const LIMIT: usize = 200;
        let name = self.name.trim();
        if name.is_empty() || name.chars().count() > LIMIT {
            return Err(OperationError::Name { limit: LIMIT });
        }
        let placed = session.document().object(self.object)?;
        if placed.object.title != name {
            let mut object = Object::clone(&placed.object);
            name.clone_into(&mut object.title);
            let command = Command::Reshape(self.object, Arc::new(object));
            session.history.apply(command)?;
        }
        Ok(Done::new(session))
    }
}

impl PlaceObject {
    fn apply(self, session: &mut Session) -> Result<Done, OperationError> {
        let Self { object, placement } = self;
        let before = session.document().object(object)?;
        if placement != before.placement {
            let after = Placed {
                placement,
                ..before.clone()
            };
            placement.validate().map_err(OperationError::Settings)?;
            after.solid(&session.tolerance)?;
            session
                .history
                .apply(Command::Place(vec![(object, placement)]))?;
        }
        Ok(Done::new(session))
    }
}

impl Operation for PlaceObject {
    type Response = Done;
    const NAME: &'static str = "place_object";
    const SUMMARY: &'static str = "Moves, turns and scales an object on the bed.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Done, OperationError> {
        self.apply(session)
    }
}

impl Operation for LayObject {
    type Response = Done;
    const NAME: &'static str = "lay_object";
    const SUMMARY: &'static str = "Turns an object so that one of its sides lies on the bed.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = false;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Done, OperationError> {
        let mut placement = session.document().object(self.object)?.placement;
        let [x, y, z] = self.down;
        let turn = Rotation3::between(Vec3::new(x, y, z), -Vec3::Z);
        let turn = turn.ok_or(OperationError::NoDirection)?;
        let before = placement.rotation().unwrap_or(Rotation3::IDENTITY);
        placement.rotation = (turn * before).quaternion();
        let object = self.object;
        PlaceObject { object, placement }.apply(session)
    }
}

impl Operation for TurnObject {
    type Response = Done;
    const NAME: &'static str = "turn_object";
    const SUMMARY: &'static str = "Turns an object about an axis, further than it is now.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = false;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Done, OperationError> {
        let mut placement = session.document().object(self.object)?.placement;
        let [x, y, z] = self.axis;
        let turn = Rotation3::from_axis_angle(Vec3::new(x, y, z), self.angle_rad);
        let turn = turn.filter(|_| self.angle_rad.is_finite());
        let turn = turn.ok_or(OperationError::NoDirection)?;
        let before = placement.rotation().unwrap_or(Rotation3::IDENTITY);
        placement.rotation = (turn * before).quaternion();
        let object = self.object;
        PlaceObject { object, placement }.apply(session)
    }
}

impl Operation for ArrangeObjects {
    type Response = Done;
    const NAME: &'static str = "arrange_objects";
    const SUMMARY: &'static str = "Moves all objects next to each other, around the middle of the bed: by the boxes around them, or by their outlines, which saves material.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = true;

    /// Puts the boxes around the objects on shelves: from the deepest one to the flattest one,
    /// each goes to the first shelf with room for it. The shelves are about as long as all of
    /// them together are deep, or as long as the bed if they would be too many. If the objects
    /// do not fit on the bed at all, some stand outside of it afterwards.
    ///
    /// # References
    ///
    /// - E. G. Coffman et al. (1980), *Performance Bounds for Level-Oriented Two-Dimensional
    ///   Packing Algorithms*, [doi:10.1137/0209062](https://doi.org/10.1137/0209062)
    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Done, OperationError> {
        let gap = self.gap_mm;
        if !(0.0..=1000.0).contains(&gap) {
            return Err(OperationError::Settings(vec![InvalidSetting {
                name: "gap_mm",
                value: gap,
                min: 0.0,
                max: 1000.0,
            }]));
        }
        let document = session.document();
        if self.by == ArrangeBy::Outlines {
            let placements = nested(document, gap, &session.tolerance)?;
            return place_all(session, placements);
        }
        let mut objects = Vec::new();
        for (id, placed) in &document.objects {
            let solid = placed.solid(&session.tolerance)?;
            let size = placed.placement.footprint(&solid).size() + Vec2::new(gap, gap);
            objects.push((*id, placed.placement, size));
        }
        // Sorting is stable, so equal ones stay in the order of their identifiers.
        objects.sort_by(|a, b| b.2.y.total_cmp(&a.2.y));
        let sizes: Vec<Vec2> = objects.iter().map(|(_, _, size)| *size).collect();
        let area: f64 = sizes.iter().map(|size| size.x * size.y).sum();
        let room = document.settings.work_space();
        let bed = room.width + gap;
        let mut places = shelves(&sizes, area.sqrt().min(bed));
        let depth = |places: &[Bounds2]| {
            let all = places.iter().copied().reduce(Bounds2::union);
            all.map_or(0.0, |all| all.size().y)
        };
        if depth(&places) > room.depth + gap {
            places = shelves(&sizes, bed);
        }
        let Some(all) = places.iter().copied().reduce(Bounds2::union) else {
            return Ok(Done::new(session));
        };
        let placements = objects
            .iter()
            .zip(&places)
            .map(|((id, placement, _), place)| {
                let offset = place.center() - all.center();
                let offset_mm = [offset.x, offset.y];
                (
                    *id,
                    Placement {
                        offset_mm,
                        ..*placement
                    },
                )
            });
        let placements = placements.collect();
        place_all(session, placements)
    }
}

/// Moves several objects at once, if anything changes.
fn place_all(
    session: &mut Session,
    placements: Vec<(ObjectId, Placement)>,
) -> Result<Done, OperationError> {
    let objects = &session.document().objects;
    let is_same = |(id, placement): &(ObjectId, Placement)| objects[id].placement == *placement;
    if !placements.iter().all(is_same) {
        session.history.apply(Command::Place(placements))?;
    }
    Ok(Done::new(session))
}

/// An object in one of the directions that it may have.
struct Turned {
    placement: Placement,
    /// Of the box around it, in mm.
    size: Vec2,
    /// What it covers, without and with the gap.
    own: Footprint,
    wide: Footprint,
}

/// Places for all objects by their outlines, around the middle of the bed.
///
/// From the largest one to the smallest one, each goes to the first free place in the direction in which it
/// ends nearest to the front. First the sheet is about square, and if that is too deep, as wide as the
/// bed. If the parts do not fit on that either, this is an error.
///
/// # References
///
/// - J. A. Bennell, J. F. Oliveira (2008), *The geometry of nesting problems: A tutorial*,
///   [doi:10.1016/j.ejor.2006.11.038](https://doi.org/10.1016/j.ejor.2006.11.038)
/// - B. S. Baker, E. G. Coffman, R. L. Rivest (1980), *Orthogonal Packings in Two Dimensions*,
///   [doi:10.1137/0209064](https://doi.org/10.1137/0209064)
fn nested(
    document: &Document,
    gap: f64,
    tolerance: &Tolerance,
) -> Result<Vec<(ObjectId, Placement)>, OperationError> {
    /// Squares along the longer side of the bed.
    const SQUARES: f64 = 400.0;
    /// How much larger than the parts the first sheet is, because some room is always lost.
    const SPARE: f64 = 1.3;
    let room = document.settings.work_space();
    let step = room.width.max(room.depth) / SQUARES;
    let mut objects = Vec::new();
    for (id, placed) in &document.objects {
        let mut turned = Vec::new();
        for quarter in 0..4 {
            let placement = placed.placement.turned(quarter);
            let moved = Placed {
                placement,
                ..placed.clone()
            };
            let solid = moved.solid(tolerance)?;
            let cover = |margin| {
                let found = Footprint::new(&solid, step, margin);
                found.ok_or(OperationError::TooLargeToArrange { object: *id })
            };
            turned.push(Turned {
                placement,
                size: placement.footprint(&solid).size(),
                own: cover(0.0)?,
                wide: cover(gap)?,
            });
        }
        objects.push((*id, turned));
    }
    // Sorting is stable, so equal ones stay in the order of their identifiers.
    objects.sort_by(|a, b| b.1[0].own.area().total_cmp(&a.1[0].own.area()));
    let areas = objects.iter().map(|(_, turned)| turned[0].wide.area());
    let longest = objects.iter().flat_map(|(_, turned)| turned);
    let longest = longest.map(|one| one.size.x).fold(0.0, f64::max) + 4.0 * step;
    let side = (SPARE * areas.sum::<f64>()).sqrt().max(longest);
    let mut found = None;
    if side < room.width.min(room.depth) {
        found = fill([side, side], step, &objects);
    }
    let found = found.or_else(|| fill([room.width, room.depth], step, &objects));
    let found = found.ok_or(OperationError::NoRoomToArrange {
        width: room.width,
        depth: room.depth,
    })?;
    let boxes = found.iter().map(|(_, one, corner)| {
        let corner = Point2::ORIGIN + *corner;
        Bounds2::from_point(corner).union(Bounds2::from_point(corner + one.size))
    });
    let Some(all) = boxes.reduce(Bounds2::union) else {
        return Ok(Vec::new());
    };
    let placements = found.iter().map(|(id, one, corner)| {
        let offset = Point2::ORIGIN + *corner + one.size / 2.0 - all.center();
        let offset_mm = [offset.x, offset.y];
        (
            *id,
            Placement {
                offset_mm,
                ..one.placement
            },
        )
    });
    Ok(placements.collect())
}

/// The direction of each object and the corner of its box on a sheet, or `None` if they do not all fit.
fn fill(
    [width, depth]: [f64; 2],
    step: f64,
    objects: &[(ObjectId, Vec<Turned>)],
) -> Option<Vec<(ObjectId, &Turned, Vec2)>> {
    let mut sheet = Sheet::new(width, depth, step)?;
    let mut found = Vec::with_capacity(objects.len());
    for (id, turned) in objects {
        let places = turned
            .iter()
            .filter_map(|one| Some((one, sheet.find(&one.own)?)));
        // The first of equal ones, so that repeating it changes nothing.
        let (one, place) = places.min_by(|(a, at), (b, other)| {
            let ends = |one: &Turned, at: &Vec2| at.y + one.size.y;
            let (first, second) = (ends(a, at), ends(b, other));
            let is_same = (first - second).abs() < step / 2.0;
            if is_same {
                std::cmp::Ordering::Equal
            } else {
                first.total_cmp(&second)
            }
        })?;
        sheet.cover(&one.wide, place);
        found.push((*id, one, place));
    }
    Some(found)
}

/// Places for boxes on shelves of some length, or longer if one box is.
fn shelves(sizes: &[Vec2], length: f64) -> Vec<Bounds2> {
    // For each shelf, how long it is already, and where it starts.
    let mut shelves: Vec<Vec2> = Vec::new();
    let mut top = 0.0;
    let places = sizes.iter().map(|size| {
        let free = shelves.iter().position(|shelf| shelf.x + size.x <= length);
        let shelf = free.unwrap_or_else(|| {
            shelves.push(Vec2::new(0.0, top));
            top += size.y;
            shelves.len() - 1
        });
        let corner = Point2::ORIGIN + shelves[shelf];
        shelves[shelf].x += size.x;
        Bounds2::from_point(corner).union(Bounds2::from_point(corner + *size))
    });
    places.collect()
}

impl Operation for UndoChange {
    type Response = Done;
    const NAME: &'static str = "undo_change";
    const SUMMARY: &'static str = "Goes back to the document before the last change.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = false;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Done, OperationError> {
        session.history.undo()?;
        Ok(Done::new(session))
    }
}

impl Operation for RedoChange {
    type Response = Done;
    const NAME: &'static str = "redo_change";
    const SUMMARY: &'static str = "Repeats the last change that was undone.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = false;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Done, OperationError> {
        session.history.redo()?;
        Ok(Done::new(session))
    }
}

impl Operation for GetSettings {
    type Response = SettingsResponse;
    const NAME: &'static str = "get_settings";
    const SUMMARY: &'static str = "Returns the settings: the profile (printer, laser or mill), and the machine, material and process of each.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(
        &self,
        session: &mut Session,
        _: &dyn Monitor,
    ) -> Result<SettingsResponse, OperationError> {
        let settings = session.settings().clone();
        Ok(SettingsResponse { settings })
    }
}

impl ChangeSettings {
    fn apply(self, session: &mut Session) -> Result<Done, OperationError> {
        if self.settings != *session.settings() {
            let command = Command::ChangeSettings(Box::new(self.settings));
            session.history.apply(command)?;
        }
        Ok(Done::new(session))
    }
}

impl Operation for ChangeSettings {
    type Response = Done;
    const NAME: &'static str = "change_settings";
    const SUMMARY: &'static str = "Replaces all settings. Those left out get their default.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Done, OperationError> {
        self.clone().apply(session)
    }
}

impl Operation for AdjustSettings {
    type Response = Done;
    const NAME: &'static str = "adjust_settings";
    const SUMMARY: &'static str = "Changes some settings and keeps the others.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Done, OperationError> {
        let settings = merged(session.settings(), &self.changes)?;
        ChangeSettings { settings }.apply(session)
    }
}

/// Settings with some changes. They are not checked yet.
pub(super) fn merged(
    settings: &Settings,
    changes: &Map<String, Value>,
) -> Result<Settings, OperationError> {
    let wrong = |error: serde_json::Error| OperationError::Changes(error.to_string());
    let mut value = serde_json::to_value(settings).map_err(wrong)?;
    merge(&mut value, changes);
    serde_json::from_value(value).map_err(wrong)
}

/// Applies a merge patch. The depth is limited, because the parser of JSON limits it.
///
/// # References
///
/// - P. Hoffman, J. Snell (2014), *JSON Merge Patch*,
///   [doi:10.17487/RFC7396](https://doi.org/10.17487/RFC7396)
fn merge(target: &mut Value, patch: &Map<String, Value>) {
    if !target.is_object() {
        *target = Value::Object(Map::new());
    }
    let Value::Object(fields) = target else {
        return;
    };
    for (name, change) in patch {
        match change {
            Value::Null => {
                fields.remove(name);
            }
            Value::Object(patch) => {
                merge(fields.entry(name.clone()).or_insert(Value::Null), patch);
            }
            change => {
                fields.insert(name.clone(), change.clone());
            }
        }
    }
}

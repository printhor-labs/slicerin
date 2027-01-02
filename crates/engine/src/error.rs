//! Why an operation is not possible.

use slicerin_cam::planar::LayerError;
use slicerin_cam::settings::InvalidSetting;
use slicerin_cut::CutError;
use slicerin_fdm::PlanError;
use slicerin_formats::ImportError;
use slicerin_gcode::WriteError;
use slicerin_kernel::{RegionError, SolidError};
use slicerin_mill::MillError;
use slicerin_motion::Problem;
use slicerin_reconstruct::ReconstructError;
use thiserror::Error;

use crate::document::ObjectId;
use crate::operations::PlanId;
use crate::recipe::{DimensionError, ScanJob};
use crate::template::TemplateError;

/// How many kinds of problems of a program are described.
const DESCRIBED: usize = 5;

/// Why a step of a recipe is not possible.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum RecipeError {
    /// A dimension has no value.
    #[error(transparent)]
    Dimension(DimensionError),
    /// A dimension is too small or too large.
    #[error("`{name}` must be from {min} to {max}, but it is {value}")]
    Range {
        /// Name of the dimension.
        name: &'static str,
        /// Its value.
        value: f64,
        /// The smallest value accepted.
        min: f64,
        /// The largest value accepted.
        max: f64,
    },
    /// A number of things has decimals.
    #[error("`{name}` must be a whole number, but it is {value}")]
    NotWhole {
        /// Name of the dimension.
        name: &'static str,
        /// Its value.
        value: f64,
    },
    /// A direction is zero.
    #[error("`{0}` needs a length other than zero")]
    NoDirection(&'static str),
    /// A parameter has a name that calculations cannot use.
    #[error("a parameter needs a name of letters without accents, digits and `_`, not `{0}`")]
    Name(String),
    /// A step has no name, or that of another one.
    #[error("each step needs a name that no other one has")]
    StepName,
    /// There is no step with this name.
    #[error("there is no such step; the recipe has {}", .0.join(", "))]
    NoSuchStep(Vec<String>),
    /// The first step does not add anything.
    #[error("there is nothing yet, so the first step must be `add`")]
    NothingYet,
    /// No face looks in the direction.
    #[error(
        "no face of the part looks in this direction there; `list_faces` shows which there are"
    )]
    NoFace,
    /// No flat or exactly round face is there.
    #[error(
        "no flat or exactly round face lies there entirely; `list_faces` shows them in `exact`, and `flatten` makes a rough one flat"
    )]
    NoExactFace,
    /// What lies farthest in a direction is not a flat face.
    #[error(
        "the part does not end there in a flat face, but in something round or rough, so that end cannot be moved. Scale the part, or add something there"
    )]
    NotOutermost,
    /// A face is chosen neither by its direction nor by a box.
    #[error("say which face: `towards` for a flat one, or `within` for a round one")]
    WhichFace,
    /// The outline of a face cannot be that much wider or narrower.
    #[error("the outline of the face cannot get this margin: {0}")]
    Margin(#[source] RegionError),
    /// No hole is near a place.
    #[error("there is no hole at this place; `list_holes` shows which there are")]
    NoHole,
    /// No border of a surface is near a place.
    #[error("the surface at this place has no border with sharp edges")]
    NoBorder,
    /// The outline of a face without a face.
    #[error("`face_outline` needs `on`, the face whose outline it takes")]
    NotOnFace,
    /// The part has no volume after a step.
    #[error("nothing would be left of the part")]
    Nothing,
    /// An outline encloses nothing.
    #[error("the outline encloses no area")]
    NoArea,
    /// The font does not have a letter.
    #[error("the font has no `{letter}`: use another character, or draw it with a path")]
    NoLetter {
        /// The letter.
        letter: char,
    },
    /// Nothing of the part lies after the start of a deformation.
    #[error("no part lies after `at_mm` in the direction of `axis`, so nothing would change")]
    NothingThere,
    /// A model of a file is not in the document.
    #[error("the document has no object of the file `{file}`, or not that one: import it first")]
    NoModel {
        /// Name of the file.
        file: String,
    },
    /// A scan has no files, or too many.
    #[error("a scan needs from 1 to 100 files")]
    ScanFiles,
    /// The surface of a scan cannot be calculated.
    #[error(transparent)]
    Scan(ReconstructError),
    /// There are no photos, or too many.
    #[error("an object needs from 6 to 200 photos")]
    PhotoFiles,
    /// The photos do not show the object well enough.
    #[error(transparent)]
    Photos(slicerin_reconstruct::PhotoError),
    /// Too many steps, copies, points or triangles.
    #[error("this is too large: use fewer steps, copies or points, or larger cells")]
    TooLarge,
    /// The geometry is not possible.
    #[error(transparent)]
    Solid(SolidError),
}

/// Why an operation is not possible. The document did not change.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum OperationError {
    /// The document does not have this object.
    #[error("there is no object {object}; the document has {}", list(existing))]
    NoSuchObject {
        /// The identifier.
        object: ObjectId,
        /// The identifiers that exist.
        existing: Vec<ObjectId>,
    },
    /// An object needs another name.
    #[error("the name must have from 1 to {limit} characters")]
    Name {
        /// Most characters.
        limit: usize,
    },
    /// The library does not have this tool.
    #[error("there is no tool “{name}” in the library; {}", match &existing[..] {
        [] => "it is empty".to_owned(),
        names => format!("it has “{}”", names.join("”, “")),
    })]
    NoSuchTool {
        /// The name.
        name: String,
        /// The names that exist.
        existing: Vec<String>,
    },
    /// The library has a tool with this name.
    #[error("there is a tool “{name}” already; use another name, or remove that one first")]
    ToolExists {
        /// The name.
        name: String,
    },
    /// The file could not be written.
    #[error("the file cannot be written: {0}")]
    Export(String),
    /// There is no failure to export.
    #[error("nothing is wrong with these objects: their G-code can be written")]
    NoFailure,
    /// There is nothing to plan.
    #[error("the document has no objects")]
    NoObjects,
    /// All identifiers were used.
    #[error("the document has had too many objects")]
    TooManyObjects,
    /// This plan was never made, or a newer one has replaced it.
    #[error("there is no plan {plan}: {}", match latest {
        Some(latest) => format!("only the latest one, {latest}, is kept"),
        None => "nothing was planned yet".to_owned(),
    })]
    NoSuchPlan {
        /// The identifier.
        plan: PlanId,
        /// The plan that exists.
        latest: Option<PlanId>,
    },
    /// There is no earlier document.
    #[error("there is nothing to undo")]
    NothingToUndo,
    /// Nothing was undone since the last change.
    #[error("there is nothing to redo")]
    NothingToRedo,
    /// Some settings, or parts of a placement, are not valid.
    #[error("{}", lines(.0))]
    Settings(Vec<InvalidSetting>),
    /// The G-code of the user has a name without a value.
    #[error(transparent)]
    Template(#[from] TemplateError),
    /// The objects do not fit next to each other on the bed.
    #[error(
        "the objects do not all fit on the bed of {width} x {depth} mm; use a smaller gap, or remove some of them"
    )]
    NoRoomToArrange {
        /// Along X, in mm.
        width: f64,
        /// Along Y, in mm.
        depth: f64,
    },
    /// An object is many times larger than the bed.
    #[error("object {object} is far too large for the bed; make it smaller with `place_object`")]
    TooLargeToArrange {
        /// The object.
        object: ObjectId,
    },
    /// The file cannot be used.
    #[error(transparent)]
    Import(#[from] ImportError),
    /// The file is a drawing, which has no volume.
    #[error("the model is a drawing, which has no layers")]
    NotSolid,
    /// A drawing has nothing to cut.
    #[error("the drawing has no closed outlines and no lines that can be used")]
    EmptyDrawing,
    /// The object cannot be scaled or turned like this.
    #[error("the object cannot be placed like this: {0}")]
    Placement(#[from] SolidError),
    /// A recipe does not work.
    #[error("{}{error}", if step.is_empty() { String::new() } else { format!("step `{step}`: ") })]
    Recipe {
        /// The step, or nothing if it is about the whole recipe.
        step: String,
        /// What is wrong.
        error: RecipeError,
    },
    /// The surface of a scan, or a smooth one, is missing. It only happens after
    /// [`Session::defer_scans`](crate::Session::defer_scans).
    #[error("the surface must be calculated first")]
    NeedsScan(Box<ScanJob>),
    /// A photo cannot be read.
    #[error("the photo `{file}` cannot be read: {error}")]
    Photo {
        /// Name of the file.
        file: String,
        /// What is wrong.
        error: String,
    },
    /// The result of a scan was changed on its way.
    #[error("the result of the scan is damaged")]
    DamagedScan,
    /// Photos and points cannot be used together.
    #[error(
        "`{name}` is of another kind than the first file: give either only photos or only points"
    )]
    MixedScan {
        /// Name of the file.
        name: String,
    },
    /// Views can only be added to an object that was made of the same kind.
    #[error(
        "object {object} does not start with files of this kind, so they cannot be added to it"
    )]
    NotScan {
        /// The object.
        object: ObjectId,
    },
    /// A model was imported as if it had points.
    #[error("`{name}` is not a scan, so it cannot have `unit_mm`, `joins` or `others`")]
    NotCloud {
        /// Name of the file.
        name: String,
    },
    /// Nothing is selected, or the object has changed since.
    #[error(
        "nothing is selected: select a hole, a surface, a border or the defects of an object first"
    )]
    NoSelection,
    /// The place does not have what should be selected.
    #[error("there is no {0} at this place: choose another point or another kind of selection")]
    NothingSelected(&'static str),
    /// The place does not hang in the air.
    #[error("there is no overhang at this place; `list_overhangs` shows which there are")]
    NoOverhang,
    /// Neither a surface nor faces go around at the place.
    #[error(
        "nothing goes around the object here: a ring is the wall of a hole, the side of a pin, or the sides of an object one after another. Click next to an edge that the ring should cross"
    )]
    NoRing,
    /// The object is sound.
    #[error("the surface of the object has no defects")]
    NoDefects,
    /// The selection is of another kind.
    #[error("this cannot be done with what is selected; `get_selection` tells what is possible")]
    NotForSelection,
    /// A point is missing or not finite.
    #[error("a point `at_mm` with three finite coordinates is needed")]
    NoPlace,
    /// A box has no volume.
    #[error("each coordinate of the end of the box must be larger than that of its start")]
    NoBox,
    /// A cut leaves everything on one side.
    #[error("the cut does not go through the object")]
    MissedCut,
    /// An angle is too large.
    #[error("`{name}` must be from 0 to 180 degrees, but it is {value}")]
    Angle {
        /// Name of the field.
        name: &'static str,
        /// The angle, in degrees.
        value: f64,
    },
    /// Objects cannot be combined like this.
    #[error("give from 2 to 100 different objects to combine")]
    Combined,
    /// It was stopped.
    #[error("it was cancelled")]
    Cancelled,
    /// A direction is zero or not finite.
    #[error("a direction needs a length other than zero")]
    NoDirection,
    /// The changes of the settings do not have the form of the settings.
    #[error("the settings cannot be changed like this: {0}")]
    Changes(String),
    /// A list is empty or too long.
    #[error("`{name}` must be from 1 to {most}, but it is {count}")]
    Count {
        /// Name of the field.
        name: &'static str,
        /// The number given.
        count: usize,
        /// The largest number accepted.
        most: usize,
    },
    /// A picture would be too small or too large.
    #[error("the size of a picture must be from {min} to {max} pixels, but it is {size}")]
    PictureSize {
        /// The size given.
        size: u32,
        /// The smallest one.
        min: u32,
        /// The largest one.
        max: u32,
    },
    /// A picture cannot be written.
    #[error("cannot write the picture: {0}")]
    Picture(String),
    /// The object cannot be divided into layers.
    #[error(transparent)]
    Layers(#[from] LayerError),
    /// The object does not have this layer.
    #[error("there is no layer {layer}: the model has {count}, and the first one is 1")]
    NoSuchLayer {
        /// The layer, counted from one.
        layer: usize,
        /// The number of layers.
        count: usize,
    },
    /// A section cannot be calculated.
    #[error("cannot compute the section: {0}")]
    Section(#[from] RegionError),
    /// The object cannot be printed.
    #[error(transparent)]
    Plan(#[from] PlanError),
    /// The objects cannot be cut with a laser.
    #[error(transparent)]
    Cut(#[from] CutError),
    /// The objects cannot be milled.
    #[error(transparent)]
    Mill(#[from] MillError),
    /// The program is not safe for the machine.
    #[error("the program is not safe: {}", first(.0))]
    Unsafe(Vec<Problem>),
    /// The program cannot be written.
    #[error(transparent)]
    Write(#[from] WriteError),
    /// The job file has another format.
    #[error("job files of version {version} are not supported, only of version {supported}")]
    JobVersion {
        /// The version of the file.
        version: u32,
        /// The version that can be read.
        supported: u32,
    },
    /// The number of files is not that of the job.
    #[error("the job needs {expected} files, but {given} were given")]
    JobFiles {
        /// Different files of the job.
        expected: usize,
        /// Files given.
        given: usize,
    },
    /// An identifier appears twice in the job, or is not valid.
    #[error("the job uses the identifier {object} twice, or it is too large")]
    JobIdentifier {
        /// The identifier.
        object: ObjectId,
    },
    /// The file is not the one that the job was made with.
    #[error("the content of `{name}` is not the same as when the job was saved")]
    JobContent {
        /// Name of the file.
        name: String,
    },
}

/// Why a request in JSON did not work.
#[derive(Debug, Error)]
pub enum CallError {
    /// There is no such operation.
    #[error("there is no operation `{0}`")]
    Unknown(String),
    /// The request does not have the form that the operation needs.
    #[error("the request is not valid: {0}")]
    Request(#[source] serde_json::Error),
    /// The operation is not possible.
    #[error(transparent)]
    Operation(#[from] OperationError),
    /// The response cannot be written.
    #[error("the response cannot be written: {0}")]
    Response(#[source] serde_json::Error),
}

fn list(objects: &[ObjectId]) -> String {
    if objects.is_empty() {
        return "none".to_owned();
    }
    let objects: Vec<_> = objects.iter().map(ToString::to_string).collect();
    objects.join(", ")
}

fn lines(problems: &[InvalidSetting]) -> String {
    let problems: Vec<_> = problems.iter().map(ToString::to_string).collect();
    problems.join("\n")
}

fn first(problems: &[Problem]) -> String {
    let mut text = Vec::new();
    let mut known: Vec<&Problem> = Vec::new();
    let mut count = 0;
    for problem in problems {
        let kind = std::mem::discriminant(problem);
        let mut others = known.iter().rev();
        let line = match others.find(|one| std::mem::discriminant(**one) == kind) {
            None => problem.to_string(),
            // The others of a kind usually follow from the first one, but each tool has its own length.
            Some(_) => match problem {
                Problem::Shaft { tool, needed, .. } => {
                    format!(
                        "the same for tool {tool}, whose cutting part needs at least {needed:.1} mm"
                    )
                }
                Problem::Holder { tool, needed, .. } | Problem::Spindle { tool, needed, .. } => {
                    format!("the same for tool {tool}, which needs at least {needed:.1} mm")
                }
                _ => continue,
            },
        };
        known.push(problem);
        count += 1;
        if count <= DESCRIBED {
            text.push(line);
        }
    }
    if count > DESCRIBED {
        text.push(format!("and {} more", count - DESCRIBED));
    }
    text.join("\n")
}

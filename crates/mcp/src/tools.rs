//! The operations of `engine` as tools, and tools for files.

use schemars::{JsonSchema, Schema, schema_for};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use slicerin_engine::{
    Bytes, CheckPhotos, Description, DrawLayer, DrawObjects, Effect, ExportFailure, ExportModel,
    ImportModel, JobFile, MakePhotoSheet, ModelFormat, Monitor, NamedFile, ObjectId, OpenJob,
    Operation, PhotoCheck, PlanId, Report, SaveJob, Session, WriteGcode, catalogue,
};

use crate::files::{FileError, Files};
use crate::viewer::{READ_VIEW, ReadView, SHOW_MODEL, ShowModel, Shown, URI, Viewer};

/// Operations with the content of files, which is too long for a conversation. There are tools
/// that take the name of a file instead.
const WITH_CONTENT: [&str; 7] = [
    ExportFailure::NAME,
    CheckPhotos::NAME,
    MakePhotoSheet::NAME,
    ImportModel::NAME,
    ExportModel::NAME,
    OpenJob::NAME,
    WriteGcode::NAME,
];

/// Tools whose answer is a picture or only a text, so it has no structure.
const WITHOUT_FORM: [&str; 3] = [DrawObjects::NAME, DrawLayer::NAME, READ_VIEW];

const LIST_FILES: &str = "list_files";
const IMPORT_FILE: &str = "import_file";
const OPEN_JOB_FILE: &str = "open_job_file";
const SAVE_JOB_FILE: &str = "save_job_file";
const SAVE_MODEL: &str = "save_model";
const SAVE_FAILURE: &str = "save_failure";
const SAVE_GCODE: &str = "save_gcode";
const SAVE_PHOTO_SHEET: &str = "save_photo_sheet";
const CHECK_PHOTO_FILES: &str = "check_photo_files";

/// Lists the files.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ListFiles {}

/// Adds the objects of a file.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct ImportFile {
    /// Name of a model in STL, 3MF or PLY format, of a drawing in SVG or DXF format, of a scan with points in PLY or XYZ format, or of
    /// a photo in JPEG or PNG format. See `list_files`.
    file: String,
    /// An object that they take the place of, in the same change.
    #[serde(default)]
    replaces: Option<ObjectId>,
    /// Only for scans and photos: more files of the same object, seen from other sides. Each scan
    /// is moved onto those before it, which it must overlap.
    #[serde(default)]
    others: Vec<String>,
    /// Only for scans and photos: an object made of scans or of photos that these are added to, as
    /// other views of it.
    #[serde(default)]
    joins: Option<ObjectId>,
    /// Only for scans: how many mm a unit of the file is. By default 1, or 1000 if the object would
    /// be smaller than 2 mm, because then the file is probably in metres.
    #[serde(default)]
    unit_mm: Option<f64>,
    /// Whether to use only the points of a PLY file that also has faces, to calculate its surface
    /// again. This closes the holes of a damaged model.
    #[serde(default)]
    as_points: bool,
}

/// Opens a job.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct OpenJobFile {
    /// Name of the job file. Its models must be next to it.
    file: String,
}

/// Saves the document.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SaveJobFile {
    /// Name of the new file, such as `part.json`. An existing file is not replaced.
    file: String,
}

/// Saves objects for other programs.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SaveModel {
    /// Name of the new file. Its end decides the format: `.3mf`, which is open and keeps units,
    /// names and exact coordinates, or `.stl`. An existing file is not replaced.
    file: String,
    /// The objects. By default all of them.
    #[serde(default)]
    objects: Vec<ObjectId>,
}

/// Saves a failure.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SaveFailure {
    /// Name of the new file, which ends in `.zip`. An existing file is not replaced.
    file: String,
}

/// Saves the sheet for photos.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SavePhotoSheet {
    /// Name of the new file, such as `sheet.pdf`. An existing file is not replaced.
    file: String,
}

/// Tells whether photos are good.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct CheckPhotoFiles {
    /// Names of the photos (JPEG or PNG), in the order in which they were taken.
    files: Vec<String>,
}

/// The saved sheet.
#[derive(Debug, Serialize, JsonSchema)]
struct SavedSheet {
    /// Its name.
    file: String,
    /// How to print it and how to take the photos.
    instructions: String,
}

/// Saves G-code.
#[derive(Debug, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
struct SaveGcode {
    /// The plan.
    plan: PlanId,
    /// Name of the new file, such as `part.gcode`. An existing file is not replaced.
    file: String,
}

/// The files that can be used.
#[derive(Debug, Serialize, JsonSchema)]
struct FileList {
    /// Their names.
    files: Vec<String>,
}

/// A new file.
#[derive(Debug, Serialize, JsonSchema)]
struct Saved {
    /// Its name.
    file: String,
    /// Its size, in bytes.
    bytes: usize,
    /// What the program needs, if it is G-code. It passed all checks.
    #[serde(skip_serializing_if = "Option::is_none")]
    report: Option<Report>,
}

/// Describes all tools, always in the same order.
pub fn list(has_files: bool, has_viewer: bool) -> Vec<Value> {
    let operations = catalogue().into_iter();
    let operations = operations.filter(|entry| !WITH_CONTENT.contains(&entry.name));
    let mut tools: Vec<Value> = operations.map(|entry| tool(&entry)).collect();
    if has_files {
        tools.extend(file_tools().iter().map(tool));
    }
    if has_viewer {
        let [show, read] = view_tools().map(|entry| tool(&entry));
        tools.push(for_page(show, &["model", "app"], true));
        // The model gains nothing from the data, so only the page sees it.
        tools.push(for_page(read, &["app"], false));
    }
    tools
}

/// Says who can use a tool, and whether its answer is shown in the page.
fn for_page(mut tool: Value, visibility: &[&str], opens: bool) -> Value {
    let mut ui = json!({ "visibility": visibility });
    if opens {
        ui["resourceUri"] = json!(URI);
    }
    tool["_meta"] = json!({ "ui": ui });
    tool
}

fn describe<Q: JsonSchema, A: JsonSchema>(
    name: &'static str,
    summary: &'static str,
    effect: Effect,
) -> Description {
    Description {
        name,
        summary,
        effect,
        is_idempotent: effect != Effect::Undoable,
        request: schema_for!(Q),
        response: schema_for!(A),
    }
}

fn view_tools() -> [Description; 2] {
    [
        describe::<ShowModel, Shown>(
            SHOW_MODEL,
            "Shows the objects, or the layers or the path of a plan, to the user in the conversation, in 3D: \
             they can turn it, zoom and go through the layers. You do not see it.",
            Effect::ReadOnly,
        ),
        describe::<ReadView, ()>(
            READ_VIEW,
            "Gives the view in 3D its data, in Base64.",
            Effect::ReadOnly,
        ),
    ]
}

/// Uses a tool of the view, or returns nothing if it is another one.
pub fn view(
    session: &Session,
    viewer: &mut Viewer,
    name: &str,
    arguments: &Map<String, Value>,
) -> Option<Result<Vec<Content>, String>> {
    let arguments = Value::Object(arguments.clone());
    match name {
        SHOW_MODEL => {
            let shown = request(arguments).and_then(|request| viewer.show(session, &request));
            Some(shown.and_then(|shown| Ok(vec![Content::Structured(answer(&shown)?)])))
        }
        READ_VIEW => {
            let part = request(arguments).and_then(|request| viewer.part(&request));
            Some(part.map(|part| vec![Content::Text(part)]))
        }
        _ => None,
    }
}

fn file_tools() -> [Description; 9] {
    let object_list = catalogue().into_iter();
    let mut object_list = object_list.filter(|entry| entry.name == ImportModel::NAME);
    let object_list = object_list.next().map(|entry| entry.response);
    let object_list = || object_list.clone().unwrap_or_default();
    [
        describe::<ListFiles, FileList>(
            LIST_FILES,
            "Lists the files that can be opened: models in STL, 3MF and PLY, drawings in SVG and DXF, scans in PLY and XYZ, \
             photos in JPEG and PNG, and jobs in JSON.",
            Effect::ReadOnly,
        ),
        Description {
            response: object_list(),
            ..describe::<ImportFile, ()>(
                IMPORT_FILE,
                "Adds the objects of an STL, 3MF or PLY file or an SVG or DXF drawing to the document, or an object that was \
                 scanned as points (PLY or XYZ) or photographed on the sheet of `save_photo_sheet` (JPEG or PNG).",
                Effect::Undoable,
            )
        },
        Description {
            response: object_list(),
            ..describe::<OpenJobFile, ()>(
                OPEN_JOB_FILE,
                "Replaces the document by that of a job file.",
                Effect::Destructive,
            )
        },
        // They add a file, so they are not read-only, although the document stays as it is.
        describe::<SaveJobFile, Saved>(
            SAVE_JOB_FILE,
            "Saves the document as a job file, which gives the same G-code again without AI.",
            Effect::Undoable,
        ),
        describe::<SaveModel, Saved>(
            SAVE_MODEL,
            "Saves objects, imported or made here, with all their changes as a 3MF or STL file for \
             other programs.",
            Effect::Undoable,
        ),
        describe::<SaveFailure, Saved>(
            SAVE_FAILURE,
            "Saves a ZIP file with the smallest piece of the objects that still cannot be planned and with the \
             settings, to report a failure of planning or of the check of its program. Offer it to the user when that \
             happens although the objects and the settings are right.",
            Effect::Undoable,
        ),
        describe::<SavePhotoSheet, SavedSheet>(
            SAVE_PHOTO_SHEET,
            "Saves the sheet to print and put under an object before taking photos of it, as a PDF file.",
            Effect::Undoable,
        ),
        describe::<SaveGcode, Saved>(
            SAVE_GCODE,
            "Verifies a plan and saves it as G-code for its machine. An unsafe one is not saved.",
            Effect::Undoable,
        ),
        describe::<CheckPhotoFiles, PhotoCheck>(
            CHECK_PHOTO_FILES,
            CheckPhotos::SUMMARY,
            Effect::ReadOnly,
        ),
    ]
}

fn tool(entry: &Description) -> Value {
    let mut tool = json!({
        "name": entry.name,
        "description": entry.summary,
        "inputSchema": plain(&entry.request),
        "annotations": {
            "readOnlyHint": entry.effect == Effect::ReadOnly,
            "destructiveHint": entry.effect == Effect::Destructive,
            "idempotentHint": entry.is_idempotent,
            "openWorldHint": false,
        },
    });
    if let (false, Value::Object(fields)) = (WITHOUT_FORM.contains(&entry.name), &mut tool) {
        fields.insert("outputSchema".to_owned(), plain(&entry.response));
    }
    tool
}

/// A schema without the name of the Rust type, which says nothing to a client.
fn plain(schema: &Schema) -> Value {
    let mut schema = schema.as_value().clone();
    if let Value::Object(fields) = &mut schema {
        fields.remove("title");
    }
    schema
}

/// What a tool may change, or nothing if there is no such tool.
pub fn effect(name: &str, has_files: bool, has_viewer: bool) -> Option<Effect> {
    let operations = catalogue().into_iter();
    let operations = operations.filter(|entry| !WITH_CONTENT.contains(&entry.name));
    let files = file_tools().into_iter().filter(|_| has_files);
    let views = view_tools().into_iter().filter(|_| has_viewer);
    let mut all = operations.chain(files).chain(views);
    all.find(|entry| entry.name == name)
        .map(|entry| entry.effect)
}

/// Uses a tool. The error is for the model, which can correct its request.
pub fn call(
    session: &mut Session,
    files: Option<&mut (dyn Files + 'static)>,
    name: &str,
    arguments: Map<String, Value>,
    monitor: &dyn Monitor,
) -> Result<Vec<Content>, String> {
    let arguments = Value::Object(arguments);
    let missing = || "this server has no files".to_owned();
    let value = match name {
        LIST_FILES => {
            let ListFiles {} = request(arguments)?;
            let files = files.ok_or_else(missing)?.list().map_err(text)?;
            answer(&FileList { files })?
        }
        IMPORT_FILE => {
            let ImportFile {
                file,
                replaces,
                others,
                joins,
                unit_mm,
                as_points,
            } = request(arguments)?;
            let files = files.ok_or_else(missing)?;
            let content = files.read(&file).map_err(text)?;
            let others = others.into_iter().map(|name| {
                let content = Bytes(files.read(&name)?);
                Ok(NamedFile { name, content })
            });
            let others: Result<Vec<_>, FileError> = others.collect();
            let request = ImportModel {
                name: file,
                content: Bytes(content),
                replaces,
                others: others.map_err(text)?,
                joins,
                unit_mm,
                as_points,
            };
            answer(&session.run(&request, monitor).map_err(text)?)?
        }
        OPEN_JOB_FILE => {
            let OpenJobFile { file } = request(arguments)?;
            let files = files.ok_or_else(missing)?;
            let job = files.read(&file).map_err(text)?;
            let job: JobFile = serde_json::from_slice(&job).map_err(text)?;
            let models = job.files().into_iter();
            let models = models.map(|source| files.read(&source.name).map(Bytes));
            let models: Result<Vec<Bytes>, FileError> = models.collect();
            let files = models.map_err(text)?;
            answer(
                &session
                    .run(&OpenJob { job, files }, monitor)
                    .map_err(text)?,
            )?
        }
        SAVE_JOB_FILE => {
            let SaveJobFile { file } = request(arguments)?;
            let files = files.ok_or_else(missing)?;
            let job = session.run(&SaveJob {}, monitor).map_err(text)?;
            let content = serde_json::to_string_pretty(&job).map_err(text)? + "\n";
            answer(&save(files, file, content.as_bytes(), None)?)?
        }
        SAVE_MODEL => {
            let SaveModel { file, objects } = request(arguments)?;
            let files = files.ok_or_else(missing)?;
            let format = ModelFormat::of_file(&file);
            let format = format.ok_or("the name of the file must end in `.3mf` or `.stl`")?;
            let request = ExportModel { objects, format };
            let model = session.run(&request, monitor).map_err(text)?;
            answer(&save(files, file, &model.content.0, None)?)?
        }
        SAVE_FAILURE => {
            let SaveFailure { file } = request(arguments)?;
            let files = files.ok_or_else(missing)?;
            if !file.to_ascii_lowercase().ends_with(".zip") {
                return Err("the name of the file must end in `.zip`".into());
            }
            let case = session.run(&ExportFailure {}, monitor).map_err(text)?;
            answer(&save(files, file, &case.content.0, None)?)?
        }
        SAVE_PHOTO_SHEET => {
            let SavePhotoSheet { file } = request(arguments)?;
            let files = files.ok_or_else(missing)?;
            let sheet = session.run(&MakePhotoSheet {}, monitor).map_err(text)?;
            let Saved { file, .. } = save(files, file, &sheet.content.0, None)?;
            answer(&SavedSheet {
                file,
                instructions: sheet.instructions,
            })?
        }
        CHECK_PHOTO_FILES => {
            let CheckPhotoFiles { files: names } = request(arguments)?;
            let files = files.ok_or_else(missing)?;
            let photos = names.into_iter().map(|name| {
                let content = Bytes(files.read(&name)?);
                Ok(NamedFile { name, content })
            });
            let photos: Result<Vec<_>, FileError> = photos.collect();
            let photos = photos.map_err(text)?;
            answer(
                &session
                    .run(&CheckPhotos { photos }, monitor)
                    .map_err(text)?,
            )?
        }
        SAVE_GCODE => {
            let SaveGcode { plan, file } = request(arguments)?;
            let files = files.ok_or_else(missing)?;
            let gcode = session.run(&WriteGcode { plan }, monitor).map_err(text)?;
            answer(&save(
                files,
                file,
                gcode.text.as_bytes(),
                Some(gcode.report),
            )?)?
        }
        _ => session.call(name, arguments, monitor).map_err(text)?,
    };
    Ok(contents(value))
}

fn request<T: DeserializeOwned>(arguments: Value) -> Result<T, String> {
    serde_json::from_value(arguments).map_err(|error| format!("the request is not valid: {error}"))
}

fn answer(value: &impl Serialize) -> Result<Value, String> {
    serde_json::to_value(value).map_err(text)
}

/// Used by `map_err`, which passes the error itself.
#[allow(clippy::needless_pass_by_value)]
fn text(error: impl ToString) -> String {
    error.to_string()
}

fn save(
    files: &mut dyn Files,
    file: String,
    content: &[u8],
    report: Option<Report>,
) -> Result<Saved, String> {
    files.create(&file, content).map_err(text)?;
    Ok(Saved {
        file,
        bytes: content.len(),
        report,
    })
}

/// A part of an answer.
#[derive(Debug, Clone, PartialEq)]
pub enum Content {
    /// Values that follow the schema of the tool.
    Structured(Value),
    /// A PNG file in Base64.
    Picture(String),
    /// Something else to read.
    Text(String),
}

/// Separates the picture from an answer.
fn contents(mut value: Value) -> Vec<Content> {
    let picture = value.as_object_mut().and_then(|map| map.remove("png"));
    match picture {
        Some(Value::String(png)) => vec![Content::Picture(png), Content::Text(value.to_string())],
        _ => vec![Content::Structured(value)],
    }
}

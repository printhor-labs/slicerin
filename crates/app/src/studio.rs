//! What the user is working on, without any drawing.
//!
//! Every change is an operation of `engine`. This module only keeps what the interface needs
//! between two of them: the files, the values being edited, and the latest result.

use std::collections::{BTreeMap, VecDeque};
use std::sync::Arc;

use serde_json::Value;

use slicerin_engine::{
    ArrangeBy, ArrangeObjects, Bounds3, Bytes, CallError, ChangeSettings, ChooseSupports,
    ClearSelection, CompareAlternatives, CreateObject, CutObject, Done, EditObject, EditSelection,
    ExportFailure, ExportModel, FailureCase, FileReference, ForgetTool, Form, GetRecipe,
    HoleSummary, ImportModel, InspectObject, InvalidSetting, JobFile, JobKind, KeepTool, LayObject,
    ListHoles, ListObjects, MakePhotoSheet, Measurements, ModelFormat, NamedFile, ObjectId,
    ObjectSummary, OpenJob, Operation, OperationError, OverhangSummary, PlaceObject, Placement,
    Point3, Profile, Recipe, RecipeResponse, RedoChange, RemoveObject, RenameObject, SaveJob,
    ScanJob, Select, SelectionEdit, SelectionKind, SelectionSummary, Session, Settings,
    SupportChoice, ToolLibrary, UndoChange, UseTool, Vec3, WorkSpace, is_photo, is_scan,
};

use crate::assistant::{self, Answer};
use crate::host::OpenedFile;
use crate::job::{Job, JobEvent, Question, RunId, Sliced, Task};
use crate::photos::Photos;

/// The document and everything around it.
#[derive(Debug, Default)]
pub struct Studio {
    session: Session,
    /// Who made each change that can be undone: an assistant or the user.
    assisted: Vec<bool>,
    /// The files that were opened, also of objects that can come back with an undo.
    models: BTreeMap<FileReference, Arc<[u8]>>,
    /// The parts on the bed, in the order in which they came.
    parts: Vec<Part>,
    /// The part that the user works with.
    selected: Option<ObjectId>,
    /// The settings as they are being edited. They may be wrong.
    pub draft: Settings,
    /// What is wrong with `draft`.
    problems: Vec<InvalidSetting>,
    run: Option<Run>,
    runs: RunId,
    /// A run that the studio needs by itself, to be started by the app.
    job: Option<Job>,
    /// The form of what is selected of a part, to draw it.
    highlight: Option<Highlight>,
    hanging: Vec<PartOverhangs>,
    /// How often the form of an object has changed.
    form_count: u64,
    /// What the user did while something was calculated. It is done afterwards.
    waiting: VecDeque<Action>,
    /// The answer to one of these.
    answer: Option<Answer>,
    /// Photos of an object that is not calculated yet.
    photos: Photos,
    result: Option<SlicedJob>,
    /// The job that makes the current result, or the one that failed with this text.
    slicing: Option<(Job, Option<String>)>,
    /// The name and the content of a file for the user, until the app takes it.
    exported: Option<(String, Vec<u8>)>,
    status: Status,
    /// Where the settings were read from, until the app asks.
    settings_name: Option<String>,
}

/// An object on the bed.
#[derive(Debug, Clone)]
pub struct Part {
    /// Its identifier, name and placement.
    pub summary: ObjectSummary,
    /// Its size and defects.
    pub measurements: Measurements,
    /// The machine for which they are.
    machine: WorkSpace,
    /// Tells whether its surface changed.
    form: Form,
    /// Its surface, around the point on the bed below its middle.
    pub triangles: Arc<Vec<[Point3; 3]>>,
}

/// What is selected of a part, as it is drawn.
#[derive(Debug, Clone)]
pub struct Highlight {
    /// The part.
    pub object: ObjectId,
    /// Its triangles, a little above those of the part.
    pub triangles: Arc<Vec<[Point3; 3]>>,
    /// Closed lines around it.
    pub lines: Vec<Vec<Point3>>,
}

/// A surface of a part that hangs in the air, as it is drawn.
#[derive(Debug, Clone)]
pub struct Hanging {
    /// What is known about it.
    pub summary: OverhangSummary,
    /// The positions of its triangles in those of the part, sorted.
    pub numbers: Vec<usize>,
    /// Its triangles, a little above those of the part.
    pub triangles: Arc<Vec<[Point3; 3]>>,
}

/// The overhangs of a part, and what they were found for.
#[derive(Debug, Clone)]
struct PartOverhangs {
    object: ObjectId,
    triangles: Arc<Vec<[Point3; 3]>>,
    settings: [f64; 3],
    is_on: [bool; 2],
    chosen: Option<Vec<[f64; 3]>>,
    all: Vec<Hanging>,
    /// Those with supports, those without and bridges without, together.
    drawn: [Arc<Vec<[Point3; 3]>>; 3],
}

/// Triangles a little above those of a part, by some mm, so that they hide them.
fn raised(triangles: &[[Point3; 3]], above: f64) -> Vec<[Point3; 3]> {
    let raised = triangles.iter().map(|&[a, b, c]| {
        let normal = (b - a).cross(c - a).normalized().unwrap_or(Vec3::ZERO);
        [a, b, c].map(|corner| corner + normal * above)
    });
    raised.collect()
}

/// A job that is running.
#[derive(Debug, Clone)]
struct Run {
    id: RunId,
    job: JobFile,
    /// The parts as they are when it starts.
    models: Vec<Model>,
    progress: f64,
    /// Whether it makes a new result, and does not only find something out.
    is_slicing: bool,
    /// Whether it exports the failure of an earlier one.
    is_export: bool,
    /// What needs the surface that it calculates.
    next: Option<Action>,
}

/// Something that needs what takes long, such as a part. It is done from the start when that is
/// there.
#[derive(Debug, Clone)]
enum Action {
    Open(Vec<OpenedFile>),
    Photos,
    Create {
        name: String,
        recipe: Recipe,
    },
    Resize {
        object: ObjectId,
        name: String,
        value: f64,
    },
    Edit(SelectionEdit),
    Cut(CutObject),
    Assist {
        tool: String,
        request: Value,
    },
}

/// Why something did not work.
#[derive(Debug)]
enum Trouble {
    Text(String),
    /// Something else has to calculate a surface first.
    Scan(Box<ScanJob>),
}

impl From<String> for Trouble {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<OperationError> for Trouble {
    fn from(error: OperationError) -> Self {
        match error {
            OperationError::NeedsScan(job) => Self::Scan(job),
            error => Self::Text(error.to_string()),
        }
    }
}

impl Trouble {
    /// Says which file it is about.
    fn in_file(self, name: &str) -> Self {
        match self {
            Self::Text(text) => Self::Text(format!("{name}: {text}")),
            scan => scan,
        }
    }
}

/// The surface of a part at its place, to compare it with a result.
#[derive(Debug, Clone)]
pub struct Model {
    /// The same as in [`Part`].
    pub triangles: Arc<Vec<[Point3; 3]>>,
    /// The point on the bed below its middle, in the coordinates of the machine.
    pub place: Point3,
}

/// A result with what it was made from.
#[derive(Debug, Clone)]
struct SlicedJob {
    job: JobFile,
    models: Vec<Model>,
    sliced: Arc<Sliced>,
}

/// The latest news for the user.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Status {
    /// The text.
    pub text: String,
    /// Whether something went wrong.
    pub is_error: bool,
}

impl Studio {
    /// Starts with the settings of the last visit.
    pub fn new(settings: Settings) -> Self {
        let mut studio = Self::default();
        let job = JobFile {
            version: JobFile::VERSION,
            objects: Vec::new(),
            settings,
        };
        let files = Vec::new();
        // If the old settings are not valid any more, the default ones stay.
        let _ = studio.session.run(&OpenJob { job, files }, &());
        studio.draft = studio.session.settings().clone();
        studio.session.defer_scans();
        studio.say("Open or drop a model or a scan to start.");
        studio
    }

    /// The settings in use, which are always valid.
    pub fn settings(&self) -> &Settings {
        self.session.settings()
    }

    /// What is wrong with the draft of the settings.
    pub fn problems(&self) -> &[InvalidSetting] {
        &self.problems
    }

    /// The parts on the bed.
    pub fn parts(&self) -> &[Part] {
        &self.parts
    }

    /// The part that the user works with. If there are parts, it is one of them.
    pub fn part(&self) -> Option<&Part> {
        let selected = self.selected?;
        let mut parts = self.parts.iter();
        parts.find(|part| part.summary.object == selected)
    }

    /// Works with another part.
    pub fn select(&mut self, object: ObjectId) {
        self.selected = Some(object);
        self.keep_selection();
    }

    /// The latest news.
    pub fn status(&self) -> &Status {
        &self.status
    }

    /// How many changes can be undone and redone.
    pub fn history(&self) -> (usize, usize) {
        self.session.depth()
    }

    /// The part of the running job that is done, from 0 to 1.
    pub fn progress(&self) -> Option<f64> {
        self.run.as_ref().map(|run| run.progress)
    }

    /// The same, but only while a new result is made.
    pub fn slicing_progress(&self) -> Option<f64> {
        let run = self.run.as_ref().filter(|run| run.is_slicing);
        run.map(|run| run.progress)
    }

    /// The latest result. It may be older than the document.
    pub fn result(&self) -> Option<&Arc<Sliced>> {
        self.result.as_ref().map(|result| &result.sliced)
    }

    /// The parts from which the latest result was made, whatever has happened to them since.
    pub fn sliced_models(&self) -> &[Model] {
        self.result.as_ref().map_or(&[], |result| &result.models)
    }

    fn models_on_bed(&self) -> Vec<Model> {
        let machine = self.settings().work_space();
        let models = self.parts.iter().map(|part| {
            let offset = part.summary.placement.offset_mm;
            Model {
                triangles: Arc::clone(&part.triangles),
                place: on_bed(&machine, offset),
            }
        });
        models.collect()
    }

    /// Forgets the result, so that the parts can be sliced again although nothing changed.
    pub fn discard_result(&mut self) {
        if self.result.take().is_some() {
            self.say("The result is discarded. You can slice again.");
        }
    }

    /// Whether the result is that of the document as it is now.
    pub fn is_result_current(&mut self) -> bool {
        /// Names change nothing in the G-code.
        fn nameless(mut job: JobFile) -> JobFile {
            for object in &mut job.objects {
                object.title = None;
                if object.recipe.is_some() {
                    object.name.clear();
                }
            }
            job
        }
        let Some(result) = &self.result else {
            return false;
        };
        let job = self.session.run(&SaveJob {}, &()).ok();
        job.is_some_and(|job| nameless(job) == nameless(result.job.clone()))
    }

    /// Tells the user something.
    pub fn say(&mut self, text: impl Into<String>) {
        self.status = Status {
            text: text.into(),
            is_error: false,
        };
    }

    /// Tells the user that something went wrong.
    pub fn complain(&mut self, text: impl Into<String>) {
        self.status = Status {
            text: text.into(),
            is_error: true,
        };
    }

    /// Uses files: models, scans, settings, or a job with its models. Several scans are views of
    /// the same object.
    pub fn open(&mut self, files: Vec<OpenedFile>) {
        let (texts, models): (Vec<_>, Vec<_>) = files
            .iter()
            .partition(|file| has_extension(&file.name, "json"));
        let opened = match (&texts[..], &models[..]) {
            ([], []) => Ok(()),
            ([], _) => return self.import(files),
            ([text], models) => self.open_json(text, models),
            _ => Err("Open one settings or job file at a time.".to_owned().into()),
        };
        if let Err(trouble) = opened {
            self.handle(trouble, Action::Open(files));
        }
    }

    /// Lets the surface of a scan be calculated, or says what is wrong.
    fn handle(&mut self, trouble: Trouble, next: Action) {
        match trouble {
            Trouble::Text(text) => self.complain(text),
            Trouble::Scan(_) if self.is_scanning() => self.wait(next),
            Trouble::Scan(scan) => {
                let file = JobFile {
                    version: JobFile::VERSION,
                    objects: Vec::new(),
                    settings: self.settings().clone(),
                };
                let task = Task::Scan(scan.request());
                let news = match scan.kind() {
                    JobKind::Scan => "Calculating the surface of the scan…",
                    JobKind::Smooth => "Making the surface smooth…",
                    JobKind::Part => "Making the part…",
                    JobKind::File => "Reading the file…",
                };
                // A result that is being calculated would be that of the document before this.
                let job = self.begin(file, scan.files(), Vec::new(), task, Some(next), news);
                self.job = Some(job);
            }
        }
    }

    /// Does something later. While a dimension is dragged, only its latest value matters.
    fn wait(&mut self, next: Action) {
        if let Action::Resize { object, name, .. } = &next {
            self.waiting.retain(|other| {
                let same = matches!(other, Action::Resize { object: o, name: n, .. }
                    if o == object && n == name);
                !same
            });
        }
        self.waiting.push_back(next);
    }

    /// Does what waits, until something takes long again.
    fn go_on(&mut self) {
        while self.run.is_none() {
            let Some(next) = self.waiting.pop_front() else {
                break;
            };
            if let Some(answer) = self.act(next) {
                self.answer = Some(answer);
            }
        }
    }

    /// The answer to a tool of the assistant that had to wait for the user, once.
    pub fn take_answer(&mut self) -> Option<Answer> {
        self.answer.take()
    }

    /// Whether the current run is for something that the user did, and not for an assistant.
    pub fn is_run_of_user(&self) -> bool {
        let next = self.run.as_ref().and_then(|run| run.next.as_ref());
        next.is_some_and(|next| !matches!(next, Action::Assist { .. }))
    }

    /// The run that the studio needs by itself, if there is one. The app starts it.
    pub fn take_job(&mut self) -> Option<Job> {
        self.job.take()
    }

    fn import(&mut self, files: Vec<OpenedFile>) {
        let is_scan = |file: &OpenedFile| is_scan(&file.name, &file.content);
        let is_photo = |file: &OpenedFile| is_photo(&file.content);
        let (photos, files): (Vec<_>, Vec<_>) = files.into_iter().partition(is_photo);
        if !photos.is_empty() {
            self.collect(photos);
        }
        let (scans, models): (Vec<_>, Vec<_>) = files.into_iter().partition(is_scan);
        let mut models = VecDeque::from(models);
        while let Some(model) = models.front() {
            match self.import_one(&model.clone(), &[]) {
                Ok(()) => models.pop_front(),
                Err(trouble) => {
                    // What is on the bed already is not opened again.
                    let rest = models.into_iter().chain(scans).collect();
                    return self.handle(trouble, Action::Open(rest));
                }
            };
        }
        if let Some((first, others)) = scans.split_first()
            && let Err(trouble) = self.import_one(first, others)
        {
            self.handle(trouble, Action::Open(scans));
        }
    }

    /// Keeps photos until there are enough of them.
    fn collect(&mut self, photos: Vec<OpenedFile>) {
        for photo in photos {
            self.photos.add(photo, false);
        }
        self.count_photos();
    }

    fn count_photos(&mut self) {
        self.say(format!("{} photos are ready.", self.photos.len()));
    }

    /// Keeps a photo of the camera of the page.
    pub fn collect_shot(&mut self, photo: OpenedFile) {
        self.photos.add(photo, true);
        self.count_photos();
    }

    /// The photos that were collected.
    pub fn photos(&self) -> &Photos {
        &self.photos
    }

    /// The photos, to work with the camera.
    pub fn photos_mut(&mut self) -> &mut Photos {
        &mut self.photos
    }

    /// Takes what is found in a photo.
    pub fn hear_photo(&mut self, run: RunId, event: JobEvent) {
        if let Some(news) = self.photos.hear(run, event) {
            self.say(news);
        }
    }

    /// Forgets the photos.
    pub fn discard_photos(&mut self) {
        self.photos.clear();
        self.say("The photos are discarded.");
    }

    /// Forgets a photo, for example because it is blurred.
    pub fn discard_photo(&mut self, id: u32) {
        self.photos.discard(id);
        self.count_photos();
    }

    /// Forgets those that cannot be used.
    pub fn discard_bad_photos(&mut self) {
        self.photos.discard_bad();
        self.count_photos();
    }

    /// Makes a part of the photos. They are kept until it is there, so that others can be added if
    /// it does not work.
    pub fn use_photos(&mut self) {
        let photos = self.photos.files();
        let Some((first, others)) = photos.split_first() else {
            return;
        };
        match self.import_one(first, others) {
            Ok(()) => {
                self.photos.clear();
                self.say("The photographed object is on the bed.");
            }
            Err(trouble) => self.handle(trouble, Action::Photos),
        }
    }

    /// The sheet to print, as a PDF file.
    pub fn photo_sheet(&mut self) -> Result<Vec<u8>, String> {
        let sheet = self.session.run(&MakePhotoSheet {}, &());
        sheet
            .map(|sheet| sheet.content.0)
            .map_err(|error| error.to_string())
    }

    fn import_one(&mut self, file: &OpenedFile, others: &[OpenedFile]) -> Result<(), Trouble> {
        let bytes = |file: &OpenedFile| Bytes(file.content.to_vec());
        let request = ImportModel {
            name: file.name.clone(),
            content: bytes(file),
            others: others
                .iter()
                .map(|other| NamedFile {
                    name: other.name.clone(),
                    content: bytes(other),
                })
                .collect(),
            ..ImportModel::default()
        };
        let imported = self.session.run(&request, &());
        let imported = imported.map_err(|error| Trouble::from(error).in_file(&file.name))?;
        for file in std::iter::once(file).chain(others) {
            let reference = FileReference::new(&file.name, &file.content);
            self.models.insert(reference, Arc::clone(&file.content));
        }
        self.selected = imported.objects.first().map(|added| added.object);
        self.refresh();
        self.say(match imported.objects.len() {
            1 => format!("{} is on the bed.", file.name),
            count => format!("The {count} parts of {} are on the bed.", file.name),
        });
        Ok(())
    }

    fn open_json(&mut self, file: &OpenedFile, models: &[&OpenedFile]) -> Result<(), Trouble> {
        let name = &file.name;
        let wrong = |error: serde_json::Error| format!("{name}: {error}");
        let value: serde_json::Value = serde_json::from_slice(&file.content).map_err(wrong)?;
        if value.get("version").is_none() {
            if !models.is_empty() {
                return Err(format!("{name} has settings, so open it without a model.").into());
            }
            self.draft = serde_json::from_value(value).map_err(wrong)?;
            self.commit_draft();
            if self.problems.is_empty() {
                self.settings_name = Some(base(name));
                self.say(format!("The settings are those of {name}."));
            }
            return Ok(());
        }
        let job: JobFile = serde_json::from_value(value).map_err(wrong)?;
        let mut contents = Vec::new();
        for source in job.files() {
            let model = &source.name;
            let content = models.iter().find(|file| file.name == *model);
            let content = content.ok_or_else(|| {
                format!("Open {name} together with its models: {model} is missing.")
            })?;
            contents.push(Arc::clone(&content.content));
        }
        let files = job.files().into_iter().zip(contents.iter().cloned());
        let files = files.collect();
        let request = OpenJob {
            job,
            files: contents
                .iter()
                .map(|content| Bytes(content.to_vec()))
                .collect(),
        };
        let opened = self.session.run(&request, &());
        opened.map_err(|error| Trouble::from(error).in_file(name))?;
        // The history starts again, so older files are not needed any more.
        self.models = files;
        self.selected = None;
        self.refresh();
        self.say(format!("The job {name} is open."));
        Ok(())
    }

    /// Takes the draft of the settings into the document, if it is valid.
    pub fn commit_draft(&mut self) {
        self.problems.clear();
        let settings = self.draft.clone();
        match self.session.run(&ChangeSettings { settings }, &()) {
            Ok(_) => self.changed(),
            Err(OperationError::Settings(problems)) => {
                self.complain("Some settings cannot be used. They are marked in red.");
                self.problems = problems;
            }
            Err(error) => self.complain(error.to_string()),
        }
    }

    /// Uses other settings.
    pub fn use_settings(&mut self, settings: Settings) {
        self.draft = settings;
        self.commit_draft();
    }

    /// The tools that the user keeps between projects.
    pub fn tools(&self) -> &ToolLibrary {
        self.session.tools()
    }

    /// Takes the tools of an earlier visit.
    pub fn recall_tools(&mut self, tools: ToolLibrary) {
        self.session.use_tools(tools);
    }

    /// Keeps a tool of the settings. Returns whether it worked.
    pub fn keep_tool(&mut self, request: &KeepTool) -> bool {
        match self.session.run(request, &()) {
            Ok(_) => {
                self.say(format!("The tool {} is kept.", request.name));
                true
            }
            Err(error) => {
                self.complain(error.to_string());
                false
            }
        }
    }

    /// Puts a kept tool into the settings.
    pub fn use_tool(&mut self, request: &UseTool) {
        self.change(request);
    }

    /// Removes a kept tool.
    pub fn forget_tool(&mut self, request: &ForgetTool) {
        match self.session.run(request, &()) {
            Ok(_) => self.say(format!("The tool {} is deleted.", request.name)),
            Err(error) => self.complain(error.to_string()),
        }
    }

    /// The name of the file from which settings were just read, once.
    pub fn take_settings_name(&mut self) -> Option<String> {
        self.settings_name.take()
    }

    /// Gives the selected part another name.
    pub fn rename(&mut self, name: &str) {
        if let Some(object) = self.object() {
            let name = name.to_owned();
            self.change(&RenameObject { object, name });
        }
    }

    /// The name and content of a file with one part or all of them, for other programs.
    pub fn export(
        &mut self,
        part: Option<ObjectId>,
        format: ModelFormat,
    ) -> Option<(String, Vec<u8>)> {
        let objects = part.into_iter().collect();
        match self.session.run(&ExportModel { objects, format }, &()) {
            Ok(written) => {
                let mut parts = self.parts.iter();
                let part = parts.find(|found| Some(found.summary.object) == part);
                let name = part.map_or_else(|| self.base_name(), |part| base(&part.summary.name));
                Some((format!("{name}.{}", format.extension()), written.content.0))
            }
            Err(error) => {
                self.complain(error.to_string());
                None
            }
        }
    }

    /// Moves, turns and scales the selected part.
    pub fn place(&mut self, placement: Placement) {
        if let Some(object) = self.object() {
            self.change(&PlaceObject { object, placement });
        }
    }

    /// Turns the selected part so that a direction points to the bed.
    pub fn lay(&mut self, down: Vec3) {
        if let Some(object) = self.object() {
            let down = [down.x, down.y, down.z];
            self.change(&LayObject { object, down });
        }
    }

    /// Moves all parts next to each other.
    pub fn arrange(&mut self, by: ArrangeBy) {
        self.change(&ArrangeObjects {
            by,
            ..ArrangeObjects::default()
        });
    }

    /// Takes the selected part away.
    pub fn remove(&mut self) {
        if let Some(object) = self.object() {
            self.change(&RemoveObject { object });
        }
    }

    /// Puts a new part on the bed, whose dimensions can be changed.
    pub fn create(&mut self, name: &str, recipe: Recipe) {
        let name = name.to_owned();
        let request = CreateObject { name, recipe };
        match self.session.run(&request, &()) {
            Ok(made) => {
                self.selected = Some(made.object);
                self.changed();
                self.say("The new part is on the bed. Change its dimensions on the left.");
            }
            Err(error) => {
                let CreateObject { name, recipe } = request;
                self.handle(error.into(), Action::Create { name, recipe });
            }
        }
    }

    /// How the selected part is made, if it has dimensions with a name.
    pub fn recipe(&mut self) -> Option<Recipe> {
        let object = self.object()?;
        let found = self.session.run(&GetRecipe { object }, &()).ok()?;
        (!found.recipe.parameters.is_empty()).then_some(found.recipe)
    }

    /// Changes a dimension of the selected part.
    pub fn resize(&mut self, name: &str, value: f64) {
        if let Some(object) = self.object() {
            self.resize_object(object, name.to_owned(), value);
        }
    }

    fn resize_object(&mut self, object: ObjectId, name: String, value: f64) {
        let request = EditObject {
            object,
            name: None,
            parameters: [(name.clone(), Some(value.into()))].into(),
            steps: Vec::new(),
        };
        match self.session.run(&request, &()) {
            Ok(_) => self.changed(),
            Err(error) => {
                let next = Action::Resize {
                    object,
                    name,
                    value,
                };
                self.handle(error.into(), next);
            }
        }
    }

    /// What is selected of a part.
    pub fn selection(&self) -> Option<&SelectionSummary> {
        self.session.selected()
    }

    /// How the selection is drawn.
    pub fn highlight(&self) -> Option<&Highlight> {
        self.highlight.as_ref()
    }

    /// Finds the overhangs of all parts again if something has changed. Of very large parts only if the user `needs` them,
    /// because it takes some time.
    pub fn find_overhangs(&mut self, needs: bool) {
        /// More triangles than this take more than a moment.
        const LARGE: usize = 1_000_000;
        /// How far the triangles are above those of the part, in mm.
        const ABOVE: f64 = 0.015;
        let settings = self.session.settings();
        let (process, is_printer) = (settings.process, settings.profile == Profile::Printer);
        let mut old = std::mem::take(&mut self.hanging);
        if !is_printer {
            return;
        }
        let key = [
            process.support_angle_deg,
            process.first_layer_height_mm,
            process.bead_width_mm,
        ];
        for part in &self.parts {
            let object = part.summary.object;
            let chosen = self.session.chosen_supports(object);
            let is_same = |known: &PartOverhangs| {
                known.object == object
                    && Arc::ptr_eq(&known.triangles, &part.triangles)
                    && known.settings == key
                    && known.is_on == [process.supports, process.support_skip_bridges]
                    && known.chosen.as_deref() == chosen
            };
            if let Some(position) = old.iter().position(is_same) {
                self.hanging.push(old.swap_remove(position));
                continue;
            }
            if part.triangles.len() > LARGE && !needs {
                continue;
            }
            // A part that cannot be measured says so elsewhere.
            let found = self.session.overhangs(object).unwrap_or_default();
            let mut drawn = [Vec::new(), Vec::new(), Vec::new()];
            let all = found.into_iter().map(|shape| {
                let triangles = raised(&shape.triangles, ABOVE);
                let which = match (shape.summary.is_supported, shape.summary.is_bridge) {
                    (true, _) => 0,
                    (false, false) => 1,
                    (false, true) => 2,
                };
                drawn[which].extend_from_slice(&triangles);
                Hanging {
                    summary: shape.summary,
                    numbers: shape.numbers,
                    triangles: Arc::new(triangles),
                }
            });
            let all = all.collect();
            self.hanging.push(PartOverhangs {
                object,
                triangles: Arc::clone(&part.triangles),
                settings: key,
                is_on: [process.supports, process.support_skip_bridges],
                chosen: chosen.map(<[_]>::to_vec),
                all,
                drawn: drawn.map(Arc::new),
            });
        }
    }

    /// The overhangs of a part, the largest ones first, as [`find_overhangs`](Self::find_overhangs) found them.
    pub fn overhangs(&self, object: ObjectId) -> &[Hanging] {
        let mut hanging = self.hanging.iter();
        let found = hanging.find(|found| found.object == object);
        found.map_or(&[], |found| &found.all)
    }

    /// The triangles of the overhangs of a part with supports, of those without, and of bridges without.
    pub fn drawn_overhangs(&self, object: ObjectId) -> Option<&[Arc<Vec<[Point3; 3]>>; 3]> {
        let mut hanging = self.hanging.iter();
        let found = hanging.find(|found| found.object == object)?;
        Some(&found.drawn)
    }

    /// Whether the settings decide which overhangs of a part get supports.
    pub fn has_automatic_supports(&self, object: ObjectId) -> bool {
        self.session.chosen_supports(object).is_none()
    }

    /// Chooses which overhangs of a part get supports.
    pub fn choose_supports(&mut self, object: ObjectId, choice: SupportChoice) {
        match self.session.run(&ChooseSupports { object, choice }, &()) {
            Ok(_) => self.changed(),
            Err(error) => self.complain(error.to_string()),
        }
    }

    /// Gives supports to an overhang, or takes them away.
    pub fn toggle_supports(&mut self, object: ObjectId, index: usize) {
        let Some(overhang) = self.overhangs(object).get(index) else {
            return;
        };
        let at_mm = vec![overhang.summary.at_mm];
        let choice = if overhang.summary.is_supported {
            SupportChoice::Remove { at_mm }
        } else {
            SupportChoice::Add { at_mm }
        };
        self.choose_supports(object, choice);
    }

    /// A number that changes with the form of the selected part, and when another one is selected.
    pub fn form_count(&self) -> u64 {
        let object = self.object().map_or(0, |object| u64::from(object.0));
        (self.form_count << 32) | object
    }

    /// Selects something of the selected part, at a point in the coordinates of its triangles.
    pub fn select_there(&mut self, what: SelectionKind, at: Option<Point3>, angle: Option<f64>) {
        self.select_seen(what, None, at, angle);
    }

    /// The same for someone who looks through the point from somewhere, so that also a window can be selected.
    pub fn select_seen(
        &mut self,
        what: SelectionKind,
        eye: Option<Point3>,
        at: Option<Point3>,
        angle: Option<f64>,
    ) {
        let Some(object) = self.object() else {
            return;
        };
        let place = |point: Option<Point3>| {
            let point = point.map(|point| self.session.recipe_point(object, point));
            point.transpose()
        };
        match place(at).and_then(|at| Ok((at, place(eye)?))) {
            Ok((at_mm, from_mm)) => self.choose(&Select {
                object,
                what,
                at_mm,
                from_mm,
                angle_deg: angle,
                limit_deg: None,
            }),
            Err(error) => self.complain(error.to_string()),
        }
    }

    /// Selects a hole at a point in the coordinates of the recipe.
    pub fn select_hole(&mut self, at_mm: [f64; 3]) {
        if let Some(object) = self.object() {
            self.choose(&Select {
                object,
                what: SelectionKind::Hole,
                at_mm: Some(at_mm),
                from_mm: None,
                angle_deg: None,
                limit_deg: None,
            });
        }
    }

    fn choose(&mut self, request: &Select) {
        match self.session.run(request, &()) {
            Ok(_) => {
                if self.status.is_error {
                    self.say("");
                }
                self.draw_selection();
            }
            Err(error) => self.complain(error.to_string()),
        }
    }

    /// Selects nothing.
    pub fn clear_selection(&mut self) {
        // It cannot fail.
        let _ = self.session.run(&ClearSelection {}, &());
        self.draw_selection();
    }

    /// The holes of the selected part.
    pub fn holes(&mut self) -> Option<Vec<HoleSummary>> {
        let object = self.object()?;
        match self.session.run(&ListHoles { object }, &()) {
            Ok(list) => Some(list.holes),
            Err(error) => {
                self.complain(error.to_string());
                None
            }
        }
    }

    /// Does something with the selection.
    pub fn edit_selection(&mut self, action: SelectionEdit) {
        let request = EditSelection { action };
        match self.session.run(&request, &()) {
            Ok(made) => {
                self.selected = Some(made.object);
                self.changed();
                self.say(match request.action {
                    SelectionEdit::Plug { .. } => "The part that fits into the hole is on the bed.",
                    _ => "The part is changed. You can undo it.",
                });
            }
            Err(error) => self.handle(error.into(), Action::Edit(request.action)),
        }
    }

    /// Cuts a part.
    pub fn cut(&mut self, request: CutObject) {
        match self.session.run(&request, &()) {
            Ok(list) => {
                self.selected = list.objects.first().map(|summary| summary.object);
                self.changed();
                self.say("The part is cut. You can undo it.");
            }
            Err(error) => self.handle(error.into(), Action::Cut(request)),
        }
    }

    /// Reads the form of the selection again.
    fn draw_selection(&mut self) {
        /// How far the triangles are above those of the part, in mm, so that they hide them.
        const ABOVE: f64 = 0.02;
        self.highlight = self.session.selection_shape().map(|shape| {
            let triangles = Arc::new(raised(&shape.triangles, ABOVE));
            let mut lines = shape.lines;
            if lines.is_empty() {
                // Nobody sees a cavity from outside.
                let bounds = Bounds3::from_points(shape.triangles.iter().flatten().copied());
                lines = bounds.map_or(lines, |bounds| box_lines(bounds.min(), bounds.max()));
            }
            Highlight {
                object: shape.object,
                triangles,
                lines,
            }
        });
    }

    /// Goes back to before the last change.
    pub fn undo(&mut self) {
        self.change(&UndoChange {});
    }

    /// Repeats what was undone.
    pub fn redo(&mut self) {
        self.change(&RedoChange {});
    }

    /// Why the parts cannot be sliced now, or `None` if they can.
    pub fn obstacle(&self) -> Option<&'static str> {
        let mut parts = self.parts.iter();
        if self.is_scanning() {
            Some("A part is being calculated.")
        } else if self.parts.is_empty() {
            Some("Open a model first.")
        } else if !self.problems.is_empty() {
            Some("Some settings cannot be used.")
        } else if !parts.all(|part| part.measurements.is_inside_machine) {
            Some("Not all parts are entirely inside the machine.")
        } else {
            None
        }
    }

    /// Whether the surface of a scan is being calculated.
    fn is_scanning(&self) -> bool {
        self.run.as_ref().is_some_and(|run| run.next.is_some())
    }

    /// How an object is made, if there is one with this number.
    pub fn recipe_of(&mut self, object: u32) -> Option<RecipeResponse> {
        let request = GetRecipe {
            object: ObjectId(object),
        };
        self.session.run(&request, &()).ok()
    }

    /// Whether an assistant made the last change, so that it may take it back.
    pub fn is_last_change_assisted(&self) -> bool {
        self.assisted.last() == Some(&true)
    }

    /// Uses a tool for the assistant. The user hears about every change, and can undo it. There is
    /// no answer yet if the surface of a scan is needed first.
    pub fn assist(&mut self, tool: &str, request: Value) -> Option<Answer> {
        // Kept in case that it has to be repeated.
        let next = Action::Assist {
            tool: tool.to_owned(),
            request: request.clone(),
        };
        let (before, _) = self.session.depth();
        let answer = match self.session.call(tool, request, &()) {
            Ok(answer) => answer,
            Err(CallError::Operation(OperationError::NeedsScan(scan))) => {
                self.handle(Trouble::Scan(scan), next);
                return None;
            }
            Err(error) => return Some(Err(error.to_string())),
        };
        // It may have selected something.
        self.draw_selection();
        if !assistant::is_read_only(tool) {
            self.changed();
            let (count, _) = self.session.depth();
            if tool != UndoChange::NAME && count > before {
                self.assisted[before..].fill(true);
            }
            self.draft = self.session.settings().clone();
            self.problems.clear();
            let what = tool.replace('_', " ");
            self.say(if tool == KeepTool::NAME {
                "The assistant kept a tool. You can delete it in the page of the tools.".to_owned()
            } else {
                format!("The assistant changed the document ({what}). You can undo it.")
            });
        }
        Some(Ok(answer))
    }

    /// Takes the surface that a run has calculated and goes on with what needed it. Returns the
    /// answer if this was a tool of the assistant.
    pub fn resume(&mut self, id: RunId, surface: &[u8]) -> Option<Answer> {
        let run = self.run.take_if(|run| run.id == id)?;
        if let Err(error) = self.session.add_scan(surface) {
            self.complain(error.to_string());
            return Some(Err(error.to_string()));
        }
        let answer = self.act(run.next?);
        self.go_on();
        answer
    }

    /// Does something that had to wait. Returns the answer if this was a tool of the assistant.
    fn act(&mut self, action: Action) -> Option<Answer> {
        match action {
            Action::Open(files) => self.open(files),
            Action::Photos => self.use_photos(),
            Action::Create { name, recipe } => self.create(&name, recipe),
            Action::Resize {
                object,
                name,
                value,
            } => {
                self.say("The part has its new size.");
                self.resize_object(object, name, value);
            }
            Action::Edit(action) => self.edit_selection(action),
            Action::Cut(request) => self.cut(request),
            Action::Assist { tool, request } => return self.assist(&tool, request),
        }
        None
    }

    /// Prepares a run of the document as it is now.
    pub fn start(&mut self) -> Option<Job> {
        if self.obstacle().is_some() {
            return None;
        }
        let news = match self.settings().profile {
            Profile::Printer => "Slicing…",
            Profile::Laser | Profile::Mill => "Calculating the path…",
        };
        self.prepare(Task::Slice, news)
    }

    /// Prepares a run that finds something out for the assistant.
    pub fn investigate(&mut self, question: Question) -> Option<Job> {
        let news = if question.name == CompareAlternatives::NAME {
            "The assistant compares alternatives…"
        } else {
            "The assistant looks at the parts…"
        };
        self.prepare(Task::Ask(question), news)
    }

    fn prepare(&mut self, task: Task, news: &str) -> Option<Job> {
        let file = self.job_file()?;
        let models = file.files().into_iter();
        let models = models.map(|model| self.models.get(&model).cloned());
        let models = models.collect::<Option<Vec<_>>>()?;
        let surfaces = self.session.scan_surfaces().ok()?;
        let surfaces = surfaces.into_iter().map(Arc::from).collect();
        Some(self.begin(file, models, surfaces, task, None, news))
    }

    fn begin(
        &mut self,
        file: JobFile,
        models: Vec<Arc<[u8]>>,
        surfaces: Vec<Arc<[u8]>>,
        task: Task,
        next: Option<Action>,
        news: &str,
    ) -> Job {
        self.runs = self.runs.wrapping_add(1);
        self.run = Some(Run {
            id: self.runs,
            job: file.clone(),
            models: self.models_on_bed(),
            progress: 0.0,
            is_slicing: task == Task::Slice,
            is_export: false,
            next,
        });
        self.say(news);
        let job = Job {
            run: self.runs,
            file,
            models,
            surfaces,
            task,
        };
        if job.task == Task::Slice {
            // Its files are shared, not copied.
            self.slicing = Some((job.clone(), None));
        }
        job
    }

    /// Whether the latest news say that the parts could not be sliced, so that this can be exported.
    pub fn has_failure(&self) -> bool {
        let failed = self.slicing.as_ref().and_then(|(_, text)| text.as_ref());
        self.status.is_error && failed == Some(&self.status.text) && self.is_free()
    }

    /// Starts to look for the smallest piece of the parts that still fails, for a file with it. The document may have
    /// changed meanwhile: it is about the parts and the settings that failed.
    pub fn export_failure(&mut self) {
        let Some((failed, _)) = self.slicing.clone().filter(|_| self.has_failure()) else {
            return;
        };
        let task = Task::Ask(Question {
            name: ExportFailure::NAME.to_owned(),
            request: serde_json::json!({}),
        });
        let news = "Looking for the smallest piece that fails…";
        let job = self.begin(
            failed.file,
            failed.models,
            failed.surfaces,
            task,
            None,
            news,
        );
        if let Some(run) = &mut self.run {
            run.is_export = true;
        }
        self.job = Some(job);
    }

    /// Whether a failure is being exported.
    pub fn is_exporting(&self) -> bool {
        self.run.as_ref().is_some_and(|run| run.is_export)
    }

    /// The file that was exported, once.
    pub fn take_exported(&mut self) -> Option<(String, Vec<u8>)> {
        self.exported.take()
    }

    fn fail(&mut self, text: String) {
        if let Some((_, failed)) = &mut self.slicing {
            *failed = Some(text.clone());
        }
        self.complain(text);
    }

    fn use_failure(&mut self, answer: Value) {
        let case = match serde_json::from_value::<FailureCase>(answer) {
            Ok(case) => case,
            Err(error) => return self.complain(error.to_string()),
        };
        self.exported = Some((format!("{}-failure.zip", self.base_name()), case.content.0));
        self.say(if case.is_repeated {
            "The case is saved: the smallest piece that fails, with the settings."
        } else {
            "The case is saved with all parts, but from the file alone they do not fail in the same way."
        });
    }

    /// Whether nothing is being calculated for the document.
    pub fn is_free(&self) -> bool {
        self.run.is_none() && self.job.is_none()
    }

    /// Forgets the run.
    pub fn cancel(&mut self) {
        self.job = None;
        self.waiting.clear();
        if let Some(run) = self.run.take() {
            self.say(match run.next {
                None if run.is_export => "The export was cancelled.",
                Some(_) => "The calculation was cancelled. Nothing has changed.",
                None => "Slicing was cancelled.",
            });
        }
    }

    /// Whether a run is the current one.
    pub fn is_running(&self, id: RunId) -> bool {
        self.run.as_ref().is_some_and(|run| run.id == id)
    }

    /// Takes what a run says, unless it was cancelled. Returns whether there is a new result.
    pub fn listen(&mut self, id: RunId, event: JobEvent) -> bool {
        let Some(run) = self.run.as_mut().filter(|run| run.id == id) else {
            return false;
        };
        match event {
            JobEvent::Progress(share) => run.progress = share,
            JobEvent::Failed(error) => {
                let is_slicing = run.is_slicing;
                let next = self.run.take().and_then(|run| run.next);
                if is_slicing {
                    self.fail(error);
                    self.go_on();
                    return false;
                }
                self.complain(match &next {
                    // Several files may have been opened at once.
                    Some(Action::Open(files)) => match &files[..] {
                        [file, ..] => format!("{}: {error}", file.name),
                        [] => error,
                    },
                    _ => error,
                });
                self.go_on();
            }
            // The app gives it to `resume`.
            JobEvent::Scanned(_) => {}
            JobEvent::Answered(answer) if run.is_export => {
                self.run = None;
                self.use_failure(answer);
            }
            JobEvent::Answered(_) => {
                self.run = None;
                self.say("The assistant has its answer.");
            }
            JobEvent::Done(sliced) => {
                let (job, models) = (run.job.clone(), std::mem::take(&mut run.models));
                self.run = None;
                let sliced = Arc::<Sliced>::from(sliced);
                match &sliced.summary.problem {
                    Some(problem) => self.fail(problem.clone()),
                    None => self.say("The G-code is ready."),
                }
                self.result = Some(SlicedJob {
                    job,
                    models,
                    sliced,
                });
                return true;
            }
        }
        false
    }

    /// The document as a job, for the command line.
    pub fn job_file(&mut self) -> Option<JobFile> {
        self.session.run(&SaveJob {}, &()).ok()
    }

    /// The name of the only part or of the first file, without extension, for the files made from
    /// it.
    pub fn base_name(&self) -> String {
        let name = match &self.parts[..] {
            [] => "slicerin",
            [part] => &part.summary.name,
            [first, ..] => first.summary.file.as_ref().unwrap_or(&first.summary.name),
        };
        base(name)
    }

    fn object(&self) -> Option<ObjectId> {
        self.part().map(|part| part.summary.object)
    }

    fn change<O: Operation<Response = Done>>(&mut self, operation: &O) {
        match self.session.run(operation, &()) {
            Ok(_) => {
                self.changed();
                self.draft = self.session.settings().clone();
                self.problems.clear();
            }
            Err(error) => self.complain(error.to_string()),
        }
    }

    fn changed(&mut self) {
        // What was undone is forgotten, and what is new comes from the user until something else is
        // known.
        self.assisted.resize(self.session.depth().0, false);
        if self.status.is_error {
            self.say("");
        }
        self.refresh();
    }

    /// Reads the parts again after a change of the document.
    fn refresh(&mut self) {
        if let Err(error) = self.try_refresh() {
            self.parts.clear();
            self.complain(error.to_string());
        }
        self.keep_selection();
        self.draw_selection();
    }

    /// Selects the latest part if the selected one is gone.
    fn keep_selection(&mut self) {
        if self.part().is_none() {
            self.selected = self.parts.last().map(|part| part.summary.object);
        }
    }

    fn try_refresh(&mut self) -> Result<(), OperationError> {
        let shape = |summary: &ObjectSummary| {
            let placement = summary.placement;
            (summary.object, placement.rotation, placement.scale)
        };
        let old = std::mem::take(&mut self.parts);
        let machine = self.session.settings().work_space();
        for summary in self.session.run(&ListObjects {}, &())?.objects {
            let object = summary.object;
            // Moving it does not change its shape.
            let mut same = old.iter();
            let form = self.session.form(object)?;
            let same = same.find(|old| shape(&old.summary) == shape(&summary) && old.form == form);
            let triangles = match same {
                Some(old) => Arc::clone(&old.triangles),
                None => {
                    self.form_count += 1;
                    Arc::new(self.session.triangles(object)?)
                }
            };
            // Large models are only measured again if there is a reason.
            let is_same = |old: &&Part| {
                old.form == form
                    && old.machine == machine
                    && old.summary.placement == summary.placement
            };
            let measurements = match old.iter().find(is_same) {
                Some(old) => old.measurements.clone(),
                None => self.session.run(&InspectObject { object }, &())?,
            };
            self.parts.push(Part {
                measurements,
                machine,
                summary,
                form,
                triangles,
            });
        }
        Ok(())
    }
}

/// The point of the bed that is this far from its middle, in the coordinates of the machine.
pub fn on_bed(machine: &WorkSpace, [x, y]: [f64; 2]) -> Point3 {
    let middle = [machine.width / 2.0, machine.depth / 2.0];
    Point3::new(middle[0] + x, middle[1] + y, 0.0)
}

/// The edges of a box, as closed lines.
pub fn box_lines(from: Point3, to: Point3) -> Vec<Vec<Point3>> {
    let corner = |x: f64, y: f64, z: f64| Point3::new(x, y, z);
    let level = |z: f64| {
        vec![
            corner(from.x, from.y, z),
            corner(to.x, from.y, z),
            corner(to.x, to.y, z),
            corner(from.x, to.y, z),
        ]
    };
    let (below, above) = (level(from.z), level(to.z));
    let sides = below.iter().zip(&above).map(|(&a, &b)| vec![a, b]);
    let sides: Vec<_> = sides.collect();
    [below, above].into_iter().chain(sides).collect()
}

/// A name that can be that of a file, without the extension of a model.
fn base(name: &str) -> String {
    const EXTENSIONS: [&str; 7] = ["stl", "3mf", "ply", "xyz", "json", "svg", "dxf"];
    let is_file = EXTENSIONS.iter().any(|end| has_extension(name, end));
    let split = name.rsplit_once('.').filter(|_| is_file);
    let name = split.map_or(name, |(base, _)| base);
    // Some systems do not allow these.
    let is_strange = |c: char| c.is_control() || "/\\:*?\"<>|".contains(c);
    let name = name.replace(is_strange, "-");
    match name.trim_matches([' ', '.']) {
        "" => "part".to_owned(),
        name => name.to_owned(),
    }
}

fn has_extension(name: &str, extension: &str) -> bool {
    let found = name.rsplit_once('.').map(|(_, found)| found);
    found.is_some_and(|found| found.eq_ignore_ascii_case(extension))
}

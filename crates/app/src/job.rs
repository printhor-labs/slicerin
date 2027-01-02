//! Slicing away from the user interface.
//!
//! A [`Job`] is a job file with its models, and [`slice`] repeats it from the start with the
//! same operations as the command line. So the result cannot depend on what the user did
//! before, and it is the same as that of `slicerin slice --job`.
//!
//! The surface of a scan also takes too long for the user interface. It is a [`Task`] of its own,
//! and later jobs get the result, so that they need not calculate it again.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use slicerin_engine::{
    Bytes, DrawLayer, Gcode, JobFile, Monitor, Occurrence, OpenJob, Operation, OperationError,
    PhotoCheck, PhotoLook, PlanObjects, PlanSummary, Portion, PreparedPlan, Preview, Profile,
    Report, Session, SmallPicture, check_looks, look_at_frame, look_at_photo, scan_surface,
};

use crate::assistant::PLAN;

/// Tells the runs apart, so that what a cancelled one still says can be ignored.
pub type RunId = u32;

/// Everything that is needed to work on a document somewhere else.
#[derive(Debug, Clone, PartialEq)]
pub struct Job {
    /// Which run it is.
    pub run: RunId,
    /// The settings and the objects. There are none while a scan is calculated.
    pub file: JobFile,
    /// The content of each different file, in the order of [`JobFile::files`] or of
    /// [`ScanJob::files`](slicerin_engine::ScanJob::files).
    pub models: Vec<Arc<[u8]>>,
    /// The surfaces of its scans, which are known already.
    pub surfaces: Vec<Arc<[u8]>>,
    /// What to do.
    pub task: Task,
}

/// What a job does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum Task {
    /// Slices all objects.
    Slice,
    /// Finds something out about the document.
    Ask(Question),
    /// Calculates the surface of a [`ScanJob`](slicerin_engine::ScanJob), given its request.
    Scan(Vec<u8>),
    /// Looks at a photo and compares it with others.
    Look {
        /// Name of its file.
        name: String,
        /// What was found in those before it.
        known: Vec<(String, PhotoLook)>,
    },
    /// Looks at the picture of a camera, which is given as one byte of brightness for each pixel.
    Glance {
        /// Number of columns.
        width: usize,
        /// Number of rows.
        height: usize,
    },
}

/// The answer to a look at a photo.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Looked {
    /// What was found in it.
    pub look: PhotoLook,
    /// A small picture of it.
    pub small: Option<SmallPicture>,
    /// How it fits to the others, as the last of them.
    pub check: PhotoCheck,
}

/// An operation that only reads, but takes long.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Question {
    /// Its name.
    pub name: String,
    /// The request.
    pub request: Value,
}

/// The result of a job.
#[derive(Debug, Clone, PartialEq)]
pub struct Sliced {
    /// Its totals and warnings.
    pub summary: Summary,
    /// The movements, to draw them.
    pub preview: Preview,
    /// All its diagnostics, one by one.
    pub occurrences: Vec<Occurrence>,
    /// The text for the machine. Empty if the program is not safe.
    pub gcode: Vec<u8>,
}

/// The totals and warnings of a job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Summary {
    /// The plan.
    pub plan: PlanSummary,
    /// What it needs.
    pub report: Report,
    /// Why the program is not safe. Then the result ends before the first step that is wrong, only to look at it, and
    /// there is no G-code.
    pub problem: Option<String>,
}

/// What a run says.
#[derive(Debug, Clone, PartialEq)]
pub enum JobEvent {
    /// The part of the work that is done, from 0 to 1.
    Progress(f64),
    /// It ended.
    Done(Box<Sliced>),
    /// The answer to its question.
    Answered(Value),
    /// The surface of its scan, for [`Session::add_scan`].
    Scanned(Vec<u8>),
    /// It cannot be done.
    Failed(String),
}

/// Runs jobs without stopping the user interface. What happens arrives as messages.
///
/// In a native window it is a thread, and in the browser some Web Workers.
///
/// # References
///
/// - [Web worker](https://en.wikipedia.org/wiki/Web_worker)
pub trait JobRunner {
    /// Starts a job. Only one runs at a time, so a previous one is cancelled.
    fn start(&mut self, job: Job);
    /// Stops the job, if there is one. No event follows, except from what was already sent.
    fn cancel(&mut self);
}

/// Does a job. The result of a program that is not safe has a [`problem`](Summary::problem).
pub fn slice(job: &Job, monitor: &dyn Monitor) -> Result<Sliced, OperationError> {
    let mut session = open(job, monitor)?;
    let [planning, writing] = halves(&session, monitor);
    let plan = session.run(&PlanObjects::default(), &planning)?;
    write(&session, plan, &writing)
}

/// Does the whole task of a job, whatever it is.
pub fn work(job: &Job, monitor: &dyn Monitor) -> JobEvent {
    let done = match &job.task {
        Task::Slice => slice(job, monitor)
            .map(|sliced| JobEvent::Done(Box::new(sliced)))
            .map_err(|error| error.to_string()),
        Task::Ask(question) => investigate(job, question, monitor).map(JobEvent::Answered),
        Task::Scan(request) => scan_surface(request, &job.models, monitor)
            .map(JobEvent::Scanned)
            .map_err(|error| error.to_string()),
        Task::Look { name, known } => look(job, name, known).map(JobEvent::Answered),
        Task::Glance { width, height } => glance(job, [*width, *height]).map(JobEvent::Answered),
    };
    done.unwrap_or_else(JobEvent::Failed)
}

fn look(job: &Job, name: &str, known: &[(String, PhotoLook)]) -> Result<Value, String> {
    /// Longest side of the small picture, in pixels.
    const SMALL: u32 = 144;
    let content = job.models.first().ok_or("there is no photo")?;
    let (look, small) = look_at_photo(content, SMALL);
    let mut looks = known.to_vec();
    looks.push((name.to_owned(), look.clone()));
    let check = check_looks(&looks);
    answer(&Looked { look, small, check })
}

fn glance(job: &Job, [width, height]: [usize; 2]) -> Result<Value, String> {
    let brightness = job.models.first().ok_or("there is no picture")?;
    let look = look_at_frame(width, height, brightness.to_vec());
    answer(&Looked {
        check: check_looks(&[(String::new(), look)]),
        ..Looked::default()
    })
}

fn answer(looked: &Looked) -> Result<Value, String> {
    serde_json::to_value(looked).map_err(|error| error.to_string())
}

/// Does a job with a question. A picture of a layer needs a plan, which is made first.
pub fn investigate(job: &Job, question: &Question, monitor: &dyn Monitor) -> Result<Value, String> {
    let mut session = open(job, &()).map_err(|error| error.to_string())?;
    let mut request = question.request.clone();
    if question.name == DrawLayer::NAME
        && let Some(fields) = request.as_object_mut()
    {
        let plan = session.run(&PlanObjects::default(), monitor);
        let plan = plan.map_err(|error| error.to_string())?.plan;
        let plan = serde_json::to_value(plan).map_err(|error| error.to_string())?;
        fields.insert(PLAN.to_owned(), plan);
    }
    let answer = session.call(&question.name, request, monitor);
    answer.map_err(|error| error.to_string())
}

fn open(job: &Job, monitor: &dyn Monitor) -> Result<Session, OperationError> {
    let mut session = Session::default();
    for surface in &job.surfaces {
        session.add_scan(surface)?;
    }
    let files = job.models.iter().map(|model| Bytes(model.to_vec()));
    let request = OpenJob {
        job: job.file.clone(),
        files: files.collect(),
    };
    session.run(&request, monitor)?;
    Ok(session)
}

/// Shares the progress between planning, and verifying and writing. For a mill, both take long.
fn halves<'a>(session: &Session, monitor: &'a dyn Monitor) -> [Portion<'a>; 2] {
    let planned = match session.settings().profile {
        Profile::Mill => 0.6,
        Profile::Printer | Profile::Laser => 1.0,
    };
    [[0.0, planned], [planned, 1.0]].map(|range| Portion::new(monitor, range))
}

fn write(
    session: &Session,
    plan: PlanSummary,
    monitor: &dyn Monitor,
) -> Result<Sliced, OperationError> {
    /// The share of the verification. The rest is only needed to show where a program fails.
    const VERIFIED: f64 = 0.8;
    let [verifying, showing] =
        [[0.0, VERIFIED], [VERIFIED, 1.0]].map(|range| Portion::new(monitor, range));
    let (report, preview, gcode, problem) = match session.write_watched(plan.plan, &verifying) {
        Ok((Gcode { text, report }, preview)) => (report, preview, text, None),
        Err(OperationError::Unsafe(problems)) => {
            let shown = session.preview_until_problem(plan.plan, &problems, &showing)?;
            let error = OperationError::Unsafe(problems);
            let Some((report, preview)) = shown else {
                return Err(error);
            };
            (report, preview, String::new(), Some(error.to_string()))
        }
        Err(error) => return Err(error),
    };
    let occurrences = session.occurrences(plan.plan)?.to_vec();
    Ok(Sliced {
        occurrences,
        summary: Summary {
            plan,
            report,
            problem,
        },
        preview,
        gcode: gcode.into_bytes(),
    })
}

/// A job that several workers do together. Each one opens it and plans some groups of layers,
/// and one of them finishes it. The result is that of [`slice`].
#[derive(Debug)]
pub struct SharedJob {
    session: Session,
    plan: PreparedPlan,
}

impl SharedJob {
    /// Does what every worker needs: opens the files and cuts them into layers.
    pub fn open(job: &Job, monitor: &dyn Monitor) -> Result<Self, OperationError> {
        let session = open(job, monitor)?;
        let plan = session.prepare_plan(&PlanObjects::default(), monitor)?;
        Ok(Self { session, plan })
    }

    /// Number of groups of layers.
    pub fn group_count(&self) -> usize {
        self.plan.group_count()
    }

    /// Plans a group of layers, for [`finish`](Self::finish).
    pub fn plan_group(&self, group: usize) -> Result<Vec<u8>, OperationError> {
        self.plan.plan_group(group)
    }

    /// Puts all groups together, in their order.
    pub fn finish(
        self,
        groups: impl IntoIterator<Item = Vec<u8>>,
        monitor: &dyn Monitor,
    ) -> Result<Sliced, OperationError> {
        let Self { mut session, plan } = self;
        let [planning, writing] = halves(&session, monitor);
        let plan = session.finish_plan(plan, groups, &planning)?;
        write(&session, plan, &writing)
    }
}

/// Which groups of a [`SharedJob`] still have to be planned, and the results of the others.
#[derive(Debug, Clone, PartialEq)]
pub struct Shares<T> {
    /// The groups that nobody has, the next one last.
    waiting: Vec<usize>,
    done: Vec<Option<T>>,
}

impl<T> Shares<T> {
    /// Nothing is done yet.
    pub fn new(count: usize) -> Self {
        Self {
            waiting: (0..count).rev().collect(),
            done: (0..count).map(|_| None).collect(),
        }
    }

    /// A group for a worker that is free.
    pub fn take(&mut self) -> Option<usize> {
        self.waiting.pop()
    }

    /// A group whose worker cannot do it.
    pub fn give_back(&mut self, group: usize) {
        self.waiting.push(group);
    }

    /// The result of a group.
    pub fn put(&mut self, group: usize, result: T) {
        if let Some(place) = self.done.get_mut(group) {
            *place = Some(result);
        }
    }

    /// The part of the groups that is done, from 0 to 1.
    pub fn progress(&self) -> f64 {
        let done = self.done.iter().flatten().count();
        done as f64 / self.done.len().max(1) as f64
    }

    /// Whether nothing is left to share, because one worker has all results and goes on alone. This is always so for a
    /// job without groups.
    pub fn is_over(&self) -> bool {
        self.done.is_empty()
    }

    /// All results in order, once, when nothing is missing.
    pub fn collect(&mut self) -> Option<Vec<T>> {
        let is_complete = self.done.iter().all(Option::is_some);
        is_complete.then(|| self.done.drain(..).flatten().collect())
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::cell::RefCell;

    use slicerin_engine::{ChangeSettings, ImportModel, SaveJob};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    /// A part with many layers.
    pub(crate) fn job() -> Job {
        job_of(include_bytes!("../../../fixtures/step.stl"))
    }

    pub(crate) fn job_of(model: &[u8]) -> Job {
        let mut session = Session::default();
        let request = ImportModel {
            name: "step.stl".to_owned(),
            content: Bytes(model.to_vec()),
            ..ImportModel::default()
        };
        session.run(&request, &()).unwrap();
        // Enough layers to share.
        let mut settings = session.settings().clone();
        settings.process.layer_height_mm = 0.08;
        session.run(&ChangeSettings { settings }, &()).unwrap();
        Job {
            run: 1,
            file: session.run(&SaveJob {}, &()).unwrap(),
            models: vec![Arc::from(model)],
            surfaces: Vec::new(),
            task: Task::Slice,
        }
    }

    #[test]
    fn a_shared_job_gives_the_same_result() {
        let job = job();
        let open = || SharedJob::open(&job, &()).unwrap();
        let workers = [open(), open(), open()];
        let mut shares = Shares::new(workers[0].group_count());
        assert!(shares.done.len() > 3, "too few to share");
        // One worker disappears with its group.
        let lost = shares.take().unwrap();
        shares.give_back(lost);
        for turn in 0.. {
            let Some(group) = shares.take() else { break };
            assert!(shares.progress() < 1.0);
            // In an order that is not theirs.
            let worker = &workers[(turn * turn) % 3];
            shares.put(group, worker.plan_group(group).unwrap());
        }
        assert_eq!(shares.progress(), 1.0);
        assert!(!shares.is_over());
        let groups = shares.collect().unwrap();
        assert!(shares.is_over() && Shares::<()>::new(0).is_over());
        let [first, ..] = workers;
        let shared = first.finish(groups, &()).unwrap();
        assert_eq!(shared, slice(&job, &()).unwrap());
    }

    /// Milling has no groups, so the page only knows what the planner and the check tell.
    #[test]
    fn milling_tells_how_far_it_is() {
        #[derive(Default)]
        struct Shares(RefCell<Vec<f64>>);
        impl Monitor for Shares {
            fn progress(&self, share: f64) {
                self.0.borrow_mut().push(share);
            }
        }
        for (axes, finish) in [("none", "both"), ("ac", "waterline")] {
            let mut job = job();
            job.file.settings = serde_json::from_value(serde_json::json!({
                "profile": "mill",
                "mill": {
                    "rotary": { "axes": axes },
                    "machine": { "max_height_mm": 300 },
                    "process": { "finish": finish, "scallop_mm": 0.2 },
                }
            }))
            .unwrap();
            let shares = Shares::default();
            let shared = SharedJob::open(&job, &shares).unwrap();
            assert_eq!(shared.group_count(), 0);
            shared.finish([], &shares).unwrap();
            let mut last = 0.0;
            for share in shares.0.into_inner() {
                assert!((last..=1.0).contains(&share), "{axes}: {last} {share}");
                assert!(share - last < 0.15, "{axes}: {last} {share}");
                last = share;
            }
            assert!(last > 0.9, "{axes}: {last}");
        }
    }

    #[test]
    fn a_missing_or_damaged_group_is_noticed() {
        let job = job();
        let finish = |change: &dyn Fn(&mut Vec<Vec<u8>>)| {
            let shared = SharedJob::open(&job, &()).unwrap();
            let groups = 0..shared.group_count();
            let mut groups: Vec<_> = groups.map(|i| shared.plan_group(i).unwrap()).collect();
            change(&mut groups);
            shared
                .finish(groups, &())
                .map(|_| ())
                .map_err(|error| error.to_string())
        };
        assert_eq!(finish(&|_| {}), Ok(()));
        for change in [
            &(|groups: &mut Vec<Vec<u8>>| drop(groups.pop())) as &dyn Fn(&mut Vec<Vec<u8>>),
            &|groups| groups[1].truncate(100),
            &|groups| groups[1].clear(),
        ] {
            let error = finish(change).unwrap_err();
            assert!(error.contains("missing or damaged"), "{error}");
        }
    }
}

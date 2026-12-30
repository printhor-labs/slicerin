//! Runs jobs in Web Workers, which are other instances of this same program.
//!
//! The first worker is always there, and more help it during a job. All of them open the job, and
//! the page hands out groups of layers to those that are free. The first one then puts the groups
//! together. The browser gives no shared memory without special headers, so everything travels as
//! messages. The large lists are buffers that change their owner, without copying them.
//!
//! A worker that is busy cannot read messages, so cancelling ends all of them and starts a new
//! one.
//!
//! # References
//!
//! - [Web worker](https://en.wikipedia.org/wiki/Web_worker)

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use eframe::wasm_bindgen::{self, JsCast as _, JsValue, closure::Closure};
use eframe::web_sys::{
    self, DedicatedWorkerGlobalScope, ErrorEvent, HtmlLinkElement, MessageEvent, Worker,
    WorkerOptions, WorkerType,
};
use js_sys::{
    Array, Float32Array, Float64Array, JsString, Object, Reflect, Uint8Array, Uint32Array,
};
use slicerin_app::{
    Job, JobEvent, JobRunner, Message, Outbox, RunId, SharedJob, Shares, Sliced, Task,
    work as do_task,
};
use slicerin_engine::{Change, Clock, Instant, Milled, Monitor, Movement, Preview, Tools, Turned};

/// The script that loads the program inside a worker.
const SCRIPT: &str = "worker.js";

/// Most workers for one job. Each one has its own copy of the model and its layers.
const MOST_WORKERS: usize = 8;

/// The part of the progress after opening the job, which is also what the planner reports when it
/// has cut all layers.
const OPENED_SHARE: f64 = 0.2;

/// The part of the progress when all layers are planned. The rest is for writing them.
const PLANNED: f64 = 0.9;

// The first element of each message says what it is, and the second one is the run.
// To a worker:
const OPEN: &str = "open";
const PLAN: &str = "plan";
const FINISH: &str = "finish";
// From a worker:
const READY: &str = "ready";
const OPENED: &str = "opened";
const PLANNED_GROUP: &str = "planned";
const PROGRESS: &str = "progress";
const DONE: &str = "done";
const ANSWERED: &str = "answered";
const SCANNED: &str = "scanned";
const FAILED: &str = "failed";

/// The side of the page.
pub struct WorkerRunner {
    team: Rc<RefCell<Team>>,
}

/// The workers and what they are doing.
struct Team {
    /// Itself, for the listeners of new workers.
    this: Weak<RefCell<Self>>,
    outbox: Outbox,
    /// The first one finishes the jobs. Without a job it is the only one.
    members: Vec<Member>,
    /// Number for the next member.
    next: u32,
    job: Option<Job>,
    /// The groups of layers, when their number is known.
    shares: Option<Shares<Uint8Array>>,
    progress: f64,
}

/// A worker.
struct Member {
    id: u32,
    worker: Worker,
    /// Its program is running.
    is_ready: bool,
    /// It has opened the job and waits.
    is_free: bool,
    /// The group of layers that it is planning.
    group: Option<usize>,
    /// They must live as long as the worker.
    _listeners: [Closure<dyn FnMut(JsValue)>; 2],
}

impl Drop for Member {
    fn drop(&mut self) {
        self.worker.terminate();
    }
}

impl WorkerRunner {
    /// Starts a worker right away, so that the first job does not wait for it.
    pub fn new(outbox: Outbox) -> Self {
        let team = Rc::new_cyclic(|this| {
            RefCell::new(Team {
                this: this.clone(),
                outbox,
                members: Vec::new(),
                next: 0,
                job: None,
                shares: None,
                progress: 0.0,
            })
        });
        if let Err(error) = team.borrow_mut().hire() {
            tracing::error!(?error, "no worker could start");
        }
        Self { team }
    }
}

impl JobRunner for WorkerRunner {
    fn start(&mut self, job: Job) {
        self.team.borrow_mut().start(job);
    }

    fn cancel(&mut self) {
        self.team.borrow_mut().cancel();
    }
}

impl Team {
    fn start(&mut self, job: Job) {
        self.cancel();
        let is_shared = job.task == Task::Slice;
        self.job = Some(job);
        self.progress = 0.0;
        let processors = web_sys::window().map(|window| window.navigator().hardware_concurrency());
        let count = processors.map_or(1, |count| (count as usize).clamp(1, MOST_WORKERS));
        let count = if is_shared { count } else { 1 };
        while self.members.len() < count {
            if let Err(error) = self.hire() {
                tracing::error!(?error, "a worker could not start");
                break;
            }
        }
        if self.members.is_empty() {
            return self.fail("The browser could not start the calculation.".to_owned());
        }
        if let Err(error) = self.open_job() {
            tracing::error!(?error, "the job was not sent");
            self.fail("The browser could not start the calculation.".to_owned());
        }
    }

    /// Ends the current job, if there is one.
    fn cancel(&mut self) {
        if self.job.is_some() {
            self.members.clear();
            self.end();
            if let Err(error) = self.hire() {
                tracing::error!(?error, "no worker could start");
            }
        }
    }

    /// The job has a result. The helpers go, because their memory never shrinks.
    fn end(&mut self) {
        self.job = None;
        self.shares = None;
        self.members.truncate(1);
        for member in &mut self.members {
            member.is_free = false;
        }
    }

    fn say(&self, event: JobEvent) {
        if let Some(job) = &self.job {
            self.outbox.send(Message::Job(job.run, event));
        }
    }

    /// Stops the job. The other workers may be busy with it, so they are replaced.
    fn fail(&mut self, text: String) {
        self.say(JobEvent::Failed(text));
        self.cancel();
    }

    /// Shows progress, which never goes back.
    fn advance(&mut self, share: f64) {
        if share > self.progress {
            self.progress = share;
            self.say(JobEvent::Progress(share));
        }
    }

    /// Adds a worker.
    fn hire(&mut self) -> Result<(), JsValue> {
        let options = WorkerOptions::new();
        options.set_type(WorkerType::Module);
        let worker = Worker::new_with_options(SCRIPT, &options)?;
        let id = self.next;
        self.next += 1;

        let team = self.this.clone();
        let heard = Closure::<dyn FnMut(JsValue)>::new(move |event: JsValue| {
            let event: MessageEvent = event.unchecked_into();
            let message: Array = event.data().unchecked_into();
            if let Some(team) = team.upgrade() {
                let mut team = team.borrow_mut();
                if let Err(error) = team.hear(id, &message) {
                    tracing::error!(?error, "a message was not sent");
                    team.fail("The browser could not go on with the calculation.".to_owned());
                }
            }
        });
        worker.set_onmessage(Some(heard.as_ref().unchecked_ref()));

        let team = self.this.clone();
        let failed = Closure::<dyn FnMut(JsValue)>::new(move |event: JsValue| {
            let reason = event.dyn_ref::<ErrorEvent>().map(ErrorEvent::message);
            tracing::error!(?reason, "a worker stopped");
            if let Some(team) = team.upgrade() {
                team.borrow_mut().lose(id);
            }
        });
        worker.set_onerror(Some(failed.as_ref().unchecked_ref()));

        // The worker uses the same compiled program, so there is nothing to download.
        let start = Object::new();
        Reflect::set(&start, &"script".into(), &script_url()?.into())?;
        Reflect::set(&start, &"module".into(), &wasm_bindgen::module())?;
        worker.post_message(&start)?;
        self.members.push(Member {
            id,
            worker,
            is_ready: false,
            is_free: false,
            group: None,
            _listeners: [heard, failed],
        });
        Ok(())
    }

    /// Sends the job to the workers that are ready. The others get it later.
    fn open_job(&self) -> Result<(), JsValue> {
        let Some(job) = &self.job else {
            return Ok(());
        };
        for member in self.members.iter().filter(|member| member.is_ready) {
            member.open(job)?;
        }
        Ok(())
    }

    /// A worker says something.
    fn hear(&mut self, id: u32, message: &Array) -> Result<(), JsValue> {
        let Some(index) = self.members.iter().position(|member| member.id == id) else {
            return Ok(());
        };
        let kind: JsString = message.get(0).unchecked_into();
        if kind == READY {
            let member = &mut self.members[index];
            member.is_ready = true;
            return match &self.job {
                Some(job) => member.open(job),
                None => Ok(()),
            };
        }
        let run = message.get(1).as_f64().map(|run| run as RunId);
        if run.is_none() || run != self.job.as_ref().map(|job| job.run) {
            return Ok(()); // It is about an earlier job.
        }
        let content = message.get(2);
        let number = || content.as_f64().unwrap_or_default();
        if kind == PROGRESS {
            // All of them open the same job, so the first one speaks for all. It also finishes it, and for a mill or a
            // laser that is all of the work.
            if index == 0 && self.shares.as_ref().is_none_or(Shares::is_over) {
                self.advance(number());
            }
        } else if kind == OPENED {
            self.shares
                .get_or_insert_with(|| Shares::new(number() as usize));
            self.members[index].is_free = true;
            self.hand_out()?;
        } else if kind == PLANNED_GROUP {
            self.members[index].is_free = true;
            self.members[index].group = None;
            if let Some(shares) = &mut self.shares {
                shares.put(number() as usize, message.get(3).unchecked_into());
                let done = shares.progress();
                self.advance(OPENED_SHARE + (PLANNED - OPENED_SHARE) * done);
            }
            self.hand_out()?;
        } else if kind == ANSWERED {
            let answer = content.as_string().unwrap_or_default();
            self.say(match serde_json::from_str(&answer) {
                Ok(answer) => JobEvent::Answered(answer),
                Err(error) => JobEvent::Failed(error.to_string()),
            });
            self.end();
        } else if kind == SCANNED {
            let surface: Uint8Array = content.unchecked_into();
            self.say(JobEvent::Scanned(surface.to_vec()));
            self.end();
        } else if kind == FAILED {
            self.fail(content.as_string().unwrap_or_default());
        } else if let Some(sliced) = read_result(message) {
            self.say(JobEvent::Done(Box::new(sliced)));
            self.end();
        }
        Ok(())
    }

    /// Gives a group to everyone who is free, or all of them to the first one when they are
    /// planned.
    fn hand_out(&mut self) -> Result<(), JsValue> {
        let (Some(job), Some(shares)) = (&self.job, &mut self.shares) else {
            return Ok(());
        };
        let run = JsValue::from(job.run);
        for member in self.members.iter_mut().filter(|member| member.is_free) {
            let Some(group) = shares.take() else { break };
            let message = Array::of3(&PLAN.into(), &run, &(group as u32).into());
            member.worker.post_message(&message)?;
            member.group = Some(group);
            member.is_free = false;
        }
        if !self.members.first().is_some_and(|first| first.is_free) {
            return Ok(());
        }
        let Some(groups) = shares.collect() else {
            return Ok(());
        };
        let buffers: Array = groups.iter().map(Uint8Array::buffer).collect();
        let groups: Array = groups.iter().collect();
        let message = Array::of3(&FINISH.into(), &run, &groups);
        let first = &mut self.members[0];
        first
            .worker
            .post_message_with_transfer(&message, &buffers)?;
        first.is_free = false;
        self.members.truncate(1);
        Ok(())
    }

    /// A worker stopped, probably because there was no more memory. The others do its part,
    /// but nobody can replace the first one.
    fn lose(&mut self, id: u32) {
        let Some(index) = self.members.iter().position(|member| member.id == id) else {
            return;
        };
        if index == 0 {
            let text = "The calculation stopped. The part may need more memory than the browser \
                        gives; its console has the details.";
            if self.job.is_some() {
                self.fail(text.to_owned());
            } else {
                self.members.clear(); // The next job gets a new one.
            }
            return;
        }
        let member = self.members.remove(index);
        if let (Some(group), Some(shares)) = (member.group, &mut self.shares) {
            shares.give_back(group);
        }
        if let Err(error) = self.hand_out() {
            tracing::error!(?error, "a message was not sent");
            self.fail("The browser could not go on with the calculation.".to_owned());
        }
    }
}

impl Member {
    fn open(&self, job: &Job) -> Result<(), JsValue> {
        let (message, buffers) = write_job(job)?;
        self.worker.post_message_with_transfer(&message, &buffers)
    }
}

/// The address of the script of this program. Trunk adds a hash to its name, and announces it
/// in the head of the page.
fn script_url() -> Result<String, JsValue> {
    let document = web_sys::window().and_then(|window| window.document());
    let document = document.ok_or("there is no document")?;
    let link = document.query_selector("link[rel=modulepreload]")?;
    let link: HtmlLinkElement = link.ok_or("the script was not found")?.dyn_into()?;
    Ok(link.href())
}

/// A job as a message, and the buffers that go with it.
fn write_job(job: &Job) -> Result<(Array, Array), JsValue> {
    let file = serde_json::to_string(&job.file).map_err(|error| error.to_string())?;
    let buffers = Array::new();
    let copy = |contents: &[Arc<[u8]>]| {
        let copies = Array::new();
        for content in contents {
            let bytes = Uint8Array::from(&**content);
            buffers.push(&bytes.buffer());
            copies.push(&bytes);
        }
        copies
    };
    let (models, surfaces) = (copy(&job.models), copy(&job.surfaces));
    let task = serde_json::to_string(&job.task).map_err(|error| error.to_string())?;
    let message = Array::of4(&OPEN.into(), &job.run.into(), &file.into(), &models);
    message.push(&task.into());
    message.push(&surfaces);
    Ok((message, buffers))
}

fn read_job(message: &Array) -> Option<Job> {
    let contents = |index| {
        let contents: Array = message.get(index).dyn_into().ok()?;
        let contents = contents.iter().map(|content| {
            let bytes: Uint8Array = content.unchecked_into();
            Arc::from(bytes.to_vec())
        });
        Some(contents.collect())
    };
    Some(Job {
        run: message.get(1).as_f64()? as RunId,
        file: serde_json::from_str(&message.get(2).as_string()?).ok()?,
        models: contents(3)?,
        surfaces: contents(5)?,
        task: serde_json::from_str(&message.get(4).as_string()?).ok()?,
    })
}

/// Where the diagnostics are in the message with a result, after what [`read_result`] reads first.
const OCCURRENCES: u32 = 9;

/// Where the material and the tools are, if it is milled: two lists. The third number tells whether the machine
/// turns the part.
const MILLED: [u32; 3] = [10, 11, 12];

/// Where the lowest points of curved layers are.
const FLOORS: u32 = 13;

fn read_result(message: &Array) -> Option<Sliced> {
    let gcode: Uint8Array = message.get(3).dyn_into().ok()?;
    let pieces: Float32Array = message.get(4).dyn_into().ok()?;
    let layers: Uint32Array = message.get(5).dyn_into().ok()?;
    let [numbers, lines, is_turned] = MILLED.map(|index| message.get(index));
    // Without milling they are not there.
    let (mut milled, mut turned) = (None, None);
    if let (Ok(numbers), Ok(lines)) = (
        numbers.dyn_into::<Float64Array>(),
        lines.dyn_into::<Float32Array>(),
    ) {
        let (numbers, lines) = (numbers.to_vec(), lines.to_vec());
        if is_turned.is_truthy() {
            turned = Some(Turned::from_lists(&numbers, &lines)?);
        } else {
            milled = Some(Milled::from_lists(&numbers, &lines)?);
        }
    }
    let [movements, changes, instants] = [6, 7, 8].map(|index| message.get(index));
    let movements = read_records(movements, |[pieces, start, end, distance, before, last]| {
        Movement {
            pieces: pieces as u32,
            start,
            end,
            distance,
            lines: [before as u32, last as u32],
        }
    });
    let changes = read_records(changes, |record| {
        let [
            count,
            time,
            fan,
            nozzle_c,
            bed_c,
            retracted,
            beam,
            rpm,
            tool,
            coolant,
            a,
            b,
            c,
        ] = record;
        let tools = Tools {
            fan,
            nozzle_c,
            bed_c,
            is_retracted: retracted != 0.0,
            has_beam: beam != 0.0,
            spindle_rpm: rpm,
            tool: tool as u32,
            has_coolant: coolant != 0.0,
            // An axis that the machine does not have is not a number.
            angles: [a, b, c].map(|angle| (!angle.is_nan()).then_some(angle)),
        };
        Change {
            movements: count as u32,
            time,
            tools,
        }
    });
    let instants = read_records(instants, |[time, distance, speed]| Instant {
        time,
        distance,
        speed,
    });
    Some(Sliced {
        occurrences: serde_json::from_str(&message.get(OCCURRENCES).as_string()?).ok()?,
        summary: serde_json::from_str(&message.get(2).as_string()?).ok()?,
        preview: Preview {
            pieces: pieces.to_vec(),
            layers: layers.to_vec(),
            movements: movements?,
            changes: changes?,
            clock: Clock {
                instants: instants?,
            },
            milled,
            turned,
            floors: message
                .get(FLOORS)
                .dyn_into::<Float64Array>()
                .ok()?
                .to_vec(),
        },
        gcode: gcode.to_vec(),
    })
}

/// Equal records as one list of numbers, which can change its owner.
fn write_records<T, const N: usize>(records: &[T], write: impl Fn(&T) -> [f64; N]) -> Float64Array {
    let numbers: Vec<f64> = records.iter().flat_map(write).collect();
    Float64Array::from(&numbers[..])
}

/// The records that [`write_records`] wrote.
fn read_records<T, const N: usize>(list: JsValue, read: impl Fn([f64; N]) -> T) -> Option<Vec<T>> {
    let numbers = list.dyn_into::<Float64Array>().ok()?.to_vec();
    let (records, _) = numbers.as_chunks::<N>();
    Some(records.iter().map(|record| read(*record)).collect())
}

/// The side of the worker: waits for work.
pub fn serve(scope: DedicatedWorkerGlobalScope) {
    crate::web::init_logging();
    std::panic::set_hook(Box::new(|panic| tracing::error!("{panic}")));
    let target = scope.clone();
    let mut opened = None;
    let heard = Closure::<dyn FnMut(MessageEvent)>::new(move |event: MessageEvent| {
        let message: Array = event.data().unchecked_into();
        if let Err(error) = work(&target, &message, &mut opened) {
            tracing::error!(?error, "the result was not sent");
            let text = "The result is too large for the browser.";
            let failed = Array::of3(&FAILED.into(), &message.get(1), &text.into());
            let _ = target.post_message(&failed);
        }
    });
    scope.set_onmessage(Some(heard.as_ref().unchecked_ref()));
    heard.forget(); // It is needed until the worker ends.
    if let Err(error) = scope.post_message(&Array::of1(&READY.into())) {
        tracing::error!(?error, "the page does not listen");
    }
}

/// Does what a message asks for. The job stays open between messages.
fn work(
    scope: &DedicatedWorkerGlobalScope,
    message: &Array,
    opened: &mut Option<SharedJob>,
) -> Result<(), JsValue> {
    let kind: JsString = message.get(0).unchecked_into();
    let (run, content) = (message.get(1), message.get(2));
    let reporter = Reporter {
        scope,
        run: &run,
        percent: Cell::new(0.0),
    };
    let result = if kind == OPEN {
        *opened = None; // Its memory is needed.
        let Some(job) = read_job(message) else {
            return Err("the job cannot be read".into());
        };
        if job.task != Task::Slice {
            let (kind, text) = match do_task(&job, &reporter) {
                JobEvent::Scanned(surface) => {
                    let surface = Uint8Array::from(&surface[..]);
                    let message = Array::of3(&SCANNED.into(), &run, &surface);
                    let buffers = Array::of1(&surface.buffer());
                    return scope.post_message_with_transfer(&message, &buffers);
                }
                JobEvent::Answered(answer) => (ANSWERED, answer.to_string()),
                JobEvent::Failed(error) => (FAILED, error),
                JobEvent::Done(_) | JobEvent::Progress(_) => return Ok(()),
            };
            return scope.post_message(&Array::of3(&kind.into(), &run, &text.into()));
        }
        SharedJob::open(&job, &reporter).map(|job| {
            let count = job.group_count() as u32;
            *opened = Some(job);
            scope.post_message(&Array::of3(&OPENED.into(), &run, &count.into()))
        })
    } else if kind == PLAN {
        let (Some(job), Some(group)) = (opened, content.as_f64()) else {
            return Err("there is no job".into());
        };
        job.plan_group(group as usize).map(|plans| {
            let plans = Uint8Array::from(&plans[..]);
            let message = Array::of4(&PLANNED_GROUP.into(), &run, &content, &plans);
            scope.post_message_with_transfer(&message, &Array::of1(&plans.buffer()))
        })
    } else {
        let Some(job) = opened.take() else {
            return Err("there is no job".into());
        };
        let groups = Array::from(&content);
        let groups = groups.iter().map(|group| Uint8Array::from(group).to_vec());
        let sliced = job.finish(groups, &reporter);
        sliced.map(|sliced| send_result(scope, &run, &sliced))
    };
    result.unwrap_or_else(|error| {
        let text = error.to_string();
        scope.post_message(&Array::of3(&FAILED.into(), &run, &text.into()))
    })
}

fn send_result(
    scope: &DedicatedWorkerGlobalScope,
    run: &JsValue,
    sliced: &Sliced,
) -> Result<(), JsValue> {
    let summary = serde_json::to_string(&sliced.summary).map_err(|error| error.to_string())?;
    let occurrences = serde_json::to_string(&sliced.occurrences);
    let occurrences = occurrences.map_err(|error| error.to_string())?;
    let gcode = Uint8Array::from(&sliced.gcode[..]);
    let pieces = Float32Array::from(&sliced.preview.pieces[..]);
    let layers = Uint32Array::from(&sliced.preview.layers[..]);
    let buffers = Array::of3(&gcode.buffer(), &pieces.buffer(), &layers.buffer());
    let message = Array::of3(&DONE.into(), run, &summary.into());
    message.push(&gcode);
    message.push(&pieces);
    message.push(&layers);
    let preview = &sliced.preview;
    // In the order in which `read_result` reads them.
    for list in [
        write_records(&preview.movements, |one| {
            let [before, last] = one.lines.map(f64::from);
            [
                f64::from(one.pieces),
                one.start,
                one.end,
                one.distance,
                before,
                last,
            ]
        }),
        write_records(
            &preview.changes,
            |Change {
                 movements,
                 time,
                 tools,
             }| {
                let flag = |is_on: bool| f64::from(u8::from(is_on));
                let count = f64::from(*movements);
                [
                    count,
                    *time,
                    tools.fan,
                    tools.nozzle_c,
                    tools.bed_c,
                    flag(tools.is_retracted),
                    flag(tools.has_beam),
                    tools.spindle_rpm,
                    f64::from(tools.tool),
                    flag(tools.has_coolant),
                    tools.angles[0].unwrap_or(f64::NAN),
                    tools.angles[1].unwrap_or(f64::NAN),
                    tools.angles[2].unwrap_or(f64::NAN),
                ]
            },
        ),
        write_records(&preview.clock.instants, |at| {
            [at.time, at.distance, at.speed]
        }),
    ] {
        buffers.push(&list.buffer());
        message.push(&list);
    }
    message.push(&occurrences.into());
    let milled = preview.milled.as_ref().map(Milled::to_lists);
    let turned = preview.turned.as_ref().map(Turned::to_lists);
    let is_turned = turned.is_some();
    if let Some((numbers, lines)) = milled.or(turned) {
        let numbers = Float64Array::from(&numbers[..]);
        let lines = Float32Array::from(&lines[..]);
        buffers.push(&numbers.buffer());
        buffers.push(&lines.buffer());
        message.push(&numbers);
        message.push(&lines);
        message.push(&is_turned.into());
    }
    // They have the same place whether the lists before them are there or not.
    let floors = Float64Array::from(&preview.floors[..]);
    buffers.push(&floors.buffer());
    message.set(FLOORS, floors.into());
    scope.post_message_with_transfer(&message, &buffers)
}

/// Sends the progress, but only when it is visible.
struct Reporter<'a> {
    scope: &'a DedicatedWorkerGlobalScope,
    run: &'a JsValue,
    percent: Cell<f64>,
}

impl Monitor for Reporter<'_> {
    fn progress(&self, share: f64) {
        let percent = (share * 100.0).floor();
        if percent > self.percent.replace(percent) {
            let message = Array::of3(&PROGRESS.into(), self.run, &share.into());
            // A lost message only means a bar that does not move.
            let _ = self.scope.post_message(&message);
        }
    }
}

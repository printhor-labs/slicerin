//! Drives the interface without a window. The same tests run natively and in
//! wasm.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use anthropic::types::beta::messages::{BetaMessage, BetaToolUseBlockParam};
use eframe::egui::{DroppedFileHandle, Key, Modifiers, vec2};
use egui_kittest::{
    Harness,
    kittest::{NodeT as _, Queryable as _},
};
use slicerin_app::accessible::{Act, Element, Entry, Mirror};
use slicerin_app::{
    Access, Answer, Call, Frame, Heard, Host, Job, JobEvent, JobRunner, Message, OpenedFile,
    Outbox, Printer, RequestId, Server, SlicerinApp, Task, Tool, Viewer, investigate, slice, work,
};
use slicerin_engine::{InfillPattern, JobFile, Settings};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

const STEP: &[u8] = include_bytes!("../../../fixtures/step.stl");
const STEP_TRIANGLES: usize = 20;
const PLATE: &[u8] = include_bytes!("../../../fixtures/plate.stl");
const TRIO: &[u8] = include_bytes!("../../../fixtures/trio.3mf");

/// What the interface asked for.
#[derive(Default)]
struct Asked {
    choices: usize,
    /// Whether the device has a camera and a touch screen.
    has_camera: bool,
    shots: usize,
    /// Whether the page can show a camera, whether it is on, and what it shows.
    can_film: bool,
    is_filming: bool,
    frame: Option<Frame>,
    /// Photos taken with it.
    filmed: usize,
    /// The jobs for photos.
    looks: Vec<Job>,
    galleries: usize,
    is_awake: bool,
    settings: usize,
    language: Option<String>,
    reloads: usize,
    is_guarded: bool,
    saved: Vec<(String, Vec<u8>)>,
    jobs: Vec<Job>,
    cancelled: usize,
    announced: Vec<String>,
    offered: Vec<Tool>,
    answers: Vec<(RequestId, Answer)>,
    calls: Vec<Call>,
    stopped: usize,
    can_print: bool,
    /// The printers with the speeds of their ports, and how often they had to send something.
    printers: Vec<(Printer, u32)>,
    wakes: usize,
}

/// A host that only takes notes.
struct Notes(Rc<RefCell<Asked>>);

impl JobRunner for Notes {
    fn start(&mut self, job: Job) {
        self.0.borrow_mut().jobs.push(job);
    }
    fn cancel(&mut self) {
        self.0.borrow_mut().cancelled += 1;
    }
}

impl Host for Notes {
    fn choose_files(&mut self) {
        self.0.borrow_mut().choices += 1;
    }
    fn choose_settings(&mut self) {
        self.0.borrow_mut().settings += 1;
    }
    fn has_camera(&self) -> bool {
        self.0.borrow().has_camera
    }
    fn take_photo(&mut self) {
        self.0.borrow_mut().shots += 1;
    }
    fn choose_photos(&mut self) {
        self.0.borrow_mut().galleries += 1;
    }
    fn can_film(&self) -> bool {
        self.0.borrow().can_film
    }
    fn film(&mut self, is_on: bool) {
        self.0.borrow_mut().is_filming = is_on;
    }
    fn frame(&mut self, _: u32) -> Option<Frame> {
        self.0.borrow().frame.clone()
    }
    fn shoot(&mut self) {
        self.0.borrow_mut().filmed += 1;
    }
    fn look(&mut self, job: Job) {
        self.0.borrow_mut().looks.push(job);
    }
    fn keep_awake(&mut self, is_busy: bool) {
        self.0.borrow_mut().is_awake = is_busy;
    }
    fn read_dropped(&mut self, _: Vec<DroppedFileHandle>) {}
    fn save_file(&mut self, name: &str, content: &[u8]) {
        let file = (name.to_owned(), content.to_vec());
        self.0.borrow_mut().saved.push(file);
    }
    fn can_print(&self) -> bool {
        self.0.borrow().can_print
    }
    fn connect_printer(&mut self, printer: Printer, baud_rate: u32) {
        self.0.borrow_mut().printers.push((printer, baud_rate));
    }
    fn wake_printer(&mut self) {
        self.0.borrow_mut().wakes += 1;
    }
    fn announce(&mut self, status: &str) {
        self.0.borrow_mut().announced.push(status.to_owned());
    }
    fn language(&self) -> Option<String> {
        self.0.borrow().language.clone()
    }
    fn guard(&mut self, has_work: bool) {
        self.0.borrow_mut().is_guarded = has_work;
    }
    fn has_accessible_version(&self) -> bool {
        true
    }
    fn reload(&mut self) {
        self.0.borrow_mut().reloads += 1;
    }
    fn has_assistant(&self) -> bool {
        true
    }
    fn offer(&mut self, tools: &[Tool]) {
        self.0.borrow_mut().offered = tools.to_vec();
    }
    fn answer(&mut self, id: RequestId, answer: Answer) {
        self.0.borrow_mut().answers.push((id, answer));
    }
    fn call_claude(&mut self, call: Call) {
        self.0.borrow_mut().calls.push(call);
    }
    fn stop_claude(&mut self) {
        self.0.borrow_mut().stopped += 1;
    }
}

/// The interface with someone who uses it.
struct User {
    harness: Harness<'static, Option<SlicerinApp>>,
    outbox: Rc<RefCell<Option<Outbox>>>,
    asked: Rc<RefCell<Asked>>,
}

impl User {
    fn new() -> Self {
        Self::with_language("en-US")
    }

    fn with_language(tag: &str) -> Self {
        let outbox = Rc::<RefCell<Option<Outbox>>>::default();
        let asked = Rc::<RefCell<Asked>>::default();
        asked.borrow_mut().language = Some(tag.to_owned());
        let (slot, notes) = (Rc::clone(&outbox), Rc::clone(&asked));
        let show = move |ui: &mut eframe::egui::Ui, app: &mut Option<SlicerinApp>| {
            let app = app.get_or_insert_with(|| {
                let (outbox, inbox) = Outbox::new(ui.ctx().clone());
                *slot.borrow_mut() = Some(outbox);
                let host = Box::new(Notes(Rc::clone(&notes)));
                SlicerinApp::new(ui.ctx(), None, Settings::default(), host, inbox)
            });
            app.show(ui);
        };
        let builder = Harness::builder()
            .with_size(vec2(1200.0, 1000.0))
            .with_step_dt(FRAME);
        let mut harness = builder.build_ui_state(show, None);
        harness.run();
        Self {
            harness,
            outbox,
            asked,
        }
    }

    fn hear(&mut self, message: Message) {
        self.outbox.borrow().as_ref().unwrap().send(message);
        self.harness.run();
    }

    fn open(&mut self, files: &[(&str, &[u8])]) {
        let files = files.iter().map(|(name, content)| OpenedFile {
            name: (*name).to_owned(),
            content: Arc::from(*content),
        });
        let files = files.collect();
        self.hear(Message::Opened(files));
    }

    fn click(&mut self, label: &str) {
        self.harness.get_by_label(label).click();
        self.harness.run();
    }

    fn sees(&self, text: &str) -> bool {
        self.harness
            .query_all_by_label_contains(text)
            .next()
            .is_some()
    }

    /// Writes a number into a field.
    fn write(&mut self, label: &str, text: &str) {
        // The label itself has the same name as the field that it describes.
        let field = |harness: &Harness<'_, Option<SlicerinApp>>| {
            let role = eframe::egui::accesskit::Role::SpinButton;
            harness.get_by_role_and_label(role, label).click();
        };
        field(&self.harness);
        self.harness.run();
        self.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
        self.harness
            .event(eframe::egui::Event::Text(text.to_owned()));
        self.harness.key_press(Key::Enter);
        self.harness.run();
    }

    /// The assistant uses a tool. Returns the answer, if there is one already.
    fn assistant_asks(&mut self, tool: &str, request: serde_json::Value) -> Option<Answer> {
        let id = 1 + self.asked.borrow().answers.len() as RequestId;
        let tool = tool.to_owned();
        self.hear(Message::Asked { id, tool, request });
        self.assistant_hears(id)
    }

    fn assistant_hears(&self, id: RequestId) -> Option<Answer> {
        let asked = self.asked.borrow();
        let found = asked.answers.iter().find(|(answered, _)| *answered == id);
        found.map(|(_, answer)| answer.clone())
    }

    /// Does the last job, as a runner would.
    fn finish_job(&mut self) {
        let job = self.asked.borrow().jobs.last().unwrap().clone();
        let sliced = slice(&job, &()).unwrap();
        let event = JobEvent::Done(Box::new(sliced));
        self.hear(Message::Job(job.run, event));
    }

    /// Writes text into a field and presses the key that ends it.
    fn enter(&mut self, role: eframe::egui::accesskit::Role, label: &str, text: &str) {
        self.harness.get_by_role_and_label(role, label).click();
        self.harness.run();
        self.harness
            .event(eframe::egui::Event::Text(text.to_owned()));
        self.harness.run();
        self.harness.key_press(Key::Enter);
        self.harness.run_steps(3);
    }

    /// The latest request to Claude.
    fn claude_is_asked(&self) -> (Call, serde_json::Value) {
        let call = self.asked.borrow().calls.last().unwrap().clone();
        let request = serde_json::to_value(&call.request).unwrap();
        (call, request)
    }

    /// Claude answers, with text or with a request for a tool.
    fn claude_says(&mut self, message: BetaMessage) {
        let id = self.claude_is_asked().0.id;
        for tool in message.tool_uses() {
            self.hear_claude(id, Heard::Preparing(tool.name.clone()));
        }
        self.hear_claude(id, Heard::Done(Box::new(message)));
    }

    /// The chat has something that turns while it waits, so the interface never comes to rest.
    fn hear_claude(&mut self, id: u32, heard: Heard) {
        let message = Message::Claude(id, heard);
        self.outbox.borrow().as_ref().unwrap().send(message);
        self.harness.run_steps(4);
    }

    fn saved(&self) -> (String, String) {
        let (name, content) = self.asked.borrow().saved.last().unwrap().clone();
        (name, String::from_utf8(content).unwrap())
    }
}

#[test]
fn shows_name_and_version() {
    let user = User::new();
    user.harness.get_by_label("Slicerin");
    let version = format!("Version {}", env!("CARGO_PKG_VERSION"));
    user.harness.get_by_label(&version);
}

#[test]
fn a_profile_brings_its_own_settings_and_result() {
    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    user.click("Machine");
    assert!(user.sees("Nozzle diameter"));
    user.click("Milling");
    assert!(user.sees("Max spindle") && !user.sees("Nozzle diameter"));
    user.click("Tools");
    assert!(user.sees("Cutter for the finish"));
    user.click("Path");
    user.click("Calculate the path");
    user.finish_job();
    assert!(user.sees("Removed material") && user.sees("Simulated result"));
    assert!(user.sees("Surface like the part"));
    // The material around the part is hidden at first.
    for (name, is_on) in [
        ("Simulated result", true),
        ("Outer surface", false),
        ("Difference from the part", false),
    ] {
        let toggled = user.harness.get_by_label(name).accesskit_node().toggled();
        let expected = eframe::egui::accesskit::Toggled::from(is_on);
        assert_eq!(toggled, Some(expected), "{name}");
    }
    assert!(!user.sees("Cut too deep"));
    user.click("Difference from the part");
    assert!(user.sees("Cut too deep") && !user.sees("Purpose"));
    user.click("Difference from the part");
    // Without a print, there is nothing for the printer and no filament.
    assert!(!user.sees("Print by USB") && !user.sees("Filament"));
    user.click("Download G-code");
    assert!(user.saved().1.contains("for GRBL"));

    user.click("Machine");
    user.click("Laser cutting");
    assert!(user.sees("Full power"));
    user.click("Sheet");
    assert!(user.sees("Kerf width"));
    user.click("Path");
    user.click("Calculate the path");
    user.finish_job();
    assert!(user.sees("Length of the cuts") && !user.sees("Simulated result"));

    // The settings of the printer are still there.
    user.click("Machine");
    user.click("3D printing");
    assert!(user.sees("Nozzle diameter"));
}

#[test]
fn a_model_becomes_gcode() {
    let mut user = User::new();
    user.click("Choose files…");
    assert_eq!(user.asked.borrow().choices, 1);
    user.open(&[("step.stl", STEP)]);
    assert!(user.sees("12.00 × 8.00 × 4.80 mm"));

    user.click("Slice");
    assert!(user.asked.borrow().jobs.is_empty()); // It only changed the page.
    user.harness
        .get_all_by_label("Slice")
        .last()
        .unwrap()
        .click();
    user.harness.run();
    let run = user.asked.borrow().jobs[0].run;
    user.hear(Message::Job(run, JobEvent::Progress(0.42)));
    assert!(user.sees("42 %"));
    user.finish_job();
    assert!(user.sees("of 24"));
    let announced = user.asked.borrow().announced.last().unwrap().clone();
    assert_eq!(announced, "The G-code is ready.");

    user.click("Download G-code");
    let (name, gcode) = user.saved();
    assert_eq!(name, "step.gcode");
    assert!(gcode.contains("\nG28"));

    // The job file repeats it.
    user.click("Save job");
    let (name, text) = user.saved();
    assert_eq!(name, "step.json");
    let file: JobFile = serde_json::from_str(&text).unwrap();
    let job = Job {
        run: 0,
        file,
        models: vec![Arc::from(STEP)],
        surfaces: Vec::new(),
        task: Task::Slice,
    };
    assert_eq!(slice(&job, &()).unwrap().gcode, gcode.into_bytes());
}

#[test]
fn a_warning_is_explained_and_marked_in_the_scene() {
    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    user.click("Slice");
    user.harness
        .get_all_by_label("Slice")
        .last()
        .unwrap()
        .click();
    user.harness.run();
    user.finish_job();
    // The part is so small that its layers cannot cool.
    assert!(user.sees("The layer has less time to cool than requested"));
    assert!(user.sees("The plastic is still soft when the next layer starts"));
    assert!(user.sees("Print several parts at the same time"));
    assert!(!user.sees("Position"));
    let sliced = slice(user.asked.borrow().jobs.last().unwrap(), &()).unwrap();
    let place = &sliced.summary.plan.diagnostics[0].places[0];
    let name = format!("Layers {} to {}", place.first_layer, place.last_layer);
    user.click(&name);
    let [x, y, z] = place.position_mm;
    assert!(user.sees(&format!("X {x:.1}  Y {y:.1}  Z {z:.1} mm")));
    // Now the mark is in the middle of the scene, and tells what it is about.
    let hint = format!("than requested\n{name}\nAt 10.0 mm/s, the lowest speed");
    assert!(!user.sees(&hint));
    let at = middle(&user);
    user.harness.hover_at(at);
    user.harness.run_steps(60);
    assert!(user.sees(&hint));
}

#[test]
fn a_result_is_discarded_and_made_again() {
    let mut user = follow();
    for run in 2..4 {
        user.click("Discard result");
        assert!(!user.sees("Download G-code") && !user.sees("Average speed"));
        user.harness
            .get_all_by_label("Slice")
            .last()
            .unwrap()
            .click();
        user.harness.run();
        assert_eq!(user.asked.borrow().jobs.len(), run);
        user.finish_job();
        assert!(user.sees("Download G-code"));
    }
}

#[test]
fn the_real_model_leaves_the_choice_of_the_layers_to_the_user() {
    let mut user = follow();
    user.click("Whole layers");
    user.write("Layer", "7");
    let scene = |user: &User| {
        let scene = user.harness.get_by_label("Scene of the machine");
        scene.accesskit_node().description().unwrap()
    };
    let (all, one) = ("layers 1 to 7 of 24", "layers 7 to 7 of 24");
    for mode in ["Whole layers", "Path"] {
        user.click(mode);
        for _ in 0..2 {
            assert_eq!(scene(&user), all);
            user.click("Only this one");
            assert_eq!(scene(&user), one);
            user.click("Only this one");
            // The same with the model, and then without it again.
            user.click("Real model below");
        }
    }
}

#[test]
fn warnings_can_be_hidden() {
    let mut user = follow();
    user.click("Whole layers");
    let name = "The layer has less time to cool than requested";
    assert!(user.sees(name));
    user.click("Show the warnings");
    assert!(!user.sees(name));
    user.click("Show the warnings");
    assert!(user.sees(name));
}

#[test]
fn the_buttons_go_from_warning_to_warning() {
    for unit in ["By time", "By segment"] {
        let mut user = follow();
        user.click(unit);
        let sliced = slice(user.asked.borrow().jobs.last().unwrap(), &()).unwrap();
        let preview = &sliced.preview;
        // The list has them as one place, but each layer is a stop.
        let stops = sliced.occurrences.iter().map(|one| {
            let movement = preview.movement_near(&one.diagnostic);
            (one.diagnostic.layer + 1, movement + 1)
        });
        let stops: Vec<_> = stops.collect();
        let (first, last) = (stops[0], stops[stops.len() - 1]);
        let total = stops.len();
        assert!(total > 3 && last.0 - first.0 + 1 == total);
        let count = preview.movements.len();
        let segment = |number: usize| format!("{number} of {count}");
        let warning = |number: usize| format!("Warning {number} of {total}");
        let nowhere = format!("Warnings: {total}");
        assert!(user.sees(&nowhere));
        for (index, (layer, stop)) in stops.iter().enumerate() {
            user.click("Next warning");
            assert!(user.sees(&warning(index + 1)), "{layer}");
            assert!(user.sees(&segment(*stop)), "{layer}");
            assert!(user.sees(&format!("These numbers are those of layer {layer}.")));
            assert!(!user.sees("Travel, without printing"));
        }
        // Only after the last one it goes to the end.
        user.click("Next warning");
        assert!(user.sees(&segment(count)) && user.sees(&nowhere));
        for number in (1..=total).rev() {
            user.click("Previous warning");
            assert!(user.sees(&warning(number)), "{number}");
        }
        user.click("Previous warning");
        assert!(user.sees(&segment(1)) && user.sees(&nowhere));

        // From somewhere else, it is the next one from there.
        let third = stops[2].0.to_string();
        user.write("Layer", &third);
        user.click("Next warning");
        assert!(user.sees(&warning(3)));
        user.write("Layer", "1");
        user.write("Layer", &third);
        user.click("Previous warning");
        assert!(user.sees(&warning(2)));

        // A warning of the list leads to its segment, also from the whole layers.
        user.click("Whole layers");
        user.click(&format!("Layers {} to {}", first.0, last.0));
        assert!(user.sees("Average speed") && user.sees(&segment(first.1)));
        assert!(user.sees("The settings ask for at least 8.0 s"));
    }
}

/// Seconds between two frames, as on a usual screen.
const FRAME: f32 = 1.0 / 60.0;

/// Slices a model and follows the path of the nozzle.
fn follow() -> User {
    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    user.harness
        .key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    user.harness.run();
    user.finish_job();
    user.click("Path");
    user
}

#[test]
fn the_path_advances_segment_by_segment() {
    let mut user = follow();
    user.click("By segment");
    // The nozzle comes from above with the filament pulled back, or at least without printing.
    assert!(user.sees("Travel, without printing"));
    assert!(user.sees("Average speed") && user.sees("Layer fan"));
    let number = |count: usize| format!("{count} of ");
    assert!(user.sees(&number(1)));
    user.click("Next");
    user.harness.key_press(Key::ArrowRight);
    user.harness.run();
    assert!(user.sees(&number(3)));
    user.click("Back");
    assert!(user.sees(&number(2)));
    // The skirt comes first.
    for _ in 0..3 {
        user.click("Next");
    }
    assert!(user.sees("Skirt"));

    // In the first layer the fan is off, and it starts with the second one.
    assert!(!user.sees("100 %"));
    user.write("Layer", "2");
    assert!(user.sees("100 %"));
    user.click("Whole layers");
    assert!(!user.sees("Average speed"));
}

#[test]
fn the_path_plays_in_time() {
    let mut user = follow();
    assert!(user.sees("0:00.0 of "));
    user.harness.key_press(Key::Space);
    for _ in 0..30 {
        user.harness.step();
    }
    assert!(user.sees("Pause") && !user.sees("0:00.0 of "));
    user.harness.key_press(Key::Space);
    user.harness.run();
    assert!(user.sees("Play"));
    user.write("Time", "1.5");
    assert!(user.sees("0:01.5 of "));
    user.click("Next");
    assert!(user.sees("0:01.6 of "));
}

#[test]
fn a_cancelled_job_says_nothing_more() {
    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    let slice = |user: &mut User| {
        user.harness
            .key_press_modifiers(Modifiers::COMMAND, Key::Enter);
        user.harness.run();
    };
    slice(&mut user);
    user.click("Cancel");
    assert_eq!(user.asked.borrow().cancelled, 1);
    user.finish_job();
    assert!(!user.sees("Download G-code"));
    slice(&mut user);
    user.harness.key_press(Key::Escape);
    user.harness.run();
    assert_eq!(user.asked.borrow().cancelled, 2);
    // An error of the next one is visible.
    slice(&mut user);
    let run = user.asked.borrow().jobs.last().unwrap().run;
    let failed = JobEvent::Failed("out of filament".to_owned());
    user.hear(Message::Job(run, failed));
    assert!(user.sees("out of filament"));
}

#[test]
fn a_change_makes_the_result_old() {
    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    user.click("Slice");
    user.harness
        .get_all_by_label("Slice")
        .last()
        .unwrap()
        .click();
    user.harness.run();
    user.finish_job();
    user.click("Process");
    user.write("Walls", "4");
    user.click("Slice");
    assert!(user.sees("Something changed after this result"));
    assert!(!user.sees("Download G-code"));
    user.click("Undo");
    assert!(user.sees("Download G-code"));
}

#[test]
fn wrong_settings_are_explained_and_not_used() {
    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    user.click("Process");
    user.write("Infill density", "250");
    assert!(user.sees("It must be from 0 to 100 %"));
    user.click("Slice");
    assert!(user.sees("Some settings cannot be used."));
    user.click("Process");
    user.write("Infill density", "35");
    assert!(!user.sees("It must be from"));
    user.click("Settings");
    user.click("Export");
    let (name, text) = user.saved();
    assert_eq!(name, "settings.json");
    let settings: Settings = serde_json::from_str(&text).unwrap();
    assert_eq!(settings.process.infill_density, 0.35);

    // They can be read again.
    let mut other = User::new();
    other.open(&[(&name, text.as_bytes())]);
    other.click("Settings");
    other.click("Export");
    assert_eq!(other.saved().1, text);
}

#[test]
fn settings_are_kept_under_a_name() {
    let mut user = User::new();
    user.click("Open settings…");
    assert_eq!(user.asked.borrow().settings, 1);
    let three = br#"{ "process": { "walls": 3 } }"#;
    user.open(&[("Strong.json", three)]);
    user.click("Settings");
    assert!(user.sees("The settings in use have no name yet."));
    // The name of the file is proposed.
    user.click("Save");
    assert!(user.sees("In use: “Strong”"));

    user.click("Use the default settings");
    assert!(user.sees("The settings in use have no name yet."));
    user.click("Use Strong");
    user.click("Export");
    let (name, text) = user.saved();
    assert_eq!(name, "Strong.json");
    let settings: Settings = serde_json::from_str(&text).unwrap();
    assert_eq!(settings.process.walls, 3);

    // Nothing is deleted with only one click.
    user.click("Delete Strong");
    assert!(user.harness.query_by_label("Use Strong").is_some());
    user.click("Delete Strong");
    assert!(user.harness.query_by_label("Use Strong").is_none());
    user.click("Close");
    assert!(!user.sees("Your settings"));
}

#[test]
fn the_interface_speaks_spanish() {
    let mut user = User::with_language("es-ES");
    assert_eq!(
        user.asked.borrow().announced.last().unwrap(),
        "Abre o suelta un modelo o un escaneo para empezar."
    );
    user.click("Instrucciones: Copia un objeto con fotos");
    assert!(user.sees("Guarda la hoja e imprímela"));
    user.open(&[("step.stl", STEP)]);
    assert!(user.sees("1 pieza en la cama"));
    for page in ["Máquina", "Filamento", "Proceso", "Laminar", "Modelo"] {
        user.click(page);
    }
    user.click("Proceso");
    assert!(user.sees("Patrón de relleno"));
    user.open(&[("bad.stl", b"no")]);
    assert!(user.sees("bad.stl: no se puede leer el archivo STL"));
}

/// The texts and controls that cover each other. The window must be so high that nothing scrolls.
fn overlaps(user: &User) -> Vec<String> {
    use eframe::egui::accesskit::Role;
    let mut found = Vec::new();
    let mut pending = vec![user.harness.root()];
    while let Some(node) = pending.pop() {
        let own = node.accesskit_node();
        let is_seen = matches!(
            own.role(),
            Role::Label
                | Role::Heading
                | Role::Button
                | Role::ComboBox
                | Role::SpinButton
                | Role::CheckBox
                | Role::TextInput
        );
        if is_seen && node.rect().is_positive() {
            // Two that only touch are fine.
            let name = own.label().or(own.value()).unwrap_or_default();
            found.push((node.rect().shrink(1.0), format!("{:?} {name}", own.role())));
        } else {
            pending.extend(node.children());
        }
    }
    let mut overlaps = Vec::new();
    for (index, (rect, name)) in found.iter().enumerate() {
        for (other, other_name) in &found[index + 1..] {
            if rect.intersects(*other) {
                overlaps.push(format!("{name} {rect} / {other_name} {other}"));
            }
        }
    }
    overlaps
}

#[test]
fn no_text_covers_another() {
    let mut all = Vec::new();
    for (tag, width) in [("es", 1200.0), ("en", 1200.0), ("es", 360.0), ("en", 360.0)] {
        let mut user = User::with_language(tag);
        user.asked.borrow_mut().has_camera = width < 400.0;
        user.harness.set_size(vec2(width, 9000.0));
        user.harness.run();
        user.open(&[("step.stl", STEP)]);
        let texts = |texts: [&'static str; 2]| texts[usize::from(tag == "en")];
        for (profile, pages) in [
            (
                ["Impresión 3D", "3D printing"],
                [["Filamento", "Filament"], ["Proceso", "Process"]],
            ),
            (
                ["Corte láser", "Laser cutting"],
                [["Plancha", "Sheet"], ["Proceso", "Process"]],
            ),
            (
                ["Fresado", "Milling"],
                [["Herramientas", "Tools"], ["Proceso", "Process"]],
            ),
        ] {
            let role = eframe::egui::accesskit::Role::Button;
            let go = |user: &mut User, name: &str| {
                let tab = user.harness.get_all_by_role_and_label(role, name).next();
                tab.unwrap().click();
                user.harness.run();
            };
            let mut look = |user: &User, page: &str| {
                let found = overlaps(user).into_iter();
                all.extend(found.map(|one| format!("{tag} {width} {} {page}: {one}", profile[1])));
            };
            look(&user, "Model");
            go(&mut user, texts(["Máquina", "Machine"]));
            go(&mut user, texts(profile));
            look(&user, "Machine");
            for page in pages {
                go(&mut user, texts(page));
                look(&user, page[1]);
            }
            let is_print = profile[1] == "3D printing";
            let [tab, start] = if is_print {
                [["Laminar", "Slice"]; 2]
            } else {
                [
                    ["Recorrido", "Path"],
                    ["Calcular el recorrido", "Calculate the path"],
                ]
            };
            go(&mut user, texts(tab));
            look(&user, "Result before");
            let button = user.harness.get_all_by_role_and_label(role, texts(start));
            button.last().unwrap().click();
            user.harness.run();
            user.finish_job();
            look(&user, "Result");
        }
    }
    assert!(all.is_empty(), "{}", all.join("\n"));
}

#[test]
fn a_new_version_does_not_take_the_work_away() {
    let mut user = User::new();
    assert!(!user.asked.borrow().is_guarded);
    user.open(&[("step.stl", STEP)]);
    assert!(
        user.asked.borrow().is_guarded,
        "the browser asks before it closes the page"
    );
    user.hear(Message::Updated);
    assert!(user.sees("A new version of Slicerin is ready."));
    assert!(user.sees("save your work first"));
    user.click("Save job");
    assert!(user.saved().0.ends_with(".json"));
    user.click("Later");
    assert!(!user.sees("A new version"));
    user.hear(Message::Updated);
    user.click("Reload and lose changes");
    assert_eq!(user.asked.borrow().reloads, 1);
}

#[test]
fn a_choice_is_a_menu() {
    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    user.click("Process");
    let menu = eframe::egui::accesskit::Role::ComboBox;
    let pattern = user.harness.get_by_role_and_label(menu, "Infill pattern");
    pattern.scroll_to_me();
    user.harness.run();
    let pattern = user.harness.get_by_role_and_label(menu, "Infill pattern");
    pattern.click();
    user.harness.run();
    user.click("Gyroid");
    user.click("Settings");
    user.click("Export");
    let settings: Settings = serde_json::from_str(&user.saved().1).unwrap();
    assert_eq!(settings.process.infill_pattern, InfillPattern::Gyroid);
}

#[test]
fn a_part_is_moved_turned_and_scaled() {
    let mut user = User::new();
    user.open(&[("plate.stl", PLATE)]);
    assert!(user.sees("40.00 × 20.00 × 10.00 mm"));
    user.click("Turn X");
    assert!(user.sees("40.00 × 10.00 × 20.00 mm"));
    user.write("Scale", "50");
    assert!(user.sees("20.00 × 5.00 × 10.00 mm"));
    user.write("X", "105");
    assert!(user.sees("not entirely inside the machine"));
    for expected in ["20.00 × 5.00", "40.00 × 10.00", "40.00 × 20.00"] {
        user.click("Undo");
        assert!(user.sees(expected), "{expected}");
    }
    user.click("Undo");
    assert!(user.sees("Choose a model"));
    user.click("Redo");
    assert!(user.sees("40.00 × 20.00"));
}

#[test]
fn a_ring_turns_a_part() {
    let mut user = User::new();
    user.open(&[("plate.stl", PLATE)]);
    user.click("Top");
    // Seen from above, there is only the ring of Z, around the middle. Its radius on the screen is not
    // known here, so the pointer looks for it from the outside, because the part has the same cursor.
    let center = middle(&user);
    let cursor = |user: &User| user.harness.output().platform_output.cursor_icon;
    let radius = (60..480).rev().find(|radius| {
        user.harness.hover_at(center + vec2(*radius as f32, 0.0));
        user.harness.run();
        cursor(&user) == eframe::egui::CursorIcon::Grab
    });
    let radius = radius.expect("there is a ring") as f32 - 4.0;
    let at = |degrees: f32| {
        let (sin, cos) = degrees.to_radians().sin_cos();
        center + vec2(cos, -sin) * radius
    };
    user.harness.drag_at(at(0.0));
    user.harness.run();
    for degrees in [20.0, 50.0, 88.0] {
        user.harness.hover_at(at(degrees));
        user.harness.run();
    }
    // The document only changes at the end.
    assert!(user.sees("40.00 × 20.00 × 10.00 mm"));
    user.harness.drop_at(at(88.0));
    user.harness.run();
    assert!(user.sees("20.00 × 40.00 × 10.00 mm"));
    user.click("Turn Z back");
    assert!(user.sees("40.00 × 20.00 × 10.00 mm"));
    user.click("Undo");
    user.click("Original orientation");
    assert!(user.sees("40.00 × 20.00 × 10.00 mm"));
}

#[test]
fn an_error_of_milling_says_what_to_do_and_can_be_copied() {
    let mut user = User::new();
    user.open(&[("plate.stl", PLATE)]);
    user.click("Turn Y");
    user.click("Machine");
    user.click("Milling");
    user.click("Path");
    user.click("Calculate the path");
    let job = user.asked.borrow().jobs.last().unwrap().clone();
    let sliced = slice(&job, &()).unwrap();
    assert!(sliced.gcode.is_empty() && !sliced.preview.is_empty());
    user.hear(Message::Job(job.run, JobEvent::Done(Box::new(sliced))));
    // The path is there up to where it fails, but no G-code.
    assert!(user.sees("The path is not safe") && user.sees("Play"));
    assert!(!user.sees("Download G-code") && !user.sees("Removed material"));
    assert!(user.sees("it sticks 35.0 mm out of its holder"));
    assert!(user.sees("it needs at least 40.2 mm"));
    user.harness.get_by_label("Copy").click();
    user.harness.step();
    let commands = &user.harness.output().platform_output.commands;
    let is_copied = commands.iter().any(|command| {
        matches!(command, eframe::egui::OutputCommand::CopyText(text) if text.contains("40.2 mm"))
    });
    assert!(is_copied, "{commands:?}");
}

/// What a browser keeps for the next visit.
#[derive(Default)]
struct Kept(std::collections::BTreeMap<String, String>);

impl eframe::Storage for Kept {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.to_owned(), value);
    }
    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }
    fn flush(&mut self) {}
}

impl User {
    /// Leaves the page, and comes back.
    fn comes_back(&mut self, kept: &mut Kept) {
        let app = self.harness.state_mut().as_mut().unwrap();
        eframe::App::save(app, kept);
        let mut context = eframe::CreationContext::_new_kittest(self.harness.ctx.clone());
        context.storage = Some(kept);
        let (slot, notes) = (Rc::clone(&self.outbox), Rc::clone(&self.asked));
        let app = SlicerinApp::with_context(&context, |outbox| {
            *slot.borrow_mut() = Some(outbox);
            Box::new(Notes(notes))
        });
        *self.harness.state_mut() = Some(app);
        self.harness.run();
    }
}

#[test]
fn the_machine_and_the_access_to_the_chat_are_kept() {
    use eframe::egui::accesskit::Role;
    let (mut user, mut kept) = (User::new(), Kept::default());
    user.click("Machine");
    user.click("Milling");
    user.comes_back(&mut kept);
    user.click("Machine");
    assert!(user.sees("Max spindle"));

    chat_with_server(&mut user, "http://cellar:1111", "sk-server", "Hello");
    user.comes_back(&mut kept);
    user.click("Chat");
    assert!(user.sees("Message to cellar"));

    // After it, the user goes to Claude, and both stay known.
    user.click("Disconnect");
    user.enter(Role::PasswordInput, "API key", "sk-claude");
    user.comes_back(&mut kept);
    user.click("Chat");
    assert!(user.sees("Message to Claude"));
    let all = format!("{:?}", kept.0);
    assert!(
        all.contains("sk-claude") && all.contains("sk-server"),
        "{all}"
    );

    // Who disconnected is not connected again, but has everything in the fields.
    user.click("Disconnect");
    user.comes_back(&mut kept);
    user.click("Chat");
    assert!(user.sees("API key") && !user.sees("Message to"));
    user.click("Connect");
    assert!(user.sees("Message to Claude"));

    // Nothing is kept against the will of the user, also later.
    user.click("Disconnect");
    user.click("Remember it on this device");
    user.click("Remember the server on this device");
    user.comes_back(&mut kept);
    let all = format!("{:?}", kept.0);
    assert!(!all.contains("sk-"), "{all}");
    user.click("Chat");
    user.enter(Role::PasswordInput, "API key", "sk-claude");
    user.comes_back(&mut kept);
    let all = format!("{:?}", kept.0);
    assert!(!all.contains("sk-"), "{all}");
}

#[test]
fn several_parts_are_printed_together() {
    let mut user = User::new();
    user.open(&[("trio.3mf", TRIO)]);
    assert!(user.sees("3 parts on the bed") && user.sees("The 3 parts of trio.3mf"));
    // The page is about the selected one.
    assert!(user.sees("8.00 × 6.00 × 2.00 mm"));
    user.click("2. Disc");
    assert!(user.sees("8.00 × 8.00 × 3.00 mm"));
    user.write("Scale", "200");
    assert!(user.sees("16.00 × 16.00 × 6.00 mm"));
    user.click("Remove");
    assert!(user.sees("2 parts on the bed") && !user.sees("Disc"));
    user.click("Undo");
    user.open(&[("a.stl", STEP), ("b.stl", STEP)]);
    assert!(user.sees("5 parts on the bed") && user.sees("12.00 × 8.00 × 4.80 mm"));
    user.click("Arrange");

    user.harness
        .key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    user.harness.run();
    let job = user.asked.borrow().jobs[0].clone();
    // Each different file goes to the worker once.
    assert_eq!((job.file.objects.len(), job.models.len()), (5, 3));
    user.finish_job();
    assert!(user.sees("of 30"));
    user.click("Save job");
    let (name, text) = user.saved();
    assert_eq!(name, "trio.json");
    let mut other = User::new();
    let files: [(&str, &[u8]); 4] = [
        ("b.stl", STEP),
        ("trio.json", text.as_bytes()),
        ("a.stl", STEP),
        ("trio.3mf", TRIO),
    ];
    other.open(&files);
    assert!(other.sees("5 parts on the bed"));

    // One part outside is enough to stop.
    other.write("X", "500");
    other
        .harness
        .key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    other.harness.run();
    assert!(other.sees("Not all parts are entirely inside"));
}

#[test]
fn a_click_selects_a_part() {
    let mut user = User::new();
    user.open(&[("trio.3mf", TRIO)]);
    user.click("Top");
    assert!(user.sees("8.00 × 6.00 × 2.00 mm"));
    // The disc is almost in the middle, and seen from above the scene shows about 45 mm.
    let at = middle(&user);
    user.harness.hover_at(at);
    user.harness.run();
    user.harness.drag_at(at);
    user.harness.drop_at(at);
    user.harness.run();
    assert!(user.sees("8.00 × 8.00 × 3.00 mm"));
}

/// The middle of the picture of the scene.
fn middle(user: &User) -> eframe::egui::Pos2 {
    let scene = user.harness.get_by_label("Scene of the machine");
    scene.rect().center()
}

#[test]
fn a_part_is_dragged_over_the_bed() {
    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    user.click("Top");
    let start = middle(&user);
    user.harness.drag_at(start);
    user.harness.run();
    for step in 1..=5 {
        user.harness
            .hover_at(start + vec2(20.0, -10.0) * step as f32);
        user.harness.run();
    }
    user.harness.drop_at(start + vec2(100.0, -50.0));
    user.harness.run();
    user.click("Slice");
    user.click("Save job");
    let placement = |user: &User| {
        let job: JobFile = serde_json::from_str(&user.saved().1).unwrap();
        job.objects[0].placement
    };
    let [x, y] = placement(&user).offset_mm;
    assert!(x > 1.0 && y > 0.5, "{x} {y}");
    assert!((x - 2.0 * y).abs() < 0.2, "{x} {y}");
    // The whole movement is one change.
    user.click("Undo");
    user.click("Save job");
    assert!(placement(&user).is_default());
}

#[test]
fn a_part_seen_from_the_side_only_moves_sideways() {
    let mut user = User::new();
    user.open(&[("plate.stl", PLATE)]);
    user.click("Front");
    let start = middle(&user);
    user.harness.drag_at(start);
    user.harness.run();
    user.harness.hover_at(start + vec2(50.0, -30.0));
    user.harness.run();
    user.harness.drop_at(start + vec2(50.0, -30.0));
    user.harness.run();
    user.click("Slice");
    user.click("Save job");
    let job: JobFile = serde_json::from_str(&user.saved().1).unwrap();
    let [x, y] = job.objects[0].placement.offset_mm;
    assert!((1.0..20.0).contains(&x) && y == 0.0, "{x} {y}");
}

#[test]
fn a_narrow_window_has_everything() {
    let mut user = User::new();
    user.harness.set_size(vec2(390.0, 800.0));
    user.open(&[("step.stl", STEP)]);
    let scene = user.harness.get_by_label("Scene of the machine").rect();
    let size = user.harness.get_by_label_contains("12.00 × 8.00").rect();
    assert!(scene.width() > 360.0 && scene.height() > 100.0, "{scene}");
    assert!(size.left() > 0.0 && size.right() < 390.0 && size.top() > scene.bottom());
}

/// Someone with a phone.
fn phone(width: f32, height: f32) -> User {
    let mut user = User::new();
    user.asked.borrow_mut().has_camera = true;
    user.harness.set_size(vec2(width, height));
    user.harness.run();
    user
}

/// A control that is completely on the screen and large enough for a finger.
fn assert_reachable(user: &User, label: &str) {
    let screen = user.harness.ctx.content_rect();
    let found = user.harness.get_by_label(label).rect();
    assert!(screen.contains_rect(found), "{label}: {found}");
    assert!(
        found.height() >= 43.9 && found.width() >= 43.9,
        "{label}: {found}"
    );
}

#[test]
fn an_object_is_copied_with_the_camera_of_a_phone() {
    // The space that the browser of a small phone and of a usual one leaves.
    for (width, height) in [(360.0, 560.0), (390.0, 660.0)] {
        let mut user = phone(width, height);
        for label in [
            "Save the sheet with marks",
            "Take a photo",
            "Choose photos of the gallery",
        ] {
            assert_reachable(&user, label);
        }
        assert!(
            user.harness
                .query_by_label("Scene of the machine")
                .is_none()
        );
        user.click("Take a photo");
        user.click("Choose photos of the gallery");
        let counts = |user: &User| (user.asked.borrow().shots, user.asked.borrow().galleries);
        assert_eq!(counts(&user), (1, 1));

        // Phones may give the same name to all of them.
        let photo = |i: u8| [&[0xff, 0xd8, 0xff, 0xe0][..], &[i]].concat();
        for i in 0..19 {
            user.open(&[("image.jpg", &photo(i))]);
        }
        assert!(user.sees("19 photos. From 20 to 40"));
        assert_reachable(&user, "Take a photo");
        user.click("Discard it");
        assert!(user.sees("18 photos."));
        user.open(&[("image.jpg", &photo(50)), ("image.jpg", &photo(51))]);
        // They can be kept outside of the page too, each one under its own name.
        let save = "Save or share the photos";
        user.harness.get_by_label(save).scroll_to_me();
        user.harness.run();
        assert_reachable(&user, save);
        user.click(save);
        {
            let saved = &user.asked.borrow().saved;
            assert_eq!(saved.len(), 20);
            assert_eq!(saved[0], ("image.jpg".to_owned(), photo(0)));
            let names: std::collections::HashSet<_> = saved.iter().map(|(name, _)| name).collect();
            assert_eq!(names.len(), 20);
        }
        assert!(user.sees("20 photos."));
        // Now the next step is to use them.
        assert_reachable(&user, "Make the part");
        assert_reachable(&user, "Take a photo");
        assert!(!user.asked.borrow().is_awake);
        user.click("Make the part");
        assert_eq!(user.asked.borrow().jobs.len(), 1);
        assert!(user.asked.borrow().is_awake);
        assert!(user.sees("Cancel"));
        user.click("Cancel");
        assert!(!user.asked.borrow().is_awake);
    }
}

#[test]
fn a_phone_reaches_everything() {
    for (width, height) in [(360.0, 560.0), (390.0, 660.0), (780.0, 340.0)] {
        let mut user = phone(width, height);
        user.open(&[("step.stl", STEP)]);
        let scene = user.harness.get_by_label("Scene of the machine").rect();
        assert!(scene.width() > 300.0 && scene.height() > 120.0, "{scene}");
        for page in ["Machine", "Filament", "Process", "Model"] {
            // The title of a card may have the same name.
            let role = eframe::egui::accesskit::Role::Button;
            let tab = user.harness.get_by_role_and_label(role, page);
            assert!(
                user.harness.ctx.content_rect().contains_rect(tab.rect()),
                "{page}"
            );
            tab.click();
            user.harness.run();
        }
        // The menu has what the header of a large screen shows.
        user.click("Menu");
        for label in ["Undo", "Redo", "Open settings…", "Settings"] {
            assert_reachable(&user, label);
        }
        assert!(user.sees("Español"));
        user.click("Settings");
        assert!(user.sees("Your settings"));
        user.click("Close");
        // The chat takes the place of the page, and a step brings it back.
        user.click("Chat");
        assert!(user.sees("Chat with Claude"));
        user.harness
            .get_all_by_label("Slice")
            .next()
            .unwrap()
            .click();
        user.harness.run();
        assert!(!user.sees("Chat with Claude"));
        user.harness
            .get_all_by_label("Slice")
            .last()
            .unwrap()
            .click();
        user.harness.run();
        user.finish_job();
        let scene = user.harness.get_by_label("Scene of the machine").rect();
        assert!(scene.height() > 90.0, "{scene}");
        let screen = user.harness.ctx.content_rect();
        let slider = user
            .harness
            .get_by_role_and_label(eframe::egui::accesskit::Role::Slider, "Layer");
        assert!(screen.contains_rect(slider.rect()), "{}", slider.rect());
        assert_reachable(&user, "Download G-code");
    }
}

#[test]
fn a_part_lies_on_the_face_that_was_clicked() {
    let mut user = User::new();
    user.open(&[("plate.stl", PLATE)]);
    user.click("Front");
    user.click("Lay on a face");
    assert!(user.sees("Click the face"));
    let at = middle(&user);
    user.harness.hover_at(at);
    user.harness.run();
    user.harness.drag_at(at);
    user.harness.drop_at(at);
    user.harness.run();
    assert!(user.sees("40.00 × 10.00 × 20.00 mm"));
    assert!(!user.sees("Click the face"));
}

#[test]
fn the_keyboard_and_other_tools_leave_laying_on_a_face() {
    let mut user = User::new();
    user.open(&[("plate.stl", PLATE)]);
    for key in [Key::Enter, Key::Escape] {
        user.click("Lay on a face");
        assert!(user.sees("Click the face"));
        user.harness.key_press(key);
        user.harness.run();
        assert!(!user.sees("Click the face"), "{key:?}");
        assert!(user.sees("Orientation"), "{key:?}");
        assert!(user.asked.borrow().jobs.is_empty());
    }
    for tool in ["Hole", "Cut", "Whole part"] {
        user.click("Whole part");
        user.click("Lay on a face");
        user.click(tool);
        assert!(!user.sees("Click the face"), "{tool}");
    }
}

/// The tool that cuts is one of those over the scene, and works like them.
#[test]
fn the_cut_is_beside_the_other_tools() {
    let mut user = User::new();
    user.open(&[("plate.stl", PLATE)]);
    let place = |user: &User, name: &str| user.harness.get_by_label(name).rect();
    assert_eq!(
        place(&user, "Cut").center().y,
        place(&user, "Loop").center().y
    );
    assert!(place(&user, "Cut").left() > place(&user, "Loop").right());
    user.click("Hole");
    user.click("Cut");
    assert!(user.sees("Cut plate.stl") && !user.sees("List the holes"));
    user.click("Hole");
    assert!(!user.sees("Cut plate.stl") && user.sees("List the holes"));
    user.click("Cut");
    user.click("Whole part");
    assert!(!user.sees("Cut plate.stl") && user.sees("Orientation"));
}

#[test]
fn files_that_cannot_be_used_are_explained() {
    let mut user = User::new();
    user.open(&[("bad.stl", b"solid nothing")]);
    assert!(user.sees("bad.stl:"));
    user.open(&[("wrong.json", b"{\"machine\": 3}")]);
    assert!(user.sees("wrong.json:"));

    // A job needs its model.
    user.open(&[("step.stl", STEP)]);
    user.click("Turn Z");
    user.click("Slice");
    user.click("Save job");
    let (_, job) = user.saved();
    let mut other = User::new();
    other.open(&[("part.json", job.as_bytes())]);
    assert!(other.sees("together with its models: step.stl is missing"));
    other.open(&[("step.stl", PLATE), ("part.json", job.as_bytes())]);
    assert!(other.sees("not the same as when the job was saved"));
    other.open(&[("step.stl", STEP), ("part.json", job.as_bytes())]);
    assert!(other.sees("8.00 × 12.00 × 4.80 mm"));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_thread_does_the_jobs() {
    use std::time::Duration;

    let mut user = User::new();
    user.open(&[("plate.stl", PLATE)]);
    user.harness
        .key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    user.harness.run();
    let job = user.asked.borrow().jobs[0].clone();
    let (outbox, inbox) = Outbox::new(eframe::egui::Context::default());
    let mut runner = slicerin_app::ThreadRunner::new(outbox);
    // The first one is cancelled by the second one.
    runner.start(job.clone());
    runner.start(Job {
        run: job.run + 1,
        ..job.clone()
    });
    let mut progress = 0.0;
    loop {
        let message = inbox.recv_timeout(Duration::from_secs(60)).unwrap();
        match message {
            Message::Job(run, JobEvent::Progress(share)) if run == job.run + 1 => {
                assert!(share > progress);
                progress = share;
            }
            Message::Job(run, JobEvent::Done(sliced)) if run == job.run + 1 => {
                assert_eq!(*sliced, slice(&job, &()).unwrap());
                break;
            }
            Message::Job(run, JobEvent::Progress(_)) if run == job.run => {}
            other => panic!("{other:?}"),
        }
    }
    assert!(progress > 0.5);
}

#[test]
fn the_assistant_needs_the_permission_of_the_user() {
    use serde_json::json;

    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    let refused = user.assistant_asks("list_objects", json!({})).unwrap();
    assert!(refused.unwrap_err().contains("does not let"));
    assert!(user.asked.borrow().offered.is_empty());

    user.click("Assistant");
    assert!(!user.asked.borrow().offered.is_empty());
    let list = user.assistant_asks("list_objects", json!({})).unwrap();
    assert_eq!(list.unwrap()["objects"][0]["name"], "step.stl");
    let destructive = user.assistant_asks("create_document", json!({})).unwrap();
    assert!(destructive.unwrap_err().contains("no such tool"));
    let wrong = user.assistant_asks("remove_object", json!({ "object": 9 }));
    assert!(wrong.unwrap().unwrap_err().contains("the document has 1"));

    // The user hears about a change and undoes it.
    let turn = json!({ "object": 1, "axis": [1, 0, 0], "angle_rad": std::f64::consts::FRAC_PI_2 });
    user.assistant_asks("turn_object", turn).unwrap().unwrap();
    assert!(user.sees("12.00 × 4.80 × 8.00 mm"));
    assert!(user.sees("The assistant changed the document"));
    user.click("Undo");
    assert!(user.sees("12.00 × 8.00 × 4.80 mm"));

    user.click("Assistant");
    assert!(user.asked.borrow().offered.is_empty());
    let refused = user.assistant_asks("list_objects", json!({})).unwrap();
    assert!(refused.is_err());
}

#[test]
fn the_assistant_waits_for_long_work() {
    use serde_json::json;

    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    user.click("Assistant");
    let thick = json!({ "process": { "layer_height_mm": 0.3 } });
    let request =
        json!({ "alternatives": [{ "name": "now" }, { "name": "thick", "settings": thick }] });
    assert_eq!(
        user.assistant_asks("compare_alternatives", request.clone()),
        None
    );
    let job = user.asked.borrow().jobs.last().unwrap().clone();
    let Task::Ask(question) = &job.task else {
        panic!("not a question")
    };
    let answer = investigate(&job, question, &()).unwrap();
    user.hear(Message::Job(job.run, JobEvent::Answered(answer)));
    let compared = user.assistant_hears(1).unwrap().unwrap();
    let time = |index: usize| {
        let needs = &compared["alternatives"][index]["needs"];
        needs["duration_s"].as_f64().unwrap()
    };
    assert!(time(1) < time(0));

    assert_eq!(user.assistant_asks("slice_objects", json!({})), None);
    let busy = Message::Asked {
        id: 7,
        tool: "slice_objects".to_owned(),
        request: json!({}),
    };
    user.hear(busy);
    assert!(user.assistant_hears(7).unwrap().is_err());
    user.finish_job();
    let sliced = user.assistant_hears(2).unwrap().unwrap();
    assert_eq!(sliced["plan"]["layers"], 24);
    assert!(user.sees("of 24"));

    // The user, and the assistant itself, can stop it.
    let cancelled = user.asked.borrow().cancelled;
    assert_eq!(
        user.assistant_asks("compare_alternatives", request.clone()),
        None
    );
    user.harness.key_press(Key::Escape);
    user.harness.run();
    assert!(user.assistant_hears(4).unwrap().is_err());
    assert_eq!(user.assistant_asks("compare_alternatives", request), None);
    user.hear(Message::Withdrawn(5));
    assert_eq!(user.asked.borrow().cancelled, cancelled + 2);
}

#[test]
fn a_part_is_made_and_its_dimensions_change() {
    let mut user = User::new();
    user.click("Cylinder");
    assert!(user.sees("20.00 × 20.00 × 20.00 mm"));
    user.write("height", "7.5");
    assert!(user.sees("20.00 × 20.00 × 7.50 mm"));
    // An assistant goes on from there.
    let hole = serde_json::json!({ "name": "hole", "do": { "remove": {
        "shape": { "cylinder": { "radius_mm": 3, "height_mm": "height + 2" } },
        "at_mm": [0, 0, -1]
    } } });
    let request = serde_json::json!({ "object": 1, "steps": [{ "put": { "step": hole } }] });
    user.click("Assistant");
    let answer = user
        .assistant_asks("edit_object", request)
        .unwrap()
        .unwrap();
    assert!(answer["steps"][1]["volume_change_mm3"].as_f64().unwrap() < -200.0);
    user.write("height", "-3");
    assert!(user.sees("must be from"));
    assert!(user.sees("20.00 × 20.00 × 7.50 mm"));

    user.harness
        .key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    user.harness.run();
    user.finish_job();
    user.click("Download G-code");
    assert_eq!(user.saved().0, "Cylinder.gcode");
}

fn uses(tool: &str, request: serde_json::Value) -> BetaMessage {
    let call = BetaToolUseBlockParam::builder().id(tool).name(tool);
    BetaMessage::mock([call.input(request).build()])
}

/// Connects the chat and says something.
fn chat(user: &mut User, text: &str) {
    use eframe::egui::accesskit::Role;
    user.click("Chat");
    user.enter(Role::PasswordInput, "API key", " sk-test ");
    user.enter(Role::MultilineTextInput, "Message to Claude", text);
}

#[test]
fn claude_makes_a_part_in_the_chat_and_looks_at_it() {
    let mut user = User::new();
    chat(&mut user, "Make a plate");
    let (call, request) = user.claude_is_asked();
    assert_eq!(call.access, Access::Key("sk-test".to_owned()));
    let first = request["messages"][0].to_string();
    assert!(first.contains("Make a plate"), "{first}");
    assert!(!request.to_string().contains("sk-test"));

    let shape = serde_json::json!({ "box": { "size_mm": ["width", 20, 3] } });
    let step = serde_json::json!({ "name": "plate", "do": { "add": { "shape": shape } } });
    let recipe = serde_json::json!({ "parameters": { "width": 40 }, "steps": [step] });
    let made = serde_json::json!({ "name": "Plate", "recipe": recipe });
    user.claude_says(uses("create_object", made));
    assert!(user.sees("40.00 × 20.00 × 3.00 mm"));
    assert!(user.sees("create object: done"));

    user.claude_says(uses("draw_objects", serde_json::json!({ "size": 64 })));
    // The picture is drawn away from the page.
    user.work();
    let (_, request) = user.claude_is_asked();
    let picture = &request["messages"][4]["content"][0]["content"][0];
    assert_eq!(picture["source"]["media_type"], "image/png");

    // Nothing that throws work away is offered, even if Claude asks for it.
    user.claude_says(uses("create_document", serde_json::json!({})));
    let (_, request) = user.claude_is_asked();
    assert_eq!(request["messages"][6]["content"][0]["is_error"], true);
    let id = user.claude_is_asked().0.id;
    // The fonts do not have all symbols.
    user.hear_claude(id, Heard::Text("**Ready** → 40 mm \u{1f389}".to_owned()));
    user.claude_says(BetaMessage::mock("Ready"));
    assert!(user.sees("Ready -> 40 mm"));
    // The user goes on from there.
    user.write("width", "45");
    assert!(user.sees("45.00 × 20.00 × 3.00 mm"));
    user.click("Undo");
    user.click("Undo");
    assert!(!user.sees("40.00 × 20.00 × 3.00 mm"));

    user.click("Disconnect");
    assert!(user.sees("API key"));
}

/// Connects the chat with a server of the user and says something.
fn chat_with_server(user: &mut User, address: &str, key: &str, text: &str) {
    use eframe::egui::accesskit::Role;
    user.click("Chat");
    let field = |user: &mut User, role, label: &str, text: &str| {
        let harness = &mut user.harness;
        harness.get_by_role_and_label(role, label).scroll_to_me();
        harness.run();
        harness.get_by_role_and_label(role, label).click();
        harness.run();
        harness.event(eframe::egui::Event::Text(text.to_owned()));
        harness.run();
    };
    field(user, Role::TextInput, "Address of the server", address);
    field(user, Role::PasswordInput, "Key of the server", key);
    user.harness.key_press(Key::Enter);
    user.harness.run();
    let host = Server::new(address, "").map(|server| Access::Server(server).name().to_owned());
    let label = format!("Message to {}", host.unwrap());
    user.enter(Role::MultilineTextInput, &label, text);
}

#[test]
fn a_server_of_the_user_takes_the_place_of_claude() {
    let mut user = User::new();
    chat_with_server(
        &mut user,
        "http://cellar:1111/docs/",
        "sk-test",
        "Make a plate",
    );
    let (call, request) = user.claude_is_asked();
    let server = Server::new("http://cellar:1111", "sk-test").unwrap();
    assert_eq!(call.access, Access::Server(server));
    assert!(!request.to_string().contains("sk-test"));
    assert!(user.sees("cellar is working…"));

    let step = serde_json::json!({
        "name": "base", "shape": "box", "width": 40, "depth": 20, "height": 3,
    });
    let made = serde_json::json!({ "name": "Plate", "steps": [step] });
    user.claude_says(uses("create_object", made));
    assert!(user.sees("40.00 × 20.00 × 3.00 mm"));
    user.claude_says(BetaMessage::mock("Ready"));
    user.click("Disconnect");
    assert!(user.sees("Your own server"));
}

#[test]
fn a_server_can_only_undo_its_own_changes() {
    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    chat_with_server(&mut user, "http://cellar:1111", "", "Make it higher");
    user.claude_says(uses("undo_change", serde_json::json!({})));
    // The part of the user is still there, and the model hears why.
    let (_, request) = user.claude_is_asked();
    assert!(
        request
            .to_string()
            .contains("the user made the last change")
    );
    assert!(user.sees("12.00 × 8.00 × 4.80 mm"));
    let higher = serde_json::json!({ "object": 1, "face": "top", "distance": 2 });
    user.claude_says(uses("move_face", higher));
    user.work();
    assert!(user.sees("12.00 × 8.00 × 6.80 mm"));
    user.claude_says(uses("undo_change", serde_json::json!({})));
    assert!(user.sees("12.00 × 8.00 × 4.80 mm"));
}

#[cfg(not(target_arch = "wasm32"))]
use slicerin_app::Caller;

/// Talks to a real server. `AI_SERVER` is its address and `AI_KEY` its key:
/// `AI_SERVER=http://localhost:8080 AI_KEY=… cargo test -p slicerin-app --test ui real_server -- --ignored --nocapture`
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "needs a server with a model"]
#[allow(clippy::print_stdout)]
fn a_real_server_makes_and_changes_a_part() {
    let read = |name| std::env::var(name).unwrap_or_default();
    let mut user = User::new();
    let text = "Haz una placa de 40 x 20 x 3 mm con un agujero de 5 mm de diámetro en el centro";
    chat_with_server(&mut user, &read("AI_SERVER"), &read("AI_KEY"), text);
    let outbox = user.outbox.borrow().clone().unwrap();
    let mut caller = Caller::new(outbox);
    let mut made = 0;
    let mut converse = |user: &mut User| {
        let start = std::time::Instant::now();
        while user.sees("is working…") {
            let calls = user.asked.borrow().calls.len();
            if calls > made {
                made = calls;
                caller.call(user.claude_is_asked().0);
            }
            assert!(start.elapsed().as_secs() < 120, "it takes too long");
            std::thread::sleep(std::time::Duration::from_millis(20));
            user.harness.run_steps(2);
        }
        let last = user.claude_is_asked().1["messages"].to_string();
        println!("{:.1} s: {last}", start.elapsed().as_secs_f64());
    };
    converse(&mut user);
    assert!(user.sees("40.00 × 20.00 × 3.00 mm"));
    use eframe::egui::accesskit::Role;
    let host = Server::new(&read("AI_SERVER"), "").map(Access::Server);
    let label = format!("Message to {}", host.unwrap().name());
    user.enter(Role::MultilineTextInput, &label, "Hazla de 60 mm de ancho");
    converse(&mut user);
    assert!(user.sees("60.00 × 20.00 × 3.00 mm"));
}

/// Prints what a real server does with the text `AI_TEXT`, message by message, for `AI_SECONDS`.
/// `AI_MODEL` is the path of an STL file to open first, if there is one.
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "needs a server with a model"]
#[allow(clippy::print_stdout)]
fn a_real_server_is_watched() {
    let read = |name| std::env::var(name).unwrap_or_default();
    let mut user = User::new();
    if let Ok(model) = std::fs::read(read("AI_MODEL")) {
        user.open(&[("model.stl", &model)]);
    }
    chat_with_server(
        &mut user,
        &read("AI_SERVER"),
        &read("AI_KEY"),
        &read("AI_TEXT"),
    );
    let outbox = user.outbox.borrow().clone().unwrap();
    let mut caller = Caller::new(outbox);
    let (mut made, mut shown, mut done) = (0, 0, 0);
    let start = std::time::Instant::now();
    let limit = read("AI_SECONDS").parse().unwrap_or(60);
    while user.sees("is working…") && start.elapsed().as_secs() < limit {
        let calls = user.asked.borrow().calls.len();
        if calls > made {
            made = calls;
            let (call, request) = user.claude_is_asked();
            let messages = request["messages"].as_array().unwrap();
            for message in &messages[shown..] {
                println!("{:.1} s: {message}", start.elapsed().as_secs_f64());
            }
            shown = messages.len();
            caller.call(call);
        }
        let jobs = user.asked.borrow().jobs.len();
        if jobs > done {
            done = jobs;
            // The chat shows that it is busy, so the page never comes to rest.
            let job = user.asked.borrow().jobs.last().unwrap().clone();
            let event = work(&job, &());
            let outbox = user.outbox.borrow().clone().unwrap();
            outbox.send(Message::Job(job.run, event));
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
        user.harness.run_steps(2);
    }
    for text in [
        "times. Go on?",
        "too long",
        "not complete",
        "cannot be reached",
    ] {
        println!("{text}: {}", user.sees(text));
    }
    println!("{:.1} s, {made} calls", start.elapsed().as_secs_f64());
}

/// Everything else stays where it is while an assistant works, or the page would flicker with each tool.
#[test]
fn the_page_stays_still_while_claude_works() {
    for size in [vec2(1440.0, 760.0), vec2(1000.0, 700.0)] {
        let mut user = User::new();
        user.harness.set_size(size);
        user.harness.run();
        user.open(&[("step.stl", STEP)]);
        user.harness
            .key_press_modifiers(Modifiers::COMMAND, Key::Enter);
        user.harness.run();
        user.finish_job();
        let has_scene = size.x > 1200.0;
        let place = |user: &User, name: &str| user.harness.get_by_label(name).rect();
        chat(&mut user, "Look at it");
        for page in ["Slice", "Model"] {
            if has_scene {
                // The step in the header comes first.
                let mut steps = user.harness.get_all_by_label(page);
                steps.next().unwrap().click();
                drop(steps);
                user.harness.run_steps(4);
            }
            let field = "Message to Claude";
            let names: &[&str] = match (has_scene, page) {
                (false, _) => &[field],
                (true, "Slice") => &[field, "Scene of the machine", "Download G-code"],
                (true, _) => &[field, "Scene of the machine"],
            };
            let before: Vec<_> = names.iter().map(|name| place(&user, name)).collect();
            let check = |user: &User, when: &str| {
                for (name, before) in names.iter().zip(&before) {
                    assert_eq!(
                        place(user, name),
                        *before,
                        "{name} {when} on {page}, {size}"
                    );
                }
            };
            for tool in ["check_object", "draw_objects"] {
                let request = match tool {
                    "check_object" => serde_json::json!({ "object": 1 }),
                    _ => serde_json::json!({ "size": 64 }),
                };
                user.claude_says(uses(tool, request));
                assert!(user.sees("Cancel"), "the calculation can be stopped");
                check(&user, "during the calculation");
                let job = user.asked.borrow().jobs.last().unwrap().clone();
                let half = Message::Job(job.run, JobEvent::Progress(0.5));
                user.outbox.borrow().as_ref().unwrap().send(half);
                user.harness.run_steps(4);
                check(&user, "in the middle");
                user.work();
                assert!(!user.sees("Cancel"));
                check(&user, "after it");
            }
        }
    }
}

#[test]
fn claude_slices_and_sees_a_layer_and_the_user_can_stop_it() {
    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    chat(&mut user, "Slice it");
    user.claude_says(uses("slice_objects", serde_json::json!({})));
    let job = user.asked.borrow().jobs.last().unwrap().clone();
    let done = JobEvent::Done(Box::new(slice(&job, &()).unwrap()));
    let send = |user: &mut User, message| {
        user.outbox.borrow().as_ref().unwrap().send(message);
        user.harness.run_steps(4);
    };
    send(&mut user, Message::Job(job.run, done));
    let (_, request) = user.claude_is_asked();
    let result = request["messages"][2].to_string();
    assert!(result.contains("duration_s"), "{result}");

    user.claude_says(uses("draw_layer", serde_json::json!({ "layer": 2 })));
    let job = user.asked.borrow().jobs.last().unwrap().clone();
    let Task::Ask(question) = &job.task else {
        panic!("not a question")
    };
    let answer = investigate(&job, question, &()).unwrap();
    send(&mut user, Message::Job(job.run, JobEvent::Answered(answer)));
    let (_, request) = user.claude_is_asked();
    let picture = &request["messages"][4]["content"][0]["content"][0];
    assert_eq!(picture["type"], "image");

    user.claude_says(uses("draw_layer", serde_json::json!({ "layer": 3 })));
    let calls = user.asked.borrow().calls.len();
    user.click("Stop");
    assert!(user.sees("You stopped Claude."));
    let asked = user.asked.borrow();
    assert_eq!((asked.cancelled, asked.stopped), (1, 1));
    assert_eq!(asked.calls.len(), calls, "nothing goes on by itself");
}

#[test]
fn a_part_gets_another_name_and_is_saved_for_other_programs() {
    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    user.harness
        .key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    user.harness.run();
    user.finish_job();
    user.click("Model");
    let role = eframe::egui::accesskit::Role::TextInput;
    user.harness.get_by_role_and_label(role, "Name").click();
    user.harness.run();
    user.harness.key_press_modifiers(Modifiers::COMMAND, Key::A);
    let name = "Tope: puerta".to_owned();
    user.harness.event(eframe::egui::Event::Text(name));
    user.harness.key_press(Key::Enter);
    user.harness.run();
    let name = |user: &mut User| {
        user.click("Save job");
        let job: JobFile = serde_json::from_str(&user.saved().1).unwrap();
        job.objects[0].title.clone()
    };
    // The G-code does not depend on the name, so it is still current.
    user.click("Slice");
    assert!(user.sees("Download G-code"));
    assert_eq!(name(&mut user).as_deref(), Some("Tope: puerta"));
    user.click("Model");
    user.click("Save 3MF");
    // Some systems do not allow a colon.
    let (file, content) = user.asked.borrow().saved.last().unwrap().clone();
    assert_eq!(file, "Tope- puerta.3mf");
    let mut other = User::new();
    other.open(&[(&file, &content)]);
    assert!(other.sees("12.00 × 8.00 × 4.80 mm") && other.sees("Tope: puerta"));
    user.click("Save STL");
    let (file, content) = user.asked.borrow().saved.last().unwrap().clone();
    assert_eq!(file, "Tope- puerta.stl");
    assert_eq!(content.len(), 84 + 50 * STEP_TRIANGLES);
    user.click("Undo");
    user.click("Slice");
    assert_eq!(name(&mut user), None);

    // With several parts, all of them go into one file too.
    let mut user = User::new();
    user.open(&[("trio.3mf", TRIO)]);
    user.click("Save 3MF of all");
    let (file, content) = user.asked.borrow().saved.last().unwrap().clone();
    let mut other = User::new();
    other.open(&[(&file, &content)]);
    assert!(other.sees("3 parts on the bed"));
}

/// Points on a ball with a radius of 10 units.
#[allow(clippy::disallowed_methods)] // The last digits do not matter here.
fn ball(scale: f64) -> Vec<u8> {
    use std::fmt::Write as _;
    let mut text = String::new();
    for index in 0..1500 {
        let z = 1.0 - (2.0 * f64::from(index) + 1.0) / 1500.0;
        let (sin, cos) = (2.399_963_229_728_653 * f64::from(index)).sin_cos();
        let round = (1.0 - z * z).sqrt();
        let [x, y, z] = [round * cos, round * sin, z].map(|side| 10.0 * scale * side);
        writeln!(text, "{x} {y} {z}").unwrap();
    }
    text.into_bytes()
}

impl User {
    /// Does the last job, whatever it is.
    fn work(&mut self) {
        let job = self.asked.borrow().jobs.last().unwrap().clone();
        let message = Message::Job(job.run, work(&job, &()));
        self.outbox.borrow().as_ref().unwrap().send(message);
        // The chat may go on, see `hear_claude`.
        self.harness.run_steps(8);
    }
}

#[test]
fn a_scan_is_calculated_away_from_the_page() {
    let mut user = User::new();
    let ball = ball(1.0);
    user.open(&[("step.stl", STEP), ("ball.xyz", &ball)]);
    // The model is there, and the scan has to wait.
    assert!(user.sees("12.00 × 8.00 × 4.80 mm"));
    assert!(user.sees("Calculating the surface of the scan"));
    assert_eq!(user.asked.borrow().jobs.len(), 1);
    user.harness
        .key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    user.harness.run();
    assert_eq!(user.asked.borrow().jobs.len(), 1);
    assert!(user.sees("is being calculated"));
    user.work();
    assert!(user.sees("ball.xyz is on the bed") && user.sees("2 parts on the bed"));
    assert!(user.sees("1500 points"));

    // Slicing gets the surface and the part, so it does not calculate them again.
    user.harness
        .key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    user.harness.run();
    let job = user.asked.borrow().jobs.last().unwrap().clone();
    assert_eq!((job.models.len(), job.surfaces.len()), (2, 2));
    user.finish_job();
    assert!(user.sees("The G-code is ready"));

    // A cancelled one changes nothing.
    let mut half = ball.iter().take(ball.len() / 2);
    let end = half.rposition(|&byte| byte == b'\n').unwrap();
    let count = user.asked.borrow().jobs.len();
    user.open(&[("other.xyz", &ball[..end])]);
    assert_eq!(user.asked.borrow().jobs.len(), count + 1);
    user.harness.key_press(Key::Escape);
    user.harness.run();
    user.work();
    user.click("Model");
    assert!(user.sees("2 parts on the bed"));
}

#[test]
fn a_surface_becomes_smooth_away_from_the_page() {
    use serde_json::json;

    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    user.click("Assistant");
    let step = json!({ "name": "smooth", "do": { "smooth": { "size_mm": 1 } } });
    let request = json!({ "object": 1, "steps": [{ "put": { "step": step } }] });
    assert_eq!(user.assistant_asks("edit_object", request), None);
    assert!(user.sees("Making the part"));
    user.work();
    let made = user.assistant_hears(1).unwrap().unwrap();
    assert_eq!(made["steps"][1]["name"], "smooth");
    // Neither does the page wait for these.
    for (id, tool) in [(2, "suggest_orientations"), (3, "check_object")] {
        assert_eq!(user.assistant_asks(tool, json!({ "object": 1 })), None);
        assert_eq!(user.asked.borrow().jobs.last().unwrap().surfaces.len(), 2);
        user.work();
        assert!(user.assistant_hears(id).unwrap().is_ok());
    }
}

#[test]
fn what_the_user_does_meanwhile_is_done_afterwards() {
    use serde_json::json;

    let mut user = User::new();
    user.click("Assistant");
    // The ball makes the part something that is not quick to make.
    let step = |name, shape| {
        let body = json!({ "shape": shape, "at_mm": [0, 0, 5] });
        json!({ "name": name, "do": { "add": body } })
    };
    let steps = [
        step("block", json!({ "box": { "size_mm": ["width", 10, 10] } })),
        step("ball", json!({ "sphere": { "radius_mm": 1 } })),
    ];
    let recipe = json!({ "parameters": { "width": 16 }, "steps": steps });
    let request = json!({ "name": "Block", "recipe": recipe });
    assert_eq!(user.assistant_asks("create_object", request), None);
    user.work();
    assert!(user.assistant_hears(1).unwrap().is_ok());
    assert!(user.sees("16.00 × 10.00 × 11.00 mm"));

    // While the first size is calculated, only the last one of the others is kept.
    let count = user.asked.borrow().jobs.len();
    for width in ["18", "19", "20"] {
        user.write("width", width);
    }
    assert_eq!(user.asked.borrow().jobs.len(), count + 1);
    user.work();
    assert_eq!(user.asked.borrow().jobs.len(), count + 2);
    user.work();
    assert!(user.sees("20.00 × 10.00 × 11.00 mm"));
    assert_eq!(user.asked.borrow().jobs.len(), count + 2);

    // The user's change comes first, and the assistant is told.
    assert_eq!(
        user.assistant_asks("check_object", json!({ "object": 1 })),
        None
    );
    user.write("width", "24");
    let answer = user.assistant_hears(2).unwrap();
    assert!(answer.unwrap_err().contains("changed the document"));
    user.work();
    assert!(user.sees("24.00 × 10.00 × 11.00 mm"));
}

#[test]
fn photos_are_collected_and_then_used() {
    let mut user = User::new();
    user.click("Copy an object from photos");
    user.click("Save the sheet with marks");
    {
        let asked = user.asked.borrow();
        let (name, content) = asked.saved.last().unwrap();
        assert!(name == "photo-sheet.pdf" && content.starts_with(b"%PDF"));
    }
    // A phone calls all of them the same. One that comes twice is kept once.
    let photos: [&[u8]; 2] = [
        include_bytes!("../../../fixtures/photos/00.jpg"),
        include_bytes!("../../../fixtures/photos/01.jpg"),
    ];
    user.click("Process");
    user.open(&[("image.jpg", photos[0])]);
    user.open(&[("image.jpg", photos[1]), ("image.jpg", photos[0])]);
    assert!(user.sees("2 photos. From 20 to 40"));
    assert!(user.asked.borrow().jobs.is_empty());
    user.click("Make the part");
    let job = user.asked.borrow().jobs.last().unwrap().clone();
    assert_eq!(job.models.len(), 2);
    user.work();
    // They stay, so that others can be added.
    assert!(user.sees("only 2 of 2 photos"));
    assert!(user.sees("2 photos. From 20 to 40"));
    user.click("Discard all");
    assert!(!user.sees("2 photos. From 20 to 40"));
}

/// Photos of a ring around an object, 18° from each other.
const RING: [&[u8]; 6] = [
    include_bytes!("../../../fixtures/photos/00.jpg"),
    include_bytes!("../../../fixtures/photos/01.jpg"),
    include_bytes!("../../../fixtures/photos/02.jpg"),
    include_bytes!("../../../fixtures/photos/03.jpg"),
    include_bytes!("../../../fixtures/photos/04.jpg"),
    include_bytes!("../../../fixtures/photos/05.jpg"),
];

impl User {
    /// Looks at photos, as the background would, until nothing is left to look at. The camera
    /// always gives something new, so then it is only one look.
    fn look(&mut self) {
        let mut done = 0;
        loop {
            let jobs = self.asked.borrow().looks.clone();
            let Some(job) = jobs.get(done).cloned() else {
                break;
            };
            done += 1;
            let outbox = self.outbox.borrow().clone().unwrap();
            // Those that were done before are not wanted any more.
            outbox.send(Message::Job(job.run, work(&job, &())));
            self.harness.run_steps(3);
            if self.asked.borrow().is_filming && done == jobs.len() {
                break;
            }
        }
        self.asked.borrow_mut().looks.drain(..done);
    }

    /// What a camera would show.
    fn film(&mut self, photo: &[u8]) {
        let photo = image::load_from_memory(photo).unwrap().into_rgba8();
        self.asked.borrow_mut().frame = Some(Frame {
            width: photo.width() as usize,
            height: photo.height() as usize,
            rgba: photo.into_raw(),
        });
        self.harness.run_steps(2);
        // What is being looked at may still be the picture before this one.
        self.look();
    }
}

#[test]
fn each_photo_is_judged_at_once() {
    let mut user = phone(360.0, 560.0);
    user.open(&[("image.jpg", RING[0])]);
    assert!(user.sees("It is being checked"));
    user.look();
    assert!(user.sees("1. It fits to the others."));
    // One of something else is bad, and one touch takes its place with the camera.
    user.open(&[("image.jpg", b"\xff\xd8\xffnothing")]);
    user.look();
    assert!(user.sees("2. It cannot be read."));
    let shots = user.asked.borrow().shots;
    user.click("Take it again");
    assert_eq!(user.asked.borrow().shots, shots + 1);
    assert!(user.sees("1 photos are ready"));
    // Too far away, until there is one in between.
    user.open(&[("image.jpg", RING[4])]);
    user.look();
    assert!(user.sees("2. It is far from the others"));
    user.open(&[("a.jpg", RING[2]), ("b.jpg", RING[1])]);
    user.look();
    assert!(user.sees("4. It fits to the others."));
    user.click("Photo 2: It fits to the others.");
    assert!(user.sees("2. It fits to the others."));
    user.click("Discard it");
    assert!(user.sees("3 photos are ready"));
    assert!(user.sees("3. It fits to the others."));
    assert!(user.sees("Go on around the object"));
    // All that cannot be used go together.
    user.open(&[("c.jpg", b"\xff\xd8\xffone"), ("d.jpg", b"\xff\xd8\xfftwo")]);
    user.look();
    user.click("Discard the 2 that cannot be used");
    assert!(user.sees("3 photos are ready"));
}

#[test]
fn a_photo_taken_away_while_others_are_checked() {
    let mut user = User::new();
    user.open(&[("0.jpg", RING[0]), ("1.jpg", RING[1])]);
    // The last one goes while the first one is still being looked at.
    user.click("Discard it");
    user.look();
    assert!(user.sees("1. It fits to the others."));
    assert!(user.sees("1 photos are ready"));
    user.click("Discard all");
    user.look();
    assert!(user.sees("Copy an object from photos"));
}

#[test]
fn the_camera_takes_good_photos_by_itself() {
    for (width, height) in [(360.0, 560.0), (780.0, 340.0)] {
        let mut user = phone(width, height);
        user.asked.borrow_mut().can_film = true;
        user.harness.run_steps(2);
        user.harness.get_by_label("Use the camera").click();
        user.harness.run_steps(4);
        assert!(user.asked.borrow().is_filming && user.asked.borrow().is_awake);
        assert!(user.sees("The camera starts"));
        user.film(RING[0]);
        for label in ["Take the photo", "Close the camera"] {
            assert_reachable(&user, label);
        }
        user.film(RING[0]);
        user.film(RING[0]);
        assert!(user.sees("Good. Hold it still."));
        assert_eq!(user.asked.borrow().filmed, 1);
        // Nothing else happens until it is there and was looked at.
        let shot = |content: &[u8]| {
            Message::Shot(OpenedFile {
                name: "photo.jpg".to_owned(),
                content: Arc::from(content),
            })
        };
        let hear = |user: &mut User, message| {
            let outbox = user.outbox.borrow().clone().unwrap();
            outbox.send(message);
            user.harness.run_steps(3);
            user.look();
        };
        hear(&mut user, shot(RING[0]));
        user.film(RING[0]);
        user.film(RING[0]);
        assert!(user.sees("Move a little around the object."));
        user.film(RING[4]);
        user.film(RING[4]);
        assert!(user.sees("Too far."));
        assert_eq!(user.asked.borrow().filmed, 1);
        user.film(RING[1]);
        user.film(RING[1]);
        user.film(RING[1]);
        assert_eq!(user.asked.borrow().filmed, 2);
        // A bad one goes away by itself, and the reason is told.
        hear(&mut user, shot(b"\xff\xd8\xffnothing"));
        assert!(user.sees("The photo was not kept."));
        assert!(user.sees("1 photos. From 20 to 40"));
        // The news takes a part of the screen, but everything is still there.
        let tab = user.harness.get_by_label("Machine").rect();
        for label in ["Take the photo", "Close the camera"] {
            assert_reachable(&user, label);
            let button = user.harness.get_by_label(label).rect();
            assert!(
                button.bottom() < tab.top() || button.top() > tab.bottom(),
                "{width} {label} {button} {tab}"
            );
        }
        // The camera goes off, also if the browser says so.
        user.harness.get_by_label("Close the camera").click();
        user.harness.run_steps(4);
        assert!(!user.asked.borrow().is_filming && !user.asked.borrow().is_awake);
        user.harness.run();
        user.harness.get_by_label("Use the camera").click();
        user.harness.run_steps(4);
        user.hear(Message::NoFilm("The camera cannot be used.".to_owned()));
        assert!(user.sees("The camera cannot be used."));
        assert!(!user.asked.borrow().is_filming);
    }
}

#[test]
fn the_assistant_changes_a_scan() {
    use serde_json::json;

    let mut user = User::new();
    user.open(&[("ball.xyz", &ball(1.0))]);
    user.work();
    user.click("Assistant");
    let recipe = user.assistant_asks("get_recipe", json!({ "object": 1 }));
    let mut step = recipe.unwrap().unwrap()["recipe"]["steps"][0].take();
    step["do"]["add"]["shape"]["scan"]["scale"] = json!({ "unit": 2 });
    let request = json!({ "object": 1, "steps": [{ "put": { "step": step } }] });
    let id = user.asked.borrow().answers.len() as RequestId + 1;
    assert_eq!(user.assistant_asks("edit_object", request.clone()), None);
    user.work();
    let made = user.assistant_hears(id).unwrap().unwrap();
    let size = made["measurements"]["size_mm"][0].as_f64().unwrap();
    assert!((size - 40.0).abs() < 0.5, "{size}");
    assert!(user.sees("The assistant changed the document"));

    // If the user stops it, the assistant hears that.
    let mut step = request["steps"][0]["put"]["step"].clone();
    step["do"]["add"]["shape"]["scan"]["detail_mm"] = json!(3);
    let request = json!({ "object": 1, "steps": [{ "put": { "step": step } }] });
    let id = id + 1;
    assert_eq!(user.assistant_asks("edit_object", request), None);
    user.click("Cancel");
    let refused = user.assistant_hears(id).unwrap().unwrap_err();
    assert!(refused.contains("cancelled"), "{refused}");
}

#[test]
fn it_says_how_far_it_is_for_each_machine() {
    let mut user = User::new();
    user.harness.get_by_label("BETA");
    assert!(user.sees("Beta: this version can still fail while it runs"));
    user.click("Machine");
    for machine in ["Laser cutting", "Milling"] {
        user.click(machine);
        user.harness.get_by_label("ALPHA");
        assert!(user.harness.query_by_label("BETA").is_none());
        assert!(user.sees("Alpha: lasers and milling machines are new here"));
    }
    user.click("3D printing");
    user.harness.get_by_label("BETA");
}

fn all<'a>(elements: &'a [Element], found: &mut Vec<&'a Element>) {
    for element in elements {
        found.push(element);
        all(&element.children, found);
    }
}

#[test]
fn every_page_can_be_read_and_used_without_seeing_it() {
    use slicerin_app::accessible::Kind;
    thread_local! {
        static SHOWN: RefCell<Vec<Element>> = const { RefCell::new(Vec::new()) };
        static ACTS: RefCell<Vec<Act>> = const { RefCell::new(Vec::new()) };
    }
    let mut user = User::new();
    user.harness.ctx.add_plugin(Mirror {
        take: || ACTS.take(),
        draw: |elements| {
            SHOWN.replace(elements.to_vec());
        },
    });
    user.open(&[("step.stl", STEP)]);
    // The first page is open already.
    for page in ["Model", "Process", "Machine", "Filament"] {
        if page != "Model" {
            user.click(page);
        }
        let elements = SHOWN.with_borrow(Clone::clone);
        let mut found = Vec::new();
        all(&elements, &mut found);
        let keys: std::collections::HashSet<_> = found.iter().map(|element| &element.key).collect();
        assert_eq!(keys.len(), found.len(), "{page}: each key is unique");
        for element in &found {
            let is_control = matches!(
                element.kind,
                Kind::Button { .. }
                    | Kind::CheckBox { .. }
                    | Kind::Number { .. }
                    | Kind::Field { .. }
                    | Kind::Choice { .. }
                    | Kind::Link
                    | Kind::Heading
                    | Kind::Image
            );
            assert!(
                !is_control || !element.text.is_empty(),
                "{page}: no name for {element:?}"
            );
        }
        for role in ["banner", "navigation", "main", "region", "contentinfo"] {
            let has = |element: &&Element| element.kind == Kind::Region { role };
            assert!(found.iter().any(has), "{page}: there is no {role}");
        }
        assert!(
            found.iter().any(|element| element.kind == Kind::Heading),
            "{page} has headings"
        );
        let scene = found
            .iter()
            .find(|element| element.text == "Scene of the machine");
        let scene = &scene.expect("the scene has a description").description;
        assert!(
            scene.contains("step.stl is 12.0 mm wide"),
            "{page}: {scene}"
        );
    }

    // A number of the settings changes, and buttons are pressed.
    let mut act = |name: &str, value: Option<Entry>| {
        let elements = SHOWN.with_borrow(Clone::clone);
        let mut found = Vec::new();
        all(&elements, &mut found);
        let element = found.iter().find(|element| {
            element.text == name && !matches!(element.kind, Kind::Region { .. } | Kind::Heading)
        });
        let element = element.unwrap_or_else(|| panic!("there is no {name}"));
        let key = element.key.parse().unwrap();
        ACTS.with_borrow_mut(|acts| acts.push(Act { key, value }));
        user.harness.run();
    };
    act("Process", None);
    act("Layer height", Some(Entry::Number(0.3)));
    act("Machine", None);
    act("Process", None);
    // A choice opens its list below it.
    act("Seam", None);
    let elements = SHOWN.with_borrow(Clone::clone);
    let mut found = Vec::new();
    all(&elements, &mut found);
    let list = found.iter().position(|element| element.kind == Kind::List);
    let list = list.expect("the list is open");
    assert!(
        matches!(found[list - 1].kind, Kind::Choice { is_open: true, .. }),
        "{:?}",
        &found[list - 1..]
    );
    act("Language:", None);
    act("Español", None);
    act("Idioma:", None);
    act("English", None);
    let elements = SHOWN.with_borrow(Clone::clone);
    let mut found = Vec::new();
    all(&elements, &mut found);
    let height = found.iter().find(|element| {
        element.text == "Layer height" && matches!(element.kind, Kind::Number { .. })
    });
    let kind = &height.expect("the setting is there").kind;
    assert!(
        matches!(kind, Kind::Number { value, unit, .. } if *value == 0.3 && unit == "mm"),
        "{kind:?}"
    );
}

#[test]
fn the_path_advances_in_real_time() {
    // A usual screen has many more frames in a second than the slider has steps.
    let mut user = follow();
    user.click("×1");
    let place = |user: &User| {
        let role = eframe::egui::accesskit::Role::Slider;
        let slider = user.harness.get_by_role_and_label(role, "Time");
        slider.accesskit_node().numeric_value().unwrap()
    };
    let start = place(&user);
    user.harness.get_by_label("Play").click();
    const FRAMES: usize = 120;
    for _ in 0..FRAMES {
        user.harness.step();
    }
    let seconds = FRAMES as f64 * f64::from(FRAME);
    let advanced = place(&user) - start;
    assert!(
        (advanced - seconds).abs() < 0.15,
        "{advanced} s in {seconds} s"
    );
}

/// Someone who has sliced a part, with a printer in reach.
fn ready_to_print() -> User {
    let mut user = User::new();
    user.asked.borrow_mut().can_print = true;
    user.open(&[("step.stl", STEP)]);
    user.harness
        .key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    user.harness.run();
    user.finish_job();
    user
}

impl User {
    /// The printer answers everything with `ok`, until nothing comes any more. Returns the
    /// commands without their numbers.
    fn printer_obeys(&mut self) -> Vec<String> {
        let printer = self.printer();
        let mut heard = Vec::new();
        loop {
            let output = printer.with(slicerin_engine::Stream::take_output);
            let text = String::from_utf8(output).unwrap();
            if text.is_empty() {
                break;
            }
            for line in text.lines() {
                let code = line.split('*').next().unwrap();
                let numbered = code.strip_prefix('N').and_then(|code| code.split_once(' '));
                heard.push(numbered.map_or(code, |(_, code)| code).to_owned());
                printer.with(|stream| stream.receive(b"ok\n"));
            }
        }
        self.harness.run();
        heard
    }

    /// Connects with a printer that answers at once.
    fn connect(&mut self) {
        self.click("Connect to the printer");
        assert!(self.sees("Waiting for the printer"));
        self.printer().with(slicerin_engine::Stream::greet);
        assert_eq!(self.printer_obeys(), ["M110 N0"]);
    }

    /// The printer accepts so many commands.
    fn printer_accepts(&mut self, count: usize) {
        for _ in 0..count {
            self.printer().with(|stream| {
                stream.take_output();
                stream.receive(b"ok\n");
            });
        }
        self.harness.run_steps(2);
    }

    fn is_enabled(&self, label: &str) -> bool {
        let node = self.harness.get_by_label(label);
        !node.accesskit_node().is_disabled()
    }

    fn printer(&self) -> Printer {
        let asked = self.asked.borrow();
        asked.printers.last().unwrap().0.clone()
    }

    fn is_on(&self, label: &str) -> bool {
        let toggled = self.harness.get_by_label(label).accesskit_node().toggled();
        toggled == Some(eframe::egui::accesskit::Toggled::True)
    }
}

#[test]
fn a_part_is_printed_directly_and_both_modes_are_off_at_first() {
    let mut user = ready_to_print();
    assert!(!user.is_on("Dry run") && !user.is_on("Step by step"));
    assert!(!user.sees("Print now"));
    user.connect();
    assert_eq!(user.asked.borrow().printers.last().unwrap().1, 115_200);
    assert!(!user.asked.borrow().is_awake);
    // The same connection prints twice.
    for _ in 0..2 {
        user.click("Print now");
        // A second print cannot begin, and the page stays awake and guarded.
        assert!(!user.sees("Print now"));
        assert!(user.asked.borrow().is_awake && user.asked.borrow().is_guarded);
        let sent = user.printer_obeys();
        user.click("Download G-code");
        let (_, gcode) = user.saved();
        let code = gcode
            .lines()
            .map(|line| line.split(';').next().unwrap().trim());
        let expected: Vec<_> = code.filter(|line| !line.is_empty()).collect();
        assert_eq!(sent[..sent.len() - 1], expected);
        assert_eq!(sent.last().unwrap(), "M400");
        assert!(user.sees("The print is complete."));
        assert!(!user.asked.borrow().is_awake);
    }
    assert_eq!(user.asked.borrow().printers.len(), 1);
}

#[test]
fn the_axes_are_homed_and_the_printer_is_disconnected() {
    let mut user = ready_to_print();
    user.connect();
    user.click("Home the axes");
    assert!(user.sees("The machine is looking for its origin."));
    assert!(user.asked.borrow().wakes > 0 && user.sees("Stop homing"));
    assert!(!user.is_enabled("Home the axes") && !user.is_enabled("Disconnect"));
    assert_eq!(user.printer_obeys(), ["G28"]);
    assert!(user.sees("The machine has found its origin."));
    user.click("Home the axes");
    user.printer_obeys();
    // Not during a print, where they would do harm.
    user.click("Print now");
    assert!(!user.is_enabled("Home the axes") && !user.is_enabled("Disconnect"));
    user.click("Cancel print");
    user.printer_obeys();
    user.click("Disconnect");
    assert!(user.sees("The printer is disconnected.") && user.sees("Connect to the printer"));
    assert!(user.printer().with(|stream| stream.is_closed()));
}

#[test]
fn a_print_is_paused_and_goes_on() {
    let mut user = ready_to_print();
    user.connect();
    user.click("Print now");
    user.printer_accepts(60);
    user.click("Pause print");
    let away = user.printer_obeys();
    assert_eq!(away.last().unwrap(), "M400");
    assert!(user.sees("The print is paused. The heaters stay on."));
    // Someone who waits next to a hot printer still needs the page.
    assert!(user.asked.borrow().is_awake && user.sees("Cancel print"));
    user.click("Resume");
    user.printer_obeys();
    assert!(user.sees("The print is complete."));
}

#[test]
fn the_scene_follows_the_printer() {
    let mut user = ready_to_print();
    assert!(!user.sees("Show path in realtime"));
    user.connect();
    user.click("Step by step");
    user.click("Dry run");
    user.click("Start the dry run");
    let offline = ["Play", "Back", "Next"];
    user.click("Path");
    assert!(offline.iter().all(|label| user.is_enabled(label)));
    user.click("Show path in realtime");
    assert!(offline.iter().all(|label| !user.is_enabled(label)));
    // Step by step the place is exact: that of the last command.
    let sliced = slice(user.asked.borrow().jobs.last().unwrap(), &()).unwrap();
    let preview = &sliced.preview;
    let mut places = Vec::new();
    for _ in 0..40 {
        user.click("Send the next command");
        user.printer_obeys();
        let line = user.printer().with(|stream| stream.line(0));
        let moment = preview.moment_at(preview.time_after(line));
        let number = format!("{} of {}", moment.movement + 1, preview.movements.len());
        assert!(user.sees(&number), "line {line}: {number}");
        places.push(moment.movement);
    }
    // The program heats, but not this dry run.
    assert!(preview.tools_at(0.0).nozzle_c > 0.0 && !user.sees("210 °C"));
    assert!(places.is_sorted() && places.last() > places.first());
    // Whole layers show the layer of the nozzle, and what decides the place stays off.
    user.click("Whole layers");
    let layer = user
        .harness
        .get_by_role_and_label(eframe::egui::accesskit::Role::SpinButton, "Layer");
    assert!(layer.accesskit_node().is_disabled());
    assert!(user.is_enabled("Path") && user.is_enabled("Only this one"));
    user.click("Show path in realtime");
    let layer = user
        .harness
        .get_by_role_and_label(eframe::egui::accesskit::Role::SpinButton, "Layer");
    assert!(!layer.accesskit_node().is_disabled());
    // It ends with the print.
    user.click("Show path in realtime");
    user.click("Cancel print");
    user.printer_obeys();
    assert!(!user.sees("Show path in realtime"));
}

#[test]
fn a_dry_run_goes_step_by_step() {
    let mut user = ready_to_print();
    user.click("Dry run");
    user.click("Step by step");
    user.connect();
    user.click("Start the dry run");
    assert!(user.sees("Turns off the heat of the nozzle"));
    for command in ["M104 S0", "M140 S0", "G21"] {
        user.click("Send the next command");
        assert!(user.asked.borrow().wakes > 0);
        assert_eq!(user.printer_obeys(), [command, "M400"]);
    }
    // What is sent cannot change any more, but the steps can end.
    user.click("Dry run");
    assert!(user.is_on("Dry run"));
    user.click("Step by step");
    let rest = user.printer_obeys();
    let is_movement = |line: &&String| line.starts_with("G0 ") || line.starts_with("G1 ");
    assert!(rest.iter().filter(is_movement).count() > 100);
    assert!(rest.iter().all(|line| !line.contains('E')));
    let heats = ["M104", "M109", "M140", "M190"];
    assert!(
        !rest
            .iter()
            .any(|line| heats.iter().any(|heat| line.starts_with(heat)))
    );
    assert!(user.sees("The dry run is complete."));
}

#[test]
fn a_print_is_cancelled_or_fails() {
    let mut user = ready_to_print();
    user.connect();
    user.click("Print now");
    user.click("Cancel print");
    let sent = user.printer_obeys();
    assert_eq!(sent[1..], ["M108", "M410", "M104 S0", "M140 S0", "M107"]);
    assert!(user.sees("The print was cancelled."));

    user.click("Print now");
    user.printer().with(slicerin_engine::Stream::take_output);
    user.click("Emergency stop");
    let output = user.printer().with(slicerin_engine::Stream::take_output);
    assert_eq!(output, b"M112\n");
    assert!(user.sees("The printer is in alarm") && !user.sees("Print now"));
    assert!(user.is_enabled("Disconnect") && !user.is_enabled("Home the axes"));
    // The button is on every page.
    user.click("Process");
    let wakes = user.asked.borrow().wakes;
    user.click("Clear the alarm (M999)");
    assert!(user.asked.borrow().wakes > wakes);
    assert_eq!(user.printer_obeys(), ["M999 S1", "M110 N0"]);
    assert!(user.sees("The alarm is cleared.") && !user.sees("Clear the alarm (M999)"));
    user.click("Slice");
    assert!(user.sees("Print now"));
}

#[test]
fn printing_needs_a_browser_that_can_do_it() {
    let mut user = ready_to_print();
    user.asked.borrow_mut().can_print = false;
    user.harness.run();
    assert!(user.sees("Only the web app can reach a printer") && !user.sees("Print now"));
}

#[test]
fn a_mill_works_by_usb() {
    let mut user = ready_to_print();
    user.click("Machine");
    user.click("Milling");
    user.click("Path");
    user.click("Calculate the path");
    user.finish_job();
    user.click("Connect to the machine");
    let say = |user: &mut User, line: &str| {
        let output = user.printer().with(|stream| {
            stream.receive(format!("{line}\r\n").as_bytes());
            stream.take_output()
        });
        user.harness.run();
        String::from_utf8(output).unwrap()
    };
    assert!(user.printer().is_grbl());
    user.printer().with(slicerin_engine::Stream::greet);
    say(&mut user, "ok");
    assert!(user.sees("The machine is ready.") && !user.sees("Dry run"));
    say(&mut user, "<Idle|MPos:1.000,2.000,3.000|FS:0,0>");
    assert!(user.sees("X 1.00, Y 2.00, Z 3.00"));
    // By hand to the origin. Nothing can start while the machine moves.
    user.click("10 mm");
    user.click("Z-");
    let sent = say(&mut user, "<Jog|MPos:1.000,2.000,3.000|FS:0,0>");
    assert_eq!(sent, "$J=G91 G21 Z-10.000 F900\n");
    assert!(!user.is_enabled("Start the work") && user.sees("Emergency stop"));
    say(&mut user, "ok");
    say(&mut user, "<Idle|MPos:1.000,2.000,-7.000|FS:0,0>");
    user.click("Origin of Z here");
    assert_eq!(say(&mut user, ""), "G10 L20 P1 Z0\n");
    say(&mut user, "ok");
    user.click("Start the work");
    assert_eq!(say(&mut user, ""), "G21\n");
    user.click("Pause the work");
    assert_eq!(say(&mut user, ""), "!?");
    say(&mut user, "<Hold:0|MPos:1.000,2.000,-7.000|FS:0,0>");
    assert!(user.sees("The work is paused. A spindle keeps turning."));
    user.click("Resume");
    assert_eq!(say(&mut user, "ok"), "~G90\n");
    user.click("Cancel the work");
    let stop = say(&mut user, "<Hold:0|MPos:1.000,2.000,-7.000|FS:0,0>");
    assert_eq!(stop, "!?\u{18}");
    say(&mut user, "Grbl 1.1h ['$' for help]");
    assert!(user.sees("The work was cancelled.") && user.is_enabled("Start the work"));
    // The connection only serves this machine.
    user.click("Machine");
    user.click("3D printing");
    user.click("Slice");
    assert!(!user.sees("Print now") && user.sees("Disconnect"));
}

#[test]
fn the_stop_buttons_are_visible_on_every_page() {
    for (width, height) in [(1200.0, 700.0), (360.0, 560.0), (780.0, 340.0)] {
        let mut user = ready_to_print();
        user.asked.borrow_mut().has_camera = true;
        user.harness.set_size(vec2(width, height));
        user.harness.run();
        let connect = user.harness.get_by_label("Connect to the printer");
        connect.scroll_to_me();
        user.harness.run();
        user.connect();
        user.harness.get_by_label("Print now").scroll_to_me();
        user.harness.run();
        user.click("Print now");
        for page in ["Machine", "Filament", "Process", "Model", "Slice"] {
            user.click(page);
            for label in ["Pause print", "Cancel print", "Emergency stop"] {
                assert_reachable(&user, label);
            }
        }
        user.click("Cancel print");
        user.printer_obeys();
        assert!(!user.sees("Emergency stop"));
    }
}

#[test]
fn the_view_in_a_conversation_shows_the_layers() {
    use slicerin_engine::{Bytes, ImportModel, PlanObjects, Session};

    let mut session = Session::default();
    let model = ImportModel {
        content: Bytes(STEP.to_vec()),
        ..serde_json::from_value(serde_json::json!({ "name": "step.stl", "content": "" })).unwrap()
    };
    session.run(&model, &()).unwrap();
    let parts = session.scene(None).unwrap().to_bytes();
    let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
    let layers = session.scene(Some(plan)).unwrap().to_bytes();
    // As wide as a conversation, and as narrow as on a phone.
    for size in [vec2(720.0, 480.0), vec2(340.0, 480.0)] {
        let mut harness = Harness::builder().with_size(size).build_ui_state(
            |ui, viewer: &mut Option<Viewer>| {
                viewer
                    .get_or_insert_with(|| Viewer::new(ui.ctx(), None))
                    .show(ui);
            },
            None,
        );
        assert!(
            !harness
                .state_mut()
                .as_mut()
                .unwrap()
                .load(b"something else")
        );
        assert!(harness.state_mut().as_mut().unwrap().load(&parts));
        harness.run();
        harness.get_by_label("Fit");
        assert!(harness.query_by_label("Whole layers").is_none());
        assert!(harness.state_mut().as_mut().unwrap().load(&layers));
        harness.run();
        harness.get_by_label("Real model below").click();
        harness.get_by_label("Path").click();
        harness.run();
        harness.get_by_label("Play");
        harness.state_mut().as_mut().unwrap().speak("es-ES");
        harness.run();
        harness.get_by_label("Reproducir");
        harness.state_mut().as_mut().unwrap().speak("en");
    }
}

#[test]
fn tools_of_the_mill_are_kept() {
    let mut user = User::new();
    user.click("Machine");
    user.click("Milling");
    user.click("Tools");
    // The card is below the settings of the tools.
    let field = "Name of the tool";
    let role = eframe::egui::accesskit::Role::TextInput;
    user.harness
        .get_by_role_and_label(role, field)
        .scroll_to_me();
    user.harness.run();
    user.enter(role, field, "6 mm, pine");
    user.harness.get_by_label("Keep the tool").scroll_to_me();
    user.harness.run();
    user.click("Keep the tool");
    assert!(user.sees("The tool 6 mm, pine is kept."));
    let mut kept = Kept::default();
    user.comes_back(&mut kept);
    user.click("Tools");
    user.harness.get_by_label("Use 6 mm, pine").scroll_to_me();
    user.harness.run();
    user.click("Use 6 mm, pine");
    user.click("Delete 6 mm, pine");
    assert!(user.harness.query_by_label("Use 6 mm, pine").is_some());
    user.click("Delete 6 mm, pine");
    assert!(user.harness.query_by_label("Use 6 mm, pine").is_none());
}

/// Scrolls to a control and presses it.
fn reach(user: &mut User, label: &str) {
    user.harness.get_by_label(label).scroll_to_me();
    user.harness.run();
    user.click(label);
    // Changing a part of a file takes longer, so it is done away from the page.
    while user.sees("Cancel") {
        user.work();
    }
}

/// Clicks a place of the scene without moving it.
fn click_scene(user: &mut User, at: eframe::egui::Pos2) {
    user.harness.hover_at(at);
    user.harness.run();
    user.harness.drag_at(at);
    user.harness.drop_at(at);
    user.harness.run();
}

#[test]
fn the_page_only_shows_what_can_be_done_with_the_selection() {
    let mut user = User::new();
    user.open(&[("step.stl", STEP)]);
    assert!(user.sees("Orientation"));
    user.click("Top");
    user.click("Surface");
    assert!(user.sees("Click a surface."));
    // The page is not about the whole part any more.
    assert!(!user.sees("Orientation"));
    let at = middle(&user);
    click_scene(&mut user, at + vec2(-30.0, 0.0));
    assert!(user.sees("Surface of step.stl"));
    assert!(user.sees("Push or pull"));
    assert!(!user.sees("Fill the hole"));
    reach(&mut user, "Push or pull");
    assert!(user.sees("You can undo it"));
    // The object has another form now, so that nothing is selected.
    assert!(!user.sees("Surface of step.stl"));
    user.click("Undo");
    user.click("Whole part");
    assert!(user.sees("Orientation") && !user.sees("Click a surface."));

    // Escape goes back as well.
    user.click("Hole");
    assert!(!user.sees("Orientation"));
    user.harness.key_press(Key::Escape);
    user.harness.run();
    assert!(user.sees("Orientation"));
}

#[test]
fn a_ring_goes_around_a_box() {
    let mut user = User::new();
    user.click("Box");
    user.click("Fit");
    user.click("Front");
    user.click("Ring");
    let at = middle(&user);
    click_scene(&mut user, at + vec2(20.0, 0.0));
    assert!(
        user.sees("Ring of Box"),
        "{:?}",
        user.sees("nothing goes around")
    );
    reach(&mut user, "Chamfer the edges");
    assert!(user.sees("You can undo it"));
}

#[test]
fn holes_are_filled_and_get_a_part_that_fits() {
    let mut user = User::new();
    user.open(&[("plate.stl", PLATE)]);
    user.click("Hole");
    reach(&mut user, "List the holes");
    assert!(user.sees("1. Through the part"));
    let hole = user
        .harness
        .query_all_by_label_contains("1. Through the part");
    hole.last().unwrap().click();
    user.harness.run();
    assert!(user.sees("Hole of plate.stl"));
    reach(&mut user, "Make a part that fits");
    assert!(user.sees("The part that fits into the hole is on the bed."));
    assert!(user.sees("plate.stl plug"));
    user.click("Undo");
    // The selection of the part with the hole is still there.
    reach(&mut user, "Fill the hole");
    assert!(user.sees("The part is changed."));
    assert!(!user.sees("Hole of plate.stl"));
}

#[test]
fn a_part_is_cut_with_a_plane_and_a_box() {
    let mut user = User::new();
    user.open(&[("plate.stl", PLATE)]);
    user.click("Cut");
    assert!(user.sees("Cut plate.stl") && !user.sees("Orientation"));
    reach(&mut user, "With a box");
    assert!(user.sees("The inside"));
    reach(&mut user, "Do not cut");
    assert!(user.sees("Orientation"));

    user.click("Cut");
    reach(&mut user, "Cut here");
    assert!(user.sees("The part is cut. You can undo it."));
    assert!(user.sees("2 parts on the bed") && user.sees("Orientation"));
}

#[test]
fn a_cut_is_moved_in_the_scene_along_one_axis() {
    let mut user = User::new();
    user.click("Box");
    user.click("Fit");
    user.click("Front");
    user.click("Cut");
    let value = |user: &User, name: &str| {
        let role = eframe::egui::accesskit::Role::SpinButton;
        let field = user.harness.get_by_role_and_label(role, name);
        field.accesskit_node().numeric_value().unwrap()
    };
    let drag = |user: &mut User, from: eframe::egui::Vec2, by: eframe::egui::Vec2| {
        let start = middle(user) + from;
        user.harness.hover_at(start);
        user.harness.run();
        user.harness.drag_at(start);
        user.harness.run();
        user.harness.hover_at(start + by);
        user.harness.run();
        user.harness.drop_at(start + by);
        user.harness.run();
    };
    // The height is that of the middle of a layer.
    assert_eq!([value(&user, "X"), value(&user, "Z")], [10.0, 10.1]);
    // The arrow to the right.
    drag(&mut user, vec2(50.0, 0.0), vec2(60.0, 40.0));
    let moved = value(&user, "X");
    assert!(moved > 10.5 && value(&user, "Z") == 10.1, "{moved}");
    // Only up and down, also at the middle.
    reach(&mut user, "Only Z");
    drag(&mut user, vec2(60.0, 0.0), vec2(60.0, 40.0));
    let low = value(&user, "Z");
    assert!(value(&user, "X") == moved && low < 9.5, "{low}");
    // Beside the cut, the pointer turns the view and the cut stays.
    drag(&mut user, vec2(-150.0, 0.0), vec2(-60.0, 40.0));
    assert_eq!([value(&user, "X"), value(&user, "Z")], [moved, low]);
    reach(&mut user, "Across the axis Z");
    user.write("Z", "10");
    reach(&mut user, "Cut here");
    assert!(user.sees("2 parts on the bed"));
}

#[test]
fn the_tools_for_selecting_fit_on_a_phone() {
    for (width, height) in [(360.0, 560.0), (780.0, 340.0)] {
        let mut user = phone(width, height);
        user.open(&[("plate.stl", PLATE)]);
        for label in ["Whole part", "Hole", "Surface", "Ring", "Loop", "Cut"] {
            user.harness.get_by_label(label).scroll_to_me();
            user.harness.run();
            assert_reachable(&user, label);
        }
        reach(&mut user, "Cut");
        for label in ["With a box", "Only X", "Cut here", "Do not cut"] {
            user.harness.get_by_label(label).scroll_to_me();
            user.harness.run();
            assert_reachable(&user, label);
        }
    }
}

/// Whether the browser would keep the keyboard of a phone open. It closes as soon as no field asks for text.
fn asks_for_text(user: &User) -> bool {
    user.harness.output().platform_output.ime.is_some()
}

/// The keyboard of a phone takes half of the screen while it opens. If the field leaves the screen even for one frame,
/// it closes again.
#[test]
fn the_keyboard_of_a_phone_stays_open() {
    use eframe::egui::accesskit::Role;
    for (width, height, keyboard) in [
        (360.0, 560.0, 260.0),
        (390.0, 660.0, 300.0),
        (780.0, 340.0, 180.0),
        // A tablet on its side.
        (1024.0, 700.0, 340.0),
    ] {
        for (page, field, role) in [
            ("Model", "Name", Role::TextInput),
            ("Model", "Scale", Role::SpinButton),
            ("Model", "Turn by", Role::SpinButton),
            ("Process", "Layer height", Role::SpinButton),
            ("Machine", "Head diameter", Role::SpinButton),
        ] {
            let mut user = phone(width, height);
            user.open(&[("step.stl", STEP)]);
            let tab = user.harness.get_by_role_and_label(Role::Button, page);
            tab.click();
            user.harness.run();
            let node = user.harness.get_by_role_and_label(role, field);
            node.scroll_to_me();
            user.harness.run();
            user.harness.get_by_role_and_label(role, field).click();
            let context = format!("{field} at {width} × {height}");
            // It has to ask in the same frame, or an iPhone does not open the keyboard.
            user.harness.step();
            assert!(asks_for_text(&user), "{context}: at once");
            for hidden in [0.4, 0.8, 1.0, 1.0, 1.0, 1.0] {
                user.harness
                    .set_size(vec2(width, height - keyboard * hidden));
                user.harness.step();
                assert!(asks_for_text(&user), "{context}: {hidden} of the keyboard");
            }
        }
    }
}

/// Slices a part whose skirt leaves the bed.
fn fail_to_slice(user: &mut User) {
    user.open(&[("step.stl", STEP)]);
    let width = Settings::default().work_space().width;
    user.write("X", &format!("{}", width / 2.0 - 7.0));
    user.harness
        .key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    user.harness.run();
    user.work();
    assert!(user.sees("not safe"));
}

#[test]
fn a_failure_is_exported_for_diagnosis() {
    let mut user = User::new();
    user.open(&[("bad.stl", b"solid nothing")]);
    // Not every error is one of slicing, but all can be copied.
    assert!(user.harness.query_by_label("Copy").is_some());
    assert!(!user.sees("Export for diagnostics"));
    fail_to_slice(&mut user);
    let [copy, export] =
        ["Copy", "Export for diagnostics"].map(|name| user.harness.get_by_label(name).rect());
    assert!(
        (copy.center().y - export.center().y).abs() < 1.0,
        "{copy} {export}"
    );
    user.click("Export for diagnostics");
    assert!(user.sees("Looking for the smallest piece"));
    user.work();
    assert!(user.sees("The case is saved"));
    assert!(!user.sees("Export for diagnostics"));
    let saved = user.asked.borrow().saved.clone();
    let (name, content) = saved.last().unwrap();
    assert!(
        name == "step-failure.zip" && content.starts_with(b"PK"),
        "{name}"
    );
}

#[test]
fn an_error_fits_on_a_phone() {
    for (width, height) in [(360.0, 560.0), (780.0, 340.0)] {
        let mut user = User::new();
        fail_to_slice(&mut user);
        user.asked.borrow_mut().has_camera = true;
        user.harness.set_size(vec2(width, height));
        user.harness.run();
        assert_reachable(&user, "Copy");
        assert_reachable(&user, "Export for diagnostics");
    }
}

#[test]
fn hidden_warnings_and_notes_stay_hidden() {
    use eframe::egui::accesskit::Toggled;
    let (mut user, mut kept) = (User::new(), Kept::default());
    let slice = |user: &mut User| {
        user.harness
            .key_press_modifiers(Modifiers::COMMAND, Key::Enter);
        user.harness.run();
        user.finish_job();
        user.click("Path");
        user.click("Whole layers");
    };
    let is_on = |user: &User, name: &str| {
        let toggled = user.harness.get_by_label(name).accesskit_node().toggled();
        toggled == Some(Toggled::True)
    };
    user.open(&[("step.stl", STEP)]);
    slice(&mut user);
    let shown: Vec<&str> = ["Show the warnings", "Show the notes"]
        .into_iter()
        .filter(|name| user.harness.query_by_label(name).is_some())
        .collect();
    assert!(!shown.is_empty());
    for name in &shown {
        assert!(is_on(&user, name));
        reach(&mut user, name);
        assert!(!is_on(&user, name));
    }
    // Neither the next result nor the next visit shows them again.
    user.click("Discard result");
    slice(&mut user);
    assert!(shown.iter().all(|name| !is_on(&user, name)));
    user.comes_back(&mut kept);
    user.open(&[("step.stl", STEP)]);
    slice(&mut user);
    assert!(shown.iter().all(|name| !is_on(&user, name)));
}

/// A leg with a top on both sides of it.
fn table() -> serde_json::Value {
    let part = |name: &str, size: [f64; 3], at: [f64; 3]| {
        serde_json::json!({ "name": name, "do": { "add": {
            "shape": { "box": { "size_mm": size } }, "at_mm": at,
        } } })
    };
    serde_json::json!({ "name": "table", "recipe": { "steps": [
        part("leg", [6.0, 20.0, 10.0], [0.0; 3]),
        part("left", [10.0, 20.0, 2.0], [-8.0, 0.0, 8.0]),
        part("right", [14.0, 20.0, 2.0], [10.0, 0.0, 8.0]),
    ] } })
}

#[test]
fn overhangs_get_supports_one_by_one() {
    let mut user = User::new();
    user.click("Assistant");
    let made = user.assistant_asks("create_object", table());
    assert!(matches!(made, Some(Ok(_))), "{made:?}");
    user.click("Supports");
    let [large, small] = ["1. 280.0 mm², 8.0 mm", "2. 200.0 mm², 8.0 mm"];
    assert!(user.sees("No overhang gets supports."));
    let chosen = |user: &User| {
        [large, small].map(|label| {
            let role = eframe::egui::accesskit::Role::CheckBox;
            let row = user.harness.get_by_role_and_label(role, label);
            row.accesskit_node().toggled() == Some(eframe::egui::accesskit::Toggled::True)
        })
    };
    assert_eq!(chosen(&user), [false, false]);
    user.click(large);
    assert_eq!(chosen(&user), [true, false]);
    user.click(small);
    assert_eq!(chosen(&user), [true, true]);
    user.click(large);
    assert_eq!(chosen(&user), [false, true]);
    user.click("Mark all");
    assert_eq!(chosen(&user), [true, true]);
    user.click("Clear all");
    assert_eq!(chosen(&user), [false, false]);
    user.click(small);
    user.click("Organic");
    // Escape says that the user is done.
    user.harness.key_press(Key::Escape);
    user.harness.run();
    assert!(!user.sees("Mark all"));

    user.harness
        .key_press_modifiers(Modifiers::COMMAND, Key::Enter);
    user.harness.run();
    user.finish_job();
    user.click("Save job");
    let job: JobFile = serde_json::from_str(&user.saved().1).unwrap();
    assert_eq!(job.objects[0].supports.as_ref().map(Vec::len), Some(1));
    let style = serde_json::to_value(job.settings.process.support_style).unwrap();
    assert_eq!(style, "organic");
}

/// The cards of the tools stay inside of a phone, and long numbers do not push anything away.
#[test]
fn the_tools_fit_on_a_phone_with_few_decimals() {
    let mut user = phone(360.0, 560.0);
    user.open(&[("step.stl", STEP)]);
    for tool in ["Supports", "Cut"] {
        reach(&mut user, tool);
        let fields = user.harness.root().children_recursive();
        for field in fields.filter(|node| {
            node.accesskit_node().is_text_input() || node.accesskit_node().numeric_value().is_some()
        }) {
            let bounds = field.rect();
            assert!(
                bounds.right() <= 360.5 && bounds.left() >= -0.5,
                "{tool}: {bounds:?}"
            );
            let text = field.accesskit_node().value().unwrap_or_default();
            let decimals = text.split_once('.').map_or(0, |(_, all)| {
                all.chars().take_while(char::is_ascii_digit).count()
            });
            assert!(decimals <= 3, "{tool}: {text}");
        }
    }
}

#[test]
fn the_settings_of_the_machine_are_compared_and_used() {
    let mut user = ready_to_print();
    user.connect();
    user.click("Read the settings of the machine");
    assert!(user.sees("The machine is telling its settings."));
    assert!(!user.is_enabled("Print now"));
    for answer in [
        "Cap:ARCS:1\nok\n",
        "echo:  M203 X123.0 Y150.0 Z7.0\necho:  M220 S80\nok\n",
    ] {
        user.printer().with(|stream| {
            stream.take_output();
            stream.receive(answer.as_bytes());
        });
    }
    user.harness.run_steps(2);
    assert!(user.sees("123 mm/s in the machine (M203)"));
    assert!(user.sees("the machine changes all speeds to 80 % (M220)"));
    assert!(user.sees("Some settings are not those of the machine."));
    user.click("Use the settings of the machine");
    assert!(user.sees("The settings agree with those of the machine."));
    // The result has other speeds.
    assert!(!user.sees("Print now") && user.sees("Slice the parts first."));
}

/// The commands go by faster than anybody can read, so the rest of the page must not move with them.
#[test]
fn nothing_jumps_while_the_commands_go_by() {
    let mut user = ready_to_print();
    user.connect();
    user.click("Print now");
    let place = |user: &User| user.harness.get_by_label("Disconnect").rect();
    user.harness.run_steps(2);
    let first = place(&user);
    for count in 0..40_u32 {
        user.printer().with(|stream| {
            stream.take_output();
            if count % 3 == 0 {
                let long = "echo:busy: processing ".repeat(20);
                stream.receive(format!("{long}\n").as_bytes());
            }
            stream.receive(b"ok\n");
        });
        user.harness.run_steps(1);
        assert_eq!(place(&user), first, "after {count} commands");
    }
}

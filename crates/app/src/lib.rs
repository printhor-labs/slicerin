//! The Slicerin user interface.
//!
//! This library is independent of the system it runs on, which it reaches through [`Host`].
//! `main.rs` starts it in a native window or in a browser canvas. All work on the document
//! goes through the operations of `slicerin-engine`.

pub mod accessible;
mod assistant;
mod chat;
mod claude;
mod host;
mod job;
mod language;
mod photos;
mod printer;
mod saved;
mod simple;
mod studio;
mod theme;
#[cfg(not(target_arch = "wasm32"))]
mod thread;
mod ui;
mod view;
mod viewer;

use std::sync::Arc;
use std::sync::mpsc::Receiver;

use eframe::egui::{self, Key, KeyboardShortcut, Modifiers, RichText, Ui};
use eframe::egui_wgpu::RenderState;
use slicerin_engine::{ObjectId, Profile, Settings, ToolLibrary, Vec3};

pub use assistant::{Answer, RequestId, Tool};
pub use claude::{Access, Call, CallId, Caller, Heard, Server, listen};
pub use host::{Frame, Host, Message, OpenedFile, Outbox};
pub use job::{
    Job, JobEvent, JobRunner, Question, RunId, SharedJob, Shares, Sliced, Summary, Task,
    investigate, slice, work,
};
pub use language::{Language, tr};
pub use printer::Printer;
#[cfg(not(target_arch = "wasm32"))]
pub use thread::ThreadRunner;
pub use viewer::Viewer;

use chat::Chat;
use saved::SavedSettings;
use studio::{Status, Studio};
use ui::chat::{ChatPage, ChatRequest, Choice, Service};
use ui::saved::{SavedPage, SavedRequest};
use ui::tools::ToolCard;
use ui::{
    Cameras, Editor, ModelPage, ModelRequest, Page, ResultPage, Room,
    result::{Focus, Request},
};
use view::{Layers, View};

/// The icon, 192 pixels wide.
pub const ICON: &[u8] = include_bytes!("../assets/icons/icon-192.png");

/// Where the settings are kept between visits.
const SETTINGS_KEY: &str = "slicerin.settings";

/// Where the settings with a name are kept.
const SAVED_KEY: &str = "slicerin.settings.saved";
/// The tools of the milling machine.
const TOOLS_KEY: &str = "slicerin.tools";

/// Where the chosen language is kept. `index.html` reads it too.
const LANGUAGE_KEY: &str = "slicerin.language";

/// Whether the warnings and the notes of a result are visible.
const SHOWN_KEY: &str = "slicerin.result.shown";
/// Where the browser keeps whether overhangs have their colours.
const OVERHANGS_KEY: &str = "slicerin.overhangs.shown";

/// How far this version is for one kind of machine. `README.md` says the same.
struct Stage {
    name: &'static str,
    color: egui::Color32,
    /// What a user should know.
    caution: &'static str,
}

impl Stage {
    const BETA: Self = Self {
        name: "BETA",
        color: theme::WARN,
        caution: "Beta: this version can still fail while it runs. Save your work often, check \
                  the G-code before you print and watch the machine.",
    };
    const ALPHA: Self = Self {
        name: "ALPHA",
        color: theme::ERROR,
        caution: "Alpha: lasers and milling machines are new here, and much may still be wrong. Save \
                  your work often, check the G-code, try it first without the beam or in the air, \
                  and never leave the machine alone.",
    };

    fn of(profile: Profile) -> &'static Self {
        match profile {
            Profile::Printer => &Self::BETA,
            Profile::Laser | Profile::Mill => &Self::ALPHA,
        }
    }
}

/// The version of the app.
const VERSION: &str = concat!("Version ", env!("CARGO_PKG_VERSION"));

/// Where the key for Claude is kept, if the user wants that.
const KEY_KEY: &str = "slicerin.claude.key";

/// Where the speed of the port of the printer is kept.
const BAUD_RATE_KEY: &str = "slicerin.printer.baud_rate";

/// Where the last choice of the chat is kept: who answers, and what is remembered.
const ACCESS_KEY: &str = "slicerin.access";

/// Where the server that takes the place of Claude is kept, if the user wants that.
const SERVER_KEY: &str = "slicerin.server";

/// The narrowest window with room for the chat next to the page and the scene.
const WIDE: f32 = 1100.0;

const OPEN: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::O);
const SAVE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::S);
const SLICE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Enter);
/// Leaves the canvas, inside which the key Tab stays.
const LEAVE: KeyboardShortcut = KeyboardShortcut::new(Modifiers::NONE, Key::F6);
const UNDO: KeyboardShortcut = KeyboardShortcut::new(Modifiers::COMMAND, Key::Z);
const REDO: KeyboardShortcut =
    KeyboardShortcut::new(Modifiers::COMMAND.plus(Modifiers::SHIFT), Key::Z);

/// The application state and its user interface.
pub struct SlicerinApp {
    studio: Studio,
    host: Box<dyn Host>,
    inbox: Receiver<Message>,
    view: View,
    icon: Option<egui::TextureHandle>,
    page: Page,
    editor: Editor,
    model_page: ModelPage,
    result_page: ResultPage,
    announced: Status,
    /// Whether the user lets the assistant of the browser use this page. It is never kept for
    /// the next visit.
    is_assisted: bool,
    /// Who waits for the current run.
    waiting: Option<Asker>,
    /// Whether that is a question about the document, or slicing it.
    is_asking: bool,
    chat: Chat,
    chat_page: ChatPage,
    is_chat_open: bool,
    /// Whether the controls have sizes for fingers.
    is_touched: bool,
    /// Whether the host knows that a calculation is running.
    is_busy: bool,
    /// The height of the page in the last frame.
    page_height: f32,
    /// The field that the keyboard writes into.
    typing: Option<egui::output::IMEOutput>,
    /// How high the news in the footer were.
    news_height: f32,
    /// The settings with a name, and the window for them.
    saved: SavedSettings,
    saved_page: SavedPage,
    tool_card: ToolCard,
    /// What the host has already stored.
    stored: Stored,
    /// The language, if the user chose one.
    language: Option<Language>,
    /// Whether a newer version waits, and the user has not closed the notice.
    is_outdated: bool,
    /// Whether the host asks before the page goes, because there is work to lose.
    is_guarded: bool,
}

/// What is stored as soon as it changes, because the page may be gone a moment later.
#[derive(Default, PartialEq)]
struct Stored {
    settings: Settings,
    saved: SavedSettings,
    tools: ToolLibrary,
    choice: Choice,
    language: Option<Language>,
    /// Whether the warnings and the notes of a result are visible.
    shown: Option<[bool; 2]>,
    /// Whether overhangs have their colours.
    has_overhangs: Option<bool>,
}

/// Who wants to use a tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Asker {
    /// The assistant of the browser.
    Browser(RequestId),
    /// Claude in the chat.
    Chat,
}

impl SlicerinApp {
    /// Creates the app. The host sends its messages to `inbox`. Without a graphics card there
    /// is no picture of the scene, but everything else works.
    pub fn new(
        context: &egui::Context,
        graphics: Option<&RenderState>,
        settings: Settings,
        mut host: Box<dyn Host>,
        inbox: Receiver<Message>,
    ) -> Self {
        theme::apply(context);
        let preferred = host.language();
        let preferred = preferred.and_then(|tag| Language::from_tag(&tag));
        let language = preferred.unwrap_or_default();
        language.select();
        host.use_language(language);
        let icon = image::load_from_memory(ICON).ok().map(|icon| {
            let icon = icon.into_rgba8();
            let size = [icon.width() as usize, icon.height() as usize];
            let image = egui::ColorImage::from_rgba_unmultiplied(size, &icon);
            context.load_texture("icon", image, egui::TextureOptions::LINEAR)
        });
        Self {
            studio: Studio::new(settings),
            host,
            inbox,
            view: View::new(graphics),
            icon,
            page: Page::default(),
            editor: Editor::new(),
            model_page: ModelPage::default(),
            result_page: ResultPage::default(),
            announced: Status::default(),
            is_assisted: false,
            waiting: None,
            is_asking: false,
            chat: Chat::default(),
            chat_page: ChatPage::default(),
            is_chat_open: false,
            is_touched: false,
            is_busy: false,
            page_height: 0.0,
            typing: None,
            news_height: 0.0,
            saved: SavedSettings::default(),
            saved_page: SavedPage::default(),
            tool_card: ToolCard::default(),
            stored: Stored::default(),
            language: None,
            is_outdated: false,
            is_guarded: false,
        }
    }

    /// Creates the app inside `eframe`, with the settings of the last visit.
    pub fn with_context(
        context: &eframe::CreationContext,
        make_host: impl FnOnce(Outbox) -> Box<dyn Host>,
    ) -> Self {
        let settings = context.storage.and_then(|storage| {
            // Settings of another version may not fit any more.
            serde_json::from_str(&storage.get_string(SETTINGS_KEY)?).ok()
        });
        let (outbox, inbox) = Outbox::new(context.egui_ctx.clone());
        let mut app = Self::new(
            &context.egui_ctx,
            context.wgpu_render_state.as_ref(),
            settings.unwrap_or_default(),
            make_host(outbox),
            inbox,
        );
        let read = |key| context.storage.and_then(|storage| storage.get_string(key));
        let saved = read(SAVED_KEY).and_then(|text| serde_json::from_str(&text).ok());
        app.saved = saved.unwrap_or_default();
        if let Some(tools) = read(TOOLS_KEY).and_then(|text| serde_json::from_str(&text).ok()) {
            app.studio.recall_tools(tools);
        }
        if let Some(language) = read(LANGUAGE_KEY).and_then(|tag| Language::from_tag(&tag)) {
            app.choose_language(language);
        }
        if let Some(rate) = read(BAUD_RATE_KEY).and_then(|text| text.parse().ok()) {
            app.result_page.printer.use_baud_rate(rate);
        }
        if let Some(shown) = read(SHOWN_KEY).and_then(|text| serde_json::from_str(&text).ok()) {
            app.result_page.recall_shown(shown);
        }
        if let Some(has) = read(OVERHANGS_KEY).and_then(|text| text.parse().ok()) {
            app.view.has_overhangs = has;
        }
        let key = read(KEY_KEY).filter(|key| !key.is_empty());
        let server = read(SERVER_KEY).and_then(|text| serde_json::from_str(&text).ok());
        let choice = read(ACCESS_KEY).and_then(|text| serde_json::from_str(&text).ok());
        // Earlier versions only kept the access that was in use.
        let choice = choice.unwrap_or_else(|| Choice {
            service: match (&server, &key) {
                (Some(_), _) => Some(Service::Server),
                (None, Some(_)) => Some(Service::Claude),
                (None, None) => None,
            },
            ..Choice::default()
        });
        if let Some(access) = app.chat_page.recall(choice, key, server) {
            app.chat.connect(access);
        }
        app
    }

    /// Uses this language, now and in the next visits.
    fn choose_language(&mut self, language: Language) {
        self.language = Some(language);
        language.select();
        self.host.use_language(language);
    }

    /// Whether something would be lost with the page.
    fn has_work(&self) -> bool {
        self.studio.part().is_some()
            || !self.studio.photos().is_empty()
            || !self.chat.entries().is_empty()
            || self.result_page.printer.is_working()
    }

    fn guard(&mut self, has_work: bool) {
        if self.is_guarded != has_work {
            self.is_guarded = has_work;
            self.host.guard(has_work);
        }
    }

    /// Draws the whole interface.
    pub fn show(&mut self, ui: &mut Ui) {
        self.work_for_chat(ui);
        self.receive(ui);
        self.follow_printer(ui);
        self.call_claude();
        self.use_shortcuts(ui);
        self.guard(self.has_work());
        let room = Room::choose(ui.ctx(), ui.available_size(), self.typing.is_some());
        self.adapt(ui, room);
        egui::Panel::top("header")
            .frame(theme::bar_in(room))
            .show(ui, |ui| {
                ui::landmark(ui, egui::Role::Banner, &tr("Program"));
                if room == Room::Wide {
                    self.header(ui);
                } else {
                    self.small_header(ui, room);
                }
            });
        // A new page would end the print.
        if self.is_outdated && !self.result_page.printer.is_working() {
            let frame = theme::bar_in(room).fill(theme::ACCENT_SOFT);
            egui::Panel::top("update").frame(frame).show(ui, |ui| {
                ui::landmark(ui, egui::Role::Region, &tr("New version"));
                self.offer_update(ui);
            });
        }
        if room == Room::Upright {
            // Below, where the thumb is.
            egui::Panel::bottom("steps")
                .frame(theme::bar_in(room).inner_margin(egui::Margin::symmetric(4, 4)))
                .show(ui, |ui| self.tabs(ui));
        }
        egui::Panel::bottom("footer")
            .frame(theme::bar_in(room))
            .show(ui, |ui| {
                ui::landmark(ui, egui::Role::ContentInfo, &tr("Latest news"));
                self.footer(ui, room);
            });
        let has_room = room == Room::Wide && ui.available_width() >= WIDE;
        if self.is_chat_open && has_room {
            egui::Panel::right("chat")
                .exact_size(370.0)
                .resizable(false)
                .frame(egui::Frame::new().fill(theme::BACKGROUND).inner_margin(12))
                .show(ui, |ui| {
                    ui::landmark(ui, egui::Role::Complementary, &tr("Chat"));
                    self.show_chat(ui);
                });
        }
        let is_chat = self.is_chat_open && !has_room;
        let frame = egui::Frame::new().fill(theme::BACKGROUND).inner_margin(12);
        let share = self.share_of_page(room, is_chat);
        if share >= 1.0 {
            egui::CentralPanel::no_frame()
                .frame(frame)
                .show(ui, |ui| self.main(ui, is_chat));
        } else {
            let page = if room == Room::Upright {
                egui::Panel::bottom("page below").exact_size(ui.available_height() * share)
            } else {
                egui::Panel::left("page").exact_size(380.0_f32.min(ui.available_width() * share))
            };
            page.resizable(false)
                .frame(frame)
                .show(ui, |ui| self.main(ui, is_chat));
            egui::CentralPanel::no_frame().show(ui, |ui| {
                ui::landmark(ui, egui::Role::Region, &tr("Scene"));
                self.scene(ui, room);
            });
        }
        self.show_saved(ui);
        self.keep_keyboard(ui);
        self.look_at_photos(ui);
        if let Some(job) = self.studio.take_job() {
            // It takes the place of what the assistant wanted to know about the old document.
            if self.studio.is_run_of_user() && self.is_asking {
                self.answer_waiting(Err("the user changed the document meanwhile".to_owned()));
            }
            self.host.start(job);
        }
        self.announce();
    }

    /// Asks for the keyboard of a phone as long as a field has the focus. `egui` only does so while the field is on the
    /// screen, but the page becomes smaller when the keyboard opens and the field may leave it for a moment. The browser
    /// would then close the keyboard at once.
    fn keep_keyboard(&mut self, ui: &Ui) {
        let is_typing = ui.ctx().text_edit_focused();
        let typing = self.typing.filter(|_| is_typing);
        self.typing = ui.ctx().output_mut(|output| {
            output.ime = output.ime.or(typing);
            output.ime
        });
    }

    /// Tells the user what the printer does, once.
    fn follow_printer(&mut self, ui: &Ui) {
        self.result_page.printer.is_possible = self.host.can_print();
        match self.result_page.printer.news() {
            Some(Ok(text)) => self.studio.say(text),
            Some(Err(text)) => self.studio.complain(text),
            None => {}
        }
        self.result_page.follow_printer(ui, self.studio.result());
    }

    /// Sends the result to the printer.
    fn print(&mut self) {
        let is_current = self.studio.is_result_current();
        let Some(sliced) = self.studio.result().filter(|_| is_current) else {
            return self.studio.complain("Slice the parts first.");
        };
        if let Some(problem) = &sliced.summary.problem {
            let problem = problem.clone();
            return self.studio.complain(problem);
        }
        if !self.result_page.printer.fits(self.studio.settings()) {
            let text = "Another kind of machine is connected. Disconnect it first.";
            return self.studio.complain(text);
        }
        match self.result_page.printer.print(sliced) {
            Ok(()) => self.host.wake_printer(),
            Err(error) => self.studio.complain(error.to_string()),
        }
    }

    /// Turns the camera of the page on or off.
    fn film(&mut self, is_on: bool) {
        self.host.film(is_on);
        self.studio.photos_mut().film(is_on);
        self.model_page.forget_film();
    }

    /// Looks at new photos, and at what the camera shows.
    fn look_at_photos(&mut self, ui: &Ui) {
        /// Longest side of the picture on the screen, and of the one that is looked at, in pixels.
        const SHOWN: u32 = 640;
        const LOOKED_AT: u32 = 1120;
        /// Time between two pictures.
        const PAUSE: std::time::Duration = std::time::Duration::from_millis(60);
        if let Some(job) = self.studio.photos_mut().next_job() {
            self.host.look(job);
        }
        if !self.studio.photos().is_filming() {
            return;
        }
        let is_visible = self.page == Page::Model && self.studio.is_free();
        if !is_visible {
            return self.film(false);
        }
        if self.studio.photos_mut().take_wish() {
            self.host.shoot();
        }
        if let Some(frame) = self.host.frame(SHOWN) {
            self.model_page.show_film(ui.ctx(), &frame);
        }
        if self.studio.photos().wants_frame()
            && let Some(frame) = self.host.frame(LOOKED_AT)
        {
            let job = self.studio.photos_mut().look_at(&frame);
            self.host.look(job);
        }
        ui.ctx().request_repaint_after(PAUSE);
    }

    /// Uses sizes for fingers on small screens and on those that are touched.
    fn adapt(&mut self, ui: &mut Ui, room: Room) {
        let is_touched = room != Room::Wide || self.host.has_camera();
        if self.is_touched != is_touched {
            self.is_touched = is_touched;
            theme::fit_fingers(ui.ctx(), is_touched);
            // This frame has already begun with the other sizes.
            ui.set_style(ui.ctx().global_style());
        }
        let is_busy = self.studio.progress().is_some()
            || self.studio.photos().is_filming()
            || self.result_page.printer.is_working();
        if self.is_busy != is_busy {
            self.is_busy = is_busy;
            self.host.keep_awake(is_busy);
        }
    }

    /// The part of the space that belongs to the page, next to the scene. On a small screen the
    /// scene only appears where it helps.
    fn share_of_page(&self, room: Room, is_chat: bool) -> f32 {
        let shows_scene = !is_chat
            && match self.page {
                Page::Model => self.studio.part().is_some() && !self.studio.photos().is_filming(),
                Page::Result => self.studio.result().is_some() || self.studio.part().is_some(),
                Page::Machine | Page::Material | Page::Process => false,
            };
        match room {
            Room::Wide => 1.0 / 1.5,
            _ if !shows_scene => 1.0,
            Room::Low => 0.45,
            // The controls of the layers need space above it.
            Room::Upright if self.page == Page::Result && self.studio.result().is_some() => 0.36,
            Room::Upright => 0.55,
        }
    }

    /// The page or, if there is no room next to it, the chat.
    fn main(&mut self, ui: &mut Ui, is_chat: bool) {
        let profile = self.studio.settings().profile;
        let title = if is_chat {
            "Chat"
        } else {
            self.page.title(profile)
        };
        ui::landmark(ui, egui::Role::Main, &tr(title));
        if is_chat {
            return self.show_chat(ui);
        }
        let height = ui.available_height();
        // The keyboard of a phone leaves less space, and must not hide the field.
        let is_smaller = height < self.page_height;
        self.page_height = height;
        theme::scroll(ui)
            .id_salt(self.page.title(Profile::Printer))
            .show(ui, |ui| {
                self.page(ui);
                let focused = ui.memory(|memory| memory.focused()).filter(|_| is_smaller);
                if let Some(field) = focused.and_then(|id| ui.ctx().read_response(id)) {
                    ui.scroll_to_rect(field.rect, Some(egui::Align::Center));
                }
            });
    }

    fn receive(&mut self, ui: &Ui) {
        while let Ok(message) = self.inbox.try_recv() {
            match message {
                Message::Opened(files) => {
                    let before = self.latest();
                    let photos = self.studio.photos().len();
                    self.studio.open(files);
                    self.show_new_parts(before);
                    if self.studio.photos().len() > photos {
                        // It has the button that uses them.
                        self.page = Page::Model;
                    }
                }
                Message::Shot(photo) => {
                    self.studio.collect_shot(photo);
                }
                Message::NoFilm(reason) => {
                    self.film(false);
                    self.studio.complain(reason);
                }
                Message::Job(run, event) if self.studio.photos().is_run(run) => {
                    self.studio.hear_photo(run, event);
                }
                Message::Job(run, JobEvent::Scanned(surface)) => {
                    let before = self.latest();
                    if let Some(answer) = self.studio.resume(run, &surface) {
                        self.answer_waiting(answer);
                    }
                    self.show_new_parts(before);
                }
                Message::Job(run, event) => {
                    // An export has nothing to do with an assistant.
                    if self.studio.is_running(run) && !self.studio.is_exporting() {
                        match &event {
                            JobEvent::Progress(_) | JobEvent::Scanned(_) => {}
                            JobEvent::Answered(value) => self.answer_waiting(Ok(value.clone())),
                            JobEvent::Failed(error) => {
                                if !self.studio.is_run_of_user() {
                                    self.answer_waiting(Err(error.clone()));
                                }
                            }
                            JobEvent::Done(sliced) => {
                                let summary = serde_json::to_value(&sliced.summary);
                                self.answer_waiting(match &sliced.summary.problem {
                                    Some(problem) => Err(problem.clone()),
                                    None => summary.map_err(|error| error.to_string()),
                                });
                            }
                        }
                    }
                    if self.studio.listen(run, event)
                        && let Some(sliced) = self.studio.result()
                    {
                        self.result_page.reset(sliced);
                        self.page = Page::Result;
                    }
                }
                Message::Failed(error) => self.studio.complain(error),
                Message::Asked { id, tool, request } => {
                    self.assist(Asker::Browser(id), &tool, request);
                }
                Message::Claude(id, heard) => self.chat.hear(id, heard),
                Message::Updated => {
                    self.is_outdated = true;
                    self.host
                        .announce(&tr("A new version of Slicerin is ready."));
                }
                Message::Withdrawn(id) => {
                    if self.waiting == Some(Asker::Browser(id)) {
                        self.waiting = None;
                        self.perform(Request::Cancel);
                    }
                }
            }
        }
        if let Some(answer) = self.studio.take_answer() {
            self.answer_waiting(answer);
        }
        if let Some((name, content)) = self.studio.take_exported() {
            self.host.save_file(&name, &content);
        }
        let dropped = ui.input_mut(|input| std::mem::take(&mut input.raw.dropped_files));
        if !dropped.is_empty() {
            self.host.read_dropped(dropped);
        }
    }

    /// Says that there is a newer version, and what a reload costs.
    fn offer_update(&mut self, ui: &mut Ui) {
        let title = tr("A new version of Slicerin is ready.");
        ui.label(RichText::new(title).strong().color(theme::ACCENT_STRONG));
        let has_work = self.has_work();
        let text = if has_work {
            "Reload the page to use it. The parts, photos, layers and the chat on this page will be lost: \
             save your work first. Your settings are kept."
        } else {
            "Reload the page to use it. Your settings are kept."
        };
        ui.add(egui::Label::new(tr(text)).wrap());
        ui.horizontal_wrapped(|ui| {
            if self.studio.part().is_some() {
                if ui.button(tr("Save job")).clicked() {
                    self.perform(Request::SaveJob);
                }
                let all = slicerin_engine::ModelFormat::ThreeMf;
                if ui.button(tr("Save parts (3MF)")).clicked()
                    && let Some((name, content)) = self.studio.export(None, all)
                {
                    self.host.save_file(&name, &content);
                }
            }
            let text = tr(if has_work {
                "Reload and lose changes"
            } else {
                "Reload"
            });
            if ui.add(theme::primary(&text)).clicked() {
                // The user has just decided it.
                self.guard(false);
                self.host.reload();
            }
            if ui.button(tr("Later")).clicked() {
                self.is_outdated = false;
            }
        });
    }

    /// The window with the settings of the user.
    fn show_saved(&mut self, ui: &Ui) {
        if let Some(name) = self.studio.take_settings_name() {
            self.saved.use_name(None);
            self.saved_page.propose(name);
        }
        let request = self.saved_page.show(ui, &mut self.saved, &mut self.studio);
        match request {
            Some(SavedRequest::Import) => self.host.choose_settings(),
            Some(SavedRequest::Export(name, content)) => self.host.save_file(&name, &content),
            None => {}
        }
    }

    /// The newest part on the bed.
    fn latest(&self) -> Option<ObjectId> {
        let parts = self.studio.parts().iter();
        parts.map(|part| part.summary.object).max()
    }

    /// Shows the parts, if there is one that is newer than `before`.
    fn show_new_parts(&mut self, before: Option<ObjectId>) {
        let after = self.latest();
        if after > before {
            self.page = Page::Model;
            self.view.fit(&self.studio);
        }
    }

    /// Does what an AI asks for, if the user lets it.
    fn assist(&mut self, asker: Asker, tool: &str, request: serde_json::Value) {
        let refuse = |reason: &str| Err(reason.to_owned());
        let tools = match asker {
            Asker::Browser(_) => assistant::tools(),
            Asker::Chat => assistant::chat_tools(),
        };
        let is_offered = tools.iter().any(|offered| offered.name == tool);
        let is_slow = tool == assistant::SLICE || assistant::is_slow(tool);
        let answer = if asker != Asker::Chat && !self.is_assisted {
            refuse("the user does not let the assistant use this page")
        } else if !is_offered {
            refuse("there is no such tool")
        } else if !is_slow {
            let before = self.latest();
            let answer = self.studio.assist(tool, request);
            // The user sees the dimensions of the new part.
            if let Some(newest) = self.latest().filter(|newest| Some(*newest) > before) {
                self.studio.select(newest);
            }
            self.show_new_parts(before);
            match answer {
                Some(answer) => answer,
                None => {
                    self.waiting = Some(asker);
                    return;
                }
            }
        } else if self.studio.progress().is_some() {
            refuse("another calculation is running; try again later")
        } else {
            let name = tool.to_owned();
            let job = if tool != assistant::SLICE {
                self.studio.investigate(Question { name, request })
            } else if let Some(reason) = self.studio.obstacle() {
                return self.answer(asker, refuse(reason));
            } else {
                self.studio.start()
            };
            match job {
                Some(job) => {
                    self.waiting = Some(asker);
                    self.is_asking = true;
                    return self.host.start(job);
                }
                None => refuse("the document cannot be used now"),
            }
        };
        self.answer(asker, answer);
    }

    /// Answers someone who used a tool.
    fn answer(&mut self, asker: Asker, answer: Answer) {
        match asker {
            Asker::Browser(id) => self.host.answer(id, answer),
            Asker::Chat => self.chat.answer(answer),
        }
    }

    /// Answers whoever waits for the current run, if there is someone.
    fn answer_waiting(&mut self, answer: Answer) {
        self.is_asking = false;
        if let Some(asker) = self.waiting.take() {
            self.answer(asker, answer);
        }
    }

    /// Uses the next tool for the chat, one per frame, so that the user sees each step.
    fn work_for_chat(&mut self, ui: &Ui) {
        let studio = &mut self.studio;
        self.chat.may_undo = studio.is_last_change_assisted();
        let mut recipe_of = |object| studio.recipe_of(object);
        if let Some(tool) = self.chat.take_tool_with(&mut recipe_of) {
            self.assist(Asker::Chat, &tool.name, tool.request);
            ui.ctx().request_repaint();
        }
    }

    /// Makes the call that the chat needs, if there is one.
    fn call_claude(&mut self) {
        if let Some(call) = self.chat.take_call() {
            self.host.call_claude(call);
        }
    }

    fn show_chat(&mut self, ui: &mut Ui) {
        let has_sign_in = self.host.has_sign_in();
        let Some(request) = self.chat_page.show(ui, &self.chat, has_sign_in) else {
            return;
        };
        match request {
            ChatRequest::Connect(access) => self.chat.connect(access),
            ChatRequest::Say(text) => {
                let parts = self.studio.parts().iter();
                let parts = parts.map(|part| &part.summary);
                let objects: Vec<_> = parts
                    .map(|part| (part.object.0, part.name.as_str()))
                    .collect();
                self.chat.say_about(&text, &objects);
            }
            ChatRequest::Retry => self.chat.retry(),
            ChatRequest::Stop | ChatRequest::Clear | ChatRequest::Disconnect => {
                self.host.stop_claude();
                self.chat.stop();
                // After the chat stopped, so that it does not take the answer.
                if self.waiting == Some(Asker::Chat) {
                    self.perform(Request::Cancel);
                }
                match request {
                    ChatRequest::Clear => self.chat.clear(),
                    ChatRequest::Disconnect => self.chat.disconnect(),
                    _ => {}
                }
            }
        }
        ui.ctx().request_repaint();
    }

    fn use_shortcuts(&mut self, ui: &Ui) {
        let pressed = |shortcut| ui.input_mut(|input| input.consume_shortcut(&shortcut));
        if pressed(OPEN) {
            self.host.choose_files();
        }
        if self.host.has_accessible_version() && pressed(LEAVE) {
            self.host.leave_canvas();
        }
        if pressed(SLICE) {
            self.perform(Request::Slice);
        }
        let is_running = self.studio.progress().is_some();
        if is_running && pressed(KeyboardShortcut::new(Modifiers::NONE, Key::Escape)) {
            self.perform(Request::Cancel);
        }
        // Enter also says that the tool is not wanted any more, unless it presses a control.
        let is_left = (self.view.is_choosing_face || self.view.is_supporting) && {
            let has_focus = ui.memory(|memory| memory.focused().is_some());
            pressed(KeyboardShortcut::new(Modifiers::NONE, Key::Escape))
                || !has_focus && pressed(KeyboardShortcut::new(Modifiers::NONE, Key::Enter))
        };
        if is_left {
            self.view.is_choosing_face = false;
            self.view.is_supporting = false;
        }
        let is_detail = self.view.cutting.is_some()
            || self.view.picking.is_some()
            || self.studio.selection().is_some();
        if is_detail && pressed(KeyboardShortcut::new(Modifiers::NONE, Key::Escape)) {
            // Back to the whole part.
            self.view.pick(None);
            self.studio.clear_selection();
        }
        if pressed(SAVE) {
            self.perform(Request::SaveGcode);
        }
        // Inside a field, these belong to its text. Redo goes first, because it is the longer one.
        if !ui.ctx().text_edit_focused() {
            if pressed(REDO) {
                self.studio.redo();
            }
            if pressed(UNDO) {
                self.studio.undo();
            }
        }
    }

    /// How far this version is for the machine that is chosen.
    fn stage(&self) -> &'static Stage {
        Stage::of(self.studio.settings().profile)
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            if let Some(icon) = &self.icon {
                let size = egui::vec2(38.0, 38.0);
                ui.add(egui::Image::new((icon.id(), size)));
            }
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(RichText::new(tr("Slicerin")).size(17.0).strong());
                    let stage = self.stage();
                    theme::badge(ui, &tr(stage.name), stage.color).on_hover_text(tr(stage.caution));
                });
                ui.label(RichText::new(tr(VERSION)).small().color(theme::MUTED));
            });
            ui.add_space(8.0);
            self.tools(ui);
            self.language(ui);
            self.chat_button(ui);
            self.install_button(ui);
        });
        self.steps(ui);
    }

    /// The header of a small screen: one row, with a menu for what is needed less often.
    fn small_header(&mut self, ui: &mut Ui, room: Room) {
        ui.horizontal(|ui| {
            if let Some(icon) = &self.icon {
                ui.add(egui::Image::new((icon.id(), egui::vec2(28.0, 28.0))));
            }
            if room == Room::Low {
                self.steps(ui);
            } else {
                ui.label(RichText::new(tr("Slicerin")).size(17.0).strong());
                let stage = self.stage();
                theme::badge(ui, &tr(stage.name), stage.color);
            }
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(layout, |ui| {
                let menu = ui.button(tr("Menu"));
                egui::Popup::from_toggle_button_response(&menu)
                    .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside)
                    .align(egui::RectAlign::BOTTOM_END)
                    .width(280.0)
                    .show(|ui| {
                        let height = ui.ctx().content_rect().height() - 90.0;
                        theme::scroll(ui)
                            .max_height(height)
                            .min_scrolled_height(height)
                            .show(ui, |ui| self.menu(ui));
                    });
                self.chat_button(ui);
            });
        });
    }

    /// What the wide header shows at once.
    fn menu(&mut self, ui: &mut Ui) {
        self.tools(ui);
        ui.label(RichText::new(tr("Language:")).color(theme::MUTED));
        ui.horizontal(|ui| {
            for language in Language::ALL {
                let button = theme::choice(language.name(), language == Language::current());
                if ui.add(button).clicked() {
                    self.choose_language(language);
                    ui.close();
                }
            }
        });
        self.install_button(ui);
        ui.separator();
        ui.label(RichText::new(tr(VERSION)).small().color(theme::MUTED));
        let caution = RichText::new(tr(self.stage().caution))
            .small()
            .color(theme::MUTED);
        ui.add(egui::Label::new(caution).wrap());
    }

    fn tools(&mut self, ui: &mut Ui) {
        let open = ui.button(tr("Open settings…"));
        let help = tr("Uses the settings of a .json file, such as one that you exported");
        if open.on_hover_text(help).clicked() {
            self.host.choose_settings();
            ui.close();
        }
        let (undoable, redoable) = self.studio.history();
        let undo = ui.add_enabled(undoable > 0, egui::Button::new(tr("Undo")));
        if undo.clicked() {
            self.studio.undo();
        }
        let redo = ui.add_enabled(redoable > 0, egui::Button::new(tr("Redo")));
        if redo.clicked() {
            self.studio.redo();
        }
        let settings = ui.button(tr("Settings"));
        let help = tr("Save, load and export your settings");
        if settings.on_hover_text(help).clicked() {
            self.saved_page.is_open = true;
            ui.close();
        }
        if self.host.has_assistant() {
            let toggle = ui.checkbox(&mut self.is_assisted, tr("Assistant"));
            let toggle = toggle.on_hover_text(tr(
                "Lets the AI assistant of your browser see and change this document. What it \
                 sees may leave your computer. You can undo its changes.",
            ));
            if toggle.changed() {
                let tools = self.is_assisted.then(assistant::tools);
                self.host.offer(&tools.unwrap_or_default());
                if !self.is_assisted && self.waiting.is_some() {
                    self.perform(Request::Cancel);
                }
                self.studio.say(if self.is_assisted {
                    "The assistant of your browser can use this page now."
                } else {
                    "The assistant cannot use this page any more."
                });
            }
        }
    }

    fn language(&mut self, ui: &mut Ui) {
        let mut language = Language::current();
        let label = ui.label(tr("Language:"));
        let choice = egui::ComboBox::from_id_salt("language")
            .width(84.0)
            .selected_text(language.name());
        let choice = choice.show_ui(ui, |ui| {
            for other in Language::ALL {
                let option = ui.selectable_value(&mut language, other, other.name());
                if option.clicked() {
                    // Only the pointer closes it by itself.
                    ui.close();
                }
            }
        });
        choice.response.labelled_by(label.id);
        if language != Language::current() {
            self.choose_language(language);
        }
    }

    fn chat_button(&mut self, ui: &mut Ui) {
        let chat = ui.add(theme::choice(&tr("Chat"), self.is_chat_open));
        if chat
            .on_hover_text(tr("Claude makes and changes parts for you"))
            .clicked()
        {
            self.is_chat_open = !self.is_chat_open;
        }
    }

    fn install_button(&mut self, ui: &mut Ui) {
        if self.host.can_install() {
            let install = ui.button(tr("Install app"));
            let help = tr("Opens Slicerin in its own window, also without a network");
            if install.on_hover_text(help).clicked() {
                self.host.install();
            }
        }
    }

    /// Goes to a page. On a small screen it takes the place of the chat.
    fn go_to(&mut self, page: Page, hides_chat: bool) {
        self.page = page;
        self.is_chat_open &= !hides_chat;
    }

    fn is_done(&mut self, page: Page) -> bool {
        let has_part = self.studio.part().is_some();
        match page {
            Page::Model => has_part,
            Page::Result => self.studio.is_result_current(),
            _ => has_part && self.studio.problems().is_empty(),
        }
    }

    fn steps(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            ui::landmark(ui, egui::Role::Navigation, &tr("Steps"));
            for (index, page) in Page::ALL.into_iter().enumerate() {
                let title = page.title(self.studio.settings().profile);
                if ui::step(ui, index + 1, title, self.page == page, self.is_done(page)) {
                    self.go_to(page, Room::current(ui.ctx()) != Room::Wide);
                }
            }
        });
    }

    /// The steps of a phone, all of the same width.
    fn tabs(&mut self, ui: &mut Ui) {
        ui::landmark(ui, egui::Role::Navigation, &tr("Steps"));
        ui.spacing_mut().item_spacing.x = 0.0;
        ui.horizontal(|ui| {
            let width = ui.available_width() / Page::ALL.len() as f32;
            for (index, page) in Page::ALL.into_iter().enumerate() {
                let is_current = self.page == page && !self.is_chat_open;
                let is_done = self.is_done(page);
                let title = page.title(self.studio.settings().profile);
                if ui::tab(ui, width, index + 1, title, is_current, is_done) {
                    self.go_to(page, true);
                }
            }
        });
    }

    fn footer(&mut self, ui: &mut Ui, room: Room) {
        if let Some(request) = self.result_page.printer.brakes(ui) {
            self.perform(request);
        }
        // While something is calculated the news may change with each tool of an assistant. The footer
        // does not get lower meanwhile, or the page and the scene would jump up and down.
        let is_working = self.studio.progress().is_some() || self.chat.is_busy();
        if !is_working {
            self.news_height = 0.0;
        }
        let news = ui.vertical(|ui| {
            ui.set_min_height(self.news_height);
            self.news(ui);
        });
        self.news_height = news.response.rect.height();
        if room != Room::Wide {
            return; // The menu has the rest.
        }
        let caution = RichText::new(tr(self.stage().caution))
            .small()
            .color(theme::MUTED);
        ui.add(egui::Label::new(caution).wrap());
    }

    /// The latest news and, beside them, how far a calculation is.
    fn news(&mut self, ui: &mut Ui) {
        // The page with the result has a larger bar for a new one.
        let has_bar = self.page == Page::Result && self.studio.slicing_progress().is_some();
        let progress = self.studio.progress().filter(|_| !has_bar);
        let Status { text, is_error } = self.studio.status().clone();
        // As high as its buttons, also when there are none.
        let height = ui.spacing().interact_size.y;
        let color = if is_error { theme::ERROR } else { theme::TEXT };
        let text = tr(&text);
        let Some(progress) = progress else {
            if is_error {
                return self.explain(ui, &text);
            }
            let label = egui::Label::new(RichText::new(&text).color(color)).selectable(true);
            ui.horizontal_wrapped(|ui| {
                ui.set_min_height(height);
                ui.add(label.wrap());
            });
            return;
        };
        let label = egui::Label::new(RichText::new(&text).color(color)).selectable(true);
        ui.horizontal(|ui| {
            ui.set_min_height(height);
            if ui.button(tr("Cancel")).clicked() {
                self.perform(Request::Cancel);
            }
            let width = (0.3 * ui.available_width()).min(200.0);
            let bar = egui::ProgressBar::new(progress as f32).show_percentage();
            ui.add(bar.desired_width(width));
            ui.add(label.truncate());
        });
    }

    /// An error, to look it up or to ask someone about it. What can be done with it is in the same box.
    fn explain(&mut self, ui: &mut Ui, text: &str) {
        /// With less space than this, the buttons are below the text.
        const BESIDE: f32 = 560.0;
        let has_failure = self.studio.has_failure();
        let is_beside = !has_failure || ui.available_width() >= BESIDE;
        let label = RichText::new(text).color(theme::ERROR);
        let label = egui::Label::new(label).selectable(true).wrap();
        let mut is_exported = false;
        let mut buttons = |ui: &mut Ui| {
            let help = tr("Copies the message, to paste it somewhere else");
            if ui::copy_button(ui).on_hover_text(help).clicked() {
                ui.ctx().copy_text(text.to_owned());
            }
            if has_failure {
                let help = "Saves a ZIP file with the settings and the smallest piece of the parts that still fails, \
                            to report the problem";
                let export = ui.button(tr("Export for diagnostics"));
                is_exported = export.on_hover_text(tr(help)).clicked();
            }
        };
        let frame = egui::Frame::new()
            .fill(theme::INPUT)
            .stroke(egui::Stroke::new(1.0, theme::ERROR))
            .corner_radius(8.0)
            .inner_margin(egui::Margin::symmetric(10, 6));
        frame.show(ui, |ui| {
            let to_left = egui::Layout::right_to_left(egui::Align::Center);
            if is_beside {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    buttons(ui);
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| ui.add(label));
                });
            } else {
                ui.add(label);
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), ui.spacing().interact_size.y),
                    to_left,
                    buttons,
                );
            }
        });
        if is_exported {
            self.studio.export_failure();
        }
    }

    fn page(&mut self, ui: &mut Ui) {
        match self.page {
            Page::Model => {
                let cameras = Cameras {
                    has_app: self.host.has_camera(),
                    can_film: self.host.can_film(),
                };
                let request = self
                    .model_page
                    .show(ui, &mut self.studio, &mut self.view, cameras);
                match request {
                    Some(ModelRequest::Open) => self.host.choose_files(),
                    Some(ModelRequest::TakePhoto) => self.host.take_photo(),
                    Some(ModelRequest::Film(is_on)) => self.film(is_on),
                    Some(ModelRequest::ChoosePhotos) => self.host.choose_photos(),
                    Some(ModelRequest::SavePhotos) => {
                        self.host.save_photos(&self.studio.photos().files());
                    }
                    Some(ModelRequest::Save(name, content)) => {
                        self.host.save_file(&name, &content);
                    }
                    None => {}
                }
                return;
            }
            Page::Result => {
                let room = Room::current(ui.ctx());
                if let Some(request) = self.result_page.show(ui, &mut self.studio, room) {
                    self.perform(request);
                }
                return;
            }
            Page::Machine => ui::choose_profile(ui, &mut self.studio),
            Page::Material | Page::Process => {}
        }
        if self.editor.show(ui, self.page, &mut self.studio) {
            self.studio.commit_draft();
        }
        if self.page == Page::Material && self.studio.settings().profile == Profile::Mill {
            self.tool_card.show(ui, &mut self.studio);
        }
    }

    fn perform(&mut self, request: Request) {
        match request {
            Request::Slice => match self.studio.obstacle() {
                Some(reason) => self.studio.complain(reason),
                None => {
                    self.answer_waiting(Err("the user started another calculation".to_owned()));
                    if let Some(job) = self.studio.start() {
                        self.page = Page::Result;
                        self.host.start(job);
                    }
                }
            },
            Request::Cancel => {
                self.answer_waiting(Err("the user cancelled the calculation".to_owned()));
                self.host.cancel();
                self.studio.cancel();
            }
            Request::Discard => {
                self.studio.discard_result();
                // It may have been near a warning.
                self.view.fit(&self.studio);
            }
            Request::SaveGcode => {
                let is_current = self.studio.is_result_current();
                match self.studio.result().filter(|_| is_current) {
                    Some(sliced) if sliced.summary.problem.is_some() => {
                        let problem = sliced.summary.problem.clone().unwrap_or_default();
                        self.studio.complain(problem);
                    }
                    Some(sliced) => {
                        let name = format!("{}.gcode", self.studio.base_name());
                        self.host.save_file(&name, &sliced.gcode);
                    }
                    None => self.studio.complain("Slice the parts first."),
                }
            }
            Request::ConnectPrinter => {
                let (printer, baud_rate) = self.result_page.printer.connect();
                self.host.connect_printer(printer, baud_rate);
            }
            Request::Print => self.print(),
            Request::UseFirmware => {
                let corrected = self.result_page.printer.corrected(self.studio.settings());
                if let Some(settings) = corrected {
                    self.studio.use_settings(settings);
                }
            }
            Request::WakePrinter => self.host.wake_printer(),
            Request::SaveJob => {
                let job = self.studio.job_file();
                let text = job.and_then(|job| serde_json::to_vec_pretty(&job).ok());
                if let Some(text) = text {
                    let name = format!("{}.json", self.studio.base_name());
                    self.host.save_file(&name, &text);
                }
            }
        }
    }

    fn scene(&mut self, ui: &mut Ui, room: Room) {
        let sliced = self.studio.result().filter(|_| self.page == Page::Result);
        let sliced = sliced.map(Arc::clone);
        if let Some(sliced) = &sliced {
            egui::Panel::bottom("layers")
                .frame(theme::bar_in(room))
                .show(ui, |ui| self.result_page.navigate(ui, sliced, room));
        }
        let options = sliced
            .as_ref()
            .map(|sliced| self.result_page.visible(sliced));
        let layers = sliced.as_ref().zip(options);
        let marks = sliced
            .as_ref()
            .map(|sliced| self.result_page.marks(sliced))
            .unwrap_or_default();
        let layers = layers.map(|(sliced, options)| Layers {
            sliced,
            options,
            marks: &marks,
        });
        match self.result_page.take_focus() {
            Some(Focus::Place(center, radius)) => self.view.focus(center, radius),
            Some(Focus::Everything) => self.view.fit(&self.studio),
            None => {}
        }
        self.view.has_rings = self.page == Page::Model;
        let (response, pointed) = self.view.show(ui, &mut self.studio, layers);
        if let Some((place, sliced)) = pointed.zip(sliced.as_ref()) {
            if response.clicked() {
                self.result_page.reveal(place, sliced);
                ui.ctx().request_repaint();
            }
            let explain = |ui: &mut Ui| ui::result::explain(ui, place, sliced);
            response.clone().on_hover_ui_at_pointer(explain);
        }
        let corner = response.rect.shrink(12.0);
        let mut over = ui.new_child(egui::UiBuilder::new().max_rect(corner));
        over.horizontal_wrapped(|ui| {
            if room != Room::Wide {
                // They hide less of the scene.
                ui.spacing_mut().button_padding.x = 10.0;
            }
            if ui.button(tr("Fit")).clicked() {
                self.view.fit(&self.studio);
            }
            for (name, from) in [("Top", Vec3::Z), ("Front", -Vec3::Y), ("Side", Vec3::X)] {
                if ui.button(tr(name)).clicked() {
                    self.view.look(from);
                }
            }
        });
        if room == Room::Wide && self.page == Page::Model {
            ui::selection::scope(&mut over, &mut self.studio, &mut self.view);
        }
        if ui.input(|input| !input.raw.hovered_files.is_empty()) {
            let painter = ui.painter();
            let stroke = egui::Stroke::new(2.0, theme::ACCENT);
            let inside = egui::StrokeKind::Inside;
            painter.rect(corner, 10.0, theme::ACCENT_SOFT, stroke, inside);
            let font = egui::FontId::proportional(20.0);
            let center = egui::Align2::CENTER_CENTER;
            let text = tr("Drop the file to open it");
            painter.text(corner.center(), center, text, font, theme::ACCENT_STRONG);
        }
    }

    /// Tells the host the news once.
    fn announce(&mut self) {
        if self.announced != *self.studio.status() {
            self.announced = self.studio.status().clone();
            self.host.announce(&tr(&self.announced.text));
        }
    }
}

impl eframe::App for SlicerinApp {
    fn ui(&mut self, ui: &mut Ui, frame: &mut eframe::Frame) {
        self.show(ui);
        let choice = self.chat_page.choice(self.chat.access());
        let is_new = self.stored.settings != *self.studio.settings()
            || self.stored.saved != self.saved
            || self.stored.tools != *self.studio.tools()
            || self.stored.choice != choice
            || self.stored.language != self.language
            || self.stored.shown != Some(self.result_page.shown())
            || self.stored.has_overhangs != Some(self.view.has_overhangs);
        if is_new && let Some(storage) = frame.storage_mut() {
            self.stored = Stored {
                settings: self.studio.settings().clone(),
                saved: self.saved.clone(),
                tools: self.studio.tools().clone(),
                choice,
                language: self.language,
                shown: Some(self.result_page.shown()),
                has_overhangs: Some(self.view.has_overhangs),
            };
            eframe::App::save(self, storage);
            storage.flush();
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        if let Ok(text) = serde_json::to_string(self.studio.settings()) {
            storage.set_string(SETTINGS_KEY, text);
        }
        if let Ok(text) = serde_json::to_string(&self.saved) {
            storage.set_string(SAVED_KEY, text);
        }
        if let Ok(text) = serde_json::to_string(self.studio.tools()) {
            storage.set_string(TOOLS_KEY, text);
        }
        if let Some(language) = self.language {
            storage.set_string(LANGUAGE_KEY, language.code().to_owned());
        }
        if let Ok(shown) = serde_json::to_string(&self.result_page.shown()) {
            storage.set_string(SHOWN_KEY, shown);
        }
        storage.set_string(OVERHANGS_KEY, self.view.has_overhangs.to_string());
        // An empty text takes the place of what the user does not want to keep any more.
        let rate = self.result_page.printer.baud_rate();
        storage.set_string(BAUD_RATE_KEY, rate.to_string());
        let (key, server) = self.chat_page.kept();
        storage.set_string(KEY_KEY, key.unwrap_or_default().to_owned());
        let server = server.and_then(|server| serde_json::to_string(&server).ok());
        storage.set_string(SERVER_KEY, server.unwrap_or_default());
        let choice = self.chat_page.choice(self.chat.access());
        if let Ok(choice) = serde_json::to_string(&choice) {
            storage.set_string(ACCESS_KEY, choice);
        }
    }

    fn auto_save_interval(&self) -> std::time::Duration {
        std::time::Duration::from_secs(5)
    }

    fn persist_egui_memory(&self) -> bool {
        false
    }
}

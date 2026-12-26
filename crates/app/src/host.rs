//! What the interface needs from the system it runs on.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui;

use serde_json::Value;

use crate::assistant::{Answer, RequestId, Tool};
use crate::claude::{Call, CallId, Heard};
use crate::job::{Job, JobEvent, JobRunner, RunId};
use crate::language::Language;
use crate::printer::Printer;

/// A file that the user chose or dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedFile {
    /// Its name, without folders.
    pub name: String,
    /// Its content.
    pub content: Arc<[u8]>,
}

/// A picture of the camera.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    /// Number of columns.
    pub width: usize,
    /// Number of rows.
    pub height: usize,
    /// Red, green, blue and opacity of each pixel, row by row from the top.
    pub rgba: Vec<u8>,
}

/// Something that ended later than the call that started it.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// The user chose files.
    Opened(Vec<OpenedFile>),
    /// A photo of [`Host::shoot`].
    Shot(OpenedFile),
    /// The camera of [`Host::film`] does not work any more, and why.
    NoFilm(String),
    /// A run says something.
    Job(RunId, JobEvent),
    /// The host could not do something.
    Failed(String),
    /// The assistant uses a tool. The host waits for [`Host::answer`].
    Asked {
        /// The identifier for the answer.
        id: RequestId,
        /// Name of the tool.
        tool: String,
        /// The request.
        request: Value,
    },
    /// There is a newer version of the app. It is used after [`Host::reload`].
    Updated,
    /// The assistant does not need the answer any more.
    Withdrawn(RequestId),
    /// Claude says something in the chat.
    Claude(CallId, Heard),
}

/// The system: files, and jobs away from the interface.
pub trait Host: JobRunner {
    /// Lets the user choose files. They arrive as [`Message::Opened`].
    fn choose_files(&mut self);
    /// Lets the user choose one file with settings (JSON). It arrives as [`Message::Opened`].
    fn choose_settings(&mut self);
    /// Whether [`take_photo`](Self::take_photo) opens a camera.
    fn has_camera(&self) -> bool {
        false
    }
    /// Lets the user take a photo with the camera of the device. It arrives as [`Message::Opened`].
    fn take_photo(&mut self) {}
    /// Lets the user choose photos that were taken before. They arrive as [`Message::Opened`].
    fn choose_photos(&mut self) {
        self.choose_files();
    }
    /// Whether the interface can show the picture of a camera by itself.
    fn can_film(&self) -> bool {
        false
    }
    /// Turns that camera on or off. If it does not work, [`Message::NoFilm`] arrives.
    fn film(&mut self, _is_on: bool) {}
    /// What it shows now, with at most `longest` pixels on each side.
    fn frame(&mut self, _longest: u32) -> Option<Frame> {
        None
    }
    /// Takes a photo with it, in its best quality. It arrives as [`Message::Shot`].
    fn shoot(&mut self) {}
    /// Starts a job for a photo, next to the one of [`JobRunner::start`]. Only one of them runs at
    /// a time. What happens arrives as [`Message::Job`].
    fn look(&mut self, job: Job);
    /// Keeps the screen on while something is calculated. A phone stops the page when it sleeps.
    fn keep_awake(&mut self, _is_busy: bool) {}
    /// Reads files that were dropped on the window. They arrive as [`Message::Opened`].
    fn read_dropped(&mut self, files: Vec<egui::DroppedFileHandle>);
    /// Gives a file to the user.
    fn save_file(&mut self, name: &str, content: &[u8]);
    /// Gives photos to the user, in one step if the system can do that. A phone offers its gallery
    /// and other apps and devices for them.
    fn save_photos(&mut self, photos: &[OpenedFile]) {
        for photo in photos {
            self.save_file(&photo.name, &photo.content);
        }
    }
    /// Whether a printer can be reached from here.
    fn can_print(&self) -> bool {
        false
    }
    /// Lets the user choose a printer and carries the bytes between it and [`Printer`] until it
    /// is closed. This does not depend on the frames of the interface, which stop while its window is
    /// hidden.
    fn connect_printer(&mut self, _printer: Printer, _baud_rate: u32) {}
    /// Sends what [`Printer`] has to say after the user pressed something.
    fn wake_printer(&mut self) {}
    /// Tells people who do not see the canvas what happened.
    fn announce(&mut self, _status: &str) {}
    /// The tag of the language that the user prefers, such as `es-ES`.
    fn language(&self) -> Option<String> {
        None
    }
    /// Uses a language outside of the canvas too.
    fn use_language(&mut self, _language: Language) {}
    /// Whether the browser offers to install the page as an app now.
    fn can_install(&self) -> bool {
        false
    }
    /// Lets the browser ask whether to install it.
    fn install(&mut self) {}
    /// Whether there is a version for screen readers and for other styles of text.
    fn has_accessible_version(&self) -> bool {
        false
    }
    /// Moves the focus of the keyboard out of the canvas, to the link to that version.
    fn leave_canvas(&mut self) {}
    /// Asks the user before the page is closed or loaded again, if there is work to lose.
    fn guard(&mut self, _has_work: bool) {}
    /// Starts the app again, in its newest version. What was not saved is lost.
    fn reload(&mut self) {}
    /// Whether an AI assistant could use tools of this page.
    fn has_assistant(&self) -> bool {
        false
    }
    /// Offers these tools to the assistant, or none. What it asks arrives as
    /// [`Message::Asked`].
    fn offer(&mut self, _tools: &[Tool]) {}
    /// Answers the assistant.
    fn answer(&mut self, _id: RequestId, _answer: Answer) {}
    /// Whether this computer may already have an access to Claude, so that no key is needed.
    fn has_sign_in(&self) -> bool {
        false
    }
    /// Calls Claude, instead of the previous call. What it says arrives as [`Message::Claude`].
    fn call_claude(&mut self, call: Call);
    /// Stops the call, if there is one.
    fn stop_claude(&mut self);
}

/// Sends messages to the interface, from any thread.
#[derive(Debug, Clone)]
pub struct Outbox {
    sender: Sender<Message>,
    context: egui::Context,
}

impl Outbox {
    /// Creates both ends.
    pub fn new(context: egui::Context) -> (Self, Receiver<Message>) {
        let (sender, receiver) = channel();
        (Self { sender, context }, receiver)
    }

    /// Wakes up the interface, because the host changed.
    pub fn wake(&self) {
        self.context.request_repaint();
    }

    /// Sends a message and wakes up the interface.
    pub fn send(&self, message: Message) {
        // It only fails when the interface is gone, and then nobody is interested.
        let _ = self.sender.send(message);
        self.context.request_repaint();
    }
}

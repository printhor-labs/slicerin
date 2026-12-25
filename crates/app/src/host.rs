//! What the interface needs from the system it runs on.

use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};

use eframe::egui;

use serde_json::Value;

use crate::assistant::{Answer, RequestId, Tool};
use crate::claude::{Call, CallId, Heard};
use crate::job::{JobEvent, JobRunner, RunId};
use crate::language::Language;

/// A file that the user chose or dropped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenedFile {
    /// Its name, without folders.
    pub name: String,
    /// Its content.
    pub content: Arc<[u8]>,
}

/// Something that ended later than the call that started it.
#[derive(Debug, Clone, PartialEq)]
pub enum Message {
    /// The user chose files.
    Opened(Vec<OpenedFile>),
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
    /// Keeps the screen on while something is calculated. A phone stops the page when it sleeps.
    fn keep_awake(&mut self, _is_busy: bool) {}
    /// Reads files that were dropped on the window. They arrive as [`Message::Opened`].
    fn read_dropped(&mut self, files: Vec<egui::DroppedFileHandle>);
    /// Gives a file to the user.
    fn save_file(&mut self, name: &str, content: &[u8]);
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

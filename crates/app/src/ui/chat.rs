//! The chat with Claude.

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Color32, FontId, Frame, Key, KeyboardShortcut, Modifiers, RichText, TextEdit, TextFormat,
    TextStyle, Ui,
};

use serde::{Deserialize, Serialize};

use super::card;
use crate::chat::{Chat, Entry, ToolState};
use crate::claude::{Access, Server};
use crate::language::tr;
use crate::theme;

/// Where the user gets a key.
const KEYS: &str = "https://platform.claude.com/settings/keys";

/// What a new user could ask for.
const IDEAS: [&str; 3] = [
    "Make a wall hook for headphones with two screw holes",
    "Check whether this part prints well",
    "Find the best side to print this on",
];

/// What the user wants from the chat.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ChatRequest {
    /// Use this access.
    Connect(Access),
    /// Forget the access.
    Disconnect,
    /// Say this.
    Say(String),
    /// Stop Claude.
    Stop,
    /// Go on after a problem.
    Retry,
    /// Start again.
    Clear,
}

/// Who answers in the chat.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
    /// Claude, with a key.
    Claude,
    /// A server of the user.
    Server,
}

/// What the next visit does with the access.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    /// The one that it connects by itself, if the user did not disconnect.
    pub service: Option<Service>,
    /// Whether the key of Claude is kept.
    pub keeps_key: bool,
    /// Whether the server and its key are kept.
    pub keeps_server: bool,
}

impl Default for Choice {
    fn default() -> Self {
        Self {
            service: None,
            keeps_key: true,
            keeps_server: true,
        }
    }
}

/// What the user is writing.
pub struct ChatPage {
    key: String,
    text: String,
    address: String,
    server_key: String,
    is_remembered: bool,
    is_server_remembered: bool,
}

impl Default for ChatPage {
    fn default() -> Self {
        let choice = Choice::default();
        Self {
            key: String::new(),
            text: String::new(),
            address: String::new(),
            server_key: String::new(),
            is_remembered: choice.keeps_key,
            is_server_remembered: choice.keeps_server,
        }
    }
}

impl ChatPage {
    /// What the next visit does, if the chat has this access now.
    pub fn choice(&self, access: Option<&Access>) -> Choice {
        Choice {
            service: match access {
                Some(Access::Key(_)) => Some(Service::Claude),
                Some(Access::Server(_)) => Some(Service::Server),
                Some(Access::SignIn) | None => None,
            },
            keeps_key: self.is_remembered,
            keeps_server: self.is_server_remembered,
        }
    }

    /// The key of Claude and the server, as far as they are kept. They stay in the fields, so that the
    /// user can go from one to the other without writing them again.
    pub fn kept(&self) -> (Option<&str>, Option<Server>) {
        let key = Some(self.key.trim()).filter(|key| self.is_remembered && !key.is_empty());
        let server = Server::new(&self.address, &self.server_key);
        (key, server.filter(|_| self.is_server_remembered))
    }

    /// Fills the fields with what was kept. Returns the access to connect.
    pub fn recall(
        &mut self,
        choice: Choice,
        key: Option<String>,
        server: Option<Server>,
    ) -> Option<Access> {
        self.is_remembered = choice.keeps_key;
        self.is_server_remembered = choice.keeps_server;
        self.key = key.clone().unwrap_or_default();
        if let Some(server) = &server {
            [self.address, self.server_key] = server.parts().map(str::to_owned);
        }
        match choice.service? {
            Service::Claude => key.map(Access::Key),
            Service::Server => server.map(Access::Server),
        }
    }

    /// Draws the chat. `has_sign_in` tells whether it may work without a key.
    pub fn show(&mut self, ui: &mut Ui, chat: &Chat, has_sign_in: bool) -> Option<ChatRequest> {
        if chat.access().is_none() {
            let form = theme::scroll(ui).id_salt("connection");
            return form
                .show(ui, |ui| self.connect(ui, has_sign_in))
                .inner
                .map(ChatRequest::Connect);
        }
        let mut request = None;
        ui.horizontal(|ui| {
            super::heading(ui, &tr(chat.name()));
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(layout, |ui| {
                let forget = ui.button(tr("Disconnect"));
                if forget
                    .on_hover_text(tr("Ends this conversation, to connect in another way"))
                    .clicked()
                {
                    request = Some(ChatRequest::Disconnect);
                }
                if !chat.entries().is_empty() && ui.button(tr("New chat")).clicked() {
                    request = Some(ChatRequest::Clear);
                }
            });
        });
        let below = egui::Panel::bottom("message").frame(Frame::new());
        let asked = below
            .show(ui, |ui| {
                ui.add_space(8.0);
                self.write(ui, chat)
            })
            .inner;
        theme::scroll(ui)
            .id_salt("conversation")
            .auto_shrink(false)
            .stick_to_bottom(true)
            .show(ui, |ui| {
                if chat.entries().is_empty() {
                    ui.label(RichText::new(tr("For example:")).color(theme::MUTED));
                    for idea in IDEAS {
                        if ui.add(egui::Button::new(tr(idea)).wrap()).clicked() {
                            request = Some(ChatRequest::Say(tr(idea)));
                        }
                    }
                }
                for entry in chat.entries() {
                    show_entry(ui, entry);
                }
                if chat.is_busy() {
                    let working = format!("{} is working…", chat.name());
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(tr(&working)).color(theme::MUTED));
                    });
                } else if chat.can_retry() && ui.button(tr("Go on")).clicked() {
                    request = Some(ChatRequest::Retry);
                }
            });
        asked.or(request)
    }

    fn connect(&mut self, ui: &mut Ui, has_sign_in: bool) -> Option<Access> {
        let mut access = None;
        card(ui, "Chat with Claude", |ui| {
            let muted =
                |text: &str| egui::Label::new(RichText::new(tr(text)).color(theme::MUTED)).wrap();
            ui.label(tr(
                "Say what you need, and Claude makes parts, changes them and prepares the print.",
            ));
            ui.add(muted(
                "It needs an API key of your account in the Claude Console, which pays for what you \
                 use. The plan of claude.ai is separate.",
            ));
            ui.hyperlink_to(tr("Get a key"), KEYS);
            let label = ui.label(tr("API key"));
            let field = TextEdit::singleline(&mut self.key)
                .password(true)
                .hint_text(tr("sk-ant-…"))
                .desired_width(f32::INFINITY);
            let field = ui.add(field).labelled_by(label.id);
            let is_entered = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            let remember = ui.checkbox(&mut self.is_remembered, tr("Remember it on this device"));
            remember.on_hover_text(tr("Keeps the key without encryption, so other people and pages that can read the data \
                 of this app could use it. Otherwise it is forgotten when you close the app."));
            let key = self.key.trim();
            let connect = ui.add_enabled(!key.is_empty(), theme::primary(&tr("Connect")));
            if !key.is_empty() && (connect.clicked() || is_entered) {
                access = Some(Access::Key(key.to_owned()));
                if !self.is_remembered {
                    self.key.clear();
                }
            }
            if has_sign_in {
                let sign_in = ui
                    .button(tr("Use the sign-in of this computer"))
                    .on_hover_text(tr(
                        "Uses ANTHROPIC_API_KEY, or the account of “ant auth login”",
                    ));
                if sign_in.clicked() {
                    access = Some(Access::SignIn);
                }
            }
            ui.add(muted(
                "What you write, and what Claude looks at in the document, such as dimensions and \
                 pictures, is sent to Anthropic. The key only goes there. You can undo every change.",
            ));
        });
        access.or(self.connect_server(ui))
    }

    fn connect_server(&mut self, ui: &mut Ui) -> Option<Access> {
        let mut access = None;
        card(ui, "Your own server", |ui| {
            let muted =
                |text: &str| egui::Label::new(RichText::new(tr(text)).color(theme::MUTED)).wrap();
            ui.add(muted(
                "A server with a model of its own can take the place of Claude, if it has the \
                 Messages API of Anthropic. It gets fewer tools: a small model makes simple parts.",
            ));
            let label = ui.label(tr("Address of the server"));
            let field = TextEdit::singleline(&mut self.address)
                .hint_text("http://localhost:8080")
                .desired_width(f32::INFINITY);
            ui.add(field).labelled_by(label.id);
            let label = ui.label(tr("Key of the server"));
            let field = TextEdit::singleline(&mut self.server_key)
                .password(true)
                .desired_width(f32::INFINITY);
            let field = ui.add(field).labelled_by(label.id);
            let is_entered = field.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter));
            let text = tr("Remember the server on this device");
            let remember = ui.checkbox(&mut self.is_server_remembered, text);
            remember.on_hover_text(tr("Keeps the key without encryption, so other people and pages that can read the data \
                 of this app could use it. Otherwise it is forgotten when you close the app."));
            let server = Server::new(&self.address, &self.server_key);
            let text = tr("Connect to the server");
            let connect = ui.add_enabled(server.is_some(), theme::primary(&text));
            if (connect.clicked() || is_entered)
                && let Some(server) = server
            {
                access = Some(Access::Server(server));
                if !self.is_server_remembered {
                    self.server_key.clear();
                }
            }
            ui.add(muted(
                "What you write, and what the model looks at in the document, is sent to this \
                 server, and nothing to Anthropic.",
            ));
        });
        access
    }

    fn write(&mut self, ui: &mut Ui, chat: &Chat) -> Option<ChatRequest> {
        let usage = chat.usage();
        if usage.written > 0 {
            let thousands = |count: i64| format!("{:.1}k", count as f64 / 1000.0);
            let text = format!(
                "Tokens: {} new, {} read again, {} written",
                thousands(usage.read),
                thousands(usage.read_again),
                thousands(usage.written)
            );
            let label = ui.label(RichText::new(tr(&text)).small().color(theme::MUTED));
            if !chat.is_on_server() {
                label.on_hover_text(tr(
                    "Your account pays for them. Those that are read again cost least.",
                ));
            }
        }
        let name = tr(&format!("Message to {}", chat.name()));
        let field = TextEdit::multiline(&mut self.text)
            .id_salt("message to Claude")
            .hint_text(name.as_str())
            .desired_rows(3)
            .desired_width(f32::INFINITY)
            // The plain key sends the message.
            .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter));
        let field = ui.add(field);
        field
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::MultilineTextInput, true, &name));
        let is_sent = field.has_focus()
            && ui.input_mut(|input| input.consume_key(Modifiers::NONE, Key::Enter));
        if chat.is_busy() {
            return ui.button(tr("Stop")).clicked().then_some(ChatRequest::Stop);
        }
        let has_text = !self.text.trim().is_empty();
        let send = ui.add_enabled(has_text, theme::primary(&tr("Send")));
        (has_text && (send.clicked() || is_sent))
            .then(|| ChatRequest::Say(std::mem::take(&mut self.text)))
    }
}

fn show_entry(ui: &mut Ui, entry: &Entry) {
    match entry {
        Entry::User(text) => {
            let bubble = Frame::new()
                .fill(theme::SURFACE_3)
                .corner_radius(theme::CARD_RADIUS)
                .inner_margin(10);
            bubble.show(ui, |ui| {
                ui.set_width(ui.available_width());
                read(ui, text, theme::TEXT);
            });
        }
        Entry::Claude(text) => read(ui, text, theme::TEXT),
        Entry::Note(text) => read(ui, text, theme::MUTED),
        Entry::Tool { name, state } => {
            let name = tr(&name.replace('_', " "));
            let (text, color, reason) = match state {
                ToolState::Running => (format!("{name}…"), theme::MUTED, None),
                ToolState::Done => (format!("{name}: {}", tr("done")), theme::OK, None),
                ToolState::Failed(why) => {
                    (format!("{name}: {}", tr("failed")), theme::WARN, Some(why))
                }
            };
            let label = ui.label(RichText::new(text).small().color(color));
            if let Some(reason) = reason {
                label.on_hover_text(printable(ui, &tr(reason)));
            }
        }
        Entry::Problem(text) => read(ui, &tr(text), theme::ERROR),
    }
}

/// Text that can be selected. Claude is asked for plain text, but words between pairs of asterisks
/// are common, so they are drawn strong.
fn read(ui: &mut Ui, text: &str, color: Color32) {
    let text = printable(ui, text.trim());
    let font = TextStyle::Body.resolve(ui.style());
    let mut job = LayoutJob::default();
    for (index, piece) in text.split("**").enumerate() {
        let color = if index % 2 == 1 {
            theme::ACCENT_STRONG
        } else {
            color
        };
        job.append(piece, 0.0, TextFormat::simple(font.clone(), color));
    }
    ui.add(egui::Label::new(job).wrap().selectable(true));
}

/// The text without the symbols that the fonts of the app do not have.
fn printable(ui: &Ui, text: &str) -> String {
    let font: FontId = TextStyle::Body.resolve(ui.style());
    ui.ctx().fonts_mut(|fonts| {
        let mut shown = String::with_capacity(text.len());
        for symbol in text.chars() {
            match symbol {
                '\n' | ' ' => shown.push(symbol),
                '\t' => shown.push(' '),
                '→' => shown.push_str("->"),
                '≤' => shown.push_str("<="),
                '≥' => shown.push_str(">="),
                '≈' => shown.push('~'),
                _ if fonts.has_glyph(&font, symbol) => shown.push(symbol),
                _ => {}
            }
        }
        shown
    })
}

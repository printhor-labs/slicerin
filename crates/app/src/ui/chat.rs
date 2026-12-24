//! The chat with Claude.

use eframe::egui::text::LayoutJob;
use eframe::egui::{
    self, Color32, FontId, Frame, Key, KeyboardShortcut, Modifiers, RichText, ScrollArea, TextEdit,
    TextFormat, TextStyle, Ui,
};

use super::card;
use crate::chat::{Chat, Entry, ToolState};
use crate::claude::Access;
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

/// What the user is writing.
#[derive(Default)]
pub struct ChatPage {
    key: String,
    text: String,
    /// Whether the key is kept for the next visit.
    pub is_remembered: bool,
}

impl ChatPage {
    /// Draws the chat. `has_sign_in` tells whether it may work without a key.
    pub fn show(&mut self, ui: &mut Ui, chat: &Chat, has_sign_in: bool) -> Option<ChatRequest> {
        if chat.access().is_none() {
            let form = ScrollArea::vertical().id_salt("connection");
            return form
                .show(ui, |ui| self.connect(ui, has_sign_in))
                .inner
                .map(ChatRequest::Connect);
        }
        let mut request = None;
        ui.horizontal(|ui| {
            super::heading(ui, &tr("Claude"));
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(layout, |ui| {
                let forget = ui.button(tr("Disconnect"));
                if forget
                    .on_hover_text(tr("Forgets the access and this conversation"))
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
        ScrollArea::vertical()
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
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(RichText::new(tr("Claude is working…")).color(theme::MUTED));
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
                self.key.clear();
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
            ui.label(RichText::new(tr(&text)).small().color(theme::MUTED))
                .on_hover_text(tr(
                    "Your account pays for them. Those that are read again cost least.",
                ));
        }
        let field = TextEdit::multiline(&mut self.text)
            .id_salt("message to Claude")
            .hint_text(tr("Message to Claude"))
            .desired_rows(3)
            .desired_width(f32::INFINITY)
            // The plain key sends the message.
            .return_key(KeyboardShortcut::new(Modifiers::SHIFT, Key::Enter));
        let field = ui.add(field);
        field.widget_info(|| {
            let name = tr("Message to Claude");
            egui::WidgetInfo::labeled(egui::Role::MultilineTextInput, true, name)
        });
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

//! The tools of the milling machine that the user keeps between projects.

use eframe::egui::{self, RichText, TextEdit, Ui};
use slicerin_engine::{ForgetTool, KeepTool, KeptTool, ToolPlace, UseTool};

use super::card;
use super::help::muted;
use super::saved::named;
use crate::language::tr;
use crate::studio::Studio;
use crate::theme;

/// The places of a tool, with the titles of their cards.
const PLACES: [(ToolPlace, &str); 3] = [
    (ToolPlace::Cutter, "Cutter"),
    (ToolPlace::Finisher, "Cutter for the finish"),
    (ToolPlace::Drill, "Drill"),
];

/// The card with the tools that are kept.
#[derive(Debug, Clone)]
pub struct ToolCard {
    /// The name for the next one, as it is being written.
    name: String,
    /// Which tool of the settings is kept next.
    place: ToolPlace,
    /// The tool that is deleted with a second click.
    question: Option<String>,
}

impl Default for ToolCard {
    fn default() -> Self {
        Self {
            name: String::new(),
            place: ToolPlace::Cutter,
            question: None,
        }
    }
}

impl ToolCard {
    /// Draws the card.
    pub fn show(&mut self, ui: &mut Ui, studio: &mut Studio) {
        card(ui, "Your tools", |ui| {
            muted(
                ui,
                "Keep the sizes and speeds of each tool under a name, for this and other projects. Speeds depend on the \
                 material, so name it too.",
            );
            self.list(ui, studio);
            ui.separator();
            self.keep(ui, studio);
        });
    }

    fn list(&mut self, ui: &mut Ui, studio: &mut Studio) {
        let kept: Vec<(String, KeptTool)> = studio
            .tools()
            .iter()
            .map(|(name, tool)| (name.to_owned(), *tool))
            .collect();
        if kept.is_empty() {
            muted(ui, "Nothing is saved yet.");
        }
        for (name, tool) in kept {
            ui.horizontal(|ui| {
                let layout = egui::Layout::right_to_left(egui::Align::Center);
                ui.with_layout(layout, |ui| {
                    let is_asked = self.question.as_ref() == Some(&name);
                    let text = tr(if is_asked { "Click again" } else { "Delete" });
                    let delete = ui.button(RichText::new(text).color(theme::ERROR));
                    if named(delete, "Delete", &name).clicked() {
                        if is_asked {
                            self.question = None;
                            studio.forget_tool(&ForgetTool { name: name.clone() });
                        } else {
                            self.question = Some(name.clone());
                        }
                    }
                    if named(ui.button(tr("Use")), "Use", &name).clicked() {
                        self.question = None;
                        studio.use_tool(&UseTool { name: name.clone() });
                    }
                    let layout = egui::Layout::left_to_right(egui::Align::Center);
                    ui.with_layout(layout, |ui| {
                        let title = title(tool.place());
                        let text = RichText::new(&name).color(theme::TEXT);
                        ui.add(egui::Label::new(text).truncate())
                            .on_hover_text(tr(title));
                    });
                });
            });
        }
    }

    fn keep(&mut self, ui: &mut Ui, studio: &mut Studio) {
        ui.horizontal_wrapped(|ui| {
            for (place, title) in PLACES {
                ui.radio_value(&mut self.place, place, tr(title));
            }
        });
        ui.horizontal(|ui| {
            let label = ui.label(RichText::new(tr("Name of the tool")).color(theme::MUTED));
            let field = TextEdit::singleline(&mut self.name)
                .id_salt("name of the tool")
                .char_limit(60)
                .desired_width(f32::INFINITY);
            ui.add(field).labelled_by(label.id);
        });
        let name = self.name.trim();
        let button = ui.add_enabled(!name.is_empty(), theme::primary(&tr("Keep the tool")));
        if button.clicked() {
            let request = KeepTool {
                name: name.to_owned(),
                place: self.place,
            };
            if studio.keep_tool(&request) {
                self.name.clear();
            }
        }
    }
}

fn title(place: ToolPlace) -> &'static str {
    let found = PLACES.iter().find(|(known, _)| *known == place);
    found.map_or("", |(_, title)| title)
}

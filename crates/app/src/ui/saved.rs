//! The window with the settings that the user keeps.

use eframe::egui::{self, Id, Modal, RichText, TextEdit, Ui};
use slicerin_engine::FdmSettings;

use super::help::muted;
use crate::language::tr;
use crate::saved::SavedSettings;
use crate::studio::Studio;
use crate::theme;

/// What the user wants from the host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SavedRequest {
    /// To choose a file with settings.
    Import,
    /// To save a file with this name and content.
    Export(String, Vec<u8>),
}

/// Something that would lose settings, so it needs a second click.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Question {
    Replace(String),
    Delete(String),
}

/// The window.
#[derive(Debug, Clone, Default)]
pub struct SavedPage {
    /// Whether it is visible.
    pub is_open: bool,
    /// The name for the settings in use, as it is being written.
    name: Option<String>,
    question: Option<Question>,
}

impl SavedPage {
    /// Proposes a name for settings that come from a file.
    pub fn propose(&mut self, name: String) {
        self.name = Some(name);
        self.question = None;
    }

    /// Draws the window, if it is open.
    pub fn show(
        &mut self,
        ui: &Ui,
        saved: &mut SavedSettings,
        studio: &mut Studio,
    ) -> Option<SavedRequest> {
        if !self.is_open {
            return None;
        }
        let modal = Modal::new(Id::unique("saved settings"));
        let shown = modal.show(ui.ctx(), |ui| {
            ui.set_width(440.0_f32.min(ui.ctx().content_rect().width() - 48.0));
            super::heading(ui, &tr("Your settings"));
            muted(
                ui,
                "Keep the settings of each printer, filament or kind of print under a name. They stay on this \
                 device; export them to keep a copy or to use them elsewhere.",
            );
            self.save(ui, saved, studio.settings());
            ui.separator();
            let mut request = self.list(ui, saved, studio);
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                let import = ui.button(tr("Import…"));
                let help = tr("Uses the settings of a file. Save them under a name to keep them");
                if import.on_hover_text(help).clicked() {
                    request = Some(SavedRequest::Import);
                }
                let export = ui.button(tr("Export"));
                let help = tr("A file with the settings in use, also for the command line");
                if export.on_hover_text(help).clicked()
                    && let Ok(text) = serde_json::to_vec_pretty(studio.settings())
                {
                    let name = saved.current().unwrap_or("settings");
                    request = Some(SavedRequest::Export(file_name(name), text));
                }
                let usual = ui.button(tr("Use the default settings"));
                if usual.clicked() {
                    studio.use_settings(FdmSettings::default());
                    studio.say("The settings are the default ones.");
                    saved.use_name(None);
                    self.name = None;
                }
                if ui.button(tr("Close")).clicked() {
                    ui.close();
                }
            });
            request
        });
        if shown.should_close() {
            self.is_open = false;
            self.question = None;
        }
        shown.inner
    }

    /// The name of the settings in use, and the button that keeps them.
    fn save(&mut self, ui: &mut Ui, saved: &mut SavedSettings, settings: &FdmSettings) {
        let is_saved = saved.is_saved(settings);
        let state = match saved.current() {
            Some(name) if is_saved => format!("In use: “{name}”"),
            Some(name) => format!("In use: “{name}”, with changes that are not saved"),
            None => "The settings in use have no name yet.".to_owned(),
        };
        let color = if is_saved { theme::OK } else { theme::WARN };
        ui.add(egui::Label::new(RichText::new(tr(&state)).color(color)).wrap());
        let mut name = self.name.clone();
        let mut name = name
            .take()
            .unwrap_or_else(|| saved.current().unwrap_or_default().to_owned());
        ui.horizontal(|ui| {
            let label = ui.label(RichText::new(tr("Name of the settings")).color(theme::MUTED));
            let field = TextEdit::singleline(&mut name)
                .id_salt("name of the settings")
                .char_limit(60)
                .desired_width(f32::INFINITY);
            if ui.add(field).labelled_by(label.id).changed() {
                self.name = Some(name.clone());
                self.question = None;
            }
        });
        let name = name.trim();
        // Those in use may change under their name, but others would be lost.
        let question = Question::Replace(name.to_owned());
        let is_other = saved.has(name) && saved.current() != Some(name);
        let is_asked = self.question.as_ref() == Some(&question);
        let text = match is_other {
            true if is_asked => format!("Click again to replace “{name}”"),
            true => format!("Replace “{name}”"),
            false => "Save".to_owned(),
        };
        let is_new = !is_saved || saved.current() != Some(name);
        let button = ui.add_enabled(!name.is_empty() && is_new, theme::primary(&tr(&text)));
        if button.clicked() {
            if is_other && !is_asked {
                self.question = Some(question);
            } else {
                saved.save(name, settings);
                self.name = None;
                self.question = None;
            }
        }
    }

    /// All that have a name.
    fn list(
        &mut self,
        ui: &mut Ui,
        saved: &mut SavedSettings,
        studio: &mut Studio,
    ) -> Option<SavedRequest> {
        let names: Vec<_> = saved.names().map(str::to_owned).collect();
        if names.is_empty() {
            muted(ui, "Nothing is saved yet.");
            return None;
        }
        let mut request = None;
        let list = egui::ScrollArea::vertical().max_height(260.0);
        list.show(ui, |ui| {
            for name in names {
                let is_current = saved.current() == Some(&name);
                ui.horizontal(|ui| {
                    let layout = egui::Layout::right_to_left(egui::Align::Center);
                    ui.with_layout(layout, |ui| {
                        let question = Question::Delete(name.clone());
                        let is_asked = self.question.as_ref() == Some(&question);
                        let text = tr(if is_asked { "Click again" } else { "Delete" });
                        let delete = ui.button(RichText::new(text).color(theme::ERROR));
                        if named(delete, "Delete", &name).clicked() {
                            if is_asked {
                                saved.remove(&name);
                                self.question = None;
                            } else {
                                self.question = Some(question);
                            }
                        }
                        let export = ui.button(tr("Export"));
                        if named(export, "Export", &name).clicked()
                            && let Some(text) = saved.file(&name)
                        {
                            request = Some(SavedRequest::Export(file_name(&name), text));
                        }
                        let load = ui.button(tr("Use"));
                        if named(load, "Use", &name).clicked() {
                            self.load(&name, saved, studio);
                        }
                        let layout = egui::Layout::left_to_right(egui::Align::Center);
                        ui.with_layout(layout, |ui| {
                            let color = if is_current {
                                theme::ACCENT_STRONG
                            } else {
                                theme::TEXT
                            };
                            ui.add(egui::Label::new(RichText::new(&name).color(color)).truncate());
                        });
                    });
                });
            }
        });
        request
    }

    fn load(&mut self, name: &str, saved: &mut SavedSettings, studio: &mut Studio) {
        self.name = None;
        self.question = None;
        match saved.get(name) {
            Some(Ok(settings)) => {
                studio.use_settings(settings);
                if studio.problems().is_empty() {
                    saved.use_name(Some(name));
                    studio.say(format!("The settings are those of {name}."));
                }
            }
            Some(Err(error)) => {
                studio.complain(format!(
                    "“{name}” is of another version and cannot be used: {error}"
                ));
            }
            None => {}
        }
    }
}

/// Tells who cannot see the row to which settings a button belongs.
fn named(button: egui::Response, action: &str, name: &str) -> egui::Response {
    button.widget_info(|| {
        let text = format!("{} {name}", tr(action));
        egui::WidgetInfo::labeled(egui::Role::Button, true, text)
    });
    button
}

/// The name of the file of some settings.
fn file_name(name: &str) -> String {
    let is_strange = |c: char| c.is_control() || "/\\:*?\"<>|".contains(c);
    format!("{}.json", name.replace(is_strange, "-"))
}

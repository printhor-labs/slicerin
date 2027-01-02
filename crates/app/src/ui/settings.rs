//! The editor of the settings.
//!
//! It is made from the JSON Schema of the operation that changes them, so a new setting
//! appears here with its description without writing anything else.

use eframe::egui::{self, DragValue, RichText, Ui};
use serde_json::Value;
use slicerin_engine::{
    ChangeSettings, InvalidSetting, Operation as _, Profile, Settings, catalogue,
};

use super::{Page, card, text_width};
use crate::language::tr;
use crate::studio::Studio;
use crate::theme;

/// All settings, in the order of their types.
#[derive(Debug, Clone, Default)]
pub struct Editor {
    fields: Vec<Field>,
}

/// One setting.
#[derive(Debug, Clone, PartialEq)]
struct Field {
    /// Where it is in the settings, such as `machine` or `mill.cutter`.
    section: &'static str,
    /// Its name in the settings.
    name: String,
    label: String,
    unit: &'static str,
    description: String,
    kind: Kind,
    /// The values of a choice, with their descriptions.
    options: Vec<(String, String)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Flag,
    Count,
    Number,
    /// A part of something, from 0 to 1, shown in percent.
    Share,
    /// One of some names.
    Choice,
    /// Several lines of text.
    Text,
}

/// The ends of names that tell the unit. The longest come first.
const UNITS: [(&str, &str); 13] = [
    ("_deg_s3", "°/s³"),
    ("_mm_s3", "mm/s³"),
    ("_deg_s2", "°/s²"),
    ("_deg_s", "°/s"),
    ("_mm3_s", "mm³/s"),
    ("_mm_s2", "mm/s²"),
    ("_mm_s", "mm/s"),
    ("_mm", "mm"),
    ("_c", "°C"),
    ("_deg", "°"),
    ("_rpm", "rpm"),
    ("_s", "s"),
    ("", ""),
];

/// The parts of the settings and the types that describe them.
const SECTIONS: [(&str, &str); 13] = [
    ("machine", "MachineSettings"),
    ("material", "MaterialSettings"),
    ("process", "ProcessSettings"),
    ("laser.machine", "LaserMachine"),
    ("laser.material", "SheetSettings"),
    ("laser.process", "CutProcess"),
    ("mill.machine", "MillMachine"),
    ("mill.stock", "StockSettings"),
    ("mill.cutter", "CutterSettings"),
    ("mill.finisher", "FinisherSettings"),
    ("mill.drill", "DrillSettings"),
    ("mill.process", "MillProcess"),
    ("mill.rotary", "RotarySettings"),
];

/// The parts of the settings on a page, and the titles of their cards.
fn sections(page: Page, profile: Profile) -> &'static [(&'static str, &'static str)] {
    match (page, profile) {
        (Page::Machine, Profile::Printer) => &[("machine", "Printer")],
        (Page::Material, Profile::Printer) => &[("material", "Filament")],
        (Page::Process, Profile::Printer) => &[("process", "Layers and lines")],
        (Page::Machine, Profile::Laser) => &[("laser.machine", "Laser")],
        (Page::Material, Profile::Laser) => &[("laser.material", "Power and speed for the sheet")],
        (Page::Process, Profile::Laser) => &[("laser.process", "Cuts and engravings")],
        (Page::Machine, Profile::Mill) => &[
            ("mill.machine", "Milling machine"),
            ("mill.rotary", "Rotary axes"),
        ],
        (Page::Material, Profile::Mill) => &[
            ("mill.stock", "Material before milling"),
            ("mill.cutter", "Cutter"),
            ("mill.finisher", "Cutter for the finish"),
            ("mill.drill", "Drill"),
        ],
        (Page::Process, Profile::Mill) => &[("mill.process", "Milling")],
        (Page::Model | Page::Result, _) => &[],
    }
}

impl Editor {
    /// Reads the schema.
    pub fn new() -> Self {
        let all = catalogue();
        let change = all.iter().find(|entry| entry.name == ChangeSettings::NAME);
        let schema = change.map(|entry| entry.request.as_value());
        let fields = SECTIONS.iter().flat_map(|&(section, definition)| {
            let path = format!("/$defs/{definition}/properties");
            let properties = schema.and_then(|schema| schema.pointer(&path)?.as_object());
            let properties = properties.into_iter().flatten();
            properties.map(move |(name, property)| {
                // The type of a choice is defined apart.
                let reference = property.get("$ref").and_then(Value::as_str);
                let path = reference.and_then(|name| name.strip_prefix('#'));
                let definition = path.and_then(|path| schema?.pointer(path));
                Field::new(section, name, property, definition)
            })
        });
        Self {
            fields: fields.collect(),
        }
    }

    /// The label of a setting, such as that of `machine.arcs`, and how these values look.
    pub fn describe(&self, setting: &str, values: [&Value; 2]) -> Option<(String, [String; 2])> {
        let (section, name) = setting.rsplit_once('.')?;
        let mut fields = self.fields.iter();
        let field = fields.find(|field| field.section == section && field.name == name)?;
        Some((tr(&field.label), values.map(|value| field.describe(value))))
    }

    /// Shows the settings of a page. Returns whether the user finished a change.
    pub fn show(&self, ui: &mut Ui, page: Page, studio: &mut Studio) -> bool {
        let mut is_done = false;
        for (section, title) in sections(page, studio.settings().profile) {
            is_done |= self.section(ui, section, title, studio);
        }
        is_done
    }

    fn section(&self, ui: &mut Ui, section: &str, title: &str, studio: &mut Studio) -> bool {
        let fields = self.fields.iter().filter(|field| field.section == section);
        let (motion, shape): (Vec<_>, Vec<_>) = fields.partition(|field| field.is_motion());
        let mut is_done = false;
        for (title, fields) in [(title, shape), ("Speeds and accelerations", motion)] {
            if fields.is_empty() {
                continue;
            }
            card(ui, title, |ui| {
                for field in fields {
                    let problem = studio.problems().iter().find(|problem| {
                        let name = problem.name.rsplit_once('.');
                        name == Some((section, field.name.as_str()))
                    });
                    let problem = problem.copied();
                    is_done |= field.show(ui, &mut studio.draft, problem);
                }
            });
        }
        is_done
    }
}

impl Field {
    fn new(
        section: &'static str,
        name: &str,
        property: &Value,
        definition: Option<&Value>,
    ) -> Self {
        let options = definition.and_then(|definition| definition.get("oneOf")?.as_array());
        let options = options.into_iter().flatten().filter_map(|option| {
            let text = |key: &str| option.get(key).and_then(Value::as_str).map(str::to_owned);
            Some((
                text("const")?,
                one_line(&text("description").unwrap_or_default()),
            ))
        });
        let options: Vec<_> = options.collect();
        let has_type = |expected: &str| property.get("type").is_some_and(|t| t == expected);
        let units = UNITS.iter().find(|(suffix, _)| name.ends_with(suffix));
        let (suffix, unit) = units.copied().unwrap_or(("", ""));
        let kind = if !options.is_empty() {
            Kind::Choice
        } else if has_type("boolean") {
            Kind::Flag
        } else if has_type("string") {
            Kind::Text
        } else if has_type("integer") {
            Kind::Count
        } else if unit.is_empty() && !["full_power", "pressure_advance_factor"].contains(&name) {
            Kind::Share
        } else {
            Kind::Number
        };
        let words = name.strip_suffix(suffix).unwrap_or(name).replace('_', " ");
        let words = words.replace(" xy", " X, Y").replace(" z", " Z");
        let words = words.replace("gcode", "G-code");
        let description = property.get("description").and_then(Value::as_str);
        Self {
            section,
            name: name.to_owned(),
            label: capitalized(&words),
            unit: if kind == Kind::Share { "%" } else { unit },
            description: one_line(description.unwrap_or_default()),
            kind,
            options,
        }
    }

    /// Its label, in the language of the user, and a value for them.
    fn describe(&self, value: &Value) -> String {
        tr(&self.write(value)).trim_end().to_owned()
    }

    fn is_motion(&self) -> bool {
        let is_general = ["machine", "process"]
            .iter()
            .any(|end| self.section.ends_with(end));
        is_general && ["mm/s", "mm/s²", "mm/s³"].contains(&self.unit)
    }

    /// Factor from the value in the settings to the visible one.
    fn factor(&self) -> f64 {
        if self.kind == Kind::Share { 100.0 } else { 1.0 }
    }

    /// Returns whether the user finished a change.
    fn show(&self, ui: &mut Ui, draft: &mut Settings, problem: Option<InvalidSetting>) -> bool {
        let path = format!("/{}/{}", self.section.replace('.', "/"), self.name);
        let read = |settings: &Settings| {
            let value = serde_json::to_value(settings).ok()?;
            value.pointer(&path).cloned()
        };
        let (Some(before), Some(usual)) = (read(draft), read(&Settings::default())) else {
            return false;
        };
        let description = tr(&self.description);
        let mut after = before.clone();
        let mut is_done = false;
        // On a phone the button to reset goes below, or there would be no space for the name. The same is so for a
        // choice, whose text may be long.
        let is_below = theme::is_touched(ui) || matches!(self.kind, Kind::Choice | Kind::Text);
        let is_usual = before == usual;
        let reset = |ui: &mut Ui| {
            let reset = ui.add_visible(!is_usual, egui::Button::new(tr("Reset")).small());
            let help = tr(&format!("Back to {}", self.write(&usual)));
            let name = format!("{}: {}", tr("Reset"), tr(&self.label));
            reset.on_hover_text(help).accessible_name(name).clicked()
        };
        let mut name = None;
        ui.horizontal(|ui| {
            let color = if problem.is_some() {
                theme::ERROR
            } else {
                theme::MUTED
            };
            // Long names take two lines, so that they leave room for the rest.
            let spacing = ui.spacing().item_spacing.x;
            let whole = ui.available_width();
            let width = self.width(ui, &before).min(whole - NARROWEST - spacing);
            // A text goes below its name.
            let is_text = self.kind == Kind::Text;
            let mut rest = if is_text { 0.0 } else { width + spacing };
            if !is_below {
                // How long the word is depends on the language.
                let padding = 2.0 * ui.spacing().button_padding.x;
                rest += text_width(ui, &tr("Reset"), egui::TextStyle::Button) + padding + spacing;
            }
            let size = egui::vec2((whole - rest).max(NARROWEST), 30.0);
            let layout = egui::Layout::left_to_right(egui::Align::Center);
            let label = ui.allocate_ui_with_layout(size, layout, |ui| {
                ui.set_min_width(size.x);
                let name = RichText::new(tr(&self.label)).color(color);
                ui.add(egui::Label::new(name).wrap().sense(egui::Sense::click()))
            });
            let label = label.inner.on_hover_text(&description);
            // A touch screen has no pointer that rests on something.
            let label = label.on_hover_cursor(egui::CursorIcon::Help);
            egui::Popup::from_toggle_button_response(&label)
                .width(300.0_f32.min(ui.ctx().content_rect().width() - 40.0))
                .show(|ui| ui.add(egui::Label::new(&description).wrap()));
            name = Some(label.id);
            if is_text {
                return;
            }
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(layout, |ui| {
                // The place of the button is always kept, so that nothing jumps.
                if !is_below && reset(ui) {
                    after = usual.clone();
                    is_done = true;
                }
                let edited = self.edit(ui, &mut after, problem.is_some(), width);
                let edited = edited.labelled_by(label.id).on_hover_text(&description);
                // While the pointer drags the value, the change has not ended.
                is_done |= edited.changed() && !edited.dragged() || edited.drag_stopped();
            });
        });
        if self.kind == Kind::Text {
            let edited = self.write_text(ui, &mut after).on_hover_text(&description);
            let edited = match name {
                Some(name) => edited.labelled_by(name),
                None => edited,
            };
            // Each letter would be a change to undo.
            is_done |= edited.lost_focus();
        }
        if is_below && !is_usual {
            let layout = egui::Layout::right_to_left(egui::Align::Min);
            ui.with_layout(layout, |ui| {
                if reset(ui) {
                    after = usual.clone();
                    is_done = true;
                }
            });
        }
        if let Some(InvalidSetting { min, max, .. }) = problem {
            let (min, max) = (min * self.factor(), max * self.factor());
            let text = format!("It must be from {min} to {max} {}", self.unit);
            ui.label(
                RichText::new(tr(text.trim_end()))
                    .small()
                    .color(theme::ERROR),
            );
        }
        if after != before
            && let Ok(mut settings) = serde_json::to_value(&*draft)
            && let Some(place) = settings.pointer_mut(&path)
        {
            *place = after;
            if let Ok(settings) = serde_json::from_value(settings) {
                *draft = settings;
            }
        }
        is_done
    }

    /// The width of the control with a value, in points.
    fn width(&self, ui: &Ui, value: &Value) -> f32 {
        if self.kind != Kind::Choice {
            return NUMBER;
        }
        let text = tr(&capitalized(value.as_str().unwrap_or_default()));
        let spacing = ui.spacing();
        let frame = 2.0 * spacing.button_padding.x + spacing.icon_width + spacing.icon_spacing;
        (text_width(ui, &text, egui::TextStyle::Button) + frame + 1.0).max(NUMBER)
    }

    fn edit(&self, ui: &mut Ui, value: &mut Value, is_wrong: bool, width: f32) -> egui::Response {
        if self.kind == Kind::Choice {
            return self.choose(ui, value, width);
        }
        if self.kind == Kind::Flag {
            let mut flag = value.as_bool().unwrap_or_default();
            let response = ui.checkbox(&mut flag, "");
            *value = flag.into();
            return response;
        }
        if is_wrong {
            ui.visuals_mut().widgets.inactive.bg_stroke.color = theme::ERROR;
        }
        ui.visuals_mut().widgets.inactive.weak_bg_fill = theme::INPUT;
        let factor = self.factor();
        let number = value.as_f64().unwrap_or_default();
        let mut visible = tidy(number * factor);
        let decimals = if self.kind == Kind::Count { 0 } else { 4 };
        let speed = (visible.abs() / 200.0).max(if decimals == 0 { 0.05 } else { 0.005 });
        let widget = DragValue::new(&mut visible)
            .max_decimals(decimals)
            .custom_formatter(|value, _| tidy(value).to_string())
            .update_while_editing(false)
            .suffix(if self.unit.is_empty() {
                String::new()
            } else {
                format!(" {}", self.unit)
            });
        let response = theme::number(ui, width, speed, widget);
        if response.changed() {
            *value = if self.kind == Kind::Count {
                (visible.clamp(0.0, f64::from(u32::MAX)).round() as u32).into()
            } else {
                tidy(visible / factor).into()
            };
        }
        response
    }

    /// A field for several lines, as wide as the card.
    fn write_text(&self, ui: &mut Ui, value: &mut Value) -> egui::Response {
        let mut text = value.as_str().unwrap_or_default().to_owned();
        let field = egui::TextEdit::multiline(&mut text)
            .id_salt((self.section, &self.name))
            .code_editor()
            .lock_focus(false)
            .background_color(theme::INPUT)
            .desired_width(f32::INFINITY)
            .desired_rows(4);
        let response = ui.add(field);
        if response.changed() {
            *value = text.into();
        }
        response
    }

    fn choose(&self, ui: &mut Ui, value: &mut Value, width: f32) -> egui::Response {
        let current = value.as_str().unwrap_or_default().to_owned();
        let mut chosen = None;
        let choice = egui::ComboBox::from_id_salt(&self.name)
            .width(width)
            .truncate()
            .selected_text(tr(&capitalized(&current)));
        let shown = choice.show_ui(ui, |ui| {
            for (name, description) in &self.options {
                let option = ui.selectable_label(*name == current, tr(&capitalized(name)));
                if option.on_hover_text(tr(description)).clicked() {
                    chosen = Some(name.clone()).filter(|name| *name != current);
                    // Only the pointer closes it by itself.
                    ui.close();
                }
            }
        });
        let mut response = shown.response;
        if let Some(name) = chosen {
            *value = name.into();
            response.mark_changed();
        }
        response
    }

    fn write(&self, value: &Value) -> String {
        if self.kind == Kind::Text {
            return "no commands".to_owned();
        }
        if let Some(name) = value.as_str() {
            return capitalized(name);
        }
        match value.as_f64() {
            Some(number) => format!("{} {}", tidy(number * self.factor()), self.unit),
            None if value == &Value::Bool(true) => "on".to_owned(),
            None => "off".to_owned(),
        }
    }
}

/// The width of the field for a number, in points.
const NUMBER: f32 = 104.0;
/// The least width for the name of a setting, in points.
const NARROWEST: f32 = 90.0;

/// A comment of the code without its line breaks.
fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A name for the user: `the_name` becomes `The name`.
fn capitalized(name: &str) -> String {
    let words = name.replace('_', " ");
    let mut letters = words.chars();
    let first = letters.next().map(|letter| letter.to_ascii_uppercase());
    first.into_iter().chain(letters).collect()
}

/// Everything that the editor shows, before it is translated.
#[cfg(test)]
pub(crate) fn texts() -> Vec<String> {
    let mut texts = Vec::new();
    for field in Editor::new().fields {
        texts.extend([field.label, field.description]);
        for (name, description) in field.options {
            texts.extend([capitalized(&name), description]);
        }
    }
    texts
}

/// Without the last digits, which come from rounding: 7 % is 0.07, and not 0.07000000000000001.
pub(super) fn tidy(value: f64) -> f64 {
    let rounded = (value * 1e9).round() / 1e9;
    if rounded.is_finite() { rounded } else { value }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn every_setting_has_a_field() {
        let editor = Editor::new();
        let settings = serde_json::to_value(Settings::default()).unwrap();
        let mut sections = Vec::new();
        for (name, value) in settings.as_object().unwrap() {
            match name.as_str() {
                // It has its own card.
                "profile" => {}
                "laser" | "mill" => {
                    let parts = value.as_object().unwrap().iter();
                    sections.extend(parts.map(|(part, values)| (format!("{name}.{part}"), values)));
                }
                _ => sections.push((name.clone(), value)),
            }
        }
        for (section, values) in &sections {
            for (name, value) in values.as_object().unwrap() {
                let mut fields = editor.fields.iter();
                let field = fields.find(|field| field.section == section && field.name == *name);
                let field = field.unwrap_or_else(|| panic!("{section}.{name} is missing"));
                assert!(!field.description.is_empty(), "{name}");
                assert_eq!(field.kind == Kind::Flag, value.is_boolean(), "{name}");
                assert_eq!(field.kind == Kind::Count, value.is_u64(), "{name}");
                let is_text = matches!(field.kind, Kind::Choice | Kind::Text);
                assert_eq!(is_text, value.is_string(), "{name}");
                assert_eq!(field.kind == Kind::Text, name.ends_with("_gcode"), "{name}");
                if let Some(value) = value.as_str().filter(|_| field.kind == Kind::Choice) {
                    assert!(
                        field
                            .options
                            .iter()
                            .any(|(name, help)| name == value && !help.is_empty())
                    );
                }
            }
        }
        let count: usize = sections
            .iter()
            .map(|(_, s)| s.as_object().unwrap().len())
            .sum();
        assert_eq!(editor.fields.len(), count);
        // As in the type, and not in alphabetical order.
        assert_eq!(editor.fields[0].name, "bed_width_mm");
    }

    #[test]
    fn names_become_labels_with_units() {
        let editor = Editor::new();
        let find = |name| {
            editor
                .fields
                .iter()
                .find(|field| field.name == name)
                .unwrap()
        };
        for (name, label, unit) in [
            ("max_speed_xy_mm_s", "Max speed X, Y", "mm/s"),
            ("max_acceleration_z_mm_s2", "Max acceleration Z", "mm/s²"),
            ("max_jerk_xy_mm_s3", "Max jerk X, Y", "mm/s³"),
            ("jerk_deg_s3", "Jerk", "°/s³"),
            ("nozzle_temperature_c", "Nozzle temperature", "°C"),
            ("infill_density", "Infill density", "%"),
            ("walls", "Walls", ""),
            ("min_layer_time_s", "Min layer time", "s"),
            ("support_angle_deg", "Support angle", "°"),
            ("table_speed_deg_s", "Table speed", "°/s"),
            ("acceleration_deg_s2", "Acceleration", "°/s²"),
            ("infill_pattern", "Infill pattern", ""),
            ("spindle_rpm", "Spindle", "rpm"),
            ("step_over", "Step over", "%"),
            ("full_power", "Full power", ""),
            ("pressure_advance_factor", "Pressure advance factor", ""),
            ("start_gcode", "Start G-code", ""),
        ] {
            assert_eq!((find(name).label.as_str(), find(name).unit), (label, unit));
        }
    }
}

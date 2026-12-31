//! The tool that chooses which overhangs get supports.

use eframe::egui::{self, RichText, Ui};
use slicerin_engine::{SupportChoice, SupportStyle};

use super::form::{self, Number};
use super::help::muted;
use super::{card, warning};
use crate::language::tr;
use crate::studio::{Part, Studio};
use crate::theme;
use crate::view::View;

/// The card of the supports.
#[derive(Debug, Clone, Default)]
pub struct SupportCard {
    /// The angle while the user changes it. It reaches the settings afterwards.
    angle: Option<f64>,
    gap: Option<f64>,
    /// The height between two ties, in the same way.
    tie_height: Option<f64>,
}

/// More would make the page slow, and nobody reads them.
const MOST: usize = 100;

impl SupportCard {
    /// Draws the context of the supports. The overhangs can be clicked in the scene too.
    pub fn show(&mut self, ui: &mut Ui, studio: &mut Studio, part: &Part, view: &mut View) {
        let object = part.summary.object;
        let title = format!("Supports of {}", part.summary.name);
        studio.find_overhangs(true);
        let is_automatic = studio.has_automatic_supports(object);
        let rows: Vec<_> = studio
            .overhangs(object)
            .iter()
            .map(|overhang| overhang.summary.clone())
            .collect();
        let supported = rows.iter().filter(|row| row.is_supported).count();
        let skips = studio.settings().process.support_skip_bridges;
        let mut chosen = None;
        let mut pointed = None;
        card(ui, &title, |ui| {
            let text = "Click an overhang to give it supports or to take them away.";
            ui.label(RichText::new(tr(text)).color(theme::ACCENT_STRONG));
            ui.horizontal_wrapped(|ui| {
                for (name, color) in [
                    ("With supports", theme::SUPPORTED),
                    ("Without supports", theme::OVERHANG),
                    ("Bridges", theme::BRIDGE),
                ] {
                    // A colour and its name stay in the same row.
                    let font = egui::TextStyle::Body.resolve(ui.style());
                    let name = ui
                        .painter()
                        .layout_no_wrap(tr(name).to_string(), font, theme::TEXT);
                    let size = egui::vec2(18.0 + name.size().x, name.size().y);
                    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::hover());
                    let middle = egui::pos2(rect.left() + 6.0, rect.center().y);
                    let square = egui::Rect::from_center_size(middle, egui::Vec2::splat(12.0));
                    ui.painter().rect_filled(square, 3.0, color);
                    let label =
                        egui::WidgetInfo::labeled(egui::WidgetType::Label, true, name.text());
                    response.widget_info(|| label.clone());
                    let start = rect.left_top() + egui::vec2(18.0, 0.0);
                    ui.painter().galley(start, name, theme::TEXT);
                }
            });
            form::row(ui, "Overhangs", |ui| {
                for (name, help, choice, is_enabled) in [
                    (
                        "Mark all",
                        "Gives supports to all overhangs",
                        SupportChoice::All {},
                        rows.iter()
                            .any(|row| !row.is_supported && !(skips && row.is_bridge))
                            || is_automatic && supported > 0,
                    ),
                    (
                        "Clear all",
                        "Takes the supports from all overhangs",
                        SupportChoice::None {},
                        supported > 0,
                    ),
                ] {
                    let button = ui.add_enabled(is_enabled, egui::Button::new(tr(name)));
                    if button.on_hover_text(tr(help)).clicked() {
                        chosen = Some(choice);
                    }
                }
                let automatic = ui.add(theme::choice(&tr("Automatic"), is_automatic));
                let help =
                    "The setting Supports decides for all overhangs, also after the part changes";
                if automatic.on_hover_text(tr(help)).clicked() && !is_automatic {
                    chosen = Some(SupportChoice::Automatic {});
                }
            });
            self.settings(ui, studio);
            ui.separator();
            if rows.is_empty() {
                muted(ui, "Nothing hangs in the air as the part stands now.");
            } else if supported == 0 {
                warning(ui, "No overhang gets supports.");
            }
            for (index, row) in rows.iter().take(MOST).enumerate() {
                let mut is_supported = row.is_supported;
                let [area, height] = [row.area_mm2, row.height_mm];
                let place = format!("{area:.1} mm², {height:.1} mm");
                let mut text = format!("{}. {place}", index + 1);
                if row.is_bridge {
                    text = format!("{text} ({})", tr("bridge"));
                }
                let checkbox = ui.checkbox(&mut is_supported, text);
                let help = "Its area, and its height above the bed";
                let checkbox = checkbox.on_hover_text(tr(help));
                if checkbox.hovered() || checkbox.has_focus() {
                    pointed = Some(index);
                }
                if checkbox.changed() {
                    let at_mm = vec![row.at_mm];
                    chosen = Some(if is_supported {
                        SupportChoice::Add { at_mm }
                    } else {
                        SupportChoice::Remove { at_mm }
                    });
                }
            }
            if rows.len() > MOST {
                muted(
                    ui,
                    "Only the largest ones are in the list. Click the others in the scene.",
                );
            }
            ui.separator();
            let name = tr("Also colour the overhangs without this tool");
            ui.checkbox(&mut view.has_overhangs, name);
        });
        view.listed_overhang = pointed;
        if let Some(choice) = chosen {
            studio.choose_supports(object, choice);
        }
    }

    /// The settings that matter most here. The page of the settings has all of them.
    fn settings(&mut self, ui: &mut Ui, studio: &mut Studio) {
        let mut settings = *studio.settings();
        let process = &mut settings.process;
        form::row(ui, "Form", |ui| {
            for (name, help, style) in [
                (
                    "Lines",
                    "Sheets of lines, straight down. They hold up any shape firmly.",
                    SupportStyle::Lines,
                ),
                (
                    "Organic",
                    "Branches that become thicker and join on their way down, around the part. They touch it less, need less material and are easier to remove.",
                    SupportStyle::Organic,
                ),
            ] {
                let is_chosen = process.support_style == style;
                let button = ui.add(theme::choice(&tr(name), is_chosen));
                if button.on_hover_text(tr(help)).clicked() {
                    process.support_style = style;
                }
            }
        });
        let mut angle = self.angle.unwrap_or(process.support_angle_deg);
        let number = Number {
            is_live: false,
            ..Number::new(&mut angle, "°", 0.5)
        };
        let field = form::number(ui, "From an angle of", number);
        let field = field.on_hover_text(tr(
            "Surfaces that lean more than this from the vertical are overhangs, which need supports, in degrees.",
        ));
        if field.dragged() && field.changed() {
            self.angle = Some(angle.clamp(0.0, 89.0));
        } else if field.changed() || field.drag_stopped() {
            process.support_angle_deg = angle.clamp(0.0, 89.0);
            self.angle = None;
        }
        let mut gap = self.gap.unwrap_or(process.support_air_mm);
        let number = Number {
            is_live: false,
            ..Number::new(&mut gap, " mm", 0.01)
        };
        let field = form::number(ui, "Gap above", number);
        let field = field.on_hover_text(tr(
            "Air between the supports and what they hold up. With zero they touch. If they are hard to remove, try 0.1 or 0.2 mm.",
        ));
        let gap = gap.clamp(0.0, 10.0);
        if field.dragged() && field.changed() {
            self.gap = Some(gap);
        } else if field.changed() || field.drag_stopped() {
            process.support_air_mm = gap;
            self.gap = None;
        }
        let name = tr("Skip bridges");
        let help = "Overhangs that are held at both ends, up to 30 mm long, get no supports when all are marked at once. A click still adds them.";
        ui.checkbox(&mut process.support_skip_bridges, name)
            .on_hover_text(tr(help));
        let name = tr("Hold on to the supports");
        let help = "At regular heights, a line joins each support with the nearest place of the outline of the part, so that it does not fall over. The lines leave small marks.";
        ui.checkbox(&mut process.support_ties, name)
            .on_hover_text(tr(help));
        if process.support_ties {
            let mut height = self.tie_height.unwrap_or(process.support_tie_height_mm);
            let number = Number {
                is_live: false,
                ..Number::new(&mut height, " mm", 0.1)
            };
            let field = form::number(ui, "Every", number);
            let height = height.max(0.1);
            if field.dragged() && field.changed() {
                self.tie_height = Some(height);
            } else if field.changed() || field.drag_stopped() {
                process.support_tie_height_mm = height;
                self.tie_height = None;
            }
        }
        if settings != *studio.settings() {
            studio.use_settings(settings);
        }
    }
}

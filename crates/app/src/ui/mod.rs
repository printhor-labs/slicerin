//! The panels around the scene.

pub mod chat;
mod help;
mod model;
mod photos;
pub mod printer;
pub mod result;
pub mod saved;
mod settings;
mod shapes;
mod walk;

use help::card;
pub use model::{ModelPage, ModelRequest};
pub use photos::Cameras;
pub use result::ResultPage;
pub use settings::Editor;

use eframe::egui::{self, RichText, Sense, Stroke, Ui, vec2};

use crate::language::tr;
use crate::theme;

/// The steps from a model to a print, in order. Each one is a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    /// Open and place the part.
    #[default]
    Model,
    /// The printer.
    Machine,
    /// The filament.
    Material,
    /// How to print.
    Process,
    /// The layers and the G-code.
    Result,
}

impl Page {
    /// All pages.
    pub const ALL: [Self; 5] = [
        Self::Model,
        Self::Machine,
        Self::Material,
        Self::Process,
        Self::Result,
    ];

    /// Its name for the user.
    pub fn title(self) -> &'static str {
        match self {
            Self::Model => "Model",
            Self::Machine => "Printer",
            Self::Material => "Filament",
            Self::Process => "Process",
            Self::Result => "Slice",
        }
    }
}

/// How much space there is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Room {
    /// A desktop or a tablet: the page is beside the scene.
    Wide,
    /// An upright phone: the page is below the scene, or takes its place.
    Upright,
    /// A phone on its side: little height.
    Low,
}

impl Room {
    /// The one for a window of this size, in points.
    pub fn of(size: egui::Vec2) -> Self {
        if size.x < 720.0 {
            Self::Upright
        } else if size.y < 500.0 {
            Self::Low
        } else {
            Self::Wide
        }
    }
}

/// The step of a page on a phone: a number above a name.
pub fn tab(
    ui: &mut Ui,
    width: f32,
    number: usize,
    page: Page,
    is_current: bool,
    is_done: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 50.0), Sense::click());
    response.widget_info(|| {
        let kind = egui::Role::Button;
        egui::WidgetInfo::selected(kind, true, is_current, tr(page.title()))
    });
    let painter = ui.painter();
    if is_current || response.has_focus() {
        painter.rect_filled(rect.shrink(2.0), 10.0, theme::ACCENT_SOFT);
    }
    let color = if is_current {
        theme::ACCENT_STRONG
    } else {
        theme::MUTED
    };
    number_in_circle(
        painter,
        rect.center_top() + vec2(0.0, 16.0),
        number,
        is_current,
        is_done,
    );
    let place = rect.center_bottom() - vec2(0.0, 12.0);
    let font = egui::FontId::proportional(12.5);
    let center = egui::Align2::CENTER_CENTER;
    painter.text(place, center, tr(page.title()), font, color);
    response.clicked()
}

fn number_in_circle(
    painter: &egui::Painter,
    center: egui::Pos2,
    number: usize,
    is_current: bool,
    is_done: bool,
) {
    let (circle, ink) = if is_current {
        (theme::ACCENT, theme::ON_ACCENT)
    } else if is_done {
        (theme::OK_SOFT, theme::OK)
    } else {
        (theme::SURFACE_3, theme::MUTED)
    };
    painter.circle_filled(center, 11.0, circle);
    let font = egui::FontId::proportional(12.5);
    painter.text(center, egui::Align2::CENTER_CENTER, number, font, ink);
}

/// The step of a page: a number and a name inside a pill.
pub fn step(ui: &mut Ui, number: usize, page: Page, is_current: bool, is_done: bool) -> bool {
    let (color, fill, border) = if is_current {
        (theme::ACCENT_STRONG, theme::ACCENT_SOFT, theme::ACCENT)
    } else {
        let none = egui::Color32::TRANSPARENT;
        (theme::MUTED, none, none)
    };
    let font = egui::TextStyle::Button.resolve(ui.style());
    let title = ui.painter().layout_no_wrap(tr(page.title()), font, color);
    const HEIGHT: f32 = 32.0;
    let size = vec2(title.size().x + 48.0, HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        let kind = egui::Role::Button;
        egui::WidgetInfo::selected(kind, true, is_current, tr(page.title()))
    });
    let fill = if response.hovered() && !is_current {
        theme::SURFACE_2
    } else {
        fill
    };
    let border = if response.has_focus() {
        theme::ACCENT
    } else {
        border
    };
    let painter = ui.painter();
    let (stroke, middle) = (Stroke::new(1.0, border), egui::StrokeKind::Inside);
    painter.rect(rect, HEIGHT / 2.0, fill, stroke, middle);
    let center = rect.left_center() + vec2(HEIGHT / 2.0, 0.0);
    number_in_circle(painter, center, number, is_current, is_done);
    let place = egui::pos2(rect.left() + 34.0, center.y - title.size().y / 2.0);
    painter.galley(place, title, color);
    response
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

/// Tells what a part of the interface is, for the accessible version.
pub fn landmark(ui: &Ui, role: egui::Role, name: &str) {
    ui.ctx().accesskit_node_builder(ui.unique_id(), |node| {
        node.set_role(role);
        if !name.is_empty() {
            node.set_label(name);
        }
    });
}

/// A title that the accessible version shows as one.
pub fn heading(ui: &mut Ui, text: &str) -> egui::Response {
    let label = egui::Label::new(RichText::new(text).heading()).truncate();
    let label = ui.add(label);
    ui.ctx().accesskit_node_builder(label.id, |node| {
        node.set_role(egui::Role::Heading);
        node.set_label(text);
    });
    label
}

/// A name on the left, which is translated, and a value on the right.
fn fact(ui: &mut Ui, name: &str, value: impl Into<String>) {
    ui.spacing_mut().interact_size.y = 20.0;
    ui.horizontal(|ui| {
        landmark(ui, egui::Role::Paragraph, "");
        ui.label(RichText::new(tr(name)).color(theme::MUTED));
        let layout = egui::Layout::right_to_left(egui::Align::Center);
        ui.with_layout(layout, |ui| ui.label(value.into()));
    });
}

/// Something that the user should look at. It is translated here.
fn warning(ui: &mut Ui, text: &str) -> egui::Response {
    let text = RichText::new(tr(text)).color(theme::WARN);
    ui.add(egui::Label::new(text).wrap())
}

/// Texts that the search of literals does not find, for the test of the translations.
#[cfg(test)]
pub(crate) fn texts() -> impl Iterator<Item = String> {
    let help = help::texts().map(str::to_owned);
    settings::texts().into_iter().chain(help)
}

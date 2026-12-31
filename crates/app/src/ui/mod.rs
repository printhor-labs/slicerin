//! The panels around the scene.

pub mod chat;
mod form;
mod help;
mod model;
mod photos;
pub mod printer;
pub mod result;
pub mod saved;
pub mod selection;
mod settings;
mod shapes;
mod supports;
pub mod tools;
mod walk;

use help::card;
pub use model::{ModelPage, ModelRequest};
pub use photos::Cameras;
pub use result::ResultPage;
pub use settings::Editor;

use eframe::egui::{self, RichText, Sense, Stroke, Ui, vec2};
use slicerin_engine::Profile;

use crate::language::tr;
use crate::studio::Studio;
use crate::theme;

/// The steps from a model to a print, in order. Each one is a page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Page {
    /// Open and place the part.
    #[default]
    Model,
    /// The kind of machine and its settings.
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

    /// Its name for the user, which depends on the machine.
    pub fn title(self, profile: Profile) -> &'static str {
        match (self, profile) {
            (Self::Model, _) => "Model",
            (Self::Machine, _) => "Machine",
            (Self::Material, Profile::Printer) => "Filament",
            (Self::Material, Profile::Laser) => "Sheet",
            (Self::Material, Profile::Mill) => "Tools",
            (Self::Process, _) => "Process",
            (Self::Result, Profile::Printer) => "Slice",
            (Self::Result, _) => "Path",
        }
    }
}

/// The card with the kinds of machine. Each one has its own settings, and they are all kept.
pub fn choose_profile(ui: &mut Ui, studio: &mut Studio) {
    let current = studio.settings().profile;
    let mut chosen = current;
    card(ui, "Kind of machine", |ui| {
        ui.horizontal_wrapped(|ui| {
            for profile in Profile::ALL {
                let (name, help) = match profile {
                    Profile::Printer => ("3D printing", "Builds the part in layers of filament"),
                    Profile::Laser => ("Laser cutting", "Cuts and engraves flat sheets"),
                    Profile::Mill => (
                        "Milling",
                        "Removes material from a block or a board with a turning cutter",
                    ),
                };
                let button = ui.add(theme::choice(&tr(name), profile == current));
                if button.on_hover_text(tr(help)).clicked() {
                    chosen = profile;
                }
            }
        });
        let text = match current {
            Profile::Printer => return,
            Profile::Laser => {
                "The values are only a start for plywood of 3 mm. Try yours on a piece of the same sheet, \
                 and never leave a laser alone."
            }
            Profile::Mill => {
                "The values are only a start for soft wood and plastic. Take yours from the maker of the \
                 cutter, and try the program in the air first."
            }
        };
        help::muted(ui, text);
    });
    if chosen != current {
        studio.draft.profile = chosen;
        studio.commit_draft();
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

    /// The one that the page has now.
    pub fn current(ctx: &egui::Context) -> Self {
        let chosen = ctx.data(|data| data.get_temp::<(Self, f32)>(egui::Id::NULL));
        chosen.map_or_else(|| Self::of(ctx.content_rect().size()), |(room, _)| room)
    }

    /// Chooses the one for the page. The keyboard of a tablet takes half of the height, but the controls stay where they
    /// are while the user writes: another layout would draw the field somewhere else, and it would lose the focus.
    pub fn choose(ctx: &egui::Context, size: egui::Vec2, is_typing: bool) -> Self {
        ctx.data_mut(|data| {
            let before = data.get_temp::<(Self, f32)>(egui::Id::NULL);
            let kept = before.filter(|(_, width)| is_typing && *width == size.x);
            let room = kept.map_or_else(|| Self::of(size), |(room, _)| room);
            data.insert_temp(egui::Id::NULL, (room, size.x));
            room
        })
    }
}

/// The usual button to copy something: two sheets, one over the other.
pub fn copy_button(ui: &mut Ui) -> egui::Response {
    let side = ui.spacing().interact_size.y;
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, ui.is_enabled(), tr("Copy")));
    let is_active = response.hovered() || response.has_focus();
    let painter = ui.painter();
    if is_active {
        painter.rect_filled(rect, 6.0, theme::SURFACE_3);
    }
    let color = if is_active { theme::TEXT } else { theme::MUTED };
    let stroke = egui::Stroke::new(1.5, color);
    let sheet = |shift: f32| {
        let center = rect.center() + egui::Vec2::splat(shift);
        egui::Rect::from_center_size(center, vec2(9.0, 11.0))
    };
    // Only what the front one leaves of the back one: its upper left corner.
    let back = sheet(-2.0);
    let corner = [
        back.left_bottom() + vec2(1.0, -2.0),
        back.left_bottom() + vec2(0.0, -3.0),
        back.left_top() + vec2(0.0, 1.5),
        back.left_top() + vec2(1.5, 0.0),
        back.right_top() + vec2(-3.0, 0.0),
        back.right_top() + vec2(-2.0, 1.0),
    ];
    painter.add(egui::Shape::line(corner.to_vec(), stroke));
    painter.rect_stroke(sheet(2.0), 2.0, stroke, egui::StrokeKind::Middle);
    response
}

/// The step of a page on a phone: a number above a name.
pub fn tab(
    ui: &mut Ui,
    width: f32,
    number: usize,
    title: &str,
    is_current: bool,
    is_done: bool,
) -> bool {
    let (rect, response) = ui.allocate_exact_size(vec2(width, 50.0), Sense::click());
    response.widget_info(|| {
        let kind = egui::Role::Button;
        egui::WidgetInfo::selected(kind, true, is_current, tr(title))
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
    painter.text(place, center, tr(title), font, color);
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
pub fn step(ui: &mut Ui, number: usize, title: &str, is_current: bool, is_done: bool) -> bool {
    let (color, fill, border) = if is_current {
        (theme::ACCENT_STRONG, theme::ACCENT_SOFT, theme::ACCENT)
    } else {
        let none = egui::Color32::TRANSPARENT;
        (theme::MUTED, none, none)
    };
    let font = egui::TextStyle::Button.resolve(ui.style());
    let text = ui.painter().layout_no_wrap(tr(title), font, color);
    const HEIGHT: f32 = 32.0;
    let size = vec2(text.size().x + 48.0, HEIGHT);
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| {
        let kind = egui::Role::Button;
        egui::WidgetInfo::selected(kind, true, is_current, tr(title))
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
    let place = egui::pos2(rect.left() + 34.0, center.y - text.size().y / 2.0);
    painter.galley(place, text, color);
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

/// The width of a text in one line, in points.
fn text_width(ui: &Ui, text: &str, style: egui::TextStyle) -> f32 {
    let font = style.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(text.to_owned(), font, theme::TEXT);
    galley.size().x
}

/// A name on the left, which is translated, and a value on the right, or below if there is no space.
fn fact(ui: &mut Ui, name: &str, value: impl Into<String>) {
    ui.spacing_mut().interact_size.y = 20.0;
    let (name, value) = (tr(name), value.into());
    let widths = [&name, &value].map(|text| text_width(ui, text, egui::TextStyle::Body));
    let fits = widths[0] + widths[1] + ui.spacing().item_spacing.x <= ui.available_width();
    let name = RichText::new(name).color(theme::MUTED);
    let show = |ui: &mut Ui| {
        landmark(ui, egui::Role::Paragraph, "");
        ui.label(name);
        let layout = if fits {
            egui::Layout::right_to_left(egui::Align::Center)
        } else {
            egui::Layout::top_down(egui::Align::Max)
        };
        ui.with_layout(layout, |ui| ui.label(value));
    };
    if fits {
        ui.horizontal(show);
    } else {
        ui.vertical(show);
    }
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

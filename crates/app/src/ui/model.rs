//! The page of the parts: which there are, and of the selected one its size, its defects and its
//! place on the bed.

use std::cell::Cell;
use std::f64::consts::PI;

use eframe::egui::{self, Button, DragValue, RichText, Ui};
use slicerin_engine::{ArrangeBy, DefectName, ModelFormat, ObjectId, Placement, Rotation3, Vec3};

use super::help::muted;
use super::photos::{Cameras, PhotosCard};
use super::settings::tidy;
use super::{card, fact, shapes, warning};
use crate::host::Frame;
use crate::language::tr;
use crate::studio::{Part, Studio};
use crate::theme;
use crate::view::View;

/// The page of the parts.
pub struct ModelPage {
    /// The next turn, in degrees.
    angle: f64,
    /// Values being dragged. They reach the document when the user lets go.
    draft: Option<Placement>,
    /// The name as it is being written.
    name: Option<String>,
    photos: PhotosCard,
}

/// What the user wants from the page.
#[derive(Debug, Clone, PartialEq)]
pub enum ModelRequest {
    /// To choose files.
    Open,
    /// To take a photo.
    TakePhoto,
    /// To turn the camera of the page on or off.
    Film(bool),
    /// To choose photos that were taken before.
    ChoosePhotos,
    /// To save the collected photos outside of the page, or to share them.
    SavePhotos,
    /// To save a file with this name and content.
    Save(String, Vec<u8>),
}

impl Default for ModelPage {
    fn default() -> Self {
        Self {
            angle: 90.0,
            draft: None,
            name: None,
            photos: PhotosCard::default(),
        }
    }
}

impl ModelPage {
    /// Shows another picture of the camera.
    pub fn show_film(&mut self, context: &egui::Context, frame: &Frame) {
        self.photos.show_film(context, frame);
    }

    /// The camera is off.
    pub fn forget_film(&mut self) {
        self.photos.forget_film();
    }

    /// Draws the page. Returns what the user wants from the host.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        studio: &mut Studio,
        view: &mut View,
        cameras: Cameras,
    ) -> Option<ModelRequest> {
        if studio.photos().is_filming() {
            // The camera needs all of the page.
            return self.photos.show(ui, studio, cameras);
        }
        let Some(part) = studio.part().cloned() else {
            // Who collects photos does not need the rest now.
            let is_collecting = !studio.photos().is_empty();
            let is_first = is_collecting || cameras.has_app;
            let asked = is_first
                .then(|| self.photos.show(ui, studio, cameras))
                .flatten();
            let opens = card(ui, "Choose a model", |ui| {
                ui.label(tr(if cameras.has_app {
                    "Open the parts to make: 3MF, STL or PLY files, SVG or DXF drawings, or the points of a \
                     3D scan."
                } else {
                    "Open the parts to make: 3MF, STL or PLY files, SVG or DXF drawings, or the points of a \
                     3D scan. You can also drop them here."
                }));
                muted(
                    ui,
                    "Files stay on your computer: everything is calculated here.",
                );
                ui.add(theme::primary(&tr("Choose files…"))).clicked()
            });
            let asked = if is_first {
                asked
            } else {
                self.photos.show(ui, studio, cameras)
            };
            super::choose_profile(ui, studio);
            shapes::create(ui, studio);
            return opens.then_some(ModelRequest::Open).or(asked);
        };
        let mut request = list(ui, studio, &part);
        if !studio.photos().is_empty() {
            request = self.photos.show(ui, studio, cameras).or(request);
        }
        if studio.part().map(|part| part.summary.object) != Some(part.summary.object) {
            // The rest of the page is about the other part from the next picture on.
            self.draft = None;
            self.name = None;
            ui.ctx().request_repaint();
            return request;
        }
        theme::card(ui, &part.summary.name, |ui| {
            self.rename(ui, studio, &part);
            describe(ui, &part);
            ui.horizontal_wrapped(|ui| {
                let one = Some(part.summary.object);
                if let Some(file) = export(ui, studio, one) {
                    request = Some(file);
                }
                if ui
                    .button(RichText::new(tr("Remove")).color(theme::ERROR))
                    .clicked()
                {
                    studio.remove();
                }
            });
        });
        shapes::dimensions(ui, studio);
        card(ui, "Position and size", |ui| self.place(ui, studio, &part));
        card(ui, "Orientation", |ui| self.turn(ui, studio, &part, view));
        shapes::create(ui, studio);
        request
    }

    fn rename(&mut self, ui: &mut Ui, studio: &mut Studio, part: &Part) {
        ui.horizontal(|ui| {
            let label = ui.label(RichText::new(tr("Name")).color(theme::MUTED));
            let mut name = self
                .name
                .take()
                .unwrap_or_else(|| part.summary.name.clone());
            let field = egui::TextEdit::singleline(&mut name)
                .id_salt("name of the part")
                .char_limit(200)
                .desired_width(f32::INFINITY);
            let field = ui.add(field).labelled_by(label.id);
            if field.lost_focus() {
                let is_given_up = ui.input(|input| input.key_pressed(egui::Key::Escape));
                if !is_given_up && !name.trim().is_empty() && name.trim() != part.summary.name {
                    studio.rename(&name);
                }
            } else if field.has_focus() {
                self.name = Some(name);
            }
        });
    }

    fn place(&mut self, ui: &mut Ui, studio: &mut Studio, part: &Part) {
        let before = part.summary.placement;
        let mut after = self.draft.unwrap_or(before);
        let is_done = Cell::new(false);
        let edit = |ui: &mut Ui, name: &str, value: &mut f64, speed: f64, unit: &str| {
            let widget = DragValue::new(value)
                .max_decimals(3)
                .custom_formatter(|value, _| tidy(value).to_string())
                .update_while_editing(false)
                .suffix(unit.to_owned());
            let label = ui.label(RichText::new(tr(name)).color(theme::MUTED));
            let response = theme::number(ui, 82.0, speed, widget).labelled_by(label.id);
            let has_ended = response.changed() && !response.dragged() || response.drag_stopped();
            is_done.set(is_done.get() || has_ended);
            response.changed()
        };
        ui.horizontal(|ui| {
            let [x, y] = &mut after.offset_mm;
            edit(ui, "X", x, 0.2, " mm");
            edit(ui, "Y", y, 0.2, " mm");
        });
        let text = "From the middle of the bed. You can also drag the part.";
        ui.label(RichText::new(tr(text)).small().color(theme::MUTED));
        ui.horizontal(|ui| {
            // All sides keep their proportions.
            let old = after.scale[0];
            let mut percent = (old * 1e5).round() / 1e3;
            if edit(ui, "Scale", &mut percent, 0.5, " %") {
                let [smallest, largest] = Placement::SCALES;
                let factor = (percent / 100.0).clamp(smallest, largest) / old;
                after.scale = after.scale.map(|side| side * factor);
            }
            let is_changed = !before.is_default();
            if ui
                .add_enabled(is_changed, Button::new(tr("Reset")))
                .clicked()
            {
                after = Placement::default();
                is_done.set(true);
            }
        });
        let is_done = is_done.get();
        self.draft = (after != before && !is_done).then_some(after);
        if is_done {
            studio.place(after);
        }
    }

    fn turn(&mut self, ui: &mut Ui, studio: &mut Studio, part: &Part, view: &mut View) {
        let text =
            "Drag a ring around the part, or use these buttons. The part turns about its middle.";
        muted(ui, text);
        let before = part.summary.placement;
        let old = before.rotation().unwrap_or(Rotation3::IDENTITY);
        let is_turned = before.rotation != Placement::default().rotation;
        let mut wanted = None;
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(RichText::new(tr("Turn by")).color(theme::MUTED));
            let angle = DragValue::new(&mut self.angle)
                .range(0.0..=360.0)
                .max_decimals(2)
                .suffix("°");
            theme::number(ui, 58.0, 1.0, angle).labelled_by(label.id);
            let original = Button::new(tr("Original orientation"));
            if ui.add_enabled(is_turned, original).clicked() {
                wanted = Some(Rotation3::IDENTITY);
            }
        });
        for (name, axis, color) in [
            ("X", Vec3::X, theme::AXES[0]),
            ("Y", Vec3::Y, theme::AXES[1]),
            ("Z", Vec3::Z, theme::AXES[2]),
        ] {
            ui.horizontal(|ui| {
                ui.label(RichText::new(name).color(color).strong());
                for (sign, label, spoken) in [
                    (-1.0, "-", format!("Turn {name} back")),
                    (1.0, "+", format!("Turn {name}")),
                ] {
                    let text = format!("{label}{}°", tidy(self.angle));
                    let button = Button::new(text).min_size(egui::vec2(72.0, 0.0));
                    let help = tr(&format!("Turn about the axis {name}"));
                    let button = ui.add(button).on_hover_text(help);
                    // The angle alone would say little to who cannot see the rest.
                    button.widget_info(|| {
                        egui::WidgetInfo::labeled(egui::Role::Button, true, tr(&spoken))
                    });
                    if button.clicked() {
                        let angle = sign * self.angle * PI / 180.0;
                        wanted = Rotation3::from_axis_angle(axis, angle).map(|turn| turn * old);
                    }
                }
            });
        }
        if let Some(rotation) = wanted {
            studio.place(Placement {
                rotation: rotation.quaternion(),
                ..before
            });
        }
        let name = tr("Lay on a face");
        if ui
            .add(theme::choice(&name, view.is_choosing_face))
            .clicked()
        {
            view.is_choosing_face = !view.is_choosing_face;
        }
        if view.is_choosing_face {
            let text = "Click the face of the part that will lie on the bed.";
            ui.label(RichText::new(tr(text)).color(theme::ACCENT_STRONG));
        }
    }
}

/// Buttons that save a part, or all of them, for other programs.
fn export(ui: &mut Ui, studio: &mut Studio, part: Option<ObjectId>) -> Option<ModelRequest> {
    let mut request = None;
    for (name, format, help) in [
        (
            "Save 3MF",
            ModelFormat::ThreeMf,
            "An open format that keeps units, names and exact coordinates",
        ),
        (
            "Save STL",
            ModelFormat::Stl,
            "For programs that read nothing else. It has no units: they are millimetres",
        ),
    ] {
        let name = match part {
            Some(_) => name.to_owned(),
            None => format!("{name} of all"),
        };
        if ui.button(tr(&name)).on_hover_text(tr(help)).clicked()
            && let Some((name, content)) = studio.export(part, format)
        {
            request = Some(ModelRequest::Save(name, content));
        }
    }
    request
}

/// The parts on the bed. Returns what the user wants from the host.
fn list(ui: &mut Ui, studio: &mut Studio, selected: &Part) -> Option<ModelRequest> {
    let title = match studio.parts().len() {
        1 => "1 part on the bed".to_owned(),
        count => format!("{count} parts on the bed"),
    };
    card(ui, &title, |ui| {
        let mut chosen = None;
        if studio.parts().len() > 1 {
            for part in studio.parts() {
                let object = part.summary.object;
                // The number tells parts with the same name apart.
                let text = format!("{}. {}", object.0, part.summary.name);
                let button = theme::choice(&text, object == selected.summary.object).truncate();
                if ui.add(button).clicked() {
                    chosen = Some(object);
                }
            }
        }
        if let Some(object) = chosen {
            studio.select(object);
        }
        let mut request = None;
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("Add…")).clicked() {
                request = Some(ModelRequest::Open);
            }
            if studio.parts().len() > 1
                && ui
                    .button(tr("Arrange"))
                    .on_hover_text(tr("Move all parts next to each other"))
                    .clicked()
            {
                studio.arrange(ArrangeBy::Boxes);
            }
            if studio.parts().len() > 1
                && ui
                    .button(tr("Nest"))
                    .on_hover_text(tr(
                        "Fit all parts into each other by their outlines, to save material",
                    ))
                    .clicked()
            {
                studio.arrange(ArrangeBy::Outlines);
            }
            if studio.parts().len() > 1
                && let Some(file) = export(ui, studio, None)
            {
                request = Some(file);
            }
        });
        request
    })
}

fn describe(ui: &mut Ui, part: &Part) {
    let found = &part.measurements;
    let [x, y, z] = found.size_mm;
    fact(ui, "Size", format!("{x:.2} × {y:.2} × {z:.2} mm"));
    if let Some(volume) = found.volume_mm3 {
        fact(ui, "Volume", format!("{:.2} cm³", volume / 1000.0));
    }
    fact(ui, "Triangles", found.triangles.to_string());
    for scan in &found.scans {
        fact(ui, "Scan", tr(&format!("{} points", scan.points)));
        let distance = format!("{:.2} mm", scan.largest_distance_mm);
        fact(ui, "99 % of points within", distance);
        fact(ui, "Smallest detail", format!("{:.2} mm", scan.detail_mm));
        if let Some(photos) = &scan.photos {
            fact(ui, "Photos", photos.used.to_string());
            fact(
                ui,
                "Points are off by about",
                format!("{:.2} mm", photos.error_mm),
            );
            if photos.outlines >= 0.1 {
                let share = 100.0 * photos.outlines;
                let text = format!(
                    "{share:.0} % of the points come only from the outlines of the object, because its \
                     surface is plain or shiny. Hollows do not appear there. Photos from higher up make \
                     its top more exact."
                );
                warning(ui, &text);
            }
            if !photos.left_out.is_empty() {
                let names = photos
                    .left_out
                    .iter()
                    .map(|photo| format!("{}: {}", photo.file, tr(&photo.reason)));
                let names: Vec<_> = names.collect();
                warning(
                    ui,
                    &format!("Photos that were left out: {}.", names.join("; ")),
                );
            }
        }
        if scan.guessed >= 0.01 {
            let share = 100.0 * scan.guessed;
            let text = format!(
                "Nothing was measured on {share:.0} % of the surface. Its shape there is a guess."
            );
            warning(ui, &text);
        }
    }
    if !found.is_inside_machine {
        let text = "The part is not entirely inside the machine. Move it, turn it or scale it.";
        warning(ui, text);
    }
    for defect in &found.defects {
        let name = match defect.kind {
            DefectName::OpenEdge => "edges of holes",
            DefectName::MisorientedEdge => "edges between triangles that face opposite sides",
            DefectName::CrowdedEdge => "edges with more than two triangles",
            DefectName::PinchedVertex => "points where parts only touch",
        };
        warning(ui, &format!("The surface has {} {name}.", defect.count));
    }
}

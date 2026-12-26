//! The card that collects photos of an object: everything happens in it, without other pages.

use std::collections::HashMap;

use eframe::egui::{
    self, Align2, Button, Color32, ColorImage, Context, CornerRadius, FontId, Pos2, ProgressBar,
    Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2, vec2,
};
use slicerin_engine::{CheckedPhoto, PhotoCheck, PhotoHint, PhotoPlace, PhotoVerdict};

use super::help::{card, muted};
use super::model::ModelRequest;
use crate::host::Frame;
use crate::language::tr;
use crate::photos::Shot;
use crate::studio::Studio;
use crate::theme;

/// The fewest photos that usually give a good result.
const ENOUGH: usize = 20;

/// The cameras that the host offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Cameras {
    /// The device has a program for photos, which can be opened: a phone.
    pub has_app: bool,
    /// The page can show the picture of a camera.
    pub can_film: bool,
}

/// What the card remembers.
#[derive(Default)]
pub struct PhotosCard {
    film: Option<TextureHandle>,
    /// The small pictures, by the identifier of the photo.
    small: HashMap<u32, TextureHandle>,
    /// The photo that the user wants to see. By default it is the last one.
    chosen: Option<u32>,
    /// The number of photos at the last look, to show new ones.
    count: usize,
}

impl PhotosCard {
    /// Shows another picture of the camera.
    pub fn show_film(&mut self, context: &Context, frame: &Frame) {
        let size = [frame.width, frame.height];
        if frame.rgba.len() != 4 * size[0] * size[1] {
            return;
        }
        let image = ColorImage::from_rgba_unmultiplied(size, &frame.rgba);
        match &mut self.film {
            Some(texture) => texture.set(image, TextureOptions::LINEAR),
            None => {
                self.film = Some(context.load_texture("film", image, TextureOptions::LINEAR));
            }
        }
    }

    /// The camera is off.
    pub fn forget_film(&mut self) {
        self.film = None;
    }

    /// Draws it. Returns what the user wants from the host.
    pub fn show(
        &mut self,
        ui: &mut Ui,
        studio: &mut Studio,
        cameras: Cameras,
    ) -> Option<ModelRequest> {
        let count = studio.photos().len();
        if self.count != count {
            self.count = count;
            self.chosen = None;
            let shots = studio.photos().shots();
            self.small
                .retain(|id, _| shots.iter().any(|shot| shot.id == *id));
        }
        let is_filming = studio.photos().is_filming();
        let title = if count > 0 || is_filming {
            "Photos of an object"
        } else {
            "Copy an object from photos"
        };
        card(ui, title, |ui| {
            if is_filming {
                return self.film(ui, studio);
            }
            if count == 0 {
                return start(ui, studio, cameras);
            }
            let retake = self.photo(ui, studio, cameras);
            self.strip(ui, studio);
            progress(ui, studio);
            buttons(ui, studio, cameras).or(retake)
        })
    }

    /// The camera and its buttons, which are next to it if there is little height.
    fn film(&mut self, ui: &mut Ui, studio: &mut Studio) -> Option<ModelRequest> {
        let window = ui.ctx().content_rect().size();
        let width = ui.available_width();
        if window.y > 500.0 || width < 480.0 {
            // The title above it and two rows of buttons below it stay on the screen.
            let height = ui.clip_rect().height() - 4.0 * ui.spacing().interact_size.y;
            self.picture(ui, studio, vec2(width, height.clamp(120.0, 520.0)));
            return self.controls(ui, studio);
        }
        ui.horizontal_top(|ui| {
            self.picture(ui, studio, vec2(0.5 * width, 0.5 * window.y));
            ui.vertical(|ui| self.controls(ui, studio)).inner
        })
        .inner
    }

    /// The picture of the camera with what to do. A touch on it takes a photo.
    fn picture(&self, ui: &mut Ui, studio: &mut Studio, most: Vec2) {
        let photos = studio.photos();
        let hint = photos.hint();
        let (text, color) = match hint {
            _ if self.film.is_none() => ("The camera starts…".to_owned(), theme::MUTED),
            None => ("Hold the camera still.".to_owned(), theme::MUTED),
            Some(hint @ PhotoHint::Take) if photos.is_automatic() => (hint.to_string(), theme::OK),
            Some(PhotoHint::Take) => ("Good. Take the photo.".to_owned(), theme::OK),
            // Whoever has gone around needs to know what comes next.
            Some(PhotoHint::MoveOn) if photos.check().gaps.is_empty() && !photos.is_empty() => {
                (photos.check().next.to_string(), theme::ACCENT_STRONG)
            }
            Some(hint) => (hint.to_string(), theme::ACCENT_STRONG),
        };
        let text = tr(&text);

        let shape = self
            .film
            .as_ref()
            .map_or(vec2(4.0, 3.0), |film| film.resolution_vec2());
        let size = shape * (most.x / shape.x).min(most.y / shape.y);
        let (rect, response) = ui.allocate_exact_size(size, Sense::click());
        let label = text.clone();
        response.widget_info(move || {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                true,
                format!("{}: {label}", tr("Camera")),
            )
        });
        let painter = ui.painter().with_clip_rect(rect);
        let round = CornerRadius::same(8);
        painter.rect_filled(rect, round, theme::INPUT);
        if let Some(film) = &self.film {
            egui::Image::new(film)
                .corner_radius(round)
                .paint_at(ui, rect);
        }
        let stroke = Stroke::new(3.0, color);
        painter.rect_stroke(rect, round, stroke, StrokeKind::Inside);
        let font = FontId::proportional(16.0);
        let galley = painter.layout(text, font, color, rect.width() - 24.0);
        let place = Pos2::new(rect.left() + 12.0, rect.bottom() - galley.size().y - 10.0);
        let behind = Rect::from_min_size(place, galley.size()).expand(6.0);
        painter.rect_filled(behind, 6.0, theme::BACKGROUND.gamma_multiply(0.8));
        painter.galley(place, galley, color);
        let radius = (0.16 * rect.width().min(rect.height())).clamp(26.0, 48.0);
        let middle = rect.right_top() + vec2(-radius - 10.0, radius + 10.0);
        painter.circle_filled(middle, radius + 6.0, theme::BACKGROUND.gamma_multiply(0.8));
        ring(&painter, middle, radius, photos.check(), photos.here());

        if response.clicked() {
            studio.photos_mut().shoot();
        }
    }

    /// What to press while the camera is on, and the photos that it took.
    fn controls(&mut self, ui: &mut Ui, studio: &mut Studio) -> Option<ModelRequest> {
        let mut request = None;
        let photos = studio.photos();
        let (count, is_enough) = (photos.len(), photos.check().is_enough);
        let row = egui::Layout::right_to_left(egui::Align::Center);
        let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(size, row, |ui| {
            if ui.button(tr("Close the camera")).clicked() {
                request = Some(ModelRequest::Film(false));
            }
            if wide(ui, theme::primary(&tr("Take the photo"))) {
                studio.photos_mut().shoot();
            }
        });
        let mut is_automatic = studio.photos().is_automatic();
        let text = tr("Take good ones by itself");
        if ui.checkbox(&mut is_automatic, text).changed() {
            studio.photos_mut().set_automatic(is_automatic);
        }
        if count > 0 {
            if is_enough && wide(ui, Button::new(tr("Make the part"))) {
                studio.use_photos();
            }
            count_label(ui, count);
            self.photo(ui, studio, Cameras::default());
            self.strip(ui, studio);
        }
        request
    }

    /// The chosen photo: how good it is, and a button that takes it away.
    fn photo(
        &mut self,
        ui: &mut Ui,
        studio: &mut Studio,
        cameras: Cameras,
    ) -> Option<ModelRequest> {
        let shots = studio.photos().shots();
        let index = self
            .chosen
            .and_then(|id| shots.iter().position(|shot| shot.id == id))
            .or(shots.len().checked_sub(1))?;
        let shot = shots.get(index)?.clone();
        let checked = studio.photos().checked(index).cloned();
        let bad = studio.photos().bad();
        let mut request = None;
        ui.horizontal(|ui| {
            if let Some(texture) = self.texture(ui.ctx(), &shot) {
                let size =
                    texture.resolution_vec2() * (64.0 / texture.resolution_vec2().max_elem());
                let image = egui::Image::new((texture.id(), size)).corner_radius(6);
                ui.add(image.alt_text(shot.file.name.clone()));
            }
            ui.vertical(|ui| {
                let (text, color) = match &checked {
                    Some(checked) => (checked.message.as_str(), color(checked)),
                    None => ("It is being checked…", theme::MUTED),
                };
                let text = format!("{}. {}", index + 1, tr(text));
                ui.add(egui::Label::new(RichText::new(text).color(color)).wrap());
                let is_bad = checked.is_some_and(|checked| !checked.verdict.is_usable());
                ui.horizontal_wrapped(|ui| {
                    if ui.button(tr("Discard it")).clicked() {
                        studio.discard_photo(shot.id);
                    }
                    if is_bad
                        && (cameras.has_app || cameras.can_film)
                        && ui.button(tr("Take it again")).clicked()
                    {
                        studio.discard_photo(shot.id);
                        request = Some(if cameras.can_film {
                            ModelRequest::Film(true)
                        } else {
                            ModelRequest::TakePhoto
                        });
                    }
                });
            });
        });
        if bad > 1 {
            let text = format!("Discard the {bad} that cannot be used");
            if ui.button(tr(&text)).clicked() {
                studio.discard_bad_photos();
            }
        }
        request
    }

    /// All photos, the last one first, so that it is always visible.
    fn strip(&mut self, ui: &mut Ui, studio: &Studio) {
        const SIDE: f32 = 48.0;
        let photos = studio.photos();
        if photos.len() < 2 {
            return;
        }
        let shown = self.chosen.or(photos.shots().last().map(|shot| shot.id));
        let row = egui::ScrollArea::horizontal().id_salt("photos");
        row.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (index, shot) in photos.shots().iter().enumerate().rev() {
                    let checked = photos.checked(index);
                    let (rect, response) =
                        ui.allocate_exact_size(Vec2::splat(SIDE), Sense::click());
                    let is_shown = shown == Some(shot.id);
                    let verdict =
                        tr(checked.map_or("It is being checked…", |photo| &photo.message));
                    response.widget_info(|| {
                        let text = tr(&format!("Photo {}", index + 1));
                        let text = format!("{text}: {verdict}");
                        egui::WidgetInfo::selected(egui::Role::Button, true, is_shown, text)
                    });
                    if !ui.is_rect_visible(rect) {
                        continue;
                    }
                    let color = checked.map_or(theme::MUTED, color);
                    let painter = ui.painter();
                    painter.rect_filled(rect, 6.0, theme::INPUT);
                    if let Some(texture) = self.texture(ui.ctx(), shot) {
                        let size = texture.resolution_vec2();
                        // The middle of it, as a square.
                        let cut = Vec2::splat(size.min_elem()) / size;
                        let cut = Rect::from_center_size(Pos2::new(0.5, 0.5), cut);
                        egui::Image::new((texture.id(), size))
                            .uv(cut)
                            .corner_radius(6)
                            .paint_at(ui, rect);
                    }
                    let width = if is_shown || response.has_focus() {
                        3.0
                    } else {
                        1.5
                    };
                    let stroke = Stroke::new(width, color);
                    painter.rect_stroke(rect, 6.0, stroke, StrokeKind::Inside);
                    let place = rect.left_bottom() + vec2(9.0, -9.0);
                    painter.circle_filled(place, 8.0, theme::BACKGROUND.gamma_multiply(0.8));
                    let font = FontId::proportional(10.0);
                    painter.text(place, Align2::CENTER_CENTER, index + 1, font, color);
                    if response.clicked() {
                        self.chosen = Some(shot.id);
                    }
                }
            });
        });
    }

    fn texture(&mut self, context: &Context, shot: &Shot) -> Option<TextureHandle> {
        if let Some(texture) = self.small.get(&shot.id) {
            return Some(texture.clone());
        }
        let small = shot.small.as_ref()?;
        let size = [small.width, small.height];
        if small.rgb.0.len() != 3 * size[0] * size[1] || small.rgb.0.is_empty() {
            return None;
        }
        let image = ColorImage::from_rgb(size, &small.rgb.0);
        let texture = context.load_texture("photo", image, TextureOptions::LINEAR);
        self.small.insert(shot.id, texture.clone());
        Some(texture)
    }
}

fn color(photo: &CheckedPhoto) -> Color32 {
    match photo.verdict {
        PhotoVerdict::Good => theme::OK,
        PhotoVerdict::Repeated | PhotoVerdict::Apart => theme::WARN,
        _ => theme::ERROR,
    }
}

/// On a phone, one button below the other, as wide as the card.
fn wide(ui: &mut Ui, button: Button<'_>) -> bool {
    let size = vec2(ui.available_width(), ui.spacing().interact_size.y);
    ui.add_sized(size, button).clicked()
}

/// What to do before the first photo.
fn start(ui: &mut Ui, studio: &mut Studio, cameras: Cameras) -> Option<ModelRequest> {
    ui.label(tr(
        "Print the sheet with marks, put a real object on it and take photos all around. \
         They become a part of the same size.",
    ));
    let mut request = None;
    if cameras.has_app {
        request = sheet(ui, studio, wide);
        request = cameras_of(ui, cameras, true).or(request);
        if wide(ui, Button::new(tr("Choose photos of the gallery"))) {
            request = Some(ModelRequest::ChoosePhotos);
        }
    } else {
        ui.horizontal_wrapped(|ui| {
            request = sheet(ui, studio, |ui, button| ui.add(button).clicked());
            if ui.button(tr("Add photos…")).clicked() {
                request = Some(ModelRequest::ChoosePhotos);
            }
            if cameras.can_film && ui.button(tr("Use the camera")).clicked() {
                request = Some(ModelRequest::Film(true));
            }
        });
    }
    if cameras.has_app && !cameras.can_film {
        muted(
            ui,
            "It is quicker to take all photos with the camera app, and then choose them together.",
        );
    }
    request
}

/// The button for the best camera there is.
fn cameras_of(ui: &mut Ui, cameras: Cameras, is_next: bool) -> Option<ModelRequest> {
    let (text, request) = if cameras.can_film {
        ("Use the camera", ModelRequest::Film(true))
    } else {
        ("Take a photo", ModelRequest::TakePhoto)
    };
    let text = tr(text);
    let button = if is_next {
        theme::primary(&text)
    } else {
        Button::new(&text)
    };
    wide(ui, button).then_some(request)
}

/// How many photos there are and from which sides, and what comes next.
fn progress(ui: &mut Ui, studio: &Studio) {
    let photos = studio.photos();
    let (count, check) = (photos.len(), photos.check());
    let here = photos.here();
    ui.horizontal(|ui| {
        if here.is_some() {
            const RADIUS: f32 = 34.0;
            let size = Vec2::splat(2.0 * RADIUS + 8.0);
            let (rect, response) = ui.allocate_exact_size(size, Sense::hover());
            response.widget_info(|| {
                let missing: f64 = check.gaps.iter().map(|gap| gap.width_deg).sum();
                let text = format!("Sides without photos: {missing:.0}° of 360°");
                egui::WidgetInfo::labeled(egui::Role::Image, true, tr(&text))
            });
            ring(ui.painter(), rect.center(), RADIUS, check, here);
        }
        ui.vertical(|ui| {
            if check.good == 0 {
                count_label(ui, count);
            } else {
                ui.label(tr(&format!("{count} of {ENOUGH} photos")));
            }
            let is_enough = count >= ENOUGH;
            let color = if is_enough { theme::OK } else { theme::ACCENT };
            let bar = ProgressBar::new((count as f32 / ENOUGH as f32).min(1.0));
            ui.add(bar.fill(color).desired_height(8.0)).widget_info(|| {
                let text = format!("{count} of {ENOUGH} photos");
                egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, tr(&text))
            });
            if check.good > 0 {
                muted(ui, &check.next.to_string());
            }
        });
    });
}

fn count_label(ui: &mut Ui, count: usize) {
    let text = format!("{count} photos. From 20 to 40 give the best result.");
    ui.add(egui::Label::new(tr(&text)).wrap());
}

fn buttons(ui: &mut Ui, studio: &mut Studio, cameras: Cameras) -> Option<ModelRequest> {
    let photos = studio.photos();
    let is_enough = photos.len() >= ENOUGH || photos.check().is_enough;
    let make = tr("Make the part");
    let mut request = None;
    if cameras.has_app {
        // The next step is the one that stands out.
        if is_enough && wide(ui, theme::primary(&make)) {
            studio.use_photos();
        }
        request = cameras_of(ui, cameras, !is_enough);
        if wide(ui, Button::new(tr("Choose photos of the gallery"))) {
            request = Some(ModelRequest::ChoosePhotos);
        }
        if !is_enough && wide(ui, Button::new(&make)) {
            studio.use_photos();
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("Save or share the photos")).clicked() {
                request = Some(ModelRequest::SavePhotos);
            }
            discard_all(ui, studio);
        });
        ui.collapsing(tr("The sheet with marks"), |ui| {
            if let Some(file) = sheet(ui, studio, wide) {
                request = Some(file);
            }
        });
        return request;
    }
    ui.horizontal_wrapped(|ui| {
        request = sheet(ui, studio, |ui, button| ui.add(button).clicked());
        if ui.button(tr("Add photos…")).clicked() {
            request = Some(ModelRequest::ChoosePhotos);
        }
        if cameras.can_film && ui.button(tr("Use the camera")).clicked() {
            request = Some(ModelRequest::Film(true));
        }
        if ui.add(theme::primary(&make)).clicked() {
            studio.use_photos();
        }
        if ui.button(tr("Save the photos")).clicked() {
            request = Some(ModelRequest::SavePhotos);
        }
        discard_all(ui, studio);
    });
    request
}

fn discard_all(ui: &mut Ui, studio: &mut Studio) {
    if ui.button(tr("Discard all")).clicked() {
        studio.discard_photos();
    }
}

/// The button that saves the sheet for the photos.
fn sheet(
    ui: &mut Ui,
    studio: &mut Studio,
    add: impl Fn(&mut Ui, Button<'_>) -> bool,
) -> Option<ModelRequest> {
    if !add(ui, Button::new(tr("Save the sheet with marks"))) {
        return None;
    }
    match studio.photo_sheet() {
        Ok(content) => Some(ModelRequest::Save("photo-sheet.pdf".to_owned(), content)),
        Err(error) => {
            studio.complain(error);
            None
        }
    }
}

/// The object from above: a point for each photo, those from higher up closer to the middle, and
/// an arc where photos are missing. The camera is always at the bottom, like the person who holds
/// it.
fn ring(
    painter: &egui::Painter,
    middle: Pos2,
    radius: f32,
    check: &PhotoCheck,
    here: Option<PhotoPlace>,
) {
    let front = here.map_or(270.0, |place| place.around_deg);
    // On the screen Y goes down, and the front is there.
    let way = |around: f64| {
        let angle = (around - front) as f32;
        Vec2::angled(std::f32::consts::FRAC_PI_2 - angle.to_radians())
    };
    let at = |place: PhotoPlace| {
        let share = (place.up_deg as f32).to_radians().cos().clamp(0.0, 1.0);
        middle + way(place.around_deg) * (radius * share)
    };
    painter.circle_stroke(middle, radius, Stroke::new(1.0, theme::BORDER_HOVER));
    for gap in &check.gaps {
        const STEP: f64 = 6.0;
        // As far as half of the usual step, the photos on both sides show it.
        const MARGIN: f64 = 8.0;
        let count = ((gap.width_deg - 2.0 * MARGIN) / STEP).ceil().max(1.0) as usize;
        let points = (0..=count).map(|i| {
            let share = i as f64 / count as f64;
            let around = gap.from_deg + MARGIN + share * (gap.width_deg - 2.0 * MARGIN);
            middle + way(around) * radius
        });
        painter.line(points.collect(), Stroke::new(3.0, theme::WARN));
    }
    let half = 0.16 * radius;
    let object = Rect::from_center_size(middle, Vec2::splat(2.0 * half));
    painter.rect_filled(object, 2.0, theme::MUTED);
    for photo in &check.photos {
        if let Some(place) = photo.place {
            painter.circle_filled(at(place), 3.0, color(photo));
        }
    }
    if let Some(here) = here {
        painter.circle_stroke(at(here), 5.5, Stroke::new(2.0, theme::ACCENT_STRONG));
    }
}

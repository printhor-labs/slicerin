//! The page of the result: what the print needs, its warnings and its layers.

use std::sync::Arc;

use eframe::egui::{self, Color32, ProgressBar, RichText, Slider, Ui};
use slicerin_engine::{
    DiagnosticCode, DiagnosticGroup, DiagnosticPlace, Point3, Preview, Role, Severity, Tools,
};

use super::walk::{Unit, Walk};
use super::{Room, card, fact, warning};
use crate::job::Sliced;
use crate::language::tr;
use crate::studio::Studio;
use crate::theme;
use crate::view::{BeadOptions, Mark, PlaceId};

/// What the user asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// Slice the part.
    Slice,
    /// Stop slicing.
    Cancel,
    /// Get the G-code.
    SaveGcode,
    /// Get the job file.
    SaveJob,
}

/// The page of the result.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResultPage {
    /// How the layers are shown.
    options: BeadOptions,
    /// Whether only the last layer of the range is visible.
    only_one: bool,
    /// Whether the user follows the path of the nozzle, and not whole layers.
    is_path: bool,
    /// The place in the path.
    walk: Walk,
    /// The place of a diagnostic that the user looks at.
    selected: Option<PlaceId>,
    /// What the scene should show next: a point and how much around it, in mm.
    focus: Option<(Point3, f64)>,
    /// Whether the list has to scroll to the selected place.
    is_revealing: bool,
    /// The kind of diagnostic whose places are all listed.
    expanded: Option<DiagnosticCode>,
}

/// How many places of a diagnostic are listed at first.
const FEW_PLACES: usize = 5;

impl Default for ResultPage {
    fn default() -> Self {
        Self {
            options: BeadOptions {
                layers: [0, 0],
                by_speed: false,
                speeds: [0.0, 1.0],
                travels: false,
                moment: None,
            },
            only_one: false,
            is_path: false,
            walk: Walk::default(),
            selected: None,
            focus: None,
            is_revealing: false,
            expanded: None,
        }
    }
}

impl ResultPage {
    /// Shows all layers of a new result.
    pub fn reset(&mut self, sliced: &Sliced) {
        let layers = sliced.preview.layers.len();
        self.options.layers = [0, layers.saturating_sub(1)];
        self.only_one = false;
        self.is_path = false;
        self.walk = Walk::default();
        self.selected = None;
        self.focus = None;
        self.expanded = None;
        let (pieces, _) = sliced.preview.pieces.as_chunks::<{ Preview::STRIDE }>();
        let beads = pieces
            .iter()
            .filter(|piece| (piece[9] as usize) < Preview::TRAVEL);
        let range = beads.fold([f32::MAX, 0.0], |[slow, fast], piece| {
            [slow.min(piece[8]), fast.max(piece[8])]
        });
        self.options.speeds = if range[0] > range[1] {
            [0.0, 1.0]
        } else {
            range
        };
    }

    /// Draws the page.
    pub fn show(&mut self, ui: &mut Ui, studio: &mut Studio) -> Option<Request> {
        let mut request = None;
        let is_current = studio.is_result_current();
        if let Some(sliced) = studio.result().filter(|_| self.is_path) {
            card(ui, "Movement", |ui| {
                movement(ui, &self.walk, &sliced.preview);
            });
        }
        card(ui, "G-code", |ui| {
            request = actions(ui, studio, is_current);
        });
        let Some(sliced) = studio.result().map(Arc::clone) else {
            return request;
        };
        card(ui, "Print", |ui| totals(ui, &sliced));
        self.diagnostics(ui, &sliced);
        card(ui, "Colours", |ui| self.colours(ui, &sliced));
        request
    }

    /// What the user should know about the print. What is harmless comes last, so that it does not
    /// hide what matters.
    fn diagnostics(&mut self, ui: &mut Ui, sliced: &Sliced) {
        let groups = &sliced.summary.plan.diagnostics;
        for (title, severity) in [
            ("Warnings", Severity::Warning),
            ("Notes that do not affect the print", Severity::Harmless),
        ] {
            let groups = groups.iter().enumerate();
            let mut groups = groups
                .filter(|(_, group)| group.severity == severity)
                .peekable();
            if groups.peek().is_none() {
                continue;
            }
            card(ui, title, |ui| {
                let text = RichText::new(tr("Press a place to see it in the scene."));
                ui.label(text.small().color(theme::MUTED));
                for (index, group) in groups {
                    ui.separator();
                    self.diagnostic(ui, index, group, sliced);
                }
            });
        }
    }

    /// One kind of diagnostic: what it is, why it happens, what to do and where it is.
    fn diagnostic(&mut self, ui: &mut Ui, index: usize, group: &DiagnosticGroup, sliced: &Sliced) {
        let text = if group.count == 1 {
            tr(&group.message)
        } else {
            tr(&format!("{} ({} times)", group.message, group.count))
        };
        let color = theme::severity(group.severity);
        let text = RichText::new(capitalized(&text)).color(color).strong();
        ui.add(egui::Label::new(text).wrap());
        ui.add(egui::Label::new(tr(&group.cause)).wrap());
        if let Some(advice) = &group.advice {
            ui.label(RichText::new(tr("What you can do")).color(theme::MUTED));
            ui.add(egui::Label::new(tr(advice)).wrap());
        }
        let count = group.places.len();
        let is_whole = self.expanded == Some(group.code) || count <= FEW_PLACES;
        for (number, place) in group.places.iter().enumerate() {
            let id = [index, number];
            let is_selected = self.selected == Some(id);
            if !is_whole && number >= FEW_PLACES && !is_selected {
                continue;
            }
            let color = theme::severity(place.severity);
            let name = place_name(place);
            let button = theme::choice(&name, is_selected);
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(12.0, 12.0), egui::Sense::hover());
                ui.painter().circle_filled(rect.center(), 5.0, color);
                let button = ui.add(button);
                if button.clicked() {
                    self.select(id, sliced);
                }
                if is_selected && std::mem::take(&mut self.is_revealing) {
                    button.scroll_to_me(Some(egui::Align::Center));
                }
            });
            if is_selected {
                details(ui, place);
            }
        }
        if !is_whole && ui.button(tr(&format!("Show all {count} places"))).clicked() {
            self.expanded = Some(group.code);
        }
        if group.not_listed > 0 {
            let text = format!("{} more are not listed", group.not_listed);
            ui.label(RichText::new(tr(&text)).color(theme::MUTED));
        }
    }

    /// Goes to the place of a diagnostic: the layers up to it, seen from near.
    pub fn select(&mut self, id: PlaceId, sliced: &Sliced) {
        let [group, number] = id;
        let groups = &sliced.summary.plan.diagnostics;
        let Some(place) = groups.get(group).and_then(|group| group.places.get(number)) else {
            return;
        };
        self.selected = Some(id);
        let layer = place.first_layer - 1;
        self.options.layers[1] = layer;
        self.options.layers[0] = self.options.layers[0].min(layer);
        self.walk.go_to_layer(layer, &sliced.preview);
        // Enough around it to recognise the part.
        const AROUND: f64 = 6.0;
        let [x, y, z] = place.position_mm;
        let [width, depth] = place.size_mm.unwrap_or_default();
        self.focus = Some((Point3::new(x, y, z), AROUND.max(width + depth)));
    }

    /// Goes to a place that the user pressed in the scene, also in the list.
    pub fn reveal(&mut self, id: PlaceId, sliced: &Sliced) {
        self.select(id, sliced);
        self.is_revealing = true;
    }

    /// What the scene should show from near, once.
    pub fn take_focus(&mut self) -> Option<(Point3, f64)> {
        self.focus.take()
    }

    /// The marks of the diagnostics in the visible layers.
    pub fn marks(&self, sliced: &Sliced) -> Vec<Mark> {
        let [first, last] = self.visible(sliced).layers;
        let groups = sliced.summary.plan.diagnostics.iter().enumerate();
        let marks = groups.flat_map(|(index, group)| {
            let places = group.places.iter().enumerate();
            places.filter_map(move |(number, place)| {
                // Layers of places are counted from one.
                let is_visible = place.first_layer <= last + 1 && place.last_layer > first;
                let [x, y, z] = place.position_mm;
                is_visible.then(|| Mark {
                    id: [index, number],
                    point: Point3::new(x, y, z),
                    severity: place.severity,
                    is_selected: self.selected == Some([index, number]),
                    text: format!(
                        "{}\n{}",
                        capitalized(&tr(&group.message)),
                        place_name(place)
                    ),
                })
            })
        });
        marks.collect()
    }

    fn colours(&mut self, ui: &mut Ui, sliced: &Sliced) {
        let options = &mut self.options;
        ui.horizontal(|ui| {
            for (name, by_speed) in [("Purpose", false), ("Speed", true)] {
                let name = tr(name);
                let button = theme::choice(&name, options.by_speed == by_speed);
                if ui.add(button).clicked() {
                    options.by_speed = by_speed;
                }
            }
        });
        if options.by_speed {
            let [slow, fast] = options.speeds;
            for (color, speed) in [
                (theme::SPEEDS[0], slow),
                (theme::SPEEDS[1], f32::midpoint(slow, fast)),
                (theme::SPEEDS[2], fast),
            ] {
                key(ui, color, &format!("{speed:.0} mm/s"));
            }
        } else {
            let deposits = &sliced.summary.report.deposits;
            for (role, color) in Preview::ROLES.into_iter().zip(theme::KINDS) {
                if let Some(deposit) = deposits.iter().find(|deposit| deposit.role == role) {
                    let volume = deposit.volume_mm3 / 1000.0;
                    key(ui, color, &format!("{} · {volume:.2} cm³", tr(name(role))));
                }
            }
        }
        ui.checkbox(&mut options.travels, tr("Movements without printing"));
    }

    /// What the scene shows.
    pub fn visible(&self, sliced: &Sliced) -> BeadOptions {
        let mut options = self.options;
        if self.is_path {
            let last = self.walk.layer;
            options.layers = [if self.only_one { last } else { 0 }, last];
            options.moment = Some(self.walk.moment(&sliced.preview));
        }
        options
    }

    /// The controls below the scene: whole layers, or the path of the nozzle.
    pub fn navigate(&mut self, ui: &mut Ui, sliced: &Sliced, room: Room) {
        let preview = &sliced.preview;
        let count = preview.layers.len();
        if count == 0 {
            return;
        }
        let is_upright = room == Room::Upright;
        if room != Room::Wide {
            // The scene needs the height more than the fingers do.
            ui.spacing_mut().interact_size.y = 36.0;
            ui.spacing_mut().button_padding = egui::vec2(10.0, 6.0);
            ui.spacing_mut().item_spacing.y = 4.0;
        }
        // The space for what follows a slider.
        let rest = if is_upright { 150.0 } else { 270.0 };
        ui.horizontal_wrapped(|ui| {
            for (name, is_path) in [("Whole layers", false), ("Path", true)] {
                let button = ui.add(theme::choice(&tr(name), self.is_path == is_path));
                if button.clicked() && self.is_path != is_path {
                    self.change_mode(preview);
                }
            }
            if is_upright {
                ui.checkbox(&mut self.only_one, tr("Only this one"));
            }
            if self.is_path {
                if !is_upright {
                    ui.separator();
                }
                self.play(ui, preview);
            }
        });
        let mut layer = if self.is_path {
            self.walk.layer
        } else {
            self.options.layers[1].min(count - 1)
        } + 1;
        let old = layer;
        ui.horizontal(|ui| {
            let text = format!("of {count}");
            slider(ui, "Layer", rest, |ui| {
                ui.add(Slider::new(&mut layer, 1..=count).integer())
            });
            ui.label(RichText::new(tr(&text)).color(theme::MUTED));
            if !is_upright {
                ui.checkbox(&mut self.only_one, tr("Only this one"));
            }
        });
        if !self.is_path {
            let first = if self.only_one { layer - 1 } else { 0 };
            self.options.layers = [first, layer - 1];
            return;
        }
        if layer != old {
            self.walk.go_to_layer(layer - 1, preview);
        }
        let [mut place, size] = self.walk.place(preview);
        let (name, digits, text) = match self.walk.unit() {
            Unit::Time => ("Time", 1, format!("of {size:.1} s")),
            Unit::Segments => ("Segment", 0, format!("of {size:.0}")),
        };
        // The slider rounds its value. Only a change by the user may go back to the path, or it
        // would stay where it is when a frame advances less than the slider can show.
        let step = if digits == 0 { 1.0 } else { 0.1 };
        place = (place / step).round() * step;
        let old = place;
        ui.horizontal(|ui| {
            slider(ui, name, rest, |ui| {
                let slider = Slider::new(&mut place, 0.0..=size);
                ui.add(slider.fixed_decimals(digits).step_by(0.0))
            });
            ui.label(RichText::new(tr(&text)).color(theme::MUTED));
        });
        if (place - old).abs() > step / 2.0 {
            self.walk.go_to(place, preview);
        }
    }

    /// Goes from layers to the path or back, and stays in the same layer. From the last layer,
    /// where everything is printed, the path starts at the beginning.
    fn change_mode(&mut self, preview: &Preview) {
        self.is_path = !self.is_path;
        self.walk.is_playing = false;
        if self.is_path {
            let layer = self.options.layers[1];
            let is_last = layer + 1 >= preview.layers.len();
            self.walk
                .go_to_layer(if is_last { 0 } else { layer }, preview);
        } else {
            self.options.layers[1] = self.walk.layer;
        }
    }

    /// The buttons that advance along the path.
    fn play(&mut self, ui: &mut Ui, preview: &Preview) {
        let walk = &mut self.walk;
        // A widget with the focus uses these keys itself.
        let is_free = ui.memory(|memory| memory.focused().is_none());
        let presses = |key| {
            let none = egui::Modifiers::NONE;
            let count = |input: &mut egui::InputState| input.count_and_consume_key(none, key);
            if is_free { ui.input_mut(count) } else { 0 }
        };
        let mut toggles = presses(egui::Key::Space) % 2 == 1;
        let mut steps = presses(egui::Key::ArrowRight) as f64;
        steps -= presses(egui::Key::ArrowLeft) as f64;

        let name = if walk.is_playing { "Pause" } else { "Play" };
        // The same width for both names, so that the other buttons stay where they are.
        let name = tr(name);
        let button = theme::primary(&name).min_size(egui::vec2(76.0, 30.0));
        toggles |= ui.add(button).on_hover_text(tr("Space")).clicked();
        if ui
            .button(tr("Back"))
            .on_hover_text(tr("Left arrow"))
            .clicked()
        {
            steps -= 1.0;
        }
        if ui
            .button(tr("Next"))
            .on_hover_text(tr("Right arrow"))
            .clicked()
        {
            steps += 1.0;
        }
        if steps != 0.0 {
            walk.is_playing = false;
            walk.advance(steps * walk.unit().step(), preview);
        }
        if toggles {
            walk.is_playing = !walk.is_playing;
            if walk.is_playing && walk.is_at_end(preview) {
                walk.go_to_layer(0, preview);
            }
        }
        ui.separator();
        for (name, unit, help) in [
            (
                "By time",
                Unit::Time,
                "Each segment is drawn gradually, as the nozzle moves",
            ),
            (
                "By segment",
                Unit::Segments,
                "Each segment is drawn complete, one after another",
            ),
        ] {
            let button = ui.add(theme::choice(&tr(name), walk.unit() == unit));
            if button.on_hover_text(tr(help)).clicked() {
                walk.measure_in(unit, preview);
            }
        }
        ui.separator();
        for (index, (name, _)) in walk.unit().rates().into_iter().enumerate() {
            if ui
                .add(theme::choice(&tr(name), walk.rate == index))
                .clicked()
            {
                walk.rate = index;
            }
        }
        if walk.is_playing {
            // After a pause of the whole program, it does not jump.
            let seconds = ui.input(|input| input.stable_dt.min(0.1));
            walk.play(f64::from(seconds), preview);
            ui.ctx().request_repaint();
        }
    }
}

/// The layers of a place and its size.
fn place_name(place: &DiagnosticPlace) -> String {
    let (first, last) = (place.first_layer, place.last_layer);
    let layers = if first == last {
        tr(&format!("Layer {first}"))
    } else {
        tr(&format!("Layers {first} to {last}"))
    };
    match place.size_mm {
        Some([width, depth]) => format!("{layers} · {width:.2} × {depth:.2} mm"),
        None => layers,
    }
}

/// What is known about a place.
fn details(ui: &mut Ui, place: &DiagnosticPlace) {
    let [x, y, z] = place.position_mm;
    fact(ui, "Position", format!("X {x:.1}  Y {y:.1}  Z {z:.1} mm"));
    let printed = place.is_printed.map(|is_printed| {
        if is_printed {
            "It is large enough to be printed, so the filament would hang in the air."
        } else {
            "It is smaller than a bead, so nothing is printed there in this layer."
        }
    });
    let joined = place.is_printed.map(|_| match place.joins_layer {
        Some(layer) => format!("In layer {layer} it is connected to another piece."),
        None => "No other piece is connected to it in the next 20 layers.".to_owned(),
    });
    for text in printed.map(str::to_owned).into_iter().chain(joined) {
        ui.add(egui::Label::new(tr(&text)).wrap());
    }
}

/// A slider with its name, as wide as possible. `rest` is the space for what follows it.
fn slider(ui: &mut Ui, name: &str, rest: f32, add: impl FnOnce(&mut Ui) -> egui::Response) {
    let text = RichText::new(tr(name)).color(theme::MUTED);
    // The same width for all names, so that the sliders are one below the other.
    let size = egui::vec2(58.0, 30.0);
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let label = ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.set_min_width(size.x);
        ui.label(text)
    });
    ui.spacing_mut().slider_width = (ui.available_width() - rest).max(80.0);
    add(ui).labelled_by(label.inner.id);
}

/// What the machine does at a place of the path.
fn movement(ui: &mut Ui, walk: &Walk, preview: &Preview) {
    let moment = walk.moment(preview);
    let Some(numbers) = preview
        .pieces
        .chunks(Preview::STRIDE)
        .nth(moment.piece as usize)
    else {
        return;
    };
    let [now, before] = walk.tools(preview);
    let kind = numbers[9] as usize;
    let (color, text) = if moment.is_waiting {
        (theme::MUTED, "Waiting for the filament".to_owned())
    } else {
        let role = Preview::ROLES.get(kind);
        let text = role.map_or("Travel, without printing", |role| name(*role));
        (theme::KINDS[kind.min(Preview::TRAVEL)], text.to_owned())
    };
    key(ui, color, &tr(&text));
    // The height of the card must not change all the time, so nothing is left out.
    let (average, requested, length) = if moment.is_waiting {
        (0.0, 0.0, 0.0)
    } else {
        let average = preview.average_speed(moment.movement);
        (average, numbers[8], preview.length(moment.movement))
    };
    fact(ui, "Average speed", format!("{average:.1} mm/s"));
    fact(ui, "Requested speed", format!("{requested:.0} mm/s"));
    fact(ui, "Length", format!("{length:.2} mm"));
    let (time, total) = (walk.time(preview), preview.clock.duration());
    fact(
        ui,
        "Print time",
        tr(&format!("{} of {}", clock(time), clock(total))),
    );
    let number = format!("{} of {}", moment.movement + 1, preview.movements.len());
    fact(ui, "Segment of the print", tr(&number));
    ui.separator();
    for (tool, value, is_on, is_new) in tools(now, before) {
        ui.horizontal(|ui| {
            // A light that is on or off.
            let (rect, _) = ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
            let light = if is_on { theme::OK } else { theme::SURFACE_3 };
            ui.painter().circle_filled(rect.center(), 4.0, light);
            ui.label(RichText::new(tr(tool)).color(theme::MUTED));
            let layout = egui::Layout::right_to_left(egui::Align::Center);
            ui.with_layout(layout, |ui| {
                let color = if is_new {
                    theme::ACCENT_STRONG
                } else {
                    theme::TEXT
                };
                ui.label(RichText::new(tr(&value)).color(color));
            });
        });
    }
}

/// Each tool with its state, whether it is on, and whether it has just changed.
fn tools(now: Tools, before: Tools) -> [(&'static str, String, bool, bool); 4] {
    let celsius = |value: f64| match value {
        0.0 => "off".to_owned(),
        value => format!("{value:.0} °C"),
    };
    let fan = match now.fan {
        0.0 => "off".to_owned(),
        speed => format!("{:.0} %", speed * 100.0),
    };
    let filament = if now.is_retracted {
        "pulled back"
    } else {
        "ready"
    };
    [
        ("Layer fan", fan, now.fan > 0.0, now.fan != before.fan),
        (
            "Filament",
            filament.to_owned(),
            !now.is_retracted,
            now.is_retracted != before.is_retracted,
        ),
        (
            "Nozzle",
            celsius(now.nozzle_c),
            now.nozzle_c > 0.0,
            now.nozzle_c != before.nozzle_c,
        ),
        (
            "Bed",
            celsius(now.bed_c),
            now.bed_c > 0.0,
            now.bed_c != before.bed_c,
        ),
    ]
}

/// Hours, minutes and seconds.
fn clock(seconds: f64) -> String {
    let whole = seconds as u64;
    let (hours, minutes) = (whole / 3600, whole / 60 % 60);
    let seconds = seconds % 60.0;
    // Rounding down, because there is no second 60.
    let seconds = (seconds * 10.0).floor() / 10.0;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:04.1}")
    } else {
        format!("{minutes}:{seconds:04.1}")
    }
}

fn actions(ui: &mut Ui, studio: &Studio, is_current: bool) -> Option<Request> {
    let mut request = None;
    if let Some(progress) = studio.progress() {
        let bar = ProgressBar::new(progress as f32).fill(theme::ACCENT);
        let bar = ui.add(bar.desired_height(8.0));
        bar.widget_info(|| {
            let text = format!("Calculating, {:.0} %", progress * 100.0);
            egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, tr(&text))
        });
        ui.horizontal(|ui| {
            if ui.button(tr("Cancel")).clicked() {
                request = Some(Request::Cancel);
            }
            ui.label(format!("{:.0} %", progress * 100.0));
        });
        // The bar only moves when there are messages, but the interface must notice them.
        return request;
    }
    let obstacle = studio.obstacle();
    if is_current {
        if ui.add(theme::primary(&tr("Download G-code"))).clicked() {
            request = Some(Request::SaveGcode);
        }
        let text = "Check the size of the bed, the temperatures and the retraction before you \
                    print, and stay near the machine.";
        ui.label(RichText::new(tr(text)).small().color(theme::MUTED));
    } else {
        if studio.result().is_some() {
            warning(
                ui,
                "Something changed after this result. Slice again to use it.",
            );
        }
        let button = ui.add_enabled(obstacle.is_none(), theme::primary(&tr("Slice")));
        if button.clicked() {
            request = Some(Request::Slice);
        }
        if let Some(reason) = obstacle {
            ui.label(RichText::new(tr(reason)).color(theme::MUTED));
        }
    }
    let save = ui.add_enabled(obstacle.is_none(), egui::Button::new(tr("Save job")));
    let text = "A file that repeats this print, together with the model: `slicerin slice --job`.";
    if save.on_hover_text(tr(text)).clicked() {
        request = Some(Request::SaveJob);
    }
    request
}

fn totals(ui: &mut Ui, sliced: &Sliced) {
    let (plan, report) = (&sliced.summary.plan, &sliced.summary.report);
    let minutes = (report.duration_s / 60.0).round() as u64;
    let time = match (minutes / 60, minutes % 60) {
        (0, minutes) => format!("about {minutes} min"),
        (hours, minutes) => format!("about {hours} h {minutes} min"),
    };
    fact(ui, "Time without heating", tr(&time));
    fact(
        ui,
        "Filament",
        format!("{:.2} m", report.filament_mm / 1000.0),
    );
    fact(
        ui,
        "Volume",
        format!("{:.2} cm³", report.volume_mm3 / 1000.0),
    );
    fact(ui, "Layers", plan.layers.to_string());
}

/// A colour and what it means.
fn key(ui: &mut Ui, color: Color32, text: &str) {
    ui.spacing_mut().interact_size.y = 20.0;
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
        ui.painter().rect_filled(rect, 3.0, color);
        ui.label(text);
    });
}

fn name(role: Role) -> &'static str {
    match role {
        Role::OuterWall => "Outer wall",
        Role::InnerWall => "Inner walls",
        Role::SolidInfill => "Solid infill",
        Role::Infill => "Infill",
        Role::Skirt => "Skirt",
        Role::Bridge => "Bridges",
        Role::Support => "Supports",
        Role::Brim => "Brim",
    }
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters
        .next()
        .map(|letter| letter.to_uppercase().collect::<String>());
    first.into_iter().chain([letters.collect()]).collect()
}

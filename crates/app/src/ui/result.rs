//! The page of the result: what the print needs, its warnings and its layers.

use std::sync::Arc;

use eframe::egui::{self, Color32, ProgressBar, RichText, Slider, Ui};
use slicerin_engine::{
    CONTACT, Controller, Diagnostic, DiagnosticCode, DiagnosticGroup, DiagnosticPlace, Evidence,
    Occurrence, Point3, Preview, Profile, Role, RotaryPlace, Severity, Tools, Turned,
};

use super::printer::PrinterPage;
use super::walk::{Unit, Walk};
use super::{Room, card, fact, warning};
use crate::job::Sliced;
use crate::language::tr;
use crate::studio::Studio;
use crate::theme;
use crate::view::{BeadOptions, MUCH, Mark, OccurrenceId};

/// What the user asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Request {
    /// Slice the part.
    Slice,
    /// Stop slicing.
    Cancel,
    /// Forget the result, to slice again.
    Discard,
    /// Get the G-code.
    SaveGcode,
    /// Get the job file.
    SaveJob,
    /// Choose a printer and connect with it.
    ConnectPrinter,
    /// Send the G-code to the printer.
    Print,
    /// Use the settings that the machine has told.
    UseFirmware,
    /// Send what the printer has to get after the user pressed something.
    WakePrinter,
}

/// What the scene should show.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Focus {
    /// A point and how much around it, in mm.
    Place(Point3, f64),
    /// All parts.
    Everything,
}

/// The page of the result.
#[derive(Debug, Clone)]
pub struct ResultPage {
    /// How the layers are shown.
    options: BeadOptions,
    /// Whether what remains of the material after milling is visible.
    shows_remains: bool,
    /// Whether only the last layer of the range is visible.
    only_one: bool,
    /// Whether the user follows the path of the nozzle, and not whole layers.
    is_path: bool,
    /// The place in the path.
    walk: Walk,
    /// The diagnostic that the user looks at.
    selected: Option<OccurrenceId>,
    /// The movement of each warning and the warning, in the order of the path.
    stops: Vec<(usize, OccurrenceId)>,
    /// The first diagnostic of each place in the list.
    listed: Vec<OccurrenceId>,
    /// What the scene should show next.
    focus: Option<Focus>,
    /// Whether the list has to scroll to the selected place.
    is_revealing: bool,
    /// Whether the warnings are visible, here and in the scene.
    shows_warnings: bool,
    /// Whether the notes that do not affect the print are visible.
    shows_notes: bool,
    /// The kind of diagnostic whose places are all listed.
    expanded: Option<DiagnosticCode>,
    /// The printer. What it does goes on with another result.
    pub printer: PrinterPage,
    /// Whether the scene follows the printer.
    is_live: bool,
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
                shows_model: false,
                shows_outer: false,
                shows_difference: false,
                moment: None,
                nozzle: None,
            },
            shows_remains: true,
            only_one: false,
            is_path: false,
            walk: Walk::default(),
            selected: None,
            stops: Vec::new(),
            listed: Vec::new(),
            focus: None,
            is_revealing: false,
            shows_warnings: true,
            shows_notes: true,
            expanded: None,
            printer: PrinterPage::default(),
            is_live: false,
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
        self.is_live = false;
        self.walk = Walk::default();
        self.selected = None;
        self.focus = None;
        self.expanded = None;
        let occurrences = sliced.occurrences.iter().enumerate();
        let warnings = occurrences
            .clone()
            .filter(|(_, one)| one.diagnostic.severity() == Severity::Warning);
        let stops = warnings.map(|(id, one)| (sliced.preview.movement_near(&one.diagnostic), id));
        self.stops = stops.collect();
        self.stops.sort_unstable();
        let is_first = |(_, one): &(usize, &Occurrence)| {
            place_of(one, sliced).is_some_and(|place| place.first_layer == one.diagnostic.layer + 1)
        };
        self.listed = occurrences.filter(is_first).map(|(id, _)| id).collect();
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
        if sliced.summary.problem.is_some() {
            // The user wants to see where it fails. From there, “Play” starts at the beginning.
            self.is_path = true;
            self.walk.go_to_end(&sliced.preview);
        }
    }

    /// Whether the warnings and the notes are visible. The user chooses this once for all results.
    pub fn shown(&self) -> [bool; 2] {
        [self.shows_warnings, self.shows_notes]
    }

    /// Uses what the user has chosen earlier.
    pub fn recall_shown(&mut self, [warnings, notes]: [bool; 2]) {
        (self.shows_warnings, self.shows_notes) = (warnings, notes);
    }

    /// Goes to where the printer is now, if the user wants to see that.
    pub fn follow_printer(&mut self, ui: &Ui, sliced: Option<&Arc<Sliced>>) {
        let time = self.printer.time(ui);
        let Some(sliced) = sliced.filter(|sliced| self.printer.is_printing_this(sliced)) else {
            self.is_live = false;
            return;
        };
        if let Some(time) = time.filter(|_| self.is_live) {
            self.walk.go_to_time(time, &sliced.preview);
            if !self.is_path {
                self.options.layers[1] = self.walk.layer;
                self.options.layers[0] = if self.only_one { self.walk.layer } else { 0 };
            }
        }
    }

    /// Draws the page.
    pub fn show(&mut self, ui: &mut Ui, studio: &mut Studio, room: Room) -> Option<Request> {
        let mut request = None;
        let is_current = studio.is_result_current();
        if let Some(sliced) = studio.result().filter(|_| self.is_path) {
            card(ui, "Movement", |ui| {
                // A dry run does not heat, whatever the program says.
                let is_cold = self.is_live && self.printer.is_dry();
                movement(ui, &self.walk, sliced, is_cold);
            });
        }
        self.printer.use_settings(studio.settings());
        let is_printing = self.printer.is_working();
        let is_safe = studio
            .result()
            .is_none_or(|sliced| sliced.summary.problem.is_none());
        let can_print = is_current && is_safe && self.printer.fits(studio.settings());
        // Its settings can be read before there is something to print.
        let is_near = self.printer.is_connected() || self.printer.is_possible;
        if is_printing {
            card(ui, self.printer.title(), |ui| {
                request = self.printer.show(ui, can_print, studio.settings());
            });
        }
        card(ui, "G-code", |ui| {
            request = request.or(actions(ui, studio, is_current));
        });
        if !is_printing && is_near {
            card(ui, self.printer.title(), |ui| {
                request = request.or(self.printer.show(ui, can_print, studio.settings()));
            });
        }
        let Some(sliced) = studio.result().map(Arc::clone) else {
            return request;
        };
        let title = if is_print(&sliced) { "Print" } else { "Work" };
        if is_safe {
            card(ui, title, |ui| totals(ui, &sliced));
        }
        self.diagnostics(ui, &sliced);
        card(ui, "Colours", |ui| {
            self.colours(ui, &sliced);
            if room != Room::Wide {
                // There is no space for it below the scene.
                self.model_choice(ui, &sliced);
            }
        });
        if is_current && !is_near {
            // It only says why this is not possible here.
            card(ui, self.printer.title(), |ui| {
                self.printer.show(ui, can_print, studio.settings());
            });
        }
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
                let (name, is_shown) = match severity {
                    Severity::Warning => ("Show the warnings", &mut self.shows_warnings),
                    Severity::Harmless => ("Show the notes", &mut self.shows_notes),
                };
                if ui.checkbox(is_shown, tr(name)).changed() {
                    self.selected = None;
                }
                if !self.shows(severity) {
                    return;
                }
                let text = RichText::new(tr("Press a place to see it in the scene."));
                ui.label(text.small().color(theme::MUTED));
                for (index, group) in groups {
                    ui.separator();
                    self.diagnostic(ui, index, group, sliced);
                }
            });
        }
    }

    /// Whether the diagnostics of the card for this severity are visible.
    fn shows(&self, severity: Severity) -> bool {
        match severity {
            Severity::Warning => self.shows_warnings,
            Severity::Harmless => self.shows_notes,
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
            let selected = self.occurrence(sliced);
            let selected = selected.filter(|one| (one.group, one.place) == (index, Some(number)));
            let is_selected = selected.is_some();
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
                let mut listed = self.listed.iter().copied();
                let id = listed.find(|id| {
                    let one = &sliced.occurrences[*id];
                    (one.group, one.place) == (index, Some(number))
                });
                let Some(id) = id else { return };
                let button = button.on_hover_ui(|ui| explain(ui, id, sliced));
                if button.clicked() {
                    self.select(id, sliced);
                }
                if is_selected && std::mem::take(&mut self.is_revealing) {
                    button.scroll_to_me(Some(egui::Align::Center));
                }
            });
            if let Some(selected) = selected {
                details(ui, selected, sliced);
            }
        }
        if !is_whole && ui.button(tr(&format!("Show all {count} places"))).clicked() {
            self.expanded = Some(group.code);
        }
        if group.not_listed > 0 {
            let text = format!("{} more are not listed", group.not_listed);
            ui.label(RichText::new(tr(&text)).color(theme::MUTED));
            let selected = self.occurrence(sliced);
            if let Some(one) = selected.filter(|one| one.group == index && one.place.is_none()) {
                details(ui, one, sliced);
                if std::mem::take(&mut self.is_revealing) {
                    ui.scroll_to_cursor(Some(egui::Align::Center));
                }
            }
        }
    }

    /// The diagnostic that the user looks at.
    fn occurrence<'a>(&self, sliced: &'a Sliced) -> Option<&'a Occurrence> {
        sliced.occurrences.get(self.selected?)
    }

    /// Follows the path to the movement that a diagnostic is about, seen from near.
    pub fn select(&mut self, id: OccurrenceId, sliced: &Sliced) {
        let Some(Occurrence { diagnostic, .. }) = sliced.occurrences.get(id) else {
            return;
        };
        let (preview, walk) = (&sliced.preview, &mut self.walk);
        let layer = diagnostic.layer;
        self.selected = Some(id);
        self.options.layers[1] = layer;
        self.options.layers[0] = self.options.layers[0].min(layer);
        let center = point(diagnostic, preview);
        walk.is_playing = false;
        walk.go_to_movement(layer, preview.movement_near(diagnostic), center, preview);
        // The card with the movement appears above the list and moves it.
        self.is_revealing |= !self.is_path;
        self.is_path = true;
        // Enough around it to recognise the part, and to see the nozzle.
        const AROUND: f64 = 6.0;
        let [width, depth] = diagnostic.size.unwrap_or_default();
        let nozzle = preview.position(walk.moment(preview));
        let nozzle = nozzle.map_or(0.0, |nozzle| 1.2 * nozzle.distance(center));
        let around = AROUND.max(width + depth).max(nozzle);
        self.focus = Some(Focus::Place(center, around));
    }

    /// The movement where the nozzle is, or the number of movements at the end.
    fn here(&self, preview: &Preview) -> usize {
        if self.walk.is_at_end(preview) {
            preview.movements.len()
        } else {
            self.walk.moment(preview).movement
        }
    }

    /// Which of the stops the nozzle is at. Several may be about the same movement.
    fn stop(&self, preview: &Preview) -> Option<usize> {
        let movement = self.walk.moment(preview).movement;
        let current = (movement, self.selected?);
        self.stops.iter().position(|stop| *stop == current)
    }

    /// Goes to the next warning along the path or to the one before, layer by layer. Only without
    /// one it goes to the end or the start of the print.
    fn go_to_warning(&mut self, is_forward: bool, sliced: &Sliced) {
        let preview = &sliced.preview;
        let here = self.here(preview);
        let next = match (self.stop(preview), is_forward) {
            (Some(current), true) => Some(current + 1),
            (Some(current), false) => current.checked_sub(1),
            (None, true) => Some(self.stops.partition_point(|stop| stop.0 <= here)),
            (None, false) => {
                let before = self.stops.partition_point(|stop| stop.0 < here);
                before.checked_sub(1)
            }
        };
        if let Some((_, id)) = next.and_then(|next| self.stops.get(next)) {
            return self.reveal(*id, sliced);
        }
        self.walk.is_playing = false;
        self.selected = None;
        self.focus = Some(Focus::Everything);
        if is_forward {
            self.walk.go_to_end(preview);
        } else {
            self.walk.go_to_start(preview);
        }
    }

    /// Goes to a diagnostic that the user did not choose in the list, also there.
    pub fn reveal(&mut self, id: OccurrenceId, sliced: &Sliced) {
        self.select(id, sliced);
        self.is_revealing = true;
    }

    /// What the scene should show, once.
    pub fn take_focus(&mut self) -> Option<Focus> {
        self.focus.take()
    }

    /// The marks of the visible places in the visible layers, and that of the selected diagnostic.
    pub fn marks(&self, sliced: &Sliced) -> Vec<Mark> {
        let [first, last] = self.visible(sliced).layers;
        let mark = |id: OccurrenceId, is_selected: bool| {
            let diagnostic = &sliced.occurrences.get(id)?.diagnostic;
            Some(Mark {
                id,
                point: point(diagnostic, &sliced.preview),
                severity: diagnostic.severity(),
                is_selected,
            })
        };
        let selected = self.occurrence(sliced);
        let selected_place = selected.and_then(|one| Some((one.group, one.place?)));
        let listed = self.listed.iter().filter(|id| {
            let one = &sliced.occurrences[**id];
            let place = place_of(one, sliced);
            // Layers of places are counted from one.
            let is_visible = place
                .is_some_and(|place| place.first_layer <= last + 1 && place.last_layer > first);
            let group = &sliced.summary.plan.diagnostics[one.group];
            // The selected one has a mark of its own, in its layer.
            let is_other = selected_place.is_none()
                || selected_place != one.place.map(|place| (one.group, place));
            is_visible && is_other && self.shows(group.severity)
        });
        let marks = listed.filter_map(|id| mark(*id, false));
        let is_near = |one: &&Occurrence| (first..=last).contains(&one.diagnostic.layer);
        let selected = selected.filter(is_near).and(self.selected);
        marks
            .chain(selected.and_then(|id| mark(id, true)))
            .collect()
    }

    fn colours(&mut self, ui: &mut Ui, sliced: &Sliced) {
        if self.shows_remains && self.options.shows_difference && can_compare(&sliced.preview) {
            difference_colours(ui, &sliced.preview);
            return;
        }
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
                    let amount = if is_print(sliced) {
                        format!("{:.2} cm³", deposit.volume_mm3 / 1000.0)
                    } else {
                        format!("{:.2} m", deposit.length_mm / 1000.0)
                    };
                    key(ui, color, &format!("{} · {amount}", tr(name(role))));
                }
            }
        }
        let travels = if is_print(sliced) {
            "Movements without printing"
        } else {
            "Movements without cutting"
        };
        ui.checkbox(&mut options.travels, tr(travels));
    }

    /// Lets the user choose whether the scene shows the real parts below the layer, or what remains after
    /// milling.
    pub fn model_choice(&mut self, ui: &mut Ui, sliced: &Sliced) {
        match sliced.summary.plan.profile {
            Profile::Printer => {}
            Profile::Laser => return, // The path lies on the sheet, and nothing is below.
            Profile::Mill => {
                let choice = ui.checkbox(&mut self.shows_remains, tr("Simulated result"));
                choice.on_hover_text(tr(
                    "What the cutters leave of the material, up to the place where you are.",
                ));
                ui.add_enabled_ui(self.shows_remains && can_compare(&sliced.preview), |ui| {
                    let options = &mut self.options;
                    let outer = ui.checkbox(&mut options.shows_outer, tr("Outer surface"));
                    outer.on_hover_text(tr(
                        "Also shows the material around the part that no cutter touches.",
                    ));
                    let name = tr("Difference from the part");
                    let difference = ui.checkbox(&mut options.shows_difference, name);
                    difference.on_hover_text(tr(
                        "Colours show where the milled object is not like the real one. The path is \
                         hidden.",
                    ));
                });
                return;
            }
        }
        let choice = ui.checkbox(&mut self.options.shows_model, tr("Real model below"));
        choice.on_hover_text(tr(
            "Shows the model, cut open where the layer below ends. With \"Only this one\" it takes \
             the place of the layers below, so you can see its inside and compare its shape with \
             the filament of this layer.",
        ));
    }

    /// What the scene shows.
    pub fn visible(&self, sliced: &Sliced) -> BeadOptions {
        let mut options = self.options;
        if self.is_path {
            let last = self.walk.layer;
            options.layers = [if self.only_one { last } else { 0 }, last];
            options.moment = Some(self.walk.moment(&sliced.preview));
        } else if self.is_live {
            options.nozzle = Some(self.walk.moment(&sliced.preview));
        }
        if sliced.preview.milled.is_some() || sliced.preview.is_turned() {
            options.shows_model = self.shows_remains;
        }
        options
    }

    /// The controls below the scene: whole layers, or the path of the nozzle.
    ///
    /// While the scene follows the printer, only what changes the picture can be used.
    pub fn navigate(&mut self, ui: &mut Ui, sliced: &Arc<Sliced>, room: Room) {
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
            if self.printer.is_printing_this(sliced) {
                let button = ui.add(theme::choice(&tr("Show path in realtime"), self.is_live));
                let help =
                    "Follows the machine. The place between two of its answers is estimated.";
                if button.on_hover_text(tr(help)).clicked() {
                    self.is_live = !self.is_live;
                }
            }
            for (name, is_path) in [("Whole layers", false), ("Path", true)] {
                let button = ui.add(theme::choice(&tr(name), self.is_path == is_path));
                if button.clicked() && self.is_path != is_path {
                    self.change_mode(preview);
                }
            }
            if is_upright {
                ui.checkbox(&mut self.only_one, tr("Only this one"));
            }
            if room == Room::Wide {
                self.model_choice(ui, sliced);
            }
            if self.is_path {
                if !is_upright {
                    ui.separator();
                }
                if self.is_live {
                    ui.disable();
                }
                self.play(ui, sliced);
            }
        });
        let is_free = !self.is_live;
        let mut layer = if self.is_path {
            self.walk.layer
        } else {
            self.options.layers[1].min(count - 1)
        } + 1;
        let old = layer;
        ui.horizontal(|ui| {
            let text = format!("of {count}");
            slider(ui, "Layer", rest, |ui| {
                ui.add_enabled(is_free, Slider::new(&mut layer, 1..=count).integer())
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
                ui.add_enabled(is_free, slider.fixed_decimals(digits).step_by(0.0))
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
        if self.is_live {
            // The printer decides the place.
            self.options.layers[1] = self.walk.layer;
        } else if self.is_path {
            let layer = self.options.layers[1];
            let is_last = layer + 1 >= preview.layers.len();
            self.walk
                .go_to_layer(if is_last { 0 } else { layer }, preview);
        } else {
            self.options.layers[1] = self.walk.layer;
        }
    }

    /// The buttons that advance along the path.
    fn play(&mut self, ui: &mut Ui, sliced: &Sliced) {
        let preview = &sliced.preview;
        // A widget with the focus uses these keys itself.
        let is_free = !self.is_live && ui.memory(|memory| memory.focused().is_none());
        let walk = &mut self.walk;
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
        let button = theme::primary(&name).min_size(egui::vec2(104.0, 30.0));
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
        let mut warning = None;
        for (name, help, is_forward) in [
            (
                "Previous warning",
                "Goes to the warning before this place, or to the start of the print",
                false,
            ),
            (
                "Next warning",
                "Goes to the warning after this place, or to the end of the print",
                true,
            ),
        ] {
            if ui.button(tr(name)).on_hover_text(tr(help)).clicked() {
                warning = Some(is_forward);
            }
        }
        let count = self.stops.len();
        let text = match self.stop(preview) {
            Some(index) => format!("Warning {} of {count}", index + 1),
            None => format!("Warnings: {count}"),
        };
        ui.label(RichText::new(tr(&text)).color(theme::MUTED));
        let walk = &mut self.walk;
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
        if let Some(is_forward) = warning {
            self.go_to_warning(is_forward, sliced);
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

/// The place of a diagnostic in the list, unless there are too many.
fn place_of<'a>(one: &Occurrence, sliced: &'a Sliced) -> Option<&'a DiagnosticPlace> {
    let group = sliced.summary.plan.diagnostics.get(one.group)?;
    group.places.get(one.place?)
}

/// Where a diagnostic is on the machine.
fn point(diagnostic: &Diagnostic, preview: &Preview) -> Point3 {
    let position = diagnostic.position;
    let height = if preview.milled.is_none() {
        preview.height_at(diagnostic)
    } else {
        // A cutter goes down.
        preview.floor(diagnostic.layer)
    };
    Point3::new(position.x, position.y, height)
}

/// Everything about a diagnostic, for whoever points at it: what happened, the numbers, why it
/// matters and what to do.
pub fn explain(ui: &mut Ui, id: OccurrenceId, sliced: &Sliced) {
    let Some(one) = sliced.occurrences.get(id) else {
        return;
    };
    let (code, severity) = (one.diagnostic.code, one.diagnostic.severity());
    let name = place_of(one, sliced).map_or_else(
        || tr(&format!("Layer {}", one.diagnostic.layer + 1)),
        place_name,
    );
    let mut lines = vec![capitalized(&tr(&code.to_string())), name];
    lines.extend(findings(one, sliced));
    // A group may have places that matter less than others.
    lines.push(tr(code.cause(severity)));
    if let Some(advice) = code.advice().filter(|_| severity == Severity::Warning) {
        lines.push(format!("{}: {}", tr("What you can do"), tr(advice)));
    }
    ui.add(egui::Label::new(lines.join("\n")).wrap());
}

/// A small length.
fn short(length: f64) -> String {
    if length < 0.1 {
        format!("{:.2} µm", 1000.0 * length)
    } else {
        format!("{length:.2} mm")
    }
}

/// The numbers that a diagnostic was decided with, as sentences in English.
fn numbers(diagnostic: &Diagnostic) -> Vec<String> {
    let Some(evidence) = diagnostic.evidence else {
        return Vec::new();
    };
    match evidence {
        Evidence::Distance { found_mm, limit_mm } => {
            let (found, limit) = (short(found_mm), short(limit_mm));
            vec![match diagnostic.code {
                DiagnosticCode::OpenSurface => format!(
                    "The two ends of the open line are {found} apart, and only gaps of up to {limit} are closed."
                ),
                DiagnosticCode::ClosedGap => {
                    format!("The gap is {found} wide, and gaps of up to {limit} are closed.")
                }
                DiagnosticCode::DroppedDetail => format!(
                    "Its area divided by its perimeter is {found}, and details of up to {limit} are left out."
                ),
                DiagnosticCode::UnprovenCrossing => format!(
                    "Both curves are {found} apart where they were cut, and up to {limit} they count as touching."
                ),
                _ => format!(
                    "The ends of both curves are {found} apart, and up to {limit} is accepted."
                ),
            }]
        }
        Evidence::Thin {
            area_mm2,
            width_mm,
            narrowest_bead_mm,
            limit_mm2,
        } => vec![
            format!("An area of {area_mm2:.2} mm² stays empty. It is about {width_mm:.2} mm wide."),
            format!(
                "The narrowest bead that the settings allow is {narrowest_bead_mm:.2} mm wide."
            ),
            format!(
                "Places of more than {limit_mm2:.2} mm² are reported, which is the square of the width of a bead."
            ),
        ],
        Evidence::Floating { area_mm2, bead_mm } => vec![
            format!(
                "The piece has an area of {area_mm2:.2} mm², and nothing of it lies on layer {}.",
                diagnostic.layer
            ),
            format!("The usual bead is {bead_mm:.2} mm wide, and the supports are off."),
        ],
        Evidence::ShortLayer {
            time_s,
            moving_s,
            required_s,
            length_mm,
            needed_mm_s,
            lowest_mm_s,
        } => vec![
            format!(
                "At {lowest_mm_s:.1} mm/s, the lowest speed that the settings allow, the layer takes {time_s:.1} s: {length_mm:.1} mm of beads, and {moving_s:.1} s without printing."
            ),
            format!(
                "The settings ask for at least {required_s:.1} s, so {:.1} s are missing.",
                required_s - time_s
            ),
            format!("To take that long, it would have to print at {needed_mm_s:.1} mm/s."),
        ],
    }
}

/// What is known about a diagnostic, as sentences in the language of the user.
fn findings(one: &Occurrence, sliced: &Sliced) -> Vec<String> {
    let layer = one.diagnostic.layer + 1;
    let mut lines = numbers(&one.diagnostic);
    if place_of(one, sliced).is_some_and(|place| place.last_layer > place.first_layer) {
        lines.push(format!("These numbers are those of layer {layer}."));
    }
    if let Some(piece) = one.diagnostic.floating {
        let printed = if piece.is_printed {
            "It is large enough to be printed, so the filament would hang in the air."
        } else {
            "It is smaller than a bead, so nothing is printed there in this layer."
        };
        lines.push(printed.to_owned());
        lines.push(match piece.joins {
            Some(layer) => format!("In layer {} it is connected to another piece.", layer + 1),
            None => "No other piece is connected to it in the next 20 layers.".to_owned(),
        });
    }
    lines.iter().map(|text| tr(text)).collect()
}

/// What is known about the selected diagnostic. A finger cannot point at it to read it.
fn details(ui: &mut Ui, one: &Occurrence, sliced: &Sliced) {
    let at = point(&one.diagnostic, &sliced.preview);
    let position = format!("X {:.1}  Y {:.1}  Z {:.1} mm", at.x, at.y, at.z);
    fact(ui, "Position", position);
    for text in findings(one, sliced) {
        ui.add(egui::Label::new(text).wrap());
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
fn movement(ui: &mut Ui, walk: &Walk, sliced: &Sliced, is_cold: bool) {
    let preview = &sliced.preview;
    let profile = sliced.summary.plan.profile;
    let moment = walk.moment(preview);
    let Some(numbers) = preview
        .pieces
        .chunks(Preview::STRIDE)
        .nth(moment.piece as usize)
    else {
        return;
    };
    let [now, before] = walk.tools(preview).map(|tools| Tools {
        nozzle_c: if is_cold { 0.0 } else { tools.nozzle_c },
        bed_c: if is_cold { 0.0 } else { tools.bed_c },
        ..tools
    });
    let kind = numbers[9] as usize;
    let (color, text) = if moment.is_waiting {
        let text = match profile {
            Profile::Printer => "Waiting for the filament",
            Profile::Laser | Profile::Mill => "Waiting",
        };
        (theme::MUTED, text.to_owned())
    } else {
        let role = Preview::ROLES.get(kind);
        let travel = match profile {
            Profile::Printer => "Travel, without printing",
            Profile::Laser | Profile::Mill => "Travel, without cutting",
        };
        let travel = if preview.is_turning(moment.movement) {
            "The axes turn"
        } else {
            travel
        };
        let text = role.map_or(travel, |role| name(*role));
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
    for (tool, value, is_on, is_new) in tools(profile, now, before) {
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
fn tools(profile: Profile, now: Tools, before: Tools) -> Vec<(&'static str, String, bool, bool)> {
    let switch = |name, is_on: bool, was_on: bool| {
        let state = if is_on { "on" } else { "off" };
        (name, state.to_owned(), is_on, is_on != was_on)
    };
    match profile {
        Profile::Printer => {}
        Profile::Laser => {
            return vec![
                switch("Beam", now.has_beam, before.has_beam),
                switch("Air", now.has_coolant, before.has_coolant),
            ];
        }
        Profile::Mill => {
            let spindle = match now.spindle_rpm {
                0.0 => "off".to_owned(),
                speed => format!("{speed:.0} rpm"),
            };
            let is_new = now.spindle_rpm != before.spindle_rpm;
            let angles = ["A", "B", "C"].into_iter().zip(now.angles);
            let angles = angles.filter_map(|(axis, angle)| Some(format!("{axis} {:.1}°", angle?)));
            let angles: Vec<String> = angles.collect();
            let mut rows = vec![
                (
                    "Tool",
                    format!("T{}", now.tool),
                    now.tool > 0,
                    now.tool != before.tool,
                ),
                ("Spindle", spindle, now.spindle_rpm > 0.0, is_new),
                switch("Coolant", now.has_coolant, before.has_coolant),
            ];
            if !angles.is_empty() {
                let is_new = now.angles != before.angles;
                rows.push(("Rotary axes", angles.join(" "), true, is_new));
            }
            return rows;
        }
    }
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
    vec![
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
    // What an assistant wants to know has its bar in the footer, so that nothing moves here.
    if let Some(progress) = studio.slicing_progress() {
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
    let is_unsafe = studio
        .result()
        .is_some_and(|sliced| sliced.summary.problem.is_some());
    if is_current && is_unsafe {
        warning(
            ui,
            "The path is not safe, so there is no G-code. The scene shows it up to where it fails: press “Play” to see \
             it from the start.",
        );
        ui.horizontal_wrapped(|ui| discard(ui, &mut request));
    } else if is_current {
        ui.horizontal_wrapped(|ui| {
            if ui.add(theme::primary(&tr("Download G-code"))).clicked() {
                request = Some(Request::SaveGcode);
            }
            discard(ui, &mut request);
        });
        let sliced_is_turned = studio
            .result()
            .is_some_and(|sliced| sliced.preview.is_turned());
        let text = match studio.settings().profile {
            Profile::Printer => {
                "Check the size of the bed, the temperatures and the retraction before you \
                 print, and stay near the machine."
            }
            Profile::Laser => {
                "Open it in the program of your laser. Set the origin at the front left of the bed and \
                 the focus on the sheet, wear the right glasses and stay near the machine."
            }
            Profile::Mill
                if sliced_is_turned
                    && studio.settings().mill.rotary.place != RotaryPlace::Table =>
            {
                "Open it in the program of your machine. Set the origin on the table with the head upright, X \
                 and Y at the axis of the table or below the middle of the material, and all rotary axes to \
                 zero. The G-code is only right for the pivot and the lengths of the tools in the settings. Try \
                 it in the air first."
            }
            Profile::Mill if sliced_is_turned => {
                "Open it in the program of your machine. Set the origin of X, Y and Z where the rotary \
                 axes meet, and not on the material, and all rotary axes to zero. Keep the clamps out of \
                 the way and stay near the machine."
            }
            Profile::Mill => {
                "Open it in the program of your machine. Set the origin where the settings say and Z = 0 \
                 on top of the material, keep the clamps out of the way and stay near the machine."
            }
        };
        ui.label(RichText::new(tr(text)).small().color(theme::MUTED));
        let mill = &studio.settings().mill;
        if sliced_is_turned && mill.machine.controller == Controller::Printhor {
            warning(
                ui,
                "Only use it with a firmware that has these rotary axes. Another one ignores them, and the tool \
                 hits the part.",
            );
        }
    } else {
        if studio.result().is_some() {
            let text = match studio.settings().profile {
                Profile::Printer => "Something changed after this result. Slice again to use it.",
                _ => "Something changed after this result. Calculate it again to use it.",
            };
            warning(ui, text);
        }
        ui.horizontal_wrapped(|ui| {
            let name = match studio.settings().profile {
                Profile::Printer => "Slice",
                Profile::Laser | Profile::Mill => "Calculate the path",
            };
            let button = ui.add_enabled(obstacle.is_none(), theme::primary(&tr(name)));
            if button.clicked() {
                request = Some(Request::Slice);
            }
            if studio.result().is_some() {
                discard(ui, &mut request);
            }
        });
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

/// The button that forgets the result.
fn discard(ui: &mut Ui, request: &mut Option<Request>) {
    let help = "Forgets the layers and the G-code, so that you can slice again";
    let button = ui.button(tr("Discard result"));
    if button.on_hover_text(tr(help)).clicked() {
        *request = Some(Request::Discard);
    }
}

/// Whether it is for a printer.
fn is_print(sliced: &Sliced) -> bool {
    sliced.summary.plan.profile == Profile::Printer
}

fn totals(ui: &mut Ui, sliced: &Sliced) {
    let (plan, report) = (&sliced.summary.plan, &sliced.summary.report);
    let minutes = (report.duration_s / 60.0).round() as u64;
    let time = match (minutes / 60, minutes % 60) {
        (0, 0) => format!("about {:.0} s", report.duration_s),
        (0, minutes) => format!("about {minutes} min"),
        (hours, minutes) => format!("about {hours} h {minutes} min"),
    };
    if !is_print(sliced) {
        fact(ui, "Time", tr(&time));
        let work: f64 = report.deposits.iter().map(|one| one.length_mm).sum();
        fact(ui, "Length of the cuts", format!("{:.2} m", work / 1000.0));
        if plan.profile == Profile::Mill {
            let volume = format!("{:.2} cm³", report.removed_mm3 / 1000.0);
            fact(ui, "Removed material", volume);
        }
        if let Some(found) = &report.difference {
            let share = format!("{:.1} %", 100.0 * found.matching_share);
            fact(ui, "Surface like the part", share);
            let left = format!(
                "{:.2} cm³, up to {:.2} mm high",
                found.left_mm3 / 1000.0,
                found.left_height_mm
            );
            fact(ui, "Material left over", tr(&left));
            if let Some(hidden) = found.unreachable_mm3 {
                let hidden = format!("{:.2} cm³", hidden / 1000.0);
                fact(ui, "Out of reach from above", hidden);
            }
            let deepest = format!("{:.2} mm", found.deepest_cut_mm);
            fact(ui, "Deepest cut into the part", deepest);
        }
        fact(ui, "Levels", plan.layers.to_string());
        return;
    }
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

/// What the colours of the difference mean.
fn difference_colours(ui: &mut Ui, preview: &Preview) {
    let [right, little, much, hidden, deep] = theme::DIFFERENCE;
    let wanted = preview.turned.as_ref().and_then(Turned::wanted);
    let (allowed, most, out_of_reach) = match wanted {
        Some(wanted) => (
            format!("{:.2}", wanted.allowed()),
            format!("{:.1}", wanted.much()),
            "Left over, out of reach from every side",
        ),
        None => (
            CONTACT.to_string(),
            MUCH.to_string(),
            "Left over, out of reach from above",
        ),
    };
    let like = tr(&format!("Like the part, within {allowed} mm"));
    key(ui, right, &like);
    key(ui, little, &tr("A little material left over"));
    key(ui, much, &tr(&format!("{most} mm left over, or more")));
    key(ui, hidden, &tr(out_of_reach));
    key(ui, deep, &tr("Cut too deep"));
}

/// Whether the scene can show how the material differs from the part.
fn can_compare(preview: &Preview) -> bool {
    let turned = preview.turned.as_ref();
    preview.milled.is_some() || turned.is_some_and(|turned| turned.wanted().is_some())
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
        Role::Overhang => "Overhanging walls",
        Role::PrimeLine => "Prime line",
        Role::Cut => "Cut",
        Role::Engrave => "Engraving",
        Role::Score => "Scored line",
        Role::Rough => "Roughing",
        Role::Finish => "Finish",
        Role::Drill => "Drilling",
        Role::Entry => "Ways in and out",
    }
}

fn capitalized(text: &str) -> String {
    let mut letters = text.chars();
    let first = letters
        .next()
        .map(|letter| letter.to_uppercase().collect::<String>());
    first.into_iter().chain([letters.collect()]).collect()
}

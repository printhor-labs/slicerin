//! The card that sends the G-code to a printer, a laser or a milling machine, and follows it.

use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, Button, ProgressBar, RichText, Ui};
use slicerin_engine::{
    FirmwareCheck, FirmwareReport, Outcome, Profile, Protocol, RehearsalError, RotaryAxes,
    RotaryPlace, Settings, Stream, StreamState, check_firmware,
};

use super::help::muted;
use super::result::Request;
use super::settings::Editor;
use super::{fact, warning};
use crate::job::Sliced;
use crate::language::tr;
use crate::printer::Printer;
use crate::theme;

/// The usual speeds of serial ports, in bits per second.
const BAUD_RATES: [u32; 5] = [57_600, 115_200, 250_000, 500_000, 1_000_000];

/// A printer keeps at most about this many commands that it has accepted and not done yet.
const BUFFER: usize = 32;

/// How far a movement by hand goes, in mm.
const STEPS: [f64; 4] = [0.1, 1.0, 10.0, 50.0];
/// The speed of movements by hand, in mm/s. Never faster than the machine.
const JOG_SPEED: f64 = 15.0;

/// How long the texts of a working machine stay, in seconds. Nobody can read them faster.
const READING_TIME: f64 = 0.5;
/// How many lines of the machine are visible. There is always room for them, so that nothing jumps.
const ANSWERS: usize = 4;

/// How to print, and the printer.
#[derive(Debug, Clone)]
pub struct PrinterPage {
    /// Whether the host can reach a printer.
    pub is_possible: bool,
    /// Whether filament and heat are left out. Never kept for the next visit, like the next one.
    is_dry: bool,
    /// Whether each command waits for the user.
    is_stepping: bool,
    baud_rate: u32,
    /// How far a movement by hand goes, in mm.
    step: f64,
    /// Which kind of machine is connected, or would be.
    profile: Profile,
    /// Whether the machine turns the material. Then the origin is where its rotary axes meet.
    turns: bool,
    /// Whether a head tilts the tool. Then the origin is on the table.
    tilts: bool,
    protocol: Option<Protocol>,
    /// The highest speeds of the machine along X and Y, and along Z, in mm/s.
    speeds: [f64; 2],
    printer: Option<Printer>,
    /// What it prints, or printed last.
    printed: Option<Arc<Sliced>>,
    /// The time of the program that the machine has probably reached, and when that was calculated,
    /// both in seconds.
    reached: Option<[f64; 2]>,
    /// What the user already knows.
    told: Option<(StreamState, Option<Outcome>)>,
    /// How the settings differ from those of the machine.
    checked: Option<Checked>,
    /// The texts of the machine that are visible, and since when, in seconds.
    shown: Option<(f64, Talk)>,
}

/// What goes to the machine and comes from it. While it works, this changes many times in a second.
#[derive(Debug, Clone, PartialEq, Default)]
struct Talk {
    last: Option<String>,
    next: Option<String>,
    /// The unit of the filament.
    unit: &'static str,
    heard: Vec<String>,
}

/// The settings next to those of the machine. It is only done again when one of both changes.
#[derive(Debug, Clone)]
struct Checked {
    settings: Settings,
    report: FirmwareReport,
    check: FirmwareCheck,
    /// Name, value here, value in the machine and the command that tells it.
    rows: Vec<[String; 4]>,
    /// The language of the rows may change.
    language: String,
}

impl Default for PrinterPage {
    fn default() -> Self {
        Self {
            is_possible: false,
            is_dry: false,
            is_stepping: false,
            baud_rate: 115_200,
            step: 1.0,
            profile: Profile::Printer,
            turns: false,
            tilts: false,
            protocol: Some(Protocol::Marlin),
            speeds: [JOG_SPEED; 2],
            printer: None,
            printed: None,
            reached: None,
            told: None,
            checked: None,
            shown: None,
        }
    }
}

impl PrinterPage {
    fn ask<R>(&self, question: impl FnOnce(&Stream) -> R) -> Option<R> {
        self.printer
            .as_ref()
            .map(|printer| printer.with(|stream| question(stream)))
    }

    /// Whether there is a connection, or one begins.
    pub fn is_connected(&self) -> bool {
        self.ask(|stream| !stream.is_closed()).unwrap_or(false)
    }

    /// Whether the printer is doing something.
    pub fn is_working(&self) -> bool {
        self.ask(Stream::is_working).unwrap_or(false)
    }

    /// Whether the print leaves out filament and heat.
    pub fn is_dry(&self) -> bool {
        self.ask(Stream::is_dry).unwrap_or(false)
    }

    /// Whether the printer is printing this result.
    pub fn is_printing_this(&self, sliced: &Arc<Sliced>) -> bool {
        let is_this = |printed| Arc::ptr_eq(printed, sliced);
        self.printed.as_ref().is_some_and(is_this) && self.ask(Stream::is_printing) == Some(true)
    }

    /// Follows the settings while there is no connection.
    pub fn use_settings(&mut self, settings: &Settings) {
        if self.is_connected() {
            return;
        }
        self.profile = settings.profile;
        self.turns =
            settings.profile == Profile::Mill && settings.mill.rotary.axes != RotaryAxes::None;
        self.tilts = self.turns && settings.mill.rotary.place != RotaryPlace::Table;
        self.protocol = settings.protocol();
        self.speeds = match settings.profile {
            Profile::Printer => [JOG_SPEED; 2],
            Profile::Laser => {
                let machine = &settings.laser.machine;
                [machine.max_speed_xy_mm_s, machine.max_speed_z_mm_s]
            }
            Profile::Mill => {
                let machine = &settings.mill.machine;
                [machine.max_speed_xy_mm_s, machine.max_speed_z_mm_s]
            }
        }
        .map(|speed| speed.min(JOG_SPEED));
    }

    /// Whether the machine that is connected, or would be, is the one of these settings.
    pub fn fits(&self, settings: &Settings) -> bool {
        self.profile == settings.profile && self.protocol == settings.protocol()
    }

    /// A text for a printer, or for another machine.
    fn either<'a>(&self, printer: &'a str, other: &'a str) -> &'a str {
        if self.profile == Profile::Printer {
            printer
        } else {
            other
        }
    }

    /// The title of the card.
    pub fn title(&self) -> &'static str {
        self.either("Print by USB", "Work by USB")
    }

    /// The speed of the port, in bits per second.
    pub fn baud_rate(&self) -> u32 {
        self.baud_rate
    }

    /// Uses the speed of the last visit, if it is one of the list.
    pub fn use_baud_rate(&mut self, rate: u32) {
        if BAUD_RATES.contains(&rate) {
            self.baud_rate = rate;
        }
    }

    /// Begins a connection. Returns the printer and the speed of its port.
    pub fn connect(&mut self) -> (Printer, u32) {
        let printer = Printer::new(Stream::new(self.protocol.unwrap_or_default()));
        self.printer = Some(printer.clone());
        self.told = None;
        (printer, self.baud_rate)
    }

    /// Starts a print, if the printer is free.
    pub fn print(&mut self, sliced: &Arc<Sliced>) -> Result<(), RehearsalError> {
        let Some(printer) = &self.printer else {
            return Ok(());
        };
        let gcode = String::from_utf8_lossy(&sliced.gcode);
        if printer.with(|stream| stream.print(&gcode, self.is_dry, self.is_stepping))? {
            self.printed = Some(Arc::clone(sliced));
            self.reached = None;
        }
        Ok(())
    }

    /// The time of the program that the machine has reached, in seconds, while it prints.
    ///
    /// A printer only tells what it has accepted, and does it a little later. So the time advances as
    /// in the real world, but never beyond what was accepted, and never further behind than a printer
    /// can remember. Whenever the machine stands still, it is exact.
    pub fn time(&mut self, ui: &Ui) -> Option<f64> {
        let preview = &self.printed.as_ref()?.preview;
        let reached = self.printer.as_ref()?;
        let reached = reached.with(|stream| stream.is_printing().then(|| stream.reached()))?;
        let [accepted, latest] = self.ask(|stream| {
            stream.is_printing().then(|| {
                let latest = stream.line(0);
                let is_exact = stream.is_settled();
                [
                    if is_exact {
                        latest
                    } else {
                        stream.line(BUFFER)
                    },
                    latest,
                ]
            })
        })??;
        // Some machines tell the line that they follow. Then nothing has to be guessed.
        let [accepted, latest] = match reached {
            Some(line) => [line.saturating_sub(1), line],
            None => [accepted, latest],
        };
        let [accepted, latest] = [accepted, latest].map(|line| preview.time_after(line));
        let now = ui.input(|input| input.time);
        let [before, then] = self.reached.unwrap_or([0.0, now]);
        let time = (before + now - then).max(accepted).min(latest);
        self.reached = Some([time, now]);
        if time < latest {
            ui.ctx().request_repaint_after(Duration::from_millis(40));
        }
        Some(time)
    }

    /// What the user should hear about the printer, once. An error is something that went wrong.
    pub fn news(&mut self) -> Option<Result<String, String>> {
        use StreamState::{
            Alarm, Clearing, Closed, Greeting, Homing, Idle, Paused, Pausing, Sending, Stopping,
            Waiting,
        };
        let now = self.ask(|stream| (stream.state().clone(), stream.outcome().cloned()))?;
        if self.told.as_ref() == Some(&now) {
            return None;
        }
        let is_dry = self.ask(Stream::is_dry)?;
        let note = self.ask(|stream| stream.note().is_some())?;
        let before = self.told.replace(now.clone());
        let (state, outcome) = now;
        let (old_state, old_outcome) = before.unwrap_or((Greeting, None));
        let text = match (state, outcome) {
            (Closed(Some(reason)), _) => return Some(Err(reason)),
            (Closed(None), _) => self.either(
                "The printer is disconnected.",
                "The machine is disconnected.",
            ),
            (Alarm(reason), _) => return Some(Err(reason)),
            (Clearing, _) => "Clearing the alarm.",
            (_, Some(outcome)) if old_outcome.as_ref() != Some(&outcome) => match outcome {
                Outcome::Done if is_dry => "The dry run is complete.",
                Outcome::Done => self.either("The print is complete.", "The work is complete."),
                Outcome::Homed => "The machine has found its origin.",
                Outcome::Cleared => self.either(
                    "The alarm is cleared. Home the axes before you go on.",
                    "The alarm is cleared. Check the origin of the work before you go on.",
                ),
                Outcome::Cancelled => {
                    self.either("The print was cancelled.", "The work was cancelled.")
                }
                Outcome::Failed(reason) => return Some(Err(reason)),
            },
            (Greeting, _) => self.either(
                "Connecting with the printer.",
                "Connecting with the machine.",
            ),
            (Idle, _) => self.either("The printer is ready.", "The machine is ready."),
            (Homing, _) => "The machine is looking for its origin.",
            (Pausing, _) => self.either(
                "The printer will pause in a moment.",
                "The machine will pause in a moment.",
            ),
            (Paused, _) if note => "The program waits for you.",
            (Paused, _) => self.either(
                "The print is paused. The heaters stay on.",
                "The work is paused. A spindle keeps turning.",
            ),
            (Stopping(_), _) => self.either("Stopping the printer.", "Stopping the machine."),
            (Sending | Waiting, _) => match old_state {
                // With steps, both change all the time.
                Sending | Waiting => return None,
                Pausing | Paused => self.either("The print goes on.", "The work goes on."),
                _ if is_dry => "The dry run has started.",
                _ => self.either("The print has started.", "The work has started."),
            },
        };
        Some(Ok(text.to_owned()))
    }

    /// Draws the card.
    pub fn show(&mut self, ui: &mut Ui, is_current: bool, settings: &Settings) -> Option<Request> {
        let is_connected = self.is_connected();
        if !is_connected && !self.is_possible {
            muted(
                ui,
                self.either(
                    "Only the web app can reach a printer, in a browser with Web Serial, such as \
                     Chrome or Edge on a computer. Download the G-code instead.",
                    "Only the web app can reach a machine, in a browser with Web Serial, such as \
                     Chrome or Edge on a computer. Download the G-code instead.",
                ),
            );
            return None;
        }
        if !is_connected && self.protocol.is_none() {
            muted(
                ui,
                "Klipper gets its G-code through its own computer and not by USB. Download the G-code \
                 and open it there.",
            );
            return None;
        }
        self.modes(ui);
        if !is_connected {
            self.port(ui);
            let connect = {
                let name = self.either("Connect to the printer", "Connect to the machine");
                ui.add(theme::primary(&tr(name)))
            };
            return connect.clicked().then_some(Request::ConnectPrinter);
        }
        let mut request = None;
        match self.ask(|stream| stream.state().clone())? {
            StreamState::Greeting => {
                let text = self.either(
                    "Waiting for the printer. If it does not answer, check the cable and the baud \
                     rate.",
                    "Waiting for the machine. If it does not answer, check the cable, the baud rate \
                     and the controller in the settings.",
                );
                ui.add(egui::Label::new(tr(text)).wrap());
            }
            StreamState::Idle => {
                self.check(settings);
                request = self.adjust(ui);
                request = request.or(self.begin(ui, is_current));
                request = request.or(self.firmware(ui));
            }
            StreamState::Alarm(reason) if self.profile != Profile::Printer => {
                warning(ui, &reason);
                muted(
                    ui,
                    "Find the cause first. After you clear the alarm, look for the ends of the axes \
                     or set the origin of the work again.",
                );
            }
            StreamState::Alarm(_) => {
                warning(
                    ui,
                    "The printer is in alarm and does nothing. Find the cause first, and then clear \
                     the alarm with the button below.",
                );
                muted(
                    ui,
                    "If that does not help, turn the printer off and on again. Marlin always needs \
                     that after an emergency stop.",
                );
            }
            StreamState::Clearing => {
                let text = "Clearing the alarm. If the printer does not answer, turn it off and on \
                            again.";
                ui.add(egui::Label::new(tr(text)).wrap());
            }
            StreamState::Homing => {
                ui.label(tr("The machine is looking for its origin."));
            }
            _ => request = self.follow(ui),
        }
        request = request.or(self.connection(ui));
        self.answers(ui);
        request
    }

    /// The two switches. Steps can also change during a print, but not what is sent.
    fn modes(&mut self, ui: &mut Ui) {
        let running = self.ask(|stream| {
            let modes = (stream.is_dry(), stream.is_stepping());
            stream.is_printing().then_some(modes)
        });
        let running = running.flatten();
        if let Some(modes) = running {
            // The switches show what really happens.
            (self.is_dry, self.is_stepping) = modes;
        }
        if self.profile == Profile::Mill {
            // A cutter that does not turn would break in the material.
            self.is_dry = false;
            let text =
                "To try a program without cutting, set the origin of Z well above the material.";
            muted(ui, text);
        } else {
            let dry = egui::Checkbox::new(&mut self.is_dry, tr("Dry run"));
            ui.add_enabled(running.is_none(), dry);
        }
        if running.is_none() && self.profile != Profile::Mill {
            muted(
                ui,
                self.either(
                    "Only the movements, without filament and without heat.",
                    "Only the movements, with the beam off.",
                ),
            );
        }
        ui.checkbox(&mut self.is_stepping, tr("Step by step"));
        if running.is_none() {
            muted(
                ui,
                self.either(
                    "Shows each command and waits for you before the printer gets it.",
                    "Shows each command and waits for you before the machine gets it.",
                ),
            );
        }
    }

    fn port(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            let label = ui.label(RichText::new(tr("Baud rate")).color(theme::MUTED));
            let choice = egui::ComboBox::from_id_salt("baud rate")
                .selected_text(self.baud_rate.to_string())
                .show_ui(ui, |ui| {
                    for rate in BAUD_RATES {
                        let name = rate.to_string();
                        let option = ui.selectable_value(&mut self.baud_rate, rate, name);
                        if option.clicked() {
                            // Only the pointer closes it by itself.
                            ui.close();
                        }
                    }
                });
            choice.response.labelled_by(label.id);
        });
    }

    /// The button that starts a print, and what happens then.
    fn begin(&self, ui: &mut Ui, is_current: bool) -> Option<Request> {
        if !is_current {
            muted(
                ui,
                self.either(
                    "Slice the parts first.",
                    "Plan the work first, with the settings of the machine that is connected.",
                ),
            );
            return None;
        }
        let name = if self.is_dry {
            "Start the dry run"
        } else {
            self.either("Print now", "Start the work")
        };
        let is_free = self.ask(Stream::is_free) == Some(true);
        if self
            .checked
            .as_ref()
            .is_some_and(|checked| !checked.rows.is_empty())
        {
            warning(
                ui,
                "Some settings are not those of the machine. See below before you start.",
            );
        }
        let start = ui.add_enabled(is_free, theme::primary(&tr(name)));
        if self.profile != Profile::Printer {
            warning(
                ui,
                match self.profile {
                    Profile::Mill => {
                        "The spindle will turn and the machine will move. The material must be fixed \
                         and the origin set. Wear glasses and stay near it."
                    }
                    _ if self.is_dry => {
                        "The machine will move. The origin must be set and its way must be free."
                    }
                    _ => {
                        "The laser will burn. The origin must be set. Wear its glasses, let the smoke \
                         out and never leave it alone."
                    }
                },
            );
        } else if self.is_dry {
            muted(
                ui,
                "The machine will move. Its bed must be empty and the nozzle clean.",
            );
        } else {
            warning(
                ui,
                "The machine will heat up and move. Its bed must be empty. Stay near it.",
            );
        }
        start.clicked().then_some(Request::Print)
    }

    /// Compares the settings with those that the machine has told.
    fn check(&mut self, settings: &Settings) {
        let report = self.ask(|stream| stream.firmware().cloned()).flatten();
        let report = report.filter(|_| self.fits(settings));
        let Some(report) = report else {
            self.checked = None;
            return;
        };
        let language = tr("Use the settings of the machine");
        let is_done = self.checked.as_ref().is_some_and(|checked| {
            checked.settings == *settings
                && checked.report == report
                && checked.language == language
        });
        if is_done {
            return;
        }
        let check = check_firmware(settings, &report);
        let editor = Editor::new();
        let rows = check.mismatches.iter().filter_map(|mismatch| {
            let values = [&mismatch.current, &mismatch.machine];
            let (name, [here, there]) = editor.describe(mismatch.setting, values)?;
            Some([name, here, there, mismatch.source.to_owned()])
        });
        self.checked = Some(Checked {
            rows: rows.collect(),
            settings: settings.clone(),
            report,
            check,
            language,
        });
    }

    /// The settings with the values of the machine, if they are still those that were compared.
    pub fn corrected(&self, settings: &Settings) -> Option<Settings> {
        let checked = self.checked.as_ref();
        let checked = checked.filter(|checked| checked.settings == *settings)?;
        Some(checked.check.corrected(settings))
    }

    /// Reads the settings of the machine, and shows what is different here.
    fn firmware(&self, ui: &mut Ui) -> Option<Request> {
        if self.protocol == Some(Protocol::Grbl) {
            return None;
        }
        ui.separator();
        let mut request = None;
        let (is_free, is_asking) = self.ask(|stream| (stream.is_free(), stream.is_asking()))?;
        let read = Button::new(tr("Read the settings of the machine"));
        let read = ui.add_enabled(is_free, read);
        let help = "Asks for its settings (M503) and its abilities (M115), and compares them with those here. Nothing moves \
                    and nothing changes in the machine.";
        if read.on_hover_text(tr(help)).clicked()
            && let Some(printer) = &self.printer
        {
            printer.with(Stream::ask_settings);
            request = Some(Request::WakePrinter);
        }
        if is_asking {
            muted(ui, "The machine is telling its settings.");
        }
        let Some(checked) = &self.checked else {
            return request;
        };
        if checked.report.is_empty() {
            warning(ui, "The machine did not tell its settings (M503).");
        }
        if checked.rows.is_empty() {
            if !checked.report.is_empty() {
                ui.label(tr("The settings agree with those of the machine."));
            }
        } else {
            warning(ui, "These settings are not those of the machine:");
            for [name, here, there, source] in &checked.rows {
                let text = tr(&format!(
                    "{name}: {here} here, {there} in the machine ({source})"
                ));
                ui.add(egui::Label::new(text).wrap());
            }
            let apply = ui.add(theme::primary(&checked.language));
            let help = "Changes the settings here to those of the machine. You can undo it. Slice again afterwards.";
            if apply.on_hover_text(tr(help)).clicked() {
                request = Some(Request::UseFirmware);
            }
        }
        for note in &checked.check.notes {
            warning(ui, &note.to_string());
        }
        muted(
            ui,
            "These are the settings in use: those of the EEPROM, unless a command has changed them since. The machine does not \
             tell the size of its bed and its nozzle, so check those yourself.",
        );
        request
    }

    /// Moves a laser or a mill by hand and sets the origin of the work.
    fn adjust(&mut self, ui: &mut Ui) -> Option<Request> {
        if self.profile == Profile::Printer {
            return None;
        }
        let printer = self.printer.clone()?;
        if let Some(place) = printer.with(|stream| stream.position()) {
            let [x, y, z] = place.map(|value| format!("{value:.2}"));
            fact(ui, "Position", format!("X {x}, Y {y}, Z {z}"));
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("Step of the movement")).color(theme::MUTED));
            for step in STEPS {
                let name = format!("{step} mm");
                let button = theme::choice(&name, self.step == step);
                if ui.add(button).clicked() {
                    self.step = step;
                }
            }
        });
        let is_possible = printer.with(|stream| stream.can_adjust());
        let mut way = None;
        let mut axes = None;
        ui.add_enabled_ui(is_possible, |ui| {
            for (axis, name) in ["X", "Y", "Z"].into_iter().enumerate() {
                ui.horizontal(|ui| {
                    for sign in [-1.0, 1.0] {
                        let text = format!("{name}{}", if sign < 0.0 { "-" } else { "+" });
                        let button = ui.add(Button::new(text).min_size(egui::vec2(56.0, 0.0)));
                        if button.clicked() {
                            let mut by = [0.0; 3];
                            by[axis] = sign * self.step;
                            way = Some((by, self.speeds[usize::from(axis == 2)]));
                        }
                    }
                });
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("Origin of X and Y here")).clicked() {
                    axes = Some([true, true, false]);
                }
                if ui.button(tr("Origin of Z here")).clicked() {
                    axes = Some([false, false, true]);
                }
            });
        });
        let help = match self.profile {
            Profile::Mill if self.tilts => {
                "Set the origin on the table, with the head upright: X and Y at the axis on which the table \
                 turns, or below the middle of the material if it does not turn, and Z where the tip touches the \
                 table. All rotary axes are at zero there. The head moves around the tip, so a wrong pivot or \
                 length of the tool makes it hit the part."
            }
            Profile::Mill if self.turns => {
                "Set the origin of X, Y and Z where the rotary axes meet, and not on the material. All \
                 rotary axes are at zero there. The G-code turns the part around this point, so a wrong \
                 origin makes the tool hit it."
            }
            Profile::Mill => {
                "Move the tool to where the G-code begins, and set the origin there. Z is zero when the \
                 tool touches the top of the material."
            }
            _ => {
                "Move the laser to the front left corner of the bed or the sheet, as the settings say, and set the origin there."
            }
        };
        muted(ui, help);
        printer.with(|stream| {
            if let Some((by, speed)) = way {
                stream.jog(by, speed);
            }
            if let Some(axes) = axes {
                stream.set_origin(axes);
            }
        });
        (way.is_some() || axes.is_some()).then_some(Request::WakePrinter)
    }

    /// The buttons that need a printer without work.
    fn connection(&self, ui: &mut Ui) -> Option<Request> {
        let printer = self.printer.as_ref()?;
        printer.with(|stream| {
            let is_idle = stream.is_free();
            // A printer that does not answer after it was cancelled can be left alone.
            let can_leave =
                !stream.is_working() || matches!(stream.state(), StreamState::Stopping(_));
            let mut is_changed = false;
            ui.horizontal_wrapped(|ui| {
                let home = ui.add_enabled(is_idle, Button::new(tr("Home the axes")));
                let help = self.either(
                    "Finds the ends of all axes. The machine moves in all directions, so take the \
                     part off the bed first.",
                    "Finds the ends of all axes. The machine needs switches there, and moves in all \
                     directions.",
                );
                if home.on_hover_text(tr(help)).clicked() {
                    stream.home();
                    is_changed = true;
                }
                let leave = ui.add_enabled(can_leave, Button::new(tr("Disconnect")));
                if leave.clicked() {
                    stream.disconnect();
                    is_changed = true;
                }
            });
            if is_idle {
                muted(
                    ui,
                    self.either(
                        "Take the part off the bed before you home the axes.",
                        "The tool must have a free way before you home the axes.",
                    ),
                );
            } else if !can_leave {
                muted(
                    ui,
                    self.either(
                        "Homing and disconnecting are possible when the printer has finished or was cancelled.",
                        "Homing and disconnecting are possible when the machine has finished or was cancelled.",
                    ),
                );
            }
            is_changed.then_some(Request::WakePrinter)
        })
    }

    /// What the printer does, and the button to go on.
    fn follow(&mut self, ui: &mut Ui) -> Option<Request> {
        let note = self.ask(|stream| stream.note().map(str::to_owned))?;
        let mut request = None;
        if let Some(note) = note {
            warning(ui, "The program waits for you.");
            // As the G-code says it.
            ui.add(egui::Label::new(RichText::new(note).monospace()).wrap());
            let printed = self.printed.as_ref();
            let help = if self.tilts {
                "Wait until the spindle stands still. The head is upright. Measure the new tool, so that Z is \
                 zero again when its tip touches the table, and check that it sticks out of the holder as far as \
                 the settings say. Raise it, and then go on."
            } else if printed.is_some_and(|printed| printed.preview.is_turned()) {
                "Wait until the spindle stands still. Measure the new tool, so that Z is zero again when \
                 its tip is at the height of the rotary axes, and not on the material. Raise it, and \
                 then go on."
            } else {
                "Wait until the spindle stands still. Set the origin of Z again with the new tool, \
                 raise it, and then go on."
            };
            muted(ui, help);
            request = self.adjust(ui);
        }
        let talk = self.talk(ui);
        let printer = self.printer.as_ref()?;
        let is_stepping = self.is_stepping;
        let is_print = self.profile == Profile::Printer;
        let followed = printer.with(|stream| {
            let mut is_changed = false;
            if stream.is_stepping() != is_stepping {
                stream.set_stepping(is_stepping);
                is_changed = true;
            }
            ui.separator();
            let protocol = stream.protocol();
            let [sent, count] = stream.progress();
            let share = sent as f32 / count.max(1) as f32;
            let bar = ProgressBar::new(share).fill(theme::ACCENT);
            let bar = ui.add(bar.desired_height(8.0));
            bar.widget_info(|| {
                let share = share * 100.0;
                let text = if is_print {
                    format!("Printing, {share:.0} %")
                } else {
                    format!("Working, {share:.0} %")
                };
                egui::WidgetInfo::labeled(egui::Role::ProgressIndicator, true, tr(&text))
            });
            fact(ui, "Commands", tr(&format!("{sent} of {count}")));
            if is_stepping {
                let is_ready = *stream.state() == StreamState::Waiting;
                let name = tr("Send the next command");
                if ui.add_enabled(is_ready, theme::primary(&name)).clicked() {
                    stream.advance();
                    is_changed = true;
                }
            }
            let last = talk.last.as_deref().unwrap_or_default();
            command(ui, "Last command", last, protocol, is_print, &talk);
            if let Some(next) = talk.next.as_ref().filter(|_| is_stepping) {
                command(ui, "Next one", next, protocol, is_print, &talk);
            }
            is_changed.then_some(Request::WakePrinter)
        });
        request.or(followed)
    }

    /// What goes to the machine and comes from it. While it works without waiting for the user, the texts stay for a moment.
    fn talk(&mut self, ui: &Ui) -> Talk {
        let now = ui.input(|input| input.time);
        let is_fast = self.ask(|stream| stream.is_working() && !stream.is_stepping());
        if let Some((since, talk)) = &self.shown
            && is_fast == Some(true)
            && talk.last.is_some()
            && (0.0..READING_TIME).contains(&(now - since))
        {
            return talk.clone();
        }
        let talk = self.ask(|stream| Talk {
            last: stream.last().map(str::to_owned),
            next: stream.next().map(str::to_owned),
            unit: if stream.is_volumetric() { "mm³" } else { "mm" },
            heard: stream.heard().map(str::to_owned).collect(),
        });
        let talk = talk.unwrap_or_default();
        if is_fast == Some(true) {
            // The last ones must become visible too if nothing else happens.
            ui.ctx()
                .request_repaint_after(Duration::from_secs_f64(READING_TIME));
        }
        self.shown = Some((now, talk.clone()));
        talk
    }

    /// The last lines of the printer.
    fn answers(&mut self, ui: &mut Ui) {
        let mut lines = self.talk(ui).heard;
        let is_working = self.is_working();
        if is_working {
            lines.resize(ANSWERS, String::new());
        }
        if !lines.is_empty() {
            let title = self.either("The printer says", "The machine says");
            ui.label(RichText::new(tr(title)).color(theme::MUTED));
        }
        for line in lines {
            row(ui, &line, |text| text.monospace().small());
        }
    }

    /// The buttons that pause and stop the printer, or end its alarm. They are visible on every page
    /// while it is at work or in alarm.
    pub fn brakes(&self, ui: &mut Ui) -> Option<Request> {
        if self.ask(|stream| matches!(stream.state(), StreamState::Alarm(_))) == Some(true) {
            let is_grbl = self.ask(Stream::protocol) == Some(Protocol::Grbl);
            let name = if is_grbl {
                "Clear the alarm ($X)"
            } else {
                "Clear the alarm (M999)"
            };
            let clear = ui.add(theme::primary(&tr(name)));
            let help = self.either(
                "Lets the printer work again. Nothing moves, and the heaters stay off.",
                "Lets the machine work again. Nothing moves, and the tool stays off.",
            );
            let is_pressed = clear.on_hover_text(tr(help)).clicked();
            let printer = self.printer.as_ref().filter(|_| is_pressed)?;
            printer.with(Stream::clear_alarm);
            return Some(Request::WakePrinter);
        }
        let is_moving = self.ask(Stream::is_moving) == Some(true);
        let printer = self.printer.as_ref().filter(|_| is_moving)?;
        printer.with(|stream| {
            let mut is_changed = false;
            ui.horizontal_wrapped(|ui| {
                let state = stream.state().clone();
                if stream.is_printing() {
                    let is_held = matches!(state, StreamState::Pausing | StreamState::Paused);
                    let name = if is_held {
                        "Resume"
                    } else {
                        self.either("Pause print", "Pause the work")
                    };
                    // Not while the tool still moves by hand.
                    let is_ready = stream.note().is_none() || stream.can_adjust();
                    if ui.add_enabled(is_ready, Button::new(tr(name))).clicked() {
                        if is_held {
                            stream.resume();
                        } else {
                            stream.pause();
                        }
                        is_changed = true;
                    }
                }
                let name = if state == StreamState::Homing {
                    "Stop homing"
                } else {
                    self.either("Cancel print", "Cancel the work")
                };
                let is_stopping = matches!(state, StreamState::Stopping(_));
                let can_cancel = stream.is_working() && !is_stopping;
                let cancel = ui.add_enabled(can_cancel, Button::new(tr(name)));
                let help = self.either(
                    "Ends it and turns off the heaters. It cannot go on afterwards.",
                    "Stops the machine and turns off its tool. It cannot go on afterwards.",
                );
                if cancel.on_hover_text(tr(help)).clicked() {
                    stream.cancel();
                    is_changed = true;
                }
                let halt = RichText::new(tr("Emergency stop")).color(theme::ERROR);
                if ui.button(halt).clicked() {
                    stream.halt();
                    is_changed = true;
                }
            });
            is_changed.then_some(Request::WakePrinter)
        })
    }
}

/// A text that always takes one line, also if it is empty or too long.
fn row(ui: &mut Ui, text: &str, style: fn(RichText) -> RichText) {
    // Nothing would have no height.
    let text = if text.is_empty() { " " } else { text };
    ui.add(egui::Label::new(style(RichText::new(text))).truncate());
}

/// A command as it is, and what it does. It always takes the same place, so that nothing jumps while they go by.
fn command(ui: &mut Ui, name: &str, code: &str, protocol: Protocol, is_print: bool, talk: &Talk) {
    ui.label(RichText::new(tr(name)).color(theme::MUTED));
    row(ui, code, RichText::monospace);
    let meaning = meaning(code, protocol, is_print, talk.unit);
    let meaning = meaning.map(|meaning| tr(&meaning)).unwrap_or_default();
    row(ui, &meaning, |text| text);
}

/// What a command does, for someone who does not know G-code. The unit is that of the filament.
fn meaning(code: &str, protocol: Protocol, is_print: bool, unit: &str) -> Option<String> {
    let mut words = code.split_whitespace();
    let command = words.next()?;
    let words: Vec<_> = words.collect();
    let value = |letter: char| words.iter().find_map(|word| word.strip_prefix(letter));
    let place = words
        .iter()
        .filter(|word| word.starts_with(['X', 'Y', 'Z']));
    let place = place.copied().collect::<Vec<_>>().join(" ");
    let angles: Vec<&str> = words
        .iter()
        .filter(|word| word.starts_with(['A', 'B', 'C']))
        .copied()
        .collect();
    let target = value('R').or_else(|| value('S')).unwrap_or("0");
    let heat = |name: &str, waits: bool| match (target, waits) {
        ("0", _) => format!("Turns off the heat of the {name}"),
        (_, true) => format!("Heats the {name} to {target} °C and waits"),
        (_, false) => format!("Sets the {name} to {target} °C"),
    };
    Some(match command {
        "G0" | "G1" | "G2" | "G3" | "G5" => match (place.is_empty(), value('E')) {
            (true, Some(length)) => match length.strip_prefix('-') {
                Some(length) => format!("Pulls the filament back by {length} {unit}"),
                None => format!("Pushes the filament by {length} {unit}"),
            },
            (true, None) if angles.is_empty() => return None,
            (true, None) => format!("Turns the work to {}", angles.join(" ")),
            (false, _) if !is_print => format!("Moves to {place}"),
            (false, Some(_)) => format!("Moves to {place} with filament"),
            (false, None) => format!("Moves to {place} without filament"),
        },
        "G4" if protocol == Protocol::Grbl => format!("Waits for {} s", value('P')?),
        "G4" => format!("Waits for {} ms", value('P')?),
        "G17" => "Arcs lie in the plane of X and Y".to_owned(),
        "G54" => "Coordinates count from the origin of the work".to_owned(),
        "G93" => "Each movement has its own time, because all axes move together".to_owned(),
        "G94" => "Speeds are per minute".to_owned(),
        "$H" => "Looks for the end of each axis: the machine moves in all directions".to_owned(),
        "M0" => "Waits for you".to_owned(),
        "M3" => "Turns the spindle on".to_owned(),
        "M4" => "Lets the beam on during the cuts".to_owned(),
        "M5" => "Turns the tool off".to_owned(),
        "M8" => "Turns the coolant or the air on".to_owned(),
        "M9" => "Turns the coolant or the air off".to_owned(),
        "G21" => "Coordinates are millimetres".to_owned(),
        "G28" => "Looks for the end of each axis: the machine moves in all directions".to_owned(),
        "G90" => "Coordinates count from the corner of the bed".to_owned(),
        "M83" => "Each movement says how much filament it needs".to_owned(),
        "M200" if value('S') == Some("0") => "Filament is measured by its length".to_owned(),
        "M200" => "Filament is measured by its volume".to_owned(),
        "G10" => "Pulls the filament back".to_owned(),
        "G11" => "Pushes the filament again".to_owned(),
        "M900" if value('K') == Some("0") => "Turns the pressure advance off".to_owned(),
        "M900" => format!("Sets the pressure advance to {}", value('K')?),
        "M104" => heat("nozzle", false),
        "M109" => heat("nozzle", true),
        "M140" => heat("bed", false),
        "M190" => heat("bed", true),
        "M106" => {
            let speed: f64 = value('S')?.parse().ok()?;
            format!("Turns the fan to {:.0} %", speed / 2.55)
        }
        "M107" => "Turns the fan off".to_owned(),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn commands_are_explained() {
        for (code, expected) in [
            (
                "G28",
                "Looks for the end of each axis: the machine moves in all directions",
            ),
            ("G0 X1 Y-2.5 F9000", "Moves to X1 Y-2.5 without filament"),
            ("G1 Z3 E0.2", "Moves to Z3 with filament"),
            ("G1 E-1 F1800", "Pulls the filament back by 1 mm"),
            ("M109 R215", "Heats the nozzle to 215 °C and waits"),
            ("M190 S60", "Heats the bed to 60 °C and waits"),
            ("M104 S0", "Turns off the heat of the nozzle"),
            ("M106 S255", "Turns the fan to 100 %"),
            ("M200 S1 D1.75", "Filament is measured by its volume"),
            ("M200 S0", "Filament is measured by its length"),
            ("G10", "Pulls the filament back"),
            ("M900 K0", "Turns the pressure advance off"),
            ("M900 K0.05", "Sets the pressure advance to 0.05"),
        ] {
            assert_eq!(
                meaning(code, Protocol::Marlin, true, "mm").as_deref(),
                Some(expected)
            );
        }
        let volume = meaning("G1 E-2.4 F1800", Protocol::Printhor, true, "mm³");
        assert_eq!(
            volume.as_deref(),
            Some("Pulls the filament back by 2.4 mm³")
        );
        assert_eq!(meaning("M999", Protocol::Marlin, true, "mm"), None);
        let turn = meaning("G0 A90 C180", Protocol::Grbl, false, "mm");
        assert_eq!(turn.as_deref(), Some("Turns the work to A90 C180"));
        let dwell = meaning("G4 P0.5", Protocol::Grbl, false, "mm");
        assert_eq!(dwell.as_deref(), Some("Waits for 0.5 s"));
    }
}

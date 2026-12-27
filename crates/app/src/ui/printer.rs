//! The card that sends the G-code to a printer and follows it.

use std::sync::Arc;
use std::time::Duration;

use eframe::egui::{self, Button, ProgressBar, RichText, Ui};
use slicerin_engine::{Firmware, Outcome, RehearsalError, Stream, StreamState};

use super::help::muted;
use super::result::Request;
use super::{fact, warning};
use crate::job::Sliced;
use crate::language::tr;
use crate::printer::Printer;
use crate::theme;

/// The usual speeds of serial ports, in bits per second.
const BAUD_RATES: [u32; 5] = [57_600, 115_200, 250_000, 500_000, 1_000_000];

/// A printer keeps at most about this many commands that it has accepted and not done yet.
const BUFFER: usize = 32;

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
    printer: Option<Printer>,
    /// What it prints, or printed last.
    printed: Option<Arc<Sliced>>,
    /// The time of the program that the machine has probably reached, and when that was calculated,
    /// both in seconds.
    reached: Option<[f64; 2]>,
    /// What the user already knows.
    told: Option<(StreamState, Option<Outcome>)>,
}

impl Default for PrinterPage {
    fn default() -> Self {
        Self {
            is_possible: false,
            is_dry: false,
            is_stepping: false,
            baud_rate: 115_200,
            printer: None,
            printed: None,
            reached: None,
            told: None,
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
        let printer = Printer::new(Stream::default());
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
        let before = self.told.replace(now.clone());
        let (state, outcome) = now;
        let (old_state, old_outcome) = before.unwrap_or((Greeting, None));
        let text = match (state, outcome) {
            (Closed(Some(reason)), _) => return Some(Err(reason)),
            (Closed(None), _) => "The printer is disconnected.",
            (Alarm(reason), _) => return Some(Err(reason)),
            (Clearing, _) => "Clearing the alarm.",
            (_, Some(outcome)) if old_outcome.as_ref() != Some(&outcome) => match outcome {
                Outcome::Done if is_dry => "The dry run is complete.",
                Outcome::Done => "The print is complete.",
                Outcome::Homed => "The machine has found its origin.",
                Outcome::Cleared => "The alarm is cleared. Home the axes before you go on.",
                Outcome::Cancelled => "The print was cancelled.",
                Outcome::Failed(reason) => return Some(Err(reason)),
            },
            (Greeting, _) => "Connecting with the printer.",
            (Idle, _) => "The printer is ready.",
            (Homing, _) => "The machine is looking for its origin.",
            (Pausing, _) => "The printer will pause in a moment.",
            (Paused, _) => "The print is paused. The heaters stay on.",
            (Stopping(_), _) => "Stopping the printer.",
            (Sending | Waiting, _) => match old_state {
                // With steps, both change all the time.
                Sending | Waiting => return None,
                Pausing | Paused => "The print goes on.",
                _ if is_dry => "The dry run has started.",
                _ => "The print has started.",
            },
        };
        Some(Ok(text.to_owned()))
    }

    /// Draws the card.
    pub fn show(&mut self, ui: &mut Ui, firmware: Firmware, is_current: bool) -> Option<Request> {
        let is_connected = self.is_connected();
        if !is_connected && !self.is_possible {
            muted(
                ui,
                "Only the web app can reach a printer, in a browser with Web Serial, such as Chrome or \
                 Edge on a computer. Download the G-code instead.",
            );
            return None;
        }
        if !is_connected && firmware == Firmware::Klipper {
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
            let connect = ui.add(theme::primary(&tr("Connect to the printer")));
            return connect.clicked().then_some(Request::ConnectPrinter);
        }
        let mut request = None;
        match self.ask(|stream| stream.state().clone())? {
            StreamState::Greeting => {
                let text = "Waiting for the printer. If it does not answer, check the cable and the \
                            baud rate.";
                ui.add(egui::Label::new(tr(text)).wrap());
            }
            StreamState::Idle => request = self.begin(ui, is_current),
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
        let dry = egui::Checkbox::new(&mut self.is_dry, tr("Dry run"));
        ui.add_enabled(running.is_none(), dry);
        if running.is_none() {
            muted(ui, "Only the movements, without filament and without heat.");
        }
        ui.checkbox(&mut self.is_stepping, tr("Step by step"));
        if running.is_none() {
            muted(
                ui,
                "Shows each command and waits for you before the printer gets it.",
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
            muted(ui, "Slice the parts first.");
            return None;
        }
        let name = if self.is_dry {
            "Start the dry run"
        } else {
            "Print now"
        };
        let start = ui.add(theme::primary(&tr(name)));
        if self.is_dry {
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

    /// The buttons that need a printer without work.
    fn connection(&self, ui: &mut Ui) -> Option<Request> {
        let printer = self.printer.as_ref()?;
        printer.with(|stream| {
            let is_idle = *stream.state() == StreamState::Idle;
            // A printer that does not answer after it was cancelled can be left alone.
            let can_leave =
                !stream.is_working() || matches!(stream.state(), StreamState::Stopping(_));
            let mut is_changed = false;
            ui.horizontal_wrapped(|ui| {
                let home = ui.add_enabled(is_idle, Button::new(tr("Home the axes")));
                let help = "Finds the ends of all axes. The machine moves in all directions, so take \
                            the part off the bed first.";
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
                muted(ui, "Take the part off the bed before you home the axes.");
            } else if !can_leave {
                muted(
                    ui,
                    "Homing and disconnecting are possible when the printer has finished or was cancelled.",
                );
            }
            is_changed.then_some(Request::WakePrinter)
        })
    }

    /// What the printer does, and the button to go on.
    fn follow(&self, ui: &mut Ui) -> Option<Request> {
        let printer = self.printer.as_ref()?;
        let is_stepping = self.is_stepping;
        printer.with(|stream| {
            let mut is_changed = false;
            if stream.is_stepping() != is_stepping {
                stream.set_stepping(is_stepping);
                is_changed = true;
            }
            ui.separator();
            let [sent, count] = stream.progress();
            let share = sent as f32 / count.max(1) as f32;
            let bar = ProgressBar::new(share).fill(theme::ACCENT);
            let bar = ui.add(bar.desired_height(8.0));
            bar.widget_info(|| {
                let text = format!("Printing, {:.0} %", share * 100.0);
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
            if let Some(last) = stream.last() {
                command(ui, "Last command", last);
            }
            if let Some(next) = stream.next().filter(|_| is_stepping) {
                command(ui, "Next one", next);
            }
            is_changed.then_some(Request::WakePrinter)
        })
    }

    /// The last lines of the printer.
    fn answers(&self, ui: &mut Ui) {
        let lines = self.ask(|stream| stream.heard().map(str::to_owned).collect::<Vec<_>>());
        let lines = lines.unwrap_or_default();
        if !lines.is_empty() {
            ui.label(RichText::new(tr("The printer says")).color(theme::MUTED));
        }
        for line in lines {
            let line = RichText::new(line).monospace().small();
            ui.add(egui::Label::new(line).truncate());
        }
    }

    /// The buttons that pause and stop the printer, or end its alarm. They are visible on every page
    /// while it is at work or in alarm.
    pub fn brakes(&self, ui: &mut Ui) -> Option<Request> {
        if self.ask(|stream| matches!(stream.state(), StreamState::Alarm(_))) == Some(true) {
            let clear = ui.add(theme::primary(&tr("Clear the alarm (M999)")));
            let help = "Lets the printer work again. Nothing moves, and the heaters stay off.";
            let is_pressed = clear.on_hover_text(tr(help)).clicked();
            let printer = self.printer.as_ref().filter(|_| is_pressed)?;
            printer.with(Stream::clear_alarm);
            return Some(Request::WakePrinter);
        }
        let printer = self.printer.as_ref().filter(|_| self.is_working())?;
        printer.with(|stream| {
            let mut is_changed = false;
            ui.horizontal_wrapped(|ui| {
                let state = stream.state().clone();
                if stream.is_printing() {
                    let is_held = matches!(state, StreamState::Pausing | StreamState::Paused);
                    let name = if is_held { "Resume" } else { "Pause print" };
                    if ui.button(tr(name)).clicked() {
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
                    "Cancel print"
                };
                let is_stopping = matches!(state, StreamState::Stopping(_));
                let cancel = ui.add_enabled(!is_stopping, Button::new(tr(name)));
                let help = "Ends it and turns off the heaters. It cannot go on afterwards.";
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

/// A command as it is, and what it does.
fn command(ui: &mut Ui, name: &str, code: &str) {
    ui.label(RichText::new(tr(name)).color(theme::MUTED));
    ui.add(egui::Label::new(RichText::new(code).monospace()).wrap());
    if let Some(meaning) = meaning(code) {
        ui.add(egui::Label::new(tr(&meaning)).wrap());
    }
}

/// What a command does, for someone who does not know G-code.
fn meaning(code: &str) -> Option<String> {
    let mut words = code.split_whitespace();
    let command = words.next()?;
    let words: Vec<_> = words.collect();
    let value = |letter: char| words.iter().find_map(|word| word.strip_prefix(letter));
    let place = words
        .iter()
        .filter(|word| word.starts_with(['X', 'Y', 'Z']));
    let place = place.copied().collect::<Vec<_>>().join(" ");
    let target = value('R').or_else(|| value('S')).unwrap_or("0");
    let heat = |name: &str, waits: bool| match (target, waits) {
        ("0", _) => format!("Turns off the heat of the {name}"),
        (_, true) => format!("Heats the {name} to {target} °C and waits"),
        (_, false) => format!("Sets the {name} to {target} °C"),
    };
    Some(match command {
        "G0" | "G1" | "G2" | "G3" | "G5" => match (place.is_empty(), value('E')) {
            (true, Some(length)) => match length.strip_prefix('-') {
                Some(length) => format!("Pulls the filament back by {length} mm"),
                None => format!("Pushes the filament by {length} mm"),
            },
            (true, None) => return None,
            (false, Some(_)) => format!("Moves to {place} with filament"),
            (false, None) => format!("Moves to {place} without filament"),
        },
        "G4" => format!("Waits for {} ms", value('P')?),
        "G21" => "Coordinates are millimetres".to_owned(),
        "G28" => "Looks for the end of each axis: the machine moves in all directions".to_owned(),
        "G90" => "Coordinates count from the corner of the bed".to_owned(),
        "M83" => "Each movement says how much filament it needs".to_owned(),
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
        ] {
            assert_eq!(meaning(code).as_deref(), Some(expected));
        }
        assert_eq!(meaning("M999"), None);
    }
}

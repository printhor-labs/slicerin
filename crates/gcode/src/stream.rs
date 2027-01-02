//! Talking to a machine: programs, line by line, and what the user wants in between. Bytes go in and
//! out; who carries them is decided elsewhere, so nothing here waits.

mod grbl;
mod printhor;
mod report;
mod window;

use std::collections::VecDeque;

use crate::filament_area;
use crate::firmware::FirmwareReport;
use crate::rehearse::{self, RehearsalError};
use report::{Numbers, Report};
use window::Window;

/// How many times in a row the same line is sent before giving up.
const MOST_ATTEMPTS: u32 = 10;
/// The longest line of a printer that is kept, in bytes.
const LONGEST_LINE: usize = 512;
/// How many lines of the printer are remembered.
const REMEMBERED: usize = 4;
/// Ends the waits, drops the planned movements, and turns off the heaters and the fan. `M108` and
/// `M410` work at once if the firmware can do that. They have no line numbers and do not wait for
/// each other, so that a lost answer cannot leave a heater on.
const STOP: [&str; 5] = ["M108", "M410", "M104 S0", "M140 S0", "M107"];
/// How far the nozzle goes up during a pause, in mm. It never goes above the highest place of the
/// program, which the machine can reach.
const LIFT: f64 = 5.0;

/// What a machine understands besides G-code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Protocol {
    /// Numbered lines with a checksum, one after the other. Many printers have it.
    #[default]
    Marlin,
    /// The same lines, and what the firmware offers beyond them: several lines on their way, a pause
    /// in the middle of a movement and the line that is under way. It works without all of that too.
    Printhor,
    /// GRBL 1.1 and those that follow it. Its lines have neither numbers nor checksums.
    Grbl,
}

/// What a [`Stream`] does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamState {
    /// It waits for the first answer of the printer.
    Greeting,
    /// The printer is there and has nothing to do.
    Idle,
    /// The machine looks for the ends of its axes.
    Homing,
    /// Commands are on their way.
    Sending,
    /// With steps: all movements have ended, and it waits for [`Stream::advance`].
    Waiting,
    /// The user wants a pause, and the machine still finishes what it has already accepted.
    Pausing,
    /// The machine stands still until [`Stream::resume`]. The heaters stay on.
    Paused,
    /// The printer was told to stop and to turn off its heaters. With the reason, unless the user
    /// wanted it.
    Stopping(Option<String>),
    /// The printer has halted, for this reason, and refuses commands until
    /// [`Stream::clear_alarm`].
    Alarm(String),
    /// The printer was told to leave the alarm.
    Clearing,
    /// The connection has ended. With the reason, unless the user wanted it.
    Closed(Option<String>),
}

/// How the last program or homing ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// The printer has done everything.
    Done,
    /// The machine has found the ends of its axes.
    Homed,
    /// The printer has left the alarm. It does not know where the nozzle is.
    Cleared,
    /// The user cancelled it.
    Cancelled,
    /// Something went wrong.
    Failed(String),
}

/// What the printer knows, as far as a pause needs it.
#[derive(Debug, Clone, Default)]
struct Known {
    /// The height, unless it is not known since the last homing.
    z: Option<f64>,
    /// The speed, as it was written.
    speed: Option<String>,
    /// Whether the last movement of the filament was forwards, so that it can drip.
    is_flowing: bool,
    /// Whether coordinates count from the last place (`G91`), as some commands of the user do.
    is_relative: bool,
    /// Whether the filament counts from its origin (`M82`).
    is_filament_absolute: bool,
}

/// What a pause changed.
#[derive(Debug, Clone)]
struct Parked {
    before: Known,
    is_raised: bool,
}

/// A connection with a printer.
///
/// Each line has a number and a checksum, and the next one waits until the printer has accepted
/// it. So nothing is lost or repeated, and little is on its way when something fails. The printer
/// plans ahead with the movements that it has already accepted.
///
/// With steps, `M400` follows each command. Its answer comes when the machine has stopped moving,
/// and only then the user is asked for the next one.
///
/// # References
///
/// - [RepRap: checking](https://reprap.org/wiki/G-code#.2A:_Checksum)
/// - [Marlin: M110](https://marlinfw.org/docs/gcode/M110.html)
/// - [Marlin: M400](https://marlinfw.org/docs/gcode/M400.html)
/// - [Stop-and-wait ARQ](https://en.wikipedia.org/wiki/Stop-and-wait_ARQ)
#[derive(Debug, Clone)]
pub struct Stream {
    /// The program: each command with its line in the G-code, counted from one.
    commands: Vec<(u32, String)>,
    /// How many of them were sent.
    sent: usize,
    /// Commands that go before the rest of the program.
    extra: VecDeque<String>,
    /// The highest place of the program, in mm.
    highest: f64,
    state: StreamState,
    outcome: Option<Outcome>,
    is_dry: bool,
    is_stepping: bool,
    /// Whether the user wants the next command.
    is_allowed: bool,
    /// Whether the user wants a pause.
    is_held: bool,
    parked: Option<Parked>,
    known: Known,
    /// The section of the filament in mm², while the machine gets volumes of it (`M200`) and not lengths.
    volumetric: Option<f64>,
    /// Whether the printer has finished all commands, and not only accepted them.
    is_settled: bool,
    /// The number of the last line.
    number: u64,
    /// The last line, to send it again.
    line: String,
    attempts: u32,
    /// Whether the printer wants the last line again.
    is_repeated: bool,
    protocol: Protocol,
    /// The lines on their way, if there can be several.
    window: Window,
    /// How many lines the machine offers to have on their way.
    offered: usize,
    /// Whether the machine takes `?`, `!` and `~` at any time.
    is_live: bool,
    /// The commands that the firmware says it was built without.
    lacks: Vec<&'static str>,
    /// The letters of the rotary axes that the firmware says it has.
    rotary: String,
    /// Whether the machine was asked for its name and abilities.
    is_known: bool,
    /// What the machine has told so far about its settings, while it does.
    reading: Option<FirmwareReport>,
    firmware: Option<FirmwareReport>,
    /// Whether the program uses a beam or a cutter, and no filament.
    is_cutting: bool,
    /// Whether the machine holds a movement (`!`), which ends with `~`.
    is_frozen: bool,
    /// Whether GRBL was told to start again.
    is_reset: bool,
    /// How often time has passed since the machine was told to stop.
    patience: u32,
    report: Report,
    numbers: Numbers,
    /// Why the program itself wants a pause.
    note: Option<String>,
    /// How many answers are missing.
    awaited: usize,
    /// The beginning of a line of the printer.
    partial: Vec<u8>,
    heard: VecDeque<String>,
    output: Vec<u8>,
}

impl Default for Stream {
    fn default() -> Self {
        Self {
            commands: Vec::new(),
            sent: 0,
            extra: VecDeque::new(),
            highest: 0.0,
            state: StreamState::Greeting,
            outcome: None,
            is_dry: false,
            is_stepping: false,
            is_allowed: false,
            is_held: false,
            parked: None,
            known: Known::default(),
            volumetric: None,
            is_settled: true,
            number: 0,
            line: String::new(),
            attempts: 0,
            is_repeated: false,
            protocol: Protocol::Marlin,
            window: Window::default(),
            offered: 1,
            is_live: false,
            lacks: Vec::new(),
            rotary: String::new(),
            is_known: false,
            reading: None,
            firmware: None,
            is_cutting: false,
            is_frozen: false,
            is_reset: false,
            patience: 0,
            report: Report::default(),
            numbers: Numbers::default(),
            note: None,
            awaited: 0,
            partial: Vec::new(),
            heard: VecDeque::new(),
            output: Vec::new(),
        }
    }
}

impl Stream {
    /// A connection with a machine that speaks like this. The default is [`Protocol::Marlin`].
    pub fn new(protocol: Protocol) -> Self {
        Self {
            protocol,
            is_live: protocol == Protocol::Grbl,
            ..Self::default()
        }
    }

    /// How the machine speaks.
    pub fn protocol(&self) -> Protocol {
        self.protocol
    }

    /// Whether the machine is there, stands still and has nothing to do.
    pub fn is_free(&self) -> bool {
        self.state == StreamState::Idle && self.awaited == 0 && !self.report.is_busy()
    }

    /// Whether the machine may move, also when no program is under way.
    pub fn is_moving(&self) -> bool {
        self.is_working() || self.report.is_busy()
    }

    /// Where the tool is, in the coordinates of the work, if the machine tells it.
    pub fn position(&self) -> Option<[f64; 3]> {
        self.report.position()
    }

    /// The line of the G-code that the machine follows now, counted from one, if it tells it.
    pub fn reached(&mut self) -> Option<u32> {
        self.numbers.find(self.report.line?)
    }

    /// Why the program has paused by itself, such as the tool that it needs next.
    pub fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    /// Starts the G-code of [`write()`](crate::write()) if the printer has nothing to do, and
    /// returns whether it did. If the firmware says that it lacks a command of the program, nothing is
    /// sent, and [`outcome`](Self::outcome) has the reason. A dry run leaves out what [`rehearse()`](crate::rehearse()) does.
    pub fn print(
        &mut self,
        gcode: &str,
        is_dry: bool,
        is_stepping: bool,
    ) -> Result<bool, RehearsalError> {
        if !self.is_free() {
            return Ok(false);
        }
        self.commands = if is_dry {
            rehearse::commands(gcode)?
        } else {
            // What the user has to do in a pause is only in its comment.
            let code = |line: &str| match line.trim() {
                pause if is_break(pause) => pause.to_owned(),
                line => line.split(';').next().unwrap_or_default().trim().to_owned(),
            };
            let commands = (1..).zip(gcode.lines().map(code));
            commands.filter(|(_, code)| !code.is_empty()).collect()
        };
        if let Some(reason) = self.missing_ability() {
            // Better now than with a hot nozzle.
            self.outcome = Some(Outcome::Failed(reason.to_owned()));
            return Ok(false);
        }
        let heights = self.commands.iter().filter_map(|(_, code)| height(code));
        self.highest = heights.fold(0.0, f64::max);
        let is_cutting =
            |(_, code): &(u32, String)| code.starts_with("M3") || code.starts_with("M4 ");
        self.is_cutting = self.protocol == Protocol::Grbl || self.commands.iter().any(is_cutting);
        self.sent = 0;
        self.outcome = None;
        self.note = None;
        self.is_frozen = false;
        self.numbers.clear();
        (self.is_dry, self.is_stepping) = (is_dry, is_stepping);
        (self.is_allowed, self.is_held, self.is_settled) = (false, false, true);
        self.parked = None;
        self.known = Known::default();
        self.proceed();
        Ok(true)
    }

    /// Finds the ends of the axes (`G28` or `$H`), if the printer has nothing to do. The machine moves in all
    /// directions, so nothing may be on the bed.
    pub fn home(&mut self) {
        if self.is_free() {
            self.outcome = None;
            self.state = StreamState::Homing;
            self.write_line(match self.protocol {
                Protocol::Grbl => "$H",
                _ => "G28",
            });
        }
    }

    /// Asks for the settings (`M503`) and abilities (`M115`) of the machine, if it has nothing to do. Nothing moves and
    /// nothing changes. GRBL has other settings, so it is not asked.
    pub fn ask_settings(&mut self) {
        if self.is_free() && self.extra.is_empty() && self.protocol != Protocol::Grbl {
            self.firmware = None;
            self.reading = Some(FirmwareReport::default());
            self.extra.push_back("M503".to_owned());
            self.write_line("M115");
        }
    }

    /// Whether the answer to [`ask_settings`](Self::ask_settings) is under way.
    pub fn is_asking(&self) -> bool {
        self.reading.is_some()
    }

    /// The settings and abilities that the machine has told.
    pub fn firmware(&self) -> Option<&FirmwareReport> {
        self.firmware.as_ref()
    }

    /// What it does now.
    pub fn state(&self) -> &StreamState {
        &self.state
    }

    /// How the last program or homing ended, until the next one starts.
    pub fn outcome(&self) -> Option<&Outcome> {
        self.outcome.as_ref()
    }

    /// Whether the connection has ended. Nothing more is sent then.
    pub fn is_closed(&self) -> bool {
        matches!(self.state, StreamState::Closed(_))
    }

    /// Whether the printer does something that must not be interrupted.
    pub fn is_working(&self) -> bool {
        use StreamState::{Alarm, Clearing, Closed, Greeting, Idle};
        !matches!(
            self.state,
            Greeting | Idle | Alarm(_) | Clearing | Closed(_)
        )
    }

    /// Whether a program is being printed. It may be paused.
    pub fn is_printing(&self) -> bool {
        use StreamState::{Paused, Pausing, Sending, Waiting};
        matches!(self.state, Sending | Waiting | Pausing | Paused)
    }

    /// Whether filament and heat are left out.
    pub fn is_dry(&self) -> bool {
        self.is_dry
    }

    /// Whether each command waits for the user.
    pub fn is_stepping(&self) -> bool {
        self.is_stepping
    }

    /// Whether the machine has finished everything that was sent, so that it stands still.
    pub fn is_settled(&self) -> bool {
        self.is_settled && self.awaited == 0
    }

    /// How many commands were sent, and how many there are.
    pub fn progress(&self) -> [usize; 2] {
        [self.sent, self.commands.len()]
    }

    /// The line of the G-code that the printer got `before` commands before the last one, counted
    /// from one.
    pub fn line(&self, before: usize) -> u32 {
        let index = self
            .sent
            .checked_sub(before + 1 + self.window.len().saturating_sub(1));
        let command = index.and_then(|index| self.commands.get(index));
        command.map_or(0, |(line, _)| *line)
    }

    /// The command that was sent last.
    pub fn last(&self) -> Option<&str> {
        let index = self.sent.checked_sub(1)?;
        self.commands.get(index).map(|(_, code)| code.as_str())
    }

    /// The command that comes next.
    pub fn next(&self) -> Option<&str> {
        self.commands.get(self.sent).map(|(_, code)| code.as_str())
    }

    /// The last lines of the printer, such as its temperatures.
    pub fn heard(&self) -> impl Iterator<Item = &str> {
        self.heard.iter().map(String::as_str)
    }

    /// What has to go to the printer now.
    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.output)
    }

    /// Starts the conversation. Many boards start again when the port opens, so it should be open
    /// for some seconds.
    pub fn greet(&mut self) {
        if self.state != StreamState::Greeting {
            return;
        }
        if self.protocol == Protocol::Grbl {
            return self.write_line("$I");
        }
        self.introduce();
    }

    /// The first numbered line. What the machine offers is not known any more.
    fn introduce(&mut self) {
        self.number = 0;
        self.window = Window::default();
        self.offered = 1;
        self.is_live = false;
        self.lacks.clear();
        self.rotary.clear();
        self.is_known = false;
        self.report = Report::default();
        self.write_line("M110 N0");
    }

    /// Time passes: to be called about four times a second. A machine that can do so then tells where
    /// it is, and answers that were lost are noticed.
    pub fn tick(&mut self) {
        if self.is_closed() || self.state == StreamState::Greeting {
            return;
        }
        if self.is_live {
            self.output.push(b'?');
        }
        if self.protocol == Protocol::Grbl {
            self.wait_for_stop();
        }
        if self.state == StreamState::Sending
            && self.next_is_free()
            && let Some(line) = self.window.wait()
        {
            self.output.extend_from_slice(line.as_bytes());
        }
    }

    /// Lets the next command go, if it waits for that.
    pub fn advance(&mut self) {
        if self.state == StreamState::Waiting {
            self.is_allowed = true;
            self.proceed();
        }
    }

    /// Waits for the user before each command, or not any more.
    pub fn set_stepping(&mut self, is_stepping: bool) {
        self.is_stepping = is_stepping;
        if !is_stepping && self.state == StreamState::Waiting {
            self.proceed();
        }
    }

    /// Stops after what the printer has already accepted. The nozzle pulls the filament back and goes
    /// up a little, so that it does not melt the part. The heaters stay on.
    ///
    /// A beam or a cutter stops at once in the middle of its movement, if the machine can do that. A
    /// cutter keeps turning.
    pub fn pause(&mut self) {
        if matches!(self.state, StreamState::Sending | StreamState::Waiting) {
            if self.is_live && self.is_cutting {
                self.is_frozen = true;
                self.state = StreamState::Pausing;
                return self.output.extend_from_slice(b"!?");
            }
            self.is_held = true;
            self.state = StreamState::Pausing;
            if self.awaited == 0 {
                self.proceed();
            }
        }
    }

    /// Goes back to where [`pause`](Self::pause) stopped, and goes on.
    pub fn resume(&mut self) {
        if !matches!(self.state, StreamState::Pausing | StreamState::Paused) {
            return;
        }
        if self.note.is_some() && (self.awaited > 0 || self.report.is_busy()) {
            // It still moves by hand.
            return;
        }
        if self.note.take().is_some()
            && self.protocol != Protocol::Grbl
            && let Some(speed) = &self.known.speed
        {
            // A movement by hand has changed it, and the program does not repeat it.
            self.extra.push_back(format!("G1 F{speed}"));
        }
        if std::mem::take(&mut self.is_frozen) {
            self.output.push(b'~');
        }
        self.is_held = false;
        self.state = StreamState::Sending;
        if let Some(Parked { before, is_raised }) = self.parked.take() {
            if let Some(z) = before.z.filter(|_| is_raised) {
                self.extra.push_back(format!("G0 Z{z} F600"));
            }
            if before.is_flowing {
                self.extra.push_back(self.move_filament(1.0));
            }
            if let Some((z, speed)) = before.z.zip(before.speed.as_deref()) {
                // Only the speed changes. The program does not repeat it.
                self.extra.push_back(format!("G0 Z{z} F{speed}"));
            }
        }
        if self.awaited == 0 {
            self.proceed();
        }
    }

    /// Ends the print and turns off the heaters. The nozzle stays where it is.
    pub fn cancel(&mut self) {
        self.stop_for(None);
    }

    /// Ends the connection, unless the printer is at work: nobody could turn off its heaters then.
    /// If it does not answer after it was cancelled, that is possible too.
    pub fn disconnect(&mut self) {
        if !self.is_working() || matches!(self.state, StreamState::Stopping(_)) {
            self.close(None);
        }
    }

    /// Emergency stop. The printer is in alarm afterwards. GRBL starts again at once (`Ctrl-X`).
    ///
    /// See <https://marlinfw.org/docs/gcode/M112.html> and
    /// <https://github.com/gnea/grbl/wiki/Grbl-v1.1-Commands>.
    pub fn halt(&mut self) {
        if !self.is_closed() {
            self.output = match self.protocol {
                Protocol::Grbl => vec![grbl::RESET],
                _ => b"M112\n".to_vec(),
            };
            self.alarm("Emergency stop.");
        }
    }

    /// Lets the printer work again after an alarm (`M999`). Printhor leaves every alarm. Marlin only
    /// leaves those in which it still listens: after `M112` it has to be turned off and on.
    ///
    /// With `S1`, Marlin does not ask for old lines again. The numbers start anew in any case.
    ///
    /// See <https://marlinfw.org/docs/gcode/M999.html>.
    pub fn clear_alarm(&mut self) {
        if matches!(self.state, StreamState::Alarm(_)) {
            self.state = StreamState::Clearing;
            self.outcome = None;
            if self.protocol == Protocol::Grbl {
                // It only leaves some alarms after a new start.
                return self.reset();
            }
            self.output.extend_from_slice(b"M999 S1\n");
            self.awaited = 2;
            if self.volumetric.take().is_some() {
                // The alarm came before the end of the program.
                self.output.extend_from_slice(b"M200 S0\n");
                self.awaited += 1;
            }
            let awaited = self.awaited;
            self.introduce();
            self.awaited = awaited;
        }
    }

    /// The connection ended by itself.
    pub fn lose(&mut self, reason: &str) {
        if !self.is_closed() {
            self.output.clear();
            self.close(Some(reason));
        }
    }

    /// Takes what the printer says, in pieces of any size.
    pub fn receive(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            if !matches!(byte, b'\n' | b'\r') {
                if self.partial.len() < LONGEST_LINE {
                    self.partial.push(byte);
                }
                continue;
            }
            let line = std::mem::take(&mut self.partial);
            let line = String::from_utf8_lossy(&line);
            let line = line.trim();
            if !line.is_empty() && !self.is_closed() {
                self.hear(line);
            }
        }
    }

    fn hear(&mut self, line: &str) {
        if self.report.read(line) {
            return self.look();
        }
        if self.protocol == Protocol::Grbl {
            return self.hear_grbl(line);
        }
        if matches!(self.state, StreamState::Greeting | StreamState::Clearing)
            && self.learn_ability(line)
        {
            return;
        }
        if let Some(report) = &mut self.reading
            && report.read(line)
        {
            return;
        }
        let number = printhor::acknowledged(line).filter(|_| self.window.is_used());
        if let Some(number) = number {
            let answer = self.window.accept(number);
            return self.follow(answer);
        }
        let is_ok = line
            .strip_prefix("ok")
            .is_some_and(|rest| !rest.starts_with(|c: char| c.is_ascii_alphanumeric()));
        if line != "ok" {
            self.heard.push_back(line.to_owned());
            if self.heard.len() > REMEMBERED {
                self.heard.pop_front();
            }
        }
        let lower = line.to_ascii_lowercase();
        if self.protocol == Protocol::Printhor && printhor::is_answer(line) {
            if matches!(self.state, StreamState::Stopping(_)) || !self.is_working() {
                return self.accept();
            }
            self.awaited = self.awaited.saturating_sub(1);
            let text = report::explain(line).unwrap_or(line);
            self.stop_for(Some(format!("The printer refused a command: {text}")));
        } else if is_ok {
            // With several lines on their way, only the numbers count.
            if !self.window.is_used() || matches!(self.state, StreamState::Stopping(_)) {
                self.accept();
            }
        } else if is_alarm(&lower) {
            if !matches!(self.state, StreamState::Alarm(_)) {
                self.alarm(&format!("The printer has halted: {line}"));
            }
        } else if line == "start" {
            self.restart();
        } else if let Some(number) = asked_again(&lower) {
            self.repeat(number);
        } else if !self.is_working() {
            // What a printer says by itself does not concern a print.
        } else if lower.starts_with("echo:unknown command")
            || lower.starts_with("error") && !is_transmission(&lower)
        {
            self.stop_for(Some(format!("The printer refused a command: {line}")));
        }
    }

    /// The printer has just started, so it knows nothing any more, and its heaters are off.
    fn restart(&mut self) {
        if self.is_working() {
            let text = "The printer started again, so the print cannot go on.";
            self.outcome = Some(Outcome::Failed(text.to_owned()));
        }
        self.window.clear();
        self.is_frozen = false;
        self.volumetric = None;
        (self.reading, self.firmware) = (None, None);
        self.note = None;
        let was_silent = self.state == StreamState::Greeting && self.awaited == 0;
        self.extra.clear();
        self.output.clear();
        self.state = StreamState::Greeting;
        // Otherwise the first greeting is still to come.
        if !was_silent {
            self.greet();
        }
    }

    /// The printer wants this line again. Its `ok` comes afterwards.
    fn repeat(&mut self, number: u64) {
        if self.awaited == 0 || matches!(self.state, StreamState::Stopping(_)) {
            return;
        }
        if self.window.is_used() {
            let answer = self.window.repeat(number);
            return self.follow(answer);
        }
        let is_greeting = matches!(self.state, StreamState::Greeting | StreamState::Clearing);
        if is_greeting || number == self.number {
            self.is_repeated = true;
        } else if number != self.number + 1 {
            self.miss();
        }
    }

    fn miss(&mut self) {
        let text = "The printer asks for a line that was sent long ago, so commands are missing.";
        self.stop_for(Some(text.to_owned()));
    }

    fn give_up(&mut self) {
        let text =
            "The printer does not understand what it gets. Check the cable and the baud rate.";
        self.stop_for(Some(text.to_owned()));
    }

    fn accept(&mut self) {
        // Something that was not asked for.
        if self.awaited == 0 {
            return;
        }
        self.awaited -= 1;
        if self.awaited > 0 {
            return;
        }
        if let StreamState::Stopping(reason) = &self.state {
            let reason = reason.clone();
            self.outcome = Some(reason.map_or(Outcome::Cancelled, Outcome::Failed));
            self.is_settled = true;
            self.state = StreamState::Idle;
            return;
        }
        if std::mem::take(&mut self.is_repeated) {
            self.attempts += 1;
            if self.attempts >= MOST_ATTEMPTS {
                return self.give_up();
            }
            self.output.extend_from_slice(self.line.as_bytes());
            self.awaited = 1;
            return;
        }
        self.go_on();
    }

    /// Everything that was sent has its answer.
    fn go_on(&mut self) {
        if matches!(self.state, StreamState::Greeting | StreamState::Clearing)
            && self.asks_for_abilities()
        {
            return;
        }
        match self.state {
            StreamState::Greeting => self.state = StreamState::Idle,
            StreamState::Clearing => {
                self.outcome = Some(Outcome::Cleared);
                self.state = StreamState::Idle;
            }
            StreamState::Homing => {
                self.outcome = Some(Outcome::Homed);
                self.state = StreamState::Idle;
            }
            // Movements by hand, or questions.
            StreamState::Idle => {
                if self.extra.is_empty() {
                    self.firmware = self.reading.take().or(self.firmware.take());
                }
                self.send_extra();
            }
            StreamState::Paused if self.note.is_some() => self.send_extra(),
            // Everything waits for `resume`.
            StreamState::Pausing | StreamState::Paused if self.is_frozen => {}
            _ => self.proceed(),
        }
    }

    fn send_extra(&mut self) {
        if let Some(command) = self.extra.pop_front() {
            self.write_line(&command);
        }
    }

    /// Moves the machine by hand, by so many millimetres and with this speed in mm/s, if it stands
    /// still and has nothing else to do, or waits for a tool.
    pub fn jog(&mut self, by: [f64; 3], speed: f64) {
        if !self.can_adjust() {
            return;
        }
        let mut words = String::new();
        for (letter, by) in ["X", "Y", "Z"].into_iter().zip(by) {
            if by != 0.0 {
                words.push_str(&format!(" {letter}{by:.3}"));
            }
        }
        if words.is_empty() {
            return;
        }
        let speed = (speed * 60.0).round().max(1.0);
        if self.protocol == Protocol::Grbl {
            self.write_line(&format!("$J=G91 G21{words} F{speed}"));
        } else {
            let commands = [
                "G91".to_owned(),
                format!("G0{words} F{speed}"),
                "G90".to_owned(),
            ];
            self.extra.extend(commands);
            self.send_extra();
        }
    }

    /// Makes the place of the tool the origin of the work, for each axis that is true.
    pub fn set_origin(&mut self, axes: [bool; 3]) {
        let words: String = ["X", "Y", "Z"]
            .into_iter()
            .zip(axes)
            .filter(|(_, is_chosen)| *is_chosen)
            .map(|(letter, _)| format!(" {letter}0"))
            .collect();
        if words.is_empty() || !self.can_adjust() {
            return;
        }
        let command = match self.protocol {
            Protocol::Grbl => "G10 L20 P1",
            _ => "G92",
        };
        self.write_line(&format!("{command}{words}"));
    }

    /// Whether [`jog`](Self::jog) and [`set_origin`](Self::set_origin) are possible now.
    pub fn can_adjust(&self) -> bool {
        let is_waiting = self.state == StreamState::Paused && self.note.is_some();
        (self.state == StreamState::Idle || is_waiting)
            && self.awaited == 0
            && self.extra.is_empty()
            && !self.report.is_busy()
    }

    /// What the status of the machine changes.
    fn look(&mut self) {
        if self.report.name() == "Alarm" && self.protocol == Protocol::Grbl {
            return self.look_at_alarm();
        }
        let is_on_hold = matches!(self.report.name(), "Hold" | "Door");
        match self.state {
            StreamState::Stopping(_) => self.look_at_stop(),
            StreamState::Sending | StreamState::Pausing if self.report.is_held_still() => {
                self.is_frozen = true;
                self.state = StreamState::Paused;
            }
            // Somebody pressed the button of the machine.
            StreamState::Sending if is_on_hold => {
                self.is_frozen = true;
                self.state = StreamState::Pausing;
            }
            StreamState::Paused if self.is_frozen && !is_on_hold => {
                self.is_frozen = false;
                self.state = StreamState::Sending;
                if self.awaited == 0 {
                    self.proceed();
                }
            }
            _ => {}
        }
    }

    /// Sends what comes next, if nothing has to wait. All lines before were accepted.
    fn proceed(&mut self) {
        self.send_next();
        self.fill();
    }

    /// Movements do not wait for each other, if the machine can take several lines.
    fn fill(&mut self) {
        while self.state == StreamState::Sending
            && self.next_is_free()
            && !self.window.is_full()
            && self.next().is_some_and(is_movement)
        {
            self.send_next();
        }
    }

    /// Whether only movements of the program are on their way, and others may follow them.
    fn next_is_free(&self) -> bool {
        self.window.is_used()
            && !self.is_held
            && !self.is_stepping
            && self.extra.is_empty()
            && !self.is_settled
            && self.last().is_some_and(is_movement)
    }

    fn send_next(&mut self) {
        if let Some(command) = self.extra.pop_front() {
            self.is_settled = false;
            return self.write_line(&command);
        }
        let is_last = self.sent == self.commands.len();
        let is_break = self.next().is_some_and(is_break);
        if !self.is_settled && (self.is_stepping || self.is_held || is_last || is_break) {
            self.is_settled = true;
            if !self.is_held {
                self.state = StreamState::Sending;
            }
            // The answer comes when all movements have ended.
            return self.write_line(match self.protocol {
                Protocol::Grbl => "G4 P0.01",
                _ => "M400",
            });
        }
        if self.is_held {
            if self.parked.is_none() {
                self.park();
                return self.send_next();
            }
            self.state = StreamState::Paused;
        } else if is_last {
            self.outcome = Some(Outcome::Done);
            self.state = StreamState::Idle;
        } else if is_break {
            // The machine itself would not move by hand in such a pause, so it does not get it.
            let command = self.commands[self.sent].1.clone();
            let note = command.split_once(';').map_or("", |(_, note)| note.trim());
            self.sent += 1;
            self.note = Some(note.to_owned());
            self.state = StreamState::Paused;
        } else if self.is_stepping && !std::mem::take(&mut self.is_allowed) {
            self.state = StreamState::Waiting;
        } else {
            self.is_allowed = false;
            self.is_settled = false;
            self.state = StreamState::Sending;
            let command = self.commands[self.sent].1.clone();
            self.sent += 1;
            self.known.learn(&command);
            if let Some(volumetric) = volumetric(&command) {
                self.volumetric = volumetric;
            }
            if self.is_live {
                self.numbers
                    .add(self.number + 1, self.commands[self.sent - 1].0);
            }
            self.write_line(&command);
        }
    }

    /// The command that moves only the filament, by so many millimetres.
    fn move_filament(&self, length: f64) -> String {
        let amount = length * self.volumetric.unwrap_or(1.0);
        let amount = (amount * 1e5).round() / 1e5;
        format!("G1 E{amount} F1800")
    }

    /// Whether the machine gets the filament as a volume in mm³ now, and not as a length in mm.
    pub fn is_volumetric(&self) -> bool {
        self.volumetric.is_some()
    }

    /// Takes the nozzle away from the part.
    fn park(&mut self) {
        if self.is_cutting {
            self.parked = Some(Parked {
                before: Known::default(),
                is_raised: false,
            });
            return;
        }
        let before = self.known.clone();
        if before.is_flowing {
            self.extra.push_back(self.move_filament(-1.0));
        }
        let raised = before.z.map(|z| (z + LIFT).min(self.highest).max(z));
        let raised = raised.filter(|raised| Some(*raised) != before.z);
        if let Some(raised) = raised {
            self.extra.push_back(format!("G0 Z{raised:.3} F600"));
        }
        self.parked = Some(Parked {
            before,
            is_raised: raised.is_some(),
        });
    }

    fn write_line(&mut self, command: &str) {
        if self.protocol == Protocol::Grbl {
            self.output.extend_from_slice(command.as_bytes());
            self.output.push(b'\n');
            self.awaited = 1;
            return;
        }
        // The greeting has the number zero, and gives the printer the number to count from.
        if !command.starts_with("M110") {
            self.number += 1;
        }
        let line = format!("N{} {command}", self.number);
        self.line = format!("{line}*{}\n", checksum(&line));
        self.output.extend_from_slice(self.line.as_bytes());
        self.attempts = 0;
        self.is_repeated = false;
        self.awaited = 1;
        if self.window.is_used() {
            let line = std::mem::take(&mut self.line);
            self.window.push(self.number, line);
            self.awaited = self.window.len();
        }
    }

    /// Turns everything off, if the printer is at work.
    fn stop_for(&mut self, reason: Option<String>) {
        if !self.is_working() || matches!(self.state, StreamState::Stopping(_)) {
            return;
        }
        self.extra.clear();
        self.note = None;
        if self.protocol == Protocol::Grbl {
            return self.stop_grbl(reason);
        }
        let is_cutting = self.is_cutting && self.protocol == Protocol::Printhor;
        let commands = if is_cutting {
            &printhor::STOP[..]
        } else {
            &STOP[..]
        };
        for command in commands {
            self.output.extend_from_slice(command.as_bytes());
            self.output.push(b'\n');
        }
        let mut count = commands.len();
        if self.volumetric.take().is_some() {
            // The machine keeps it, and the next program may have lengths.
            self.output.extend_from_slice(b"M200 S0\n");
            count += 1;
        }
        // `M410` ends a hold too.
        self.is_frozen = false;
        if self.window.is_used() {
            // Answers with a number do not count any more.
            self.window.clear();
            self.awaited = 0;
        }
        self.awaited += count;
        self.state = StreamState::Stopping(reason);
    }

    /// The printer has halted, so it has turned off its heaters itself.
    fn alarm(&mut self, reason: &str) {
        // The first error tells more than the message that it has halted.
        let reason = match &self.state {
            StreamState::Stopping(Some(first)) => first.clone(),
            _ => reason.to_owned(),
        };
        if self.is_working() {
            self.outcome = Some(Outcome::Failed(reason.clone()));
        }
        self.extra.clear();
        self.window.clear();
        self.awaited = 0;
        self.reading = None;
        self.is_repeated = false;
        self.is_frozen = false;
        self.note = None;
        self.state = StreamState::Alarm(reason);
    }

    fn close(&mut self, reason: Option<&str>) {
        self.reading = None;
        self.state = StreamState::Closed(reason.map(str::to_owned));
    }
}

impl Known {
    fn learn(&mut self, code: &str) {
        let mut words = code.split_whitespace();
        match words.next() {
            Some("G28" | "G92") => self.z = None,
            Some("G90") => self.is_relative = false,
            // Nobody can go back to a height that is not known.
            Some("G91") => (self.is_relative, self.z) = (true, None),
            Some("M82") => (self.is_filament_absolute, self.is_flowing) = (true, false),
            Some("M83") => self.is_filament_absolute = false,
            Some("G10") => self.is_flowing = false,
            Some("G11") => self.is_flowing = true,
            Some("G0" | "G1" | "G2" | "G3" | "G5") => {
                if !self.is_relative {
                    self.z = height(code).or(self.z);
                }
                for word in words {
                    if let Some(speed) = word.strip_prefix('F') {
                        self.speed = Some(speed.to_owned());
                    } else if let Some(length) = word.strip_prefix('E') {
                        self.is_flowing = !self.is_filament_absolute && !length.starts_with('-');
                    }
                }
            }
            _ => {}
        }
    }
}

/// What `M200` changes: the section of the filament if its amounts are volumes from now on. `None` for other commands.
///
/// See <https://marlinfw.org/docs/gcode/M200.html>.
fn volumetric(code: &str) -> Option<Option<f64>> {
    let mut words = code.split_whitespace();
    words.next().filter(|command| *command == "M200")?;
    let (mut is_on, mut diameter) = (None, None);
    for word in words {
        if let Some(value) = word.strip_prefix('S') {
            is_on = Some(value != "0");
        } else if let Some(value) = word.strip_prefix('D') {
            diameter = value.parse().ok().filter(|diameter| *diameter > 0.0);
        }
    }
    let is_on = is_on.unwrap_or(diameter.is_some());
    Some(is_on.then(|| filament_area(diameter.unwrap_or(1.75))))
}

/// Whether the program waits for the user here.
fn is_break(code: &str) -> bool {
    code.split([' ', ';']).next() == Some("M0")
}

/// Whether a command only adds a movement, so that others can follow it at once. All others may wait
/// for something, and a machine may do what comes after them first.
fn is_movement(code: &str) -> bool {
    let command = code.split_whitespace().next().unwrap_or_default();
    matches!(command, "G0" | "G1" | "G2" | "G3" | "G5")
}

/// Whether a line, in lower case, says that the printer has halted. Marlin and Printhor name `M999`
/// if that helps.
fn is_alarm(line: &str) -> bool {
    let signs = ["halted", "kill()", "m999", "system stopped"];
    line.starts_with("!!") || signs.iter().any(|sign| line.contains(sign))
}

/// The height to which a movement goes, in mm.
fn height(code: &str) -> Option<f64> {
    let mut words = code.split_whitespace();
    words.next().filter(|command| command.starts_with('G'))?;
    words.find_map(|word| word.strip_prefix('Z')?.parse().ok())
}

/// All bytes of a line combined with exclusive or.
fn checksum(line: &str) -> u8 {
    line.bytes().fold(0, |sum, byte| sum ^ byte)
}

/// The number in `Resend: 12` or `rs 12`.
fn asked_again(lower: &str) -> Option<u64> {
    let rest = lower.strip_prefix("resend:");
    let rest = rest.or_else(|| lower.strip_prefix("rs "))?;
    rest.trim().trim_start_matches('n').parse().ok()
}

/// Whether an error is about a damaged line. The printer then asks for it again.
///
/// Printhor says `ParserError` if a line makes no sense, before it gets to the checksum. The programs here only have
/// lines that do, so it was damaged.
fn is_transmission(lower: &str) -> bool {
    ["checksum", "line number", "parsererror"]
        .iter()
        .any(|sign| lower.contains(sign))
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const PROGRAM: &str = "; By hand.\nG28 ; home\n\nM109 R200\nG1 X5 Z2 E1 F900\nG0 Z4\n";
    const COMMANDS: [&str; 4] = ["G28", "M109 R200", "G1 X5 Z2 E1 F900", "G0 Z4"];

    fn sent(stream: &mut Stream) -> String {
        String::from_utf8(stream.take_output()).unwrap()
    }

    /// The commands without numbers and checksums, which must be right.
    fn commands(stream: &mut Stream) -> Vec<String> {
        let text = sent(stream);
        let lines = text.lines().map(|line| {
            let Some((code, sum)) = line.split_once('*') else {
                return line.to_owned();
            };
            assert_eq!(checksum(code), sum.parse::<u8>().unwrap());
            code.split_once(' ').unwrap().1.to_owned()
        });
        lines.collect()
    }

    /// The printer says `ok` until nothing comes any more. Returns the commands.
    fn obeyed(stream: &mut Stream) -> Vec<String> {
        let mut all = Vec::new();
        loop {
            let new = commands(stream);
            if new.is_empty() {
                return all;
            }
            stream.receive(&b"ok\n".repeat(new.len()));
            all.extend(new);
        }
    }

    fn connected() -> Stream {
        let mut stream = Stream::default();
        stream.receive(b"start\necho:Marlin 2.1\n");
        assert_eq!(sent(&mut stream), "");
        stream.greet();
        // The usual example of this protocol.
        assert_eq!(sent(&mut stream), "N0 M110 N0*125\n");
        stream.receive(b"ok\n");
        assert_eq!(*stream.state(), StreamState::Idle);
        stream
    }

    fn started(is_dry: bool, is_stepping: bool) -> Stream {
        let mut stream = connected();
        assert!(stream.print(PROGRAM, is_dry, is_stepping).unwrap());
        stream
    }

    #[test]
    fn each_line_waits_for_the_one_before() {
        let mut stream = started(false, false);
        assert_eq!(sent(&mut stream), "N1 G28*18\n");
        stream.receive(b"echo:busy: processing\n T:20 /0\nokay\no");
        assert_eq!(sent(&mut stream), "");
        stream.receive(b"k\r\n");
        assert_eq!(commands(&mut stream), ["M109 R200"]);
        stream.receive(b"ok T:200\n");
        assert_eq!(commands(&mut stream), [COMMANDS[2]]);
        // Another one cannot start now.
        assert!(!stream.print(PROGRAM, true, false).unwrap() && !stream.is_dry());
        stream.receive(b"ok\n");
        assert_eq!(commands(&mut stream), [COMMANDS[3]]);
        assert_eq!((stream.line(0), stream.line(1), stream.line(9)), (6, 5, 0));
        stream.receive(b"ok\n");
        assert!(stream.is_printing() && !stream.is_settled());
        assert_eq!(commands(&mut stream), ["M400"]);
        stream.receive(b"ok\nok\n");
        assert_eq!(*stream.state(), StreamState::Idle);
        assert_eq!(stream.outcome(), Some(&Outcome::Done));
        assert_eq!(sent(&mut stream), "");
        // The same printer prints again.
        assert!(stream.print(PROGRAM, false, false).unwrap());
        assert_eq!(obeyed(&mut stream).len(), 5);
    }

    #[test]
    fn each_step_waits_for_the_machine_and_for_the_user() {
        let mut stream = started(false, true);
        for (index, command) in COMMANDS.iter().enumerate() {
            assert_eq!(*stream.state(), StreamState::Waiting);
            let next = stream.next().map(str::to_owned);
            assert_eq!(
                (sent(&mut stream).as_str(), next.as_deref()),
                ("", Some(*command))
            );
            stream.advance();
            // Pressing twice does not allow two commands.
            stream.advance();
            assert_eq!(commands(&mut stream), [*command]);
            stream.receive(b"ok\n");
            assert_eq!(commands(&mut stream), ["M400"]);
            assert_eq!(*stream.state(), StreamState::Sending);
            assert_eq!(stream.progress(), [index + 1, 4]);
            stream.receive(b"ok\n");
        }
        assert_eq!(stream.outcome(), Some(&Outcome::Done));
    }

    #[test]
    fn steps_can_be_turned_on_and_off() {
        let mut stream = started(false, true);
        stream.set_stepping(false);
        assert_eq!(commands(&mut stream), ["G28"]);
        stream.set_stepping(true);
        stream.receive(b"ok\n");
        assert_eq!(commands(&mut stream), ["M400"]);
        stream.receive(b"ok\n");
        assert_eq!(*stream.state(), StreamState::Waiting);
        assert_eq!(sent(&mut stream), "");
    }

    #[test]
    fn a_dry_run_never_heats_or_extrudes() {
        let mut stream = started(true, false);
        let expected = [
            "M104 S0",
            "M140 S0",
            "G28",
            "G1 X5 Z2 F900",
            "G0 Z4",
            "M400",
        ];
        assert_eq!(obeyed(&mut stream), expected);
    }

    #[test]
    fn a_pause_takes_the_nozzle_away_and_back() {
        let mut stream = started(false, false);
        for command in &COMMANDS[..3] {
            assert_eq!(commands(&mut stream), [*command]);
            if *command != COMMANDS[2] {
                stream.receive(b"ok\n");
            }
        }
        stream.pause();
        assert_eq!(*stream.state(), StreamState::Pausing);
        assert_eq!(sent(&mut stream), "");
        stream.receive(b"ok\n");
        // Never above the highest place of the program.
        let away = ["M400", "G1 E-1 F1800", "G0 Z4.000 F600", "M400"];
        assert_eq!(obeyed(&mut stream), away);
        assert_eq!(*stream.state(), StreamState::Paused);
        stream.pause();
        stream.advance();
        stream.home();
        stream.disconnect();
        assert_eq!(
            (sent(&mut stream).as_str(), stream.state()),
            ("", &StreamState::Paused)
        );
        stream.resume();
        let back = ["G0 Z2 F600", "G1 E1 F1800", "G0 Z2 F900", "G0 Z4", "M400"];
        assert_eq!(obeyed(&mut stream), back);
        assert_eq!(stream.outcome(), Some(&Outcome::Done));
    }

    #[test]
    fn a_pause_can_come_and_go_at_any_time() {
        // Before any movement, the height is not known and nothing drips.
        let mut stream = started(false, false);
        stream.pause();
        assert_eq!(obeyed(&mut stream), ["G28", "M400"]);
        assert_eq!(*stream.state(), StreamState::Paused);
        stream.resume();
        assert_eq!(commands(&mut stream), [COMMANDS[1]]);
        // The user changes their mind before it starts.
        stream.pause();
        stream.resume();
        assert_eq!(*stream.state(), StreamState::Sending);
        stream.receive(b"ok\n");
        assert_eq!(commands(&mut stream), [COMMANDS[2]]);
        // And while the nozzle goes away: it still goes back.
        stream.pause();
        stream.receive(b"ok\nok\n");
        assert_eq!(commands(&mut stream), ["M400", "G1 E-1 F1800"]);
        stream.resume();
        let rest = [
            "G0 Z4.000 F600",
            "G0 Z2 F600",
            "G1 E1 F1800",
            "G0 Z2 F900",
            "G0 Z4",
            "M400",
        ];
        stream.receive(b"ok\n");
        assert_eq!(obeyed(&mut stream), rest);
        // With steps, it waits for the user again.
        let mut stream = started(true, true);
        stream.pause();
        assert_eq!(*stream.state(), StreamState::Paused);
        stream.resume();
        assert_eq!(*stream.state(), StreamState::Waiting);
    }

    #[test]
    fn homing_and_disconnecting_need_a_free_printer() {
        let mut stream = connected();
        stream.home();
        assert_eq!(commands(&mut stream), ["G28"]);
        stream.home();
        stream.disconnect();
        assert_eq!(
            (sent(&mut stream).as_str(), stream.state()),
            ("", &StreamState::Homing)
        );
        stream.receive(b"ok\n");
        assert_eq!(
            (stream.state(), stream.outcome()),
            (&StreamState::Idle, Some(&Outcome::Homed))
        );
        stream.disconnect();
        assert_eq!(*stream.state(), StreamState::Closed(None));
        assert!(!stream.print(PROGRAM, false, false).unwrap());
        // It cannot leave a print with hot heaters behind.
        let mut stream = started(false, false);
        stream.disconnect();
        assert!(stream.is_printing());
        // But if the printer does not answer any more, the user can leave.
        stream.cancel();
        stream.disconnect();
        assert_eq!(*stream.state(), StreamState::Closed(None));
        assert!(sent(&mut stream).ends_with("M104 S0\nM140 S0\nM107\n"));
    }

    #[test]
    fn a_damaged_line_is_sent_again() {
        let mut stream = started(false, false);
        let line = sent(&mut stream);
        let damaged = b"Error:checksum mismatch, Last Line: 0\nResend: 1\nok\n";
        for _ in 1..MOST_ATTEMPTS {
            stream.receive(damaged);
            assert_eq!(sent(&mut stream), line);
        }
        let mut other = stream.clone();
        other.receive(b"ok\n");
        assert_eq!(commands(&mut other), ["M109 R200"]);
        // It does not try forever.
        stream.receive(damaged);
        assert_eq!(commands(&mut stream), STOP);
        // A line that is not known any more.
        other.receive(b"Resend: 1\nok\n");
        assert_eq!(commands(&mut other), STOP);
    }

    /// What Printhor says if a part of the line was lost.
    #[test]
    fn a_line_that_printhor_cannot_read_is_sent_again() {
        let mut stream = started(false, false);
        let line = sent(&mut stream);
        stream.receive(b"Error:ParserError\nResend: 1\nok\n");
        assert_eq!(sent(&mut stream), line);
        stream.receive(b"ok\n");
        assert_eq!(commands(&mut stream), ["M109 R200"]);
    }

    #[test]
    fn the_settings_of_the_machine_are_asked() {
        let mut stream = connected();
        stream.ask_settings();
        assert!(stream.is_asking() && !stream.is_free());
        assert_eq!(commands(&mut stream), ["M115"]);
        // One question at a time.
        stream.ask_settings();
        stream.receive(b"FIRMWARE_NAME:Marlin\nCap:ARCS:1\nok\n");
        assert_eq!(commands(&mut stream), ["M503"]);
        // A damaged line is sent again.
        stream.receive(b"Error:checksum mismatch\nResend: 2\nok\n");
        assert_eq!(commands(&mut stream), ["M503"]);
        assert_eq!(stream.firmware(), None);
        stream.receive(b"echo:; Maximum feedrates (units/s):\necho:  M203 X200.0 Y200.0\nok\n");
        assert!(stream.is_free() && !stream.is_asking());
        let report = stream.firmware().unwrap();
        assert_eq!(report.value("M203", 'X'), Some(200.0));
        assert_eq!(report.has("ARCS"), Some(true));
        // A print goes on as always.
        assert!(stream.print(PROGRAM, false, false).unwrap());
        assert_eq!(obeyed(&mut stream).len(), 5);
        // A firmware without that command.
        stream.ask_settings();
        commands(&mut stream);
        stream.receive(b"ok\n");
        commands(&mut stream);
        stream.receive(b"echo:Unknown command: \"M503\"\nok\n");
        assert!(stream.is_free() && stream.firmware().unwrap().is_empty());
        // It may end in between.
        stream.ask_settings();
        stream.receive(b"Error:Printer halted. kill() called!\n");
        assert!(!stream.is_asking());
        let mut stream = Stream::new(Protocol::Grbl);
        stream.ask_settings();
        assert!(!stream.is_asking());
    }

    const VOLUMETRIC: &str = "G28\nM200 S1 D2\nG1 X5 Z2 E1 F900\nG0 X4\nG0 Z4\nM200 S0\nG0 X0\n";

    /// Obeys this number of commands.
    fn obey(stream: &mut Stream, count: usize) {
        for _ in 0..count {
            assert_eq!(commands(stream).len(), 1);
            stream.receive(b"ok\n");
        }
    }

    #[test]
    fn a_pause_moves_volumes_while_the_program_does() {
        let mut stream = connected();
        assert!(stream.print(VOLUMETRIC, false, false).unwrap());
        obey(&mut stream, 2);
        assert!(stream.is_volumetric());
        assert_eq!(commands(&mut stream), ["G1 X5 Z2 E1 F900"]);
        stream.pause();
        stream.receive(b"ok\n");
        // One millimetre of a filament of 2 mm has π mm³.
        assert_eq!(obeyed(&mut stream)[1], "G1 E-3.14159 F1800");
        stream.resume();
        let back = obeyed(&mut stream);
        assert!(back.contains(&"G1 E3.14159 F1800".to_owned()), "{back:?}");
        assert!(!stream.is_volumetric());
        assert_eq!(stream.outcome(), Some(&Outcome::Done));
    }

    #[test]
    fn a_cancelled_print_goes_back_to_lengths() {
        let mut stream = connected();
        assert!(stream.print(VOLUMETRIC, false, false).unwrap());
        obey(&mut stream, 2);
        stream.cancel();
        let all = commands(&mut stream);
        assert_eq!(all.last().map(String::as_str), Some("M200 S0"));
        assert!(!stream.is_volumetric());
        // All have an answer, and then the printer is free.
        stream.receive(&b"ok\n".repeat(all.len()));
        obeyed(&mut stream);
        assert_eq!(*stream.state(), StreamState::Idle);
        assert_eq!(stream.outcome(), Some(&Outcome::Cancelled));
    }

    #[test]
    fn a_pause_after_relative_movements_does_not_go_back_to_a_wrong_height() {
        let mut stream = connected();
        let program = "G28\nG0 Z5 F900\nG91\nG0 Z1\nG0 X1\nG90\nG0 X0\n";
        assert!(stream.print(program, false, false).unwrap());
        obey(&mut stream, 4);
        stream.pause();
        let all = obeyed(&mut stream);
        assert!(all.iter().all(|command| !command.contains('Z')), "{all:?}");
    }

    #[test]
    fn a_line_that_the_printer_already_has_is_not_repeated() {
        let mut stream = started(false, false);
        sent(&mut stream);
        stream.receive(b"Resend: 2\nok\n");
        assert_eq!(commands(&mut stream), ["M109 R200"]);
    }

    #[test]
    fn cancelling_turns_off_the_heaters_at_once() {
        let mut stream = started(false, false);
        stream.receive(b"ok\n");
        assert_eq!(commands(&mut stream), ["G28", "M109 R200"]);
        // The printer still heats and has not answered.
        stream.cancel();
        stream.cancel();
        assert_eq!(commands(&mut stream), STOP);
        // Printhor does not know M108.
        stream.receive(b"error; M108 (NotImplemented)\nok\nok\nok\nok\nok\n");
        assert_eq!(*stream.state(), StreamState::Stopping(None));
        stream.receive(b"ok\n");
        assert_eq!(*stream.state(), StreamState::Idle);
        assert_eq!(stream.outcome(), Some(&Outcome::Cancelled));
        assert_eq!(sent(&mut stream), "");
        // Also from a pause.
        let mut stream = started(false, false);
        stream.pause();
        obeyed(&mut stream);
        stream.cancel();
        assert_eq!(obeyed(&mut stream), STOP);
        assert_eq!(stream.outcome(), Some(&Outcome::Cancelled));
    }

    #[test]
    fn a_refused_command_ends_the_print() {
        for refusal in [
            "echo:Unknown command: \"G28\"",
            "error; G28 (NotImplemented)",
            "Error:Homing failed",
        ] {
            let mut stream = started(false, false);
            sent(&mut stream);
            stream.receive(format!("{refusal}\nok\n").as_bytes());
            assert_eq!(obeyed(&mut stream), STOP);
            let reason = format!("The printer refused a command: {refusal}");
            assert_eq!(stream.outcome(), Some(&Outcome::Failed(reason)));
        }
    }

    #[test]
    fn nothing_is_sent_after_the_end() {
        let end: [fn(&mut Stream); 3] = [
            |stream| stream.lose("lost"),
            |stream| {
                stream.cancel();
                sent(stream);
                stream.disconnect();
            },
            |stream| {
                stream.halt();
                assert_eq!(sent(stream), "M112\n");
                stream.disconnect();
            },
        ];
        for end in end {
            let mut stream = started(false, true);
            stream.advance();
            sent(&mut stream);
            end(&mut stream);
            assert!(stream.is_closed());
            stream.receive(b"ok\nok\nstart\n");
            stream.advance();
            stream.set_stepping(false);
            stream.pause();
            stream.resume();
            stream.home();
            stream.cancel();
            stream.halt();
            assert_eq!(sent(&mut stream), "");
        }
    }

    #[test]
    fn an_alarm_is_cleared() {
        let mut stream = started(false, false);
        sent(&mut stream);
        stream.halt();
        assert_eq!(sent(&mut stream), "M112\n");
        // What Printhor says, and the answer that was still missing.
        stream.receive(
            b"Error:Emergency stop (M112)\nError:Printer halted. kill() called!\nok\nok\n",
        );
        let alarm = StreamState::Alarm("Emergency stop.".to_owned());
        assert_eq!((stream.state(), stream.is_working()), (&alarm, false));
        // Nothing moves or heats until the user clears it.
        assert!(!stream.print(PROGRAM, false, false).unwrap());
        stream.home();
        stream.advance();
        stream.resume();
        stream.cancel();
        assert_eq!(sent(&mut stream), "");
        stream.clear_alarm();
        stream.clear_alarm();
        assert_eq!(sent(&mut stream), "M999 S1\nN0 M110 N0*125\n");
        stream.receive(b"echo: Resumed. Homing (G28) is required\nok\n");
        assert_eq!(*stream.state(), StreamState::Clearing);
        stream.receive(b"ok\n");
        assert_eq!(stream.outcome(), Some(&Outcome::Cleared));
        stream.home();
        assert_eq!(sent(&mut stream), "N1 G28*18\n");
    }

    #[test]
    fn an_alarm_of_the_printer_ends_the_print() {
        for (lines, reason) in [
            (
                "Error:Printer halted. kill() called!",
                "The printer has halted: Error:Printer halted. kill() called!",
            ),
            (
                "Error:TMC driver fault\nError:Printer halted. kill() called!",
                "The printer refused a command: Error:TMC driver fault",
            ),
            (
                "echo: Printer halted. Send M999 to resume",
                "The printer has halted: echo: Printer halted. Send M999 to resume",
            ),
        ] {
            let mut stream = started(false, false);
            sent(&mut stream);
            stream.receive(format!("{lines}\nok\n").as_bytes());
            assert_eq!(*stream.state(), StreamState::Alarm(reason.to_owned()));
            assert_eq!(stream.outcome(), Some(&Outcome::Failed(reason.to_owned())));
            // It may still be in alarm after the first attempt.
            stream.clear_alarm();
            stream.receive(b"echo: Printer halted. Send M999 to resume\n");
            assert!(matches!(stream.state(), StreamState::Alarm(_)));
            // A printer that was turned off and on is free as well.
            stream.receive(b"start\n");
            stream.receive(b"ok\n");
            assert_eq!(*stream.state(), StreamState::Idle);
        }
    }

    #[test]
    fn a_printer_that_starts_again_is_greeted_again() {
        let mut stream = Stream::default();
        stream.greet();
        sent(&mut stream);
        stream.receive(b"start\n");
        assert_eq!(sent(&mut stream), "N0 M110 N0*125\n");
        // In the middle of a print, that print is lost.
        let mut stream = started(false, false);
        sent(&mut stream);
        stream.receive(b"start\n");
        assert!(matches!(stream.outcome(), Some(Outcome::Failed(_))));
        assert_eq!(sent(&mut stream), "N0 M110 N0*125\n");
        stream.receive(b"ok\n");
        assert_eq!(
            (stream.state(), stream.is_working()),
            (&StreamState::Idle, false)
        );
    }

    #[test]
    fn noise_never_panics() {
        let mut stream = started(false, false);
        stream.receive(&[0xff; 3000]);
        stream.receive(b"\nResend: 99999999999999999999999\nrs \nResend:\n\n");
        assert_eq!(*stream.state(), StreamState::Sending);
    }
}

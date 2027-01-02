//! What Printhor offers beyond the protocol of Marlin. `docs/printhor-protocol.md` describes it.

use super::window::{Answer, Window};
use super::{MOST_ATTEMPTS, Protocol, Stream, StreamState, is_movement};

/// Drops the planned movements, and turns off the beam or the cutter, and the coolant.
pub(super) const STOP: [&str; 3] = ["M410", "M5", "M9"];

impl Stream {
    /// Asks a machine what it can do, once after each greeting. Returns whether it did.
    pub(super) fn asks_for_abilities(&mut self) -> bool {
        if self.protocol != Protocol::Printhor {
            return false;
        }
        if !self.is_known {
            self.is_known = true;
            self.write_line("M115");
            return true;
        }
        self.window = Window::new(self.offered);
        false
    }

    /// Takes a line such as `Cap:HOST_WINDOW:8`. Returns whether it was one.
    pub(super) fn learn_ability(&mut self, line: &str) -> bool {
        let Some(rest) = line.strip_prefix("Cap:") else {
            return false;
        };
        if self.protocol != Protocol::Printhor {
            return false;
        }
        if let Some((name, value)) = rest.split_once(':') {
            if name == "ROTARY_AXES" {
                self.rotary = value.trim().to_owned();
                return true;
            }
            let value = value.trim().parse::<usize>().unwrap_or(0);
            match name {
                "HOST_WINDOW" => self.offered = value,
                "ARCS" if value == 0 => self.lacks.extend(["G2", "G3"]),
                "BEZIERS" if value == 0 => self.lacks.push("G5"),
                "VOLUMETRIC" if value == 0 => self.lacks.push("M200"),
                "REALTIME_COMMANDS" => self.is_live = value > 0,
                _ => {}
            }
        }
        true
    }

    /// Why the firmware cannot follow this program.
    pub(super) fn missing_ability(&self) -> Option<&'static str> {
        // The firmware ignores words that it does not know, and then the tool would hit a part that did not turn.
        let turns = |code: &str| {
            code.split_whitespace().skip(1).any(|word| {
                word.starts_with(['A', 'B', 'C'])
                    && !word.starts_with(|axis| self.rotary.contains(axis))
            })
        };
        let is_unable = self.protocol == Protocol::Printhor
            && self
                .commands
                .iter()
                .any(|(_, code)| is_movement(code) && turns(code));
        if is_unable {
            return Some(
                "The firmware does not say that it has the rotary axes of this program (Cap:ROTARY_AXES). It would \
                 ignore them, and the tool would hit the part.",
            );
        }
        let mut codes = self.commands.iter();
        let missing = codes.find_map(|(_, code)| {
            let command = code.split_whitespace().next()?;
            self.lacks.iter().find(|lacks| **lacks == command)
        })?;
        Some(match *missing {
            "G5" => {
                "The firmware was built without Bézier curves. Turn them off in the settings of the machine."
            }
            "M200" => {
                "The firmware was built without volumetric extrusion. Turn it off in the settings of the machine."
            }
            _ => {
                "The firmware was built without arcs. Turn them off in the settings of the machine."
            }
        })
    }

    /// Goes on after an answer to one of several lines.
    pub(super) fn follow(&mut self, answer: Answer) {
        if matches!(self.state, StreamState::Stopping(_)) {
            return;
        }
        self.awaited = self.window.len();
        match answer {
            Answer::Nothing => {}
            Answer::Missing => self.miss(),
            Answer::Again(_) if self.window.attempts() >= MOST_ATTEMPTS => self.give_up(),
            Answer::Again(lines) => self.output.extend_from_slice(lines.as_bytes()),
            Answer::Accepted if self.awaited == 0 => self.go_on(),
            Answer::Accepted => self.fill(),
        }
    }
}

/// Whether a line is an error with a number, such as `error:20`. No `ok` follows it.
pub(super) fn is_answer(line: &str) -> bool {
    let number = line.strip_prefix("error:");
    number.is_some_and(|number| number.trim().parse::<u32>().is_ok())
}

/// The number in `ok N12`.
pub(super) fn acknowledged(line: &str) -> Option<u64> {
    let rest = line.strip_prefix("ok N")?;
    rest.split_whitespace().next()?.parse().ok()
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::stream::{Outcome, checksum};

    /// A machine that follows `docs/printhor-protocol.md`.
    struct Machine {
        /// The number of the last line that it took.
        last: u64,
        window: usize,
        taken: Vec<String>,
        status: &'static str,
        /// Counts all lines, to damage some of them.
        count: u64,
        damage: fn(u64) -> Damage,
        most: usize,
    }

    #[derive(PartialEq)]
    enum Damage {
        None,
        Line,
        Answer,
    }

    impl Machine {
        fn new(window: usize) -> Self {
            Self {
                last: 0,
                window,
                taken: Vec::new(),
                status: "Run",
                count: 0,
                damage: |_| Damage::None,
                most: 0,
            }
        }

        fn answer(&mut self, bytes: &[u8]) -> String {
            let mut answer = String::new();
            let mut text = String::from_utf8(bytes.to_vec()).unwrap();
            for sign in ['?', '!', '~'] {
                if text.contains(sign) {
                    text = text.replace(sign, "");
                    if sign == '?' {
                        let line = format!("<{}|MPos:1,2,3|Ln:{}>\n", self.status, self.last);
                        answer.push_str(&line);
                    }
                }
            }
            self.most = self.most.max(text.lines().count());
            for line in text.lines() {
                self.count += 1;
                let damage = (self.damage)(self.count);
                let Some((code, sum)) = line.split_once('*') else {
                    self.taken.push(line.to_owned());
                    answer.push_str("ok\n");
                    continue;
                };
                assert_eq!(checksum(code).to_string(), sum);
                let (number, command) = code[1..].split_once(' ').unwrap();
                let number: u64 = number.parse().unwrap();
                if command == "M110 N0" {
                    self.last = 0;
                    answer.push_str("ok\n");
                } else if damage == Damage::Line || number != self.last + 1 {
                    let next = self.last + 1;
                    answer.push_str(&format!("Error:checksum mismatch\nResend: {next}\n"));
                    if self.window == 1 {
                        answer.push_str("ok\n");
                    }
                } else {
                    self.last = number;
                    if command == "M115" {
                        let window = self.window;
                        answer.push_str("FIRMWARE_NAME:PrinThor\nCap:EEPROM:1\n");
                        if window > 1 {
                            let caps = "Cap:REALTIME_COMMANDS:1\nCap:HOST_WINDOW";
                            answer.push_str(&format!("{caps}:{window}\n"));
                        }
                    } else {
                        self.taken.push(command.to_owned());
                    }
                    if damage == Damage::Answer {
                        continue;
                    }
                    answer.push_str(&match self.window {
                        1 => "ok\n".to_owned(),
                        _ => format!("ok N{number}\n"),
                    });
                }
            }
            answer
        }

        /// Talks until both are silent.
        fn talk(&mut self, stream: &mut Stream) {
            loop {
                let output = stream.take_output();
                if output.is_empty() {
                    return;
                }
                let answer = self.answer(&output);
                stream.receive(answer.as_bytes());
            }
        }
    }

    fn connected(machine: &mut Machine) -> Stream {
        let mut stream = Stream::new(Protocol::Printhor);
        stream.greet();
        machine.talk(&mut stream);
        assert_eq!(*stream.state(), StreamState::Idle);
        stream
    }

    fn program() -> (String, Vec<String>) {
        let mut commands = vec!["G28".to_owned(), "M109 R200".to_owned()];
        commands.extend((1..200).map(|i| format!("G1 X{i} E1")));
        commands.push("M104 S0".to_owned());
        commands.extend((1..50).map(|i| format!("G0 Y{i}")));
        let text = commands.join("\n");
        commands.push("M400".to_owned());
        (text, commands)
    }

    #[test]
    fn the_settings_are_asked_with_several_lines_on_their_way() {
        let mut stream = Stream::new(Protocol::Printhor);
        stream.greet();
        stream.receive(b"ok\n");
        stream.receive(b"Cap:HOST_WINDOW:4\nok\n");
        stream.take_output();
        stream.ask_settings();
        stream.receive(b"Cap:VOLUMETRIC:1\nok N2\n");
        stream.receive(b"echo:  M200 S1 D1.75 L0.00\nok N3\n");
        assert!(stream.is_free());
        let report = stream.firmware().unwrap();
        assert_eq!(report.value("M200", 'S'), Some(1.0));
        assert_eq!(report.has("VOLUMETRIC"), Some(true));
    }

    #[test]
    fn a_firmware_of_today_gets_one_line_at_a_time() {
        let mut machine = Machine::new(1);
        machine.damage = |count| match count % 7 {
            0 => Damage::Line,
            _ => Damage::None,
        };
        let mut stream = connected(&mut machine);
        let (text, commands) = program();
        assert!(stream.print(&text, false, false).unwrap());
        stream.tick();
        machine.talk(&mut stream);
        assert_eq!(stream.outcome(), Some(&Outcome::Done));
        assert_eq!((machine.taken, machine.most), (commands, 1));
    }

    #[test]
    fn several_movements_are_on_their_way() {
        let mut machine = Machine::new(8);
        let mut stream = connected(&mut machine);
        let (text, commands) = program();
        stream.print(&text, false, false).unwrap();
        // Nothing follows a command that may wait.
        for expected in [1, 1, 8] {
            let output = stream.take_output();
            assert_eq!(
                output.iter().filter(|byte| **byte == b'\n').count(),
                expected
            );
            let answer = machine.answer(&output);
            stream.receive(answer.as_bytes());
        }
        machine.talk(&mut stream);
        assert_eq!(stream.outcome(), Some(&Outcome::Done));
        assert_eq!((&machine.taken, machine.most), (&commands, 8));
        assert_eq!(stream.progress(), [251, 251]);
    }

    #[test]
    fn nothing_is_lost_or_repeated() {
        let mut machine = Machine::new(8);
        machine.damage = |count| match count % 29 {
            3 | 5 | 6 => Damage::Line,
            11 | 12 => Damage::Answer,
            _ => Damage::None,
        };
        // The greeting has no way to repeat a lost answer.
        machine.count = 28;
        let mut stream = connected(&mut machine);
        let commands: Vec<_> = (1..400).map(|i| format!("G1 X{i}")).collect();
        stream.print(&commands.join("\n"), false, false).unwrap();
        for _ in 0..2000 {
            machine.talk(&mut stream);
            stream.tick();
            if stream.outcome().is_some() {
                break;
            }
        }
        machine.taken.retain(|command| command != "M400");
        assert_eq!(machine.taken, commands);
    }

    #[test]
    fn a_line_that_never_arrives_ends_the_work() {
        let mut machine = Machine::new(8);
        let mut stream = connected(&mut machine);
        machine.damage = |_| Damage::Line;
        stream.print("G1 X1\nG1 X2\nG1 X3", false, false).unwrap();
        machine.talk(&mut stream);
        assert!(matches!(stream.outcome(), Some(Outcome::Failed(_))));
        assert!(machine.taken.contains(&"M410".to_owned()));
    }

    #[test]
    fn the_machine_tells_the_line_that_it_follows() {
        let mut machine = Machine::new(4);
        let mut stream = connected(&mut machine);
        stream
            .print("; a\nG1 X1\n; b\nG1 X2\nG1 X3", false, false)
            .unwrap();
        // The first one goes alone: M115 has the number 1.
        let first = stream.take_output();
        let answer = machine.answer(&first);
        stream.receive(answer.as_bytes());
        stream.receive(b"<Run|MPos:1,2,3|Ln:3>\n");
        assert_eq!(stream.reached(), Some(4));
        assert_eq!(stream.position(), Some([1.0, 2.0, 3.0]));
        stream.receive(b"<Run|MPos:1,2,3>\n");
        assert_eq!(stream.reached(), None);
    }

    #[test]
    fn a_program_needs_what_the_firmware_has() {
        let mut stream = Stream::new(Protocol::Printhor);
        stream.greet();
        stream.receive(b"ok\nCap:ARCS:0\nCap:BEZIERS:1\nok\n");
        stream.take_output();
        assert!(
            !stream
                .print("M109 R200\nG2 X1 Y1 I1 J1", false, false)
                .unwrap()
        );
        assert!(
            matches!(stream.outcome(), Some(Outcome::Failed(reason)) if reason.contains("arcs"))
        );
        assert!(stream.take_output().is_empty() && stream.is_free());
        assert!(stream.print("G5 X1 Y1 I1 J1 P1 Q1", false, false).unwrap());
    }

    /// The firmware ignores the words of axes that it does not have.
    #[test]
    fn a_program_that_turns_needs_the_axes() {
        for (abilities, is_possible) in [
            ("Cap:ARCS:1\n", false),
            ("Cap:ROTARY_AXES:AC\n", false),
            ("Cap:ROTARY_AXES:BC\n", true),
        ] {
            let mut stream = Stream::new(Protocol::Printhor);
            stream.greet();
            stream.receive(format!("ok\n{abilities}ok\n").as_bytes());
            stream.take_output();
            let has_begun = stream.print("M3 S9\nG0 X1 B90 C180", false, false).unwrap();
            assert_eq!(has_begun, is_possible, "{abilities}");
            if !is_possible {
                assert!(
                    matches!(stream.outcome(), Some(Outcome::Failed(reason)) if reason.contains("rotary axes"))
                );
                assert!(stream.take_output().is_empty());
            }
        }
    }

    /// Without `marlin-compat`, the firmware answers a wrong command only with its error.
    #[test]
    fn an_error_can_be_the_whole_answer() {
        let start = |text: &str| {
            let mut stream = Stream::new(Protocol::Printhor);
            stream.greet();
            stream.receive(b"ok\nok\n");
            stream.take_output();
            assert!(stream.print(text, false, false).unwrap());
            stream.take_output();
            stream
        };
        let mut stream = start("G54\nG0 X1");
        stream.receive(b"[MSG:Unknown command: G54]\nerror:20\n");
        assert!(stream.is_working());
        let count = stream
            .take_output()
            .iter()
            .filter(|byte| **byte == b'\n')
            .count();
        stream.receive(&b"error:20\n".repeat(count));
        assert!(matches!(stream.outcome(), Some(Outcome::Failed(_))));
        assert_eq!(*stream.state(), StreamState::Idle);
        // A machine without heaters is not asked to turn them off.
        let mut stream = start("M4 S9\nG1 X1");
        stream.cancel();
        assert_eq!(stream.take_output(), b"M410\nM5\nM9\n");
        stream.receive(b"ok\nok\nok\nok\n");
        assert_eq!(stream.outcome(), Some(&Outcome::Cancelled));
    }

    #[test]
    fn a_cutter_is_held_and_a_nozzle_moves_away() {
        let mut machine = Machine::new(8);
        let mut stream = connected(&mut machine);
        stream.print("M3 S200\nG1 X1\nG1 X2", false, false).unwrap();
        stream.take_output();
        stream.pause();
        assert_eq!(stream.take_output(), b"!?");
        stream.receive(b"ok N2\n<Hold:0|MPos:0,0,0>\n");
        assert_eq!(*stream.state(), StreamState::Paused);
        assert!(stream.take_output().is_empty() && !stream.can_adjust());
        stream.resume();
        let output = String::from_utf8(stream.take_output()).unwrap();
        assert!(output.starts_with("~N3 G1 X1*"), "{output}");
        stream.cancel();
        let output = String::from_utf8(stream.take_output()).unwrap();
        assert!(output.ends_with("M410\nM5\nM9\n"));
        stream.receive(b"ok N3\nok\nok\n");
        assert!(stream.is_working());
        stream.receive(b"ok\n");
        assert_eq!(stream.outcome(), Some(&Outcome::Cancelled));
        // A print does not stay with its hot nozzle on the part.
        stream.receive(b"<Idle|MPos:0,0,0>\n");
        stream.print("G1 X1 Z1 E1\nG0 Z9", false, false).unwrap();
        stream.pause();
        machine.last = 4;
        machine.taken.clear();
        machine.talk(&mut stream);
        let away = ["G1 X1 Z1 E1", "G0 Z9", "M400", "G1 E-1 F1800"];
        assert_eq!(machine.taken[..4], away);
    }

    #[test]
    fn a_tool_is_changed_by_hand() {
        let mut machine = Machine::new(8);
        machine.status = "Idle";
        let mut stream = connected(&mut machine);
        let text = "M3 S9\nG1 X1 F600\nM5\nM0 ; put in tool 2\nM3 S9\nG1 X2";
        stream.print(text, false, false).unwrap();
        machine.talk(&mut stream);
        assert_eq!(stream.state(), &StreamState::Paused);
        assert_eq!(stream.note(), Some("put in tool 2"));
        stream.jog([0.0, 0.0, -1.0], 5.0);
        machine.talk(&mut stream);
        stream.set_origin([false, false, true]);
        machine.talk(&mut stream);
        stream.resume();
        machine.talk(&mut stream);
        let expected = [
            "M3 S9",
            "G1 X1 F600",
            "M5",
            "M400",
            "G91",
            "G0 Z-1.000 F300",
            "G90",
            "G92 Z0",
            "G1 F600",
            "M3 S9",
            "G1 X2",
            "M400",
        ];
        assert_eq!(machine.taken, expected);
        assert_eq!(stream.outcome(), Some(&Outcome::Done));
    }

    #[test]
    fn an_alarm_starts_the_conversation_again() {
        let mut machine = Machine::new(8);
        let mut stream = connected(&mut machine);
        stream.print("G1 X1\nG1 X2\nG1 X3", false, false).unwrap();
        stream.halt();
        assert_eq!(stream.take_output(), b"M112\n");
        stream.clear_alarm();
        machine.talk(&mut stream);
        assert_eq!(stream.outcome(), Some(&Outcome::Cleared));
        machine.taken.clear();
        assert!(stream.print("G1 X1\nG1 X2\nG1 X3", false, false).unwrap());
        machine.talk(&mut stream);
        assert_eq!(machine.taken, ["G1 X1", "G1 X2", "G1 X3", "M400"]);
    }
}

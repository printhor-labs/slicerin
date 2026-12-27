//! The protocol of GRBL 1.1.
//!
//! See <https://github.com/gnea/grbl/wiki/Grbl-v1.1-Interface>.

use super::report::explain;
use super::{Outcome, REMEMBERED, Stream, StreamState};

/// `Ctrl-X`: ends everything at once and starts again.
pub(super) const RESET: u8 = 0x18;
/// After so many calls of [`Stream::tick`], a machine that does not come to a halt is reset anyway.
const PATIENCE: u32 = 12;

impl Stream {
    pub(super) fn reset(&mut self) {
        self.output.push(RESET);
        self.is_reset = true;
        self.is_frozen = false;
        self.awaited = 0;
    }

    /// Slows down along the path first (`!`), because a reset while moving loses the position.
    pub(super) fn stop_grbl(&mut self, reason: Option<String>) {
        let is_homing = self.state == StreamState::Homing;
        self.state = StreamState::Stopping(reason);
        self.patience = 0;
        self.awaited = 0;
        self.is_reset = false;
        if is_homing {
            // It does not take a hold.
            self.reset();
        } else {
            self.output.extend_from_slice(b"!?");
        }
    }

    pub(super) fn look_at_stop(&mut self) {
        // Before the hold arrives, a machine that waits for its next line is also without work.
        let is_still = self.report.is_held_still();
        if is_still && !self.is_reset {
            self.reset();
        }
    }

    pub(super) fn wait_for_stop(&mut self) {
        if matches!(self.state, StreamState::Stopping(_)) && !self.is_reset {
            self.patience += 1;
            if self.patience >= PATIENCE {
                self.reset();
            }
        }
    }

    /// A machine that has just started may be locked until it is homed.
    pub(super) fn look_at_alarm(&mut self) {
        if self.is_working() {
            self.alarm("The machine is in alarm.");
        } else if self.state == StreamState::Idle {
            let text = "The machine is locked, because it does not know where the tool is.";
            self.alarm(text);
        }
    }

    pub(super) fn hear_grbl(&mut self, line: &str) {
        if line == "ok" {
            return self.accept_grbl();
        }
        let text = match explain(line) {
            Some(meaning) => format!("{line} ({meaning})"),
            None => line.to_owned(),
        };
        self.heard.push_back(text.clone());
        if self.heard.len() > REMEMBERED {
            self.heard.pop_front();
        }
        let lower = line.to_ascii_lowercase();
        if lower.starts_with("grbl") {
            self.begin_grbl();
        } else if lower.starts_with("alarm:") {
            // The machine says so too when it was reset on purpose.
            if !matches!(self.state, StreamState::Alarm(_) | StreamState::Clearing) {
                self.alarm(&format!("The machine has halted: {text}"));
            }
        } else if lower.starts_with("error") {
            self.refuse_grbl(&text);
        }
    }

    fn accept_grbl(&mut self) {
        if self.awaited == 0 || matches!(self.state, StreamState::Stopping(_)) {
            return;
        }
        self.awaited = 0;
        self.go_on();
    }

    fn refuse_grbl(&mut self, text: &str) {
        let reason = format!("The machine refused a command: {text}");
        match self.state {
            StreamState::Homing => {
                self.awaited = 0;
                self.outcome = Some(Outcome::Failed(reason));
                self.state = StreamState::Idle;
            }
            StreamState::Stopping(_) | StreamState::Alarm(_) => {}
            StreamState::Clearing => self.alarm(&reason),
            StreamState::Paused if self.note.is_some() => self.accept_grbl(),
            _ if self.is_working() => self.stop_for(Some(reason)),
            // An old version without this question, or a movement by hand.
            _ => self.accept_grbl(),
        }
    }

    /// The machine has started.
    fn begin_grbl(&mut self) {
        let was_expected = std::mem::take(&mut self.is_reset);
        self.report = super::Report::default();
        match &self.state {
            StreamState::Stopping(reason) => {
                let reason = reason.clone();
                self.outcome = Some(reason.map_or(Outcome::Cancelled, Outcome::Failed));
                self.is_settled = true;
                self.awaited = 0;
                self.state = StreamState::Idle;
            }
            StreamState::Clearing if was_expected => self.write_line("$X"),
            StreamState::Alarm(_) | StreamState::Clearing => {}
            _ => self.restart(),
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::Protocol;

    const PROGRAM: &str = "G21 ; millimetres\nM4 S0\nG1 X5 S800 F600\nM5\n";

    fn sent(stream: &mut Stream) -> String {
        let bytes = stream.take_output();
        let text = bytes.iter().map(|byte| match *byte {
            RESET => '^',
            byte => char::from(byte),
        });
        text.collect()
    }

    fn connected() -> Stream {
        let mut stream = Stream::new(Protocol::Grbl);
        stream.receive(b"\r\nGrbl 1.1h ['$' for help]\r\n");
        assert_eq!(sent(&mut stream), "");
        stream.greet();
        assert_eq!(sent(&mut stream), "$I\n");
        stream.receive(b"[VER:1.1h.20190825:]\r\n[OPT:V,15,128]\r\nok\r\n");
        assert_eq!(*stream.state(), StreamState::Idle);
        stream
    }

    fn started() -> Stream {
        let mut stream = connected();
        assert!(stream.print(PROGRAM, false, false).unwrap());
        assert_eq!(sent(&mut stream), "G21\n");
        stream
    }

    #[test]
    fn lines_follow_each_other_without_numbers() {
        let mut stream = started();
        for next in ["M4 S0\n", "G1 X5 S800 F600\n", "M5\n", "G4 P0.01\n"] {
            stream.receive(b"ok\n");
            assert_eq!(sent(&mut stream), next);
        }
        stream.receive(b"ok\n");
        assert_eq!(stream.outcome(), Some(&Outcome::Done));
        stream.home();
        assert_eq!(sent(&mut stream), "$H\n");
        stream.receive(b"error:5\n");
        let reason = "The machine refused a command: error:5 (looking for the ends of the axes is \
                      off: the setting `$22`)";
        assert_eq!(stream.outcome(), Some(&Outcome::Failed(reason.to_owned())));
        assert_eq!(*stream.state(), StreamState::Idle);
    }

    #[test]
    fn a_movement_is_held_and_goes_on() {
        let mut stream = started();
        stream.pause();
        assert_eq!(sent(&mut stream), "!?");
        stream.receive(b"<Hold:1|MPos:1.000,0.000,0.000|FS:0,0>\nok\n");
        assert_eq!(*stream.state(), StreamState::Pausing);
        stream.receive(b"<Hold:0|MPos:1.000,0.000,0.000|FS:0,0>\n");
        assert_eq!(*stream.state(), StreamState::Paused);
        assert_eq!(sent(&mut stream), "");
        stream.resume();
        assert_eq!(sent(&mut stream), "~M4 S0\n");
        // An old answer does not confuse it for long.
        stream.receive(b"<Hold:0|MPos:1.000,0.000,0.000>\n");
        stream.receive(b"<Run|MPos:1.000,0.000,0.000>\nok\n");
        assert_eq!(*stream.state(), StreamState::Sending);
        assert_eq!(sent(&mut stream), "G1 X5 S800 F600\n");
        // The button of the machine does the same.
        stream.receive(b"<Hold:0|MPos:1.000,0.000,0.000>\n");
        assert_eq!(*stream.state(), StreamState::Paused);
        stream.receive(b"ok\n<Idle|MPos:1.000,0.000,0.000>\n");
        assert_eq!(sent(&mut stream), "M5\n");
    }

    #[test]
    fn cancelling_stops_before_the_reset() {
        let mut stream = started();
        stream.cancel();
        assert_eq!(sent(&mut stream), "!?");
        stream.receive(b"ok\n<Run|MPos:1.000,0.000,0.000>\n<Hold:1|MPos:1.000,0.000,0.000>\n");
        assert_eq!(sent(&mut stream), "");
        stream.receive(b"<Hold:0|MPos:1.000,0.000,0.000>\n<Hold:0|MPos:1.000,0.000,0.000>\n");
        assert_eq!(sent(&mut stream), "^");
        stream.receive(b"\r\nGrbl 1.1h ['$' for help]\r\n");
        assert_eq!(stream.outcome(), Some(&Outcome::Cancelled));
        assert!(stream.is_free());
        // A machine that does not say that it stands still is reset anyway.
        let mut stream = started();
        stream.cancel();
        let ticks = (0..PATIENCE + 3).map(|_| {
            stream.tick();
            sent(&mut stream)
        });
        assert_eq!(ticks.collect::<String>().matches('^').count(), 1);
    }

    #[test]
    fn a_refused_command_ends_the_work() {
        let mut stream = started();
        stream.receive(b"error:20\n");
        assert_eq!(sent(&mut stream), "!?");
        stream.receive(b"<Hold:0|MPos:0,0,0>\nGrbl 1.1h\n");
        assert!(
            matches!(stream.outcome(), Some(Outcome::Failed(reason)) if reason.contains("does not know"))
        );
        assert!(stream.is_free());
    }

    #[test]
    fn an_alarm_is_left_after_a_reset() {
        let mut stream = started();
        stream.halt();
        assert_eq!(sent(&mut stream), "^");
        stream.receive(b"ALARM:3\nok\n\r\nGrbl 1.1h ['$' for help]\n[MSG:'$H'|'$X' to unlock]\n");
        stream.receive(b"<Alarm|MPos:0,0,0>\n");
        assert_eq!(
            *stream.state(),
            StreamState::Alarm("Emergency stop.".to_owned())
        );
        assert!(!stream.print(PROGRAM, false, false).unwrap());
        stream.clear_alarm();
        assert_eq!(sent(&mut stream), "^");
        stream.receive(b"Grbl 1.1h ['$' for help]\n");
        assert_eq!(sent(&mut stream), "$X\n");
        stream.receive(b"<Alarm|MPos:0,0,0>\n[MSG:Caution: Unlocked]\nok\n");
        assert_eq!(stream.outcome(), Some(&Outcome::Cleared));
        assert_eq!(*stream.state(), StreamState::Idle);
        // A limit switch.
        let mut stream = started();
        stream.receive(b"ALARM:1\n");
        assert!(matches!(stream.state(), StreamState::Alarm(reason) if reason.contains("limit")));
        // Locked from the beginning.
        let mut stream = connected();
        stream.tick();
        assert_eq!(sent(&mut stream), "?");
        stream.receive(b"<Alarm|MPos:0,0,0>\n");
        assert!(matches!(stream.state(), StreamState::Alarm(_)));
    }

    #[test]
    fn the_origin_is_set_by_hand() {
        let mut stream = connected();
        stream.jog([1.0, 0.0, -0.1], 10.0);
        assert_eq!(sent(&mut stream), "$J=G91 G21 X1.000 Z-0.100 F600\n");
        stream.jog([1.0, 0.0, 0.0], 10.0);
        stream.receive(b"ok\n<Jog|MPos:5.000,6.000,7.000|WCO:1.000,1.000,1.000>\n");
        assert_eq!(stream.position(), Some([4.0, 5.0, 6.0]));
        stream.set_origin([true, true, false]);
        assert!(!stream.print(PROGRAM, false, false).unwrap());
        assert_eq!(sent(&mut stream), "");
        stream.receive(b"<Idle|MPos:5.000,6.000,7.000>\n");
        stream.set_origin([true, true, false]);
        assert_eq!(sent(&mut stream), "G10 L20 P1 X0 Y0\n");
        stream.receive(b"error:9\n");
        assert!(stream.is_free());
        assert_eq!(stream.position(), Some([4.0, 5.0, 6.0]));
    }

    #[test]
    fn a_machine_that_starts_again_loses_the_work() {
        let mut stream = started();
        stream.receive(b"\r\nGrbl 1.1h ['$' for help]\r\n");
        assert!(matches!(stream.outcome(), Some(Outcome::Failed(_))));
        assert_eq!(sent(&mut stream), "$I\n");
        stream.receive(b"ok\n");
        assert_eq!(*stream.state(), StreamState::Idle);
    }
}

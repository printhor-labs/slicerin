//! What a machine says about itself when it is asked with `?`, and what its errors mean.

/// How far the numbers of lines are remembered.
const MOST_NUMBERS: usize = 4096;

/// The latest status of a machine.
#[derive(Debug, Clone, Default)]
pub(super) struct Report {
    /// Such as `Idle`, `Run` or `Hold:0`. Empty before the first one.
    pub state: String,
    machine: Option<[f64; 3]>,
    work: Option<[f64; 3]>,
    /// The origin of the work, in the coordinates of the machine. It does not come every time.
    offset: Option<[f64; 3]>,
    /// The number of the line whose movement is under way.
    pub line: Option<u64>,
}

impl Report {
    /// Takes `<Run|MPos:1.000,2.000,3.000|FS:500,0|Ln:12>`. Returns whether it was one.
    ///
    /// See <https://github.com/gnea/grbl/wiki/Grbl-v1.1-Interface#real-time-status-reports>.
    pub fn read(&mut self, line: &str) -> bool {
        let inside = line
            .strip_prefix('<')
            .and_then(|rest| rest.strip_suffix('>'));
        let Some(inside) = inside else {
            return false;
        };
        let mut fields = inside.split('|');
        self.state = fields.next().unwrap_or_default().to_owned();
        (self.machine, self.work, self.line) = (None, None, None);
        for field in fields {
            match field.split_once(':') {
                Some(("MPos", place)) => self.machine = numbers(place),
                Some(("WPos", place)) => self.work = numbers(place),
                Some(("WCO", place)) => self.offset = numbers(place).or(self.offset),
                Some(("Ln", number)) => self.line = number.parse().ok(),
                _ => {}
            }
        }
        true
    }

    /// The name of the state without its number.
    pub fn name(&self) -> &str {
        self.state.split(':').next().unwrap_or_default()
    }

    /// Whether a hold has ended with the machine standing still.
    pub fn is_held_still(&self) -> bool {
        self.state == "Hold:0" || matches!(self.state.as_str(), "Door:0" | "Door:1")
    }

    /// Whether the machine moves, or would go on after a hold.
    pub fn is_busy(&self) -> bool {
        !matches!(self.name(), "" | "Idle" | "Alarm" | "Check" | "Sleep")
    }

    /// Where the tool is, in the coordinates of the work.
    pub fn position(&self) -> Option<[f64; 3]> {
        self.work.or_else(|| {
            let offset = self.offset.unwrap_or_default();
            let machine = self.machine?;
            Some([0, 1, 2].map(|axis| machine[axis] - offset[axis]))
        })
    }
}

fn numbers(text: &str) -> Option<[f64; 3]> {
    let mut values = text.split(',').map(str::parse::<f64>);
    let mut next = || values.next()?.ok().filter(|value| value.is_finite());
    Some([next()?, next()?, next()?])
}

/// Which lines of a program the numbers of the protocol belong to.
#[derive(Debug, Clone, Default)]
pub(super) struct Numbers(std::collections::VecDeque<(u64, u32)>);

impl Numbers {
    pub fn clear(&mut self) {
        self.0.clear();
    }

    pub fn add(&mut self, number: u64, line: u32) {
        self.0.push_back((number, line));
        if self.0.len() > MOST_NUMBERS {
            self.0.pop_front();
        }
    }

    /// The line of the program with this number, or the last one before it. Forgets older ones.
    pub fn find(&mut self, number: u64) -> Option<u32> {
        while self.0.get(1).is_some_and(|(next, _)| *next <= number) {
            self.0.pop_front();
        }
        let (first, line) = self.0.front()?;
        (*first <= number).then_some(*line)
    }
}

/// What `error:9` or `ALARM:1` of GRBL means.
///
/// See <https://github.com/gnea/grbl/wiki/Grbl-v1.1-Interface#grbl-response-messages>.
pub(super) fn explain(line: &str) -> Option<&'static str> {
    let (kind, number) = line.split_once(':')?;
    let number = number.trim().parse::<u32>().ok()?;
    let is_alarm = kind.eq_ignore_ascii_case("alarm");
    if !is_alarm && !kind.eq_ignore_ascii_case("error") {
        return None;
    }
    Some(match (is_alarm, number) {
        (true, 1) => "a limit switch was touched, so the position may be wrong",
        (true, 2) => "the movement would leave the machine",
        (true, 3) => "it was stopped while moving, so the position may be wrong",
        (true, 4 | 5) => "the probe did not work as expected",
        (true, 6..=9) => "the machine did not find the ends of its axes",
        (false, 1 | 2 | 23..=28 | 31..=37) => "the command is not complete or not valid",
        (false, 3 | 20) => "the controller does not know the command",
        (false, 5) => "looking for the ends of the axes is off: the setting `$22`",
        (false, 8) => "the machine is not free",
        (false, 9) => "the machine is locked or moves by hand",
        (false, 11 | 14) => "the line is too long",
        (false, 13) => "the door is open",
        (false, 15) => "the movement would leave the machine",
        (false, 17) => "the laser mode needs a controller that can change the power",
        (false, 22) => "no speed was given",
        _ => return None,
    })
}

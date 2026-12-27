//! Several numbered lines on their way at the same time, for machines that can do that.

use std::collections::VecDeque;

/// After so many calls of [`Window::wait`] without an answer, the oldest line is sent again.
const PATIENCE: u32 = 20;
/// The most lines on their way, whatever the machine offers. Fewer are lost when something fails.
const MOST_LINES: usize = 32;

/// What to do after an answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Answer {
    /// Nothing.
    Nothing,
    /// The machine has accepted lines, and there is room for others.
    Accepted,
    /// This goes to the machine.
    Again(String),
    /// The machine wants a line that nobody has any more.
    Missing,
}

/// Lines that wait for their answer.
///
/// The machine answers each line in order, either with `ok N<number>` or, if it cannot take it, with
/// `Resend: <number>` for the first line that is missing. All lines after that one are lost too, so
/// they are all sent again.
///
/// # References
///
/// - [Go-Back-N ARQ](https://en.wikipedia.org/wiki/Go-Back-N_ARQ)
/// - [Sliding window protocol](https://en.wikipedia.org/wiki/Sliding_window_protocol)
#[derive(Debug, Clone)]
pub(super) struct Window {
    size: usize,
    lines: VecDeque<(u64, String)>,
    /// How many questions for the same line are still to come from lines that were lost with it.
    stale: usize,
    attempts: u32,
    silence: u32,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            size: 1,
            lines: VecDeque::new(),
            stale: 0,
            attempts: 0,
            silence: 0,
        }
    }
}

impl Window {
    pub fn new(size: usize) -> Self {
        Self {
            size: size.clamp(1, MOST_LINES),
            ..Self::default()
        }
    }

    /// Whether lines are kept here. Otherwise each one waits for the one before.
    pub fn is_used(&self) -> bool {
        self.size > 1
    }

    pub fn is_full(&self) -> bool {
        self.lines.len() >= self.size
    }

    pub fn len(&self) -> usize {
        self.lines.len()
    }

    pub fn attempts(&self) -> u32 {
        self.attempts
    }

    pub fn clear(&mut self) {
        *self = Self {
            size: self.size,
            ..Self::default()
        };
    }

    pub fn push(&mut self, number: u64, line: String) {
        self.lines.push_back((number, line));
        self.silence = 0;
    }

    /// Everything up to this number has arrived.
    pub fn accept(&mut self, number: u64) -> Answer {
        let before = self.lines.len();
        while self.lines.front().is_some_and(|(own, _)| *own <= number) {
            self.lines.pop_front();
        }
        if self.lines.len() == before {
            return Answer::Nothing;
        }
        (self.stale, self.attempts, self.silence) = (0, 0, 0);
        Answer::Accepted
    }

    /// The machine misses this line, and has all before it.
    pub fn repeat(&mut self, number: u64) -> Answer {
        let accepted = self.accept(number.saturating_sub(1));
        let Some((first, _)) = self.lines.front() else {
            return accepted;
        };
        if *first != number {
            return Answer::Missing;
        }
        if self.stale > 0 {
            self.stale -= 1;
            return Answer::Nothing;
        }
        self.attempts += 1;
        self.stale = self.lines.len() - 1;
        self.silence = 0;
        Answer::Again(self.lines.iter().map(|(_, line)| line.as_str()).collect())
    }

    /// Time passes. If the last line or its answer was lost, nothing else would ever happen. A
    /// machine that has the line already answers with the number that it misses.
    pub fn wait(&mut self) -> Option<&str> {
        let (_, line) = self.lines.front()?;
        self.silence += 1;
        if self.silence < PATIENCE {
            return None;
        }
        (self.silence, self.stale) = (0, 0);
        Some(line)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    fn filled() -> Window {
        let mut window = Window::new(4);
        for number in 1..=4 {
            window.push(number, format!("{number};"));
        }
        assert!(window.is_full());
        window
    }

    #[test]
    fn answers_count_for_all_lines_before() {
        let mut window = filled();
        assert_eq!(window.accept(3), Answer::Accepted);
        assert_eq!(window.accept(2), Answer::Nothing);
        assert_eq!(window.len(), 1);
    }

    #[test]
    fn lines_after_a_damaged_one_are_sent_again_once() {
        let mut window = filled();
        // Line 2 was damaged, so 3 and 4 are refused with the same answer.
        assert_eq!(window.repeat(2), Answer::Again("2;3;4;".to_owned()));
        assert_eq!(window.repeat(2), Answer::Nothing);
        assert_eq!(window.repeat(2), Answer::Nothing);
        // Then it is damaged once more.
        assert_eq!(window.repeat(2), Answer::Again("2;3;4;".to_owned()));
        assert_eq!(window.attempts(), 2);
        assert_eq!(window.accept(2), Answer::Accepted);
        // And another one.
        assert_eq!(window.repeat(4), Answer::Again("4;".to_owned()));
        assert_eq!(window.attempts(), 1);
        assert_eq!(window.repeat(5), Answer::Accepted);
        assert_eq!(window.len(), 0);
        assert_eq!(filled().repeat(0), Answer::Missing);
    }

    #[test]
    fn a_lost_answer_is_noticed() {
        let mut window = filled();
        for _ in 1..PATIENCE {
            assert_eq!(window.wait(), None);
        }
        assert_eq!(window.wait(), Some("1;"));
        assert_eq!(Window::new(8).wait(), None);
    }
}

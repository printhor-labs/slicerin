//! The languages of the interface.
//!
//! All texts of the program are in English, also those of the engine. They are translated where
//! they are drawn, with [`tr`]. A translation is a list of pairs, such as `("{} photos", "{}
//! fotos")`: what stands in the place of each `{}` is kept, and translated too if it is a text of
//! the program. So the crates below know nothing about languages, and an AI client always reads the
//! same texts.

mod es;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

/// A language of the interface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    /// That of the texts in the code.
    #[default]
    English,
    /// Spanish.
    Spanish,
}

/// What replaces a text with gaps.
struct Pattern {
    /// The pieces of the English text between its gaps.
    pieces: Vec<&'static str>,
    translation: &'static str,
}

/// The translations into one language.
#[derive(Default)]
struct Dictionary {
    whole: HashMap<&'static str, &'static str>,
    /// Those with more letters go first, because they are more specific.
    patterns: Vec<Pattern>,
    /// What was translated before. The interface asks for the same texts in every frame.
    known: HashMap<String, String>,
}

/// The most texts that are remembered. Those with numbers change all the time.
const MOST_KNOWN: usize = 2000;

/// The fewest letters of a pattern for a text that is part of another. The names of files must
/// not be taken for a text such as `of {}`.
const FEWEST_LETTERS: usize = 10;

thread_local! {
    static CURRENT: Cell<Language> = const { Cell::new(Language::English) };
    static SPANISH: RefCell<Dictionary> = RefCell::new(Dictionary::new(es::TEXTS));
}

impl Language {
    /// All languages.
    pub const ALL: [Self; 2] = [Self::English, Self::Spanish];

    /// Its code of two letters (ISO 639-1).
    pub fn code(self) -> &'static str {
        match self {
            Self::English => "en",
            Self::Spanish => "es",
        }
    }

    /// Its name in the language itself.
    pub fn name(self) -> &'static str {
        match self {
            Self::English => "English",
            Self::Spanish => "Español",
        }
    }

    /// The language of a tag such as `es`, `es-MX` or `es_ES.UTF-8`, if there is a translation.
    pub fn from_tag(tag: &str) -> Option<Self> {
        let code = tag.split(['-', '_', '.']).next()?;
        let mut all = Self::ALL.into_iter();
        all.find(|language| language.code().eq_ignore_ascii_case(code))
    }

    /// The language that the interface uses now.
    pub fn current() -> Self {
        CURRENT.get()
    }

    /// Uses this language from now on, in this thread.
    pub fn select(self) {
        CURRENT.set(self);
    }
}

/// A text of the program in the language of the user. It stays in English if it has no translation.
pub fn tr(text: &str) -> String {
    match Language::current() {
        Language::English => text.to_owned(),
        Language::Spanish => SPANISH.with_borrow_mut(|spanish| spanish.translate(text)),
    }
}

impl Dictionary {
    fn new(texts: &[(&'static str, &'static str)]) -> Self {
        let mut dictionary = Self::default();
        for &(text, translation) in texts {
            if text.contains("{}") {
                let pieces = text.split("{}").collect();
                let pattern = Pattern {
                    pieces,
                    translation,
                };
                dictionary.patterns.push(pattern);
            } else {
                dictionary.whole.insert(text, translation);
            }
        }
        let patterns = &mut dictionary.patterns;
        patterns.sort_by_key(|pattern| std::cmp::Reverse(pattern.letters()));
        dictionary
    }

    fn translate(&mut self, text: &str) -> String {
        if let Some(known) = self.known.get(text) {
            return known.clone();
        }
        let translated = self.find(text, 0).unwrap_or_else(|| text.to_owned());
        if self.known.len() >= MOST_KNOWN {
            self.known.clear();
        }
        self.known.insert(text.to_owned(), translated.clone());
        translated
    }

    /// The translation of a text, or of its parts. `fewest` is the least number of letters of a
    /// pattern.
    fn find(&self, text: &str, fewest: usize) -> Option<String> {
        if let Some(translation) = self.whole.get(text) {
            return Some((*translation).to_owned());
        }
        let inside = |text: &str| {
            let found = self.find(text, FEWEST_LETTERS);
            found.unwrap_or_else(|| text.to_owned())
        };
        for pattern in &self.patterns {
            if pattern.letters() < fewest {
                break;
            }
            if let Some(parts) = pattern.read(text) {
                let parts: Vec<_> = parts.into_iter().map(inside).collect();
                return Some(fill(pattern.translation, &parts));
            }
        }
        // Several texts, such as the name of a file and what is wrong with it.
        for separator in ["\n", ": "] {
            if let Some((first, rest)) = text.split_once(separator) {
                let parts = [first, rest].map(|part| self.find(part, FEWEST_LETTERS));
                if parts.iter().any(Option::is_some) {
                    let [first, rest] = [(first, &parts[0]), (rest, &parts[1])]
                        .map(|(text, found)| found.as_deref().unwrap_or(text));
                    return Some(format!("{first}{separator}{rest}"));
                }
            }
        }
        None
    }
}

impl Pattern {
    fn letters(&self) -> usize {
        self.pieces.iter().map(|piece| piece.len()).sum()
    }

    /// What stands in the gaps, if the text has this form.
    fn read<'a>(&self, text: &'a str) -> Option<Vec<&'a str>> {
        let (first, others) = self.pieces.split_first()?;
        let (last, middle) = others.split_last()?;
        let mut rest = text.strip_prefix(first)?.strip_suffix(last)?;
        let mut parts = Vec::with_capacity(others.len());
        for piece in middle {
            let (part, after) = rest.split_once(piece)?;
            if part.contains('\n') {
                return None; // It would go from one text into the next.
            }
            parts.push(part);
            rest = after;
        }
        if rest.contains('\n') && !last.is_empty() {
            return None;
        }
        parts.push(rest);
        Some(parts)
    }
}

/// Fills the gaps in order.
fn fill(translation: &str, parts: &[String]) -> String {
    let mut pieces = translation.split("{}");
    let mut filled = pieces.next().unwrap_or_default().to_owned();
    for (piece, part) in pieces.zip(parts) {
        filled.push_str(part);
        filled.push_str(piece);
    }
    filled
}

#[cfg(test)]
mod tests;

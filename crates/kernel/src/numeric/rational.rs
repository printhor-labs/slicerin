//! Exact fractions.

use std::cmp::Ordering;

use dashu_ratio::Relaxed;

use super::Field;

/// A fraction of two integers without limit of size.
///
/// The library's variant that does not reduce every result to lowest terms is used,
/// because it takes a third to a half of the time in calculations as short as ours.
///
/// # References
///
/// - [Rational number](https://en.wikipedia.org/wiki/Rational_number)
#[derive(Debug, Clone)]
pub(crate) struct Rational(Relaxed);

impl Rational {
    /// Whether it is less than, equal to or greater than zero.
    pub fn sign(&self) -> Ordering {
        self.0.cmp(&Relaxed::ZERO)
    }

    /// The same number in lowest terms.
    pub fn reduced(self) -> Self {
        Self(self.0.canonicalize().relax())
    }

    /// The same number, in lowest terms if it has become long. Without this, each step of a long chain of calculations
    /// may double the number of digits.
    pub fn shortened(self) -> Self {
        /// Bits of a denominator. One calculation with coordinates has some hundred.
        const LONG: usize = 4096;
        if 8 * size_of_val(self.0.denominator().as_words()) > LONG {
            self.reduced()
        } else {
            self
        }
    }

    /// The nearest `f64`.
    pub fn to_f64(&self) -> f64 {
        self.0.to_f64().value()
    }
}

impl Field for Rational {
    fn exactly(value: f64) -> Self {
        Self(Relaxed::try_from(value).expect("coordinates must be finite"))
    }

    fn plus(&self, other: &Self) -> Self {
        Self(&self.0 + &other.0)
    }

    fn minus(&self, other: &Self) -> Self {
        Self(&self.0 - &other.0)
    }

    fn times(&self, other: &Self) -> Self {
        Self(&self.0 * &other.0)
    }

    fn over(&self, other: &Self) -> Self {
        Self(&self.0 / &other.0)
    }
}

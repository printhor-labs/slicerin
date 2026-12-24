//! Formulas that can be evaluated with several kinds of numbers.

/// Numbers with the four operations.
///
/// The operations take references because copying a rational number is expensive.
pub(crate) trait Field: Clone {
    /// The number with exactly this value, which must be finite.
    fn exactly(value: f64) -> Self;
    fn plus(&self, other: &Self) -> Self;
    fn minus(&self, other: &Self) -> Self;
    fn times(&self, other: &Self) -> Self;
    /// The quotient. The divisor must not be zero.
    fn over(&self, other: &Self) -> Self;
}

/// A calculation with `N` inputs and `M` results.
pub(crate) trait Formula<const N: usize, const M: usize>: 'static {
    fn evaluate<F: Field>(inputs: &[F; N]) -> [F; M];
}

//! Lazy exact numbers.

use std::cmp::Ordering;
use std::fmt::{self, Debug};
use std::marker::PhantomData;
use std::ops::{Add, Mul, Neg, Sub};
use std::sync::{Arc, OnceLock};

use super::{Field, Formula, Interval, Rational};

/// Longest chain of pending calculations. Longer ones are evaluated immediately, so
/// that the recursion that evaluates and frees them stays short. Their fractions are
/// reduced, so that they do not grow without need.
const MAX_DEPTH: u32 = 64;

/// A number with an exact value, computed only when it is needed.
///
/// It stores an interval that contains the value, and how it was obtained. Most
/// comparisons only need the interval. The others compute the value as a fraction,
/// once.
///
/// Sums, differences, products and quotients are exact. Roots and trigonometric
/// functions are not available, because their results are generally not fractions.
///
/// A whole geometric construction, such as the point where two lines cross, is one
/// calculation. This needs much less memory than recording each operation.
///
/// ```
/// use slicerin_kernel::Exact;
///
/// let [one, three] = [1.0, 3.0].map(Exact::new);
/// let third = one.divided_by(&three).unwrap();
/// assert!(&third * &three == one);
/// assert!(Exact::new(0.1) + Exact::new(0.2) != Exact::new(0.3));
/// ```
///
/// The last line holds because `0.1`, `0.2` and `0.3` are not exact in binary.
///
/// # References
///
/// - S. Pion and A. Fabri (2011), *A generic lazy evaluation scheme for exact
///   geometric computations*,
///   [doi:10.1016/j.scico.2010.09.003](https://doi.org/10.1016/j.scico.2010.09.003)
#[derive(Clone)]
pub struct Exact(Repr);

#[derive(Clone)]
enum Repr {
    Float(f64),
    /// One of the results of a calculation.
    Pending {
        interval: Interval,
        source: Arc<dyn Calculation>,
        index: usize,
    },
}

/// Something that can compute exact values when asked.
trait Calculation: Send + Sync {
    fn value(&self, index: usize) -> &Rational;
    /// Number of calculations that depend on each other, this one included.
    fn depth(&self) -> u32;
}

struct Lazy<T, const N: usize, const M: usize> {
    inputs: [Exact; N],
    values: OnceLock<[Rational; M]>,
    depth: u32,
    formula: PhantomData<fn() -> T>,
}

impl<T: Formula<N, M>, const N: usize, const M: usize> Calculation for Lazy<T, N, M> {
    fn value(&self, index: usize) -> &Rational {
        let compute =
            || T::evaluate(&self.inputs.each_ref().map(Exact::rational)).map(Rational::shortened);
        &self.values.get_or_init(compute)[index]
    }

    fn depth(&self) -> u32 {
        self.depth
    }
}

/// Values that are already known.
struct Known<const M: usize>([Rational; M]);

impl<const M: usize> Calculation for Known<M> {
    fn value(&self, index: usize) -> &Rational {
        &self.0[index]
    }

    fn depth(&self) -> u32 {
        0
    }
}

impl Exact {
    /// The number with exactly the value of `value`.
    ///
    /// Panics if it is NaN or infinite.
    pub fn new(value: f64) -> Self {
        assert!(value.is_finite(), "{value} is not a number with a value");
        Self(Repr::Float(value))
    }

    /// The results of a formula. Its divisors must not be zero.
    pub(crate) fn calculate<T: Formula<N, M>, const N: usize, const M: usize>(
        inputs: [Self; N],
    ) -> [Self; M] {
        let intervals = T::evaluate(&inputs.each_ref().map(Self::interval));
        if let Some(values) = all_single(&intervals) {
            return values.map(|value| Self(Repr::Float(value)));
        }
        let depth = 1 + inputs.iter().map(Self::depth).max().unwrap_or(0);
        let source: Arc<dyn Calculation> = if depth > MAX_DEPTH {
            let values = T::evaluate(&inputs.each_ref().map(Self::rational));
            Arc::new(Known(values.map(Rational::reduced)))
        } else {
            Arc::new(Lazy::<T, N, M> {
                inputs,
                values: OnceLock::new(),
                depth,
                formula: PhantomData,
            })
        };
        std::array::from_fn(|index| {
            Self(Repr::Pending {
                interval: intervals[index],
                source: Arc::clone(&source),
                index,
            })
        })
    }

    /// The sign of a formula.
    pub(crate) fn sign_of<T: Formula<N, 1>, const N: usize>(inputs: [&Self; N]) -> Ordering {
        let [interval] = T::evaluate(&inputs.map(Self::interval));
        interval.sign().unwrap_or_else(|| {
            let [value] = T::evaluate(&inputs.map(Self::rational));
            value.sign()
        })
    }

    /// An interval that contains the value.
    pub fn interval(&self) -> Interval {
        match &self.0 {
            Repr::Float(value) => Interval::point(*value),
            Repr::Pending { interval, .. } => *interval,
        }
    }

    fn rational(&self) -> Rational {
        match &self.0 {
            Repr::Float(value) => Rational::exactly(*value),
            Repr::Pending { source, index, .. } => source.value(*index).clone(),
        }
    }

    /// The same number, whose interval is at most a few roundings wide if it was wider than `width`.
    ///
    /// This computes the exact value once. It is worth it for a number that is compared many times,
    /// because the comparisons then rarely need fractions.
    pub(crate) fn narrowed(self, width: f64) -> Self {
        // An interval without limits has an infinite width.
        if self.interval().width() <= width {
            return self;
        }
        let value = self.rational().reduced();
        let near = value.to_f64();
        if !near.is_finite() {
            return self;
        }
        if Rational::exactly(near).minus(&value).sign() == Ordering::Equal {
            return Self::new(near);
        }
        Self(Repr::Pending {
            interval: Interval::between(near.next_down(), near.next_up()),
            source: Arc::new(Known([value])),
            index: 0,
        })
    }

    fn depth(&self) -> u32 {
        match &self.0 {
            Repr::Float(_) => 0,
            Repr::Pending { source, .. } => source.depth(),
        }
    }

    /// The nearest `f64`. This may need the exact value, so it is slower than the
    /// middle of the [`interval`](Self::interval).
    pub fn to_f64(&self) -> f64 {
        match &self.0 {
            Repr::Float(value) => *value,
            Repr::Pending { .. } => self.rational().to_f64(),
        }
    }

    /// Whether the value is less than, equal to or greater than zero.
    pub fn sign(&self) -> Ordering {
        let decide = || self.rational().sign();
        self.interval().sign().unwrap_or_else(decide)
    }

    /// The quotient, or `None` if the divisor is zero.
    pub fn divided_by(&self, divisor: &Self) -> Option<Self> {
        if divisor.sign() == Ordering::Equal {
            return None;
        }
        let [quotient] = Self::calculate::<Quotient, 2, 1>([self.clone(), divisor.clone()]);
        Some(quotient)
    }
}

/// The values, if every interval contains only one.
fn all_single<const M: usize>(intervals: &[Interval; M]) -> Option<[f64; M]> {
    let values = intervals.map(Interval::single);
    values
        .iter()
        .all(Option::is_some)
        .then(|| values.map(Option::unwrap_or_default))
}

impl Debug for Exact {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let interval = self.interval();
        match interval.single() {
            Some(value) => write!(f, "{value}"),
            None => write!(f, "[{}, {}]", interval.low(), interval.high()),
        }
    }
}

impl PartialEq for Exact {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Exact {}

impl PartialOrd for Exact {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Exact {
    fn cmp(&self, other: &Self) -> Ordering {
        Self::sign_of::<Difference, 2>([self, other])
    }
}

struct Sum;
struct Difference;
struct Product;
struct Quotient;

impl Formula<2, 1> for Sum {
    fn evaluate<F: Field>([a, b]: &[F; 2]) -> [F; 1] {
        [a.plus(b)]
    }
}

impl Formula<2, 1> for Difference {
    fn evaluate<F: Field>([a, b]: &[F; 2]) -> [F; 1] {
        [a.minus(b)]
    }
}

impl Formula<2, 1> for Product {
    fn evaluate<F: Field>([a, b]: &[F; 2]) -> [F; 1] {
        [a.times(b)]
    }
}

impl Formula<2, 1> for Quotient {
    fn evaluate<F: Field>([a, b]: &[F; 2]) -> [F; 1] {
        [a.over(b)]
    }
}

macro_rules! operator {
    ($Trait:ident, $method:ident, $Formula:ident) => {
        impl $Trait for &Exact {
            type Output = Exact;

            fn $method(self, other: Self) -> Exact {
                let [result] = Exact::calculate::<$Formula, 2, 1>([self.clone(), other.clone()]);
                result
            }
        }

        impl $Trait for Exact {
            type Output = Exact;

            fn $method(self, other: Self) -> Exact {
                let [result] = Exact::calculate::<$Formula, 2, 1>([self, other]);
                result
            }
        }
    };
}

operator!(Add, add, Sum);
operator!(Sub, sub, Difference);
operator!(Mul, mul, Product);

impl Neg for &Exact {
    type Output = Exact;

    fn neg(self) -> Exact {
        &Exact::new(0.0) - self
    }
}

#[cfg(test)]
mod tests {
    use proptest::{collection::vec, prelude::*};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn narrowing_keeps_the_value() {
        let [one, three] = [1.0, 3.0].map(Exact::new);
        let third = one.divided_by(&three).unwrap();
        // The difference is exactly zero, but its interval only says that it is small.
        let nothing = &(&third * &three) - &one;
        assert_eq!(nothing.clone().narrowed(0.0).interval().single(), Some(0.0));
        let narrow = third.clone().narrowed(0.0);
        assert!(narrow == third);
        assert!(narrow.interval().width() <= 4.0 * f64::EPSILON);
    }

    #[test]
    fn thirds_add_up_to_one() {
        let third = Exact::new(1.0).divided_by(&Exact::new(3.0)).unwrap();
        let sum = &(&third + &third) + &third;
        assert!(sum == Exact::new(1.0));
        assert!(third > Exact::new(1.0 / 3.0) || third < Exact::new(1.0 / 3.0));
        assert_eq!(third.to_f64(), 1.0 / 3.0);
        assert!(third.divided_by(&(&sum - &Exact::new(1.0))).is_none());
    }

    #[test]
    fn results_without_rounding_need_no_calculation() {
        let sum = Exact::new(0.5) + Exact::new(0.25);
        assert!(matches!(sum.0, Repr::Float(0.75)));
    }

    #[test]
    fn long_chains_do_not_exhaust_the_stack() {
        let step = Exact::new(1.0).divided_by(&Exact::new(3.0)).unwrap();
        let mut sum = Exact::new(0.0);
        for _ in 0..30_000 {
            sum = &sum + &step;
        }
        assert!(sum == Exact::new(10_000.0));
    }

    #[test]
    fn exact_numbers_can_be_shared_between_threads() {
        fn check<T: Send + Sync>() {}
        check::<Exact>();
    }

    proptest! {
        #[test]
        fn calculations_agree_with_fractions(
            start in -10.0..10.0, steps in vec((0..4, prop_oneof![-4.0..4.0, Just(3.0)]), 0..20),
        ) {
            let mut lazy = Exact::new(start);
            let mut fraction = Rational::exactly(start);
            for (operation, value) in steps {
                let (number, exact) = (Exact::new(value), Rational::exactly(value));
                (lazy, fraction) = match operation {
                    0 => (&lazy + &number, fraction.plus(&exact)),
                    1 => (&lazy - &number, fraction.minus(&exact)),
                    2 => (&lazy * &number, fraction.times(&exact)),
                    _ => match lazy.divided_by(&number) {
                        Some(quotient) => (quotient, fraction.over(&exact)),
                        None => (lazy, fraction),
                    },
                };
            }
            prop_assert_eq!(lazy.sign(), fraction.sign());
            prop_assert_eq!(lazy.to_f64(), fraction.to_f64());
            prop_assert!(lazy.interval().contains(fraction.to_f64())
                || lazy.interval().width() <= fraction.to_f64().abs() * 1e-15);
            prop_assert_eq!((&lazy - &lazy.clone()).sign(), Ordering::Equal);
        }
    }
}

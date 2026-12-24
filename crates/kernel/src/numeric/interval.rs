//! Interval arithmetic.

use std::cmp::Ordering;

use super::Field;

/// All numbers between two bounds, which contain the result of a calculation.
///
/// Every operation rounds its bounds outwards, so an interval always contains the
/// value that exact arithmetic would give. An infinite bound means that nothing is
/// known on that side.
///
/// Processors can round upwards or downwards, but wasm cannot. The nearest number
/// is used instead, moved to its neighbour. The error of sums is computed exactly, so
/// they are only widened if they were rounded. This matters because geometric
/// decisions are difficult when a difference is exactly zero.
///
/// # References
///
/// - [Interval arithmetic](https://en.wikipedia.org/wiki/Interval_arithmetic)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Interval {
    low: f64,
    high: f64,
}

impl Interval {
    /// The interval that contains all numbers.
    pub const ALL: Self = Self {
        low: f64::NEG_INFINITY,
        high: f64::INFINITY,
    };

    const ZERO: Self = Self {
        low: 0.0,
        high: 0.0,
    };

    /// The interval that only contains one number, or everything if it is NaN or
    /// infinite.
    pub fn point(value: f64) -> Self {
        if value.is_finite() {
            Self {
                low: value,
                high: value,
            }
        } else {
            Self::ALL
        }
    }

    /// The lower bound.
    pub fn low(self) -> f64 {
        self.low
    }

    /// The upper bound.
    pub fn high(self) -> f64 {
        self.high
    }

    /// Distance between both bounds, rounded upwards.
    pub fn width(self) -> f64 {
        if self.low == self.high {
            0.0
        } else {
            (self.high - self.low).next_up()
        }
    }

    /// A number in the middle. It is only meaningful if both bounds are finite.
    pub fn midpoint(self) -> f64 {
        f64::midpoint(self.low, self.high)
    }

    /// Whether a number is inside or on a bound.
    pub fn contains(self, value: f64) -> bool {
        self.low <= value && value <= self.high
    }

    /// The only number inside, if there is only one.
    pub fn single(self) -> Option<f64> {
        (self.low == self.high).then_some(self.low)
    }

    /// The sign of all numbers inside, or `None` if they have different signs.
    pub fn sign(self) -> Option<Ordering> {
        self.compare(Self::ZERO)
    }

    /// How all numbers inside compare with all numbers of another interval, or
    /// `None` if that depends on which ones are taken.
    pub fn compare(self, other: Self) -> Option<Ordering> {
        if self.low > other.high {
            Some(Ordering::Greater)
        } else if self.high < other.low {
            Some(Ordering::Less)
        } else if self.low == other.high && self.high == other.low {
            Some(Ordering::Equal)
        } else {
            None
        }
    }

    /// The interval between two bounds in order.
    pub(crate) fn between(low: f64, high: f64) -> Self {
        debug_assert!(low <= high, "{low} is not below {high}");
        Self { low, high }
    }

    /// The smallest interval that contains both.
    pub(crate) fn hull(self, other: Self) -> Self {
        Self {
            low: self.low.min(other.low),
            high: self.high.max(other.high),
        }
    }

    /// The largest absolute value inside.
    pub(crate) fn magnitude(self) -> f64 {
        self.low.abs().max(self.high.abs())
    }

    /// Everything at most `distance` away from the interval.
    pub(crate) fn widened(self, distance: f64) -> Self {
        self.plus(&Self::between(-distance, distance))
    }

    /// The square roots, or `None` unless all numbers inside are positive. IEEE 754
    /// rounds roots correctly, so the neighbours of the result contain them.
    ///
    /// # References
    ///
    /// - [Square root](https://en.wikipedia.org/wiki/Square_root)
    /// - [IEEE 754](https://en.wikipedia.org/wiki/IEEE_754)
    pub(crate) fn positive_sqrt(self) -> Option<Self> {
        (self.low > 0.0).then(|| Self {
            low: self.low.sqrt().next_down(),
            high: self.high.sqrt().next_up(),
        })
    }

    fn negated(self) -> Self {
        Self {
            low: -self.high,
            high: -self.low,
        }
    }
}

/// Bounds of `a + b`: the rounded sum, moved to its neighbour if its exact error has
/// that sign.
///
/// # References
///
/// - [2Sum](https://en.wikipedia.org/wiki/2Sum)
fn sum_bounds(a: f64, b: f64) -> (f64, f64) {
    let sum = a + b;
    let b_part = sum - a;
    let error = (a - (sum - b_part)) + (b - b_part);
    if error == 0.0 {
        (sum, sum)
    } else if error > 0.0 {
        (sum, sum.next_up())
    } else if error < 0.0 {
        (sum.next_down(), sum)
    } else if sum.is_nan() {
        (f64::NEG_INFINITY, f64::INFINITY)
    } else {
        (sum.next_down(), sum.next_up()) // The sum overflows.
    }
}

/// Bounds of `a b`. Zero times a bound without limit is zero, because the numbers
/// inside an interval are finite.
fn product_bounds(a: f64, b: f64) -> (f64, f64) {
    if a == 0.0 || b == 0.0 {
        return (0.0, 0.0);
    }
    let product = a * b;
    (product.next_down(), product.next_up())
}

/// Bounds of `a / b`, where `b` is not zero.
fn quotient_bounds(a: f64, b: f64) -> (f64, f64) {
    if a == 0.0 || b.is_infinite() && a.is_finite() {
        return (0.0, 0.0);
    }
    let quotient = a / b;
    if quotient.is_nan() {
        return (f64::NEG_INFINITY, f64::INFINITY);
    }
    (quotient.next_down(), quotient.next_up())
}

/// The smallest interval with the results for all combinations of bounds.
fn hull(results: [(f64, f64); 4]) -> Interval {
    let [first, rest @ ..] = results;
    let (low, high) = rest.iter().fold(first, |(low, high), result| {
        (low.min(result.0), high.max(result.1))
    });
    Interval { low, high }
}

impl Field for Interval {
    fn exactly(value: f64) -> Self {
        Self::point(value)
    }

    fn plus(&self, other: &Self) -> Self {
        Self {
            low: sum_bounds(self.low, other.low).0,
            high: sum_bounds(self.high, other.high).1,
        }
    }

    fn minus(&self, other: &Self) -> Self {
        self.plus(&other.negated())
    }

    fn times(&self, other: &Self) -> Self {
        if self.low == self.high && other.low == other.high {
            let (low, high) = product_bounds(self.low, other.low);
            return Self { low, high };
        }
        // Where the signs are known, two of the four products are enough.
        if self.low >= 0.0 && other.low >= 0.0 {
            return Self {
                low: product_bounds(self.low, other.low).0,
                high: product_bounds(self.high, other.high).1,
            };
        }
        for (factor, other) in [(self, other), (other, self)] {
            if factor.low == factor.high && factor.low > 0.0 {
                return Self {
                    low: product_bounds(factor.low, other.low).0,
                    high: product_bounds(factor.low, other.high).1,
                };
            }
        }
        hull([
            product_bounds(self.low, other.low),
            product_bounds(self.low, other.high),
            product_bounds(self.high, other.low),
            product_bounds(self.high, other.high),
        ])
    }

    fn over(&self, other: &Self) -> Self {
        if other.contains(0.0) {
            return Self::ALL;
        }
        hull([
            quotient_bounds(self.low, other.low),
            quotient_bounds(self.low, other.high),
            quotient_bounds(self.high, other.low),
            quotient_bounds(self.high, other.high),
        ])
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::numeric::Rational;

    /// An interval and an exact number inside it.
    fn enclosed() -> impl Strategy<Value = (Interval, Rational)> {
        let number = prop_oneof![
            Just(0.0),
            -10.0..10.0,
            (-1.0..1.0, -320..300_i32).prop_map(|(m, e)| m * libm::pow(10.0, f64::from(e))),
        ];
        (number.clone(), number, 0.0..=1.0).prop_map(|(a, b, share): (f64, f64, f64)| {
            let interval = Interval {
                low: a.min(b),
                high: a.max(b),
            };
            let [a, b, share] = [a, b, share].map(Rational::exactly);
            (interval, a.plus(&share.times(&b.minus(&a))))
        })
    }

    fn contains(interval: Interval, value: &Rational) -> bool {
        let is_above = interval.low == f64::NEG_INFINITY
            || value.minus(&Rational::exactly(interval.low)).sign() != Ordering::Less;
        let is_below = interval.high == f64::INFINITY
            || value.minus(&Rational::exactly(interval.high)).sign() != Ordering::Greater;
        is_above && is_below
    }

    #[test]
    fn exact_sums_are_not_widened() {
        let [a, b] = [0.1, 0.3].map(Interval::point);
        assert_eq!(a.minus(&a), Interval::ZERO);
        assert_eq!(a.minus(&a).sign(), Some(Ordering::Equal));
        assert_eq!(b.minus(&a).sign(), Some(Ordering::Greater));
        let [big, small] = [1e16, 1.0].map(Interval::point);
        assert!(big.plus(&small).width() > 0.0);
    }

    #[test]
    fn overflow_and_division_by_zero_lose_information_but_stay_correct() {
        let huge = Interval::point(1e300);
        let product = huge.times(&huge);
        assert_eq!((product.low(), product.high()), (f64::MAX, f64::INFINITY));
        assert_eq!(product.minus(&product), Interval::ALL);
        let one = Interval::point(1.0);
        assert_eq!(one.over(&Interval::ZERO), Interval::ALL);
        assert_eq!(Interval::ALL.times(&Interval::ZERO), Interval::ZERO);
        assert_eq!(Interval::ALL.sign(), None);
        assert_eq!(Interval::point(f64::NAN), Interval::ALL);
    }

    proptest! {
        #[test]
        fn results_contain_the_exact_value(a in enclosed(), b in enclosed()) {
            prop_assert!(contains(a.0.plus(&b.0), &a.1.plus(&b.1)));
            prop_assert!(contains(a.0.minus(&b.0), &a.1.minus(&b.1)));
            prop_assert!(contains(a.0.times(&b.0), &a.1.times(&b.1)));
            if b.1.sign() != Ordering::Equal {
                prop_assert!(contains(a.0.over(&b.0), &a.1.over(&b.1)));
            }
        }
    }
}

//! Polynomials whose range is easy to bound.

use super::{Field, Interval};

/// A polynomial over `[0, 1]` with coefficients in the Bernstein basis:
/// `p(u) = Σ cᵢ C(n, i) uⁱ (1-u)ⁿ⁻ⁱ`.
///
/// The basis functions are positive and add up to one, so the values are between the
/// smallest and the largest coefficient. The coefficients are intervals that contain
/// the exact ones, which makes that bound a proof. It is much tighter than evaluating
/// a formula with an interval, because terms that cancel do so in the coefficients.
///
/// # References
///
/// - [Bernstein polynomial](https://en.wikipedia.org/wiki/Bernstein_polynomial)
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Bernstein(Vec<Interval>);

impl Bernstein {
    /// The polynomial with these coefficients, at least one.
    pub fn new(coefficients: Vec<Interval>) -> Self {
        assert!(!coefficients.is_empty(), "a polynomial has coefficients");
        Self(coefficients)
    }

    pub fn coefficients(&self) -> &[Interval] {
        &self.0
    }

    fn degree(&self) -> usize {
        self.0.len() - 1
    }

    /// An interval that contains all values over `[0, 1]`.
    pub fn range(&self) -> Interval {
        let [first, rest @ ..] = &self.0[..] else {
            return Interval::ALL;
        };
        rest.iter().fold(*first, |range, &c| range.hull(c))
    }

    /// The sum. The polynomial of lower degree is written with the higher one.
    pub fn plus(&self, other: &Self) -> Self {
        self.combine(other, Interval::plus)
    }

    /// The difference. The polynomial of lower degree is written with the higher one.
    pub fn minus(&self, other: &Self) -> Self {
        self.combine(other, Interval::minus)
    }

    fn combine(&self, other: &Self, operation: fn(&Interval, &Interval) -> Interval) -> Self {
        let degree = self.degree().max(other.degree());
        let (a, b) = (self.elevated(degree), other.elevated(degree));
        Self(a.0.iter().zip(&b.0).map(|(a, b)| operation(a, b)).collect())
    }

    /// The same polynomial with the coefficients of a higher degree: its product
    /// with the constant one.
    fn elevated(&self, degree: usize) -> Self {
        if degree == self.degree() {
            return self.clone();
        }
        let ones = vec![Interval::exactly(1.0); degree - self.degree() + 1];
        self.times(&Self(ones))
    }

    /// The product: `cₖ C(m+n, k) = Σ aᵢ C(m, i) bₖ₋ᵢ C(n, k-i)`.
    pub fn times(&self, other: &Self) -> Self {
        let scaled = |polynomial: &Self| -> Vec<Interval> {
            let factors = binomials(polynomial.degree());
            let pairs = polynomial.0.iter().zip(&factors);
            pairs.map(|(c, factor)| c.times(factor)).collect()
        };
        let (a, b) = (scaled(self), scaled(other));
        let mut sums = vec![Interval::exactly(0.0); a.len() + b.len() - 1];
        for (i, a) in a.iter().enumerate() {
            for (j, b) in b.iter().enumerate() {
                sums[i + j] = sums[i + j].plus(&a.times(b));
            }
        }
        let factors = binomials(sums.len() - 1);
        let pairs = sums.iter().zip(&factors);
        Self(pairs.map(|(sum, factor)| sum.over(factor)).collect())
    }

    pub fn scaled(&self, factor: Interval) -> Self {
        Self(self.0.iter().map(|c| c.times(&factor)).collect())
    }

    /// The derivative, with the coefficients `n (cᵢ₊₁ - cᵢ)`.
    pub fn derivative(&self) -> Self {
        if self.degree() == 0 {
            return Self(vec![Interval::exactly(0.0)]);
        }
        let degree = Interval::exactly(self.degree() as f64);
        let pairs = self.0.windows(2);
        Self(pairs.map(|p| p[1].minus(&p[0]).times(&degree)).collect())
    }

    /// The quotient by `u`, if the polynomial is exactly zero at the start.
    pub fn without_root_at_start(&self) -> Option<Self> {
        let n = self.degree();
        if n == 0 || self.0[0] != Interval::exactly(0.0) {
            return None;
        }
        let share = |i: usize| Interval::exactly(n as f64).over(&Interval::exactly(i as f64));
        Some(Self((1..=n).map(|i| self.0[i].times(&share(i))).collect()))
    }

    /// The same polynomial from the end to the start, `p(1 - u)`.
    pub fn reversed(mut self) -> Self {
        self.0.reverse();
        self
    }
}

/// The first rows of Pascal's triangle, enough for the offsets of cubic curves.
const PASCAL: [[u32; TABLE_SIZE]; TABLE_SIZE] = {
    let mut rows = [[0; TABLE_SIZE]; TABLE_SIZE];
    let mut n = 0;
    while n < TABLE_SIZE {
        rows[n][0] = 1;
        let mut k = 1;
        while k <= n {
            rows[n][k] = rows[n - 1][k - 1] + rows[n - 1][k];
            k += 1;
        }
        n += 1;
    }
    rows
};

const TABLE_SIZE: usize = 13;

/// The binomial coefficients `C(n, 0)` to `C(n, n)`, by Pascal's rule. The sums are
/// exact while they fit in an `f64`, and contain the exact value beyond that.
///
/// # References
///
/// - [Pascal's rule](https://en.wikipedia.org/wiki/Pascal%27s_rule)
fn binomials(n: usize) -> Vec<Interval> {
    if let Some(row) = PASCAL.get(n) {
        let row = row[..=n].iter();
        return row.map(|&c| Interval::exactly(f64::from(c))).collect();
    }
    let mut row = vec![Interval::exactly(1.0); n + 1];
    for size in 2..=n {
        for k in (1..size).rev() {
            row[k] = row[k].plus(&row[k - 1]);
        }
    }
    row
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::super::Rational;
    use super::*;

    fn polynomial(coefficients: &[f64]) -> Bernstein {
        Bernstein::new(coefficients.iter().map(|&c| Interval::point(c)).collect())
    }

    /// The exact value, by de Casteljau's algorithm.
    fn value(coefficients: &[f64], u: f64) -> Rational {
        let mut row: Vec<_> = coefficients.iter().map(|&c| Rational::exactly(c)).collect();
        let u = Rational::exactly(u);
        while row.len() > 1 {
            let pairs = row.windows(2);
            row = pairs
                .map(|p| p[0].plus(&p[1].minus(&p[0]).times(&u)))
                .collect();
        }
        row.remove(0)
    }

    /// Whether a value is in the range, which has to be proven for the exact one.
    fn contains(range: Interval, value: &Rational) -> bool {
        let low = value.minus(&Rational::exactly(range.low()));
        let high = Rational::exactly(range.high()).minus(value);
        low.sign().is_ge() && high.sign().is_ge()
    }

    #[test]
    fn binomials_are_exact() {
        let row: Vec<_> = binomials(6).iter().map(|b| b.single().unwrap()).collect();
        assert_eq!(row, [1.0, 6.0, 15.0, 20.0, 15.0, 6.0, 1.0]);
        assert_eq!(binomials(0).len(), 1);
        // Beyond the table: the sum of a row is 2ⁿ.
        for n in [TABLE_SIZE - 1, TABLE_SIZE, 20] {
            let sum: f64 = binomials(n).iter().map(|b| b.single().unwrap()).sum();
            assert_eq!(sum, f64::from(1 << n));
        }
    }

    #[test]
    fn a_root_at_an_end_is_removed() {
        // u (1 + u) = u + u², so the quotient is 1 + u.
        let quotient = polynomial(&[0.0, 0.5, 2.0]).without_root_at_start();
        let range = quotient.unwrap().range();
        assert!(range.contains(1.0) && range.contains(2.0) && range.width() < 1.0 + 1e-14);
        assert_eq!(polynomial(&[1e-300, 1.0]).without_root_at_start(), None);
    }

    proptest! {
        #[test]
        fn ranges_contain_the_exact_values(
            a in prop::collection::vec(-10.0..10.0, 1..6),
            b in prop::collection::vec(-10.0..10.0, 1..6),
            u in 0.0..1.0,
        ) {
            let (p, q) = (polynomial(&a), polynomial(&b));
            let (x, y) = (value(&a, u), value(&b, u));
            prop_assert!(contains(p.range(), &x));
            prop_assert!(contains(p.plus(&q).range(), &x.plus(&y)));
            prop_assert!(contains(p.minus(&q).range(), &x.minus(&y)));
            prop_assert!(contains(p.times(&q).range(), &x.times(&y)));
        }

        #[test]
        fn a_product_minus_itself_is_almost_zero(
            a in prop::collection::vec(-10.0..10.0, 1..6),
            b in prop::collection::vec(-10.0..10.0, 1..6),
        ) {
            let (p, q) = (polynomial(&a), polynomial(&b));
            let range = p.times(&q).minus(&q.times(&p)).range();
            prop_assert!(range.contains(0.0) && range.magnitude() < 1e-10);
        }
    }
}

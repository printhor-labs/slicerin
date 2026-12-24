//! Numerical robustness layer: decisions that do not depend on rounding.
//!
//! It works with plain numbers and knows nothing about geometry.
//!
//! A [`Formula`] is written once and evaluated with two kinds of numbers. An
//! [`Interval`] is fast and contains the true value. If it does not settle a
//! decision, a [`Rational`] gives the exact value. [`Exact`] applies the same idea to
//! numbers that are kept.
//!
//! # References
//!
//! - C. K. Yap (1997), *Towards exact geometric computation*,
//!   [doi:10.1016/0925-7721(95)00040-2](https://doi.org/10.1016/0925-7721(95)00040-2)
//! - H. Brönnimann, C. Burnikel and S. Pion (2001), *Interval arithmetic yields
//!   efficient dynamic filters for computational geometry*,
//!   [doi:10.1016/S0166-218X(00)00231-6](https://doi.org/10.1016/S0166-218X(00)00231-6)

mod bernstein;
mod exact;
mod field;
mod interval;
mod predicates;
mod rational;

pub(crate) use bernstein::Bernstein;
pub use exact::Exact;
pub(crate) use field::{Field, Formula};
pub use interval::Interval;
pub use predicates::Orientation;
pub(crate) use predicates::{orientation_2d, orientation_3d};
pub(crate) use rational::Rational;

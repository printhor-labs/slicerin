//! Accepted geometric error.

use thiserror::Error;

/// The largest geometric errors that each kind of approximation may introduce,
/// in millimetres.
///
/// One value travels explicitly through the whole pipeline; there are no global
/// epsilons. The defaults suit ordinary parts:
///
/// ```
/// use slicerin_kernel::Tolerance;
///
/// let coarse = Tolerance { output: 0.05, ..Tolerance::default() };
/// assert!(coarse.validate().is_ok());
/// ```
///
/// # References
///
/// - [Approximation error](https://en.wikipedia.org/wiki/Approximation_error)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tolerance {
    /// Step of the grid to which region booleans move the ends of the input, so that
    /// ends that should coincide do. Crossings are not rounded to it.
    pub grid: f64,
    /// Distance between a curve and its chords when resolving topology.
    pub chord: f64,
    /// Error of curve fitting and of approximate offsets.
    pub fit: f64,
    /// Error of lowering curves to what the machine accepts.
    pub output: f64,
}

impl Default for Tolerance {
    /// A 1 nm grid, 1 µm chords, and 10 µm for fitting and output.
    fn default() -> Self {
        Self {
            grid: 1e-6,
            chord: 1e-3,
            fit: 1e-2,
            output: 1e-2,
        }
    }
}

impl Tolerance {
    /// Checks that every value is positive and finite, and that the grid is finer
    /// than the chords it has to represent.
    pub fn validate(&self) -> Result<(), InvalidTolerance> {
        let values = [
            ("grid", self.grid),
            ("chord", self.chord),
            ("fit", self.fit),
            ("output", self.output),
        ];
        for (name, value) in values {
            if !(value.is_finite() && value > 0.0) {
                return Err(InvalidTolerance::NotPositive { name, value });
            }
        }
        if self.grid >= self.chord {
            return Err(InvalidTolerance::GridTooCoarse {
                grid: self.grid,
                chord: self.chord,
            });
        }
        Ok(())
    }
}

/// Why a [`Tolerance`] cannot be used.
#[derive(Debug, Clone, Copy, PartialEq, Error)]
pub enum InvalidTolerance {
    /// A value is zero, negative or not finite.
    #[error("the {name} tolerance must be positive and finite, but it is {value} mm")]
    NotPositive {
        /// Name of the field.
        name: &'static str,
        /// Its value, in mm.
        value: f64,
    },
    /// The grid cannot represent the chords.
    #[error("the grid ({grid} mm) must be finer than the chord tolerance ({chord} mm)")]
    GridTooCoarse {
        /// The grid step, in mm.
        grid: f64,
        /// The chord tolerance, in mm.
        chord: f64,
    },
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    #[test]
    fn default_is_valid() {
        assert_eq!(Tolerance::default().validate(), Ok(()));
    }

    #[test]
    fn values_must_be_positive_and_finite() {
        for fit in [0.0, -1.0, f64::NAN, f64::INFINITY] {
            let tolerance = Tolerance {
                fit,
                ..Tolerance::default()
            };
            let error = tolerance.validate().unwrap_err();
            assert!(error.to_string().contains("fit"), "{error}");
        }
    }

    #[test]
    fn grid_must_be_finer_than_chords() {
        let tolerance = Tolerance {
            grid: 1e-3,
            ..Tolerance::default()
        };
        let expected = InvalidTolerance::GridTooCoarse {
            grid: 1e-3,
            chord: 1e-3,
        };
        assert_eq!(tolerance.validate(), Err(expected));
    }
}

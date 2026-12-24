//! Dimensions that are calculated from others.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// How deeply calculations and dimensions may depend on each other.
const DEEPEST: usize = 32;

/// The longest calculation, in bytes.
const LONGEST: usize = 500;

/// A number, or a calculation as text such as `"width / 2 - 3"`. It may use the names of the
/// parameters of the recipe, `+ - * /`, parentheses, `pi`, `sqrt(x)`, `sin(x)`, `cos(x)` and
/// `tan(x)` with radians, `min(x, y)` and `max(x, y)`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(untagged)]
pub enum Dimension {
    /// A number.
    Number(f64),
    /// A calculation.
    Calculation(String),
}

impl Default for Dimension {
    fn default() -> Self {
        Self::Number(0.0)
    }
}

impl From<f64> for Dimension {
    fn from(value: f64) -> Self {
        Self::Number(value)
    }
}

/// Why a dimension has no value.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DimensionError {
    /// A name that is neither a parameter nor a function.
    #[error("there is no parameter `{name}`; there is {}", if known.is_empty() { "none".to_owned() } else { known.join(", ") })]
    UnknownName {
        /// The name.
        name: String,
        /// The parameters that exist.
        known: Vec<String>,
    },
    /// The text is not a calculation.
    #[error("`{text}` is not a calculation: {expected} was expected at character {position}")]
    Syntax {
        /// The text.
        text: String,
        /// What was expected.
        expected: &'static str,
        /// Where, counted from one.
        position: usize,
    },
    /// The text is too long, or dimensions depend on themselves.
    #[error("`{0}` is too long, or depends on itself")]
    TooDeep(String),
    /// Such as a division by zero.
    #[error("`{0}` has no finite value")]
    NotFinite(String),
}

/// The values of the parameters of a recipe.
#[derive(Debug, Clone, Default)]
pub(super) struct Values(BTreeMap<String, f64>);

impl Values {
    /// Calculates all parameters, which may use each other in any order.
    pub fn new(parameters: &BTreeMap<String, Dimension>) -> Result<Self, DimensionError> {
        let mut values = Self::default();
        for (name, dimension) in parameters {
            let found = Calculator::evaluate(dimension, parameters, &values, 0)?;
            values.0.insert(name.clone(), found);
        }
        Ok(values)
    }

    /// The value of a dimension.
    pub fn get(&self, dimension: &Dimension) -> Result<f64, DimensionError> {
        Calculator::evaluate(dimension, &BTreeMap::new(), self, 0)
    }
}

/// Whether a parameter can have this name.
pub(super) fn is_name(text: &str) -> bool {
    let mut characters = text.bytes();
    let starts = characters
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_');
    starts && text.len() <= 64 && characters.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// Reads a calculation from left to right and evaluates it at the same time.
///
/// # References
///
/// - [Recursive descent parser](https://en.wikipedia.org/wiki/Recursive_descent_parser)
struct Calculator<'a> {
    text: &'a str,
    position: usize,
    depth: usize,
    parameters: &'a BTreeMap<String, Dimension>,
    values: &'a Values,
}

impl<'a> Calculator<'a> {
    fn evaluate(
        dimension: &Dimension,
        parameters: &BTreeMap<String, Dimension>,
        values: &Values,
        depth: usize,
    ) -> Result<f64, DimensionError> {
        let (value, text) = match dimension {
            Dimension::Number(value) => (*value, value.to_string()),
            Dimension::Calculation(text) => {
                if depth > DEEPEST || text.len() > LONGEST {
                    let text = text.chars().take(40).collect();
                    return Err(DimensionError::TooDeep(text));
                }
                let mut calculator = Calculator {
                    text,
                    position: 0,
                    depth,
                    parameters,
                    values,
                };
                let value = calculator.sum()?;
                if calculator.peek().is_some() {
                    return Err(calculator.expected("an operator or the end"));
                }
                (value, text.clone())
            }
        };
        value
            .is_finite()
            .then_some(value)
            .ok_or(DimensionError::NotFinite(text))
    }

    fn peek(&mut self) -> Option<u8> {
        let rest = &self.text.as_bytes()[self.position..];
        self.position += rest.iter().take_while(|c| c.is_ascii_whitespace()).count();
        self.text.as_bytes().get(self.position).copied()
    }

    fn accept(&mut self, character: u8) -> bool {
        let is_next = self.peek() == Some(character);
        self.position += usize::from(is_next);
        is_next
    }

    fn expected(&self, expected: &'static str) -> DimensionError {
        DimensionError::Syntax {
            text: self.text.to_owned(),
            expected,
            position: self.position + 1,
        }
    }

    fn sum(&mut self) -> Result<f64, DimensionError> {
        let mut value = self.product()?;
        loop {
            if self.accept(b'+') {
                value += self.product()?;
            } else if self.accept(b'-') {
                value -= self.product()?;
            } else {
                return Ok(value);
            }
        }
    }

    fn product(&mut self) -> Result<f64, DimensionError> {
        let mut value = self.factor()?;
        loop {
            if self.accept(b'*') {
                value *= self.factor()?;
            } else if self.accept(b'/') {
                value /= self.factor()?;
            } else {
                return Ok(value);
            }
        }
    }

    fn factor(&mut self) -> Result<f64, DimensionError> {
        self.depth += 1;
        if self.depth > 2 * DEEPEST {
            return Err(DimensionError::TooDeep(
                self.text.chars().take(40).collect(),
            ));
        }
        let value = if self.accept(b'-') {
            -self.factor()?
        } else if self.accept(b'(') {
            let value = self.sum()?;
            self.close()?;
            value
        } else {
            match self.peek() {
                Some(c) if c.is_ascii_digit() || c == b'.' => self.number()?,
                Some(c) if c.is_ascii_alphabetic() || c == b'_' => self.name()?,
                _ => return Err(self.expected("a number or a name")),
            }
        };
        self.depth -= 1;
        Ok(value)
    }

    fn close(&mut self) -> Result<(), DimensionError> {
        let is_closed = self.accept(b')');
        is_closed.then_some(()).ok_or_else(|| self.expected("`)`"))
    }

    fn number(&mut self) -> Result<f64, DimensionError> {
        let rest = &self.text[self.position..];
        let is_part = |c: &u8| c.is_ascii_digit() || *c == b'.';
        let length = rest.bytes().take_while(is_part).count();
        let value = rest[..length].parse();
        let value = value.map_err(|_| self.expected("a number"))?;
        self.position += length;
        Ok(value)
    }

    fn name(&mut self) -> Result<f64, DimensionError> {
        let rest = &self.text[self.position..];
        let is_part = |c: &u8| c.is_ascii_alphanumeric() || *c == b'_';
        let name = &rest[..rest.bytes().take_while(is_part).count()];
        self.position += name.len();
        if let Some(value) = self.values.0.get(name) {
            return Ok(*value);
        }
        if let Some(dimension) = self.parameters.get(name) {
            return Self::evaluate(dimension, self.parameters, self.values, self.depth + 1);
        }
        if name == "pi" {
            return Ok(std::f64::consts::PI);
        }
        let one: Option<fn(f64) -> f64> = match name {
            "sqrt" => Some(f64::sqrt),
            "sin" => Some(libm::sin),
            "cos" => Some(libm::cos),
            "tan" => Some(libm::tan),
            _ => None,
        };
        let two: Option<fn(f64, f64) -> f64> = match name {
            "min" => Some(f64::min),
            "max" => Some(f64::max),
            _ => None,
        };
        if (one.is_some() || two.is_some()) && !self.accept(b'(') {
            return Err(self.expected("`(`"));
        }
        let value = if let Some(function) = one {
            function(self.sum()?)
        } else if let Some(function) = two {
            let first = self.sum()?;
            if !self.accept(b',') {
                return Err(self.expected("`,`"));
            }
            function(first, self.sum()?)
        } else {
            let known = self.parameters.keys().chain(self.values.0.keys());
            let mut known: Vec<String> = known.cloned().collect();
            known.sort();
            known.dedup();
            return Err(DimensionError::UnknownName {
                name: name.to_owned(),
                known,
            });
        };
        self.close()?;
        Ok(value)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    fn value(text: &str) -> Result<f64, DimensionError> {
        let parameters = [
            ("width", Dimension::Number(40.0)),
            ("half", Dimension::Calculation("width / 2".to_owned())),
            ("a", Dimension::Calculation("half + 1".to_owned())),
        ];
        let parameters = parameters.map(|(name, dimension)| (name.to_owned(), dimension));
        Values::new(&parameters.into())?.get(&Dimension::Calculation(text.to_owned()))
    }

    #[test]
    fn calculations_follow_the_usual_order() {
        for (text, expected) in [
            ("2 + 3 * 4", 14.0),
            ("(2+3)*4", 20.0),
            ("10 - 4 - 3", 3.0),
            ("-width / -(1.5 + .5)", 20.0),
            ("a", 21.0),
            ("max(half, 3) + min(1, 2)", 21.0),
            ("sqrt(16) + cos(pi)", 3.0),
        ] {
            assert_eq!(value(text), Ok(expected), "{text}");
        }
    }

    #[test]
    fn mistakes_are_explained() {
        for (text, expected) in [
            (
                "widht / 2",
                "there is no parameter `widht`; there is a, half, width",
            ),
            ("3 +", "a number or a name was expected at character 4"),
            ("3 4", "an operator or the end was expected at character 3"),
            ("max(1)", "`,` was expected"),
            ("1 / 0", "no finite value"),
            ("é", "a number or a name"),
        ] {
            let error = value(text).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
        assert!(matches!(
            value(&"(".repeat(400)),
            Err(DimensionError::TooDeep(_))
        ));
        let circle = [("a", "b"), ("b", "a")];
        let circle = circle.map(|(a, b)| (a.to_owned(), Dimension::Calculation(b.to_owned())));
        assert!(matches!(
            Values::new(&circle.into()),
            Err(DimensionError::TooDeep(_))
        ));
    }
}

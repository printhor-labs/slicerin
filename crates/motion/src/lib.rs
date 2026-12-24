//! Machine motion, whatever process it comes from.
//!
//! A process turns a model into a [`Program`]: curves, and what the tool does along them.
//! Everything after that reads the program without knowing the process. [`verify`] checks
//! it against a [`Machine`], and only a [`Verified`] program can become G-code.
//!
//! Lengths are in millimetres, times in seconds and temperatures in degrees Celsius.

mod clock;
mod program;
mod verify;

pub use clock::{Clock, Instant, Timeline};
pub use program::{Engagement, Event, Heater, Profile, Program, Role, Step, Travel, Work};
pub use verify::{Deposited, Machine, Problem, Statistics, Verified, verify};

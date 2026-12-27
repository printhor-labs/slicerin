//! Machine motion, whatever process it comes from.
//!
//! A process turns a model into a [`Program`]: curves, and what the tool does along them.
//! Everything after that reads the program without knowing the process. [`verify`] checks
//! it against a [`Machine`], and only a [`Verified`] program can become G-code.
//!
//! Lengths are in millimetres, times in seconds and temperatures in degrees Celsius.

mod clock;
mod program;
mod route;
mod verify;

pub use clock::{Clock, Instant, Timeline};
pub use program::{Engagement, Event, Heater, Profile, Program, Role, Step, Tool, Travel, Work};
pub use route::Route;
pub use verify::{Blank, CONTACT, Deposited, Head, Machine, Problem, Statistics, Verified, verify};

/// The examples of the README are tests too.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

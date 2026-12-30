//! Machine motion, whatever process it comes from.
//!
//! A process turns a model into a [`Program`]: curves, and what the tool does along them.
//! Everything after that reads the program without knowing the process. [`verify`] checks
//! it against a [`Machine`], and only a [`Verified`] program can become G-code.
//!
//! Lengths are in millimetres, times in seconds and temperatures in degrees Celsius.

mod clock;
mod leaning;
mod material;
mod nozzle;
mod program;
mod ram;
mod route;
mod verify;

pub use clock::{Clock, Instant, Slew, Timeline};
pub use leaning::{Leaning, RotaryLimits};
pub use material::Material;
pub use nozzle::PrintHead;
pub use program::{
    Counted, Engagement, Event, Heater, Lean, Profile, Program, Role, Step, Tilt, Tool, Travel,
    Turn, TurnedAxes, Work,
};
pub use ram::{Ram, RamRoom};
pub use route::Route;
pub use verify::{
    Blank, CONTACT, Deposited, Head, Machine, Nose, Problem, Statistics, Verified, verify,
    verify_watched,
};

/// The examples of the README are tests too.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct Readme;

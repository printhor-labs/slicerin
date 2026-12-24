//! Spatial acceleration layer: finds the few candidates that may touch.
//!
//! It only discards what is certainly apart. Whether two candidates really touch is
//! decided by the engines, with exact predicates.

mod hierarchy;
mod nearest;
mod weld;

pub(crate) use hierarchy::{overlapping_between, overlapping_pairs};
pub use nearest::{Near, PointTree};
pub(crate) use weld::weld;

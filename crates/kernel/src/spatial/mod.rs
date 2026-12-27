//! Spatial acceleration layer: finds the few candidates that may touch.
//!
//! It only discards what is certainly apart. Whether two candidates really touch is
//! decided by the engines, with exact predicates.

mod hierarchy;
mod nearest;
mod space_tree;
mod weld;

pub(crate) use hierarchy::{BoxTree, overlapping_between, overlapping_pairs};
pub use nearest::{Near, PointTree};
pub(crate) use space_tree::SpaceTree;
pub(crate) use weld::weld;

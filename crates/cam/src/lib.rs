//! Manufacturing strategy that several processes share.
//!
//! The kernel answers geometric questions. This crate decides which ones to ask: for
//! example, at which heights a solid is cut.

pub mod monitor;
pub mod planar;

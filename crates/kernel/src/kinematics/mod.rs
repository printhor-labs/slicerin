//! Kinematics engine: motion in time.
//!
//! Shapes have no speed. This module decides how fast a machine follows them without
//! exceeding its limits, and proves it.

mod speed;
mod stretch;

pub use speed::{Certificate, KinematicsError, Leg, MotionLimits, Phase, SpeedPlan, plan_speed};

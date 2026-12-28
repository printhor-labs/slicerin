//! Kinematics engine: motion in time.
//!
//! Shapes have no speed. This module decides how fast a machine follows them without
//! exceeding its limits, and proves it.

mod joint;
mod rotary;
mod smooth;
mod speed;
mod stretch;

pub use joint::{JointLeg, JointLimits, JointPhase, JointPlan, plan_joints};
pub use rotary::{HeadAxes, RotaryAxis, RotaryTable, TableMotion, TablePosition, TiltingHead};
pub use speed::{Certificate, KinematicsError, Leg, MotionLimits, Phase, SpeedPlan, plan_speed};

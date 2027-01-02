//! Printing with molten filament (FDM): from a solid to a program.
//!
//! [`plan`] cuts the solid into layers and fills each one with beads:
//!
//! 1. Walls follow the outline. Each is an offset of the section.
//! 2. What the layers above or below leave uncovered is filled completely.
//! 3. The rest gets lines with gaps between them.
//! 4. What would hang in the air gets bridges, or supports below it: sheets of lines or branches.
//! 5. The beads are put in order, with the travels between them, and slowed down so that each
//!    layer has time to cool.
//!
//! With [`LayerShape::Conformal`] the layers follow the top of the part instead of being flat. With
//! [`LayerShape::Antialiased`] they stay flat, and only the beads that nothing covers follow it.
//!
//! # References
//!
//! - [Fused filament fabrication](https://en.wikipedia.org/wiki/Fused_filament_fabrication)

mod antialias;
mod bead;
mod bridge;
mod continuous;
mod curved;
mod gyroid;
mod infill;
mod layer;
mod organic;
mod parallel;
mod plan;
mod prime;
mod route;
mod settings;
mod support;
mod surfaces;
mod walls;

pub use layer::LayerPlan;
pub use parallel::run as plan_prepared;
pub use plan::{FdmInput, FdmPart, PlanError, Preparation, plan};
pub use settings::{
    FdmSettings, Firmware, InfillPattern, LayerShape, MachineSettings, MaterialSettings,
    PressureAdvance, PrimeLine, ProcessSettings, Seam, SolidPattern, SupportStyle,
};
pub use slicerin_cam::settings::InvalidSetting;

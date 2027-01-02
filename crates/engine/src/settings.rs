//! The settings of a document: one profile and what each kind of machine needs.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::settings::{Controller, InvalidSetting};
use slicerin_cut::CutSettings;
use slicerin_fdm::{FdmSettings, Firmware, MachineSettings, MaterialSettings, ProcessSettings};
use slicerin_gcode::Protocol;
use slicerin_mill::MillSettings;

/// The kind of machine that the document is prepared for. The settings of the others are kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Profile {
    /// A printer that melts filament. It uses `machine`, `material` and `process`.
    #[default]
    Printer,
    /// A laser that cuts and engraves sheets. It uses `laser`.
    Laser,
    /// A milling machine with three axes. It uses `mill`.
    Mill,
}

impl Profile {
    /// All of them.
    pub const ALL: [Self; 3] = [Self::Printer, Self::Laser, Self::Mill];
}

/// Everything that a job depends on, apart from the objects.
///
/// Values that are missing when it is read get their default. Unknown names are an error.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    /// The kind of machine, which decides what else is used.
    pub profile: Profile,
    /// The printer.
    pub machine: MachineSettings,
    /// The filament.
    pub material: MaterialSettings,
    /// How to print.
    pub process: ProcessSettings,
    /// The laser, its sheet and how to cut.
    pub laser: CutSettings,
    /// The milling machine, its tools, the material and how to mill.
    pub mill: MillSettings,
}

/// The room of a machine, in mm. The origin is at the front left of the bed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WorkSpace {
    /// Along X.
    pub width: f64,
    /// Along Y.
    pub depth: f64,
    /// Above the bed.
    pub height: f64,
}

impl Settings {
    /// What the planner of prints needs.
    pub fn printer(&self) -> FdmSettings {
        FdmSettings {
            machine: self.machine.clone(),
            material: self.material,
            process: self.process,
        }
    }

    /// How to speak with the machine of the current profile by USB. `None` if it cannot be reached
    /// that way.
    pub fn protocol(&self) -> Option<Protocol> {
        let controller = match self.profile {
            Profile::Printer => {
                return match self.machine.firmware {
                    Firmware::Marlin => Some(Protocol::Marlin),
                    Firmware::Klipper => None,
                    Firmware::Printhor => Some(Protocol::Printhor),
                };
            }
            Profile::Laser => self.laser.machine.controller,
            Profile::Mill => self.mill.machine.controller,
        };
        Some(match controller {
            Controller::Grbl => Protocol::Grbl,
            Controller::Printhor => Protocol::Printhor,
        })
    }

    /// The room of the machine of the current profile.
    pub fn work_space(&self) -> WorkSpace {
        /// No sheet for a laser is thicker, in mm.
        const SHEET: f64 = 100.0;
        let [width, depth, height] = match self.profile {
            Profile::Printer => {
                let machine = &self.machine;
                [
                    machine.bed_width_mm,
                    machine.bed_depth_mm,
                    machine.max_height_mm,
                ]
            }
            Profile::Laser => {
                let machine = &self.laser.machine;
                [machine.bed_width_mm, machine.bed_depth_mm, SHEET]
            }
            Profile::Mill => {
                let machine = &self.mill.machine;
                [
                    machine.bed_width_mm,
                    machine.bed_depth_mm,
                    machine.max_height_mm,
                ]
            }
        };
        WorkSpace {
            width,
            depth,
            height,
        }
    }

    /// Checks that all values can be used, and returns those that cannot. Those of other profiles
    /// count too, so that changing the profile never fails.
    pub fn validate(&self) -> Result<(), Vec<InvalidSetting>> {
        let checks = [
            self.printer().validate(),
            self.laser.validate(),
            self.mill.validate(),
        ];
        let wrong: Vec<_> = checks
            .into_iter()
            .filter_map(Result::err)
            .flatten()
            .collect();
        if wrong.is_empty() { Ok(()) } else { Err(wrong) }
    }
}

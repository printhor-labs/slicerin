//! Whether the settings are those of the machine, as its firmware tells them.

use serde_json::Value;
use slicerin_fdm::{Firmware, PressureAdvance};
use slicerin_gcode::FirmwareReport;
use slicerin_mill::RotaryAxes;
use thiserror::Error;

use crate::settings::{Profile, Settings};

/// A setting with another value than in the machine.
#[derive(Debug, Clone, PartialEq)]
pub struct Mismatch {
    /// Where the setting is, such as `machine.max_speed_z_mm_s`.
    pub setting: &'static str,
    /// Its value.
    pub current: Value,
    /// That of the machine.
    pub machine: Value,
    /// The command that tells it, or the ability, such as `M203` or `Cap:ARCS`.
    pub source: &'static str,
}

/// Something about the machine that no setting changes.
#[derive(Debug, Clone, Copy, PartialEq, Error)]
pub enum FirmwareNote {
    /// The filament is a volume, and this firmware does not get that.
    #[error(
        "the machine takes filament as a volume (M200 S1), but the G-code has lengths: far too little would come out. Turn it off with M200 S0 and M500"
    )]
    Volumetric,
    /// All speeds are different.
    #[error("the machine changes all speeds to {0} % (M220)")]
    Speed(f64),
    /// The amount of filament is different.
    #[error("the machine changes the amount of filament to {0} % (M221)")]
    Flow(f64),
    /// The machine raises the nozzle when it pulls the filament back.
    #[error(
        "the machine raises the nozzle by {0} mm at each retraction (M207 Z), which the preview does not show"
    )]
    Lift(f64),
    /// There is no mesh of the bed.
    #[error(
        "the G-code before the print uses a mesh of the bed (G29 or M420), but the firmware has none (Cap:AUTOLEVEL)"
    )]
    NoMesh,
    /// Nothing turns the heaters off after a fault.
    #[error(
        "the firmware says that its heaters have no thermal protection (Cap:THERMAL_PROTECTION): a fault can cause a fire"
    )]
    NoProtection,
    /// It may not understand Bézier curves.
    #[error(
        "the firmware does not say whether it understands Bézier curves, G5 (Cap:BEZIERS): try them with a dry run"
    )]
    UnknownBeziers,
    /// Bézier curves are possible.
    #[error("the firmware also understands Bézier curves, G5, which are turned off")]
    UnusedBeziers,
    /// Arcs are possible.
    #[error("the firmware also understands arcs, G2 and G3, which are turned off")]
    UnusedArcs,
    /// The rotary axes are not there.
    #[error(
        "the firmware does not say that it has the rotary axes of the settings (Cap:ROTARY_AXES)"
    )]
    NoRotaryAxes,
}

/// What [`check_firmware`] found.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct FirmwareCheck {
    /// The settings that are different.
    pub mismatches: Vec<Mismatch>,
    /// What else the user should know.
    pub notes: Vec<FirmwareNote>,
}

impl FirmwareCheck {
    /// The settings with the values of the machine.
    pub fn corrected(&self, settings: &Settings) -> Settings {
        let mut settings = settings.clone();
        for mismatch in &self.mismatches {
            if let Some(corrected) = with(&settings, mismatch.setting, &mismatch.machine) {
                settings = corrected;
            }
        }
        settings
    }
}

/// Compares the settings of the current profile with those of the machine (`M503`), and what they use with its abilities
/// (`M115`).
///
/// The slower one of X and Y counts, and a limit of `M204` too. A corner is a speed in the firmware and a distance
/// here. Both are the same for a corner of 90 degrees, where the distance `d` gives the speed `v² = a d s / (1 - s)`
/// with `s = sin(45°)`. In Marlin each axis changes by `v` there, and in Printhor `M205 X` is the change of the whole
/// velocity, `v √2`. Only the estimated time depends on it.
///
/// Machines do not tell the size of their bed nor of their nozzle.
///
/// # References
///
/// - [Junction deviation](https://onehossshay.wordpress.com/2011/09/24/improving_grbl_cornering_algorithm/)
/// - [Marlin: M205](https://marlinfw.org/docs/gcode/M205.html)
pub fn check_firmware(settings: &Settings, report: &FirmwareReport) -> FirmwareCheck {
    let mut finder = Finder {
        settings,
        report,
        found: FirmwareCheck::default(),
    };
    match settings.profile {
        Profile::Printer => finder.printer(),
        Profile::Laser => finder.cutter([
            "laser.machine.max_speed_xy_mm_s",
            "laser.machine.max_speed_z_mm_s",
            "laser.machine.max_acceleration_mm_s2",
            "laser.machine.max_jerk_mm_s3",
            "laser.machine.arcs",
        ]),
        Profile::Mill => {
            finder.cutter([
                "mill.machine.max_speed_xy_mm_s",
                "mill.machine.max_speed_z_mm_s",
                "mill.machine.max_acceleration_mm_s2",
                "mill.machine.max_jerk_mm_s3",
                "mill.machine.arcs",
            ]);
            let needed = match settings.mill.rotary.axes {
                RotaryAxes::None => "",
                RotaryAxes::A => "A",
                RotaryAxes::Ac => "AC",
                RotaryAxes::Bc => "BC",
            };
            let axes = report.ability("ROTARY_AXES").unwrap_or_default();
            if !needed.chars().all(|axis| axes.contains(axis)) {
                finder.found.notes.push(FirmwareNote::NoRotaryAxes);
            }
        }
    }
    finder.found
}

struct Finder<'a> {
    settings: &'a Settings,
    report: &'a FirmwareReport,
    found: FirmwareCheck,
}

impl Finder<'_> {
    /// The smaller value of X and Y.
    fn slower(&self, command: &str) -> Option<f64> {
        let [x, y] = ['X', 'Y'].map(|axis| self.report.value(command, axis));
        Some(x?.min(y?))
    }

    /// The acceleration along X and Y while the tool works.
    fn acceleration(&self) -> Option<f64> {
        let work = self.report.value("M204", 'P');
        // Zero means no other limit.
        let work = work.filter(|limit| *limit > 0.0);
        let axes = self.slower("M201")?;
        Some(work.map_or(axes, |work| work.min(axes)))
    }

    /// Notes a setting if its value is another one, and a possible one.
    fn expect(&mut self, setting: &'static str, source: &'static str, value: Option<f64>) {
        // Firmwares round to two or three decimals.
        self.expect_about(setting, source, value, 0.005);
    }

    fn expect_about(
        &mut self,
        setting: &'static str,
        source: &'static str,
        value: Option<f64>,
        accuracy: f64,
    ) {
        let (Some(value), Some(current)) = (value, self.current(setting)) else {
            return;
        };
        let is_same = current
            .as_f64()
            .is_some_and(|current| (current - value).abs() <= accuracy + 1e-9);
        if !is_same {
            self.note(setting, source, current, value.into());
        }
    }

    fn expect_flag(&mut self, setting: &'static str, source: &'static str, value: bool) {
        if let Some(current) = self.current(setting).filter(|now| *now != value) {
            self.note(setting, source, current, value.into());
        }
    }

    fn note(
        &mut self,
        setting: &'static str,
        source: &'static str,
        current: Value,
        machine: Value,
    ) {
        // A machine may have values that are not possible here, such as an axis without speed.
        let corrected = with(self.settings, setting, &machine);
        let problems = corrected.map(|settings| settings.validate().err().unwrap_or_default());
        if problems.is_some_and(|all| all.iter().all(|problem| problem.name != setting)) {
            self.found.mismatches.push(Mismatch {
                setting,
                current,
                machine,
                source,
            });
        }
    }

    fn current(&self, setting: &str) -> Option<Value> {
        let settings = serde_json::to_value(self.settings).ok()?;
        settings.pointer(&pointer(setting)).cloned()
    }

    fn printer(&mut self) {
        let (report, settings) = (self.report, self.settings);
        let (machine, material) = (&settings.machine, &settings.material);
        let is_printhor = machine.firmware == Firmware::Printhor;
        self.expect("machine.max_speed_xy_mm_s", "M203", self.slower("M203"));
        self.expect(
            "machine.max_speed_z_mm_s",
            "M203",
            report.value("M203", 'Z'),
        );
        let acceleration = self.acceleration();
        self.expect(
            "machine.max_acceleration_xy_mm_s2",
            "M201, M204",
            acceleration,
        );
        self.expect(
            "machine.max_acceleration_z_mm_s2",
            "M201",
            report.value("M201", 'Z'),
        );
        if is_printhor {
            self.expect("machine.max_jerk_xy_mm_s3", "M800", self.slower("M800"));
            self.expect(
                "machine.max_jerk_z_mm_s3",
                "M800",
                report.value("M800", 'Z'),
            );
        }

        let corner = report.value("M205", 'X').filter(|speed| *speed > 0.0);
        let corner = corner.zip(acceleration).map(|(change, acceleration)| {
            let speed = if is_printhor {
                change * std::f64::consts::FRAC_1_SQRT_2
            } else {
                change
            };
            let sine = std::f64::consts::FRAC_1_SQRT_2;
            speed * speed * (1.0 - sine) / (acceleration * sine)
        });
        let corner = report.value("M205", 'J').or(corner);
        let corner = corner.map(|corner| (corner.clamp(1e-4, 1.0) * 1e4).round() / 1e4);
        self.expect_about("machine.corner_deviation_mm", "M205", corner, 0.0005);

        // Without these commands, the values of the settings stay.
        let positive = |value: &f64| *value > 0.0;
        let length = report.value("M207", 'S').filter(positive);
        self.expect("machine.retraction_length_mm", "M207", length);
        let speed = report.value("M207", 'F').filter(positive);
        let fastest = report.value("M203", 'E').filter(positive);
        let speed = speed.map_or(machine.retraction_speed_mm_s, |speed| speed / 60.0);
        let (speed, source) = match fastest {
            Some(fastest) if fastest < speed => (fastest, "M203"),
            _ => (speed, "M207"),
        };
        self.expect("machine.retraction_speed_mm_s", source, Some(speed));

        if machine.firmware_retraction && !report.is_empty() {
            if report.value("M207", 'S').is_none() {
                self.expect_flag("machine.firmware_retraction", "M207", false);
            }
            let lift = report.value("M207", 'Z').filter(positive);
            self.found.notes.extend(lift.map(FirmwareNote::Lift));
        }
        if material.pressure_advance != PressureAdvance::Machine && !report.is_empty() {
            let factor = report.value("M900", 'K');
            if factor.is_none()
                && let Some(current) = self.current("material.pressure_advance")
            {
                // The firmware would refuse the command.
                self.note(
                    "material.pressure_advance",
                    "M900",
                    current,
                    "machine".into(),
                );
            } else if material.pressure_advance == PressureAdvance::On {
                let setting = "material.pressure_advance_factor";
                self.expect_about(setting, "M900", factor, 0.00005);
            }
        }

        self.expect_abilities("machine.arcs", machine.arcs);
        if is_printhor {
            match (machine.bezier_curves, report.has("BEZIERS")) {
                (true, Some(false)) => {
                    self.expect_flag("machine.bezier_curves", "Cap:BEZIERS", false);
                }
                (true, None) => self.found.notes.push(FirmwareNote::UnknownBeziers),
                (false, Some(true)) => self.found.notes.push(FirmwareNote::UnusedBeziers),
                _ => {}
            }
        }
        let is_volumetric = report.value("M200", 'S') == Some(1.0);
        if !is_printhor {
            if is_volumetric {
                self.found.notes.push(FirmwareNote::Volumetric);
            }
        } else if report.has("VOLUMETRIC") == Some(false) {
            self.expect_flag("machine.volumetric_extrusion", "Cap:VOLUMETRIC", false);
        } else if is_volumetric {
            // The other way is no problem, because the G-code turns it on.
            self.expect_flag("machine.volumetric_extrusion", "M200", true);
        }
        let diameter = report.value("M200", 'D').filter(positive);
        self.expect("material.filament_diameter_mm", "M200", diameter);
        let flow = report.value("M200", 'L').filter(positive);
        let flow = flow.filter(|flow| is_volumetric && *flow < material.max_flow_mm3_s);
        self.expect("material.max_flow_mm3_s", "M200", flow);

        let coldest = report.value("M302", 'S');
        let is_cold_allowed = report.value("M302", 'P') == Some(1.0);
        let coldest = coldest
            .filter(|coldest| !is_cold_allowed && *coldest > material.min_nozzle_temperature_c);
        self.expect("material.min_nozzle_temperature_c", "M302", coldest);

        let changed = |command| report.value(command, 'S').filter(|share| *share != 100.0);
        let notes = [
            changed("M220").map(FirmwareNote::Speed),
            changed("M221").map(FirmwareNote::Flow),
            (report.has("AUTOLEVEL") == Some(false) && uses_mesh(&machine.start_gcode))
                .then_some(FirmwareNote::NoMesh),
            (report.has("THERMAL_PROTECTION") == Some(false)).then_some(FirmwareNote::NoProtection),
        ];
        self.found.notes.extend(notes.into_iter().flatten());
    }

    fn expect_abilities(&mut self, arcs: &'static str, is_used: bool) {
        match self.report.has("ARCS") {
            Some(false) => self.expect_flag(arcs, "Cap:ARCS", false),
            Some(true) if !is_used => self.found.notes.push(FirmwareNote::UnusedArcs),
            _ => {}
        }
    }

    /// A laser or a mill. Their settings have one acceleration and one jerk.
    fn cutter(&mut self, [speed, speed_z, acceleration, jerk, arcs]: [&'static str; 5]) {
        self.expect(speed, "M203", self.slower("M203"));
        self.expect(speed_z, "M203", self.report.value("M203", 'Z'));
        self.expect(acceleration, "M201, M204", self.acceleration());
        self.expect(jerk, "M800", self.slower("M800"));
        let is_used = self.current(arcs) == Some(Value::Bool(true));
        self.expect_abilities(arcs, is_used);
        let share = self.report.value("M220", 'S');
        let note = share
            .filter(|share| *share != 100.0)
            .map(FirmwareNote::Speed);
        self.found.notes.extend(note);
    }
}

fn uses_mesh(commands: &str) -> bool {
    commands.lines().any(|line| {
        let code = line.split(';').next().unwrap_or_default();
        matches!(code.split_whitespace().next(), Some("G29" | "M420"))
    })
}

fn pointer(setting: &str) -> String {
    format!("/{}", setting.replace('.', "/"))
}

/// The settings with another value for one of them.
fn with(settings: &Settings, setting: &str, value: &Value) -> Option<Settings> {
    let mut all = serde_json::to_value(settings).ok()?;
    *all.pointer_mut(&pointer(setting))? = value.clone();
    serde_json::from_value(all).ok()
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    fn report(lines: &str) -> FirmwareReport {
        let mut report = FirmwareReport::default();
        for line in lines.lines() {
            report.read(line);
        }
        report
    }

    fn printhor() -> Settings {
        let mut settings = Settings::default();
        settings.machine.firmware = Firmware::Printhor;
        settings
    }

    fn names(check: &FirmwareCheck) -> Vec<&str> {
        let mismatches = check.mismatches.iter();
        mismatches.map(|mismatch| mismatch.setting).collect()
    }

    const MACHINE: &str = "\
        echo:  M203 X180.0 Y170.0 Z12.0 E25.0\n\
        echo:  M201 X3000.0 Y2500.0 Z200.0 E5000.0\n\
        echo:  M204 P1500.0 R1200.0 T0.0\n\
        echo:  M205 X10.0 Y10.0\n\
        echo:  M800 X40000.0 Y30000.0 Z20000.0 E1000.0\n\
        echo:  M220 S100 ; M221 S100\n\
        echo:  M207 S0.8 F2100.0 Z0.0\n\
        echo:  M200 S1 D1.75 L5.00\n\
        echo:  M302 S180.0 P0\n\
        Cap:VOLUMETRIC:1\nCap:ARCS:1\nCap:THERMAL_PROTECTION:1\n";

    #[test]
    fn the_settings_become_those_of_the_machine() {
        let settings = printhor();
        let report = report(MACHINE);
        let check = check_firmware(&settings, &report);
        let corrected = check.corrected(&settings);
        let (machine, material) = (&corrected.machine, &corrected.material);
        assert_eq!(
            [machine.max_speed_xy_mm_s, machine.max_speed_z_mm_s],
            [170.0, 12.0]
        );
        let accelerations = [
            machine.max_acceleration_xy_mm_s2,
            machine.max_acceleration_z_mm_s2,
        ];
        assert_eq!(accelerations, [1500.0, 200.0]);
        assert_eq!(
            [machine.max_jerk_xy_mm_s3, machine.max_jerk_z_mm_s3],
            [30_000.0, 20_000.0]
        );
        // (10 / √2)² · 0.41421 / 1500.
        assert_eq!(machine.corner_deviation_mm, 0.0138);
        // The extruder is slower than the 35 mm/s of its retraction.
        assert_eq!(
            [machine.retraction_length_mm, machine.retraction_speed_mm_s],
            [0.8, 25.0]
        );
        assert!(machine.volumetric_extrusion);
        assert_eq!(material.max_flow_mm3_s, 5.0);
        assert!(corrected.validate().is_ok());
        // Then nothing is different any more.
        let again = check_firmware(&corrected, &report);
        assert_eq!(again.mismatches, []);
    }

    #[test]
    fn a_machine_that_tells_nothing_changes_nothing() {
        for profile in [Profile::Printer, Profile::Laser, Profile::Mill] {
            let settings = Settings {
                profile,
                ..printhor()
            };
            let check = check_firmware(&settings, &FirmwareReport::default());
            assert_eq!(check, FirmwareCheck::default(), "{profile:?}");
        }
    }

    #[test]
    fn impossible_values_are_left_out() {
        let check = check_firmware(&printhor(), &report("M203 X0 Y0 Z7\n"));
        assert_eq!(names(&check), ["machine.max_speed_z_mm_s"]);
    }

    #[test]
    fn what_the_firmware_lacks_is_turned_off() {
        let mut settings = printhor();
        settings.machine.arcs = true;
        settings.machine.bezier_curves = true;
        settings.machine.volumetric_extrusion = true;
        settings.machine.start_gcode = "G28\nG29 ; mesh\n".to_owned();
        let lacks = "Cap:ARCS:0\nCap:BEZIERS:0\nCap:VOLUMETRIC:0\nCap:AUTOLEVEL:0\nCap:THERMAL_PROTECTION:0\n";
        let check = check_firmware(&settings, &report(lacks));
        assert_eq!(
            names(&check),
            [
                "machine.arcs",
                "machine.bezier_curves",
                "machine.volumetric_extrusion"
            ]
        );
        assert_eq!(
            check.notes,
            [FirmwareNote::NoMesh, FirmwareNote::NoProtection]
        );
        let corrected = check.corrected(&settings).machine;
        assert!(!corrected.arcs && !corrected.bezier_curves && !corrected.volumetric_extrusion);
    }

    #[test]
    fn what_no_setting_changes_is_told() {
        let mut settings = printhor();
        (settings.machine.arcs, settings.machine.bezier_curves) = (false, true);
        let text = "M220 S80 ; M221 S95\nCap:ARCS:1\n";
        assert_eq!(
            check_firmware(&settings, &report(text)).notes,
            [
                FirmwareNote::UnusedArcs,
                FirmwareNote::UnknownBeziers,
                FirmwareNote::Speed(80.0),
                FirmwareNote::Flow(95.0)
            ]
        );
        // Marlin keeps the volumes, and its G-code here has lengths.
        settings.machine.firmware = Firmware::Marlin;
        let check = check_firmware(&settings, &report("M200 S1 D1.75\n"));
        assert_eq!(check.notes, [FirmwareNote::Volumetric]);
        // A program of volumes turns them on by itself.
        let mut settings = printhor();
        settings.machine.volumetric_extrusion = true;
        let check = check_firmware(&settings, &report("M200 S0 D1.75\n"));
        assert_eq!(check, FirmwareCheck::default());
    }

    #[test]
    fn what_the_firmware_does_with_the_filament_is_compared() {
        let mut settings = printhor();
        settings.machine.firmware_retraction = true;
        settings.material.pressure_advance = PressureAdvance::On;
        let has = "M207 S0.8 F2100.0 Z0.2\nM900 K0.06\n";
        let check = check_firmware(&settings, &report(has));
        let corrected = check.corrected(&settings);
        assert_eq!(corrected.material.pressure_advance_factor, 0.06);
        assert_eq!(corrected.machine.retraction_length_mm, 0.8);
        assert!(corrected.machine.firmware_retraction);
        assert_eq!(check.notes, [FirmwareNote::Lift(0.2)]);
        // A firmware without both.
        let check = check_firmware(&settings, &report("M83\nM204 P500 T0\n"));
        let corrected = check.corrected(&settings);
        assert!(!corrected.machine.firmware_retraction);
        assert_eq!(corrected.material.advance(), None);
        // Nothing of that matters while they are not used.
        assert_eq!(
            check_firmware(&printhor(), &report("M900 K0.06\n")),
            FirmwareCheck::default()
        );
    }

    #[test]
    fn lasers_and_mills_are_compared_too() {
        for profile in [Profile::Laser, Profile::Mill] {
            let mut settings = Settings {
                profile,
                ..Settings::default()
            };
            settings.mill.rotary.axes = RotaryAxes::Ac;
            let report = report(&format!("{MACHINE}Cap:ROTARY_AXES:BC\n"));
            let check = check_firmware(&settings, &report);
            assert!(check.mismatches.len() >= 3, "{check:?}");
            let corrected = check.corrected(&settings);
            assert!(check_firmware(&corrected, &report).mismatches.is_empty());
            let has_note = check.notes.contains(&FirmwareNote::NoRotaryAxes);
            assert_eq!(has_note, profile == Profile::Mill);
        }
    }
}

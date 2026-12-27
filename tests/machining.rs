//! From a drawing or a model to G-code for a laser and a milling machine, natively and in wasm.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use slicerin_engine::{
    Bytes, ChangeSettings, DiagnosticCode, Filled, FinishPattern, Gcode, ImportModel, LayObject,
    ListObjects, Milled, Moment, OpenJob, PlanObjects, Profile, Removal, Role, SaveJob, Session,
    Settings, WorkOrigin, WriteGcode,
};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

const PLATE: &[u8] = include_bytes!("../fixtures/plate.stl");
const STEP: &[u8] = include_bytes!("../fixtures/step.stl");

/// A plate of 40 × 30 mm with a round hole, a filled square and an open line.
const SIGN: &[u8] =
    br##"<svg xmlns="http://www.w3.org/2000/svg" width="40mm" height="30mm" viewBox="0 0 40 30">
<rect x="0" y="0" width="40" height="30" fill="none" stroke="black"/>
<circle cx="30" cy="15" r="5" fill="none" stroke="black"/>
<rect x="5" y="5" width="10" height="5" fill="#ff0000"/>
<path d="M5 20 H15" fill="none" stroke="black"/>
</svg>"##;

fn session(name: &str, content: &[u8], change: impl Fn(&mut Settings)) -> Session {
    let mut settings = Settings::default();
    change(&mut settings);
    let mut session = Session::default();
    session.run(&ChangeSettings { settings }, &()).unwrap();
    let request = ImportModel {
        name: name.to_owned(),
        content: Bytes(content.to_vec()),
        ..ImportModel::default()
    };
    session.run(&request, &()).unwrap();
    session
}

fn write(session: &mut Session) -> Gcode {
    let planned = session.run(&PlanObjects::default(), &()).unwrap();
    assert_eq!(planned.diagnostics, []);
    let plan = planned.plan;
    session.run(&WriteGcode { plan }, &()).unwrap()
}

/// A word of a line, such as the number after X.
fn word(line: &str, letter: char) -> Option<f64> {
    let line = line.split(';').next()?;
    let mut words = line.split_whitespace();
    words.find_map(|word| word.strip_prefix(letter)?.parse().ok())
}

fn range(gcode: &Gcode, letter: char) -> [f64; 2] {
    // Only cuts, because the head also goes to the origin at the end.
    let moves = gcode.text.lines().filter(|line| {
        let code = line.split(' ').next();
        code.is_some_and(|code| ["G1", "G2", "G3"].contains(&code))
    });
    let values = moves.filter_map(|line| word(line, letter));
    values.fold([f64::MAX, f64::MIN], |[low, high], value| {
        [low.min(value), high.max(value)]
    })
}

fn length(gcode: &Gcode, role: Role) -> f64 {
    let mut deposits = gcode.report.deposits.iter();
    let found = deposits.find(|deposit| deposit.role == role);
    found.map_or(0.0, |deposit| deposit.length_mm)
}

fn laser(settings: &mut Settings) {
    settings.profile = Profile::Laser;
    settings.laser.material.kerf_width_mm = 0.0;
    settings.laser.process.lead_radius_mm = 0.0;
}

fn mill(settings: &mut Settings) {
    settings.profile = Profile::Mill;
    settings.mill.cutter.diameter_mm = 3.0;
}

#[test]
fn a_drawing_is_cut_engraved_and_scored() {
    let circle = 10.0 * std::f64::consts::PI;
    let gcode = write(&mut session("sign.svg", SIGN, laser));
    // All closed lines are cut, and the open one is only drawn.
    assert!((length(&gcode, Role::Cut) - (140.0 + circle + 30.0)).abs() < 0.05);
    assert!((length(&gcode, Role::Score) - 10.0).abs() < 1e-3);
    assert_eq!(length(&gcode, Role::Engrave), 0.0);
    // It is in the middle of the bed.
    let [low, high] = range(&gcode, 'X');
    assert!((low - 180.0).abs() < 0.01 && (high - 220.0).abs() < 0.01);

    let gcode = write(&mut session("sign.svg", SIGN, |settings| {
        laser(settings);
        settings.laser.process.filled = Filled::Engrave;
    }));
    assert!((length(&gcode, Role::Cut) - (140.0 + circle)).abs() < 0.05);
    assert!(length(&gcode, Role::Engrave) > 400.0);
}

/// Compares with a file that was reviewed, as the tests of prints do.
fn check(name: &str, expected: &str, gcode: &Gcode) {
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/golden/");
        std::fs::write(format!("{path}{name}"), &gcode.text).unwrap();
        return;
    }
    // Git may change the ends of the lines.
    assert!(expected.lines().eq(gcode.text.lines()), "{name} changed");
}

#[test]
fn the_text_is_the_same_on_every_platform() {
    let gcode = write(&mut session("sign.svg", SIGN, |settings| {
        settings.profile = Profile::Laser;
        settings.laser.process.filled = Filled::Engrave;
        settings.laser.process.line_spacing_mm = 0.5;
    }));
    check("laser.gcode", include_str!("golden/laser.gcode"), &gcode);
    let gcode = write(&mut session("step.stl", STEP, mill));
    check("mill.gcode", include_str!("golden/mill.gcode"), &gcode);
}

#[test]
fn the_beam_is_off_whenever_the_laser_travels() {
    let gcode = write(&mut session("sign.svg", SIGN, |settings| {
        laser(settings);
        settings.laser.process.filled = Filled::Engrave;
    }));
    let (mut power, mut is_on, mut works) = (0.0, false, 0);
    for line in gcode.text.lines() {
        let code = line.split([' ', ';']).next().unwrap();
        match code {
            "M3" | "M4" => is_on = true,
            "M5" => is_on = false,
            _ => {}
        }
        power = word(line, 'S').unwrap_or(power);
        assert!((0.0..=1000.0).contains(&power), "{line}");
        if code == "G0" {
            assert!(!is_on || power == 0.0, "{line}");
        }
        if ["G1", "G2", "G3"].contains(&code) && is_on && power > 0.0 {
            works += 1;
        }
    }
    assert!(works > 10);
    assert!(!is_on, "the beam stays on");
}

#[test]
fn a_flat_part_is_cut_like_its_drawing() {
    let gcode = write(&mut session("plate.stl", PLATE, |settings| {
        laser(settings);
        settings.laser.process.tabs = 0;
    }));
    let [low, high] = range(&gcode, 'X');
    assert!(high - low > 10.0);
    assert_eq!(gcode.report.filament_mm, 0.0);
}

#[test]
fn a_laser_warns_about_a_part_with_a_step() {
    let mut session = session("step.stl", STEP, laser);
    let planned = session.run(&PlanObjects::default(), &()).unwrap();
    let codes: Vec<_> = planned.diagnostics.iter().map(|found| found.code).collect();
    assert_eq!(codes, [DiagnosticCode::UnevenPart]);
}

#[test]
fn a_part_is_milled_and_the_simulation_measures_it() {
    let mut session = session("step.stl", STEP, mill);
    let gcode = write(&mut session);
    // The part of 12 × 8 × 4.8 mm lies in a block with 10 mm more at each side, and its corner is
    // the origin.
    let block = 32.0 * 28.0 * 4.8;
    let removed = gcode.report.removed_mm3;
    assert!(removed > 300.0 && removed < block, "{removed}");
    let [low, high] = range(&gcode, 'X');
    assert!(low > 0.0 && high < 32.0, "{low} {high}");
    let bottom = range(&gcode, 'Z')[0];
    assert!((-5.01..=-4.8).contains(&bottom), "{bottom}");
    assert!(gcode.text.contains("G0 Z5\n"));
    assert!(gcode.text.contains("M3 S16000"));
    assert!(
        gcode
            .text
            .lines()
            .rev()
            .take(5)
            .any(|line| line.starts_with("M5"))
    );

    // Only the origin of the text changes.
    let mut settings = *session.settings();
    settings.mill.machine.origin = WorkOrigin::StockCenter;
    session.run(&ChangeSettings { settings }, &()).unwrap();
    let other = write(&mut session);
    assert!((range(&other, 'X')[0] - (low - 16.0)).abs() < 0.002);
    assert_eq!(other.report, gcode.report);
}

#[test]
fn a_finish_changes_the_tool() {
    let mut session = session("step.stl", STEP, |settings| {
        mill(settings);
        settings.mill.process.finish = FinishPattern::Parallel;
        settings.mill.process.scallop_mm = 0.05;
    });
    let gcode = write(&mut session);
    assert!(length(&gcode, Role::Finish) > 50.0);
    // Without a changer the machine stops with the spindle off.
    let lines: Vec<_> = gcode.text.lines().collect();
    let stop = lines
        .iter()
        .rposition(|line| line.starts_with("M0"))
        .unwrap();
    let before = lines[..stop].iter().rev();
    let spindle = before
        .clone()
        .find(|line| ["M3", "M5"].iter().any(|code| line.starts_with(code)));
    assert!(spindle.unwrap().starts_with("M5"));
}

#[test]
fn a_job_repeats_the_work_of_every_machine() {
    for (name, content, profile) in [
        ("sign.svg", SIGN, Profile::Laser),
        ("step.stl", STEP, Profile::Mill),
    ] {
        let mut session = session(name, content, |settings| match profile {
            Profile::Mill => mill(settings),
            _ => laser(settings),
        });
        let gcode = write(&mut session);
        let job = session.run(&SaveJob {}, &()).unwrap();
        let mut other = Session::default();
        let files = vec![Bytes(content.to_vec())];
        other.run(&OpenJob { job, files }, &()).unwrap();
        assert_eq!(write(&mut other).text, gcode.text, "{name}");
    }
}

#[test]
fn the_preview_has_the_levels_and_what_remains() {
    let mut session = session("step.stl", STEP, mill);
    let plan = session.run(&PlanObjects::default(), &()).unwrap();
    assert_eq!(plan.profile, Profile::Mill);
    let (_, preview) = session.write_with_preview(plan.plan).unwrap();
    assert_eq!(preview.layers.len(), plan.layers);
    assert!(preview.layers.windows(2).all(|pair| pair[0] <= pair[1]));
    // Nothing is below the bed.
    let milled = preview.milled.unwrap();
    let heights = milled.left().heights().iter().copied();
    let [low, high] = heights.fold([f32::MAX, f32::MIN], |[low, high], z| {
        [low.min(z), high.max(z)]
    });
    assert!(low == 0.0 && (high - 4.8).abs() < 1e-3, "{low} {high}");
}

#[test]
fn the_material_can_be_followed_forward_and_back() {
    let mut session = session("step.stl", STEP, mill);
    let plan = session.run(&PlanObjects::default(), &()).unwrap();
    let (_, preview) = session.write_with_preview(plan.plan).unwrap();
    let milled = preview.milled.as_ref().unwrap();
    // What another thread gets is the same.
    let (numbers, lines) = milled.to_lists();
    assert_eq!(Milled::from_lists(&numbers, &lines).as_ref(), Some(milled));
    assert_eq!(Milled::from_lists(&numbers[..3], &lines), None);

    let go = |removal: &mut Removal, time: f64| {
        let moment = Some(preview.moment_at(time));
        while !removal.go_to(&preview, moment) {}
        removal.heights().to_vec()
    };
    let end = preview.clock.duration();
    let mut removal = Removal::new(&preview).unwrap();
    let start = removal.heights().to_vec();
    assert!(start.iter().all(|height| *height == start[0]));
    let shares = [0.2, 0.5, 0.501, 0.8];
    let forward = shares.map(|share| go(&mut removal, share * end));
    for pair in forward.windows(2) {
        assert!(
            pair[0]
                .iter()
                .zip(&pair[1])
                .all(|(before, after)| after <= before)
        );
        assert!(pair[0] != pair[1]);
    }
    for (share, expected) in shares.into_iter().zip(&forward).rev() {
        assert!(go(&mut removal, share * end) == *expected, "{share}");
    }
    // The simulation of the pieces ends where that of the whole program does.
    let last = preview.moment_after(preview.movements.len());
    let before_last = Moment {
        share: 0.999,
        ..last
    };
    while !removal.go_to(&preview, Some(before_last)) {}
    let left = milled.left().heights().iter();
    let differs = left
        .zip(removal.heights())
        .filter(|(end, now)| (**end - now.max(0.0)).abs() > 0.02);
    assert_eq!(differs.count(), 0);
    assert!(removal.go_to(&preview, None));
    assert_eq!(removal.heights(), milled.left().heights());
}

#[test]
fn the_difference_from_the_part_is_measured() {
    let without_tabs = |settings: &mut Settings| {
        mill(settings);
        settings.mill.process.tabs = 0;
    };
    let good = write(&mut session("step.stl", STEP, without_tabs)).report;
    let good = good.difference.unwrap();
    assert!(
        good.matching_share > 0.98 && good.deepest_cut_mm <= 0.06,
        "{good:?}"
    );
    assert!(
        good.left_mm3 < 5.0 && good.unreachable_mm3 == 0.0,
        "{good:?}"
    );

    // Upside down, 7 × 8 × 2.4 mm below the wide part are out of reach.
    let mut session = session("step.stl", STEP, without_tabs);
    let object = session.run(&ListObjects {}, &()).unwrap().objects[0].object;
    let down = [0.0, 0.0, 1.0];
    session.run(&LayObject { object, down }, &()).unwrap();
    let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
    let report = session.run(&WriteGcode { plan }, &()).unwrap().report;
    let hidden = report.difference.unwrap().unreachable_mm3;
    assert!((hidden - 134.4).abs() < 1.0, "{hidden}");
}

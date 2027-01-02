//! From a drawing or a model to G-code for a laser and a milling machine, natively and in wasm.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use slicerin_engine::{
    Bytes, ChangeSettings, ClearingPattern, Controller, CreateObject, DiagnosticCode, Filled,
    FinishPattern, Gcode, ImportModel, LayObject, ListObjects, Milled, Moment, OpenJob,
    PlanObjects, Point3, Preview, Profile, Remains, Removal, Role, RotaryAxes, RotaryPlace,
    SaveJob, Session, Settings, WorkOrigin, WriteGcode,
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

fn heights_of(removal: &Removal) -> &[f32] {
    match removal.material() {
        Remains::Lines(field) => field.heights(),
        Remains::Field(_) => panic!("the machine does not turn the part"),
    }
}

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

/// Printhor counts power and speed from 0 to 255, has no `G54`, and needs a speed for each travel.
#[test]
fn a_printhor_controller_gets_its_own_commands() {
    let gcode = write(&mut session("sign.svg", SIGN, |settings| {
        laser(settings);
        settings.laser.machine.controller = Controller::Printhor;
        settings.laser.material.cut_power = 1.0;
        settings.laser.material.score_power = 0.4;
    }));
    let lines: Vec<_> = gcode.text.lines().collect();
    assert!(lines[0].contains("for Printhor") && !gcode.text.contains("G54"));
    // The power comes alone, because it does nothing in a movement.
    assert!(lines.contains(&"M4 S255") && lines.contains(&"M4 S102"));
    let mut others = lines.iter().filter(|line| !line.starts_with("M4"));
    assert!(others.all(|line| word(line, 'S').is_none()));
    let travel = lines.iter().find(|line| line.starts_with("G0")).unwrap();
    assert!(word(travel, 'F').is_some());
    assert!(gcode.text.contains("M5\n"));

    let gcode = write(&mut session("step.stl", STEP, |settings| {
        mill(settings);
        settings.mill.machine.controller = Controller::Printhor;
        settings.mill.machine.max_spindle_rpm = 24_000.0;
        settings.mill.cutter.spindle_rpm = 12_000.0;
        settings.mill.machine.spindle_start_s = 2.0;
    }));
    assert!(gcode.text.contains("M3 S128\n"), "{}", &gcode.text[..600]);
    assert!(gcode.text.contains("G4 P2000\n"));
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
    let mut settings = session.settings().clone();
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
        heights_of(removal).to_vec()
    };
    let end = preview.clock.duration();
    let mut removal = Removal::new(&preview).unwrap();
    let start = heights_of(&removal).to_vec();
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
        .zip(heights_of(&removal))
        .filter(|(end, now)| (**end - now.max(0.0)).abs() > 0.02);
    assert_eq!(differs.count(), 0);
    assert!(removal.go_to(&preview, None));
    assert_eq!(heights_of(&removal), milled.left().heights());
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
        good.left_mm3 < 5.0 && good.unreachable_mm3 == Some(0.0),
        "{good:?}"
    );

    // Upside down, 7 × 8 × 2.4 mm below the wide part are out of reach.
    let mut session = session("step.stl", STEP, without_tabs);
    let object = session.run(&ListObjects {}, &()).unwrap().objects[0].object;
    let down = [0.0, 0.0, 1.0];
    session.run(&LayObject { object, down }, &()).unwrap();
    let plan = session.run(&PlanObjects::default(), &()).unwrap().plan;
    let report = session.run(&WriteGcode { plan }, &()).unwrap().report;
    let hidden = report.difference.unwrap().unreachable_mm3.unwrap();
    assert!((hidden - 134.4).abs() < 1.0, "{hidden}");
}

#[test]
fn adaptive_clearing_leaves_the_same_part() {
    let volume = |clearing| {
        let mut session = session("step.stl", STEP, |settings| {
            mill(settings);
            settings.mill.process.clearing = clearing;
        });
        let gcode = write(&mut session);
        assert!(length(&gcode, Role::Rough) > 0.0);
        gcode.report.removed_mm3
    };
    let [rings, adaptive] = [ClearingPattern::Rings, ClearingPattern::Adaptive].map(volume);
    assert!(
        (rings - adaptive).abs() < 0.01 * rings,
        "{rings} {adaptive}"
    );
}

/// A block with a hole across it.
const CROSSED: &str = r#"{ "steps": [
    { "name": "block", "do": { "add": { "shape": { "box": { "size_mm": [40, 30, 24] } } } } },
    { "name": "hole", "do": { "remove": {
        "shape": { "cylinder": { "radius_mm": 5, "height_mm": 80 } },
        "turn": [{ "axis": [1, 0, 0], "angle_rad": "pi / 2" }], "at_mm": [0, 40, 12]
    } } }
] }"#;

#[test]
fn a_part_is_turned_to_mill_its_sides() {
    let mut session = Session::default();
    let mut settings = Settings::default();
    mill(&mut settings);
    settings.mill.cutter.length_mm = 60.0;
    settings.mill.cutter.cutting_length_mm = 40.0;
    settings.mill.cutter.diameter_mm = 6.0;
    settings.mill.machine.max_height_mm = 200.0;
    settings.mill.rotary.axes = RotaryAxes::Ac;
    let change = |session: &mut Session, settings: Settings| {
        session.run(&ChangeSettings { settings }, &()).unwrap();
    };
    change(&mut session, settings.clone());
    let request = format!(r#"{{ "name": "crossed", "recipe": {CROSSED} }}"#);
    let request: CreateObject = serde_json::from_str(&request).unwrap();
    session.run(&request, &()).unwrap();
    let planned = session.run(&PlanObjects::default(), &()).unwrap();
    assert_eq!(planned.diagnostics, []);
    // Each side is a layer.
    assert_eq!(planned.layers, 2);
    let (gcode, preview) = session.write_with_preview(planned.plan).unwrap();
    let turns = gcode.text.lines().filter(|line| line.starts_with("G0 A"));
    assert_eq!(turns.collect::<Vec<_>>(), ["G0 A0 C0", "G0 A90 C180"]);
    assert!(gcode.text.contains("where the rotary axes meet"));
    let difference = gcode.report.difference.unwrap();
    assert!(difference.matching_share > 0.95, "{difference:?}");
    assert_eq!(difference.unreachable_mm3, None);
    // The lines of the second side are where the hole is, and not where the table stood.
    assert!(preview.is_turned() && preview.turned.is_some() && preview.milled.is_none());
    assert_eq!(preview.layers.len(), 2);
    let pieces = preview.pieces.chunks(Preview::STRIDE);
    let second = preview.layers[0]..preview.layers[1];
    let cuts = (0..).zip(pieces).filter(|(piece, numbers)| {
        second.contains(piece) && numbers[Preview::STRIDE - 1] != Preview::TRAVEL as f32
    });
    let mut count = 0;
    for (_, piece) in cuts {
        for point in [&piece[0..3], &piece[3..6]] {
            let from_axis = (point[0] - 150.0).hypot(point[2] - 12.0);
            assert!(from_axis < 2.05, "{point:?}");
            count += 1;
        }
    }
    assert!(count > 20);

    // Printhor will have these axes too. Until then its firmware ignores them, and the program says so.
    settings.mill.machine.controller = Controller::Printhor;
    change(&mut session, settings);
    let planned = session.run(&PlanObjects::default(), &()).unwrap();
    let gcode = session
        .run(&WriteGcode { plan: planned.plan }, &())
        .unwrap();
    assert!(gcode.text.contains("\nG0 A90 C180\n"));
    assert!(
        gcode
            .text
            .contains("Never run it with a firmware without rotary axes")
    );
}

/// A machine with a head that tilts by B, above a table that turns by C or with C in the head too. Follows its
/// G-code with a calculation of its own: the axes carry the pivot, and the tool hangs below it.
fn follow_the_pivot(place: RotaryPlace, recipe: &str, finish: FinishPattern) {
    const PIVOT: f64 = 140.0;
    const LENGTH: f64 = 60.0;
    let mut session = Session::default();
    let mut settings = Settings::default();
    mill(&mut settings);
    let mill = &mut settings.mill;
    mill.cutter.diameter_mm = 6.0;
    (mill.cutter.length_mm, mill.cutter.cutting_length_mm) = (LENGTH, 40.0);
    (mill.finisher.length_mm, mill.finisher.cutting_length_mm) = (LENGTH, 30.0);
    mill.finisher.corner_radius_mm = mill.finisher.diameter_mm / 2.0;
    mill.process.finish = finish;
    mill.process.scallop_mm = 0.1;
    mill.machine.controller = Controller::Printhor;
    mill.machine.bed_width_mm = 900.0;
    mill.machine.bed_depth_mm = 900.0;
    mill.machine.max_height_mm = 700.0;
    mill.rotary.axes = RotaryAxes::Bc;
    mill.rotary.place = place;
    mill.rotary.pivot_mm = PIVOT;
    session.run(&ChangeSettings { settings }, &()).unwrap();
    let request = format!(r#"{{ "name": "part", "recipe": {recipe} }}"#);
    let request: CreateObject = serde_json::from_str(&request).unwrap();
    session.run(&request, &()).unwrap();
    let planned = session.run(&PlanObjects::default(), &()).unwrap();
    let (gcode, preview) = session.write_with_preview(planned.plan).unwrap();
    assert_eq!(preview.layers.len(), planned.layers);
    assert!(gcode.text.contains("; Set the origin on the table"));

    // Where the tip is seen from the work, after each line.
    let mut axes = [0.0_f64; 5];
    let mut tips = vec![[0.0; 3]];
    for line in gcode.text.lines() {
        let code = line.split(';').next().unwrap();
        let command = code.split(' ').next().unwrap();
        // The controller only has arcs in the XY plane.
        assert!(!matches!(command, "G2" | "G3") || axes[3] == 0.0);
        if matches!(command, "G0" | "G1" | "G2" | "G3") {
            for word in code.split_whitespace().skip(1) {
                if let Some(axis) = ["X", "Y", "Z", "B", "C"]
                    .iter()
                    .position(|letter| word.starts_with(letter))
                {
                    axes[axis] = word[1..].parse().unwrap();
                }
            }
        }
        let [x, y, z, b, c] = axes;
        let reach = PIVOT + LENGTH;
        let [(sin_b, cos_b), (sin_c, cos_c)] = [b, c].map(|angle| libm::sincos(angle.to_radians()));
        // The tool points from its tip to the pivot. In the head, C turns what B has tilted.
        let mut way = [sin_b, 0.0, cos_b];
        if place == RotaryPlace::Head {
            way = [sin_b * cos_c, sin_b * sin_c, cos_b];
        }
        let tip = [
            x - reach * way[0],
            y - reach * way[1],
            z + reach - reach * way[2],
        ];
        tips.push(if place == RotaryPlace::Head {
            tip
        } else {
            // The table has turned the work by C.
            let [x, y, z] = tip;
            [x * cos_c + y * sin_c, y * cos_c - x * sin_c, z]
        });
    }
    let mut shift: Option<[f64; 3]> = None;
    let mut tilted = 0;
    for movement in &preview.movements {
        let last = (movement.pieces as usize - 1) * Preview::STRIDE;
        let end = [3, 4, 5].map(|index| f64::from(preview.pieces[last + index]));
        let tip = tips[movement.lines[1] as usize];
        let between = [0, 1, 2].map(|axis| end[axis] - tip[axis]);
        // The scene has its origin elsewhere, but always at the same place.
        let shift = *shift.get_or_insert(between);
        let off = (0..3).map(|axis| (between[axis] - shift[axis]).abs());
        let off = off.fold(0.0, f64::max);
        assert!(off < 0.02, "{off} {movement:?}");
        tilted += 1;
    }
    assert!(tilted > 300, "{tilted}");
}

#[test]
fn a_head_that_tilts_carries_its_pivot_around_the_part() {
    follow_the_pivot(RotaryPlace::HeadAndTable, CROSSED, FinishPattern::None);
    follow_the_pivot(RotaryPlace::Head, CROSSED, FinishPattern::None);
}

const WAIST: &str = "[[0, 0], [12, 0], [12, 5], [8, 9], [12, 13], [12, 16], [0, 16]]";

#[test]
fn a_head_that_tilts_follows_a_waist() {
    let spool = SPOOL.replace("POINTS", WAIST);
    follow_the_pivot(RotaryPlace::HeadAndTable, &spool, FinishPattern::Leaning);
}

#[test]
fn a_head_that_tilts_and_turns_follows_a_waist() {
    let spool = SPOOL.replace("POINTS", WAIST);
    follow_the_pivot(RotaryPlace::Head, &spool, FinishPattern::Leaning);
}

/// Its waist is below an overhang.
const SPOOL: &str = r#"{ "steps": [
    { "name": "body", "do": { "add": { "shape": { "revolution": { "outline": { "polygon": { "points_mm": POINTS } } } } } } }
] }"#;

#[test]
fn a_waist_is_finished_while_all_axes_move() {
    let mut session = Session::default();
    let mut settings = Settings::default();
    mill(&mut settings);
    settings.mill.cutter.diameter_mm = 6.0;
    settings.mill.machine.max_height_mm = 200.0;
    settings.mill.rotary.axes = RotaryAxes::Bc;
    for (cutting, length) in [
        (
            &mut settings.mill.cutter.cutting_length_mm,
            &mut settings.mill.cutter.length_mm,
        ),
        (
            &mut settings.mill.finisher.cutting_length_mm,
            &mut settings.mill.finisher.length_mm,
        ),
    ] {
        (*cutting, *length) = (30.0, 60.0);
    }
    // A larger ball does not reach the bottom of the groove.
    settings.mill.finisher.diameter_mm = 3.0;
    settings.mill.finisher.corner_radius_mm = settings.mill.finisher.diameter_mm / 2.0;
    settings.mill.process.finish = FinishPattern::Leaning;
    settings.mill.process.scallop_mm = 0.05;
    session.run(&ChangeSettings { settings }, &()).unwrap();
    let points = "[[0, 0], [12, 0], [12, 5], [8, 9], [12, 13], [12, 16], [0, 16]]";
    let recipe = SPOOL.replace("POINTS", points);
    let request = format!(r#"{{ "name": "spool", "recipe": {recipe} }}"#);
    let request: CreateObject = serde_json::from_str(&request).unwrap();
    session.run(&request, &()).unwrap();
    let planned = session.run(&PlanObjects::default(), &()).unwrap();
    assert_eq!(planned.diagnostics, []);
    let (gcode, preview) = session.write_with_preview(planned.plan).unwrap();
    // From G93 to G94 each movement has its own time, and all axes are in the same lines.
    let lines: Vec<_> = gcode.text.lines().collect();
    let place = |start: &str| {
        lines
            .iter()
            .rposition(|line| line.starts_with(start))
            .unwrap()
    };
    let (first, last) = (place("G93"), place("G94"));
    assert!(last > first + 200);
    let moves = lines[first + 1..last]
        .iter()
        .filter(|line| !line.starts_with('M'));
    let mut turning = 0;
    for line in moves {
        assert!(line.starts_with("G1 ") && line.contains(" F"), "{line}");
        turning += usize::from(line.contains(" C") && line.contains(" X"));
    }
    assert!(turning > 200, "{turning}");
    // The tool goes around the part as it stands: below the overhang, and beside it.
    assert_eq!(preview.layers.len(), planned.layers);
    let from = preview.layers[preview.layers.len() - 2] as usize;
    let finish = Preview::ROLES.iter().position(|role| *role == Role::Finish);
    let pieces = preview.pieces.chunks(Preview::STRIDE).skip(from);
    let cuts = pieces.filter(|piece| piece[Preview::STRIDE - 1] == finish.unwrap() as f32);
    let mut nearest = f32::INFINITY;
    for piece in cuts {
        let from_axis = (piece[0] - 150.0).hypot(piece[1] - 150.0);
        assert!(from_axis < 16.0, "{piece:?}");
        nearest = nearest.min(from_axis);
    }
    assert!(nearest < 10.0, "{nearest}");
    // The scene follows the material: in the end the waist is there, and nothing is left where the tip was.
    let mut removal = Removal::new(&preview).unwrap();
    while !removal.go_to(&preview, None) {}
    let Remains::Field(field) = removal.material() else {
        panic!("the machine turns the part");
    };
    let left = field.volume();
    let mut waist = Point3::ORIGIN;
    for piece in preview.pieces.chunks(Preview::STRIDE).skip(from) {
        if piece[Preview::STRIDE - 1] == finish.unwrap() as f32 {
            let tip = Point3::new(piece[0].into(), piece[1].into(), piece[2].into());
            assert!(field.distance(tip) > -field.step(), "{tip:?}");
            if (piece[0] - 150.0).hypot(piece[1] - 150.0) == nearest {
                waist = tip;
            }
        }
    }
    let beside = |radius: f64| field.distance(Point3::new(150.0 + radius, 150.0, waist.z));
    assert!(beside(6.0) < 0.0 && beside(10.5) > 0.0, "{waist:?}");
    // Back to the start, nothing is cut.
    let start = Moment::default();
    assert!(removal.go_to(&preview, Some(start)));
    let Remains::Field(whole) = removal.material() else {
        panic!("it is still the same kind");
    };
    assert!(whole.volume() > 1.5 * left);
    let difference = gcode.report.difference.unwrap();
    assert!(
        difference.matching_share > 0.85 && difference.left_height_mm < 3.0,
        "{difference:?}"
    );
}

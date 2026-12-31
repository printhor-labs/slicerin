//! From the bytes of a model to G-code, natively and in wasm.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use slicerin_engine::{
    Bytes, ChangeSettings, DiagnosticCode, Firmware, Gcode, ImportModel, InfillPattern,
    InspectObject, LayerShape, ObjectId, OpenJob, PlanObjects, Role, SaveJob, Seam, Session,
    Settings, SolidPattern, SupportStyle, WriteGcode,
};
use slicerin_gcode::{Command, Move, parse};
use slicerin_kernel::{Bounds3, Curve};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

const CUBE: &[u8] = include_bytes!("../fixtures/cube.stl");
const PLATE: &[u8] = include_bytes!("../fixtures/plate.stl");
const STEP: &[u8] = include_bytes!("../fixtures/step.stl");
/// Two posts with a bar across.
const GATE: &[u8] = include_bytes!("../fixtures/gate.stl");
/// A tube with a wall of 0.6 mm, and a wedge that ends in an edge.
const THIN: &[u8] = include_bytes!("../fixtures/thin.stl");

/// Two blocks, one of them turned, and a disc between them.
const TRIO: &[u8] = include_bytes!("../fixtures/trio.3mf");

fn session(model: &[u8], settings: Settings) -> (Session, ObjectId) {
    let mut session = Session::default();
    session.run(&ChangeSettings { settings }, &()).unwrap();
    let request = ImportModel {
        name: "model.stl".to_owned(),
        content: Bytes(model.to_vec()),
        ..ImportModel::default()
    };
    let object = session.run(&request, &()).unwrap().objects[0].object;
    (session, object)
}

fn write(session: &mut Session, object: ObjectId) -> Gcode {
    let planned = session
        .run(
            &PlanObjects {
                objects: vec![object],
            },
            &(),
        )
        .unwrap();
    // These parts are so small that some layers cannot cool. Nothing else may be wrong.
    let codes = planned.diagnostics.iter().map(|group| group.code);
    let others: Vec<_> = codes
        .filter(|code| *code != DiagnosticCode::ShortLayer)
        .collect();
    assert_eq!(others, []);
    let plan = planned.plan;
    session.run(&WriteGcode { plan }, &()).unwrap()
}

fn sliced(model: &[u8], change: impl Fn(&mut Settings)) -> Gcode {
    let mut settings = Settings::default();
    change(&mut settings);
    let (mut session, object) = session(model, settings);
    write(&mut session, object)
}

fn moves(gcode: &Gcode) -> Vec<Move> {
    let commands = parse(&gcode.text, 1.75).unwrap();
    let moves = commands.into_iter().filter_map(|command| match command {
        Command::Move(found) => Some(found),
        Command::Event(_) => None,
    });
    moves.collect()
}

fn coarse(settings: &mut Settings) {
    settings.process.layer_height_mm = 0.3;
    settings.process.first_layer_height_mm = 0.3;
    settings.process.top_layers = 2;
    settings.process.bottom_layers = 2;
}

/// Compares G-code with a file that was reviewed. Both platforms use the same file, so
/// they also give the same result.
///
/// After changing the output on purpose, write the files again with
/// `UPDATE_GOLDEN=1 cargo test -p slicerin-tests`, and review the difference.
fn check(name: &str, expected: &str, gcode: &Gcode) {
    #[cfg(not(target_arch = "wasm32"))]
    if std::env::var_os("UPDATE_GOLDEN").is_some() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/golden/");
        std::fs::write(format!("{path}{name}"), &gcode.text).unwrap();
        return;
    }
    // Git may change the ends of the lines.
    let mut lines = expected.lines().zip(gcode.text.lines()).enumerate();
    if let Some((index, (old, new))) = lines.find(|(_, (old, new))| old != new) {
        panic!("{name}, line {}: `{new}` instead of `{old}`", index + 1);
    }
    let (old, new) = (expected.lines().count(), gcode.text.lines().count());
    assert_eq!(new, old, "number of lines of {name}");
}

#[test]
fn a_step_matches_its_golden_file() {
    let gcode = sliced(STEP, coarse);
    check("step.gcode", include_str!("golden/step.gcode"), &gcode);
}

#[test]
fn a_plate_with_arcs_matches_its_golden_file() {
    let gcode = sliced(PLATE, |settings| {
        coarse(settings);
        settings.machine.arcs = true;
        settings.process.layer_height_mm = 0.4;
        settings.process.infill_density = 0.1;
    });
    check("plate.gcode", include_str!("golden/plate.gcode"), &gcode);
}

fn continuous(settings: &mut Settings) {
    coarse(settings);
    settings.machine.arcs = true;
    settings.process.infill_density = 0.1;
    settings.process.solid_infill_pattern = SolidPattern::Continuous;
}

#[test]
fn a_plate_with_continuous_infill_matches_its_golden_file() {
    let gcode = sliced(PLATE, continuous);
    let text = include_str!("golden/continuous.gcode");
    check("continuous.gcode", text, &gcode);
}

/// The nozzle travels less often, and the material is the same.
#[test]
fn continuous_infill_has_fewer_travels() {
    let lines = sliced(PLATE, |settings| {
        continuous(settings);
        settings.process.solid_infill_pattern = SolidPattern::Lines;
    });
    let joined = sliced(PLATE, continuous);
    let travels = |gcode: &Gcode| moves(gcode).iter().filter(|m| m.volume <= 0.0).count();
    let (before, after) = (travels(&lines), travels(&joined));
    assert!(after < before, "{after} instead of {before}");
    let change = joined.report.volume_mm3 / lines.report.volume_mm3 - 1.0;
    assert!(change.abs() < 5e-3, "{change}");
}

/// Its beads change their width, which the layers that are not flat have to keep.
#[test]
fn continuous_infill_works_with_all_shapes_of_layers() {
    for shape in [
        LayerShape::Antialiased,
        LayerShape::Conformal,
        LayerShape::ConformalAntialiased,
    ] {
        let volume = |pattern: SolidPattern| {
            let mut settings = Settings::default();
            settings.process.layer_shape = shape;
            settings.process.solid_infill_pattern = pattern;
            let (mut session, object) = session(STEP, settings);
            let objects = vec![object];
            let plan = session.run(&PlanObjects { objects }, &()).unwrap().plan;
            let gcode = session.run(&WriteGcode { plan }, &()).unwrap();
            gcode.report.volume_mm3
        };
        let change = volume(SolidPattern::Continuous) / volume(SolidPattern::Lines) - 1.0;
        assert!(change.abs() < 0.01, "{shape:?}: {change}");
    }
}

/// Bézier curves are an option next to arcs, and only for Printhor.
#[test]
fn bezier_curves_replace_short_movements() {
    let written = |firmware: Firmware, bezier_curves: bool| {
        sliced(CUBE, |settings| {
            coarse(settings);
            settings.machine.firmware = firmware;
            settings.machine.arcs = true;
            settings.machine.bezier_curves = bezier_curves;
            settings.process.infill_pattern = InfillPattern::Gyroid;
        })
    };
    let count = |gcode: &Gcode, command: &str| {
        let lines = gcode.text.lines();
        lines.filter(|line| line.starts_with(command)).count()
    };
    let volume = |gcode: &Gcode| moves(gcode).iter().map(|m| m.volume).sum::<f64>();
    let (without, with) = (
        written(Firmware::Printhor, false),
        written(Firmware::Printhor, true),
    );
    assert_eq!(count(&without, "G5 "), 0);
    let splines = count(&with, "G5 ");
    let (before, after) = (count(&without, "G"), count(&with, "G"));
    assert!(splines > 1000, "{splines}");
    assert!(after < before * 2 / 3, "{after} instead of {before}");
    let change = volume(&with) / volume(&without) - 1.0;
    assert!(change.abs() < 2e-3, "{change}");
    let marlin = |bezier_curves| written(Firmware::Marlin, bezier_curves).text;
    assert_eq!(marlin(true), marlin(false));
}

#[test]
fn a_bridge_matches_its_golden_file() {
    let gcode = sliced(GATE, |settings| {
        coarse(settings);
        settings.process.infill_pattern = InfillPattern::Grid;
        settings.process.seam = Seam::Nearest;
        settings.material.bridge_fan_speed = 0.7;
    });
    check("bridge.gcode", include_str!("golden/bridge.gcode"), &gcode);
}

#[test]
fn supports_match_their_golden_file() {
    let gcode = sliced(GATE, |settings| {
        coarse(settings);
        settings.machine.firmware = Firmware::Klipper;
        settings.process.supports = true;
        settings.process.support_skip_bridges = false;
        settings.process.brim_width_mm = 2.0;
        settings.process.seam = Seam::Aligned;
        settings.process.infill_pattern = InfillPattern::Gyroid;
    });
    check(
        "supports.gcode",
        include_str!("golden/supports.gcode"),
        &gcode,
    );
}

/// Branches, which lines hold on to at regular heights.
#[test]
fn organic_supports_match_their_golden_file() {
    let gcode = sliced(GATE, |settings| {
        coarse(settings);
        settings.process.supports = true;
        settings.process.support_skip_bridges = false;
        settings.process.support_style = SupportStyle::Organic;
        settings.process.support_ties = true;
        settings.process.support_tie_height_mm = 2.0;
    });
    let text = include_str!("golden/organic.gcode");
    check("organic.gcode", text, &gcode);
}

#[test]
fn thin_walls_match_their_golden_file() {
    let gcode = sliced(THIN, |settings| {
        coarse(settings);
        settings.machine.arcs = true;
    });
    check("thin.gcode", include_str!("golden/thin.gcode"), &gcode);
}

/// A lens whose top is almost level, so that its layers can follow it.
fn lens() -> Vec<u8> {
    let (columns, rows) = (12_u32, 10_u32);
    let top = |x: f32, y: f32| 4.0 - ((x - 12.0) * (x - 12.0) + (y - 10.0) * (y - 10.0)) / 160.0;
    let at = |column: u32, row: u32, is_top: bool| {
        let (x, y) = (2.0 * column as f32, 2.0 * row as f32);
        [x, y, if is_top { top(x, y) } else { 0.0 }]
    };
    let mut triangles: Vec<[[f32; 3]; 3]> = Vec::new();
    let mut quad = |[a, b, c, d]: [[f32; 3]; 4]| triangles.extend([[a, b, c], [a, c, d]]);
    for column in 0..columns {
        for row in 0..rows {
            let corners = [(0, 0), (1, 0), (1, 1), (0, 1)];
            let face = |is_top| corners.map(|(x, y)| at(column + x, row + y, is_top));
            quad(face(true));
            let [a, b, c, d] = face(false);
            quad([a, d, c, b]);
        }
    }
    let mut wall = |[from, to]: [(u32, u32); 2]| {
        let [a, b] = [from, to].map(|(x, y)| at(x, y, false));
        let [c, d] = [to, from].map(|(x, y)| at(x, y, true));
        quad([a, b, c, d]);
    };
    for column in 0..columns {
        wall([(column, 0), (column + 1, 0)]);
        wall([(column + 1, rows), (column, rows)]);
    }
    for row in 0..rows {
        wall([(columns, row), (columns, row + 1)]);
        wall([(0, row + 1), (0, row)]);
    }
    let mut file = vec![0; 80];
    file.extend((triangles.len() as u32).to_le_bytes());
    for triangle in triangles {
        file.extend([0; 12]);
        for number in triangle.as_flattened() {
            file.extend(number.to_le_bytes());
        }
        file.extend([0; 2]);
    }
    file
}

/// The layers of this print go up and down, and the browser has to make the same file.
#[test]
fn curved_layers_match_their_golden_file() {
    let gcode = sliced(&lens(), |settings| {
        coarse(settings);
        settings.process.layer_shape = LayerShape::Conformal;
        settings.machine.nozzle_length_mm = 10.0;
    });
    check("curved.gcode", include_str!("golden/curved.gcode"), &gcode);
}

/// The layers of this print are level, and the beads on the steps of the lens follow it.
#[test]
fn antialiased_layers_match_their_golden_file() {
    let gcode = sliced(&lens(), |settings| {
        coarse(settings);
        settings.process.layer_shape = LayerShape::Antialiased;
        settings.process.max_layer_height_mm = 0.42;
    });
    let text = include_str!("golden/antialiased.gcode");
    check("antialiased.gcode", text, &gcode);
}

/// Curved layers that may not be steep enough for the lens, with beads that hide the steps that are left.
#[test]
fn antialiased_curved_layers_match_their_golden_file() {
    let gcode = sliced(&lens(), |settings| {
        coarse(settings);
        settings.process.layer_shape = LayerShape::ConformalAntialiased;
        settings.process.max_layer_height_mm = 0.42;
        settings.process.max_layer_slope_deg = 6.0;
        settings.machine.nozzle_length_mm = 10.0;
    });
    let text = include_str!("golden/curved_antialiased.gcode");
    check("curved_antialiased.gcode", text, &gcode);
}

/// The margin that `slicerin_fdm::plan` documents: 3 % less, or 1 % more.
#[test]
fn dense_parts_get_their_volume() {
    for (model, volume) in [
        (CUBE, 8000.0),
        (PLATE, 7000.0),
        (STEP, 326.4),
        (GATE, 640.0),
        // Its outline of 112 mm is so long for its size that the round sides of the beads
        // matter: they leave h² (1 - π / 4) / 2 free for each mm.
        (THIN, 154.45 - 112.0 * 0.0043 * 15.0),
    ] {
        let gcode = sliced(model, |settings| {
            settings.process.infill_density = 1.0;
            settings.process.supports = true;
            settings.process.brim_width_mm = 3.0;
        });
        let deposits = gcode.report.deposits.iter();
        let part = deposits
            .filter(|deposit| !matches!(deposit.role, Role::Skirt | Role::Brim | Role::Support));
        let error = part.map(|deposit| deposit.volume_mm3).sum::<f64>() / volume - 1.0;
        assert!((-0.03..0.01).contains(&error), "{volume}: {error}");
    }
}

/// Supports get their density, in the space between the posts without the gaps.
#[test]
fn supports_and_patterns_get_their_volume() {
    let deposited = |gcode: &Gcode, role: Role| {
        let deposits = gcode
            .report
            .deposits
            .iter()
            .filter(|found| found.role == role);
        deposits.map(|found| found.volume_mm3).sum::<f64>()
    };
    let gcode = sliced(GATE, |settings| {
        settings.process.supports = true;
        settings.process.support_skip_bridges = false;
        settings.process.support_density = 0.5;
    });
    // 0.7 mm to each post, and half a bead and two more beads beyond the front and the back. A closed wall of one bead goes
    // around the lines, and all of it touches the bar.
    let (width, depth, bead) = (10.0 - 1.4, 8.0 + 2.0 * 1.125, 0.45);
    let inside = (width - 2.0 * bead) * (depth - 2.0 * bead);
    let expected = (width * depth - inside + 0.5 * inside) * 4.0;
    let error = deposited(&gcode, Role::Support) / expected - 1.0;
    assert!(error.abs() < 0.05, "{error}");

    // The inside of a cube of 20 mm, without walls and 9 layers without gaps.
    for (pattern, directions) in [
        (InfillPattern::Lines, 1.0),
        (InfillPattern::Grid, 2.0),
        (InfillPattern::Gyroid, 0.0),
    ] {
        let gcode = sliced(CUBE, |settings| settings.process.infill_pattern = pattern);
        let settings = Settings::default().process;
        let side = 20.0 - 2.0 * f64::from(settings.walls) * settings.bead_width_mm;
        let solid = f64::from(settings.top_layers + settings.bottom_layers);
        let height = 20.0 - solid * settings.layer_height_mm;
        // The lines are connected along the sides. At 45°, each direction covers half of the
        // outline that way.
        let spacing =
            settings.bead_width_mm - settings.layer_height_mm * (1.0 - std::f64::consts::FRAC_PI_4);
        let connections = directions * spacing * 2.0 * side;
        let expected = (settings.infill_density * side * side + connections) * height;
        let error = deposited(&gcode, Role::Infill) / expected - 1.0;
        assert!(error.abs() < 0.1, "{pattern:?}: {error}");
    }
}

#[test]
fn the_text_has_the_material_of_the_report() {
    let gcode = sliced(CUBE, |_| {});
    let written: f64 = moves(&gcode).iter().map(|m| m.volume).sum();
    let expected = gcode.report.volume_mm3;
    assert!((written - expected).abs() < 1e-3, "{written} {expected}");
}

#[test]
fn the_part_has_its_size_in_the_middle_of_the_bed() {
    let gcode = sliced(CUBE, |settings| settings.process.skirt_loops = 0);
    let moves = moves(&gcode);
    let beads = moves.iter().filter(|m| m.volume > 0.0);
    let ends = beads.flat_map(|m| [m.curve.start(), m.curve.end()]);
    let bounds = Bounds3::from_points(ends).unwrap();
    // The centre lines of the outer walls are half a bead inside.
    let (min, max) = (bounds.min(), bounds.max());
    let half = 0.225;
    for (found, expected) in [
        (min.x, 100.0 + half),
        (min.y, 100.0 + half),
        (min.z, 0.2),
        (max.x, 120.0 - half),
        (max.y, 120.0 - half),
        (max.z, 20.0),
    ] {
        assert!((found - expected).abs() < 2e-3, "{found} {expected}");
    }
}

#[test]
fn the_objects_of_a_file_are_printed_together() {
    let mut session = Session::default();
    let request = ImportModel {
        name: "trio.3mf".to_owned(),
        content: Bytes(TRIO.to_vec()),
        ..ImportModel::default()
    };
    let objects = session.run(&request, &()).unwrap().objects;
    let names: Vec<_> = objects.iter().map(|object| object.name.as_str()).collect();
    assert_eq!(names, ["Block", "Disc", "Turned block"]);
    let mut settings = Settings::default();
    coarse(&mut settings);
    settings.process.infill_density = 1.0;
    session.run(&ChangeSettings { settings }, &()).unwrap();
    let plan = session.run(&PlanObjects::default(), &()).unwrap();
    // The disc is higher than the blocks: 2 mm need 7 layers, and 3 mm need 10.
    assert_eq!(plan.layers, 10);
    let gcode = session.run(&WriteGcode { plan: plan.plan }, &()).unwrap();
    check("trio.gcode", include_str!("golden/trio.gcode"), &gcode);

    // Together they have the same outer walls as one by one, each at its place.
    let walls = |gcode: &Gcode| {
        let deposits = gcode.report.deposits.iter();
        let mut walls = deposits.filter(|deposit| deposit.role == Role::OuterWall);
        walls.next().unwrap().volume_mm3
    };
    let alone = objects.iter().map(|object| {
        let request = PlanObjects {
            objects: vec![object.object],
        };
        let plan = session.run(&request, &()).unwrap().plan;
        walls(&session.run(&WriteGcode { plan }, &()).unwrap())
    });
    let alone: f64 = alone.sum();
    assert!((alone - walls(&gcode)).abs() < 1e-6 * alone);
}

#[test]
fn a_saved_job_gives_the_same_text() {
    let mut settings = Settings::default();
    coarse(&mut settings);
    let (mut first, object) = session(STEP, settings);
    let expected = write(&mut first, object);
    let job = first.run(&SaveJob {}, &()).unwrap();

    let text = serde_json::to_string(&OpenJob {
        job,
        files: vec![Bytes(STEP.to_vec())],
    });
    let request: OpenJob = serde_json::from_str(&text.unwrap()).unwrap();
    let mut second = Session::default();
    let objects = second.run(&request, &()).unwrap().objects;
    assert_eq!(objects[0].object, object);
    assert_eq!(write(&mut second, object), expected);
}

#[test]
fn inspecting_does_not_change_the_result() {
    let (mut session, object) = session(CUBE, Settings::default());
    let found = session.run(&InspectObject { object }, &()).unwrap();
    assert_eq!((found.volume_mm3, found.triangles), (Some(8000.0), 12));
    assert_eq!(session.run(&SaveJob {}, &()).unwrap().objects.len(), 1);
}

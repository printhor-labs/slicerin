//! The G-code describes the same path and material as the program.

#![allow(clippy::unwrap_used)] // Also in the helpers, which clippy does not see as tests.

use std::f64::consts::TAU;

use proptest::{collection::vec, prelude::*};
use slicerin_gcode::{
    Command, Dialect, Move, Retraction, Settings, WriteError, parse, rehearse, write,
    write_with_lines,
};
use slicerin_kernel::{
    Arc2, Arc3, Bezier, Bounds3, Curve, Curve2, Curve3, Frame, Line, MotionLimits, NozzleShape,
    Nurbs, Point2, Point3, Rotation3, Tolerance, Vec3,
};
use slicerin_motion::{
    Engagement, Event, Head, Heater, Machine, PrintHead, Profile, Program, Role, Step, Travel,
    Work, verify,
};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

const DIAMETER: f64 = 1.75;

fn machine() -> Machine {
    let corners = [Point3::ORIGIN, Point3::new(400.0, 400.0, 400.0)];
    Machine {
        work_area: Bounds3::from_points(corners).unwrap(),
        motion: MotionLimits {
            speed: Vec3::new(200.0, 200.0, 10.0),
            acceleration: Vec3::new(1000.0, 1000.0, 100.0),
            jerk: MotionLimits::ANY_JERK,
            deviation: 0.01,
        },
        head: Head::Extruder {
            deposit_temperature: 180.0,
            retraction_time: 0.0,
            // The curves of these tests go anywhere, so the nozzle is a needle that may touch everything.
            print_head: Some(PrintHead {
                shape: NozzleShape {
                    tip_radius: 0.01,
                    rise: 10.0,
                    length: 1000.0,
                    head_radius: 1.0,
                },
                rubbing: 1000.0,
            }),
        },
    }
}

fn settings(arcs: bool) -> Settings {
    Settings {
        dialect: Dialect::Marlin,
        filament_diameter: DIAMETER,
        arcs,
        splines: false,
        volumetric: false,
        pressure_advance: None,
        firmware_retraction: false,
        start: String::new(),
        end: String::new(),
        retraction: Retraction {
            length: 1.0,
            speed: 30.0,
        },
        full_power: 1000.0,
        full_speed: 10_000.0,
        has_tool_changer: false,
        origin: Vec3::ZERO,
    }
}

fn hot() -> Step {
    Step::Event(Event::Temperature {
        heater: Heater::Nozzle,
        celsius: 210.0,
        wait: true,
    })
}

fn wall(curve: Curve3, width: Profile) -> Step {
    Step::Work(Work {
        curve,
        speed: 40.0,
        engagement: Engagement::Deposit {
            width,
            height: Profile::constant(0.2),
        },
        role: Role::OuterWall,
    })
}

fn to_text(program: &Program, arcs: bool, tolerance: &Tolerance) -> String {
    let verified = verify(program, &machine(), tolerance).unwrap();
    write(&verified, &settings(arcs), tolerance).unwrap()
}

fn moves(text: &str) -> Vec<Move> {
    let commands = parse(text, DIAMETER).unwrap();
    let moves = commands.into_iter().filter_map(|command| match command {
        Command::Move(found) => Some(found),
        Command::Event(_) => None,
    });
    moves.collect()
}

/// Points of a curve, including both ends.
fn samples(curve: &Curve3, count: u32) -> impl Iterator<Item = Point3> {
    (0..=count).map(move |i| curve.point(f64::from(i) / f64::from(count)))
}

/// Largest distance from points of one path to another one.
fn largest_distance<'a>(from: impl Iterator<Item = &'a Curve3>, count: u32, to: &[&Curve3]) -> f64 {
    let points = from.flat_map(|curve| samples(curve, count));
    let distances = points.map(|point| {
        let distance = |curve: &&Curve3| point.distance(curve.closest(point, 1e-5).point);
        to.iter().map(distance).fold(f64::INFINITY, f64::min)
    });
    distances.fold(0.0, f64::max)
}

/// Checks path, length and volume of a program with a single curve.
fn check(curve: &Curve3, width: Profile, settings: &Settings, output: f64) {
    let tolerance = Tolerance {
        output,
        ..Tolerance::default()
    };
    let program = Program {
        steps: vec![hot(), wall(curve.clone(), width)],
        ..Program::default()
    };
    let verified = verify(&program, &machine(), &tolerance).unwrap();
    let moves = moves(&write(&verified, settings, &tolerance).unwrap());
    let paths: Vec<_> = moves.iter().map(|m| &m.curve).collect();

    let there = largest_distance([curve].into_iter(), 40, &paths);
    let back = largest_distance(paths.iter().copied(), 3, &[curve]);
    assert!(
        there <= output + 1e-5 && back <= output + 1e-5,
        "{there} {back}"
    );

    let length = curve.length(1e-6);
    let written: f64 = paths.iter().map(|path| path.length(1e-6)).sum();
    assert!(
        (written - length).abs() <= 0.02 * length + 4.0 * output,
        "{written} {length}"
    );

    let expected = Engagement::Deposit {
        width,
        height: Profile::constant(0.2),
    }
    .volume(length, 0.0, 1.0);
    let volume: f64 = moves.iter().map(|m| m.volume).sum();
    // The filament is rounded once, to 1e-5 mm.
    assert!((volume - expected).abs() < 1e-4, "{volume} {expected}");
}

prop_compose! {
    fn point()(x in 150.0..250.0, y in 150.0..250.0) -> Point2 {
        Point2::new(x, y)
    }
}

fn curve() -> impl Strategy<Value = Curve3> {
    let line = (point(), point()).prop_map(|(a, b)| Curve2::from(Line::new(a, b)));
    let arc = (point(), 0.05..100.0, -TAU..TAU, 0.001..=TAU, any::<bool>()).prop_map(
        |(center, radius, start, size, clockwise)| {
            let sweep = if clockwise { -size } else { size };
            Curve2::from(Arc2::new(center, radius, start, sweep).unwrap())
        },
    );
    let bezier = vec(point(), 4).prop_map(|p| Curve2::from(Bezier::new([p[0], p[1], p[2], p[3]])));
    let nurbs = (vec(point(), 5), vec(0.5..2.0, 5)).prop_map(|(points, weights)| {
        let knots = vec![0.0, 0.0, 0.0, 0.0, 0.4, 1.0, 1.0, 1.0, 1.0];
        Curve2::from(Nurbs::new(3, knots, points, weights).unwrap())
    });
    let flat = prop_oneof![line, arc, bezier, nurbs];
    (flat, 0.2..50.0, 0.0..30.0, any::<bool>()).prop_map(|(curve, z, rise, tilted)| {
        let mut frame = Frame {
            origin: Point3::new(0.0, 0.0, z),
            rotation: Rotation3::IDENTITY,
        };
        match curve {
            Curve2::Arc(arc) if !tilted => Arc3::new(arc, frame, rise).unwrap().into(),
            _ => {
                if tilted {
                    frame.rotation = Rotation3::from_axis_angle(Vec3::X, 0.3).unwrap();
                }
                curve.lifted(&frame)
            }
        }
    })
}

proptest! {
    #![proptest_config(ProptestConfig { cases: ProptestConfig::default().cases / 2, ..ProptestConfig::default() })]

    #[test]
    fn any_curve_survives(
        curve in curve(), start in 0.3..0.8_f64, end in 0.3..0.8_f64, output in 0.004..0.1_f64,
    ) {
        let printhor = Settings { dialect: Dialect::Printhor, ..settings(true) };
        for settings in [settings(false), settings(true), printhor] {
            check(&curve, Profile::constant(start), &settings, output);
            check(&curve, Profile { start, end }, &settings, output);
        }
    }
}

/// Two layers of a ring with a hole, with travels and events.
fn ring() -> Program {
    let mut steps = vec![hot()];
    let mut last: Option<Point3> = None;
    for z in [0.2, 0.4] {
        let frame = Frame {
            origin: Point3::new(100.0, 100.0, z),
            ..Frame::WORLD
        };
        for radius in [20.0, 10.0] {
            let circle = Arc2::circle(Point2::ORIGIN, radius).unwrap();
            let circle = Curve2::from(circle).lifted(&frame);
            if let Some(last) = last {
                let curve = Line::new(last, circle.start()).into();
                steps.push(Step::Travel(Travel {
                    curve,
                    speed: 150.0,
                }));
            }
            last = Some(circle.end());
            steps.push(wall(circle, Profile::constant(0.45)));
        }
        steps.push(Step::Event(Event::Fan(1.0)));
    }
    steps.push(Step::Event(Event::Dwell(0.5)));
    Program {
        steps,
        ..Program::default()
    }
}

#[test]
fn a_program_is_written_in_order() {
    let expected = "\
; Generated by Slicerin for Marlin.
; Home the machine before running it.
G21 ; millimetres
G90 ; absolute coordinates
M83 ; relative filament
M109 R210
G0 X120 Y100 Z0.2 F2400
G3 X80 Y100 I-20 J0 E2.12678
G3 X120 Y100 I20 J0 E2.12679
G0 X110 F9000
G3 X90 Y100 I-10 J0 E1.06339 F2400
G3 X110 Y100 I10 J0 E1.06339
M106 S255
G0 X120 Z0.4 F9000
G3 X80 Y100 I-20 J0 E2.12678 F2400
G3 X120 Y100 I20 J0 E2.12679
G0 X110 F9000
G3 X90 Y100 I-10 J0 E1.06339 F2400
G3 X110 Y100 I10 J0 E1.06339
M106 S255
G4 P500
";
    assert_eq!(to_text(&ring(), true, &Tolerance::default()), expected);
}

#[test]
fn klipper_waits_without_a_range() {
    let program = ring();
    let tolerance = Tolerance::default();
    let verified = verify(&program, &machine(), &tolerance).unwrap();
    let written = |dialect: Dialect| {
        let settings = Settings {
            dialect,
            ..settings(false)
        };
        write(&verified, &settings, &tolerance).unwrap()
    };
    let (marlin, klipper) = (written(Dialect::Marlin), written(Dialect::Klipper));
    let expected = marlin.replace("M109 R", "M109 S");
    assert_eq!(klipper, expected.replace("for Marlin", "for Klipper"));
    assert_ne!(klipper, marlin);
    let read = |text: &str| parse(text, DIAMETER).unwrap();
    assert_eq!(read(&klipper), read(&marlin));
}

#[test]
fn printhor_gets_splines() {
    let points = [(50.0, 50.0), (60.0, 65.0), (70.0, 65.0), (80.0, 50.0)];
    let spline = Bezier::new(points.map(|(x, y)| Point3::new(x, y, 0.2)));
    let program = Program {
        steps: vec![hot(), wall(spline.into(), Profile::constant(0.45))],
        ..Program::default()
    };
    let tolerance = Tolerance::default();
    let verified = verify(&program, &machine(), &tolerance).unwrap();
    let written = |dialect, splines| {
        let settings = Settings {
            dialect,
            splines,
            ..settings(true)
        };
        write(&verified, &settings, &tolerance).unwrap()
    };
    let text = written(Dialect::Printhor, true);
    assert!(text.contains("\nG5 X"), "{text}");
    assert!(!text.contains("\nG1"));
    assert!(text.contains(" P") && text.contains(" Q"));
    let volume = |text: &str| moves(text).iter().map(|m| m.volume).sum::<f64>();
    let marlin = written(Dialect::Marlin, true);
    assert!((volume(&text) - volume(&marlin)).abs() < 1e-4);
    assert!(!marlin.contains("G5"));
    assert!(!written(Dialect::Printhor, false).contains("G5"));
}

#[test]
fn slivers_are_part_of_the_next_movement() {
    // What a curve that was fitted leaves beside it: a line of 1 µm across the path.
    let at = |x: f64, y: f64| Point3::new(x, y, 0.2);
    let line = |a, b| wall(Line::new(a, b).into(), Profile::constant(0.45));
    let wall_with_slivers = |count: u32| {
        let mut steps = vec![hot(), line(at(50.0, 50.0), at(60.0, 50.0))];
        let mut from = at(60.0, 50.0);
        for i in 1..=count {
            let to = at(60.0, 50.0 + 1e-3 * f64::from(i));
            steps.push(line(from, to));
            from = to;
        }
        steps.push(line(from, at(70.0, 50.0)));
        Program {
            steps,
            ..Program::default()
        }
    };
    let tolerance = Tolerance::default();
    let written = |count| to_text(&wall_with_slivers(count), true, &tolerance);
    let volume = |text: &str| moves(text).iter().map(|m| m.volume).sum::<f64>();
    let length = |text: &str| text.lines().filter(|line| line.starts_with("G1")).count();

    let plain = written(0);
    let one = written(1);
    assert_eq!(length(&plain), 2, "{plain}");
    assert_eq!(length(&one), 2, "{one}");
    // The filament of the line that is missing is in the next one.
    assert!((volume(&one) - volume(&plain) - 1e-3 * 0.45 * 0.2).abs() < 1e-4);
    // Many of them are a way, and it is not lost.
    let many = written(40);
    assert!(many.contains("Y50.03"), "{many}");
    for pair in moves(&many).windows(2) {
        let way = pair[1].curve.start().distance(pair[1].curve.end());
        assert!(way > 2e-3, "{many}");
    }
}

#[test]
fn filament_and_origin_are_written() {
    let line = |a: f64, b: f64| {
        let point = |x| Point3::new(x, 100.0, 0.2);
        Line::new(point(a), point(b)).into()
    };
    let events = [Event::Home, Event::Retract, Event::Prime];
    let steps = vec![
        Step::Event(Event::Home),
        hot(),
        wall(line(10.0, 20.0), Profile::constant(0.4)),
        Step::Event(Event::Retract),
        Step::Travel(Travel {
            curve: line(20.0, 30.0),
            speed: 40.0,
        }),
        Step::Event(Event::Prime),
        wall(line(30.0, 40.0), Profile::constant(0.4)),
    ];
    let text = to_text(
        &Program {
            steps,
            ..Program::default()
        },
        true,
        &Tolerance::default(),
    );
    let expected = "\
; Generated by Slicerin for Marlin.
G21 ; millimetres
G90 ; absolute coordinates
M83 ; relative filament
G28
M109 R210
G0 X10 Y100 Z0.2 F2400
G1 X20 E0.29691
G1 E-1 F1800
G0 X30 F2400
G1 E1 F1800
G1 X40 E0.29692 F2400
";
    assert_eq!(text, expected);
    let commands = parse(&text, DIAMETER).unwrap();
    let found = commands.iter().filter_map(|command| match command {
        Command::Event(event @ (Event::Home | Event::Retract | Event::Prime)) => {
            Some(event.clone())
        }
        _ => None,
    });
    assert!(found.eq(events));
}

#[test]
fn a_program_keeps_its_path_and_volume() {
    let program = ring();
    let tolerance = Tolerance::default();
    let verified = verify(&program, &machine(), &tolerance).unwrap();
    let expected = verified.statistics().total().volume;
    for arcs in [false, true] {
        let moves = moves(&write(&verified, &settings(arcs), &tolerance).unwrap());
        let volume: f64 = moves.iter().map(|m| m.volume).sum();
        assert!((volume - expected).abs() < 1e-4, "{volume} {expected}");
        let motions = program.steps.iter().filter_map(Step::motion);
        let original: Vec<_> = motions.map(|(curve, _)| curve).collect();
        let written: Vec<_> = moves.iter().map(|m| &m.curve).collect();
        assert!(largest_distance(original.iter().copied(), 50, &written) <= tolerance.output);
        assert!(largest_distance(written.iter().copied(), 3, &original) <= tolerance.output);
    }
}

/// Prints the time for a large program: `cargo test --release -p slicerin-gcode --test
/// round_trip speed -- --ignored --nocapture`.
#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "a measurement, not a check"]
fn speed() {
    let point = |i: i32| {
        let along = f64::from(i % 400);
        let x = if i / 400 % 2 == 0 {
            along
        } else {
            400.0 - along
        };
        Point3::new(x, 50.0 + f64::from(i % 2), 0.2)
    };
    let line = |i| Line::new(point(i), point(i + 1)).into();
    let mut steps = vec![hot()];
    steps.extend((0..1_000_000).map(|i| wall(line(i), Profile::constant(0.4))));
    let program = Program {
        steps,
        ..Program::default()
    };
    let tolerance = Tolerance::default();
    let start = std::time::Instant::now();
    let verified = verify(&program, &machine(), &tolerance).unwrap();
    let checked = start.elapsed();
    let text = write(&verified, &settings(true), &tolerance).unwrap();
    let written = start.elapsed() - checked;
    eprintln!(
        "verify {checked:?}, write {written:?}, {} bytes",
        text.len()
    );
}

#[test]
fn rounding_does_not_add_up() {
    // Each of the 10000 lines needs 0.00033 mm of filament more than what can be written.
    let point = |i: i32| Point3::new(100.0 + 0.011 * f64::from(i), 100.0, 0.2);
    let line = |i| Line::new(point(i), point(i + 1)).into();
    let mut steps = vec![hot()];
    steps.extend((0..10_000).map(|i| wall(line(i), Profile::constant(0.4))));
    let program = Program {
        steps,
        ..Program::default()
    };
    let tolerance = Tolerance::default();
    let verified = verify(&program, &machine(), &tolerance).unwrap();
    let text = write(&verified, &settings(false), &tolerance).unwrap();
    let volume: f64 = moves(&text).iter().map(|m| m.volume).sum();
    assert!((volume - verified.statistics().total().volume).abs() < 1e-4);
}

#[test]
fn impossible_settings_are_rejected() {
    let program = Program::default();
    let tolerance = Tolerance::default();
    let verified = verify(&program, &machine(), &tolerance).unwrap();
    let thin = Settings {
        filament_diameter: 0.0,
        ..settings(true)
    };
    let error = write(&verified, &thin, &tolerance).unwrap_err();
    assert_eq!(error, WriteError::FilamentDiameter { diameter: 0.0 });
    let backwards = Settings {
        retraction: Retraction {
            length: -1.0,
            speed: 30.0,
        },
        ..settings(true)
    };
    let error = write(&verified, &backwards, &tolerance).unwrap_err();
    assert!(matches!(error, WriteError::Retraction { .. }));
    let fine = Tolerance {
        output: 0.002,
        ..tolerance
    };
    let error = write(&verified, &settings(true), &fine).unwrap_err();
    assert_eq!(error, WriteError::ToleranceTooFine { output: 0.002 });
}

#[test]
fn a_dry_run_follows_the_same_path_at_the_same_speeds() {
    let ring = ring();
    let program = verify(&ring, &machine(), &Tolerance::default()).unwrap();
    for dialect in [Dialect::Marlin, Dialect::Klipper, Dialect::Printhor] {
        let settings = Settings {
            dialect,
            ..settings(true)
        };
        let text = write(&program, &settings, &Tolerance::default()).unwrap();
        let moves = |text: &str| {
            let commands = parse(text, DIAMETER).unwrap().into_iter();
            let moves = commands.filter_map(|command| match command {
                Command::Move(movement) => Some(movement),
                Command::Event(Event::Temperature { celsius, .. }) => {
                    assert!(celsius == 0.0 || text.contains('E'));
                    None
                }
                Command::Event(_) => None,
            });
            moves.collect::<Vec<_>>()
        };
        let (wet, dry) = (moves(&text), moves(&rehearse(&text).unwrap()));
        assert!(wet.len() > 4 && wet.len() == dry.len());
        for (wet, dry) in wet.into_iter().zip(dry) {
            assert_eq!(dry, Move { volume: 0.0, ..wet });
        }
    }
}

/// A print with its preparation: heat, home, one bead, and everything off.
fn whole() -> Program {
    let heat = |heater, celsius, wait| {
        Step::Event(Event::Temperature {
            heater,
            celsius,
            wait,
        })
    };
    let bead = Line::new(
        Point3::new(150.0, 150.0, 0.2),
        Point3::new(200.0, 150.0, 0.2),
    );
    Program {
        steps: vec![
            heat(Heater::Bed, 60.0, true),
            Step::Event(Event::Home),
            heat(Heater::Nozzle, 210.0, true),
            // As the planner does before the first travel.
            Step::Event(Event::Retract),
            Step::Event(Event::Prime),
            wall(bead.into(), Profile::constant(0.45)),
            Step::Event(Event::Retract),
            Step::Travel(Travel {
                curve: Line::new(bead.end, Point3::new(200.0, 150.0, 9.0)).into(),
                speed: 10.0,
            }),
            heat(Heater::Nozzle, 0.0, false),
            heat(Heater::Bed, 0.0, false),
        ],
        ..Program::default()
    }
}

fn written(settings: &Settings) -> String {
    let (program, tolerance) = (whole(), Tolerance::default());
    let verified = verify(&program, &machine(), &tolerance).unwrap();
    let (text, lines) = write_with_lines(&verified, settings, &tolerance).unwrap();
    assert_eq!(lines.len(), program.steps.len());
    // The lines of a step are still found after those of the user.
    let text_lines: Vec<_> = text.lines().collect();
    assert!(
        text_lines[lines[5] as usize - 1].starts_with("G1 X200"),
        "{text}"
    );
    assert!(lines.is_sorted() && lines[9] as usize <= text_lines.len());
    text
}

fn codes(text: &str) -> Vec<&str> {
    let lines = text
        .lines()
        .map(|line| line.split(';').next().unwrap().trim());
    lines.filter(|line| !line.is_empty()).collect()
}

#[test]
fn volumes_describe_the_same_print_as_lengths() {
    let length = Settings {
        dialect: Dialect::Printhor,
        ..settings(true)
    };
    let volumetric = Settings {
        volumetric: true,
        ..length.clone()
    };
    let (text, other) = (written(&volumetric), written(&length));
    let all = codes(&text);
    let place = |code: &str| all.iter().position(|line| *line == code).unwrap();
    let first = all.iter().position(|line| line.contains('E')).unwrap();
    let last = all.iter().rposition(|line| line.contains('E')).unwrap();
    assert!(place("M200 S1 D1.75") < first && last < place("M200 S0"));
    // Work of 0.45 mm in width, and a retraction of 1 mm of filament with its area.
    assert!(text.contains(" E-2.40528 F1800"), "{text}");
    let (moves, others) = (moves(&text), moves(&other));
    assert_eq!(moves.len(), others.len());
    for (one, other) in moves.iter().zip(&others) {
        assert!((one.volume - other.volume).abs() < 1e-4);
        assert_eq!((&one.curve, one.speed), (&other.curve, other.speed));
    }
    // The others do not have it.
    for dialect in [Dialect::Marlin, Dialect::Klipper] {
        let text = written(&Settings {
            dialect,
            ..volumetric.clone()
        });
        assert!(!text.contains("M200"));
    }
}

#[test]
fn the_commands_of_the_user_come_around_the_print() {
    let with = |start: &str, end: &str| Settings {
        dialect: Dialect::Printhor,
        volumetric: true,
        start: start.to_owned(),
        end: end.to_owned(),
        ..settings(true)
    };
    // What they do not do comes before them.
    let text = written(&with("G29 ; mesh\nM104 S150\n", "M84 X Y\n"));
    let all = codes(&text);
    assert_eq!(
        all[..15],
        [
            "G21",
            "G90",
            "M83",
            "M190 R60",
            "G28",
            "G29",
            "M104 S150",
            "M109 R210",
            "G21",
            "G90",
            "M83",
            "M200 S1 D1.75",
            "G1 E-2.40528 F1800",
            "G1 E2.40528",
            "G0 X150 Y150 Z0.2 F2400",
        ][..],
        "{text}"
    );
    assert_eq!(
        all[all.len() - 4..],
        ["M200 S0", "M84 X Y", "M104 S0", "M140 S0"]
    );
    // Nothing is done twice.
    let text = written(&with("M190 S50\nM109 S200\nG28 O", ""));
    assert_eq!(
        codes(&text)[3..9],
        ["M190 S50", "M109 S200", "G28 O", "G21", "G90", "M83"],
        "{text}"
    );
}

#[test]
fn the_firmware_retracts_and_advances_if_the_user_wants_it() {
    let length = written(&settings(true));
    for (dialect, advance) in [
        (Dialect::Marlin, "M900 K0.05"),
        (Dialect::Printhor, "M900 K0.05"),
        (Dialect::Klipper, "SET_PRESSURE_ADVANCE ADVANCE=0.05"),
    ] {
        let wanted = Settings {
            dialect,
            volumetric: true,
            pressure_advance: Some(0.05),
            firmware_retraction: true,
            ..settings(true)
        };
        let text = written(&wanted);
        let all = codes(&text);
        let place = |code: &str| all.iter().position(|line| *line == code).unwrap();
        // Once, before anything that it changes.
        assert!(
            place(advance) < place("G10") && place("G10") < place("G11"),
            "{text}"
        );
        assert_eq!(all.iter().filter(|line| **line == advance).count(), 1);
        assert!(!text.contains("G1 E"), "{text}");
        // It is the same print, and a dry run has nothing of this.
        let (moves, others) = (moves(&text), moves(&length));
        assert_eq!(moves.len(), others.len());
        for (one, other) in moves.iter().zip(&others) {
            assert!((one.volume - other.volume).abs() < 1e-4);
            assert_eq!((&one.curve, one.speed), (&other.curve, other.speed));
        }
        let dry = rehearse(&text).unwrap();
        assert!(
            ["G10", "G11", "ADVANCE", "M900", "M200"]
                .iter()
                .all(|code| !dry.contains(code))
        );
    }
    let off = Settings {
        pressure_advance: Some(0.0),
        ..settings(true)
    };
    assert!(written(&off).contains("M900 K0 ;"));
    assert!(!length.contains("M900"));
    let wrong = Settings {
        pressure_advance: Some(-1.0),
        ..settings(true)
    };
    let (program, tolerance) = (whole(), Tolerance::default());
    let verified = verify(&program, &machine(), &tolerance).unwrap();
    let error = write(&verified, &wrong, &tolerance).unwrap_err();
    assert_eq!(error, WriteError::PressureAdvance { factor: -1.0 });
}

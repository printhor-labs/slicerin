//! Tests of what changes the form of a solid: finished edges, sweeps, details and resolution.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use crate::testing::{assert_close, hash};
use crate::{
    Affine3, Arc2, Arc3, Bezier, Bounds3, Curve, Curve2, Curve3, Deformation, EdgeKind, FillRule,
    Finish, Frame, Line, Plane, Point2, Point3, Region2, SharpLine, Solid, SolidError, Sweep,
    Thread, Tolerance, Vec3,
};

const EXACT: Tolerance = Tolerance {
    grid: 1e-6,
    chord: 1e-3,
    fit: 1e-2,
    output: 1e-2,
};
const SHARP: f64 = 0.6;

fn block(size: [f64; 3], at: [f64; 3]) -> Solid {
    let [x, y, z] = at;
    let solid = Solid::cuboid(size, &EXACT).unwrap();
    let place = Affine3::translation(Vec3::new(x, y, z));
    solid.transformed(place, &EXACT).unwrap()
}

/// Sound, and with a volume within the tolerance.
fn check(solid: &Solid, volume: f64) {
    assert!(solid.is_closed());
    assert_eq!(solid.defects(), []);
    assert_close!(solid.volume(), volume, solid.surface_area() * EXACT.fit);
}

fn finished(solid: &Solid, finish: Finish, choose: impl Fn(&SharpLine) -> bool) -> Solid {
    solid.finished(finish, SHARP, choose, &EXACT).unwrap()
}

/// What a round edge of a right angle loses for each mm.
fn sliver(radius: f64) -> f64 {
    radius * radius * (1.0 - PI / 4.0)
}

fn is_vertical(line: &SharpLine) -> bool {
    line.points.iter().all(|p| {
        let first = line.points[0];
        (p.x - first.x).abs() + (p.y - first.y).abs() < 1e-6
    })
}

#[test]
fn sharp_lines_follow_circles_and_stop_at_corners() {
    let cube = block([10.0; 3], [0.0; 3]);
    let lines = cube.sharp_lines(SHARP, &EXACT);
    assert_eq!(lines.len(), 12);
    for line in &lines {
        assert_eq!((line.kind, line.points.len()), (EdgeKind::Outer, 2));
        assert_close!(line.angle, FRAC_PI_2, 1e-9);
    }
    let rod = Solid::cone(3.0, 3.0, 20.0, &EXACT).unwrap();
    assert_eq!(rod.sharp_lines(SHARP, &EXACT).len(), 2);
    assert!(
        rod.sharp_lines(SHARP, &EXACT)
            .iter()
            .all(|line| line.is_closed)
    );
    let peg = cube.union(&rod, &EXACT).unwrap();
    let lines = peg.sharp_lines(SHARP, &EXACT);
    let inner = lines.iter().filter(|line| line.kind == EdgeKind::Inner);
    assert_eq!((inner.count(), lines.len()), (1, 14));
}

#[test]
fn all_edges_of_a_box_become_round() {
    let round = finished(
        &block([20.0, 16.0, 10.0], [0.0; 3]),
        Finish::Round(2.0),
        |_| true,
    );
    // A smaller box and a ball that rolls around it.
    let (a, b, c, r) = (16.0, 12.0, 6.0, 2.0);
    let volume = a * b * c
        + 2.0 * r * (a * b + b * c + c * a)
        + PI * r * r * (a + b + c)
        + 4.0 / 3.0 * PI * r * r * r;
    check(&round, volume);
    assert_eq!(round.shells(), 1);
    assert_close!(round.bounds().size().x, 20.0, 1e-9);
}

#[test]
fn one_edge_and_a_rim_can_be_chosen() {
    let cube = block([20.0; 3], [0.0; 3]);
    let is_first = |line: &SharpLine| is_vertical(line) && line.points[0].x > 0.0;
    check(
        &finished(&cube, Finish::Round(4.0), is_first),
        8000.0 - 2.0 * 20.0 * sliver(4.0),
    );
    check(
        &finished(&cube, Finish::Chamfer(4.0), is_first),
        8000.0 - 2.0 * 20.0 * 8.0,
    );
    // The top, with mitres at its corners: a frustum of four sides.
    let is_top = |line: &SharpLine| line.points.iter().all(|p| p.z > 19.0);
    let area = |side: f64| side * side;
    let top = (area(20.0) + area(16.0) + 20.0 * 16.0) / 3.0 * 2.0;
    check(
        &finished(&cube, Finish::Chamfer(2.0), is_top),
        400.0 * 18.0 + top,
    );
}

#[test]
fn round_rims_stay_round() {
    // The second theorem of Pappus: the sliver turns around the axis.
    let (radius, r) = (8.0, 1.5);
    let depth = r * (10.0 - 3.0 * PI) / (12.0 - 3.0 * PI); // Centroid, from the edge.
    let rod = Solid::cone(radius, radius, 10.0, &EXACT).unwrap();
    let removed = TAU * (radius - depth) * sliver(r);
    check(
        &finished(&rod, Finish::Round(r), |_| true),
        PI * 640.0 - 2.0 * removed,
    );
    // A hole loses outwards, and a boss gains.
    let plate = block([40.0, 40.0, 10.0], [0.0; 3]);
    let drilled = plate.difference(&rod, &EXACT);
    let is_rim = |line: &SharpLine| line.is_closed && line.points[0].z > 5.0;
    let lost = TAU * (radius + depth) * sliver(r);
    check(
        &finished(&drilled.unwrap(), Finish::Round(r), is_rim),
        16000.0 - PI * 640.0 - lost,
    );
    let boss = rod.transformed(Affine3::translation(Vec3::Z * 8.0), &EXACT);
    let boss = plate.union(&boss.unwrap(), &EXACT).unwrap();
    let is_inner = |line: &SharpLine| line.kind == EdgeKind::Inner;
    check(
        &finished(&boss, Finish::Round(r), is_inner),
        16000.0 + PI * 512.0 + lost,
    );
}

#[test]
fn a_rim_with_round_corners_can_be_finished_too() {
    let plate = block([40.0, 30.0, 10.0], [0.0; 3]);
    let plate = finished(&plate, Finish::Round(5.0), is_vertical);
    let volume = 12000.0 - 4.0 * 10.0 * sliver(5.0);
    check(&plate, volume);
    let is_top = |line: &SharpLine| line.points.iter().all(|p| p.z > 9.0);
    for (finish, area, depth) in [
        (Finish::Chamfer(1.0), 0.5, 1.0 / 3.0),
        (
            Finish::Round(2.0),
            sliver(2.0),
            2.0 * (10.0 - 3.0 * PI) / (12.0 - 3.0 * PI),
        ),
    ] {
        // Pappus again: the straight sides, and four quarters of a circle.
        let length = 100.0 + TAU * (5.0 - depth);
        check(&finished(&plate, finish, is_top), volume - area * length);
    }
}

#[test]
fn inner_and_outer_edges_of_a_bracket_fit_together() {
    let bracket = block([40.0, 20.0, 6.0], [20.0, 0.0, 0.0])
        .union(&block([6.0, 20.0, 40.0], [3.0, 0.0, 0.0]), &EXACT)
        .unwrap();
    let volume = bracket.volume();
    let inner = finished(&bracket, Finish::Round(3.0), |line| {
        line.kind == EdgeKind::Inner
    });
    check(&inner, volume + 20.0 * sliver(3.0));
    for finish in [Finish::Round(2.0), Finish::Chamfer(1.0)] {
        let all = finished(&bracket, finish, |_| true);
        assert!(all.is_closed() && all.defects().is_empty(), "{finish:?}");
        assert_eq!(all.shells(), 1);
        assert!(all.volume() < volume && all.volume() > 0.9 * volume);
    }
}

#[test]
fn edges_of_curved_faces_are_found_by_iteration() {
    // A ball cut in half has an edge between a flat and a round face.
    let ball = Solid::ball(10.0, &EXACT).unwrap();
    let plane = Plane::from_normal(Point3::ORIGIN, -Vec3::Z).unwrap();
    let half = ball.behind(plane, &EXACT).unwrap();
    let round = finished(&half, Finish::Round(2.0), |_| true);
    assert!(round.is_closed() && round.defects().is_empty());
    // The ball that rolls inside touches the floor at √(8² - 2²) from the axis.
    let flat = round.section(
        &Frame::from_normal(Point3::new(0.0, 0.0, 0.005), Vec3::Z).unwrap(),
        &EXACT,
    );
    let reach = flat.unwrap().region.bounds(1e-3).unwrap().max().x;
    assert_close!(reach, 60.0_f64.sqrt(), 0.25);
    assert!(round.volume() < half.volume());
}

#[test]
fn what_is_not_possible_is_an_error() {
    let cube = block([10.0; 3], [0.0; 3]);
    let result = cube.finished(Finish::Round(30.0), SHARP, |_| true, &EXACT);
    assert!(
        matches!(result, Err(SolidError::RadiusTooLarge { .. })),
        "{result:?}"
    );
    let result = cube.finished(Finish::Round(1.0), SHARP, |_| false, &EXACT);
    assert_eq!(result, Err(SolidError::NoEdges));
}

fn disc(radius: f64) -> Region2 {
    let circle = Curve2::from(Arc2::circle(Point2::ORIGIN, radius).unwrap());
    let loops = [circle.into()];
    Region2::from_loops(&loops, FillRule::NonZero, &EXACT)
        .unwrap()
        .region
}

fn line(from: [f64; 3], to: [f64; 3]) -> Curve3 {
    let [from, to] = [from, to].map(|[x, y, z]| Point3::new(x, y, z));
    Line::new(from, to).into()
}

#[test]
fn areas_follow_paths_with_corners_curves_and_helices() {
    let still = Sweep::default();
    let area = PI * 4.0;
    // A mitre joint keeps the length of the middle line.
    let path = [
        line([0.0; 3], [0.0, 0.0, 20.0]),
        line([0.0, 0.0, 20.0], [30.0, 0.0, 20.0]),
    ];
    let pipe = Solid::sweep(&disc(2.0), &path, &still, &EXACT).unwrap();
    check(&pipe, area * 50.0);
    assert_close!(pipe.bounds().min().z, 0.0, 1e-9);
    // Pappus: also for a helix, and for a smooth curve in space.
    let turn = Arc2::new(Point2::ORIGIN, 10.0, 0.0, TAU).unwrap();
    let turns = (0..3).map(|i| {
        let frame = Frame::from_normal(Point3::new(0.0, 0.0, 6.0 * f64::from(i)), Vec3::Z);
        Curve3::from(Arc3::new(turn, frame.unwrap(), 6.0).unwrap())
    });
    let spring: Vec<Curve3> = turns.collect();
    let length: f64 = spring.iter().map(|curve| curve.length(1e-6)).sum();
    let spring = Solid::sweep(&disc(2.0), &spring, &still, &EXACT).unwrap();
    check(&spring, area * length);
    let points = [
        [0.0, 0.0, 0.0],
        [30.0, 0.0, 0.0],
        [30.0, 30.0, 10.0],
        [0.0, 30.0, 40.0],
    ];
    let curve = Bezier::new(points.map(|[x, y, z]| Point3::new(x, y, z)));
    let length = curve.length(1e-6);
    let horn = Solid::sweep(&disc(2.0), &[curve.into()], &still, &EXACT).unwrap();
    check(&horn, area * length);
}

#[test]
fn a_closed_path_gives_a_ring_and_areas_may_change() {
    let circle = Arc2::circle(Point2::ORIGIN, 10.0).unwrap();
    let ring = [Arc3::new(circle, Frame::WORLD, 0.0).unwrap().into()];
    let ring = Solid::sweep(&disc(3.0), &ring, &Sweep::default(), &EXACT).unwrap();
    check(&ring, 180.0 * PI * PI);
    let path = [line([0.0; 3], [0.0, 0.0, 12.0])];
    let narrower = Sweep {
        end_scale: 0.5,
        ..Sweep::default()
    };
    let cone = Solid::sweep(&disc(6.0), &path, &narrower, &EXACT).unwrap();
    check(&cone, PI * 12.0 / 3.0 * (36.0 + 18.0 + 9.0));
    let square = block([8.0, 8.0, 1.0], [0.0; 3]);
    let square = square.section(
        &Frame::from_normal(Point3::new(0.0, 0.0, 0.5), Vec3::Z).unwrap(),
        &EXACT,
    );
    let twisted = Sweep {
        twist: PI,
        ..Sweep::default()
    };
    let twisted = Solid::sweep(&square.unwrap().region, &path, &twisted, &EXACT).unwrap();
    check(&twisted, 64.0 * 12.0);
    // The pipe would cross itself.
    let tight = Arc2::new(Point2::ORIGIN, 1.0, 0.0, PI).unwrap();
    let tight = [Arc3::new(tight, Frame::WORLD, 0.0).unwrap().into()];
    let result = Solid::sweep(&disc(3.0), &tight, &Sweep::default(), &EXACT);
    assert!(matches!(result, Err(SolidError::TightBend { .. })));
}

#[test]
fn threads_have_the_volume_of_their_profile_and_fit() {
    assert_eq!([3.0, 8.0, 9.0].map(Thread::coarse_pitch), [0.5, 1.25, 1.25]);
    let m8 = Thread {
        diameter: 8.0,
        pitch: 1.25,
        length: 10.0,
        clearance: 0.0,
        is_left_handed: false,
        has_lead_in: false,
    };
    // Each cut across the axis looks the same: the mean of the squared radius over a pitch.
    let volume = |thread: &Thread| {
        let depth = 5.0 / 16.0 * 3.0_f64.sqrt() * thread.pitch;
        let c = thread.clearance;
        let (high, wider) = (thread.diameter / 2.0 + c, c / 3.0_f64.sqrt());
        let low = high - depth;
        let (crest, root) = (
            thread.pitch / 8.0 + 2.0 * wider,
            thread.pitch / 4.0 - 2.0 * wider,
        );
        let flanks = thread.pitch - crest - root;
        let mean = crest * high * high
            + root * low * low
            + flanks * (high * high + high * low + low * low) / 3.0;
        PI * thread.length * mean / thread.pitch
    };
    for thread in [
        m8,
        Thread {
            is_left_handed: true,
            clearance: 0.1,
            ..m8
        },
    ] {
        check(&Solid::thread(&thread, &EXACT).unwrap(), volume(&thread));
    }
    let short = Thread {
        has_lead_in: true,
        ..m8
    };
    let screw = Solid::thread(&short, &EXACT).unwrap();
    assert!(screw.volume() < volume(&m8));
    // A nut with clearance does not touch the screw, but one without the right pitch does.
    let hole = |pitch: f64| {
        let thread = Thread {
            clearance: 0.1,
            pitch,
            length: 30.0,
            ..m8
        };
        let hole = Solid::thread(&thread, &EXACT).unwrap();
        // Eight whole turns lower.
        let place = Affine3::translation(Vec3::Z * (-8.0 * pitch));
        hole.transformed(place, &EXACT).unwrap()
    };
    let outside = |pitch: f64| {
        screw
            .difference(&hole(pitch), &EXACT)
            .map(|solid| solid.volume())
    };
    assert_eq!(outside(1.25), Err(SolidError::Empty));
    assert!(outside(1.0).unwrap() > 1.0);
}

/// A cylinder with a few flat faces.
fn coarse(sides: usize) -> Solid {
    let coarse = Tolerance {
        fit: 5.0 * (1.0 - libm::cos(PI / sides as f64)) * 1.001,
        ..EXACT
    };
    Solid::cone(5.0, 5.0, 12.0, &coarse).unwrap()
}

#[test]
fn a_coarse_cylinder_becomes_round() {
    let before = coarse(16);
    let exact = PI * 300.0;
    let error = exact - before.volume();
    let after = before.refined(0.005, SHARP, &EXACT).unwrap();
    assert!(after.is_closed() && after.defects().is_empty());
    assert!(
        (exact - after.volume()).abs() < 0.1 * error,
        "{} {error}",
        after.volume()
    );
    // Its flat ends stay flat, and a box stays as it is.
    assert_eq!(after.bounds().size().z, 12.0);
    let ends = after.mesh().vertices().iter();
    assert!(ends.clone().all(|p| libm::hypot(p.x, p.y) < 5.03));
    let cube = block([10.0; 3], [0.0; 3]);
    let same = cube.refined(0.005, SHARP, &EXACT).unwrap();
    assert_eq!((same.volume(), same.mesh().triangles().len()), (1000.0, 12));
}

#[test]
fn a_flat_face_next_to_a_round_one_stays_flat() {
    let is_first = |line: &SharpLine| is_vertical(line) && line.points[0].x > 0.0;
    let cube = block([20.0; 3], [0.0; 3]);
    let round = finished(&cube, Finish::Round(4.0), is_first);
    let after = round.refined(0.002, SHARP, &EXACT).unwrap();
    check(&after, 8000.0 - 40.0 * sliver(4.0));
    let size = after.bounds().size();
    assert!(size.max_norm() < 20.001, "{size:?}");
}

#[test]
fn fewer_triangles_keep_the_form() {
    let fine = Solid::ball(10.0, &EXACT).unwrap();
    let rough = fine.simplified(0.1, &EXACT).unwrap();
    assert!(rough.is_closed() && rough.defects().is_empty());
    let count = |solid: &Solid| solid.mesh().triangles().len();
    assert!(
        count(&rough) * 3 < count(&fine),
        "{} of {}",
        count(&rough),
        count(&fine)
    );
    assert_close!(rough.volume(), fine.volume(), 0.1 * fine.surface_area());
    // Flat faces need no triangles in the middle, and textures already remove them.
    let cube = block([10.0; 3], [0.0; 3]);
    let divided = cube.textured(1.0, SHARP, None, |_, _| 0.0, &EXACT).unwrap();
    assert_close!(divided.volume(), 1000.0, 1e-3);
    assert!(count(&divided) < 40, "{}", count(&divided));
}

#[test]
fn the_largest_face_in_a_direction_is_found() {
    let cube = block([20.0, 10.0, 8.0], [5.0, 0.0, 0.0]);
    let find = |solid: &Solid, x: f64, y: f64, z: f64| {
        solid
            .face_towards(Vec3::new(x, y, z), None, &EXACT)
            .unwrap()
    };
    let front = find(&cube, 0.0, -1.0, 0.0);
    assert_eq!(front.center, Point3::new(5.0, -5.0, 4.0));
    assert_eq!((front.right, front.up), (Vec3::X, Vec3::Z));
    assert_eq!(
        (front.size, front.area, front.depth),
        ([20.0, 8.0], 160.0, 0.0)
    );
    let left = find(&cube, -2.0, 0.0, 0.0);
    assert_eq!(left.center, Point3::new(-5.0, 0.0, 4.0));
    assert_eq!((left.right, left.size), (-Vec3::Y, [10.0, 8.0]));
    assert_eq!(find(&cube, 0.0, 0.0, 1.0).up, Vec3::Y);

    // Only a part of a face, whose triangles are larger.
    let part = Bounds3::from_points([Point3::new(7.0, -9.0, 2.0), Point3::new(99.0, 9.0, 4.0)]);
    let part = cube.face_towards(-Vec3::Y, part, &EXACT).unwrap();
    assert!(part.center.is_close(Point3::new(11.0, -5.0, 3.0), 1e-9));
    assert_close!(part.size[0], 8.0, 1e-9);
    assert_close!(part.size[1], 2.0, 1e-9);

    // A ball on it has a smaller face, and a box can choose it.
    let ball = Solid::ball(4.0, &EXACT).unwrap();
    let up = Affine3::translation(Vec3::new(5.0, 0.0, 11.0));
    let both = cube
        .union(&ball.transformed(up, &EXACT).unwrap(), &EXACT)
        .unwrap();
    assert_eq!(find(&both, 0.0, -1.0, 0.0).center, front.center);
    let above = Bounds3::from_points([Point3::new(-9.0, -9.0, 8.1), Point3::new(19.0, 9.0, 99.0)]);
    let round = both.face_towards(-Vec3::Y, above, &EXACT).unwrap();
    assert_close!(round.center.y, -4.0, 0.3);
    assert!(round.depth > 0.5);
    assert_eq!(cube.face_towards(Vec3::X, above, &EXACT), None);
}

/// How far the points of a ball are from the round form, on average.
fn roughness(ball: &Solid) -> f64 {
    let points = ball.mesh().vertices();
    let off = points
        .iter()
        .map(|p| (p.distance(Point3::ORIGIN) - 10.0).abs());
    off.sum::<f64>() / points.len() as f64
}

/// A wave with this height and length in all directions.
fn wave(point: Point3, height: f64, length: f64) -> f64 {
    let at = |x: f64| libm::sin(TAU * x / length);
    height * at(point.x) * at(point.y + 0.3) * at(point.z + 0.7)
}

#[test]
fn smoothing_removes_what_is_narrow_and_keeps_what_is_wide() {
    let ball = Solid::ball(10.0, &EXACT).unwrap();
    let rough = |length: f64| {
        let height = |p: Point3, _: Vec3| wave(p, 0.2, length);
        ball.textured(0.5, SHARP, None, height, &EXACT).unwrap()
    };
    let narrow = rough(2.0);
    let smooth = narrow.smoothed(3.0, 1.0, None, &EXACT).unwrap();
    assert!(smooth.is_closed());
    assert_eq!(smooth.defects(), []);
    assert!(roughness(&narrow) > 0.04, "{}", roughness(&narrow));
    assert!(roughness(&smooth) < 0.01, "{}", roughness(&smooth));
    // Averaging would make it smaller.
    assert_close!(smooth.volume(), ball.volume(), 0.003 * ball.volume());
    let wide = rough(20.0);
    let kept = wide.smoothed(2.0, 1.0, None, &EXACT).unwrap();
    assert_close!(roughness(&kept), roughness(&wide), 0.05 * roughness(&wide));
}

#[test]
fn smoothing_keeps_flat_faces_and_sharp_edges() {
    let cube = block([20.0; 3], [0.0; 3]);
    let same = cube.smoothed(3.0, 1.0, None, &EXACT).unwrap();
    check(&same, 8000.0);
    assert_eq!(same.sharp_lines(SHARP, &EXACT).len(), 12);

    // Only the top is rough, and only one half of it becomes smooth.
    let height = |p: Point3, normal: Vec3| normal.z.max(0.0) * wave(p, 0.2, 2.0);
    let rough = cube.textured(0.5, SHARP, None, height, &EXACT).unwrap();
    let half = Bounds3::from_points(
        [[-20.0, -20.0, 5.0], [0.0, 20.0, 30.0]].map(|[x, y, z]| Point3::new(x, y, z)),
    );
    let smooth = rough.smoothed(3.0, 1.0, half, &EXACT).unwrap();
    let top = rough.bounds().max().z.min(20.0);
    let uneven = |solid: &Solid, side: f64| {
        let points = solid.mesh().vertices().iter();
        let inner =
            points.filter(|p| p.z > 15.0 && (2.0..8.0).contains(&(p.x * side)) && p.y.abs() < 8.0);
        inner.map(|p| (p.z - top).abs()).fold(0.0, f64::max)
    };
    assert!(uneven(&rough, -1.0) > 0.1 && uneven(&smooth, 1.0) > 0.1);
    assert!(uneven(&smooth, -1.0) < 0.03, "{}", uneven(&smooth, -1.0));
    assert!(smooth.bounds().min().z.abs() < 1e-6);
    let open = Solid::from_triangles(&[cube.mesh().corners().next().unwrap()], &EXACT);
    let open = open.unwrap().solid;
    assert_eq!(open.smoothed(3.0, 1.0, None, &EXACT), Err(SolidError::Open));
}

#[test]
fn deformations_keep_or_change_the_volume_as_expected() {
    let bar = block([6.0, 4.0, 40.0], [0.0; 3]);
    let change = |deformation| bar.deformed(Point3::ORIGIN, Vec3::Z, deformation, &EXACT);
    check(&change(Deformation::Twist(PI / 40.0)).unwrap(), 960.0);
    // The middle line keeps its length, so by Pappus the volume stays.
    let bent = change(Deformation::Bend(FRAC_PI_2 / 40.0, Vec3::X)).unwrap();
    check(&bent, 960.0);
    let radius = 40.0 / FRAC_PI_2;
    assert_close!(bent.bounds().max().x, radius, 0.02);
    let taper = change(Deformation::Taper(-0.5 / 40.0)).unwrap();
    check(&taper, 24.0 * 40.0 / 3.0 * (1.0 + 0.5 + 0.25));
    let folded = change(Deformation::Bend(1.0, Vec3::X));
    assert!(matches!(folded, Err(SolidError::TightBend { .. })));
}

#[test]
fn details_disappear_and_faces_become_flat() {
    let plate = block([40.0, 30.0, 6.0], [0.0; 3]);
    let drill = |x: f64| {
        let rod = Solid::cone(3.0, 3.0, 8.0, &EXACT).unwrap();
        rod.transformed(Affine3::translation(Vec3::new(x, 0.0, -1.0)), &EXACT)
            .unwrap()
    };
    let boss = |x: f64| {
        let rod = Solid::cone(2.0, 2.0, 3.0, &EXACT).unwrap();
        rod.transformed(Affine3::translation(Vec3::new(x, 8.0, 5.0)), &EXACT)
            .unwrap()
    };
    let part = plate.difference(&drill(-10.0), &EXACT).unwrap();
    let one_hole = part.volume();
    let part = part.difference(&drill(10.0), &EXACT).unwrap();
    let part = part.union(&boss(10.0), &EXACT).unwrap();
    let corner = |x: f64, y: f64, z: f64| Bounds3::from_point(Point3::new(x, y, z));
    // The hole and the boss on the right.
    let near = corner(5.0, -5.0, -1.0).union(corner(15.0, 12.0, 20.0));
    let clean = part.without_details(near, &EXACT).unwrap();
    assert!(clean.is_closed() && clean.defects().is_empty());
    assert_close!(clean.volume(), one_hole, 1e-6);
    let nothing = corner(-1.0, -1.0, 2.0).union(corner(1.0, 1.0, 3.0));
    assert_eq!(
        part.without_details(nothing, &EXACT),
        Err(SolidError::Detail)
    );

    // A wavy top becomes flat, and the holes stay.
    let wave = |p: Point3, n: Vec3| if n.z > 0.9 { 0.3 * libm::sin(p.x) } else { 0.0 };
    let wavy = part.textured(1.0, SHARP, None, wave, &EXACT).unwrap();
    let top = Plane::from_normal(Point3::new(0.0, 0.0, 6.0), Vec3::Z).unwrap();
    let flat = wavy.flattened(top, 2.5, None, &EXACT).unwrap();
    // The boss rises less than that, so it disappears too.
    let holes = 2.0 * 54.0 * PI;
    check(&flat, 7200.0 - holes);
    assert_close!(flat.bounds().max().z, 6.0, 1e-6);
}

#[test]
fn only_hollows_within_reach_are_filled() {
    let plate = block([20.0, 20.0, 2.0], [0.0; 3]);
    let top = Plane::from_normal(Point3::new(0.0, 0.0, 2.0), Vec3::Z).unwrap();
    // A pit with steep walls that ends in a point, so nothing in it looks up.
    let cone = |x: f64, depth: f64| {
        let cone = Solid::cone(0.0, 0.3, depth + 1.0, &EXACT).unwrap();
        let place = Affine3::translation(Vec3::new(x, 0.0, 2.0 - depth));
        cone.transformed(place, &EXACT).unwrap()
    };
    let shallow = plate.difference(&cone(-5.0, 0.8), &EXACT).unwrap();
    let both = shallow.difference(&cone(5.0, 1.5), &EXACT).unwrap();
    let deep = plate.difference(&cone(5.0, 1.5), &EXACT).unwrap();
    let flat = both.flattened(top, 1.0, None, &EXACT).unwrap();
    assert_close!(flat.volume(), deep.volume(), 1e-6);
    // The other side stays, even if it is within reach.
    let flat = both.flattened(top, 5.0, None, &EXACT).unwrap();
    assert_close!(flat.volume(), 800.0, 1e-6);
}

/// Update the numbers only when an algorithm changes on purpose.
#[test]
fn results_are_identical_on_every_platform() {
    let cube = block([20.0; 3], [0.0; 3]);
    let round = finished(&cube, Finish::Round(2.0), |_| true);
    let m6 = Thread {
        diameter: 6.0,
        pitch: 1.0,
        length: 4.0,
        clearance: 0.1,
        is_left_handed: false,
        has_lead_in: true,
    };
    let turn = Arc2::new(Point2::ORIGIN, 10.0, 0.0, TAU).unwrap();
    let turn = [Arc3::new(turn, Frame::WORLD, 6.0).unwrap().into()];
    let bend = Deformation::Bend(0.02, Vec3::X);
    let results = [
        Solid::thread(&m6, &EXACT).unwrap(),
        Solid::sweep(&disc(2.0), &turn, &Sweep::default(), &EXACT).unwrap(),
        round
            .deformed(Point3::ORIGIN, Vec3::Z, bend, &EXACT)
            .unwrap(),
        coarse(16).refined(0.005, SHARP, &EXACT).unwrap(),
        Solid::ball(10.0, &EXACT)
            .unwrap()
            .simplified(0.1, &EXACT)
            .unwrap(),
        cube.textured(1.0, SHARP, None, |p, _| wave(p, 0.2, 3.0), &EXACT)
            .unwrap()
            .smoothed(2.0, 1.0, None, &EXACT)
            .unwrap(),
        round,
    ];
    let hashes = results.map(|solid| {
        let vertices = solid.mesh().vertices().iter();
        let numbers: Vec<f64> = vertices.flat_map(|p| [p.x, p.y, p.z]).collect();
        hash(&numbers)
    });
    let expected = [
        12_806_560_051_592_255_750,
        9_564_704_262_427_712_397,
        13_763_621_664_190_104_269,
        5_254_651_518_726_747_896,
        14_790_388_354_891_249_712,
        7_279_680_733_300_150_299,
        18_169_146_587_442_800_237,
    ];
    assert_eq!(hashes, expected);
}

/// A file only has flat pieces of a round face, so that the angle at its edge changes from side to side.
#[test]
fn the_edges_of_a_round_face_of_a_file_are_finished() {
    const RADIUS: f64 = 10.0;
    const AWAY: f64 = 5.0;
    let (rows, columns) = (24, 50);
    let place = |row: usize, column: usize| {
        let up = PI * row as f64 / rows as f64;
        let around = TAU * (column % columns) as f64 / columns as f64;
        let flat = RADIUS * libm::sin(up);
        let (x, y) = (flat * libm::cos(around), flat * libm::sin(around));
        Point3::new(x, y, RADIUS * libm::cos(up))
    };
    let mut ball = Vec::new();
    for (row, column) in (0..rows).flat_map(|row| (0..columns).map(move |column| (row, column))) {
        let [a, b] = [row, row + 1].map(|row| place(row, column));
        let [c, d] = [row, row + 1].map(|row| place(row, column + 1));
        if row > 0 {
            ball.push([a, b, c]);
        }
        if row + 1 < rows {
            ball.push([b, d, c]);
        }
    }
    let ball = Solid::from_triangles(&ball, &EXACT).unwrap().solid;
    // Across the rows, so that each side of the rim is on another flat piece.
    let cap = ball
        .intersection(
            &block([60.0, 60.0, 60.0], [AWAY + 30.0, 0.0, -30.0]),
            &EXACT,
        )
        .unwrap();
    // What a ball that rolls along the rim of the exact shape does not reach, in thin discs.
    let round = |size: f64| {
        const DISCS: usize = 2000;
        let x = AWAY + size;
        let y = ((RADIUS - size) * (RADIUS - size) - x * x).sqrt();
        let thickness = (x * RADIUS / (RADIUS - size) - AWAY) / DISCS as f64;
        let ring = |disc: usize| {
            let at = AWAY + thickness * (disc as f64 + 0.5);
            let inside = y + (size * size - (at - x) * (at - x)).max(0.0).sqrt();
            PI * (RADIUS * RADIUS - at * at - inside * inside) * thickness
        };
        (0..DISCS).map(ring).sum::<f64>()
    };
    // Nearly: the ball is taken as flat across the chamfer.
    let flat = |size: f64| {
        let turn = PI - libm::acos(AWAY / RADIUS);
        let rim = TAU * (RADIUS * RADIUS - AWAY * AWAY).sqrt();
        size * size * libm::sin(turn) / 2.0 * rim
    };
    for size in [0.2, 0.5, 1.0] {
        for (finish, expected, error) in [
            (Finish::Round(size), round(size), 0.06),
            (Finish::Chamfer(size), flat(size), 0.15),
        ] {
            let solid = finished(&cap, finish, |_| true);
            assert!(solid.is_closed());
            assert_eq!(solid.defects(), []);
            assert_close!((cap.volume() - solid.volume()) / expected, 1.0, error);
        }
    }
}

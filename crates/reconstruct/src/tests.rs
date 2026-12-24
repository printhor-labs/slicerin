//! Clouds of known solids, whose reconstruction is compared with the original.

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use slicerin_kernel::Rotation3;

use super::*;

/// A sequence of numbers from 0 to 1 that is the same everywhere.
///
/// # References
///
/// - [Permuted congruential generator](https://en.wikipedia.org/wiki/Permuted_congruential_generator)
struct Random(u64);

impl Random {
    fn next(&mut self) -> f64 {
        let state = self.0;
        self.0 = state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        let mixed = (((state >> 18) ^ state) >> 27) as u32;
        f64::from(mixed.rotate_right((state >> 59) as u32)) / f64::from(u32::MAX)
    }

    /// About normal, with a standard deviation of one.
    fn normal(&mut self) -> f64 {
        (0..12).map(|_| self.next()).sum::<f64>() - 6.0
    }
}

/// Points spread evenly over a solid, moved by some noise.
fn scan(solid: &Solid, count: usize, noise: f64, keep: impl Fn(Point3) -> bool) -> PointCloud {
    measured(solid.mesh().corners().collect(), count, noise, keep)
}

/// What a scanner sees from far away in this direction.
fn side(solid: &Solid, count: usize, noise: f64, from: Vec3) -> PointCloud {
    let from = from.normalized().unwrap();
    let triangles = solid.mesh().corners().filter(|[a, b, c]| {
        let normal = (*b - *a).cross(*c - *a);
        normal.dot(from) > 0.2 * normal.norm()
    });
    measured(triangles.collect(), count, noise, |_| true)
}

fn measured(
    triangles: Vec<[Point3; 3]>,
    count: usize,
    noise: f64,
    keep: impl Fn(Point3) -> bool,
) -> PointCloud {
    let mut sums = Vec::new();
    let mut total = 0.0;
    for [a, b, c] in &triangles {
        total += (*b - *a).cross(*c - *a).norm() / 2.0;
        sums.push(total);
    }
    let mut random = Random(7);
    let mut points = Vec::new();
    while points.len() < count {
        let place = random.next() * total;
        let index = sums.partition_point(|sum| *sum < place).min(sums.len() - 1);
        let [a, b, c] = triangles[index];
        let (mut s, mut t) = (random.next(), random.next());
        if s + t > 1.0 {
            (s, t) = (1.0 - s, 1.0 - t);
        }
        let shift = Vec3::new(random.normal(), random.normal(), random.normal()) * noise;
        let point = a + (b - a) * s + (c - a) * t;
        if keep(point) {
            points.push(point + shift);
        }
    }
    PointCloud {
        points,
        normals: Vec::new(),
    }
}

fn cuboid(size: [f64; 3]) -> Solid {
    Solid::cuboid(size, &Tolerance::default()).unwrap()
}

fn moved(solid: &Solid, x: f64, y: f64, z: f64) -> Solid {
    let shift = Affine3::translation(Vec3::new(x, y, z));
    solid.transformed(shift, &Tolerance::default()).unwrap()
}

/// A plate with a wall on it and a hole through it: sharp and inner edges, and a narrow part.
fn bracket() -> Solid {
    let tolerance = Tolerance::default();
    let plate = cuboid([60.0, 40.0, 8.0]);
    let wall = moved(&cuboid([8.0, 40.0, 40.0]), -26.0, 0.0, 0.0);
    let hole = Solid::cone(6.0, 6.0, 20.0, &tolerance).unwrap();
    let hole = moved(&hole, 12.0, 0.0, -5.0);
    let solid = plate.union(&wall, &tolerance).unwrap();
    solid.difference(&hole, &tolerance).unwrap()
}

fn build(scans: &[PointCloud], options: &Options) -> Reconstruction {
    let made = reconstruct(scans, options, &Tolerance::default(), &mut |_| Ok(())).unwrap();
    assert!(made.solid.is_closed(), "{:?}", made.solid.defects());
    assert!(made.solid.volume() > 0.0);
    made
}

/// The distances of some points of one surface from another one, the smallest first.
fn apart(from: &Solid, to: &Solid) -> Vec<f64> {
    // With the box of each triangle, because comparing all takes long.
    let to = to
        .mesh()
        .corners()
        .map(|corners| (corners, Bounds3::from_points(corners).unwrap()));
    let to: Vec<_> = to.collect();
    let points = scan(from, 1000, 0.0, |_| true).points;
    let distances = points.iter().map(|&point| {
        to.iter().fold(f64::INFINITY, |nearest, (corners, bounds)| {
            let outside = (bounds.min() - point)
                .max(point - bounds.max())
                .max(Vec3::ZERO);
            if outside.max_norm() >= nearest {
                return nearest;
            }
            nearest.min(distance(point, *corners))
        })
    });
    let mut distances: Vec<f64> = distances.collect();
    distances.sort_by(f64::total_cmp);
    distances
}

/// The distance between two surfaces, in both directions: that of half of the points, of 99 of 100
/// and of all.
fn between(a: &Solid, b: &Solid) -> [f64; 3] {
    let (there, back) = (apart(a, b), apart(b, a));
    [500, 990, 999].map(|index| there[index].max(back[index]))
}

/// Measures the distance between a solid and its reconstruction from noisy points. The bounds are
/// those of `docs/decisions/0013-point-clouds.md`.
fn check(name: &str, solid: &Solid) {
    for noise in [0.0, 0.1, 0.3] {
        let cloud = scan(solid, 8000, noise, |_| true);
        let made = build(&[cloud], &Options::default());
        let [usual, most, all] = between(solid, &made.solid);
        let volume = made.solid.volume() / solid.volume();
        let detail = made.report.detail;
        let found = format!(
            "{name}, noise {noise}, details {detail:.2}: half {usual:.3}, 99 of 100 {most:.3}, \
             all {all:.3}, volume {volume:.3}"
        );
        assert_eq!(made.solid.shells(), 1);
        assert_eq!(made.report.gaps, []);
        assert!(usual <= 0.05 * detail + 0.35 * noise, "{found}");
        assert!(most <= 0.5 * detail + noise, "{found}");
        assert!(all <= detail + noise, "{found}");
        assert!((volume - 1.0).abs() < 0.04, "{found}");
        assert!(made.report.noise <= 0.1 + noise);
        assert!(made.report.usual_distance <= 0.2 * detail + noise);
    }
}

#[test]
fn a_ball_comes_back() {
    check("ball", &Solid::ball(20.0, &Tolerance::default()).unwrap());
}

/// The function is known at the nodes of a grid, which must not show as a pattern of waves.
#[test]
fn the_grid_does_not_show() {
    let solid = Solid::ball(20.0, &Tolerance::default()).unwrap();
    let options = Options {
        detail: Some(1.0),
        ..Options::default()
    };
    let made = build(&[scan(&solid, 30_000, 0.0, |_| true)], &options);
    let points = made.solid.mesh().vertices().iter();
    let mut heights: Vec<f64> = points.map(|p| p.distance(Point3::ORIGIN) - 20.0).collect();
    heights.sort_by(f64::total_cmp);
    let at = |part: usize| heights[heights.len() * part / 100];
    let waves = at(95) - at(5);
    assert!(waves < 0.05, "{waves}");
}

#[test]
fn a_ring_comes_back() {
    check(
        "ring",
        &Solid::ring(20.0, 6.0, &Tolerance::default()).unwrap(),
    );
}

#[test]
fn a_thin_plate_comes_back() {
    check("plate", &cuboid([40.0, 30.0, 2.0]));
}

#[test]
fn a_bracket_comes_back() {
    check("bracket", &bracket());
}

#[test]
fn what_was_not_measured_is_reported() {
    let solid = cuboid([40.0, 30.0, 20.0]);
    // Like an object on a table, whose bottom no scanner sees.
    let cloud = scan(&solid, 6000, 0.05, |point| point.z > 0.3);
    let made = build(&[cloud], &Options::default());
    let bottom = 1200.0 / 5200.0;
    let Report { guessed, gaps, .. } = &made.report;
    assert!((guessed - bottom).abs() < 0.06, "{guessed}");
    let [gap] = &gaps[..] else { panic!("{gaps:?}") };
    assert!(gap.bounds.max().z < 3.0, "{gap:?}");
    assert!(gap.bounds.size().x > 30.0, "{gap:?}");
    // The rest is right. Cut off at the table, the object has its form.
    let far = apart(&solid, &made.solid);
    assert!(far[700] < 0.3, "{}", far[700]);
}

#[test]
fn points_that_belong_to_nothing_are_left_out() {
    let solid = cuboid([40.0, 30.0, 20.0]);
    let mut cloud = scan(&solid, 6000, 0.02, |_| true);
    let mut random = Random(3);
    for _ in 0..60 {
        let mut far = || (random.next() - 0.5) * 300.0;
        cloud.points.push(Point3::new(far(), far(), far()));
    }
    // And one that is wrong by a kilometre.
    cloud.points.push(Point3::new(1e6, 0.0, 0.0));
    let made = build(&[cloud], &Options::default());
    let part = 60.0 / 6060.0;
    assert!(
        (made.report.left_out - part).abs() < 0.01,
        "{}",
        made.report.left_out
    );
    assert!(between(&solid, &made.solid)[1] < 0.6);
}

#[test]
fn a_box_chooses_the_object() {
    let solid = cuboid([20.0, 20.0, 20.0]);
    let table = moved(&cuboid([80.0, 80.0, 2.0]), 0.0, 0.0, -2.5);
    let mut cloud = scan(&solid, 4000, 0.0, |_| true);
    cloud
        .points
        .extend(scan(&table, 8000, 0.0, |_| true).points);
    let corner = Point3::new(15.0, 15.0, 30.0);
    let within = Bounds3::from_points([Point3::new(-15.0, -15.0, -0.2), corner]);
    let options = Options {
        within,
        ..Options::default()
    };
    let made = build(&[cloud], &options);
    assert!(between(&solid, &made.solid)[1] < 0.5);
}

#[test]
fn scans_are_put_together() {
    let solid = bracket();
    let left = scan(&solid, 6000, 0.05, |point| point.x < 14.0);
    let right = scan(&solid, 6000, 0.05, |point| point.x > -22.0);
    let turn = |angle| {
        let axis = Vec3::new(1.0, 2.0, 3.0);
        let turn = Affine3::rotation(Rotation3::from_axis_angle(axis, angle).unwrap());
        Affine3::translation(Vec3::new(2.0, -3.0, 1.5)) * turn
    };
    let moved = right.transformed(turn(0.15));
    let made = build(&[left.clone(), moved.clone()], &Options::default());
    let [alignment] = made.report.alignments[..] else {
        panic!()
    };
    assert!(alignment.overlap > 0.4, "{alignment:?}");
    assert!(alignment.error < 0.2, "{alignment:?}");
    let [usual, most, _] = between(&solid, &made.solid);
    assert!(usual < 0.1 && most < 0.8, "{usual} {most}");

    // A whole scan can have any position.
    let whole = scan(&solid, 6000, 0.05, |_| true);
    let far = whole.transformed(turn(2.0));
    let made = build(&[whole, far], &Options::default());
    let [usual, most, _] = between(&solid, &made.solid);
    assert!(usual < 0.1 && most < 0.8, "{usual} {most}");

    // Something else does not fit.
    let ball = Solid::ball(15.0, &Tolerance::default()).unwrap();
    let other = scan(&ball, 2000, 0.0, |_| true);
    let error = reconstruct(
        &[left, other],
        &Options::default(),
        &Tolerance::default(),
        &mut |_| Ok(()),
    );
    let error = error.unwrap_err();
    assert!(
        matches!(error, ReconstructError::NotAligned { scan: 2, .. }),
        "{error}"
    );
}

/// Each view of a scanner ends at an edge that the others do not have, and sees only one side of a thin
/// part. Errors must not add up around the object.
#[test]
fn views_around_an_object_are_put_together() {
    let solid = Solid::ring(20.0, 3.0, &Tolerance::default()).unwrap();
    let outwards = |point: Point3| {
        let around = Vec3::new(point.x, point.y, 0.0).normalized().unwrap();
        (point - (Point3::ORIGIN + around * 20.0)) / 3.0
    };
    let views: Vec<_> = (0..8)
        .map(|index| {
            let angle = f64::from(index) * std::f64::consts::FRAC_PI_4;
            let height = if index % 2 == 0 { 0.6 } else { -0.6 };
            let from = Vec3::new(libm::cos(angle), libm::sin(angle), height);
            let view = scan(&solid, 5000, 0.02, |point| outwards(point).dot(from) > 0.35);
            // Where a person would put it, with an error of about a millimetre.
            let axis = Vec3::new(libm::sin(3.0 * angle), 1.0, libm::cos(5.0 * angle));
            let turn = Rotation3::from_axis_angle(axis, 0.04).unwrap();
            let shift = Vec3::new(0.6, libm::cos(angle), -0.5);
            match index {
                0 => view,
                _ => view.transformed(Affine3::translation(shift) * Affine3::rotation(turn)),
            }
        })
        .collect();
    let made = build(&views, &Options::default());
    let [usual, most, all] = between(&solid, &made.solid);
    assert!(
        usual < 0.06 && most < 0.2 && all < 0.4,
        "{usual} {most} {all}"
    );
    for alignment in made.report.alignments {
        assert!(
            alignment.overlap > 0.5 && alignment.error < 0.05,
            "{alignment:?}"
        );
    }
}

/// On a turntable nobody writes down the angles. The steps are of 45°.
#[test]
fn scans_from_a_turntable_find_their_place() {
    let tolerance = Tolerance::default();
    let balls = [
        (-14.0, 3.0, 4.0, 9.0),
        (9.0, 13.0, 8.0, 8.0),
        (6.0, -10.0, 14.0, 7.0),
    ];
    // Not round, because then nobody could see that it turns.
    let long = Affine3::scale(Vec3::new(1.4, 0.7, 1.0));
    let mut solid = Solid::ball(16.0, &tolerance).unwrap();
    solid = solid.transformed(long, &tolerance).unwrap();
    for (x, y, z, radius) in balls {
        let ball = Solid::ball(radius, &tolerance).unwrap();
        solid = solid.union(&moved(&ball, x, y, z), &tolerance).unwrap();
    }
    let views: Vec<_> = (0..8)
        .map(|index| {
            let turn = f64::from(index) * std::f64::consts::FRAC_PI_4;
            let from = Vec3::new(libm::cos(turn), libm::sin(turn), 0.5);
            let view = side(&solid, 5000, 0.02, from);
            view.transformed(Affine3::rotation(
                Rotation3::from_axis_angle(Vec3::Z, -turn).unwrap(),
            ))
        })
        .collect();
    let made = build(&views, &Options::default());
    // The views do not see all of the lower side, so the places are compared and not the surface.
    for (alignment, index) in made.report.alignments.iter().zip(1_u8..) {
        let turn = f64::from(index) * std::f64::consts::FRAC_PI_4;
        let back = Affine3::rotation(Rotation3::from_axis_angle(Vec3::Z, -turn).unwrap());
        for corner in [solid.bounds().min(), solid.bounds().max()] {
            let moved = alignment.movement * (back * corner);
            assert!(
                moved.distance(corner) < 0.1,
                "{index}: {moved:?} {corner:?}"
            );
        }
    }
}

#[test]
fn directions_of_the_scanner_are_used() {
    // Without them, nobody could know that this is a cavity.
    let solid = Solid::ball(10.0, &Tolerance::default()).unwrap();
    let mut cloud = scan(&solid, 3000, 0.0, |_| true);
    cloud.normals = cloud
        .points
        .iter()
        .map(|point| *point - Point3::ORIGIN)
        .collect();
    let made = build(&[cloud], &Options::default());
    assert!((made.solid.volume() / solid.volume() - 1.0).abs() < 0.02);
}

#[test]
fn impossible_requests_say_why() {
    let tolerance = Tolerance::default();
    let try_with = |points: Vec<Point3>, options: &Options| {
        let cloud = PointCloud {
            points,
            normals: Vec::new(),
        };
        reconstruct(&[cloud], options, &tolerance, &mut |_| Ok(()))
    };
    let options = Options::default();
    let few = try_with(vec![Point3::ORIGIN; 10], &options);
    assert_eq!(few, Err(ReconstructError::TooFew { found: 10 }));
    let same = try_with(vec![Point3::ORIGIN; 100], &options);
    assert_eq!(same, Err(ReconstructError::NoSize));
    let far = Point3::new(1e300, 0.0, 0.0);
    let far = try_with(
        [vec![Point3::ORIGIN; 100], vec![far; 100]].concat(),
        &options,
    );
    assert_eq!(far, Err(ReconstructError::NoSize));

    let points = scan(&cuboid([10.0; 3]), 2000, 0.0, |_| true).points;
    let detail = Some(0.001);
    let fine = try_with(points.clone(), &Options { detail, ..options });
    assert!(matches!(fine, Err(ReconstructError::TooFine { .. })));
    let cloud = PointCloud {
        points,
        normals: Vec::new(),
    };
    let stopped = reconstruct(&[cloud], &options, &tolerance, &mut |_| Err(Stopped));
    assert_eq!(stopped, Err(ReconstructError::Cancelled));

    // Points on a line, a plane, and in two places have no volume, but must not fail badly.
    let line = |i: u32| Point3::new(f64::from(i), 0.0, 0.0);
    let plane = |i: u32| Point3::new(f64::from(i % 30), f64::from(i / 30), 0.0);
    let places = |i: u32| Point3::new(f64::from(i % 2), 0.0, 0.0);
    let _ = try_with((0..500).map(line).collect(), &options);
    let _ = try_with((0..900).map(plane).collect(), &options);
    let _ = try_with((0..500).map(places).collect(), &options);
}

/// Measures the largest case. Run it with `--ignored --nocapture`, in release.
#[test]
#[ignore = "takes long"]
#[allow(clippy::print_stdout)]
fn speed() {
    let solid = Solid::ring(60.0, 25.0, &Tolerance::default()).unwrap();
    let cloud = scan(&solid, 2_000_000, 0.05, |_| true);
    for detail in [None, Some(0.35)] {
        let options = Options {
            detail,
            ..Options::default()
        };
        let made = build(std::slice::from_ref(&cloud), &options);
        println!(
            "{} triangles, {:?}",
            made.solid.mesh().triangles().len(),
            made.report
        );
    }
}

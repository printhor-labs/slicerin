//! Tests of the operations on solids.

use proptest::prelude::*;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use crate::testing::{Soup, assert_close, cuboid, hash, rotation3, sphere, torus};
use crate::{Affine3, Lattice, LatticeKind, Point3, Rotation3, Solid, SolidError, Tolerance, Vec3};

fn tolerance() -> Tolerance {
    Tolerance::default()
}

fn solid(soup: &Soup) -> Solid {
    Solid::from_triangles(soup, &tolerance()).unwrap().solid
}

fn block(min: [i32; 3], max: [i32; 3]) -> Solid {
    let point = |[x, y, z]: [i32; 3]| Point3::new(f64::from(x), f64::from(y), f64::from(z));
    solid(&cuboid(point(min), point(max)))
}

/// The volumes of the union, the intersection and both differences.
fn volumes(a: &Solid, b: &Solid) -> [f64; 4] {
    let results = [
        a.union(b, &tolerance()),
        a.intersection(b, &tolerance()),
        a.difference(b, &tolerance()),
        b.difference(a, &tolerance()),
    ];
    results.map(|result| match result {
        Ok(solid) => {
            assert!(solid.is_closed(), "{:?}", solid.defects().first());
            solid.volume()
        }
        Err(SolidError::Empty) => 0.0,
        Err(error) => panic!("{error}"),
    })
}

#[test]
fn blocks_in_every_position() {
    let a = block([0, 0, 0], [10, 10, 10]);
    for (b, common, volume) in [
        (block([5, 5, 5], [15, 15, 15]), 125.0, 1000.0), // A corner inside.
        (block([2, 2, 2], [8, 8, 8]), 216.0, 216.0),     // Entirely inside.
        (block([10, 0, 0], [20, 10, 10]), 0.0, 1000.0),  // The same face.
        (block([10, 2, 3], [20, 8, 30]), 0.0, 1620.0),   // Part of a face.
        (block([10, 10, 0], [20, 20, 10]), 0.0, 1000.0), // An edge.
        (block([10, 10, 10], [20, 20, 20]), 0.0, 1000.0), // A corner.
        (block([0, 0, 0], [10, 10, 10]), 1000.0, 1000.0), // The same solid.
        (block([0, 0, 0], [10, 10, 5]), 500.0, 500.0),   // Several faces.
        (block([3, 3, 0], [6, 6, 10]), 90.0, 90.0),      // A through hole.
        (block([20, 0, 0], [30, 10, 10]), 0.0, 1000.0),  // Apart.
    ] {
        let expected = [
            1000.0 + volume - common,
            common,
            1000.0 - common,
            volume - common,
        ];
        for (result, expected) in volumes(&a, &b).into_iter().zip(expected) {
            assert_close!(result, expected, 1e-9);
        }
    }
}

#[test]
fn a_through_hole_gives_a_ring() {
    let plate = block([0, 0, 0], [10, 10, 4]);
    let ring = plate
        .difference(&block([3, 3, -1], [6, 6, 5]), &tolerance())
        .unwrap();
    assert_eq!(ring.shells(), 1);
    assert_eq!(ring.defects(), []);
    assert_close!(ring.surface_area(), 200.0 - 18.0 + 160.0 + 48.0, 1e-9);
    let mesh = ring.mesh();
    // Vertices minus edges plus triangles is zero for a solid with one hole.
    assert_eq!(2 * mesh.vertices().len(), mesh.triangles().len());
}

#[test]
fn a_cavity_is_a_second_surface() {
    let shell = block([0, 0, 0], [9, 9, 9]).difference(&block([3, 3, 3], [6, 6, 6]), &tolerance());
    let shell = shell.unwrap();
    assert_eq!(shell.shells(), 2);
    assert_close!(shell.volume(), 729.0 - 27.0, 1e-9);
}

#[test]
fn overlapping_parts_of_one_solid_count_once() {
    let mut soup = cuboid(Point3::ORIGIN, Point3::new(4.0, 4.0, 4.0));
    soup.extend(cuboid(
        Point3::new(2.0, 2.0, 2.0),
        Point3::new(6.0, 6.0, 6.0),
    ));
    let both = solid(&soup);
    assert_close!(both.volume(), 128.0, 1e-9);
    let union = both
        .union(&block([0, 0, 0], [1, 1, 1]), &tolerance())
        .unwrap();
    assert_close!(union.volume(), 120.0, 1e-9);
}

#[test]
fn a_surface_with_gaps_is_rejected() {
    let mut soup = cuboid(Point3::ORIGIN, Point3::new(4.0, 4.0, 4.0));
    soup.pop();
    let (open, closed) = (solid(&soup), block([0, 0, 0], [1, 1, 1]));
    assert_eq!(closed.union(&open, &tolerance()), Err(SolidError::Open));
    assert_eq!(open.union(&closed, &tolerance()), Err(SolidError::Open));
}

#[test]
fn a_ring_through_a_ball() {
    let (ball, ring) = (solid(&sphere(10.0, 4)), solid(&torus(10.0, 3.0, 60, 30)));
    let [union, common, left, right] = volumes(&ball, &ring);
    assert_close!(union, ball.volume() + ring.volume() - common, 1e-6);
    assert_close!(left, ball.volume() - common, 1e-6);
    assert_close!(right, ring.volume() - common, 1e-6);
}

/// Update the numbers only when an algorithm changes on purpose.
#[test]
fn results_are_identical_on_every_platform() {
    let (ball, ring) = (solid(&sphere(10.0, 3)), solid(&torus(10.0, 3.0, 40, 20)));
    let lattice = Lattice {
        kind: LatticeKind::Gyroid,
        cell: 8.0,
        density: 0.3,
    };
    let block = Solid::cuboid([8.0, 9.0, 10.0], &tolerance()).unwrap();
    let results = [
        ball.difference(&ring, &tolerance()).unwrap(),
        block.offset(1.0, &tolerance()).unwrap(),
        block.filled(&lattice, 0.4, &tolerance()).unwrap().solid,
    ];
    let hashes = results.map(|solid| {
        let vertices = solid.mesh().vertices().iter();
        let numbers: Vec<f64> = vertices.flat_map(|p| [p.x, p.y, p.z]).collect();
        hash(&numbers)
    });
    let expected = [
        17_345_985_888_448_055_534,
        5_649_200_196_162_272_231,
        17_498_126_917_415_321_068,
    ];
    assert_eq!(hashes, expected);
}

/// Corners of the result are little more than a grid step apart here. The surface must not tear
/// where they are joined.
#[test]
fn corners_that_are_almost_joined_leave_no_gap() {
    let rotation = |quaternion| Affine3::rotation(Rotation3::from_quaternion(quaternion).unwrap());
    let turn = rotation([
        0.816911617122316,
        0.39360070048464635,
        0.1156239412813988,
        -0.40541953898542443,
    ]);
    let other_turn = rotation([
        0.0019590589562654423,
        -0.23919123441344714,
        0.7224637081665075,
        0.6487140401209741,
    ]);
    let shift = Vec3::new(0.19470624096126393, 2.682890104159826, 5.160108174042806);
    let cube = block([-5, -5, -5], [5, 5, 5]);
    let turned = cube.transformed(turn, &tolerance()).unwrap();
    let moved = Affine3::translation(shift) * other_turn;
    let other = cube.transformed(moved, &tolerance()).unwrap();
    let rest = cube.difference(&turned, &tolerance()).unwrap();
    let [union, common, left, right] = volumes(&rest, &other);
    assert_close!(union, rest.volume() + other.volume() - common, 1e-6);
    assert_close!(left, rest.volume() - common, 1e-6);
    assert_close!(right, other.volume() - common, 1e-6);
}

fn corner() -> impl Strategy<Value = [i32; 3]> {
    [0..6, 0..6, 0..6]
}

proptest! {
    /// On a small grid most faces and edges coincide.
    #[test]
    fn blocks_on_a_grid(a in corner(), b in corner(), sizes in [1..6_i32, 1..6, 1..6, 1..6, 1..6, 1..6]) {
        let end = |start: [i32; 3], at: usize| [0, 1, 2].map(|i| start[i] + sizes[at + i]);
        let (c, d) = (end(a, 0), end(b, 3));
        let volume = |low: [i32; 3], high: [i32; 3]| {
            [0, 1, 2].map(|i| f64::from((high[i] - low[i]).max(0))).iter().product::<f64>()
        };
        let low = [0, 1, 2].map(|i| a[i].max(b[i]));
        let high = [0, 1, 2].map(|i| c[i].min(d[i]));
        let (first, second, common) = (volume(a, c), volume(b, d), volume(low, high));
        let expected = [first + second - common, common, first - common, second - common];
        for (result, expected) in volumes(&block(a, c), &block(b, d)).into_iter().zip(expected) {
            prop_assert!((result - expected).abs() < 1e-9, "{result} instead of {expected}");
        }
    }

    /// Turned solids, one after another, so that rounded results are cut again.
    #[test]
    fn volumes_add_up(
        r in rotation3(), s in rotation3(), x in -6.0..6.0, y in -6.0..6.0, z in -6.0..6.0,
    ) {
        let cube = block([-5, -5, -5], [5, 5, 5]);
        let turned = cube.transformed(Affine3::rotation(r), &tolerance()).unwrap();
        let moved = Affine3::translation(Vec3::new(x, y, z)) * Affine3::rotation(s);
        let other = cube.transformed(moved, &tolerance()).unwrap();
        let first = cube.difference(&turned, &tolerance());
        for a in [Ok(cube), first].into_iter().flatten() {
            let [union, common, left, right] = volumes(&a, &other);
            prop_assert!((union + common - a.volume() - other.volume()).abs() < 1e-3);
            prop_assert!((left + common - a.volume()).abs() < 1e-3);
            prop_assert!((right + common - other.volume()).abs() < 1e-3);
        }
    }
}

/// Balls that are stretched and turned, one after another along a line, as in the body of an animal.
fn chain(count: usize, radius: f64) -> Vec<Solid> {
    let ball = Solid::ball(radius, &tolerance()).unwrap();
    let links = (0..count).map(|index| {
        let n = index as f64;
        let axis = Vec3::new(0.3, 1.0, 0.2 * (n % 3.0));
        let turn = Affine3::rotation(Rotation3::from_axis_angle(axis, 0.35 + 0.4 * n).unwrap());
        let scale = Affine3::scale(Vec3::new(1.0 + 0.1 * (n % 4.0), 0.8, 0.9));
        let shift = Vec3::new(0.45 * n, 0.0, 0.1 * (n % 2.0)) * radius;
        let place = Affine3::translation(shift) * turn * scale;
        ball.transformed(place, &tolerance()).unwrap()
    });
    links.collect()
}

/// Triangles whose height is at most the grid. The next boolean would divide them again.
fn slivers(solid: &Solid) -> usize {
    let is_thin = |[a, b, c]: &[Point3; 3]| {
        let sides = [*b - *a, *c - *b, *a - *c].map(Vec3::norm);
        let longest = sides.into_iter().fold(0.0, f64::max);
        (*b - *a).cross(*c - *a).norm() <= tolerance().grid * longest
    };
    solid.mesh().corners().filter(is_thin).count()
}

#[test]
fn a_chain_of_unions_leaves_no_slivers() {
    let links = chain(6, 3.0);
    let mut all = links[0].clone();
    for link in &links[1..] {
        all = all.union(link, &tolerance()).unwrap();
        assert!(all.is_closed());
        assert_eq!(slivers(&all), 0);
    }
    let at_once = Solid::united(&links, &tolerance()).unwrap();
    assert_close!(all.volume(), at_once.volume(), 1e-4);
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
#[ignore = "measures the speed"]
fn speed_of_a_chain_of_unions() {
    let links = chain(12, 15.0);
    let mut all = links[0].clone();
    for (index, link) in links.iter().enumerate().skip(1) {
        let start = std::time::Instant::now();
        all = all.union(link, &tolerance()).unwrap();
        let report = format!(
            "union {index}: {:.2} s, {} triangles, {} slivers\n",
            start.elapsed().as_secs_f64(),
            all.mesh().triangles().len(),
            slivers(&all)
        );
        std::io::Write::write_all(&mut std::io::stdout(), report.as_bytes()).unwrap();
    }
}

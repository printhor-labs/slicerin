//! Tests that solids behave like their exact surfaces and not like the triangles that stand for
//! them: decision 0025.

use std::f64::consts::PI;

use proptest::prelude::*;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use crate::testing::*;
use crate::{
    Affine3, Curve2, Frame, Point3, Region2, Rotation3, Solid, SolidError, Tolerance, Vec3,
};

fn tolerance() -> Tolerance {
    Tolerance::default()
}

fn placed(solid: &Solid, place: Affine3) -> Solid {
    solid.transformed(place, &tolerance()).unwrap()
}

fn turned(solid: &Solid, axis: Vec3, angle: f64) -> Solid {
    placed(
        solid,
        Affine3::rotation(Rotation3::from_axis_angle(axis, angle).unwrap()),
    )
}

fn raised(solid: &Solid, height: f64) -> Solid {
    placed(solid, Affine3::translation(Vec3::new(0.0, 0.0, height)))
}

fn pin(radius: f64, height: f64) -> Solid {
    Solid::cone(radius, radius, height, &tolerance()).unwrap()
}

fn section(solid: &Solid, point: Point3, normal: Vec3) -> Region2 {
    let frame = Frame::from_normal(point, normal).unwrap();
    solid.section(&frame, &tolerance()).unwrap().region
}

fn level(solid: &Solid, height: f64) -> Region2 {
    let frame = Frame {
        origin: Point3::new(0.0, 0.0, height),
        ..Frame::WORLD
    };
    solid.section(&frame, &tolerance()).unwrap().region
}

/// The number of curves of each loop.
fn sides(region: &Region2) -> Vec<usize> {
    region.loops().map(|path| path.curves().len()).collect()
}

fn is_empty(result: &Result<Solid, SolidError>) -> bool {
    matches!(result, Err(SolidError::Empty))
}

// The same surface is the same.

#[test]
fn a_round_part_minus_its_turned_copy_is_nothing() {
    let shapes = [
        pin(10.0, 10.0),
        Solid::cone(10.0, 4.0, 10.0, &tolerance()).unwrap(),
    ];
    for shape in shapes {
        for degrees in [0.0, 1.0, 7.3, 45.0, 180.0] {
            let copy = turned(&shape, Vec3::Z, f64::to_radians(degrees));
            for (a, b) in [(&shape, &copy), (&copy, &shape)] {
                let rest = a.difference(b, &tolerance());
                assert!(
                    is_empty(&rest),
                    "{degrees}°: {:?}",
                    rest.map(|s| s.shells())
                );
            }
        }
    }
}

#[test]
fn a_turned_pin_fills_its_hole() {
    let block = Solid::cuboid([40.0, 40.0, 10.0], &tolerance()).unwrap();
    let drill = raised(&pin(10.0, 12.0), -1.0);
    let plate = block.difference(&drill, &tolerance()).unwrap();
    let filled = plate
        .union(&turned(&pin(10.0, 10.0), Vec3::Z, 0.02), &tolerance())
        .unwrap();
    assert_eq!(filled.shells(), 1);
    assert_close!(filled.volume(), 16000.0, 1e-6);
    assert_eq!(filled.defects(), []);
}

#[test]
fn a_tilted_pin_fills_its_hole() {
    let place =
        Affine3::rotation(Rotation3::from_axis_angle(Vec3::new(1.0, 2.0, 3.0), 0.7).unwrap());
    let block = Solid::cuboid([40.0, 40.0, 10.0], &tolerance()).unwrap();
    let drill = raised(&pin(10.0, 12.0), -1.0);
    let plate = placed(&block.difference(&drill, &tolerance()).unwrap(), place);
    for turn in [0.0, 0.02, 0.5] {
        let pin = placed(&turned(&pin(10.0, 10.0), Vec3::Z, turn), place);
        let filled = plate.union(&pin, &tolerance()).unwrap();
        assert_close!(filled.volume(), 16000.0, 1e-6);
        let defects = filled.defects().len();
        assert_eq!((filled.shells(), defects), (1, 0), "{turn}");
    }
}

#[test]
fn pins_on_the_same_axis_make_one_pin() {
    let below = pin(10.0, 10.0);
    let above = raised(&turned(&pin(10.0, 10.0), Vec3::Z, 0.013), 7.0);
    let both = below.union(&above, &tolerance()).unwrap();
    assert_eq!((both.shells(), both.defects()), (1, vec![]));
    assert_eq!(both.faces(&tolerance()).len(), 3);
    let common = below.intersection(&above, &tolerance()).unwrap();
    assert_eq!(common.faces(&tolerance()).len(), 3);
    assert_close!(common.volume(), PI * 300.0, 1.5);
}

#[test]
fn a_cut_pin_is_still_on_its_surface() {
    // The cut leaves corners in the middle of the strips.
    let block = Solid::cuboid([7.0, 30.0, 30.0], &tolerance()).unwrap();
    let cut = pin(10.0, 10.0).difference(&block, &tolerance()).unwrap();
    let copy = turned(&pin(10.0, 10.0), Vec3::Z, 0.03);
    assert!(is_empty(&cut.difference(&copy, &tolerance())));
    let whole = cut.union(&copy, &tolerance()).unwrap();
    assert_eq!((whole.shells(), whole.defects()), (1, vec![]));
    assert_eq!(whole.faces(&tolerance()).len(), 3);
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(24))]

    #[test]
    fn copies_disappear_in_any_direction(
        place in rotation3(), turn in 0.001..3.0, radius in 0.5..30.0, height in 1.0..20.0,
    ) {
        let shape = pin(radius, height);
        let copy = turned(&shape, Vec3::Z, turn);
        let [shape, copy] = [shape, copy].map(|solid| placed(&solid, Affine3::rotation(place)));
        let rest = shape.difference(&copy, &tolerance());
        prop_assert!(is_empty(&rest), "{:?}", rest.map(|s| (s.shells(), s.volume())));
    }
}

// Sections come from the surfaces.

#[test]
fn the_section_of_a_pin_is_a_circle() {
    let circle = level(&pin(10.0, 10.0), 5.0);
    assert_eq!(sides(&circle), [1]);
    assert!(
        matches!(circle.parts()[0].outer().curves()[0], Curve2::Arc(arc) if arc.radius() == 10.0)
    );
    assert_close!(circle.area(1e-9), 100.0 * PI, 1e-6);
}

#[test]
fn sections_have_the_area_of_the_surfaces() {
    let t = tolerance();
    let cone = Solid::cone(10.0, 4.0, 12.0, &t).unwrap();
    assert_close!(level(&cone, 6.0).area(1e-9), 49.0 * PI, 1e-6);
    let ball = Solid::ball(10.0, &t).unwrap();
    assert_close!(level(&ball, 6.0).area(1e-9), 64.0 * PI, 1e-6);
    let tilted = section(&ball, Point3::new(1.0, 2.0, 2.0), Vec3::new(1.0, 2.0, 2.0));
    assert_eq!(sides(&tilted), [1]);
    assert_close!(tilted.area(1e-9), 91.0 * PI, 1e-6);
    let ring = level(&Solid::ring(10.0, 3.0, &t).unwrap(), 1.0);
    assert_eq!(sides(&ring), [1, 1]);
    assert_close!(ring.area(1e-9), 40.0 * PI * libm::sqrt(8.0), 1e-6);
}

#[test]
fn an_oblique_section_of_a_pin_is_an_ellipse() {
    let long = raised(&pin(5.0, 60.0), -30.0);
    let ellipse = section(&long, Point3::ORIGIN, Vec3::new(1.0, 0.0, 1.0));
    assert!(sides(&ellipse)[0] <= 4, "{:?}", sides(&ellipse));
    assert_close!(ellipse.area(1e-9), 25.0 * PI * libm::sqrt(2.0), 1e-5);
    // Along the axis it is a rectangle whose sides are on the surface.
    let along = section(&long, Point3::new(3.0, 0.0, 0.0), Vec3::X);
    assert_eq!(sides(&along), [4]);
    assert_close!(along.area(1e-9), 8.0 * 60.0, 1e-6);
}

#[test]
fn arcs_end_where_the_neighbours_are() {
    // A pin with a flat side: an arc and a line that meet on both.
    let block = placed(
        &Solid::cuboid([20.0, 40.0, 40.0], &tolerance()).unwrap(),
        Affine3::translation(Vec3::new(16.0, 0.0, -10.0)),
    );
    let part = pin(10.0, 10.0).difference(&block, &tolerance()).unwrap();
    let region = level(&part, 5.0);
    assert_eq!(sides(&region), [2]);
    let angle = 2.0 * libm::acos(0.6);
    let cap = 50.0 * (angle - libm::sin(angle));
    assert_close!(region.area(1e-9), 100.0 * PI - cap, 1e-6);
    // Two holes that cross.
    let plate = Solid::cuboid([60.0, 40.0, 10.0], &tolerance()).unwrap();
    let hole = |x: f64| {
        placed(
            &pin(8.0, 12.0),
            Affine3::translation(Vec3::new(x, 0.0, -1.0)),
        )
    };
    let plate = plate.difference(&hole(-5.0), &tolerance()).unwrap();
    let plate = plate.difference(&hole(5.0), &tolerance()).unwrap();
    let region = level(&plate, 5.0);
    assert_eq!(sides(&region), [4, 2]);
    let angle = 2.0 * libm::acos(5.0 / 8.0);
    let holes = 128.0 * PI - 64.0 * (angle - libm::sin(angle));
    assert_close!(region.area(1e-9), 2400.0 - holes, 1e-6);
}

/// Measures the shapes of decision 0025. Run it with `--release`, `--ignored` and `--nocapture`.
#[test]
#[ignore = "measures time"]
#[allow(clippy::print_stdout)]
fn speed_of_exact_solids() {
    use std::time::Instant;
    let t = tolerance();
    let start = Instant::now();
    let mut plate = Solid::cuboid([100.0, 80.0, 5.0], &t).unwrap();
    let mut steps = Vec::new();
    for i in 0..20 {
        let hole = pin(3.0, 7.0);
        let (x, y) = (
            f64::from(i % 5) * 18.0 - 36.0,
            f64::from(i / 5) * 18.0 - 27.0,
        );
        let hole = placed(&hole, Affine3::translation(Vec3::new(x, y, -1.0)));
        let before = Instant::now();
        plate = plate.difference(&hole, &t).unwrap();
        steps.push(before.elapsed().as_millis());
    }
    let count = plate.mesh().triangles().len();
    println!(
        "20 holes: {:?}, {count} triangles, {steps:?} ms",
        start.elapsed()
    );
    let start = Instant::now();
    let shape = pin(10.0, 10.0);
    let thin = turned(&pin(9.995, 10.0), Vec3::Z, 0.02);
    let copy = shape.difference(&turned(&shape, Vec3::Z, 0.02), &t);
    println!(
        "turned copy: {:?}, {:?}",
        start.elapsed(),
        copy.map(|s| s.shells())
    );
    let wall = shape.difference(&thin, &t).unwrap();
    println!(
        "wall of 5 µm: {} shells, {} faces",
        wall.shells(),
        wall.faces(&t).len()
    );
    let start = Instant::now();
    let heights: Vec<f64> = (0..200).map(|i| 0.0125 + 0.025 * f64::from(i)).collect();
    let curves: usize = plate
        .sections(&Frame::WORLD, heights, &t)
        .map(|region| sides(&region.unwrap().region).iter().sum::<usize>())
        .sum();
    println!(
        "200 sections of the plate: {:?}, {curves} curves",
        start.elapsed()
    );
}

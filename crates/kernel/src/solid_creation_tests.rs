//! Tests of solids made from areas, their offsets and lattices.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use crate::testing::assert_close;
use crate::{
    Arc2, Curve2, FillRule, Lattice, LatticeKind, Line, Path2, Plane, Point2, Point3, Region2,
    Solid, SolidError, Tolerance, Vec3,
};

const EXACT: Tolerance = Tolerance {
    grid: 1e-6,
    chord: 1e-3,
    fit: 1e-2,
    output: 1e-2,
};

fn rectangle(low: [f64; 2], high: [f64; 2]) -> Path2 {
    let corners = [low, [high[0], low[1]], high, [low[0], high[1]]].map(|[x, y]| Point2::new(x, y));
    let lines = (0..4).map(|i| Line::new(corners[i], corners[(i + 1) % 4]).into());
    Path2::new(lines.collect(), 0.0).unwrap()
}

fn circle(x: f64, y: f64, radius: f64) -> Path2 {
    Curve2::from(Arc2::circle(Point2::new(x, y), radius).unwrap()).into()
}

fn region(loops: &[Path2]) -> Region2 {
    Region2::from_loops(loops, FillRule::EvenOdd, &EXACT)
        .unwrap()
        .region
}

/// The solid is sound, and its surface is at most the tolerance away from the exact one, so its
/// volume differs by at most that times its area.
fn check(solid: &Solid, volume: f64) {
    assert!(solid.is_closed());
    assert_eq!(solid.defects(), []);
    assert_close!(solid.volume(), volume, solid.surface_area() * EXACT.fit);
}

#[test]
fn basic_shapes_have_their_volume() {
    let block = Solid::cuboid([10.0, 20.0, 5.0], &EXACT).unwrap();
    check(&block, 1000.0);
    assert_close!(block.volume(), 1000.0, 1e-9);
    assert_eq!(block.bounds().min(), Point3::new(-5.0, -10.0, 0.0));
    check(&Solid::cone(5.0, 5.0, 8.0, &EXACT).unwrap(), 200.0 * PI);
    check(&Solid::cone(6.0, 3.0, 8.0, &EXACT).unwrap(), 168.0 * PI);
    check(&Solid::cone(6.0, 0.0, 8.0, &EXACT).unwrap(), 96.0 * PI);
    check(&Solid::cone(0.0, 6.0, 8.0, &EXACT).unwrap(), 96.0 * PI);
    check(&Solid::ball(10.0, &EXACT).unwrap(), 4000.0 / 3.0 * PI);
    check(&Solid::ring(10.0, 3.0, &EXACT).unwrap(), 180.0 * PI * PI);
}

#[test]
fn areas_with_holes_can_be_extruded_in_both_directions() {
    let plate = region(&[
        rectangle([0.0, 0.0], [40.0, 20.0]),
        circle(10.0, 10.0, 4.0),
        circle(30.0, 10.0, 4.0),
    ]);
    for height in [5.0, -5.0] {
        let solid = Solid::extrusion(&plate, height, &EXACT).unwrap();
        check(&solid, (800.0 - 32.0 * PI) * 5.0);
        let bounds = solid.bounds();
        assert_eq!(
            [bounds.min().z, bounds.max().z],
            [height.min(0.0), height.max(0.0)]
        );
    }
    assert_eq!(
        Solid::extrusion(&plate, 0.0, &EXACT),
        Err(SolidError::Empty)
    );
    let nothing = Solid::extrusion(&Region2::default(), 5.0, &EXACT);
    assert_eq!(nothing, Err(SolidError::Empty));
}

#[test]
fn a_plane_keeps_what_is_behind_it() {
    let block = Solid::cuboid([10.0, 10.0, 10.0], &EXACT).unwrap();
    let cut = |point, normal| {
        let plane = Plane::from_normal(point, normal).unwrap();
        block.behind(plane, &EXACT)
    };
    let middle = Point3::new(300.0, 0.0, 5.0);
    check(&cut(middle, Vec3::Z).unwrap(), 500.0);
    assert_close!(
        cut(Point3::new(0.0, 0.0, 5.0), Vec3::new(1.0, 0.0, 1.0))
            .unwrap()
            .volume(),
        500.0,
        1e-3
    );
    assert_eq!(cut(Point3::new(0.0, 0.0, 40.0), Vec3::Z).unwrap(), block);
    assert_eq!(
        cut(Point3::new(0.0, 0.0, -1.0), Vec3::Z),
        Err(SolidError::Empty)
    );
}

#[test]
fn several_solids_are_united_at_once() {
    let block = Solid::cuboid([10.0, 10.0, 10.0], &EXACT).unwrap();
    let moved = |x| {
        let offset = crate::Affine3::translation(Vec3::new(x, 0.0, 0.0));
        block.transformed(offset, &EXACT).unwrap()
    };
    let all = Solid::united(
        &[block.clone(), moved(5.0), moved(10.0), moved(30.0)],
        &EXACT,
    );
    let all = all.unwrap();
    assert_eq!(all.shells(), 2);
    check(&all, 3000.0);
}

#[test]
fn a_part_of_a_turn_has_two_more_faces() {
    // The theorem of Pappus: the area times the way of its centre.
    let profile = region(&[rectangle([4.0, 0.0], [6.0, 3.0])]);
    check(
        &Solid::revolution(&profile, TAU, &EXACT).unwrap(),
        60.0 * PI,
    );
    let quarter = Solid::revolution(&profile, FRAC_PI_2, &EXACT).unwrap();
    check(&quarter, 15.0 * PI);
    assert_close!(quarter.bounds().min(), Point3::new(0.0, 0.0, 0.0), 1e-9);
    // Only what is on the right side of the axis counts.
    let across = region(&[rectangle([-2.0, 0.0], [5.0, 4.0])]);
    check(
        &Solid::revolution(&across, TAU, &EXACT).unwrap(),
        100.0 * PI,
    );
}

#[test]
fn a_block_grows_with_round_edges() {
    let block = Solid::cuboid([10.0, 8.0, 6.0], &EXACT).unwrap();
    // The formula of Steiner for the volume of a convex solid with a ball.
    let r = 1.5;
    let expected = 480.0 + 376.0 * r + PI * r * r * 24.0 + 4.0 / 3.0 * PI * r * r * r;
    let grown = block.offset(r, &EXACT).unwrap();
    assert!(grown.is_closed());
    assert_close!(grown.volume(), expected, grown.surface_area() * EXACT.fit);
    assert_close!(grown.bounds().size(), Vec3::new(13.0, 11.0, 9.0), 1e-5);
    let shrunk = block.offset(-r, &EXACT).unwrap();
    assert_close!(shrunk.volume(), 7.0 * 5.0 * 3.0, 1e-4);
    assert_eq!(block.offset(-3.0, &EXACT), Err(SolidError::Empty));
}

#[test]
fn inner_corners_stay_sharp_outside_and_get_round_inside() {
    let corner = region(&[rectangle([0.0, 0.0], [10.0, 10.0])]);
    let corner = corner.difference(&region(&[rectangle([5.0, 5.0], [11.0, 11.0])]), &EXACT);
    let corner = Solid::extrusion(&corner.unwrap().region, 4.0, &EXACT).unwrap();
    let grown = corner.offset(1.0, &EXACT).unwrap();
    // The area, its outline, five round corners and a sharp one, over the height, and above.
    let flat = 75.0 + 40.0 + 5.0 * PI / 4.0 - 1.0;
    let middle = |solid: &Solid, z| {
        let plane = crate::Frame::from_normal(Point3::new(0.0, 0.0, z), Vec3::Z).unwrap();
        solid.section(&plane, &EXACT).unwrap().region.area(1e-6)
    };
    assert_close!(middle(&grown, 2.0), flat, 0.4);
    let shrunk = corner.offset(-1.0, &EXACT).unwrap();
    assert_close!(middle(&shrunk, 2.0), 75.0 - 40.0 + 5.0 - PI / 4.0, 0.1);
    assert_close!(shrunk.bounds().size(), Vec3::new(8.0, 8.0, 2.0), 1e-5);
}

#[test]
fn a_lattice_fills_part_of_a_solid() {
    let block = Solid::cuboid([12.0, 12.0, 12.0], &EXACT).unwrap();
    for kind in [LatticeKind::Gyroid, LatticeKind::Primitive] {
        let lattice = Lattice {
            kind,
            cell: 6.0,
            density: 0.3,
        };
        let filled = block.filled(&lattice, 0.3, &EXACT).unwrap();
        assert!(filled.solid.is_closed());
        assert!(filled.error <= 0.3);
        // Whole cells, so the share is that of one cell.
        assert_close!(filled.solid.volume() / 1728.0, 0.3, 0.02);
    }
    let lattice = Lattice {
        kind: LatticeKind::Gyroid,
        cell: 6.0,
        density: 1.5,
    };
    assert_eq!(
        block.filled(&lattice, 0.3, &EXACT),
        Err(SolidError::Lattice)
    );
}

//! Tests of finding holes and surfaces by a point, filling them, and mending surfaces with defects.

use std::f64::consts::{FRAC_PI_2, PI};

use proptest::prelude::*;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use crate::testing::assert_close;
use crate::{
    Affine3, DefectKind, Hole, HoleKind, Point3, Rotation3, Solid, SolidError, Surface, Tolerance,
    Vec3,
};

const SHARP: f64 = 0.6;
const ALL: f64 = f64::INFINITY;

fn tolerance() -> Tolerance {
    Tolerance::default()
}

fn block(from: [f64; 3], to: [f64; 3]) -> Solid {
    let size = [0, 1, 2].map(|axis| to[axis] - from[axis]);
    let solid = Solid::cuboid(size, &tolerance()).unwrap();
    let shift = Point3::new(from[0], from[1], from[2]) - solid.bounds().min();
    solid
        .transformed(Affine3::translation(shift), &tolerance())
        .unwrap()
}

fn pin(radius: f64, from: f64, to: f64, at: [f64; 2]) -> Solid {
    let solid = Solid::cone(radius, radius, to - from, &tolerance()).unwrap();
    let place = Affine3::translation(Vec3::new(at[0], at[1], from));
    solid.transformed(place, &tolerance()).unwrap()
}

fn plate() -> Solid {
    block([-20.0, -20.0, 0.0], [20.0, 20.0, 10.0])
}

fn without(solid: &Solid, tools: &[Solid]) -> Solid {
    tools.iter().fold(solid.clone(), |solid, tool| {
        solid.difference(tool, &tolerance()).unwrap()
    })
}

fn holes(solid: &Solid) -> Vec<Hole> {
    solid.holes(&tolerance())
}

fn kinds(solid: &Solid) -> Vec<HoleKind> {
    holes(solid).iter().map(|hole| hole.kind).collect()
}

/// Leaves out the triangles for which `is_lost` holds in their middle.
fn torn(solid: &Solid, is_lost: impl Fn(Point3) -> bool) -> Solid {
    let kept = solid.mesh().corners().filter(|[a, b, c]| {
        let sum = (*a - Point3::ORIGIN) + (*b - Point3::ORIGIN) + (*c - Point3::ORIGIN);
        !is_lost(Point3::ORIGIN + sum * (1.0 / 3.0))
    });
    let kept: Vec<_> = kept.collect();
    Solid::from_triangles(&kept, &tolerance()).unwrap().solid
}

#[test]
fn solids_without_holes_have_none() {
    let step = plate().union(&pin(5.0, 5.0, 20.0, [0.0, 0.0]), &tolerance());
    let groove = without(&plate(), &[block([-30.0, -2.0, 6.0], [30.0, 2.0, 20.0])]);
    let round = Affine3::rotation(Rotation3::from_axis_angle(Vec3::X, FRAC_PI_2).unwrap());
    let round = pin(4.0, -30.0, 30.0, [0.0, 10.0])
        .transformed(round, &tolerance())
        .unwrap();
    let channel = without(&plate(), &[round]);
    let ball = Solid::ball(8.0, &tolerance()).unwrap();
    for (index, solid) in [
        plate(),
        step.unwrap(),
        groove,
        channel,
        ball,
        pin(5.0, 0.0, 9.0, [0.0; 2]),
    ]
    .iter()
    .enumerate()
    {
        assert_eq!(kinds(solid), [], "{index}");
    }
}

#[test]
fn holes_are_found_and_filled() {
    let through = pin(3.0, -1.0, 11.0, [-10.0, 0.0]);
    let blind = block([5.0, 5.0, 4.0], [10.0, 10.0, 11.0]);
    let cavity = block([5.0, -10.0, 3.0], [9.0, -6.0, 6.0]);
    let solid = without(&plate(), &[through, blind, cavity]);
    let found = holes(&solid);
    let kinds: Vec<_> = found.iter().map(|hole| hole.kind).collect();
    assert_eq!(
        kinds,
        [HoleKind::Through, HoleKind::Blind, HoleKind::Cavity]
    );
    let volumes = [PI * 90.0, 150.0, 48.0];
    let mut filled = solid;
    for (hole, volume) in found.iter().zip(volumes) {
        assert_close!(hole.volume, volume, 1.5);
        let before = filled.volume();
        // The numbers of the triangles change with each filling.
        let center = hole.bounds.center();
        let now = holes(&filled);
        let nearest = now.iter().min_by(|a, b| {
            a.distance(&filled, center)
                .total_cmp(&b.distance(&filled, center))
        });
        filled = filled.without_hole(nearest.unwrap(), &tolerance()).unwrap();
        assert_eq!(filled.defects(), []);
        assert_close!(filled.volume() - before, volume, 1.5);
    }
    assert_close!(filled.volume(), 16000.0, 1e-6);
    assert_eq!(filled.shells(), 1);
}

#[test]
fn a_counterbore_is_one_hole() {
    let bore = pin(3.0, -1.0, 11.0, [0.0; 2]);
    let head = pin(6.0, 6.0, 11.0, [0.0; 2]);
    let solid = without(&plate(), &[bore, head]);
    let found = holes(&solid);
    assert_eq!(found.len(), 1);
    assert_eq!(
        (found[0].kind, found[0].mouths.len()),
        (HoleKind::Through, 2)
    );
    assert_close!(found[0].volume, PI * (9.0 * 6.0 + 36.0 * 4.0), 1.5);
}

#[test]
fn a_hole_across_a_pin_is_found() {
    let turn = Affine3::rotation(Rotation3::from_axis_angle(Vec3::X, FRAC_PI_2).unwrap());
    let place = Affine3::translation(Vec3::new(0.0, 0.0, 10.0));
    let drill = pin(2.0, -20.0, 20.0, [0.0; 2])
        .transformed(turn, &tolerance())
        .unwrap();
    let drill = drill.transformed(place, &tolerance()).unwrap();
    let whole = pin(8.0, 0.0, 20.0, [0.0; 2]);
    let solid = without(&whole, &[drill]);
    let found = holes(&solid);
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].kind, HoleKind::Through);
    let filled = solid.without_hole(&found[0], &tolerance()).unwrap();
    assert_eq!((filled.shells(), filled.is_closed()), (1, true));
    // The covers are flat between the points of the mouths, so they lie a little below the round surface.
    assert_close!(filled.volume(), whole.volume(), 6.0);
}

#[test]
fn something_that_stands_in_a_pocket_is_no_part_of_it() {
    let pocket = block([-10.0, -10.0, 5.0], [10.0, 10.0, 11.0]);
    for top in [8.0, 10.0] {
        let solid = without(&plate(), std::slice::from_ref(&pocket));
        let solid = solid
            .union(&pin(4.0, 2.0, top, [0.0; 2]), &tolerance())
            .unwrap();
        let found = holes(&solid);
        assert_eq!(found.len(), 1, "{top}");
        let expected = 2000.0 - PI * 16.0 * (top - 5.0);
        assert_close!(found[0].volume, expected, 0.5);
        let plug = solid.plug(&found[0], 0.0, &tolerance()).unwrap();
        assert_close!(plug.volume(), expected, 0.5);
        let filled = solid.without_hole(&found[0], &tolerance()).unwrap();
        assert_close!(filled.volume(), 16000.0, 1e-3);
        assert_eq!((filled.shells(), filled.defects().len()), (1, 0));
    }
}

#[test]
fn a_plug_fits_with_and_without_clearance() {
    let through = pin(5.0, -1.0, 11.0, [0.0; 2]);
    let solid = without(&plate(), &[through]);
    let hole = &holes(&solid)[0];
    let exact = solid.plug(hole, 0.0, &tolerance()).unwrap();
    assert_eq!(exact.defects(), []);
    assert_close!(exact.volume(), PI * 250.0, 1.5);
    let loose = solid.plug(hole, 0.2, &tolerance()).unwrap();
    assert_eq!(loose.defects(), []);
    assert_close!(loose.volume(), PI * 4.8 * 4.8 * 10.0, 1.5);
    // Its ends stay in line with the plate.
    let bounds = loose.bounds();
    assert_close!(bounds.min().z, 0.0, 1e-6);
    assert_close!(bounds.max().z, 10.0, 1e-6);
    let apart = loose.intersection(&solid, &tolerance());
    assert_eq!(apart, Err(SolidError::Empty));

    // At the bottom of a pocket there is a gap too.
    let solid = without(&plate(), &[pin(5.0, 4.0, 11.0, [0.0; 2])]);
    let loose = solid.plug(&holes(&solid)[0], 0.5, &tolerance()).unwrap();
    assert_close!(loose.bounds().min().z, 4.5, 1e-6);
    assert_close!(loose.bounds().max().z, 10.0, 1e-6);
    let wide = solid.plug(&holes(&solid)[0], 6.0, &tolerance());
    assert_eq!(wide, Err(SolidError::NoRoom));
}

#[test]
fn an_opening_is_covered() {
    let solid = without(&plate(), &[pin(5.0, -1.0, 11.0, [0.0; 2])]);
    // Without its bottom.
    let open = torn(&solid, |middle| middle.z < 1e-9);
    assert!(!open.is_closed());
    let found = holes(&open);
    assert_eq!(found.len(), 2);
    assert!(found.iter().all(|hole| hole.kind == HoleKind::Opening));
    let (closed, done) = open.mended(&tolerance()).unwrap();
    assert_eq!((done.covered, closed.defects().len()), (2, 0));

    // Half of a ball, whose border is not flat after more triangles are lost.
    let ball = Solid::ball(10.0, &tolerance()).unwrap();
    let open = torn(&ball, |p| p.z > 6.0 + 0.2 * p.x);
    let (closed, done) = open.mended(&tolerance()).unwrap();
    assert_eq!((done.covered, closed.defects().len()), (1, 0));
    assert!(closed.volume() < ball.volume() && closed.volume() > 0.7 * ball.volume());
}

#[test]
fn a_continuous_surface_ends_at_sharp_edges() {
    let solid = without(&plate(), &[pin(5.0, -1.0, 11.0, [0.0; 2])]);
    let top = solid
        .patch_at(Point3::new(15.0, 15.0, 10.0), SHARP, ALL, &tolerance())
        .unwrap();
    assert_close!(top.area, 1600.0 - PI * 25.0, 0.5);
    assert_eq!((top.borders.len(), top.is_flat), (2, true));
    assert!((top.normal.unwrap() - Vec3::Z).norm() < 1e-9);
    assert!(matches!(top.surface, Some(Surface::Plane(_))));
    let wall = solid
        .patch_at(Point3::new(4.9, 0.0, 5.0), SHARP, ALL, &tolerance())
        .unwrap();
    assert_close!(wall.area, PI * 100.0, 0.5);
    assert_eq!(
        (wall.borders.len(), wall.is_flat, wall.normal),
        (2, false, None)
    );
    assert!(matches!(wall.surface, Some(Surface::Cylinder { .. })));
    // The limit cuts it off at an angle from the point.
    let half = solid.patch_at(Point3::new(4.9, 0.0, 5.0), SHARP, FRAC_PI_2, &tolerance());
    assert_close!(half.unwrap().area, PI * 50.0, 10.0);

    // The nearest border.
    let rim = solid.loop_at(Point3::new(6.0, 0.0, 10.0), SHARP, &tolerance());
    assert!(rim.unwrap().iter().all(|p| libm::hypot(p.x, p.y) < 5.1));
    let edge = solid.loop_at(Point3::new(19.0, 0.0, 10.0), SHARP, &tolerance());
    assert!(
        edge.unwrap()
            .iter()
            .all(|p| p.x.abs().max(p.y.abs()) > 19.9)
    );
    let ball = Solid::ball(10.0, &tolerance()).unwrap();
    assert_eq!(ball.loop_at(Point3::ORIGIN, SHARP, &tolerance()), None);
}

#[test]
fn triangles_that_look_to_the_wrong_side_are_turned() {
    let solid = without(&plate(), &[block([-5.0, -5.0, 2.0], [5.0, 5.0, 6.0])]);
    let volume = solid.volume();
    let mut corners: Vec<[Point3; 3]> = solid.mesh().corners().collect();
    // Some of them, but not most of any part.
    for index in [0, 3, corners.len() - 1] {
        corners[index].swap(0, 1);
    }
    let broken = Solid::from_triangles(&corners, &tolerance()).unwrap().solid;
    assert!(!broken.defects().is_empty());
    let (mended, done) = broken.mended(&tolerance()).unwrap();
    assert_eq!((done.turned, mended.defects().len()), (3, 0));
    // The cavity is still one.
    assert_close!(mended.volume(), volume, 1e-6);

    // One of two bodies is inside out, which `from_triangles` cannot see.
    let small = block([30.0, 0.0, 0.0], [35.0, 5.0, 5.0]);
    let turned = small.mesh().corners().map(|[a, b, c]| [a, c, b]);
    let all: Vec<_> = plate().mesh().corners().chain(turned).collect();
    let both = Solid::from_triangles(&all, &tolerance()).unwrap().solid;
    let (mended, done) = both.mended(&tolerance()).unwrap();
    assert_eq!(done.turned, 12);
    assert_close!(mended.volume(), 16125.0, 1e-6);
}

#[test]
fn crowded_edges_are_resolved() {
    // A wall between two rooms, and a loose sheet that sticks out of an edge.
    let corners: Vec<_> = plate().mesh().corners().collect();
    let doubled: Vec<_> = corners.iter().chain(&corners[..2]).copied().collect();
    let broken = Solid::from_triangles(&doubled, &tolerance()).unwrap().solid;
    let (mended, done) = broken.mended(&tolerance()).unwrap();
    assert_eq!((done.doubled, mended.defects().len()), (2, 0));
    assert_close!(mended.volume(), 16000.0, 1e-6);

    let edge = [
        [-20.0, -20.0, 10.0],
        [20.0, -20.0, 10.0],
        [0.0, -30.0, 20.0],
    ];
    let sheet = edge.map(|[x, y, z]| Point3::new(x, y, z));
    let with_sheet: Vec<_> = corners.iter().copied().chain([sheet]).collect();
    let broken = Solid::from_triangles(&with_sheet, &tolerance())
        .unwrap()
        .solid;
    let has_crowded = |solid: &Solid| {
        let mut defects = solid.defects().into_iter();
        defects.any(|defect| defect.kind == DefectKind::CrowdedEdge)
    };
    assert!(has_crowded(&broken));
    let (mended, done) = broken.mended(&tolerance()).unwrap();
    assert_eq!((done.loose, mended.defects().len()), (1, 0));
    assert_close!(mended.volume(), 16000.0, 1e-6);
}

#[test]
fn bodies_that_only_touch_are_moved_apart() {
    let one = block([0.0; 3], [10.0; 3]);
    for (corner, size) in [([10.0, 10.0, 0.0], 10.0), ([10.0; 3], 5.0)] {
        let to = corner.map(|value| value + size);
        let other = block(corner, to);
        let both: Vec<_> = one.mesh().corners().chain(other.mesh().corners()).collect();
        let touching = Solid::from_triangles(&both, &tolerance()).unwrap().solid;
        assert!(!touching.defects().is_empty());
        let (mended, done) = touching.mended(&tolerance()).unwrap();
        assert_eq!(mended.defects(), [], "{corner:?}");
        assert!(done.separated > 0);
        assert_close!(mended.volume(), 1000.0 + size * size * size, 10.0);
        assert_eq!(mended.shells(), 2);
    }
}

#[test]
fn a_sound_solid_stays() {
    let solid = without(&plate(), &[pin(5.0, -1.0, 11.0, [0.0; 2])]);
    let (mended, done) = solid.mended(&tolerance()).unwrap();
    assert_eq!(done, crate::Mended::default());
    assert_close!(mended.volume(), solid.volume(), 1e-9);
}

proptest! {
    #![proptest_config(ProptestConfig { cases: 24, ..ProptestConfig::default() })]

    /// Drilling a plate and filling the holes gives the plate again, however it is turned.
    #[test]
    fn filling_undoes_drilling(
        radius in 1.0..5.0_f64,
        depth in 1.0..14.0_f64,
        x in -8.0..8.0_f64,
        axis in crate::testing::direction3(),
        angle in 0.0..PI,
    ) {
        prop_assume!((depth - 10.0).abs() > 0.1);
        let turn = Affine3::rotation(Rotation3::from_axis_angle(axis, angle).unwrap());
        let place = |solid: Solid| solid.transformed(turn, &tolerance()).unwrap();
        let drill = place(pin(radius, 10.0 - depth, 12.0, [x, 0.0]));
        let solid = without(&place(plate()), &[drill]);
        let found = holes(&solid);
        prop_assert_eq!(found.len(), 1);
        let kind = if depth > 10.0 { HoleKind::Through } else { HoleKind::Blind };
        prop_assert_eq!(found[0].kind, kind);
        let filled = solid.without_hole(&found[0], &tolerance()).unwrap();
        prop_assert!((filled.volume() - 16000.0).abs() < 1e-3);
        prop_assert_eq!(filled.shells(), 1);
        prop_assert!(filled.is_closed());
    }
}

#[test]
fn a_ring_goes_around_a_box_across_the_nearest_edge() {
    let cube = block([0.0; 3], [10.0; 3]);
    // Next to a vertical edge, the ring has the four upright sides.
    let ring = |solid: &Solid, at: [f64; 3]| {
        solid.ring_at(Point3::new(at[0], at[1], at[2]), SHARP, &tolerance())
    };
    let upright = ring(&cube, [0.0, 0.5, 5.0]).unwrap();
    assert_close!(upright.area, 400.0, 1e-9);
    assert_eq!(upright.borders.len(), 2);
    assert_eq!(upright.normal, None);
    // Next to an upper edge, it goes over the top.
    let over = ring(&cube, [0.0, 5.0, 9.5]).unwrap();
    assert_eq!(over.borders.len(), 2);
    assert!(
        over.bounds.max().z == 10.0
            && over
                .borders
                .iter()
                .flatten()
                .all(|p| p.y == 0.0 || p.y == 10.0)
    );

    // Holes in the sides and in the ends do not matter.
    let drilled = without(&cube, &[pin(2.0, -1.0, 11.0, [5.0, 5.0])]);
    assert_close!(ring(&drilled, [0.0, 0.5, 5.0]).unwrap().area, 400.0, 1e-6);

    // Two of the sides are inclined, so that nothing goes over the edges between them.
    let ball = Solid::ball(5.0, &tolerance()).unwrap();
    assert!(ring(&ball, [5.0, 0.0, 0.0]).is_none());
}

/// A room with windows of several forms, and a door down to the floor inside.
fn cabin() -> Solid {
    let room = without(
        &block([-20.0, -15.0, 0.0], [20.0, 15.0, 30.0]),
        &[block([-17.0, -12.0, 3.0], [17.0, 12.0, 27.0])],
    );
    let across = Rotation3::from_axis_angle(Vec3::X, FRAC_PI_2).unwrap();
    let round = Solid::cone(4.0, 4.0, 5.0, &tolerance()).unwrap();
    let round = round.transformed(Affine3::rotation(across), &tolerance());
    let place = Affine3::translation(Vec3::new(10.0, -11.0, 15.0));
    let round = round.unwrap().transformed(place, &tolerance()).unwrap();
    without(
        &room,
        &[
            block([-15.0, -16.0, 3.0], [-7.0, -11.0, 20.0]),
            block([16.0, -5.0, 10.0], [21.0, 5.0, 20.0]),
            round,
        ],
    )
}

#[test]
fn windows_and_doors_are_holes() {
    let cabin = cabin();
    let mut holes = holes(&cabin);
    // The whole room, whose doors and windows could be covered.
    let room = holes.remove(0);
    assert_close!(room.volume, 24.0 * 34.0 * 24.0 + 708.0 + 48.0 * PI, 1.0);
    let volumes: Vec<f64> = holes.iter().map(|hole| hole.volume).collect();
    assert_eq!(volumes.len(), 3, "{volumes:?}");
    // The door, the square window and the round one.
    for (volume, right) in volumes.iter().zip([408.0, 300.0, 48.0 * PI]) {
        assert_close!(*volume, right, 1.0);
    }
    for (hole, right) in holes.iter().zip([408.0, 300.0, 48.0 * PI]) {
        let filled = cabin.without_hole(hole, &tolerance()).unwrap();
        assert_eq!((filled.shells(), filled.defects()), (1, vec![]));
        assert_close!(filled.volume(), cabin.volume() + right, 1.0);
        assert_eq!(filled.holes(&tolerance()).len(), 3);
        let plug = cabin.plug(hole, 0.0, &tolerance()).unwrap();
        assert_eq!((plug.shells(), plug.defects()), (1, vec![]));
        assert_close!(plug.volume(), right, 1.0);
        let loose = cabin.plug(hole, 0.2, &tolerance()).unwrap();
        assert!(loose.volume() < 0.97 * right, "{}", loose.volume());
        let common = cabin.intersection(&loose, &tolerance());
        assert_eq!(common.map(|solid| solid.volume()), Err(SolidError::Empty));
    }
}

#[test]
fn a_line_goes_through_the_first_mouth() {
    let cabin = cabin();
    let mut holes = holes(&cabin);
    // The whole room, whose doors and windows could be covered.
    let room = holes.remove(0);
    assert_close!(room.volume, 24.0 * 34.0 * 24.0 + 708.0 + 48.0 * PI, 1.0);
    let through = |from: [f64; 3], to: [f64; 3]| -> Vec<bool> {
        let [from, to] = [from, to].map(|[x, y, z]| Point3::new(x, y, z));
        let crossed = holes.iter().map(|hole| hole.crossed(from, to).is_some());
        crossed.collect()
    };
    assert_eq!(
        through([-11.0, -90.0, 12.0], [-11.0, 90.0, 12.0]),
        [true, false, false]
    );
    assert_eq!(
        through([90.0, 0.0, 15.0], [0.0, 0.0, 15.0]),
        [false, true, false]
    );
    assert_eq!(through([0.0, -90.0, 15.0], [0.0, 90.0, 15.0]), [false; 3]);
}

#[test]
fn notches_and_steps_are_no_doors() {
    let notched = without(&plate(), &[block([-5.0, -21.0, -1.0], [5.0, -10.0, 11.0])]);
    assert_eq!(kinds(&notched), []);
    let stairs = without(&plate(), &[block([-21.0, -21.0, 5.0], [0.0, 21.0, 11.0])]);
    assert_eq!(kinds(&stairs), []);
}

#[test]
fn a_filled_hole_leaves_no_spare_vertices() {
    let plate = plate();
    let drilled = without(&plate, &[pin(5.0, -1.0, 11.0, [3.0, 4.0])]);
    let hole = &holes(&drilled)[0];
    let filled = drilled.without_hole(hole, &tolerance()).unwrap();
    assert!(filled.mesh().vertices().len() > 50);
    let less = filled
        .without_spare_vertices(hole.bounds, &tolerance())
        .unwrap();
    assert_eq!((less.mesh().vertices().len(), less.defects()), (8, vec![]));
    assert_eq!(less.mesh().triangles().len(), 12);
    assert_close!(less.volume(), 16000.0, 1e-9);

    // What is needed stays: the other hole, and the edges of a slanted cut.
    let two = without(&drilled, &[pin(3.0, -1.0, 11.0, [-10.0, -10.0])]);
    let large = &holes(&two)[0];
    let filled = two.without_hole(large, &tolerance()).unwrap();
    let less = filled
        .without_spare_vertices(large.bounds, &tolerance())
        .unwrap();
    assert_eq!((less.shells(), less.defects()), (1, vec![]));
    assert_close!(less.volume(), filled.volume(), 1e-9);
    assert_eq!(kinds(&less), [HoleKind::Through]);
    let mut left = less.mesh().vertices().iter();
    assert!(!left.any(|&vertex| large.bounds.contains(vertex)));
}

proptest! {
    #[test]
    fn removing_spare_vertices_keeps_solids_sound(
        holes in prop::collection::vec((-15.0..15.0, -15.0..15.0, 1.0..4.0, -3.0..9.0), 1..5),
    ) {
        let tools: Vec<Solid> = holes
            .iter()
            .map(|&(x, y, radius, from): &(f64, f64, f64, f64)| pin(radius, from, 11.0, [x, y]))
            .collect();
        let mut solid = without(&plate(), &tools);
        while let Some(hole) = self::holes(&solid).first() {
            let filled = solid.without_hole(hole, &tolerance()).unwrap();
            let less = filled.without_spare_vertices(hole.bounds, &tolerance()).unwrap();
            prop_assert_eq!(less.defects().len(), 0);
            prop_assert!(less.is_closed());
            prop_assert!((less.volume() - filled.volume()).abs() < 1e-3);
            prop_assert!(less.volume() > solid.volume());
            solid = less;
        }
    }
}

#[test]
fn a_door_down_to_the_ground_in_front_is_found() {
    // The door has no sill, so that no cover closes the house.
    let house = without(
        &block([-20.0, -30.0, 0.0], [20.0, 15.0, 30.0]),
        &[
            block([-21.0, -31.0, 3.0], [21.0, -15.0, 31.0]),
            block([-17.0, -12.0, 3.0], [17.0, 12.0, 27.0]),
            block([-15.0, -16.0, 3.0], [-7.0, -11.0, 20.0]),
            block([16.0, -5.0, 10.0], [21.0, 5.0, 20.0]),
        ],
    );
    let holes = holes(&house);
    let volumes: Vec<f64> = holes.iter().map(|hole| hole.volume).collect();
    assert_eq!(volumes.len(), 2, "{volumes:?}");
    assert_close!(volumes[0], 408.0, 1.0);
    assert_close!(volumes[1], 300.0, 1.0);
    let filled = house.without_hole(&holes[0], &tolerance()).unwrap();
    assert_eq!((filled.shells(), filled.defects()), (1, vec![]));
    assert_close!(filled.volume(), house.volume() + 408.0, 1.0);
}

#[test]
fn overhangs_are_found_one_by_one() {
    // A table with two tops on one leg: the lower one is a wedge that leans 45° at one side.
    let leg = block([-2.0, -2.0, 0.0], [2.0, 2.0, 20.0]);
    let top = block([-10.0, -10.0, 20.0], [10.0, 10.0, 22.0]);
    let shelf = block([1.0, -2.0, 8.0], [8.0, 2.0, 10.0]);
    let table = leg.union(&top, &tolerance()).unwrap();
    let table = table.union(&shelf, &tolerance()).unwrap();
    let found = table.overhangs(0.8, 0.01);
    // What lies on the bed is none.
    assert_eq!(found.len(), 2, "{found:?}");
    assert_close!(found[0].area, 400.0 - 16.0, 1e-9);
    assert_close!(found[1].area, 6.0 * 4.0, 1e-9);
    for overhang in &found {
        assert!(overhang.is_near(&table, overhang.point, 1e-6));
    }
    assert!(!found[0].is_near(&table, found[1].point, 1.0));
    assert!(!found[1].is_near(&table, Point3::new(5.0, 0.0, 10.0), 1.0));
}

#[test]
fn only_what_leans_enough_hangs() {
    // The side of a cone that becomes wider leans by atan(5 / 5) = 45°.
    let cone = Solid::cone(5.0, 10.0, 5.0, &tolerance()).unwrap();
    assert_eq!(cone.overhangs(44_f64.to_radians(), 0.01).len(), 1);
    assert_eq!(cone.overhangs(46_f64.to_radians(), 0.01).len(), 0);
}

#[test]
fn a_bridge_is_held_at_both_ends() {
    // A table on two walls, with a top that reaches beyond them on one side only in the second case.
    let wall = |x: f64| block([x, 0.0, 0.0], [x + 2.0, 20.0, 10.0]);
    let table = |end: f64| {
        let top = block([0.0, 0.0, 10.0], [end, 20.0, 12.0]);
        let walls = wall(0.0).union(&wall(14.0), &tolerance()).unwrap();
        walls.union(&top, &tolerance()).unwrap()
    };
    let found = table(16.0).overhangs(0.8, 0.01);
    assert_eq!(found.len(), 1);
    assert_close!(found[0].span.unwrap(), 12.0, 1e-9);
    let found = table(22.0).overhangs(0.8, 0.01);
    let spans: Vec<_> = found.iter().map(|overhang| overhang.span).collect();
    assert_eq!(found.len(), 2);
    assert!(spans[0].is_some() && spans[1].is_none(), "{spans:?}");
    // A top on one leg is held nowhere at its sides.
    let leg = block([-2.0, -2.0, 0.0], [2.0, 2.0, 20.0]);
    let top = block([-10.0, -10.0, 20.0], [10.0, 10.0, 22.0]);
    let found = leg.union(&top, &tolerance()).unwrap().overhangs(0.8, 0.01);
    assert_eq!(found[0].span, None);
}

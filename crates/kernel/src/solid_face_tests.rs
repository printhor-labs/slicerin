//! Tests of the faces of solids: their exact surfaces, moving them and their outlines.

use std::f64::consts::PI;

use proptest::prelude::*;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use crate::testing::*;
use crate::{
    Affine3, Bezier, Bounds3, Curve, Curve2, FillRule, Line, Path2, Point2, Point3, Region2,
    Rotation3, Solid, SolidError, SolidFace, Surface, Tolerance, Vec3,
};

const EXACT: Tolerance = Tolerance {
    grid: 1e-6,
    chord: 1e-3,
    fit: 1e-2,
    output: 1e-2,
};

fn moved(solid: &Solid, x: f64, y: f64, z: f64) -> Solid {
    let place = Affine3::translation(Vec3::new(x, y, z));
    solid.transformed(place, &EXACT).unwrap()
}

/// A plate of 40 × 20 × 5 mm with a hole of radius 4 around the Z axis.
fn plate() -> Solid {
    let plate = Solid::cuboid([40.0, 20.0, 5.0], &EXACT).unwrap();
    let pin = Solid::cone(4.0, 4.0, 7.0, &EXACT).unwrap();
    plate
        .difference(&moved(&pin, 0.0, 0.0, -1.0), &EXACT)
        .unwrap()
}

fn kind(face: &SolidFace) -> &'static str {
    match &face.surface {
        None => "mesh",
        Some(Surface::Plane(_)) => "plane",
        Some(Surface::Cylinder { .. }) => "cylinder",
        Some(Surface::Cone { .. }) => "cone",
        Some(Surface::Sphere { .. }) => "sphere",
        Some(Surface::Torus { .. }) => "torus",
        Some(Surface::Nurbs(_)) => "nurbs",
    }
}

fn kinds(solid: &Solid) -> Vec<&'static str> {
    let mut kinds: Vec<_> = solid.faces(&EXACT).iter().map(kind).collect();
    kinds.sort_unstable();
    kinds
}

fn find(solid: &Solid, wanted: &str) -> SolidFace {
    let mut faces = solid.faces(&EXACT).into_iter();
    faces.find(|face| kind(face) == wanted).unwrap()
}

fn looking(solid: &Solid, direction: Vec3) -> SolidFace {
    let mut faces = solid.faces(&EXACT).into_iter();
    let is_there = |face: &SolidFace| {
        face.plane()
            .is_some_and(|p| p.normal().dot(direction) > 0.999)
    };
    faces.find(is_there).unwrap()
}

/// All corners are on the surface of their triangle, and the solid is sound.
fn check(solid: &Solid) {
    assert_eq!(solid.defects(), []);
    for (index, corners) in solid.mesh().corners().enumerate() {
        if let Some(surface) = solid.mesh().surface(index) {
            for corner in corners {
                let distance = surface.distance(corner);
                assert!(distance <= EXACT.fit * 1.01, "{distance} from {surface:?}");
            }
        }
    }
}

/// The same triangles without surfaces, as in a file.
fn read(solid: &Solid) -> Solid {
    let triangles: Vec<_> = solid.mesh().corners().collect();
    Solid::from_triangles(&triangles, &EXACT).unwrap().solid
}

#[test]
fn shapes_know_their_faces() {
    let block = Solid::cuboid([10.0, 20.0, 5.0], &EXACT).unwrap();
    assert_eq!(kinds(&block), ["plane"; 6]);
    let pin = Solid::cone(5.0, 5.0, 8.0, &EXACT).unwrap();
    assert_eq!(kinds(&pin), ["cylinder", "plane", "plane"]);
    let cone = Solid::cone(6.0, 3.0, 8.0, &EXACT).unwrap();
    assert_eq!(kinds(&cone), ["cone", "plane", "plane"]);
    let ball = Solid::ball(10.0, &EXACT).unwrap();
    assert_eq!(kinds(&ball), ["sphere"]);
    let ring = Solid::ring(10.0, 3.0, &EXACT).unwrap();
    assert_eq!(kinds(&ring), ["torus"]);
    for solid in [block, pin, cone, ball, ring] {
        check(&solid);
    }
}

fn wave() -> Region2 {
    let p = Point2::new;
    let top = Bezier::new([p(10.0, 5.0), p(7.0, 9.0), p(3.0, 1.0), p(1.0, 5.0)]);
    let corners = [p(1.0, 5.0), p(1.0, 0.0), p(10.0, 0.0), p(10.0, 5.0)];
    let mut curves: Vec<Curve2> = vec![top.into()];
    curves.extend(
        corners
            .windows(2)
            .map(|ends| Curve2::from(Line::new(ends[0], ends[1]))),
    );
    let path = Path2::new(curves, 0.0).unwrap();
    Region2::from_loops(&[path], FillRule::NonZero, &EXACT)
        .unwrap()
        .region
}

#[test]
fn free_forms_stay_exact() {
    let block = Solid::extrusion(&wave(), 6.0, &EXACT).unwrap();
    let mut expected = vec!["nurbs"];
    expected.extend(["plane"; 5]);
    assert_eq!(kinds(&block), expected);
    check(&block);
    let vase = Solid::revolution(&wave(), 2.0, &EXACT).unwrap();
    let count = |wanted| kinds(&vase).iter().filter(|&&kind| kind == wanted).count();
    assert_eq!(
        (count("nurbs"), count("cylinder"), count("plane")),
        (1, 2, 3)
    );
    check(&vase);
}

#[test]
fn booleans_and_transforms_keep_the_faces() {
    let plate = plate();
    let mut expected = vec!["cylinder"];
    expected.extend(["plane"; 6]);
    assert_eq!(kinds(&plate), expected);
    check(&plate);
    let hole = find(&plate, "cylinder");
    assert!(!hole.is_convex);
    let turn =
        Affine3::rotation(Rotation3::from_axis_angle(Vec3::new(1.0, 2.0, 3.0), 0.7).unwrap());
    let turned = plate
        .transformed(turn * Affine3::scale(Vec3::new(2.0, 2.0, 2.0)), &EXACT)
        .unwrap();
    assert_eq!(kinds(&turned), expected);
    check(&turned);
    let Some(Surface::Cylinder { radius, .. }) = find(&turned, "cylinder").surface else {
        panic!("a hole is a cylinder");
    };
    assert_close!(radius, 8.0, 1e-9);
    // An oval hole is no longer one of the known surfaces.
    let stretch = Affine3::scale(Vec3::new(2.0, 1.0, 1.0));
    let stretched = plate.transformed(stretch, &EXACT).unwrap();
    expected[0] = "mesh";
    assert_eq!(kinds(&stretched), expected);
}

#[test]
fn faces_of_files_are_recognised_where_they_are_flat() {
    let file = read(&plate());
    let mut expected = vec!["mesh"];
    expected.extend(["plane"; 6]);
    assert_eq!(kinds(&file), expected);
    // Exact and other faces in one solid.
    let pin = Solid::cone(2.0, 2.0, 3.0, &EXACT).unwrap();
    let both = file.union(&moved(&pin, 12.0, 0.0, 4.0), &EXACT).unwrap();
    let mut expected = vec!["cylinder", "mesh"];
    expected.extend(["plane"; 7]);
    assert_eq!(kinds(&both), expected);
    check(&both);
    let ball = read(&Solid::ball(10.0, &EXACT).unwrap());
    assert_eq!(kinds(&ball), ["mesh"]);
}

#[test]
fn flat_faces_move_with_their_holes() {
    for solid in [plate(), read(&plate())] {
        let area = solid.volume() / 5.0;
        for distance in [3.0, 0.5, -1.0, -4.0] {
            let top = looking(&solid, Vec3::Z);
            let result = solid.with_moved_face(&top, distance, &EXACT).unwrap();
            check(&result);
            assert_close!(result.volume(), area * (5.0 + distance), 1e-6);
            assert_close!(result.bounds().max().z, 5.0 + distance, 1e-9);
            // No new faces appear.
            assert_eq!(kinds(&result), kinds(&solid));
        }
        let right = looking(&solid, Vec3::X);
        let wider = solid.with_moved_face(&right, 5.0, &EXACT).unwrap();
        assert_close!(wider.volume() - solid.volume(), 500.0, 1e-6);
    }
}

#[test]
fn round_faces_get_another_radius() {
    let solid = plate();
    let hole = find(&solid, "cylinder");
    for (distance, radius) in [(-1.5, 5.5), (1.0, 3.0), (3.5, 0.5)] {
        let result = solid.with_moved_face(&hole, distance, &EXACT).unwrap();
        check(&result);
        assert_eq!(kinds(&result), kinds(&solid));
        let face = find(&result, "cylinder");
        let Some(Surface::Cylinder { radius: found, .. }) = face.surface else {
            panic!("the hole stays a cylinder");
        };
        assert_close!(found, radius, 1e-9);
        let volume = 5.0 * (800.0 - PI * radius * radius);
        assert_close!(result.volume(), volume, 0.05 * face.area);
    }
    let gone = solid.with_moved_face(&hole, 4.0, &EXACT);
    assert_eq!(gone, Err(SolidError::Vanished));

    let ball = Solid::ball(10.0, &EXACT).unwrap();
    let face = find(&ball, "sphere");
    assert!(face.is_convex);
    let larger = ball.with_moved_face(&face, 2.0, &EXACT).unwrap();
    assert_eq!(kinds(&larger), ["sphere"]);
    assert_close!(
        larger.volume(),
        4.0 / 3.0 * PI * 1728.0,
        0.02 * larger.surface_area()
    );
}

#[test]
fn what_cannot_move_is_refused() {
    let cone = Solid::cone(6.0, 3.0, 8.0, &EXACT).unwrap();
    let side = find(&cone, "cone");
    let result = cone.with_moved_face(&side, 1.0, &EXACT);
    assert!(matches!(result, Err(SolidError::Slanted { .. })));
    let ball = read(&Solid::ball(10.0, &EXACT).unwrap());
    let result = ball.with_moved_face(&find(&ball, "mesh"), 1.0, &EXACT);
    assert!(matches!(result, Err(SolidError::Rough { .. })));
    let block = Solid::cuboid([10.0; 3], &EXACT).unwrap();
    let result = block.with_moved_face(&looking(&block, Vec3::Z), -10.0, &EXACT);
    assert_eq!(result, Err(SolidError::Empty));
}

#[test]
fn outlines_have_exact_arcs() {
    let solid = plate();
    let top = looking(&solid, Vec3::Z);
    let outline = solid.face_outline(&top, Affine3::IDENTITY, &EXACT).unwrap();
    assert_close!(outline.area(1e-9), 800.0 - 16.0 * PI, 1e-6);
    let arcs = outline.loops().flat_map(Path2::curves);
    assert!(arcs.filter(|curve| matches!(curve, Curve2::Arc(_))).count() > 0);
    // Extruded again, the hole is a cylinder.
    let again = Solid::extrusion(&outline, 2.0, &EXACT).unwrap();
    assert_eq!(kinds(&again), kinds(&solid));

    // A rounded corner is an arc that meets its neighbours.
    let pin = Solid::cone(5.0, 5.0, 5.0, &EXACT).unwrap();
    let bar = Solid::cuboid([20.0, 10.0, 5.0], &EXACT).unwrap();
    let slot = pin.union(&moved(&bar, 10.0, 0.0, 0.0), &EXACT).unwrap();
    let outline = slot.face_outline(&looking(&slot, Vec3::Z), Affine3::IDENTITY, &EXACT);
    let outline = outline.unwrap();
    assert_close!(outline.area(1e-9), 200.0 + 12.5 * PI, 5.0 * PI * EXACT.fit);
    let curves: Vec<&Curve2> = outline.loops().flat_map(Path2::curves).collect();
    assert!(curves.len() <= 6, "{curves:?}");
    for path in outline.loops() {
        assert!(path.is_closed(1e-4));
        assert_close!(path.start(), path.curves()[0].start(), 1e-9);
    }
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(150))]
    #[test]
    fn faces_of_turned_solids_move_too(turn in rotation3(), distance in 0.2..4.0_f64, is_in in any::<bool>()) {
        let place = Affine3::rotation(turn);
        let solid = plate().transformed(place, &EXACT).unwrap();
        let distance = if is_in { -distance } else { distance };
        let top = looking(&solid, turn * Vec3::Z);
        let result = solid.with_moved_face(&top, distance, &EXACT).unwrap();
        prop_assert_eq!(result.defects(), []);
        let area = solid.volume() / 5.0;
        prop_assert!((result.volume() - area * (5.0 + distance)).abs() < 0.01);
        let hole = find(&solid, "cylinder");
        let wider = solid.with_moved_face(&hole, -1.0, &EXACT).unwrap();
        prop_assert_eq!(wider.defects(), []);
        prop_assert!((solid.volume() - wider.volume() - 45.0 * PI).abs() < 1.0);
    }
}

#[test]
fn a_box_around_a_face_is_tight() {
    let hole = find(&plate(), "cylinder").bounds;
    let expected = [Point3::new(-4.0, -4.0, 0.0), Point3::new(4.0, 4.0, 5.0)];
    let expected = Bounds3::from_points(expected).unwrap();
    assert!(hole.min().is_close(expected.min(), 0.02) && hole.max().is_close(expected.max(), 0.02));
}

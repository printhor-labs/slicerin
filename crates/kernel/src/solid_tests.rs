//! Tests of solids made from separate triangles.

use proptest::prelude::*;
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use crate::testing::{Soup, assert_close, cuboid, rotation3, scalar, sphere, torus, vec3};
use crate::{Affine3, Assembled, DefectKind, Point3, Repairs, Solid, SolidError, Tolerance, Vec3};

fn assemble(soup: &[[Point3; 3]]) -> Assembled {
    Solid::from_triangles(soup, &Tolerance::default()).unwrap()
}

fn cube() -> Soup {
    cuboid(Point3::ORIGIN, Point3::new(10.0, 10.0, 10.0))
}

fn kinds(solid: &Solid) -> Vec<DefectKind> {
    solid.defects().iter().map(|defect| defect.kind).collect()
}

#[test]
fn a_cube_has_eight_vertices() {
    let Assembled { solid, repairs } = assemble(&cube());
    assert_eq!(repairs, Repairs::default());
    assert_eq!(solid.mesh().vertices().len(), 8);
    assert_eq!(solid.volume(), 1000.0);
    assert_eq!(solid.surface_area(), 600.0);
    assert_eq!(solid.bounds().size(), Vec3::new(10.0, 10.0, 10.0));
    assert_eq!(solid.shells(), 1);
    assert!(solid.is_closed());
    assert_eq!(solid.defects(), []);
}

#[test]
fn curved_solids_approach_their_volume() {
    use std::f64::consts::PI;
    let ball = assemble(&sphere(10.0, 6)).solid;
    assert_close!(ball.volume(), 4000.0 / 3.0 * PI, 4.0);
    let ring = assemble(&torus(20.0, 5.0, 200, 200)).solid;
    assert_close!(ring.volume(), 2.0 * PI * PI * 20.0 * 25.0, 10.0);
    // Vertices minus edges plus triangles: two for a sphere and zero for a torus.
    for (solid, characteristic) in [(ball, 2), (ring, 0)] {
        let mesh = solid.mesh();
        let (vertices, triangles) = (mesh.vertices().len(), mesh.triangles().len());
        let edges = 3 * triangles / 2;
        assert_eq!(vertices + triangles - edges, characteristic);
        assert_eq!(solid.defects(), []);
    }
}

#[test]
fn a_surface_inside_out_is_turned() {
    let mut soup = cube();
    soup.iter_mut().for_each(|triangle| triangle.reverse());
    let Assembled { solid, repairs } = assemble(&soup);
    assert!(repairs.turned);
    assert_eq!(solid.volume(), 1000.0);
}

#[test]
fn a_cavity_reduces_the_volume() {
    let mut soup = cube();
    let mut cavity = cuboid(Point3::new(4.0, 4.0, 4.0), Point3::new(6.0, 6.0, 6.0));
    cavity.iter_mut().for_each(|triangle| triangle.reverse());
    soup.extend(cavity);
    let Assembled { solid, repairs } = assemble(&soup);
    assert_eq!(repairs, Repairs::default());
    assert_close!(solid.volume(), 992.0, 1e-9);
    assert_eq!(solid.shells(), 2);
}

#[test]
fn small_gaps_are_closed() {
    let gap = 5e-3;
    let mut soup = cube();
    for corner in &mut soup[0] {
        *corner += Vec3::new(gap, 0.0, 0.0);
    }
    let Assembled { solid, repairs } = assemble(&soup);
    assert!(solid.is_closed());
    assert_eq!(repairs.moved_vertices, 3);
    assert_close!(repairs.error, gap, 1e-12);
    assert_close!(solid.volume(), 1000.0, 1.0);
}

#[test]
fn defects_that_cannot_be_repaired_are_reported() {
    let missing = assemble(&cube()[1..]);
    assert!(!missing.solid.is_closed());
    assert_eq!(missing.repairs, Repairs::default());
    assert_eq!(kinds(&missing.solid), [DefectKind::OpenEdge; 3]);

    let mut soup = cube();
    soup[0].reverse();
    let turned = assemble(&soup).solid;
    assert_eq!(kinds(&turned), [DefectKind::MisorientedEdge; 3]);

    let corner = |z: f64| Point3::new(10.0, 10.0, z);
    let mut soup = cube();
    soup.extend(cuboid(corner(0.0), Point3::new(20.0, 20.0, 10.0)));
    let touching = assemble(&soup).solid;
    assert!(touching.is_closed());
    assert_eq!(kinds(&touching), [DefectKind::CrowdedEdge]);
    assert_eq!(touching.defects()[0].position, corner(5.0));

    let mut soup = cube();
    soup.extend(cuboid(corner(10.0), Point3::new(20.0, 20.0, 20.0)));
    let touching = assemble(&soup).solid;
    assert_eq!(kinds(&touching), [DefectKind::PinchedVertex]);
    assert_eq!(touching.defects()[0].position, corner(10.0));
}

#[test]
fn triangles_that_are_not_a_solid_are_rejected() {
    let tolerance = Tolerance::default();
    let solid = |soup: &[[Point3; 3]]| Solid::from_triangles(soup, &tolerance).map(|_| ());
    assert_eq!(solid(&[]), Err(SolidError::Empty));
    assert_eq!(solid(&[[Point3::ORIGIN; 3]]), Err(SolidError::Empty));
    for (value, is_expected) in [
        (
            f64::NAN,
            (|error| matches!(error, SolidError::NotFinite { index: 3 })) as fn(_) -> _,
        ),
        (1e30, |error| matches!(error, SolidError::TooLarge { .. })),
    ] {
        let mut soup = cube();
        soup[3][1].y = value;
        assert!(is_expected(solid(&soup).unwrap_err()));
    }
}

proptest! {
    #[test]
    fn a_transform_scales_the_volume(turn in rotation3(), factors in vec3()) {
        let size = |factor: f64| 0.1 + factor.abs() / 100.0;
        let factors = Vec3::new(-size(factors.x), size(factors.y), size(factors.z));
        let solid = assemble(&torus(30.0, 10.0, 7, 5)).solid;
        // The negative factor mirrors it, and it must not end inside out.
        let transform = Affine3::rotation(turn) * Affine3::scale(factors);
        let moved = solid.transformed(transform, &Tolerance::default()).unwrap();
        prop_assert_eq!(moved.defects(), []);
        let expected = solid.volume() * transform.determinant().abs();
        assert_close!(moved.volume(), expected, 1e-9 * expected);
    }

    #[test]
    fn placement_keeps_volume_and_connections(
        turn in rotation3(), shift in vec3(), size in 1.0..50.0, noise in scalar(),
    ) {
        let mut soup = torus(3.0 * size, size, 7, 5);
        for corner in soup.as_flattened_mut() {
            *corner = Point3::ORIGIN + turn * (*corner - Point3::ORIGIN) + shift;
        }
        // The order of the triangles does not matter.
        let count = soup.len();
        soup.rotate_left(noise.abs() as usize % count);
        let solid = assemble(&soup).solid;
        prop_assert_eq!(solid.defects(), []);
        prop_assert_eq!(solid.mesh().vertices().len(), 35);
        let original = assemble(&torus(3.0 * size, size, 7, 5)).solid;
        assert_close!(solid.volume(), original.volume(), 1e-9 * original.volume());
    }
}

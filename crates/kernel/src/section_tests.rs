//! Tests of the sections of solids.

use proptest::{collection::vec, prelude::*};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use crate::testing::{Soup, assert_close, cuboid, hash, rotation3, sphere, torus, vec3};
use crate::{
    Curve, Frame, Note, NoteKind, Point3, RegionError, Resolved, Rotation3, Solid, Tolerance, Vec3,
};

const FLOOR: Frame = Frame {
    origin: Point3::ORIGIN,
    rotation: Rotation3::IDENTITY,
};

fn solid(soup: &[[Point3; 3]]) -> Solid {
    let tolerance = Tolerance::default();
    Solid::from_triangles(soup, &tolerance).unwrap().solid
}

fn cut(solid: &Solid, frame: &Frame, heights: &[f64]) -> Vec<Resolved> {
    let tolerance = Tolerance::default();
    let sections = solid.sections(frame, heights.to_vec(), &tolerance);
    sections.map(Result::unwrap).collect()
}

fn area(section: &Resolved) -> f64 {
    section.region.area(1e-9)
}

fn cube(min: [f64; 3], size: f64) -> Soup {
    let min = Point3::new(min[0], min[1], min[2]);
    cuboid(min, min + Vec3::new(size, size, size))
}

/// The volume according to the areas of the sections.
///
/// Between two consecutive vertices the area is a polynomial of degree two, so two
/// samples per interval give the exact integral.
///
/// # References
///
/// - [Gauss–Legendre quadrature](https://en.wikipedia.org/wiki/Gauss%E2%80%93Legendre_quadrature)
fn integrated_volume(solid: &Solid, frame: &Frame) -> f64 {
    let vertices = solid.mesh().vertices().iter();
    let mut levels: Vec<f64> = vertices.map(|&vertex| frame.to_local(vertex).z).collect();
    levels.sort_by(f64::total_cmp);
    levels.dedup_by(|a, b| *a - *b < 1e-9);
    let (mut heights, mut weights) = (Vec::new(), Vec::new());
    for pair in levels.windows(2) {
        let half = (pair[1] - pair[0]) / 2.0;
        for side in [-1.0, 1.0] {
            heights.push(f64::midpoint(pair[0], pair[1]) + side * half / 3_f64.sqrt());
            weights.push(half);
        }
    }
    let sections = cut(solid, frame, &heights);
    // A plane that almost touches a face may leave slivers thinner than the tolerance.
    let notes = sections.iter().flat_map(|section| &section.notes);
    let notes = notes.filter(|note| note.kind != NoteKind::DroppedLoop);
    assert_eq!(notes.collect::<Vec<_>>(), Vec::<&Note>::new());
    let areas = sections.iter().zip(weights);
    areas.map(|(section, weight)| area(section) * weight).sum()
}

#[test]
fn areas_integrate_to_the_volume() {
    let tilted = Frame::from_normal(Point3::new(1.0, 2.0, 3.0), Vec3::new(0.3, -0.5, 0.8));
    let mut parts = cube([0.0; 3], 10.0);
    parts.extend(cube([20.0, 0.0, 5.0], 7.0));
    let mut cavity = cube([2.0, 3.0, 4.0], 3.0);
    cavity.iter_mut().for_each(|triangle| triangle.reverse());
    parts.extend(cavity);
    let soups = [
        cube([0.0; 3], 10.0),
        sphere(10.0, 2),
        torus(20.0, 5.0, 24, 12),
        parts,
    ];
    for soup in soups {
        let solid = solid(&soup);
        for frame in [FLOOR, tilted.unwrap()] {
            let volume = solid.volume();
            assert_close!(integrated_volume(&solid, &frame), volume, 1e-8 * volume);
        }
    }
}

#[test]
fn flat_faces_belong_to_the_material_below_them() {
    let mut stairs = cube([0.0; 3], 10.0);
    stairs.extend(cuboid(
        Point3::new(2.0, 2.0, 10.0),
        Point3::new(6.0, 6.0, 15.0),
    ));
    let sections = cut(&solid(&stairs), &FLOOR, &[0.0, 5.0, 10.0, 12.0, 15.0, 16.0]);
    let areas: Vec<f64> = sections.iter().map(area).collect();
    let expected = [0.0, 100.0, 100.0, 16.0, 16.0, 0.0];
    for (area, expected) in areas.into_iter().zip(expected) {
        assert_close!(area, expected, 1e-9);
    }
    assert!(sections.iter().all(|section| section.notes.is_empty()));
}

#[test]
fn sections_through_vertices_are_closed() {
    // All vertices are at a few heights, and the sections pass through them.
    for soup in [sphere(10.0, 3), torus(20.0, 5.0, 24, 12)] {
        let solid = solid(&soup);
        let mut levels: Vec<f64> = soup.as_flattened().iter().map(|p| p.z).collect();
        levels.sort_by(f64::total_cmp);
        levels.dedup();
        // The area is continuous where no face is horizontal.
        let below: Vec<f64> = levels.iter().map(|z| z - 1e-7).collect();
        let sections = cut(&solid, &FLOOR, &levels);
        for (at, below) in sections.iter().zip(cut(&solid, &FLOOR, &below)) {
            assert_eq!(at.notes, []);
            assert!(at.region.loops().all(|path| path.is_closed(0.0)));
            assert_close!(area(at), area(&below), 1e-4);
        }
    }
}

#[test]
fn divided_flat_faces_give_one_line() {
    let section = &cut(&solid(&cube([0.0; 3], 10.0)), &FLOOR, &[3.0])[0];
    assert_eq!(section.region.parts()[0].outer().curves().len(), 4);
}

#[test]
fn a_torus_has_a_hole() {
    let [section] = &cut(&solid(&torus(20.0, 5.0, 24, 12)), &FLOOR, &[1.0])[..] else {
        panic!("one height gives one section");
    };
    let [part] = section.region.parts() else {
        panic!("a torus is connected");
    };
    assert_eq!(part.holes().len(), 1);
    assert!(part.outer().area_integral(1e-9) > 0.0);
    assert!(part.holes()[0].area_integral(1e-9) < 0.0);
}

#[test]
fn parts_that_overlap_are_united() {
    let mut soup = cube([0.0; 3], 10.0);
    soup.extend(cube([5.0, 5.0, 0.0], 10.0));
    // One of them inside out makes no difference.
    let mut turned = soup.clone();
    turned[12..]
        .iter_mut()
        .for_each(|triangle| triangle.reverse());
    soup.extend(cube([100.0, 0.0, 0.0], 10.0));
    turned.extend(cube([100.0, 0.0, 0.0], 10.0));
    let [section] = &cut(&solid(&soup), &FLOOR, &[5.0])[..] else {
        panic!("one height gives one section");
    };
    assert_eq!(section.region.parts().len(), 2);
    assert_close!(area(section), 275.0, 1e-9);
}

#[test]
fn small_cracks_are_closed_and_large_ones_reported() {
    // The side at x = 10 has an additional vertex in the middle of its vertical edge, so
    // it does not fit the neighbour, which has none.
    let with_crack = |width: f64| {
        let mut soup = cube([0.0; 3], 10.0);
        let p = |y: f64, z: f64| Point3::new(10.0, y, z);
        soup.retain(|t| !t.iter().all(|corner| corner.x == 10.0));
        let middle = p(width, 5.0);
        soup.extend([
            [p(0.0, 0.0), p(10.0, 0.0), middle],
            [p(10.0, 0.0), p(10.0, 10.0), middle],
            [p(10.0, 10.0), p(0.0, 10.0), middle],
        ]);
        solid(&soup)
    };
    let kinds = |section: &Resolved| -> Vec<NoteKind> {
        section.notes.iter().map(|note| note.kind).collect()
    };
    let small = &cut(&with_crack(0.008), &FLOOR, &[4.0])[0];
    assert_eq!(kinds(small), [NoteKind::ClosedGap]);
    let measured = |section: &Resolved| section.notes[0].measured.unwrap();
    let gap = measured(small);
    assert!(gap.value > 0.0 && gap.value <= gap.limit, "{gap:?}");
    assert_close!(area(small), 100.0, 0.1);
    let large = &cut(&with_crack(1.0), &FLOOR, &[4.0])[0];
    assert_eq!(kinds(large), [NoteKind::OpenBoundary; 2]);
    let gap = measured(large);
    assert!(gap.value > gap.limit, "{gap:?}");
    assert!(large.region.is_empty());
}

#[test]
fn planes_without_a_position_are_rejected() {
    let solid = solid(&cube([0.0; 3], 10.0));
    let tolerance = Tolerance::default();
    let result = solid.sections(&FLOOR, vec![f64::NAN], &tolerance).next();
    let is_expected = matches!(result, Some(Err(RegionError::InvalidHeight { .. })));
    assert!(is_expected);
    let nowhere = Frame {
        origin: Point3::new(0.0, f64::INFINITY, 0.0),
        ..FLOOR
    };
    assert!(solid.section(&nowhere, &tolerance).is_err());
}

#[test]
fn results_are_identical_on_every_platform() {
    let frame = Frame::from_normal(Point3::new(0.1, 0.2, 0.3), Vec3::new(1.0, 2.0, 3.0));
    let sections = cut(
        &solid(&torus(20.0, 5.0, 24, 12)),
        &frame.unwrap(),
        &[-3.0, 0.0, 4.5],
    );
    let loops = sections.iter().flat_map(|section| section.region.loops());
    let points = loops.flat_map(|path| path.curves()).map(Curve::start);
    let values: Vec<f64> = points.flat_map(|point| [point.x, point.y]).collect();
    assert_eq!(format!("{:016x}", hash(&values)), "e4d6cb6686a58988");
}

proptest! {
    #[test]
    fn random_planes_integrate_to_the_volume(turn in rotation3(), shift in vec3()) {
        let solid = solid(&torus(20.0, 5.0, 8, 6));
        let frame = Frame { origin: Point3::ORIGIN + shift, rotation: turn };
        let volume = solid.volume();
        assert_close!(integrated_volume(&solid, &frame), volume, 1e-5 * volume);
    }

    /// Boxes with small whole coordinates share vertices, edges and faces in every
    /// possible way. Each point of the section is inside some box.
    #[test]
    fn boxes_that_touch_and_overlap_are_united(
        boxes in vec(([0_i32..5, 0..5, 0..5], [1_i32..4, 1..4, 1..4]), 1..6), height in 0_i32..9,
    ) {
        let mut soup = Vec::new();
        for (min, size) in &boxes {
            let corner = |point: [i32; 3]| {
                let [x, y, z] = point.map(f64::from);
                Point3::new(x, y, z)
            };
            let max = [min[0] + size[0], min[1] + size[1], min[2] + size[2]];
            soup.extend(cuboid(corner(*min), corner(max)));
        }
        let expected = (0..100).filter(|cell| {
            let (x, y) = (cell % 10, cell / 10);
            let inside = |value: i32, axis: usize, (min, size): &([i32; 3], [i32; 3])| {
                min[axis] <= value && value < min[axis] + size[axis]
            };
            boxes.iter().any(|b| inside(x, 0, b) && inside(y, 1, b) && inside(height - 1, 2, b))
        });
        let section = &cut(&solid(&soup), &FLOOR, &[f64::from(height)])[0];
        prop_assert_eq!(&section.notes, &[]);
        assert_close!(area(section), expected.count() as f64, 1e-9);
    }
}

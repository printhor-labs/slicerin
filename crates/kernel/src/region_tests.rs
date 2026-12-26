//! Tests of regions as a whole. They use the public interface only.

use std::f64::consts::{FRAC_PI_2, PI, TAU};

use proptest::{collection::vec, prelude::*};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use crate::testing::*;
use crate::*;

const TOLERANCE: Tolerance = Tolerance {
    grid: 1e-6,
    chord: 1e-3,
    fit: 1e-2,
    output: 1e-2,
};

fn p(x: f64, y: f64) -> Point2 {
    Point2::new(x, y)
}

fn region(loops: &[Path2]) -> Region2 {
    let resolved = Region2::from_loops(loops, FillRule::NonZero, &TOLERANCE).unwrap();
    resolved.region
}

fn circle(x: f64, y: f64, radius: f64) -> Path2 {
    Curve2::from(Arc2::circle(p(x, y), radius).unwrap()).into()
}

fn disc(x: f64, y: f64, radius: f64) -> Region2 {
    region(&[circle(x, y, radius)])
}

fn polygon(corners: &[(f64, f64)]) -> Path2 {
    let sides = (0..corners.len()).map(|i| {
        let (a, b) = (corners[i], corners[(i + 1) % corners.len()]);
        Line::new(p(a.0, a.1), p(b.0, b.1)).into()
    });
    Path2::new(sides.collect(), 0.0).unwrap()
}

fn rectangle(x: f64, y: f64, width: f64, height: f64) -> Region2 {
    let (right, top) = (x + width, y + height);
    region(&[polygon(&[(x, y), (right, y), (right, top), (x, top)])])
}

/// Number of lines, arcs, Bézier curves and NURBS.
fn kinds(region: &Region2) -> [usize; 4] {
    let mut count = [0; 4];
    for curve in region.loops().flat_map(|path| path.curves()) {
        count[match curve {
            Curve2::Line(_) => 0,
            Curve2::Arc(_) => 1,
            Curve2::Bezier(_) => 2,
            Curve2::Nurbs(_) => 3,
        }] += 1;
    }
    count
}

/// Area shared by two discs.
fn lens(r: f64, s: f64, distance: f64) -> f64 {
    let d = distance;
    let a = (d * d + r * r - s * s) / (2.0 * d);
    let b = d - a;
    r * r * libm::acos(a / r) - a * (r * r - a * a).sqrt() + s * s * libm::acos(b / s)
        - b * (s * s - b * b).sqrt()
}

/// Checks the promises of [`Region2`] about its boundaries.
fn assert_valid(region: &Region2) {
    for part in region.parts() {
        for path in part.loops() {
            assert!(path.is_closed(16.0 * TOLERANCE.chord));
        }
        // The ends of a loop may be a little apart, like its other joints.
        let area = |path: &Path2| {
            let closing = Line::new(path.end(), path.start());
            path.area_integral(1e-6) + closing.area_integral(1e-6)
        };
        assert!(area(part.outer()) > 0.0);
        for hole in part.holes() {
            assert!(area(hole) < 0.0);
        }
    }
}

// Booleans.

#[test]
fn two_discs_intersect_in_two_exact_arcs() {
    let result = disc(0.0, 0.0, 10.0)
        .intersection(&disc(12.0, 0.0, 8.0), &TOLERANCE)
        .unwrap();
    assert_eq!(result.notes, []);
    let region = result.region;
    // The arc of the left circle passes through the point where that circle starts
    // and ends, so it has two pieces.
    assert_eq!(kinds(&region)[1], 3);
    assert_eq!(kinds(&region)[0], 0);
    assert_close!(region.area(1e-12), lens(10.0, 8.0, 12.0), 1e-10);
}

#[test]
fn curves_that_are_not_cut_are_kept_exactly() {
    let knots = vec![0.0, 0.0, 0.0, 0.5, 1.0, 1.0, 1.0];
    let points = vec![p(4.0, 0.0), p(5.0, 2.0), p(3.0, 4.0), p(4.0, 5.0)];
    let curves: Vec<Curve2> = vec![
        Line::new(p(0.0, 0.0), p(4.0, 0.0)).into(),
        Nurbs::new(2, knots, points, vec![1.0, 2.0, 1.0, 1.0])
            .unwrap()
            .into(),
        Bezier::new([p(4.0, 5.0), p(3.0, 7.0), p(1.0, 4.0), p(0.0, 5.0)]).into(),
        Arc2::new(p(0.0, 2.5), 2.5, FRAC_PI_2, PI).unwrap().into(),
    ];
    let path = Path2::new(curves.clone(), 1e-9).unwrap();
    let far = disc(100.0, 0.0, 1.0);
    let result = region(&[path]).union(&far, &TOLERANCE).unwrap();
    assert_eq!(result.notes, []);
    assert_eq!(result.region.parts().len(), 2);
    let all: Vec<_> = result.region.loops().flat_map(|l| l.curves()).collect();
    for curve in &curves {
        assert!(all.contains(&curve), "{curve:?} was modified");
    }
}

#[test]
fn a_disc_inside_another_makes_a_hole() {
    let ring = disc(0.0, 0.0, 10.0)
        .difference(&disc(1.0, 0.0, 5.0), &TOLERANCE)
        .unwrap()
        .region;
    assert_valid(&ring);
    assert_eq!(ring.parts().len(), 1);
    assert_eq!(ring.parts()[0].holes().len(), 1);
    assert_close!(ring.area(1e-9), 75.0 * PI, 1e-9);
    // Moments: 100π · 0 - 25π · 1 = 75π x.
    assert_close!(ring.centroid(1e-9).unwrap(), p(-1.0 / 3.0, 0.0), 1e-9);
    assert_close!(ring.perimeter(1e-9), 30.0 * PI, 1e-9);
}

#[test]
fn an_island_in_a_hole_is_another_part() {
    let loops = [
        circle(0.0, 0.0, 10.0),
        circle(0.0, 0.0, 6.0),
        circle(0.0, 0.0, 3.0),
    ];
    let result = Region2::from_loops(&loops, FillRule::EvenOdd, &TOLERANCE).unwrap();
    assert_eq!(result.region.parts().len(), 2);
    assert_close!(result.region.area(1e-9), (100.0 - 36.0 + 9.0) * PI, 1e-9);
    let filled = Region2::from_loops(&loops, FillRule::NonZero, &TOLERANCE).unwrap();
    assert_close!(filled.region.area(1e-9), 100.0 * PI, 1e-9);
}

#[test]
fn a_loop_that_crosses_itself_is_resolved() {
    let bow = polygon(&[(0.0, 0.0), (4.0, 4.0), (4.0, 0.0), (0.0, 4.0)]);
    let bow = region(&[bow]);
    assert_eq!(bow.parts().len(), 2);
    assert_valid(&bow);
    assert_close!(bow.area(1e-9), 8.0, 1e-9);

    // A cubic with a loop, closed by a line.
    let curve = Bezier::new([p(0.0, 0.0), p(30.0, 20.0), p(-20.0, 20.0), p(10.0, 0.0)]);
    let path = Path2::new(
        vec![curve.into(), Line::new(p(10.0, 0.0), p(0.0, 0.0)).into()],
        0.0,
    );
    let result = Region2::from_loops(&[path.unwrap()], FillRule::NonZero, &TOLERANCE).unwrap();
    assert_eq!(result.notes, []);
    assert_valid(&result.region);
    assert_eq!(result.region.parts().len(), 2);
}

// Degenerate cases.

#[test]
fn crossings_have_a_proven_error() {
    let lens = disc(0.0, 0.0, 5.0).intersection(&disc(6.0, 0.0, 5.0), &TOLERANCE);
    let lens = lens.unwrap();
    assert_eq!(lens.notes, []);
    assert!(lens.error > 0.0 && lens.error < 1e-13, "{}", lens.error);
    // The exact crossings are (3, ±4).
    for path in lens.region.loops() {
        for curve in path.curves() {
            let end = curve.end();
            if end.y.abs() < 1.0 {
                continue; // Where a circle starts.
            }
            let distance = end.distance(p(3.0, 4.0_f64.copysign(end.y)));
            assert!(distance <= 2.0 * lens.error + 1e-15, "{distance}");
        }
    }
}

/// The curve leaves the end of the line, turns and crosses the line 15 µm away. Both
/// places are so close that the chords could have confused them.
#[test]
fn a_crossing_next_to_another_meeting_is_reported() {
    let corners = [p(-8.595, -17.515), p(5.782, -27.823), p(11.872, -12.352)];
    let curve = Bezier::new([
        corners[1],
        p(5.259, -27.617),
        p(12.395, -12.558),
        corners[2],
    ]);
    let sides = [
        Line::new(corners[0], corners[1]).into(),
        curve.into(),
        Line::new(corners[2], corners[0]).into(),
    ];
    let path = Path2::new(sides.to_vec(), 0.0).unwrap();
    let resolved = Region2::from_loops(&[path], FillRule::NonZero, &TOLERANCE).unwrap();
    let kinds: Vec<_> = resolved.notes.iter().map(|note| note.kind).collect();
    assert!(kinds.contains(&NoteKind::UnprovenCrossing), "{kinds:?}");
    for note in resolved.notes {
        assert!(note.position.distance(corners[1]) < 0.1);
    }
}

#[test]
fn offsets_have_a_proven_error() {
    let grown = offset(&disc(0.0, 0.0, 5.0), 1.0);
    assert_eq!(grown.error, 0.0);
    let p = Point2::new;
    let curve = Bezier::new([p(10.0, 0.0), p(10.0, 14.0), p(-10.0, 14.0), p(-10.0, 0.0)]);
    let side = Line::new(p(-10.0, 0.0), p(10.0, 0.0));
    let shape = region(&[Path2::new(vec![curve.into(), side.into()], 0.0).unwrap()]);
    let grown = offset(&shape, 1.0);
    assert!(grown.error > 0.0 && grown.error <= TOLERANCE.fit);
    // With a round join, every point of the boundary is 1 mm away from the shape.
    for curve in grown.region.loops().flat_map(|path| path.curves()) {
        for i in 0..=20 {
            let distance = distance_to_boundary(&shape, curve.point(f64::from(i) / 20.0));
            assert_close!(distance, 1.0, grown.error + 1e-6);
        }
    }
}

#[test]
fn tangent_discs_do_not_break_the_result() {
    let left = disc(0.0, 0.0, 5.0);
    for (other, union_area) in [
        (disc(10.0, 0.0, 5.0), 50.0 * PI), // They touch from outside.
        (disc(3.0, 0.0, 2.0), 25.0 * PI),  // One touches from inside.
        (disc(0.0, 10.0, 5.0), 50.0 * PI), // They touch at the top.
        (disc(-6.0, 8.0, 5.0), 50.0 * PI), // They touch at an angle.
    ] {
        let union = left.union(&other, &TOLERANCE).unwrap().region;
        assert_valid(&union);
        assert_close!(union.area(1e-9), union_area, 0.02);
        let difference = left.difference(&other, &TOLERANCE).unwrap().region;
        assert_valid(&difference);
        assert_close!(difference.area(1e-9), union_area - other.area(1e-9), 0.02);
    }
}

#[test]
fn shared_edges_disappear() {
    let left = rectangle(0.0, 0.0, 4.0, 4.0);
    let union = left
        .union(&rectangle(4.0, 0.0, 4.0, 4.0), &TOLERANCE)
        .unwrap();
    assert_eq!(union.region.parts().len(), 1);
    assert_close!(union.region.area(1e-9), 32.0, 1e-9);
    assert_close!(union.region.perimeter(1e-9), 24.0, 1e-9);
    let same = left.difference(&left, &TOLERANCE).unwrap();
    assert!(same.region.is_empty());
}

#[test]
fn coincident_curves_are_not_broken_into_pieces() {
    // The same circle, starting at another point, so its chords are different.
    let first = disc(0.0, 0.0, 10.0);
    let turned = Arc2::new(Point2::ORIGIN, 10.0, 1.0, TAU).unwrap();
    let second = region(&[Curve2::from(turned).into()]);
    let union = first.union(&second, &TOLERANCE).unwrap().region;
    assert_eq!(kinds(&union), [0, 1, 0, 0]);
    assert_close!(union.area(1e-9), 100.0 * PI, 1e-9);
    let difference = first.difference(&second, &TOLERANCE).unwrap().region;
    assert!(difference.is_empty());
}

#[test]
fn halves_of_a_disc_join_along_curves_and_lines() {
    let whole = disc(0.0, 0.0, 10.0);
    let half_plane = rectangle(-20.0, 0.3, 40.0, 20.0);
    let top = whole.intersection(&half_plane, &TOLERANCE).unwrap().region;
    let bottom = whole.difference(&half_plane, &TOLERANCE).unwrap().region;
    let joined = top.union(&bottom, &TOLERANCE).unwrap().region;
    assert_valid(&joined);
    assert_eq!(joined.parts().len(), 1);
    assert_close!(joined.area(1e-9), 100.0 * PI, 1e-6);
    assert_eq!(kinds(&joined)[0], 0);
}

#[test]
fn a_cusp_is_a_valid_boundary() {
    let cusp = Bezier::new([p(0.0, 0.0), p(10.0, 10.0), p(0.0, 10.0), p(10.0, 0.0)]);
    let base = Line::new(p(10.0, 0.0), p(0.0, 0.0));
    let shape = region(&[Path2::new(vec![cusp.into(), base.into()], 0.0).unwrap()]);
    assert_valid(&shape);
    assert_eq!(kinds(&shape), [1, 0, 1, 0]);
    let cut = shape
        .difference(&disc(5.0, 7.5, 1.0), &TOLERANCE)
        .unwrap()
        .region;
    assert_valid(&cut);
    assert!(cut.area(1e-9) < shape.area(1e-9));
}

#[test]
fn slivers_thinner_than_the_tolerance_are_dropped() {
    let square = rectangle(0.0, 0.0, 10.0, 10.0);
    let moved = rectangle(0.0005, 0.0, 10.0, 10.0);
    let result = square.difference(&moved, &TOLERANCE).unwrap();
    assert!(result.region.is_empty());
    assert_eq!(result.notes[0].kind, NoteKind::DroppedLoop);
    // Half of the width of 0.0005 mm.
    let measured = result.notes[0].measured.unwrap();
    assert_close!(measured.value, 0.00025, 1e-6);
    assert_eq!(measured.limit, TOLERANCE.chord);
}

#[test]
fn invalid_input_is_rejected() {
    let open = Path2::from(Curve2::from(Line::new(p(0.0, 0.0), p(1.0, 0.0))));
    let from = |path: &Path2, tolerance: &Tolerance| {
        Region2::from_loops(std::slice::from_ref(path), FillRule::NonZero, tolerance)
    };
    let expected = RegionError::Open { index: 0, gap: 1.0 };
    assert_eq!(from(&open, &TOLERANCE), Err(expected));
    let invalid = Tolerance {
        chord: 0.0,
        ..TOLERANCE
    };
    assert!(matches!(
        from(&open, &invalid),
        Err(RegionError::Tolerance(_))
    ));
    let huge = polygon(&[(0.0, 0.0), (1e12, 0.0), (0.0, 1e12)]);
    assert!(matches!(
        from(&huge, &TOLERANCE),
        Err(RegionError::TooLarge { .. })
    ));
    let nan = disc(0.0, 0.0, 1.0).offset(f64::NAN, Join::Round, &TOLERANCE);
    assert!(matches!(nan, Err(RegionError::InvalidDistance { .. })));
}

#[test]
fn work_areas_larger_than_two_metres_are_supported() {
    let plate = rectangle(-3000.0, -1500.0, 6000.0, 3000.0);
    let result = plate
        .difference(&disc(2900.0, 0.0, 50.0), &TOLERANCE)
        .unwrap();
    assert_close!(result.region.area(1e-6), 18e6 - 2500.0 * PI, 1e-5);
}

#[test]
fn the_empty_region_is_neutral() {
    let shape = disc(0.0, 0.0, 1.0);
    let empty = Region2::EMPTY;
    assert_eq!(empty.union(&shape, &TOLERANCE).unwrap().region, shape);
    assert!(
        empty
            .intersection(&shape, &TOLERANCE)
            .unwrap()
            .region
            .is_empty()
    );
    assert!(
        empty
            .offset(1.0, Join::Round, &TOLERANCE)
            .unwrap()
            .region
            .is_empty()
    );
    assert_eq!(empty.centroid(1e-9), None);
    assert_eq!(empty.bounds(1e-9), None);
    assert_eq!(empty.area(1e-9), 0.0);
}

#[test]
fn points_are_located() {
    let ring = disc(0.0, 0.0, 10.0)
        .difference(&disc(0.0, 0.0, 5.0), &TOLERANCE)
        .unwrap()
        .region;
    let at = |x| ring.locate(p(x, 0.0), 0.01);
    assert_eq!(at(0.0), Location::Outside);
    assert_eq!(at(4.98), Location::Outside);
    assert_eq!(at(5.001), Location::Boundary);
    assert_eq!(at(7.0), Location::Inside);
    assert_eq!(at(9.98), Location::Inside);
    assert_eq!(at(10.02), Location::Outside);
}

#[test]
fn mirroring_keeps_the_material_on_the_left() {
    let shape = rectangle(0.0, 0.0, 4.0, 2.0)
        .difference(&disc(1.0, 1.0, 0.5), &TOLERANCE)
        .unwrap()
        .region;
    let mirrored = shape.transformed(&Affine2::scale(Vec2::new(-3.0, 1.0)));
    let mirrored = mirrored.unwrap();
    assert_valid(&mirrored);
    assert_close!(mirrored.area(1e-9), 3.0 * shape.area(1e-9), 1e-8);
    let flat = Affine2::scale(Vec2::new(0.0, 1.0));
    assert_eq!(shape.transformed(&flat), None);
}

// Offsets.

fn offset(region: &Region2, distance: f64) -> Resolved {
    region.offset(distance, Join::Round, &TOLERANCE).unwrap()
}

#[test]
fn a_square_grows_with_round_or_sharp_corners() {
    let square = rectangle(0.0, 0.0, 10.0, 10.0);
    let round = offset(&square, 2.0);
    assert_eq!(round.notes, []);
    assert_eq!(kinds(&round.region), [4, 4, 0, 0]);
    assert_close!(round.region.area(1e-9), 180.0 + 4.0 * PI, 1e-9);
    let sharp = |limit| {
        let join = Join::Miter { limit };
        square.offset(2.0, join, &TOLERANCE).unwrap().region
    };
    assert_close!(sharp(2.0).area(1e-9), 196.0, 1e-9);
    // The tip of a right angle is at √2 times the distance.
    assert_close!(sharp(1.4).area(1e-9), 180.0 + 4.0 * PI, 1e-9);
}

#[test]
fn a_square_shrinks_until_it_vanishes() {
    let square = rectangle(0.0, 0.0, 10.0, 10.0);
    let smaller = offset(&square, -2.0);
    assert_eq!(kinds(&smaller.region), [4, 0, 0, 0]);
    assert_close!(smaller.region.area(1e-9), 36.0, 1e-9);
    for distance in [-5.0, -5.1, -8.0, -50.0] {
        assert!(offset(&square, distance).region.is_empty(), "{distance}");
    }
}

#[test]
fn a_disc_does_not_come_back_after_vanishing() {
    let disc = disc(0.0, 0.0, 1.0);
    assert_close!(offset(&disc, -0.25).region.area(1e-9), 0.5625 * PI, 1e-9);
    assert_close!(offset(&disc, 2.0).region.area(1e-9), 9.0 * PI, 1e-9);
    for distance in [-1.0, -1.5, -2.0, -3.0] {
        assert!(offset(&disc, distance).region.is_empty(), "{distance}");
    }
}

#[test]
fn holes_shrink_and_vanish_when_growing() {
    let ring = disc(0.0, 0.0, 10.0)
        .difference(&disc(0.0, 0.0, 3.0), &TOLERANCE)
        .unwrap()
        .region;
    let grown = offset(&ring, 1.0).region;
    assert_close!(grown.area(1e-9), (121.0 - 4.0) * PI, 1e-9);
    for distance in [3.0, 4.0, 7.0] {
        let grown = offset(&ring, distance).region;
        assert_eq!(grown.parts()[0].holes(), []);
        let radius = 10.0 + distance;
        assert_close!(grown.area(1e-9), radius * radius * PI, 1e-9);
    }
    assert!(offset(&ring, -3.5).region.is_empty());
}

#[test]
fn a_dumbbell_splits_in_two() {
    // Two discs joined by a neck that is 6 mm high.
    let discs = disc(-15.0, 0.0, 10.0)
        .union(&disc(15.0, 0.0, 10.0), &TOLERANCE)
        .unwrap()
        .region;
    let dumbbell = discs
        .union(&rectangle(-15.0, -3.0, 30.0, 6.0), &TOLERANCE)
        .unwrap()
        .region;
    let halves = offset(&dumbbell, -4.0).region;
    assert_valid(&halves);
    assert_eq!(halves.parts().len(), 2);

    // Each half: a sector of radius 6, plus the kite between the centre, both
    // corners and the tip, minus the sectors of radius 4 around the corners.
    let opening = libm::asin(0.3);
    let corner = 100.0_f64 - 9.0;
    let tip = corner.sqrt() - 7.0_f64.sqrt();
    let at_corner = Vec2::new(-corner.sqrt(), -3.0).angle_to(Vec2::new(-(7.0_f64.sqrt()), -3.0));
    let sector = 36.0 * (TAU - 2.0 * opening) / 2.0;
    let expected = sector + tip * 3.0 - 16.0 * at_corner.abs();
    assert_close!(halves.area(1e-9), 2.0 * expected, 1e-6);
    assert_eq!(kinds(&halves)[0], 0);
}

#[test]
fn a_corner_that_almost_turns_back_is_filled() {
    // At the top, the boundary arrives and leaves in almost opposite directions.
    // The wedge between both strips was once left out.
    let top = p(0.0, 18.165301162817034);
    let (left, right) = (p(-29.23052186063326, 0.0), p(20.422825117819162, 0.0));
    let knots = vec![0.0, 0.0, 0.0, 0.4, 1.0, 1.0, 1.0];
    let points = vec![
        right,
        p(11.35462205400162, 2.1426928177284648),
        p(7.270057030437789, 5.775753050291872),
        top,
    ];
    let curves = vec![
        Line::new(left, p(0.0, -8.0)).into(),
        Line::new(p(0.0, -8.0), right).into(),
        Nurbs::new(2, knots, points, vec![1.0, 2.0, 0.7, 1.0])
            .unwrap()
            .into(),
        Bezier::new([
            top,
            p(1.8622067315160078, 15.168748885114216),
            p(-31.092728592149268, 2.996552277702823),
            left,
        ])
        .into(),
    ];
    let shape = region(&[Path2::new(curves, 1e-9).unwrap()]);
    let distance = 11.487391290061979;
    let grown = offset(&shape, distance).region;
    for i in 0..36 {
        let direction = Rotation2::from_angle(TAU * f64::from(i) / 36.0).direction();
        let near = top + direction * (0.99 * distance);
        assert_eq!(grown.locate(near, 0.02), Location::Inside, "{near:?}");
    }
}

#[test]
fn hatching_fills_a_ring() {
    let ring = disc(0.0, 0.0, 10.0)
        .difference(&disc(0.0, 0.0, 5.0), &TOLERANCE)
        .unwrap()
        .region;
    let lines = ring.hatch(Rotation2::IDENTITY, 4.0, 1e-3);
    let rows: Vec<_> = lines.iter().map(|line| line.row).collect();
    assert_eq!(rows, [-2, -1, -1, 0, 0, 1, 1, 2]);
    assert_close!(lines[3].line.start, p(-10.0, 0.0), 1e-12);
    assert_close!(lines[3].line.end, p(-5.0, 0.0), 1e-12);
    assert_close!(lines[7].line.end, p(6.0, 8.0), 1e-12);
}

#[test]
fn hatching_through_corners_and_edges_is_consistent() {
    let square = rectangle(0.0, 0.0, 4.0, 4.0);
    let lines = square.hatch(Rotation2::IDENTITY, 1.0, 1e-3);
    // Each boundary line counts on one side only.
    assert_eq!(lines.len(), 4);
    assert!(
        lines
            .iter()
            .all(|l| (l.line.length(1e-9) - 4.0).abs() < 1e-9)
    );
    let diamond = region(&[polygon(&[(0.0, -2.0), (2.0, 0.0), (0.0, 2.0), (-2.0, 0.0)])]);
    let total: f64 = diamond
        .hatch(Rotation2::IDENTITY, 1.0, 1e-3)
        .iter()
        .map(|l| l.line.length(1e-9))
        .sum();
    assert_close!(total, 8.0, 1e-9);
}

#[test]
fn results_are_identical_on_every_platform() {
    let shape = disc(0.1, 0.2, 9.7)
        .difference(&rectangle(1.3, -2.1, 20.0, 5.5), &TOLERANCE)
        .unwrap()
        .region;
    let smaller = offset(&shape, -1.7).region;
    let mut values = vec![smaller.area(1e-9)];
    for point in smaller.loops().flat_map(|path| path.flatten(1e-2)) {
        values.extend([point.x, point.y]);
    }
    for line in smaller.hatch(Rotation2::from_angle(0.7), 0.4, 1e-3) {
        values.extend([line.line.start.x, line.line.end.y]);
    }
    assert_eq!(hash(&values), 18_297_837_608_369_191_781);
}

// Random regions.

/// Joins two points by a curve of any kind that bulges by a fraction of their
/// distance.
fn bulging(start: Point2, end: Point2, kind: usize, bulge: f64) -> Curve2 {
    let (chord, middle) = (end - start, start.midpoint(end));
    let side = chord.perpendicular() * bulge;
    match kind {
        0 => Line::new(start, end).into(),
        // The radius would be so large that rounding moves the ends by more than a nanometre.
        1 if bulge.abs() < 1e-4 => Line::new(start, end).into(),
        1 => {
            // The angle between chord and tangent is half of the sweep.
            let half = 2.0 * libm::atan(2.0 * bulge);
            let radius = chord.norm() / (2.0 * libm::sin(half).abs());
            let center = middle + chord.perpendicular() * (0.5 / libm::tan(half));
            let sweep = 2.0 * half;
            match Arc2::new(center, radius, (start - center).angle(), sweep) {
                Some(arc) => arc.into(),
                None => Line::new(start, end).into(),
            }
        }
        2 => Bezier::new([start, start + side, end - side, end]).into(),
        _ => {
            let knots = vec![0.0, 0.0, 0.0, 0.4, 1.0, 1.0, 1.0];
            let points = vec![start, start.lerp(end, 0.3) + side, middle + side, end];
            Nurbs::new(2, knots, points, vec![1.0, 2.0, 0.7, 1.0])
                .unwrap()
                .into()
        }
    }
}

#[test]
fn bulging_curves_join_their_ends() {
    let (start, end) = (p(-22.9, 8.7), p(27.3, -14.6));
    for kind in 0..4 {
        for bulge in [0.3, 1e-2, 1.01e-4, 1e-6, 1e-8, 0.0, -1e-7, -1.01e-4, -0.3] {
            let there = bulging(start, end, kind, bulge);
            let back = Line::new(end, start).into();
            assert!(
                Path2::new(vec![there, back], 1e-9).is_ok(),
                "{kind} {bulge}"
            );
        }
    }
}

prop_compose! {
    /// A star-shaped loop of random curves around a random centre. It may cross
    /// itself near the corners.
    fn blob()(
        x in -20.0..20.0, y in -20.0..20.0, turn in 0.0..TAU,
        corners in vec((8.0..30.0, 0_usize..4, -0.3..0.3), 3..8),
    ) -> Region2 {
        let step = TAU / corners.len() as f64;
        let corner = |i: usize| {
            let direction = Rotation2::from_angle(turn + step * i as f64).direction();
            p(x, y) + direction * corners[i % corners.len()].0
        };
        let curves = (0..corners.len()).map(|i| {
            let end = corner((i + 1) % corners.len());
            bulging(corner(i), end, corners[i].1, corners[i].2)
        });
        region(&[Path2::new(curves.collect(), 1e-9).unwrap()])
    }
}

/// Distance from a point to the boundary of a region.
fn distance_to_boundary(region: &Region2, point: Point2) -> f64 {
    region
        .loops()
        .flat_map(|path| path.curves())
        .map(|curve| curve.closest(point, 1e-6).point.distance(point))
        .fold(f64::INFINITY, f64::min)
}

proptest! {
    #![proptest_config(ProptestConfig {
        // Each case is a complete operation, so fewer are enough by default.
        cases: ProptestConfig::default().cases / 4,
        ..ProptestConfig::default()
    })]

    #[test]
    fn areas_add_up(a in blob(), b in blob()) {
        let area = |region: &Region2| region.area(1e-6);
        let union = a.union(&b, &TOLERANCE).unwrap().region;
        let intersection = a.intersection(&b, &TOLERANCE).unwrap().region;
        let difference = a.difference(&b, &TOLERANCE).unwrap().region;
        let either = a.symmetric_difference(&b, &TOLERANCE).unwrap().region;
        for region in [&union, &intersection, &difference, &either] {
            assert_valid(region);
        }
        assert_close!(area(&union) + area(&intersection), area(&a) + area(&b), 0.05);
        assert_close!(area(&difference) + area(&intersection), area(&a), 0.05);
        assert_close!(area(&union) - area(&intersection), area(&either), 0.05);
    }

    #[test]
    fn points_agree_with_the_operation(a in blob(), b in blob(), q in vec((-50.0..50.0, -50.0..50.0), 20)) {
        let union = a.union(&b, &TOLERANCE).unwrap().region;
        let difference = a.difference(&b, &TOLERANCE).unwrap().region;
        for (x, y) in q {
            // `locate` uses chords, so near its tolerance the answer may be either one. Points
            // have to be much further from the boundary than that.
            let is_near = |region: &Region2| {
                let mut curves = region.loops().flat_map(|path| path.curves());
                curves.any(|curve| curve.closest(p(x, y), 1e-6).point.distance(p(x, y)) < 0.02)
            };
            if is_near(&a) || is_near(&b) {
                continue;
            }
            let locate = |region: &Region2| region.locate(p(x, y), 0.005);
            let (in_a, in_b) = (locate(&a), locate(&b));
            let inside = |yes: bool| if yes { Location::Inside } else { Location::Outside };
            let (in_a, in_b) = (in_a == Location::Inside, in_b == Location::Inside);
            prop_assert_eq!(locate(&union), inside(in_a || in_b));
            prop_assert_eq!(locate(&difference), inside(in_a && !in_b));
        }
    }

    #[test]
    fn offset_boundaries_are_at_the_offset_distance(a in blob(), distance in -12.0..12.0) {
        prop_assume!(f64::abs(distance) > 0.05);
        let result = offset(&a, distance).region;
        assert_valid(&result);
        for path in result.loops() {
            for curve in path.curves() {
                for i in 1..8 {
                    let point = curve.point(f64::from(i) / 8.0);
                    let actual = distance_to_boundary(&a, point);
                    assert_close!(actual, distance.abs(), 0.025);
                    let side = a.locate(point, 1e-3);
                    let expected = if distance > 0.0 { Location::Outside } else { Location::Inside };
                    prop_assert_eq!(side, expected);
                }
            }
        }
    }

    #[test]
    fn offsets_contain_exactly_the_near_points(
        a in blob(), distance in -12.0..12.0, q in vec((-60.0..60.0, -60.0..60.0), 20),
    ) {
        let result = offset(&a, distance).region;
        for (x, y) in q {
            let point = p(x, y);
            let to_boundary = distance_to_boundary(&a, point);
            // Positive inside.
            let depth = match a.locate(point, 1e-6) {
                Location::Outside => -to_boundary,
                _ => to_boundary,
            };
            if f64::abs(depth + distance) > 0.05 {
                let expected = if depth + distance > 0.0 {
                    Location::Inside
                } else {
                    Location::Outside
                };
                prop_assert_eq!(result.locate(point, 0.02), expected, "depth {}", depth);
            }
        }
    }

    #[test]
    fn hatching_measures_the_area(a in blob(), angle in 0.0..TAU) {
        let spacing = 0.05;
        let lines = a.hatch(Rotation2::from_angle(angle), spacing, 1e-3);
        let total: f64 = lines.iter().map(|l| l.line.length(1e-9)).sum();
        let area = a.area(1e-6);
        assert_close!(total * spacing, area, 0.01 * area + 0.5);
        for hatch in lines.iter().step_by(50) {
            prop_assert_eq!(a.locate(hatch.line.start, 0.01), Location::Boundary);
            prop_assert_eq!(a.locate(hatch.line.end, 0.01), Location::Boundary);
        }
    }
}

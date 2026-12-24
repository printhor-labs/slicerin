//! Tests of the exact arrangement: against brute force, against `i_overlay`, and its
//! speed.

use std::f64::consts::TAU;

use proptest::{collection::vec, prelude::*};
#[cfg(target_arch = "wasm32")]
use wasm_bindgen_test::wasm_bindgen_test as test;

use crate::boolean::arrangement::{Arrangement, Operand, Operation, Shape, Tag};
use crate::boolean::subdivision::decisions;
use crate::testing::*;
use crate::*;

const OPERATIONS: [Operation; 4] = [
    Operation::Union,
    Operation::Intersection,
    Operation::Difference,
    Operation::SymmetricDifference,
];

const RULES: [FillRule; 3] = [FillRule::EvenOdd, FillRule::NonZero, FillRule::Positive];

/// Adds a polygon.
fn add_polygon(arrangement: &mut Arrangement, corners: &[Point2], operand: Operand) {
    for i in 0..corners.len() {
        let end = corners[(i + 1) % corners.len()];
        arrangement.add_edge(corners[i], end, Tag::AUXILIARY, operand);
    }
}

/// How often a polygon surrounds a point that is not on it.
fn winding(edges: impl Iterator<Item = (Point2, Point2)>, point: Point2) -> i32 {
    edges
        .map(|(a, b)| {
            if a.y <= point.y && b.y > point.y {
                i32::from(orientation(a, b, point) == Orientation::CounterClockwise)
            } else if a.y > point.y && b.y <= point.y {
                -i32::from(orientation(a, b, point) == Orientation::Clockwise)
            } else {
                0
            }
        })
        .sum()
}

fn edges_of(corners: &[Point2]) -> impl Iterator<Item = (Point2, Point2)> {
    (0..corners.len()).map(|i| (corners[i], corners[(i + 1) % corners.len()]))
}

fn edges_of_shapes(shapes: &[Shape]) -> impl Iterator<Item = (Point2, Point2)> {
    let edges = shapes.iter().flatten().flatten();
    edges.map(|edge| (edge.start, edge.end))
}

fn area(edges: impl Iterator<Item = (Point2, Point2)>) -> f64 {
    let origin = Point2::ORIGIN;
    edges
        .map(|(a, b)| (a - origin).cross(b - origin) / 2.0)
        .sum()
}

fn solve(arrangement: &Arrangement, operation: Operation, rule: FillRule, step: f64) -> Vec<Shape> {
    let result = arrangement.solve(operation, rule, Orientation::CounterClockwise, step);
    result.unwrap()
}

fn is_inside(operation: Operation, first: bool, second: bool) -> bool {
    match operation {
        Operation::Union => first || second,
        Operation::Intersection => first && second,
        Operation::Difference => first && !second,
        Operation::SymmetricDifference => first != second,
    }
}

/// Every loop is closed. In each shape, the first loop runs counter-clockwise and
/// contains the others, which run clockwise.
fn assert_well_formed(shapes: &[Shape]) {
    for shape in shapes {
        for (index, edges) in shape.iter().enumerate() {
            for (edge, next) in edges.iter().zip(edges.iter().cycle().skip(1)) {
                assert_eq!(edge.end, next.start);
            }
            let area = area(edges.iter().map(|edge| (edge.start, edge.end)));
            assert_eq!(area > 0.0, index == 0, "loop {index} has area {area}");
        }
        assert!(area(edges_of_shapes(std::slice::from_ref(shape))) > 0.0);
    }
}

/// Corners on a very small grid, so that they are often equal, or on one line.
fn crowded_polygon() -> impl Strategy<Value = Vec<Point2>> {
    let corner = (0..6, 0..6).prop_map(|(x, y)| Point2::new(f64::from(x), f64::from(y)));
    vec(corner, 3..12)
}

/// Corners very close to a few lines: positions of a small grid, enlarged, and moved by
/// at most one step.
fn almost_aligned_polygon() -> impl Strategy<Value = Vec<Point2>> {
    let corner = (0..5, 0..5, -1..2, -1..2).prop_map(|(x, y, dx, dy)| {
        let far = |cell: i32, step: i32| f64::from(cell) * 1e8 + f64::from(step);
        Point2::new(far(x, dx), far(y, dy))
    });
    vec(corner, 3..12)
}

/// Compares the result with counting how often the input surrounds each sample. The
/// corners must be whole numbers. The step is a half because the grid is centred.
fn assert_same_as_counting(a: &[Point2], b: &[Point2], samples: &[Point2]) {
    let mut arrangement = Arrangement::default();
    add_polygon(&mut arrangement, a, Operand::First);
    add_polygon(&mut arrangement, b, Operand::Second);
    let windings: Vec<_> = samples
        .iter()
        .map(|&p| [winding(edges_of(a), p), winding(edges_of(b), p)])
        .collect();
    for rule in RULES {
        for operation in OPERATIONS {
            let shapes = solve(&arrangement, operation, rule, 0.5);
            for (sample, [first, second]) in samples.iter().zip(&windings) {
                let inside = is_inside(operation, rule.contains(*first), rule.contains(*second));
                let actual = winding(edges_of_shapes(&shapes), *sample);
                assert_eq!(
                    actual,
                    i32::from(inside),
                    "{operation:?} {rule:?} {sample:?}"
                );
            }
        }
    }
}

#[test]
fn many_segments_through_one_point_have_one_vertex() {
    // Thin triangles whose long sides all cross at the origin, where nothing is exact
    // in binary except the crossing itself.
    let mut arrangement = Arrangement::default();
    for i in 1..20 {
        let far = Point2::new(f64::from(3 * i), f64::from(7 * i % 19 + 1));
        let near = Point2::ORIGIN - (far - Point2::ORIGIN) * 3.0;
        let corners = [near, far, Point2::new(far.x + 1.0, far.y)];
        add_polygon(&mut arrangement, &corners, Operand::First);
    }
    let shapes = solve(&arrangement, Operation::Union, FillRule::NonZero, 1.0);
    assert_well_formed(&shapes);
    let near_origin = edges_of_shapes(&shapes)
        .flat_map(|(a, b)| [a, b])
        .filter(|p| p.distance(Point2::ORIGIN) < 1e-3)
        .all(|p| p == Point2::ORIGIN);
    assert!(near_origin);
}

#[test]
fn shapes_that_touch_at_a_corner_stay_apart() {
    let square = |x: f64, y: f64| {
        [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].map(|(u, v)| Point2::new(x + u, y + v))
    };
    let mut arrangement = Arrangement::default();
    add_polygon(&mut arrangement, &square(0.0, 0.0), Operand::First);
    add_polygon(&mut arrangement, &square(1.0, 1.0), Operand::First);
    let shapes = solve(&arrangement, Operation::Union, FillRule::NonZero, 1.0);
    assert_eq!(shapes.len(), 2);
    assert_well_formed(&shapes);
}

proptest! {
    #[test]
    fn crowded_input_gives_the_same_as_counting(a in crowded_polygon(), b in crowded_polygon()) {
        // Lines through grid points avoid these samples, whose coordinates have an
        // incompatible denominator.
        let steps = || (0..12).map(|i| 0.5 * f64::from(i) - 0.257_31);
        let samples: Vec<_> = steps()
            .flat_map(|x| steps().map(move |y| Point2::new(x, y + 0.013_7)))
            .collect();
        assert_same_as_counting(&a, &b, &samples);
    }

    #[test]
    fn almost_aligned_input_gives_the_same_as_counting(
        a in almost_aligned_polygon(), b in almost_aligned_polygon(),
    ) {
        let steps = || (0..10).map(|i| 0.5e8 * f64::from(i) - 0.257_31e8);
        let samples: Vec<_> = steps()
            .flat_map(|x| steps().map(move |y| Point2::new(x, y + 0.013_7e8)))
            .collect();
        assert_same_as_counting(&a, &b, &samples);
        let mut arrangement = Arrangement::default();
        add_polygon(&mut arrangement, &a, Operand::First);
        add_polygon(&mut arrangement, &b, Operand::Second);
        let area = |operation| area(edges_of_shapes(&solve(&arrangement, operation, FillRule::NonZero, 1.0)));
        let [union, intersection, difference, either] = OPERATIONS.map(area);
        assert_close!(union - intersection, either, 1e4);
        prop_assert!(difference >= -1e4 && difference <= union + 1e4);
    }

    #[test]
    fn agrees_with_rounding_every_crossing(a in crowded_polygon(), b in crowded_polygon()) {
        // On a much finer grid than the corners, rounding makes almost no difference.
        let mut arrangement = Arrangement::default();
        add_polygon(&mut arrangement, &a, Operand::First);
        add_polygon(&mut arrangement, &b, Operand::Second);
        for rule in RULES {
            for operation in OPERATIONS {
                let exact = solve(&arrangement, operation, rule, 1e-6);
                assert_well_formed(&exact);
                let turn = Orientation::CounterClockwise;
                let rounded = arrangement.solve_rounded(operation, rule, turn, 1e-6);
                assert_close!(area(edges_of_shapes(&exact)), area(edges_of_shapes(&rounded)), 1e-3);
            }
        }
    }
}

/// Milliseconds that a calculation takes: the best of several attempts.
fn milliseconds(mut calculate: impl FnMut()) -> f64 {
    #[cfg(target_arch = "wasm32")]
    let now = js_sys::Date::now;
    #[cfg(not(target_arch = "wasm32"))]
    let now = {
        let start = std::time::Instant::now();
        move || start.elapsed().as_secs_f64() * 1e3
    };
    let mut best = f64::INFINITY;
    let begin = now();
    // The clock of a browser may only advance in whole milliseconds.
    while now() - begin < 1500.0 {
        let start = now();
        let mut repetitions = 0;
        while now() - start < 40.0 {
            calculate();
            repetitions += 1;
        }
        best = best.min((now() - start) / f64::from(repetitions));
    }
    best
}

/// A star with waves, whose boundary is made of Bézier curves.
fn wavy(center: Point2, radius: f64, waves: i32) -> Region2 {
    let corner = |i: i32| {
        let direction = Rotation2::from_angle(TAU * f64::from(i) / f64::from(waves)).direction();
        (center + direction * radius, direction.perpendicular())
    };
    let side = 0.4 * TAU * radius / f64::from(waves);
    let curves = (0..waves).map(|i| {
        let ((start, along), (end, back)) = (corner(i), corner((i + 1) % waves));
        let bulge = (start - center) * 0.2;
        Bezier::new([
            start,
            start + along * side + bulge,
            end - back * side - bulge,
            end,
        ])
        .into()
    });
    let path = Path2::new(curves.collect(), 1e-9).unwrap();
    let result = Region2::from_loops(&[path], FillRule::NonZero, &Tolerance::default());
    result.unwrap().region
}

/// Where the boundary bends more than the distance allows, the sides of all triangles would cross
/// each other. The number of decisions does not depend on the machine, unlike the time.
#[test]
fn the_strips_of_a_wide_offset_cross_rarely() {
    let (arrangement, triangles) = swept(&wavy(Point2::ORIGIN, 40.0, 60), -5.0);
    decisions::ALL.set(0);
    let grid = Tolerance::default().grid;
    let result = arrangement.solve(Operation::Union, FillRule::Positive, triangles, grid);
    assert_well_formed(&result.unwrap());
    let count = decisions::ALL.get();
    assert!(count < 2_000_000, "{count}"); // It was 76 million.
}

/// Prints how long a case takes, and how long `i_overlay` takes if `compare` is set.
fn measure(name: &str, (arrangement, triangles): &(Arrangement, Orientation), compare: bool) {
    let (rule, grid) = (FillRule::Positive, Tolerance::default().grid);
    decisions::ALL.set(0);
    decisions::EXACT.set(0);
    let solve = || arrangement.solve(Operation::Union, rule, *triangles, grid);
    solve().unwrap();
    let (all, exact) = (decisions::ALL.get(), decisions::EXACT.get());
    let ours = milliseconds(|| drop(solve()));
    let theirs = if compare {
        let theirs = milliseconds(|| {
            arrangement.solve_rounded(Operation::Union, rule, *triangles, grid);
        });
        format!("{theirs:.2} ms, ratio {:.2}", ours / theirs)
    } else {
        "-".to_owned()
    };
    let edges = arrangement.edge_count();
    let report = format!(
        "{name}: {edges} edges, {ours:.2} ms, i_overlay {theirs}, {all} decisions, {exact} exact\n"
    );
    #[cfg(target_arch = "wasm32")]
    wasm_bindgen_test::console_log!("{report}");
    #[cfg(not(target_arch = "wasm32"))]
    std::io::Write::write_all(&mut std::io::stdout(), report.as_bytes()).unwrap();
}

fn swept(region: &Region2, distance: f64) -> (Arrangement, Orientation) {
    let (arrangement, triangles, _) = region.sweep(distance, Join::Round, &Tolerance::default());
    (arrangement, triangles)
}

// The command for these tests, which print how long each case takes:
//
// cargo test --release -p slicerin-kernel --lib speed -- --ignored --nocapture

#[test]
#[ignore = "measures the speed"]
fn speed_of_unions() {
    let tolerance = Tolerance::default();
    let part = wavy(Point2::ORIGIN, 40.0, 60);
    let other = wavy(Point2::new(13.0, 7.0), 40.0, 60);
    let turned = part
        .transformed(&Affine2::rotation(Rotation2::from_angle(1e-7)))
        .unwrap();
    for (name, other) in [
        ("union, crossing a few times", &other),
        ("union, almost coincident", &turned),
        ("union, coincident", &part),
    ] {
        let input = part.arrangement(other, &tolerance);
        measure(name, &(input, Orientation::CounterClockwise), true);
    }
}

#[test]
#[ignore = "measures the speed"]
fn speed_of_offsets() {
    let part = wavy(Point2::ORIGIN, 40.0, 60);
    measure("offset outwards 0.4 mm", &swept(&part, 0.4), true);
    measure("offset inwards 0.4 mm", &swept(&part, -0.4), true);
    let large = wavy(Point2::ORIGIN, 40.0, 600);
    let input = swept(&large, -0.4);
    measure("offset inwards 0.4 mm, 600 waves", &input, true);
}

/// Without `i_overlay`, which needs minutes for the strips of these offsets.
#[test]
#[ignore = "measures the speed"]
fn speed_of_wide_offsets() {
    let part = wavy(Point2::ORIGIN, 40.0, 60);
    measure("offset inwards 5 mm", &swept(&part, -5.0), false);
    let large = wavy(Point2::ORIGIN, 40.0, 200);
    for (name, distance) in [("outwards", 5.0), ("inwards", -5.0)] {
        let name = format!("offset {name} 5 mm, 200 waves");
        measure(&name, &swept(&large, distance), false);
    }
}

//! Beads that hang in the air between two sides.

use std::f64::consts::PI;

use slicerin_kernel::{
    Join, Line, Location, Outline, Point2, Region2, RegionError, Rotation2, Tolerance,
};

/// Directions that are tried.
const DIRECTIONS: u32 = 24;

/// A part of a layer that is printed over the air.
#[derive(Debug, Clone, PartialEq)]
pub struct Bridge {
    /// Its area, with the ends that rest on the layer below.
    pub area: Region2,
    /// The direction of the beads.
    pub direction: Rotation2,
}

/// The bridges of an area without gaps, given what is below.
///
/// The air is grown by some beads, so that the ends of the lines rest on something. Each
/// connected part has its own direction: that in which the least length of the lines hangs
/// from only one end or from none, and among those, the one with the shortest lines.
///
/// # References
///
/// - [Prusa: poor bridging](https://help.prusa3d.com/article/poor-bridging_1802)
pub fn bridges(
    solid: &Region2,
    below: &Region2,
    width: f64,
    tolerance: &Tolerance,
) -> Result<Vec<Bridge>, RegionError> {
    let round = |region: &Region2, distance: f64| {
        let moved = region.offset(distance, Join::Round, tolerance);
        moved.map(|resolved| resolved.region)
    };
    let air = solid.difference(below, tolerance)?.region;
    // The walls hold up what is narrower than two beads.
    let air = round(&air, -width)?;
    if air.is_empty() {
        return Ok(Vec::new());
    }
    let ground = Outline::new(below, tolerance.chord);
    let mut bridges = Vec::new();
    for part in air.parts() {
        let air = round(&Region2::from(part.clone()), width)?;
        let anchored = round(&air, 2.0 * width)?;
        bridges.push(Bridge {
            area: solid.intersection(&anchored, tolerance)?.region,
            direction: best_direction(&air, &ground, width, tolerance),
        });
    }
    Ok(bridges)
}

fn best_direction(air: &Region2, ground: &Outline, width: f64, tolerance: &Tolerance) -> Rotation2 {
    let is_held = |end: Point2| ground.locate(end) != Location::Outside;
    let cost = |direction: &Rotation2| {
        let rows = air.hatch(*direction, 4.0 * width, tolerance.chord);
        let (mut hanging, mut longest) = (0.0, 0.0_f64);
        for row in &rows {
            let Line { start, end } = row.line;
            let length = start.distance(end);
            // Lines shorter than a bead are only at corners.
            if length <= width {
                continue;
            }
            longest = longest.max(length);
            let beyond = |from: Point2, to: Point2| to + (to - from) * (width / length);
            if !(is_held(beyond(end, start)) && is_held(beyond(start, end))) {
                hanging += length;
            }
        }
        // Differences from rounding must not decide.
        let rounded = |value: f64| (value / width).round();
        (rounded(hanging), rounded(longest))
    };
    let all =
        (0..DIRECTIONS).map(|i| Rotation2::from_angle(f64::from(i) * PI / f64::from(DIRECTIONS)));
    let best = all
        .map(|direction| (cost(&direction), direction))
        .min_by(|(a, _), (b, _)| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    best.map_or(Rotation2::IDENTITY, |(_, direction)| direction)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use slicerin_kernel::Vec2;

    use super::*;
    use crate::plan::testing::rectangle;

    #[test]
    fn it_goes_from_side_to_side() {
        let tolerance = Tolerance::default();
        let solid = rectangle((0.0, 0.0), (30.0, 40.0));
        let sides = |a: Region2, b: Region2| a.union(&b, &tolerance).unwrap().region;
        // Two walls to the left and right, although the gap is longer that way than deep.
        let left_right = sides(
            rectangle((-1.0, 15.0), (5.0, 25.0)),
            rectangle((25.0, 15.0), (31.0, 25.0)),
        );
        let front_back = sides(
            rectangle((-1.0, -1.0), (31.0, 5.0)),
            rectangle((-1.0, 35.0), (31.0, 41.0)),
        );
        let middle = rectangle((0.0, 15.0), (30.0, 25.0));
        for (solid, below, expected) in [
            (&middle, left_right, Vec2::X),
            (&solid, front_back, Vec2::Y),
        ] {
            let [bridge] = &bridges(solid, &below, 0.45, &tolerance).unwrap()[..] else {
                panic!("one bridge");
            };
            let along = (bridge.direction * Vec2::X).dot(expected).abs();
            assert!(along > 1.0 - 1e-9, "{along}");
            let bounds = bridge.area.bounds(1e-6).unwrap();
            let span = bounds.size().dot(expected);
            assert!(span > 20.0 + 1.5, "the ends rest on something: {span}");
        }
        assert_eq!(bridges(&solid, &solid, 0.45, &tolerance), Ok(vec![]));
    }
}

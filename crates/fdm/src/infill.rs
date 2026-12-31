//! Lines that fill an area.

use slicerin_kernel::{
    Affine2, Curve2, HatchLine, Join, Line, Outline, Path2, Point2, Region2, RegionError,
    Rotation2, Tolerance, Vec2,
};

use crate::bead::Bead;
use crate::gyroid;
use crate::settings::InfillPattern;

/// Longest connection between two lines, in multiples of their distance.
const MAX_CONNECTION: f64 = 3.0;

/// A chain of lines and the bead along it.
#[derive(Debug, Clone, PartialEq)]
pub struct Chain {
    pub path: Path2,
    /// The bead, or its widest place if its width changes.
    pub bead: Bead,
    /// The width at each joint, if it changes.
    pub widths: Vec<f64>,
}

impl Chain {
    /// A chain with the same bead everywhere.
    pub fn new(path: Path2, bead: Bead) -> Self {
        Self {
            path,
            bead,
            widths: Vec::new(),
        }
    }
}

/// Fills an area without gaps.
///
/// In each part, the distance between the lines changes a little, and with it the width of
/// the beads, so that a whole number of lines fits from one side to the other.
///
/// # References
///
/// - [Hatching](https://en.wikipedia.org/wiki/Hatching)
pub fn solid(
    area: &Region2,
    direction: Rotation2,
    bead: Bead,
    tolerance: &Tolerance,
) -> Result<Vec<Chain>, RegionError> {
    let mut chains = Vec::new();
    // Lines exactly on the boundary could be lost, so they get a little room.
    let room = tolerance.fit;
    let inset = bead.spacing() / 2.0 - room;
    let centers = area.offset(-inset, Join::Round, tolerance)?.region;
    let across = direction * Vec2::Y;
    let outline = Outline::new(area, tolerance.chord);
    for part in centers.parts() {
        let part = Region2::from(part.clone());
        let level = part.transformed(&Affine2::rotation(direction.inverse()));
        let Some(bounds) = level.and_then(|level| level.bounds(tolerance.chord)) else {
            continue;
        };
        let (low, high) = (bounds.min().y + room, bounds.max().y - room);
        let gaps = ((high - low) / bead.spacing()).round();
        let (first, spacing, bead) = if gaps > 0.0 {
            let spacing = (high - low) / gaps;
            (low, spacing, bead.with_spacing(spacing))
        } else {
            // A single line in the middle. The next ones would be outside.
            (f64::midpoint(low, high), high - low + 1.0, bead)
        };
        let shift = across * first;
        let Some(shifted) = part.transformed(&Affine2::translation(-shift)) else {
            continue;
        };
        let mut rows = shifted.hatch(direction, spacing, tolerance.chord);
        for row in &mut rows {
            row.line = Line::new(row.line.start + shift, row.line.end + shift);
        }
        let paths = connect(&rows, &outline, spacing, tolerance);
        chains.extend(paths.into_iter().map(|path| Chain::new(path, bead)));
    }
    Ok(chains)
}

/// Fills a part of an area, given by `density` between 0 and 1.
///
/// The lines have the same position in all layers, so they rest on each other. `z` is the
/// height of the layer, for the patterns that change with it.
///
/// # References
///
/// - [Hatching](https://en.wikipedia.org/wiki/Hatching)
pub fn sparse(
    area: &Region2,
    (pattern, density): (InfillPattern, f64),
    z: f64,
    direction: Rotation2,
    bead: Bead,
    tolerance: &Tolerance,
) -> Result<Vec<Chain>, RegionError> {
    if density <= 0.0 {
        return Ok(Vec::new());
    }
    let centers = area.offset(-bead.spacing() / 2.0, Join::Round, tolerance)?;
    let outline = Outline::new(area, tolerance.chord);
    let hatch = |direction: Rotation2, density: f64| {
        let spacing = bead.spacing() / density;
        let rows = centers.region.hatch(direction, spacing, tolerance.chord);
        connect(&rows, &outline, spacing, tolerance)
    };
    let paths = match pattern {
        InfillPattern::Lines => hatch(direction, density),
        InfillPattern::Grid => {
            let crossed = Rotation2::QUARTER_TURN * direction;
            [direction, crossed]
                .into_iter()
                .flat_map(|direction| hatch(direction, density / 2.0))
                .collect()
        }
        InfillPattern::Gyroid => match centers.region.bounds(tolerance.chord) {
            Some(bounds) => {
                let outline = Outline::new(&centers.region, tolerance.chord);
                let curves = gyroid::curves(bounds, z, bead.spacing(), density);
                let stretches = curves.iter().flat_map(|curve| outline.divide(curve));
                let inside = stretches.filter(|stretch| {
                    // Shorter ones only make the nozzle stop and go.
                    stretch.is_inside && stretch.path.length(tolerance.fit) > bead.width
                });
                inside.map(|stretch| stretch.path).collect()
            }
            None => Vec::new(),
        },
    };
    Ok(paths
        .into_iter()
        .map(|path| Chain::new(path, bead))
        .collect())
}

/// Lines along X with a distance between them. They are not joined, because the ends move from layer to layer, and what
/// joins them would be in the air.
///
/// # References
///
/// - [Hatching](https://en.wikipedia.org/wiki/Hatching)
pub fn straight(area: &Region2, spacing: f64, bead: Bead, tolerance: &Tolerance) -> Vec<Chain> {
    let rows = area.hatch(Rotation2::IDENTITY, spacing, tolerance.chord);
    let rows = rows.into_iter().filter(|row| {
        // Shorter ones only make the nozzle stop and go.
        row.line.start.distance(row.line.end) > bead.width / 2.0
    });
    rows.map(|row| Chain::new(Curve2::from(row.line).into(), bead))
        .collect()
}

/// Joins lines of consecutive rows into chains that go back and forth.
///
/// Each chain continues with the nearest end in the next row. It stops where the
/// connection would leave the area or be too long.
///
/// # References
///
/// - [Boustrophedon](https://en.wikipedia.org/wiki/Boustrophedon)
fn connect(rows: &[HatchLine], area: &Outline, spacing: f64, tolerance: &Tolerance) -> Vec<Path2> {
    let mut used = vec![false; rows.len()];
    let mut paths = Vec::new();
    for first in 0..rows.len() {
        if used[first] {
            continue;
        }
        used[first] = true;
        let mut curves = vec![Curve2::from(rows[first].line)];
        let (mut end, mut row) = (rows[first].line.end, rows[first].row);
        // The rows are sorted.
        let mut begin = first + 1;
        loop {
            begin += rows[begin..].partition_point(|line| line.row <= row);
            let count = rows[begin..].partition_point(|line| line.row == row + 1);
            let candidates = (begin..begin + count).filter(|&index| !used[index]);
            let directed = candidates.flat_map(|index| {
                let Line { start, end } = rows[index].line;
                [
                    (index, Line::new(start, end)),
                    (index, Line::new(end, start)),
                ]
            });
            let distance = |line: &Line<Point2>| end.distance(line.start);
            let nearest = directed.min_by(|a, b| distance(&a.1).total_cmp(&distance(&b.1)));
            let Some((index, line)) = nearest else {
                break;
            };
            let connection = Line::new(end, line.start);
            if distance(&line) > MAX_CONNECTION * spacing || !area.contains_segment(connection) {
                break;
            }
            used[index] = true;
            curves.extend([connection.into(), line.into()]);
            (end, row) = (line.end, row + 1);
        }
        // The curves are connected by construction.
        paths.extend(Path2::new(curves, tolerance.grid));
    }
    paths
}

#[cfg(test)]
mod tests {
    use std::f64::consts::FRAC_PI_4;

    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::plan::testing::{disc, rectangle};

    const BEAD: Bead = Bead {
        width: 0.45,
        height: 0.2,
    };

    fn volume(chains: &[Chain]) -> f64 {
        let volume = |chain: &Chain| chain.bead.area() * chain.path.length(1e-9);
        chains.iter().map(volume).sum()
    }

    #[test]
    fn a_solid_area_gets_its_volume() {
        let tolerance = Tolerance::default();
        for size in [2.0, 3.3, 7.13, 20.0] {
            let area = rectangle((1.0, 2.0), (1.0 + size, 12.0));
            let chains = solid(&area, Rotation2::IDENTITY, BEAD, &tolerance).unwrap();
            assert_eq!(chains.len(), 1, "one chain without travels");
            let expected = 10.0 * size * BEAD.height;
            let error = volume(&chains) / expected - 1.0;
            assert!(error.abs() < 0.02, "{size}: {error}");
        }
    }

    #[test]
    fn a_narrow_area_gets_one_line() {
        let area = rectangle((0.0, 0.0), (10.0, 0.5));
        let tolerance = Tolerance::default();
        let chains = solid(&area, Rotation2::IDENTITY, BEAD, &tolerance).unwrap();
        let [chain] = &chains[..] else {
            panic!("{chains:?}");
        };
        assert_eq!((chain.path.curves().len(), chain.bead), (1, BEAD));
        assert!((chain.path.start().y - 0.25).abs() < 2e-3);
    }

    #[test]
    fn connections_stay_inside() {
        let tolerance = Tolerance::default();
        let ring = disc((0.0, 0.0), 10.0);
        let ring = ring.difference(&disc((0.0, 0.0), 4.0), &tolerance);
        let ring = ring.unwrap().region;
        let direction = Rotation2::from_angle(FRAC_PI_4);
        let chains = solid(&ring, direction, BEAD, &tolerance).unwrap();
        assert!((2..8).contains(&chains.len()), "{}", chains.len());
        for curve in chains.iter().flat_map(|chain| chain.path.curves()) {
            let Curve2::Line(line) = curve else {
                panic!("{curve:?}");
            };
            assert!(ring.contains_segment(*line, tolerance.chord));
        }
        let error = volume(&chains) / (ring.area(1e-9) * BEAD.height) - 1.0;
        assert!(error.abs() < 0.03, "{error}");
    }

    #[test]
    fn density_decides_the_distance() {
        let tolerance = Tolerance::default();
        let area = rectangle((0.0, 0.0), (50.0, 50.0));
        let lines = |density| {
            let how = (InfillPattern::Lines, density);
            let chains = sparse(&area, how, 0.2, Rotation2::IDENTITY, BEAD, &tolerance);
            chains.unwrap()
        };
        assert!(lines(0.0).is_empty());
        let share = volume(&lines(0.2)) / (2500.0 * BEAD.height);
        // The connections along the sides add one side in total.
        assert!((0.18..0.23).contains(&share), "{share}");

        // The other patterns, on average over many layers.
        for pattern in [InfillPattern::Grid, InfillPattern::Gyroid] {
            let layers = 0..25;
            let volumes = layers.map(|index| {
                let z = 0.2 * f64::from(index + 1);
                let direction = Rotation2::IDENTITY;
                let chains = sparse(&area, (pattern, 0.2), z, direction, BEAD, &tolerance);
                volume(&chains.unwrap())
            });
            let share = volumes.sum::<f64>() / 25.0 / (2500.0 * BEAD.height);
            assert!((0.18..0.23).contains(&share), "{pattern:?}: {share}");
        }
    }
}

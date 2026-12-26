//! Beads along the outline.

use slicerin_kernel::{
    Curve as _, Curve2, Join, Line, Location, Outline, Path2, Point2, Region2, RegionError,
    Tolerance,
};

use crate::bead::Bead;

/// Longest tip when a wall grows back around a corner, in multiples of the offset. It
/// restores corners of 60° or more.
const CORNER: Join = Join::Miter { limit: 2.0 };

/// Distance between the points of a stroke before it is simplified, in widths of a bead.
const STEP: f64 = 0.25;

/// The walls of an island and what is left inside them.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Walls {
    /// The centre lines of the beads, from the outermost wall to the innermost one.
    pub levels: Vec<Region2>,
    /// Beads where two walls next to each other do not fit.
    pub strokes: Vec<Stroke>,
    /// The area for the infill.
    pub inside: Region2,
}

/// A bead whose width changes along a polyline.
#[derive(Debug, Clone, PartialEq)]
pub struct Stroke {
    /// The path, made of straight lines.
    pub path: Path2,
    /// The width of the bead at each joint of the path, in mm.
    pub widths: Vec<f64>,
    /// Whether it is on the outside of the part.
    pub is_outer: bool,
}

/// The beads that walls are made of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Beads {
    /// The usual bead.
    pub usual: Bead,
    /// Width of the narrowest one, in mm.
    pub min_width: f64,
}

/// Surrounds the inside of an island with walls.
///
/// The side of the outermost bead touches the outline, so the part has its nominal size.
/// The next walls follow at the [spacing](Bead::spacing). Where nothing is narrow, all of
/// them are offsets of the section itself, so approximations do not add up.
///
/// Closed walls only exist where both sides fit next to each other. This is a morphological
/// opening: what lies inside the wall is shrunk first and then grown back to the centre line.
/// Narrower places get [`strokes`](Walls::strokes) along their middle: one that is as wide as
/// the place, or two that share it if each is at least as wide as the narrowest bead. The same
/// happens to the gaps between the innermost walls. Kuipers et al. distribute the width over
/// all walls, which gives fewer changes from two beads to one, but needs a diagram of the
/// complete medial axis.
///
/// # References
///
/// - [Parallel curve](https://en.wikipedia.org/wiki/Parallel_curve)
/// - [Opening](https://en.wikipedia.org/wiki/Opening_(morphology))
/// - T. Kuipers et al. (2020), *A Framework for Adaptive Width Control of Dense
///   Contour-Parallel Toolpaths in Fused Deposition Modeling*,
///   [doi:10.1016/j.cad.2020.102907](https://doi.org/10.1016/j.cad.2020.102907)
pub fn walls(
    island: &Region2,
    count: u32,
    beads: Beads,
    tolerance: &Tolerance,
) -> Result<Walls, RegionError> {
    let bead = beads.usual;
    let spacing = bead.spacing();
    let mut walls = Walls {
        inside: island.clone(),
        ..Walls::default()
    };
    // Beads that are wider than usual leave no gap until there is room for the narrowest one.
    let gap = beads.narrowest() - bead.width + spacing;
    // The region that the walls are offsets of, and how deep in it the last one ends.
    let (mut origin, mut depth) = (island.clone(), 0.0);
    for index in 0..count {
        let is_outer = index == 0;
        // From the last wall to the centre of this one. The outermost bead ends at the outline.
        let center = if is_outer { bead.width } else { spacing } / 2.0;
        let enough = 2.0 * center + spacing + gap;
        let strokes = beads.strokes(&walls.inside, enough, is_outer, tolerance);
        let shrunk = |distance: f64| origin.offset(-depth - distance, CORNER, tolerance);
        let level = if strokes.is_empty() {
            walls.inside = shrunk(center + spacing / 2.0)?.region;
            if is_outer {
                shrunk(center)?.region
            } else {
                let grown = walls.inside.offset(spacing / 2.0, CORNER, tolerance);
                grown?.region
            }
        } else {
            let core = shrunk(enough / 2.0)?.region;
            let grown = |distance: f64| core.offset(distance, CORNER, tolerance);
            walls.inside = grown((enough - spacing) / 2.0 - center)?.region;
            let level = grown(enough / 2.0 - center)?.region;
            if is_outer {
                beads.with_dots(level, &strokes, &shrunk(center)?.region, tolerance)?
            } else {
                level
            }
        };
        if strokes.is_empty() {
            depth += center + spacing / 2.0;
        } else {
            // The narrow places are full, so the next walls must not see them.
            (origin, depth) = (walls.inside.clone(), 0.0);
        }
        walls.strokes.extend(strokes);
        if level.is_empty() {
            break;
        }
        walls.levels.push(level);
    }
    if count > 0 {
        // Infill only exists where a bead fits.
        let gaps = beads.strokes(&walls.inside, spacing, false, tolerance);
        walls.strokes.extend(gaps);
    }
    Ok(walls)
}

impl Beads {
    /// Width of the narrowest bead that is possible, in mm.
    pub fn narrowest(&self) -> f64 {
        self.min_width.min(self.usual.width).max(self.usual.height)
    }

    /// The beads for the places narrower than `enough` mm.
    fn strokes(
        &self,
        area: &Region2,
        enough: f64,
        is_outer: bool,
        tolerance: &Tolerance,
    ) -> Vec<Stroke> {
        let bead = self.usual;
        // What a bead is wider than the space that it fills.
        let round = bead.width - bead.spacing();
        let narrowest = self.narrowest();
        // Outside, a bead ends at the outline. Inside, it fills the gap completely.
        let extra = if is_outer { 0.0 } else { round };
        // The widths of the beads for a place of some width, and the distance of their centres.
        let beads = |width: f64| {
            let two = f64::midpoint(width + extra, round);
            let two = if is_outer { two } else { width / 2.0 + round };
            if two >= narrowest {
                Some((two, width + extra - two))
            } else {
                (width + extra >= narrowest).then_some((width + extra, 0.0))
            }
        };
        let step = STEP * bead.width;
        let mut strokes = Vec::new();
        for line in area.middle_lines(enough, step, tolerance.chord) {
            let kind = |width: f64| beads(width).map(|(_, apart)| apart > 0.0);
            // The middle of something round is a point.
            let short = simplified(line.points.clone(), tolerance.fit);
            let length: f64 = short.windows(2).map(|p| p[0].0.distance(p[1].0)).sum();
            if short.iter().all(|(_, width)| length <= *width) {
                continue;
            }
            // Both beads of a change share a point, so there is no gap.
            let mut rest = &line.points[..];
            while let Some((_, width)) = rest.first() {
                let kind_now = kind(*width);
                let same = rest
                    .iter()
                    .take_while(|(_, width)| kind(*width) == kind_now);
                let same = same.count();
                let part = &rest[..same];
                rest = &rest[same..];
                let sides: &[f64] = match kind_now {
                    None => continue,
                    Some(true) => &[-0.5, 0.5],
                    Some(false) => &[0.0],
                };
                for side in sides {
                    let points = part.iter().enumerate().filter_map(|(i, (point, width))| {
                        let (bead, apart) = beads(*width)?;
                        let before = part[i.saturating_sub(1)].0;
                        let after = part[(i + 1).min(part.len() - 1)].0;
                        let across = (after - before).normalized()?.perpendicular();
                        Some((*point + across * (side * apart), bead))
                    });
                    let points = simplified(points.collect(), tolerance.fit);
                    strokes.extend(Stroke::new(&points, is_outer));
                }
            }
        }
        // Shorter ones are only a drop.
        strokes.retain(|stroke| stroke.path.length(tolerance.fit) > stroke.widest());
        strokes
    }

    /// Adds the walls of parts that are as wide as long, where neither a stroke nor two walls
    /// fit. There both sides of the bead overlap, so there is a little too much material.
    fn with_dots(
        &self,
        level: Region2,
        strokes: &[Stroke],
        everywhere: &Region2,
        tolerance: &Tolerance,
    ) -> Result<Region2, RegionError> {
        let mut result = level;
        for part in everywhere.parts() {
            let part = Region2::from(part.clone());
            let around = part
                .offset(self.usual.width, Join::Round, tolerance)?
                .region;
            let around = Outline::new(&around, tolerance.fit);
            let is_there = |path: &Path2| {
                let mut starts = path.curves().iter().map(|curve| curve.start());
                starts.any(|start| around.locate(start) != Location::Outside)
            };
            let has_walls = result.loops().any(is_there);
            if !has_walls && !strokes.iter().any(|stroke| is_there(&stroke.path)) {
                result = result.union(&part, tolerance)?.region;
            }
        }
        Ok(result)
    }
}

impl Stroke {
    fn new(points: &[(Point2, f64)], is_outer: bool) -> Option<Self> {
        let lines = points
            .windows(2)
            .map(|pair| Line::new(pair[0].0, pair[1].0));
        let path = Path2::new(lines.map(Curve2::from).collect(), 0.0).ok()?;
        Some(Self {
            path,
            widths: points.iter().map(|(_, width)| *width).collect(),
            is_outer,
        })
    }

    /// The largest width, in mm.
    pub fn widest(&self) -> f64 {
        self.widths.iter().copied().fold(0.0, f64::max)
    }
}

/// Leaves points out while the line and its width change by at most `error` mm.
///
/// # References
///
/// - [Ramer–Douglas–Peucker algorithm](https://en.wikipedia.org/wiki/Ramer%E2%80%93Douglas%E2%80%93Peucker_algorithm)
fn simplified(points: Vec<(Point2, f64)>, error: f64) -> Vec<(Point2, f64)> {
    if points.len() < 3 {
        return points;
    }
    let mut is_kept = vec![false; points.len()];
    let mut ranges = vec![(0, points.len() - 1)];
    while let Some((first, last)) = ranges.pop() {
        (is_kept[first], is_kept[last]) = (true, true);
        let ((start, from), (end, to)) = (points[first], points[last]);
        let along = end - start;
        let deviation = |index: usize| {
            let (point, width) = points[index];
            let length = along.norm_squared();
            let share = if length > 0.0 {
                ((point - start).dot(along) / length).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let expected = from + share * (to - from);
            point
                .distance(start.lerp(end, share))
                .max((width - expected).abs())
        };
        let all = (first + 1..last).map(|index| (index, deviation(index)));
        if let Some((index, largest)) = all.max_by(|a, b| a.1.total_cmp(&b.1))
            && largest > error
        {
            ranges.extend([(first, index), (index, last)]);
        }
    }
    let kept = points.into_iter().zip(is_kept);
    kept.filter_map(|(point, is_kept)| is_kept.then_some(point))
        .collect()
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use slicerin_kernel::FillRule;

    use super::*;
    use crate::plan::testing::{disc, rectangle};

    const BEAD: Bead = Bead {
        width: 0.45,
        height: 0.2,
    };

    const BEADS: Beads = Beads {
        usual: BEAD,
        min_width: 0.3,
    };

    fn of(width: f64, height: f64, count: u32) -> Walls {
        let island = rectangle((0.0, 0.0), (width, height));
        walls(&island, count, BEADS, &Tolerance::default()).unwrap()
    }

    #[test]
    fn walls_follow_the_outline() {
        let walls = of(20.0, 10.0, 3);
        assert_eq!(walls.levels.len(), 3);
        for (index, level) in (0_u32..).zip(&walls.levels) {
            let inset = 2.0 * (0.225 + f64::from(index) * BEAD.spacing());
            let expected = 2.0 * (20.0 + 10.0 - 2.0 * inset);
            let length = level.perimeter(1e-9);
            assert!((length - expected).abs() < 1e-4, "{length} {expected}");
        }
        let inset = 2.0 * (0.225 + 2.5 * BEAD.spacing());
        let area = (20.0 - inset) * (10.0 - inset);
        assert!((walls.inside.area(1e-9) - area).abs() < 1e-4);
    }

    #[test]
    fn only_walls_that_fit_exist() {
        assert_eq!(of(20.0, 0.6, 3).levels.len(), 0);
        assert_eq!(of(20.0, 1.0, 3).levels.len(), 0);
        assert_eq!(of(20.0, 1.2, 3).levels.len(), 1);
        assert_eq!(of(20.0, 2.1, 3).levels.len(), 2);
        assert!(of(20.0, 1.0, 3).inside.is_empty());
        let none = of(20.0, 10.0, 0);
        assert!(none.levels.is_empty() && none.strokes.is_empty());
        assert!((none.inside.area(1e-9) - 200.0).abs() < 1e-9);
        assert!(of(20.0, 10.0, 3).strokes.is_empty());
        // As wide as long: there is no line in the middle, so the wall overlaps itself.
        let pin = walls(&disc((0.0, 0.0), 0.35), 2, BEADS, &Tolerance::default()).unwrap();
        assert_eq!((pin.levels.len(), pin.strokes.len()), (1, 0));
    }

    #[test]
    fn narrow_places_get_their_volume() {
        let area = |width: f64| BEAD.with_width(width).area();
        for step in 0..48 {
            let width = 0.31 + 0.05 * f64::from(step);
            let walls = of(40.0, width, 3);
            let closed: f64 = walls.levels.iter().map(|level| level.perimeter(1e-6)).sum();
            let mut volume = closed * BEAD.area();
            for stroke in &walls.strokes {
                for (curve, widths) in stroke.path.curves().iter().zip(stroke.widths.windows(2)) {
                    volume += curve.length(1e-6) * area(f64::midpoint(widths[0], widths[1]));
                    assert!(
                        widths.iter().all(|width| (0.2..0.7).contains(width)),
                        "{widths:?}"
                    );
                }
            }
            // The round sides of the outermost beads, and the ends, stay free.
            let inside = walls.inside.area(1e-6) * BEAD.height;
            let expected = (40.0 * width - 80.0 * 0.0215) * BEAD.height;
            let error = (volume + inside) / expected - 1.0;
            assert!((-0.03..0.0).contains(&error), "{width}: {error} {walls:?}");
        }
    }

    #[test]
    fn a_wedge_changes_from_two_beads_to_one() {
        let corners = [(0.0, -0.4), (20.0, 0.0), (0.0, 0.4)].map(|(x, y)| Point2::new(x, y));
        let side = |i: usize| Curve2::from(Line::new(corners[i], corners[(i + 1) % 3]));
        let path = Path2::new((0..3).map(side).collect(), 0.0).unwrap();
        let tolerance = Tolerance::default();
        let wedge = Region2::from_loops(&[path], FillRule::NonZero, &tolerance).unwrap();
        let walls = walls(&wedge.region, 2, BEADS, &tolerance).unwrap();
        assert_eq!(walls.strokes.len(), 3, "{walls:?}");
        let widths = walls.strokes.iter().flat_map(|stroke| &stroke.widths);
        let (min, max) = widths.fold((1.0_f64, 0.0_f64), |(a, b), w| (a.min(*w), b.max(*w)));
        assert!(
            (0.3..0.31).contains(&min) && (0.5..0.6).contains(&max),
            "{min} {max}"
        );
    }
}

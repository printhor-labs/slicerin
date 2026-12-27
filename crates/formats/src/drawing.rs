//! Drawings: closed and open lines in the plane, from [`svg`](crate::svg) and [`dxf`](crate::dxf).

use slicerin_kernel::{Affine2, Bounds2, Curve, Curve2, Line, Path2, Point2};

pub use slicerin_kernel::FillRule;

/// Coordinates beyond this are not of a real drawing, in mm.
pub(crate) const FAR: f64 = 1e6;

/// The most curves of a drawing.
pub(crate) const MOST_CURVES: usize = 1_000_000;

/// How deep elements and blocks may be inside others.
pub(crate) const MOST_DEPTH: usize = 64;

/// Ends that are closer than this are the same point, in mm.
pub(crate) const SAME: f64 = 1e-3;

/// What a file with a drawing contains, in mm, with Y upwards.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Drawing {
    /// Its figures, from the lowest to the topmost.
    pub figures: Vec<Figure>,
    /// Kinds of elements that were left out, such as text, each one once.
    pub ignored: Vec<String>,
}

/// Lines that belong together.
#[derive(Debug, Clone, PartialEq)]
pub struct Figure {
    /// The lines. A closed one ends where it starts, within a thousandth of a millimetre.
    pub paths: Vec<Path2>,
    /// Whether its inside has a colour, and not only its outline.
    pub is_filled: bool,
    /// What the inside is, where lines are inside others.
    pub rule: FillRule,
}

impl Drawing {
    /// Remembers that something was left out.
    pub(crate) fn ignore(&mut self, kind: &str) {
        if !self.ignored.iter().any(|known| known == kind) {
            self.ignored.push(kind.to_owned());
        }
    }

    /// All lines.
    pub fn paths(&self) -> impl Iterator<Item = &Path2> {
        self.figures.iter().flat_map(|figure| &figure.paths)
    }

    /// The box around everything, or nothing if it is empty.
    pub fn bounds(&self, tolerance: f64) -> Option<Bounds2> {
        self.paths()
            .map(|path| path.bounds(tolerance))
            .reduce(Bounds2::union)
    }

    /// Whether all numbers are finite and of a size that makes sense.
    pub(crate) fn is_sound(&self) -> bool {
        let curves = self.paths().flat_map(Path2::curves);
        let mut points = curves.flat_map(|curve| [0.0, 0.3, 0.7, 1.0].map(|t| curve.point(t)));
        points.all(|point| point.x.abs() <= FAR && point.y.abs() <= FAR)
    }
}

/// Whether a path ends where it starts.
pub fn is_closed(path: &Path2) -> bool {
    path.is_closed(SAME)
}

/// Collects the curves of a line that a pen draws, and divides it where the pen is lifted.
#[derive(Debug, Default)]
pub(crate) struct Pen {
    paths: Vec<Path2>,
    curves: Vec<Curve2>,
    /// Where the current line started.
    start: Point2,
    /// Where the pen is.
    pub place: Point2,
}

impl Pen {
    pub fn move_to(&mut self, place: Point2) {
        self.lift();
        (self.start, self.place) = (place, place);
    }

    pub fn line_to(&mut self, place: Point2) {
        if place != self.place {
            self.curves.push(Line::new(self.place, place).into());
        }
        self.place = place;
    }

    /// Adds a curve that starts where the pen is.
    pub fn follow(&mut self, curve: Curve2, end: Point2) {
        self.curves.push(curve);
        self.place = end;
    }

    /// Goes back to the start of the line.
    pub fn close(&mut self) {
        self.line_to(self.start);
        self.lift();
    }

    /// Ends the current line.
    pub fn lift(&mut self) {
        let curves = std::mem::take(&mut self.curves);
        // They were connected when they were added.
        self.paths.extend(Path2::new(curves, f64::INFINITY));
        self.start = self.place;
    }

    pub fn finish(mut self, transform: &Affine2) -> Vec<Path2> {
        self.lift();
        let paths = self.paths.iter();
        paths.map(|path| path.transformed(transform)).collect()
    }
}

/// Connects lines whose ends meet, because many programs write each side of a figure alone. Where more
/// than two meet, the first ones in the file belong together.
///
/// # References
///
/// - [Hash table](https://en.wikipedia.org/wiki/Hash_table), with the cells of a grid as keys
pub(crate) fn chained(paths: Vec<Path2>) -> Vec<Path2> {
    use std::collections::HashMap;
    let key = |point: Point2| [point.x, point.y].map(|x| (x / SAME).floor() as i64);
    let mut ends: HashMap<[i64; 2], Vec<usize>> = HashMap::new();
    for (index, path) in paths.iter().enumerate() {
        if !is_closed(path) {
            for end in [path.start(), path.end()] {
                ends.entry(key(end)).or_default().push(index);
            }
        }
    }
    let mut left: Vec<Option<Path2>> = paths.into_iter().map(Some).collect();
    // The next line at a point, turned so that it starts there.
    let next = |left: &mut Vec<Option<Path2>>, point: Point2| {
        let [x, y] = key(point);
        let cells = (0..9).map(|cell| [x + cell % 3 - 1, y + cell / 3 - 1]);
        let near = cells.filter_map(|cell| ends.get(&cell)).flatten().copied();
        let is_here = |index: &usize| {
            left[*index].as_ref().is_some_and(|path| {
                path.start().distance(point) <= SAME || path.end().distance(point) <= SAME
            })
        };
        let index = near.filter(is_here).min()?;
        let path = left[index].take()?;
        let is_turned = path.start().distance(point) > SAME;
        Some(if is_turned { path.reversed() } else { path })
    };
    let mut chains = Vec::new();
    for index in 0..left.len() {
        let Some(first) = left[index].take() else {
            continue;
        };
        if is_closed(&first) {
            chains.push(first);
            continue;
        }
        // Forwards from its end, and then from its start.
        let mut curves = first.curves().to_vec();
        for _ in 0..2 {
            let mut end = curves[curves.len() - 1].end();
            while curves[0].start().distance(end) > SAME
                && let Some(more) = next(&mut left, end)
            {
                end = more.end();
                curves.extend_from_slice(more.curves());
            }
            curves = curves.iter().rev().map(Curve::reversed).collect();
        }
        chains.extend(Path2::new(curves, 2.0 * SAME));
    }
    chains
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    fn line(from: (f64, f64), to: (f64, f64)) -> Path2 {
        let point = |(x, y)| Point2::new(x, y);
        Path2::new(vec![Line::new(point(from), point(to)).into()], 0.0).unwrap()
    }

    #[test]
    fn sides_in_any_order_become_a_closed_line() {
        let sides = vec![
            line((0.0, 0.0), (10.0, 0.0)),
            line((10.0, 5.0), (0.0, 5.0)),
            line((50.0, 0.0), (60.0, 0.0)),
            line((10.0, 5.0), (10.0, 0.000_5)),
            line((0.0, 5.0), (0.0, 0.0)),
            line((70.0, 9.0), (60.0, 0.0)),
        ];
        let chains = chained(sides);
        assert_eq!(chains.len(), 2);
        assert_eq!(chains[0].curves().len(), 4);
        assert!(is_closed(&chains[0]) && !is_closed(&chains[1]));
        assert_eq!(chains[1].curves().len(), 2);
    }
}

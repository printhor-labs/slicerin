//! How a plane looks in a photo.

use slicerin_kernel::{Point2, Vec2, Vec3};

use crate::symmetric::eigen;

/// A map from the points of one plane to those of another one that keeps lines straight.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Homography {
    /// The rows of its matrix.
    pub rows: [[f64; 3]; 3],
}

impl Homography {
    /// The map that brings the first point of each pair closest to the second one. It needs four
    /// pairs, of which no three are on a line.
    ///
    /// The points are moved and scaled first, because otherwise the numbers in the equations are
    /// too different.
    ///
    /// # References
    ///
    /// - [Homography (computer vision)](https://en.wikipedia.org/wiki/Homography_(computer_vision))
    /// - [Direct linear transformation](https://en.wikipedia.org/wiki/Direct_linear_transformation)
    pub fn new(pairs: impl IntoIterator<Item = (Point2, Point2)>) -> Option<Self> {
        let pairs: Vec<(Point2, Point2)> = pairs.into_iter().collect();
        if pairs.len() < 4 {
            return None;
        }
        let (from, to) = (
            unit(pairs.iter().map(|pair| pair.0))?,
            unit(pairs.iter().map(|pair| pair.1))?,
        );
        let mut squares = [[0.0; 9]; 9];
        for (a, b) in &pairs {
            let a = (*a - from.0) * from.1;
            let b = (*b - to.0) * to.1;
            let rows = [
                [a.x, a.y, 1.0, 0.0, 0.0, 0.0, -b.x * a.x, -b.x * a.y, -b.x],
                [0.0, 0.0, 0.0, a.x, a.y, 1.0, -b.y * a.x, -b.y * a.y, -b.y],
            ];
            for row in rows {
                for (squares, a) in squares.iter_mut().zip(row) {
                    for (square, b) in squares.iter_mut().zip(row) {
                        *square += a * b;
                    }
                }
            }
        }
        let [(_, h), ..] = eigen(squares);
        // Back to the first units: the inverse of the second change, the map, and the first change.
        let change = |row: [f64; 3]| {
            let [a, b, c] = row;
            [
                a * from.1,
                b * from.1,
                c - (a * from.0.x + b * from.0.y) * from.1,
            ]
        };
        let [x, y, w] = [[h[0], h[1], h[2]], [h[3], h[4], h[5]], [h[6], h[7], h[8]]].map(change);
        let back =
            |row: [f64; 3], middle: f64| std::array::from_fn(|i| row[i] / to.1 + middle * w[i]);
        Some(Self {
            rows: [back(x, to.0.x), back(y, to.0.y), w],
        })
    }

    pub fn apply(&self, point: Point2) -> Option<Point2> {
        let row = |[a, b, c]: [f64; 3]| a * point.x + b * point.y + c;
        let [x, y, w] = self.rows.map(row);
        (w != 0.0).then(|| Point2::new(x / w, y / w))
    }

    /// Where the directions of X and Y and the origin go, before the division.
    pub fn columns(&self) -> [Vec3; 3] {
        let [x, y, w] = self.rows;
        std::array::from_fn(|i| Vec3::new(x[i], y[i], w[i]))
    }
}

/// The middle of some points, and the factor that makes their usual distance from it one.
fn unit(points: impl Iterator<Item = Point2> + Clone) -> Option<(Point2, f64)> {
    let middle = Point2::mean(points.clone())?;
    let count = points.clone().count() as f64;
    let sum: f64 = points.map(|point| (point - middle).norm()).sum();
    let factor = count / sum;
    let is_usable = factor.is_finite() && middle.is_close(middle, 0.0);
    is_usable.then_some((middle + Vec2::ZERO, factor))
}

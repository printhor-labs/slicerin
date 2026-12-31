//! Finding the surfaces that hang in the air while a solid grows from below.

use crate::distance::closest_of_triangle;
use crate::geometry::Solid;
use crate::primitives::{Bounds3, Point2, Point3, Vec2};

/// A connected part of the surface that looks down more than allowed.
#[derive(Debug, Clone, PartialEq)]
pub struct Overhang {
    /// The numbers of its triangles in the mesh, sorted.
    pub triangles: Vec<usize>,
    /// Its area, in mm².
    pub area: f64,
    /// The box around it.
    pub bounds: Bounds3,
    /// A point on it: the middle of its largest triangle.
    pub point: Point3,
    /// The length of the lines that could cross it from wall to wall, in mm: the longest one, in the direction where it
    /// is shortest. `None` if there is no direction in which both ends of nearly all lines lie on something.
    pub span: Option<f64>,
}

impl Overhang {
    /// Whether a point is at most `reach` mm away from it.
    ///
    /// # References
    ///
    /// - C. Ericson (2004), *Real-Time Collision Detection*, section 5.1.5,
    ///   [doi:10.1201/b14581](https://doi.org/10.1201/b14581)
    pub fn is_near(&self, solid: &Solid, point: Point3, reach: f64) -> bool {
        let is_beside = |bounds: Bounds3| {
            let (min, max) = (bounds.min(), bounds.max());
            let gaps = [
                (min.x - point.x).max(point.x - max.x),
                (min.y - point.y).max(point.y - max.y),
                (min.z - point.z).max(point.z - max.z),
            ];
            gaps.iter().all(|gap| *gap <= reach)
        };
        is_beside(self.bounds)
            && self.corners(solid).any(|corners| {
                Bounds3::from_points(corners).is_some_and(is_beside)
                    && closest_of_triangle(point, corners).distance(point) <= reach
            })
    }

    /// The corners of its triangles.
    pub fn corners<'a>(&'a self, solid: &'a Solid) -> impl Iterator<Item = [Point3; 3]> + 'a {
        let mesh = solid.mesh();
        let corner = |vertex: u32| mesh.vertices()[vertex as usize];
        let triangles = self.triangles.iter();
        triangles.map(move |&triangle| mesh.triangles()[triangle].map(corner))
    }
}

impl Solid {
    /// The surfaces that lean more than `angle` from the vertical, in radians, and look down (-Z). Triangles that share a
    /// side belong together. Those that are nowhere more than `touching` mm above the lowest point lie on
    /// something and are left out. The largest ones come first.
    ///
    /// A triangle with the normal `n` leans by `asin(-n.z)`. The time grows linearly with the number of triangles.
    ///
    /// # References
    ///
    /// - P. Alexander, S. Allen and D. Dutta (1998), *Part orientation and build cost determination in layered
    ///   manufacturing*, [doi:10.1016/S0010-4485(97)00083-3](https://doi.org/10.1016/S0010-4485(97)00083-3)
    /// - [Connected component](https://en.wikipedia.org/wiki/Component_(graph_theory))
    pub fn overhangs(&self, angle: f64, touching: f64) -> Vec<Overhang> {
        let mesh = self.mesh();
        let limit = libm::sin(angle);
        let floor = self.bounds().min().z + touching;
        let hangs = mesh.corners().map(|corners| {
            let [a, b, c] = corners;
            let double = (b - a).cross(c - a);
            // Written so that triangles without an area are not included.
            -double.z > limit * double.norm() && corners.iter().any(|corner| corner.z > floor)
        });
        let mut is_open: Vec<bool> = hangs.collect();
        let corner = |vertex: u32| mesh.vertices()[vertex as usize];
        let mut found = Vec::new();
        for seed in 0..is_open.len() {
            if !std::mem::take(&mut is_open[seed]) {
                continue;
            }
            let mut triangles = vec![seed];
            let mut next = 0;
            while let Some(&triangle) = triangles.get(next) {
                next += 1;
                for half_edge in 3 * triangle..3 * triangle + 3 {
                    let twin = mesh.edges().twin(half_edge).map(|twin| twin / 3);
                    if let Some(twin) = twin.filter(|&twin| std::mem::take(&mut is_open[twin])) {
                        triangles.push(twin);
                    }
                }
            }
            triangles.sort_unstable();
            let (mut area, mut largest, mut point) = (0.0, 0.0, Point3::ORIGIN);
            let mut bounds: Option<Bounds3> = None;
            for &triangle in &triangles {
                let corners = mesh.triangles()[triangle].map(corner);
                let [a, b, c] = corners;
                let size = (b - a).cross(c - a).norm() / 2.0;
                area += size;
                if size > largest {
                    (largest, point) = (size, a.lerp(b.midpoint(c), 2.0 / 3.0));
                }
                let own = Bounds3::from_points(corners);
                bounds = match (bounds, own) {
                    (Some(all), Some(own)) => Some(all.union(own)),
                    (all, own) => all.or(own),
                };
            }
            if let Some(bounds) = bounds {
                found.push(Overhang {
                    triangles,
                    area,
                    bounds,
                    point,
                    span: None,
                });
            }
        }
        found.sort_by(|a, b| b.area.total_cmp(&a.area));
        for overhang in &mut found {
            overhang.span = span(&self.rim(&overhang.triangles));
        }
        found
    }

    /// The sides around some triangles, seen from above, and whether the surface goes down behind them, so that they lie on
    /// something.
    fn rim(&self, triangles: &[usize]) -> Vec<Side> {
        let mesh = self.mesh();
        let corner = |half_edge: usize| {
            let vertex = mesh.triangles()[half_edge / 3][half_edge % 3];
            mesh.vertices()[vertex as usize]
        };
        let next = |half_edge: usize| half_edge / 3 * 3 + (half_edge + 1) % 3;
        let half_edges = triangles
            .iter()
            .flat_map(|triangle| 3 * triangle..3 * triangle + 3);
        let sides = half_edges.filter_map(|half_edge| {
            let twin = mesh.edges().twin(half_edge);
            if twin.is_some_and(|twin| triangles.binary_search(&(twin / 3)).is_ok()) {
                return None;
            }
            let (start, end) = (corner(half_edge), corner(next(half_edge)));
            let is_held = twin.is_some_and(|twin| {
                let along = (end - start).normalized();
                let away = corner(next(next(twin))) - start;
                along.is_some_and(|along| (away - along * away.dot(along)).z < 0.0)
            });
            let [start, end] = [start, end].map(|point| Point2::new(point.x, point.y));
            Some(Side {
                start,
                end,
                is_held,
            })
        });
        sides.collect()
    }
}

/// A side of an overhang, seen from above.
struct Side {
    start: Point2,
    end: Point2,
    is_held: bool,
}

/// The longest line across an area from one held side to another, in the direction where it is shortest.
///
/// In each direction, parallel lines are divided at the sides of the area. The even–odd rule tells which pieces are inside.
/// Almost all of them, by length, need both ends on something. It only looks at some directions and lines, so the result
/// is an estimate, good enough to say where a bridge can be printed.
///
/// # References
///
/// - [Scanline rendering](https://en.wikipedia.org/wiki/Scanline_rendering)
/// - [Even–odd rule](https://en.wikipedia.org/wiki/Even%E2%80%93odd_rule)
fn span(sides: &[Side]) -> Option<f64> {
    /// Number of directions in half a turn.
    const DIRECTIONS: usize = 12;
    /// Number of lines in each direction.
    const LINES: usize = 40;
    /// The part of the area that must be held at both ends. The rest may be corners.
    const ENOUGH: f64 = 0.95;
    if sides.iter().filter(|side| side.is_held).count() < 2 {
        return None;
    }
    // Also straight across the longest side that holds it.
    let length = |side: &&Side| side.start.distance(side.end);
    let held = sides.iter().filter(|side| side.is_held);
    let longest = held.max_by(|a, b| length(a).total_cmp(&length(b)))?;
    let across = (longest.end - longest.start)
        .normalized()
        .map(Vec2::perpendicular);
    let turned = (0..DIRECTIONS).map(|index| {
        let angle = std::f64::consts::PI * index as f64 / DIRECTIONS as f64;
        Vec2::new(libm::cos(angle), libm::sin(angle))
    });
    let origin = longest.start;
    let spans = turned.chain(across).filter_map(|along| {
        let place = |point: Point2| {
            (
                (point - origin).dot(along),
                (point - origin).dot(along.perpendicular()),
            )
        };
        let placed: Vec<_> = sides
            .iter()
            .map(|side| (place(side.start), place(side.end), side.is_held))
            .collect();
        let rows = placed.iter().flat_map(|(start, end, _)| [start.1, end.1]);
        let (min, max) = rows.fold((f64::MAX, f64::MIN), |(min, max), row| {
            (min.min(row), max.max(row))
        });
        let (mut all, mut good, mut longest) = (0.0, 0.0, 0.0_f64);
        for line in 0..LINES {
            let row = min + (max - min) * (line as f64 + 0.5) / LINES as f64;
            let crossings = placed
                .iter()
                .filter(|(start, end, _)| (start.1 > row) != (end.1 > row));
            let mut crossings: Vec<(f64, bool)> = crossings
                .map(|(start, end, is_held)| {
                    let share = (row - start.1) / (end.1 - start.1);
                    (start.0 + share * (end.0 - start.0), *is_held)
                })
                .collect();
            crossings.sort_by(|a, b| a.0.total_cmp(&b.0));
            for pair in crossings.as_chunks::<2>().0 {
                let length = pair[1].0 - pair[0].0;
                all += length;
                if pair[0].1 && pair[1].1 {
                    good += length;
                    longest = longest.max(length);
                }
            }
        }
        (all > 0.0 && good >= ENOUGH * all).then_some(longest)
    });
    spans.min_by(f64::total_cmp)
}

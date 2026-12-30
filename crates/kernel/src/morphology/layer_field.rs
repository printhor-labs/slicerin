//! Curved layers: how much thicker or thinner than usual the layers are at each place.

use std::collections::{BTreeMap, VecDeque};

use super::cutter::height_on;
use super::height_field::HeightField;
use super::reshape::Pieces;
use crate::geometry::{Line, Solid, SolidError};
use crate::primitives::{Bounds2, Point2, Point3, Tolerance, Vec2, Vec3};

/// The largest number of nodes of a field.
const MOST_NODES: f64 = 90_000.0;
/// How much a side matters that belongs to no surface to follow, compared with one that does.
const FREE: f64 = 1e-3;
/// How much the usual height matters. It is only there because a surface tells slopes and no heights.
const USUAL: f64 = 1e-9;
/// The part of the room below the head that a place gets that had too little. With all of it, the next solution would again be a little
/// outside.
const INSIDE: f64 = 0.95;
/// How much it matters that a surface is where a layer ends. More than what is free, and less than the slope of a surface.
const AT_END: f64 = 1e-2;
/// The part of the largest slope that the equations use. The rest is for what a grid cannot show, so that the exact
/// limit rarely has to make all changes smaller.
const USABLE: f64 = 0.92;
/// How often the equations are solved with new weights at most. Usually it takes less than half of them.
const ROUNDS: usize = 60;
/// After this round the head needs its room. Before, the layers are not good enough to tell what is in the way.
const ROOMY: usize = 6;
/// After this round it is decided which surfaces give way, and only the limits still change the weights.
const DECIDED: usize = 16;
/// The round from which on the surfaces move to the ends of layers. Small ones may still give way then.
const AGAIN: usize = 10;
/// A slope that is less wrong than this makes no steps that can be seen.
const EXACT: f64 = 0.02;
/// Surfaces with less slope than this are level, and flat layers print them well.
const LEVEL: f64 = 0.01;
/// The smallest surface that is worth curved layers, in mm².
const WORTH: f64 = 4.0;

/// What curved layers may do.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerLimits {
    /// The largest slope of a layer: the tangent of its angle.
    pub slope: f64,
    /// The height of the thinnest layer, divided by the usual one. At most 1.
    pub thinnest: f64,
    /// The height of the thickest layer, divided by the usual one. At least 1.
    pub thickest: f64,
    /// The radius of what moves above the nozzle, in mm.
    pub head_radius: f64,
    /// How far that is above the tip of the nozzle, in mm. A layer rises less than this within the radius.
    pub head_room: f64,
}

/// Layers that follow the surfaces of a part that are almost level.
///
/// The field has a factor `ρ(x, y)` for each place. A flat layer at the height `t` becomes the surface
/// `z = b + ρ (t − b)`. Below the base `b` all layers are flat. So the layers at one place are all equally thick, and
/// neighbours never cross.
///
/// The factors are known at the nodes of a grid and linear on its triangles. Therefore a straight line in a flat layer
/// becomes a chain of straight lines without any approximation, and the slope is constant on each triangle: the
/// limits are checked everywhere, and not only at samples.
///
/// # References
///
/// - J. Etienne et al. (2019), *CurviSlicer: Slightly curved slicing for 3-axis printers*,
///   [doi:10.1145/3306346.3323022](https://doi.org/10.1145/3306346.3323022)
/// - E. Ottonello, P.-A. Hugron, A. Parmiggiani and S. Lefebvre (2024), *QuickCurve: revisiting slightly non-planar 3D
///   printing*, [doi:10.48550/arXiv.2406.03966](https://doi.org/10.48550/arXiv.2406.03966)
#[derive(Debug, Clone, PartialEq)]
pub struct LayerField {
    first: Point2,
    step: f64,
    columns: usize,
    rows: usize,
    base: f64,
    factors: Vec<f64>,
    steepest: f64,
    followed: f64,
}

/// A point of a line that was moved to a curved layer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lifted {
    /// Where it is.
    pub point: Point3,
    /// The height of the layer there, divided by the usual one.
    pub factor: f64,
}

/// A solid whose curved layers became flat.
#[derive(Debug, Clone)]
pub struct Flattened {
    /// The solid.
    pub solid: Solid,
    /// Largest distance in mm between its surface, moved back, and that of the original solid.
    pub error: f64,
}

/// The nodes and cells below which there is a part.
struct Ground {
    first: Point2,
    step: f64,
    columns: usize,
    rows: usize,
    /// The highest surface at each node, or minus infinity.
    tops: Vec<f64>,
    /// No material in a cell is higher than this. Minus infinity without any.
    caps: Vec<f64>,
}

impl Ground {
    fn new(solids: &[(&Solid, Vec3)]) -> Option<Self> {
        let corners = solids.iter().flat_map(|(solid, offset)| {
            let bounds = solid.bounds();
            [bounds.min() + *offset, bounds.max() + *offset]
        });
        let area = Bounds2::from_points(corners.map(|p| Point2::new(p.x, p.y)))?;
        let size = area.size();
        let step = (size.x * size.y / MOST_NODES).sqrt().max(0.5);
        let count = |size: f64| (size / step).ceil() as usize + 4;
        let (columns, rows) = (count(size.x), count(size.y));
        // One cell around the part, so that a side of the part is never the side of the field.
        let first = area.min() - Vec2::new(step, step);
        let empty = vec![f32::NEG_INFINITY; columns * rows];
        let mut surface = HeightField::from_heights(first, step, columns, empty)?;
        let mut ground = Self {
            first,
            step,
            columns,
            rows,
            tops: Vec::new(),
            caps: vec![f64::NEG_INFINITY; columns * rows],
        };
        for (solid, offset) in solids {
            surface.cover(solid, *offset);
            for corners in solid.mesh().corners() {
                ground.raise_caps(corners.map(|corner| corner + *offset));
            }
        }
        ground.tops = surface
            .heights()
            .iter()
            .map(|&top| f64::from(top))
            .collect();
        Some(ground)
    }

    /// Raises the bound of all cells that a triangle may touch, seen from above.
    fn raise_caps(&mut self, corners: [Point3; 3]) {
        let flat = corners.map(|p| Point2::new(p.x, p.y));
        let Some(bounds) = Bounds2::from_points(flat) else {
            return;
        };
        let highest = corners.iter().map(|p| p.z).fold(f64::MIN, f64::max);
        let half = self.step / 2.0;
        let normal = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
        let turn = normal.z.signum();
        let index =
            |x: f64, count: usize| ((x / self.step).floor().max(0.0) as usize).min(count - 2);
        let (low, high) = (bounds.min() - self.first, bounds.max() - self.first);
        for row in index(low.y, self.rows)..=index(high.y, self.rows) {
            for column in index(low.x, self.columns)..=index(high.x, self.columns) {
                let middle = self.first
                    + Vec2::new(column as f64, row as f64) * self.step
                    + Vec2::new(half, half);
                // The cell is outside if it is completely on the outer side of a line.
                let is_outside = (0..3).any(|i| {
                    let side = (flat[(i + 1) % 3] - flat[i]) * turn;
                    let reach = half * (side.x.abs() + side.y.abs());
                    side.cross(middle - flat[i]) < -reach * (1.0 + 1e-9)
                });
                if turn != 0.0 && is_outside {
                    continue;
                }
                // The plane of the triangle, at its highest corner of the cell.
                let from = middle - flat[0];
                let rise = half * (normal.x.abs() + normal.y.abs())
                    - normal.x * from.x * turn
                    - normal.y * from.y * turn;
                let plane = corners[0].z + rise / normal.z.abs();
                let cap = if plane.is_finite() {
                    plane.min(highest)
                } else {
                    highest
                };
                let known = &mut self.caps[row * self.columns + column];
                *known = known.max(cap);
            }
        }
    }

    /// The nodes of both triangles of a cell: first the lower right one, then the upper left one. The second node has the
    /// right angle.
    fn triangles(columns: usize, cell: usize) -> [[usize; 3]; 2] {
        let across = cell + columns + 1;
        [[cell, cell + 1, across], [cell, cell + columns, across]]
    }

    /// The cells with material above a height.
    fn cells(&self, base: f64) -> impl Iterator<Item = (usize, f64)> {
        let caps = self.caps.iter().copied().enumerate();
        caps.filter(move |(_, cap)| *cap > base)
    }
}

/// How much two differences along the sides of a triangle with a right angle are together.
fn steepness(values: [f64; 3]) -> f64 {
    let [a, b, c] = values;
    ((b - a) * (b - a) + (c - b) * (c - b)).sqrt()
}

impl LayerField {
    /// The layers for some solids, each moved by an offset. `None` if flat layers of the height `layer` are as good: no
    /// surface is worth it, or the limits do not allow it.
    ///
    /// A layer has the slope of the surface above it if `∇ ln ρ = ∇T / (T − b)`, where `T` is the height of the surface. So
    /// the logarithm of `ρ` is the solution of a problem of least squares, whose equations are linear: surfaces that are
    /// level or have less than the largest slope give the gradients, and between them it changes as little as possible.
    /// This is repeated with new weights. Sides that are too steep get more, and surfaces that cannot be followed get less, the
    /// small ones first, so that the others are followed exactly. Where the head has no room, one end of the rise gives way.
    /// What still is outside of the limits afterwards is made smaller, so that they are always kept.
    ///
    /// Each group of solids that touch, seen from above, gets a factor of its own, and each surface moves to where a layer
    /// ends.
    ///
    /// # References
    ///
    /// - E. Ottonello, P.-A. Hugron, A. Parmiggiani and S. Lefebvre (2024), *QuickCurve: revisiting slightly non-planar 3D
    ///   printing*, [doi:10.48550/arXiv.2406.03966](https://doi.org/10.48550/arXiv.2406.03966)
    /// - [Iteratively reweighted least squares](https://en.wikipedia.org/wiki/Iteratively_reweighted_least_squares)
    pub fn new(
        solids: &[(&Solid, Vec3)],
        base: f64,
        layer: f64,
        limits: &LayerLimits,
    ) -> Option<Self> {
        let is_valid = limits.slope > 0.0
            && limits.slope.is_finite()
            && limits.thinnest > 0.0
            && limits.thinnest <= 1.0
            && limits.thickest >= 1.0
            && limits.thickest.is_finite()
            && limits.head_radius >= 0.0
            && limits.head_room > 0.0
            && layer > 0.0;
        if !is_valid {
            return None;
        }
        let ground = Ground::new(solids)?;
        let mut system = System::new(&ground, base, layer, limits.slope);
        let groups = system.groups();
        let room = system.room(limits, 1.0);
        let inside = system.room(limits, INSIDE);
        let mut logarithms = vec![0.0; ground.tops.len()];
        for round in 0..ROOMY {
            system.solve_and_weigh(&mut logarithms, round);
        }
        // If the head has no room, either the low or the high end of a rise can give way. Which one keeps more surfaces
        // depends on the part.
        let has_room = system.has_room(&groups, &logarithms, &room);
        let has_room = has_room.into_iter().all(|has_room| has_room);
        let ends: &[End] = if has_room {
            &[End::Low]
        } else {
            &[End::High, End::Low]
        };
        let mut best: Option<(usize, Vec<f64>, System, End)> = None;
        for &end in ends {
            let (mut system, mut values) = (system.clone(), logarithms.clone());
            system.settle(&mut values, ROOMY, end, [&room, &inside]);
            values = system.clip(&values, &room, end);
            for group in &groups {
                system.scale(group, &mut values);
            }
            system.make_room(&groups, &mut values, &room);
            let followed = system.followed(&values);
            if best.as_ref().is_none_or(|(most, ..)| followed > *most) {
                best = Some((followed, values, system, end));
            }
        }
        let (_, mut logarithms, mut system, end) = best?;
        let is_curved = groups.iter().map(|group| {
            system.is_worth_it(group) && {
                system.place(group, &mut logarithms, limits);
                true
            }
        });
        let is_curved: Vec<bool> = is_curved.collect();
        system.end_at_layers(&groups, &mut logarithms, limits, end, [&room, &inside]);
        let mut factors = vec![f64::NAN; ground.tops.len()];
        for (group, is_curved) in groups.iter().zip(is_curved) {
            for &node in group {
                factors[node] = if is_curved {
                    libm::exp(logarithms[node]).clamp(limits.thinnest, limits.thickest)
                } else {
                    1.0
                };
            }
        }
        fill(&mut factors, ground.columns);
        let mut field = Self {
            first: ground.first,
            step: ground.step,
            columns: ground.columns,
            rows: ground.rows,
            base,
            factors,
            steepest: 0.0,
            followed: 0.0,
        };
        field.steepest = field.steepest_below(&ground);
        field.followed = field.followed_part(&ground, limits.slope);
        let is_flat = field.factors.iter().all(|&factor| factor == 1.0);
        let is_safe = field.steepest <= limits.slope;
        (!is_flat && is_safe).then_some(field)
    }

    /// The largest slope of a layer inside of the material. It is a bound for all places, apart from rounding.
    fn steepest_below(&self, ground: &Ground) -> f64 {
        let slopes = ground.cells(self.base).flat_map(|(cell, cap)| {
            Ground::triangles(self.columns, cell).map(|nodes| {
                let factors = nodes.map(|node| self.factors[node]);
                let least = factors.into_iter().fold(f64::INFINITY, f64::min);
                (cap - self.base) * steepness(factors) / (self.step * least)
            })
        });
        slopes.fold(0.0, f64::max)
    }

    /// The largest slope of a layer where there is material: the tangent of its angle.
    pub fn steepest(&self) -> f64 {
        self.steepest
    }

    /// Which part of the surfaces that look up, have some slope and are not steeper than the limit the layers follow, from 0
    /// to 1. The others are at a height, or have a neighbour, that does not allow it, and keep their steps.
    pub fn followed(&self) -> f64 {
        self.followed
    }

    fn followed_part(&self, ground: &Ground, slope: f64) -> f64 {
        let (mut wanted, mut followed) = (0.0, 0.0);
        for (cell, _) in ground.cells(self.base) {
            for nodes in Ground::triangles(self.columns, cell) {
                let tops = nodes.map(|node| ground.tops[node] - self.base);
                let steep = steepness(tops) / self.step;
                let is_sloped = steep > LEVEL && steep <= slope;
                if !(is_sloped && tops.iter().all(|&top| top > 0.0)) {
                    continue;
                }
                // The heights at which these places are in flat layers are the same if the layers follow the surface.
                let flat = [0, 1, 2].map(|i| tops[i] / self.factors[nodes[i]]);
                wanted += 1.0;
                if steepness(flat) / self.step < EXACT {
                    followed += 1.0;
                }
            }
        }
        if wanted > 0.0 { followed / wanted } else { 1.0 }
    }

    /// The height up to which all layers are flat, in mm.
    pub fn base(&self) -> f64 {
        self.base
    }

    /// The place in steps from the first node, moved to the nearest point of the field.
    fn on_grid(&self, place: Point2) -> [f64; 2] {
        let along = |x: f64, count: usize| (x / self.step).clamp(0.0, (count - 1) as f64);
        let from = place - self.first;
        [along(from.x, self.columns), along(from.y, self.rows)]
    }

    /// The height of the layers at a place, divided by the usual one.
    pub fn factor(&self, place: Point2) -> f64 {
        let [x, y] = self.on_grid(place);
        let column = (x as usize).min(self.columns - 2);
        let row = (y as usize).min(self.rows - 2);
        let (x, y) = (x - column as f64, y - row as f64);
        let cell = row * self.columns + column;
        let [lower, upper] = Ground::triangles(self.columns, cell);
        let ([a, b, c], [first, second]) = if x >= y {
            (lower, [x, y])
        } else {
            (upper, [y, x])
        };
        let [a, b, c] = [a, b, c].map(|node| self.factors[node]);
        a + first * (b - a) + second * (c - b)
    }

    /// Where a point of a flat layer is in the curved one.
    pub fn height(&self, place: Point2, flat: f64) -> f64 {
        if flat <= self.base {
            return flat;
        }
        self.base + self.factor(place) * (flat - self.base)
    }

    /// The height of the flat layer to which a point belongs. It is the inverse of [`height`](Self::height).
    pub fn flat_height(&self, point: Point3) -> f64 {
        if point.z <= self.base {
            return point.z;
        }
        self.base + (point.z - self.base) / self.factor(Point2::new(point.x, point.y))
    }

    /// The parts of a line, from 0 to 1, between which the factor is linear. The ends are part of it.
    fn breaks(&self, line: Line<Point2>) -> Vec<f64> {
        let from = (line.start - self.first) / self.step;
        let along = (line.end - line.start) / self.step;
        let mut breaks = vec![0.0, 1.0];
        let mut cross = |from: f64, along: f64, lowest: f64, highest: f64| {
            let (low, high) = (from.min(from + along), from.max(from + along));
            let mut line = low.ceil().max(lowest);
            while line <= high.min(highest) {
                let share = (line - from) / along;
                if share > 0.0 && share < 1.0 {
                    breaks.push(share);
                }
                line += 1.0;
            }
        };
        let (right, top) = ((self.columns - 1) as f64, (self.rows - 1) as f64);
        cross(from.x, along.x, 0.0, right);
        cross(from.y, along.y, 0.0, top);
        cross(from.x - from.y, along.x - along.y, -top, right);
        breaks.sort_by(f64::total_cmp);
        breaks.dedup();
        breaks
    }

    /// A line of a flat layer in the curved one: its corners in order. The straight lines between them are at
    /// most `tolerance` mm above or below the exact ones, and with a tolerance of zero they are exact. The factor is
    /// linear between two corners too.
    ///
    /// Corners are left out while one straight line passes close enough to all of them. The slopes that such a line may
    /// have are an interval that only gets smaller, so each corner is seen once.
    ///
    /// # References
    ///
    /// - H. Imai and M. Iri (1986), *Computational-geometric methods for polygonal approximations of a curve*,
    ///   [doi:10.1016/S0734-189X(86)80027-5](https://doi.org/10.1016/S0734-189X(86)80027-5)
    pub fn lift(&self, line: Line<Point2>, flat: f64, tolerance: f64) -> Vec<Lifted> {
        let lifted = |share: f64, factor: f64| {
            let place = if share >= 1.0 {
                line.end
            } else {
                line.start + (line.end - line.start) * share
            };
            Lifted {
                point: Point3::new(place.x, place.y, self.base + factor * (flat - self.base)),
                factor,
            }
        };
        if flat <= self.base {
            return [line.start, line.end]
                .map(|place| Lifted {
                    point: Point3::new(place.x, place.y, flat),
                    factor: 1.0,
                })
                .to_vec();
        }
        let allowed = tolerance.max(0.0) / (flat - self.base);
        let breaks = self.breaks(line);
        let known = breaks.iter().map(|&share| {
            let place = lifted(share, 1.0).point;
            (share, self.factor(Point2::new(place.x, place.y)))
        });
        let known: Vec<(f64, f64)> = known.collect();
        let mut result = vec![lifted(known[0].0, known[0].1)];
        let (mut anchor, mut last) = (known[0], known[0]);
        let mut slopes = [f64::NEG_INFINITY, f64::INFINITY];
        for &next in &known[1..] {
            let run = next.0 - anchor.0;
            let slope = (next.1 - anchor.1) / run;
            if !(slopes[0]..=slopes[1]).contains(&slope) {
                result.push(lifted(last.0, last.1));
                (anchor, slopes) = (last, [f64::NEG_INFINITY, f64::INFINITY]);
            }
            let run = next.0 - anchor.0;
            let slope = (next.1 - anchor.1) / run;
            let reach = allowed / run;
            slopes = [slopes[0].max(slope - reach), slopes[1].min(slope + reach)];
            last = next;
        }
        result.push(lifted(last.0, last.1));
        result
    }

    /// The solid in the space where the curved layers are flat. Its sections at a height are what the curved layer
    /// contains.
    ///
    /// A triangle does not stay flat there, so those that bend too much are divided: until the result is at
    /// most `accuracy` mm away from the exact one, measured across the surface. The bound does not come from
    /// samples. With `Z = max(z − b, 0)` and `p = 1/ρ − 1`, a point moves by `Z p`, and the difference between a product and
    /// the plane through its corners is at most a third of the largest product of the changes along a side.
    ///
    /// # References
    ///
    /// - A. H. Barr (1984), *Global and local deformations of solid primitives*,
    ///   [doi:10.1145/800031.808573](https://doi.org/10.1145/800031.808573)
    /// - [Linear interpolation](https://en.wikipedia.org/wiki/Linear_interpolation), with its error
    pub fn flatten(
        &self,
        solid: &Solid,
        offset: Vec3,
        accuracy: f64,
        tolerance: &Tolerance,
    ) -> Result<Flattened, SolidError> {
        /// Halving sides this often makes them a thousand times shorter than a cell.
        const MOST_ROUNDS: usize = 24;
        tolerance.validate()?;
        let mut pieces = Pieces::new(solid);
        for point in &mut pieces.points {
            *point += offset;
        }
        let mut errors: Vec<Option<f64>> = vec![None; pieces.triangles.len()];
        for round in 0..=MOST_ROUNDS {
            let mut middles = BTreeMap::new();
            for (triangle, known) in pieces.triangles.clone().into_iter().zip(&mut errors) {
                let corners = triangle.map(|vertex| pieces.points[vertex as usize]);
                let error = *known.get_or_insert_with(|| self.bend(corners));
                if error <= accuracy || round == MOST_ROUNDS {
                    continue;
                }
                let sides = [0, 1, 2].map(|i| {
                    let j = (i + 1) % 3;
                    ([triangle[i], triangle[j]], corners[i].distance(corners[j]))
                });
                let longest = sides.iter().map(|side| side.1).fold(0.0, f64::max);
                if longest < 100.0 * tolerance.grid {
                    continue;
                }
                for ([a, b], length) in sides {
                    if length > 0.7 * longest {
                        middles.entry([a.min(b), a.max(b)]).or_insert_with(|| {
                            let [p, q] = [a, b].map(|vertex| pieces.points[vertex as usize]);
                            pieces.points.push(p.midpoint(q));
                            pieces.points.len() as u32 - 1
                        });
                    }
                }
            }
            if middles.is_empty() {
                break;
            }
            let before = std::mem::take(&mut errors);
            pieces.divide(&middles, |index, corners| {
                errors.push(before[index].filter(|_| corners == [0, 1, 2]));
            })?;
        }
        for point in &mut pieces.points {
            point.z = self.flat_height(*point);
        }
        let error = errors.into_iter().flatten().fold(0.0, f64::max);
        let assembled = Solid::from_triangles(&pieces.corners(), tolerance)?;
        Ok(Flattened {
            error: error
                + assembled.repairs.error * self.factors.iter().copied().fold(1.0, f64::max),
            solid: assembled.solid,
        })
    }

    /// How far a triangle may be from its place if only its corners are moved to the flat layers, in mm and across its
    /// surface. It is a bound.
    fn bend(&self, corners: [Point3; 3]) -> f64 {
        let heights = corners.map(|corner| corner.z - self.base);
        let highest = heights.into_iter().fold(f64::MIN, f64::max);
        let lowest = heights.into_iter().fold(f64::MAX, f64::min);
        let normal = (corners[1] - corners[0]).cross(corners[2] - corners[0]);
        let Some(normal) = normal.normalized().filter(|_| highest > 0.0) else {
            return 0.0;
        };
        // A wall that is exactly vertical only moves within itself.
        if normal.z == 0.0 {
            return 0.0;
        }
        let flat = corners.map(|p| Point2::new(p.x, p.y));
        let factors = flat.map(|place| self.factor(place));
        // The factor minus the plane through its corners is linear on what triangle and cells have in common, so it is
        // largest at the corners of those.
        let area = (flat[1] - flat[0]).cross(flat[2] - flat[0]);
        let plane = |place: Point2| {
            let second = (place - flat[0]).cross(flat[2] - flat[0]) / area;
            let third = (flat[1] - flat[0]).cross(place - flat[0]) / area;
            factors[0] + second * (factors[1] - factors[0]) + third * (factors[2] - factors[0])
        };
        let mut away = 0.0_f64;
        let mut least = factors.into_iter().fold(f64::INFINITY, f64::min);
        let mut most = factors.into_iter().fold(f64::NEG_INFINITY, f64::max);
        let mut see = |place: Point2, expected: f64| {
            let factor = self.factor(place);
            away = away.max((factor - expected).abs());
            (least, most) = (least.min(factor), most.max(factor));
        };
        for i in 0..3 {
            let j = (i + 1) % 3;
            let line = Line::new(flat[i], flat[j]);
            for share in self.breaks(line) {
                let expected = factors[i] + share * (factors[j] - factors[i]);
                see(line.start + (line.end - line.start) * share, expected);
            }
        }
        for node in self.nodes_in(flat) {
            see(node, plane(node));
        }
        let above = heights.map(|height| height.max(0.0));
        let moves = factors.map(|factor| 1.0 / factor - 1.0);
        let changes = [0, 1, 2].map(|i| {
            let j = (i + 1) % 3;
            ((above[j] - above[i]) * (moves[j] - moves[i])).abs()
        });
        let product = changes.into_iter().fold(0.0, f64::max) / 3.0;
        let spread = most - least;
        // The field is not linear, and neither is `1 / ρ` where it is.
        let field = away / (least * least) + spread * spread / (4.0 * least * least * least);
        let kink = if lowest < 0.0 {
            let strongest = (1.0 / least - 1.0).abs().max((1.0 / most - 1.0).abs());
            strongest * highest * -lowest / (highest - lowest)
        } else {
            0.0
        };
        (product + highest * field + kink) * most.max(1.0) * normal.z.abs()
    }

    /// The nodes inside of a triangle.
    fn nodes_in(&self, flat: [Point2; 3]) -> Vec<Point2> {
        let Some(bounds) = Bounds2::from_points(flat) else {
            return Vec::new();
        };
        let range = |low: f64, high: f64, first: f64, count: usize| {
            let index = |x: f64| ((x - first) / self.step).clamp(-1.0, count as f64);
            let start = index(low).ceil().max(0.0) as usize;
            start
                ..((index(high).floor() + 1.0).max(0.0) as usize)
                    .min(count)
                    .max(start)
        };
        let (min, max) = (bounds.min(), bounds.max());
        let mut nodes = Vec::new();
        for row in range(min.y, max.y, self.first.y, self.rows) {
            for column in range(min.x, max.x, self.first.x, self.columns) {
                let node = self.first + Vec2::new(column as f64, row as f64) * self.step;
                let level = flat.map(|p| Point3::new(p.x, p.y, 0.0));
                if height_on(level, node).is_some() {
                    nodes.push(node);
                }
            }
        }
        nodes
    }
}

/// The linear equations for the logarithms of the factors.
#[derive(Clone)]
struct System<'a> {
    ground: &'a Ground,
    base: f64,
    layer: f64,
    slope: f64,
    /// The triangles of the cells with material: their nodes, the largest gradient per step, and their weight. Those that
    /// follow a surface come with the changes to have along both sides.
    triangles: Vec<Triangle>,
    is_used: Vec<bool>,
    /// Values that nodes should have, so that a surface is where a layer ends.
    ends: Vec<Option<f64>>,
}

/// Which end of a rise gives way if there is no room for the head.
#[derive(Debug, Clone, Copy, PartialEq)]
enum End {
    Low,
    High,
}

/// How much the logarithm of the factor may change within the radius of the head.
struct Room {
    /// From each node to a higher one.
    from: Vec<f64>,
    /// To each node from a lower one.
    to: Vec<f64>,
    /// How far the material reaches above the base at each node, in mm.
    heights: Vec<f64>,
    /// The radius in steps.
    reach: usize,
}

#[derive(Clone)]
struct Triangle {
    nodes: [usize; 3],
    limit: f64,
    /// How much the changes of the surface count. Zero if there is none to follow.
    weight: f64,
    changes: [f64; 2],
    /// How much it counts that there is no change, so that the layers are not too steep.
    calm: f64,
    /// How large its surface is, compared with the largest one.
    importance: f64,
    /// The slope of the surface that it follows.
    follows: Option<f64>,
    /// How far the material reaches above the base, in mm.
    height: f64,
    /// The changes for which there is room below the head, if the surface needs more.
    reduced: Option<[f64; 2]>,
}

impl Triangle {
    /// The weight in the equations, and the changes to have.
    fn equation(&self) -> (f64, [f64; 2]) {
        let (weight, changes) = match self.reduced {
            Some(changes) => (1.0, changes),
            None => (self.weight, self.changes),
        };
        let sum = weight + self.calm;
        (sum, changes.map(|change| change * weight / sum))
    }

    /// How wrong the slope of the layer at the surface is.
    fn error(&self, values: &[f64], step: f64) -> f64 {
        let [a, b, c] = self.nodes.map(|node| values[node]);
        let wrong = [b - a - self.changes[0], c - b - self.changes[1]];
        (wrong[0] * wrong[0] + wrong[1] * wrong[1]).sqrt() * self.height / step
    }
}

impl<'a> System<'a> {
    fn new(ground: &'a Ground, base: f64, layer: f64, slope: f64) -> Self {
        let mut is_used = vec![false; ground.tops.len()];
        let mut triangles = Vec::new();
        for (cell, cap) in ground.cells(base) {
            for nodes in Ground::triangles(ground.columns, cell) {
                for node in nodes {
                    is_used[node] = true;
                }
                let tops = nodes.map(|node| ground.tops[node] - base);
                let steep = steepness(tops) / ground.step;
                // Nothing else is above the surface, and the logarithm makes sense.
                let is_whole = tops.iter().all(|&top| top >= layer);
                let highest = tops.into_iter().fold(f64::MIN, f64::max);
                let is_seen = cap - base <= highest + slope * ground.step;
                let is_whole = is_whole && is_seen;
                let changes = if is_whole {
                    [0, 1].map(|i| libm::log(tops[i + 1] / tops[i]))
                } else {
                    [0.0; 2]
                };
                let limit = slope * ground.step / (cap - base);
                let gradient = (changes[0] * changes[0] + changes[1] * changes[1]).sqrt();
                let follows = (is_whole && gradient <= USABLE * limit).then_some(steep);
                triangles.push(Triangle {
                    nodes,
                    limit,
                    weight: if follows.is_some() { 1.0 } else { 0.0 },
                    calm: FREE,
                    importance: 1.0,
                    changes: if follows.is_some() { changes } else { [0.0; 2] },
                    follows,
                    height: cap - base,
                    reduced: None,
                });
            }
        }
        let mut system = Self {
            ground,
            base,
            layer,
            slope,
            triangles,
            ends: vec![None; is_used.len()],
            is_used,
        };
        system.compare_surfaces();
        system
    }

    /// Gives large surfaces more weight than small ones, so that a small one gives way as a whole, and no crack goes through a
    /// large one.
    fn compare_surfaces(&mut self) {
        /// The least that a surface counts.
        const LEAST: f64 = 0.01;
        let surfaces = self.surfaces(|triangle| triangle.follows.is_some());
        let largest = surfaces.iter().map(Vec::len).max().unwrap_or(1) as f64;
        let mut importance = vec![LEAST; self.is_used.len()];
        for surface in surfaces {
            let share = (surface.len() as f64 / largest).max(LEAST);
            for node in surface {
                importance[node] = share;
            }
        }
        for triangle in &mut self.triangles {
            if triangle.follows.is_some() {
                triangle.importance = importance[triangle.nodes[1]];
                triangle.weight = triangle.importance;
            }
        }
    }

    /// The nodes that belong together.
    ///
    /// # References
    ///
    /// - [Breadth-first search](https://en.wikipedia.org/wiki/Breadth-first_search)
    fn groups(&self) -> Vec<Vec<usize>> {
        let columns = self.ground.columns;
        let mut is_seen: Vec<bool> = self.is_used.iter().map(|used| !used).collect();
        let mut groups = Vec::new();
        for start in 0..is_seen.len() {
            if std::mem::replace(&mut is_seen[start], true) {
                continue;
            }
            let mut group = Vec::new();
            let mut open = VecDeque::from([start]);
            while let Some(node) = open.pop_front() {
                group.push(node);
                // There is an empty cell around everything, so no neighbour is in another row.
                for next in [
                    node.wrapping_sub(columns),
                    node - 1,
                    node + 1,
                    node + columns,
                ] {
                    if is_seen.get(next) == Some(&false) {
                        is_seen[next] = true;
                        open.push_back(next);
                    }
                }
            }
            group.sort_unstable();
            groups.push(group);
        }
        groups
    }

    /// Solves the equations, starting with what is known.
    ///
    /// # References
    ///
    /// - M. R. Hestenes and E. Stiefel (1952), *Methods of conjugate gradients for solving linear systems*,
    ///   [doi:10.6028/jres.049.044](https://doi.org/10.6028/jres.049.044)
    /// - J. A. Meijerink and H. A. van der Vorst (1977), *An iterative solution method for linear systems of which the
    ///   coefficient matrix is a symmetric M-matrix*,
    ///   [doi:10.1090/S0025-5718-1977-0438681-4](https://doi.org/10.1090/S0025-5718-1977-0438681-4)
    fn solve(&self, values: &mut [f64]) {
        /// Far more than are ever needed.
        const MOST: usize = 600;
        const ACCURACY: f64 = 1e-7;
        let (columns, count) = (self.ground.columns, values.len());
        // The weights of the sides to the right and upwards, and the sums.
        let (mut right, mut up) = (vec![0.0; count], vec![0.0; count]);
        let mut middle: Vec<f64> = self
            .is_used
            .iter()
            .map(|&u| if u { USUAL } else { 0.0 })
            .collect();
        let mut wanted = vec![0.0; count];
        for triangle in &self.triangles {
            let (weight, changes) = triangle.equation();
            for side in 0..2 {
                let [from, to] = [triangle.nodes[side], triangle.nodes[side + 1]];
                let sides = if to == from + 1 { &mut right } else { &mut up };
                sides[from] += weight;
                middle[from] += weight;
                middle[to] += weight;
                wanted[from] -= weight * changes[side];
                wanted[to] += weight * changes[side];
            }
        }
        for (node, end) in self.ends.iter().enumerate() {
            if let Some(end) = end {
                middle[node] += AT_END;
                wanted[node] += AT_END * end;
            }
        }
        let used: Vec<usize> = (0..count).filter(|&node| self.is_used[node]).collect();
        // An incomplete factorization that keeps the sums of the rows almost.
        let mut scales = vec![0.0; count];
        for &node in &used {
            let (left, below) = (node - 1, node - columns);
            let (a, b) = (right[left] * scales[left], up[below] * scales[below]);
            let lost = a * up[left] * scales[left] + b * right[below] * scales[below];
            let rest = middle[node] - a * a - b * b - 0.97 * lost;
            let rest = if rest < 0.25 * middle[node] {
                middle[node]
            } else {
                rest
            };
            scales[node] = 1.0 / rest.sqrt();
        }
        let apply = |x: &[f64], result: &mut [f64]| {
            for &node in &used {
                result[node] = middle[node] * x[node]
                    - right[node - 1] * x[node - 1]
                    - right[node] * x[node + 1]
                    - up[node - columns] * x[node - columns]
                    - up[node] * x[node + columns];
            }
        };
        let precondition = |rest: &[f64], result: &mut [f64]| {
            for &node in &used {
                let (left, below) = (node - 1, node - columns);
                let sum = rest[node]
                    + right[left] * scales[left] * result[left]
                    + up[below] * scales[below] * result[below];
                result[node] = sum * scales[node];
            }
            for &node in used.iter().rev() {
                let sum = result[node]
                    + right[node] * scales[node] * result[node + 1]
                    + up[node] * scales[node] * result[node + columns];
                result[node] = sum * scales[node];
            }
        };
        let dot = |a: &[f64], b: &[f64]| used.iter().map(|&node| a[node] * b[node]).sum::<f64>();
        let (mut product, mut better) = (vec![0.0; count], vec![0.0; count]);
        apply(values, &mut product);
        let mut rest: Vec<f64> = wanted.iter().zip(&product).map(|(b, p)| b - p).collect();
        precondition(&rest, &mut better);
        let mut direction = better.clone();
        let mut size = dot(&rest, &better);
        let mut start = vec![0.0; count];
        precondition(&wanted, &mut start);
        let enough = ACCURACY * ACCURACY * dot(&wanted, &start);
        for _ in 0..MOST {
            if size <= enough {
                break;
            }
            apply(&direction, &mut product);
            let length = size / dot(&direction, &product);
            for &node in &used {
                values[node] += length * direction[node];
                rest[node] -= length * product[node];
            }
            precondition(&rest, &mut better);
            let next = dot(&rest, &better);
            let share = next / std::mem::replace(&mut size, next);
            for &node in &used {
                direction[node] = better[node] + share * direction[node];
            }
        }
    }

    fn steepness(triangle: &Triangle, values: &[f64]) -> f64 {
        steepness(triangle.nodes.map(|node| values[node]))
    }

    /// Solves the equations and calculates the weights of the next round. Returns whether no layer is too steep.
    ///
    /// Not all surfaces can be followed at once: the level end of a chimney stands in a roof with a slope. With least squares
    /// all of them would be a little wrong. Therefore a surface counts less, the more its layers are wrong, so that a small
    /// one gives way completely and a large one is followed exactly.
    ///
    /// # References
    ///
    /// - M. J. Black and A. Rangarajan (1996), *On the unification of line processes, outlier rejection, and robust statistics
    ///   with applications in early vision*, [doi:10.1007/BF00131148](https://doi.org/10.1007/BF00131148), with the function of
    ///   Geman and McClure
    /// - P. W. Holland and R. E. Welsch (1977), *Robust regression using iteratively reweighted least-squares*,
    ///   [doi:10.1080/03610927708827533](https://doi.org/10.1080/03610927708827533)
    fn solve_and_weigh(&mut self, values: &mut [f64], round: usize) -> bool {
        self.solve(values);
        // At first everything counts, and then less and less of what is wrong. Small surfaces give way first, so that
        // they are gone before anything is decided about a large one.
        let scale = 0.5 * libm::pow(0.75, round as f64);
        let mut is_kept = true;
        for triangle in &mut self.triangles {
            if triangle.follows.is_some() && round < DECIDED {
                let scale = (scale * triangle.importance).max(EXACT / 4.0);
                let error = triangle.error(values, self.ground.step) / scale;
                let doubt = 1.0 + error * error;
                triangle.weight = triangle.importance / (doubt * doubt);
            }
            let excess = Self::steepness(triangle, values) / triangle.limit;
            // Beyond the limit rather than at it, or it would only come closer in smaller and smaller steps.
            let share = excess / (0.9 * USABLE);
            if excess > USABLE {
                let more = if round < DECIDED { 1.0 } else { 3.0 };
                triangle.calm *= (share * share).min(100.0) * more;
                is_kept = false;
            } else if round < DECIDED {
                // What is no longer too steep must not hold a surface back, or a ring around a chimney stays level and bends the
                // roof.
                triangle.calm = (triangle.calm * (share * share).max(0.1)).max(FREE);
            }
        }
        is_kept
    }

    /// Solves the equations again and again, until the layers are neither too steep nor rise into the head.
    fn settle(&mut self, values: &mut [f64], first: usize, end: End, rooms: [&Room; 2]) {
        for round in first..ROUNDS {
            let is_kept = self.solve_and_weigh(values, round);
            let has_room = !self.yield_to_head(values, rooms, end);
            if is_kept && has_room && round >= DECIDED {
                break;
            }
        }
    }

    /// The number of triangles whose surfaces the layers follow.
    fn followed(&self, values: &[f64]) -> usize {
        let followed = self.triangles.iter().filter(|triangle| {
            triangle.follows.is_some_and(|slope| slope > LEVEL)
                && triangle.error(values, self.ground.step) < EXACT
        });
        followed.count()
    }

    fn triangles_of<'b>(&'b self, group: &'b [usize]) -> impl Iterator<Item = &'b Triangle> {
        let is_in = |triangle: &&Triangle| group.binary_search(&triangle.nodes[0]).is_ok();
        self.triangles.iter().filter(is_in)
    }

    /// Whether the surfaces that are neither level nor too steep are large enough.
    fn is_worth_it(&self, group: &[usize]) -> bool {
        let sloped = self.triangles_of(group).filter(|triangle| {
            triangle
                .follows
                .is_some_and(|slope| slope > LEVEL * self.slope.min(1.0))
        });
        sloped.count() as f64 * self.ground.step * self.ground.step / 2.0 >= WORTH
    }

    /// The slope of the layers at a triangle, divided by the largest one. It is a bound.
    fn excess(&self, triangle: &Triangle, values: &[f64]) -> f64 {
        let [a, b, c] = triangle.nodes.map(|node| values[node]);
        let spread = a.max(b).max(c) - a.min(b).min(c);
        // On a triangle the factor is not an exponential function, but at most this much steeper.
        Self::steepness(triangle, values) * libm::exp(spread) / triangle.limit
    }

    /// Makes all changes smaller, so that no layer of a group is too steep.
    fn scale(&self, group: &[usize], values: &mut [f64]) {
        let steepest = self
            .triangles_of(group)
            .map(|triangle| self.excess(triangle, values));
        let excess = steepest.fold(1.0, f64::max) * (1.0 + 1e-9);
        if excess > 1.0 + 1e-9 {
            for &node in group {
                values[node] /= excess;
            }
        }
    }

    /// How much the logarithm of the factor may rise from each node to any place within the radius of the head, and how much
    /// it may rise to each node, if a share of the room is used.
    ///
    /// Where it rises by `d`, the layer at the height `h` above the base rises by `h (exp(d) − 1)`. There is only something
    /// to touch if the layer exists at both places: up to the height `H` of the material at the low one, and up to
    /// `H'` at the high one, where the layer is at `h exp(d)`. So the largest rise is the smaller one of `H (exp(d) − 1)` and
    /// `H' (1 − exp(−d))`, and there is room `r` for it if `d ≤ ln(1 + r / H)` or `d ≤ −ln(1 − r / H')`.
    fn room(&self, limits: &LayerLimits, share: f64) -> Room {
        let mut heights = vec![0.0_f64; self.is_used.len()];
        for triangle in &self.triangles {
            for node in triangle.nodes {
                heights[node] = heights[node].max(triangle.height);
            }
        }
        let room = share * limits.head_room;
        let from = heights.iter().map(|&height| libm::log(1.0 + room / height));
        let to = heights.iter().map(|&height| {
            if height > room {
                -libm::log(1.0 - room / height)
            } else {
                f64::INFINITY
            }
        });
        Room {
            from: from.collect(),
            to: to.collect(),
            heights,
            reach: (limits.head_radius / self.ground.step).ceil() as usize + 1,
        }
    }

    /// Moves one end of each rise that is too large for the head until there is room, and leaves all other values as they
    /// are.
    ///
    /// The largest value around each node comes from two passes over the lines, and its time does not depend on the
    /// radius.
    ///
    /// # References
    ///
    /// - M. van Herk (1992), *A fast algorithm for local minimum and maximum filters on rectangular and octagonal
    ///   kernels*, [doi:10.1016/0167-8655(92)90069-C](https://doi.org/10.1016/0167-8655(92)90069-C)
    fn clip(&self, values: &[f64], room: &Room, end: End) -> Vec<f64> {
        /// A place that moved may be in the way of others; this ends soon.
        const MOST: usize = 8;
        // Upside down, the high end is the low one, and the two bounds change places.
        let (sign, near, far) = match end {
            End::Low => (1.0, &room.from, &room.to),
            End::High => (-1.0, &room.to, &room.from),
        };
        // For each other place one of the two bounds is enough: the far one is larger for low places, and the near one for tall
        // ones. Any border between them is right, and the best one is close to the exact answer.
        let tallest = room.heights.iter().copied().fold(0.0, f64::max);
        let borders = [0.0, 0.25, 0.5, 0.75, 1.0].map(|share| share * tallest);
        let mut clipped: Vec<f64> = values.iter().map(|value| sign * value).collect();
        for _ in 0..MOST {
            let mut changed = false;
            let mut least = vec![f64::INFINITY; clipped.len()];
            for border in borders {
                let is_tall = |node: usize| room.heights[node] > border;
                let tall = self.highest(room.reach, |node| {
                    if is_tall(node) {
                        clipped[node]
                    } else {
                        f64::NEG_INFINITY
                    }
                });
                let low = self.highest(room.reach, |node| {
                    if is_tall(node) {
                        f64::NEG_INFINITY
                    } else {
                        clipped[node] - far[node]
                    }
                });
                for (node, least) in least.iter_mut().enumerate() {
                    *least = least.min((tall[node] - near[node]).max(low[node]));
                }
            }
            for node in (0..clipped.len()).filter(|&node| self.is_used[node]) {
                if clipped[node] < least[node] {
                    changed |= clipped[node] < least[node] - 1e-9;
                    clipped[node] = least[node];
                }
            }
            if !changed {
                break;
            }
        }
        clipped.iter().map(|value| sign * value).collect()
    }

    /// The largest value in a square around each node.
    fn highest(&self, reach: usize, value: impl Fn(usize) -> f64) -> Vec<f64> {
        let columns = self.ground.columns;
        let used = self.is_used.iter().enumerate();
        let mut highest: Vec<f64> = used
            .map(|(node, &used)| if used { value(node) } else { f64::NEG_INFINITY })
            .collect();
        for row in highest.chunks_mut(columns) {
            spread(row, reach);
        }
        let mut line = vec![0.0; self.ground.rows];
        for column in 0..columns {
            for (row, value) in line.iter_mut().enumerate() {
                *value = highest[row * columns + column];
            }
            spread(&mut line, reach);
            for (row, value) in line.iter().enumerate() {
                highest[row * columns + column] = *value;
            }
        }
        highest
    }

    /// Where the layers rise too much into the head, the equations get the changes for which there is room.
    /// Returns whether there is such a place.
    fn yield_to_head(&mut self, values: &[f64], [room, inside]: [&Room; 2], end: End) -> bool {
        /// A difference that does not matter: 0.001 mm at a height of 100 mm.
        const SAME: f64 = 1e-5;
        let is_same = |clipped: &[f64], node: usize| (clipped[node] - values[node]).abs() <= SAME;
        let clipped = self.clip(values, room, end);
        if (0..values.len()).all(|node| is_same(&clipped, node)) {
            return false;
        }
        let clipped = self.clip(values, inside, end);
        for triangle in &mut self.triangles {
            if triangle.nodes.iter().all(|&node| is_same(&clipped, node)) {
                continue;
            }
            let [a, b, c] = triangle.nodes.map(|node| clipped[node]);
            let steep = steepness([a, b, c]) / (0.9 * USABLE * triangle.limit);
            triangle.reduced = Some([b - a, c - b].map(|change| change / steep.max(1.0)));
        }
        true
    }

    /// Whether no layer rises into the head beside the nozzle, for each group.
    fn has_room(&self, groups: &[Vec<usize>], values: &[f64], room: &Room) -> Vec<bool> {
        let clipped = [End::Low, End::High].map(|end| self.clip(values, room, end));
        let is_kept = |group: &Vec<usize>, clipped: &[f64]| {
            let mut nodes = group.iter();
            nodes.all(|&node| (clipped[node] - values[node]).abs() <= 1e-9)
        };
        let groups = groups.iter();
        groups
            .map(|group| clipped.iter().any(|clipped| is_kept(group, clipped)))
            .collect()
    }

    /// Makes all changes of a group smaller, so that none of its layers rises into the head beside the nozzle. Usually there
    /// is nothing left to do.
    ///
    /// # References
    ///
    /// - [Bisection method](https://en.wikipedia.org/wiki/Bisection_method)
    fn make_room(&self, groups: &[Vec<usize>], values: &mut [f64], room: &Room) {
        const HALVINGS: usize = 12;
        let has_room = self.has_room(groups, values, room);
        if has_room.iter().all(|&has_room| has_room) {
            return;
        }
        // Without any changes there is always room.
        let mut shares: Vec<[f64; 2]> = has_room
            .iter()
            .map(|&has_room| if has_room { [1.0; 2] } else { [0.0, 1.0] })
            .collect();
        let scaled = |share: &dyn Fn(usize) -> f64| {
            let mut scaled = values.to_vec();
            for (index, group) in groups.iter().enumerate() {
                for &node in group {
                    scaled[node] *= share(index);
                }
            }
            scaled
        };
        for _ in 0..HALVINGS {
            let middle = |index: usize| (shares[index][0] + shares[index][1]) / 2.0;
            let has_room = self.has_room(groups, &scaled(&middle), room);
            for (share, has_room) in shares.iter_mut().zip(has_room) {
                share[usize::from(!has_room)] = (share[0] + share[1]) / 2.0;
            }
        }
        let smaller = scaled(&|index| shares[index][0]);
        values.copy_from_slice(&smaller);
    }

    /// Adds a number to all values of a group: the one with which the layers are as thick as usual in the
    /// middle, as much as possible is within the limits, and most of the surfaces are at the end of a layer.
    fn place(&self, group: &[usize], values: &mut [f64], limits: &LayerLimits) {
        /// How far from the end of a layer a surface still counts, in layers.
        const NEAR: f64 = 0.1;
        const CANDIDATES: usize = 64;
        let sloped = self
            .triangles_of(group)
            .filter(|triangle| triangle.follows.is_some());
        let mut followed: Vec<(f64, f64)> = sloped
            .map(|triangle| {
                let node = triangle.nodes[1];
                (values[node], self.ground.tops[node] - self.base)
            })
            .collect();
        followed.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let Some(&(usual, _)) = followed.get(followed.len() / 2) else {
            return;
        };
        let (low, high) = (libm::log(limits.thinnest), libm::log(limits.thickest));
        // The window with the most surfaces, and of those the one closest to the usual height.
        let mut best = (0, f64::INFINITY, -usual);
        let mut end = 0;
        for (start, &(first, _)) in followed.iter().enumerate() {
            while followed
                .get(end)
                .is_some_and(|next| next.0 <= first + (high - low))
            {
                end += 1;
            }
            let last = followed[end - 1].0;
            let shift = (-usual).clamp(low - first, high - last);
            let candidate = (end - start, (shift + usual).abs(), shift);
            if candidate.0 > best.0 || (candidate.0 == best.0 && candidate.1 < best.1) {
                best = candidate;
            }
        }
        let shift = best.2;
        let every = followed.len().div_ceil(CANDIDATES);
        let layers = |shift: f64, &(value, top): &(f64, f64)| {
            top / (libm::exp(value + shift).clamp(limits.thinnest, limits.thickest) * self.layer)
        };
        let mut finest = (0, f64::INFINITY, shift);
        for surface in followed.iter().step_by(every) {
            let count = layers(shift, surface);
            let candidate = shift + libm::log(count / count.round().max(1.0));
            let near = followed.iter().step_by(every).filter(|surface| {
                let count = layers(candidate, surface);
                (count - count.round()).abs() < NEAR
            });
            let found = (near.count(), (candidate - shift).abs(), candidate);
            if found.0 > finest.0 || (found.0 == finest.0 && found.1 < finest.1) {
                finest = found;
            }
        }
        for &node in group {
            values[node] += finest.2;
        }
    }

    /// The nodes of each surface made of the triangles that `is_part` accepts.
    fn surfaces(&self, is_part: impl Fn(&Triangle) -> bool) -> Vec<Vec<usize>> {
        let count = self.is_used.len();
        let nodes = self.triangles.iter().filter(|triangle| is_part(triangle));
        let mut neighbours = vec![Vec::new(); count];
        for [a, b, c] in nodes.map(|triangle| triangle.nodes) {
            for (from, to) in [(a, b), (b, a), (b, c), (c, b)] {
                neighbours[from].push(to);
            }
        }
        let mut is_seen = vec![false; count];
        let mut surfaces = Vec::new();
        for start in 0..count {
            if neighbours[start].is_empty() || std::mem::replace(&mut is_seen[start], true) {
                continue;
            }
            let (mut surface, mut next) = (vec![start], 0);
            while let Some(&node) = surface.get(next) {
                next += 1;
                for &neighbour in &neighbours[node] {
                    if !std::mem::replace(&mut is_seen[neighbour], true) {
                        surface.push(neighbour);
                    }
                }
            }
            surfaces.push(surface);
        }
        surfaces
    }

    /// Moves each surface to the end of a layer, as far as the limits allow it. One number for the whole part can only do
    /// this for one of them, and a surface in the middle of a layer belongs to it at some places and not at others.
    fn end_at_layers(
        &mut self,
        groups: &[Vec<usize>],
        values: &mut Vec<f64>,
        limits: &LayerLimits,
        end: End,
        rooms: [&Room; 2],
    ) {
        let (thinnest, thickest) = (libm::log(limits.thinnest), libm::log(limits.thickest));
        let step = self.ground.step;
        let is_followed = |triangle: &Triangle| {
            triangle.follows.is_some() && triangle.error(values, step) < EXACT
        };
        for surface in self.surfaces(is_followed) {
            if (surface.len() as f64) * step * step < WORTH {
                continue;
            }
            let count = |&node: &usize| {
                (self.ground.tops[node] - self.base) / (libm::exp(values[node]) * self.layer)
            };
            let mut counts: Vec<f64> = surface.iter().map(count).collect();
            counts.sort_by(f64::total_cmp);
            let count = counts[counts.len() / 2];
            let own = || surface.iter().map(|&node| values[node]);
            let highest = own().fold(f64::NEG_INFINITY, f64::max);
            let lowest = own().fold(f64::INFINITY, f64::min);
            // Below the first number some layers would be too thick, and above the second one too thin.
            let least = (count * libm::exp(highest - thickest) - 1e-6).ceil();
            let most = (count * libm::exp(lowest - thinnest) + 1e-6).floor();
            let wanted = count.round().min(most).max(least).max(1.0);
            let shift = libm::log(count / wanted);
            for node in surface {
                self.ends[node] = Some(values[node] + shift);
            }
        }
        let mut moved = values.clone();
        self.settle(&mut moved, AGAIN, end, rooms);
        let mut has_room = self.has_room(groups, &moved, rooms[0]).into_iter();
        let mut triangles = self.triangles.iter();
        let is_allowed = has_room.all(|has_room| has_room)
            && triangles.all(|triangle| self.excess(triangle, &moved) <= 1.0);
        if is_allowed {
            *values = moved;
        }
    }
}

/// Replaces each value by the largest one of those at most `reach` away.
fn spread(line: &mut [f64], reach: usize) {
    let width = 2 * reach + 1;
    let count = line.len();
    let at = |index: usize| {
        index
            .checked_sub(reach)
            .and_then(|index| line.get(index))
            .copied()
    };
    let padded: Vec<f64> = (0..count + 2 * reach)
        .map(|index| at(index).unwrap_or(f64::NEG_INFINITY))
        .collect();
    let (mut before, mut after) = (padded.clone(), padded);
    for index in 1..before.len() {
        if !index.is_multiple_of(width) {
            before[index] = before[index].max(before[index - 1]);
        }
    }
    for index in (0..after.len() - 1).rev() {
        if !(index + 1).is_multiple_of(width) {
            after[index] = after[index].max(after[index + 1]);
        }
    }
    for (index, value) in line.iter_mut().enumerate() {
        *value = after[index].max(before[index + 2 * reach]);
    }
}

/// Gives a number to the nodes that have none: averages of those around them. They are at first
/// made on coarser grids, so that large gaps become smooth too.
///
/// # References
///
/// - S. J. Gortler et al. (1996), *The lumigraph*,
///   [doi:10.1145/237170.237200](https://doi.org/10.1145/237170.237200)
fn fill(values: &mut [f64], columns: usize) {
    let rows = values.len() / columns;
    if values.iter().all(|value| !value.is_nan()) {
        return;
    }
    if columns.max(rows) <= 1 {
        values.fill(1.0);
        return;
    }
    let (wide, high) = (columns.div_ceil(2), rows.div_ceil(2));
    let mut sums = vec![(0.0, 0.0); wide * high];
    for (index, value) in values
        .iter()
        .enumerate()
        .filter(|(_, value)| !value.is_nan())
    {
        let sum = &mut sums[index / columns / 2 * wide + index % columns / 2];
        *sum = (sum.0 + value, sum.1 + 1.0);
    }
    // Zero divided by zero is no number.
    let mut coarse: Vec<f64> = sums.iter().map(|(sum, count)| sum / count).collect();
    fill(&mut coarse, wide);
    for (index, value) in values
        .iter_mut()
        .enumerate()
        .filter(|(_, value)| value.is_nan())
    {
        let along = |index: usize, count: usize| {
            let at = (index as f64 / 2.0 - 0.25).clamp(0.0, (count - 1) as f64);
            let low = at as usize;
            (low, (low + 1).min(count - 1), at - low as f64)
        };
        let (left, right, x) = along(index % columns, wide);
        let (below, above, y) = along(index / columns, high);
        let row =
            |row: usize| (1.0 - x) * coarse[row * wide + left] + x * coarse[row * wide + right];
        *value = (1.0 - y) * row(below) + y * row(above);
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const LIMITS: LayerLimits = LayerLimits {
        slope: 0.4,
        thinnest: 0.5,
        thickest: 1.5,
        head_radius: 20.0,
        head_room: 5.0,
    };

    /// A block of 30 mm × 24 mm whose top has the height `top`.
    fn block(top: impl Fn(f64, f64) -> f64) -> Solid {
        let (columns, rows, step) = (30, 24, 1.0);
        let at = |x: i32, y: i32| Point3::new(f64::from(x) * step, f64::from(y) * step, 0.0);
        let up = |p: Point3| Point3::new(p.x, p.y, top(p.x, p.y));
        let mut triangles = Vec::new();
        for x in 0..columns {
            for y in 0..rows {
                let [a, b, c, d] = [at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)];
                triangles.extend([[a, c, b], [a, d, c]]);
                triangles.extend([[up(a), up(b), up(c)], [up(a), up(c), up(d)]]);
            }
        }
        let mut wall = |a: Point3, b: Point3| {
            triangles.extend([[a, b, up(b)], [a, up(b), up(a)]]);
        };
        for x in 0..columns {
            wall(at(x, 0), at(x + 1, 0));
            wall(at(x + 1, rows), at(x, rows));
        }
        for y in 0..rows {
            wall(at(columns, y), at(columns, y + 1));
            wall(at(0, y + 1), at(0, y));
        }
        let solid = Solid::from_triangles(&triangles, &Tolerance::default())
            .unwrap()
            .solid;
        assert!(solid.is_closed());
        solid
    }

    fn dome(x: f64, y: f64) -> f64 {
        9.0 - ((x - 15.0) * (x - 15.0) + (y - 12.0) * (y - 12.0)) / 80.0
    }

    fn field(solid: &Solid) -> Option<LayerField> {
        LayerField::new(&[(solid, Vec3::ZERO)], 0.2, 0.2, &LIMITS)
    }

    #[test]
    fn level_parts_keep_flat_layers() {
        assert_eq!(field(&block(|_, _| 8.0)), None);
        // One part has two levels.
        assert_eq!(field(&block(|x, _| if x < 15.0 { 8.0 } else { 3.0 })), None);
        // Flat layers print steep surfaces well.
        assert_eq!(field(&block(|x, _| 2.0 + x)), None);
    }

    /// After the part is flattened, its top is level and at the end of a layer.
    #[test]
    fn layers_follow_the_top() {
        let field = field(&block(dome)).unwrap();
        for (x, y) in [
            (15.0, 12.0),
            (5.0, 5.0),
            (25.0, 20.0),
            (15.0, 3.0),
            (28.0, 12.0),
        ] {
            let count = (field.flat_height(Point3::new(x, y, dome(x, y))) - 0.2) / 0.2;
            assert!((count - count.round()).abs() < 0.12, "{x} {y}: {count}");
            let top = (field.flat_height(Point3::new(15.0, 12.0, 9.0)) - 0.2) / 0.2;
            assert!(
                (count - top).abs() < 0.15,
                "{x} {y}: {count}, but {top} in the middle"
            );
        }
    }

    #[test]
    fn the_flat_solid_has_a_level_top() {
        let solid = block(dome);
        let field = field(&solid).unwrap();
        let flat = field
            .flatten(&solid, Vec3::ZERO, 0.01, &Tolerance::default())
            .unwrap();
        assert!(flat.error <= 0.0101, "{}", flat.error);
        assert!(flat.solid.is_closed());
        let mut surface =
            HeightField::from_heights(Point2::new(0.7, 0.7), 0.5, 57, vec![0.0; 57 * 45]).unwrap();
        surface.cover(&flat.solid, Vec3::ZERO);
        let heights = surface.heights();
        // Farther from the middle it is steeper than the limit.
        let near = heights.iter().enumerate().filter(|(index, _)| {
            let place = surface.place(index % 57, index / 57);
            place.distance(Point2::new(15.0, 12.0)) < 13.0
        });
        let [lowest, highest] = near.fold([f32::MAX, f32::MIN], |[low, high], (_, &height)| {
            [low.min(height), high.max(height)]
        });
        assert!(highest - lowest < 0.05, "from {lowest} to {highest}");
    }

    #[test]
    fn two_parts_have_their_own_layers() {
        let (round, level) = (block(dome), block(|_, _| 5.0));
        let solids = [(&round, Vec3::ZERO), (&level, Vec3::new(50.0, 0.0, 0.0))];
        let field = LayerField::new(&solids, 0.2, 0.2, &LIMITS).unwrap();
        assert_eq!(field.factor(Point2::new(65.0, 12.0)), 1.0);
        assert_ne!(
            field.factor(Point2::new(2.0, 2.0)),
            field.factor(Point2::new(15.0, 12.0))
        );
    }

    #[test]
    fn the_largest_value_nearby_is_found() {
        let line: Vec<f64> = (0..40).map(|i| f64::from(i * 7919 % 41)).collect();
        for reach in [0, 1, 3, 15, 60] {
            let mut spreaded = line.clone();
            spread(&mut spreaded, reach);
            for (index, value) in spreaded.iter().enumerate() {
                let near = &line[index.saturating_sub(reach)..(index + reach + 1).min(line.len())];
                assert_eq!(*value, near.iter().copied().fold(0.0, f64::max));
            }
        }
    }

    /// A boat: a roof with a little slope and a chimney, a level deck behind it and a bow in front that rises more than there is
    /// room for below the head. The bow and the chimney must not take the smooth roof away.
    #[test]
    fn a_large_roof_is_followed_beside_what_gives_way() {
        let top = |x: f64, y: f64| {
            if (9.0..=11.0).contains(&x) && (11.0..=13.0).contains(&y) {
                40.0
            } else if x < 6.0 {
                8.0
            } else if x < 21.0 {
                30.0 + 0.1 * x
            } else {
                12.0 + 0.6 * (x - 21.0)
            }
        };
        let limits = LayerLimits {
            slope: 0.7,
            thinnest: 0.125,
            thickest: 1.0,
            head_radius: 30.0,
            head_room: 3.0,
        };
        let solid = block(top);
        let field = LayerField::new(&[(&solid, Vec3::ZERO)], 0.2, 0.4, &limits).unwrap();
        let mut counts = Vec::new();
        for (x, y) in (13..=19).flat_map(|x| (2..=22).map(move |y| (f64::from(x), f64::from(y)))) {
            counts.push((field.flat_height(Point3::new(x, y, top(x, y))) - 0.2) / 0.4);
        }
        let lowest = counts.iter().copied().fold(f64::MAX, f64::min);
        let highest = counts.iter().copied().fold(f64::MIN, f64::max);
        assert!(highest - lowest < 0.2, "from {lowest} to {highest}");
        assert!((lowest.round() - lowest).abs() < 0.3, "{lowest}");
        assert_eq!(lowest.round(), highest.round());
    }

    /// A head just above the nozzle only allows layers that are almost flat.
    #[test]
    fn layers_leave_room_for_the_head() {
        let solid = block(dome);
        for head_room in [0.3, 1.0, 2.0] {
            let limits = LayerLimits {
                head_room,
                ..LIMITS
            };
            let field = LayerField::new(&[(&solid, Vec3::ZERO)], 0.2, 0.2, &limits).unwrap();
            let height = |x: f64, y: f64| field.height(Point2::new(x, y), 6.0);
            let rise = height(15.0, 12.0) - height(2.0, 4.0);
            assert!(rise > 0.0 && rise <= head_room, "{rise}");
        }
    }

    proptest! {
        /// The limits hold everywhere, also for surfaces with noise, steps and steep places.
        #[test]
        fn limits_are_always_kept(
            waves in prop::array::uniform4(0.0..1.0_f64),
            step in 0.0..4.0_f64,
            limit in 0.05..0.8_f64,
        ) {
            let top = |x: f64, y: f64| {
                let wave = 3.0 * waves[0] * libm::sin(waves[1] * x) + 2.0 * waves[2] * libm::cos(waves[3] * y);
                6.0 + wave + if x > 17.0 { step } else { 0.0 }
            };
            let solid = block(top);
            let limits = LayerLimits { slope: limit, ..LIMITS };
            if let Some(field) = LayerField::new(&[(&solid, Vec3::ZERO)], 0.2, 0.2, &limits) {
                prop_assert!(field.steepest() <= limit);
                let small = 1e-4;
                for index in 0..400 {
                    let place = Point2::new(
                        0.01 + 29.9 * f64::from(index % 20) / 20.0,
                        0.01 + 23.9 * f64::from(index / 20) / 20.0,
                    );
                    let factor = field.factor(place);
                    prop_assert!((0.5..=1.5).contains(&factor), "{}", factor);
                    let flat = field.flat_height(Point3::new(place.x, place.y, top(place.x, place.y) - 0.5));
                    let rise = |by: Vec2| (field.height(place + by, flat) - field.height(place, flat)) / small;
                    let slope = Vec2::new(rise(Vec2::new(small, 0.0)), rise(Vec2::new(0.0, small))).norm();
                    prop_assert!(slope <= limit * 1.001 + 1e-6, "{} > {}", slope, limit);
                }
            }
        }

        /// A line comes back within the tolerance, and exactly without one.
        #[test]
        fn lines_follow_their_layer(
            ends in prop::array::uniform4(-5.0..35.0_f64),
            flat in 0.1..9.0_f64,
            tolerance in prop_oneof![Just(0.0), 0.001..0.05_f64],
        ) {
            let field = field(&block(dome)).unwrap();
            let line = Line::new(Point2::new(ends[0], ends[1]), Point2::new(ends[2], ends[3]));
            let lifted = field.lift(line, flat, tolerance);
            prop_assert_eq!(lifted.len() >= 2, true);
            for pair in lifted.windows(2) {
                for share in [0.0, 0.21, 0.5, 0.83, 1.0] {
                    let point = pair[0].point + (pair[1].point - pair[0].point) * share;
                    let factor = pair[0].factor + (pair[1].factor - pair[0].factor) * share;
                    let place = Point2::new(point.x, point.y);
                    let away = (point.z - field.height(place, flat)).abs();
                    prop_assert!(away <= tolerance + 1e-9, "{} mm away", away);
                    if flat > 0.2 {
                        prop_assert!((factor - field.factor(place)).abs() * (flat - 0.2) <= tolerance + 1e-9);
                    }
                    prop_assert!((field.flat_height(Point3::new(place.x, place.y, field.height(place, flat))) - flat).abs() < 1e-9);
                }
            }
        }
    }
}

//! What a cutter leaves of the material, and how it differs from the parts.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_kernel::{HeightField, MaterialField, Point2, Point3};
use slicerin_motion::{Blank, CONTACT, Head, Leaning, Tool, Verified};

use crate::removal::{tools_from_list, tools_of, tools_to_list};
use crate::session::Plan;

/// The most lines along each side of what is drawn.
const MOST_SHOWN: usize = 360;

/// How the material that milling leaves differs from the parts, as the simulation of the cutters found.
/// The material around the parts that no cutter touches does not count.
///
/// The simulation has vertical lines some tenths of a millimetre apart, and a wall may be off by one of
/// them. If the part is turned, all sides count, and what holds the part does not. If it turns while it is cut, the
/// material is measured across the surface of the parts, up to half of the distance between two samples.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct Difference {
    /// Part of the area of the parts, seen from above, whose height is right within 0.05 mm: from 0
    /// to 1. If the part turns while it is cut, it is the part of the whole surface that is right within half of the
    /// distance between two samples, at least 0.1 mm.
    pub matching_share: f64,
    /// Volume of the material that is left above or beside the parts, in mm³. It also has the bridges
    /// that hold them. With several sides, it is what is visible from the side where there is most.
    pub left_mm3: f64,
    /// The largest height of that material above the surface that is wanted, in mm.
    pub left_height_mm: f64,
    /// Volume of the material that is left below something that hangs over, in mm³. No cutter from above
    /// can reach it; another orientation may help. Absent if the machine turns the part; then the
    /// diagnostics of the plan tell which surface no side reaches.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unreachable_mm3: Option<f64>,
    /// How deep a cutter went into the parts, in mm. A program that goes deeper than 0.05 mm is refused.
    pub deepest_cut_mm: f64,
}

/// The parts next to the material on each line. All lists are row by row.
struct Comparison {
    /// The highest point of the parts on the line and its neighbours.
    high: Vec<f32>,
    /// The lowest one.
    low: Vec<f32>,
    /// The height below which there is material that no cutter from above can reach, or the bottom.
    hidden: Vec<f32>,
    /// Whether it is material around the parts that no cutter touches.
    is_outer: Vec<bool>,
}

impl Comparison {
    /// Compares what is left with the parts. The bottom of the material is `bottom`.
    fn new(blank: &Blank, left: &HeightField, bottom: f32) -> Self {
        let [columns, _] = left.size();
        let part: Vec<f32> = blank.part.heights().iter().map(|z| z.max(bottom)).collect();
        let tolerance = CONTACT as f32;
        let undersides = blank.undersides.heights().iter();
        let hidden: Vec<f32> = undersides
            .map(|z| if *z > bottom + tolerance { *z } else { bottom })
            .collect();
        Self {
            high: nearby(&part, columns, f32::max),
            low: nearby(&part, columns, f32::min),
            hidden: without_edges(&hidden, columns, bottom),
            is_outer: outer(blank, left, bottom),
        }
    }
}

/// Replaces each value by the largest or smallest one of its row and column and those next to them.
///
/// # References
///
/// - [Dilation](https://en.wikipedia.org/wiki/Dilation_(morphology))
fn nearby(values: &[f32], columns: usize, choose: fn(f32, f32) -> f32) -> Vec<f32> {
    let rows = values.len() / columns;
    let along = |index: usize, count: usize| index.saturating_sub(1)..(index + 2).min(count);
    let mut across = Vec::with_capacity(values.len());
    for row in values.chunks(columns) {
        for column in 0..columns {
            let near = row[along(column, columns)].iter().copied();
            across.extend(near.reduce(choose));
        }
    }
    let mut result = Vec::with_capacity(values.len());
    for row in 0..rows {
        for column in 0..columns {
            let near = along(row, rows).map(|row| across[row * columns + column]);
            result.extend(near.reduce(choose));
        }
    }
    result
}

/// Leaves out what is only one line wide, which is less than the simulation can tell.
fn without_edges(hidden: &[f32], columns: usize, bottom: f32) -> Vec<f32> {
    /// Of nine lines. A strip that is one line wide has three.
    const ENOUGH: usize = 4;
    let rows = hidden.len() / columns;
    let is_wide = |index: usize| {
        let (column, row) = (index % columns, index / columns);
        let near_rows = row.saturating_sub(1)..(row + 2).min(rows);
        let near = near_rows.flat_map(|row| {
            let near = column.saturating_sub(1)..(column + 2).min(columns);
            near.map(move |column| row * columns + column)
        });
        near.filter(|index| hidden[*index] > bottom).count() >= ENOUGH
    };
    let keep = |(index, height): (usize, &f32)| {
        if *height > bottom && is_wide(index) {
            *height
        } else {
            bottom
        }
    };
    hidden.iter().enumerate().map(keep).collect()
}

/// The lines whose material no cutter touches and that belong to no part: connected areas that reach the
/// side of the material or are nowhere next to a part. The others are places where a cutter does not
/// fit, and those matter.
///
/// # References
///
/// - [Connected-component labelling](https://en.wikipedia.org/wiki/Connected-component_labeling)
fn outer(blank: &Blank, left: &HeightField, bottom: f32) -> Vec<bool> {
    let [columns, rows] = left.size();
    let (stock, part) = (blank.stock.heights(), blank.part.heights());
    // Beside the parts, the lowest surface is far below the material.
    let is_part: Vec<bool> = part.iter().map(|z| *z >= bottom - CONTACT as f32).collect();
    let is_free =
        |index: usize| !is_part[index] && left.heights()[index] >= stock[index] - CONTACT as f32;
    let mut is_known = vec![false; stock.len()];
    let mut is_outer = vec![false; stock.len()];
    let mut area = Vec::new();
    for start in 0..stock.len() {
        if is_known[start] || !is_free(start) {
            continue;
        }
        area.clear();
        area.push(start);
        is_known[start] = true;
        let (mut is_beside_part, mut is_at_side) = (false, false);
        let mut next = 0;
        while let Some(&index) = area.get(next) {
            next += 1;
            let (column, row) = (index % columns, index / columns);
            is_at_side |= column == 0 || row == 0 || column + 1 == columns || row + 1 == rows;
            let neighbours = [
                (column > 0).then(|| index - 1),
                (column + 1 < columns).then(|| index + 1),
                (row > 0).then(|| index - columns),
                (row + 1 < rows).then(|| index + columns),
            ];
            for index in neighbours.into_iter().flatten() {
                is_beside_part |= is_part[index];
                if !is_known[index] && is_free(index) {
                    is_known[index] = true;
                    area.push(index);
                }
            }
        }
        if is_at_side || !is_beside_part {
            for index in &area {
                is_outer[*index] = true;
            }
        }
    }
    is_outer
}

/// The material of a plan, seen from each side that is milled. Empty if nothing is.
pub(crate) fn blanks(plan: &Plan) -> &[Blank] {
    match &plan.machine.head {
        Head::Spindle { blanks, .. } => blanks,
        Head::Extruder { .. } | Head::Laser => &[],
    }
}

/// How what is left differs from the parts, or `None` if nothing was milled.
pub(crate) fn difference(verified: &Verified, plan: &Plan) -> Option<Difference> {
    let (mut found, mut area, mut matching) = (Difference::default(), 0, 0.0);
    let sides = blanks(plan).iter().zip(verified.remains());
    for (blank, left) in sides {
        let (side, side_area) = seen_difference(blank, left);
        area += side_area;
        matching += side.matching_share * side_area as f64;
        found.left_mm3 = found.left_mm3.max(side.left_mm3);
        found.left_height_mm = found.left_height_mm.max(side.left_height_mm);
        found.deepest_cut_mm = found.deepest_cut_mm.max(side.deepest_cut_mm);
        if blank.holding.is_none() {
            found.unreachable_mm3 = side.unreachable_mm3;
        }
    }
    if area > 0 {
        found.matching_share = matching / area as f64;
    }
    if let (
        Some(material),
        Head::Spindle {
            leaning: Some(leaning),
            ..
        },
    ) = (verified.material(), &plan.machine.head)
    {
        // This also sees what is below an overhang. How deep the ball went is known from the contacts.
        let left = surface_difference(material, leaning);
        found = Difference {
            deepest_cut_mm: found.deepest_cut_mm,
            ..left
        };
    }
    (!blanks(plan).is_empty()).then_some(found)
}

/// How much material is on the surface of the parts, at places that are spread evenly over it.
fn surface_difference(material: &MaterialField, leaning: &Leaning) -> Difference {
    /// The surface is divided into about this many triangles.
    const PLACES: f64 = 40_000.0;
    /// Farther away it is not material on the part, in mm.
    const FAR: f64 = 100.0;
    let tolerance = (0.5 * material.step()).max(0.1);
    let double = |[a, b, c]: &[Point3; 3]| (*b - *a).cross(*c - *a);
    let triangles = leaning.parts.triangles();
    let total: f64 = triangles.iter().map(|corners| double(corners).norm()).sum();
    let mut pending: Vec<[Point3; 3]> = Vec::new();
    let mut found = Difference::default();
    let (mut area, mut matching) = (0.0, 0.0);
    for corners in triangles {
        let Some(normal) = double(corners).normalized() else {
            continue;
        };
        pending.push(*corners);
        while let Some([a, b, c]) = pending.pop() {
            let own = double(&[a, b, c]).norm();
            if own > total / PLACES {
                let [ab, bc, ca] = [a.midpoint(b), b.midpoint(c), c.midpoint(a)];
                pending.extend([[a, ab, ca], [ab, b, bc], [ca, bc, c], [ab, bc, ca]]);
                continue;
            }
            let place = a + ((b - a) + (c - a)) / 3.0;
            let is_held = leaning.holding.distance(place, material.step()).is_some();
            if is_held {
                continue;
            }
            let own = own / 2.0;
            let left = material.thickness(place, normal, FAR);
            area += own;
            if left.abs() <= tolerance {
                matching += own;
            } else if left > 0.0 {
                // Close to what holds the part, the material goes on into it.
                let step = material.step();
                let ways = (1..).map(|index| f64::from(index) * step);
                let mut ways = ways.take_while(|way| *way < left);
                let held = ways.find(|way| {
                    leaning
                        .holding
                        .distance(place + normal * *way, step)
                        .is_some()
                });
                let left = held.unwrap_or(left);
                found.left_mm3 += own * left;
                found.left_height_mm = found.left_height_mm.max(left);
            }
        }
    }
    if area > 0.0 {
        found.matching_share = matching / area;
    }
    found
}

/// The same for one side, and the number of lines on the parts.
fn seen_difference(blank: &Blank, left: &HeightField) -> (Difference, usize) {
    let bottom = blank.lowest as f32;
    let compared = Comparison::new(blank, left, bottom);
    let tolerance = CONTACT as f32;
    let cell = left.step() * left.step();
    let mut found = Difference::default();
    let (mut area, mut matching) = (0_usize, 0_usize);
    let mut projected = 0.0;
    for (index, height) in left.heights().iter().enumerate() {
        let height = height.max(bottom);
        let part = blank.part.heights()[index];
        let above = height - compared.high[index];
        let below = compared.low[index] - height;
        let holding = blank.holding.as_ref();
        let is_held = holding.is_some_and(|holding| holding.heights()[index] >= part);
        if part > bottom && !is_held {
            area += 1;
            projected += f64::from(part - bottom);
            matching += usize::from(above <= tolerance && below <= tolerance);
            found.deepest_cut_mm = found.deepest_cut_mm.max(f64::from(below));
        }
        if above > tolerance && !compared.is_outer[index] {
            found.left_mm3 += f64::from(above) * cell;
            found.left_height_mm = found.left_height_mm.max(f64::from(above));
        }
    }
    if compared.hidden.iter().any(|height| *height > bottom) {
        found.unreachable_mm3 = Some((projected * cell - blank.part_volume).max(0.0));
    } else {
        found.unreachable_mm3 = Some(0.0);
    }
    if area > 0 {
        found.matching_share = matching as f64 / area as f64;
    }
    (found, area)
}

/// Material that is milled and the parts in it, to draw both. All heights are above the bottom of the
/// material, in mm, and row by row.
#[derive(Debug, Clone, PartialEq)]
pub struct Milled {
    /// What is left at the end.
    pub(crate) left: HeightField,
    /// The top of the material at the start.
    pub(crate) top: f32,
    /// For each line, [`WANTED`](Self::WANTED) numbers.
    wanted: Vec<f32>,
    /// The tools of the program.
    tools: Vec<Tool>,
}

impl Milled {
    /// How many numbers say what is wanted on a line: the highest and the lowest point of the parts there
    /// and next to it, the height below which nothing can be reached from above (or zero), and 1 for
    /// material around the parts that no cutter touches (otherwise 0).
    pub const WANTED: usize = 4;

    /// `None` if nothing is milled, or if the machine turns the part.
    pub(crate) fn new(verified: &Verified, plan: &Plan) -> Option<Self> {
        // One surface does not show a part that is cut from several sides.
        let ([blank], [left]) = (blanks(plan), verified.remains()) else {
            return None;
        };
        if blank.holding.is_some() {
            return None;
        }
        let lift = plan.lift as f32;
        let compared = Comparison::new(blank, left, -lift);
        let [columns, rows] = left.size();
        let every = columns.max(rows).div_ceil(MOST_SHOWN);
        let thin = left.thinned(every);
        let [shown, _] = thin.size();
        // A wall is between two lines. The lower one must know the top of the part there and what is
        // hidden behind it, or the whole wall would look like material that is left over.
        let widened = |values: &[f32]| {
            let (first, step) = (left.place(0, 0), left.step());
            let field = HeightField::from_heights(first, step, columns, values.to_vec())?;
            Some(nearby(field.thinned(every).heights(), shown, f32::max))
        };
        let (high, hidden) = (widened(&compared.high)?, widened(&compared.hidden)?);
        let lines = (0..rows).step_by(every).flat_map(|row| {
            let columns_used = (0..columns).step_by(every);
            columns_used.map(move |column| row * columns + column)
        });
        let wanted = lines.zip(high.into_iter().zip(hidden));
        let wanted = wanted.flat_map(|(line, (high, hidden))| {
            [
                high + lift,
                compared.low[line] + lift,
                hidden + lift,
                f32::from(u8::from(compared.is_outer[line])),
            ]
        });
        let wanted = wanted.collect();
        let heights = thin.heights().iter().map(|z| (z + lift).max(0.0));
        Some(Self {
            left: HeightField::from_heights(
                thin.place(0, 0),
                thin.step(),
                shown,
                heights.collect(),
            )?,
            top: blank.stock.heights().iter().copied().fold(-lift, f32::max) + lift,
            wanted,
            tools: tools_of(verified),
        })
    }

    /// What is left at the end.
    pub fn left(&self) -> &HeightField {
        &self.left
    }

    /// The numbers of each line, as [`WANTED`](Self::WANTED) says.
    pub fn wanted(&self) -> &[f32] {
        &self.wanted
    }

    /// The tool with a number.
    pub fn tool(&self, number: u32) -> Option<&Tool> {
        self.tools.iter().find(|tool| tool.number == number)
    }

    /// Everything as two lists of numbers, to send it to another thread.
    pub fn to_lists(&self) -> (Vec<f64>, Vec<f32>) {
        let first = self.left.place(0, 0);
        let [columns, _] = self.left.size();
        let mut numbers = vec![
            first.x,
            first.y,
            self.left.step(),
            columns as f64,
            f64::from(self.top),
        ];
        numbers.extend(tools_to_list(&self.tools));
        (numbers, [self.left.heights(), &self.wanted].concat())
    }

    /// What [`to_lists`](Self::to_lists) wrote, or `None` for anything else.
    pub fn from_lists(numbers: &[f64], lines: &[f32]) -> Option<Self> {
        let (&[x, y, step, columns, top], tools) = numbers.split_first_chunk::<5>()?;
        let count = lines.len() / (1 + Self::WANTED);
        let (heights, wanted) = lines.split_at(count);
        let first = Point2::new(x, y);
        Some(Self {
            left: HeightField::from_heights(first, step, columns as usize, heights.to_vec())?,
            top: top as f32,
            wanted: wanted.to_vec(),
            tools: tools_from_list(tools)?,
        })
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use slicerin_kernel::{
        Bounds2, Cutter, FillRule, Line, Path2, Region2, Solid, Tolerance, Vec3,
    };
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use slicerin_motion::Turn;

    use super::*;

    /// A block of 10 × 10 mm in material of 20 × 20 mm, both 4 mm high, with lines 0.5 mm apart.
    fn blank() -> Blank {
        let corners = [Point2::ORIGIN, Point2::new(20.0, 20.0)];
        let area = Bounds2::from_points(corners).unwrap();
        let stock = HeightField::new(area, 0.5, 0.0).unwrap();
        let mut part = HeightField::new(area, 0.5, -1e4).unwrap();
        let mut undersides = part.clone();
        let square = [(5.0, 5.0), (15.0, 5.0), (15.0, 15.0), (5.0, 15.0)];
        let square = square.map(|(x, y)| Point2::new(x, y));
        let sides = (0..4).map(|i| Line::new(square[i], square[(i + 1) % 4]).into());
        let path = Path2::new(sides.collect(), 1e-6).unwrap();
        let region = Region2::from_loops(&[path], FillRule::NonZero, &Tolerance::default());
        let solid = Solid::extrusion(&region.unwrap().region, 4.0, &Tolerance::default()).unwrap();
        let down = Vec3::new(0.0, 0.0, -4.0);
        part.cover(&solid, down);
        undersides.cover_undersides(&solid, down);
        Blank {
            stock,
            part,
            undersides,
            turn: Turn::NONE,
            holding: None,
            lowest: -4.0,
            part_volume: solid.volume(),
        }
    }

    #[test]
    fn only_untouched_material_around_the_part_is_outer() {
        let blank = blank();
        let mut left = blank.stock.clone();
        let cutter = Cutter::new(1.0, 0.0).unwrap();
        let mut last = Point3::new(4.0, 4.0, -4.0);
        for (x, y) in [(16.0, 4.0), (16.0, 16.0), (4.0, 16.0), (4.0, 4.0)] {
            let next = Point3::new(x, y, -4.0);
            left.remove(cutter, last, next);
            last = next;
        }
        let compared = Comparison::new(&blank, &left, -4.0);
        let at = |x: usize, y: usize| compared.is_outer[y * 40 + x];
        // The frame is, but neither the groove nor the part.
        assert!(at(0, 0) && at(39, 20) && at(2, 20));
        assert!(!at(8, 20) && !at(20, 20));
        assert!(compared.hidden.iter().all(|height| *height == -4.0));
    }

    #[test]
    fn a_strip_of_one_line_is_not_hidden() {
        let mut hidden = vec![0.0; 100];
        for row in 0..10 {
            hidden[row * 10 + 2] = 3.0;
            hidden[row * 10 + 6] = 3.0;
            hidden[row * 10 + 7] = 3.0;
        }
        let kept = without_edges(&hidden, 10, 0.0);
        assert_eq!((kept[52], kept[56], kept[57]), (0.0, 3.0, 3.0));
    }
}

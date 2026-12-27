//! What a cutter leaves of the material: how it differs from the parts, and how it changes while the
//! program runs.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_kernel::{Cutter, HeightField, Point2, Point3};
use slicerin_motion::{Blank, CONTACT, Event, Head, Step, Tool, Verified};

use crate::session::Plan;
use crate::view::{Moment, Preview};

/// The most lines along each side of what is drawn.
const MOST_SHOWN: usize = 360;

/// How many lines are at most looked at in one call of [`Removal::go_to`]. This takes some hundredths of
/// a second in a browser.
const LINES_AT_ONCE: f64 = 3e6;

/// The most states of the material that are kept to go back.
const MOST_STATES: f64 = 48.0;

/// How the material that milling leaves differs from the parts, as the simulation of the cutters found.
/// The material around the parts that no cutter touches does not count.
///
/// The simulation has vertical lines some tenths of a millimetre apart, and a wall may be off by one of
/// them.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
pub struct Difference {
    /// Part of the area of the parts, seen from above, whose height is right within 0.05 mm: from 0
    /// to 1.
    pub matching_share: f64,
    /// Volume of the material that is left above or beside the parts, in mm³. It also has the bridges
    /// that hold them.
    pub left_mm3: f64,
    /// The largest height of that material above the surface that is wanted, in mm.
    pub left_height_mm: f64,
    /// Volume of the material that is left below something that hangs over, in mm³. No cutter from above
    /// can reach it; another orientation may help.
    pub unreachable_mm3: f64,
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

/// The material of a plan, if it is milled.
fn blank(plan: &Plan) -> Option<&Blank> {
    match &plan.machine.head {
        Head::Spindle { blank, .. } => Some(blank),
        Head::Extruder { .. } | Head::Laser => None,
    }
}

/// How what is left differs from the parts, or `None` if nothing was milled.
pub(crate) fn difference(verified: &Verified, plan: &Plan) -> Option<Difference> {
    let (blank, left) = (blank(plan)?, verified.remains()?);
    let bottom = -plan.lift as f32;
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
        if part > bottom {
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
        found.unreachable_mm3 = (projected * cell - blank.part_volume).max(0.0);
    }
    if area > 0 {
        found.matching_share = matching as f64 / area as f64;
    }
    Some(found)
}

/// Material that is milled and the parts in it, to draw both. All heights are above the bottom of the
/// material, in mm, and row by row.
#[derive(Debug, Clone, PartialEq)]
pub struct Milled {
    /// What is left at the end.
    left: HeightField,
    /// The top of the material at the start.
    top: f32,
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

    /// How many numbers describe a tool in [`to_lists`](Self::to_lists).
    const TOOL: usize = 6;

    pub(crate) fn new(verified: &Verified, plan: &Plan) -> Option<Self> {
        let (blank, left) = (blank(plan)?, verified.remains()?);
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
        let steps = verified.program().steps.iter();
        let mut tools: Vec<Tool> = Vec::new();
        for step in steps {
            if let Step::Event(Event::Tool(tool)) = step
                && tools.iter().all(|known| known.number != tool.number)
            {
                tools.push(*tool);
            }
        }
        Some(Self {
            left: HeightField::from_heights(
                thin.place(0, 0),
                thin.step(),
                shown,
                heights.collect(),
            )?,
            top: blank.stock.heights().iter().copied().fold(-lift, f32::max) + lift,
            wanted,
            tools,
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
        numbers.extend(self.tools.iter().flat_map(|tool| {
            [
                f64::from(tool.number),
                tool.cutter.radius(),
                tool.cutter.corner(),
                tool.cutting_length,
                tool.length,
                tool.holder_radius,
            ]
        }));
        (numbers, [self.left.heights(), &self.wanted].concat())
    }

    /// What [`to_lists`](Self::to_lists) wrote, or `None` for anything else.
    pub fn from_lists(numbers: &[f64], lines: &[f32]) -> Option<Self> {
        let (&[x, y, step, columns, top], tools) = numbers.split_first_chunk::<5>()?;
        let count = lines.len() / (1 + Self::WANTED);
        let (heights, wanted) = lines.split_at(count);
        let (tools, _) = tools.as_chunks::<{ Self::TOOL }>();
        let tools = tools.iter().map(|tool| {
            let [
                number,
                radius,
                corner,
                cutting_length,
                length,
                holder_radius,
            ] = *tool;
            Some(Tool {
                number: number as u32,
                cutter: Cutter::new(radius, corner)?,
                cutting_length,
                length,
                holder_radius,
            })
        });
        let first = Point2::new(x, y);
        Some(Self {
            left: HeightField::from_heights(first, step, columns as usize, heights.to_vec())?,
            top: top as f32,
            wanted: wanted.to_vec(),
            tools: tools.collect::<Option<_>>()?,
        })
    }
}

/// How far the program is: the number of complete pieces, and how much of the next one is done.
type Place = (u32, f32);

/// The material at some moment of the program. It goes on from where it is, and keeps some earlier states
/// to go back.
///
/// It has the lines that are drawn, so it shows what [`Verified`] decided with more of them, but it decides
/// nothing.
///
/// # References
///
/// - T. Van Hook (1986), *Real-time shaded NC milling display*,
///   [doi:10.1145/15886.15887](https://doi.org/10.1145/15886.15887)
#[derive(Debug, Clone)]
pub struct Removal {
    material: HeightField,
    at: Place,
    /// The material after some pieces, from the start.
    states: Vec<(u32, HeightField)>,
    /// The cutters, and the first piece of each one.
    cutters: Vec<(u32, Cutter)>,
    /// How many lines were looked at since the last state.
    since: f64,
    /// After how many there is another state.
    between: f64,
}

impl Removal {
    /// The material before the program, or `None` if nothing is milled.
    pub fn new(preview: &Preview) -> Option<Self> {
        let milled = preview.milled.as_ref()?;
        let left = &milled.left;
        let heights = vec![milled.top; left.heights().len()];
        let [columns, _] = left.size();
        let material = HeightField::from_heights(left.place(0, 0), left.step(), columns, heights)?;
        let changes = preview.changes.iter().filter_map(|change| {
            let before = change.movements.checked_sub(1);
            let first = before.map_or(0, |index| preview.movements[index as usize].pieces);
            Some((first, milled.tool(change.tools.tool)?.cutter))
        });
        let mut removal = Self {
            states: vec![(0, material.clone())],
            material,
            at: (0, 0.0),
            cutters: changes.collect(),
            since: 0.0,
            between: LINES_AT_ONCE,
        };
        let all: f64 = (0..preview.len())
            .filter_map(|piece| removal.work(preview, piece))
            .map(|(_, _, lines)| lines)
            .sum();
        removal.between = removal.between.max(all / MOST_STATES);
        Some(removal)
    }

    /// The heights above the bottom of the material, in mm, on the lines of [`Milled::left`]. They are
    /// negative where a cutter went through.
    pub fn heights(&self) -> &[f32] {
        self.material.heights()
    }

    /// The cutter, the ends and about how many lines it meets, if a piece cuts.
    fn work(&self, preview: &Preview, piece: u32) -> Option<(Cutter, [Point3; 2], f64)> {
        if preview.is_travel(piece) {
            return None;
        }
        let next = self.cutters.partition_point(|(first, _)| *first <= piece);
        let (_, cutter) = self.cutters.get(next.checked_sub(1)?)?;
        let ends = preview.ends(piece);
        let width = 2.0 * cutter.radius();
        let area = (ends[0].distance(ends[1]) + width) * width;
        let step = self.material.step();
        Some((*cutter, ends, area / (step * step)))
    }

    /// Goes towards a moment, or to the end without one. Returns whether it is there: a long way takes
    /// several calls, so that none takes long.
    pub fn go_to(&mut self, preview: &Preview, moment: Option<Moment>) -> bool {
        let count = preview.len();
        let target: Place = match moment {
            None => (count, 0.0),
            Some(moment) if moment.share >= 1.0 => (moment.piece.saturating_add(1), 0.0),
            Some(moment) => (moment.piece, moment.share),
        };
        if self.at == target {
            return true;
        }
        if target.0 >= count {
            // This is known already.
            if let Some(milled) = &preview.milled {
                self.material = milled.left.clone();
            }
            self.at = target;
            return true;
        }
        if target < self.at {
            let next = self
                .states
                .partition_point(|(pieces, _)| *pieces <= target.0);
            // The first state is the start.
            let (pieces, material) = &self.states[next.max(1) - 1];
            (self.material, self.at) = (material.clone(), (*pieces, 0.0));
            self.since = 0.0;
        }
        let mut done = 0.0;
        while self.at.0 < target.0 {
            if done >= LINES_AT_ONCE {
                return false;
            }
            if let Some((cutter, [from, to], lines)) = self.work(preview, self.at.0) {
                self.material.remove(cutter, from, to);
                done += lines;
                self.since += lines;
            }
            self.at = (self.at.0 + 1, 0.0);
            let is_new = self.states.last().is_none_or(|(last, _)| *last < self.at.0);
            if self.since >= self.between && is_new {
                self.states.push((self.at.0, self.material.clone()));
                self.since = 0.0;
            }
        }
        if target.1 > 0.0
            && let Some((cutter, [from, to], _)) = self.work(preview, target.0)
        {
            let here = from + (to - from) * f64::from(target.1);
            self.material.remove(cutter, from, here);
        }
        self.at = target;
        true
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use slicerin_kernel::{Bounds2, FillRule, Line, Path2, Region2, Solid, Tolerance, Vec3};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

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

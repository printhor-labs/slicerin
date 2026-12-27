//! How the material changes while a milling program runs, to draw it.

use slicerin_kernel::{
    Bounds3, Cutter, HeightField, MaterialField, Point3, ToolBody, ToolMotion, ToolPose, Vec3,
};
use slicerin_motion::{Event, Step, Tool, Verified};

use crate::session::Plan;
use crate::view::{Moment, Preview};

/// How much is at most looked at in one call of [`Removal::go_to`], in lines of a [`HeightField`]. This takes some
/// hundredths of a second in a browser.
const LINES_AT_ONCE: f64 = 3e6;

/// A sample of a [`MaterialField`] takes as long as this many lines.
const SAMPLE: f64 = 6.0;

/// The most states of the material that are kept to go back.
const MOST_STATES: f64 = 48.0;

/// The most samples along the longest side of a [`MaterialField`] that is drawn.
const MOST_SAMPLES: f64 = 110.0;

/// The tools of a program.
pub(crate) fn tools_of(verified: &Verified) -> Vec<Tool> {
    let mut tools: Vec<Tool> = Vec::new();
    for step in &verified.program().steps {
        if let Step::Event(Event::Tool(tool)) = step
            && tools.iter().all(|known| known.number != tool.number)
        {
            tools.push(*tool);
        }
    }
    tools
}

/// How many numbers describe a tool in a list.
const TOOL: usize = 6;

pub(crate) fn tools_to_list(tools: &[Tool]) -> impl Iterator<Item = f64> {
    tools.iter().flat_map(|tool| -> [f64; TOOL] {
        [
            f64::from(tool.number),
            tool.cutter.radius(),
            tool.cutter.corner(),
            tool.cutting_length,
            tool.length,
            tool.holder_radius,
        ]
    })
}

pub(crate) fn tools_from_list(numbers: &[f64]) -> Option<Vec<Tool>> {
    let (tools, _) = numbers.as_chunks::<TOOL>();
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
    tools.collect()
}

/// Material that a machine turns while it mills, and where the tools point, to draw both. All is in the
/// coordinates of the preview, so the part stands still and the tool goes around it.
#[derive(Debug, Clone, PartialEq)]
pub struct Turned {
    /// The material at the start.
    stock: Bounds3,
    tools: Vec<Tool>,
    /// The direction from the tip to the spindle at the start and at the end of each piece: six numbers.
    axes: Vec<f32>,
}

impl Turned {
    /// `None` if nothing is milled.
    pub(crate) fn new(verified: &Verified, plan: &Plan, axes: Vec<f32>) -> Option<Self> {
        let up = Vec3::Z * plan.lift;
        let stock = plan.stock?;
        Some(Self {
            stock: Bounds3::from_point(stock.min() + up)
                .union(Bounds3::from_point(stock.max() + up)),
            tools: tools_of(verified),
            axes,
        })
    }

    /// The tool with a number.
    pub fn tool(&self, number: u32) -> Option<&Tool> {
        self.tools.iter().find(|tool| tool.number == number)
    }

    /// The directions from the tip to the spindle at the start and at the end of a piece.
    fn axes(&self, piece: u32) -> [Vec3; 2] {
        let numbers = self.axes.get(piece as usize * 6..).unwrap_or_default();
        let axis = |first: usize| {
            let [x, y, z] = [0, 1, 2].map(|i| numbers.get(first + i).copied().unwrap_or(0.0));
            let axis = Vec3::new(x.into(), y.into(), z.into());
            axis.normalized().unwrap_or(Vec3::Z)
        };
        [axis(0), axis(3)]
    }

    /// Where the tool points at a moment, from its tip to the spindle.
    pub fn axis(&self, moment: Moment) -> Vec3 {
        let [from, to] = self.axes(moment.piece);
        between(from, to, moment.share.into())
    }

    /// Everything as two lists of numbers, to send it to another thread.
    pub fn to_lists(&self) -> (Vec<f64>, Vec<f32>) {
        let (min, max) = (self.stock.min(), self.stock.max());
        let mut numbers = vec![min.x, min.y, min.z, max.x, max.y, max.z];
        numbers.extend(tools_to_list(&self.tools));
        (numbers, self.axes.clone())
    }

    /// What [`to_lists`](Self::to_lists) wrote, or `None` for anything else.
    pub fn from_lists(numbers: &[f64], axes: &[f32]) -> Option<Self> {
        let (&[x, y, z, right, back, top], tools) = numbers.split_first_chunk::<6>()?;
        let corners = [Point3::new(x, y, z), Point3::new(right, back, top)];
        Some(Self {
            stock: Bounds3::from_points(corners)?,
            tools: tools_from_list(tools)?,
            axes: axes.to_vec(),
        })
    }
}

/// A direction between two that are close to each other.
fn between(from: Vec3, to: Vec3, share: f64) -> Vec3 {
    let axis = from + (to - from) * share;
    axis.normalized().unwrap_or(from)
}

/// The material at some moment.
#[derive(Debug, Clone)]
pub enum Remains {
    /// The heights above the bottom of the material, in mm, on the lines of [`Milled::left`](crate::Milled::left).
    /// They are negative where a cutter went through.
    Lines(HeightField),
    /// The material of a part that is turned. Its [`surface`](MaterialField::surface) can be drawn.
    Field(MaterialField),
}

/// How far the program is: the number of complete pieces, and how much of the next one is done.
type Place = (u32, f32);

/// The material at some moment of the program. It goes on from where it is, and keeps some earlier states
/// to go back.
///
/// It has the lines or samples that are drawn, so it shows what [`Verified`] decided with more of them, but it
/// decides nothing.
///
/// # References
///
/// - T. Van Hook (1986), *Real-time shaded NC milling display*,
///   [doi:10.1145/15886.15887](https://doi.org/10.1145/15886.15887)
#[derive(Debug, Clone)]
pub struct Removal {
    material: Remains,
    at: Place,
    /// The material after some pieces, from the start.
    states: Vec<(u32, Remains)>,
    /// The material after the program, if it is known already.
    end: Option<Remains>,
    /// The tools, and the first piece of each one.
    tools: Vec<(u32, Tool)>,
    /// How many lines were looked at since the last state.
    since: f64,
    /// After how many there is another state.
    between: f64,
}

/// What a piece removes.
struct Cut {
    tool: Tool,
    ends: [Point3; 2],
    axes: [Vec3; 2],
    /// About how many lines it looks at.
    lines: f64,
    /// Whether the piece before it ended where this one starts.
    goes_on: bool,
}

impl Removal {
    /// The material before the program, or `None` if nothing is milled.
    pub fn new(preview: &Preview) -> Option<Self> {
        let (material, end) = match (&preview.milled, &preview.turned) {
            (Some(milled), _) => {
                let left = &milled.left;
                let heights = vec![milled.top; left.heights().len()];
                let [columns, _] = left.size();
                let start =
                    HeightField::from_heights(left.place(0, 0), left.step(), columns, heights)?;
                (Remains::Lines(start), Some(Remains::Lines(left.clone())))
            }
            (None, Some(turned)) => {
                let (min, max) = (turned.stock.min(), turned.stock.max());
                let size = max - min;
                let step = size.x.max(size.y).max(size.z) / MOST_SAMPLES;
                let outside = |place: Point3| {
                    let (low, high) = (min - place, place - max);
                    let sides = [low.x, low.y, low.z, high.x, high.y, high.z];
                    sides.into_iter().fold(f64::NEG_INFINITY, f64::max)
                };
                let field = MaterialField::new(turned.stock, step, outside)?;
                (Remains::Field(field), None)
            }
            (None, None) => return None,
        };
        let changes = preview.changes.iter().filter_map(|change| {
            let before = change.movements.checked_sub(1);
            let first = before.map_or(0, |index| preview.movements[index as usize].pieces);
            Some((first, *preview.tool(change.tools.tool)?))
        });
        let mut removal = Self {
            states: vec![(0, material.clone())],
            material,
            at: (0, 0.0),
            end,
            tools: changes.collect(),
            since: 0.0,
            between: LINES_AT_ONCE,
        };
        let all: f64 = (0..preview.len())
            .filter_map(|piece| removal.work(preview, piece))
            .map(|cut| cut.lines)
            .sum();
        removal.between = removal.between.max(all / MOST_STATES);
        Some(removal)
    }

    /// The material as it is now.
    pub fn material(&self) -> &Remains {
        &self.material
    }

    /// The number of the tool that works on a piece.
    fn tool(&self, piece: u32) -> Option<Tool> {
        let next = self.tools.partition_point(|(first, _)| *first <= piece);
        Some(self.tools.get(next.checked_sub(1)?)?.1)
    }

    /// What a piece removes, if it cuts.
    fn work(&self, preview: &Preview, piece: u32) -> Option<Cut> {
        if preview.is_travel(piece) {
            return None;
        }
        let tool = self.tool(piece)?;
        let ends = preview.ends(piece);
        let axes = |piece| {
            let turned = preview.turned.as_ref();
            turned.map_or([Vec3::Z; 2], |turned| turned.axes(piece))
        };
        let width = 2.0 * tool.cutter.radius();
        let way = ends[0].distance(ends[1]);
        let lines = match &self.material {
            Remains::Lines(field) => (way + width) * width / (field.step() * field.step()),
            Remains::Field(field) => {
                let step = field.step();
                // It looks at what is near its surface.
                let wide = width / step + 8.0;
                let deep = (tool.cutting_length / step + 8.0).min(MOST_SAMPLES);
                (way / step).ceil().max(1.0) * wide * wide * deep * SAMPLE
            }
        };
        let axes = axes(piece);
        let before = piece.checked_sub(1).filter(|before| {
            !preview.is_travel(*before)
                && self.tool(*before) == Some(tool)
                && preview.ends(*before)[1] == ends[0]
        });
        Some(Cut {
            goes_on: before.is_some_and(|before| {
                let turned = preview.turned.as_ref();
                turned.is_none_or(|turned| turned.axes(before)[1] == axes[0])
            }),
            tool,
            ends,
            axes,
            lines,
        })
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
        let target = if target.0 >= count {
            (count, 0.0)
        } else {
            target
        };
        if self.at == target {
            return true;
        }
        if target.0 == count
            && let Some(end) = &self.end
        {
            self.material = end.clone();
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
            if let Some(cut) = self.work(preview, self.at.0) {
                self.material.remove(&cut, 1.0);
                done += cut.lines;
                self.since += cut.lines;
            }
            self.at = (self.at.0 + 1, 0.0);
            let is_new = self.states.last().is_none_or(|(last, _)| *last < self.at.0);
            if self.since >= self.between && is_new {
                self.states.push((self.at.0, self.material.clone()));
                self.since = 0.0;
            }
        }
        if target.1 > 0.0
            && let Some(cut) = self.work(preview, target.0)
        {
            self.material.remove(&cut, target.1.into());
        }
        if target.0 == count {
            self.end = Some(self.material.clone());
        }
        self.at = target;
        true
    }
}

impl Remains {
    /// Removes the first part of a piece, up to a share of it.
    fn remove(&mut self, cut: &Cut, share: f64) {
        let ([from, to], [axis, next]) = (cut.ends, cut.axes);
        match self {
            Self::Lines(field) => {
                field.remove(cut.tool.cutter, from, from.lerp(to, share));
            }
            Self::Field(field) => {
                let length = cut.tool.cutting_length.max(cut.tool.cutter.corner());
                let Some(body) = ToolBody::default().with(cut.tool.cutter, 0.0, length) else {
                    return;
                };
                // The largest speed of the direction is in the middle, where the straight line is nearest.
                let half = 0.5 * (next - axis).norm();
                let motion = ToolMotion {
                    pose: |part: f64| ToolPose {
                        tip: from.lerp(to, part * share),
                        axis: between(axis, next, part * share),
                    },
                    rate: from.distance(to),
                    turning: 2.0 * half / (1.0 - half * half).max(0.01).sqrt(),
                };
                field.remove(&body, &motion, field.step(), cut.goes_on);
            }
        }
    }
}

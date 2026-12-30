//! The way of the tool: travels, ramps and bridges.

use slicerin_cam::outline::Tabs;
use slicerin_kernel::{
    Arc3, Bezier, Curve, Curve2, Curve3, Frame, Line, Outline, Path2, Point2, Point3,
};
use slicerin_motion::{Engagement, Event, Role, Route, Tool};

/// Accuracy of lengths, in mm.
const LENGTH_ACCURACY: f64 = 1e-3;

/// How far above cleared material a fast movement ends, in mm.
const GAP: f64 = 0.5;

/// The most turns on a ramp. If it needs more, it is steeper.
const MOST_TURNS: f64 = 50.0;

/// The largest gap at a joint that stays as it is, in mm. `verify` refuses larger ones than those of the G-code.
const OPEN: f64 = 0.005;

/// How a tool is used.
#[derive(Debug, Clone, Copy)]
pub struct Feeds {
    pub tool: Tool,
    pub spindle: f64,
    pub feed: f64,
    pub plunge: f64,
    /// How much a pass removes along Z, in mm.
    pub depth: f64,
}

/// The bridges that hold a part: their middles on its outline, and their size.
#[derive(Debug, Clone, Default)]
pub struct Bridges {
    pub places: Vec<Point2>,
    pub width: f64,
    /// Z of their upper side.
    pub top: f64,
}

impl Bridges {
    /// Bridges that are evenly spaced along some outlines.
    pub fn new<'a>(outlines: impl Iterator<Item = &'a Path2>, count: u32, width: f64) -> Self {
        let mut places = Vec::new();
        for outline in outlines {
            let ranges = Tabs { count, width }.ranges(outline.length(LENGTH_ACCURACY));
            let middles: Vec<f64> = ranges.iter().map(|[a, b]| f64::midpoint(*a, *b)).collect();
            let parts = outline.divided(&middles, LENGTH_ACCURACY);
            let after = parts.iter().filter(|part| part.0 > 0.0);
            places.extend(after.map(|part| part.1.start()));
        }
        Self {
            places,
            width,
            top: f64::NEG_INFINITY,
        }
    }
}

pub struct Way {
    pub route: Route,
    /// Z of all travels.
    pub clearance: f64,
    pub travel: f64,
    /// Rise of a ramp for each mm of its length.
    pub slope: f64,
    pub feeds: Feeds,
}

impl Way {
    /// Puts in a tool and starts it.
    pub fn use_tool(&mut self, feeds: Feeds, start: f64) {
        self.up();
        self.route.event(Event::Tool(feeds.tool));
        self.route.event(Event::Spindle(feeds.spindle));
        if start > 0.0 {
            self.route.event(Event::Dwell(start));
        }
        self.feeds = feeds;
    }

    /// Up to where nothing is in the way.
    pub fn up(&mut self) {
        if let Some(place) = self.route.position()
            && place.z < self.clearance
        {
            let up = Point3::new(place.x, place.y, self.clearance);
            self.route.travel(up, self.travel);
        }
    }

    pub fn place(&self) -> Point2 {
        let place = self.route.position().unwrap_or(Point3::ORIGIN);
        Point2::new(place.x, place.y)
    }

    fn engagement(&self) -> Engagement {
        Engagement::Mill {
            width: 2.0 * self.feeds.tool.cutter.radius(),
            depth: self.feeds.depth,
        }
    }

    /// Travels above a place, and down to a little above a height that is already free.
    pub fn arrive(&mut self, place: Point2, height: f64) {
        self.up();
        let at = |z: f64| Point3::new(place.x, place.y, z);
        self.route.travel(at(self.clearance), self.travel);
        let near = (height + GAP).min(self.clearance);
        self.route.travel(at(near), self.travel);
    }

    /// Cuts straight to a point.
    pub fn cut_to(&mut self, to: Point3, speed: f64, role: Role) {
        if let Some(from) = self.route.position()
            && from != to
        {
            let engagement = self.engagement();
            let curve = Line::new(from, to).into();
            self.route.work(curve, speed, engagement, role);
        }
    }

    /// Whether the tool can go straight to a place at the height where it is.
    pub fn can_go(&self, to: Point2, height: f64, free: Option<&Outline>) -> bool {
        let reach = 4.0 * self.feeds.tool.cutter.radius();
        let from = self.place();
        let is_down = self.route.position().is_some_and(|place| place.z == height);
        is_down
            && from.distance(to) <= reach
            && free.is_some_and(|free| free.contains_segment(Line::new(from, to)))
    }

    /// Goes around a closed line at a height. It arrives straight if it can, or else goes down from
    /// `above`, which is already free, on a ramp along the line.
    pub fn around(
        &mut self,
        path: &Path2,
        [above, height]: [f64; 2],
        role: Role,
        free: Option<&Outline>,
        bridges: Option<&Bridges>,
    ) {
        let length = path.length(LENGTH_ACCURACY);
        let mut ranges = Vec::new();
        let mut path = path.starting_near(self.place());
        if let Some(bridges) = bridges.filter(|bridges| height < bridges.top) {
            let reach = 2.0 * self.feeds.tool.cutter.radius();
            let width = bridges.width + reach;
            let on_path = |path: &Path2| -> Vec<f64> {
                let places = bridges.places.iter();
                let nearest = places.map(|place| nearest(path, *place));
                let near = nearest.filter(|(distance, _)| *distance < reach);
                near.map(|(_, length)| length).collect()
            };
            let mut middles = on_path(&path);
            middles.sort_by(f64::total_cmp);
            if let Some(&first) = middles.first() {
                // It starts halfway between two of them.
                let last = middles[middles.len() - 1] - length;
                let start = f64::midpoint(first, last).rem_euclid(length);
                path = started_at(&path, start);
                middles = on_path(&path);
                middles.sort_by(f64::total_cmp);
                let half = width / 2.0;
                ranges = middles
                    .iter()
                    .map(|middle| [(middle - half).max(0.0), (middle + half).min(length)])
                    .collect();
            }
        }
        let top = bridges.map_or(f64::NEG_INFINITY, |bridges| bridges.top);
        let start = path.start();
        let drop = if ranges.is_empty() && self.can_go(start, height, free) {
            let to = Point3::new(start.x, start.y, height);
            self.cut_to(to, self.feeds.feed, role);
            0.0
        } else {
            self.arrive(start, above);
            self.cut_to(
                Point3::new(start.x, start.y, above),
                self.feeds.plunge,
                Role::Entry,
            );
            above - height
        };
        let slope = self.slope.max(drop / (length * MOST_TURNS));
        let ramp = drop / slope;
        let mut done = 0.0;
        // Down on the ramp, and then once around.
        while done < ramp + length - LENGTH_ACCURACY {
            let mut ends = vec![ramp - done, ramp + length - done];
            ends.extend(ranges.iter().flatten().copied());
            ends.retain(|end| *end > 0.0 && *end < length);
            ends.sort_by(f64::total_cmp);
            let parts = path.divided(&ends, LENGTH_ACCURACY);
            let nexts: Vec<f64> = parts
                .iter()
                .skip(1)
                .map(|part| part.0)
                .chain([length])
                .collect();
            for ((from, part), to) in parts.iter().zip(nexts) {
                if done + from >= ramp + length - LENGTH_ACCURACY {
                    break;
                }
                let at =
                    |along: f64| (above.min(height + drop) - slope * (done + along)).max(height);
                let mut heights = [at(*from), at(to)];
                let middle = f64::midpoint(*from, to);
                let is_bridge = ranges.iter().any(|[a, b]| *a <= middle && middle <= *b);
                if is_bridge && heights[1] < top {
                    heights = [heights[0].max(top); 2];
                }
                let is_ramp = done + to <= ramp + LENGTH_ACCURACY && drop > 0.0;
                let (speed, role) = if is_ramp {
                    (self.feeds.plunge.max(self.feeds.feed / 2.0), Role::Entry)
                } else {
                    (self.feeds.feed, role)
                };
                self.along(part, heights, speed, role);
            }
            done += length;
        }
    }

    /// Cuts along a line that goes evenly from one height to another.
    pub fn along(&mut self, path: &Path2, [from, to]: [f64; 2], speed: f64, role: Role) {
        let start = path.start();
        self.cut_to(
            Point3::new(start.x, start.y, from),
            self.feeds.plunge,
            Role::Entry,
        );
        let length = path.length(LENGTH_ACCURACY);
        let mut done = 0.0;
        let engagement = self.engagement();
        for curve in path.curves() {
            let before = from + (to - from) * done / length;
            done += curve.length(LENGTH_ACCURACY);
            let after = from + (to - from) * (done / length).min(1.0);
            for lifted in rising(curve, [before, after]) {
                // Offsets of curves that are almost tangent do not meet exactly.
                let start = lifted.start();
                let place = self.route.position();
                if place.is_some_and(|place| place.distance(start) > OPEN) {
                    self.cut_to(start, speed, role);
                }
                self.route.work(lifted, speed, engagement, role);
            }
        }
    }
}

/// How far a point is from a path, and the length up to the nearest point of the path.
fn nearest(path: &Path2, point: Point2) -> (f64, f64) {
    let mut best = (f64::INFINITY, 0.0);
    let mut done = 0.0;
    for curve in path.curves() {
        let sample = curve.closest(point, LENGTH_ACCURACY);
        let distance = sample.point.distance(point);
        if distance < best.0 {
            let before = curve.trim(0.0, sample.parameter);
            let before = before.map_or(0.0, |curve| curve.length(LENGTH_ACCURACY));
            best = (distance, done + before);
        }
        done += curve.length(LENGTH_ACCURACY);
    }
    best
}

/// The same closed path, but it starts after some length.
fn started_at(path: &Path2, length: f64) -> Path2 {
    let mut parts = path.divided(&[length], LENGTH_ACCURACY);
    if parts.len() == 2 {
        parts.rotate_left(1);
    }
    let curves = parts.iter().flat_map(|part| part.1.curves()).cloned();
    Path2::new(curves.collect(), f64::INFINITY).unwrap_or_else(|_| path.clone())
}

/// A curve that goes evenly from one height to another. Those that cannot become lines.
///
/// # References
///
/// - [Helix](https://en.wikipedia.org/wiki/Helix)
fn rising(curve: &Curve2, [from, to]: [f64; 2]) -> Vec<Curve3> {
    let at = |z: f64| Frame {
        origin: Point3::new(0.0, 0.0, z),
        ..Frame::WORLD
    };
    if from == to {
        return vec![curve.lifted(&at(from))];
    }
    let lift =
        |point: Point2, share: f64| Point3::new(point.x, point.y, from + (to - from) * share);
    match curve {
        Curve2::Line(line) => vec![Line::new(lift(line.start, 0.0), lift(line.end, 1.0)).into()],
        Curve2::Arc(arc) => Arc3::new(*arc, at(from), to - from)
            .into_iter()
            .map(Curve3::from)
            .collect(),
        Curve2::Bezier(bezier) => {
            let [a, b, c, d] = bezier.points;
            let points = [
                lift(a, 0.0),
                lift(b, 1.0 / 3.0),
                lift(c, 2.0 / 3.0),
                lift(d, 1.0),
            ];
            vec![Bezier::new(points).into()]
        }
        Curve2::Nurbs(_) => {
            let samples = curve.flatten(LENGTH_ACCURACY);
            let last = (samples.len() - 1).max(1) as f64;
            let points = samples.iter().zip(0..);
            let points: Vec<_> = points
                .map(|(sample, index)| lift(sample.point, f64::from(index) / last))
                .collect();
            let lines = points.windows(2);
            lines
                .map(|pair| Line::new(pair[0], pair[1]).into())
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use slicerin_kernel::Cutter;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    /// Two arcs of an offset that are almost tangent may end a little before they meet.
    #[test]
    fn an_open_joint_is_closed() {
        let lines = [
            Line::new(Point2::new(0.0, 0.0), Point2::new(10.0, 0.0)),
            Line::new(Point2::new(10.0, 0.015), Point2::new(10.0, 5.0)),
        ];
        let path = Path2::new(lines.map(Into::into).to_vec(), 0.02).unwrap();
        let mut way = Way {
            route: Route::default(),
            clearance: 5.0,
            travel: 50.0,
            slope: 0.1,
            feeds: Feeds {
                tool: Tool {
                    number: 1,
                    cutter: Cutter::new(1.0, 0.0).unwrap(),
                    cutting_length: 20.0,
                    length: 40.0,
                    holder_radius: 20.0,
                },
                spindle: 10_000.0,
                feed: 10.0,
                plunge: 5.0,
                depth: 1.0,
            },
        };
        way.arrive(Point2::ORIGIN, 0.0);
        way.along(&path, [-1.0, -2.0], 10.0, Role::Cut);
        let program = way.route.finish();
        let curves: Vec<_> = program
            .steps
            .iter()
            .filter_map(|step| step.motion())
            .collect();
        for pair in curves.windows(2) {
            let gap = pair[0].0.end().distance(pair[1].0.start());
            assert!(gap <= OPEN, "{gap}");
        }
    }
}

//! Exact subdivision of the plane by segments.
//!
//! 1. Equal segments are merged. Those that cancel out are removed.
//! 2. A hierarchy of boxes finds the segments that may touch. Exact predicates decide
//!    whether they do.
//! 3. All vertices are sorted by x and then y. A crossing is never rounded: it is
//!    represented by the two segments that define it. Segments are cut at their
//!    vertices, so the resulting edges only touch at their ends.
//! 4. A vertical line sweeps the edges from left to right and keeps the ones it cuts,
//!    from bottom to top. Each new edge learns how often the loops surround the areas
//!    below and above it.
//! 5. The edges with the inside on one side only are the boundary. Their order around
//!    each vertex, known from the sweep, connects them into loops.
//!
//! Finding the crossings first makes the sweep simple: its order never changes between
//! vertices. The usual algorithm finds them during the sweep, which is faster if few
//! boxes with overlap really cross, but has more special cases.
//!
//! # References
//!
//! - M. I. Shamos and D. Hoey (1976), *Geometric intersection problems*,
//!   [doi:10.1109/SFCS.1976.16](https://doi.org/10.1109/SFCS.1976.16)
//! - S. Pion and A. Fabri (2011), *A generic lazy evaluation scheme for exact geometric
//!   computations*, [doi:10.1016/j.scico.2010.09.003](https://doi.org/10.1016/j.scico.2010.09.003)
//! - [Sweep line algorithm](https://en.wikipedia.org/wiki/Sweep_line_algorithm)

use std::cmp::Ordering;

use super::arrangement::{Edge, Grid, Shape, Tag};
use crate::numeric::{Field, Formula, Interval, Orientation, Rational};
use crate::primitives::exact::{CrossProduct, Crossing, Turn, turn_of_interval};
use crate::primitives::{Bounds2, Point2, orientation};
use crate::spatial::overlapping_pairs;
use crate::topology::{HalfEdge, HalfEdges};

/// Largest width of an interval, in grid steps, whose middle is used as the result.
const MAX_WIDTH: f64 = 1e-3;

/// A directed segment, in grid steps.
#[derive(Debug, Clone, Copy)]
pub(super) struct Segment {
    pub ends: [Point2; 2],
    /// How much crossing it from right to left changes how often each operand
    /// surrounds a point.
    pub windings: [i32; 2],
    pub tag: Tag,
}

/// A segment that runs to the right, or upwards if it is vertical.
#[derive(Debug, Clone, Copy)]
struct Support {
    ends: [Point2; 2],
    /// Vertices at its ends.
    vertices: [u32; 2],
    windings: [i32; 2],
    tag: Tag,
}

/// A vertex of the subdivision.
#[derive(Debug, Clone, Copy)]
enum Vertex {
    /// An end of a segment.
    End(Point2),
    /// Where the lines of two supports cross.
    Crossing {
        supports: [u32; 2],
        /// Contains the exact point.
        interval: [Interval; 2],
    },
}

/// Part of a support between two vertices with nothing in between.
#[derive(Debug, Clone, Copy)]
struct Piece {
    /// Ranks of its ends, the left one first.
    ends: [u32; 2],
    support: u32,
    windings: [i32; 2],
    tag: Tag,
}

/// What the sweep finds out about each piece.
#[derive(Debug, Clone, Copy, Default)]
struct Sides {
    /// How often each operand surrounds the area below and the area above.
    below: [i32; 2],
    above: [i32; 2],
}

/// The plane divided by segments.
pub(super) struct Subdivision {
    supports: Vec<Support>,
    /// Sorted by x and then y, without repetitions.
    vertices: Vec<Vertex>,
    /// Sorted by their left end, and from bottom to top around it.
    pieces: Vec<Piece>,
    sides: Vec<Sides>,
    /// The piece under each piece when it appeared in the sweep.
    under: Vec<Option<u32>>,
    /// For each vertex, the pieces that end there, from bottom to top.
    arriving: Vec<u32>,
    /// Where the arriving pieces of each vertex start in the list, and the total.
    first_arriving: Vec<usize>,
}

impl Subdivision {
    pub fn new(segments: Vec<Segment>) -> Self {
        let (supports, mut vertices) = merge_segments(segments);
        let mut cuts = Vec::new();
        find_cuts(&supports, &mut vertices, &mut cuts);
        let (vertices, ranks) = sort_vertices(&supports, &vertices);
        let pieces = cut_supports(&supports, &ranks, &mut cuts);
        let mut subdivision = Self {
            supports,
            sides: vec![Sides::default(); pieces.len()],
            under: vec![None; pieces.len()],
            arriving: Vec::with_capacity(pieces.len()),
            first_arriving: Vec::with_capacity(vertices.len() + 1),
            vertices,
            pieces,
        };
        subdivision.sweep();
        subdivision
    }

    /// Step 4: a line that stops at every vertex.
    fn sweep(&mut self) {
        let mut line: Vec<u32> = Vec::new();
        let mut first = 0;
        for rank in 0..self.vertices.len() {
            let departing = self.pieces[first..]
                .iter()
                .take_while(|piece| piece.ends[0] as usize == rank);
            let last = first + departing.count();
            // The pieces that arrive are neighbours, because nothing is between them.
            let low = line.partition_point(|&piece| self.is_under(piece, rank));
            let arrive = |&&piece: &&u32| self.pieces[piece as usize].ends[1] as usize == rank;
            let count = line[low..].iter().take_while(arrive).count();
            self.first_arriving.push(self.arriving.len());
            self.arriving.extend(&line[low..low + count]);

            let mut under = low.checked_sub(1).map(|index| line[index]);
            for index in first..last {
                let below = under.map_or([0; 2], |piece| self.sides[piece as usize].above);
                let windings = self.pieces[index].windings;
                self.sides[index] = Sides {
                    below,
                    above: [below[0] + windings[0], below[1] + windings[1]],
                };
                self.under[index] = under;
                under = Some(index as u32);
            }
            line.splice(low..low + count, first as u32..last as u32);
            first = last;
        }
        self.first_arriving.push(self.arriving.len());
        debug_assert!(line.is_empty(), "every piece ends at a vertex");
    }

    /// Whether a piece that the sweep line cuts passes under a vertex.
    fn is_under(&self, piece: u32, rank: usize) -> bool {
        let piece = &self.pieces[piece as usize];
        if piece.ends[1] as usize == rank {
            return false;
        }
        let support = &self.supports[piece.support as usize];
        let turn = turn_to(&self.supports, support, &self.vertices[rank]);
        debug_assert_ne!(turn, Orientation::Collinear, "supports are cut there");
        turn == Orientation::CounterClockwise
    }

    /// Step 5: the loops around the area where `is_inside` holds.
    pub fn boundary(&self, is_inside: impl Fn([i32; 2]) -> bool, grid: &Grid) -> Vec<Shape> {
        // The half-edge of each piece with the inside on its left.
        let inner: Vec<Option<HalfEdge>> = (0..self.pieces.len())
            .map(|index| {
                let Sides { below, above } = self.sides[index];
                match (is_inside(below), is_inside(above)) {
                    (false, true) => Some(HalfEdge::forward(index)),
                    (true, false) => Some(HalfEdge::backward(index)),
                    _ => None,
                }
            })
            .collect();
        let connections = self.connect(&inner);
        let points: Vec<Point2> = self.vertices.iter().map(|v| self.locate(v, grid)).collect();

        // The nearest piece of the boundary at or under each piece. Those in between
        // have the same side, inside or outside, on both sides, so the area just
        // above that piece is connected with the area just under this one.
        let mut nearest: Vec<Option<u32>> = vec![None; self.pieces.len()];
        let mut shape_of: Vec<Option<usize>> = vec![None; self.pieces.len()];
        let mut shapes: Vec<Shape> = Vec::new();
        for index in 0..self.pieces.len() {
            let under = self.under[index].and_then(|piece| nearest[piece as usize]);
            let Some(start) = inner[index] else {
                nearest[index] = under;
                continue;
            };
            nearest[index] = Some(index as u32);
            if shape_of[index].is_some() {
                continue;
            }
            // Pieces are visited from left to right and upwards, so this one is the
            // lowest at the leftmost vertex of its loop. If the inside is above, the
            // loop is an outer boundary. If not, it is a hole of the shape under it.
            let shape = if start.is_forward() {
                shapes.push(Vec::new());
                Some(shapes.len() - 1)
            } else {
                under.and_then(|piece| shape_of[piece as usize])
            };
            let edges = connections.cycle(start).map(|half_edge| {
                shape_of[half_edge.edge()] = shape;
                let piece = &self.pieces[half_edge.edge()];
                let [left, right] = piece.ends.map(|rank| points[rank as usize]);
                let (start, end) = if half_edge.is_forward() {
                    (left, right)
                } else {
                    (right, left)
                };
                Edge {
                    start,
                    end,
                    chord: piece.tag.chord(),
                }
            });
            let edges = edges.collect();
            if let Some(shape) = shape {
                shapes[shape].push(edges);
            }
        }
        shapes
    }

    /// Connects the pieces of the boundary at each vertex.
    fn connect(&self, inner: &[Option<HalfEdge>]) -> HalfEdges {
        let mut connections = HalfEdges::new(self.pieces.len());
        let mut outgoing = Vec::new();
        let mut first = 0;
        for rank in 0..self.vertices.len() {
            outgoing.clear();
            // Counter-clockwise: upwards on the right, then downwards on the left.
            while first < self.pieces.len() && self.pieces[first].ends[0] as usize == rank {
                outgoing.push(HalfEdge::forward(first));
                first += 1;
            }
            let arriving = self.first_arriving[rank]..self.first_arriving[rank + 1];
            let arriving = self.arriving[arriving].iter().rev();
            outgoing.extend(arriving.map(|&piece| HalfEdge::backward(piece as usize)));
            outgoing.retain(|half_edge| inner[half_edge.edge()].is_some());
            connections.add_vertex(&outgoing);
        }
        connections
    }

    /// The position of a vertex in mm. This is the only place where crossings are
    /// rounded.
    fn locate(&self, vertex: &Vertex, grid: &Grid) -> Point2 {
        grid.restore(match vertex {
            Vertex::End(point) => *point,
            Vertex::Crossing { supports, interval } => {
                if interval.iter().all(|i| i.width() <= MAX_WIDTH) {
                    Point2::new(interval[0].midpoint(), interval[1].midpoint())
                } else {
                    let [x, y] = exact_crossing(&self.supports, *supports);
                    Point2::new(x.to_f64(), y.to_f64())
                }
            }
        })
    }
}

/// Step 1. Returns the segments that remain, and the vertices at their ends, sorted.
fn merge_segments(mut segments: Vec<Segment>) -> (Vec<Support>, Vec<Vertex>) {
    segments.retain(|segment| segment.ends[0] != segment.ends[1]);
    for segment in &mut segments {
        let [start, end] = segment.ends;
        if compare_points(start, end) == Ordering::Greater {
            segment.ends = [end, start];
            segment.windings = segment.windings.map(|winding| -winding);
        }
    }
    segments.sort_unstable_by(|a, b| {
        compare_points(a.ends[0], b.ends[0])
            .then_with(|| compare_points(a.ends[1], b.ends[1]))
            .then_with(|| a.tag.cmp(&b.tag))
    });
    let equal = segments.chunk_by(|a, b| a.ends == b.ends);
    let mut supports: Vec<Support> = equal
        .map(|equal| Support {
            ends: equal[0].ends,
            vertices: [0; 2],
            windings: add_windings(equal.iter().map(|segment| segment.windings)),
            tag: equal[0].tag,
        })
        .filter(|support| support.windings != [0; 2])
        .collect();

    // Only the ends of what remains are vertices. Others could be in the middle of a
    // support without cutting it.
    let mut points: Vec<Point2> = supports.iter().flat_map(|support| support.ends).collect();
    points.sort_unstable_by(|a, b| compare_points(*a, *b));
    points.dedup();
    let mut start = 0;
    for support in &mut supports {
        while points[start] != support.ends[0] {
            start += 1;
        }
        let is_before = |&point: &Point2| compare_points(point, support.ends[1]).is_lt();
        let end = points.partition_point(is_before);
        support.vertices = [start as u32, end as u32];
    }
    (supports, points.into_iter().map(Vertex::End).collect())
}

fn add_windings(windings: impl Iterator<Item = [i32; 2]>) -> [i32; 2] {
    windings.fold([0; 2], |sum, windings| {
        [sum[0] + windings[0], sum[1] + windings[1]]
    })
}

/// Step 2. Adds a vertex for each crossing, and a cut `(support, vertex)` for each vertex
/// inside a support.
fn find_cuts(supports: &[Support], vertices: &mut Vec<Vertex>, cuts: &mut Vec<(u32, u32)>) {
    let boxes: Vec<Bounds2> = supports
        .iter()
        .map(|support| {
            Bounds2::from_point(support.ends[0]).union(Bounds2::from_point(support.ends[1]))
        })
        .collect();
    overlapping_pairs(&boxes, |i, j| {
        let (a, b) = (&supports[i], &supports[j]);
        // On which side of `other` each end of `support` is.
        let sides = |support: &Support, other: &Support| {
            [0, 1].map(|end| {
                if other.vertices.contains(&support.vertices[end]) {
                    Orientation::Collinear
                } else {
                    orientation(other.ends[0], other.ends[1], support.ends[end])
                }
            })
        };
        let of_b = sides(b, a);
        if of_b[0] == of_b[1] && of_b[0] != Orientation::Collinear {
            return;
        }
        let of_a = sides(a, b);
        if of_a[0] == of_a[1] && of_a[0] != Orientation::Collinear {
            return;
        }
        let is_on = |side: &Orientation| *side == Orientation::Collinear;
        if !of_a.iter().chain(&of_b).any(is_on) {
            let id = vertices.len() as u32;
            let supports = [i as u32, j as u32];
            let interval = Crossing::evaluate(&crossing_inputs(a, b).map(Interval::exactly));
            vertices.push(Vertex::Crossing { supports, interval });
            cuts.extend(supports.map(|support| (support, id)));
            return;
        }
        // Ends on the line of the other support. The numbers of the vertices are
        // sorted by position, so they tell whether the end is inside.
        for (support, other, sides, index) in [(a, b, of_a, j), (b, a, of_b, i)] {
            for (side, vertex) in sides.iter().zip(support.vertices) {
                let [start, end] = other.vertices;
                if is_on(side) && start < vertex && vertex < end {
                    cuts.push((index as u32, vertex));
                }
            }
        }
    });
}

/// First part of step 3. Returns the sorted vertices without repetitions, and the
/// position of each of the original ones.
fn sort_vertices(supports: &[Support], vertices: &[Vertex]) -> (Vec<Vertex>, Vec<u32>) {
    let mut order: Vec<u32> = (0..vertices.len() as u32).collect();
    let compare = |&a: &u32, &b: &u32| {
        compare_vertices(supports, &vertices[a as usize], &vertices[b as usize])
    };
    // The ends are sorted already, and a stable sort takes advantage of it.
    order.sort_by(compare);
    let mut sorted: Vec<Vertex> = Vec::with_capacity(vertices.len());
    let mut ranks = vec![0; vertices.len()];
    for same in order.chunk_by(|a, b| compare(a, b) == Ordering::Equal) {
        for &vertex in same {
            ranks[vertex as usize] = sorted.len() as u32;
        }
        // The ends come first, because they are added first and the sort is stable. Of the
        // crossings, the order in which they were found must not decide which one is rounded.
        let first = same.iter().map(|&vertex| vertices[vertex as usize]);
        let first = first.min_by_key(|vertex| match vertex {
            Vertex::End(_) => [0; 2],
            Vertex::Crossing { supports, .. } => supports.map(|support| support + 1),
        });
        sorted.extend(first);
    }
    (sorted, ranks)
}

/// Second part of step 3. Pieces that coincide are merged as in step 1.
fn cut_supports(supports: &[Support], ranks: &[u32], cuts: &mut [(u32, u32)]) -> Vec<Piece> {
    for cut in cuts.iter_mut() {
        cut.1 = ranks[cut.1 as usize];
    }
    cuts.sort_unstable();
    let mut pieces = Vec::with_capacity(supports.len() + cuts.len());
    let mut cuts = cuts.iter().peekable();
    for (index, support) in supports.iter().enumerate() {
        let [mut start, last] = support.vertices.map(|vertex| ranks[vertex as usize]);
        let inside = std::iter::from_fn(|| cuts.next_if(|cut| cut.0 as usize == index));
        for end in inside.map(|cut| cut.1).chain([last]) {
            if end != start {
                pieces.push(Piece {
                    ends: [start, end],
                    support: index as u32,
                    windings: support.windings,
                    tag: support.tag,
                });
                start = end;
            }
        }
    }
    pieces.sort_unstable_by_key(|piece| (piece.ends, piece.tag, piece.support));
    let equal = pieces.chunk_by(|a, b| a.ends == b.ends);
    let mut merged: Vec<Piece> = equal
        .map(|equal| Piece {
            windings: add_windings(equal.iter().map(|piece| piece.windings)),
            ..equal[0]
        })
        .filter(|piece| piece.windings != [0; 2])
        .collect();
    for around in merged.chunk_by_mut(|a, b| a.ends[0] == b.ends[0]) {
        around.sort_unstable_by(|a, b| compare_slopes(supports, a, b));
    }
    merged
}

/// By x and then y.
fn compare_points(a: Point2, b: Point2) -> Ordering {
    a.x.total_cmp(&b.x).then(a.y.total_cmp(&b.y))
}

/// By x and then y, exactly.
fn compare_vertices(supports: &[Support], a: &Vertex, b: &Vertex) -> Ordering {
    let interval = |vertex: &Vertex| match vertex {
        Vertex::End(point) => [point.x, point.y].map(Interval::point),
        Vertex::Crossing { interval, .. } => *interval,
    };
    let ([ax, ay], [bx, by]) = (interval(a), interval(b));
    // `None` if they do not settle it. If x is equal, y decides.
    let filtered = ax.compare(bx).and_then(|order| match order {
        Ordering::Equal => ay.compare(by),
        _ => Some(order),
    });
    let value = |vertex: &Vertex| match vertex {
        Vertex::End(point) => [point.x, point.y].map(Rational::exactly),
        Vertex::Crossing { supports: s, .. } => exact_crossing(supports, *s),
    };
    decide(filtered, || {
        let ([ax, ay], [bx, by]) = (value(a), value(b));
        ax.minus(&bx).sign().then_with(|| ay.minus(&by).sign())
    })
}

/// From the lowest to the highest direction of two pieces that start together.
fn compare_slopes(supports: &[Support], a: &Piece, b: &Piece) -> Ordering {
    if a.support == b.support {
        return Ordering::Equal;
    }
    let inputs = crossing_inputs(&supports[a.support as usize], &supports[b.support as usize]);
    let [product] = CrossProduct::evaluate(&inputs.map(Interval::exactly));
    let exactly = || {
        let [product] = CrossProduct::evaluate(&inputs.map(Rational::exactly));
        product.sign()
    };
    decide(product.sign(), exactly).reverse()
}

/// On which side of a support a vertex is.
fn turn_to(supports: &[Support], support: &Support, vertex: &Vertex) -> Orientation {
    let [a, b] = support.ends;
    match vertex {
        Vertex::End(point) => orientation(a, b, *point),
        Vertex::Crossing {
            supports: crossed,
            interval,
        } => decide(turn_of_interval(a, b, *interval), || {
            let [x, y] = exact_crossing(supports, *crossed);
            let [ax, ay, bx, by] = [a.x, a.y, b.x, b.y].map(Rational::exactly);
            let [turn] = Turn::evaluate(&[ax, ay, bx, by, x, y]);
            turn.sign().into()
        }),
    }
}

/// The decision made with intervals, or with exact numbers if they do not settle it.
fn decide<T>(filtered: Option<T>, exactly: impl FnOnce() -> T) -> T {
    #[cfg(test)]
    {
        decisions::ALL.set(decisions::ALL.get() + 1);
        decisions::EXACT.set(decisions::EXACT.get() + usize::from(filtered.is_none()));
    }
    filtered.unwrap_or_else(exactly)
}

fn exact_crossing(supports: &[Support], [a, b]: [u32; 2]) -> [Rational; 2] {
    let inputs = crossing_inputs(&supports[a as usize], &supports[b as usize]);
    Crossing::evaluate(&inputs.map(Rational::exactly))
}

fn crossing_inputs(a: &Support, b: &Support) -> [f64; 8] {
    let ([a, b], [c, d]) = (a.ends, b.ends);
    [a.x, a.y, b.x, b.y, c.x, c.y, d.x, d.y]
}

/// How many decisions were made, and how many of them needed exact numbers. Only
/// counted in tests.
#[cfg(test)]
pub(crate) mod decisions {
    use std::cell::Cell;

    thread_local! {
        pub static ALL: Cell<usize> = const { Cell::new(0) };
        pub static EXACT: Cell<usize> = const { Cell::new(0) };
    }
}

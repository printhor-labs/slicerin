//! Lines without gaps that never stop: one bead for each connected area.
//!
//! Lines that go back and forth cannot fill an area with holes or corners in one go. Here a strip as wide as a bead stays
//! free along the edge. The lines fill what is inside it, and the nozzle goes from one group of lines to the next along
//! the strip, printing all the way.
//!
//! The strip and the lines are a graph: its joints are vertices and what is between them are edges. The bead has to pass
//! along every edge, and passes twice along some, or there would be no such way. An edge with two passes gets half of the
//! material in each, so the layer has neither gaps nor too much material.

use std::collections::BTreeMap;

use slicerin_kernel::{
    Curve as _, Curve2, Join, Line, Outline, Path2, Point2, Region2, RegionError, Rotation2,
    Tolerance,
};

use crate::bead::Bead;
use crate::infill::{self, Chain};

/// How far apart two loops, or a loop and a line, can be joined, in multiples of the distance between beads. Lines end one
/// distance from the strip, so any loop next to lines has some of them nearer than this.
const REACH: f64 = 3.0;

/// Widths that differ less than this are the same, in mm.
const SAME_WIDTH: f64 = 1e-3;

/// A part of a curve between two joints. The bead can follow it in both directions.
#[derive(Debug, Clone, Copy)]
struct Edge {
    joints: [usize; 2],
    /// The curve and the parameters of both joints.
    curve: usize,
    range: [f64; 2],
    length: f64,
    /// Distance to the neighbours that fills the layer with one pass, in mm.
    spacing: f64,
    is_double: bool,
}

/// The joints and what is between them. The edges of the loops come first, and each starts at the joint with its number.
struct Graph<'a> {
    bead: Bead,
    tolerance: &'a Tolerance,
    curves: Vec<Curve2>,
    joints: Vec<Point2>,
    edges: Vec<Edge>,
    /// The first edge of each loop, and the end of the last one.
    loops: Vec<[usize; 2]>,
    /// The joints in each square with sides of `REACH` distances.
    cells: BTreeMap<(i64, i64), Vec<usize>>,
}

/// Which joints are connected.
///
/// # References
///
/// - [Disjoint-set data structure](https://en.wikipedia.org/wiki/Disjoint-set_data_structure)
struct Groups(Vec<usize>);

impl Groups {
    fn new(count: usize) -> Self {
        Self((0..count).collect())
    }

    fn of(&mut self, mut joint: usize) -> usize {
        while self.0[joint] != joint {
            self.0[joint] = self.0[self.0[joint]];
            joint = self.0[joint];
        }
        joint
    }

    /// Joins two groups. Returns whether they were different.
    fn join(&mut self, [a, b]: [usize; 2]) -> bool {
        let (a, b) = (self.of(a), self.of(b));
        self.0[a.max(b)] = a.min(b);
        a != b
    }
}

/// Fills an area without gaps, with one bead for each part of it that is connected by more than the width of a bead.
///
/// # References
///
/// - J. Edmonds and E. L. Johnson (1973), *Matching, Euler tours and the Chinese postman*,
///   [doi:10.1007/BF01580113](https://doi.org/10.1007/BF01580113)
/// - [Chinese postman problem](https://en.wikipedia.org/wiki/Chinese_postman_problem)
pub fn solid(
    area: &Region2,
    direction: Rotation2,
    bead: Bead,
    tolerance: &Tolerance,
) -> Result<Vec<Chain>, RegionError> {
    let half = bead.spacing() / 2.0;
    let mut chains = Vec::new();
    for part in area.parts() {
        let part = Region2::from(part.clone());
        let strips = part.offset(-half, Join::Round, tolerance)?.region;
        if strips.is_empty() {
            // It has only room for one bead.
            chains.extend(infill::solid(&part, direction, bead, tolerance)?);
            continue;
        }
        let outline = Outline::new(&part, tolerance.chord);
        for strip in strips.parts() {
            let strip = Region2::from(strip.clone());
            let inside = strip.offset(-half, Join::Round, tolerance)?.region;
            let lines = infill::solid(&inside, direction, bead, tolerance)?;
            let mut graph = Graph::new(&strip, bead, tolerance);
            graph.fit_strip();
            for line in &lines {
                graph.add_lines(line);
            }
            graph.connect(&outline);
            chains.extend(graph.beads());
        }
    }
    Ok(chains)
}

impl<'a> Graph<'a> {
    /// The loops of the strip, in pieces that are at most as long as the distance between beads.
    fn new(strip: &Region2, bead: Bead, tolerance: &'a Tolerance) -> Self {
        let mut graph = Self {
            bead,
            tolerance,
            curves: Vec::new(),
            joints: Vec::new(),
            edges: Vec::new(),
            loops: Vec::new(),
            cells: BTreeMap::new(),
        };
        let spacing = bead.spacing();
        for path in strip.loops() {
            let first = graph.edges.len();
            // A loop needs some joints, also if it is a single curve.
            let fewest = if path.curves().len() < 3 { 3.0 } else { 1.0 };
            for curve in path.curves() {
                let length = curve.length(tolerance.fit);
                let count = (length / spacing).ceil().max(fewest);
                let number = graph.curves.len();
                for index in 0..count as usize {
                    let range = [index as f64 / count, (index + 1) as f64 / count];
                    let joint = graph.add_joint(curve.point(range[0]));
                    graph.edges.push(Edge {
                        joints: [joint, joint + 1],
                        curve: number,
                        range,
                        length: length / count,
                        spacing,
                        is_double: false,
                    });
                }
                graph.curves.push(curve.clone());
            }
            if let Some(last) = graph.edges.last_mut() {
                last.joints[1] = first;
            }
            graph.loops.push([first, graph.edges.len()]);
        }
        graph
    }

    fn cell(&self, point: Point2) -> (i64, i64) {
        let size = REACH * self.bead.spacing();
        let number = |x: f64| (x / size).floor() as i64;
        (number(point.x), number(point.y))
    }

    fn add_joint(&mut self, point: Point2) -> usize {
        let joint = self.joints.len();
        self.joints.push(point);
        self.cells.entry(self.cell(point)).or_default().push(joint);
        joint
    }

    fn add_line(&mut self, joints: [usize; 2], spacing: f64) {
        let [start, end] = joints.map(|joint| self.joints[joint]);
        self.edges.push(Edge {
            joints,
            curve: self.curves.len(),
            range: [0.0, 1.0],
            length: start.distance(end),
            spacing,
            is_double: false,
        });
        self.curves.push(Line::new(start, end).into());
    }

    /// All joints that may be nearer to a point than [`REACH`].
    fn near(&self, point: Point2) -> impl Iterator<Item = usize> {
        let (x, y) = self.cell(point);
        let cells = (x - 1..=x + 1).flat_map(move |x| (y - 1..=y + 1).map(move |y| (x, y)));
        cells.flat_map(|cell| self.cells.get(&cell).into_iter().flatten().copied())
    }

    /// Where there are no lines between two sides of the strip, both together get the material of what is there.
    ///
    /// Beads at a distance `d` from each other, each half a spacing `s` from its edge, have to fill `s + d`, so each gets
    /// half of that. From `2 s` on, there is room for lines between them.
    fn fit_strip(&mut self) {
        let spacing = self.bead.spacing();
        for index in 0..self.edges.len() {
            let Edge { curve, range, .. } = self.edges[index];
            let middle = f64::midpoint(range[0], range[1]);
            let curve = &self.curves[curve];
            let from = curve.point(middle);
            // The material is on the left.
            let Some(along) = curve.derivative(middle).normalized() else {
                continue;
            };
            let across = along.perpendicular();
            let sides = self.near(from).filter(|&side| side != index);
            let distances = sides.filter_map(|side| {
                let [start, end] = self.edges[side].joints.map(|joint| self.joints[joint]);
                let (to, side) = (start - from, end - start);
                let slant = across.cross(side);
                let share = to.cross(across) / slant;
                let distance = to.cross(side) / slant;
                // A parallel side gives no numbers, and is not found.
                ((0.0..=1.0).contains(&share) && distance > 0.0).then_some(distance)
            });
            let distance = distances.fold(f64::INFINITY, f64::min);
            if distance < 2.0 * spacing {
                self.edges[index].spacing = f64::midpoint(spacing, distance);
            }
        }
    }

    /// The joint of the strip that is nearest to a point, and its loop.
    fn on_strip(&self, point: Point2) -> Option<(usize, usize)> {
        let count = self.loops.last()?[1];
        let nearest = |joints: &mut dyn Iterator<Item = usize>| {
            let distance = |joint: usize| point.distance(self.joints[joint]);
            let joints = joints.map(|joint| (joint, distance(joint)));
            joints.min_by(|a, b| a.1.total_cmp(&b.1).then(a.0.cmp(&b.0)))
        };
        let near = nearest(&mut self.near(point).filter(|&joint| joint < count));
        let (joint, _) = near.or_else(|| nearest(&mut (0..count)))?;
        let index = self.loops.partition_point(|range| range[1] <= joint);
        Some((joint, index))
    }

    /// Adds lines that go back and forth, and joins both ends with the strip.
    ///
    /// Where the way from one line to the next leads from one loop to another, they are divided. So each loop has an even
    /// number of ends, and no line needs two passes.
    fn add_lines(&mut self, lines: &Chain) {
        let spacing = lines.bead.spacing();
        let mut last: Option<usize> = None;
        for (index, curve) in lines.path.curves().iter().enumerate() {
            let is_connection = index % 2 == 1;
            if is_connection {
                let ends = [curve.start(), curve.end()].map(|end| self.on_strip(end));
                if ends[0].map(|end| end.1) != ends[1].map(|end| end.1) {
                    self.add_end(last.take());
                    continue;
                }
            }
            let start = last.unwrap_or_else(|| {
                let start = self.add_joint(curve.start());
                self.add_end(Some(start));
                start
            });
            let end = self.add_joint(curve.end());
            self.add_line([start, end], spacing);
            last = Some(end);
        }
        self.add_end(last);
    }

    fn add_end(&mut self, end: Option<usize>) {
        let Some(end) = end else { return };
        if let Some((joint, _)) = self.on_strip(self.joints[end]) {
            self.add_line([end, joint], self.bead.spacing());
        }
    }

    /// Joins loops that no line reaches with what is next to them.
    ///
    /// # References
    ///
    /// - [Kruskal's algorithm](https://en.wikipedia.org/wiki/Kruskal%27s_algorithm)
    fn connect(&mut self, area: &Outline) {
        let mut groups = Groups::new(self.joints.len());
        for edge in &self.edges {
            groups.join(edge.joints);
        }
        let first = groups.of(0);
        if (0..self.joints.len()).all(|joint| groups.of(joint) == first) {
            return;
        }
        let reach = REACH * self.bead.spacing();
        let on_strip = self.loops.last().map_or(0, |range| range[1]);
        let mut pairs = Vec::new();
        for joint in 0..on_strip {
            let from = self.joints[joint];
            for other in self.near(from) {
                let distance = from.distance(self.joints[other]);
                if distance <= reach && groups.of(joint) != groups.of(other) {
                    pairs.push((distance, joint, other));
                }
            }
        }
        pairs.sort_by(|a, b| a.0.total_cmp(&b.0).then((a.1, a.2).cmp(&(b.1, b.2))));
        for (_, joint, other) in pairs {
            let line = Line::new(self.joints[joint], self.joints[other]);
            if groups.of(joint) != groups.of(other) && area.contains_segment(line) {
                groups.join([joint, other]);
                self.add_line([joint, other], self.bead.spacing());
            }
        }
    }

    /// The edges at each joint.
    fn neighbours(&self, is_used: impl Fn(usize) -> bool) -> Vec<Vec<usize>> {
        let mut neighbours = vec![Vec::new(); self.joints.len()];
        for (index, edge) in self.edges.iter().enumerate() {
            if is_used(index) {
                for joint in edge.joints {
                    neighbours[joint].push(index);
                }
            }
        }
        neighbours
    }

    /// The other end of an edge.
    fn across(&self, edge: usize, joint: usize) -> usize {
        let [a, b] = self.edges[edge].joints;
        if a == joint { b } else { a }
    }

    /// Chooses the edges with two passes, so that a way along all of them exists, and returns where the way through each
    /// connected part starts.
    ///
    /// Such a way needs an even number of passes at each joint, except for its two ends. In a tree, the edges that do
    /// this are known: those with an odd number of odd joints beyond them. The tree prefers the strip to the lines. In a loop, all
    /// edges can change between one and two passes at once, which gives the shorter of both choices. At last, the longest
    /// stretch with two passes gets only one, and its ends are those of the way.
    ///
    /// # References
    ///
    /// - J. Edmonds and E. L. Johnson (1973), *Matching, Euler tours and the Chinese postman*,
    ///   [doi:10.1007/BF01580113](https://doi.org/10.1007/BF01580113)
    /// - [Chinese postman problem](https://en.wikipedia.org/wiki/Chinese_postman_problem)
    fn double(&mut self) -> Vec<usize> {
        let count = self.joints.len();
        let on_strip = self.loops.last().map_or(0, |range| range[1]);
        let mut groups = Groups::new(count);
        let mut is_tree = vec![false; self.edges.len()];
        // The loops come first, then what is short: the ends of lines and the connections.
        let mut order: Vec<usize> = (0..self.edges.len()).collect();
        order[on_strip..].sort_by(|&a, &b| {
            let lengths = [a, b].map(|edge| self.edges[edge].length);
            lengths[0].total_cmp(&lengths[1]).then(a.cmp(&b))
        });
        for edge in order {
            is_tree[edge] = groups.join(self.edges[edge].joints);
        }
        let mut is_odd = vec![false; count];
        for joint in self.edges.iter().flat_map(|edge| edge.joints) {
            is_odd[joint] = !is_odd[joint];
        }
        // From each root to the leaves, and then back.
        let tree = self.neighbours(|edge| is_tree[edge]);
        let mut starts: Vec<usize> = (0..count).filter(|&j| groups.of(j) == j).collect();
        let mut visits: Vec<(usize, Option<usize>)> = starts.iter().map(|&j| (j, None)).collect();
        let mut next = 0;
        while let Some(&(joint, from)) = visits.get(next) {
            let edges = tree[joint].iter().filter(|&&edge| Some(edge) != from);
            visits.extend(edges.map(|&edge| (self.across(edge, joint), Some(edge))));
            next += 1;
        }
        for (joint, from) in visits.into_iter().rev() {
            if let (true, Some(edge)) = (is_odd[joint], from) {
                self.edges[edge].is_double = true;
                let parent = self.across(edge, joint);
                is_odd[parent] = !is_odd[parent];
            }
        }
        let mut longest = vec![(0.0, 0..0, 0); starts.len()];
        for [first, end] in self.loops.clone() {
            let edges = &mut self.edges[first..end];
            let length = |is_double: bool| -> f64 {
                let edges = edges.iter().filter(|edge| edge.is_double == is_double);
                edges.map(|edge| edge.length).sum()
            };
            if length(true) > length(false) {
                for edge in edges.iter_mut() {
                    edge.is_double = !edge.is_double;
                }
            }
            // The stretches with two passes, from an edge with one.
            let size = edges.len();
            let Some(single) = edges.iter().position(|edge| !edge.is_double) else {
                continue;
            };
            let root = groups.of(first);
            let Ok(group) = starts.binary_search(&root) else {
                continue;
            };
            let (mut from, mut total) = (single + 1, 0.0);
            for index in single + 1..=single + size {
                let edge = &edges[index % size];
                if edge.is_double {
                    total += edge.length;
                    continue;
                }
                if total > longest[group].0 {
                    longest[group] = (total, from..index, first);
                }
                (from, total) = (index + 1, 0.0);
            }
        }
        for (start, (_, stretch, first)) in starts.iter_mut().zip(longest) {
            let Some(range) = self.loops.iter().find(|range| range[0] == first) else {
                continue;
            };
            let size = range[1] - range[0];
            if !stretch.is_empty() {
                *start = first + stretch.start % size;
            }
            for index in stretch {
                self.edges[first + index % size].is_double = false;
            }
        }
        starts
    }

    /// The beads along all edges, one for each connected part.
    fn beads(mut self) -> Vec<Chain> {
        let starts = self.double();
        let neighbours = self.neighbours(|_| true);
        let passes = self.edges.iter().map(|edge| 1 + u8::from(edge.is_double));
        let mut passes: Vec<u8> = passes.collect();
        let ways = starts
            .into_iter()
            .map(|start| self.way(start, &neighbours, &mut passes));
        let ways: Vec<_> = ways.collect();
        ways.iter().filter_map(|way| self.bead(way)).collect()
    }

    /// A way that uses up all passes of the edges that are connected with a joint. Each edge comes with the joint where the
    /// way enters it.
    ///
    /// # References
    ///
    /// - C. Hierholzer and C. Wiener (1873), *Ueber die Möglichkeit, einen Linienzug ohne Wiederholung und ohne
    ///   Unterbrechung zu umfahren*, [doi:10.1007/BF01442866](https://doi.org/10.1007/BF01442866)
    /// - [Eulerian path](https://en.wikipedia.org/wiki/Eulerian_path#Hierholzer's_algorithm)
    fn way(
        &self,
        start: usize,
        neighbours: &[Vec<usize>],
        passes: &mut [u8],
    ) -> Vec<(usize, usize)> {
        let mut way = Vec::new();
        let mut open = vec![(start, None)];
        while let Some(&(joint, from)) = open.last() {
            let mut free = neighbours[joint].iter().filter(|&&edge| passes[edge] > 0);
            // Turning round on the spot is the last choice.
            let next = free.clone().find(|&&edge| Some(edge) != from);
            if let Some(&edge) = next.or_else(|| free.next()) {
                passes[edge] -= 1;
                open.push((self.across(edge, joint), Some(edge)));
            } else {
                open.pop();
                // It is found from the end to the start, which is as good.
                way.extend(from.map(|edge| (edge, joint)));
            }
        }
        way
    }

    /// The bead along a way. Its width changes over short edges only, so long ones have exactly the material they need.
    fn bead(&self, way: &[(usize, usize)]) -> Option<Chain> {
        let width = |edge: &Edge| {
            let passes = if edge.is_double { 2.0 } else { 1.0 };
            self.bead.with_spacing(edge.spacing / passes).width
        };
        let edges: Vec<&Edge> = way.iter().map(|(edge, _)| &self.edges[*edge]).collect();
        let mut widths = vec![width(edges.first()?)];
        widths.extend(edges.windows(2).map(|pair| {
            let longer = if pair[1].length > pair[0].length {
                1
            } else {
                0
            };
            width(pair[longer])
        }));
        widths.push(width(edges.last()?));

        // Pieces of the same curve with the same width become one again.
        let mut pieces: Vec<(usize, [f64; 2])> = Vec::new();
        let mut kept = vec![widths[0]];
        for (index, (edge, (_, enters))) in edges.iter().zip(way).enumerate() {
            let [from, to] = edge.range;
            let range = if edge.joints[0] == *enters {
                [from, to]
            } else {
                [to, from]
            };
            let is_same = |width: f64| (width - widths[index]).abs() < SAME_WIDTH;
            match (pieces.last_mut(), &kept[..]) {
                (Some((curve, before)), [.., first, _])
                    if *curve == edge.curve
                        && before[1] == range[0]
                        && (before[0] < before[1]) == (range[0] < range[1])
                        && is_same(*first)
                        && is_same(widths[index + 1]) =>
                {
                    before[1] = range[1];
                    kept.pop();
                }
                _ => pieces.push((edge.curve, range)),
            }
            kept.push(widths[index + 1]);
        }
        let curves = pieces.into_iter().filter_map(|(curve, [from, to])| {
            let curve = &self.curves[curve];
            if from < to {
                curve.trim(from, to)
            } else {
                Some(curve.trim(to, from)?.reversed())
            }
        });
        let path = Path2::new(curves.collect(), self.tolerance.fit).ok()?;
        let widest = kept.iter().copied().fold(0.0, f64::max);
        let is_constant = kept.iter().all(|width| widest - width < SAME_WIDTH);
        Some(Chain {
            path,
            bead: self.bead.with_width(widest),
            widths: if is_constant { Vec::new() } else { kept },
        })
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::FRAC_PI_4;

    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::plan::testing::{disc, rectangle};

    const BEAD: Bead = Bead {
        width: 0.45,
        height: 0.2,
    };

    fn filled(area: &Region2) -> Vec<Chain> {
        let direction = Rotation2::from_angle(FRAC_PI_4);
        solid(area, direction, BEAD, &Tolerance::default()).unwrap()
    }

    fn volume(chains: &[Chain]) -> f64 {
        let volume = |chain: &Chain| -> f64 {
            let curves = chain.path.curves();
            if chain.widths.is_empty() {
                return chain.bead.area() * chain.path.length(1e-9);
            }
            assert_eq!(chain.widths.len(), curves.len() + 1);
            let pairs = curves.iter().zip(chain.widths.windows(2));
            let volumes = pairs.map(|(curve, widths)| {
                let width = f64::midpoint(widths[0], widths[1]);
                chain.bead.with_width(width).area() * curve.length(1e-9)
            });
            volumes.sum()
        };
        chains.iter().map(volume).sum()
    }

    fn without(area: &Region2, hole: &Region2) -> Region2 {
        area.difference(hole, &Tolerance::default()).unwrap().region
    }

    /// One bead, inside the area, with its material.
    fn check(name: &str, area: &Region2, accuracy: f64) {
        let chains = filled(area);
        assert_eq!(chains.len(), 1, "{name}");
        let outline = Outline::new(area, 1e-3);
        for curve in chains[0].path.curves() {
            for share in [0.0, 0.5, 1.0] {
                let place = curve.point(share);
                assert_eq!(
                    outline.locate(place),
                    slicerin_kernel::Location::Inside,
                    "{name}"
                );
            }
        }
        let error = volume(&chains) / (area.area(1e-9) * BEAD.height) - 1.0;
        assert!(error.abs() < accuracy, "{name}: {error}");
    }

    #[test]
    fn a_connected_area_gets_one_bead_with_its_volume() {
        let square = rectangle((0.0, 0.0), (30.0, 20.0));
        check("square", &square, 0.03);
        check("disc", &disc((0.0, 0.0), 10.0), 0.03);
        let ring = without(&disc((0.0, 0.0), 10.0), &disc((0.0, 0.0), 4.0));
        check("ring", &ring, 0.03);
        let mut plate = square;
        for x in 0..5 {
            for y in 0..3 {
                let center = (3.0 + 6.0 * f64::from(x), 4.0 + 6.0 * f64::from(y));
                let hole = disc(center, 0.2 + 0.15 * f64::from(x + y));
                plate = without(&plate, &hole);
            }
        }
        check("holes", &plate, 0.05);
        let mut comb = rectangle((0.0, 0.0), (30.0, 20.0));
        for x in 0..5 {
            let x = 4.0 + 5.0 * f64::from(x);
            comb = without(&comb, &rectangle((x, 5.0), (x + 2.0, 21.0)));
        }
        check("comb", &comb, 0.04);
    }

    /// Two sides of the strip without lines between them, also around a hole.
    #[test]
    fn narrow_areas_get_their_volume() {
        for width in [0.5, 0.65, 0.8, 1.0, 1.2, 1.4, 1.7, 2.1] {
            let strip = rectangle((0.0, 0.0), (30.0, width));
            check(&format!("strip {width}"), &strip, 0.08);
            let ring = without(&disc((0.0, 0.0), 10.0), &disc((0.0, 0.0), 10.0 - width));
            check(&format!("ring {width}"), &ring, 0.08);
        }
    }

    #[test]
    fn what_is_apart_or_too_narrow_gets_its_own_bead() {
        let one = rectangle((0.0, 0.0), (5.0, 5.0));
        let other = rectangle((8.0, 0.0), (13.0, 5.0));
        let both = one.union(&other, &Tolerance::default()).unwrap().region;
        assert_eq!(filled(&both).len(), 2);
        let narrow = rectangle((0.0, 0.0), (10.0, 0.3));
        assert!(filled(&narrow).len() <= 1);
        assert!(filled(&Region2::EMPTY).is_empty());
    }
}

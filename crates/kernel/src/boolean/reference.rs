//! The same booleans with `i_overlay`, which rounds crossings to the grid. It is only
//! used in tests, to compare results and speed.

use i_overlay::core::edge_data::{EdgeDataMerge, OverlayEdgeData};
use i_overlay::core::edge_overlay::{EdgeOverlay, InputEdge};
use i_overlay::core::integer::OverlayInt;
use i_overlay::core::overlay::ShapeType;
use i_overlay::i_float::int::point::IntPoint;
use i_overlay::segm::boolean::ShapeCountBoolean;

use super::arrangement::{Arrangement, Edge, Grid, Input, Operand, Operation, Shape, Tag};
use crate::numeric::Orientation;
use crate::primitives::{Point2, orientation};
use crate::topology::FillRule;

impl OverlayEdgeData for Tag {
    type Store = ();

    fn merge(edges: EdgeDataMerge<ShapeCountBoolean, Self>, (): &mut ()) -> Self {
        edges.lhs_data.min(edges.rhs_data)
    }
}

impl Arrangement {
    /// Number of edges, those of the triangles included.
    pub fn edge_count(&self) -> usize {
        let count = |input: &Input| match input {
            Input::Edge { .. } => 1,
            Input::Triangle { .. } => 3,
        };
        self.inputs.iter().map(count).sum()
    }

    /// Does the same as [`solve`](Self::solve).
    pub fn solve_rounded(
        &self,
        operation: Operation,
        fill: FillRule,
        triangles: Orientation,
        step: f64,
    ) -> Vec<Shape> {
        match self.grid(step) {
            Ok(Some(grid)) if grid.extent < f64::from(1 << 30) => {
                self.solve_with::<i32>(operation, fill, triangles, &grid)
            }
            Ok(Some(grid)) => self.solve_with::<i64>(operation, fill, triangles, &grid),
            _ => vec![],
        }
    }

    fn solve_with<I: OverlayInt>(
        &self,
        operation: Operation,
        fill: FillRule,
        triangles: Orientation,
        grid: &Grid,
    ) -> Vec<Shape> {
        let mut overlay = EdgeOverlay::<I, Tag>::new(self.edge_count());
        let to_int = |p: Point2| IntPoint::new(I::from_float(p.x), I::from_float(p.y));
        for input in &self.inputs {
            match *input {
                Input::Edge { ends, tag, operand } => {
                    let [a, b] = ends.map(|end| to_int(grid.snap(end)));
                    let operand = match operand {
                        Operand::First => ShapeType::Subject,
                        Operand::Second => ShapeType::Clip,
                    };
                    overlay.add_edge(InputEdge { a, b, data: tag }, operand);
                }
                Input::Triangle { points, tags } => {
                    let points = points.map(|p| grid.snap(p));
                    let turn = orientation(points[0], points[1], points[2]);
                    if turn == Orientation::Collinear {
                        continue;
                    }
                    for i in 0..3 {
                        let (mut a, mut b) = (to_int(points[i]), to_int(points[(i + 1) % 3]));
                        if turn != triangles {
                            std::mem::swap(&mut a, &mut b);
                        }
                        let data = tags[i];
                        overlay.add_edge(InputEdge { a, b, data }, ShapeType::Subject);
                    }
                }
            }
        }

        let shapes = overlay.build_vector_shapes(operation.into(), fill.into());
        let to_edge = |edge: &i_overlay::vector::edge::DataVectorEdge<I, Tag>| Edge {
            start: grid.restore(Point2::new(edge.a.x.to_f64(), edge.a.y.to_f64())),
            end: grid.restore(Point2::new(edge.b.x.to_f64(), edge.b.y.to_f64())),
            chord: edge.data.chord(),
        };
        let to_loop = |edges: &Vec<_>| edges.iter().map(to_edge).collect();
        shapes
            .iter()
            .map(|loops| loops.iter().map(to_loop).collect())
            .collect()
    }
}

impl From<Operation> for i_overlay::core::overlay_rule::OverlayRule {
    fn from(operation: Operation) -> Self {
        match operation {
            Operation::Union => Self::Union,
            Operation::Intersection => Self::Intersect,
            Operation::Difference => Self::Difference,
            Operation::SymmetricDifference => Self::Xor,
        }
    }
}

impl From<FillRule> for i_overlay::core::fill_rule::FillRule {
    fn from(rule: FillRule) -> Self {
        match rule {
            FillRule::EvenOdd => Self::EvenOdd,
            FillRule::NonZero => Self::NonZero,
            FillRule::Positive => Self::Positive,
        }
    }
}

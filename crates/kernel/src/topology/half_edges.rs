//! Half-edges: how the edges of a drawing are connected.

/// One direction of an edge: edge `e` has the half-edges `2 e` and `2 e + 1`, which run
/// in opposite directions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct HalfEdge(u32);

impl HalfEdge {
    /// The half-edge that runs from the start of an edge to its end.
    pub fn forward(edge: usize) -> Self {
        Self(2 * edge as u32)
    }

    /// The half-edge that runs from the end of an edge to its start.
    pub fn backward(edge: usize) -> Self {
        Self(2 * edge as u32 + 1)
    }

    /// The same edge in the other direction.
    pub fn twin(self) -> Self {
        Self(self.0 ^ 1)
    }

    /// The edge it is part of.
    pub fn edge(self) -> usize {
        self.0 as usize / 2
    }

    /// Whether it runs from the start of its edge to its end.
    pub fn is_forward(self) -> bool {
        self.0.is_multiple_of(2)
    }

    fn index(self) -> usize {
        self.0 as usize
    }
}

/// The faces of a planar drawing, given only by the order of the edges around each
/// vertex. It has no coordinates.
///
/// # References
///
/// - [Doubly connected edge list](https://en.wikipedia.org/wiki/Doubly_connected_edge_list)
/// - D. E. Muller and F. P. Preparata (1978), *Finding the intersection of two convex
///   polyhedra*, [doi:10.1016/0304-3975(78)90051-8](https://doi.org/10.1016/0304-3975(78)90051-8)
#[derive(Debug)]
pub(crate) struct HalfEdges {
    next: Vec<HalfEdge>,
}

impl HalfEdges {
    /// Creates the structure for a number of edges. Every half-edge must later be
    /// passed to [`add_vertex`](Self::add_vertex) once.
    pub fn new(edges: usize) -> Self {
        let unknown = |index| HalfEdge(index as u32);
        Self {
            next: (0..2 * edges).map(unknown).collect(),
        }
    }

    /// Connects the half-edges that start at a vertex, given counter-clockwise.
    ///
    /// Whoever arrives along the twin of one of them, with a face on the left,
    /// continues along the previous one in this order.
    pub fn add_vertex(&mut self, outgoing: &[HalfEdge]) {
        let previous = outgoing.iter().cycle().skip(outgoing.len().max(1) - 1);
        for (half_edge, previous) in outgoing.iter().zip(previous) {
            self.next[half_edge.twin().index()] = *previous;
        }
    }

    /// The half-edges around the face to the left of one, starting with it.
    pub fn cycle(&self, start: HalfEdge) -> impl Iterator<Item = HalfEdge> {
        let next = move |half_edge: &HalfEdge| {
            let next = self.next[half_edge.index()];
            (next != start).then_some(next)
        };
        std::iter::successors(Some(start), next)
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    /// A square 0, 1, 2, 3 whose edge `i` starts at vertex `i`, with the diagonal 4 from
    /// 0 to 2.
    #[test]
    fn a_diagonal_divides_a_square_into_two_triangles() {
        let (forward, backward) = (HalfEdge::forward, HalfEdge::backward);
        let mut square = HalfEdges::new(5);
        square.add_vertex(&[forward(0), forward(4), backward(3)]);
        square.add_vertex(&[forward(1), backward(0)]);
        square.add_vertex(&[forward(2), backward(4), backward(1)]);
        square.add_vertex(&[forward(3), backward(2)]);
        let cycle = |start| square.cycle(start).collect::<Vec<_>>();
        assert_eq!(cycle(forward(0)), [forward(0), forward(1), backward(4)]);
        assert_eq!(cycle(forward(4)), [forward(4), forward(2), forward(3)]);
        let outside = [backward(0), backward(3), backward(2), backward(1)];
        assert_eq!(cycle(backward(0)), outside);
    }
}

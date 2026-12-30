//! How the edges of a triangle mesh are connected.

/// The partner of a half-edge that has none.
const NONE: u32 = u32::MAX;

/// What is wrong at an edge or a vertex of a mesh.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DefectKind {
    /// An edge with a triangle on one side only: there is a hole.
    OpenEdge,
    /// An edge whose two triangles face opposite sides.
    MisorientedEdge,
    /// An edge with more than two triangles.
    CrowdedEdge,
    /// A vertex where parts of the surface touch without sharing an edge.
    PinchedVertex,
}

/// The half-edges of a triangle mesh. It has no coordinates.
///
/// Half-edge `3 t + i` runs from vertex `i` of triangle `t` to the next one. Its next
/// half-edge follows from its number, so only its partner in the neighbouring triangle,
/// which runs in the opposite direction, is stored. This is known as a corner table.
///
/// # References
///
/// - [Doubly connected edge list](https://en.wikipedia.org/wiki/Doubly_connected_edge_list)
/// - J. Rossignac (2001), *3D compression made simple: Edgebreaker with Zip&Wrap on a
///   corner-table*,
///   [doi:10.1109/SMA.2001.923399](https://doi.org/10.1109/SMA.2001.923399)
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct TriangleEdges {
    twins: Vec<u32>,
    /// One half-edge of each edge that does not have exactly two triangles with the
    /// same orientation.
    defects: Vec<(DefectKind, usize)>,
}

impl TriangleEdges {
    /// Connects triangles given by the numbers of their vertices, which must be
    /// different in each triangle.
    ///
    /// Where several pairs of triangles share an edge, any triangle is connected with
    /// any one of the opposite direction. The surface is then closed, although its
    /// parts may be connected differently than intended.
    pub fn new(triangles: &[[u32; 3]]) -> Self {
        let count = 3 * triangles.len();
        assert!(count < NONE as usize, "too many triangles");
        let mut edges: Vec<([u32; 2], bool, u32)> = Vec::with_capacity(count);
        for half_edge in 0..count {
            let [start, end] = ends(triangles, half_edge);
            let key = [start.min(end), start.max(end)];
            edges.push((key, start > end, half_edge as u32));
        }
        edges.sort_unstable();

        let mut twins = vec![NONE; count];
        let mut defects = Vec::new();
        for edge in edges.chunk_by(|a, b| a.0 == b.0) {
            let (forward, backward) = edge.split_at(edge.partition_point(|edge| !edge.1));
            for (a, b) in forward.iter().zip(backward) {
                twins[a.2 as usize] = b.2;
                twins[b.2 as usize] = a.2;
            }
            let kind = match (forward.len(), backward.len()) {
                (1, 1) => continue,
                (1, 0) | (0, 1) => DefectKind::OpenEdge,
                (2, 0) | (0, 2) => DefectKind::MisorientedEdge,
                _ => DefectKind::CrowdedEdge,
            };
            defects.push((kind, edge[0].2 as usize));
        }
        Self { twins, defects }
    }

    /// The same edge seen from the neighbouring triangle, if there is one.
    pub fn twin(&self, half_edge: usize) -> Option<usize> {
        let twin = self.twins[half_edge];
        (twin != NONE).then_some(twin as usize)
    }

    /// The half-edges without a neighbour.
    pub fn unpaired(&self) -> impl Iterator<Item = usize> {
        (0..self.twins.len()).filter(|&half_edge| self.twins[half_edge] == NONE)
    }

    /// The edges with a defect, each with one of its half-edges.
    pub fn edge_defects(&self) -> &[(DefectKind, usize)] {
        &self.defects
    }

    /// The vertices where the triangles around them form more than one fan, sorted.
    /// Vertices of crowded or misoriented edges are left out, because the defect is the
    /// edge.
    ///
    /// # References
    ///
    /// - A. Guéziec et al. (2001), *Cutting and stitching: converting sets of polygons
    ///   to manifold surfaces*,
    ///   [doi:10.1109/2945.928166](https://doi.org/10.1109/2945.928166)
    pub fn pinched_vertices(&self, triangles: &[[u32; 3]], vertices: usize) -> Vec<u32> {
        let mut fans = vec![0_u32; vertices];
        let mut visited = vec![false; self.twins.len()];
        // Open fans start at a border, and the others anywhere.
        for start in self.unpaired().chain(0..self.twins.len()) {
            if visited[start] {
                continue;
            }
            fans[ends(triangles, start)[0] as usize] += 1;
            let mut current = Some(start);
            while let Some(half_edge) = current.filter(|&half_edge| !visited[half_edge]) {
                visited[half_edge] = true;
                current = self.twin(previous(half_edge));
            }
        }
        for &(kind, half_edge) in &self.defects {
            if kind != DefectKind::OpenEdge {
                for vertex in ends(triangles, half_edge) {
                    fans[vertex as usize] = 0;
                }
            }
        }
        let is_pinched = |&vertex: &u32| fans[vertex as usize] > 1;
        (0..vertices as u32).filter(is_pinched).collect()
    }

    /// Number of parts of the surface that are not connected by edges.
    pub fn components(&self) -> usize {
        let numbers = self.component_numbers(|_| true);
        numbers.into_iter().max().map_or(0, |last| last + 1)
    }

    /// For each triangle, the number of the connected part of the surface to which it belongs. Parts
    /// are only connected across half-edges that `is_crossed` accepts.
    ///
    /// # References
    ///
    /// - [Component](https://en.wikipedia.org/wiki/Component_(graph_theory))
    pub fn component_numbers(&self, is_crossed: impl Fn(usize) -> bool) -> Vec<usize> {
        const UNKNOWN: usize = usize::MAX;
        let mut numbers = vec![UNKNOWN; self.twins.len() / 3];
        let mut pending = Vec::new();
        let mut count = 0;
        for start in 0..numbers.len() {
            if numbers[start] != UNKNOWN {
                continue;
            }
            numbers[start] = count;
            pending.push(start);
            while let Some(triangle) = pending.pop() {
                for half_edge in 3 * triangle..3 * triangle + 3 {
                    let Some(twin) = self.twin(half_edge).filter(|_| is_crossed(half_edge)) else {
                        continue;
                    };
                    if numbers[twin / 3] == UNKNOWN {
                        numbers[twin / 3] = count;
                        pending.push(twin / 3);
                    }
                }
            }
            count += 1;
        }
        numbers
    }
}

/// The vertices where a half-edge starts and ends.
pub(crate) fn ends(triangles: &[[u32; 3]], half_edge: usize) -> [u32; 2] {
    let (triangle, corner) = (triangles[half_edge / 3], half_edge % 3);
    [triangle[corner], triangle[(corner + 1) % 3]]
}

/// The half-edge before one in its triangle.
fn previous(half_edge: usize) -> usize {
    half_edge - half_edge % 3 + (half_edge + 2) % 3
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    const TETRAHEDRON: [[u32; 3]; 4] = [[0, 2, 1], [0, 1, 3], [1, 2, 3], [2, 0, 3]];

    fn shifted(by: impl Fn(u32) -> u32) -> Vec<[u32; 3]> {
        let other = TETRAHEDRON.map(|triangle| triangle.map(&by));
        TETRAHEDRON.into_iter().chain(other).collect()
    }

    fn kinds(edges: &TriangleEdges) -> Vec<DefectKind> {
        edges.edge_defects().iter().map(|defect| defect.0).collect()
    }

    #[test]
    fn a_closed_surface_has_no_defects() {
        let edges = TriangleEdges::new(&TETRAHEDRON);
        assert_eq!(edges.edge_defects(), []);
        assert!(edges.pinched_vertices(&TETRAHEDRON, 4).is_empty());
        assert_eq!(edges.components(), 1);
        for half_edge in 0..12 {
            let twin = edges.twin(half_edge).unwrap();
            let [start, end] = ends(&TETRAHEDRON, half_edge);
            assert_eq!(ends(&TETRAHEDRON, twin), [end, start]);
        }
    }

    #[test]
    fn a_missing_triangle_leaves_three_open_edges() {
        let edges = TriangleEdges::new(&TETRAHEDRON[1..]);
        assert_eq!(kinds(&edges), [DefectKind::OpenEdge; 3]);
        assert_eq!(edges.unpaired().count(), 3);
        assert!(edges.pinched_vertices(&TETRAHEDRON[1..], 4).is_empty());
    }

    #[test]
    fn a_turned_triangle_is_found() {
        let mut triangles = TETRAHEDRON;
        triangles[2].reverse();
        let edges = TriangleEdges::new(&triangles);
        assert_eq!(kinds(&edges), [DefectKind::MisorientedEdge; 3]);
    }

    #[test]
    fn parts_may_touch_at_a_vertex_or_an_edge() {
        let apart = shifted(|vertex| vertex + 4);
        assert_eq!(TriangleEdges::new(&apart).components(), 2);

        let at_vertex = shifted(|vertex| if vertex == 0 { 0 } else { vertex + 3 });
        let edges = TriangleEdges::new(&at_vertex);
        assert_eq!(edges.edge_defects(), []);
        assert_eq!(edges.pinched_vertices(&at_vertex, 7), [0]);

        let at_edge = shifted(|vertex| if vertex < 2 { vertex } else { vertex + 2 });
        let edges = TriangleEdges::new(&at_edge);
        assert_eq!(kinds(&edges), [DefectKind::CrowdedEdge]);
        assert_eq!(edges.unpaired().count(), 0);
        assert!(edges.pinched_vertices(&at_edge, 6).is_empty());
    }
}

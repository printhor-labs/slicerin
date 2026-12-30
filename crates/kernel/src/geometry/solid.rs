//! Solids and models.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use std::collections::{BTreeMap, BTreeSet};

use super::fold::{with_inner_corners, with_shared_corners, without_folds};
use super::sliver::without_slivers;
use super::surface::{Surface, Surfaces};
use crate::geometry::Path2;
use crate::primitives::{Affine3, Bounds3, InvalidTolerance, Point, Point3, Tolerance};
use crate::spatial::weld;
use crate::topology::{DefectKind, TriangleEdges, ends};

/// What an object is made of. Import, creation and reconstruction all produce one.
#[derive(Debug, Clone, PartialEq)]
pub enum Model {
    /// A body in space.
    Solid(Solid),
    /// Curves in the plane.
    Drawing(Vec<Path2>),
}

impl From<Solid> for Model {
    fn from(solid: Solid) -> Self {
        Self::Solid(solid)
    }
}

/// A body in space, given by its surface. It may have several parts and cavities.
///
/// The surface is a [`Mesh`] whose triangles run counter-clockwise when seen from
/// outside. It may have [defects](Self::defects) if the source had them.
///
/// It is hybrid: a triangle may know the exact [`Surface`] that it comes from, or be only a
/// triangle, as in a file. Solids that are made from areas know theirs, and booleans and transforms
/// keep them. Operations that move single points lose them. The triangles decide what is inside;
/// their corners are at most the tolerance `fit` away from their surface.
///
/// ```
/// use slicerin_kernel::{Point3, Solid, Tolerance};
///
/// let [o, x, y, z] = [[0.0; 3], [6.0, 0.0, 0.0], [0.0, 6.0, 0.0], [0.0, 0.0, 6.0]]
///     .map(|[x, y, z]| Point3::new(x, y, z));
/// let triangles = [[o, y, x], [o, x, z], [x, y, z], [y, o, z]];
/// let solid = Solid::from_triangles(&triangles, &Tolerance::default()).unwrap().solid;
/// assert!(solid.is_closed());
/// assert_eq!(solid.volume(), 36.0);
/// ```
///
/// # References
///
/// - [Boundary representation](https://en.wikipedia.org/wiki/Boundary_representation)
#[derive(Debug, Clone, PartialEq)]
pub struct Solid {
    mesh: Mesh,
}

/// Triangles that share their vertices.
///
/// # References
///
/// - [Triangle mesh](https://en.wikipedia.org/wiki/Triangle_mesh)
#[derive(Debug, Clone, PartialEq)]
pub struct Mesh {
    vertices: Vec<Point3>,
    triangles: Vec<[u32; 3]>,
    edges: TriangleEdges,
    surfaces: Surfaces,
}

/// A solid without what follows from the rest, to send it somewhere else.
///
/// It comes back exactly as it was, without searching for points at the same place again.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PackedSolid {
    vertices: Vec<Point3>,
    triangles: Vec<[u32; 3]>,
    surfaces: Surfaces,
}

impl PackedSolid {
    /// The solid, or `None` if the numbers do not fit to each other.
    pub fn unpack(self) -> Option<Solid> {
        let Self {
            vertices,
            triangles,
            surfaces,
        } = self;
        let is_known = |&vertex: &u32| (vertex as usize) < vertices.len();
        let is_sound = |corners: &[u32; 3]| {
            let [a, b, c] = corners;
            corners.iter().all(is_known) && a != b && b != c && c != a
        };
        let is_valid = !triangles.is_empty()
            && triangles.len() <= Solid::MAX_TRIANGLES
            && triangles.iter().all(is_sound)
            && vertices.iter().all(|vertex| vertex.is_finite())
            && surfaces.is_valid(triangles.len());
        is_valid.then(|| Solid {
            mesh: Mesh {
                edges: TriangleEdges::new(&triangles),
                vertices,
                triangles,
                surfaces,
            },
        })
    }
}

/// A solid made from separate triangles, with what had to be changed.
#[derive(Debug, Clone, PartialEq)]
pub struct Assembled {
    /// The solid.
    pub solid: Solid,
    /// The changes.
    pub repairs: Repairs,
}

/// Changes made to separate triangles to turn them into a solid.
#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct Repairs {
    /// How many vertices at the border of a gap were moved to close it.
    pub moved_vertices: usize,
    /// How many triangles without area were left out, because their corners became
    /// the same point.
    pub dropped_triangles: usize,
    /// Whether all triangles were turned, because the surface was inside out.
    pub turned: bool,
    /// The largest distance that a vertex was moved, in mm.
    pub error: f64,
}

/// A place where the surface of a solid is not as it should be.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Defect {
    /// What is wrong.
    pub kind: DefectKind,
    /// The vertex, or the middle of the edge.
    pub position: Point3,
}

/// Why triangles cannot become a solid.
#[derive(Debug, Clone, Copy, PartialEq, Error)]
pub enum SolidError {
    /// The tolerance is not valid.
    #[error(transparent)]
    Tolerance(#[from] InvalidTolerance),
    /// There is no triangle with area.
    #[error("there are no triangles with area")]
    Empty,
    /// The surface has gaps, so it does not tell what is inside.
    #[error("the surface is not closed")]
    Open,
    /// No edge was chosen, or there is none that is sharp.
    #[error("there is no sharp edge there")]
    NoEdges,
    /// The faces next to an edge are too small for the radius, or the faces curve too much.
    #[error("the size is too large for the faces at the edge near ({:.2}, {:.2}, {:.2})", at.x, at.y, at.z)]
    RadiusTooLarge {
        /// A point of the edge.
        at: Point3,
    },
    /// The edges at a corner need a common shape that is not known.
    #[error("the edges that meet near ({:.2}, {:.2}, {:.2}) cannot be finished together: choose fewer of them", at.x, at.y, at.z)]
    Corner {
        /// The corner.
        at: Point3,
    },
    /// A path bends more tightly than the area that moves along it allows.
    #[error("the path bends too tightly near ({:.2}, {:.2}, {:.2}) for the size of the outline", at.x, at.y, at.z)]
    TightBend {
        /// Where.
        at: Point3,
    },
    /// The surface around a detail is not flat enough to close it.
    #[error(
        "the surface around the detail is not flat, or there is no detail that is entirely inside"
    )]
    Detail,
    /// The lattice cannot be made.
    #[error(
        "a lattice needs a density between 0 and 1, and a cell and an accuracy larger than the grid"
    )]
    Lattice,
    /// The result would need too much memory.
    #[error("this needs too many triangles: use a larger cell or a coarser accuracy")]
    TooFine,
    /// Vertices are numbered with 32 bits.
    #[error(
        "{count} triangles are too many: the maximum is {}",
        Solid::MAX_TRIANGLES
    )]
    TooManyTriangles {
        /// Number of triangles.
        count: usize,
    },
    /// A coordinate is infinite or NaN.
    #[error("triangle {index} has a coordinate that is not a finite number")]
    NotFinite {
        /// Position of the triangle in the list, starting with zero.
        index: usize,
    },
    /// A face that is not known exactly cannot be moved.
    #[error("the face near ({:.2}, {:.2}, {:.2}) is not flat or exactly round", at.x, at.y, at.z)]
    Rough {
        /// A point of the face.
        at: Point3,
    },
    /// A round face cannot move, because its neighbours are not at a right angle to it.
    #[error("the round face near ({:.2}, {:.2}, {:.2}) cannot be moved, because the faces next to it are not at a right angle", at.x, at.y, at.z)]
    Slanted {
        /// A point of its border.
        at: Point3,
    },
    /// A round face would have no radius left.
    #[error("the distance is larger than the radius of the face: to close a hole, erase it")]
    Vanished,
    /// A part of a hole is too narrow for a filling with this clearance.
    #[error(
        "the clearance is too large: it must be smaller than half the width of the narrowest part of the hole"
    )]
    NoRoom,
    /// Parts of the surface would touch at an edge or a point.
    #[error(
        "parts of the surface would touch each other at an edge or a point, so the result would not be sound: repair the object first"
    )]
    Touching,
    /// The coordinates are too large to tell points apart that are a grid step away.
    #[error("coordinates up to {size} mm are too large for a grid of {grid} mm")]
    TooLarge {
        /// The largest absolute coordinate, in mm.
        size: f64,
        /// The grid step, in mm.
        grid: f64,
    },
}

impl Solid {
    /// The largest number of triangles.
    pub const MAX_TRIANGLES: usize = (u32::MAX / 3) as usize - 1;

    /// Creates a solid from triangles that do not know their neighbours, as in STL
    /// files. Their corners run counter-clockwise when seen from outside.
    ///
    /// Corners at most `grid` apart become one vertex. If gaps remain, the vertices at
    /// their borders are joined with others at most `fit` away, unless this does not
    /// close anything. If the volume is negative, the surface is turned. Defects that
    /// remain are not an error; see [`defects`](Self::defects).
    ///
    /// # References
    ///
    /// - G. Barequet and M. Sharir (1995), *Filling gaps in the boundary of a
    ///   polyhedron*,
    ///   [doi:10.1016/0167-8396(94)00011-G](https://doi.org/10.1016/0167-8396(94)00011-G)
    /// - A. Guéziec et al. (2001), *Cutting and stitching: converting sets of polygons
    ///   to manifold surfaces*,
    ///   [doi:10.1109/2945.928166](https://doi.org/10.1109/2945.928166)
    pub fn from_triangles(
        triangles: &[[Point3; 3]],
        tolerance: &Tolerance,
    ) -> Result<Assembled, SolidError> {
        Self::from_faces(triangles, &Surfaces::default(), tolerance)
    }

    /// The same for triangles that know their surfaces.
    pub(crate) fn from_faces(
        triangles: &[[Point3; 3]],
        surfaces: &Surfaces,
        tolerance: &Tolerance,
    ) -> Result<Assembled, SolidError> {
        tolerance.validate()?;
        check_coordinates(triangles, tolerance.grid)?;

        let corners = triangles.as_flattened();
        let joined = weld(corners, tolerance.grid);
        let mut error = largest_move(corners, &joined);
        let numbered: Vec<[u32; 3]> = joined.as_chunks().0.to_vec();
        let mut mesh = Mesh::new(corners, &numbered, surfaces);

        let mut moved_vertices = 0;
        if let Some((closed, moved, distance)) = mesh.with_closed_gaps(tolerance.fit) {
            mesh = closed;
            moved_vertices = moved;
            error += distance;
        }
        if mesh.triangles.is_empty() {
            return Err(SolidError::Empty);
        }
        let turned = mesh.volume() < 0.0;
        if turned {
            mesh.turn();
        }
        let repairs = Repairs {
            moved_vertices,
            dropped_triangles: triangles.len() - mesh.triangles.len(),
            turned,
            error,
        };
        let solid = Self { mesh };
        Ok(Assembled { solid, repairs })
    }

    /// The same without triangles that are only a line, where a corner lies at most `limit` mm from the
    /// opposite side. No vertex moves.
    pub(crate) fn without_slivers(self, limit: f64) -> Self {
        let Mesh {
            vertices,
            triangles,
            surfaces,
            ..
        } = &self.mesh;
        let Some((triangles, sources)) = without_slivers(vertices, triangles, limit) else {
            return self;
        };
        let surfaces = surfaces.chosen(sources.into_iter());
        let mesh = Mesh::new(vertices, &triangles, &surfaces);
        Self { mesh }
    }

    /// The same without folds: places where the surface lies on itself, at most `limit` mm apart, and
    /// surrounds nothing. `None` if there is nothing else. No vertex moves.
    pub(crate) fn without_folds(self, limit: f64) -> Option<Self> {
        // A fold hangs on the rest of the surface at a side with more than two triangles, or at a corner.
        let mut solid = self;
        let mut defects = solid.defects().len();
        // Closing one may show corners that another one lacks.
        while defects > 0 {
            let next = solid.clone().with_fewer_folds(limit)?;
            let left = next.defects().len();
            if left >= defects {
                break;
            }
            (solid, defects) = (next, left);
        }
        Some(solid)
    }

    fn with_fewer_folds(self, limit: f64) -> Option<Self> {
        const ROUNDS: usize = 8;
        let mut mesh = self.mesh;
        for _ in 0..ROUNDS {
            let sided = with_shared_corners(&mesh.vertices, &mesh.triangles, limit);
            let is_sided = sided.is_some();
            mesh = mesh.replaced(sided);
            let inner = with_inner_corners(&mesh.vertices, &mesh.triangles, limit);
            if !is_sided && inner.is_none() {
                break;
            }
            mesh = mesh.replaced(inner);
        }
        let sides = mesh.crowded_sides();
        let has_crowded_side = |&[a, b, c]: &[u32; 3]| {
            let mut own = [[a, b], [b, c], [c, a]].into_iter();
            own.any(|[a, b]| sides.binary_search(&[a.min(b), a.max(b)]).is_ok())
        };
        let seeds = (0..mesh.triangles.len()).filter(|&t| has_crowded_side(&mesh.triangles[t]));
        let changed = without_folds(&mesh.vertices, &mesh.triangles, seeds, limit);
        let mesh = mesh.replaced(changed);
        (!mesh.triangles.is_empty()).then_some(Self { mesh })
    }

    /// Some of the triangles, or `None` if there are none.
    fn chosen(&self, kept: &[usize]) -> Option<Self> {
        let mesh = &self.mesh;
        let triangles: Vec<[u32; 3]> = kept.iter().map(|&index| mesh.triangles[index]).collect();
        let surfaces = mesh.surfaces.chosen(kept.iter().copied());
        let mesh = Mesh::new(&mesh.vertices, &triangles, &surfaces);
        (!kept.is_empty()).then_some(Self { mesh })
    }

    /// The same without connected surfaces whose two sides are at most `limit` mm apart on average:
    /// `2 V / A`. Such films remain where rounding moved faces that lie on each other. `None` if
    /// there is nothing else.
    ///
    /// # References
    ///
    /// - [Surface-area-to-volume ratio](https://en.wikipedia.org/wiki/Surface-area-to-volume_ratio)
    pub(crate) fn without_films(self, limit: f64) -> Option<Self> {
        let mesh = &self.mesh;
        // Where more than two triangles meet, a film may hang on something else.
        let sides = mesh.crowded_sides();
        let crowded = |half_edge: usize| {
            let [a, b] = ends(&mesh.triangles, half_edge);
            sides.binary_search(&[a.min(b), a.max(b)]).ok()
        };
        let numbers = mesh
            .edges
            .component_numbers(|half_edge| crowded(half_edge).is_none());
        let count = numbers.iter().max().map_or(0, |last| last + 1);
        // A point of each surface near which its volume is exact enough, and both measures.
        let mut measures: Vec<Option<(Point3, f64, f64)>> = vec![None; count];
        for (corners, &number) in mesh.corners().zip(&numbers) {
            let (origin, volume, area) = measures[number].get_or_insert((corners[0], 0.0, 0.0));
            let [a, b, c] = corners.map(|corner| corner - *origin);
            *volume += a.dot(b.cross(c)) / 6.0;
            *area += (b - a).cross(c - a).norm() / 2.0;
        }
        let is_film = |measure: &Option<(Point3, f64, f64)>| {
            measure.is_none_or(|(_, volume, area)| 2.0 * volume.abs() <= limit * area)
        };
        let mut is_film: Vec<bool> = measures.iter().map(is_film).collect();
        // Without it, the rest must still be closed: it has each side as often in both directions.
        let mut balance: BTreeMap<(usize, usize), i32> = BTreeMap::new();
        for half_edge in 0..3 * numbers.len() {
            if let Some(side) = crowded(half_edge) {
                let [a, b] = ends(&mesh.triangles, half_edge);
                *balance.entry((numbers[half_edge / 3], side)).or_default() +=
                    if a < b { 1 } else { -1 };
            }
        }
        for ((number, _), _) in balance.iter().filter(|(_, balance)| **balance != 0) {
            is_film[*number] = false;
        }
        if !is_film.contains(&true) {
            return Some(self);
        }
        let kept = (0..numbers.len()).filter(|&triangle| !is_film[numbers[triangle]]);
        let kept: Vec<usize> = kept.collect();
        self.chosen(&kept)
    }

    /// The solid after a transform, which may also mirror it.
    ///
    /// The vertices are rounded again, so those that end up at most `grid` apart become
    /// one, as in [`from_triangles`](Self::from_triangles).
    ///
    /// # References
    ///
    /// - [Affine transformation](https://en.wikipedia.org/wiki/Affine_transformation)
    pub fn transformed(
        &self,
        transform: Affine3,
        tolerance: &Tolerance,
    ) -> Result<Self, SolidError> {
        let is_mirrored = transform.determinant() < 0.0;
        let moved = self.mesh.corners().map(|corners| {
            let [a, b, c] = corners.map(|corner| transform * corner);
            if is_mirrored { [a, c, b] } else { [a, b, c] }
        });
        let triangles: Vec<_> = moved.collect();
        let surfaces = &self.mesh.surfaces;
        let surfaces = surfaces.map(|surface| surface.transformed(&transform));
        Ok(Self::from_faces(&triangles, &surfaces, tolerance)?.solid)
    }

    /// The solid as a value that can be sent somewhere else.
    pub fn pack(&self) -> PackedSolid {
        PackedSolid {
            vertices: self.mesh.vertices.clone(),
            triangles: self.mesh.triangles.clone(),
            surfaces: self.mesh.surfaces.clone(),
        }
    }

    /// The surface.
    pub fn mesh(&self) -> &Mesh {
        &self.mesh
    }

    /// The smallest box around the solid.
    pub fn bounds(&self) -> Bounds3 {
        self.mesh.bounds()
    }

    /// Volume in mm³. It has no meaning if the solid is not closed. Where parts
    /// overlap, their common volume counts several times.
    ///
    /// It is the sum of the signed volumes of the tetrahedra between each triangle and
    /// a common point: `a · (b × c) / 6`.
    ///
    /// # References
    ///
    /// - [Divergence theorem](https://en.wikipedia.org/wiki/Divergence_theorem)
    /// - C. Zhang and T. Chen (2001), *Efficient feature extraction for 2D/3D objects in
    ///   mesh representation*,
    ///   [doi:10.1109/ICIP.2001.958278](https://doi.org/10.1109/ICIP.2001.958278)
    pub fn volume(&self) -> f64 {
        self.mesh.volume()
    }

    /// Area of the surface in mm².
    pub fn surface_area(&self) -> f64 {
        let areas = self.mesh.corners().map(|[a, b, c]| (b - a).cross(c - a));
        areas.map(|double| double.norm() / 2.0).sum()
    }

    /// Number of closed surfaces that are not connected. A cavity is one of them.
    pub fn shells(&self) -> usize {
        self.mesh.edges.components()
    }

    /// Whether the surface separates the inside from the outside: every triangle has a
    /// neighbour with the same orientation at each edge.
    ///
    /// Whether the surface crosses itself is not checked. Sections resolve it.
    pub fn is_closed(&self) -> bool {
        self.mesh.edges.unpaired().next().is_none()
    }

    /// The places where the surface is not a closed manifold. Usually empty.
    ///
    /// # References
    ///
    /// - [Manifold](https://en.wikipedia.org/wiki/Manifold)
    pub fn defects(&self) -> Vec<Defect> {
        let Mesh {
            vertices,
            triangles,
            edges,
            ..
        } = &self.mesh;
        let at_edges = edges.edge_defects().iter().map(|&(kind, half_edge)| {
            let [a, b] = ends(triangles, half_edge).map(|vertex| vertices[vertex as usize]);
            Defect {
                kind,
                position: a.midpoint(b),
            }
        });
        let pinched = edges.pinched_vertices(triangles, vertices.len());
        let at_vertices = pinched.into_iter().map(|vertex| Defect {
            kind: DefectKind::PinchedVertex,
            position: vertices[vertex as usize],
        });
        at_edges.chain(at_vertices).collect()
    }
}

impl Mesh {
    /// Keeps the vertices that are used, and the triangles with three different ones.
    fn new(points: &[Point3], triangles: &[[u32; 3]], surfaces: &Surfaces) -> Self {
        const UNUSED: u32 = u32::MAX;
        let mut numbers = vec![UNUSED; points.len()];
        let mut vertices = Vec::new();
        let is_flat = |[a, b, c]: &[u32; 3]| a == b || b == c || c == a;
        let numbers_kept = (0..triangles.len()).filter(|&index| !is_flat(&triangles[index]));
        let surfaces = surfaces.chosen(numbers_kept);
        let kept = triangles.iter().filter(|triangle| !is_flat(triangle));
        let triangles: Vec<[u32; 3]> = kept
            .map(|triangle| {
                triangle.map(|point| {
                    let number = &mut numbers[point as usize];
                    if *number == UNUSED {
                        *number = vertices.len() as u32;
                        vertices.push(points[point as usize]);
                    }
                    *number
                })
            })
            .collect();
        Self {
            edges: TriangleEdges::new(&triangles),
            vertices,
            triangles,
            surfaces,
        }
    }

    /// The sides that more than two triangles share, sorted.
    fn crowded_sides(&self) -> Vec<[u32; 2]> {
        let crowded = self.edges.edge_defects().iter();
        let crowded = crowded.filter(|defect| defect.0 == DefectKind::CrowdedEdge);
        let mut sides: Vec<[u32; 2]> = crowded
            .map(|defect| ends(&self.triangles, defect.1))
            .map(|[a, b]| [a.min(b), a.max(b)])
            .collect();
        sides.sort_unstable();
        sides
    }

    /// The mesh with other triangles between the same vertices, if there are some. Each has the surface
    /// of an old one, whose number comes with it.
    fn replaced(self, changed: Option<(Vec<[u32; 3]>, Vec<usize>)>) -> Self {
        let Some((triangles, sources)) = changed else {
            return self;
        };
        let surfaces = self.surfaces.chosen(sources.into_iter());
        Self::new(&self.vertices, &triangles, &surfaces)
    }

    /// The mesh after joining border vertices at most `distance` apart, how many moved
    /// and how far, or `None` if there are no gaps or none of them gets smaller.
    fn with_closed_gaps(&self, distance: f64) -> Option<(Self, usize, f64)> {
        let unpaired = self.edges.unpaired();
        let mut border: Vec<u32> = unpaired.flat_map(|h| ends(&self.triangles, h)).collect();
        border.sort_unstable();
        border.dedup();
        let points: Vec<Point3> = border.iter().map(|&v| self.vertices[v as usize]).collect();
        let joined = weld(&points, distance);
        let mut numbers: Vec<u32> = (0..self.vertices.len() as u32).collect();
        let mut moved = 0;
        for (index, &replacement) in joined.iter().enumerate() {
            if replacement as usize != index {
                numbers[border[index] as usize] = border[replacement as usize];
                moved += 1;
            }
        }
        if moved == 0 {
            return None;
        }
        let triangles: Vec<[u32; 3]> = self
            .triangles
            .iter()
            .map(|triangle| triangle.map(|vertex| numbers[vertex as usize]))
            .collect();
        let closed = Self::new(&self.vertices, &triangles, &self.surfaces);
        let is_better = closed.edges.unpaired().count() < self.edges.unpaired().count();
        is_better.then(|| (closed, moved, largest_move(&points, &joined)))
    }

    /// The vertices.
    pub fn vertices(&self) -> &[Point3] {
        &self.vertices
    }

    /// The triangles, as positions in [`vertices`](Self::vertices).
    pub fn triangles(&self) -> &[[u32; 3]] {
        &self.triangles
    }

    /// The exact surface of a triangle, given by its position in [`triangles`](Self::triangles), or
    /// `None` if it is only a triangle.
    pub fn surface(&self, triangle: usize) -> Option<&Surface> {
        self.surfaces.get(triangle)
    }

    /// The positions of the triangles at the [defects](Solid::defects), sorted.
    pub fn defective_triangles(&self) -> Vec<usize> {
        let sides = self.edges.edge_defects().iter();
        let sides = sides.map(|defect| ends(&self.triangles, defect.1));
        let sides: BTreeSet<[u32; 2]> = sides.map(|[a, b]| [a.min(b), a.max(b)]).collect();
        let pinched = self
            .edges
            .pinched_vertices(&self.triangles, self.vertices.len());
        let has_defect = |&[a, b, c]: &[u32; 3]| {
            let own = [[a, b], [b, c], [c, a]].map(|[a, b]| [a.min(b), a.max(b)]);
            let corners = [a, b, c];
            own.iter().any(|side| sides.contains(side))
                || corners
                    .iter()
                    .any(|corner| pinched.binary_search(corner).is_ok())
        };
        let count = 0..self.triangles.len();
        count
            .filter(|&index| has_defect(&self.triangles[index]))
            .collect()
    }

    pub(crate) fn surfaces(&self) -> &Surfaces {
        &self.surfaces
    }

    pub(crate) fn edges(&self) -> &TriangleEdges {
        &self.edges
    }

    /// The corners of each triangle.
    pub fn corners(&self) -> impl Iterator<Item = [Point3; 3]> {
        let point = |vertex: u32| self.vertices[vertex as usize];
        self.triangles
            .iter()
            .map(move |triangle| triangle.map(point))
    }

    fn bounds(&self) -> Bounds3 {
        let bounds = Bounds3::from_points(self.vertices.iter().copied());
        bounds.expect("a solid has triangles")
    }

    fn volume(&self) -> f64 {
        // Near the surface, the tetrahedra and their rounding errors are small.
        let center = self.bounds().center();
        let products = self.corners().map(|corners| {
            let [a, b, c] = corners.map(|corner| corner - center);
            a.dot(b.cross(c))
        });
        products.sum::<f64>() / 6.0
    }

    fn turn(&mut self) {
        for triangle in &mut self.triangles {
            triangle.swap(1, 2);
        }
        self.edges = TriangleEdges::new(&self.triangles);
    }
}

fn check_coordinates(triangles: &[[Point3; 3]], grid: f64) -> Result<(), SolidError> {
    if triangles.len() > Solid::MAX_TRIANGLES {
        let count = triangles.len();
        return Err(SolidError::TooManyTriangles { count });
    }
    let mut size = 0.0_f64;
    for (index, corners) in triangles.iter().enumerate() {
        for coordinate in corners.iter().flat_map(|point| [point.x, point.y, point.z]) {
            if !coordinate.is_finite() {
                return Err(SolidError::NotFinite { index });
            }
            size = size.max(coordinate.abs());
        }
    }
    // The same limit as the grid of the booleans: whole steps must be exact.
    if size / grid < (1_u64 << 51) as f64 {
        Ok(())
    } else {
        Err(SolidError::TooLarge { size, grid })
    }
}

/// The largest distance between a point and the one that replaces it.
fn largest_move(points: &[Point3], replacements: &[u32]) -> f64 {
    let pairs = points.iter().zip(replacements);
    pairs
        .map(|(point, &other)| point.distance(points[other as usize]))
        .fold(0.0, f64::max)
}

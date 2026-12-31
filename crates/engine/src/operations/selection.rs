//! What the user or an assistant points at: holes, surfaces, borders and defects, and what can be done
//! with them.

use std::sync::Arc;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::Monitor;
use slicerin_kernel::{Bounds3, HoleKind, Point3, Solid, Surface, SurfacePatch, Tolerance, Vec3};

use super::inspection::{DefectGroup, defects_of};
use super::modelling::{MadeObject, StepChange, add_standing, make, materials, recipe};
use super::{EditObject, Effect, Operation};
use crate::document::{Object, ObjectId, Placed};
use crate::error::OperationError;
use crate::recipe::{Action, Border, Dimension, Edges, Range, Recipe, SHARP, Step, hole_seen};
use crate::session::Session;

/// The kinds of things that can be selected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SelectionKind {
    /// A hole: through the object, a pocket, a closed cavity inside of it, or an opening where some of
    /// the surface is missing.
    Hole,
    /// A continuous surface, which ends at sharp edges.
    Surface,
    /// What goes around and has a border at each end: the wall of a hole, the side of a pin, or the faces one
    /// after another around an object, such as the four sides of a box. On a flat face, the ring
    /// crosses the edge nearest to the point.
    Ring,
    /// The closed line around a surface, such as the rim of a hole or the edges around a face.
    Loop,
    /// All places where the surface is not sound: open edges, edges with more than two triangles,
    /// triangles that look to the wrong side, and points where parts only touch.
    Defects,
}

/// Selects a part of an object. The selection is shared: the user sees it in the scene, and an assistant
/// reads it with `get_selection`. There is one at a time, and it ends when the object changes its form.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Select {
    /// The object.
    pub object: ObjectId,
    /// What to select there.
    pub what: SelectionKind,
    /// A point on it or next to it, in the coordinates of the recipe, in mm: on the wall or at the rim of a
    /// hole, on a surface, or next to the wanted border. Not needed for `defects`.
    #[serde(default)]
    pub at_mm: Option<[f64; 3]>,
    /// For a hole: where someone looks from, through `at_mm`, in the same coordinates. Then the first hole that this
    /// line enters is selected, also if there is nothing behind it, as in a window. Leave it out if `at_mm` is on the hole.
    #[serde(default)]
    pub from_mm: Option<[f64; 3]>,
    /// Edges sharper than this angle end a surface, in degrees from 0 to 180. By default about 34. Raise it to go over
    /// coarse round forms, and lower it to stop at faint edges.
    #[serde(default)]
    pub angle_deg: Option<f64>,
    /// How far the direction of a surface may differ from that at the point, in degrees. By default there is
    /// no limit, so that a surface may go all the way around.
    #[serde(default)]
    pub limit_deg: Option<f64>,
}

/// Returns what is selected now, by the user or by `select`, with its place, its sizes and what can be done
/// with it. Use it when the user says "this" or "here".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct GetSelection {}

/// Selects nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ClearSelection {}

/// Lists the holes of an object, also closed cavities inside of it and openings in its surface.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListHoles {
    /// The object.
    pub object: ObjectId,
}

/// Does something with the selection. It becomes a step of the recipe of the object, which can be changed
/// or deleted later with `edit_object`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct EditSelection {
    /// What to do. `get_selection` tells what is possible.
    pub action: SelectionEdit,
}

fn yes() -> bool {
    true
}

/// What can be done with a selection.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SelectionEdit {
    /// Fills a hole or cavity with material, or closes an opening.
    Fill {
        /// Also removes the vertices that the filling leaves within flat areas and on straight edges, where nothing
        /// needs them. The form stays the same, and the surface stays closed. By default true.
        #[serde(default = "yes")]
        simplify: bool,
    },
    /// Makes another object that fits into the hole, such as a plug or a lid. The object with the hole
    /// stays as it is.
    Plug {
        /// The gap between the new object and the walls of the hole, on each side, in mm. By default 0, an exact
        /// fit; printed parts that must slide need about 0.1 to 0.3.
        #[serde(default)]
        clearance_mm: f64,
        /// Its name. By default that of the object with "plug".
        #[serde(default)]
        name: Option<String>,
    },
    /// Repairs all defects of the object.
    Repair {},
    /// Pushes or pulls a flat or round surface, in mm: positive out of the material, and negative into it. The
    /// wall of a hole moves outwards with a negative one, so the hole becomes wider.
    Move {
        /// How far, in mm.
        distance_mm: f64,
    },
    /// Makes an almost flat surface flat.
    Flatten {
        /// How far from the middle of the surface something may be to become flat, in mm.
        reach_mm: f64,
    },
    /// Makes a rough surface smooth.
    Smooth {
        /// Bumps narrower than about this disappear, in mm.
        size_mm: f64,
    },
    /// Rounds the edges of a border.
    Round {
        /// The radius, in mm.
        radius_mm: f64,
    },
    /// Cuts the edges of a border off flat.
    Chamfer {
        /// How far from the edge it starts, in mm.
        distance_mm: f64,
    },
}

/// The names of what can be done with a selection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum SelectionAction {
    /// Fill it, or close it.
    Fill,
    /// Make an object that fits into it.
    Plug,
    /// Repair the object.
    Repair,
    /// Push or pull it.
    Move,
    /// Make it flat.
    Flatten,
    /// Make it smooth.
    Smooth,
    /// Round its edges.
    Round,
    /// Chamfer its edges.
    Chamfer,
}

/// The kinds of holes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum HoleName {
    /// It goes through the object.
    Through,
    /// It has one mouth: a pocket.
    Blind,
    /// It is closed on all sides, inside of the object.
    Cavity,
    /// Some of the surface is missing there.
    Opening,
}

impl From<HoleKind> for HoleName {
    fn from(kind: HoleKind) -> Self {
        match kind {
            HoleKind::Through => Self::Through,
            HoleKind::Blind => Self::Blind,
            HoleKind::Cavity => Self::Cavity,
            HoleKind::Opening => Self::Opening,
        }
    }
}

/// A hole.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct HoleSummary {
    /// What kind it is.
    pub kind: HoleName,
    /// A point of it, for `at_mm`, in the coordinates of the recipe, in mm.
    pub at_mm: [f64; 3],
    /// The smallest coordinates of the box around it, in mm.
    pub from_mm: [f64; 3],
    /// The largest ones, in mm.
    pub to_mm: [f64; 3],
    /// The material that fills it, in mm³. An opening has no volume.
    pub volume_mm3: f64,
    /// The radius of its narrowest round wall, in mm, if its form is known exactly.
    pub radius_mm: Option<f64>,
}

/// The holes of an object.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct HoleList {
    /// How many there are.
    pub count: usize,
    /// The largest ones, and openings last. At most 100.
    pub holes: Vec<HoleSummary>,
}

/// What is selected.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct SelectionSummary {
    /// The object.
    pub object: ObjectId,
    /// Its name.
    pub name: String,
    /// What is selected of it.
    pub what: SelectionKind,
    /// The point that chose it, in the coordinates of the recipe, in mm. All places here are in these
    /// coordinates.
    pub at_mm: Option<[f64; 3]>,
    /// Its middle, in mm.
    pub center_mm: [f64; 3],
    /// The smallest coordinates of the box around it, for `within` in a step, in mm.
    pub from_mm: [f64; 3],
    /// The largest ones, in mm.
    pub to_mm: [f64; 3],
    /// How many triangles it has.
    pub triangles: usize,
    /// Its area, in mm². That of a hole is the area of its walls.
    pub area_mm2: f64,
    /// The length of its borders, in mm.
    pub border_mm: f64,
    /// Only for holes.
    pub hole: Option<HoleSummary>,
    /// Only for surfaces: whether it is flat.
    pub is_flat: Option<bool>,
    /// Only for surfaces that do not look to all sides: the mean direction, out of the material.
    pub towards: Option<[f64; 3]>,
    /// Only for exact cylinders, balls and rings: the radius, in mm.
    pub radius_mm: Option<f64>,
    /// Only for `defects`: what is wrong.
    pub defects: Vec<DefectGroup>,
    /// What `edit_selection` can do with it.
    pub actions: Vec<SelectionAction>,
}

/// The selection, if there is one.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct CurrentSelection {
    /// What is selected, or nothing.
    pub selection: Option<SelectionSummary>,
}

/// What is selected, as long as the object keeps its form.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Selection {
    pub request: Select,
    pub of: Arc<Object>,
    pub summary: SelectionSummary,
    pub triangles: Vec<[Point3; 3]>,
    pub lines: Vec<Vec<Point3>>,
}

/// The form of the selection, to draw it.
#[derive(Debug, Clone, PartialEq)]
pub struct SelectionShape {
    /// The object.
    pub object: ObjectId,
    /// Its triangles, in the coordinates of [`Session::triangles`].
    pub triangles: Vec<[Point3; 3]>,
    /// Closed lines, without their first point at the end.
    pub lines: Vec<Vec<Point3>>,
}

fn numbers(v: Vec3) -> [f64; 3] {
    [v.x, v.y, v.z]
}

fn place(point: Point3) -> [f64; 3] {
    numbers(point - Point3::ORIGIN)
}

fn point([x, y, z]: [f64; 3]) -> Point3 {
    Point3::new(x, y, z)
}

fn length(points: &[Point3]) -> f64 {
    let next = points.iter().cycle().skip(1);
    points.iter().zip(next).map(|(a, b)| a.distance(*b)).sum()
}

fn radius(surface: Option<&Surface>) -> Option<f64> {
    match surface? {
        Surface::Cylinder { radius, .. }
        | Surface::Sphere { radius, .. }
        | Surface::Torus { radius, .. } => Some(*radius),
        Surface::Plane(_) | Surface::Cone { .. } | Surface::Nurbs(_) => None,
    }
}

impl HoleSummary {
    fn new(solid: &Solid, hole: &slicerin_kernel::Hole) -> Self {
        let mesh = solid.mesh();
        let corners = mesh.corners().collect::<Vec<_>>();
        // A point on its largest wall, which stays there if the hole changes a little.
        let area = |&&t: &&usize| {
            let [a, b, c] = corners[t];
            (b - a).cross(c - a).norm()
        };
        let largest = hole
            .triangles
            .iter()
            .max_by(|a, b| area(a).total_cmp(&area(b)));
        let at = match (largest, hole.mouths.first().and_then(|mouth| mouth.first())) {
            (Some(&t), _) => {
                let [a, b, c] = corners[t];
                a.lerp(b.midpoint(c), 2.0 / 3.0)
            }
            // The middle of a window, or a corner of an opening.
            (None, Some(_)) if hole.kind != HoleKind::Opening => {
                let mouth = &hole.mouths[0];
                let sum = mouth.iter().map(|&corner| corner - Point3::ORIGIN);
                let sum = sum.fold(Vec3::ZERO, |a, b| a + b);
                Point3::ORIGIN + sum * (1.0 / mouth.len() as f64)
            }
            (None, Some(&corner)) => corner,
            (None, None) => hole.bounds.center(),
        };
        let radii = hole.triangles.iter();
        let radii = radii.filter_map(|&t| match mesh.surface(t)? {
            Surface::Cylinder { radius, .. } => Some(*radius),
            _ => None,
        });
        let narrowest = radii.fold(f64::INFINITY, f64::min);
        Self {
            kind: hole.kind.into(),
            at_mm: place(at),
            from_mm: place(hole.bounds.min()),
            to_mm: place(hole.bounds.max()),
            volume_mm3: hole.volume,
            radius_mm: Some(narrowest).filter(|radius| radius.is_finite()),
        }
    }
}

impl Select {
    /// Finds what is meant. The time grows with the number of triangles.
    fn find(&self, session: &Session) -> Result<Selection, OperationError> {
        let placed = session.document().object(self.object)?;
        let solid = &placed.object.solid;
        let tolerance = &session.tolerance;
        let angle = |name, degrees: Option<f64>, usual: f64| {
            let Some(degrees) = degrees else {
                return Ok(usual);
            };
            // Written so that NaN is rejected too.
            if (0.0..=180.0).contains(&degrees) {
                Ok(degrees.to_radians())
            } else {
                Err(OperationError::Angle {
                    name,
                    value: degrees,
                })
            }
        };
        let sharp = angle("angle_deg", self.angle_deg, SHARP)?;
        let limit = angle("limit_deg", self.limit_deg, f64::INFINITY)?;
        let at = || {
            let at = self
                .at_mm
                .filter(|at| at.iter().all(|value| value.is_finite()));
            at.map(point).ok_or(OperationError::NoPlace)
        };
        let corners = |triangles: &[usize]| -> Vec<[Point3; 3]> {
            let mesh = solid.mesh();
            let corner = |vertex: u32| mesh.vertices()[vertex as usize];
            let all = triangles.iter();
            all.map(|&t| mesh.triangles()[t].map(corner)).collect()
        };
        let mut summary = SelectionSummary {
            object: self.object,
            name: placed.object.title.clone(),
            what: self.what,
            at_mm: self.at_mm,
            center_mm: [0.0; 3],
            from_mm: [0.0; 3],
            to_mm: [0.0; 3],
            triangles: 0,
            area_mm2: 0.0,
            border_mm: 0.0,
            hole: None,
            is_flat: None,
            towards: None,
            radius_mm: None,
            defects: Vec::new(),
            actions: Vec::new(),
        };
        let (triangles, lines) = match self.what {
            SelectionKind::Hole => {
                let from = self.from_mm;
                let from = from.filter(|from| from.iter().all(|value| value.is_finite()));
                let hole = hole_seen(solid, from.map(point), at()?, tolerance);
                let hole = hole.ok_or(OperationError::NothingSelected("hole"))?;
                let found = HoleSummary::new(solid, &hole);
                summary.actions = if found.kind == HoleName::Opening {
                    vec![SelectionAction::Fill, SelectionAction::Repair]
                } else {
                    vec![SelectionAction::Fill, SelectionAction::Plug]
                };
                if found.radius_mm.is_some() {
                    summary.actions.push(SelectionAction::Move);
                }
                summary.radius_mm = found.radius_mm;
                summary.hole = Some(found);
                (corners(&hole.triangles), hole.mouths)
            }
            SelectionKind::Surface | SelectionKind::Ring => {
                let patch = solid.patch_at(at()?, sharp, limit, tolerance);
                let patch = patch.ok_or(OperationError::NothingSelected("surface"))?;
                let patch = if self.what == SelectionKind::Ring && patch.borders.len() < 2 {
                    let ring = solid.ring_at(at()?, sharp, tolerance);
                    ring.ok_or(OperationError::NoRing)?
                } else {
                    patch
                };
                summary.describe(&patch);
                (corners(&patch.triangles), patch.borders)
            }
            SelectionKind::Loop => {
                let border = solid.loop_at(at()?, sharp, tolerance);
                let border = border.ok_or(OperationError::NothingSelected("loop"))?;
                summary.actions = vec![SelectionAction::Round, SelectionAction::Chamfer];
                (Vec::new(), vec![border])
            }
            SelectionKind::Defects => {
                summary.defects = defects_of(solid);
                if summary.defects.is_empty() {
                    return Err(OperationError::NoDefects);
                }
                summary.actions = vec![SelectionAction::Repair];
                (corners(&solid.mesh().defective_triangles()), Vec::new())
            }
        };
        let all = triangles.iter().flatten().chain(lines.iter().flatten());
        if let Some(bounds) = Bounds3::from_points(all.copied()) {
            summary.from_mm = place(bounds.min());
            summary.to_mm = place(bounds.max());
            if summary.center_mm == [0.0; 3] {
                summary.center_mm = place(bounds.center());
            }
        }
        summary.triangles = triangles.len();
        let areas = triangles.iter().map(|[a, b, c]| (*b - *a).cross(*c - *a));
        summary.area_mm2 = areas.map(|double| double.norm() / 2.0).sum();
        summary.border_mm = lines.iter().map(|line| length(line)).sum();
        Ok(Selection {
            request: *self,
            of: Arc::clone(&placed.object),
            summary,
            triangles,
            lines,
        })
    }
}

impl SelectionSummary {
    fn describe(&mut self, patch: &SurfacePatch) {
        self.center_mm = place(patch.center);
        self.is_flat = Some(patch.is_flat);
        self.towards = patch.normal.map(numbers);
        self.radius_mm = radius(patch.surface.as_ref());
        self.actions = Vec::new();
        // Flat faces are also found in models without exact surfaces.
        let can_move = patch.is_flat || matches!(patch.surface, Some(Surface::Cylinder { .. }));
        if can_move {
            self.actions.push(SelectionAction::Move);
        }
        if patch.normal.is_some() && !patch.is_flat {
            self.actions.push(SelectionAction::Flatten);
        }
        if !patch.is_flat {
            self.actions.push(SelectionAction::Smooth);
        }
        if !patch.borders.is_empty() {
            self.actions
                .extend([SelectionAction::Round, SelectionAction::Chamfer]);
        }
    }

    /// The box around it, a little larger, so that it contains what lies on its sides.
    fn within(&self) -> Range {
        const MARGIN: f64 = 0.01;
        Range {
            from_mm: self.from_mm.map(|value| (value - MARGIN).into()),
            to_mm: self.to_mm.map(|value| (value + MARGIN).into()),
        }
    }
}

impl SelectionEdit {
    fn kind(&self) -> SelectionAction {
        match self {
            Self::Fill { .. } => SelectionAction::Fill,
            Self::Plug { .. } => SelectionAction::Plug,
            Self::Repair {} => SelectionAction::Repair,
            Self::Move { .. } => SelectionAction::Move,
            Self::Flatten { .. } => SelectionAction::Flatten,
            Self::Smooth { .. } => SelectionAction::Smooth,
            Self::Round { .. } => SelectionAction::Round,
            Self::Chamfer { .. } => SelectionAction::Chamfer,
        }
    }

    /// The name and the action of the step that does it.
    fn step(&self, selection: &Selection) -> Result<(&'static str, Action), OperationError> {
        let summary = &selection.summary;
        let vector = |values: [f64; 3]| values.map(Dimension::from);
        // For a hole, a point of its largest wall is safer than one that the user chose at its edge.
        let at = summary.hole.as_ref().map(|hole| hole.at_mm);
        let at = at.or(summary.at_mm).unwrap_or(summary.center_mm);
        let edges = || Edges {
            border: Some(Border {
                at_mm: vector(at),
                whole: summary.what != SelectionKind::Loop,
                ring: summary.what == SelectionKind::Ring,
                sharp_rad: selection
                    .request
                    .angle_deg
                    .map(|degrees| degrees.to_radians().into()),
            }),
            ..Edges::default()
        };
        Ok(match *self {
            Self::Fill { simplify } => (
                "fill hole",
                Action::FillHole {
                    at_mm: vector(at),
                    simplify,
                },
            ),
            Self::Plug { clearance_mm, .. } => (
                "plug",
                Action::KeepPlug {
                    at_mm: vector(at),
                    clearance_mm: clearance_mm.into(),
                },
            ),
            Self::Repair {} => ("repair", Action::Repair {}),
            Self::Move { distance_mm } => (
                "move face",
                Action::MoveFace {
                    towards: summary
                        .towards
                        .filter(|_| summary.is_flat == Some(true))
                        .map(vector),
                    outermost: false,
                    within: Some(summary.within()),
                    distance_mm: distance_mm.into(),
                },
            ),
            Self::Flatten { reach_mm } => (
                "flatten",
                Action::Flatten {
                    at_mm: vector(summary.center_mm),
                    normal: vector(summary.towards.ok_or(OperationError::NoDirection)?),
                    reach_mm: reach_mm.into(),
                    within: Some(summary.within()),
                },
            ),
            Self::Smooth { size_mm } => (
                "smooth",
                Action::Smooth {
                    size_mm: size_mm.into(),
                    sharp_rad: Dimension::Number(1.0),
                    within: Some(summary.within()),
                },
            ),
            Self::Round { radius_mm } => (
                "round edges",
                Action::Round {
                    edges: edges(),
                    radius_mm: radius_mm.into(),
                },
            ),
            Self::Chamfer { distance_mm } => (
                "chamfer edges",
                Action::Chamfer {
                    edges: edges(),
                    distance_mm: distance_mm.into(),
                },
            ),
        })
    }
}

/// A name for a step that the recipe does not have yet.
pub(super) fn free_name(recipe: &Recipe, name: &str) -> String {
    let is_free = |name: &String| recipe.steps.iter().all(|step| step.name != *name);
    let names = (1..).map(|index| match index {
        1 => name.to_owned(),
        index => format!("{name} {index}"),
    });
    names.into_iter().find(is_free).unwrap_or_default()
}

impl Session {
    /// What is selected, unless its object has changed or is gone.
    pub(crate) fn selection(&self) -> Option<&Selection> {
        let selection = self.selection.as_ref()?;
        let placed = self.document().objects.get(&selection.request.object)?;
        Arc::ptr_eq(&placed.object, &selection.of).then_some(selection)
    }

    /// What is selected, without its form.
    pub fn selected(&self) -> Option<&SelectionSummary> {
        self.selection().map(|selection| &selection.summary)
    }

    /// The form of what is selected, scaled and turned like [`triangles`](Self::triangles).
    pub fn selection_shape(&self) -> Option<SelectionShape> {
        let selection = self.selection()?;
        let placed = self.document().objects.get(&selection.request.object)?;
        let stand = Stand::new(placed, &self.tolerance).ok()?;
        let line = |line: &Vec<Point3>| line.iter().map(|&point| stand.to_bed(point)).collect();
        Some(SelectionShape {
            object: selection.request.object,
            triangles: selection
                .triangles
                .iter()
                .map(|corners| corners.map(|corner| stand.to_bed(corner)))
                .collect(),
            lines: selection.lines.iter().map(line).collect(),
        })
    }

    /// The place in the recipe of a point in the coordinates of [`triangles`](Self::triangles).
    pub fn recipe_point(
        &self,
        object: ObjectId,
        point: Point3,
    ) -> Result<[f64; 3], OperationError> {
        let stand = Stand::new(self.document().object(object)?, &self.tolerance)?;
        Ok(place(stand.to_recipe(point)))
    }
}

/// How an object stands: from the coordinates of its recipe to those of [`Session::triangles`], whose origin
/// is on the bed below the middle of the object.
pub(super) struct Stand {
    turn: slicerin_kernel::Rotation3,
    scale: [f64; 3],
    pub shift: Vec3,
}

impl Stand {
    pub fn new(placed: &Placed, tolerance: &Tolerance) -> Result<Self, OperationError> {
        let bounds = placed.solid(tolerance)?.bounds();
        let center = bounds.center();
        let turn = placed.placement.rotation();
        Ok(Self {
            turn: turn.unwrap_or(slicerin_kernel::Rotation3::IDENTITY),
            scale: placed.placement.scale,
            shift: Point3::ORIGIN - Point3::new(center.x, center.y, bounds.min().z),
        })
    }

    fn to_bed(&self, point: Point3) -> Point3 {
        let [x, y, z] = self.scale;
        let scaled = Vec3::new(point.x * x, point.y * y, point.z * z);
        Point3::ORIGIN + self.turn * scaled + self.shift
    }

    pub fn to_recipe(&self, point: Point3) -> Point3 {
        let [x, y, z] = self.scale;
        let turned = self.turn.inverse() * (point - self.shift - Point3::ORIGIN);
        Point3::new(turned.x / x, turned.y / y, turned.z / z)
    }

    /// The point of the solid as it stands for one of the recipe.
    pub fn to_solid(&self, at: [f64; 3]) -> Point3 {
        self.to_bed(point(at)) - self.shift
    }

    /// The other way.
    pub fn of_solid(&self, at: Point3) -> [f64; 3] {
        place(self.to_recipe(at + self.shift))
    }

    /// The normal of a plane, which does not turn like its points if the scales differ.
    pub fn normal_to_recipe(&self, normal: Vec3) -> Vec3 {
        let [x, y, z] = self.scale;
        let turned = self.turn.inverse() * normal;
        Vec3::new(turned.x * x, turned.y * y, turned.z * z)
    }

    pub fn is_turned(&self) -> bool {
        self.turn.angle() != 0.0
    }
}

impl Operation for Select {
    type Response = SelectionSummary;
    const NAME: &'static str = "select";
    const SUMMARY: &'static str = "Selects a hole, a continuous surface, a ring, the border of a surface, or all defects of an object, and \
         shows it to the user. Returns its sizes and what can be done with it.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(
        &self,
        session: &mut Session,
        _: &dyn Monitor,
    ) -> Result<SelectionSummary, OperationError> {
        let selection = self.find(session)?;
        let summary = selection.summary.clone();
        session.selection = Some(selection);
        Ok(summary)
    }
}

impl Operation for GetSelection {
    type Response = CurrentSelection;
    const NAME: &'static str = "get_selection";
    const SUMMARY: &'static str = "Returns what the user or an assistant has selected of an object, such as a hole or a surface, with its \
         place, its sizes and what can be done with it.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(
        &self,
        session: &mut Session,
        _: &dyn Monitor,
    ) -> Result<CurrentSelection, OperationError> {
        let selection = session.selected().cloned();
        Ok(CurrentSelection { selection })
    }
}

impl Operation for ClearSelection {
    type Response = CurrentSelection;
    const NAME: &'static str = "clear_selection";
    const SUMMARY: &'static str = "Selects nothing.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(
        &self,
        session: &mut Session,
        _: &dyn Monitor,
    ) -> Result<CurrentSelection, OperationError> {
        session.selection = None;
        Ok(CurrentSelection { selection: None })
    }
}

impl Operation for ListHoles {
    type Response = HoleList;
    const NAME: &'static str = "list_holes";
    const SUMMARY: &'static str = "Lists the holes of an object with their place and size: through holes, pockets, closed cavities and openings \
         in the surface.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<HoleList, OperationError> {
        /// The most holes of an answer.
        const MOST: usize = 100;
        let solid = &session.document().object(self.object)?.object.solid;
        let holes = solid.holes(&session.tolerance);
        let summaries = holes.iter().take(MOST);
        Ok(HoleList {
            count: holes.len(),
            holes: summaries
                .map(|hole| HoleSummary::new(solid, hole))
                .collect(),
        })
    }
}

impl Operation for EditSelection {
    type Response = MadeObject;
    const NAME: &'static str = "edit_selection";
    const SUMMARY: &'static str = "Does something with what is selected: fills a hole, makes an object that fits into it with a clearance, \
         repairs defects, moves, flattens or smooths a surface, or rounds or chamfers its edges.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = false;

    fn run(
        &self,
        session: &mut Session,
        monitor: &dyn Monitor,
    ) -> Result<MadeObject, OperationError> {
        let selection = session.selection().ok_or(OperationError::NoSelection)?;
        let possible = &selection.summary.actions;
        if !possible.contains(&self.action.kind()) {
            return Err(OperationError::NotForSelection);
        }
        let object = selection.request.object;
        let (name, action) = self.action.step(selection)?;
        let mut recipe = recipe(&selection.of);
        let step = Step {
            name: free_name(&recipe, name),
            action,
        };
        let SelectionEdit::Plug { name, .. } = &self.action else {
            let edit = EditObject {
                object,
                name: None,
                parameters: Default::default(),
                steps: vec![StepChange::Put {
                    step: Box::new(step),
                    before: None,
                }],
            };
            return edit.run(session, monitor);
        };
        let usual = format!("{} plug", selection.summary.name);
        let name = name.clone().unwrap_or(usual);
        let placement = session.document().object(object)?.placement;
        recipe.steps.push(step);
        let (plug, steps) = make(session, &name, &recipe, &materials(session), monitor)?;
        let id = add_standing(session, plug, placement, None)?;
        MadeObject::new(session, id, steps)
    }
}

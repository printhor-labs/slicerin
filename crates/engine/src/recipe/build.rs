//! Makes the solid of a recipe.

use std::cell::RefCell;
use std::collections::BTreeSet;
use std::f64::consts::{PI, TAU};
use std::sync::Arc;

use slicerin_cam::monitor::Monitor;
use slicerin_kernel::{
    Affine3, Arc2, Bezier, Bounds3, Curve2, Deformation, EdgeKind, FillRule, Finish, Hole,
    HoleKind, Join, Lattice, LatticeKind, Line, Path2, Plane, Point2, Point3, Region2, Rotation3,
    SharpLine, Solid, SolidError, SolidFace, SurfacePatch, Sweep, Thread, Tolerance, Vec2, Vec3,
};

use super::expression::{Values, is_name};
use super::path::curves;
use super::scan::{Cloud, PlacedFile, ReadyScan, ScanRequest, Scanned, calculate};
use super::smooth::{SmoothKey, SmoothRequest, Smoothed};
use super::texture::{Side, Texture};
use super::{
    Action, Body, Dimension, DimensionError, EdgeName, Edges, Face, FileReference, LatticeName,
    Outline, Photos, Piece, Range, Recipe, Repeat, SHARP, Scan, ScanFile, ScanJob, ScanScale,
    Shape, TextureSide,
};
use crate::document::Object;
use crate::error::{OperationError, RecipeError};

const MOST_STEPS: usize = 500;
const MOST_COPIES: usize = 2000;
pub(super) const MOST_POINTS: usize = 10_000;
/// Triangles of a part. More would not fit into the memory of a browser.
const MOST_TRIANGLES: usize = 3_000_000;
/// Parts inside of parts.
const DEEPEST: usize = 8;
/// The largest length, in mm.
pub(super) const FAR: f64 = 10_000.0;
/// The smallest length that is not zero, in mm.
const NEAR: f64 = 1e-3;
/// Accuracy of lattices, in mm.
const LATTICE_ACCURACY: f64 = 0.2;

/// What recipes use from files.
#[derive(Debug, Clone, PartialEq, Default)]
pub(crate) struct Materials {
    /// The objects of files.
    pub models: Vec<Arc<Object>>,
    /// The files with points.
    pub clouds: Vec<Arc<Cloud>>,
    /// The surfaces of scans that were already calculated.
    pub scans: Vec<Arc<Scanned>>,
    /// The smooth surfaces that were already calculated.
    pub smoothed: Vec<Arc<Smoothed>>,
}

impl Materials {
    /// Adds others, but none twice.
    pub fn extend(&mut self, others: &Self) {
        fn add<T>(own: &mut Vec<Arc<T>>, others: &[Arc<T>]) {
            for other in others {
                if !own.iter().any(|known| Arc::ptr_eq(known, other)) {
                    own.push(Arc::clone(other));
                }
            }
        }
        add(&mut self.models, &others.models);
        add(&mut self.clouds, &others.clouds);
        add(&mut self.scans, &others.scans);
        add(&mut self.smoothed, &others.smoothed);
    }
}

/// What is needed to make parts.
pub(crate) struct Workshop<'a> {
    pub materials: &'a Materials,
    /// Surfaces of scans that something else has calculated.
    pub ready: &'a [Arc<ReadyScan>],
    /// The same for smooth surfaces.
    pub ready_smooth: &'a [Arc<Smoothed>],
    /// Whether an error asks for a surface that is missing, instead of calculating it here.
    pub is_deferring: bool,
    /// The surfaces that the part uses.
    pub used: RefCell<Vec<Arc<Scanned>>>,
    /// The smooth surfaces that the part uses.
    pub used_smooth: RefCell<Vec<Arc<Smoothed>>>,
    pub tolerance: &'a Tolerance,
    pub monitor: &'a dyn Monitor,
}

/// What a step did.
pub(crate) struct Effect {
    /// Volume after the step minus the volume before it, in mm³.
    pub change: f64,
}

pub(super) type Made<T> = Result<T, RecipeError>;

impl From<SolidError> for RecipeError {
    fn from(error: SolidError) -> Self {
        match error {
            SolidError::Empty => Self::Nothing,
            error => Self::Solid(error),
        }
    }
}

impl From<DimensionError> for RecipeError {
    fn from(error: DimensionError) -> Self {
        Self::Dimension(error)
    }
}

fn within(name: &'static str, value: f64, min: f64, max: f64) -> Made<f64> {
    // Written so that NaN is rejected too.
    if value >= min && value <= max {
        return Ok(value);
    }
    Err(RecipeError::Range {
        name,
        value,
        min,
        max,
    })
}

/// The dimensions of a recipe as numbers.
pub(super) struct Numbers(Values);

impl Numbers {
    pub fn number(&self, name: &'static str, value: &Dimension, min: f64, max: f64) -> Made<f64> {
        within(name, self.0.get(value)?, min, max)
    }

    /// A length that is not zero.
    fn length(&self, name: &'static str, value: &Dimension) -> Made<f64> {
        self.number(name, value, NEAR, FAR)
    }

    fn count(&self, name: &'static str, value: &Dimension, min: f64) -> Made<usize> {
        let value = self.number(name, value, min, MOST_COPIES as f64)?;
        if value.fract() != 0.0 {
            return Err(RecipeError::NotWhole { name, value });
        }
        Ok(value as usize)
    }

    pub fn vector(&self, name: &'static str, [x, y, z]: &[Dimension; 3]) -> Made<Vec3> {
        let number = |value| self.number(name, value, -FAR, FAR);
        Ok(Vec3::new(number(x)?, number(y)?, number(z)?))
    }

    pub fn point(&self, name: &'static str, [x, y]: &[Dimension; 2]) -> Made<Point2> {
        let number = |value| self.number(name, value, -FAR, FAR);
        Ok(Point2::new(number(x)?, number(y)?))
    }

    fn direction(&self, name: &'static str, value: &[Dimension; 3]) -> Made<Vec3> {
        let vector = self.vector(name, value)?.normalized();
        vector.ok_or(RecipeError::NoDirection(name))
    }

    /// A box, a little larger so that what lies on its border is inside.
    fn range(&self, range: &Range) -> Made<Bounds3> {
        const MARGIN: f64 = 0.01;
        let from = Point3::ORIGIN + self.vector("from_mm", &range.from_mm)?;
        let to = Point3::ORIGIN + self.vector("to_mm", &range.to_mm)?;
        let both = Bounds3::from_point(from).union(Bounds3::from_point(to));
        Ok(both.expanded(MARGIN).unwrap_or(both))
    }

    fn optional_range(&self, range: Option<&Range>) -> Made<Option<Bounds3>> {
        range.map(|range| self.range(range)).transpose()
    }

    /// A rotation about an axis through the origin.
    ///
    /// A quarter of a turn is not a finite number of radians, so its sine and cosine are not
    /// exactly one and zero. They are here, to keep faces that should coincide in one plane.
    fn turn(&self, axis: &[Dimension; 3], angle: f64) -> Made<Affine3> {
        let axis = self.vector("axis", axis)?;
        let rotation = Rotation3::from_axis_angle(axis, angle);
        let rotation = rotation.ok_or(RecipeError::NoDirection("axis"))?;
        let turn = Affine3::rotation(rotation);
        let clean = |part: f64| {
            let whole = part.round();
            if (part - whole).abs() < 1e-14 {
                whole
            } else {
                part
            }
        };
        let clean = |axis: Vec3| Vec3::new(clean(axis.x), clean(axis.y), clean(axis.z));
        Ok(Affine3 {
            x_axis: clean(turn.x_axis),
            y_axis: clean(turn.y_axis),
            z_axis: clean(turn.z_axis),
            ..turn
        })
    }
}

impl Recipe {
    /// Whether making it is a matter of milliseconds, so that a user interface can wait: a few
    /// booleans of simple shapes.
    pub(crate) fn is_quick(&self) -> bool {
        /// The effort of about 20 ms in a browser. A box is 1.
        const MOST: f64 = 120.0;
        let Ok(values) = Values::new(&self.parameters) else {
            return true; // It fails at once.
        };
        let number = |value: &Dimension| values.get(value).unwrap_or(0.0);
        let effort = |body: &Body| {
            let shape = match &body.shape {
                Shape::Box { .. } => 1.0,
                Shape::Cylinder { .. } | Shape::Cone { .. } => 8.0,
                Shape::Extrusion { outline, .. } => match outline {
                    Outline::Rectangle { .. } | Outline::Circle { .. } => 8.0,
                    Outline::RegularPolygon { sides, .. } => number(sides),
                    Outline::Polygon { points_mm } => points_mm.len() as f64,
                    Outline::Path { pieces, .. } => 8.0 * pieces.len() as f64,
                    Outline::Text { .. } => return f64::INFINITY,
                },
                _ => return f64::INFINITY,
            };
            let copies = body.repeat.iter().map(|repeat| match repeat {
                Repeat::Line { count, .. } | Repeat::Circle { count, .. } => number(count),
                Repeat::Mirror { .. } => 2.0,
            });
            shape * copies.product::<f64>() * body.on.len().max(1) as f64
        };
        let steps = self.steps.iter().map(|step| match &step.action {
            Action::Add(body) | Action::Remove(body) | Action::Intersect(body) => effort(body),
            Action::Cut { .. } => 4.0,
            _ => f64::INFINITY,
        });
        // Each step works on what the earlier ones made.
        let mut sum = 0.0;
        let total: f64 = steps
            .map(|effort| {
                sum += effort;
                0.25 * sum + effort
            })
            .sum();
        total <= MOST
    }
}

impl Workshop<'_> {
    /// Makes the part and tells what each step did.
    pub fn make(&self, recipe: &Recipe) -> Result<(Solid, Vec<Effect>), OperationError> {
        self.make_part(recipe, 0)
    }

    fn make_part(
        &self,
        recipe: &Recipe,
        depth: usize,
    ) -> Result<(Solid, Vec<Effect>), OperationError> {
        let wrong = |step: &str, error| OperationError::Recipe {
            step: step.to_owned(),
            error,
        };
        let general = |error| wrong("", error);
        if recipe.steps.len() > MOST_STEPS || depth > DEEPEST {
            return Err(general(RecipeError::TooLarge));
        }
        if let Some(name) = recipe.parameters.keys().find(|name| !is_name(name)) {
            return Err(general(RecipeError::Name(name.clone())));
        }
        let numbers = Numbers(Values::new(&recipe.parameters).map_err(|e| general(e.into()))?);
        let mut names = BTreeSet::new();
        let mut part: Option<Solid> = None;
        let mut effects = Vec::new();
        for (index, step) in recipe.steps.iter().enumerate() {
            if self.monitor.is_cancelled() {
                return Err(OperationError::Cancelled);
            }
            if depth == 0 {
                self.monitor
                    .progress(index as f64 / recipe.steps.len() as f64);
            }
            if step.name.trim().is_empty() || !names.insert(step.name.as_str()) {
                return Err(wrong(&step.name, RecipeError::StepName));
            }
            let before = part.as_ref().map_or(0.0, Solid::volume);
            let made = self.act(&step.action, part.take(), &numbers, depth);
            let made = made.map_err(|error| match error {
                // The deepest step says what is wrong.
                Failure::Inner(OperationError::Recipe { step: inner, error }) => {
                    wrong(&format!("{} > {inner}", step.name), error)
                }
                Failure::Inner(error) => error,
                Failure::Here(error) => wrong(&step.name, error),
            })?;
            if made.mesh().triangles().len() > MOST_TRIANGLES {
                return Err(wrong(&step.name, RecipeError::TooLarge));
            }
            effects.push(Effect {
                change: made.volume() - before,
            });
            part = Some(made);
        }
        let part = part.ok_or_else(|| general(RecipeError::Nothing))?;
        Ok((part, effects))
    }

    fn act(
        &self,
        action: &Action,
        part: Option<Solid>,
        numbers: &Numbers,
        depth: usize,
    ) -> Result<Solid, Failure> {
        let tolerance = self.tolerance;
        let Some(part) = part else {
            let Action::Add(body) = action else {
                return Err(RecipeError::NothingYet.into());
            };
            if !body.on.is_empty() {
                return Err(RecipeError::NothingYet.into());
            }
            let mut copies = self.copies(body, numbers, depth)?;
            // A model alone stays as it is in its file, even with defects.
            return if copies.len() == 1 {
                Ok(copies.remove(0))
            } else {
                Ok(Solid::united(&copies, tolerance)?)
            };
        };
        // The copies may touch each other, which the arrangement resolves.
        let joined = |body: &Body| -> Result<Solid, Failure> {
            let mut copies = match body.shape {
                Shape::FaceOutline { .. } if !body.on.is_empty() => Vec::new(),
                _ => self.copies(body, numbers, depth)?,
            };
            if let Shape::FaceOutline {
                margin_mm,
                height_mm,
            } = &body.shape
            {
                for face in &body.on {
                    let outline = self.outline(face, &part, margin_mm, height_mm, numbers)?;
                    let placed = self.placed(body, &outline, numbers)?;
                    let face = std::slice::from_ref(face);
                    copies.extend(self.on_faces(&placed, face, &part, false, numbers)?);
                }
            } else if !body.on.is_empty() {
                let is_added = matches!(action, Action::Add(_));
                copies = self.on_faces(&copies, &body.on, &part, is_added, numbers)?;
            }
            if copies.len() == 1 {
                return Ok(copies.remove(0));
            }
            Ok(Solid::united(&copies, tolerance)?)
        };
        let result = match action {
            Action::Add(body) => part.union(&joined(body)?, tolerance)?,
            Action::Remove(body) => part.difference(&joined(body)?, tolerance)?,
            Action::Intersect(body) => part.intersection(&joined(body)?, tolerance)?,
            Action::Cut { at_mm, normal } => {
                let point = Point3::ORIGIN + numbers.vector("at_mm", at_mm)?;
                let plane = Plane::from_normal(point, numbers.vector("normal", normal)?);
                part.behind(plane.ok_or(RecipeError::NoDirection("normal"))?, tolerance)?
            }
            Action::Offset { distance_mm } => {
                let distance = numbers.number("distance_mm", distance_mm, -FAR, FAR)?;
                part.offset(distance, tolerance)?
            }
            Action::Hollow { wall_mm } => {
                let wall = numbers.length("wall_mm", wall_mm)?;
                part.difference(&part.offset(-wall, tolerance)?, tolerance)?
            }
            Action::Fill {
                lattice,
                cell_mm,
                density,
                wall_mm,
            } => {
                let lattice = Lattice {
                    kind: match lattice {
                        LatticeName::Gyroid => LatticeKind::Gyroid,
                        LatticeName::Primitive => LatticeKind::Primitive,
                    },
                    cell: numbers.number("cell_mm", cell_mm, 0.5, 1000.0)?,
                    density: numbers.number("density", density, 0.01, 0.99)?,
                };
                let wall = numbers.number("wall_mm", wall_mm, 0.0, FAR)?;
                let filled = part.filled(&lattice, LATTICE_ACCURACY, tolerance)?.solid;
                if wall < NEAR {
                    filled
                } else {
                    let inner = part.offset(-wall, tolerance)?;
                    part.difference(&inner, tolerance)?
                        .union(&filled, tolerance)?
                }
            }
            Action::Round { edges, radius_mm } => {
                let radius = numbers.length("radius_mm", radius_mm)?;
                let choice = Choice::new(edges, &part, numbers, tolerance)?;
                let finish = Finish::Round(radius);
                part.finished(finish, SHARP, |line| choice.contains(line), tolerance)?
            }
            Action::Chamfer { edges, distance_mm } => {
                let distance = numbers.length("distance_mm", distance_mm)?;
                let choice = Choice::new(edges, &part, numbers, tolerance)?;
                let finish = Finish::Chamfer(distance);
                part.finished(finish, SHARP, |line| choice.contains(line), tolerance)?
            }
            Action::Flatten {
                at_mm,
                normal,
                reach_mm,
                within,
            } => {
                let point = Point3::ORIGIN + numbers.vector("at_mm", at_mm)?;
                let plane = Plane::from_normal(point, numbers.vector("normal", normal)?);
                let plane = plane.ok_or(RecipeError::NoDirection("normal"))?;
                let reach = numbers.length("reach_mm", reach_mm)?;
                let within = numbers.optional_range(within.as_ref())?;
                part.flattened(plane, reach, within, tolerance)?
            }
            Action::MoveFace {
                towards,
                outermost,
                within,
                distance_mm,
            } => {
                let distance = numbers.number("distance_mm", distance_mm, -FAR, FAR)?;
                let towards = towards.as_ref().map(|it| numbers.vector("towards", it));
                let within = numbers.optional_range(within.as_ref())?;
                let face = chosen_face(&part, towards.transpose()?, *outermost, within, tolerance)?;
                part.with_moved_face(&face, distance, tolerance)?
            }
            Action::Erase { within } => part.without_details(numbers.range(within)?, tolerance)?,
            Action::FillHole { at_mm, simplify } => {
                let at = Point3::ORIGIN + numbers.vector("at_mm", at_mm)?;
                let hole = hole_at(&part, at, tolerance).ok_or(RecipeError::NoHole)?;
                let filled = part.without_hole(&hole, tolerance)?;
                // A model may have other openings, and then it has no inside to compare.
                if *simplify && filled.is_closed() {
                    filled.without_spare_vertices(hole.bounds, tolerance)?
                } else {
                    filled
                }
            }
            Action::KeepPlug {
                at_mm,
                clearance_mm,
            } => {
                let at = Point3::ORIGIN + numbers.vector("at_mm", at_mm)?;
                let clearance = numbers.number("clearance_mm", clearance_mm, 0.0, FAR)?;
                let hole = hole_at(&part, at, tolerance);
                let hole = hole.filter(|hole| hole.kind != HoleKind::Opening);
                part.plug(&hole.ok_or(RecipeError::NoHole)?, clearance, tolerance)?
            }
            Action::Repair {} => part.mended(tolerance)?.0,
            Action::Refine {
                accuracy_mm,
                sharp_rad,
            } => {
                let accuracy = numbers.number("accuracy_mm", accuracy_mm, 1e-3, 10.0)?;
                let sharp = numbers.number("sharp_rad", sharp_rad, 0.0, PI)?;
                part.refined(accuracy, sharp, tolerance)?
            }
            Action::Smooth {
                size_mm,
                sharp_rad,
                within,
            } => {
                let size = numbers.number("size_mm", size_mm, 0.1, 100.0)?;
                let sharp = numbers.number("sharp_rad", sharp_rad, 0.0, PI)?;
                let within = numbers.optional_range(within.as_ref())?;
                self.smooth(SmoothRequest::new(&part, size, sharp, within))?
            }
            Action::Simplify { error_mm } => {
                part.simplified(numbers.length("error_mm", error_mm)?, tolerance)?
            }
            Action::Texture {
                pattern,
                size_mm,
                depth_mm,
                on,
                within,
            } => {
                let size = numbers.number("size_mm", size_mm, 0.2, FAR)?;
                let within = numbers.optional_range(within.as_ref())?;
                let texture = Texture {
                    pattern: *pattern,
                    size,
                    depth: numbers.number("depth_mm", depth_mm, -size, size)?,
                    side: side(on, size, &part, within, numbers)?,
                    within,
                };
                let height = |point, normal| texture.height(point, normal);
                part.textured(texture.step(), SHARP, within, height, tolerance)?
            }
            Action::Twist {
                at_mm,
                axis,
                angle_rad,
            } => {
                let (start, axis, length) = extent(&part, at_mm, axis, numbers)?;
                let angle = numbers.number("angle_rad", angle_rad, -100.0, 100.0)?;
                part.deformed(start, axis, Deformation::Twist(angle / length), tolerance)?
            }
            Action::Taper {
                at_mm,
                axis,
                end_scale,
            } => {
                let (start, axis, length) = extent(&part, at_mm, axis, numbers)?;
                let scale = numbers.number("end_scale", end_scale, 0.01, 100.0)?;
                let taper = Deformation::Taper((scale - 1.0) / length);
                part.deformed(start, axis, taper, tolerance)?
            }
            Action::Bend {
                at_mm,
                axis,
                towards,
                angle_rad,
            } => {
                let (start, axis, length) = extent(&part, at_mm, axis, numbers)?;
                let angle = numbers.number("angle_rad", angle_rad, -TAU, TAU)?;
                let towards = numbers.direction("towards", towards)?;
                if towards.cross(axis).norm() < 1e-3 {
                    return Err(RecipeError::NoDirection("towards").into());
                }
                let bend = Deformation::Bend(angle / length, towards);
                part.deformed(start, axis, bend, tolerance)?
            }
        };
        Ok(result)
    }

    /// A shape in all its places.
    fn copies(&self, body: &Body, numbers: &Numbers, depth: usize) -> Result<Vec<Solid>, Failure> {
        self.placed(body, &self.shape(&body.shape, numbers, depth)?, numbers)
    }

    /// The copies of a shape in the places of a body.
    fn placed(&self, body: &Body, shape: &Solid, numbers: &Numbers) -> Result<Vec<Solid>, Failure> {
        let mut place = Affine3::IDENTITY;
        for turn in &body.turn {
            let angle = numbers.number("angle_rad", &turn.angle_rad, -100.0, 100.0)?;
            place = numbers.turn(&turn.axis, angle)? * place;
        }
        place = Affine3::translation(numbers.vector("at_mm", &body.at_mm)?) * place;
        let mut places = vec![place];
        for repeat in &body.repeat {
            let more = moves(repeat, numbers)?;
            if places.len() * more.len() > MOST_COPIES {
                return Err(RecipeError::TooLarge.into());
            }
            let all = more
                .iter()
                .flat_map(|step| places.iter().map(|place| *step * *place));
            places = all.collect();
        }
        if shape.mesh().triangles().len() * places.len() > MOST_TRIANGLES {
            return Err(RecipeError::TooLarge.into());
        }
        let placed = places.into_iter().map(|place| {
            if place == Affine3::IDENTITY {
                Ok(shape.clone())
            } else {
                Ok(shape.transformed(place, self.tolerance)?)
            }
        });
        placed.collect()
    }

    /// Copies of shapes on each of some faces.
    fn on_faces(
        &self,
        shapes: &[Solid],
        faces: &[Face],
        part: &Solid,
        is_added: bool,
        numbers: &Numbers,
    ) -> Result<Vec<Solid>, Failure> {
        if shapes.len() * faces.len() > MOST_COPIES {
            return Err(RecipeError::TooLarge.into());
        }
        let mut result = Vec::new();
        for Face { towards, within } in faces {
            let direction = numbers.vector("towards", towards)?;
            if direction.normalized().is_none() {
                return Err(RecipeError::NoDirection("towards").into());
            }
            let within = numbers.optional_range(within.as_ref())?;
            let face = part.face_towards(direction, within, self.tolerance);
            let face = face.ok_or(RecipeError::NoFace)?;
            for shape in shapes {
                result.push(shape.transformed(face.placement(), self.tolerance)?);
                // Where the face is rough or round, the shape has to reach down to it.
                let bounds = shape.bounds();
                let reach = face.depth.min(0.9 * bounds.size().z);
                if is_added && reach > self.tolerance.fit && bounds.min().z.abs() < NEAR {
                    let deeper = face.placement() * Affine3::translation(Vec3::Z * -reach);
                    result.push(shape.transformed(deeper, self.tolerance)?);
                }
            }
        }
        Ok(result)
    }

    /// A body with the outline of a face, with its foot on the XY plane of the face.
    fn outline(
        &self,
        Face { towards, within }: &Face,
        part: &Solid,
        margin_mm: &Dimension,
        height_mm: &Dimension,
        numbers: &Numbers,
    ) -> Result<Solid, Failure> {
        let tolerance = self.tolerance;
        let direction = numbers.vector("towards", towards)?;
        let range = numbers.optional_range(within.as_ref())?;
        let margin = numbers.number("margin_mm", margin_mm, -FAR, FAR)?;
        let height = numbers.number("height_mm", height_mm, -FAR, FAR)?;
        let face = chosen_face(part, Some(direction), false, range, tolerance)?;
        let spot = part.face_towards(direction, range, tolerance);
        let spot = spot.ok_or(RecipeError::NoFace)?;
        let mut outline = part.face_outline(&face, spot.placement(), tolerance)?;
        if margin != 0.0 {
            let join = Join::Miter { limit: 4.0 };
            let wider = outline.offset(margin, join, tolerance);
            outline = wider.map_err(RecipeError::Margin)?.region;
        }
        if outline.is_empty() {
            return Err(RecipeError::NoArea.into());
        }
        let body = Solid::extrusion(&outline, height.abs(), tolerance)?;
        // Exactly on the face, also if the middle of the spot is a little below it.
        let plane = face.plane().ok_or(RecipeError::NoFace)?;
        let shift = height.min(0.0) - plane.signed_distance(spot.center);
        Ok(body.transformed(Affine3::translation(Vec3::Z * shift), tolerance)?)
    }

    fn shape(&self, shape: &Shape, numbers: &Numbers, depth: usize) -> Result<Solid, Failure> {
        let tolerance = self.tolerance;
        let solid = match shape {
            Shape::FaceOutline { .. } => return Err(RecipeError::NotOnFace.into()),
            Shape::Box { size_mm: [x, y, z] } => {
                let side = |value| numbers.length("size_mm", value);
                Solid::cuboid([side(x)?, side(y)?, side(z)?], tolerance)?
            }
            Shape::Cylinder {
                radius_mm,
                height_mm,
            } => {
                let radius = numbers.length("radius_mm", radius_mm)?;
                let height = numbers.length("height_mm", height_mm)?;
                Solid::cone(radius, radius, height, tolerance)?
            }
            Shape::Cone {
                bottom_radius_mm,
                top_radius_mm,
                height_mm,
            } => {
                let bottom = numbers.number("bottom_radius_mm", bottom_radius_mm, 0.0, FAR)?;
                let top = numbers.number("top_radius_mm", top_radius_mm, 0.0, FAR)?;
                let height = numbers.length("height_mm", height_mm)?;
                Solid::cone(bottom, top, height, tolerance)?
            }
            Shape::Sphere { radius_mm } => {
                Solid::ball(numbers.length("radius_mm", radius_mm)?, tolerance)?
            }
            Shape::Torus {
                radius_mm,
                tube_radius_mm,
            } => {
                let radius = numbers.length("radius_mm", radius_mm)?;
                let tube = numbers.length("tube_radius_mm", tube_radius_mm)?;
                Solid::ring(radius, tube, tolerance)?
            }
            Shape::Extrusion { outline, height_mm } => {
                let height = numbers.length("height_mm", height_mm)?;
                Solid::extrusion(&area(outline, numbers, tolerance)?, height, tolerance)?
            }
            Shape::Revolution { outline, angle_rad } => {
                let angle = angle_rad.as_ref();
                let angle = angle.map(|angle| numbers.number("angle_rad", angle, NEAR, TAU));
                let angle = angle.transpose()?.unwrap_or(TAU);
                Solid::revolution(&area(outline, numbers, tolerance)?, angle, tolerance)?
            }
            Shape::Sweep {
                outline,
                path,
                twist_rad,
                end_scale,
            } => {
                let twist = twist_rad.as_ref();
                let twist = twist.map(|angle| numbers.number("twist_rad", angle, -1e3, 1e3));
                let scale = end_scale.as_ref();
                let scale = scale.map(|scale| numbers.number("end_scale", scale, 0.01, 100.0));
                let sweep = Sweep {
                    twist: twist.transpose()?.unwrap_or(0.0),
                    end_scale: scale.transpose()?.unwrap_or(1.0),
                    ..Sweep::default()
                };
                let path = curves(path, numbers)?;
                Solid::sweep(
                    &area(outline, numbers, tolerance)?,
                    &path,
                    &sweep,
                    tolerance,
                )?
            }
            Shape::Thread {
                diameter_mm,
                length_mm,
                pitch_mm,
                clearance_mm,
                left_handed,
                lead_in,
            } => {
                let diameter = numbers.number("diameter_mm", diameter_mm, 1.0, 1000.0)?;
                let pitch = match pitch_mm {
                    Some(pitch) => numbers.number("pitch_mm", pitch, 0.1, diameter / 2.0)?,
                    None => Thread::coarse_pitch(diameter),
                };
                // Further out, the thread would have no flat part inside, or none outside.
                let most = 0.1 * pitch;
                let thread = Thread {
                    diameter,
                    pitch,
                    length: numbers.length("length_mm", length_mm)?,
                    clearance: numbers.number("clearance_mm", clearance_mm, -most, 2.0 * most)?,
                    is_left_handed: *left_handed,
                    has_lead_in: *lead_in,
                };
                Solid::thread(&thread, tolerance)?
            }
            Shape::Model(model) => {
                let mut models = self.materials.models.iter();
                let found = models.find(|object| object.model() == Some(model));
                let found = found.ok_or_else(|| RecipeError::NoModel {
                    file: model.file.name.clone(),
                })?;
                found.solid.clone()
            }
            Shape::Scan(scan) => self.scan(scan, numbers)?,
            Shape::Photos(photos) => self.photos(photos, numbers)?,
            Shape::Part { recipe, scale } => {
                let [low, high] = crate::Placement::SCALES;
                for factor in scale {
                    within("scale", *factor, low, high)?;
                }
                let part = self.make_part(recipe, depth + 1).map_err(Failure::Inner)?.0;
                let [x, y, z] = *scale;
                if *scale == [1.0; 3] {
                    part
                } else {
                    part.transformed(Affine3::scale(Vec3::new(x, y, z)), tolerance)?
                }
            }
        };
        Ok(solid)
    }
}

impl Workshop<'_> {
    /// The surface of a scan, which is only calculated if nobody has done it before.
    fn scan(&self, scan: &Scan, numbers: &Numbers) -> Result<Solid, Failure> {
        const MOST_FILES: usize = 100;
        if scan.files.is_empty() || scan.files.len() > MOST_FILES {
            return Err(RecipeError::ScanFiles.into());
        }
        let unit = match &scan.scale {
            None => 1.0,
            Some(ScanScale::Unit(unit)) => numbers.number("unit", unit, 1e-6, 1e6)?,
            Some(ScanScale::Distance { from, to, is_mm }) => {
                let way = numbers.vector("to", to)? - numbers.vector("from", from)?;
                let length = way.norm();
                if length == 0.0 {
                    return Err(RecipeError::NoDirection("to").into());
                }
                within("unit", numbers.length("is_mm", is_mm)? / length, 1e-6, 1e6)?
            }
        };
        let mut files = Vec::new();
        let mut clouds = Vec::new();
        for ScanFile { file, turn, at_mm } in &scan.files {
            clouds.push(self.cloud(file)?);
            let mut place = Affine3::IDENTITY;
            for turn in turn {
                let angle = numbers.number("angle_rad", &turn.angle_rad, -TAU, TAU)?;
                place = numbers.turn(&turn.axis, angle)? * place;
            }
            let at = numbers.vector("at_mm", at_mm)?;
            let coordinates = |v: Vec3| [v.x, v.y, v.z];
            files.push(PlacedFile {
                file: file.clone(),
                place: [place.x_axis, place.y_axis, place.z_axis, at].map(coordinates),
            });
        }
        let detail = scan.detail_mm.as_ref();
        let detail = detail.map(|detail| numbers.length("detail_mm", detail));
        let within = numbers.optional_range(scan.within.as_ref())?;
        let request = ScanRequest {
            files,
            unit,
            detail: detail.transpose()?,
            within: within.map(|b| [b.min(), b.max()].map(|p| [p.x, p.y, p.z])),
            is_aligned: scan.aligned,
            are_photos: false,
        };
        self.surface(request, clouds)
    }

    /// The surface of an object from photos.
    fn photos(&self, photos: &Photos, numbers: &Numbers) -> Result<Solid, Failure> {
        const MOST_FILES: usize = 200;
        if photos.files.is_empty() || photos.files.len() > MOST_FILES {
            return Err(RecipeError::PhotoFiles.into());
        }
        let clouds: Result<Vec<_>, _> = photos.files.iter().map(|file| self.cloud(file)).collect();
        let files = photos.files.iter().map(|file| PlacedFile {
            file: file.clone(),
            place: [[0.0; 3]; 4],
        });
        let detail = photos.detail_mm.as_ref();
        let detail = detail.map(|detail| numbers.length("detail_mm", detail));
        let within = numbers.optional_range(photos.within.as_ref())?;
        let request = ScanRequest {
            files: files.collect(),
            unit: 1.0,
            detail: detail.transpose()?,
            within: within.map(|b| [b.min(), b.max()].map(|p| [p.x, p.y, p.z])),
            is_aligned: true,
            are_photos: true,
        };
        self.surface(request, clouds?)
    }

    /// The content of a file with points or a photo.
    fn cloud(&self, file: &FileReference) -> Result<Arc<Cloud>, RecipeError> {
        let mut known = self.materials.clouds.iter();
        let cloud = known.find(|cloud| cloud.file == *file);
        cloud.cloned().ok_or_else(|| RecipeError::NoModel {
            file: file.name.clone(),
        })
    }

    /// Notes that these surfaces are used. Returns `false` if one of them is not known.
    pub(super) fn use_scans(&self, requests: &[ScanRequest]) -> bool {
        requests.iter().all(|request| {
            let clouds = request.files.iter().map(|placed| self.cloud(&placed.file));
            let clouds: Result<Vec<_>, _> = clouds.collect();
            clouds.is_ok_and(|clouds| self.surface(request.clone(), clouds).is_ok())
        })
    }

    /// The same for smooth surfaces.
    pub(super) fn use_smooth(&self, keys: &[SmoothKey]) -> bool {
        keys.iter().all(|key| {
            let mut known = self.materials.smoothed.iter().chain(self.ready_smooth);
            let found = known.find(|smoothed| smoothed.key == *key).cloned();
            let is_known = found.is_some();
            self.used_smooth.borrow_mut().extend(found);
            is_known
        })
    }

    /// A smooth surface, which is only calculated if nobody has done it before.
    fn smooth(&self, request: SmoothRequest) -> Result<Solid, Failure> {
        let key = request.key();
        let mut used = self.used_smooth.borrow_mut();
        let known = used.iter().chain(&self.materials.smoothed);
        let mut known = known.chain(self.ready_smooth);
        let smoothed = match known.find(|smoothed| smoothed.key == key) {
            Some(known) => Arc::clone(known),
            None if self.is_deferring => {
                let job = Box::new(ScanJob::smooth(request));
                return Err(Failure::Inner(OperationError::NeedsScan(job)));
            }
            None => {
                let made = request.run(self.tolerance);
                Arc::new(made.map_err(|error| match error {
                    OperationError::Recipe { error, .. } => Failure::Here(error),
                    error => Failure::Inner(error),
                })?)
            }
        };
        let solid = smoothed.solid.clone();
        if !used.iter().any(|other| Arc::ptr_eq(other, &smoothed)) {
            used.push(smoothed);
        }
        Ok(solid)
    }

    /// The surface that a request describes, from what is known or calculated now.
    fn surface(&self, request: ScanRequest, clouds: Vec<Arc<Cloud>>) -> Result<Solid, Failure> {
        let known = |scanned: &&Arc<Scanned>| scanned.request == request;
        let used = self.used.borrow().iter().find(known).cloned();
        let known = used.or_else(|| self.materials.scans.iter().find(known).cloned());
        let scanned = if let Some(known) = known {
            known
        } else {
            let mut ready = self.ready.iter();
            let ready = ready.find(|ready| ready.request == request);
            let ready = if let Some(ready) = ready {
                (**ready).clone()
            } else {
                if self.is_deferring {
                    let job = Box::new(ScanJob::new(request, clouds));
                    return Err(Failure::Inner(OperationError::NeedsScan(job)));
                }
                let files: Vec<_> = clouds.iter().map(|c| Arc::clone(&c.content)).collect();
                let made = calculate(request, &files, self.tolerance, self.monitor);
                made.map_err(|error| match error {
                    OperationError::Recipe { error, .. } => Failure::Here(error),
                    error => Failure::Inner(error),
                })?
            };
            Arc::new(Scanned {
                request: ready.request,
                clouds,
                solid: ready.solid,
                summary: ready.summary,
            })
        };
        let solid = scanned.solid.clone();
        let mut used = self.used.borrow_mut();
        if !used.iter().any(|other| Arc::ptr_eq(other, &scanned)) {
            used.push(scanned);
        }
        Ok(solid)
    }
}

/// The largest or outermost face that looks in a direction, or the largest round one, entirely in a
/// box.
fn chosen_face(
    part: &Solid,
    towards: Option<Vec3>,
    is_outermost: bool,
    within: Option<Bounds3>,
    tolerance: &Tolerance,
) -> Result<SolidFace, RecipeError> {
    /// How far a face may turn away from the direction, as a cosine: about 25°.
    const NEARLY: f64 = 0.9;
    /// The smallest outermost face, compared with the largest one.
    const SMALLEST: f64 = 0.02;
    /// How far something may rise above the outermost face, in mm.
    const BELOW: f64 = 0.1;
    let direction = match towards.map(|towards| towards.normalized()) {
        Some(None) => return Err(RecipeError::NoDirection("towards")),
        Some(direction) => direction,
        None if within.is_none() => return Err(RecipeError::WhichFace),
        None => None,
    };
    let is_inside = |face: &SolidFace| {
        within.is_none_or(|within| {
            let room = Vec3::new(1.0, 1.0, 1.0) * NEAR;
            let within = Bounds3::from_points([within.min() - room, within.max() + room]);
            within.is_some_and(|within| {
                within.contains(face.bounds.min()) && within.contains(face.bounds.max())
            })
        })
    };
    let is_chosen = |face: &SolidFace| match direction {
        Some(direction) => {
            let plane = face.plane();
            plane.is_some_and(|plane| plane.normal().dot(direction) > NEARLY)
        }
        None => face.surface.is_some() && face.plane().is_none(),
    };
    // The largest one comes first.
    let faces = part.faces(tolerance).into_iter();
    let mut faces = faces.filter(|face| is_inside(face) && is_chosen(face));
    let mut chosen = faces.next().ok_or(RecipeError::NoExactFace)?;
    if let Some(direction) = direction.filter(|_| is_outermost) {
        let height = |face: &SolidFace| (face.bounds.center() - Point3::ORIGIN).dot(direction);
        let smallest = SMALLEST * chosen.area;
        for face in faces.take_while(|face| face.area >= smallest) {
            if height(&face) > height(&chosen) + NEAR {
                chosen = face;
            }
        }
        // Moving a face below the top of a ball would not make the part higher.
        let vertices = part.mesh().vertices().iter();
        let heights = vertices.map(|vertex| (*vertex - Point3::ORIGIN).dot(direction));
        if heights.fold(f64::NEG_INFINITY, f64::max) > height(&chosen) + BELOW {
            return Err(RecipeError::NotOutermost);
        }
    }
    Ok(chosen)
}

/// Why a step does not work: here, or in a part that it uses.
enum Failure {
    Here(RecipeError),
    Inner(OperationError),
}

impl<E: Into<RecipeError>> From<E> for Failure {
    fn from(error: E) -> Self {
        Self::Here(error.into())
    }
}

/// The edges that a step chooses.
struct Choice {
    kind: EdgeName,
    within: Option<Bounds3>,
    along: Option<Vec3>,
    /// The sides of the borders that contain them.
    borders: Option<Vec<[Point3; 2]>>,
    /// How far from a side a point may be, in mm.
    reach: f64,
}

impl Choice {
    fn new(edges: &Edges, part: &Solid, numbers: &Numbers, tolerance: &Tolerance) -> Made<Self> {
        let borders = edges.border.as_ref().map(|border| {
            let at = Point3::ORIGIN + numbers.vector("at_mm", &border.at_mm)?;
            let sharp = border.sharp_rad.as_ref();
            let sharp = sharp.map(|sharp| numbers.number("sharp_rad", sharp, 0.0, PI));
            let sharp = sharp.transpose()?.unwrap_or(SHARP);
            let borders = if border.whole {
                let patch = part.patch_at(at, sharp, f64::INFINITY, tolerance);
                let is_open = |patch: &SurfacePatch| patch.borders.len() < 2;
                let patch = if border.ring && patch.as_ref().is_none_or(is_open) {
                    part.ring_at(at, sharp, tolerance)
                } else {
                    patch
                };
                patch.map_or(Vec::new(), |patch| patch.borders)
            } else {
                part.loop_at(at, sharp, tolerance).into_iter().collect()
            };
            if borders.is_empty() {
                return Err(RecipeError::NoBorder);
            }
            let sides = borders.iter().flat_map(|border| {
                let next = border.iter().cycle().skip(1);
                border.iter().zip(next).map(|(&a, &b)| [a, b])
            });
            Ok(sides.collect())
        });
        let along = edges.along.as_ref();
        let along = along.map(|along| numbers.direction("along", along));
        Ok(Self {
            kind: edges.kind,
            within: numbers.optional_range(edges.within.as_ref())?,
            along: along.transpose()?,
            borders: borders.transpose()?,
            reach: tolerance.fit,
        })
    }

    fn contains(&self, line: &SharpLine) -> bool {
        let is_kind = match self.kind {
            EdgeName::Any => true,
            EdgeName::Outer => line.kind == EdgeKind::Outer,
            EdgeName::Inner => line.kind == EdgeKind::Inner,
        };
        let is_along = self.along.is_none_or(|along| {
            let mut sides = line.points.windows(2).map(|pair| pair[1] - pair[0]);
            !line.is_closed && sides.all(|side| side.cross(along).norm() < 0.02 * side.norm())
        });
        let within = |within: Bounds3| line.points.iter().all(|&point| within.contains(point));
        let at_border = |borders: &Vec<[Point3; 2]>| {
            // Also between the corners: an edge from one border to another one is on neither.
            let next = line.points.iter().skip(1);
            let middles = line.points.iter().zip(next).map(|(a, b)| a.midpoint(*b));
            line.points.iter().copied().chain(middles).all(|point| {
                let mut sides = borders.iter();
                sides.any(|&[a, b]| {
                    let along = b - a;
                    let share = (point - a).dot(along) / along.norm_squared();
                    a.lerp(b, share.clamp(0.0, 1.0)).distance(point) <= self.reach
                })
            })
        };
        is_kind
            && is_along
            && self.within.is_none_or(within)
            && self.borders.as_ref().is_none_or(at_border)
    }
}

/// The first hole that the line from an eye through a point enters, and otherwise the one nearest to the
/// point.
pub(crate) fn hole_seen(
    solid: &Solid,
    eye: Option<Point3>,
    at: Point3,
    tolerance: &Tolerance,
) -> Option<Hole> {
    let holes = solid.holes(tolerance);
    let seen = eye.and_then(|eye| {
        // What is behind the point is hidden, but the wall of a hole may be there itself.
        let shares = holes.iter().enumerate();
        let shares = shares.filter_map(|(index, hole)| Some((hole.crossed(eye, at)?, index)));
        // A window comes before the room behind it, which has the same mouth.
        shares.min_by(|a, b| {
            let is_same = (a.0 - b.0).abs() < 1e-9;
            let volumes = [a, b].map(|(_, index)| holes[*index].volume);
            let by_size = volumes[0].total_cmp(&volumes[1]);
            if is_same {
                by_size
            } else {
                a.0.total_cmp(&b.0)
            }
        })
    });
    match seen {
        Some((_, index)) => holes.into_iter().nth(index),
        None => nearest_hole(holes, solid, at),
    }
}

/// The hole nearest to a point. It may be a little away, because dimensions may have changed, but not
/// farther than the hole is large.
pub(crate) fn hole_at(solid: &Solid, at: Point3, tolerance: &Tolerance) -> Option<Hole> {
    nearest_hole(solid.holes(tolerance), solid, at)
}

fn nearest_hole(holes: Vec<Hole>, solid: &Solid, at: Point3) -> Option<Hole> {
    let distances = holes
        .into_iter()
        .map(|hole| (hole.distance(solid, at), hole));
    let (distance, hole) = distances.min_by(|a, b| {
        let by_size = a.1.volume.total_cmp(&b.1.volume);
        // The middle of a window is also in the mouth of the room behind it.
        let is_same = (a.0 - b.0).abs() < 1e-6;
        if is_same {
            by_size
        } else {
            a.0.total_cmp(&b.0)
        }
    })?;
    (distance <= 0.5 * hole.bounds.size().norm()).then_some(hole)
}

/// The edges of a solid that a choice contains, with the dimensions of its recipe.
pub(crate) fn chosen_lines(
    solid: &Solid,
    recipe: &Recipe,
    edges: &Edges,
    tolerance: &Tolerance,
) -> Result<Vec<SharpLine>, RecipeError> {
    let numbers = Numbers(Values::new(&recipe.parameters)?);
    let choice = Choice::new(edges, solid, &numbers, tolerance)?;
    let mut lines = solid.sharp_lines(SHARP, tolerance);
    lines.retain(|line| choice.contains(line));
    Ok(lines)
}

/// The start, the direction and the length of a deformation, which ends where the part ends.
fn extent(
    part: &Solid,
    at: &[Dimension; 3],
    axis: &[Dimension; 3],
    numbers: &Numbers,
) -> Made<(Point3, Vec3, f64)> {
    let start = Point3::ORIGIN + numbers.vector("at_mm", at)?;
    let axis = numbers.direction("axis", axis)?;
    let ends = part.mesh().vertices().iter();
    let length = ends
        .map(|&point| (point - start).dot(axis))
        .fold(0.0, f64::max);
    if length < NEAR {
        return Err(RecipeError::NothingThere);
    }
    Ok((start, axis, length))
}

fn side(
    side: &TextureSide,
    size: f64,
    part: &Solid,
    within: Option<Bounds3>,
    numbers: &Numbers,
) -> Made<Side> {
    // Upwards on walls, and backwards on the top.
    let up = |normal: Vec3| {
        let up = Vec3::Z - normal * normal.z;
        if up.norm() > 0.1 {
            up
        } else {
            Vec3::Y - normal * normal.y
        }
    };
    Ok(match side {
        TextureSide::Facing { normal } => {
            let normal = numbers.direction("normal", normal)?;
            let up = up(normal).normalized();
            let up = up.ok_or(RecipeError::NoDirection("normal"))?;
            Side::Facing {
                normal,
                across: up.cross(normal),
                up,
            }
        }
        TextureSide::Around { axis, center_mm } => {
            let axis = numbers.direction("axis", axis)?;
            let center = Point3::ORIGIN + numbers.vector("center_mm", center_mm)?;
            // Long triangles may cross the box without a corner in it.
            let triangles = part.mesh().corners().filter(|corners| {
                let around = Bounds3::from_points(corners.iter().copied());
                let is_there = |within: Bounds3| around.is_some_and(|b| within.intersects(b));
                within.is_none_or(is_there)
            });
            let radius = triangles.flatten().map(|p| (p - center).cross(axis).norm());
            let radius = radius.fold(0.0, f64::max);
            Side::Around {
                center,
                axis,
                across: axis
                    .any_perpendicular()
                    .ok_or(RecipeError::NoDirection("axis"))?,
                // Whole numbers, so that it closes.
                count: (TAU * radius / size).round().max(1.0),
            }
        }
    })
}

/// The transforms of all copies, the first of which changes nothing.
fn moves(repeat: &Repeat, numbers: &Numbers) -> Made<Vec<Affine3>> {
    let about = |center: Vec3, transform: Affine3| {
        Affine3::translation(center) * transform * Affine3::translation(-center)
    };
    Ok(match repeat {
        Repeat::Line { count, step_mm } => {
            let step = numbers.vector("step_mm", step_mm)?;
            let count = numbers.count("count", count, 1.0)?;
            (0..count)
                .map(|i| Affine3::translation(step * i as f64))
                .collect()
        }
        Repeat::Circle {
            count,
            axis,
            center_mm,
            angle_rad,
        } => {
            let count = numbers.count("count", count, 1.0)?;
            let center = numbers.vector("center_mm", center_mm)?;
            let angle = match angle_rad {
                Some(angle) => numbers.number("angle_rad", angle, -TAU, TAU)?,
                None => TAU / count as f64,
            };
            let mut places = vec![Affine3::IDENTITY];
            for i in 1..count {
                let turn = numbers.turn(axis, angle * i as f64)?;
                places.push(about(center, turn));
            }
            places
        }
        Repeat::Mirror { normal, center_mm } => {
            let normal = numbers.vector("normal", normal)?.normalized();
            let normal = normal.ok_or(RecipeError::NoDirection("normal"))?;
            let center = numbers.vector("center_mm", center_mm)?;
            let mirrored = |v: Vec3| v - normal * (2.0 * v.dot(normal));
            let mirror = Affine3 {
                x_axis: mirrored(Vec3::X),
                y_axis: mirrored(Vec3::Y),
                z_axis: mirrored(Vec3::Z),
                translation: Vec3::ZERO,
            };
            vec![Affine3::IDENTITY, about(center, mirror)]
        }
    })
}

/// The area inside an outline.
fn area(outline: &Outline, numbers: &Numbers, tolerance: &Tolerance) -> Made<Region2> {
    let curves: Vec<Curve2> = match outline {
        Outline::Rectangle {
            width_mm,
            depth_mm,
            corner_radius_mm,
        } => {
            let width = numbers.length("width_mm", width_mm)?;
            let depth = numbers.length("depth_mm", depth_mm)?;
            let most = width.min(depth) / 2.0;
            let radius = numbers.number("corner_radius_mm", corner_radius_mm, 0.0, most)?;
            rounded_rectangle(width, depth, radius)
        }
        Outline::Circle { radius_mm } => {
            let circle = Arc2::circle(Point2::ORIGIN, numbers.length("radius_mm", radius_mm)?);
            circle.into_iter().map(Curve2::from).collect()
        }
        Outline::RegularPolygon { sides, radius_mm } => {
            let sides = numbers.count("sides", sides, 3.0)?;
            let radius = numbers.length("radius_mm", radius_mm)?;
            let corner = |i: usize| {
                let (sin, cos) = libm::sincos(TAU * i as f64 / sides as f64);
                Point2::ORIGIN + Vec2::new(cos, sin) * radius
            };
            joined(&(0..sides).map(corner).collect::<Vec<_>>())
        }
        Outline::Polygon { points_mm } => {
            if points_mm.len() > MOST_POINTS {
                return Err(RecipeError::TooLarge);
            }
            let points = points_mm
                .iter()
                .map(|point| numbers.point("points_mm", point));
            joined(&points.collect::<Made<Vec<_>>>()?)
        }
        Outline::Text {
            text,
            height_mm,
            bolder_mm,
            font,
        } => {
            let height = numbers.number("height_mm", height_mm, 0.5, 1000.0)?;
            let bolder = numbers.number("bolder_mm", bolder_mm, -height, height)?;
            return super::text::region(text, height, bolder, *font, tolerance);
        }
        Outline::Path { start_mm, pieces } => {
            if pieces.len() > MOST_POINTS {
                return Err(RecipeError::TooLarge);
            }
            let start = numbers.point("start_mm", start_mm)?;
            let (mut place, mut curves) = (start, Vec::new());
            for piece in pieces {
                let (curve, end): (Curve2, Point2) = match piece {
                    Piece::Line { to_mm } => {
                        let end = numbers.point("to_mm", to_mm)?;
                        (Line::new(place, end).into(), end)
                    }
                    Piece::Arc { through_mm, to_mm } => {
                        let through = numbers.point("through_mm", through_mm)?;
                        let end = numbers.point("to_mm", to_mm)?;
                        // Three points on a line are a very flat arc.
                        let arc = Arc2::through(place, through, end);
                        let arc = arc.filter(|arc| arc.radius() < 100.0 * FAR);
                        (
                            arc.map_or_else(|| Line::new(place, end).into(), Curve2::from),
                            end,
                        )
                    }
                    Piece::Curve {
                        from_control_mm,
                        to_control_mm,
                        to_mm,
                    } => {
                        let first = numbers.point("from_control_mm", from_control_mm)?;
                        let second = numbers.point("to_control_mm", to_control_mm)?;
                        let end = numbers.point("to_mm", to_mm)?;
                        (Bezier::new([place, first, second, end]).into(), end)
                    }
                };
                if place != end {
                    curves.push(curve);
                }
                place = end;
            }
            if place != start {
                curves.push(Line::new(place, start).into());
            }
            curves
        }
    };
    let path = Path2::new(curves, tolerance.fit).map_err(|_| RecipeError::NoArea)?;
    let region = Region2::from_loops(&[path], FillRule::NonZero, tolerance);
    let region = region.map_err(|_| RecipeError::NoArea)?.region;
    if region.is_empty() {
        return Err(RecipeError::NoArea);
    }
    Ok(region)
}

/// Lines between points, back to the first one.
fn joined(points: &[Point2]) -> Vec<Curve2> {
    let next = points.iter().cycle().skip(1);
    let sides = points.iter().zip(next).filter(|(start, end)| start != end);
    sides
        .map(|(&start, &end)| Line::new(start, end).into())
        .collect()
}

/// A rectangle around the origin whose corners are quarters of a circle.
fn rounded_rectangle(width: f64, depth: f64, radius: f64) -> Vec<Curve2> {
    use std::f64::consts::FRAC_PI_2;
    let (x, y) = (width / 2.0, depth / 2.0);
    let corners = [(x, y), (-x, y), (-x, -y), (x, -y)];
    if radius == 0.0 {
        return joined(&corners.map(|(x, y)| Point2::new(x, y)));
    }
    let arcs = corners.into_iter().enumerate().filter_map(|(i, (x, y))| {
        let center = Point2::new(x - radius.copysign(x), y - radius.copysign(y));
        Arc2::new(center, radius, i as f64 * FRAC_PI_2, FRAC_PI_2).map(Curve2::from)
    });
    let arcs: Vec<Curve2> = arcs.collect();
    let next = arcs.iter().cycle().skip(1);
    let pairs = arcs.iter().zip(next).flat_map(|(arc, next)| {
        use slicerin_kernel::Curve as _;
        let (start, end) = (arc.end(), next.start());
        let side = (start.distance(end) > 1e-9).then(|| Line::new(start, end).into());
        std::iter::once(arc.clone()).chain(side)
    });
    pairs.collect()
}

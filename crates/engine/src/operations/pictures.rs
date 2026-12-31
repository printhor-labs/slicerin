//! Pictures of the document and of a plan.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::Monitor;
use slicerin_kernel::{Bounds2, Curve, Point2, Point3, Vec3};
use slicerin_motion::{Engagement, Role, Step, Work};

use super::exchange::Bytes;
use super::{Effect, Operation, PlanId};
use crate::drawing::{Canvas, camera, shaded};
use crate::error::OperationError;
use crate::session::Session;
use crate::settings::Profile;
use crate::view::PATH_SHARE;

/// The smallest and largest size of a picture, in pixels.
const SIZES: [u32; 2] = [64, 2048];

/// What is selected.
const SELECTED: [u8; 3] = [0x5c, 0xc8, 0xf5];
/// The colours of the objects, which repeat, and of what hangs.
const OBJECTS: [[u8; 3]; 4] = [
    [102, 170, 232],
    [150, 205, 130],
    [200, 150, 220],
    [225, 200, 110],
];
const HANGING: [u8; 3] = [240, 110, 60];
const BED: [u8; 3] = [90, 94, 106];

/// Draws the objects as they stand on the bed.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(default, deny_unknown_fields)]
pub struct DrawObjects {
    /// Direction from the objects to the viewer. X is to the right, Y to the back, and Z up. By
    /// default from the front right and above.
    pub from: [f64; 3],
    /// Length of the longest side of the picture, in pixels, from 64 to 2048.
    #[schemars(range(min = 64, max = 2048))]
    pub size: u32,
}

impl Default for DrawObjects {
    fn default() -> Self {
        Self {
            from: [1.0, -1.5, 1.2],
            size: 640,
        }
    }
}

/// Draws the lines of one layer of a plan from above.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct DrawLayer {
    /// The plan.
    pub plan: PlanId,
    /// The layer, counted from one at the bottom.
    pub layer: usize,
    /// Length of the longest side of the picture, in pixels, from 64 to 2048.
    #[serde(default = "default_size")]
    #[schemars(range(min = 64, max = 2048))]
    pub size: u32,
}

fn default_size() -> u32 {
    DrawObjects::default().size
}

/// A picture and what its colours mean.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Picture {
    /// The picture as a PNG file.
    pub png: Bytes,
    /// Width and height, in pixels.
    pub size: [u32; 2],
    /// The colours that appear.
    pub legend: Vec<LegendEntry>,
}

/// The meaning of a colour.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, JsonSchema)]
pub struct LegendEntry {
    /// The colour as `#rrggbb`. In space, sides away from the light are darker.
    pub color: String,
    /// What has this colour.
    pub meaning: String,
}

impl LegendEntry {
    fn new([r, g, b]: [u8; 3], meaning: impl Into<String>) -> Self {
        Self {
            color: format!("#{r:02x}{g:02x}{b:02x}"),
            meaning: meaning.into(),
        }
    }
}

fn checked(size: u32) -> Result<u32, OperationError> {
    let [min, max] = SIZES;
    if (min..=max).contains(&size) {
        return Ok(size);
    }
    Err(OperationError::PictureSize { size, min, max })
}

fn finish(canvas: &Canvas, legend: Vec<LegendEntry>) -> Result<Picture, OperationError> {
    let written = canvas.png();
    let (png, size) = written.map_err(|error| OperationError::Picture(error.to_string()))?;
    Ok(Picture {
        png: Bytes(png),
        size,
        legend,
    })
}

/// The colour and the name of a role.
fn style(role: Role) -> ([u8; 3], &'static str) {
    match role {
        Role::OuterWall => ([240, 120, 60], "outer wall"),
        Role::InnerWall => ([245, 200, 80], "inner walls"),
        Role::SolidInfill => ([190, 90, 200], "solid infill"),
        Role::Infill => ([200, 60, 70], "infill"),
        Role::Bridge => ([80, 160, 240], "bridges"),
        Role::Support => ([90, 200, 130], "supports"),
        Role::Brim => ([120, 210, 220], "brim"),
        Role::Skirt => ([140, 145, 160], "skirt"),
        Role::Overhang => ([230, 60, 50], "overhanging walls"),
        Role::PrimeLine => ([165, 125, 95], "prime line"),
        Role::Cut => ([240, 120, 60], "cuts"),
        Role::Engrave => ([190, 90, 200], "engraved areas"),
        Role::Score => ([80, 160, 240], "lines on the surface"),
        Role::Rough => ([245, 200, 80], "clearing"),
        Role::Finish => ([90, 200, 130], "finishing"),
        Role::Drill => ([200, 60, 70], "drilling"),
        Role::Entry => ([120, 210, 220], "ways into and out of the material"),
    }
}

impl Operation for DrawObjects {
    type Response = Picture;
    const NAME: &'static str = "draw_objects";
    const SUMMARY: &'static str = "Draws the objects on the bed, and in other colours the sides that hang too far to print \
         without supports, and what is selected.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Picture, OperationError> {
        let size = checked(self.size)?;
        let [x, y, z] = self.from;
        let camera = camera(Vec3::new(x, y, z)).ok_or(OperationError::NoDirection)?;
        let settings = session.settings();
        let limit = libm::sin(settings.process.support_angle_deg.to_radians());
        let on_bed = settings.process.first_layer_height_mm / 2.0;
        // Only a printer needs supports.
        let is_printer = settings.profile == Profile::Printer;
        let mut triangles = Vec::new();
        let mut legend = Vec::new();
        let mut hangs = false;
        for (index, (id, placed)) in session.document().objects.iter().enumerate() {
            let color = OBJECTS[index % OBJECTS.len()];
            let name = &placed.object.title;
            legend.push(LegendEntry::new(color, format!("object {id}, {name}")));
            let [x, y] = placed.placement.offset_mm;
            for corners in session.triangles(*id)? {
                let [a, b, c] = corners.map(|corner| corner + Vec3::new(x, y, 0.0));
                let Some(normal) = (b - a).cross(c - a).normalized() else {
                    continue;
                };
                let is_hanging =
                    is_printer && -normal.z > limit && [a, b, c].iter().any(|p| p.z > on_bed);
                hangs |= is_hanging;
                let color = if is_hanging { HANGING } else { color };
                triangles.push(([a, b, c], normal, color));
            }
        }
        if let Some(shape) = session.selection_shape()
            && !shape.triangles.is_empty()
        {
            /// So that it hides the object below it, in mm.
            const ABOVE: f64 = 0.02;
            let [x, y] = session.document().object(shape.object)?.placement.offset_mm;
            for corners in &shape.triangles {
                let [a, b, c] = *corners;
                if let Some(normal) = (b - a).cross(c - a).normalized() {
                    let shift = Vec3::new(x, y, 0.0) + normal * ABOVE;
                    triangles.push((corners.map(|corner| corner + shift), normal, SELECTED));
                }
            }
            legend.push(LegendEntry::new(SELECTED, "what is selected"));
        }
        if triangles.is_empty() {
            return Err(OperationError::NoObjects);
        }
        if hangs {
            legend.push(LegendEntry::new(HANGING, "hangs over the air"));
        }
        legend.push(LegendEntry::new(BED, "edge of the bed"));

        let seen = |point: Point3| camera.to_local(point);
        let flat = |point: Point3| Point2::new(point.x, point.y);
        let shown = triangles.iter().flat_map(|(corners, ..)| *corners);
        let shown = Bounds2::from_points(shown.map(|corner| flat(seen(corner))));
        let mut canvas = Canvas::new(shown.ok_or(OperationError::NoObjects)?, size);
        // The light comes from the viewer's left shoulder.
        let light = (camera.z_axis() * 2.0 - camera.x_axis() + camera.y_axis()).normalized();
        let light = light.unwrap_or(Vec3::Z);
        for (corners, normal, color) in triangles {
            canvas.triangle(corners.map(seen), shaded(color, normal, light));
        }
        let room = session.settings().work_space();
        let (x, y) = (room.width / 2.0, room.depth / 2.0);
        let corners = [(-x, -y), (x, -y), (x, y), (-x, y), (-x, -y)];
        let corners = corners.map(|(x, y)| seen(Point3::new(x, y, 0.0)));
        for side in corners.windows(2) {
            // It is behind everything, because it only shows where the bed ends.
            canvas.line(flat(side[0]), flat(side[1]), 0.0, f64::MIN, BED);
        }
        finish(&canvas, legend)
    }
}

impl Operation for DrawLayer {
    type Response = Picture;
    const NAME: &'static str = "draw_layer";
    const SUMMARY: &'static str =
        "Draws the lines of one layer of a plan from above, with a colour for each purpose.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Picture, OperationError> {
        let size = checked(self.size)?;
        let plan = session.find_plan(self.plan)?;
        let top = plan.top(self.layer)?;
        let tolerance = &session.tolerance;
        let is_here = |work: &&Work| (work.curve.end().z - top).abs() <= tolerance.grid;
        let works = plan.program.steps.iter().filter_map(|step| match step {
            Step::Work(work) => Some(work),
            // Lines around a part that turns have no layer to draw them in.
            Step::Travel(_) | Step::Lean(_) | Step::Event(_) => None,
        });
        let mut lines = Vec::new();
        let mut roles: Vec<Role> = Vec::new();
        for work in works.filter(is_here) {
            // Those of a cutter would hide each other.
            let width = match work.engagement {
                Engagement::Deposit { width, .. } => width.start.max(width.end),
                Engagement::Beam { width, .. } => width.max(0.1),
                Engagement::Mill { width, .. } => width * PATH_SHARE,
            };
            let samples = work.curve.flatten(tolerance.output);
            let points = samples.iter();
            let points = points.map(|sample| Point2::new(sample.point.x, sample.point.y));
            let points: Vec<Point2> = points.collect();
            lines.push((points, width, work.role));
            if !roles.contains(&work.role) {
                roles.push(work.role);
            }
        }
        let shown = lines.iter().flat_map(|(points, ..)| points.iter().copied());
        let shown = Bounds2::from_points(shown).ok_or(OperationError::NoObjects)?;
        let mut canvas = Canvas::new(shown, size);
        for (points, width, role) in &lines {
            for piece in points.windows(2) {
                // A little less than the width, so that neighbours can be told apart.
                canvas.line(piece[0], piece[1], width * 0.8, 0.0, style(*role).0);
            }
        }
        roles.sort();
        let legend = roles.into_iter().map(|role| {
            let (color, name) = style(role);
            LegendEntry::new(color, name)
        });
        finish(&canvas, legend.collect())
    }
}

//! A small case of what goes wrong, for those who have to find out why.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::{Monitor, Portion};
use slicerin_formats::{archive, stl};
use slicerin_kernel::{Affine3, Bounds3, Curve as _, Point3, Solid, Tolerance, Vec3};

use super::{Bytes, Effect, OpenJob, Operation, PlanObjects, WriteGcode};
use crate::document::ObjectId;
use crate::error::OperationError;
use crate::job::{JobFile, JobObject, checksum};
use crate::placement::Placement;
use crate::session::Session;
use crate::settings::{Profile, Settings};

/// Most times that a smaller piece is planned.
const MOST_ATTEMPTS: u32 = 48;

/// Exports what is needed to find out why the objects cannot be planned or their program is not safe. It looks for the
/// smallest piece of the objects that still fails in the same way, by planning pieces again and again, so it takes
/// longer than planning once. It fails if nothing is wrong with the objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ExportFailure {}

/// A failure that others can repeat.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FailureCase {
    /// A ZIP file with the piece as STL files, the settings, a job that uses both, and a text that explains them.
    pub content: Bytes,
    /// What is wrong with the objects.
    pub problem: String,
    /// Whether the piece in the file fails in the same way. If not, it is all of the objects, and what matters was lost
    /// when they became triangles.
    pub is_repeated: bool,
    /// Number of triangles in the file.
    pub triangles: usize,
    /// Width, depth and height of the piece, in mm.
    pub size_mm: [f64; 3],
}

/// What went wrong.
struct Failure {
    text: String,
    /// Where the first wrong step starts, on the bed.
    place: Option<Point3>,
}

impl Failure {
    /// The text without its numbers, which are others for each piece.
    fn kind(&self) -> String {
        let words = self.text.split_whitespace();
        let words = words.filter(|word| !word.contains(|c: char| c.is_ascii_digit()));
        words.collect::<Vec<_>>().join(" ")
    }
}

/// Only passes on whether it was cancelled and how far it is.
struct Quiet<'a>(&'a dyn Monitor);

impl Monitor for Quiet<'_> {
    fn progress(&self, share: f64) {
        self.0.progress(share);
    }
    fn is_cancelled(&self) -> bool {
        self.0.is_cancelled()
    }
}

/// Plans the document and writes its G-code. Returns why this is not possible, or `None` if it is.
fn failure_of(
    session: &mut Session,
    monitor: &dyn Monitor,
) -> Result<Option<Failure>, OperationError> {
    let monitor = &Quiet(monitor);
    let plan = session.run(&PlanObjects::default(), monitor);
    let written = plan.and_then(|plan| {
        let plan = plan.plan;
        session.run(&WriteGcode { plan }, monitor)
    });
    if monitor.is_cancelled() {
        return Err(OperationError::Cancelled);
    }
    Ok(written.err().map(|error| {
        let mut place = None;
        if let OperationError::Unsafe(problems) = &error
            && let Some(plan) = &session.plan
        {
            let first = problems.first().and_then(|problem| problem.first_step());
            let step = first.and_then(|first| plan.program.steps.get(first));
            place = step
                .and_then(|step| step.motion())
                .map(|(curve, _)| curve.start());
        }
        let text = error.to_string();
        Failure { text, place }
    }))
}

/// Solids where they stand on the bed, as files and a job.
struct Case {
    names: Vec<String>,
    files: Vec<Bytes>,
    job: JobFile,
}

impl Case {
    /// `supported` has points on the overhangs that get supports, if somebody has chosen them.
    fn new(solids: &[Solid], settings: &Settings, supported: Option<&[Point3]>) -> Self {
        let room = settings.work_space();
        let (mut names, mut files, mut objects) = (Vec::new(), Vec::new(), Vec::new());
        for (number, solid) in (1..).zip(solids) {
            let name = format!("part-{number}.stl");
            let content = stl::write_text(solid.mesh().corners()).into_bytes();
            let bounds = solid.bounds();
            let center = bounds.center();
            let supports = supported.map(|points| {
                let near = points.iter().filter(|point| {
                    let point = Bounds3::from_point(**point);
                    bounds.intersects(point)
                });
                near.map(|point| [point.x, point.y, point.z]).collect()
            });
            objects.push(JobObject {
                id: ObjectId(number),
                name: name.clone(),
                title: None,
                item: 0,
                size: content.len() as u64,
                checksum: format!("{:016x}", checksum(&content)),
                recipe: None,
                placement: Placement {
                    offset_mm: [center.x - room.width / 2.0, center.y - room.depth / 2.0],
                    ..Placement::default()
                },
                supports,
            });
            names.push(name);
            files.push(Bytes(content));
        }
        let version = JobFile::VERSION;
        let settings = settings.clone();
        let job = JobFile {
            version,
            objects,
            settings,
        };
        Self { names, files, job }
    }

    /// Does what someone who gets the files would do.
    fn failure(&self, monitor: &dyn Monitor) -> Result<Option<Failure>, OperationError> {
        let mut session = Session::default();
        let open = OpenJob {
            job: self.job.clone(),
            files: self.files.clone(),
        };
        if let Err(error) = session.run(&open, &Quiet(monitor)) {
            let text = error.to_string();
            return Ok(Some(Failure { text, place: None }));
        }
        failure_of(&mut session, monitor)
    }

    fn pack(&self, failure: &Failure, is_repeated: bool) -> Result<Vec<u8>, OperationError> {
        let failed = |error: String| OperationError::Export(error);
        let json = |value: Result<String, serde_json::Error>| {
            value
                .map(|text| text + "\n")
                .map_err(|error| failed(error.to_string()))
        };
        let job = json(serde_json::to_string_pretty(&self.job))?;
        let settings = json(serde_json::to_string_pretty(&self.job.settings))?;
        let text = format!(
            "Slicerin {}\n\nProblem of the original parts:\n{}\n\n{}\n\n\
             Repeat it: slicerin slice --job job.json -o out.gcode\n\
             Or open job.json together with the STL files in the app, and slice.\n\
             settings.json has only the settings, which job.json has too.\n",
            env!("CARGO_PKG_VERSION"),
            failure.text,
            if is_repeated {
                "The STL files are the smallest piece of them that was found to fail in the same way."
            } else {
                "The STL files are all of the parts, but they do not fail in the same way: what matters was lost when \
                 the parts became triangles."
            },
        );
        let mut files = vec![
            ("readme.txt", text.as_bytes()),
            ("job.json", job.as_bytes()),
            ("settings.json", settings.as_bytes()),
        ];
        let parts = self.names.iter().zip(&self.files);
        files.extend(parts.map(|(name, content)| (name.as_str(), content.0.as_slice())));
        archive::write(&files).map_err(|error| failed(error.to_string()))
    }
}

/// The parts of solids in a box. Those that are not there are left out.
fn crop(solids: &[Solid], bounds: Bounds3, tolerance: &Tolerance) -> Option<Vec<Solid>> {
    let Vec3 { x, y, z } = bounds.size();
    let (center, low) = (bounds.center(), bounds.min().z);
    let shift = Affine3::translation(Vec3::new(center.x, center.y, low));
    let room = Solid::cuboid([x, y, z], tolerance).ok()?;
    let room = room.transformed(shift, tolerance).ok()?;
    let near = solids
        .iter()
        .filter(|solid| solid.bounds().intersects(bounds));
    let pieces = near.filter_map(|solid| solid.intersection(&room, tolerance).ok());
    let pieces: Vec<_> = pieces.filter(|piece| piece.volume() > 0.0).collect();
    (!pieces.is_empty()).then_some(pieces)
}

fn around(solids: &[Solid]) -> Option<Bounds3> {
    let bounds = solids.iter().map(Solid::bounds);
    bounds.reduce(|all, one| all.union(one))
}

/// Looks for a small piece that fails in the same way.
///
/// It first tries boxes around the place of the failure, if it is known. Then each side of the box moves inwards as long
/// as the piece still fails, by half of the size and later by less. Nothing is assumed about why it fails: every piece
/// is written, read and planned like any other model.
///
/// # References
///
/// - A. Zeller and R. Hildebrandt (2002), *Simplifying and Isolating Failure-Inducing Input*,
///   [doi:10.1109/32.988498](https://doi.org/10.1109/32.988498)
struct Reducer<'a> {
    settings: &'a Settings,
    tolerance: &'a Tolerance,
    monitor: &'a dyn Monitor,
    kind: String,
    supported: Option<&'a [Point3]>,
    attempts: u32,
}

impl Reducer<'_> {
    /// The case of these solids, if it fails in the same way.
    fn attempt(&mut self, solids: &[Solid]) -> Result<Option<(Case, Failure)>, OperationError> {
        // Nobody knows how many follow, but it always goes on.
        let share = |attempts: u32| 1.0 - libm::pow(0.93, f64::from(attempts));
        let range = [share(self.attempts), share(self.attempts + 1)];
        self.attempts += 1;
        let case = Case::new(solids, self.settings, self.supported);
        let failure = case.failure(&Portion::new(self.monitor, range))?;
        let same = failure.filter(|failure| failure.kind() == self.kind);
        Ok(same.map(|failure| (case, failure)))
    }

    /// The height at which cutting changes nothing for the layers above.
    fn between_layers(&self, z: f64) -> f64 {
        let height = self.settings.process.layer_height_mm;
        match self.settings.profile {
            Profile::Printer if height > 0.0 => (z / height).floor() * height,
            _ => z,
        }
    }

    fn reduce(
        &mut self,
        whole: Vec<Solid>,
        place: Option<Point3>,
    ) -> Result<Option<(Vec<Solid>, Case)>, OperationError> {
        /// Distance from the place to the sides of the first boxes, in mm.
        const FIRST: [f64; 3] = [2.0, 5.0, 12.0];
        /// The smallest side that is worth making smaller, in mm.
        const SMALL: f64 = 0.5;
        let Some(all) = around(&whole) else {
            return Ok(None);
        };
        let mut found = None;
        for reach in place.iter().flat_map(|_| FIRST) {
            let Some(place) = place else { break };
            let side = Vec3::new(reach, reach, reach);
            let (mut low, high) = (place - side, place + side);
            low.z = self.between_layers(low.z.max(all.min().z));
            // On the bed, the piece may need all that is below it.
            for low in [
                low,
                Point3 {
                    z: all.min().z,
                    ..low
                },
            ] {
                let bounds = Bounds3::from_point(low).union(Bounds3::from_point(high));
                if found.is_none()
                    && let Some(pieces) = crop(&whole, bounds, self.tolerance)
                {
                    found = self.attempt(&pieces)?.map(|(case, _)| (pieces, case));
                }
            }
        }
        if found.is_none() {
            found = self.attempt(&whole)?.map(|(case, _)| (whole, case));
        }
        let Some((mut solids, mut case)) = found else {
            return Ok(None);
        };
        let mut share = 0.5;
        while share > 0.1 {
            let mut is_smaller = false;
            for side in 0..6 {
                let Some(bounds) = around(&solids) else { break };
                let (mut low, mut high) = (bounds.min(), bounds.max());
                let size = bounds.size();
                let (axis, is_low) = (side / 2, side % 2 == 0);
                let (from, to, length) = match axis {
                    0 => (&mut low.x, &mut high.x, size.x),
                    1 => (&mut low.y, &mut high.y, size.y),
                    _ => (&mut low.z, &mut high.z, size.z),
                };
                if length < SMALL || self.attempts >= MOST_ATTEMPTS {
                    continue;
                }
                if is_low {
                    *from += share * length;
                } else {
                    *to -= share * length;
                }
                if axis == 2 && is_low {
                    // The piece goes down to the bed, but its layers stay the same.
                    let height = bounds.min().z;
                    low.z = height + self.between_layers(low.z - height);
                    if low.z <= height {
                        continue;
                    }
                }
                let bounds = Bounds3::from_point(low).union(Bounds3::from_point(high));
                let Some(pieces) = crop(&solids, bounds, self.tolerance) else {
                    continue;
                };
                if let Some((smaller, _)) = self.attempt(&pieces)? {
                    (solids, case, is_smaller) = (pieces, smaller, true);
                }
            }
            if !is_smaller {
                share /= 2.0;
            }
        }
        Ok(Some((solids, case)))
    }
}

impl Operation for ExportFailure {
    type Response = FailureCase;
    const NAME: &'static str = "export_failure";
    const SUMMARY: &'static str = "Exports the smallest piece of the objects that still cannot be planned, with the settings, as a ZIP file to report the failure.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(
        &self,
        session: &mut Session,
        monitor: &dyn Monitor,
    ) -> Result<FailureCase, OperationError> {
        /// The part of the work until the failure is known.
        const KNOWN: f64 = 0.2;
        let (first, rest) = (
            Portion::new(monitor, [0.0, KNOWN]),
            Portion::new(monitor, [KNOWN, 1.0]),
        );
        let failure = failure_of(session, &first)?.ok_or(OperationError::NoFailure)?;
        let (settings, tolerance) = (session.settings().clone(), session.tolerance);
        let room = settings.work_space();
        let mut whole = Vec::new();
        let objects = &session.document().objects;
        let is_chosen = objects.values().any(|placed| placed.supports.is_some());
        let mut supported = Vec::new();
        for (id, placed) in objects {
            let solid = placed.solid(&tolerance)?;
            let origin = placed.placement.origin(&solid, room.width, room.depth);
            let shift = Affine3::translation(Point3::ORIGIN - origin);
            let moved = solid.transformed(shift, &tolerance);
            let shapes = if is_chosen {
                session.overhangs(*id)?
            } else {
                Vec::new()
            };
            let shapes = shapes.iter().filter(|shape| shape.summary.is_supported);
            let place = super::selection::Stand::new(placed, &tolerance)?;
            supported.extend(
                shapes.map(|shape| place.to_solid(shape.summary.at_mm) + (Point3::ORIGIN - origin)),
            );
            whole.push(moved.map_err(|error| OperationError::Export(error.to_string()))?);
        }
        let supported = is_chosen.then_some(&supported[..]);
        let mut reducer = Reducer {
            settings: &settings,
            tolerance: &tolerance,
            monitor: &rest,
            kind: failure.kind(),
            supported,
            attempts: 0,
        };
        let reduced = reducer.reduce(whole.clone(), failure.place)?;
        let is_repeated = reduced.is_some();
        let (solids, case) = reduced.unwrap_or_else(|| {
            let case = Case::new(&whole, &settings, supported);
            (whole, case)
        });
        let size = around(&solids).map_or(Vec3::ZERO, |bounds| bounds.size());
        let triangles = solids.iter().map(|solid| solid.mesh().triangles().len());
        let content = Bytes(case.pack(&failure, is_repeated)?);
        monitor.progress(1.0);
        Ok(FailureCase {
            content,
            problem: failure.text,
            is_repeated,
            triangles: triangles.sum(),
            size_mm: [size.x, size.y, size.z],
        })
    }
}

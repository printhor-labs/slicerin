//! Help with decisions: which side goes down, and which of several ideas is better.

use std::collections::HashMap;

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use slicerin_cam::monitor::{Diagnostic, Monitor, Portion, Stage};
use slicerin_kernel::{Rotation3, Solid, Vec3};
use slicerin_motion::Role;

use super::documents::merged;
use super::output::report;
use super::planning::DiagnosticGroup;
use super::{Effect, Operation, PlanObjects};
use crate::document::{Command, History, ObjectId};
use crate::error::OperationError;
use crate::placement::Placement;
use crate::session::Session;

/// The most orientations that are measured, apart from the present one.
const CANDIDATES: usize = 24;

/// The most alternatives that one request compares, because each one is planned.
pub(crate) const MOST_ALTERNATIVES: usize = 8;

/// Two faces look in the same direction if their normals differ less than about this.
const SAME_DIRECTION: f64 = 0.01;

/// Looks for good sides to lay an object on. It is quick, because nothing is planned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct SuggestOrientations {
    /// The object.
    pub object: ObjectId,
    /// The most suggestions to return, from 1 to 24.
    #[serde(default = "default_count")]
    #[schemars(range(min = 1, max = 24))]
    pub count: usize,
}

fn default_count() -> usize {
    5
}

/// Orientations, the best one first.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Suggestions {
    /// How the object stands now.
    pub current: Orientation,
    /// Other ways to place it. Those that need the least support come first. If the difference
    /// is less than a hundredth of the volume of the box around the object, the lowest does.
    pub suggestions: Vec<Orientation>,
}

/// A way to turn an object. All values are estimates from its surface.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, JsonSchema)]
pub struct Orientation {
    /// The placement that turns it like this, for `place_object` or `compare_alternatives`.
    pub placement: Placement,
    /// Its height, in mm.
    pub height_mm: f64,
    /// Area that touches the bed, in mm².
    pub contact_mm2: f64,
    /// Area that hangs further than the support angle of the settings allows, in mm².
    pub overhang_mm2: f64,
    /// Space between those areas and the bed, in mm³. Supports fill a part of it. Where the
    /// object itself is below, it is less.
    pub support_space_mm3: f64,
}

/// Plans several alternatives and measures them. The document does not change.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CompareAlternatives {
    /// The alternatives, from 1 to 8. One without changes is the document as it is.
    #[schemars(length(min = 1, max = 8))]
    pub alternatives: Vec<Alternative>,
}

/// Changes to try.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct Alternative {
    /// A name to recognise it in the answer.
    pub name: String,
    /// Objects that stand in another way. The others stay as they are.
    #[serde(default)]
    pub placements: Vec<NewPlacement>,
    /// Settings that differ from the present ones, as in `adjust_settings`.
    #[serde(default)]
    pub settings: Map<String, Value>,
}

/// Another placement for an object.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct NewPlacement {
    /// The object.
    pub object: ObjectId,
    /// Where it stands.
    pub placement: Placement,
}

/// What each alternative needs.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Comparison {
    /// The alternatives, in the order of the request.
    pub alternatives: Vec<Estimate>,
}

/// What an alternative needs.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Estimate {
    /// Its name.
    pub name: String,
    /// Why it is not possible, or nothing if it is.
    pub problem: Option<String>,
    /// What it needs, if it is possible. It passed all checks.
    pub needs: Option<Needs>,
}

/// Time and material of a plan.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Needs {
    /// Estimated time, in seconds, without heating and homing.
    pub duration_s: f64,
    /// Length of filament, in mm.
    pub filament_mm: f64,
    /// Volume of all material, in mm³.
    pub volume_mm3: f64,
    /// Volume of the supports, in mm³. It is part of the volume of all material.
    pub support_mm3: f64,
    /// Number of layers.
    pub layers: usize,
    /// Places where the print may not be as expected.
    pub diagnostics: Vec<DiagnosticGroup>,
}

impl Orientation {
    /// Measures a solid that would be turned further, so that `down` points to the bed.
    ///
    /// A face hangs if the angle between it and the vertical is larger than `limit`. Each one
    /// adds the prism between it and the bed.
    ///
    /// # References
    ///
    /// - P. Alexander, S. Allen, D. Dutta (1998), *Part orientation and build cost determination
    ///   in layered manufacturing*,
    ///   [doi:10.1016/S0010-4485(97)00083-3](https://doi.org/10.1016/S0010-4485(97)00083-3)
    pub(super) fn measure(solid: &Solid, down: Vec3, limit: f64, touching: f64) -> Measured {
        // The box visits all points, so it is only made once.
        let center = solid.bounds().center();
        let height = |point: slicerin_kernel::Point3| -(point - center).dot(down);
        let heights = solid.mesh().vertices().iter().map(|vertex| height(*vertex));
        let (lowest, highest) = heights.fold((f64::INFINITY, f64::NEG_INFINITY), |range, h| {
            (range.0.min(h), range.1.max(h))
        });
        let mut measured = Measured {
            height: highest - lowest,
            ..Measured::default()
        };
        for corners in solid.mesh().corners() {
            let [a, b, c] = corners;
            let normal = (b - a).cross(c - a) / 2.0;
            let area = normal.norm();
            let projected = normal.dot(down);
            // The sine of the angle to the vertical is the share that looks down.
            if projected <= limit * area || projected <= 0.0 {
                continue;
            }
            let heights = corners.map(|corner| height(corner) - lowest);
            if heights.iter().all(|height| *height <= touching) {
                measured.contact += area;
            } else {
                measured.overhang += area;
                measured.space += projected * heights.iter().sum::<f64>() / 3.0;
            }
        }
        measured
    }
}

/// What is known about a direction.
#[derive(Debug, Clone, Copy, Default)]
pub(super) struct Measured {
    pub height: f64,
    pub contact: f64,
    pub overhang: f64,
    pub space: f64,
}

/// The directions in which the largest areas of the surface look, and those of the axes.
fn directions(solid: &Solid) -> Vec<Vec3> {
    let mut areas: HashMap<[i64; 3], (Vec3, usize)> = HashMap::new();
    for (index, [a, b, c]) in solid.mesh().corners().enumerate() {
        let normal = (b - a).cross(c - a);
        if let Some(unit) = normal.normalized() {
            let key = [unit.x, unit.y, unit.z].map(|part| (part / SAME_DIRECTION).round() as i64);
            let entry = areas.entry(key).or_insert((Vec3::ZERO, index));
            entry.0 += normal;
        }
    }
    // The order of a hash map is random, so equal areas keep the order of the triangles.
    let mut areas: Vec<_> = areas.into_values().collect();
    areas.sort_by(|a, b| b.0.norm().total_cmp(&a.0.norm()).then(a.1.cmp(&b.1)));
    let axes = [Vec3::X, Vec3::Y, Vec3::Z];
    let axes = axes.into_iter().flat_map(|axis| [-axis, axis]);
    let faces = areas.into_iter().filter_map(|(sum, _)| sum.normalized());
    let mut found: Vec<Vec3> = Vec::new();
    for direction in faces.take(CANDIDATES).chain(axes) {
        let is_new = |other: &Vec3| !other.is_close(direction, 2.0 * SAME_DIRECTION);
        if found.iter().all(is_new) {
            found.push(direction);
        }
    }
    found
}

impl Operation for SuggestOrientations {
    type Response = Suggestions;
    const NAME: &'static str = "suggest_orientations";
    const SUMMARY: &'static str =
        "Suggests sides to lay an object on, with estimates of height, contact and supports.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Suggestions, OperationError> {
        let count = within("count", self.count, CANDIDATES)?;
        let placed = session.document().object(self.object)?;
        let solid = &*placed.solid(&session.tolerance)?;
        let process = &session.settings().process;
        let limit = libm::sin(process.support_angle_deg.to_radians());
        let touching = process.first_layer_height_mm / 2.0;
        let before = placed.placement.rotation().unwrap_or(Rotation3::IDENTITY);
        let describe = |down: Vec3, rotation: [f64; 4]| {
            let found = Orientation::measure(solid, down, limit, touching);
            Orientation {
                placement: Placement {
                    rotation,
                    ..placed.placement
                },
                height_mm: found.height,
                contact_mm2: found.contact,
                overhang_mm2: found.overhang,
                support_space_mm3: found.space,
            }
        };
        let current = describe(-Vec3::Z, placed.placement.rotation);
        let turned = directions(solid).into_iter().filter_map(|down| {
            let turn = Rotation3::between(down, -Vec3::Z)?;
            Some(describe(down, (turn * before).quaternion()))
        });
        let mut suggestions: Vec<Orientation> = turned.collect();
        // It would fall over on an edge or on a tip.
        if suggestions.iter().any(|found| found.contact_mm2 > 0.0) {
            suggestions.retain(|found| found.contact_mm2 > 0.0);
        }
        let size = solid.bounds().size();
        let step = size.x * size.y * size.z / 100.0;
        let rank = |found: &Orientation| (found.support_space_mm3 / step).round();
        suggestions.sort_by(|a, b| {
            let supports = rank(a).total_cmp(&rank(b));
            supports.then(a.height_mm.total_cmp(&b.height_mm))
        });
        suggestions.truncate(count);
        Ok(Suggestions {
            current,
            suggestions,
        })
    }
}

/// Checks that a number of things is from one to some limit.
fn within(name: &'static str, count: usize, most: usize) -> Result<usize, OperationError> {
    if (1..=most).contains(&count) {
        return Ok(count);
    }
    Err(OperationError::Count { name, count, most })
}

/// The progress of one of several plans.
struct Share<'a> {
    inner: &'a dyn Monitor,
    index: usize,
    count: usize,
}

impl Monitor for Share<'_> {
    fn progress(&self, share: f64) {
        let done = self.index as f64 + share;
        self.inner.progress(done / self.count as f64);
    }
    fn is_cancelled(&self) -> bool {
        self.inner.is_cancelled()
    }
    // What is found is part of the answer, and not about the document.
    fn diagnostic(&self, _: Diagnostic) {}
    fn stage(&self, _: Stage) {}
}

impl Alternative {
    fn needs(&self, session: &Session, monitor: &dyn Monitor) -> Result<Needs, OperationError> {
        let mut trial = Session {
            history: History::new(session.document().clone()),
            plan: None,
            tolerance: session.tolerance,
            selection: None,
            tools: session.tools.clone(),
            ready_scans: session.ready_scans.clone(),
            ready_smooth: session.ready_smooth.clone(),
            is_deferring: session.is_deferring,
            ready_parts: Vec::new(),
            ready_files: Vec::new(),
        };
        let settings = merged(trial.settings(), &self.settings)?;
        let settings = Command::ChangeSettings(Box::new(settings));
        trial.history.apply(settings)?;
        let placements = self.placements.iter();
        let placements = placements.map(|new| (new.object, new.placement)).collect();
        trial.history.apply(Command::Place(placements))?;
        let planning = Portion::new(monitor, [0.0, 0.6]);
        let summary = trial.run(&PlanObjects::default(), &planning)?;
        let plan = trial.find_plan(summary.plan)?;
        let report = report(
            &plan.verify(&trial.tolerance, &Portion::new(monitor, [0.6, 1.0]))?,
            plan,
        );
        let supports = report.deposits.iter();
        let supports = supports.filter(|deposit| deposit.role == Role::Support);
        Ok(Needs {
            duration_s: report.duration_s,
            filament_mm: report.filament_mm,
            volume_mm3: report.volume_mm3,
            support_mm3: supports.map(|deposit| deposit.volume_mm3).sum(),
            layers: summary.layers,
            diagnostics: summary.diagnostics,
        })
    }
}

impl Operation for CompareAlternatives {
    type Response = Comparison;
    const NAME: &'static str = "compare_alternatives";
    const SUMMARY: &'static str = "Plans several orientations or settings and compares their time, material and supports, \
         without changing the document.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(
        &self,
        session: &mut Session,
        monitor: &dyn Monitor,
    ) -> Result<Comparison, OperationError> {
        let count = within("alternatives", self.alternatives.len(), MOST_ALTERNATIVES)?;
        let mut alternatives = Vec::new();
        for (index, alternative) in self.alternatives.iter().enumerate() {
            let share = Share {
                inner: monitor,
                index,
                count,
            };
            let needs = alternative.needs(session, &share);
            if monitor.is_cancelled() {
                needs?;
                break;
            }
            let problem = needs.as_ref().err().map(ToString::to_string);
            alternatives.push(Estimate {
                name: alternative.name.clone(),
                problem,
                needs: needs.ok(),
            });
        }
        Ok(Comparison { alternatives })
    }
}

//! The surfaces of objects that hang in the air, and which of them get supports.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::Monitor;
use slicerin_kernel::{Overhang, Point3, Solid, Tolerance};

use super::selection::Stand;
use super::{Effect, Operation};
use crate::document::{Command, ObjectId, Placed};
use crate::error::OperationError;
use crate::session::Session;
use crate::settings::Settings;

/// Longer bridges sink in the middle, so they need supports, in mm.
const LONGEST_BRIDGE: f64 = 30.0;

/// How far a chosen point may be from its overhang, in mm.
const REACH: f64 = 0.05;

/// Lists the surfaces of an object that hang in the air, as it stands now, and which of them get supports. They lean more
/// than the setting `support_angle_deg` from the vertical and look down.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ListOverhangs {
    /// The object.
    pub object: ObjectId,
}

/// Chooses which overhangs of an object get supports. The choice is part of the document, and is used whether or not
/// the setting `supports` is on.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct ChooseSupports {
    /// The object.
    pub object: ObjectId,
    /// Which ones.
    pub choice: SupportChoice,
}

/// A choice of overhangs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum SupportChoice {
    /// Leaves it to the setting `supports` again: all (without bridges, see `support_skip_bridges`) or none, also after the object is turned or changed.
    Automatic {},
    /// All overhangs that there are now, without bridges if the setting `support_skip_bridges` is on.
    All {},
    /// None of them.
    None {},
    /// These too, besides those that already have supports.
    Add {
        /// A point on each of them, such as `at_mm` of `list_overhangs`, in the coordinates of the recipe, in mm.
        at_mm: Vec<[f64; 3]>,
    },
    /// No longer these.
    Remove {
        /// A point on each of them, such as `at_mm` of `list_overhangs`, in the coordinates of the recipe, in mm.
        at_mm: Vec<[f64; 3]>,
    },
}

/// A surface that hangs in the air.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct OverhangSummary {
    /// A point on it, for `choose_supports`, in the coordinates of the recipe, in mm.
    pub at_mm: [f64; 3],
    /// Its area, in mm².
    pub area_mm2: f64,
    /// Its size along X, Y and Z of the machine, in mm.
    pub size_mm: [f64; 3],
    /// How far its lowest point is above the bed, in mm.
    pub height_mm: f64,
    /// Whether it is held at both ends and short enough, so that the nozzle can cross it as a bridge.
    pub is_bridge: bool,
    /// Whether it gets supports.
    pub is_supported: bool,
}

/// The overhangs of an object.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct OverhangList {
    /// Whether the setting `supports` decides, because nobody has chosen any.
    pub is_automatic: bool,
    /// How many there are.
    pub count: usize,
    /// How many of them get supports.
    pub supported: usize,
    /// The largest ones first. At most 100.
    pub overhangs: Vec<OverhangSummary>,
}

/// A surface that hangs in the air, to draw it.
#[derive(Debug, Clone)]
pub struct OverhangShape {
    /// What is known about it.
    pub summary: OverhangSummary,
    /// The positions of its triangles in [`Session::triangles`], sorted.
    pub numbers: Vec<usize>,
    /// Its triangles, in the same coordinates.
    pub triangles: Vec<[Point3; 3]>,
}

/// The overhangs of a solid as it stands that are worth supports. Smaller ones than a dot of the nozzle hold themselves.
pub(super) fn overhangs(solid: &Solid, settings: &Settings) -> Vec<Overhang> {
    let process = &settings.process;
    let touching = process.first_layer_height_mm / 2.0;
    let mut found = solid.overhangs(process.support_angle_deg.to_radians(), touching);
    let dot = process.bead_width_mm * process.bead_width_mm;
    found.retain(|overhang| overhang.area > dot);
    found
}

/// Whether the nozzle can cross an overhang without supports.
fn is_bridge(overhang: &Overhang) -> bool {
    overhang.span.is_some_and(|span| span <= LONGEST_BRIDGE)
}

/// Whether an overhang gets supports when all do.
fn needs_supports(overhang: &Overhang, settings: &Settings) -> bool {
    !(settings.process.support_skip_bridges && is_bridge(overhang))
}

/// For each overhang, whether it gets supports.
fn supported(
    placed: &Placed,
    solid: &Solid,
    found: &[Overhang],
    settings: &Settings,
    tolerance: &Tolerance,
) -> Result<Vec<bool>, OperationError> {
    let Some(chosen) = &placed.supports else {
        let is_on = settings.process.supports;
        let gets = |overhang| is_on && needs_supports(overhang, settings);
        return Ok(found.iter().map(gets).collect());
    };
    let stand = Stand::new(placed, tolerance)?;
    let points = chosen.iter().map(|&at| stand.to_solid(at));
    let points: Vec<Point3> = points.collect();
    let is_chosen = |overhang: &Overhang| {
        let mut points = points.iter();
        points.any(|&point| overhang.is_near(solid, point, REACH))
    };
    Ok(found.iter().map(is_chosen).collect())
}

/// The triangles of an object that get supports, in the coordinates of its solid as it stands, or `None` if the setting
/// `supports` decides for all of them alike.
pub(super) fn chosen_triangles(
    placed: &Placed,
    settings: &Settings,
    tolerance: &Tolerance,
) -> Result<Option<Vec<[Point3; 3]>>, OperationError> {
    let process = &settings.process;
    let is_automatic = placed.supports.is_none();
    if is_automatic && !(process.supports && process.support_skip_bridges) {
        return Ok(None);
    }
    let solid = placed.solid(tolerance)?;
    let found = overhangs(&solid, settings);
    if is_automatic && !found.iter().any(is_bridge) {
        return Ok(None);
    }
    let supported = supported(placed, &solid, &found, settings, tolerance)?;
    let chosen = found.iter().zip(supported).filter(|(_, is)| *is);
    let triangles = chosen.flat_map(|(overhang, _)| overhang.corners(&solid));
    Ok(Some(triangles.collect()))
}

impl Session {
    /// The points that somebody has chosen for supports, or `None` if the settings decide.
    pub fn chosen_supports(&self, object: ObjectId) -> Option<&[[f64; 3]]> {
        let placed = self.document().objects.get(&object)?;
        placed.supports.as_deref()
    }

    /// The overhangs of an object with their triangles, the largest ones first. The time grows with the number of
    /// triangles.
    pub fn overhangs(&self, object: ObjectId) -> Result<Vec<OverhangShape>, OperationError> {
        let (placed, settings) = (self.document().object(object)?, self.settings());
        let solid = placed.solid(&self.tolerance)?;
        let stand = Stand::new(placed, &self.tolerance)?;
        let found = overhangs(&solid, settings);
        let supported = supported(placed, &solid, &found, settings, &self.tolerance)?;
        let bed = solid.bounds().min().z;
        let shapes = found.iter().zip(supported).map(|(overhang, is_supported)| {
            let size = overhang.bounds.size();
            let place = |corner: Point3| corner + stand.shift;
            OverhangShape {
                summary: OverhangSummary {
                    at_mm: stand.of_solid(overhang.point),
                    area_mm2: overhang.area,
                    size_mm: [size.x, size.y, size.z],
                    height_mm: overhang.bounds.min().z - bed,
                    is_bridge: is_bridge(overhang),
                    is_supported,
                },
                numbers: overhang.triangles.clone(),
                triangles: overhang.corners(&solid).map(|all| all.map(place)).collect(),
            }
        });
        Ok(shapes.collect())
    }
}

impl OverhangList {
    fn new(session: &Session, object: ObjectId) -> Result<Self, OperationError> {
        /// More would only fill the memory of an AI model.
        const MOST: usize = 100;
        let found = session.overhangs(object)?;
        let supported = found.iter().filter(|shape| shape.summary.is_supported);
        Ok(Self {
            is_automatic: session.document().object(object)?.supports.is_none(),
            count: found.len(),
            supported: supported.count(),
            overhangs: found
                .into_iter()
                .take(MOST)
                .map(|shape| shape.summary)
                .collect(),
        })
    }
}

impl Operation for ListOverhangs {
    type Response = OverhangList;
    const NAME: &'static str = "list_overhangs";
    const SUMMARY: &'static str =
        "Lists the surfaces of an object that hang in the air, and which of them get supports.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<OverhangList, OperationError> {
        OverhangList::new(session, self.object)
    }
}

impl Operation for ChooseSupports {
    type Response = OverhangList;
    const NAME: &'static str = "choose_supports";
    const SUMMARY: &'static str =
        "Chooses which overhangs of an object get supports: all, none, or one by one.";
    const EFFECT: Effect = Effect::Undoable;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<OverhangList, OperationError> {
        let placed = session.document().object(self.object)?;
        let (settings, tolerance) = (session.settings(), &session.tolerance);
        let solid = placed.solid(tolerance)?;
        let stand = Stand::new(placed, tolerance)?;
        let found = overhangs(&solid, settings);
        let mut is_chosen = supported(placed, &solid, &found, settings, tolerance)?;
        let choice = match &self.choice {
            SupportChoice::Automatic {} => None,
            SupportChoice::All {} => {
                let all = found
                    .iter()
                    .map(|overhang| needs_supports(overhang, settings));
                Some(all.collect())
            }
            SupportChoice::None {} => Some(Vec::new()),
            SupportChoice::Add { at_mm } | SupportChoice::Remove { at_mm } => {
                let is_wanted = matches!(self.choice, SupportChoice::Add { .. });
                for &at in at_mm {
                    let point = stand.to_solid(at);
                    let mut all = found.iter();
                    let is_it = |overhang: &Overhang| overhang.is_near(&solid, point, REACH);
                    let index = all.position(is_it).ok_or(OperationError::NoOverhang)?;
                    is_chosen[index] = is_wanted;
                }
                Some(is_chosen)
            }
        };
        let choice = choice.map(|is_chosen| {
            let chosen = found.iter().zip(is_chosen).filter(|(_, is)| *is);
            let points = chosen.map(|(overhang, _)| stand.of_solid(overhang.point));
            points.collect::<Vec<_>>()
        });
        if choice != placed.supports {
            let command = Command::Support(self.object, choice);
            session.history.apply(command)?;
        }
        OverhangList::new(session, self.object)
    }
}

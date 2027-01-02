//! Whether an object can be printed as it stands.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use slicerin_cam::monitor::Monitor;
use slicerin_cam::planar;
use slicerin_kernel::{Frame, MiddleLine, Solid, Vec3};

use super::advice::Orientation;
use super::{Effect, InspectObject, Operation};
use crate::document::ObjectId;
use crate::error::OperationError;
use crate::session::Session;
use crate::settings::Profile;

/// The most layers that are looked at.
const MOST_LAYERS: usize = 200;

/// Share of the box around an object that must touch the bed.
const SMALL_CONTACT: f64 = 0.02;

/// Looks for what would make the print of an object fail, or its cut with a laser or a milling cutter,
/// as it stands now and with the present settings. Nothing is planned, so it is quick.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct CheckObject {
    /// The object.
    pub object: ObjectId,
}

/// What was found.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct Printability {
    /// Whether nothing was found.
    pub is_ready: bool,
    /// What could go wrong, with something to do about it.
    pub issues: Vec<PrintabilityIssue>,
}

/// Something that could go wrong.
#[derive(Debug, Clone, PartialEq, Serialize, JsonSchema)]
pub struct PrintabilityIssue {
    /// What it is.
    pub kind: PrintabilityName,
    /// The same for a person, with what can be done.
    pub message: String,
    /// How much: an area in mm² for overhangs and for the contact with the bed, a width in mm for
    /// thin walls, and a part from 0 to 1 for guessed surfaces.
    pub amount: Option<f64>,
    /// One place where it happens, in the coordinates of `inspect_object`, in mm.
    pub example_mm: Option<[f64; 3]>,
}

/// What could go wrong.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum PrintabilityName {
    /// The surface has holes, or triangles that do not fit.
    BrokenSurface,
    /// It does not fit into the machine where it stands.
    OutsideMachine,
    /// A wall is thinner than a line of material.
    ThinWall,
    /// Areas hang in the air, and there are no supports.
    Overhang,
    /// It touches the bed with very little area.
    SmallContact,
    /// Surfaces are neither level nor vertical, which a laser cannot cut.
    NotFlat,
    /// Surfaces look down, where a cutter from above cannot go.
    Undercut,
    /// A part of a scanned surface was not measured, so its form is a guess.
    Guessed,
}

/// The points of a middle line without its ends that become narrower. Any sharp corner ends with no
/// width, but only a place between two wider ones, or all of a wall, is a thin wall. Nothing is left
/// of a line that becomes wider all the way, because that is a corner.
fn without_tips<P>(points: &[(P, f64)]) -> &[(P, f64)] {
    let is_wider = |pair: &[(P, f64)]| pair[1].1 > pair[0].1 + 1e-6;
    let first = points.windows(2).take_while(|pair| is_wider(pair)).count();
    if first > 0 && first + 1 == points.len() {
        return &[];
    }
    let points = &points[first..];
    let is_narrower = |pair: &[(P, f64)]| pair[0].1 > pair[1].1 + 1e-6;
    let last = points.windows(2).rev().take_while(|pair| is_narrower(pair));
    let last = last.count();
    if first == 0 && last > 0 && last + 1 == points.len() {
        return &[];
    }
    &points[..points.len() - last]
}

/// Area that is neither level nor vertical, in mm².
fn leaning(solid: &Solid) -> f64 {
    const LEVEL: f64 = 1e-3;
    let areas = solid.mesh().corners().map(|[a, b, c]| {
        let double = (b - a).cross(c - a);
        let (up, area) = (double.z.abs(), double.norm());
        let is_square = up <= LEVEL * area || up >= (1.0 - LEVEL) * area;
        if is_square { 0.0 } else { area / 2.0 }
    });
    areas.sum()
}

impl Operation for CheckObject {
    type Response = Printability;
    const NAME: &'static str = "check_object";
    const SUMMARY: &'static str = "Checks whether an object can be printed, cut or milled with the current profile: closed surface, thin walls, overhangs, \
         contact with the bed and size of the machine.";
    const EFFECT: Effect = Effect::ReadOnly;
    const IS_IDEMPOTENT: bool = true;

    fn run(&self, session: &mut Session, _: &dyn Monitor) -> Result<Printability, OperationError> {
        use PrintabilityName as Name;
        let object = self.object;
        let measured = session.run(&InspectObject { object }, &())?;
        let settings = session.settings().clone();
        let placed = session.document().object(object)?;
        let solid = &*placed.solid(&session.tolerance)?;
        let mut issues = Vec::new();
        let mut add = |kind, amount, example_mm, message: String| {
            issues.push(PrintabilityIssue {
                kind,
                message,
                amount,
                example_mm,
            });
        };
        if !measured.is_closed {
            let first = measured.defects.first();
            add(
                Name::BrokenSurface,
                None,
                first.map(|defect| defect.first_mm),
                "The surface is not closed, so parts of it may be missing. Repair the model."
                    .to_owned(),
            );
        }
        if !measured.is_inside_machine {
            add(
                Name::OutsideMachine,
                None,
                None,
                "It does not fit into the machine here. Move, turn, scale or divide it.".to_owned(),
            );
        }

        match settings.profile {
            Profile::Printer => {
                // Narrow places of the layers. The width of a line is what the process can make.
                let width = settings.process.bead_width_mm;
                let layers = planar::layers(solid, &settings.printer().layer_heights())?;
                let stride = layers.len().div_ceil(MOST_LAYERS).max(1);
                let layers: Vec<_> = layers.into_iter().step_by(stride).collect();
                let mut thinnest: Option<(f64, [f64; 3])> = None;
                let sections = planar::slice(solid, &Frame::WORLD, &layers, &session.tolerance);
                for (layer, section) in layers.iter().zip(sections) {
                    let lines =
                        section?
                            .region
                            .middle_lines(width, width, session.tolerance.output);
                    // Shorter ones only come from the chords of curves.
                    let is_long = |line: &&MiddleLine| {
                        let next = line.points.iter().skip(1);
                        let sides = line.points.iter().zip(next).map(|(a, b)| a.0.distance(b.0));
                        sides.sum::<f64>() >= width
                    };
                    let walls = lines.iter().filter(is_long);
                    for (point, narrow) in walls.flat_map(|line| without_tips(&line.points)) {
                        if *narrow < 0.95 * width
                            && thinnest.is_none_or(|(least, _)| *narrow < least)
                        {
                            thinnest = Some((*narrow, [point.x, point.y, layer.middle()]));
                        }
                    }
                }
                if let Some((narrow, place)) = thinnest {
                    add(
                        Name::ThinWall,
                        Some(narrow),
                        Some(place),
                        format!(
                            "A wall is only {narrow:.2} mm thick, less than a line of {width} mm, so it may \
                     be missing. Make it at least {:.1} mm thick.",
                            2.0 * width
                        ),
                    );
                }

                let limit = libm::sin(settings.process.support_angle_deg.to_radians());
                let touching = settings.process.first_layer_height_mm / 2.0;
                let stand = Orientation::measure(solid, -Vec3::Z, limit, touching);
                let size = measured.size_mm;
                let hanging = if placed.supports.is_some() {
                    let shapes = session.overhangs(object)?;
                    let without = shapes.iter().filter(|shape| !shape.summary.is_supported);
                    without.map(|shape| shape.summary.area_mm2).sum()
                } else if settings.process.supports {
                    0.0
                } else {
                    stand.overhang
                };
                // A few overhanging triangles of a small hole do no harm.
                if hanging > 10.0 * width * width {
                    add(
                        Name::Overhang,
                        Some(hanging),
                        None,
                        format!(
                            "{:.0} mm² hang in the air. Small bridges may work. Otherwise turn it \
                     (suggest_orientations), choose supports for it (choose_supports), or change the form.",
                            hanging
                        ),
                    );
                }
                if stand.contact < SMALL_CONTACT * size[0] * size[1] {
                    add(
                        Name::SmallContact,
                        Some(stand.contact),
                        None,
                        format!(
                            "Only {:.1} mm² touch the bed, so it may come loose. Lay it on a flat side.",
                            stand.contact
                        ),
                    );
                }
            }
            Profile::Laser => {
                let leaning = leaning(solid);
                if leaning > 0.01 * solid.surface_area() {
                    add(
                        Name::NotFlat,
                        Some(leaning),
                        None,
                        format!(
                            "{leaning:.0} mm² are neither level nor vertical, but a laser cuts straight \
                             down. It cuts the outline at half of the height."
                        ),
                    );
                }
            }
            Profile::Mill => {
                let stand = Orientation::measure(solid, -Vec3::Z, 0.01, 0.01);
                if stand.overhang > 1.0 {
                    add(
                        Name::Undercut,
                        Some(stand.overhang),
                        None,
                        format!(
                            "{:.0} mm² look down, where a cutter from above cannot go, so material \
                             stays below them. Turn the part, or divide it and mill the pieces from \
                             both sides.",
                            stand.overhang
                        ),
                    );
                }
            }
        }
        for scan in measured.scans.iter().filter(|scan| scan.guessed > 0.01) {
            add(
                Name::Guessed,
                Some(scan.guessed),
                None,
                format!(
                    "{:.0} % of the scanned surface was not measured, so its form is a guess. \
                     `inspect_object` lists the places. Scan them, cut them off, or replace them by \
                     a shape of known size.",
                    100.0 * scan.guessed
                ),
            );
        }
        Ok(Printability {
            is_ready: issues.is_empty(),
            issues,
        })
    }
}

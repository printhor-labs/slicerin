//! Layers that follow the top of the part (CLFDM).
//!
//! The parts are moved to a space in which the curved layers are flat. There they are planned like all others, and
//! afterwards the finished program is moved back.

use slicerin_cam::monitor::{Diagnostic, DiagnosticCode, Monitor};
use slicerin_kernel::{
    Curve as _, Curve3, LayerField, LayerLimits, Lifted, Line, Point2, Point3, Solid, Tolerance,
    Vec3,
};
use slicerin_motion::{Engagement, Profile, Program, Role, Step, Travel, Work};

use crate::plan::{FdmInput, PlanError};
use crate::settings::FdmSettings;

/// Shorter lines have no direction, in mm.
const SHORTEST: f64 = 1e-6;

/// If the layers follow less of the top than this, the user should know.
const MOST_OF_IT: f64 = 0.9;

/// The parts in the space where their layers are flat, and the way back.
pub struct Curved {
    pub field: LayerField,
    /// The parts where they are on the machine.
    pub solids: Vec<Solid>,
}

/// What the layers may do with these settings: what the user allows, and what the head leaves room for.
pub fn limits(settings: &FdmSettings) -> LayerLimits {
    /// The part of the room of the head that is used. The rest is for beads, which are not a surface.
    const USED: f64 = 0.9;
    let process = &settings.process;
    let head = settings.print_head();
    let usual = process.layer_height_mm;
    let wanted = libm::tan(process.max_layer_slope_deg.to_radians());
    // On a slope, the side of the level tip goes deeper than its middle. The deepest place is the near side of a bead whose
    // middle is half of a bead farther away, because the top of a bead is as level as the tip that made it.
    let reach = head.shape.tip_radius + process.bead_width_mm / 2.0;
    let pressed = USED * head.rubbing / reach;
    // A bead is never higher than wide.
    let highest = process.max_layer_height_mm.min(process.min_bead_width_mm);
    LayerLimits {
        slope: wanted.min(pressed).min(USED * head.shape.rise),
        thinnest: (process.min_layer_height_mm / usual).min(1.0),
        thickest: (highest / usual).max(1.0),
        head_radius: head.shape.reach(),
        head_room: USED * head.shape.length,
    }
}

/// Calculates the layers and flattens the parts. `None` if flat layers are as good.
pub fn prepare(
    input: &FdmInput,
    settings: &FdmSettings,
    monitor: &dyn Monitor,
) -> Result<Option<Curved>, PlanError> {
    let origin = |index: usize| Point3::ORIGIN - input.parts[index].origin;
    let parts = input.parts.iter().enumerate();
    let solids: Vec<(&Solid, Vec3)> = parts
        .map(|(index, part)| (part.solid, origin(index)))
        .collect();
    let process = &settings.process;
    let field = LayerField::new(
        &solids,
        process.first_layer_height_mm,
        process.layer_height_mm,
        &limits(settings),
    );
    let place = solids.first().map_or(Point2::ORIGIN, |(solid, offset)| {
        let middle = solid.bounds().center() + *offset;
        Point2::new(middle.x, middle.y)
    });
    let Some(field) = field else {
        // Otherwise the beads may still find something.
        if !process.layer_shape.is_antialiased() {
            monitor.diagnostic(Diagnostic::new(DiagnosticCode::NothingToFollow, 0, place));
        }
        return Ok(None);
    };
    if field.followed() < MOST_OF_IT {
        monitor.diagnostic(Diagnostic::new(DiagnosticCode::PartlyFollowed, 0, place));
    }
    let mut flat = Vec::with_capacity(solids.len());
    for (solid, offset) in solids {
        if monitor.is_cancelled() {
            return Err(PlanError::Cancelled);
        }
        let flattened = field.flatten(solid, offset, input.tolerance.fit, input.tolerance);
        flat.push(flattened.map_err(PlanError::Curved)?.solid);
    }
    Ok(Some(Curved {
        field,
        solids: flat,
    }))
}

/// Moves a program with flat layers to the curved ones.
///
/// All that is printed up to a layer is below its surface, so a travel that follows the surface touches nothing
/// either. Lines are at most `tolerance.output` away from the exact ones. Half of it is for curves, which become lines, and
/// half for leaving out corners.
pub fn lift(
    flat: Program,
    field: &LayerField,
    settings: &FdmSettings,
    tolerance: &Tolerance,
) -> Program {
    let half = tolerance.output / 2.0;
    let highest = settings.machine.max_height_mm;
    let flow = settings.material.max_flow_mm3_s;
    let mut steps = Vec::with_capacity(flat.steps.len() * 2);
    let mut layers = Vec::with_capacity(flat.layers.len());
    // Where the last movement really ended, so that there is never a gap.
    let mut end: Option<Point3> = None;
    for (index, step) in flat.steps.into_iter().enumerate() {
        while flat
            .layers
            .get(layers.len())
            .is_some_and(|first| *first <= index)
        {
            layers.push(steps.len());
        }
        let (curve, work) = match &step {
            Step::Travel(travel) => (&travel.curve, None),
            Step::Work(work) => (&work.curve, bead(work)),
            Step::Lean(_) | Step::Event(_) => {
                steps.push(step);
                continue;
            }
        };
        let chain = chain(curve, field, half);
        let whole = chain.last().map_or(0.0, |last| last.1);
        let speed = step.motion().map_or(0.0, |(_, speed)| speed);
        for pair in chain.windows(2) {
            let ([from, to], shares) = ([pair[0].0, pair[1].0], [pair[0].1, pair[1].1]);
            let at = |lifted: Lifted| Point3 {
                z: lifted.point.z.min(highest),
                ..lifted.point
            };
            let start = end.unwrap_or_else(|| at(from));
            let target = at(to);
            if start.distance(target) < SHORTEST {
                continue;
            }
            let curve: Curve3 = Line::new(start, target).into();
            end = Some(target);
            let Some((width, height, role)) = work else {
                steps.push(Step::Travel(Travel { curve, speed }));
                continue;
            };
            let share = shares.map(|share| if whole > 0.0 { share / whole } else { 0.0 });
            let engagement = Engagement::Deposit {
                width: Profile {
                    start: width.at(share[0]),
                    end: width.at(share[1]),
                },
                height: Profile {
                    start: height.at(share[0]) * from.factor,
                    end: height.at(share[1]) * to.factor,
                },
            };
            // The nozzle cannot melt more where the layer is thicker.
            let area = [0.0, 1.0].map(|at| section(engagement, at));
            let speed = speed.min(flow / area[0].max(area[1]));
            steps.push(Step::Work(Work {
                curve,
                speed,
                engagement,
                role,
            }));
        }
    }
    layers.resize(flat.layers.len(), steps.len());
    Program { steps, layers }
}

/// The points of a curve in the curved layer, each with its distance from the start, seen from above.
fn chain(curve: &Curve3, field: &LayerField, tolerance: f64) -> Vec<(Lifted, f64)> {
    let samples = curve.flatten(tolerance);
    let mut chain: Vec<(Lifted, f64)> = Vec::new();
    for pair in samples.windows(2) {
        let [from, to] = [pair[0].point, pair[1].point];
        let [start, end] = [from, to].map(|point| Point2::new(point.x, point.y));
        let before = chain.last().map_or(0.0, |last| last.1);
        let lifted = if start.distance(end) < SHORTEST {
            let lifted = [from, to].map(|point| {
                let place = Point2::new(point.x, point.y);
                let z = field.height(place, point.z);
                Lifted {
                    point: Point3 { z, ..point },
                    factor: if point.z > field.base() {
                        field.factor(place)
                    } else {
                        1.0
                    },
                }
            });
            lifted.to_vec()
        } else {
            // A layer is level, unless its beads follow the surface.
            let mut lifted = field.lift(Line::new(start, end), from.z.max(to.z), tolerance);
            if from.z != to.z {
                let length = start.distance(end);
                for Lifted { point, factor } in &mut lifted {
                    let share = Point2::new(point.x, point.y).distance(start) / length;
                    let flat = from.z + (to.z - from.z) * share;
                    let above = flat - field.base();
                    point.z = if above > 0.0 {
                        field.base() + *factor * above
                    } else {
                        flat
                    };
                }
            }
            lifted
        };
        let skipped = usize::from(!chain.is_empty());
        chain.extend(lifted.into_iter().skip(skipped).map(|lifted| {
            let along = Point2::new(lifted.point.x, lifted.point.y).distance(start);
            (lifted, before + along)
        }));
    }
    chain
}

/// The shape of a bead and what it is for. `None` for everything but beads, which a printer does not have.
fn bead(work: &Work) -> Option<(Profile, Profile, Role)> {
    match work.engagement {
        Engagement::Deposit { width, height } => Some((width, height, work.role)),
        Engagement::Beam { .. } | Engagement::Mill { .. } => None,
    }
}

/// Area of the section of a bead at a share of its length, in mm².
pub fn section(engagement: Engagement, share: f64) -> f64 {
    let Engagement::Deposit { width, height } = engagement else {
        return 0.0;
    };
    let bead = Engagement::Deposit {
        width: Profile::constant(width.at(share)),
        height: Profile::constant(height.at(share)),
    };
    bead.volume(1.0, 0.0, 1.0)
}

#[cfg(test)]
pub(crate) mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use slicerin_motion::verify;

    use super::*;
    use crate::plan::{FdmPart, plan};
    use crate::settings::LayerShape;

    /// A lens of 30 mm × 24 mm and 6 mm high in the middle, or a box of the same height.
    pub(crate) fn part(top: impl Fn(f64, f64) -> f64) -> Solid {
        let at = |x: i32, y: i32| Point3::new(f64::from(x), f64::from(y), 0.0);
        let up = |p: Point3| Point3::new(p.x, p.y, top(p.x, p.y));
        let mut triangles = Vec::new();
        let mut quad = |a: Point3, b: Point3, c: Point3, d: Point3| {
            triangles.extend([[a, b, c], [a, c, d]]);
        };
        for (x, y) in (0..30).flat_map(|x| (0..24).map(move |y| (x, y))) {
            let [a, b, c, d] = [at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)];
            quad(a, d, c, b);
            quad(up(a), up(b), up(c), up(d));
        }
        for x in 0..30 {
            let [a, b, c, d] = [at(x, 0), at(x + 1, 0), at(x + 1, 24), at(x, 24)];
            quad(a, b, up(b), up(a));
            quad(c, d, up(d), up(c));
        }
        for y in 0..24 {
            let [a, b, c, d] = [at(30, y), at(30, y + 1), at(0, y + 1), at(0, y)];
            quad(a, b, up(b), up(a));
            quad(c, d, up(d), up(c));
        }
        let solid = Solid::from_triangles(&triangles, &Tolerance::default())
            .unwrap()
            .solid;
        assert!(solid.is_closed());
        solid
    }

    pub(crate) fn dome(x: f64, y: f64) -> f64 {
        6.0 - ((x - 15.0) * (x - 15.0) + (y - 12.0) * (y - 12.0)) / 160.0
    }

    pub(crate) fn settings(layer_shape: LayerShape) -> FdmSettings {
        let mut settings = FdmSettings::default();
        settings.process.layer_shape = layer_shape;
        settings.process.skirt_loops = 0;
        settings
    }

    pub(crate) fn planned(solid: &Solid, settings: &FdmSettings) -> Program {
        let origin = Point3::new(-50.0, -50.0, 0.0);
        let input = FdmInput {
            parts: &[FdmPart {
                solid,
                origin,
                supported: None,
            }],
            tolerance: &Tolerance::default(),
        };
        plan(&input, settings, &()).unwrap()
    }

    /// Distances of the top beads from the surface, for places that are far enough from the sides: the highest bead at
    /// each place of a grid.
    pub(crate) fn distances(program: &Program) -> Vec<f64> {
        distances_from(program, &dome)
    }

    pub(crate) fn distances_from(program: &Program, surface: &dyn Fn(f64, f64) -> f64) -> Vec<f64> {
        let mut tops = vec![f64::MIN; 22 * 16];
        for step in &program.steps {
            let Step::Work(work) = step else { continue };
            for share in 0..=20 {
                let share = f64::from(share) / 20.0;
                let point = work.curve.point(share);
                let (x, y) = (point.x - 50.0 - 4.0, point.y - 50.0 - 4.0);
                if (0.0..22.0).contains(&x) && (0.0..16.0).contains(&y) {
                    let top = &mut tops[y as usize * 22 + x as usize];
                    *top = top.max(point.z - surface(x + 4.0, y + 4.0));
                }
            }
        }
        tops
    }

    #[test]
    fn a_curved_top_has_no_steps() {
        let solid = part(dome);
        let spread = [LayerShape::Flat, LayerShape::Conformal].map(|shape| {
            let settings = settings(shape);
            let program = planned(&solid, &settings);
            let verified = verify(&program, &settings.machine(), &Tolerance::default());
            assert!(verified.is_ok(), "{:?}", verified.err());
            let distances = distances(&program);
            let high = distances.iter().copied().fold(f64::MIN, f64::max);
            let low = distances.iter().copied().fold(f64::MAX, f64::min);
            assert!(high.abs().max(low.abs()) < 0.3, "from {low} to {high}");
            high - low
        });
        assert!(spread[0] > 0.12, "{spread:?}");
        assert!(spread[1] < 0.05, "{spread:?}");
    }

    /// Nothing gets lost on the way between both spaces.
    #[test]
    fn curved_layers_have_the_volume_of_the_part() {
        let solid = part(dome);
        let mut settings = settings(LayerShape::Conformal);
        settings.process.infill_density = 1.0;
        let flat = FdmSettings {
            process: crate::settings::ProcessSettings {
                layer_shape: LayerShape::Flat,
                ..settings.process
            },
            ..settings.clone()
        };
        let volume = |settings: &FdmSettings| {
            let program = planned(&solid, settings);
            let verified = verify(&program, &settings.machine(), &Tolerance::default()).unwrap();
            verified.statistics().total().volume
        };
        let (curved, level) = (volume(&settings), volume(&flat));
        assert!((curved / level - 1.0).abs() < 0.03, "{curved} {level}");
    }

    /// A slope that the layers follow as far as the settings allow must not press the nozzle into the beads beside it.
    #[test]
    fn the_steepest_layers_leave_room_for_the_tip() {
        for layer_height_mm in [0.2, 0.3] {
            let mut settings = settings(LayerShape::Conformal);
            settings.process.layer_height_mm = layer_height_mm;
            settings.process.max_layer_slope_deg = 45.0;
            settings.process.min_layer_height_mm = 0.05;
            settings.machine.nozzle_length_mm = 20.0;
            let limit = limits(&settings).slope;
            for share in [0.7, 0.8, 0.9] {
                let slope = share * limit;
                let solid = part(|x, y| 12.0 - slope * (Vec3::new(x - 15.0, y - 12.0, 0.0).norm()));
                let program = planned(&solid, &settings);
                assert!(!program.layers.is_empty());
                let verified = verify(&program, &settings.machine(), &Tolerance::default());
                assert!(
                    verified.is_ok(),
                    "{share} {layer_height_mm}: {:?}",
                    verified.err()
                );
            }
        }
    }

    #[test]
    fn a_level_part_is_printed_as_always() {
        let solid = part(|_, _| 4.0);
        let [flat, curved] = [LayerShape::Flat, LayerShape::Conformal]
            .map(|shape| planned(&solid, &settings(shape)));
        assert_eq!(flat, curved);
    }

    #[test]
    fn beads_keep_their_limits() {
        let solid = part(dome);
        let settings = settings(LayerShape::Conformal);
        let program = planned(&solid, &settings);
        let (mut thin, mut thick) = (f64::MAX, f64::MIN);
        for step in &program.steps {
            let Step::Work(work) = step else { continue };
            let Engagement::Deposit { height, .. } = work.engagement else {
                continue;
            };
            for height in [height.start, height.end] {
                (thin, thick) = (thin.min(height), thick.max(height));
            }
            let (from, to) = (work.curve.start(), work.curve.end());
            let level = Point2::new(from.x, from.y).distance(Point2::new(to.x, to.y));
            let slope = (to.z - from.z).abs() - 0.02;
            assert!(slope <= level * limits(&settings).slope, "{work:?}");
            let flow = section(work.engagement, 0.0) * work.speed;
            assert!(flow <= settings.material.max_flow_mm3_s * (1.0 + 1e-9));
        }
        assert!(
            thin >= 0.1 - 1e-9 && thick <= 0.3 + 1e-9,
            "from {thin} to {thick}"
        );
        assert!(thick - thin > 0.05, "from {thin} to {thick}");
    }
}

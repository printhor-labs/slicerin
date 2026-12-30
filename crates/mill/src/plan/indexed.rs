//! Milling from several sides, with the part turned between them and still while the tool cuts.

use std::cell::RefCell;
use std::sync::Arc;

use slicerin_cam::monitor::{Diagnostic, DiagnosticCode, Monitor, Portion};
use slicerin_kernel::{
    Affine3, Arc2, Bounds2, Bounds3, Cutter, CutterSurface, Frame, HeightField, Join, Line,
    Obstacles, Path2, Point2, Point3, Region2, Rotation3, Solid, SolidError, Surface, Vec3,
};
use slicerin_motion::{
    Blank, CONTACT, Event, Head, Machine, Material, Program, RamRoom, Role, Route, Step, Tool, Turn,
};

use super::leaning;
use super::{
    ARCS, FINEST, Job, MillError, MillInput, MillPlan, MillSettings, NOTHING, divided, level_faces,
};
use crate::finish::{self, Free};
use crate::holes;
use crate::settings::{FinishPattern, RotaryAxes};
use crate::shadow::{Edge, Shadows, bands};
use crate::way::{Feeds, Way};

/// The most lines on which the material is followed, for each side.
const MOST_LINES: f64 = 4e5;

/// The most lines to find out which side sees what.
const COARSE_LINES: f64 = 4e4;

/// The surface of the parts is judged at about this many places.
const SAMPLES: f64 = 4000.0;

/// A side is worth its time if it reaches this much new surface, in mm² and as a share of all.
const WORTH: [f64; 2] = [1.0, 1e-3];

/// The most faces whose direction is tried.
const MOST_FACES: usize = 40;

/// How thick the table or the chuck is, in mm.
const HOLDER: f64 = 20.0;

/// How much narrower the neck below the parts is than they are, in mm, so that a ball does not touch it when it
/// finishes their lower edge.
const NECK: f64 = 0.1;

/// How far from their lower end the parts are cut to know how they stand, in mm.
const INSIDE: f64 = 0.05;

/// The parts and what holds them, in the coordinates of the program before any turn.
struct Setup {
    parts: Vec<Solid>,
    /// Material that stays, with a neck to each part if there is one, and the table or the chuck.
    holding: Vec<Solid>,
    /// The material that may be removed.
    stock: Bounds3,
    /// Where the rotary axes meet.
    center: Point3,
    /// The largest distance from there to anything that turns.
    swing: f64,
}

/// One side that comes up.
struct Side {
    turn: Turn,
    /// The parts and what holds them, as they are turned.
    solids: Vec<Solid>,
    /// Around the parts alone.
    parts: Bounds3,
}

/// A place where one side has something to remove.
struct Window {
    area: Bounds2,
    /// Where the material begins.
    top: f64,
    levels: Vec<f64>,
    waterlines: Vec<f64>,
}

fn box_solid(bounds: Bounds3, job: &MillInput) -> Result<Solid, SolidError> {
    let size = bounds.size();
    let solid = Solid::cuboid([size.x, size.y, size.z], job.tolerance)?;
    let shift = bounds.min() - solid.bounds().min();
    solid.transformed(Affine3::translation(shift), job.tolerance)
}

/// A disc around the Z axis, below the origin.
fn disc(radius: f64, input: &MillInput) -> Result<Solid, MillError> {
    let circle = Arc2::circle(Point2::ORIGIN, radius).ok_or(MillError::Nothing)?;
    let path = Path2::new(vec![circle.into()], 0.0).map_err(|_| MillError::Nothing)?;
    let fill = slicerin_kernel::FillRule::NonZero;
    let region = Region2::from_loops(&[path], fill, input.tolerance)?.region;
    Ok(Solid::extrusion(&region, -HOLDER, input.tolerance)?)
}

/// What stays between the foot and the lower ends of the parts: a little narrower than the parts are there, and
/// `length` mm long along `out`.
///
/// # References
///
/// - [Parallel curve](https://en.wikipedia.org/wiki/Parallel_curve)
fn necks(
    parts: &[Solid],
    foot: Point3,
    out: Vec3,
    length: f64,
    input: &MillInput,
) -> Result<Vec<Solid>, MillError> {
    let tolerance = input.tolerance;
    let low = foot + out * length;
    let Some(frame) = Frame::from_normal(low + out * INSIDE, out) else {
        return Ok(Vec::new());
    };
    let mut necks = Vec::new();
    for part in parts {
        let region = part.section(&frame, tolerance)?.region;
        let region = region.offset(-NECK, Join::Round, tolerance)?.region;
        if region.is_empty() {
            continue;
        }
        let neck = Solid::extrusion(&region, length, tolerance)?;
        let place = Affine3::translation(out * (-length - INSIDE)) * frame.to_affine();
        necks.push(neck.transformed(place, tolerance)?);
    }
    Ok(necks)
}

impl Setup {
    fn new(input: &MillInput, settings: &MillSettings) -> Result<Self, MillError> {
        let tolerance = input.tolerance;
        let origin = |part: &super::MillPart| Point3::ORIGIN - part.origin;
        let bounds = input.parts.iter().map(|part| {
            let (bounds, shift) = (part.solid.bounds(), origin(part));
            Bounds3::from_point(bounds.min() + shift)
                .union(Bounds3::from_point(bounds.max() + shift))
        });
        let all = bounds.reduce(Bounds3::union).ok_or(MillError::Nothing)?;
        let (rotary, margin) = (&settings.rotary, settings.stock.side_margin_mm);
        // The parts end above at the top of the material without its margin.
        let top = all.max().z + settings.stock.top_margin_mm;
        let down = Vec3::new(0.0, 0.0, -top);
        let is_chuck = rotary.axes == RotaryAxes::A;
        // What holds the parts must touch them, so there is no margin at that side.
        let left = if is_chuck { 0.0 } else { margin };
        // A ball only reaches the lower edge of the parts if there is room for it below.
        let neck = if settings.process.finish == FinishPattern::Leaning {
            settings.finisher.diameter_mm / 2.0 + 3.0 * CONTACT
        } else {
            0.0
        };
        let out = if is_chuck { Vec3::X } else { Vec3::Z };
        let corners = [
            all.min() - Vec3::new(left, margin, 0.0) - out * neck + down,
            all.max() + Vec3::new(margin, margin, settings.stock.top_margin_mm) + down,
        ];
        let stock = Bounds3::from_point(corners[0]).union(Bounds3::from_point(corners[1]));
        let (min, middle) = (stock.min(), stock.center());
        let foot = if is_chuck {
            [
                min - Vec3::X * rotary.foot_mm,
                Point3::new(min.x, stock.max().y, stock.max().z),
            ]
        } else {
            [
                min - Vec3::Z * rotary.foot_mm,
                Point3::new(stock.max().x, stock.max().y, min.z),
            ]
        };
        let foot = Bounds3::from_point(foot[0]).union(Bounds3::from_point(foot[1]));
        let holder = disc(rotary.holder_diameter_mm / 2.0, input)?;
        let (place, center) = if is_chuck {
            let end = Point3::new(foot.min().x, middle.y, middle.z);
            // Its face looks along X.
            let turn = Rotation3::from_axis_angle(Vec3::Y, std::f64::consts::FRAC_PI_2);
            let turn = Affine3::rotation(turn.unwrap_or(Rotation3::IDENTITY));
            (Affine3::translation(end - Point3::ORIGIN) * turn, end)
        } else {
            let table = Point3::new(middle.x, middle.y, foot.min().z);
            // A head tilts far above, so what it turns about here is chosen: the surface of the table.
            let height = if rotary.head().is_some() {
                0.0
            } else {
                rotary.table_height_mm
            };
            let center = table - Vec3::Z * height;
            (Affine3::translation(table - Point3::ORIGIN), center)
        };
        let mut holding = vec![
            box_solid(foot, input)?,
            holder.transformed(place, tolerance)?,
        ];
        let mut parts = Vec::new();
        for part in input.parts {
            let shift = Affine3::translation(origin(part) + down);
            parts.push(part.solid.transformed(shift, tolerance)?);
        }
        if neck > 0.0 {
            holding.extend(necks(&parts, stock.min(), out, neck, input)?);
        }
        let mut boxes = vec![stock];
        boxes.extend(holding.iter().map(Solid::bounds));
        let corners = boxes.iter().flat_map(|bounds| corners_of(*bounds));
        let swing = corners
            .map(|corner| corner.distance(center))
            .fold(0.0, f64::max);
        Ok(Self {
            parts,
            holding,
            stock,
            center,
            swing,
        })
    }

    fn side(&self, turn: Turn, input: &MillInput) -> Result<Side, MillError> {
        let mut solids = Vec::new();
        for solid in self.parts.iter().chain(&self.holding) {
            solids.push(if turn.rotation == Rotation3::IDENTITY {
                solid.clone()
            } else {
                solid.transformed(turn.place(), input.tolerance)?
            });
        }
        let parts = solids[..self.parts.len()].iter().map(Solid::bounds);
        let parts = parts.reduce(Bounds3::union).ok_or(MillError::Nothing)?;
        Ok(Side {
            turn,
            solids,
            parts,
        })
    }

    /// Z where nothing is in the way of the tool while the material turns.
    fn turn_height(&self, settings: &MillSettings) -> f64 {
        self.center.z + self.swing + settings.process.clearance_mm
    }

    /// Around everything, as it is turned.
    fn bounds(&self, side: &Side) -> Bounds3 {
        let place = side.turn.place();
        let stock = corners_of(self.stock).map(|corner| Bounds3::from_point(place * corner));
        let solids = side.solids.iter().map(Solid::bounds);
        solids
            .chain(stock)
            .reduce(Bounds3::union)
            .unwrap_or(self.stock)
    }

    /// The material and the parts, seen from a side.
    fn blank(&self, side: &Side, most_lines: f64) -> Result<Blank, MillError> {
        let bounds = self.bounds(side);
        let size = bounds.size();
        let area = flat(bounds);
        let step = (size.x * size.y / most_lines).sqrt().max(FINEST);
        let field = HeightField::new(area, step, NOTHING).ok_or(MillError::Nothing)?;
        let (mut part, mut undersides, mut holding) = (field.clone(), field.clone(), field);
        for solid in &side.solids[self.parts.len()..] {
            holding.cover(solid, Vec3::ZERO);
        }
        for solid in &side.solids {
            part.cover(solid, Vec3::ZERO);
            undersides.cover_undersides(solid, Vec3::ZERO);
        }
        let mut stock = part.clone();
        let place = side.turn.place();
        let corner = |x: usize, y: usize, z: usize| {
            let (min, max) = (self.stock.min(), self.stock.max());
            let of = |index: usize, min: f64, max: f64| if index == 0 { min } else { max };
            place
                * Point3::new(
                    of(x, min.x, max.x),
                    of(y, min.y, max.y),
                    of(z, min.z, max.z),
                )
        };
        let faces = [
            [
                corner(0, 0, 0),
                corner(1, 0, 0),
                corner(1, 1, 0),
                corner(0, 1, 0),
            ],
            [
                corner(0, 0, 1),
                corner(1, 0, 1),
                corner(1, 1, 1),
                corner(0, 1, 1),
            ],
            [
                corner(0, 0, 0),
                corner(1, 0, 0),
                corner(1, 0, 1),
                corner(0, 0, 1),
            ],
            [
                corner(0, 1, 0),
                corner(1, 1, 0),
                corner(1, 1, 1),
                corner(0, 1, 1),
            ],
            [
                corner(0, 0, 0),
                corner(0, 1, 0),
                corner(0, 1, 1),
                corner(0, 0, 1),
            ],
            [
                corner(1, 0, 0),
                corner(1, 1, 0),
                corner(1, 1, 1),
                corner(1, 0, 1),
            ],
        ];
        stock.cover_triangles(
            faces
                .iter()
                .flat_map(|[a, b, c, d]| [[*a, *b, *c], [*a, *c, *d]]),
        );
        Ok(Blank {
            turn: side.turn,
            stock,
            part,
            undersides,
            lowest: bounds.min().z,
            holding: Some(holding),
            part_volume: self.parts.iter().map(Solid::volume).sum(),
        })
    }
}

fn corners_of(bounds: Bounds3) -> impl Iterator<Item = Point3> {
    let (min, max) = (bounds.min(), bounds.max());
    (0..8).map(move |index| {
        let of = |bit: usize, min: f64, max: f64| if index >> bit & 1 == 0 { min } else { max };
        Point3::new(
            of(0, min.x, max.x),
            of(1, min.y, max.y),
            of(2, min.z, max.z),
        )
    })
}

fn flat(bounds: Bounds3) -> Bounds2 {
    let [min, max] = [bounds.min(), bounds.max()].map(|corner| Point2::new(corner.x, corner.y));
    Bounds2::from_point(min).union(Bounds2::from_point(max))
}

/// A place on the parts with the direction out of the material, and the area that it stands for.
struct Spot {
    place: Point3,
    normal: Vec3,
    area: f64,
}

/// Places that are evenly spread over the surface.
fn spots(solids: &[Solid]) -> Vec<Spot> {
    let corners = || solids.iter().flat_map(|solid| solid.mesh().corners());
    let double = |[a, b, c]: [Point3; 3]| (b - a).cross(c - a);
    let total: f64 = corners()
        .map(|triangle| double(triangle).norm() / 2.0)
        .sum();
    let mut spots = Vec::new();
    for triangle in corners() {
        let double = double(triangle);
        let (Some(normal), area) = (double.normalized(), double.norm() / 2.0) else {
            continue;
        };
        // The middles of small triangles with the same shape.
        let count = (area / total * SAMPLES).sqrt().ceil().max(1.0) as u32;
        let share = 1.0 / f64::from(count);
        let [a, b, c] = triangle;
        for i in 0..count {
            for j in 0..count - i {
                for (is_turned, third) in [(false, 1.0 / 3.0), (true, 2.0 / 3.0)] {
                    if is_turned && i + j + 1 >= count {
                        continue;
                    }
                    let along = |index: u32| (f64::from(index) + third) * share;
                    spots.push(Spot {
                        place: a + (b - a) * along(i) + (c - a) * along(j),
                        normal,
                        area: area * share * share,
                    });
                }
            }
        }
    }
    spots
}

/// Chooses the sides: the one that is up at first, and then again and again the one that reaches most
/// of what is still hidden. Tells how much no side reaches.
///
/// The directions that are tried are those of the machine, of the flat faces and of the round holes. A
/// place is reached if nothing is above it when its side is up.
///
/// # References
///
/// - V. Chvátal (1979), *A Greedy Heuristic for the Set-Covering Problem*,
///   [doi:10.1287/moor.4.3.233](https://doi.org/10.1287/moor.4.3.233)
/// - [Set cover problem](https://en.wikipedia.org/wiki/Set_cover_problem#Greedy_algorithm)
fn choose(
    setup: &Setup,
    input: &MillInput,
    settings: &MillSettings,
    monitor: &dyn Monitor,
) -> Result<Vec<Side>, MillError> {
    let rotary = &settings.rotary;
    let table = rotary.table().ok_or(MillError::Nothing)?;
    let spots = spots(&setup.parts);
    let total: f64 = spots.iter().map(|spot| spot.area).sum();
    let mut directions = vec![Vec3::Z, -Vec3::Y, Vec3::X, Vec3::Y, -Vec3::X, -Vec3::Z];
    for part in &setup.parts {
        for face in part.faces(input.tolerance).iter().take(MOST_FACES) {
            match &face.surface {
                Some(Surface::Plane(_)) => directions.extend(face.normal.normalized()),
                Some(Surface::Cylinder { axis, .. }) if !face.is_convex => {
                    directions.extend([axis.direction(), -axis.direction()]);
                }
                _ => {}
            }
        }
    }
    let mut sides: Vec<(Side, Vec<bool>)> = Vec::new();
    let mut tried: Vec<Turn> = Vec::new();
    let mut room: Option<RamRoom> = None;
    let count = directions.len();
    for (index, direction) in directions.into_iter().enumerate() {
        if monitor.is_cancelled() {
            return Err(MillError::Cancelled);
        }
        monitor.progress(index as f64 / count as f64);
        let Some(turn) = rotary.turn_for(&table, direction, setup.center) else {
            continue;
        };
        if tried.iter().any(|known| known.angles == turn.angles) {
            continue;
        }
        tried.push(turn);
        let side = setup.side(turn, input)?;
        if room.is_none()
            && let Some(ram) = rotary.ram()
        {
            // The first side is upright.
            room = RamRoom::new(ram, &setup.blank(&side, COARSE_LINES)?.stock);
        }
        if room
            .as_ref()
            .is_some_and(|room| hits_with_ram(setup, &turn, room, settings))
        {
            // What only this side reaches is reported as hidden.
            continue;
        }
        let field = setup.blank(&side, COARSE_LINES)?.part;
        let place = turn.place();
        let away = 1.5 * field.step();
        let sees = spots.iter().map(|spot| {
            let point = place * (spot.place + spot.normal * away);
            let height = field.height_near(Point2::new(point.x, point.y));
            (turn.rotation * spot.normal).z > -1e-6
                && height.is_none_or(|height| height <= point.z + CONTACT)
        });
        let sees = sees.collect();
        sides.push((side, sees));
    }
    if sides.is_empty() {
        return Err(MillError::Nothing);
    }
    // The first direction needs no turn.
    let (first, mut is_reached) = sides.remove(0);
    let mut chosen = vec![first];
    let least = WORTH[0].max(WORTH[1] * total);
    while chosen.len() < rotary.max_sides as usize && !sides.is_empty() {
        let gains = sides.iter().map(|(_, sees)| {
            let new = spots.iter().zip(sees).zip(&is_reached);
            let new = new.filter(|((_, sees), known)| **sees && !**known);
            new.map(|((spot, _), _)| spot.area).sum::<f64>()
        });
        let mut best = (0, 0.0);
        for (index, gain) in gains.enumerate() {
            // Rounding must not choose between two that are equally good.
            if gain > best.1 + 1e-6 * total {
                best = (index, gain);
            }
        }
        if best.1 < least {
            break;
        }
        let (side, sees) = sides.remove(best.0);
        for (known, sees) in is_reached.iter_mut().zip(sees) {
            *known |= sees;
        }
        chosen.push(side);
    }
    report_hidden(setup, &spots, &is_reached, least, monitor);
    Ok(chosen)
}

/// Whether the part of a head that does not tilt hits something while the tool mills a side, with its tip anywhere at the
/// corners and edges of the material.
fn hits_with_ram(setup: &Setup, turn: &Turn, room: &RamRoom, settings: &MillSettings) -> bool {
    let mut tools = vec![settings.cutter.tool()];
    if settings.drill.is_used {
        tools.push(settings.drill.tool());
    }
    if !matches!(
        settings.process.finish,
        FinishPattern::None | FinishPattern::Leaning
    ) {
        tools.push(settings.finisher.tool());
    }
    tools.iter().any(|tool| {
        let arm = turn.arm(Some(tool));
        let pivots: Vec<Point3> = corners_of(setup.stock).map(|corner| corner + arm).collect();
        let hits = |from: &Point3| pivots.iter().any(|to| room.deepest(*from, *to).is_some());
        pivots.iter().any(hits)
    })
}

/// Tells about the surface that no side reaches, without what the foot covers.
fn report_hidden(
    setup: &Setup,
    spots: &[Spot],
    is_reached: &[bool],
    least: f64,
    monitor: &dyn Monitor,
) {
    // The rim around a neck is hidden too.
    let holding = setup.holding.iter();
    let holding = holding.filter_map(|solid| solid.bounds().expanded(NECK + CONTACT));
    let holding: Vec<Bounds3> = holding.collect();
    let is_held = |spot: &Spot| holding.iter().any(|bounds| bounds.contains(spot.place));
    let hidden = spots.iter().zip(is_reached);
    let hidden = hidden.filter(|(spot, is_reached)| !**is_reached && !is_held(spot));
    let hidden: Vec<&Spot> = hidden.map(|(spot, _)| spot).collect();
    let area: f64 = hidden.iter().map(|spot| spot.area).sum();
    let places = hidden
        .iter()
        .map(|spot| Point2::new(spot.place.x, spot.place.y));
    if area >= least
        && let Some(bounds) = Bounds2::from_points(places)
    {
        let size = bounds.size();
        monitor.diagnostic(Diagnostic {
            size: Some([size.x, size.y]),
            ..Diagnostic::new(DiagnosticCode::HiddenSurface, 0, bounds.center())
        });
    }
}

/// Tells if the parts hardly touch what holds them, because then they come loose.
fn report_hold(
    setup: &Setup,
    input: &MillInput,
    settings: &MillSettings,
    monitor: &dyn Monitor,
) -> Result<(), MillError> {
    let bounds = setup.parts.iter().map(Solid::bounds);
    let Some(min) = bounds.reduce(Bounds3::union).map(|bounds| bounds.min()) else {
        return Ok(());
    };
    let normal = if settings.rotary.axes == RotaryAxes::A {
        Vec3::X
    } else {
        Vec3::Z
    };
    let Some(frame) = Frame::from_normal(min + normal * INSIDE, normal) else {
        return Ok(());
    };
    let least = settings.cutter.diameter_mm * settings.cutter.diameter_mm;
    for part in &setup.parts {
        let area = part.section(&frame, input.tolerance)?.region.area(1e-3);
        if area < least {
            let center = part.bounds().center();
            let place = Point2::new(center.x, center.y);
            monitor.diagnostic(Diagnostic::new(DiagnosticCode::WeakHold, 0, place));
        }
    }
    Ok(())
}

/// Plans one side after another. See [`plan`](super::plan).
pub fn plan(
    input: &MillInput,
    settings: &MillSettings,
    monitor: &dyn Monitor,
) -> Result<MillPlan, MillError> {
    let setup = Setup::new(input, settings)?;
    report_hold(&setup, input, settings, monitor)?;
    let sides = choose(&setup, input, settings, &Portion::new(monitor, [0.0, 0.1]))?;
    check_height(&setup, &sides, settings)?;
    let mut blanks = Vec::new();
    for (index, side) in sides.iter().enumerate() {
        monitor.progress(0.1 + 0.1 * index as f64 / sides.len() as f64);
        blanks.push(setup.blank(side, MOST_LINES)?);
    }
    let process = &settings.process;
    let turn_height = setup.turn_height(settings);
    let rough = roughing(settings);
    let mut way = Way {
        route: Route::default(),
        clearance: turn_height,
        travel: settings.machine.max_speed_xy_mm_s,
        slope: libm::tan(process.ramp_angle_deg.to_radians()),
        feeds: rough,
    };
    // The first movement goes up, so that the tool is out of the way before anything turns.
    let corner = Point3::new(setup.stock.min().x, setup.stock.min().y, turn_height);
    way.route.travel(corner - Vec3::Z, way.travel);
    way.route.travel(corner, way.travel);
    if settings.machine.coolant {
        way.route.event(Event::Coolant(true));
    }
    let mut spindle = Spindle::default();
    let share = if process.finish == FinishPattern::Leaning {
        0.3
    } else {
        0.8
    };
    let mut material = Material::new(&blanks).ok_or(MillError::Nothing)?;
    let mut lowest = f64::INFINITY;
    let mut reach = flat(setup.stock);
    let mut jobs: Vec<SideJob> = Vec::new();
    let mut levels = Vec::new();
    let mut visits = 0;
    // Drilling takes no time.
    let is_finished = !matches!(process.finish, FinishPattern::None | FinishPattern::Leaning);
    let rough_end = 0.2 + if is_finished { 0.4 * share } else { share };
    for phase in Phase::ALL {
        let milling = Portion::new(
            monitor,
            match phase {
                Phase::Rough => [0.2, rough_end],
                Phase::Drill => [rough_end; 2],
                Phase::Finish => [rough_end, 0.2 + share],
            },
        );
        // Each tool is only taken once. The next one begins at the side that is already up.
        let mut order: Vec<usize> = (0..sides.len()).collect();
        if phase != Phase::Rough {
            order.retain(|index| jobs[*index].has(phase));
            if order.last() == Some(&material.side()) {
                order.reverse();
            }
        }
        let has_head = settings.rotary.head().is_some();
        if has_head {
            // The length of a tool only counts along Z, so the head stands upright to change it.
            order.sort_by_key(|index| *index != 0);
            let is_elsewhere = order.first().is_some_and(|first| *first != 0);
            // The first side may have nothing to do, and then the tool would be missing on the next one.
            if (is_elsewhere || phase == Phase::Rough) && spindle.needs(phase.feeds(settings)) {
                upright(&mut way, &mut material, &sides[0], turn_height);
                let start = settings.machine.spindle_start_s;
                spindle.take(&mut way, phase.feeds(settings), start);
            }
        }
        let visited = order.len();
        for (at, index) in order.into_iter().enumerate() {
            let visit = Portion::step(&milling, at, visited);
            visit.progress(0.0);
            if monitor.is_cancelled() {
                return Err(MillError::Cancelled);
            }
            let side = &sides[index];
            if visits == 0 || index != material.side() {
                if let Some(place) = way.route.position() {
                    let up = Point3::new(place.x, place.y, turn_height);
                    way.route.travel(up, way.travel);
                }
                way.route.event(Event::Turn(Box::new(side.turn)));
                levels.push(side.parts.max().z);
                if visits > 0 {
                    material.turn(index);
                }
            }
            visits += 1;
            let heights = material.surface().heights().iter();
            let highest = heights.copied().fold(f32::NEG_INFINITY, f32::max);
            way.clearance = (f64::from(highest) + process.clearance_mm).min(turn_height);
            if phase == Phase::Rough {
                jobs.push(SideJob::new(&setup, side, &material, input, settings)?);
            }
            let done = way.route.steps().len();
            // Turning, cutting and following the cut take about as long.
            let cutting = Portion::new(&visit, [0.4, 0.8]);
            let left = material.surface();
            jobs[index].mill(phase, &mut way, rough, &mut spindle, left, &cutting)?;
            // What is left now is what the next one finds.
            let steps = &way.route.steps()[done..];
            simulate(&mut material, steps, &mut spindle.simulated, input);
        }
    }
    for job in &jobs {
        for window in &job.windows {
            reach = reach.union(window.area);
        }
        lowest = job.lowest.min(lowest);
    }
    drop(jobs);
    if process.finish == FinishPattern::Leaning
        && settings.rotary.head().is_some()
        && spindle.needs(finishing(settings))
    {
        upright(&mut way, &mut material, &sides[0], turn_height);
    }
    let last = material.side();
    let surfaces = material.finish();
    if let Some(place) = way.route.position() {
        let up = Point3::new(place.x, place.y, turn_height);
        way.route.travel(up, way.travel);
    }
    let mut leaning = None;
    if process.finish == FinishPattern::Leaning {
        let last = &sides[last];
        // What is cut while the axes turn is like one more side.
        levels.push(0.0);
        way.clearance = turn_height;
        spindle.take(
            &mut way,
            finishing(settings),
            settings.machine.spindle_start_s,
        );
        let solids = setup.parts.iter().chain(&setup.holding).map(Solid::bounds);
        let bench = leaning::Bench {
            settings,
            parts: &setup.parts,
            holding: &setup.holding,
            stock: setup.stock,
            all: solids.fold(setup.stock, Bounds3::union),
            center: setup.center,
            height: turn_height,
        };
        let left = (&blanks[..], &surfaces[..]);
        leaning = Some(Arc::new(leaning::finish(
            &mut way,
            &bench,
            &last.turn,
            left,
            &Portion::new(monitor, [0.2 + share, 1.0]),
        )?));
    }
    way.route.event(Event::Spindle(0.0));
    if settings.machine.coolant {
        way.route.event(Event::Coolant(false));
    }
    if leaning.is_none() {
        way.route.travel(corner, way.travel);
    }
    let program = way.route.finish();
    // From below, the tip may be lower than on any side.
    let tips = program.steps.iter().filter_map(|step| match step {
        Step::Lean(lean) => Some(lean.motion.position(1.0).tip.z),
        _ => None,
    });
    let lowest = tips.fold(lowest, f64::min);
    let machine = &settings.machine;
    let corners = if settings.rotary.head().is_some() {
        let room = room_for_head(&program, settings, input)?;
        [room.min(), room.max()]
    } else {
        check_room(&program, reach, [lowest, turn_height], settings)?;
        [
            Point3::new(0.0, 0.0, lowest),
            Point3::new(machine.bed_width_mm, machine.bed_depth_mm, turn_height),
        ]
    };
    Ok(MillPlan {
        program,
        machine: Machine {
            work_area: Bounds3::from_point(corners[0]).union(Bounds3::from_point(corners[1])),
            motion: settings.limits(),
            head: Head::Spindle {
                max_speed: machine.max_spindle_rpm,
                blanks: Arc::from(blanks),
                swing: setup.swing,
                rotary: Some(settings.rotary_limits()),
                leaning,
                nose: machine.nose(),
            },
        },
        stock: setup.stock,
        levels,
        origin: setup.center,
        parts: Some(Obstacles::new(
            setup.parts.iter().map(|solid| (solid, Vec3::ZERO)),
        )),
    })
}

/// Puts the head upright, above everything that turns.
fn upright(way: &mut Way, material: &mut Material, first: &Side, height: f64) {
    if material.side() == 0 {
        return;
    }
    if let Some(place) = way.route.position() {
        way.route
            .travel(Point3::new(place.x, place.y, height), way.travel);
    }
    way.route.event(Event::Turn(Box::new(first.turn)));
    way.clearance = height;
    material.turn(0);
}

/// Where the linear axes go if a head tilts the tool. Refuses what is larger than the machine.
fn room_for_head(
    program: &Program,
    settings: &MillSettings,
    input: &MillInput,
) -> Result<Bounds3, MillError> {
    let tolerance = input.tolerance.output;
    let (mut turn, mut tool) = (Turn::NONE, None);
    let mut last = Point3::ORIGIN;
    let mut places: Vec<Point3> = Vec::new();
    for step in &program.steps {
        match step {
            Step::Travel(_) | Step::Work(_) => {
                let place = turn.in_machine(tool.as_ref());
                let samples = step
                    .motion()
                    .map(|(curve, _)| slicerin_kernel::Curve::flatten(curve, tolerance));
                let samples = samples.iter().flatten().map(|sample| sample.point);
                for point in samples {
                    places.push(place * point);
                    last = point;
                }
            }
            Step::Lean(lean) => {
                places.extend([0.0, 1.0].map(|share| lean.motion.axes(share).tip));
                last = lean.motion.position(1.0).tip;
            }
            Step::Event(Event::Tool(next)) => tool = Some(*next),
            Step::Event(Event::Turn(next)) => {
                let ways = next.movements_from(Some(&turn), last, tool.as_ref(), tolerance);
                places.extend(ways.iter().map(|way| way.axes(1.0).tip));
                turn = **next;
            }
            Step::Event(_) => {}
        }
    }
    let machine = &settings.machine;
    let room = Bounds3::from_points(places).ok_or(MillError::Nothing)?;
    let available = Vec3::new(
        machine.bed_width_mm,
        machine.bed_depth_mm,
        machine.max_height_mm,
    );
    let needed = room.size();
    if needed.x > available.x || needed.y > available.y || needed.z > available.z {
        return Err(MillError::NoRoomForHead {
            pivot: settings.rotary.pivot_mm,
            needed,
            available,
        });
    }
    // Rounding must not put its own corners outside.
    room.expanded(1e-3).ok_or(MillError::Nothing)
}

/// Refuses what is too high for the machine before anything is planned, which may take minutes.
///
/// On each side, a tool goes at least down to the lower end of the parts. [`check_room`] looks at the finished program.
fn check_height(setup: &Setup, sides: &[Side], settings: &MillSettings) -> Result<(), MillError> {
    if settings.rotary.head().is_some() {
        // A head goes farther, which only the program tells.
        return Ok(());
    }
    let lowest = sides.iter().map(|side| side.parts.min().z);
    let lowest = lowest.fold(setup.stock.min().z, f64::min);
    let highest = setup.turn_height(settings);
    let available = settings.machine.max_height_mm;
    if highest - lowest > available {
        let below = holes::lowest(&settings.drill, settings.process.through_mm);
        return Err(MillError::NoRoomToTurn {
            needed: highest - lowest + below,
            available,
        });
    }
    Ok(())
}

/// Refuses what is larger than the machine.
fn check_room(
    program: &Program,
    reach: Bounds2,
    [lowest, highest]: [f64; 2],
    settings: &MillSettings,
) -> Result<(), MillError> {
    let machine = &settings.machine;
    let ends = program.steps.iter().filter_map(|step| {
        let end = match step {
            Step::Travel(travel) => slicerin_kernel::Curve::end(&travel.curve),
            Step::Work(work) => slicerin_kernel::Curve::end(&work.curve),
            Step::Lean(lean) => lean.motion.position(1.0).tip,
            Step::Event(_) => return None,
        };
        Some(Point2::new(end.x, end.y))
    });
    let used = ends.fold(reach, |used, end| used.union(Bounds2::from_point(end)));
    let (min, max) = (used.min(), used.max());
    let bed = slicerin_kernel::Vec2::new(machine.bed_width_mm, machine.bed_depth_mm);
    if min.x < 0.0 || min.y < 0.0 || max.x > bed.x || max.y > bed.y {
        return Err(MillError::DoesNotFit {
            min,
            max,
            around: settings.cutter.diameter_mm / 2.0,
            bed,
        });
    }
    if highest - lowest > machine.max_height_mm {
        return Err(MillError::NoRoomToTurn {
            needed: highest - lowest,
            available: machine.max_height_mm,
        });
    }
    Ok(())
}

/// How the finisher is used.
fn finishing(settings: &MillSettings) -> Feeds {
    let (finisher, process) = (&settings.finisher, &settings.process);
    Feeds {
        tool: finisher.tool(),
        spindle: finisher.spindle_rpm,
        feed: finisher.feed_mm_s,
        plunge: finisher.plunge_mm_s,
        depth: process.allowance_mm.max(process.scallop_mm),
    }
}

/// How the first cutter is used.
fn roughing(settings: &MillSettings) -> Feeds {
    let cutter = &settings.cutter;
    Feeds {
        tool: cutter.tool(),
        spindle: cutter.spindle_rpm,
        feed: cutter.feed_mm_s,
        plunge: cutter.plunge_mm_s,
        depth: cutter.step_down_mm,
    }
}

/// How the drill is used.
fn drilling(settings: &MillSettings) -> Feeds {
    let drill = &settings.drill;
    Feeds {
        tool: drill.tool(),
        spindle: drill.spindle_rpm,
        feed: drill.plunge_mm_s,
        plunge: drill.plunge_mm_s,
        depth: drill.peck_mm,
    }
}

/// The tool in the spindle.
#[derive(Default)]
struct Spindle {
    current: Option<(Tool, f64)>,
    /// The tool of the simulation.
    simulated: Option<Tool>,
}

impl Spindle {
    /// Whether another tool has to be put in, or this one has to turn at another speed.
    fn needs(&self, feeds: Feeds) -> bool {
        self.current != Some((feeds.tool, feeds.spindle))
    }

    /// Changes the tool only if it is another one.
    fn take(&mut self, way: &mut Way, feeds: Feeds, start: f64) {
        if !self.needs(feeds) {
            way.feeds = feeds;
            return;
        }
        if self.current.is_some() {
            way.up();
            way.route.event(Event::Spindle(0.0));
        }
        way.use_tool(feeds, start);
        self.current = Some((feeds.tool, feeds.spindle));
    }
}

/// Removes what some steps cut.
pub fn simulate(
    material: &mut Material,
    steps: &[Step],
    tool: &mut Option<Tool>,
    input: &MillInput,
) {
    for step in steps {
        match step {
            Step::Event(Event::Tool(next)) => *tool = Some(*next),
            Step::Work(work) => {
                let Some(tool) = *tool else { continue };
                let samples = slicerin_kernel::Curve::flatten(&work.curve, input.tolerance.output);
                for pair in samples.windows(2) {
                    material.cut(tool.cutter, pair[0].point, pair[1].point);
                }
            }
            Step::Travel(_) | Step::Lean(_) | Step::Event(_) => {}
        }
    }
}

/// What is done on all sides before the next one begins, each with its own tool.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Rough,
    Drill,
    Finish,
}

impl Phase {
    const ALL: [Self; 3] = [Self::Rough, Self::Drill, Self::Finish];

    /// The tool of this phase, and how it is used.
    fn feeds(self, settings: &MillSettings) -> Feeds {
        match self {
            Self::Rough => roughing(settings),
            Self::Drill => drilling(settings),
            Self::Finish => finishing(settings),
        }
    }
}

/// The work of one side.
struct SideJob<'a> {
    job: Job<'a>,
    windows: Vec<Window>,
    /// How low a tool may go.
    lowest: f64,
    /// The number of parts. What holds them comes after them.
    count: usize,
}

impl<'a> SideJob<'a> {
    fn new(
        setup: &Setup,
        side: &'a Side,
        material: &Material,
        input: &MillInput<'a>,
        settings: &'a MillSettings,
    ) -> Result<Self, MillError> {
        let tolerance = input.tolerance;
        let through = settings.process.through_mm;
        let parts: Vec<_> = side
            .solids
            .iter()
            .map(|solid| (solid, Vec3::ZERO))
            .collect();
        let surface = CutterSurface::new(parts.iter().copied());
        let faces = level_faces(&parts, tolerance.chord);
        // Nothing of the parts is lower.
        let below = side.parts.min().z;
        let windows = if material.side() == 0 {
            // Everything goes, so that the other sides are open too.
            let radius = settings.cutter.diameter_mm / 2.0;
            let area = flat(setup.stock).expanded(1.02 * radius);
            let area = area.unwrap_or_else(|| flat(setup.stock));
            vec![(area, 0.0, setup.stock.min().z)]
        } else {
            wanted(material, below - through, settings)
        };
        let step = finish::spacing(settings.finisher.tool().cutter, settings.process.scallop_mm);
        let has_lines = matches!(
            settings.process.finish,
            FinishPattern::Waterline | FinishPattern::Both
        );
        let mut ready = Vec::new();
        for (area, top, bottom) in windows {
            let mut heights = faces.clone();
            // The face where the material begins needs no pass of its own.
            heights.retain(|height| *height < top - 2.0 * CONTACT && *height > bottom + 1e-3);
            heights.push(bottom);
            ready.push(Window {
                area,
                top,
                levels: divided(&heights, top, settings.cutter.step_down_mm)?,
                waterlines: if has_lines {
                    divided(&[bottom], top, step)?
                } else {
                    Vec::new()
                },
            });
        }
        let mut found = holes::find(&parts, &surface, &settings.drill, below, through, tolerance);
        found.retain(|hole| ready.iter().any(|window| window.area.contains(hole.center)));
        let lowest = ready.iter().filter_map(|window| window.levels.last());
        let lowest = lowest.copied().fold(below, f64::min);
        // The point of a drill goes further down.
        let lowest = lowest.min(below - holes::lowest(&settings.drill, through));
        let bounds = setup.bounds(side);
        Ok(Self {
            job: Job {
                settings,
                tolerance,
                parts,
                surface,
                stock: bounds,
                levels: Vec::new(),
                waterlines: Vec::new(),
                holes: found,
                cleared: RefCell::default(),
            },
            windows: ready,
            lowest,
            count: setup.parts.len(),
        })
    }

    /// Whether there is something to do in a phase.
    fn has(&self, phase: Phase) -> bool {
        let is_finished = !matches!(
            self.job.settings.process.finish,
            FinishPattern::None | FinishPattern::Leaning
        );
        match phase {
            Phase::Rough => !self.windows.is_empty(),
            Phase::Drill => !self.windows.is_empty() && !self.job.holes.is_empty(),
            Phase::Finish => !self.windows.is_empty() && is_finished,
        }
    }

    fn mill(
        &self,
        phase: Phase,
        way: &mut Way,
        rough: Feeds,
        spindle: &mut Spindle,
        left: &HeightField,
        monitor: &dyn Monitor,
    ) -> Result<(), MillError> {
        if !self.has(phase) {
            return Ok(());
        }
        let settings = self.job.settings;
        let start = settings.machine.spindle_start_s;
        match phase {
            Phase::Rough => {
                spindle.take(way, rough, start);
                self.clear(way, monitor)
            }
            Phase::Drill => {
                self.drill(way, spindle, start);
                Ok(())
            }
            Phase::Finish => {
                spindle.take(way, finishing(settings), start);
                self.finish(way, left, monitor)
            }
        }
    }

    /// Where the parts are in the way of a cutter at some levels of each window.
    fn shadows(
        &self,
        levels: impl Fn(&Window) -> &[f64],
        cutter: Cutter,
        edge: Edge,
    ) -> Result<Shadows, MillError> {
        let job = &self.job;
        let bands = bands(cutter, edge);
        let mut heights = vec![job.stock.min().z];
        for level in self.windows.iter().flat_map(levels) {
            heights.extend(bands.iter().map(|(up, _)| job.above_bottom(level + up)));
        }
        Ok(Shadows::new(&job.parts, heights, ARCS, job.tolerance)?)
    }

    /// Removes the most, level by level.
    fn clear(&self, way: &mut Way, monitor: &dyn Monitor) -> Result<(), MillError> {
        let (job, settings) = (&self.job, self.job.settings);
        let (process, cutter) = (&settings.process, settings.cutter.tool().cutter);
        let shadows = self.shadows(|window| &window.levels, cutter, Edge::Outside)?;
        let margin = if process.finish == FinishPattern::None {
            0.0
        } else {
            process.allowance_mm
        };
        let step = settings.cutter.step_over * settings.cutter.diameter_mm;
        let count = self
            .windows
            .iter()
            .map(|window| window.levels.len())
            .sum::<usize>();
        let mut done = 0;
        for window in &self.windows {
            let mut above = window.top;
            for &height in &window.levels {
                monitor.progress(done as f64 / count as f64);
                done += 1;
                let area = self.open(window, &shadows, (cutter, Edge::Outside), height, margin)?;
                if monitor.is_cancelled() {
                    return Err(MillError::Cancelled);
                }
                let mut pockets: Vec<_> = area.parts().iter().collect();
                while !pockets.is_empty() {
                    let pocket = pockets.swap_remove(super::nearest(&pockets, way.place()));
                    let pocket = job.normalized(pocket)?;
                    job.clear_pocket(way, &pocket, |_| false, Role::Cut, step, [above, height])?;
                }
                above = height;
            }
            way.up();
        }
        Ok(())
    }

    /// Where the axis of a cutter may be at a height, inside of a window.
    fn open(
        &self,
        window: &Window,
        shadows: &Shadows,
        cutter: (Cutter, Edge),
        height: f64,
        margin: f64,
    ) -> Result<Region2, MillError> {
        let (job, tolerance) = (&self.job, self.job.tolerance);
        let mut blocked = job.blocked(shadows, cutter, height, margin)?;
        let drilled = job.drilled()?;
        if !drilled.is_empty() {
            blocked = blocked.union(&drilled, tolerance)?.region;
        }
        Ok(rectangle(window.area, job)?
            .difference(&blocked, tolerance)?
            .region)
    }

    fn drill(&self, way: &mut Way, spindle: &mut Spindle, start: f64) {
        let settings = self.job.settings;
        let drill = &settings.drill;
        if self.job.holes.is_empty() {
            return;
        }
        let feeds = drilling(settings);
        spindle.take(way, feeds, start);
        for window in &self.windows {
            let own = self.job.holes.iter();
            let own = own.filter(|hole| window.area.contains(hole.center));
            let own: Vec<_> = own.copied().collect();
            holes::drill(way, &own, drill, settings.process.through_mm, window.top);
        }
    }

    fn finish(
        &self,
        way: &mut Way,
        left: &HeightField,
        monitor: &dyn Monitor,
    ) -> Result<(), MillError> {
        let (job, process) = (&self.job, &self.job.settings.process);
        let cutter = self.job.settings.finisher.tool().cutter;
        let shadows = self.shadows(|window| &window.waterlines, cutter, Edge::Close)?;
        let is_parallel = matches!(
            process.finish,
            FinishPattern::Parallel | FinishPattern::Both
        );
        for (index, window) in self.windows.iter().enumerate() {
            let own = Portion::step(monitor, index, self.windows.len());
            let [lines, parallel] = finish::shares(!window.waterlines.is_empty(), is_parallel)
                .map(|range| Portion::new(&own, range));
            let mut free = Free { left, last: None };
            for (index, &height) in window.waterlines.iter().enumerate() {
                lines.progress(index as f64 / window.waterlines.len() as f64);
                if monitor.is_cancelled() {
                    return Err(MillError::Cancelled);
                }
                let area = self.open(window, &shadows, (cutter, Edge::Close), height, 0.0)?;
                for path in area.loops() {
                    // The walls are at the right of these lines when they are turned around.
                    let path = if process.climb {
                        path.clone()
                    } else {
                        path.reversed()
                    };
                    finish::waterline(way, &job.surface, &path, &free, |_| height);
                }
                free.last = Some((area, height));
            }
            way.up();
            let bottom = window.levels.last().copied().unwrap_or(window.top);
            // What is around the parts needs no fine surface.
            let around = flat(self.parts()).expanded(cutter.radius());
            let area = around.and_then(|around| around.intersection(window.area));
            if let Some(area) = area.filter(|_| is_parallel) {
                let spacing = finish::spacing(cutter, process.scallop_mm);
                finish::parallel(way, &job.surface, area, bottom, spacing, &parallel);
            }
        }
        Ok(())
    }

    /// Around the parts, without what holds them.
    fn parts(&self) -> Bounds3 {
        let bounds = self.job.parts[..self.count]
            .iter()
            .map(|(solid, _)| solid.bounds());
        bounds.reduce(Bounds3::union).unwrap_or(self.job.stock)
    }
}

fn rectangle(area: Bounds2, job: &Job) -> Result<Region2, MillError> {
    let (min, max) = (area.min(), area.max());
    let corners = [
        min,
        Point2::new(max.x, min.y),
        max,
        Point2::new(min.x, max.y),
    ];
    let sides = (0..4).map(|index| Line::new(corners[index], corners[(index + 1) % 4]).into());
    let path = Path2::new(sides.collect(), 0.0).map_err(|_| MillError::Nothing)?;
    let fill = slicerin_kernel::FillRule::NonZero;
    Ok(Region2::from_loops(&[path], fill, job.tolerance)?.region)
}

/// Where the side that is up finds material that is too much and that no earlier side could reach: an
/// area for the axis of the cutter, and the heights where it begins and ends.
///
/// Material that an earlier side sees, but could not remove, is where its cutter does not fit. It is
/// left alone, because it would often be a line as thin as the simulation can tell.
///
/// # References
///
/// - [Erosion](https://en.wikipedia.org/wiki/Erosion_(morphology))
/// - [Connected-component labelling](https://en.wikipedia.org/wiki/Connected-component_labeling)
fn wanted(material: &Material, lowest: f64, settings: &MillSettings) -> Vec<(Bounds2, f64, f64)> {
    let (blank, surface) = (material.blank(), material.surface());
    let [columns, rows] = surface.size();
    let step = surface.step();
    let back = blank.turn.place().inverse().unwrap_or(Affine3::IDENTITY);
    let earlier = &material.blanks()[..material.side()];
    let earlier: Vec<_> = earlier
        .iter()
        .map(|blank| (&blank.part, blank.turn.place() * back))
        .collect();
    let is_seen = |point: Point3| {
        earlier.iter().any(|(part, place)| {
            let point = *place * point;
            // A wall may be off by one line.
            let near = [-1.0, 0.0, 1.0].map(|shift| shift * part.step());
            near.iter().any(|x| {
                near.iter().any(|y| {
                    let height = part.height_near(Point2::new(point.x + x, point.y + y));
                    height.is_none_or(|height| height <= point.z + step)
                })
            })
        })
    };
    let bottom = |index: usize| f64::from(blank.part.heights()[index]).max(lowest);
    let has_excess = |index: usize| {
        let (top, bottom) = (f64::from(surface.heights()[index]), bottom(index));
        let place = surface.place(index % columns, index / columns);
        if top - bottom <= CONTACT {
            return false;
        }
        // Next to the floor if there is one, and else in the middle.
        let height = if bottom > lowest {
            bottom + CONTACT
        } else {
            f64::midpoint(top, bottom)
        };
        !is_seen(Point3::new(place.x, place.y, height))
    };
    let excess: Vec<bool> = (0..columns * rows).map(has_excess).collect();
    let around = |index: usize| {
        let (column, row) = (index % columns, index / columns);
        let near = row.saturating_sub(1)..(row + 2).min(rows);
        near.flat_map(move |row| {
            let near = column.saturating_sub(1)..(column + 2).min(columns);
            near.map(move |column| row * columns + column)
        })
    };
    let is_solid = |index: usize| around(index).all(|near| excess[near]);
    let solid: Vec<bool> = (0..excess.len()).map(is_solid).collect();
    let mut is_known = vec![false; solid.len()];
    let mut found: Vec<(Bounds2, f64, f64)> = Vec::new();
    for start in 0..solid.len() {
        if !solid[start] || is_known[start] {
            continue;
        }
        is_known[start] = true;
        let mut group = vec![start];
        let mut next = 0;
        while let Some(&index) = group.get(next) {
            next += 1;
            for near in around(index) {
                if solid[near] && !is_known[near] {
                    is_known[near] = true;
                    group.push(near);
                }
            }
        }
        let places = group.iter();
        let places = places.map(|index| surface.place(index % columns, index / columns));
        // The cutter comes in from beside, and one line was lost.
        let reach = settings.cutter.diameter_mm / 2.0 + 2.0 * step;
        let area = Bounds2::from_points(places).and_then(|area| area.expanded(reach));
        let tops = group
            .iter()
            .map(|index| f64::from(surface.heights()[*index]));
        let bottoms = group.iter().map(|index| bottom(*index));
        if let Some(area) = area {
            found.push((
                area,
                tops.fold(f64::NEG_INFINITY, f64::max) + CONTACT,
                bottoms.fold(f64::INFINITY, f64::min),
            ));
        }
    }
    // The tool comes down fast to where a window begins, so all material in its way must be below, also what an
    // earlier side left because its cutter did not fit.
    let radius = settings.cutter.diameter_mm / 2.0 + step;
    let highest = |area: Bounds2| {
        let area = area.expanded(radius).unwrap_or(area);
        let is_near = |index: &usize| {
            area.contains(surface.place(index % columns, index / columns))
                && f64::from(surface.heights()[*index]) - bottom(*index) > CONTACT
        };
        let near = (0..columns * rows).filter(is_near);
        let tops = near.map(|index| f64::from(surface.heights()[index]) + CONTACT);
        tops.fold(f64::NEG_INFINITY, f64::max)
    };
    // Windows that overlap become one.
    let mut windows: Vec<(Bounds2, f64, f64)> = Vec::new();
    while let Some(mut window) = found.pop() {
        while let Some(index) = windows
            .iter()
            .position(|other| other.0.intersects(window.0))
        {
            let other = windows.swap_remove(index);
            window = (
                window.0.union(other.0),
                window.1.max(other.1),
                window.2.min(other.2),
            );
        }
        windows.push(window);
    }
    for (area, top, _) in &mut windows {
        *top = top.max(highest(*area));
    }
    windows
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use slicerin_kernel::Tolerance;
    use slicerin_motion::verify;
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::MillPart;
    use crate::RotaryPlace;

    const TOLERANCE: Tolerance = Tolerance {
        grid: 1e-6,
        chord: 1e-3,
        fit: 1e-2,
        output: 1e-2,
    };

    fn cuboid(min: [f64; 3], max: [f64; 3]) -> Solid {
        let [min, max] = [min, max].map(|[x, y, z]| Point3::new(x, y, z));
        let size = max - min;
        let solid = Solid::cuboid([size.x, size.y, size.z], &TOLERANCE).unwrap();
        let shift = min - solid.bounds().min();
        solid
            .transformed(Affine3::translation(shift), &TOLERANCE)
            .unwrap()
    }

    fn without(solid: &Solid, other: &Solid) -> Solid {
        solid.difference(other, &TOLERANCE).unwrap()
    }

    /// A round hole through everything along a direction.
    fn drilled(solid: &Solid, through: Point3, along: Vec3, radius: f64) -> Solid {
        let circle = Arc2::circle(Point2::ORIGIN, radius).unwrap();
        let path = Path2::new(vec![circle.into()], 0.0).unwrap();
        let fill = slicerin_kernel::FillRule::NonZero;
        let region = Region2::from_loops(&[path], fill, &TOLERANCE)
            .unwrap()
            .region;
        let pin = Solid::extrusion(&region, 200.0, &TOLERANCE).unwrap();
        let place = Affine3::translation(through - Point3::ORIGIN)
            * Affine3::rotation(Rotation3::between(Vec3::Z, along).unwrap())
            * Affine3::translation(Vec3::new(0.0, 0.0, -100.0));
        without(solid, &pin.transformed(place, &TOLERANCE).unwrap())
    }

    fn settings(axes: RotaryAxes) -> MillSettings {
        let mut settings = MillSettings::default();
        settings.rotary.axes = axes;
        settings.machine.max_height_mm = 250.0;
        settings.cutter.length_mm = 60.0;
        settings.cutter.cutting_length_mm = 40.0;
        settings.stock.side_margin_mm = 4.0;
        settings
    }

    #[derive(Default)]
    struct Codes(RefCell<Vec<DiagnosticCode>>);
    impl Monitor for Codes {
        fn diagnostic(&self, diagnostic: Diagnostic) {
            self.0.borrow_mut().push(diagnostic.code);
        }
    }

    /// Plans and verifies. Returns the sides, and for each one the share of the lines on the part where
    /// the height is right, within one line of the simulation.
    fn milled(
        solid: &Solid,
        settings: &MillSettings,
    ) -> (Vec<Turn>, Vec<f64>, Vec<DiagnosticCode>) {
        let codes = Codes::default();
        let bounds = solid.bounds();
        let origin = Point3::new(
            bounds.min().x - 130.0,
            bounds.min().y - 130.0,
            bounds.min().z,
        );
        let input = MillInput {
            parts: &[MillPart { solid, origin }],
            tolerance: &TOLERANCE,
        };
        let plan = super::super::plan(&input, settings, &codes).unwrap();
        let verified = verify(&plan.program, &plan.machine, &TOLERANCE);
        let verified = verified.unwrap_or_else(|problems| panic!("{problems:?}"));
        let Head::Spindle { blanks, .. } = &plan.machine.head else {
            unreachable!()
        };
        let right = blanks.iter().zip(verified.remains()).map(|(blank, left)| {
            let lines = left.heights().iter().zip(blank.part.heights());
            let lines = lines.filter(|(_, wanted)| **wanted > NOTHING as f32);
            let lines: Vec<f32> = lines.map(|(left, wanted)| left - wanted).collect();
            let right = lines.iter().filter(|above| **above < 0.1).count();
            right as f64 / lines.len() as f64
        });
        let turns = blanks.iter().map(|blank| blank.turn).collect();
        (turns, right.collect(), codes.0.into_inner())
    }

    fn angles(turns: &[Turn]) -> Vec<[Option<f64>; 3]> {
        turns.iter().map(|turn| turn.angles).collect()
    }

    #[test]
    fn a_plain_block_needs_one_side() {
        let block = cuboid([0.0; 3], [30.0, 20.0, 15.0]);
        let (turns, right, codes) = milled(&block, &settings(RotaryAxes::Ac));
        assert_eq!(angles(&turns), [[Some(0.0), None, Some(0.0)]]);
        assert!(right[0] > 0.97, "{right:?}");
        assert_eq!(codes, []);
    }

    #[test]
    fn a_pocket_in_front_is_milled_from_the_front() {
        let block = cuboid([0.0; 3], [40.0, 30.0, 25.0]);
        let pocket = cuboid([10.0, -1.0, 6.0], [30.0, 8.0, 19.0]);
        let part = without(&block, &pocket);
        for axes in [RotaryAxes::Ac, RotaryAxes::Bc, RotaryAxes::A] {
            let (turns, right, codes) = milled(&part, &settings(axes));
            assert_eq!(turns.len(), 2, "{axes:?} {turns:?}");
            // The front is up.
            let up = turns[1].rotation * -Vec3::Y;
            assert!((up - Vec3::Z).norm() < 1e-9, "{axes:?} {up:?}");
            let expected = match axes {
                RotaryAxes::Ac => [Some(90.0), None, Some(180.0)],
                RotaryAxes::Bc => [None, Some(90.0), Some(-90.0)],
                _ => [Some(-90.0), None, None],
            };
            assert_eq!(turns[1].angles, expected);
            assert!(
                right.iter().all(|right| *right > 0.94),
                "{axes:?} {right:?}"
            );
            assert_eq!(codes, [], "{axes:?}");
        }
    }

    #[test]
    fn a_hole_that_leans_is_reached_along_its_axis() {
        let block = cuboid([0.0; 3], [40.0, 30.0, 20.0]);
        let along = Vec3::new(0.0, -1.0, 1.0);
        // It enters the front above the foot and leaves through the back.
        let part = drilled(
            &block,
            Point3::new(20.0, 0.0, 6.0),
            Vec3::new(0.0, 1.0, 0.2),
            4.0,
        );
        let (turns, _, _) = milled(&part, &settings(RotaryAxes::Ac));
        assert!(turns.len() >= 2, "{turns:?}");
        let part = drilled(&block, Point3::new(20.0, 10.0, 20.0), along, 4.0);
        let (turns, _, _) = milled(&part, &settings(RotaryAxes::Ac));
        assert_eq!(turns.len(), 2, "{turns:?}");
        let up = turns[1].rotation * along.normalized().unwrap();
        assert!((up - Vec3::Z).norm() < 1e-4, "{up:?}");
    }

    #[test]
    fn holes_at_a_side_are_drilled() {
        let block = cuboid([0.0; 3], [40.0, 30.0, 20.0]);
        let part = drilled(&block, Point3::new(20.0, 0.0, 10.0), Vec3::Y, 1.5);
        let mut settings = settings(RotaryAxes::Ac);
        settings.drill.is_used = true;
        settings.drill.cutting_length_mm = 40.0;
        settings.drill.length_mm = 60.0;
        let codes = Codes::default();
        let input = MillInput {
            parts: &[MillPart {
                solid: &part,
                origin: Point3::new(-130.0, -130.0, 0.0),
            }],
            tolerance: &TOLERANCE,
        };
        let plan = super::super::plan(&input, &settings, &codes).unwrap();
        verify(&plan.program, &plan.machine, &TOLERANCE).unwrap();
        let is_drill = |step: &&Step| matches!(step, Step::Work(work) if work.role == Role::Drill);
        assert!(plan.program.steps.iter().filter(is_drill).count() >= 10);
    }

    fn round(points: &[[f64; 2]]) -> Solid {
        let points: Vec<_> = points.iter().map(|[r, z]| Point2::new(*r, *z)).collect();
        let count = points.len();
        let sides = (0..count).map(|index| Line::new(points[index], points[(index + 1) % count]));
        let path = Path2::new(sides.map(Into::into).collect(), 0.0).unwrap();
        let fill = slicerin_kernel::FillRule::NonZero;
        let region = Region2::from_loops(&[path], fill, &TOLERANCE).unwrap();
        Solid::revolution(&region.region, std::f64::consts::TAU, &TOLERANCE).unwrap()
    }

    fn leaning(axes: RotaryAxes) -> MillSettings {
        let mut settings = settings(axes);
        settings.process.finish = FinishPattern::Leaning;
        settings.process.scallop_mm = 0.03;
        settings.finisher.corner_radius_mm = settings.finisher.diameter_mm / 2.0;
        settings.finisher.length_mm = 60.0;
        settings.finisher.cutting_length_mm = 30.0;
        settings
    }

    /// Plans and verifies. Returns how much of the surface above some height has its size, how much is left on it
    /// at most places, and what was reported.
    fn finished(
        solid: &Solid,
        settings: &MillSettings,
        is_wanted: impl Fn(Point3, Vec3) -> bool,
    ) -> (f64, Vec<DiagnosticCode>) {
        let codes = Codes::default();
        let bounds = solid.bounds();
        let origin = Point3::new(
            bounds.min().x - 130.0,
            bounds.min().y - 130.0,
            bounds.min().z,
        );
        let input = MillInput {
            parts: &[MillPart { solid, origin }],
            tolerance: &TOLERANCE,
        };
        let plan = super::super::plan(&input, settings, &codes).unwrap();
        let leans = plan.program.steps.iter();
        let leans = leans.filter(|step| matches!(step, Step::Lean(_))).count();
        assert!(leans > 100, "{leans}");
        let verified = verify(&plan.program, &plan.machine, &TOLERANCE);
        let verified = verified.unwrap_or_else(|problems| panic!("{problems:?}"));
        let material = verified.material().unwrap();
        let setup = Setup::new(&input, settings).unwrap();
        let shift = setup.parts[0].bounds().min() - bounds.min();
        let spots = spots(&setup.parts);
        let wanted = spots
            .iter()
            .filter(|spot| is_wanted(spot.place - shift, spot.normal));
        let wanted: Vec<_> = wanted.collect();
        let right = wanted.iter().filter(|spot| {
            let left = material.thickness(spot.place, spot.normal, 3.0);
            left > -0.15 && left < 0.15
        });
        let share = right.count() as f64 / wanted.len() as f64;
        (share, codes.0.into_inner())
    }

    /// A spool: its waist is below an overhang that no side reaches from above.
    #[test]
    fn a_waist_is_finished_while_the_table_turns() {
        let spool = round(&[
            [0.0, 0.0],
            [16.0, 0.0],
            [16.0, 6.0],
            [11.0, 13.0],
            [16.0, 20.0],
            [16.0, 26.0],
            [0.0, 26.0],
        ]);
        let is_wanted = |place: Point3, normal: Vec3| place.z > 4.0 && normal.z.abs() < 0.9;
        // The spindle above the holder must not hit the table either.
        let mut settings = leaning(RotaryAxes::Ac);
        settings.machine.head_diameter_mm = 90.0;
        settings.machine.head_height_mm = 25.0;
        let (share, codes) = finished(&spool, &settings, is_wanted);
        assert!(share > 0.95 && codes.is_empty(), "{share} {codes:?}");
    }

    /// Between the sides that are milled first, more is left in this groove than the ball takes at once.
    #[test]
    fn a_deep_groove_is_cut_in_passes() {
        let part = round(&[
            [0.0, 0.0],
            [20.0, 0.0],
            [20.0, 5.0],
            [9.0, 12.0],
            [9.0, 18.0],
            [20.0, 25.0],
            [20.0, 27.0],
            [0.0, 27.0],
        ]);
        let mut settings = leaning(RotaryAxes::Bc);
        settings.process.scallop_mm = 0.08;
        settings.rotary.max_sides = 3;
        let is_wanted = |place: Point3, normal: Vec3| place.z > 6.0 && normal.z.abs() < 0.9;
        let (share, codes) = finished(&part, &settings, is_wanted);
        assert!(share > 0.9, "{share} {codes:?}");
    }

    /// A plate on a post, whose lower side is level, and a roof that is almost level.
    #[test]
    fn surfaces_that_are_almost_level_are_finished() {
        let part = round(&[
            [0.0, 0.0],
            [12.0, 0.0],
            [12.0, 3.0],
            [6.0, 3.0],
            [6.0, 17.0],
            [12.0, 17.0],
            [12.0, 21.0],
            [0.0, 21.3],
        ]);
        let mut settings = leaning(RotaryAxes::Ac);
        settings.process.scallop_mm = 0.08;
        settings.finisher.diameter_mm = 3.0;
        settings.finisher.corner_radius_mm = 1.5;
        let is_wanted = |place: Point3, normal: Vec3| {
            // The ball does not fit in the corner next to the post.
            let from_axis = (place.x * place.x + place.y * place.y).sqrt();
            place.z > 16.0 && normal.z.abs() > 0.9 && (normal.z > 0.0 || from_axis > 8.0)
        };
        let (share, codes) = finished(&part, &settings, is_wanted);
        assert!(share > 0.9, "{share} {codes:?}");
    }

    #[test]
    fn a_part_in_the_chuck_is_finished_all_around() {
        let part = cuboid([0.0; 3], [40.0, 20.0, 20.0]);
        let is_wanted = |place: Point3, normal: Vec3| place.x > 4.0 && normal.x.abs() < 0.5;
        let (share, codes) = finished(&part, &leaning(RotaryAxes::A), is_wanted);
        assert!(share > 0.95, "{share} {codes:?}");
    }

    #[test]
    fn leaning_needs_axes_and_a_ball() {
        let part = cuboid([0.0; 3], [40.0, 20.0, 20.0]);
        let input = MillInput {
            parts: &[MillPart {
                solid: &part,
                origin: Point3::new(-130.0, -130.0, 0.0),
            }],
            tolerance: &TOLERANCE,
        };
        let plan = |settings: &MillSettings| super::super::plan(&input, settings, &()).err();
        let error = plan(&leaning(RotaryAxes::None)).unwrap();
        assert!(matches!(error, MillError::NoAxesToLean), "{error}");
        let mut settings = leaning(RotaryAxes::Ac);
        settings.finisher.corner_radius_mm = 0.5;
        let error = plan(&settings).unwrap();
        assert!(matches!(error, MillError::NoBall { .. }), "{error}");
    }

    #[test]
    fn each_tool_is_taken_once() {
        let block = cuboid([0.0; 3], [40.0, 30.0, 25.0]);
        let mut part = drilled(&block, Point3::new(20.0, 0.0, 12.0), Vec3::X, 6.0);
        for along in [Vec3::Y, Vec3::Z] {
            part = drilled(&part, Point3::new(8.0, 15.0, 16.0), along, 1.5);
        }
        let mut settings = settings(RotaryAxes::Ac);
        settings.process.finish = FinishPattern::Parallel;
        settings.process.scallop_mm = 0.1;
        settings.finisher.length_mm = 60.0;
        settings.finisher.cutting_length_mm = 40.0;
        settings.drill.is_used = true;
        settings.drill.cutting_length_mm = 40.0;
        settings.drill.length_mm = 60.0;
        let input = MillInput {
            parts: &[MillPart {
                solid: &part,
                origin: Point3::new(-130.0, -130.0, 0.0),
            }],
            tolerance: &TOLERANCE,
        };
        let plan = super::super::plan(&input, &settings, &()).unwrap();
        verify(&plan.program, &plan.machine, &TOLERANCE).unwrap();
        let events = plan.program.steps.iter().filter_map(|step| match step {
            Step::Event(event) => Some(event.clone()),
            _ => None,
        });
        let events: Vec<Event> = events.collect();
        let tools = events
            .iter()
            .filter(|event| matches!(event, Event::Tool(_)));
        assert_eq!(tools.count(), 3);
        // The next tool goes on where the last one was, so no side comes up twice in a row.
        let turns = events.iter().filter_map(|event| match event {
            Event::Turn(turn) => Some(turn.angles),
            _ => None,
        });
        let turns: Vec<_> = turns.collect();
        assert!(turns.windows(2).all(|pair| pair[0] != pair[1]), "{turns:?}");
        assert!((3..=5).contains(&turns.len()), "{turns:?}");
        assert_eq!(plan.levels.len(), turns.len());
    }

    /// The first cutter came down fast into what was higher than the material that its side had to remove.
    #[test]
    fn a_window_begins_above_all_material_in_it() {
        const COLUMNS: usize = 60;
        let field = |height: &dyn Fn(usize) -> f32| {
            let heights = (0..COLUMNS * COLUMNS).map(|index| height(index % COLUMNS));
            HeightField::from_heights(Point2::ORIGIN, 0.1, COLUMNS, heights.collect()).unwrap()
        };
        // A wide rest, and beside it one that is higher, but too thin to be worth a pass.
        let stock = field(&|column| match column {
            10..40 => 5.0,
            42..44 => 10.0,
            _ => 0.0,
        });
        let blanks = [Blank {
            turn: Turn::NONE,
            stock,
            part: field(&|_| 0.0),
            undersides: field(&|_| 0.0),
            lowest: 0.0,
            holding: None,
            part_volume: 1.0,
        }];
        let material = Material::new(&blanks).unwrap();
        let mut settings = settings(RotaryAxes::Ac);
        settings.cutter.diameter_mm = 2.0;
        let windows = wanted(&material, 0.0, &settings);
        assert_eq!(windows.len(), 1);
        let (area, top, _) = windows[0];
        assert!(area.max().x > 4.3 && top >= 10.0, "{windows:?}");
    }

    /// Clearing may take minutes, so what can never work is refused before it.
    #[test]
    fn a_low_machine_is_refused_at_once() {
        #[derive(Default)]
        struct Farthest(std::cell::Cell<f64>);
        impl Monitor for Farthest {
            fn progress(&self, share: f64) {
                self.0.set(self.0.get().max(share));
            }
        }
        let block = cuboid([0.0; 3], [40.0, 30.0, 25.0]);
        let mut small = settings(RotaryAxes::Ac);
        small.machine.max_height_mm = 35.0;
        let input = MillInput {
            parts: &[MillPart {
                solid: &block,
                origin: Point3::new(-130.0, -130.0, 0.0),
            }],
            tolerance: &TOLERANCE,
        };
        let monitor = Farthest::default();
        let error = super::super::plan(&input, &small, &monitor).err().unwrap();
        let MillError::NoRoomToTurn { needed, .. } = error else {
            panic!("{error}");
        };
        assert!(monitor.0.get() <= 0.1, "{}", monitor.0.get());
        // The height that it asks for is enough.
        small.machine.max_height_mm = needed;
        super::super::plan(&input, &small, &()).unwrap();
    }

    #[test]
    fn what_no_side_reaches_is_reported() {
        let block = cuboid([0.0; 3], [40.0, 30.0, 25.0]);
        let cave = cuboid([10.0, 8.0, 6.0], [30.0, 22.0, 19.0]);
        let (turns, _, codes) = milled(&without(&block, &cave), &settings(RotaryAxes::Ac));
        assert_eq!(turns.len(), 1);
        assert_eq!(codes, [DiagnosticCode::HiddenSurface]);
        // Without room above, nothing is planned.
        let mut small = settings(RotaryAxes::Ac);
        small.machine.max_height_mm = 35.0;
        let input = MillInput {
            parts: &[MillPart {
                solid: &block,
                origin: Point3::new(-130.0, -130.0, 0.0),
            }],
            tolerance: &TOLERANCE,
        };
        let error = super::super::plan(&input, &small, &()).err().unwrap();
        assert!(matches!(error, MillError::NoRoomToTurn { .. }), "{error}");
    }

    #[test]
    fn slopes_at_a_side_are_finished() {
        let block = cuboid([0.0; 3], [40.0, 30.0, 25.0]);
        // A round groove along the front.
        let part = drilled(&block, Point3::new(20.0, 0.0, 12.0), Vec3::X, 6.0);
        let mut settings = settings(RotaryAxes::A);
        let (_, rough, _) = milled(&part, &settings);
        settings.process.finish = FinishPattern::Parallel;
        settings.process.scallop_mm = 0.05;
        settings.finisher.length_mm = 60.0;
        settings.finisher.cutting_length_mm = 40.0;
        let (turns, fine, _) = milled(&part, &settings);
        assert_eq!(turns.len(), 2);
        assert!(
            fine[1] > rough[1] + 0.1 && fine[1] > 0.93,
            "{rough:?} {fine:?}"
        );
    }

    /// A machine with a head that tilts, and room for it.
    fn with_head(mut settings: MillSettings, place: RotaryPlace) -> MillSettings {
        settings.rotary.place = place;
        settings.rotary.pivot_mm = 120.0;
        settings.rotary.ram_diameter_mm = 120.0;
        settings.machine.bed_width_mm = 900.0;
        settings.machine.bed_depth_mm = 900.0;
        settings.machine.max_height_mm = 600.0;
        settings
    }

    #[test]
    fn a_head_that_tilts_mills_the_sides() {
        sides_with(RotaryPlace::HeadAndTable);
    }

    #[test]
    fn a_head_that_tilts_and_turns_mills_the_sides() {
        sides_with(RotaryPlace::Head);
    }

    fn sides_with(place: RotaryPlace) {
        let block = Solid::cuboid([24.0, 20.0, 16.0], &TOLERANCE).unwrap();
        // Two crossing holes, so that three tools are needed on several sides.
        let part = drilled(&block, Point3::new(0.0, 0.0, 8.0), Vec3::Y, 1.5);
        let part = drilled(&part, Point3::new(0.0, 0.0, 8.0), Vec3::X, 1.5);
        for axes in [RotaryAxes::Ac, RotaryAxes::Bc] {
            let (turns, right, codes) = milled(&part, &with_head(settings(axes), place));
            assert!(turns.len() > 1 && codes.is_empty(), "{codes:?}");
            assert!(
                right.iter().all(|right| *right > 0.9),
                "{place:?} {right:?}"
            );
            assert!(turns[0].is_upright());
            for turn in &turns {
                // As it would be on a table, but the head shows the angle with the other sign.
                let first = turn.angles[0].or(turn.angles[1]).unwrap();
                assert!((first + turn.axes.unwrap().angles[0].to_degrees()).abs() < 1e-9);
            }
        }
    }

    #[test]
    fn a_head_that_tilts_finishes_a_waist() {
        waist_with(RotaryPlace::HeadAndTable);
    }

    #[test]
    fn a_head_that_tilts_and_turns_finishes_a_waist() {
        waist_with(RotaryPlace::Head);
    }

    fn waist_with(place: RotaryPlace) {
        let spool = round(&[
            [0.0, 0.0],
            [16.0, 0.0],
            [16.0, 6.0],
            [11.0, 13.0],
            [16.0, 20.0],
            [16.0, 26.0],
            [0.0, 26.0],
        ]);
        let is_wanted = |place: Point3, normal: Vec3| place.z > 4.0 && normal.z.abs() < 0.9;
        let settings = with_head(leaning(RotaryAxes::Bc), place);
        let (share, codes) = finished(&spool, &settings, is_wanted);
        assert!(share > 0.95 && codes.is_empty(), "{share} {codes:?}");
    }

    /// The upper part of the head is so wide that it reaches the material when the head is level.
    #[test]
    fn a_wide_head_does_not_come_too_close() {
        let block = Solid::cuboid([24.0, 20.0, 16.0], &TOLERANCE).unwrap();
        let part = drilled(&block, Point3::new(0.0, 0.0, 8.0), Vec3::Y, 1.5);
        let mut settings = with_head(settings(RotaryAxes::Bc), RotaryPlace::HeadAndTable);
        settings.rotary.ram_diameter_mm = 340.0;
        settings.rotary.ram_height_mm = -5.0;
        // The plan leaves out the sides that need it, and says so.
        let (turns, _, codes) = milled(&part, &settings);
        assert!(turns.iter().all(Turn::is_upright));
        assert_eq!(codes, [DiagnosticCode::HiddenSurface]);
        // The verification finds it by itself.
        let ram = settings.rotary.ram();
        settings.rotary.ram_diameter_mm = 0.0;
        let input = MillInput {
            parts: &[MillPart {
                solid: &part,
                origin: Point3::new(-130.0, -130.0, 0.0),
            }],
            tolerance: &TOLERANCE,
        };
        let mut plan = plan(&input, &settings, &()).unwrap();
        assert!(verify(&plan.program, &plan.machine, &TOLERANCE).is_ok());
        for step in &mut plan.program.steps {
            if let Step::Event(Event::Turn(turn)) = step {
                turn.tilt.as_mut().unwrap().ram = ram;
            }
        }
        if let Head::Spindle { blanks, .. } = &mut plan.machine.head {
            let mut known = blanks.to_vec();
            for blank in &mut known {
                blank.turn.tilt.as_mut().unwrap().ram = ram;
            }
            *blanks = Arc::from(known);
        }
        let problems = verify(&plan.program, &plan.machine, &TOLERANCE).unwrap_err();
        assert!(
            matches!(problems[..], [slicerin_motion::Problem::Ram { depth, .. }] if depth > 5.0),
            "{problems:?}"
        );
    }

    #[test]
    fn a_head_that_does_not_fit_is_explained() {
        let block = Solid::cuboid([24.0, 20.0, 16.0], &TOLERANCE).unwrap();
        let part = drilled(&block, Point3::new(0.0, 0.0, 8.0), Vec3::Y, 1.5);
        let input = MillInput {
            parts: &[MillPart {
                solid: &part,
                origin: Point3::new(-130.0, -130.0, 0.0),
            }],
            tolerance: &TOLERANCE,
        };
        let mut settings = with_head(settings(RotaryAxes::Bc), RotaryPlace::HeadAndTable);
        settings.machine.max_height_mm = 100.0;
        let error = plan(&input, &settings, &()).unwrap_err();
        assert!(matches!(error, MillError::NoRoomForHead { .. }), "{error}");
        settings.rotary.axes = RotaryAxes::A;
        let error = super::super::plan(&input, &settings, &()).unwrap_err();
        assert_eq!(error, MillError::HeadNeedsTwoAxes);
    }
}

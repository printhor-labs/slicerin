//! The material and the tool of a milling program at the moment that the user looks at.

use std::sync::Arc;
use std::time::Duration;

use eframe::egui::Color32;
use slicerin_engine::{
    MaterialField, Moment, Point3, Region, Remains, Removal, Rotation3, Turned, Vec3, Wanted,
};
use web_time::Instant;

use super::render::{BeadOptions, Material, Shape};
use super::tool::ToolShape;
use crate::job::Sliced;
use crate::theme;

/// What is left of the material of a result, up to some moment.
#[derive(Debug)]
pub struct Milling {
    sliced: Arc<Sliced>,
    removal: Removal,
    drawn: Drawn,
    look: Look,
    /// The moment of what is drawn, if it is complete. Inside, `None` is the end of the program.
    shown: Option<Option<Moment>>,
    /// The last tool that was drawn, with its number.
    tool: Option<(u32, ToolShape)>,
}

/// The material as it was drawn last.
#[derive(Debug)]
enum Drawn {
    Heights(Arc<Vec<f32>>),
    /// The surface in each cube of the material, and the material that it belongs to.
    Surface {
        of: MaterialField,
        cubes: Vec<Coloured>,
        look: Look,
    },
}

/// The surface in a cube, one list for each colour.
type Coloured = Vec<(Color32, Arc<Vec<[Point3; 3]>>)>;

/// What the user wants to see of the material of a part that is turned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Look {
    shows_outer: bool,
    shows_difference: bool,
}

/// How many colours there are between a little and much material left over.
const SHADES: u8 = 4;

/// The surface in a cube, with colours that tell how it differs from the parts.
fn coloured(field: &MaterialField, cube: usize, look: Look, wanted: Option<&Wanted>) -> Coloured {
    let triangles = field.surface(cube);
    let is_plain = look.shows_outer && !look.shows_difference;
    let Some(wanted) = wanted.filter(|_| !is_plain) else {
        let is_empty = triangles.is_empty();
        let all = (theme::MATERIAL, Arc::new(triangles));
        return if is_empty { Vec::new() } else { vec![all] };
    };
    let [right, little, much, hidden, deep] = theme::DIFFERENCE;
    let (allowed, most) = (wanted.allowed(), wanted.much());
    let color = |[a, b, c]: &[Point3; 3]| {
        let middle = *a + ((*b - *a) + (*c - *a)) / 3.0;
        let region = wanted.region(middle);
        if region == Region::Outer {
            return look.shows_outer.then_some(theme::MATERIAL);
        }
        if !look.shows_difference {
            return Some(theme::MATERIAL);
        }
        let excess = wanted.distance(middle);
        Some(if excess < -allowed {
            deep
        } else if excess <= allowed {
            right
        } else if region == Region::Hidden {
            hidden
        } else {
            let share = ((excess - allowed) / (most - allowed)).clamp(0.0, 1.0);
            let steps = f64::from(SHADES);
            little.lerp_to_gamma(much, ((share * steps).round() / steps) as f32)
        })
    };
    let mut found: Vec<(Color32, Vec<_>)> = Vec::new();
    for triangle in triangles {
        let Some(color) = color(&triangle) else {
            continue;
        };
        match found.iter_mut().find(|(known, _)| *known == color) {
            Some((_, list)) => list.push(triangle),
            None => found.push((color, vec![triangle])),
        }
    }
    let found = found.into_iter();
    found.map(|(color, list)| (color, Arc::new(list))).collect()
}

impl Drawn {
    fn new(material: &Remains, look: Look, wanted: Option<&Wanted>) -> Self {
        match material {
            Remains::Lines(field) => Self::Heights(Arc::new(field.heights().to_vec())),
            Remains::Field(field) => Self::Surface {
                of: field.clone(),
                cubes: (0..field.cubes())
                    .map(|cube| coloured(field, cube, look, wanted))
                    .collect(),
                look,
            },
        }
    }

    /// Follows the material. Only the cubes that changed get a new surface.
    fn update(&mut self, material: &Remains, look: Look, wanted: Option<&Wanted>) {
        if let (
            Self::Surface {
                of,
                cubes,
                look: old,
            },
            Remains::Field(field),
        ) = (&mut *self, material)
            && *old == look
        {
            for (cube, triangles) in cubes.iter_mut().enumerate() {
                if field.has_changed(of, cube) {
                    *triangles = coloured(field, cube, look, wanted);
                }
            }
            *of = field.clone();
        } else {
            *self = Self::new(material, look, wanted);
        }
    }
}

impl Milling {
    /// The material before the program, or `None` if nothing is milled.
    pub fn new(sliced: &Arc<Sliced>) -> Option<Self> {
        let removal = Removal::new(&sliced.preview)?;
        let look = Look {
            shows_outer: true,
            shows_difference: false,
        };
        Some(Self {
            drawn: Drawn::new(removal.material(), look, None),
            look,
            sliced: Arc::clone(sliced),
            removal,
            shown: None,
            tool: None,
        })
    }

    /// Whether it belongs to a result.
    pub fn is_of(&self, sliced: &Arc<Sliced>) -> bool {
        Arc::ptr_eq(&self.sliced, sliced)
    }

    /// Goes towards what the options show, for about some time. Returns whether it is there; if not, the next frame goes
    /// on.
    pub fn follow(&mut self, options: &BeadOptions, time: Duration) -> bool {
        let preview = &self.sliced.preview;
        let layer = options.layers[1];
        let moment = options.moment.or_else(|| {
            // Whole levels: after the last one, all is done.
            let pieces = preview.layers.get(layer).copied();
            let pieces = pieces.filter(|_| layer + 1 < preview.layers.len())?;
            Some(Moment {
                piece: pieces.saturating_sub(1),
                share: if pieces > 0 { 1.0 } else { 0.0 },
                ..Moment::default()
            })
        });
        let look = Look {
            shows_outer: options.shows_outer,
            shows_difference: options.shows_difference,
        };
        if self.shown == Some(moment) && self.look == look {
            return true;
        }
        self.look = look;
        let start = Instant::now();
        let mut is_there = self.removal.go_to(preview, moment);
        while !is_there && start.elapsed() < time {
            is_there = self.removal.go_to(preview, moment);
        }
        let wanted = preview.turned.as_ref().and_then(Turned::wanted);
        self.drawn.update(self.removal.material(), look, wanted);
        self.shown = is_there.then_some(moment);
        is_there
    }

    /// The heights of the material as it is now, or `None` if the machine turns it.
    pub fn material(&self) -> Option<Material> {
        match &self.drawn {
            Drawn::Heights(heights) => Some(Material {
                heights: Arc::clone(heights),
            }),
            Drawn::Surface { .. } => None,
        }
    }

    /// The surface of the material as it is now, if the machine turns it.
    pub fn surface(&self) -> Vec<Shape> {
        let Drawn::Surface { cubes, .. } = &self.drawn else {
            return Vec::new();
        };
        let shapes = cubes.iter().flatten().map(|(color, triangles)| Shape {
            triangles: Arc::clone(triangles),
            place: Point3::ORIGIN,
            rotation: Rotation3::IDENTITY,
            color: *color,
        });
        shapes.collect()
    }

    /// The tool where it is at a moment, in its real size. There is none before the first one is taken.
    pub fn tool(&mut self, moment: Moment) -> Vec<Shape> {
        let preview = &self.sliced.preview;
        let number = preview.tools_during(moment.movement).tool;
        let (Some(tool), Some(place)) = (preview.tool(number), preview.position(moment)) else {
            return Vec::new();
        };
        if self.tool.as_ref().is_none_or(|(known, _)| *known != number) {
            self.tool = Some((number, ToolShape::new(tool)));
        }
        let turned = preview.turned.as_ref();
        let axis = turned.map_or(Vec3::Z, |turned| turned.axis(moment));
        let shape = self.tool.as_ref().map(|(_, shape)| shape.at(place, axis));
        shape.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use slicerin_engine::{FinishPattern, Profile, RotaryAxes, RotaryPlace};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    #[test]
    fn the_material_and_the_tool_follow_the_path() {
        let mut job = crate::job::tests::job();
        job.file.settings.profile = Profile::Mill;
        let sliced = Arc::new(crate::job::slice(&job, &()).unwrap());
        let preview = &sliced.preview;
        let mut milling = Milling::new(&sliced).unwrap();
        let mut options = BeadOptions {
            layers: [0, preview.layers.len() - 1],
            by_speed: false,
            speeds: [0.0, 1.0],
            travels: false,
            shows_model: true,
            shows_outer: false,
            shows_difference: false,
            moment: None,
            nozzle: None,
        };
        let mut volume_at = |options: &BeadOptions| {
            while !milling.follow(options, Duration::ZERO) {}
            let heights = milling.material().unwrap().heights;
            heights
                .iter()
                .map(|height| f64::from(height.max(0.0)))
                .sum::<f64>()
        };
        let end = volume_at(&options);
        options.layers[1] = 0;
        let first_level = volume_at(&options);
        let middle = preview.moment_at(0.5 * preview.clock.duration());
        options.moment = Some(middle);
        let half = volume_at(&options);
        assert!(
            end < half && half < first_level,
            "{end} {half} {first_level}"
        );

        // Its tip is where the program is.
        let tool = milling.tool(middle);
        assert_eq!(tool.len(), 3);
        assert_eq!(Some(tool[0].place), preview.position(middle));
        assert_eq!(tool[0].rotation, Rotation3::IDENTITY);
    }

    /// Only what the machine really turns may turn in the scene.
    #[test]
    fn the_axes_turn_what_carries_them() {
        for place in [
            RotaryPlace::Table,
            RotaryPlace::HeadAndTable,
            RotaryPlace::Head,
        ] {
            let mut job = crate::job::tests::job();
            let settings = &mut job.file.settings;
            settings.profile = Profile::Mill;
            let mill = &mut settings.mill;
            (mill.rotary.axes, mill.rotary.place) = (RotaryAxes::Ac, place);
            // The ball goes around the part while the axes turn, so all of them are needed.
            mill.process.finish = FinishPattern::Leaning;
            mill.finisher.corner_radius_mm = mill.finisher.diameter_mm / 2.0;
            mill.machine.max_height_mm = 600.0;
            (mill.machine.bed_width_mm, mill.machine.bed_depth_mm) = (900.0, 900.0);
            (mill.cutter.cutting_length_mm, mill.cutter.length_mm) = (40.0, 80.0);
            (mill.finisher.cutting_length_mm, mill.finisher.length_mm) = (40.0, 80.0);
            let sliced = crate::job::slice(&job, &()).unwrap();
            assert_eq!(sliced.summary.problem, None, "{place:?}");
            let preview = &sliced.preview;
            let turned = preview.turned.as_ref().unwrap();
            let (mut spindle, mut table, mut work) = (0.0_f64, 0.0_f64, 0.0_f64);
            for index in 0..200 {
                let time = preview.clock.duration() * f64::from(index) / 200.0;
                let moment = preview.moment_at(time);
                let place = turned.place(moment);
                let axis = place * turned.axis(moment);
                spindle = spindle.max((axis - Vec3::Z).norm());
                table = table.max((place * Vec3::Z - Vec3::Z).norm());
                work = work.max((place * Vec3::X - Vec3::X).norm());
            }
            // Between both ends of a piece, places and directions are only nearly right.
            let (still, turns) = (2e-3, 0.5);
            let found = format!("{place:?}: {spindle} {table} {work}");
            match place {
                RotaryPlace::Table => assert!(spindle < still && table > turns, "{found}"),
                RotaryPlace::HeadAndTable => {
                    assert!(spindle > turns && table < still && work > turns, "{found}");
                }
                RotaryPlace::Head => {
                    assert!(spindle > turns && table < still && work < still, "{found}");
                }
            }
        }
    }

    #[test]
    fn the_material_of_a_turned_part_only_changes_where_it_is_cut() {
        let mut job = crate::job::tests::job();
        let settings = &mut job.file.settings;
        settings.profile = Profile::Mill;
        settings.mill.rotary.axes = RotaryAxes::Ac;
        settings.mill.machine.max_height_mm = 300.0;
        for (cutting, length) in [
            (
                &mut settings.mill.cutter.cutting_length_mm,
                &mut settings.mill.cutter.length_mm,
            ),
            (
                &mut settings.mill.finisher.cutting_length_mm,
                &mut settings.mill.finisher.length_mm,
            ),
        ] {
            (*cutting, *length) = (40.0, 80.0);
        }
        let sliced = Arc::new(crate::job::slice(&job, &()).unwrap());
        let preview = &sliced.preview;
        let mut milling = Milling::new(&sliced).unwrap();
        assert!(milling.material().is_none());
        let mut options = BeadOptions {
            layers: [0, preview.layers.len() - 1],
            by_speed: false,
            speeds: [0.0, 1.0],
            travels: false,
            shows_model: true,
            shows_outer: false,
            shows_difference: false,
            moment: Some(preview.moment_at(0.5 * preview.clock.duration())),
            nozzle: None,
        };
        while !milling.follow(&options, Duration::ZERO) {}
        let half = milling.surface();
        // A little later, most of it is still the same, and does not go to the graphics card again.
        options.moment = Some(preview.moment_at(0.5 * preview.clock.duration() + 0.5));
        while !milling.follow(&options, Duration::ZERO) {}
        let later = milling.surface();
        let is_same = |shape: &&Shape| {
            half.iter()
                .any(|old| Arc::ptr_eq(&old.triangles, &shape.triangles))
        };
        let same = later.iter().filter(is_same).count();
        assert!(same > later.len() / 2, "{same} of {}", later.len());
        assert!(same < later.len());
        assert_eq!(milling.tool(options.moment.unwrap()).len(), 3);

        // With more time, it needs fewer frames.
        options.moment = None;
        let mut slow = Milling::new(&sliced).unwrap();
        assert!(!slow.follow(&options, Duration::ZERO));
        let mut quick = Milling::new(&sliced).unwrap();
        assert!(quick.follow(&options, Duration::from_secs(600)));
    }

    /// A job of a machine with a cradle and a table. The opening of the part is only reached from the side.
    fn turned_job() -> crate::job::Job {
        turned(crate::job::tests::job_of(include_bytes!(
            "../../../../fixtures/gate.stl"
        )))
    }

    fn turned(mut job: crate::job::Job) -> crate::job::Job {
        let settings = &mut job.file.settings;
        settings.profile = Profile::Mill;
        let mill = &mut settings.mill;
        mill.rotary.axes = RotaryAxes::Ac;
        mill.machine.max_height_mm = 600.0;
        (mill.machine.bed_width_mm, mill.machine.bed_depth_mm) = (900.0, 900.0);
        (mill.cutter.cutting_length_mm, mill.cutter.length_mm) = (40.0, 80.0);
        (mill.finisher.cutting_length_mm, mill.finisher.length_mm) = (40.0, 80.0);
        job
    }

    #[test]
    fn the_axes_turn_as_fast_as_they_can_and_never_jump() {
        const TICK: f64 = 0.02;
        for place in [
            RotaryPlace::Table,
            RotaryPlace::HeadAndTable,
            RotaryPlace::Head,
        ] {
            let mut job = turned_job();
            job.file.settings.mill.rotary.place = place;
            let rotary = job.file.settings.mill.rotary;
            let sliced = crate::job::slice(&job, &()).unwrap();
            assert_eq!(sliced.summary.problem, None, "{place:?}");
            let preview = &sliced.preview;
            let turned = preview.turned.as_ref().unwrap();
            let turning = (0..preview.movements.len()).filter(|index| preview.is_turning(*index));
            let turning: Vec<usize> = turning.collect();
            assert!(!turning.is_empty(), "{place:?}");
            let fastest = [rotary.first_speed_deg_s, 0.0, rotary.table_speed_deg_s];
            for index in turning {
                let movement = preview.movements[index];
                let count = ((movement.end - movement.start) / TICK).ceil();
                let at = |tick: u32| {
                    movement.start + (movement.end - movement.start) * f64::from(tick) / count
                };
                let state = |tick: u32| {
                    let time = at(tick);
                    let moment = preview.moment_at(time);
                    let place = turned.place(moment);
                    let tip = place * preview.position(moment).unwrap();
                    (
                        tip,
                        place * turned.axis(moment),
                        place * Vec3::X,
                        place * Vec3::Z,
                    )
                };
                let most = TICK * (fastest[0] + fastest[2]).to_radians();
                for tick in 1..count as u32 {
                    let (before, now) = (state(tick - 1), state(tick));
                    assert!((now.1 - before.1).norm() < 1.2 * most, "{place:?}");
                    assert!((now.2 - before.2).norm() < 1.2 * most, "{place:?}");
                    assert!((now.3 - before.3).norm() < 1.2 * most, "{place:?}");
                    // A tip that is 500 mm away from the axes would be this fast.
                    assert!(now.0.distance(before.0) < 500.0 * most, "{place:?}");
                }
                // The angles that the user reads go on too, from those before.
                let angles = |time| preview.tools_at(time).angles.map(Option::unwrap_or_default);
                assert_eq!(
                    angles(movement.start + 1e-9),
                    angles(movement.start - 1e-9),
                    "{place:?}"
                );
                let middle = preview.tools_at(at(count as u32 / 2)).angles;
                let end = preview.tools_at(movement.end).angles;
                assert_ne!(middle, end, "{place:?}");
            }
        }
    }

    #[test]
    fn colours_compare_a_turned_part_with_the_material() {
        let mut job = turned(crate::job::tests::job());
        // Then the part stands on some material that remains.
        let mill = &mut job.file.settings.mill;
        mill.process.finish = FinishPattern::Leaning;
        mill.finisher.corner_radius_mm = mill.finisher.diameter_mm / 2.0;
        let sliced = Arc::new(crate::job::slice(&job, &()).unwrap());
        assert_eq!(sliced.summary.problem, None);
        let preview = &sliced.preview;
        let mut milling = Milling::new(&sliced).unwrap();
        let mut look_at = |shows_outer, shows_difference, moment| {
            let options = BeadOptions {
                layers: [0, preview.layers.len() - 1],
                by_speed: false,
                speeds: [0.0, 1.0],
                travels: false,
                shows_model: true,
                shows_outer,
                shows_difference,
                moment,
                nozzle: None,
            };
            while !milling.follow(&options, Duration::ZERO) {}
            let mut found: Vec<(Color32, usize)> = Vec::new();
            for shape in milling.surface() {
                let count = shape.triangles.len();
                match found.iter_mut().find(|(color, _)| *color == shape.color) {
                    Some((_, sum)) => *sum += count,
                    None => found.push((shape.color, count)),
                }
            }
            found
        };
        let all = |found: &[(Color32, usize)]| found.iter().map(|(_, count)| count).sum::<usize>();
        let of = |found: &[(Color32, usize)], wanted: Color32| {
            let one = found.iter().find(|(color, _)| *color == wanted);
            one.map_or(0, |(_, count)| *count)
        };
        let [right, _, much, _, deep] = theme::DIFFERENCE;
        let whole = look_at(true, false, None);
        assert_eq!(whole.len(), 1);
        // What holds the part is around it.
        assert!(all(&look_at(false, false, None)) < all(&whole));
        let end = look_at(false, true, None);
        assert!(2 * of(&end, right) > all(&end), "{end:?}");
        assert!(20 * of(&end, deep) < all(&end), "{end:?}");
        let start = look_at(true, true, Some(Moment::default()));
        assert!(of(&start, much) > of(&start, right), "{start:?}");
        // Back to the end, it is the same.
        assert_eq!(look_at(false, true, None), end);
    }

    /// Whatever the places of the samples are.
    #[test]
    fn the_top_of_a_turned_part_is_not_around_it() {
        for margin in [10.0, 10.3, 10.6, 10.9] {
            let mut job = turned_job();
            job.file.settings.mill.stock.side_margin_mm = margin;
            let sliced = crate::job::slice(&job, &()).unwrap();
            let preview = &sliced.preview;
            let wanted = preview.turned.as_ref().unwrap().wanted().unwrap();
            let mut removal = Removal::new(preview).unwrap();
            while !removal.go_to(preview, None) {}
            let Remains::Field(field) = removal.material() else {
                unreachable!()
            };
            let surface = (0..field.cubes()).flat_map(|cube| field.surface(cube));
            let corners: Vec<Point3> = surface.flatten().collect();
            let top = corners.iter().map(|corner| corner.z).fold(0.0, f64::max);
            let is_wanted = |corner: &&Point3| {
                top - corner.z < 1e-3 && wanted.distance(**corner) < wanted.allowed()
            };
            let on_top = corners.iter().filter(is_wanted);
            let regions: Vec<Region> = on_top.map(|corner| wanted.region(*corner)).collect();
            assert!(!regions.is_empty(), "{margin}");
            assert!(
                regions.iter().all(|region| *region == Region::Free),
                "{margin}"
            );
        }
    }
}

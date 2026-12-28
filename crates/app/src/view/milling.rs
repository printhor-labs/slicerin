//! The material and the tool of a milling program at the moment that the user looks at.

use std::sync::Arc;
use std::time::Duration;

use slicerin_engine::{MaterialField, Moment, Point3, Remains, Removal, Rotation3, Vec3};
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
        cubes: Vec<Arc<Vec<[Point3; 3]>>>,
    },
}

impl Drawn {
    fn new(material: &Remains) -> Self {
        match material {
            Remains::Lines(field) => Self::Heights(Arc::new(field.heights().to_vec())),
            Remains::Field(field) => Self::Surface {
                of: field.clone(),
                cubes: (0..field.cubes())
                    .map(|cube| Arc::new(field.surface(cube)))
                    .collect(),
            },
        }
    }

    /// Follows the material. Only the cubes that changed get a new surface.
    fn update(&mut self, material: &Remains) {
        if let (Self::Surface { of, cubes }, Remains::Field(field)) = (&mut *self, material) {
            for (cube, triangles) in cubes.iter_mut().enumerate() {
                if field.has_changed(of, cube) {
                    *triangles = Arc::new(field.surface(cube));
                }
            }
            *of = field.clone();
        } else {
            *self = Self::new(material);
        }
    }
}

impl Milling {
    /// The material before the program, or `None` if nothing is milled.
    pub fn new(sliced: &Arc<Sliced>) -> Option<Self> {
        let removal = Removal::new(&sliced.preview)?;
        Some(Self {
            drawn: Drawn::new(removal.material()),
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
        if self.shown == Some(moment) {
            return true;
        }
        let start = Instant::now();
        let mut is_there = self.removal.go_to(preview, moment);
        while !is_there && start.elapsed() < time {
            is_there = self.removal.go_to(preview, moment);
        }
        self.drawn.update(self.removal.material());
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
        let cubes = cubes.iter().filter(|triangles| !triangles.is_empty());
        let shapes = cubes.map(|triangles| Shape {
            triangles: Arc::clone(triangles),
            place: Point3::ORIGIN,
            rotation: Rotation3::IDENTITY,
            color: theme::MATERIAL,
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

    use slicerin_engine::{Profile, RotaryAxes};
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
}

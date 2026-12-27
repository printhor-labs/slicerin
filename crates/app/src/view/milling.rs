//! The material and the tool of a milling program at the moment that the user looks at.

use std::sync::Arc;

use slicerin_engine::{Moment, Removal};

use super::render::{BeadOptions, Material, Shape};
use super::tool::ToolShape;
use crate::job::Sliced;

/// What is left of the material of a result, up to some moment.
#[derive(Debug)]
pub struct Milling {
    sliced: Arc<Sliced>,
    removal: Removal,
    heights: Arc<Vec<f32>>,
    /// The moment of the heights, if they are complete. Inside, `None` is the end of the program.
    shown: Option<Option<Moment>>,
    /// The last tool that was drawn, with its number.
    tool: Option<(u32, ToolShape)>,
}

impl Milling {
    /// The material before the program, or `None` if nothing is milled.
    pub fn new(sliced: &Arc<Sliced>) -> Option<Self> {
        let removal = Removal::new(&sliced.preview)?;
        Some(Self {
            heights: Arc::new(removal.heights().to_vec()),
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

    /// Goes towards what the options show. Returns whether it is there; if not, the next frame goes on.
    pub fn follow(&mut self, options: &BeadOptions) -> bool {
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
        let is_there = self.removal.go_to(preview, moment);
        self.heights = Arc::new(self.removal.heights().to_vec());
        self.shown = is_there.then_some(moment);
        is_there
    }

    /// The material as it is now.
    pub fn material(&self) -> Material {
        Material {
            heights: Arc::clone(&self.heights),
        }
    }

    /// The tool where it is at a moment, in its real size. There is none before the first one is taken.
    pub fn tool(&mut self, moment: Moment) -> Vec<Shape> {
        let preview = &self.sliced.preview;
        let number = preview.tools_during(moment.movement).tool;
        let milled = preview.milled.as_ref();
        let Some(tool) = milled.and_then(|milled| milled.tool(number)) else {
            return Vec::new();
        };
        let Some(place) = preview.position(moment) else {
            return Vec::new();
        };
        if self.tool.as_ref().is_none_or(|(known, _)| *known != number) {
            self.tool = Some((number, ToolShape::new(tool)));
        }
        let shape = self.tool.as_ref().map(|(_, shape)| shape.at(place));
        shape.unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use slicerin_engine::Profile;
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
            while !milling.follow(options) {}
            let heights = milling.material().heights;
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
    }
}

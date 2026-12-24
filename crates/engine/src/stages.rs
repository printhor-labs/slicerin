//! Intermediate results as files, to look at while debugging.

use serde::Serialize;
use slicerin_cam::monitor::Stage;
use slicerin_kernel::{Curve, Curve3, Line, Path2, Point2, Tolerance, to_svg};
use slicerin_motion::{Program, Step};

/// A file for debugging.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StageFile {
    /// Its name, without folders.
    pub name: String,
    /// Its content.
    pub content: String,
}

/// An intermediate result as JSON, with the exact curves, and as SVG.
///
/// # References
///
/// - [JSON](https://en.wikipedia.org/wiki/JSON)
/// - [SVG](https://en.wikipedia.org/wiki/SVG)
pub fn stage_files(stage: &Stage) -> Vec<StageFile> {
    let tolerance = Tolerance::default();
    files(
        stage.layer + 1,
        stage.name,
        stage.paths,
        stage.paths,
        &tolerance,
    )
}

/// The movements that end at the top of a layer.
pub(crate) fn motion_files(
    program: &Program,
    layer: usize,
    top: f64,
    tolerance: &Tolerance,
) -> Vec<StageFile> {
    let is_here = |step: &&Step| {
        let motion = step.motion();
        motion.is_some_and(|(curve, _)| (curve.end().z - top).abs() <= tolerance.grid)
    };
    let steps: Vec<&Step> = program.steps.iter().filter(is_here).collect();
    let motions = steps.iter().filter_map(|step| step.motion());
    let paths: Vec<_> = motions
        .filter_map(|(curve, _)| from_above(curve, tolerance))
        .collect();
    files(layer, "motion", &steps, &paths, tolerance)
}

/// The curve seen from above, as straight lines.
fn from_above(curve: &Curve3, tolerance: &Tolerance) -> Option<Path2> {
    let samples = curve.flatten(tolerance.output);
    let points = samples.iter().map(|s| Point2::new(s.point.x, s.point.y));
    let points: Vec<_> = points.collect();
    let lines = points.windows(2).map(|p| Line::new(p[0], p[1]).into());
    Path2::new(lines.collect(), 0.0).ok()
}

fn files(
    layer: usize,
    name: &str,
    content: &(impl Serialize + ?Sized),
    paths: &[Path2],
    tolerance: &Tolerance,
) -> Vec<StageFile> {
    let name = |extension| format!("layer-{layer:04}-{name}.{extension}");
    let mut files = vec![StageFile {
        name: name("svg"),
        content: to_svg(paths, tolerance.output),
    }];
    // It only fails for keys that are not text, and there are none.
    files.extend(
        serde_json::to_string_pretty(content).map(|content| StageFile {
            name: name("json"),
            content,
        }),
    );
    files
}

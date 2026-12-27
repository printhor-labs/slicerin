//! Drawings: outlines that become flat parts.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use slicerin_cut::SheetPart;
use slicerin_formats::drawing::{Drawing, is_closed};
use slicerin_formats::import_drawing;
use slicerin_kernel::{
    Affine2, Bounds2, FillRule, Line, Location, Outline, Path2, Point2, Region2, Rotation3, Solid,
    Tolerance, Vec2, Vec3,
};

use crate::document::{Object, Origin, Turned};
use crate::error::OperationError;
use crate::placement::Placement;
use crate::recipe::{FileReference, ModelReference};

/// How thick the part of a drawing is, in mm. Scaling it along Z changes that.
pub(crate) const THICKNESS: f64 = 3.0;

/// Width of an open line as a part, in mm, if there is nothing else in the drawing.
const LINE_WIDTH: f64 = 0.2;

/// The most pieces of such lines.
const MOST_PIECES: usize = 20_000;

/// The lines of a drawing, as they are in the file. A laser follows these and not the triangles of
/// the part.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Outlines {
    /// Closed lines without a colour inside.
    closed: Vec<Path2>,
    /// Around the areas that have a colour inside.
    filled: Vec<Path2>,
    /// Open lines.
    open: Vec<Path2>,
}

impl Outlines {
    fn new(drawing: &Drawing, tolerance: &Tolerance) -> Result<Self, OperationError> {
        let mut outlines = Self::default();
        let mut filled = Region2::default();
        for figure in &drawing.figures {
            let (closed, open): (Vec<_>, Vec<_>) =
                figure.paths.iter().cloned().partition(is_closed);
            outlines.open.extend(open);
            if figure.is_filled {
                let area = Region2::from_loops(&closed, figure.rule, tolerance)?.region;
                filled = filled.union(&area, tolerance)?.region;
            } else {
                outlines.closed.extend(closed);
            }
        }
        outlines.filled = filled.loops().cloned().collect();
        Ok(outlines)
    }

    /// The areas and lines, moved by a transform.
    pub fn part(
        &self,
        transform: &Affine2,
        tolerance: &Tolerance,
    ) -> Result<SheetPart, OperationError> {
        let area = |paths: &[Path2], rule| -> Result<Region2, OperationError> {
            let region = Region2::from_loops(paths, rule, tolerance)?.region;
            Ok(region.transformed(transform).unwrap_or_default())
        };
        Ok(SheetPart {
            // A line inside another one is a hole.
            region: area(&self.closed, FillRule::EvenOdd)?,
            filled: area(&self.filled, FillRule::Positive)?,
            lines: self
                .open
                .iter()
                .map(|path| path.transformed(transform))
                .collect(),
        })
    }

    /// The flat part with these outlines.
    fn solid(&self, tolerance: &Tolerance) -> Result<Solid, OperationError> {
        let part = self.part(&Affine2::IDENTITY, tolerance)?;
        let mut region = part
            .region
            .symmetric_difference(&part.filled, tolerance)?
            .region;
        if region.is_empty() {
            region = thickened(&part.lines, tolerance)?;
        }
        if region.is_empty() {
            return Err(OperationError::EmptyDrawing);
        }
        Ok(Solid::extrusion(&region, THICKNESS, tolerance)?)
    }
}

/// Narrow areas around lines, so that a drawing without areas can be seen and placed.
fn thickened(lines: &[Path2], tolerance: &Tolerance) -> Result<Region2, OperationError> {
    let half = LINE_WIDTH / 2.0;
    let mut pieces = Vec::new();
    for line in lines {
        for pair in line.flatten(tolerance.output).windows(2) {
            let Some(along) = (pair[1] - pair[0]).normalized() else {
                continue;
            };
            let side = Vec2::new(-along.y, along.x) * half;
            let (start, end) = (pair[0] - along * half, pair[1] + along * half);
            let corners = [start - side, end - side, end + side, start + side];
            let sides = (0..4).map(|i| Line::new(corners[i], corners[(i + 1) % 4]).into());
            pieces.extend(Path2::new(sides.collect(), 0.0).ok());
        }
    }
    if pieces.len() > MOST_PIECES {
        return Err(OperationError::EmptyDrawing);
    }
    Ok(Region2::from_loops(&pieces, FillRule::NonZero, tolerance)?.region)
}

/// The part of a drawing.
pub(crate) fn read_drawing(
    name: &str,
    bytes: &[u8],
    tolerance: &Tolerance,
) -> Result<Object, OperationError> {
    let drawing = import_drawing(bytes)?;
    let outlines = Outlines::new(&drawing, tolerance)?;
    let file = FileReference::new(name, bytes);
    Ok(Object {
        title: name.to_owned(),
        origin: Origin::File(ModelReference { file, item: 0 }),
        solid: outlines.solid(tolerance)?,
        repairs: Default::default(),
        turned: Turned::default(),
        outlines: Some(Arc::new(outlines)),
    })
}

/// How outlines move with an object to their place on a machine whose bed has this size, or nothing
/// if the object does not lie flat any more. `center` is the middle of the box around the solid,
/// scaled and turned.
pub(crate) fn flat(placement: &Placement, center: Point2, bed: Vec2) -> Option<Affine2> {
    /// How much the axis may lean, as the cosine of an angle.
    const UPRIGHT: f64 = 1.0 - 1e-12;
    let rotation = placement.rotation().unwrap_or(Rotation3::IDENTITY);
    if (rotation * Vec3::Z).z.abs() < UPRIGHT {
        return None;
    }
    let [x, y, _] = placement.scale;
    let from_above = |vector: Vec3| Vec2::new(vector.x, vector.y);
    let [dx, dy] = placement.offset_mm;
    let place = bed / 2.0 + Vec2::new(dx, dy) - (center - Point2::ORIGIN);
    Some(Affine2 {
        x_axis: from_above(rotation * Vec3::X) * x,
        y_axis: from_above(rotation * Vec3::Y) * y,
        translation: place,
    })
}

/// The box around the places where a solid does not have the outline of its section, or nothing if it
/// has the same one at all heights.
///
/// A solid with the same outline everywhere only has a flat top, a flat bottom and upright sides. So
/// each triangle between the top and the bottom must lie on the outline, seen from above: its corners
/// are at most `EVEN` mm away from it, and it is not wider than that.
///
/// # References
///
/// - [Prism](https://en.wikipedia.org/wiki/Prism_(geometry))
pub(crate) fn uneven(solid: &Solid, section: &Region2) -> Option<Bounds2> {
    /// Smaller differences are not wider than a usual cut, in mm.
    const EVEN: f64 = 0.1;
    let outline = Outline::new(section, EVEN);
    if outline.is_empty() {
        return None;
    }
    let (bottom, top) = (solid.bounds().min().z, solid.bounds().max().z);
    let mesh = solid.mesh();
    // Each corner belongs to several triangles.
    let mut known: Vec<Option<bool>> = vec![None; mesh.vertices().len()];
    let mut places = Vec::new();
    for triangle in mesh.triangles() {
        let corners = triangle.map(|vertex| mesh.vertices()[vertex as usize]);
        let is_at = |height: f64| corners.iter().all(|c| (c.z - height).abs() <= EVEN);
        if is_at(bottom) || is_at(top) {
            continue;
        }
        let seen = corners.map(|corner| Point2::new(corner.x, corner.y));
        let [a, b, c] = seen;
        let longest = a.distance(b).max(b.distance(c)).max(c.distance(a));
        let is_wide = (b - a).cross(c - a).abs() > EVEN * longest;
        let mut is_away = |index: usize| {
            *known[triangle[index] as usize]
                .get_or_insert_with(|| outline.locate(seen[index]) != Location::Boundary)
        };
        if is_wide || (0..3).any(&mut is_away) {
            places.extend(seen);
        }
    }
    Bounds2::from_points(places)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const PLATE: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg" width="60mm" height="40mm" viewBox="0 0 60 40">
        <g fill="none" stroke="black"><rect x="0" y="0" width="60" height="40"/><circle cx="20" cy="20" r="5"/>
        <path d="M 40 10 L 50 10"/></g><rect x="35" y="20" width="10" height="5"/></svg>"#;

    #[test]
    fn a_drawing_is_a_plate_with_exact_outlines() {
        let tolerance = Tolerance::default();
        let object = read_drawing("plate.svg", PLATE, &tolerance).unwrap();
        let size = object.solid.bounds().size();
        assert!((size.x - 60.0).abs() < 1e-6 && (size.z - THICKNESS).abs() < 1e-9);
        let outlines = object.outlines.unwrap();
        let part = outlines.part(&Affine2::IDENTITY, &tolerance).unwrap();
        let hole = std::f64::consts::PI * 25.0;
        assert!((part.region.area(1e-6) - (2400.0 - hole)).abs() < 1e-3);
        assert!((part.filled.area(1e-6) - 50.0).abs() < 1e-6);
        assert_eq!(part.lines.len(), 1);
        assert!(part.lines[0].length(1e-6) - 10.0 < 1e-6);
    }

    #[test]
    fn steps_slopes_and_pockets_are_not_even() {
        let tolerance = Tolerance::default();
        let rectangle = |x: f64, width: f64| {
            let corners = [(x, 0.0), (x + width, 0.0), (x + width, 10.0), (x, 10.0)];
            let corners = corners.map(|(x, y)| Point2::new(x, y));
            let sides = (0..4).map(|i| Line::new(corners[i], corners[(i + 1) % 4]).into());
            let path = Path2::new(sides.collect(), 0.0).unwrap();
            let region = Region2::from_loops(&[path], FillRule::NonZero, &tolerance);
            region.unwrap().region
        };
        let block = |x: f64, width: f64, height: f64| {
            Solid::extrusion(&rectangle(x, width), height, &tolerance).unwrap()
        };
        let found = |solid: &Solid, x: f64, width: f64| uneven(solid, &rectangle(x, width));
        let whole = block(0.0, 30.0, 3.0);
        assert_eq!(found(&whole, 0.0, 30.0), None);
        // The corners of this step are all on the outline of the section at half height.
        let step = block(0.0, 20.0, 3.0).union(&block(0.0, 30.0, 2.0), &tolerance);
        let place = found(&step.unwrap(), 0.0, 30.0).unwrap();
        assert!((place.max().x - 30.0).abs() < 1e-6 && (place.min().x - 20.0).abs() < 1e-6);
        let step = block(0.0, 20.0, 3.0).union(&block(0.0, 30.0, 1.0), &tolerance);
        assert!(found(&step.unwrap(), 0.0, 20.0).is_some());
        // A step that is thinner than a cut does not matter.
        let step = block(0.0, 30.0, 3.0).union(&block(0.0, 30.05, 1.0), &tolerance);
        assert_eq!(found(&step.unwrap(), 0.0, 30.0), None);
    }

    #[test]
    fn lines_alone_can_be_seen() {
        let file = br#"<svg xmlns="http://www.w3.org/2000/svg" width="60mm" height="40mm" viewBox="0 0 60 40">
            <path fill="none" stroke="black" d="M 0 0 L 50 0 L 50 30"/></svg>"#;
        let object = read_drawing("line.svg", file, &Tolerance::default()).unwrap();
        assert!((object.solid.volume() - 80.0 * 0.2 * THICKNESS).abs() < 1.0);
    }
}

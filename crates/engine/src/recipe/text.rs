//! Letters as areas.

use slicerin_kernel::{
    Affine2, Bezier, Curve2, FillRule, Join, Line, Path2, Point2, Region2, Tolerance, Vec2,
};
use ttf_parser::{Face, OutlineBuilder};

use super::FontName;
use super::build::Made;
use crate::error::RecipeError;

const MOST_LETTERS: usize = 500;
/// Distance between lines, compared with the height of the capital letters.
const LINE_SPACING: f64 = 1.7;

/// Collects the outline of a letter.
struct Pen {
    /// Where the origin of the letter is, in units of the font.
    origin: Vec2,
    scale: f64,
    start: Point2,
    place: Point2,
    curves: Vec<Curve2>,
    loops: Vec<Path2>,
}

impl Pen {
    fn at(&self, x: f32, y: f32) -> Point2 {
        let offset = Vec2::new(f64::from(x), f64::from(y));
        Point2::ORIGIN + (self.origin + offset) * self.scale
    }

    fn add(&mut self, curve: Curve2, end: Point2) {
        if end != self.place {
            self.curves.push(curve);
        }
        self.place = end;
    }
}

impl OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.start = self.at(x, y);
        self.place = self.start;
    }

    fn line_to(&mut self, x: f32, y: f32) {
        let end = self.at(x, y);
        self.add(Line::new(self.place, end).into(), end);
    }

    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let end = self.at(x, y);
        let curve = Bezier::from_quadratic([self.place, self.at(x1, y1), end]);
        self.add(curve.into(), end);
    }

    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let end = self.at(x, y);
        let curve = Bezier::new([self.place, self.at(x1, y1), self.at(x2, y2), end]);
        self.add(curve.into(), end);
    }

    fn close(&mut self) {
        self.add(Line::new(self.place, self.start).into(), self.start);
        let curves = std::mem::take(&mut self.curves);
        self.loops.extend(Path2::new(curves, 0.0));
    }
}

/// The area of a text, with its middle at the origin. Each line is centred.
pub(super) fn region(
    text: &str,
    height: f64,
    bolder: f64,
    font: FontName,
    tolerance: &Tolerance,
) -> Made<Region2> {
    if text.chars().count() > MOST_LETTERS {
        return Err(RecipeError::TooLarge);
    }
    let data = match font {
        FontName::Sans => epaint_default_fonts::UBUNTU_LIGHT,
        FontName::Mono => epaint_default_fonts::HACK_REGULAR,
    };
    // Both fonts are part of the program.
    let face = Face::parse(data, 0).map_err(|_| RecipeError::NoArea)?;
    let units = f64::from(face.units_per_em());
    let capitals = face.capital_height().map_or(0.7 * units, f64::from);
    let mut pen = Pen {
        origin: Vec2::ZERO,
        scale: height / capitals,
        start: Point2::ORIGIN,
        place: Point2::ORIGIN,
        curves: Vec::new(),
        loops: Vec::new(),
    };
    for (row, line) in text.lines().enumerate() {
        let mut width = 0.0;
        let mut glyphs = Vec::new();
        for letter in line.chars() {
            let glyph = face.glyph_index(letter);
            let glyph = glyph.ok_or(RecipeError::NoLetter { letter })?;
            glyphs.push((glyph, width));
            width += f64::from(face.glyph_hor_advance(glyph).unwrap_or(0));
        }
        for (glyph, start) in glyphs {
            let down = row as f64 * LINE_SPACING * capitals;
            pen.origin = Vec2::new(start - width / 2.0, -down);
            // A space has no outline.
            let _ = face.outline_glyph(glyph, &mut pen);
        }
    }
    let region = Region2::from_loops(&pen.loops, FillRule::NonZero, tolerance);
    let mut region = region.map_err(|_| RecipeError::NoArea)?.region;
    if bolder != 0.0 {
        let thicker = region.offset(bolder, Join::Round, tolerance);
        region = thicker.map_err(|_| RecipeError::NoArea)?.region;
    }
    let bounds = region.bounds(tolerance.fit).ok_or(RecipeError::NoArea)?;
    let middle = Affine2::translation(Point2::ORIGIN - bounds.center());
    region.transformed(&middle).ok_or(RecipeError::NoArea)
}

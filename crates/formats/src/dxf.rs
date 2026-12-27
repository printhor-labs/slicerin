//! Drawings in DXF, as text.
//!
//! Lines, arcs, bulges and splines stay what they are. Many programs write each side of a figure
//! alone, so lines whose ends meet are connected.
//!
//! # References
//!
//! - [AutoCAD DXF](https://en.wikipedia.org/wiki/AutoCAD_DXF)
//! - [Library of Congress: DXF, ASCII](https://www.loc.gov/preservation/digital/formats/fdd/fdd000446.shtml)

use std::collections::{HashMap, HashSet};
use std::f64::consts::TAU;

use slicerin_kernel::{Affine2, Arc2, Curve2, Line, Nurbs, Path2, Point2, Rotation2, Vec2};
use thiserror::Error;

use crate::drawing::{Drawing, FAR, Figure, FillRule, MOST_CURVES, Pen, chained};

/// How deep blocks may be inside others.
const MOST_NESTED: usize = 16;

/// The highest degree of a spline.
const MOST_DEGREE: usize = 10;

/// Why a DXF file cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum DxfError {
    /// It has no sections.
    #[error("it is not a DXF file")]
    NotDxf,
    /// It is not text.
    #[error("it is a binary DXF; save it as text (ASCII) instead")]
    Binary,
    /// A line is not what it should be.
    #[error("line {line} cannot be understood")]
    Line {
        /// Number of the line, counted from one.
        line: usize,
    },
    /// An element is not possible.
    #[error("the element {kind} that ends before line {line} is not valid")]
    Entity {
        /// Its kind.
        kind: String,
        /// The line where the next element starts, counted from one.
        line: usize,
    },
    /// There is more in it than a drawing needs.
    #[error("it has more blocks inside others, or more curves, than are allowed")]
    TooLarge,
    /// Its coordinates are too large.
    #[error("its coordinates are too large")]
    TooFar,
}

/// Whether a file seems to be a DXF.
pub fn is_dxf(bytes: &[u8]) -> bool {
    let start = String::from_utf8_lossy(&bytes[..bytes.len().min(4096)]);
    if start.starts_with("AutoCAD Binary DXF") {
        return true;
    }
    let mut lines = start.trim_start_matches('\u{feff}').lines().map(str::trim);
    loop {
        match (lines.next(), lines.next()) {
            (Some("999"), Some(_)) => {}
            (Some("0"), Some("SECTION")) => return true,
            _ => return false,
        }
    }
}

/// An element: its kind and its values, each with a number that says what it is.
#[derive(Debug, Default)]
struct Entity<'a> {
    kind: &'a str,
    values: Vec<(i32, &'a str)>,
    /// The line after it.
    line: usize,
}

/// Lines that are used in several places.
#[derive(Debug, Default)]
struct Block<'a> {
    base: Vec2,
    entities: Vec<Entity<'a>>,
}

#[derive(Debug, Default)]
struct File<'a> {
    unit: f64,
    hidden_layers: HashSet<&'a str>,
    blocks: HashMap<&'a str, Block<'a>>,
    entities: Vec<Entity<'a>>,
}

/// Reads the lines of a drawing. Without a unit in the file, it is the millimetre.
///
/// All lines are one figure, in which a closed line inside another is a hole. Layers that are off are
/// left out, and so are texts, dimensions and hatches; [`Drawing::ignored`] names them.
///
/// # References
///
/// - [AutoCAD DXF](https://en.wikipedia.org/wiki/AutoCAD_DXF#File_structure)
pub fn read(bytes: &[u8]) -> Result<Drawing, DxfError> {
    if bytes.starts_with(b"AutoCAD Binary DXF") {
        return Err(DxfError::Binary);
    }
    if !is_dxf(bytes) {
        return Err(DxfError::NotDxf);
    }
    let text = String::from_utf8_lossy(bytes);
    let file = sections(text.trim_start_matches('\u{feff}'))?;
    let mut lines = Lines {
        file: &file,
        drawing: Drawing::default(),
        paths: Vec::new(),
        left: MOST_CURVES,
    };
    let size = Vec2::new(file.unit, file.unit);
    lines.add(&file.entities, &Affine2::scale(size), 0)?;
    let Lines {
        mut drawing, paths, ..
    } = lines;
    let is_near = |path: &Path2| {
        let ends = [path.start(), path.end()];
        ends.iter()
            .all(|end| end.x.abs() <= FAR && end.y.abs() <= FAR)
    };
    if !paths.iter().all(is_near) {
        return Err(DxfError::TooFar);
    }
    let paths = chained(paths);
    if !paths.is_empty() {
        drawing.figures.push(Figure {
            paths,
            is_filled: false,
            rule: FillRule::EvenOdd,
        });
    }
    if drawing.is_sound() {
        Ok(drawing)
    } else {
        Err(DxfError::TooFar)
    }
}

/// Divides the file into its elements.
fn sections(text: &str) -> Result<File<'_>, DxfError> {
    let mut file = File {
        unit: 1.0,
        ..File::default()
    };
    let mut section = "";
    let mut block = None;
    let mut entity = Entity::default();
    let mut lines = text.lines().enumerate();
    while let Some((index, code)) = lines.next() {
        let line = index + 1;
        if code.trim().is_empty() {
            continue;
        }
        let code: i32 = code.trim().parse().map_err(|_| DxfError::Line { line })?;
        let Some((_, value)) = lines.next() else {
            break;
        };
        let value = value.trim();
        if code != 0 {
            entity.values.push((code, value));
            continue;
        }
        entity.line = line;
        let next = Entity {
            kind: value,
            ..Entity::default()
        };
        let done = std::mem::replace(&mut entity, next);
        match (section, done.kind) {
            (_, "SECTION") => {
                section = done.text(2).unwrap_or_default();
                if section == "HEADER" {
                    file.unit = unit(&done);
                }
            }
            ("TABLES", "LAYER") => {
                let is_off = done.number(62, 7.0)? < 0.0 || done.flags(70)? & 1 != 0;
                if is_off && let Some(name) = done.text(2) {
                    file.hidden_layers.insert(name);
                }
            }
            ("BLOCKS", "BLOCK") => {
                let name = done.text(2).unwrap_or_default();
                let base = done.point(10)? - Point2::ORIGIN;
                let entities = Vec::new();
                file.blocks.insert(name, Block { base, entities });
                block = Some(name);
            }
            ("BLOCKS", "ENDBLK") => block = None,
            ("BLOCKS", _) => {
                if let Some(block) = block.and_then(|name| file.blocks.get_mut(name)) {
                    block.entities.push(done);
                }
            }
            ("ENTITIES", kind) if kind != "ENDSEC" => file.entities.push(done),
            _ => {}
        }
        if value == "ENDSEC" {
            section = match section {
                // The element before the end was handled above.
                "HEADER" | "TABLES" | "BLOCKS" | "ENTITIES" => "",
                other => other,
            };
        }
    }
    // A file may end without saying so.
    if section == "ENTITIES" && !["SECTION", "ENDSEC", "EOF"].contains(&entity.kind) {
        entity.line = text.lines().count();
        file.entities.push(entity);
    }
    Ok(file)
}

/// The size of the unit, in mm.
fn unit(header: &Entity) -> f64 {
    let mut values = header.values.iter();
    values.find(|(code, name)| *code == 9 && *name == "$INSUNITS");
    match values.next().map(|(_, value)| *value) {
        Some("1") => 25.4,
        Some("2") => 304.8,
        Some("5") => 10.0,
        Some("6") => 1000.0,
        Some("8") => 25.4e-6,
        Some("9") => 25.4e-3,
        Some("10") => 914.4,
        Some("13") => 1e-3,
        Some("14") => 100.0,
        _ => 1.0,
    }
}

impl<'a> Entity<'a> {
    fn text(&self, code: i32) -> Option<&'a str> {
        let mut values = self.values.iter();
        values.find(|value| value.0 == code).map(|value| value.1)
    }

    fn wrong(&self) -> DxfError {
        DxfError::Entity {
            kind: self.kind.to_owned(),
            line: self.line,
        }
    }

    fn parsed(&self, text: &str) -> Result<f64, DxfError> {
        let number = text.parse().ok().filter(|number: &f64| number.is_finite());
        number.ok_or_else(|| self.wrong())
    }

    fn number(&self, code: i32, default: f64) -> Result<f64, DxfError> {
        self.text(code)
            .map_or(Ok(default), |text| self.parsed(text))
    }

    fn numbers(&self, code: i32) -> Result<Vec<f64>, DxfError> {
        let values = self.values.iter().filter(|value| value.0 == code);
        values.map(|value| self.parsed(value.1)).collect()
    }

    fn flags(&self, code: i32) -> Result<i64, DxfError> {
        Ok(self.number(code, 0.0)? as i64)
    }

    fn point(&self, code: i32) -> Result<Point2, DxfError> {
        Ok(Point2::new(
            self.number(code, 0.0)?,
            self.number(code + 10, 0.0)?,
        ))
    }

    /// Whether it is drawn from below, which mirrors it.
    fn is_mirrored(&self) -> Result<bool, DxfError> {
        Ok(self.number(230, 1.0)? < 0.0)
    }

    /// The corners of a polyline: each point and the bulge after it.
    fn corners(&self) -> Result<Vec<(Point2, f64)>, DxfError> {
        let mut corners: Vec<(Point2, f64)> = Vec::new();
        for (code, value) in &self.values {
            if *code == 10 {
                corners.push((Point2::new(self.parsed(value)?, 0.0), 0.0));
            }
            if let Some((point, bulge)) = corners.last_mut() {
                match code {
                    20 => point.y = self.parsed(value)?,
                    42 => *bulge = self.parsed(value)?,
                    _ => {}
                }
            }
        }
        Ok(corners)
    }
}

/// The lines found so far.
struct Lines<'a> {
    file: &'a File<'a>,
    drawing: Drawing,
    paths: Vec<Path2>,
    /// How many more elements and curves are allowed.
    left: usize,
}

impl Lines<'_> {
    fn count(&mut self, number: usize) -> Result<(), DxfError> {
        self.left = self.left.checked_sub(number).ok_or(DxfError::TooLarge)?;
        Ok(())
    }

    fn add(
        &mut self,
        entities: &[Entity],
        transform: &Affine2,
        depth: usize,
    ) -> Result<(), DxfError> {
        if depth > MOST_NESTED {
            return Err(DxfError::TooLarge);
        }
        let mut entities = entities.iter();
        while let Some(entity) = entities.next() {
            self.count(1)?;
            let layer = entity.text(8).unwrap_or_default();
            let is_hidden = self.file.hidden_layers.contains(layer)
                || entity.flags(60)? == 1
                || entity.flags(67)? == 1;
            let mirror = Vec2::new(if entity.is_mirrored()? { -1.0 } else { 1.0 }, 1.0);
            let placed = *transform * Affine2::scale(mirror);
            let mut pen = Pen::default();
            match entity.kind {
                "POLYLINE" => {
                    let mut corners = Vec::new();
                    for part in entities.by_ref() {
                        self.count(1)?;
                        if part.kind != "VERTEX" {
                            break;
                        }
                        // Not the frame of a spline.
                        if part.flags(70)? & 16 == 0 {
                            corners.push((part.point(10)?, part.number(42, 0.0)?));
                        }
                    }
                    let flags = entity.flags(70)?;
                    if flags & (16 | 64) != 0 {
                        self.drawing.ignore("mesh");
                        continue;
                    }
                    polyline(&mut pen, &corners, flags & 1 != 0);
                }
                "LWPOLYLINE" => {
                    let is_closed = entity.flags(70)? & 1 != 0;
                    polyline(&mut pen, &entity.corners()?, is_closed);
                }
                "LINE" => {
                    // Its points are never mirrored.
                    let line = Line::new(entity.point(10)?, entity.point(11)?);
                    if !is_hidden && line.start != line.end {
                        self.keep(Curve2::from(line).transformed(transform));
                    }
                    continue;
                }
                "ARC" | "CIRCLE" => {
                    let radius = entity.number(40, 0.0)?;
                    let from = entity.number(50, 0.0)?.to_radians();
                    let to = entity.number(51, 360.0)?.to_radians();
                    let sweep = if entity.kind == "ARC" {
                        turn(from, to)
                    } else {
                        TAU
                    };
                    let arc = Arc2::new(entity.point(10)?, radius, from, sweep);
                    let arc = arc.ok_or_else(|| entity.wrong())?;
                    if !is_hidden {
                        self.keep(Curve2::from(arc).transformed(&placed));
                    }
                    continue;
                }
                "ELLIPSE" => {
                    let curve = ellipse(entity)?.ok_or_else(|| entity.wrong())?;
                    if !is_hidden {
                        self.keep(curve.transformed(transform));
                    }
                    continue;
                }
                "SPLINE" => {
                    let points = entity.numbers(10)?.len();
                    if points == 0 {
                        self.drawing.ignore("spline without control points");
                        continue;
                    }
                    self.count(points)?;
                    let curve = spline(entity)?.ok_or_else(|| entity.wrong())?;
                    if !is_hidden {
                        self.keep(curve.transformed(transform));
                    }
                    continue;
                }
                "INSERT" if !is_hidden => {
                    self.insert(entity, &placed, depth)?;
                    continue;
                }
                "INSERT" | "ATTRIB" | "SEQEND" | "POINT" | "VIEWPORT" => continue,
                other => {
                    if !is_hidden {
                        self.drawing.ignore(&other.to_ascii_lowercase());
                    }
                    continue;
                }
            }
            if !is_hidden {
                let paths = pen.finish(&placed);
                self.count(paths.iter().map(|path| path.curves().len()).sum())?;
                self.paths.extend(paths);
            }
        }
        Ok(())
    }

    fn keep(&mut self, curve: Curve2) {
        self.paths.extend(Path2::new(vec![curve], 0.0));
    }

    /// Adds the lines of a block, perhaps in rows and columns.
    fn insert(
        &mut self,
        entity: &Entity,
        transform: &Affine2,
        depth: usize,
    ) -> Result<(), DxfError> {
        let file = self.file;
        let Some(block) = entity.text(2).and_then(|name| file.blocks.get(name)) else {
            return Err(entity.wrong());
        };
        let turn = Rotation2::from_angle(entity.number(50, 0.0)?.to_radians());
        let size = Vec2::new(entity.number(41, 1.0)?, entity.number(42, 1.0)?);
        let columns = entity.flags(70)?.max(1);
        let rows = entity.flags(71)?.max(1);
        let step = Vec2::new(entity.number(44, 0.0)?, entity.number(45, 0.0)?);
        for row in 0..rows {
            for column in 0..columns {
                self.count(1)?;
                let offset = Vec2::new(step.x * column as f64, step.y * row as f64);
                let place = Affine2::translation(entity.point(10)? - Point2::ORIGIN)
                    * Affine2::rotation(turn)
                    * Affine2::translation(offset)
                    * Affine2::scale(size)
                    * Affine2::translation(-block.base);
                self.add(&block.entities, &(*transform * place), depth + 1)?;
            }
        }
        Ok(())
    }
}

/// From one angle to another, counter-clockwise. A full turn if they are the same.
fn turn(from: f64, to: f64) -> f64 {
    let sweep = (to - from).rem_euclid(TAU);
    if sweep == 0.0 { TAU } else { sweep }
}

/// Straight sides and arcs. The bulge of an arc is the tangent of a quarter of its angle.
///
/// # References
///
/// - [Circular segment](https://en.wikipedia.org/wiki/Circular_segment)
/// - [Tangent half-angle formula](https://en.wikipedia.org/wiki/Tangent_half-angle_formula)
fn polyline(pen: &mut Pen, corners: &[(Point2, f64)], is_closed: bool) {
    let Some(&(start, _)) = corners.first() else {
        return;
    };
    pen.move_to(start);
    let ends = corners.iter().skip(1).map(|corner| corner.0);
    let ends = ends.chain(is_closed.then_some(start));
    for (&(from, bulge), to) in corners.iter().zip(ends) {
        let chord = to - from;
        let arc = (bulge != 0.0 && from != to).then(|| {
            let away = chord.perpendicular() * ((1.0 - bulge * bulge) / (4.0 * bulge));
            let radius = from - (from.midpoint(to) + away);
            let sweep = 4.0 * libm::atan(bulge);
            Arc2::new(from - radius, radius.norm(), radius.angle(), sweep)
        });
        match arc.flatten() {
            Some(arc) => pen.follow(arc.into(), to),
            None => pen.line_to(to),
        }
    }
}

/// An ellipse or a part of one: a circle of radius 1 whose axes were moved.
///
/// # References
///
/// - [Ellipse](https://en.wikipedia.org/wiki/Ellipse#Standard_parametric_representation)
fn ellipse(entity: &Entity) -> Result<Option<Curve2>, DxfError> {
    let axis = entity.point(11)? - Point2::ORIGIN;
    let mut ratio = entity.number(40, 1.0)?;
    if axis.norm() == 0.0 || ratio == 0.0 {
        return Ok(None);
    }
    if entity.is_mirrored()? {
        ratio = -ratio;
    }
    let from = entity.number(41, 0.0)?;
    let sweep = turn(from, entity.number(42, TAU)?);
    // A full turn that was rounded.
    let sweep = if sweep < 1e-9 { TAU } else { sweep };
    let place = Affine2 {
        x_axis: axis,
        y_axis: axis.perpendicular() * ratio,
        translation: entity.point(10)? - Point2::ORIGIN,
    };
    let arc = Arc2::new(Point2::ORIGIN, 1.0, from, sweep);
    Ok(arc.map(|arc| Curve2::from(arc).transformed(&place)))
}

/// A NURBS from its control points.
fn spline(entity: &Entity) -> Result<Option<Curve2>, DxfError> {
    let degree = entity.flags(71)?;
    if !(1..=MOST_DEGREE as i64).contains(&degree) {
        return Ok(None);
    }
    let degree = degree as usize;
    let (xs, ys) = (entity.numbers(10)?, entity.numbers(20)?);
    let mut weights = entity.numbers(41)?;
    if weights.is_empty() {
        weights = vec![1.0; xs.len()];
    }
    let mut knots = entity.numbers(40)?;
    let is_possible = xs.len() > degree
        && ys.len() == xs.len()
        && weights.len() == xs.len()
        && weights.iter().all(|weight| *weight > 0.0)
        && knots.len() == xs.len() + degree + 1
        && knots.is_sorted();
    if !is_possible {
        return Ok(None);
    }
    let points = xs.iter().zip(&ys).zip(&weights);
    let mut points: Vec<[f64; 3]> = points.map(|((x, y), w)| [x * w, y * w, *w]).collect();
    // Both ends, the second one backwards.
    for _ in 0..2 {
        if clamp_start(degree, &mut knots, &mut points).is_none() {
            return Ok(None);
        }
        points.reverse();
        knots.reverse();
        knots.iter_mut().for_each(|knot| *knot = -*knot);
    }
    let places = points.iter().map(|[x, y, w]| Point2::new(x / w, y / w));
    let weights = points.iter().map(|point| point[2]).collect();
    let nurbs = Nurbs::new(degree, knots, places.collect(), weights);
    Ok(nurbs.ok().map(Curve2::from))
}

/// Makes a B-spline start at its first control point, without changing the curve: the knot where it
/// starts is inserted until it is there often enough, and what is before it is removed. The points are
/// homogeneous.
///
/// # References
///
/// - W. Boehm (1980), *Inserting new knots into B-spline curves*,
///   [doi:10.1016/0010-4485(80)90154-2](https://doi.org/10.1016/0010-4485(80)90154-2)
/// - [B-spline](https://en.wikipedia.org/wiki/B-spline)
fn clamp_start(degree: usize, knots: &mut Vec<f64>, points: &mut Vec<[f64; 3]>) -> Option<()> {
    let start = knots[degree];
    loop {
        // The last knot at the start. There must be another one after it.
        let last = knots.iter().rposition(|knot| *knot <= start)?;
        if last >= points.len() {
            return None;
        }
        let repeated = knots.iter().filter(|knot| **knot == start).count();
        if repeated >= degree {
            points.drain(..last - degree);
            knots.drain(..=last - degree);
            knots.insert(0, start);
            return Some(());
        }
        let mixed = (last - degree + 1..=last).map(|index| {
            let share = (start - knots[index]) / (knots[index + degree] - knots[index]);
            let (before, after) = (points[index - 1], points[index]);
            std::array::from_fn(|axis| before[axis] + (after[axis] - before[axis]) * share)
        });
        let mixed: Vec<[f64; 3]> = mixed.collect();
        points.splice(last - degree + 1..last, mixed);
        knots.insert(last + 1, start);
    }
}

#[cfg(test)]
mod tests {
    use std::f64::consts::PI;

    use proptest::prelude::*;
    use slicerin_kernel::{Curve, Region2, Tolerance};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::drawing::is_closed;

    /// Writes pairs that are separated by spaces, one value on each line.
    fn dxf(sections: &[(&str, &str)]) -> String {
        let mut text = String::new();
        for (name, content) in sections {
            text += &format!("0\nSECTION\n2\n{name}\n");
            for word in content.split_whitespace() {
                text += word;
                text.push('\n');
            }
            text += "0\nENDSEC\n";
        }
        text + "0\nEOF\n"
    }

    fn entities(content: &str) -> Drawing {
        read(dxf(&[("ENTITIES", content)]).as_bytes()).unwrap()
    }

    fn area(drawing: &Drawing) -> f64 {
        let figure = &drawing.figures[0];
        let region = Region2::from_loops(&figure.paths, figure.rule, &Tolerance::default());
        region.unwrap().region.area(1e-6)
    }

    #[test]
    fn separate_sides_become_a_plate_with_a_hole() {
        let drawing = entities(
            "0 LINE 10 0 20 0 11 20 21 0  0 LINE 10 20 20 10 11 0 21 10
             0 ARC 10 20 20 5 40 5 50 270 51 90  0 LINE 10 0 20 10 11 0 21 0
             0 CIRCLE 10 5 20 5 40 2",
        );
        let paths = &drawing.figures[0].paths;
        assert_eq!(paths.len(), 2);
        assert!(paths.iter().all(is_closed));
        let expected = 200.0 + 12.5 * PI - 4.0 * PI;
        assert!((area(&drawing) - expected).abs() < 1e-4);
        let arcs = paths.iter().flat_map(Path2::curves);
        assert_eq!(
            arcs.filter(|curve| matches!(curve, Curve2::Arc(_))).count(),
            2
        );
    }

    #[test]
    fn bulges_are_arcs() {
        // A slot, and the same one drawn from below, which is on the other side.
        let slot = "0 LWPOLYLINE 90 4 70 1 10 0 20 0 10 10 20 0 42 1 10 10 20 4 10 0 20 4 42 1";
        for (extra, middle) in [("", 5.0), (" 230 -1", -5.0)] {
            let drawing = entities(&format!("{slot}{extra}"));
            assert!((area(&drawing) - (40.0 + 4.0 * PI)).abs() < 1e-4);
            assert!((drawing.bounds(1e-6).unwrap().center().x - middle).abs() < 1e-5);
        }
        let old = entities(
            "0 POLYLINE 70 0 0 VERTEX 10 0 20 0 42 -0.4142135623730951 0 VERTEX 10 1 20 1 0 SEQEND",
        );
        let Curve2::Arc(arc) = &old.figures[0].paths[0].curves()[0] else {
            panic!("not an arc")
        };
        assert!((arc.radius() - 1.0).abs() < 1e-9 && (arc.sweep() + PI / 2.0).abs() < 1e-9);
        assert!((arc.point(1.0) - Point2::new(1.0, 1.0)).norm() < 1e-9);
    }

    #[test]
    fn ellipses_and_splines_are_exact() {
        let drawing = entities("0 ELLIPSE 10 1 20 2 11 0 21 4 40 0.5 41 0 42 6.283185307179586");
        assert!((area(&drawing) - 8.0 * PI).abs() < 1e-4);
        // A periodic quadratic B-spline of a square: each piece is a parabola.
        let knots: String = (0..9).map(|knot| format!("40 {knot} ")).collect();
        let points = "10 0 20 0 10 2 20 0 10 2 20 2 10 0 20 2 10 0 20 0 10 2 20 0";
        let drawing = entities(&format!("0 SPLINE 70 1 71 2 {knots} {points}"));
        let path = &drawing.figures[0].paths[0];
        assert!(is_closed(path));
        assert!((path.start() - Point2::new(1.0, 0.0)).norm() < 1e-12);
        // Each parabola cuts a third of half a unit square off its corner.
        assert!(
            (area(&drawing) - (4.0 - 4.0 / 6.0)).abs() < 1e-4,
            "{}",
            area(&drawing)
        );
    }

    #[test]
    fn blocks_units_and_layers_count() {
        let text = dxf(&[
            ("HEADER", "9 $ACADVER 1 AC1015 9 $INSUNITS 70 1"),
            (
                "TABLES",
                "0 TABLE 2 LAYER 0 LAYER 2 off 70 0 62 -7 0 ENDTAB",
            ),
            (
                "BLOCKS",
                "0 BLOCK 2 hole 10 1 20 1 0 CIRCLE 10 1 20 1 40 0.5 0 ENDBLK",
            ),
            (
                "ENTITIES",
                "0 INSERT 2 hole 10 4 20 0 41 2 42 2 50 90 70 2 44 3
                 0 LINE 8 off 10 0 20 0 11 900 21 0 0 TEXT 1 Hello",
            ),
        ]);
        let drawing = read(text.as_bytes()).unwrap();
        let bounds = drawing.bounds(1e-6).unwrap();
        // Two circles of radius 1 inch, the second one 3 inches above the first.
        let expected = [3.0, -1.0, 5.0, 4.0].map(|inches| inches * 25.4);
        let found = [
            bounds.min().x,
            bounds.min().y,
            bounds.max().x,
            bounds.max().y,
        ];
        for (found, expected) in found.iter().zip(expected) {
            assert!((found - expected).abs() < 1e-4, "{found} {expected}");
        }
        assert_eq!(drawing.ignored, ["text"]);
    }

    #[test]
    fn wrong_files_are_explained() {
        for (text, expected) in [
            ("hello".to_owned(), "not a DXF"),
            ("AutoCAD Binary DXF\r\n".to_owned(), "binary"),
            (dxf(&[("ENTITIES", "0 LINE x 3")]), "line 7 "),
            (dxf(&[("ENTITIES", "0 CIRCLE 40 -1")]), "element CIRCLE"),
            (dxf(&[("ENTITIES", "0 INSERT 2 none")]), "element INSERT"),
            (dxf(&[("ENTITIES", "0 LINE 11 1e300")]), "too large"),
            (
                dxf(&[
                    ("BLOCKS", "0 BLOCK 2 a 0 INSERT 2 a 0 INSERT 2 a 0 ENDBLK"),
                    ("ENTITIES", "0 INSERT 2 a"),
                ]),
                "blocks inside",
            ),
        ] {
            let error = read(text.as_bytes()).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
    }

    proptest! {
        #[test]
        fn damaged_files_never_panic(
            changes in proptest::collection::vec((0.0..1.0_f64, any::<u8>()), 1..8),
        ) {
            let mut bytes = dxf(&[
                ("BLOCKS", "0 BLOCK 2 a 0 LINE 11 5 0 ENDBLK"),
                ("ENTITIES", "0 INSERT 2 a 70 3 0 SPLINE 71 2 40 0 40 1 40 2 40 3 40 4 40 5 40 6
                  10 0 20 0 10 2 20 0 10 2 20 2 10 3 20 3 0 LWPOLYLINE 70 1 10 1 20 2 42 1 10 3 20 4
                  0 ELLIPSE 11 3 40 0.5 41 1 42 2 0 ARC 40 2 50 3 51 4"),
            ]).into_bytes();
            for (place, byte) in changes {
                let index = (place * bytes.len() as f64) as usize;
                bytes[index] = byte;
            }
            let _ = read(&bytes);
        }
    }
}

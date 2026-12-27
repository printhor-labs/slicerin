//! Drawings in SVG.
//!
//! Lines, arcs and Bézier curves stay what they are, also when they are turned, scaled or mirrored.
//! Quadratic curves become cubic ones, and arcs of ellipses NURBS, without any error.
//!
//! # References
//!
//! - [SVG](https://en.wikipedia.org/wiki/SVG)
//! - [Scalable Vector Graphics (SVG) 2](https://www.w3.org/TR/SVG2/)

use std::borrow::Cow;
use std::collections::HashMap;
use std::f64::consts::{PI, TAU};

use quick_xml::Reader;
use quick_xml::escape::unescape;
use quick_xml::events::{BytesStart, Event};
use slicerin_kernel::{Affine2, Arc2, Bezier, Curve2, Point2, Rotation2, Vec2};
use thiserror::Error;

use crate::drawing::{Drawing, Figure, FillRule, MOST_CURVES, MOST_DEPTH, Pen};

/// Size of a pixel, in mm: there are 96 in an inch.
const PIXEL: f64 = 25.4 / 96.0;

/// Why an SVG file cannot be used.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum SvgError {
    /// It is not XML, or has no element `svg`.
    #[error("it is not an SVG file")]
    NotSvg,
    /// Its text is damaged.
    #[error("it is damaged: {0}")]
    Damaged(String),
    /// A number or command cannot be understood.
    #[error("the {attribute} of an element {element} cannot be understood")]
    Attribute {
        /// Name of the element.
        element: String,
        /// Name of the attribute.
        attribute: &'static str,
    },
    /// There is more in it than a drawing needs.
    #[error("it has more elements inside others, or more curves, than are allowed")]
    TooLarge,
}

/// Whether a file seems to be an SVG.
pub fn is_svg(bytes: &[u8]) -> bool {
    let start = &bytes[..bytes.len().min(4096)];
    start.windows(4).any(|text| text == b"<svg")
}

/// What an element gives to those inside it.
#[derive(Debug, Clone, Copy)]
struct Style {
    transform: Affine2,
    is_filled: bool,
    has_stroke: bool,
    is_visible: bool,
    rule: FillRule,
}

/// Reads the lines of a drawing.
///
/// The size of the file in real units counts, and without one a pixel is 1/96 of an inch. What is not
/// visible is left out, and so are texts, pictures and copies; [`Drawing::ignored`] names them.
///
/// # References
///
/// - [SVG 2: Paths](https://www.w3.org/TR/SVG2/paths.html)
/// - [SVG 2: Coordinate systems and units](https://www.w3.org/TR/SVG2/coords.html)
pub fn read(bytes: &[u8]) -> Result<Drawing, SvgError> {
    let text = String::from_utf8_lossy(bytes);
    let mut reader = Reader::from_str(&text);
    let mut drawing = Drawing::default();
    let mut classes = HashMap::new();
    let mut styles: Vec<Style> = Vec::new();
    let mut is_sheet = false;
    let mut count = 0;
    loop {
        let damaged = |error: quick_xml::Error| SvgError::Damaged(error.to_string());
        let event = reader.read_event().map_err(damaged)?;
        let (start, is_empty) = match event {
            Event::Start(start) => (start, false),
            Event::Empty(start) => (start, true),
            Event::End(end) => {
                is_sheet &= end.local_name().as_ref() != "style";
                styles.pop();
                continue;
            }
            Event::Text(text) if is_sheet => {
                read_classes(&text, &mut classes);
                continue;
            }
            Event::CData(text) if is_sheet => {
                read_classes(&text, &mut classes);
                continue;
            }
            Event::Eof => break,
            _ => continue,
        };
        let element = Element::new(&start)?;
        let style = match styles.last() {
            Some(outer) => element.style(outer, &classes)?,
            None if element.name == "svg" => {
                let page = Style {
                    transform: element.page()?,
                    is_filled: true,
                    has_stroke: false,
                    is_visible: true,
                    rule: FillRule::NonZero,
                };
                element.style(&page, &classes)?
            }
            None => return Err(SvgError::NotSvg),
        };
        if style.is_visible {
            let paths = element.paths(&style.transform)?;
            count += paths.iter().map(|path| path.curves().len()).sum::<usize>();
            if count > MOST_CURVES {
                return Err(SvgError::TooLarge);
            }
            if !paths.is_empty() && (style.is_filled || style.has_stroke) {
                drawing.figures.push(Figure {
                    paths,
                    is_filled: style.is_filled,
                    rule: style.rule,
                });
            }
            if ["text", "image", "use", "foreignObject"].contains(&&*element.name) {
                drawing.ignore(&element.name);
            }
        }
        if !is_empty {
            is_sheet = element.name == "style";
            styles.push(style);
            if styles.len() > MOST_DEPTH {
                return Err(SvgError::TooLarge);
            }
        }
    }
    if drawing.is_sound() {
        Ok(drawing)
    } else {
        Err(SvgError::Damaged("it is too large".to_owned()))
    }
}

/// Keeps the declarations of simple rules for classes, `.name { … }`, as drawing programs write them.
fn read_classes(text: &str, classes: &mut HashMap<String, String>) {
    for rule in text.split('}') {
        let Some((names, declarations)) = rule.split_once('{') else {
            continue;
        };
        for name in names.split(',') {
            if let Some(name) = name.trim().strip_prefix('.') {
                let known = classes.entry(name.to_owned()).or_default();
                known.push_str(declarations);
                known.push(';');
            }
        }
    }
}

/// An element with its attributes.
struct Element {
    name: String,
    attributes: HashMap<String, String>,
}

impl Element {
    fn new(start: &BytesStart) -> Result<Self, SvgError> {
        let damaged = |error: String| SvgError::Damaged(error);
        let mut attributes = HashMap::new();
        for attribute in start.attributes().with_checks(false) {
            let attribute = attribute.map_err(|error| damaged(error.to_string()))?;
            let value: Cow<str> = attribute.value;
            let value = unescape(&value).map_err(|error| damaged(error.to_string()))?;
            // With its prefix, because `inkscape:path` is not `path`.
            attributes.insert(attribute.key.as_ref().to_owned(), value.into_owned());
        }
        Ok(Self {
            name: start.local_name().as_ref().to_owned(),
            attributes,
        })
    }

    fn wrong(&self, attribute: &'static str) -> SvgError {
        SvgError::Attribute {
            element: self.name.clone(),
            attribute,
        }
    }

    fn text(&self, name: &str) -> Option<&str> {
        self.attributes.get(name).map(String::as_str)
    }

    /// A length in units of the drawing, or zero without the attribute.
    fn length(&self, name: &'static str) -> Result<f64, SvgError> {
        let Some(text) = self.text(name) else {
            return Ok(0.0);
        };
        let length = length(text).map(|(value, unit)| value * unit.unwrap_or(1.0));
        length.ok_or_else(|| self.wrong(name))
    }

    /// From the units of the drawing to mm, with Y upwards.
    fn page(&self) -> Result<Affine2, SvgError> {
        let size = |name| {
            let size = self.text(name).and_then(length);
            size.map(|(value, unit)| value * unit.unwrap_or(1.0) * PIXEL)
                .filter(|size| *size > 0.0)
        };
        let [width, height] = [size("width"), size("height")];
        let mut scale = PIXEL;
        if let Some(view) = self.text("viewBox") {
            let view = numbers(view).ok_or_else(|| self.wrong("viewBox"))?;
            let [_, _, w, h] = view[..] else {
                return Err(self.wrong("viewBox"));
            };
            if !(w > 0.0 && h > 0.0) {
                return Err(self.wrong("viewBox"));
            }
            // Everything is visible and nothing is distorted.
            let factors = [
                width.map(|width| width / w),
                height.map(|height| height / h),
            ];
            scale = factors
                .into_iter()
                .flatten()
                .reduce(f64::min)
                .unwrap_or(PIXEL);
        }
        Ok(Affine2::scale(Vec2::new(scale, -scale)))
    }

    /// Its own style, together with what it gets from outside.
    fn style(&self, outer: &Style, classes: &HashMap<String, String>) -> Result<Style, SvgError> {
        let mut style = *outer;
        if let Some(text) = self.text("transform") {
            let own = transform(text).ok_or_else(|| self.wrong("transform"))?;
            style.transform = outer.transform * own;
        }
        // Later ones count more.
        for name in ["fill", "stroke", "fill-rule", "display", "visibility"] {
            if let Some(value) = self.text(name) {
                style.declare(name, value);
            }
        }
        let names = self.text("class").unwrap_or_default().split_whitespace();
        let sheets = names.filter_map(|name| classes.get(name).map(String::as_str));
        for declaration in sheets
            .chain(self.text("style"))
            .flat_map(|text| text.split(';'))
        {
            if let Some((name, value)) = declaration.split_once(':') {
                style.declare(name.trim(), value);
            }
        }
        // What is only there to be used elsewhere.
        const HIDDEN: [&str; 7] = [
            "defs", "clipPath", "mask", "marker", "pattern", "symbol", "metadata",
        ];
        style.is_visible &= !HIDDEN.contains(&&*self.name);
        Ok(style)
    }

    /// Its lines, in mm.
    fn paths(&self, transform: &Affine2) -> Result<Vec<slicerin_kernel::Path2>, SvgError> {
        let mut pen = Pen::default();
        match &*self.name {
            "path" => {
                let commands = self.text("d").unwrap_or_default();
                draw(commands, &mut pen).ok_or_else(|| self.wrong("d"))?;
            }
            "rect" => {
                let [x, y] = [self.length("x")?, self.length("y")?];
                let [w, h] = [self.length("width")?, self.length("height")?];
                let radius = |name: &'static str| {
                    let is_given = self.text(name).is_some_and(|text| text.trim() != "auto");
                    is_given.then(|| self.length(name)).transpose()
                };
                let (rx, ry) = (radius("rx")?, radius("ry")?);
                let rx_or = rx.or(ry).unwrap_or(0.0).clamp(0.0, (w / 2.0).max(0.0));
                let ry_or = ry.or(rx).unwrap_or(0.0).clamp(0.0, (h / 2.0).max(0.0));
                if w > 0.0 && h > 0.0 {
                    rectangle(&mut pen, [x, y, w, h], Vec2::new(rx_or, ry_or));
                }
            }
            "circle" | "ellipse" => {
                let center = Vec2::new(self.length("cx")?, self.length("cy")?);
                let size = if self.name == "circle" {
                    Vec2::new(self.length("r")?, self.length("r")?)
                } else {
                    Vec2::new(self.length("rx")?, self.length("ry")?)
                };
                if size.x > 0.0
                    && size.y > 0.0
                    && let Some(circle) = Arc2::circle(Point2::ORIGIN, 1.0)
                {
                    let place = Affine2::translation(center) * Affine2::scale(size);
                    let start = place * Point2::new(1.0, 0.0);
                    pen.move_to(start);
                    pen.follow(Curve2::from(circle).transformed(&place), start);
                }
            }
            "line" => {
                pen.move_to(Point2::new(self.length("x1")?, self.length("y1")?));
                pen.line_to(Point2::new(self.length("x2")?, self.length("y2")?));
            }
            "polyline" | "polygon" => {
                let points = numbers(self.text("points").unwrap_or_default());
                let points = points.ok_or_else(|| self.wrong("points"))?;
                for (index, [x, y]) in points.as_chunks::<2>().0.iter().enumerate() {
                    let point = Point2::new(*x, *y);
                    if index == 0 {
                        pen.move_to(point);
                    } else {
                        pen.line_to(point);
                    }
                }
                if self.name == "polygon" {
                    pen.close();
                }
            }
            _ => {}
        }
        Ok(pen.finish(transform))
    }
}

impl Style {
    fn declare(&mut self, name: &str, value: &str) {
        let value = value.trim().trim_end_matches("!important").trim_end();
        let is_seen = !["none", "transparent"].contains(&value);
        match (name, value) {
            (_, "inherit") => {}
            ("fill", _) => self.is_filled = is_seen,
            ("stroke", _) => self.has_stroke = is_seen,
            ("fill-rule", "evenodd") => self.rule = FillRule::EvenOdd,
            ("fill-rule", _) => self.rule = FillRule::NonZero,
            ("display", "none") => self.is_visible = false,
            ("visibility", _) => self.is_visible &= value == "visible",
            _ => {}
        }
    }
}

/// A rectangle whose corners are quarters of an ellipse.
fn rectangle(pen: &mut Pen, [x, y, w, h]: [f64; 4], round: Vec2) {
    let is_round = round.x > 0.0 && round.y > 0.0;
    let round = if is_round { round } else { Vec2::ZERO };
    let (right, bottom) = (x + w, y + h);
    // The middle of each corner, and where its side starts.
    let corners = [
        (Point2::new(right - round.x, y + round.y), -PI / 2.0),
        (Point2::new(right - round.x, bottom - round.y), 0.0),
        (Point2::new(x + round.x, bottom - round.y), PI / 2.0),
        (Point2::new(x + round.x, y + round.y), PI),
    ];
    pen.move_to(Point2::new(x + round.x, y));
    for (index, (middle, angle)) in corners.into_iter().enumerate() {
        let [from, to] = [index, index + 1].map(|index| {
            let way = [
                Vec2::new(0.0, -round.y),
                Vec2::new(round.x, 0.0),
                Vec2::new(0.0, round.y),
                Vec2::new(-round.x, 0.0),
            ];
            middle + way[index % 4]
        });
        pen.line_to(from);
        if let Some(arc) = Arc2::new(Point2::ORIGIN, 1.0, angle, PI / 2.0).filter(|_| is_round) {
            let place = Affine2::translation(middle - Point2::ORIGIN) * Affine2::scale(round);
            pen.follow(Curve2::from(arc).transformed(&place), to);
        }
    }
    pen.close();
}

/// A number and the size of its unit in pixels, if it has one. Nothing for a part of the page.
fn length(text: &str) -> Option<(f64, Option<f64>)> {
    let text = text.trim();
    let end = text.trim_end_matches(|letter: char| letter.is_ascii_alphabetic() || letter == '%');
    let value: f64 = end.trim_end().parse().ok()?;
    let unit = match &text[end.len()..] {
        "" => None,
        "px" => Some(1.0),
        "mm" => Some(1.0 / PIXEL),
        "cm" => Some(10.0 / PIXEL),
        "in" => Some(96.0),
        "pt" => Some(96.0 / 72.0),
        "pc" => Some(16.0),
        "Q" => Some(0.25 / PIXEL),
        _ => return None,
    };
    value.is_finite().then_some((value, unit))
}

/// Numbers with spaces or commas between them.
fn numbers(text: &str) -> Option<Vec<f64>> {
    let mut scanner = Scanner { rest: text };
    let mut numbers = Vec::new();
    while !scanner.is_at_end() {
        numbers.push(scanner.number()?);
    }
    Some(numbers)
}

/// The product of some transforms, such as `translate(3 4) rotate(45)`.
///
/// # References
///
/// - [CSS Transforms: SVG syntax](https://www.w3.org/TR/css-transforms-1/#svg-syntax)
fn transform(text: &str) -> Option<Affine2> {
    let mut all = Affine2::IDENTITY;
    let mut rest = text.trim();
    while !rest.is_empty() {
        let (name, after) = rest.split_once('(')?;
        let (values, after) = after.split_once(')')?;
        rest = after.trim_start_matches(|letter: char| letter.is_whitespace() || letter == ',');
        let values = numbers(values)?;
        let turn = |degrees: f64| Rotation2::from_angle(degrees.to_radians());
        let skew = |degrees: f64| libm::tan(degrees.to_radians());
        let next = match (name.trim(), &values[..]) {
            ("matrix", &[a, b, c, d, e, f]) => Affine2 {
                x_axis: Vec2::new(a, b),
                y_axis: Vec2::new(c, d),
                translation: Vec2::new(e, f),
            },
            ("translate", &[x]) => Affine2::translation(Vec2::new(x, 0.0)),
            ("translate", &[x, y]) => Affine2::translation(Vec2::new(x, y)),
            ("scale", &[size]) => Affine2::scale(Vec2::new(size, size)),
            ("scale", &[x, y]) => Affine2::scale(Vec2::new(x, y)),
            ("rotate", &[angle]) => Affine2::rotation(turn(angle)),
            ("rotate", &[angle, x, y]) => Affine2::rotation_about(Point2::new(x, y), turn(angle)),
            ("skewX", &[angle]) => Affine2 {
                y_axis: Vec2::new(skew(angle), 1.0),
                ..Affine2::IDENTITY
            },
            ("skewY", &[angle]) => Affine2 {
                x_axis: Vec2::new(1.0, skew(angle)),
                ..Affine2::IDENTITY
            },
            _ => return None,
        };
        all = all * next;
    }
    Some(all)
}

/// Reads numbers that may touch each other, such as `1.5.5-2`.
struct Scanner<'a> {
    rest: &'a str,
}

impl Scanner<'_> {
    fn skip(&mut self) {
        let is_gap = |letter: char| letter.is_whitespace() || letter == ',';
        self.rest = self.rest.trim_start_matches(is_gap);
    }

    fn is_at_end(&mut self) -> bool {
        self.skip();
        self.rest.is_empty()
    }

    /// The next letter, if it is one.
    fn command(&mut self) -> Option<char> {
        self.skip();
        let letter = self.rest.chars().next()?;
        letter.is_ascii_alphabetic().then(|| {
            self.rest = &self.rest[1..];
            letter
        })
    }

    fn number(&mut self) -> Option<f64> {
        self.skip();
        let bytes = self.rest.as_bytes();
        let digits = |mut at: usize| {
            while bytes.get(at).is_some_and(u8::is_ascii_digit) {
                at += 1;
            }
            at
        };
        let is_sign = |at: usize| matches!(bytes.get(at), Some(b'+' | b'-'));
        let mut end = digits(usize::from(is_sign(0)));
        if bytes.get(end) == Some(&b'.') {
            end = digits(end + 1);
        }
        if matches!(bytes.get(end), Some(b'e' | b'E')) {
            let from = end + 1 + usize::from(is_sign(end + 1));
            let to = digits(from);
            if to > from {
                end = to;
            }
        }
        let (number, rest) = self.rest.split_at(end);
        self.rest = rest;
        number
            .parse()
            .ok()
            .filter(|number: &f64| number.is_finite())
    }

    /// A single digit, 0 or 1, which may touch the next number.
    fn flag(&mut self) -> Option<bool> {
        self.skip();
        let flag = match self.rest.as_bytes().first()? {
            b'0' => false,
            b'1' => true,
            _ => return None,
        };
        self.rest = &self.rest[1..];
        Some(flag)
    }
}

/// Draws the commands of a path.
///
/// # References
///
/// - [SVG 2: Path data](https://www.w3.org/TR/SVG2/paths.html#PathData)
fn draw(commands: &str, pen: &mut Pen) -> Option<()> {
    let mut scanner = Scanner { rest: commands };
    // The last control point, for a curve that goes on smoothly, and whether it was a cubic one.
    let mut control: Option<(Point2, bool)> = None;
    let mut command = None;
    while !scanner.is_at_end() {
        let current = match scanner.command() {
            Some(letter) => letter,
            // More numbers repeat the command, and after a movement they are lines.
            None => match command? {
                'M' => 'L',
                'm' => 'l',
                'Z' | 'z' => return None,
                other => other,
            },
        };
        command = Some(current);
        let from = pen.place;
        let base = if current.is_ascii_lowercase() {
            from - Point2::ORIGIN
        } else {
            Vec2::ZERO
        };
        let mut point = || Some(Point2::new(scanner.number()?, scanner.number()?) + base);
        // The previous control point on the other side.
        let smooth = |is_cubic: bool| {
            control
                .filter(|(_, was_cubic)| *was_cubic == is_cubic)
                .map_or(from, |(last, _)| from + (from - last))
        };
        let mut next_control = None;
        match current.to_ascii_uppercase() {
            'M' => pen.move_to(point()?),
            'L' => pen.line_to(point()?),
            'H' => pen.line_to(Point2::new(scanner.number()? + base.x, from.y)),
            'V' => pen.line_to(Point2::new(from.x, scanner.number()? + base.y)),
            'Z' => pen.close(),
            'C' | 'S' => {
                let first = if current.eq_ignore_ascii_case(&'C') {
                    point()?
                } else {
                    smooth(true)
                };
                let (second, end) = (point()?, point()?);
                pen.follow(Bezier::new([from, first, second, end]).into(), end);
                next_control = Some((second, true));
            }
            'Q' | 'T' => {
                let middle = if current.eq_ignore_ascii_case(&'Q') {
                    point()?
                } else {
                    smooth(false)
                };
                let end = point()?;
                pen.follow(Bezier::from_quadratic([from, middle, end]).into(), end);
                next_control = Some((middle, false));
            }
            'A' => {
                let size = Vec2::new(scanner.number()?.abs(), scanner.number()?.abs());
                let turn = scanner.number()?;
                let flags = [scanner.flag()?, scanner.flag()?];
                let end = Point2::new(scanner.number()?, scanner.number()?) + base;
                match elliptical_arc([from, end], size, turn, flags) {
                    Some(arc) => pen.follow(arc, end),
                    None => pen.line_to(end),
                }
            }
            _ => return None,
        }
        control = next_control;
    }
    Some(())
}

/// An arc of an ellipse between two points. `flags` say whether it is the longer one, and whether its
/// angle grows. An ellipse that is too small grows until it reaches both. Without a size, it is a line.
///
/// The ellipse is a circle of radius 1 that was scaled and turned, so its centre is found there.
///
/// # References
///
/// - [SVG 2: Conversion from endpoint to center parameterization](https://www.w3.org/TR/SVG2/implnote.html#ArcConversionEndpointToCenter)
/// - [Ellipse](https://en.wikipedia.org/wiki/Ellipse#Standard_parametric_representation)
fn elliptical_arc(
    [start, end]: [Point2; 2],
    size: Vec2,
    degrees: f64,
    [is_long, grows]: [bool; 2],
) -> Option<Curve2> {
    if !(size.x > 0.0 && size.y > 0.0) || start == end {
        return None;
    }
    let turn = Rotation2::from_angle(degrees.to_radians());
    let round = Affine2::rotation(turn) * Affine2::scale(size);
    let half = round.inverse()? * ((start - end) / 2.0);
    let far = half.norm_squared();
    let (half, growth) = if far > 1.0 {
        (half / far.sqrt(), far.sqrt())
    } else {
        (half, 1.0)
    };
    let away = (1.0 / half.norm_squared() - 1.0).max(0.0).sqrt();
    // The middle of the chord is the origin.
    let side = if is_long == grows { 1.0 } else { -1.0 };
    let center = half.perpendicular() * (away * side);
    let (first, last) = (half - center, -half - center);
    let sweep = first.angle_to(last);
    let sweep = match (grows, sweep > 0.0) {
        (true, false) => sweep + TAU,
        (false, true) => sweep - TAU,
        _ => sweep,
    };
    let arc = Arc2::new(Point2::ORIGIN + center, 1.0, first.angle(), sweep)?;
    let place = Affine2::translation(start.midpoint(end) - Point2::ORIGIN)
        * round
        * Affine2::scale(Vec2::new(growth, growth));
    Some(Curve2::from(arc).transformed(&place))
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;
    use slicerin_kernel::{Curve, Region2, Tolerance};
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::drawing::is_closed;

    fn svg(attributes: &str, content: &str) -> Drawing {
        let text = format!("<?xml version=\"1.0\"?><svg {attributes}>{content}</svg>");
        assert!(is_svg(text.as_bytes()));
        read(text.as_bytes()).unwrap()
    }

    const MM: &str =
        r#"xmlns="http://www.w3.org/2000/svg" width="100mm" height="50mm" viewBox="0 0 100 50""#;

    fn area(figure: &Figure) -> f64 {
        let region = Region2::from_loops(&figure.paths, figure.rule, &Tolerance::default());
        region.unwrap().region.area(1e-6)
    }

    #[test]
    fn shapes_have_their_size_and_kind() {
        let drawing = svg(
            MM,
            r#"<rect x="10" y="5" width="20" height="10"/>
               <g transform="translate(50 20)" fill="none" stroke="black"><circle r="4"/></g>
               <rect width="20" height="10" rx="2"/><ellipse cx="9" rx="4" ry="2"/>
               <polygon points="0,0 4,0 4,3"/><line x2="5"/>"#,
        );
        let areas = [200.0, 16.0 * PI, 200.0 - (4.0 - PI) * 4.0, 8.0 * PI, 6.0];
        for (figure, expected) in drawing.figures.iter().zip(areas) {
            assert!((area(figure) - expected).abs() < 1e-4, "{expected}");
        }
        let first = drawing.figures[0].paths[0].bounds(1e-6);
        // Y points up.
        assert_eq!(
            (first.min(), first.max()),
            (Point2::new(10.0, -15.0), Point2::new(30.0, -5.0))
        );
        assert!(drawing.figures[0].is_filled && !drawing.figures[1].is_filled);
        assert!(matches!(
            drawing.figures[1].paths[0].curves(),
            [Curve2::Arc(_)]
        ));
        let round = drawing.figures[2].paths[0].curves();
        assert_eq!(
            round
                .iter()
                .filter(|curve| matches!(curve, Curve2::Arc(_)))
                .count(),
            4
        );
        assert!(!is_closed(&drawing.figures[5].paths[0]));
    }

    #[test]
    fn units_follow_the_page() {
        let width = |attributes: &str| {
            let drawing = svg(attributes, r#"<path d="M0 0H96"/>"#);
            drawing.bounds(1e-6).unwrap().size().x
        };
        for (attributes, expected) in [
            ("", 25.4),
            (r#"width="960" height="96""#, 25.4),
            (r#"width="2in" viewBox="0 0 192 10""#, 25.4),
            (r#"width="100%" viewBox="0 0 192 10""#, 25.4),
            (r#"width="96mm" height="1cm" viewBox="0 0 96 10""#, 96.0),
        ] {
            assert!((width(attributes) - expected).abs() < 1e-9, "{attributes}");
        }
    }

    #[test]
    fn all_commands_of_paths_are_followed() {
        let drawing = svg(
            MM,
            r#"<path fill-rule="evenodd" d="m1 1h8v8h-8zM3,3L7 3 7 7 3 7Z"/>
               <path d="M0 0C0 10 10 10 10 0S20-10 20 0Q25 5 30 0T40 0a5 5 0 0110 0"/>
               <path d="M.5.5-1e1 5"/>"#,
        );
        assert!((area(&drawing.figures[0]) - 48.0).abs() < 1e-9);
        let curves = drawing.figures[1].paths[0].curves();
        assert_eq!(curves.len(), 5);
        // Smooth, where the commands say so.
        for index in [0, 2] {
            let [before, after] = [&curves[index], &curves[index + 1]];
            let turn = before.derivative(1.0).angle_to(after.derivative(0.0));
            assert!(turn.abs() < 1e-9);
        }
        let Curve2::Arc(arc) = &curves[4] else {
            panic!("not an arc")
        };
        assert!((arc.radius() - 5.0).abs() < 1e-9);
        assert!((arc.point(0.5) - Point2::new(45.0, 5.0)).norm() < 1e-9);
        let end = drawing.figures[2].paths[0].end();
        assert!((end - Point2::new(-10.0, -5.0)).norm() < 1e-9);
    }

    #[test]
    fn arcs_of_ellipses_go_the_way_that_the_flags_say() {
        // Four arcs between the same points, of which the first is the short way downwards.
        let lengths = [[0, 0], [0, 1], [1, 0], [1, 1]].map(|[long, grows]| {
            let path = format!(r#"<path d="M0 0A10 5 30 {long} {grows} 8 2"/>"#);
            let drawing = svg(MM, &path);
            let path = &drawing.figures[0].paths[0];
            assert!((path.end() - Point2::new(8.0, -2.0)).norm() < 1e-9);
            // The curve itself starts and ends there too.
            assert!(path.curves()[0].start().distance(Point2::ORIGIN) < 1e-9);
            path.length(1e-6)
        });
        assert!((lengths[0] - lengths[1]).abs() < 1e-5 && lengths[0] < 12.0);
        assert!((lengths[2] - lengths[3]).abs() < 1e-5);
        // Both together are the whole ellipse.
        assert!(
            (lengths[0] + lengths[2] - 48.442_241_1).abs() < 1e-4,
            "{lengths:?}"
        );
    }

    #[test]
    fn styles_decide_what_is_filled_and_visible() {
        let drawing = svg(
            MM,
            r#"<style>.cut, .other {fill:none;stroke:#f00}</style><defs><rect width="9" height="9"/></defs>
               <rect class="cut" width="1" height="1"/><rect style="fill: none" width="1" height="1"/>
               <g display="none"><rect width="1" height="1"/></g>
               <rect class="cut" style="fill:blue" width="1" height="1"/><text>Hello</text><text>again</text>"#,
        );
        let filled: Vec<_> = drawing
            .figures
            .iter()
            .map(|figure| figure.is_filled)
            .collect();
        assert_eq!(filled, [false, true]);
        assert_eq!(drawing.ignored, ["text"]);
    }

    #[test]
    fn wrong_files_are_explained() {
        for (text, expected) in [
            ("<html/>", "not an SVG"),
            ("<svg><path d='M0 0L1'/></svg>", "the d of an element path"),
            (
                "<svg><rect width='abc'/></svg>",
                "the width of an element rect",
            ),
            ("<svg><g transform='spin(3)'/></svg>", "the transform"),
            ("<svg><line x2='1e300'/></svg>", "too large"),
        ] {
            let error = read(text.as_bytes()).unwrap_err().to_string();
            assert!(error.contains(expected), "{error}");
        }
        let deep = format!("<svg>{}", "<g>".repeat(5000));
        assert_eq!(read(deep.as_bytes()), Err(SvgError::TooLarge));
    }

    proptest! {
        #[test]
        fn damaged_files_never_panic(
            changes in proptest::collection::vec((0.0..1.0_f64, any::<u8>()), 1..8),
        ) {
            let mut bytes = br#"<svg width="9mm" viewBox="0 0 9 9"><style>.a{fill:none}</style><g transform="rotate(5 1 2)">
                <path class="a" d="M1 1c1 2 3 4 5 6a5 4 9 0 1 2 3q1 1 2 2tz"/><rect width="3" height="2" rx="1"/></g></svg>"#.to_vec();
            for (place, byte) in changes {
                let index = (place * bytes.len() as f64) as usize;
                bytes[index] = byte;
            }
            let _ = read(&bytes);
        }
    }
}

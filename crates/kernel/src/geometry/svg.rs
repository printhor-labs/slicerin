//! Drawings of paths, to look at while debugging.
//!
//! SVG has lines, circular arcs and cubic Bézier curves, so those are written
//! exactly. It has no NURBS, which are flattened.
//!
//! # References
//!
//! - W3C, [*Scalable Vector Graphics (SVG) 2*, chapter 9](https://www.w3.org/TR/SVG2/paths.html)

use std::f64::consts::FRAC_PI_2;
use std::fmt::Write as _;

use crate::geometry::{Curve, Curve2, Path2};
use crate::primitives::{Bounds2, Point2};

/// An SVG document that shows some paths, their direction, and the control points
/// of their curves. Y points up and one unit is one millimetre.
///
/// `tolerance`, in mm, is only used to flatten NURBS and to compute the size of
/// the drawing.
///
/// ```
/// use slicerin_kernel::{Arc2, Curve2, Path2, Point2, to_svg};
///
/// let circle = Arc2::circle(Point2::ORIGIN, 10.0).unwrap();
/// let svg = to_svg(&[Path2::from(Curve2::from(circle))], 0.01);
/// assert!(svg.starts_with("<svg"));
/// ```
pub fn to_svg(paths: &[Path2], tolerance: f64) -> String {
    let content = paths
        .iter()
        .flat_map(|path| {
            let controls = path.curves().iter().flat_map(control_points);
            controls
                .map(|&point| Bounds2::from_point(point))
                .chain([path.bounds(tolerance)])
        })
        .reduce(Bounds2::union)
        .unwrap_or(Bounds2::from_point(Point2::ORIGIN));
    let size = content.size().x.max(content.size().y).max(1.0);
    let margin = 0.05 * size;
    let stroke = 0.004 * size;

    // Y is mirrored, so the top of the drawing is minus the largest Y.
    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="{} {} {} {}">
<defs><marker id="arrow" viewBox="0 0 6 6" refX="6" refY="3" markerWidth="5" markerHeight="5" orient="auto"><path d="M0,0 L6,3 L0,6 Z" fill="#06c"/></marker></defs>
<g transform="scale(1,-1)" fill="none" stroke-width="{stroke}">
"##,
        content.min().x - margin,
        -content.max().y - margin,
        content.size().x + 2.0 * margin,
        content.size().y + 2.0 * margin,
    );
    for path in paths {
        for curve in path.curves() {
            write_control_points(&mut svg, curve, stroke);
        }
        for curve in path.curves() {
            let data = path_data(&Path2::from(curve.clone()), tolerance);
            push_line(
                &mut svg,
                format_args!(r##"<path d="{data}" stroke="#06c" marker-end="url(#arrow)"/>"##),
            );
        }
        let (start, radius) = (path.start(), 2.0 * stroke);
        push_line(
            &mut svg,
            format_args!(
                r##"<circle cx="{}" cy="{}" r="{radius}" fill="#2a2"/>"##,
                start.x, start.y
            ),
        );
    }
    svg.push_str("</g>\n</svg>\n");
    svg
}

/// The `d` attribute of an SVG `<path>` element for a path, in millimetres and
/// with Y as it is. NURBS are flattened within `tolerance` mm.
///
/// Each curve starts exactly where the previous one ended, so gaps in the path are
/// not visible.
///
/// # References
///
/// - W3C, [*Scalable Vector Graphics (SVG) 2*, chapter 9](https://www.w3.org/TR/SVG2/paths.html)
pub fn path_data(path: &Path2, tolerance: f64) -> String {
    let start = path.start();
    let mut data = format!("M{},{}", start.x, start.y);
    for curve in path.curves() {
        match curve {
            Curve2::Line(line) => push_point(&mut data, " L", line.end),
            Curve2::Arc(arc) => {
                // SVG describes an arc by its ends, which is ambiguous for a full
                // turn and imprecise near half a turn.
                let count = (arc.sweep().abs() / FRAC_PI_2).ceil() as u32;
                let radius = arc.radius();
                let direction = u8::from(arc.sweep() > 0.0);
                for i in 1..=count {
                    let end = arc.point(f64::from(i) / f64::from(count));
                    push_point(
                        &mut data,
                        &format!(" A{radius},{radius} 0 0 {direction} "),
                        end,
                    );
                }
            }
            Curve2::Bezier(bezier) => {
                let [_, control1, control2, end] = bezier.points;
                push_point(&mut data, " C", control1);
                push_point(&mut data, " ", control2);
                push_point(&mut data, " ", end);
            }
            Curve2::Nurbs(nurbs) => {
                for sample in &nurbs.flatten(tolerance)[1..] {
                    push_point(&mut data, " L", sample.point);
                }
            }
        }
    }
    data
}

fn control_points(curve: &Curve2) -> &[Point2] {
    match curve {
        Curve2::Line(_) | Curve2::Arc(_) => &[],
        Curve2::Bezier(bezier) => &bezier.points,
        Curve2::Nurbs(nurbs) => nurbs.points(),
    }
}

fn write_control_points(svg: &mut String, curve: &Curve2, stroke: f64) {
    let points = control_points(curve);
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    let mut data = format!("M{},{}", first.x, first.y);
    for &point in rest {
        push_point(&mut data, " L", point);
    }
    let thin = stroke / 2.0;
    push_line(
        svg,
        format_args!(r##"<path d="{data}" stroke="#c60" stroke-width="{thin}"/>"##),
    );
    for point in points {
        push_line(
            svg,
            format_args!(
                r##"<circle cx="{}" cy="{}" r="{stroke}" fill="#c60"/>"##,
                point.x, point.y
            ),
        );
    }
}

fn push_point(text: &mut String, command: &str, point: Point2) {
    write!(text, "{command}{},{}", point.x, point.y).expect("writing to a string cannot fail");
}

fn push_line(text: &mut String, line: std::fmt::Arguments<'_>) {
    writeln!(text, "{line}").expect("writing to a string cannot fail");
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;
    use crate::{Bezier, Line, Nurbs};

    fn p(x: f64, y: f64) -> Point2 {
        Point2::new(x, y)
    }

    #[test]
    fn curves_are_written_with_their_own_commands() {
        let knots = vec![0.0, 0.0, 0.5, 1.0, 1.0];
        let corner = vec![p(5.0, 0.0), p(6.0, 0.0), p(6.0, 1.0)];
        let curves = vec![
            Line::new(p(0.0, 0.0), p(1.0, 0.0)).into(),
            Bezier::new([p(1.0, 0.0), p(2.0, 1.0), p(4.0, 1.0), p(5.0, 0.0)]).into(),
            Nurbs::new(1, knots, corner, vec![1.0; 3]).unwrap().into(),
        ];
        let path = Path2::new(curves, 0.0).unwrap();
        assert_eq!(path_data(&path, 0.01), "M0,0 L1,0 C2,1 4,1 5,0 L6,0 L6,1");
    }

    #[test]
    fn arcs_are_split_into_quarter_turns() {
        let circle = crate::Arc2::circle(p(0.0, 0.0), 2.0).unwrap();
        let data = |arc| path_data(&Path2::from(Curve2::Arc(arc)), 0.01);
        assert_eq!(data(circle).matches(" A2,2 0 0 1 ").count(), 4);
        assert_eq!(data(circle.reversed()).matches(" A2,2 0 0 0 ").count(), 4);
    }

    #[test]
    fn the_drawing_includes_everything_with_y_upwards() {
        let curve = Bezier::new([p(0.0, 0.0), p(0.0, 100.0), p(100.0, 100.0), p(100.0, 0.0)]);
        let svg = to_svg(&[Path2::from(Curve2::from(curve))], 0.01);
        assert!(svg.contains(r#"viewBox="-5 -105 110 110""#), "{svg}");
        assert!(svg.contains(r#"transform="scale(1,-1)""#));
    }

    #[test]
    fn an_empty_drawing_is_still_valid() {
        assert!(to_svg(&[], 0.01).ends_with("</svg>\n"));
    }
}

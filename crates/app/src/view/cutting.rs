//! The plane or the box with which the user is going to cut the selected part: where it meets the part, and
//! the arrows that move it.

use std::sync::Arc;

use eframe::egui::{self, Painter, Pos2, Rect, Shape, Stroke, vec2};
use slicerin_engine::{CutMark, CutTool, InfiniteLine, Intersection, Plane, Point3, Vec3};

use super::camera::Camera;
use super::render::AXES;
use super::turn::{distance, on_screen};
use crate::studio::{Part, box_lines};
use crate::theme;

/// How far from an arrow or the middle the pointer may be, in points.
const REACH: f32 = 14.0;
/// The length of an arrow on the screen, in points.
const LENGTH: f64 = 84.0;
/// Movements are whole multiples of this, in mm.
const STEP: f64 = 0.1;

/// The heights of the flat layers of a print, from the bed.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LayerSteps {
    /// Height of the first layer, in mm.
    pub first: f64,
    /// Height of the others, in mm.
    pub other: f64,
}

impl LayerSteps {
    /// The middle of the layer that is nearest to a height. A cut there leaves whole layers on both sides, however the numbers
    /// are rounded.
    pub fn snap(self, z: f64) -> f64 {
        let Self { first, other } = self;
        let above = ((z - first) / other - 0.5).round();
        // Without the last digits of the sum, which nobody wants to read.
        let round = |value: f64| (value * 1e6).round() / 1e6;
        if above >= 0.0 && z > first {
            round(first + (above + 0.5) * other)
        } else {
            round(first / 2.0)
        }
    }

    /// The tool so high that what cuts across the layers is in the middle of one: the plane, or the lower side of
    /// a box, or its upper side if the lower one is below the part. A vertical plane stays as it is.
    pub fn align(self, tool: &CutTool) -> CutTool {
        let z = match *tool {
            CutTool::Plane { normal, .. } if normal[2].abs() < 1e-9 => return *tool,
            CutTool::Plane { at_mm, .. } => at_mm[2],
            CutTool::Box { from_mm, .. } if from_mm[2] > 0.0 => from_mm[2],
            CutTool::Box { to_mm, .. } => to_mm[2],
        };
        moved(tool, [0.0, 0.0, self.snap(z) - z])
    }
}

/// The tool of a cut that is not made yet.
#[derive(Debug, Clone)]
pub struct Cutting {
    /// In the coordinates of [`CutTool`].
    pub tool: CutTool,
    /// The only axis along which it moves, if the user wants so: which of [`AXES`].
    pub only: Option<usize>,
    /// The layers of the print, if it moves from the middle of one to that of the next.
    pub layers: Option<LayerSteps>,
    /// Where the pointer has taken it.
    drag: Option<Drag>,
    /// What the pointer is over.
    pointed: Option<Grip>,
    /// Where it meets the part, for the tool and the surface that this was calculated for.
    marks: Option<Marks>,
}

/// The marks of a tool in a surface.
#[derive(Debug, Clone)]
struct Marks {
    tool: CutTool,
    triangles: Arc<Vec<[Point3; 3]>>,
    marks: Vec<CutMark>,
}

/// What can be taken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Grip {
    /// It moves with the pointer.
    Middle,
    /// It moves along one axis.
    Axis(usize),
}

#[derive(Debug, Clone, Copy)]
struct Drag {
    grip: Grip,
    /// The plane in which the pointer moves.
    plane: Plane,
    from: Point3,
    start: CutTool,
}

fn vector([x, y, z]: [f64; 3]) -> Vec3 {
    Vec3::new(x, y, z)
}

/// The middle of a tool, from the corner of the part.
pub fn middle(tool: &CutTool) -> [f64; 3] {
    match *tool {
        CutTool::Plane { at_mm, .. } => at_mm,
        CutTool::Box { from_mm, to_mm } => {
            [0, 1, 2].map(|axis| f64::midpoint(from_mm[axis], to_mm[axis]))
        }
    }
}

/// The tool somewhere else.
pub fn moved(tool: &CutTool, by: [f64; 3]) -> CutTool {
    let add = |at: [f64; 3]| [0, 1, 2].map(|axis| at[axis] + by[axis]);
    match *tool {
        CutTool::Plane { at_mm, normal } => CutTool::Plane {
            at_mm: add(at_mm),
            normal,
        },
        CutTool::Box { from_mm, to_mm } => CutTool::Box {
            from_mm: add(from_mm),
            to_mm: add(to_mm),
        },
    }
}

impl Cutting {
    /// A tool that the pointer can move.
    pub fn new(tool: CutTool) -> Self {
        Self {
            tool,
            only: None,
            layers: None,
            drag: None,
            pointed: None,
            marks: None,
        }
    }

    /// Whether the pointer moves it now.
    pub fn is_dragged(&self) -> bool {
        self.drag.is_some()
    }

    /// The middle in the scene. `corner` is that of the box around the part.
    fn center(&self, corner: Point3) -> Point3 {
        corner + vector(middle(&self.tool))
    }

    fn axes(&self) -> impl Iterator<Item = usize> + use<> {
        let only = self.only;
        (0..AXES.len()).filter(move |axis| only.is_none_or(|only| only == *axis))
    }

    /// The tip of an arrow.
    fn tip(&self, axis: usize, corner: Point3, camera: &Camera, rect: Rect) -> Point3 {
        let center = self.center(corner);
        let distance = (camera.position() - center).norm();
        let point = Camera::point_size(f64::from(rect.height())) * distance;
        center + AXES[axis] * (LENGTH * point)
    }

    /// Finds what is below the pointer. Returns whether there is something to take.
    pub fn point(&mut self, at: Option<Pos2>, corner: Point3, camera: &Camera, rect: Rect) -> bool {
        self.pointed = at.and_then(|at| {
            let center = on_screen(self.center(corner), camera, rect)?;
            if center.distance(at) <= REACH {
                return Some(self.only.map_or(Grip::Middle, Grip::Axis));
            }
            let arrows = self.axes().filter_map(|axis| {
                let tip = on_screen(self.tip(axis, corner, camera, rect), camera, rect)?;
                Some((axis, distance(at, [center, tip])))
            });
            let (axis, distance) = arrows.min_by(|a, b| a.1.total_cmp(&b.1))?;
            (distance <= REACH).then_some(Grip::Axis(axis))
        });
        self.pointed.is_some()
    }

    /// Takes what [`point`](Self::point) found.
    pub fn take(&mut self, ray: InfiniteLine<Point3>, corner: Point3, camera: &Camera) -> bool {
        self.drag = self.pointed.and_then(|grip| {
            let center = self.center(corner);
            let towards = (camera.position() - center).normalized()?;
            let normal = match grip {
                Grip::Middle => towards,
                // The plane with the axis that the camera sees best.
                Grip::Axis(axis) => towards - AXES[axis] * towards.dot(AXES[axis]),
            };
            let plane = Plane::from_normal(center, normal)?;
            let Intersection::Point(from) = plane.intersection(ray, 1e-9) else {
                return None;
            };
            Some(Drag {
                grip,
                plane,
                from,
                start: self.tool,
            })
        });
        self.drag.is_some()
    }

    /// Follows the pointer.
    pub fn follow(&mut self, ray: InfiniteLine<Point3>) {
        let Some(drag) = self.drag else {
            return;
        };
        let Intersection::Point(point) = drag.plane.intersection(ray, 1e-9) else {
            return;
        };
        let shift = point - drag.from;
        let round = |value: f64| (value / STEP).round() * STEP;
        let by = match drag.grip {
            Grip::Middle => [shift.x, shift.y, shift.z].map(round),
            Grip::Axis(axis) => {
                let mut by = [0.0; 3];
                by[axis] = round(shift.dot(AXES[axis]));
                by
            }
        };
        if by.iter().all(|value| value.abs() < 5000.0) {
            self.tool = moved(&drag.start, by);
            if let Some(layers) = self.layers.filter(|_| by[2] != 0.0) {
                self.tool = layers.align(&self.tool);
            }
        }
    }

    /// The pointer lets it go.
    pub fn release(&mut self) {
        self.drag = None;
    }

    /// Draws the tool, where it meets the part, and the arrows. `corner` is that of the box around the part
    /// in the scene, and `shift` leads there from the coordinates of its triangles.
    pub fn draw(
        &mut self,
        painter: &Painter,
        part: &Part,
        shift: Vec3,
        camera: &Camera,
        rect: Rect,
    ) {
        let [width, depth, _] = part.measurements.size_mm;
        let below = Point3::new(-width / 2.0, -depth / 2.0, 0.0);
        let corner = below + shift;
        let seen = |point: Point3| on_screen(point, camera, rect);
        for face in faces(&self.tool, part.measurements.size_mm) {
            let points = face.map(|point| seen(point + (corner - Point3::ORIGIN)));
            let points: Option<Vec<Pos2>> = points.into_iter().collect();
            if let Some(points) = points {
                let fill = theme::CUT.gamma_multiply(0.10);
                let line = Stroke::new(1.0, theme::CUT.gamma_multiply(0.6));
                painter.add(Shape::convex_polygon(points, fill, line));
            }
        }

        let is_known = self.marks.as_ref().is_some_and(|known| {
            known.tool == self.tool && Arc::ptr_eq(&known.triangles, &part.triangles)
        });
        if !is_known {
            self.marks = Some(Marks {
                tool: self.tool,
                triangles: Arc::clone(&part.triangles),
                marks: self.tool.outline(&part.triangles, below),
            });
        }
        let marks = self.marks.iter().flat_map(|known| &known.marks);
        let eye = camera.position();
        for mark in marks {
            let [from, to] = mark.ends.map(|end| end + shift);
            // The back of the part hides it, so it is faint there.
            let is_near = (eye - from).dot(mark.normal) > 0.0;
            let stroke = if is_near {
                Stroke::new(3.5, theme::CUT)
            } else {
                Stroke::new(1.5, theme::CUT.gamma_multiply(0.45))
            };
            if let Some((from, to)) = seen(from).zip(seen(to)) {
                painter.line_segment([from, to], stroke);
            }
        }
        self.draw_arrows(painter, corner, camera, rect);
    }

    fn draw_arrows(&self, painter: &Painter, corner: Point3, camera: &Camera, rect: Rect) {
        let Some(center) = on_screen(self.center(corner), camera, rect) else {
            return;
        };
        let taken = self.drag.map(|drag| drag.grip).or(self.pointed);
        for axis in self.axes() {
            let tip = on_screen(self.tip(axis, corner, camera, rect), camera, rect);
            let Some(tip) = tip.filter(|tip| tip.distance(center) > 4.0) else {
                continue; // It points to the camera.
            };
            let is_strong = taken == Some(Grip::Axis(axis));
            let color = theme::AXES[axis];
            let width = if is_strong { 5.0 } else { 3.0 };
            painter.line_segment([center, tip], Stroke::new(width, color));
            let along = (tip - center).normalized();
            let across = vec2(-along.y, along.x);
            let size = if is_strong { 13.0 } else { 10.0 };
            let head = vec![
                tip + along * size,
                tip + across * size * 0.6,
                tip - across * size * 0.6,
            ];
            painter.add(Shape::convex_polygon(head, color, Stroke::NONE));
        }
        let radius = if taken == Some(Grip::Middle) {
            9.0
        } else {
            7.0
        };
        painter.circle(center, radius, theme::TEXT, (2.0, theme::ON_ACCENT));
        if self.is_dragged() {
            let at = middle(&self.tool);
            let text = format!("X {:.1}  Y {:.1}  Z {:.2} mm", at[0], at[1], at[2]);
            let place = rect.shrink(24.0).clamp(center + vec2(0.0, 34.0));
            let font = egui::FontId::proportional(15.0);
            let middle = egui::Align2::CENTER_CENTER;
            let galley = painter.layout_no_wrap(text.clone(), font.clone(), theme::TEXT);
            let label = Rect::from_center_size(place, galley.size() + vec2(16.0, 8.0));
            painter.rect_filled(label, 8.0, theme::BACKGROUND);
            painter.text(place, middle, text, font, theme::TEXT);
        }
    }
}

/// The faces of a tool, from the corner of the part. A plane has no end, so that it is as large as the part.
fn faces(tool: &CutTool, size: [f64; 3]) -> Vec<[Point3; 4]> {
    match tool {
        CutTool::Plane { at_mm, normal } => {
            let normal = vector(*normal);
            let flat = AXES.into_iter().min_by(|a, b| {
                let along = |axis: &Vec3| axis.dot(normal).abs();
                along(a).total_cmp(&along(b))
            });
            let Some(right) = flat.and_then(|axis| axis.cross(normal).normalized()) else {
                return Vec::new();
            };
            let up = normal.cross(right);
            let reach = |axis: Vec3| {
                let [x, y, z] = size;
                axis * (0.6 * (axis.x.abs() * x + axis.y.abs() * y + axis.z.abs() * z) + 2.0)
            };
            let (right, up) = (reach(right), reach(up));
            let at = Point3::ORIGIN + vector(*at_mm);
            vec![[
                at - right - up,
                at + right - up,
                at + right + up,
                at - right + up,
            ]]
        }
        CutTool::Box { from_mm, to_mm } => {
            let [from, to] = [from_mm, to_mm].map(|at| Point3::ORIGIN + vector(*at));
            let lines = box_lines(from, to);
            let [below, above] =
                [&lines[0], &lines[1]].map(|line| [line[0], line[1], line[2], line[3]]);
            let sides = (0..4).map(|side| {
                let next = (side + 1) % 4;
                [below[side], below[next], above[next], above[side]]
            });
            [below, above].into_iter().chain(sides).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const RECT: Rect = Rect {
        min: egui::pos2(0.0, 0.0),
        max: egui::pos2(800.0, 800.0),
    };

    fn ray(at: Pos2, camera: &Camera) -> InfiniteLine<Point3> {
        let from_center = (at - RECT.center()) / (RECT.size() / 2.0);
        camera.ray([f64::from(from_center.x), -f64::from(from_center.y)], 1.0)
    }

    /// Drags from one place of the picture to another one.
    fn drag(cutting: &mut Cutting, camera: &Camera, from: Pos2, by: egui::Vec2) -> bool {
        cutting.point(Some(from), Point3::ORIGIN, camera, RECT);
        let is_taken = cutting.take(ray(from, camera), Point3::ORIGIN, camera);
        cutting.follow(ray(from + by, camera));
        cutting.release();
        is_taken
    }

    #[test]
    fn a_level_cut_moves_from_layer_to_layer() {
        let layers = LayerSteps {
            first: 0.2,
            other: 0.2,
        };
        for (z, snapped) in [
            (0.29, 0.3),
            (0.41, 0.5),
            (0.39, 0.3),
            (0.05, 0.1),
            (-3.0, 0.1),
            (5.02, 5.1),
        ] {
            assert!(
                (layers.snap(z) - snapped).abs() < 1e-9,
                "{z}: {}",
                layers.snap(z)
            );
        }
        let thick = LayerSteps {
            first: 0.3,
            other: 0.2,
        };
        assert!((thick.snap(0.45) - 0.4).abs() < 1e-9 && (thick.snap(0.2) - 0.15).abs() < 1e-9);

        let mut camera = Camera::new(Point3::new(5.0, 5.0, 5.0), 20.0);
        camera.look(-Vec3::Y);
        for (normal, is_aligned) in [([0.0, 0.0, 1.0], true), ([1.0, 0.0, 0.0], false)] {
            // Somebody has written this height.
            let mut cutting = Cutting::new(CutTool::Plane {
                at_mm: [5.0, 5.0, 5.04],
                normal,
            });
            cutting.layers = Some(layers);
            cutting.only = Some(2);
            assert!(drag(&mut cutting, &camera, RECT.center(), vec2(0.0, 0.0)));
            assert!((middle(&cutting.tool)[2] - 5.04).abs() < 1e-9);
            assert!(drag(&mut cutting, &camera, RECT.center(), vec2(0.0, 45.0)));
            let z = middle(&cutting.tool)[2];
            let share = (z - 0.1) / 0.2;
            assert!(
                z < 5.0 && ((share - share.round()).abs() < 1e-6) == is_aligned,
                "{z}"
            );
        }
    }

    #[test]
    fn an_arrow_moves_along_its_axis_and_the_middle_moves_freely() {
        let boxed = CutTool::Box {
            from_mm: [0.0; 3],
            to_mm: [10.0; 3],
        };
        let mut camera = Camera::new(Point3::new(5.0, 5.0, 5.0), 20.0);
        camera.look(-Vec3::Y);
        let mut cutting = Cutting::new(boxed);
        let arrow = RECT.center() + vec2(50.0, 0.0);
        assert!(drag(&mut cutting, &camera, arrow, vec2(60.0, 45.0)));
        let [x, y, z] = middle(&cutting.tool);
        assert!(x > 6.0 && (y - 5.0).abs() < 1e-9 && (z - 5.0).abs() < 1e-9);

        let mut cutting = Cutting::new(boxed);
        assert!(drag(&mut cutting, &camera, RECT.center(), vec2(60.0, 45.0)));
        let [x, y, z] = middle(&cutting.tool);
        assert!(x > 6.0 && (y - 5.0).abs() < 1e-9 && z < 4.5);

        // With only one axis, the middle follows it too, and the other arrows are gone.
        let mut cutting = Cutting::new(boxed);
        cutting.only = Some(2);
        assert!(drag(&mut cutting, &camera, RECT.center(), vec2(60.0, 45.0)));
        let [x, _, z] = middle(&cutting.tool);
        assert!((x - 5.0).abs() < 1e-9 && z < 4.5);
        let before = cutting.tool;
        assert!(!drag(&mut cutting, &camera, arrow, vec2(60.0, 45.0)));
        assert_eq!(cutting.tool, before);
    }
}

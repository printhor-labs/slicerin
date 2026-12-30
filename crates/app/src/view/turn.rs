//! The rings around a part that turn it about the middle of its box.

use eframe::egui::{self, Painter, Pos2, Rect, Stroke, pos2, vec2};
use slicerin_engine::{InfiniteLine, Intersection, ObjectId, Plane, Point3, Rotation3, Vec3};

use super::aspect;
use super::camera::Camera;
use super::render::AXES;
use crate::theme;

/// How far from a ring the pointer may be, in points.
const REACH: f32 = 9.0;
/// The smallest radius on the screen, in points, so that a finger can tell the rings apart.
const SMALLEST: f64 = 56.0;
/// A ring that is seen more from its edge than this has no useful angle below the pointer. It is the
/// cosine of the angle between its axis and the direction to the camera.
const FLATTEST: f64 = 0.2;
/// The straight sides of a ring that is drawn.
const SIDES: u32 = 96;

/// The rings of a part, one for each axis of the machine.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rings {
    center: Point3,
    radius: f64,
}

/// A turn that has not ended.
#[derive(Debug, Clone, Copy)]
pub struct Turning {
    /// The part.
    pub object: ObjectId,
    /// Which of [`AXES`].
    axis: usize,
    /// They stay where they were at the beginning.
    rings: Rings,
    /// From the middle to where the pointer was last, in the plane of the ring.
    last: Vec3,
    /// How far the pointer has gone around, in radians.
    way: f64,
    /// The turn of the part, in whole degrees.
    pub degrees: f64,
    /// From the origin of the turned part to where its box stands on the origin of the bed.
    pub shift: Vec3,
}

impl Rings {
    /// Rings that go around a box of this size.
    pub fn new(center: Point3, size: Vec3, camera: &Camera, height: f64) -> Self {
        let distance = (camera.position() - center).norm();
        let smallest = SMALLEST * distance * Camera::point_size(height);
        Self {
            center,
            radius: (0.56 * size.norm()).max(smallest),
        }
    }

    fn towards(&self, camera: &Camera) -> Vec3 {
        let towards = (camera.position() - self.center).normalized();
        towards.unwrap_or(Vec3::Z)
    }

    fn is_shown(&self, axis: usize, camera: &Camera) -> bool {
        AXES[axis].dot(self.towards(camera)).abs() > FLATTEST
    }

    /// The sides of a ring on the screen, and whether each one is on the side of the camera.
    fn sides(&self, axis: usize, camera: &Camera, rect: Rect) -> Vec<([Pos2; 2], bool)> {
        let towards = self.towards(camera);
        let across = across(AXES[axis]) * self.radius;
        let corners = (0..=SIDES).map(|side| {
            let angle = std::f64::consts::TAU * f64::from(side % SIDES) / f64::from(SIDES);
            let turn = Rotation3::from_axis_angle(AXES[axis], angle);
            let out = turn.unwrap_or(Rotation3::IDENTITY) * across;
            let place = on_screen(self.center + out, camera, rect)?;
            Some((place, out.dot(towards) >= 0.0))
        });
        let corners: Vec<_> = corners.collect();
        let sides = corners.windows(2).filter_map(|pair| {
            let ((from, is_near), (to, _)) = pair[0].zip(pair[1])?;
            Some(([from, to], is_near))
        });
        sides.collect()
    }

    /// The ring below the pointer. Only its half in front of the part counts.
    pub fn pointed(&self, pointer: Pos2, camera: &Camera, rect: Rect) -> Option<usize> {
        let shown = (0..AXES.len()).filter(|axis| self.is_shown(*axis, camera));
        let distances = shown.filter_map(|axis| {
            let sides = self.sides(axis, camera, rect).into_iter();
            let near = sides.filter(|(_, is_near)| *is_near);
            let distances = near.map(|(side, _)| distance(pointer, side));
            Some((axis, distances.min_by(f32::total_cmp)?))
        });
        let (axis, distance) = distances.min_by(|a, b| a.1.total_cmp(&b.1))?;
        (distance <= REACH).then_some(axis)
    }

    /// From the middle to where a line meets the plane of a ring.
    fn arm(&self, axis: usize, ray: InfiniteLine<Point3>) -> Option<Vec3> {
        let plane = Plane::from_normal(self.center, AXES[axis])?;
        match plane.intersection(ray, 1e-9) {
            Intersection::Point(point) => (point - self.center).normalized(),
            _ => None,
        }
    }

    /// Takes a ring.
    pub fn take(self, axis: usize, object: ObjectId, ray: InfiniteLine<Point3>) -> Option<Turning> {
        Some(Turning {
            object,
            axis,
            rings: self,
            last: self.arm(axis, ray)?,
            way: 0.0,
            degrees: 0.0,
            shift: Vec3::ZERO,
        })
    }

    /// Draws the rings. The half behind the part is faint.
    pub fn draw(&self, painter: &Painter, camera: &Camera, rect: Rect, pointed: Option<usize>) {
        for axis in (0..AXES.len()).filter(|axis| self.is_shown(*axis, camera)) {
            self.draw_one(painter, camera, rect, axis, pointed == Some(axis));
        }
    }

    fn draw_one(
        &self,
        painter: &Painter,
        camera: &Camera,
        rect: Rect,
        axis: usize,
        is_strong: bool,
    ) {
        let width = if is_strong { 5.0 } else { 3.0 };
        let color = theme::AXES[axis];
        let sides = self.sides(axis, camera, rect);
        // One line for each half, because the ends of short ones would be visible where it is faint.
        for half in sides.chunk_by(|a, b| a.1 == b.1 && a.0[1] == b.0[0]) {
            let ends = half.iter().map(|(side, _)| side[1]);
            let points: Vec<_> = [half[0].0[0]].into_iter().chain(ends).collect();
            let color = if half[0].1 {
                color
            } else {
                color.gamma_multiply(0.3)
            };
            painter.line(points, Stroke::new(width, color));
        }
    }
}

impl Turning {
    /// Follows the pointer. Returns whether the part has another angle now.
    pub fn follow(&mut self, ray: InfiniteLine<Point3>) -> bool {
        let Some(arm) = self.rings.arm(self.axis, ray) else {
            return false;
        };
        let turn = Rotation3::between(self.last, arm).unwrap_or(Rotation3::IDENTITY);
        let is_back = self.last.cross(arm).dot(AXES[self.axis]) < 0.0;
        self.way += if is_back { -turn.angle() } else { turn.angle() };
        self.last = arm;
        let degrees = snapped(self.way.to_degrees());
        let is_new = degrees != self.degrees;
        self.degrees = degrees;
        is_new
    }

    /// The turn of the part.
    pub fn rotation(&self) -> Rotation3 {
        let turn = Rotation3::from_axis_angle(AXES[self.axis], self.degrees.to_radians());
        turn.unwrap_or(Rotation3::IDENTITY)
    }

    /// Draws the ring and the angle.
    pub fn draw(&self, painter: &Painter, camera: &Camera, rect: Rect) {
        let rings = &self.rings;
        rings.draw_one(painter, camera, rect, self.axis, true);
        let end = rings.center + self.last * rings.radius;
        let start = Rotation3::from_axis_angle(AXES[self.axis], -self.way);
        let start =
            rings.center + (start.unwrap_or(Rotation3::IDENTITY) * self.last) * rings.radius;
        let [center, start, end] = [rings.center, start, end].map(|at| on_screen(at, camera, rect));
        let Some(((center, start), end)) = center.zip(start).zip(end) else {
            return;
        };
        let color = theme::AXES[self.axis];
        painter.line_segment([center, start], Stroke::new(1.5, color.gamma_multiply(0.5)));
        painter.line_segment([center, end], Stroke::new(1.5, color));
        // Beside the pointer, where a finger does not hide it.
        let inside = rect.shrink2(vec2(34.0, 18.0));
        let at = inside.clamp(end + (end - center).normalized() * 36.0);
        let label = Rect::from_center_size(at, vec2(60.0, 28.0));
        painter.rect_filled(label, 8.0, theme::BACKGROUND);
        let (middle, font) = (
            egui::Align2::CENTER_CENTER,
            egui::FontId::proportional(16.0),
        );
        painter.text(at, middle, format!("{}°", self.degrees), font, theme::TEXT);
    }
}

/// How a turned part has to move so that the middle of its box stays where it is, seen from above, and
/// its lowest point touches the bed, as a document places it.
pub fn stand(triangles: &[[Point3; 3]], turn: Rotation3) -> Vec3 {
    let mut corners = triangles.iter().flatten().map(|corner| {
        let place = turn * (*corner - Point3::ORIGIN);
        [place.x, place.y, place.z]
    });
    let Some(first) = corners.next() else {
        return Vec3::ZERO;
    };
    let (low, high) = corners.fold((first, first), |(mut low, mut high), corner| {
        for axis in 0..3 {
            low[axis] = low[axis].min(corner[axis]);
            high[axis] = high[axis].max(corner[axis]);
        }
        (low, high)
    });
    let middle = |axis: usize| f64::midpoint(low[axis], high[axis]);
    Vec3::new(-middle(0), -middle(1), -low[2])
}

/// Whole degrees. Near a multiple of 15° it is that one, because most turns are.
fn snapped(degrees: f64) -> f64 {
    const STEP: f64 = 15.0;
    const NEAR: f64 = 3.0;
    let step = (degrees / STEP).round() * STEP;
    if (degrees - step).abs() <= NEAR {
        step
    } else {
        degrees.round()
    }
}

/// A direction in the plane of a ring: the next axis.
fn across(axis: Vec3) -> Vec3 {
    Vec3::new(axis.z, axis.x, axis.y)
}

pub fn on_screen(place: Point3, camera: &Camera, rect: Rect) -> Option<Pos2> {
    let [x, y] = camera.project(place, aspect(rect))?;
    Some(rect.center() + vec2(x as f32, -y as f32) * rect.size() / 2.0)
}

/// From a point to a line between two others.
pub fn distance(from: Pos2, [start, end]: [Pos2; 2]) -> f32 {
    let along = end - start;
    let share = (from - start).dot(along) / along.length_sq().max(1e-6);
    let nearest = start + along * share.clamp(0.0, 1.0);
    pos2(nearest.x, nearest.y).distance(from)
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const RECT: Rect = Rect {
        min: Pos2::ZERO,
        max: pos2(600.0, 500.0),
    };

    fn rings(camera: &Camera) -> Rings {
        let center = Point3::new(100.0, 80.0, 10.0);
        Rings::new(center, Vec3::new(40.0, 30.0, 20.0), camera, 500.0)
    }

    #[test]
    fn a_ring_turns_the_part_with_the_pointer() {
        let camera = Camera::new(Point3::new(100.0, 80.0, 10.0), 40.0);
        let rings = rings(&camera);
        for (axis, direction) in AXES.into_iter().enumerate() {
            let at = |degrees: f64| {
                let turn = Rotation3::from_axis_angle(direction, degrees.to_radians()).unwrap();
                let place = rings.center + turn * across(direction) * rings.radius;
                InfiniteLine::through(camera.position(), place).unwrap()
            };
            let mut turning = rings.take(axis, ObjectId(1), at(10.0)).unwrap();
            // All the way around, and more.
            for degrees in 11..=440 {
                turning.follow(at(f64::from(degrees)));
            }
            assert_eq!(turning.degrees, 430.0, "{axis}");
            for degrees in (0..440).rev() {
                turning.follow(at(f64::from(degrees)));
            }
            assert_eq!(turning.degrees, -10.0, "{axis}");
        }
    }

    #[test]
    fn only_rings_that_can_be_turned_are_there() {
        let mut camera = Camera::new(Point3::new(100.0, 80.0, 10.0), 40.0);
        let shown = |camera: &Camera| [0, 1, 2].map(|axis| rings(camera).is_shown(axis, camera));
        assert_eq!(shown(&camera), [true; 3]);
        camera.look(Vec3::Z);
        assert_eq!(shown(&camera), [false, false, true]);
        // The middle is free, to take the part itself.
        assert_eq!(rings(&camera).pointed(RECT.center(), &camera, RECT), None);
        camera.look(-Vec3::Y);
        assert_eq!(shown(&camera), [false, true, false]);
    }

    #[test]
    fn a_turned_part_stands_on_the_bed() {
        let triangle = [(0.0, 0.0, 0.0), (4.0, 0.0, 0.0), (0.0, 2.0, 6.0)];
        let triangle = triangle.map(|(x, y, z)| Point3::new(x, y, z));
        let turn = Rotation3::from_axis_angle(Vec3::X, std::f64::consts::FRAC_PI_2).unwrap();
        // Y becomes Z, and Z becomes -Y.
        let shift = stand(&[triangle], turn);
        assert!(
            (shift - Vec3::new(-2.0, 3.0, 0.0)).norm() < 1e-12,
            "{shift:?}"
        );
    }

    #[test]
    fn angles_prefer_multiples_of_fifteen() {
        for (degrees, expected) in [(43.0, 45.0), (-91.4, -90.0), (38.6, 39.0), (0.4, 0.0)] {
            assert_eq!(snapped(degrees), expected);
        }
    }
}

//! Two photos as if the camera had only moved sideways between them.

use std::ops::Range;

use slicerin_kernel::{Bounds3, Point2, Point3, Rotation3, Vec2, Vec3};

use super::camera::{Lens, Pose};
use super::matching::{Disparities, disparities};
use super::photo::Photo;
use super::picture::Picture;

/// A photo with a known camera.
#[derive(Debug, Clone, PartialEq)]
pub struct View {
    pub photo: Photo,
    pub lens: Lens,
    pub pose: Pose,
}

/// Two photos turned so that the same place is in the same row of both, and only the part around
/// the object.
#[derive(Debug, Clone, PartialEq)]
pub struct Pair {
    pub positions: [Point3; 2],
    /// Turns the directions of space into those of both pictures.
    rotation: Rotation3,
    focal: f64,
    /// Distance between both cameras, in mm.
    baseline: f64,
    /// The first pixel of each picture, from the pixel on the axis.
    corners: [Point2; 2],
    size: [usize; 2],
    second_width: usize,
    range: Range<i32>,
}

impl Pair {
    /// Prepares two photos, with at most `most` pixels on the longer side of the box around the
    /// object.
    /// `None` if a camera is too close to the object or both are in the same place.
    ///
    /// The new X axis goes from one camera to the other, and the new Z axis is as close as possible
    /// to the directions in which both look. So a place is in the same row of both pictures.
    ///
    /// # References
    ///
    /// - A. Fusiello, E. Trucco, A. Verri (2000), *A compact algorithm for rectification of stereo
    ///   pairs*, [doi:10.1007/s001380050120](https://doi.org/10.1007/s001380050120)
    /// - [Image rectification](https://en.wikipedia.org/wiki/Image_rectification)
    pub fn new(views: [&View; 2], object: Bounds3, most: usize) -> Option<Self> {
        /// More disparities would need too much memory, and the photos would look too different.
        const MOST_DISPARITIES: i32 = 400;
        let [first, second] = views.map(|view| view.pose);
        let way = second.position - first.position;
        let x = way.normalized()?;
        // Towards the object and not along the axis of the lens, so that it is not seen from the
        // side.
        let middle = first.position.midpoint(second.position);
        let z = (object.center() - middle).rejected_from(x)?.normalized()?;
        let y = z.cross(x);
        // The rows of its matrix are the axes, so the inverse turns the global axes into them.
        let rotation = Rotation3::from_axes([x, y, z])?.inverse();
        let baseline = way.norm();

        let (low, high) = (object.min(), object.max());
        let corners = (0..8).map(|corner| {
            let part =
                |bit: usize, low: f64, high: f64| if corner >> bit & 1 == 0 { low } else { high };
            let point = Point3::new(
                part(0, low.x, high.x),
                part(1, low.y, high.y),
                part(2, low.z, high.z),
            );
            rotation * (point - first.position)
        });
        let corners: Vec<Vec3> = corners.collect();
        let depths = corners.iter().map(|corner| corner.z);
        let nearest = depths.clone().fold(f64::INFINITY, f64::min);
        let farthest = depths.fold(0.0, f64::max);
        if nearest <= 0.1 * farthest {
            return None;
        }
        let flat = |shift: f64| {
            let points = corners
                .iter()
                .map(move |corner| Point2::new((corner.x - shift) / corner.z, corner.y / corner.z));
            slicerin_kernel::Bounds2::from_points(points)
        };
        let areas = [flat(0.0)?, flat(baseline)?];
        // Not finer than the photos.
        let focal = views.map(|view| view.lens.focal.x.min(view.lens.focal.y));
        let widest = areas[0].size().max_norm();
        let focal = focal[0].min(focal[1]).min(most as f64 / widest);
        let pixels = |length: f64| (length * focal).ceil() as usize + 1;
        let corners = areas.map(|area| Point2::new(area.min().x * focal, areas[0].min().y * focal));
        let shift = corners[1].x - corners[0].x;
        let ends = [farthest, nearest].map(|depth| focal * baseline / depth + shift);
        let range = ends[0].floor() as i32 - 1..ends[1].ceil() as i32 + 2;
        if range.len() as i32 > MOST_DISPARITIES {
            return None;
        }
        Some(Self {
            positions: [first.position, second.position],
            rotation,
            focal,
            baseline,
            corners,
            size: [pixels(areas[0].size().x), pixels(areas[0].size().y)],
            second_width: pixels(areas[1].size().x),
            range,
        })
    }

    /// The part of one photo as this pair needs it. Outside of the photo it is black.
    fn picture(&self, view: &View, number: usize) -> Picture {
        let back = self.rotation.inverse();
        // A photo with much finer pixels is made smaller first, so that none of them is skipped.
        let mut lens = view.lens;
        let mut picture = view.photo.picture();
        while lens.focal.x > 2.0 * self.focal {
            picture = picture.halved();
            lens = lens.scaled(0.5);
        }
        let width = if number == 0 {
            self.size[0]
        } else {
            self.second_width
        };
        Picture::from_fn(width, self.size[1], |x, y| {
            let place = self.corners[number] + Vec2::new(x as f64, y as f64);
            let way = back * Vec3::new(place.x, place.y, self.focal);
            let pixel = lens.pixel(view.pose.rotation * way);
            pixel.and_then(|pixel| picture.at(pixel)).unwrap_or(0.0)
        })
    }

    /// The disparities of the first photo.
    pub fn matched(&self, views: [&View; 2]) -> Disparities {
        let first = self.picture(views[0], 0);
        let second = self.picture(views[1], 1);
        disparities(&first, &second, self.range.clone())
    }

    /// The size of a pixel at a place, in mm.
    pub fn pixel(&self, point: Point3) -> f64 {
        (self.rotation * (point - self.positions[0])).z / self.focal
    }

    /// The place that a pixel shows, and how far it is wrong for each pixel of error, in mm.
    ///
    /// # References
    ///
    /// - [Triangulation (computer vision)](https://en.wikipedia.org/wiki/Triangulation_(computer_vision))
    pub fn point(&self, x: usize, y: usize, disparity: f32) -> (Point3, f64) {
        let shift = self.corners[1].x - self.corners[0].x;
        let depth = self.focal * self.baseline / (f64::from(disparity) - shift);
        let place = self.corners[0] + Vec2::new(x as f64, y as f64);
        let way = Vec3::new(place.x, place.y, self.focal) * (depth / self.focal);
        let point = self.positions[0] + self.rotation.inverse() * way;
        (point, depth * depth / (self.focal * self.baseline))
    }

    /// The pixel of the first photo that would show a place, and its disparity.
    pub fn seen(&self, point: Point3) -> Option<(usize, usize, f32)> {
        let place = self.rotation * (point - self.positions[0]);
        if place.z <= 0.0 {
            return None;
        }
        let flat = Vec2::new(place.x, place.y) * (self.focal / place.z);
        let pixel = Point2::ORIGIN + flat - (self.corners[0] - Point2::ORIGIN);
        let (x, y) = (pixel.x.round(), pixel.y.round());
        let is_inside = x >= 0.0 && y >= 0.0 && x < self.size[0] as f64 && y < self.size[1] as f64;
        let shift = self.corners[1].x - self.corners[0].x;
        let disparity = self.focal * self.baseline / place.z + shift;
        is_inside.then_some((x as usize, y as usize, disparity as f32))
    }
}

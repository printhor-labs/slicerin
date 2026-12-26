//! How a camera maps space to the pixels of a photo.

use slicerin_kernel::{Point2, Point3, Rotation3, Vec2, Vec3};

/// The lens and the sensor. All photos of one camera with the same zoom share them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Lens {
    /// Distance from the lens to the sensor, in pixels along X and Y.
    pub focal: Vec2,
    /// The pixel on the axis of the lens.
    pub center: Point2,
    /// How much the lens bends the picture: the terms of the second and fourth power.
    pub bend: [f64; 2],
}

impl Lens {
    /// The pixel that shows a point given in the coordinates of the camera, or `None` if it is
    /// behind the camera.
    ///
    /// # References
    ///
    /// - [Pinhole camera model](https://en.wikipedia.org/wiki/Pinhole_camera_model)
    /// - [Distortion (optics)](https://en.wikipedia.org/wiki/Distortion_(optics))
    pub fn pixel(&self, point: Vec3) -> Option<Point2> {
        if point.z <= 0.0 {
            return None;
        }
        let flat = Vec2::new(point.x, point.y) / point.z;
        let square = flat.norm_squared();
        let bent = flat * (1.0 + square * (self.bend[0] + square * self.bend[1]));
        Some(self.center + bent.scaled(self.focal))
    }

    /// The direction that a pixel shows, in the coordinates of the camera. Its Z is one.
    ///
    /// The bend is small, so repeating the correction converges fast.
    ///
    /// # References
    ///
    /// - [Fixed-point iteration](https://en.wikipedia.org/wiki/Fixed-point_iteration)
    pub fn way(&self, pixel: Point2) -> Vec3 {
        let from = pixel - self.center;
        let bent = Vec2::new(from.x / self.focal.x, from.y / self.focal.y);
        let mut flat = bent;
        for _ in 0..8 {
            let square = flat.norm_squared();
            flat = bent / (1.0 + square * (self.bend[0] + square * self.bend[1]));
        }
        Vec3::new(flat.x, flat.y, 1.0)
    }

    /// The same lens for a photo that is `factor` times as large.
    pub fn scaled(&self, factor: f64) -> Self {
        // The origin is the middle of a pixel, not its corner.
        let half = Vec2::new(0.5, 0.5);
        Self {
            focal: self.focal * factor,
            center: Point2::ORIGIN + (self.center - Point2::ORIGIN + half) * factor - half,
            bend: self.bend,
        }
    }
}

/// Where a photo was taken.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pose {
    /// The middle of the lens.
    pub position: Point3,
    /// Turns the directions of space into those of the camera: X to the right, Y down, and Z to the
    /// front.
    pub rotation: Rotation3,
}

impl Pose {
    /// A point in the coordinates of the camera.
    pub fn seen(&self, point: Point3) -> Vec3 {
        self.rotation * (point - self.position)
    }
}

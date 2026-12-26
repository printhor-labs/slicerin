//! Where the scene is seen from.

use slicerin_engine::{InfiniteLine, Plane, Point3, Rotation3, Vec3};

/// Half the height of what is visible, at a distance of one: the tangent of half the angle
/// between the lower and the upper edge of the picture.
const SLOPE: f64 = 0.31;
/// How much a movement of the pointer turns the camera, in radians per point.
const TURN: f64 = 0.008;

/// A camera that looks at a point and turns around it.
///
/// It looks along its own -Z, with X to the right and Y up.
///
/// # References
///
/// - [Virtual camera system](https://en.wikipedia.org/wiki/Virtual_camera_system)
/// - [3D projection](https://en.wikipedia.org/wiki/3D_projection#Perspective_projection)
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Camera {
    /// What it looks at, in mm.
    target: Point3,
    /// From its own axes to those of the scene.
    rotation: Rotation3,
    /// From the target, in mm.
    distance: f64,
}

impl Camera {
    /// Sees a ball from the front, the right and above.
    pub fn new(center: Point3, radius: f64) -> Self {
        let mut camera = Self {
            target: center,
            rotation: Rotation3::IDENTITY,
            distance: 1.0,
        };
        camera.look(Vec3::new(0.45, -1.0, 0.75));
        camera.fit(center, radius);
        camera
    }

    /// Moves back until a ball fills the picture.
    pub fn fit(&mut self, center: Point3, radius: f64) {
        self.target = center;
        self.distance = radius.max(1.0) * (1.0 + SLOPE * SLOPE).sqrt() / SLOPE;
    }

    /// Looks at the same point from another direction, with Z up in the picture. From above,
    /// Y is up.
    pub fn look(&mut self, from: Vec3) {
        let flat = Vec3::new(from.x, from.y, 0.0);
        let about_z = Rotation3::between(-Vec3::Y, flat).unwrap_or(Rotation3::IDENTITY);
        let height = Vec3::new(0.0, -flat.norm(), from.z);
        // From above, looking down, it has no rotation at all.
        let tilt = Rotation3::between(Vec3::Z, height).unwrap_or(Rotation3::IDENTITY);
        self.rotation = about_z * tilt;
    }

    /// Turns around the target, by a movement of the pointer in points.
    pub fn orbit(&mut self, right: f64, down: f64) {
        let turn =
            |axis, angle| Rotation3::from_axis_angle(axis, angle).unwrap_or(Rotation3::IDENTITY);
        self.rotation = turn(Vec3::Z, -right * TURN) * self.rotation;
        let tilted = self.rotation * turn(Vec3::X, -down * TURN);
        // It never passes over the top, where left and right would change places.
        if (tilted * Vec3::Y).z >= 0.0 {
            self.rotation = tilted;
        }
    }

    /// Moves sideways, so that the target follows the pointer. `height` is that of the
    /// picture, in points.
    pub fn pan(&mut self, right: f64, down: f64, height: f64) {
        let scale = self.distance * Self::point_size(height);
        let shift = Vec3::new(-right * scale, down * scale, 0.0);
        self.target += self.rotation * shift;
    }

    /// Gets closer by a factor.
    pub fn zoom(&mut self, factor: f64) {
        self.distance = (self.distance / factor).clamp(1.0, 50_000.0);
    }

    /// What a line one point wide measures at a distance of one, in mm. `height` is that of the
    /// picture, in points.
    pub fn point_size(height: f64) -> f64 {
        2.0 * SLOPE / height.max(1.0)
    }

    /// Where it is, in the coordinates of the scene.
    pub fn position(&self) -> Point3 {
        self.target + self.rotation * (Vec3::Z * self.distance)
    }

    /// The plane in which something slides when the pointer drags it over the bed.
    ///
    /// It is horizontal, unless the bed is seen almost from the side. There, a small movement
    /// of the pointer would mean a very long way, so the plane is upright and faces the camera.
    pub fn sliding_plane(&self, grip: Point3) -> Option<Plane> {
        const LOWEST: f64 = 0.25;
        let towards = self.rotation * Vec3::Z;
        let normal = if towards.z.abs() > LOWEST {
            Vec3::Z
        } else {
            Vec3::new(towards.x, towards.y, 0.0)
        };
        Plane::from_normal(grip, normal)
    }

    /// The direction towards a light above the left shoulder of whoever looks.
    pub fn light(&self) -> Vec3 {
        let direction = Vec3::new(-0.35, 0.65, 0.9).normalized();
        self.rotation * direction.unwrap_or(Vec3::Z)
    }

    /// The line from the camera through a point of the picture, whose coordinates go from -1
    /// to 1 to the right and up.
    pub fn ray(&self, [x, y]: [f64; 2], aspect: f64) -> InfiniteLine<Point3> {
        let direction = Vec3::new(x * SLOPE * aspect, y * SLOPE, -1.0);
        let line = InfiniteLine::new(self.position(), self.rotation * direction);
        line.expect("the direction is never zero")
    }

    /// Where a point is in the picture, with the coordinates of [`ray`](Self::ray), unless it is
    /// behind the camera.
    pub fn project(&self, point: Point3, aspect: f64) -> Option<[f64; 2]> {
        let seen = self.rotation.inverse() * (point - self.position());
        let depth = -seen.z;
        (depth > 0.0).then(|| {
            let scale = 1.0 / (depth * SLOPE);
            [seen.x * scale / aspect, seen.y * scale]
        })
    }

    /// The matrix from the scene to the clip space of the graphics card, column by column.
    /// Depths go from 0 to 1.
    ///
    /// # References
    ///
    /// - [Camera matrix](https://en.wikipedia.org/wiki/Camera_matrix)
    /// - [Clip coordinates](https://en.wikipedia.org/wiki/Clip_coordinates)
    pub fn matrix(&self, aspect: f64) -> [[f32; 4]; 4] {
        let (near, far) = (self.distance / 50.0, self.distance * 4.0 + 4000.0);
        let focal = 1.0 / SLOPE;
        let depth = far / (near - far);
        let project = |v: Vec3, w: f64| {
            let z = depth * v.z + if w == 0.0 { 0.0 } else { near * depth };
            [focal / aspect * v.x, focal * v.y, z, -v.z].map(|value| value as f32)
        };
        let to_camera = self.rotation.inverse();
        let shift = to_camera * (Point3::ORIGIN - self.position());
        [
            project(to_camera * Vec3::X, 0.0),
            project(to_camera * Vec3::Y, 0.0),
            project(to_camera * Vec3::Z, 0.0),
            project(shift, 1.0),
        ]
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_arch = "wasm32")]
    use wasm_bindgen_test::wasm_bindgen_test as test;

    use super::*;

    const CENTER: Point3 = Point3::new(110.0, 90.0, 10.0);

    /// Where a point of the scene is in the picture, and its depth.
    fn project(camera: &Camera, aspect: f64, point: Point3) -> [f64; 3] {
        let matrix = camera.matrix(aspect).map(|column| column.map(f64::from));
        let row = |r: usize| {
            let sum = matrix[0][r] * point.x + matrix[1][r] * point.y;
            sum + matrix[2][r] * point.z + matrix[3][r]
        };
        [row(0) / row(3), row(1) / row(3), row(2) / row(3)]
    }

    #[test]
    fn a_ray_passes_through_what_is_seen() {
        let mut camera = Camera::new(CENTER, 40.0);
        camera.orbit(70.0, -30.0);
        camera.pan(12.0, 5.0, 600.0);
        camera.zoom(1.3);
        for point in [CENTER, Point3::new(100.0, 95.0, 3.0), Point3::ORIGIN] {
            let [x, y, depth] = project(&camera, 1.5, point);
            assert!((0.0..=1.0).contains(&depth), "{depth}");
            let found = camera.project(point, 1.5).unwrap();
            let error = (found[0] - x).abs().max((found[1] - y).abs());
            assert!(error < 1e-5, "{error}");
            let distance = camera.ray([x, y], 1.5).distance(point);
            assert!(distance < 1e-3, "{distance}");
        }
    }

    #[test]
    fn it_starts_with_the_ball_in_the_middle() {
        let camera = Camera::new(CENTER, 40.0);
        let [x, y, depth] = project(&camera, 1.0, CENTER);
        assert!(x.abs() < 1e-5 && y.abs() < 1e-5);
        let up = project(&camera, 1.0, CENTER + Vec3::Z * 10.0);
        assert!(up[1] > y && up[0].abs() < 1e-5, "{up:?}");
        // What is nearer has a smaller depth.
        assert!(project(&camera, 1.0, CENTER - Vec3::Y * 10.0)[2] < depth);
    }

    #[test]
    fn it_looks_from_the_sides() {
        let mut camera = Camera::new(CENTER, 40.0);
        for (from, right, up) in [
            (Vec3::Z, Vec3::X, Vec3::Y),
            (-Vec3::Y, Vec3::X, Vec3::Z),
            (Vec3::X, Vec3::Y, Vec3::Z),
        ] {
            camera.look(from);
            assert!((camera.rotation * Vec3::X - right).norm() < 1e-12);
            assert!((camera.rotation * Vec3::Y - up).norm() < 1e-12);
        }
    }

    #[test]
    fn it_never_turns_upside_down() {
        let mut camera = Camera::new(CENTER, 40.0);
        for _ in 0..500 {
            camera.orbit(3.0, 7.0);
        }
        assert!((camera.rotation * Vec3::Y).z >= 0.0);
    }
}
